//! The last conversation of the bar, kept for its next request: what was
//! asked, how it ended and the titles of the steps that ran. It holds no
//! picture, window text, target or permission and never leaves memory. A model
//! gets it only after a question that names the model and what goes along.
use super::planner::preview_goal;
use crate::backend::Invocation;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

const TURNS: usize = 8;
const STEPS: usize = 12;
const TITLE: usize = 160;
const TEXT: usize = 4096;
/// Of all turns together. The oldest go first.
const TOTAL: usize = 6 * 1024;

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
        if [request, summary]
            .iter()
            .any(|text| text.len() > TEXT || !preview_goal(text))
        {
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

#[derive(Clone)]
struct Kept {
    /// The worker that held it, so that a proof this worker lost stays lost.
    owner: u64,
    task: String,
    /// The model, its provider and the address of a server of one's own.
    recipient: Vec<(String, String)>,
    turns: Vec<Exchange>,
}

impl Kept {
    // The overlay names the turn it goes on from. It cannot add to it or
    // change it: anything else than the exact text brings nothing back.
    fn is(&self, command: &Value) -> bool {
        self.turns.last().is_some_and(|last| {
            command["type"] == "follow_up"
                && command["task"] == self.task.as_str()
                && command["previous_request"] == last.request.as_str()
                && command["previous_summary"] == last.summary.as_str()
        })
    }
}

type Shelf = Arc<Mutex<Option<Kept>>>;
static SHARED: LazyLock<Shelf> = LazyLock::new(Shelf::default);

fn open(shelf: &Shelf) -> MutexGuard<'_, Option<Kept>> {
    shelf.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a request carries over from the turns before it.
pub(super) struct Earlier {
    pub(super) turns: Vec<Exchange>,
    /// Another worker of the app held it: a changed model or mode, or a restart of the worker.
    #[cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]
    pub(super) moved: bool,
    /// Whom it went to before, when that is somebody else.
    from: Option<String>,
}

impl Earlier {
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
}

impl Default for Seat {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            shelf: Shelf::default(),
            shared: false,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            used: false,
        }
    }
}

impl Seat {
    pub(super) fn shared() -> Self {
        Self {
            shelf: SHARED.clone(),
            shared: true,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn beside(other: &Self) -> Self {
        Self {
            shelf: other.shelf.clone(),
            shared: true,
            ..Self::default()
        }
    }

    /// Every request takes what is kept, whether it goes on from it or not.
    pub(super) fn take(&mut self, launch: &Invocation, command: &Value) -> Option<Earlier> {
        self.used = true;
        let kept = open(&self.shelf).take().filter(|kept| kept.is(command))?;
        let from = (kept.recipient != launch.env).then(|| {
            let part = |key| kept.recipient.iter().find(|(name, _)| name == key);
            match (part("VAYUN_PROVIDER"), part("VAYUN_MODEL")) {
                (Some((_, provider)), Some((_, model))) => format!("{provider}/{model}"),
                _ => "another model".into(),
            }
        });
        Some(Earlier {
            turns: kept.turns,
            moved: kept.owner != self.id,
            from,
        })
    }

    pub(super) fn keep(&self, launch: &Invocation, task: &str, mut turns: Vec<Exchange>, last: Option<Exchange>) {
        let kept = last.map(|last| {
            turns.push(last);
            while turns.len() > TURNS || (turns.len() > 1 && turns.iter().map(Exchange::size).sum::<usize>() > TOTAL) {
                turns.remove(0);
            }
            Kept {
                owner: self.id,
                task: task.into(),
                recipient: launch.env.clone(),
                turns,
            }
        });
        *open(&self.shelf) = kept;
    }

    pub(super) fn forget(&self) {
        *open(&self.shelf) = None;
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
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn remembers(launch: &Invocation, command: &Value) -> bool {
    can_go_on(&SHARED, launch, command)
}

#[cfg(any(test, all(windows, feature = "native-runtime")))]
fn can_go_on(shelf: &Shelf, launch: &Invocation, command: &Value) -> bool {
    let launch = super::without_tools(launch);
    // A background window has turns of its own, whatever model works in it.
    let can = super::follow_up_model(&launch).is_some()
        || (super::hosted_follow_up_model(&launch).is_some() && !super::background_drive::planner(&launch));
    can && command["steer"] != true && open(shelf).as_ref().is_some_and(|kept| kept.is(command))
}

/// As if a worker with this launch had finished the turn.
#[cfg(all(test, windows, feature = "native-runtime"))]
pub(crate) fn finished(launch: &Invocation, task: &str, mode: &str, request: &str, summary: &str) {
    Seat::shared().keep(launch, task, Vec::new(), Exchange::new(mode, request, summary, &[]));
}

/// For a switch to Private mode, also while no worker runs to hear of it.
pub(crate) fn forget() {
    *open(&SHARED) = None;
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
            seat.keep(&launch("a"), "t", vec![], turn("Open Notes", "Done", &[]));
            assert!(seat.take(&launch("a"), &next(task, request, summary)).is_none());
            // A wrong guess leaves nothing for a second one.
            assert!(seat.take(&launch("a"), &next("t", "Open Notes", "Done")).is_none());
        }
        let mut seat = Seat::default();
        seat.keep(&launch("a"), "t", vec![], turn("Open Notes", "Done", &["Click"]));
        let start = json!({"type":"start","task":"t","previous_request":"Open Notes","previous_summary":"Done"});
        assert!(seat.take(&launch("a"), &start).is_none());
        seat.keep(&launch("a"), "t", vec![], turn("Open Notes", "Done", &["Click"]));
        let earlier = seat.take(&launch("a"), &next("t", "Open Notes", "Done")).unwrap();
        assert!(!earlier.moved && earlier.turns[0].steps() == ["Click"]);
        assert!(seat.take(&launch("a"), &next("t", "Open Notes", "Done")).is_none());
        seat.keep(&launch("a"), "t", vec![], turn("Open Notes", "Done", &[]));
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
            first.keep(&launch("a"), "t", before, turn("Now", "Done", &[]).filter(|_| turns > 1 || !steps).or(turn("Now", "Done", step)));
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
        seat.keep(&launch("a"), "t", vec![], turn("Open Notes", "Done", &[]));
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
                &launch("a"),
                "t",
                turns,
                turn(&format!("Request {n}"), "Done", &["Step"; 40]),
            );
            let earlier = seat.take(&launch("a"), &next("t", &format!("Request {n}"), "Done"));
            turns = earlier.unwrap().turns;
            assert!(turns.len() <= TURNS && turns.iter().all(|turn| turn.steps().len() <= STEPS));
        }
        assert_eq!(turns[0].request, "Request 12");
        let long = "x".repeat(TEXT);
        for _ in 0..4 {
            seat.keep(&launch("a"), "t", turns, turn(&long, "Done", &[&long]));
            turns = seat.take(&launch("a"), &next("t", &long, "Done")).unwrap().turns;
            assert!(turns.iter().map(Exchange::size).sum::<usize>() <= TOTAL);
        }
        // A turn that could not be sent again ends the conversation.
        for (request, summary) in [
            ("ok", "data:image/png;base64,"),
            (" ", "Done"),
            (&format!("{long}x"), "Done"),
        ] {
            seat.keep(&launch("a"), "t", turns.clone(), turn(request, summary, &[]));
            assert!(seat.take(&launch("a"), &next("t", request, summary)).is_none());
        }
        assert!(turn("ok", "Done", &["\u{7}", "", "Click"]).unwrap().steps() == ["Click"]);
    }
}
