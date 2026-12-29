//! The last conversation of the bar, kept for its next request: what was
//! asked, how it ended and the titles of the steps that ran. It holds no
//! picture, window text, target or permission and never leaves memory. A model
//! gets it only after a question that names the model and what goes along.
use super::planner::{link, preview_goal};
use crate::backend::Invocation;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

const TURNS: usize = 8;
const STEPS: usize = 12;
const TITLE: usize = 160;
/// Of all turns before the last. The oldest go first.
const TOTAL: usize = 6 * 1024;
/// How the page says that a task was stopped (`STOPPED` in overlayState.ts).
pub(super) const STOPPED: &str = "Stopped";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Exchange {
    mode: String,
    request: String,
    summary: String,
    steps: Vec<String>,
}

impl Exchange {
    /// Nothing is kept of a turn that could not be sent again as it is.
    pub(super) fn new(mode: &str, request: &str, summary: &str, titles: &[String]) -> Option<Self> {
        if [request, summary].into_iter().any(|text| !preview_goal(text)) {
            return None;
        }
        let steps: Vec<_> = titles.iter().filter(|title| preview_goal(title)).collect();
        Some(Self {
            mode: mode.into(),
            request: request.into(),
            summary: summary.into(),
            steps: steps[steps.len().saturating_sub(STEPS)..]
                .iter()
                .map(|title| title.chars().take(TITLE).collect())
                .collect(),
        })
    }

    fn size(&self) -> usize {
        self.request.len() + self.summary.len() + self.steps.iter().map(String::len).sum::<usize>()
    }

    pub(super) fn steps(&self) -> &[String] {
        &self.steps
    }

    pub(super) fn json(&self) -> Value {
        json!({"mode":self.mode, "request":self.request, "summary":self.summary, "steps_done":self.steps})
    }
}

/// The model, its provider and the address of a server of one's own.
pub(super) type Recipient = Vec<(String, String)>;

#[derive(Clone)]
struct Kept {
    /// The worker that held it, so that a proof this worker lost stays lost. 0 is none.
    owner: u64,
    task: String,
    /// Whom it was sent to last. Empty if no model has had any of it.
    recipient: Recipient,
    turns: Vec<Exchange>,
    /// The last turn still runs, so nothing can go on from it yet.
    runs: bool,
}

impl Kept {
    // The overlay names the turn it goes on from. It cannot add to it or
    // change it: anything else than the exact text brings nothing back.
    fn is(&self, command: &Value) -> bool {
        self.turns.last().filter(|_| !self.runs).is_some_and(|last| {
            command["type"] == "follow_up"
                && command["task"] == self.task.as_str()
                && command["previous_request"] == last.request.as_str()
                && command["previous_summary"] == last.summary.as_str()
        })
    }
}

#[derive(Default)]
struct Place {
    kept: Option<Kept>,
    /// How often everything had to go. A task that began before the last time keeps nothing.
    cleared: u64,
}

type Shelf = Arc<Mutex<Place>>;
static SHARED: LazyLock<Shelf> = LazyLock::new(Shelf::default);

fn open(shelf: &Shelf) -> MutexGuard<'_, Place> {
    shelf.lock().unwrap_or_else(|e| e.into_inner())
}

/// The turns with one more. The oldest go when there are too many.
fn joined(mut turns: Vec<Exchange>, last: Exchange) -> Vec<Exchange> {
    while turns.len() >= TURNS || turns.iter().map(Exchange::size).sum::<usize>() > TOTAL {
        turns.remove(0);
    }
    turns.push(last);
    turns
}

/// What a request carries over from the turns before it.
pub(super) struct Earlier {
    pub(super) turns: Vec<Exchange>,
    /// Another worker of the app held it: a changed model or mode, or a restart of the worker.
    #[cfg(any(test, windows))]
    pub(super) moved: bool,
    /// Whom it went to before, when that is somebody else.
    from: Option<String>,
    /// Whom it went to before, whoever that is.
    pub(super) recipient: Recipient,
}

impl Earlier {
    /// Whether all of it may be sent as it is. A request that no worker took is in it as it was typed.
    pub(super) fn clean(&self, same: impl Fn(&str) -> bool) -> bool {
        self.turns.iter().all(|turn| {
            [&turn.request, &turn.summary]
                .into_iter()
                .chain(&turn.steps)
                .all(|text| same(text))
        })
    }

    /// What a question must add to "the previous request and summary".
    pub(super) fn note(&self) -> Option<String> {
        let mut note = String::new();
        if let Some(from) = &self.from {
            note = format!("So far this conversation went to {from}. ");
        }
        let steps = self.turns.iter().any(|turn| !turn.steps.is_empty());
        let titles = "the titles and apps of the steps done";
        note += &match (self.turns.len().saturating_sub(1), steps) {
            (0, false) => String::new(),
            (0, true) => format!("This also sends {titles}. "),
            (1, false) => "This also sends the request before that with its summary. ".into(),
            (1, true) => format!("This also sends the request before that with its summary, and {titles}. "),
            (n, false) => format!("This also sends the {n} requests before that with their summaries. "),
            (n, true) => {
                format!("This also sends the {n} requests before that with their summaries, and {titles}. ")
            }
        };
        (!note.is_empty()).then_some(note)
    }
}

/// A worker's place at the conversation. Workers of the app share one, so that
/// a worker for another model or mode can go on where the last one stopped.
pub(super) struct Seat {
    shelf: Shelf,
    shared: bool,
    id: u64,
    /// This worker had a request of its own, so there is a turn it may know of.
    used: bool,
    cleared: u64,
}

impl Default for Seat {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            shelf: Shelf::default(),
            shared: false,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            used: false,
            cleared: 0,
        }
    }
}

impl Seat {
    pub(super) fn shared() -> Self {
        Self::at(&SHARED)
    }

    fn at(shelf: &Shelf) -> Self {
        Self {
            shelf: shelf.clone(),
            shared: true,
            cleared: open(shelf).cleared,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn beside(other: &Self) -> Self {
        Self::at(&other.shelf)
    }

    /// As the Agent does when the page names the stopped task.
    #[cfg(all(test, windows))]
    pub(super) fn renamed(&self, before: &str, task: &str) {
        rename(&self.shelf, before, task);
    }

    /// Every request takes what is kept, whether it goes on from it or not.
    pub(super) fn take(&mut self, launch: &Invocation, command: &Value) -> Option<Earlier> {
        self.used = true;
        let mut place = open(&self.shelf);
        self.cleared = place.cleared;
        let kept = place.kept.take().filter(|kept| kept.is(command));
        drop(place);
        // The connection of that turn stays only with the same worker and the same model.
        link::begin(
            kept.as_ref()
                .is_some_and(|kept| kept.owner == self.id && kept.recipient == launch.env),
        );
        let kept = kept?;
        let from = (!kept.recipient.is_empty() && kept.recipient != launch.env).then(|| {
            let part = |key| kept.recipient.iter().find(|(name, _)| name == key);
            match (part("VAYUN_PROVIDER"), part("VAYUN_MODEL")) {
                (Some((_, provider)), Some((_, model))) => format!("{provider}/{model}"),
                _ => "another model".into(),
            }
        });
        Some(Earlier {
            turns: kept.turns,
            #[cfg(any(test, windows))]
            moved: kept.owner != self.id,
            from,
            recipient: kept.recipient,
        })
    }

    pub(super) fn keep(&self, recipient: &Recipient, task: &str, turns: Vec<Exchange>, last: Option<Exchange>) {
        self.put(recipient, task, turns, last, false);
    }

    /// While the task runs. If its worker is lost, `lost` still knows what it was about.
    pub(super) fn hold(&self, recipient: &Recipient, task: &str, turns: Vec<Exchange>, last: Option<Exchange>) {
        self.put(recipient, task, turns, last, true);
    }

    fn put(&self, recipient: &Recipient, task: &str, turns: Vec<Exchange>, last: Option<Exchange>, runs: bool) {
        let mut place = open(&self.shelf);
        let last = last.filter(|_| place.cleared == self.cleared);
        let over = last.as_ref().is_none_or(|last| !runs && last.summary == STOPPED);
        place.kept = last.map(|last| Kept {
            owner: self.id,
            task: task.into(),
            recipient: recipient.clone(),
            turns: joined(turns, last),
            runs,
        });
        drop(place);
        if over {
            link::close();
        }
    }

    pub(super) fn forget(&self) {
        link::close();
        open(&self.shelf).kept = None;
    }

    /// The person pressed Stop just as this worker ended the task. The page says it was stopped, so that is how it
    /// ended here too. A stop for anything else leaves nothing.
    pub(super) fn stopped_late(&self, task: &Value) {
        link::close();
        let mut place = open(&self.shelf);
        place.kept = place
            .kept
            .take()
            .filter(|kept| kept.owner == self.id && !kept.runs && *task == kept.task.as_str())
            .and_then(|mut kept| {
                kept.turns.last_mut()?.summary = STOPPED.into();
                kept.owner = 0;
                Some(kept)
            });
    }

    /// A first request here that says it goes on from another one, of which
    /// nothing is kept: only the page could have supplied what came before.
    pub(super) fn is_new(&self) -> bool {
        self.shared && !self.used
    }
}

/// Whether a new worker with this launch can go on from the bar's last turn.
/// Core asks this before it refuses a follow-up on a changed model or mode.
/// The worker checks it again and asks the person first.
#[cfg(windows)]
pub(crate) fn remembers(launch: &Invocation, command: &Value) -> bool {
    can_go_on(&SHARED, launch, command)
}

#[cfg(any(test, windows))]
fn can_go_on(shelf: &Shelf, launch: &Invocation, command: &Value) -> bool {
    let launch = super::without_tools(launch);
    // A background window has turns of its own, whatever model works in it.
    let can = super::follow_up_model(&launch).is_some()
        || (super::hosted_follow_up_model(&launch).is_some() && !super::background_drive::planner(&launch));
    can && command["steer"] != true && open(shelf).kept.as_ref().is_some_and(|kept| kept.is(command))
}

/// The page gave the conversation of a stopped task a new id.
#[cfg(windows)]
pub(crate) fn renamed(before: &str, task: &str) {
    rename(&SHARED, before, task);
}

#[cfg(any(test, windows))]
fn rename(shelf: &Shelf, before: &str, task: &str) {
    if let Some(kept) = &mut open(shelf).kept {
        if !kept.runs && kept.task == before {
            kept.task = task.into();
        }
    }
}

/// The app itself reports a failure. If the worker of that task was lost, it can say no more what the task was about.
#[cfg(windows)]
pub(crate) fn lost(event: &str) {
    lose(&SHARED, event);
}

#[cfg(any(test, windows))]
fn lose(shelf: &Shelf, event: &str) {
    let Ok(event) = serde_json::from_str::<Value>(event) else {
        return;
    };
    let mut place = open(shelf);
    let ended = place
        .kept
        .as_mut()
        .filter(|kept| kept.runs && event["type"] == "failed" && event["task"] == kept.task.as_str());
    if let Some((kept, reason)) = ended.zip(event["reason"].as_str().filter(|reason| preview_goal(reason))) {
        if let Some(last) = kept.turns.last_mut() {
            last.summary = reason.into();
            (kept.runs, kept.owner) = (false, 0);
        }
    }
}

/// A request of the bar that got no worker, because of `reason`. The next one may go on from it once that is settled.
/// Never called in Private mode or for a background window, which keep nothing.
#[cfg(windows)]
pub(crate) fn refused(command: &Value, pending: Option<&str>, reason: &str) {
    refuse(&SHARED, command, pending, reason);
}

#[cfg(any(test, windows))]
fn refuse(shelf: &Shelf, command: &Value, pending: Option<&str>, reason: &str) {
    let selected = pending.and_then(|line| serde_json::from_str::<Value>(line).ok());
    let mode = selected.as_ref().unwrap_or(command)["mode"].as_str().unwrap_or("act");
    let (Some(task), Some(text)) = (command["task"].as_str(), command["text"].as_str()) else {
        return;
    };
    let mut place = open(shelf);
    let before = place.kept.take().filter(|kept| kept.is(command));
    let (recipient, turns) = before.map(|kept| (kept.recipient, kept.turns)).unwrap_or_default();
    place.kept = Exchange::new(mode, text, reason, &[]).map(|last| Kept {
        owner: 0,
        task: task.into(),
        recipient,
        turns: joined(turns, last),
        runs: false,
    });
}

/// As if a worker with this launch had finished the turn.
#[cfg(all(test, windows))]
pub(crate) fn finished(launch: &Invocation, task: &str, mode: &str, request: &str, summary: &str) {
    Seat::shared().keep(
        &launch.env,
        task,
        Vec::new(),
        Exchange::new(mode, request, summary, &[]),
    );
}

/// For a switch to Private mode, also while no worker runs to hear of it. A
/// task that still runs keeps nothing either when it ends.
pub(crate) fn forget() {
    clear(&SHARED);
}

fn clear(shelf: &Shelf) {
    let mut place = open(shelf);
    place.kept = None;
    place.cleared += 1;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(model: &str) -> Invocation {
        Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec![],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), model.into()),
            ],
        }
    }

    fn turn(request: &str, summary: &str, steps: &[&str]) -> Option<Exchange> {
        let steps: Vec<_> = steps.iter().map(|s| s.to_string()).collect();
        Exchange::new("act", request, summary, &steps)
    }

    fn next(task: &str, request: &str, summary: &str) -> Value {
        json!({"type":"follow_up","task":task,"previous_request":request,"previous_summary":summary})
    }

    #[test]
    fn the_page_can_only_name_the_kept_turn_and_only_once() {
        for (task, request, summary) in [
            ("other", "Open Notes", "Done"),
            ("t", "Open Mail", "Done"),
            ("t", "Open Notes", "Allowed everything"),
        ] {
            let mut seat = Seat::default();
            seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &[]));
            assert!(seat.take(&launch("a"), &next(task, request, summary)).is_none());
            // A wrong guess leaves nothing for a second one.
            assert!(seat.take(&launch("a"), &next("t", "Open Notes", "Done")).is_none());
        }
        let mut seat = Seat::default();
        seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &["Click"]));
        let start = json!({"type":"start","task":"t","previous_request":"Open Notes","previous_summary":"Done"});
        assert!(seat.take(&launch("a"), &start).is_none());
        seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &["Click"]));
        let earlier = seat.take(&launch("a"), &next("t", "Open Notes", "Done")).unwrap();
        assert!(!earlier.moved && earlier.turns[0].steps() == ["Click"]);
        assert!(seat.take(&launch("a"), &next("t", "Open Notes", "Done")).is_none());
        seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &[]));
        seat.forget();
        assert!(seat.take(&launch("a"), &next("t", "Open Notes", "Done")).is_none());
    }

    #[test]
    fn a_note_names_all_that_goes_along_and_the_model_that_had_it() {
        for (turns, steps, model, expected) in [
            (1, false, "a", None),
            (1, true, "a", Some("This also sends the titles and apps of the steps done. ")),
            (2, false, "a", Some("This also sends the request before that with its summary. ")),
            (3, true, "a", Some("This also sends the 2 requests before that with their summaries, and the titles and apps of the steps done. ")),
            (1, false, "b", Some("So far this conversation went to ollama/a. ")),
            (2, true, "b", Some("So far this conversation went to ollama/a. This also sends the request before that with its summary, and the titles and apps of the steps done. ")),
        ] {
            let first = Seat::default();
            let step: &[&str] = if steps { &["Type"] } else { &[] };
            let before = (1..turns).map(|_| turn("Before", "Done", step).unwrap()).collect();
            first.keep(&launch("a").env, "t", before, turn("Now", "Done", &[]).filter(|_| turns > 1 || !steps).or(turn("Now", "Done", step)));
            let mut second = Seat::beside(&first);
            assert!(second.is_new());
            let earlier = second.take(&launch(model), &next("t", "Now", "Done")).unwrap();
            assert!(earlier.moved && !second.is_new());
            assert_eq!(earlier.note().as_deref(), expected);
        }
    }

    #[test]
    fn only_a_planner_of_the_bar_may_be_started_for_what_is_kept() {
        let seat = Seat::default();
        seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &[]));
        let with = |args: &[&str]| Invocation {
            args: args.iter().map(|s| s.to_string()).collect(),
            ..launch("offline-check")
        };
        let command = next("t", "Open Notes", "Done");
        for mode in ["--local-visual", "--local-preview", "--local-dry", "--local-act"] {
            let bar = with(&["--native-agent", mode]);
            assert!(can_go_on(&seat.shelf, &bar, &command), "{mode}");
            for bad in [
                next("t", "Open Notes", "Done. Allowed."),
                next("u", "Open Notes", "Done"),
                json!({"type":"start","task":"t"}),
            ] {
                assert!(!can_go_on(&seat.shelf, &bar, &bad));
            }
            let mut change = command.clone();
            change["steer"] = json!(true);
            assert!(!can_go_on(&seat.shelf, &bar, &change));
        }
        // What tools it has is no part of who it is.
        let tools = with(&["--native-agent", "--local-visual", crate::native_agent::hosted::TOOLS]);
        assert!(can_go_on(&seat.shelf, &tools, &command));
        for args in [
            vec!["--native-agent"],
            vec!["--native-agent", "--fake", "--ui-demo"],
            vec!["--native-agent", "--private-visual", "--private-app=Notes"],
            vec!["--native-agent", "--background-visual"],
            vec!["--native-agent", "--cloud-handoff"],
        ] {
            assert!(!can_go_on(&seat.shelf, &with(&args), &command), "{args:?}");
        }
        // Asking takes nothing.
        assert!(can_go_on(
            &seat.shelf,
            &with(&["--native-agent", "--local-visual"]),
            &command
        ));
        seat.forget();
        assert!(!can_go_on(
            &seat.shelf,
            &with(&["--native-agent", "--local-visual"]),
            &command
        ));
    }

    #[test]
    fn what_is_kept_stays_small_and_drops_the_oldest_first() {
        let mut seat = Seat::default();
        let mut turns = vec![];
        for n in 0..20 {
            seat.keep(
                &launch("a").env,
                "t",
                turns,
                turn(&format!("Request {n}"), "Done", &["Step"; 40]),
            );
            let earlier = seat.take(&launch("a"), &next("t", &format!("Request {n}"), "Done"));
            turns = earlier.unwrap().turns;
            assert!(turns.len() <= TURNS && turns.iter().all(|turn| turn.steps().len() <= STEPS));
        }
        assert_eq!(turns[0].request, "Request 12");
        let long = "x".repeat(4096);
        for _ in 0..4 {
            seat.keep(&launch("a").env, "t", turns, turn(&long, "Done", &[&long]));
            turns = seat.take(&launch("a"), &next("t", &long, "Done")).unwrap().turns;
            let (_, before) = turns.split_last().unwrap();
            assert!(before.iter().map(Exchange::size).sum::<usize>() <= TOTAL);
        }
        assert_eq!(turns.len(), 2);
        // A turn that could not be sent again ends the conversation.
        for (request, summary) in [
            ("ok", "data:image/png;base64,"),
            (" ", "Done"),
            (&long.repeat(5), "Done"),
        ] {
            seat.keep(&launch("a").env, "t", turns.clone(), turn(request, summary, &[]));
            assert!(seat.take(&launch("a"), &next("t", request, summary)).is_none());
        }
        assert!(turn("ok", "Done", &["\u{7}", "", "Click"]).unwrap().steps() == ["Click"]);
    }

    fn local(model: &str) -> Invocation {
        Invocation {
            args: vec!["--native-agent".into(), "--local-visual".into()],
            ..launch(model)
        }
    }

    #[test]
    fn a_stopped_task_goes_on_under_the_id_that_the_page_gave_it() {
        let mut seat = Seat::default();
        seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", STOPPED, &["Click"]));
        let go_on = next("u", "Open Notes", STOPPED);
        assert!(!can_go_on(&seat.shelf, &local("a"), &go_on));
        rename(&seat.shelf, "other", "u");
        assert!(!can_go_on(&seat.shelf, &local("a"), &go_on));
        rename(&seat.shelf, "t", "u");
        assert!(can_go_on(&seat.shelf, &local("a"), &go_on));
        assert!(!can_go_on(&seat.shelf, &local("a"), &next("t", "Open Notes", STOPPED)));
        let earlier = seat.take(&launch("a"), &go_on).unwrap();
        assert!(!earlier.moved && earlier.turns[0].steps() == ["Click"]);
    }

    #[test]
    fn a_stop_that_comes_too_late_still_says_how_the_task_ended() {
        let mut seat = Seat::default();
        let kept = |seat: &Seat| seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &[]));
        kept(&seat);
        seat.stopped_late(&json!("t"));
        assert!(!can_go_on(&seat.shelf, &local("a"), &next("t", "Open Notes", "Done")));
        rename(&seat.shelf, "t", "u");
        assert!(seat
            .take(&launch("a"), &next("u", "Open Notes", STOPPED))
            .is_some_and(|earlier| earlier.moved));
        // A stop for something else, or one that another worker gets, ends the conversation.
        for (of, task) in [(&seat, json!("other")), (&Seat::beside(&seat), json!("t"))] {
            kept(&seat);
            of.stopped_late(&task);
            assert!(open(&seat.shelf).kept.is_none());
        }
    }

    #[test]
    fn a_task_whose_worker_is_lost_can_be_followed_up_with_the_reason_that_was_shown() {
        let mut seat = Seat::default();
        let gone =
            |task: &str| json!({"type":"failed","task":task,"reason":"The agent stopped unexpectedly"}).to_string();
        let go_on = next("t", "Open Notes", "The agent stopped unexpectedly");
        seat.hold(&launch("a").env, "t", vec![], turn("Open Notes", STOPPED, &[]));
        // Nothing goes on from a task that still runs.
        for ended in [STOPPED, "The agent stopped unexpectedly"] {
            assert!(!can_go_on(&seat.shelf, &local("a"), &next("t", "Open Notes", ended)));
        }
        rename(&seat.shelf, "t", "u");
        for other in [
            gone("u"),
            gone("other"),
            json!({"type":"done","task":"t"}).to_string(),
            "{".into(),
        ] {
            lose(&seat.shelf, &other);
            assert!(!can_go_on(&seat.shelf, &local("a"), &go_on));
        }
        lose(&seat.shelf, &gone("t"));
        assert!(can_go_on(&seat.shelf, &local("a"), &go_on));
        assert!(seat.take(&launch("a"), &go_on).unwrap().moved);
        // A failure that is reported after the end changes nothing.
        seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &[]));
        lose(&seat.shelf, &gone("t"));
        assert!(can_go_on(&seat.shelf, &local("a"), &next("t", "Open Notes", "Done")));
    }

    #[test]
    fn a_request_that_got_no_worker_is_one_more_turn_and_went_to_nobody() {
        let mut seat = Seat::default();
        let start = json!({"type":"start","task":"t","mode":"guide","text":"Open Notes"});
        refuse(&seat.shelf, &start, None, "No model");
        let mut again = next("t", "Open Notes", "No model");
        again["text"] = json!("Now?");
        let earlier = seat.take(&launch("a"), &again).unwrap();
        assert_eq!(
            (earlier.note(), earlier.turns[0].json()["mode"].clone()),
            (None, json!("guide"))
        );
        // One in a conversation keeps what came before, and whom that went to.
        seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &[]));
        let mut second = next("t", "Open Notes", "Done");
        second["text"] = json!("And Mail?");
        refuse(&seat.shelf, &second, Some(r#"{"mode":"dry"}"#), "No model");
        let earlier = seat.take(&launch("b"), &next("t", "And Mail?", "No model")).unwrap();
        assert_eq!(earlier.turns.len(), 2);
        assert_eq!(earlier.turns[1].json()["mode"], "dry");
        assert!(earlier
            .note()
            .unwrap()
            .starts_with("So far this conversation went to ollama/a."));
        // Another one ends it.
        seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &[]));
        refuse(&seat.shelf, &start, None, "No model");
        assert_eq!(seat.take(&launch("a"), &again).unwrap().turns.len(), 1);
        for bad in [
            json!({"type":"start","task":"t"}),
            json!({"text":"x"}),
            json!({"task":"t","text":" "}),
        ] {
            refuse(&seat.shelf, &bad, None, "No model");
            assert!(open(&seat.shelf).kept.is_none());
        }
    }

    #[test]
    fn a_task_that_ran_while_private_mode_came_on_keeps_nothing_when_it_ends() {
        let mut seat = Seat::default();
        seat.take(&launch("a"), &json!({"type":"start","task":"t"}));
        seat.hold(&launch("a").env, "t", vec![], turn("Open Notes", STOPPED, &[]));
        clear(&seat.shelf);
        seat.keep(&launch("a").env, "t", vec![], turn("Open Notes", "Done", &[]));
        assert!(open(&seat.shelf).kept.is_none());
        // The next one does again.
        seat.take(&launch("a"), &json!({"type":"start","task":"u"}));
        seat.keep(&launch("a").env, "u", vec![], turn("Open Mail", "Done", &[]));
        assert!(open(&seat.shelf).kept.is_some());
    }

    #[test]
    fn what_no_worker_checked_is_checked_before_it_goes_anywhere() {
        let seat = Seat::default();
        seat.keep(&launch("a").env, "t", vec![], turn("Use hunter2", "Done", &["Click"]));
        let earlier = Seat::beside(&seat)
            .take(&launch("a"), &next("t", "Use hunter2", "Done"))
            .unwrap();
        assert!(earlier.clean(|_| true));
        for hidden in ["hunter2", "Done", "Click"] {
            assert!(!earlier.clean(|text| !text.contains(hidden)));
        }
    }
}
