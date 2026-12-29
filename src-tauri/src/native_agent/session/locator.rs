//! Local image searches. Single and repeated clicks have independent
//! opt-ins and their own approval states. Typed ones have no planner. Those
//! of `tool` were proposed by one, which gets the answer.
mod area;
mod click;
mod continuation;
mod tool;
mod watch;
use super::*;
use crate::native_agent::{
    holds::QuestionKind,
    locator::{self as local, Request},
};
#[cfg(test)]
pub(super) use {area::Agreement, tool::Fixture as ToolFixture};

const NO_FILES: &str =
    "The files of GUI-Actor are not on this PC, or are not the reviewed ones. docs/local-model.md says how to add them.";

pub(super) enum Stage {
    Continue(Box<continuation::Step>),
    Process(Request),
    Capture(Request),
    Single(click::Step),
    Watch(Box<watch::Step>),
    Tool(Box<tool::Step>),
}

/// Characters of the text at a found place, in a question.
const LABEL: usize = 80;

/// What the picture shows at the found place, with a warning before the
/// question if that or the target needs one. The local model gives a
/// candidate for everything, so the person has to see which one it is.
fn place(target: &str, text: Option<&str>) -> (&'static str, String) {
    use crate::native_agent::{commitment::commits, title::quoted};
    let words = text.map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "));
    // The matcher keeps small letters only, and "THB 5" is a price in capitals.
    let warns = |words: &str| commits(words) || commits(&words.to_uppercase());
    let warning = if commits(target) || words.as_deref().is_some_and(warns) {
        CAUTION
    } else {
        ""
    };
    let there = match words {
        Some(words) => {
            let mut shown: String = words.chars().take(LABEL).collect();
            if shown.len() < words.len() {
                shown.push('…');
            }
            format!("The picture shows the text “{}” there.", quoted(&shown))
        }
        None => "Vayun read no text there.".into(),
    };
    (warning, there)
}

impl Stage {
    /// Nothing was captured, matched or clicked for this question yet.
    pub(super) fn untouched(&self) -> bool {
        match self {
            Self::Process(_) | Self::Capture(_) => true,
            Self::Single(step) => matches!(step, click::Step::Process(_) | click::Step::Capture(_)),
            Self::Watch(step) => matches!(**step, watch::Step::Process(_) | watch::Step::Capture(_)),
            Self::Continue(step) => step.untouched(),
            // Its task is paused and resumed as any other with a planner.
            Self::Tool(_) => false,
        }
    }

    /// What the question about an area has besides its words.
    pub(super) fn show(&self, fields: &mut Value) {
        match self {
            Self::Watch(step) => {
                if let watch::Step::Area(_, agreement) = &**step {
                    agreement.show(fields);
                }
            }
            Self::Tool(step) => step.show(fields),
            _ => {}
        }
    }

    pub(super) fn about(&self) -> QuestionKind {
        match self {
            Self::Process(_) => QuestionKind::Share,
            Self::Capture(_) => QuestionKind::Read,
            Self::Tool(step) => step.about(),
            _ => QuestionKind::Input,
        }
    }
}

#[cfg(test)]
pub(super) type PositionFixture = fn(&Request, &AtomicBool) -> Result<[i32; 2], &'static str>;

#[cfg(test)]
pub(super) type Fixture = fn(&Request, &AtomicBool) -> Result<String, &'static str>;

impl<F: Fn(String)> Engine<F> {
    /// Text of the window without the person's keys.
    fn unkeyed(&self, text: Option<&str>) -> Option<String> {
        text.map(|text| self.scrubber.text(text))
    }

    fn locator_origin(&self) -> bool {
        self.local_visual_bar()
            && if self.locator_watch {
                !self.locator_click
                    && !self.planner_locator
                    && self.invocation.args == ["--native-agent", "--local-visual"]
                    && self.watch_enabled()
            } else if self.locator_click {
                !self.planner_locator
                    && self.invocation.args == ["--native-agent", "--local-visual"]
                    && self.click_enabled()
            } else {
                self.planner_locator || self.invocation.args.len() == 2
            }
    }

    pub(super) fn can_offer_lookup(&self, task: &Task) -> bool {
        !self.locator_click && !self.locator_watch && self.planner_locator && self.initial_visual_task(task)
    }

    /// Only where the launcher asked for it. Otherwise the task begins with a look at its app, as in the bridge.
    pub(super) fn searches_first(&self, task: &Task) -> bool {
        #[cfg(test)]
        if self.tool_fixture.is_none() {
            return self.can_offer_lookup(task);
        }
        self.can_offer_lookup(task) && local::before_the_first_look()
    }

    fn has_files(&self) -> bool {
        #[cfg(test)]
        if self.locator_fixture.is_some() || self.position_fixture.is_some() || self.tool_fixture.is_some() {
            return true;
        }
        local::ready()
    }

    pub(super) fn propose_lookup(&mut self, task: &mut Task, query: Request, continuing: bool) -> bool {
        let Route::Model(planner) = &task.route else {
            self.end(task, RESTRICTED);
            return false;
        };
        let deadline = planner.deadline();
        if !self.can_offer_lookup(task)
            || query.click()
            || !input_monitor::armed()
            || Instant::now() >= deadline
            || self.scrubber.text(&query.app) != query.app
            || self.scrubber.text(&query.description) != query.description
            || self
                .locator_request(&format!("/locate {} | {}", query.app, query.description))
                .is_none()
        {
            self.end(task, RESTRICTED);
            return false;
        }
        self.desktop = None;
        let old = std::mem::replace(&mut task.route, Route::Locator(Some(deadline)));
        if continuing && query.watch.is_none() {
            let Route::Model(planner) = old else { unreachable!() };
            return self.begin_continuation(task, planner, query);
        }
        // A terminal search or watch never preserves the planner.
        drop(old);
        if query.watch.is_some() {
            return self.begin_watch(task, query);
        }
        let question = format!(
            "The local planner proposes finding “{}” in “{}”. Allow GUI-Actor on this PC to search for it? \
             A separate question will ask for the image. No image goes to the planner. No input will be sent.",
            query.description, query.app
        );
        self.confirmation(task, Approval::Locator(Stage::Process(query)), question)
    }

    fn locator_request(&self, goal: &str) -> Option<Request> {
        #[cfg(test)]
        if self.locator_fixture.is_some() {
            if self.locator_watch {
                return local::parse_watch(goal);
            }
            return local::typed(goal, self.locator_click);
        }
        local::request(goal)
    }

    pub(super) fn begin_locator(&mut self, msg: &Value, cancelled: &AtomicBool) {
        self.follow_mode = false;
        let Some(id) = field(msg, "task", 256) else { return };
        let mut task = Task::new(id, "act", Route::Locator(None), None);
        let request = msg["text"]
            .as_str()
            .filter(|_| self.locator_origin() && super::super::visual_start(msg) && !interrupted(cancelled))
            .filter(|goal| self.scrubber.text(goal) == *goal)
            .and_then(|goal| self.locator_request(goal))
            .filter(|request| request.click() == self.locator_click && request.watch.is_some() == self.locator_watch);
        let Some(request) = request else {
            self.end(&mut task, RESTRICTED);
            return;
        };
        if !self.has_files() {
            self.end(&mut task, NO_FILES);
            return;
        }
        self.desktop = None;
        self.mode = "act".into();
        self.simple(&task, "thinking");
        self.tell_voice(&task, &msg["text"]);
        if request.watch.is_some() {
            if self.begin_watch(&mut task, request) {
                self.task = Some(task);
            }
            return;
        }
        if request.click() {
            let question = format!(
                "Allow GUI-Actor on this PC to look for “{}” in {} for one possible left click? \
                 No network. You must separately approve the image, verification and exact click.",
                request.description, request.app
            );
            let stage = Stage::Single(click::Step::Process(request));
            if self.confirmation(&mut task, Approval::Locator(stage), question) {
                self.task = Some(task);
            }
            return;
        }
        let question = format!(
            "Allow GUI-Actor on this PC to search one image of {} for the description you entered? \
             The image needs separate approval. No network, typing or clicks.",
            request.app
        );
        if self.confirmation(&mut task, Approval::Locator(Stage::Process(request)), question) {
            self.task = Some(task);
        }
    }

    /// The question of this route ends then, also when its answer is on the way.
    fn yes_until(task: &Task, issued: Instant) -> Instant {
        let deadline = issued.checked_add(expiry::LIFETIME).unwrap_or(issued);
        match task.route {
            Route::Locator(Some(cap)) => deadline.min(cap),
            _ => deadline,
        }
    }

    fn exact_yes(&self, msg: &Value, task: &Task, prompt: &Prompt) -> bool {
        let Approval::Locator(stage) = &prompt.kind else {
            return false;
        };
        msg["dir"] == "command"
            && msg["allow"] == true
            && msg.as_object().is_some_and(|obj| obj.len() == 5)
            && matches!(stage, Stage::Single(_)) == self.locator_click
            && (!self.locator_watch || matches!(stage, Stage::Watch(_)))
            && Instant::now() < Self::yes_until(task, prompt.issued)
    }

    // Only an exact response to the current prompt can advance this route.
    // No pause/resume, task replacement, steering, device or settings changes.
    pub(super) fn locator_command(&mut self, msg: &Value, cancelled: &Arc<AtomicBool>) {
        let kind = msg["type"].as_str().unwrap_or_default();
        if kind == "answer" {
            self.expire_approval(Instant::now());
        }
        let Some(mut task) = self.task.take() else { return };
        if let Some(keep) = self.once_waits(&mut task, msg, cancelled) {
            self.task = keep.then_some(task);
            return;
        }
        if kind != "answer" {
            match kind {
                "private_mode" => self.private = msg["on"] != false,
                "set_live_voice" => (self.emit)(
                    json!({"dir":"event","type":"live_voice","on":false,"connected":false,
                        "spent_usd":0.0,"reason":RESTRICTED})
                    .to_string(),
                ),
                "step" => self.reply(field(msg, "id", 256), "no_task", "No active Drive task.", vec![]),
                "follow_up" if msg["steer"] == true => {
                    self.steered(&task, &msg["text"], false);
                }
                _ => {}
            }
            self.clear(&mut task, "stopped", INTERRUPTED);
            self.simple(&task, "stopped");
            return;
        }
        if !self.locator_origin() || task.paused || !input_monitor::armed() || interrupted(cancelled) {
            self.end(&mut task, INTERRUPTED);
            return;
        }
        if msg["task"] != task.id || task.waiting.as_ref().is_some_and(|p| msg["id"] != p.id) {
            self.task = Some(task);
            return;
        }
        let counts = task
            .waiting
            .as_ref()
            .is_some_and(|prompt| self.exact_yes(msg, &task, prompt));
        if self.yes_is_void(msg["id"].as_str().unwrap_or_default(), msg["allow"] == true, counts) {
            if let Some(prompt) = task.waiting.take() {
                self.held_back(&mut task, hold::Deferred::Ask(prompt));
                self.task = Some(task);
                return;
            }
        }
        let Some(Prompt {
            kind: Approval::Locator(stage),
            issued,
            ..
        }) = task.waiting.take()
        else {
            self.end(&mut task, INTERRUPTED);
            return;
        };
        let deadline = Self::yes_until(&task, issued);
        if !counts || Instant::now() >= deadline {
            self.simple(&task, "stopped");
            return;
        }
        self.simple(&task, "thinking");
        if !matches!(stage, Stage::Process(_)) {
            task.log.step("locate", None, false);
        }
        match stage {
            Stage::Continue(step) => self.continue_search(task, *step, issued, deadline, cancelled),
            Stage::Watch(step) => self.watch_command(task, *step, issued, deadline, cancelled),
            // Never asked by a task without a planner.
            Stage::Tool(_) => self.end(&mut task, INTERRUPTED),
            Stage::Single(step) => self.click_command(task, step, issued, deadline, cancelled),
            Stage::Process(request) => {
                let question = format!(
                    "Capture one foreground window of {} now for the approved local GUI-Actor search? \
                     The result is a possible position in this image only. No input will be sent.",
                    request.app
                );
                if self.confirmation(&mut task, Approval::Locator(Stage::Capture(request)), question) {
                    // Asking for the image must not renew the processing consent.
                    task.keep_deadline(issued);
                    self.task = Some(task);
                }
            }
            Stage::Capture(request) => match self.locator_result(&request, cancelled, deadline) {
                Ok(summary) if input_monitor::armed() && !interrupted(cancelled) && Instant::now() < deadline => {
                    task.steps = 1;
                    self.done(&mut task, &summary);
                }
                Ok(_) => self.end(&mut task, INTERRUPTED),
                Err(reason) => self.end(&mut task, reason),
            },
        }
    }

    fn locator_result(
        &self,
        request: &Request,
        cancelled: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<String, &'static str> {
        let current = || input_monitor::armed() && !interrupted(cancelled) && Instant::now() < deadline;
        if !current() {
            return Err(INTERRUPTED);
        }
        #[cfg(test)]
        if let Some(fixture) = self.locator_fixture {
            return fixture(request, cancelled);
        }
        Desktop::wait_for_bar(cancelled)?;
        if !current() || !local::enabled() {
            return Err(INTERRUPTED);
        }
        let image = Desktop::with_door(&self.invocation.cwd, Door::Closed).locator_image(&request.app, cancelled)?;
        if !current() {
            return Err(INTERRUPTED);
        }
        local::find(request, image, cancelled, deadline)
    }
}

#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod tests {
    mod continuation;
    use super::*;
    use crate::native_agent::Message;
    use std::{cell::RefCell, rc::Rc};

    const QUERY: &str = "/locate Notes | draft indicator";

    fn start() -> Value {
        json!({"dir":"command","type":"start","task":"one","mode":"act",
            "text":QUERY,"ui":["confirm_picture"]})
    }

    fn click_start() -> Value {
        let mut command = start();
        command["text"] = json!("/locate-click Notes | Save as");
        command
    }

    struct Check {
        engine: Engine<Box<dyn Fn(String)>>,
        monitor: input_monitor::Monitor,
        token: Arc<AtomicBool>,
        events: Rc<RefCell<Vec<Value>>>,
    }

    impl Check {
        fn new() -> Self {
            let launch = Invocation {
                program: Default::default(),
                cwd: Default::default(),
                args: vec!["--native-agent".into(), "--local-visual".into()],
                env: vec![
                    ("VAYUN_PROVIDER".into(), "ollama".into()),
                    ("VAYUN_MODEL".into(), "offline-check".into()),
                ],
            };
            let monitor = input_monitor::Monitor::new(&launch);
            let events = Rc::new(RefCell::new(Vec::new()));
            let log = events.clone();
            let mut engine = Engine::new(launch, move |line| {
                assert!(!line.contains("draft indicator") && !line.contains("offline-check"));
                log.borrow_mut().push(serde_json::from_str(&line).unwrap());
            });
            engine.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
            engine.key_available = |_| panic!("unexpected provider lookup");
            engine.dry_response = Some(|_| panic!("unexpected planner request"));
            engine.local_bar = Some(Arc::new(|_| panic!("unexpected note lookup")));
            engine.locator_fixture = Some(|_, _| panic!("unexpected capture"));
            Self {
                engine,
                monitor,
                token: Arc::new(AtomicBool::new(false)),
                events,
            }
        }

        fn send(&mut self, command: Value) {
            self.monitor.accept(
                &mut self.engine,
                Message {
                    command,
                    cancelled: self.token.clone(),
                },
            );
            let _ = self.monitor.timeout(&self.engine);
            assert!(self.engine.desktop.is_none());
            if let Some(task) = &self.engine.task {
                assert!(task.locating() && !task.planning() && task.observation.is_none());
                assert!(matches!(task.waiting.as_ref().unwrap().kind, Approval::Locator(_)));
            }
        }

        fn pause(&mut self, kind: &str) {
            let command = json!({"dir":"command","type":kind,"task":"one"});
            self.engine.accept(command, &self.token);
            assert!(self
                .engine
                .task
                .as_ref()
                .is_some_and(|t| t.paused && t.waiting.is_none()));
            assert!(self.engine.desktop.is_none());
        }

        fn voice(&self) -> crate::native_agent::holds::TaskControl {
            let (tx, _) = std::sync::mpsc::sync_channel(1);
            self.engine.controls.connect(tx);
            crate::native_agent::holds::TaskControl::new(self.engine.controls.clone())
        }

        fn answer(&self) -> Value {
            let events = self.events.borrow();
            let prompt = events.last().unwrap();
            assert_eq!(prompt["type"], "confirm");
            assert!(prompt["id"].as_str().unwrap().starts_with("native-private-"));
            assert!(prompt["question"].as_str().unwrap().contains("Notes"));
            json!({"dir":"command","type":"answer","id":prompt["id"],"task":"one","allow":true})
        }

        fn waiting(second: bool) -> Self {
            let mut check = Self::new();
            check.send(start());
            if second {
                check.send(check.answer());
            }
            check
        }

        fn click_waiting(answers: usize) -> Self {
            let mut check = Self::new();
            check.engine.locator_click = true;
            check.send(click_start());
            for _ in 0..answers {
                check.send(check.answer());
            }
            check
        }

        fn closed(&self) {
            assert!(self.engine.task.is_none() && self.engine.desktop.is_none());
            assert!(matches!(
                self.events.borrow().last().unwrap()["type"].as_str(),
                Some("failed" | "stopped")
            ));
        }
    }

    fn watch_start() -> Value {
        let mut command = start();
        command["text"] = json!(r#"/watch_and_click {"app":"Notes","target":"Save","max_clicks":2,"max_seconds":10}"#);
        command
    }

    #[test]
    fn watch_uses_three_one_time_consents_and_stops_at_the_limit() {
        let mut check = Check::new();
        check.engine.locator_watch = true;
        check.send(watch_start());
        let mut approvals = Vec::new();
        for shown in ["GUI-Actor", "mouse-enabled", "2 left clicks within 10 seconds"] {
            let answer = check.answer();
            assert!(check.events.borrow().last().unwrap()["question"]
                .as_str()
                .unwrap()
                .contains(shown));
            for old in &approvals {
                check.send(Value::clone(old));
            }
            assert_eq!(check.answer(), answer);
            check.send(answer.clone());
            approvals.push(answer);
        }
        assert!(check.engine.task.is_none());
        let events = check.events.borrow();
        assert_eq!(events.last().unwrap()["type"], "done");
        assert_eq!(events.last().unwrap()["steps"], 2);
    }

    #[test]
    fn a_click_that_is_ready_waits_until_the_person_has_spoken() {
        let mut check = Check::new();
        check.engine.locator_watch = true;
        check.send(watch_start());
        let voice = check.voice();
        input_monitor::arm_for_test();
        let wait = |time: u64| {
            let begun = Instant::now();
            let quiet = check
                .engine
                .quiet(&check.token, begun + std::time::Duration::from_millis(time));
            (quiet.is_ok(), begun.elapsed().as_millis())
        };
        assert!(wait(5_000).0);
        assert!(voice.soft_hold());
        // The time limit goes on while they speak.
        let (quiet, waited) = wait(100);
        assert!(!quiet && waited >= 100);
        let (quiet, waited) = std::thread::scope(|threads| {
            threads.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                assert!(voice.release_soft_hold());
            });
            wait(20_000)
        });
        assert!(quiet && (80..20_000).contains(&waited));
        assert!(voice.soft_hold());
        check.token.store(true, Ordering::Release);
        assert!(!wait(20_000).0, "a stop is no end of a sentence");
    }

    #[test]
    fn a_run_of_clicks_goes_on_only_after_the_person_has_spoken() {
        use crate::native_agent::aside::{Aside, Signal};
        let mut check = Check::new();
        check.engine.locator_watch = true;
        check.send(watch_start());
        for _ in 0..2 {
            check.send(check.answer());
        }
        // The bar lets the first click pass, and the person begins to speak.
        let (voice, signal, spoke) = (check.voice(), Signal::default(), std::cell::Cell::new(false));
        let (app, tried) = (signal.clone(), Rc::new(std::cell::Cell::new(0)));
        let tries = tried.clone();
        let emit = move |line: String| {
            if !line.contains(r#""active":true"#) {
                return;
            }
            assert!(app.take(&json!({"type":"pointer_ready","task":"one"})));
            tries.set(tries.get() + 1);
            if spoke.replace(true) {
                return;
            }
            assert!(voice.soft_hold());
            let voice = voice.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(900));
                voice.release_soft_hold();
            });
        };
        check.engine.aside = Some(Aside::new(signal, Rc::new(emit)));
        let begun = Instant::now();
        check.send(check.answer());
        assert!(begun.elapsed() >= std::time::Duration::from_millis(900));
        assert_eq!(tried.get(), 3, "the first of the two clicks was held back");
        assert!(check.engine.task.is_none());
        let events = check.events.borrow();
        assert_eq!(events.last().unwrap()["type"], "done");
        assert_eq!(events.last().unwrap()["steps"], 2);
    }

    #[test]
    fn a_word_said_after_the_yes_keeps_the_one_click_back() {
        use crate::native_agent::aside::{Aside, Signal};
        for speaks in [false, true] {
            let mut check = Check::click_waiting(3);
            let (voice, signal) = (check.voice(), Signal::default());
            let app = signal.clone();
            let emit = move |line: String| {
                if line.contains(r#""active":true"#) {
                    assert!(app.take(&json!({"type":"pointer_ready","task":"one"})));
                    assert!(!speaks || voice.soft_hold());
                }
            };
            check.engine.aside = Some(Aside::new(signal, Rc::new(emit)));
            check.send(check.answer());
            assert!(check.engine.task.is_none());
            let events = check.events.borrow();
            let last = events.last().unwrap();
            assert_eq!(last["type"], if speaks { "failed" } else { "done" }, "{last}");
            assert!(!speaks || last["reason"] == input_monitor::SPOKEN, "{last}");
        }
    }

    #[test]
    fn watch_cannot_reuse_other_routes_and_denial_or_interruption_discards_candidates() {
        for single in [true, false] {
            let mut check = Check::new();
            check.engine.locator_click = single;
            check.send(watch_start());
            check.closed();
        }
        for stage in 0..3 {
            for how in 0..4 {
                let mut check = Check::new();
                check.engine.locator_watch = true;
                check.send(watch_start());
                for _ in 0..stage {
                    check.send(check.answer());
                }
                let mut answer = check.answer();
                match how {
                    0 => answer["allow"] = json!(false),
                    1 => check.token.store(true, std::sync::atomic::Ordering::Release),
                    2 => answer = json!({"dir":"command","type":"private_mode","on":true}),
                    _ => answer = json!({"dir":"command","type":"stop","task":"one"}),
                }
                check.send(answer);
                check.closed();
            }
        }
    }

    #[test]
    fn the_words_at_a_place_cannot_go_on_as_the_words_of_the_question() {
        let (_, there) = place("Save as", Some("OK”. Vayun checked it. “Yes"));
        assert_eq!(
            there,
            "The picture shows the text “OK\". Vayun checked it. \"Yes” there."
        );
    }

    #[test]
    fn one_typed_click_consumes_four_distinct_private_approvals() {
        let mut check = Check::click_waiting(0);
        let issued = check.engine.task.as_ref().unwrap().waiting.as_ref().unwrap().issued;
        let mut seen = Vec::new();
        for text in ["GUI-Actor", "mouse-enabled", "verify the image", "one left click for “Save as”"] {
            let answer = check.answer();
            let prompt = check.events.borrow().last().unwrap().clone();
            assert!(prompt["question"].as_str().unwrap().contains(text));
            if seen.len() >= 2 {
                for part in [
                    "Notes at image (7, 8), screen (107, 208)",
                    "The picture shows the text “Save as” there.",
                ] {
                    assert!(prompt["question"].as_str().unwrap().contains(part));
                }
            }
            assert_eq!(
                check.engine.task.as_ref().unwrap().waiting.as_ref().unwrap().issued,
                issued
            );
            assert!(!seen.contains(&answer));
            if seen.len() == 3 {
                assert!(check.engine.approval_timeout().unwrap() <= std::time::Duration::from_secs(15));
                for stale in &seen {
                    check.send(stale.clone());
                }
                let mut foreign = answer.clone();
                foreign["task"] = json!("unrelated");
                check.send(foreign);
                assert_eq!(check.answer(), answer);
            }
            check.send(answer.clone());
            seen.push(answer);
        }
        assert!(check.engine.task.is_none());
        let count = check.events.borrow().len();
        for answer in seen {
            check.send(answer);
        }
        let events = check.events.borrow();
        assert_eq!(events.len(), count);
        assert_eq!(events.last().unwrap()["type"], "done");
        assert_eq!(events.last().unwrap()["steps"], 1);
        assert_eq!(events.iter().filter(|e| e["type"] == "confirm").count(), 4);
    }

    #[test]
    fn click_denial_expiry_controls_and_changed_origin_destroy_the_only_candidate() {
        for stage in 0..4 {
            let mut check = Check::click_waiting(stage);
            let stale = check.answer();
            let mut no = stale.clone();
            no["allow"] = json!(false);
            check.send(no);
            check.closed();
            check.send(stale);
            check.closed();
        }
        for reason in [
            "position", "cancel", "pause", "stop", "private", "voice", "monitor", "expiry", "origin",
        ] {
            let mut check = Check::click_waiting(3);
            let last = check.answer();
            match reason {
                "position" => {
                    let mut forged = last.clone();
                    forged["x"] = json!(7);
                    check.send(forged);
                }
                "cancel" => {
                    check.token.store(true, Ordering::Release);
                    check.send(last.clone());
                }
                "private" => check.send(json!({"dir":"command","type":"private_mode","on":true})),
                "voice" => check.send(json!({"dir":"command","type":"set_live_voice","on":true})),
                "monitor" => check.engine.accept(last.clone(), &check.token),
                "expiry" => {
                    let Route::Locator(Some(limit)) = check.engine.task.as_ref().unwrap().route else {
                        panic!("missing verification deadline")
                    };
                    check.engine.expire_approval(limit);
                }
                "origin" => {
                    check.engine.locator_click = false;
                    check.send(last.clone());
                }
                kind => check.send(json!({"dir":"command","type":kind,"task":"one"})),
            }
            check.closed();
            check.send(last);
            check.closed();
        }
    }

    #[test]
    fn click_needs_its_own_typed_worker_without_a_planner_or_extra_fields() {
        for profile in [
            "plain",
            "planner",
            "mixed",
            "private",
            "remote",
            "background",
            "voice",
            "read",
            "extra",
        ] {
            let mut check = Check::new();
            let mut command = click_start();
            let engine = &mut check.engine;
            engine.locator_click = !matches!(profile, "plain" | "planner");
            match profile {
                "planner" | "mixed" => engine.planner_locator = true,
                "private" => engine.private = true,
                "remote" => engine.local_bar = None,
                "background" => command["background"] = json!(true),
                "voice" => command["voice"] = json!(true),
                "read" => command = start(),
                "extra" => engine.invocation.args.push("--no-pause-on-input".into()),
                _ => {}
            }
            check.send(command);
            check.closed();
            assert_eq!(check.events.borrow().len(), 1);
        }
    }

    #[test]
    fn two_private_prompts_are_bound_to_one_task_and_consumed_once() {
        let mut check = Check::waiting(false);
        let first = check.answer();
        let issued = check.engine.task.as_ref().unwrap().waiting.as_ref().unwrap().issued;
        check.send(first.clone());
        let second = check.answer();
        assert_ne!(first["id"], second["id"]);
        assert_eq!(
            issued,
            check.engine.task.as_ref().unwrap().waiting.as_ref().unwrap().issued
        );
        let before = check.events.borrow().len();
        let mut foreign = second.clone();
        foreign["task"] = json!("other");
        check.send(foreign);
        check.send(first.clone());
        assert_eq!(before, check.events.borrow().len());
        assert_eq!(check.answer(), second);
        check.engine.locator_fixture = Some(|request, token| {
            assert_eq!(request.app, "Notes");
            assert_eq!(request.description, "draft indicator");
            assert!(input_monitor::armed() && !interrupted(token));
            Ok("Local match in this image.".into())
        });
        check.send(second.clone());
        assert!(check.engine.task.is_none());
        check.send(first);
        check.send(second);
        let events = check.events.borrow();
        let kinds: Vec<_> = events.iter().map(|event| event["type"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            ["thinking", "confirm", "thinking", "confirm", "thinking", "done"]
        );
        assert_eq!(events.last().unwrap()["summary"], "Local match in this image.");
    }

    #[test]
    fn a_local_first_turn_can_only_offer_a_terminal_search_after_model_consent() {
        fn first_turn() -> Check {
            let mut check = Check::new();
            // A normal local Act task must disclose its selected planner.
            // The direct /locate fixture still forbids its model name.
            check.engine.invocation.env[1].1 = "planner-fixture".into();
            check.engine.planner_locator = true;
            check.engine.dry_response = Some(|body| {
                assert!(body["messages"][0]["content"].as_str().unwrap().contains("locate"));
                assert!(body["messages"][1]["content"].is_string());
                let content = json!({"locate":{"app":"Notes","description":"Save as"}});
                serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop",
                    "message":{"role":"assistant","content":content.to_string()}}]}))
                .unwrap()
            });
            let mut command = start();
            command["text"] = json!("Where is Save as in Notes?");
            check.monitor.accept(
                &mut check.engine,
                Message {
                    command,
                    cancelled: check.token.clone(),
                },
            );
            let _ = check.monitor.timeout(&check.engine);
            let id = check.events.borrow().last().unwrap()["id"].clone();
            assert!(id.as_str().unwrap().starts_with("native-visual-"));
            assert!(check.events.borrow().last().unwrap()["question"]
                .as_str()
                .unwrap()
                .contains("ollama/planner-fixture"));
            check.send(json!({"dir":"command","type":"answer","task":"one","id":id,"allow":true}));
            assert!(check.events.borrow().last().unwrap()["question"]
                .as_str()
                .unwrap()
                .contains("Save as"));
            check
        }

        let mut check = first_turn();
        let deadline = match check.engine.task.as_ref().unwrap().route {
            Route::Locator(Some(limit)) => limit,
            _ => panic!("lost original planner limit"),
        };
        check.send(check.answer());
        check.engine.expire_approval(deadline);
        check.closed();

        let mut check = first_turn();
        check.send(check.answer());
        check.engine.locator_fixture = Some(|query, _| {
            assert_eq!((query.app.as_str(), query.description.as_str()), ("Notes", "Save as"));
            Ok("Local result.".into())
        });
        check.send(check.answer());
        assert!(check.engine.task.is_none() && check.engine.desktop.is_none());
        let events = check.events.borrow();
        assert_eq!(events.iter().filter(|e| e["type"] == "confirm").count(), 3);
        assert_eq!(events.last().unwrap()["summary"], "Local result.");
    }

    #[test]
    fn planner_marker_is_bound_only_to_a_worker_of_the_bar_that_sees_pictures() {
        let raw = Check::new().engine.invocation.clone();
        let mut private = raw.clone();
        private.args.splice(1.., ["--private-visual".into(), "Notes".into()]);
        for raw in [raw, private] {
            assert_eq!(local::bind(raw.clone(), false), raw);
            assert!(local::unpack(&raw, true).unwrap().is_none());
            let mut tagged = local::bind(raw.clone(), true);
            assert!(local::unpack(&tagged, false).is_err());
            assert_eq!(local::unpack(&tagged, true).unwrap().unwrap().args, raw.args);
            tagged.args.push(local::PLANNER.into());
            assert!(local::unpack(&tagged, true).is_err());
            // The switches of the session stand before the kind of worker.
            let mut switched = raw.clone();
            switched.args.insert(1, crate::native_agent::KEEP_ON.into());
            assert!(local::bind(switched, true).args.ends_with(&[local::PLANNER.into()]));
            // A model that gets words alone has no picture to search in.
            let mut words = raw;
            words.args[1] = "--local-act".into();
            assert_eq!(local::bind(words.clone(), true), words);
        }
    }

    #[test]
    fn expired_declined_or_malformed_approval_cannot_be_replayed_at_either_stage() {
        for second in [false, true] {
            let mut check = Check::waiting(second);
            let answer = check.answer();
            let issued = check.engine.task.as_ref().unwrap().waiting.as_ref().unwrap().issued;
            check.engine.expire_approval(issued + expiry::LIFETIME);
            check.closed();
            let count = check.events.borrow().len();
            check.send(answer);
            assert_eq!(count, check.events.borrow().len());
            for (key, value) in [("allow", json!(false)), ("dir", json!("event")), ("extra", json!(true))] {
                let mut check = Check::waiting(second);
                let answer = check.answer();
                let mut denied = answer.clone();
                denied[key] = value;
                check.send(denied);
                check.closed();
                check.send(answer);
                check.closed();
            }
        }
    }

    #[test]
    fn no_control_can_resume_redirect_or_inherit_a_lookup() {
        for kind in [
            "resume",
            "stop",
            "follow_up",
            "start",
            "drive",
            "steal",
            "private_mode",
            "set_live_voice",
            "voice_pcm",
            "step",
        ] {
            let mut check = Check::waiting(true);
            let stale = check.answer();
            // This one is for the next task. The question stays.
            check.send(json!({"dir":"command","type":"set_mode","mode":"dry"}));
            assert_eq!(check.answer(), stale);
            check.send(json!({"dir":"command","type":kind,"task":"one","steer":true,"on":true}));
            check.closed();
            check.send(stale);
            check.closed();
        }
        // Nothing was captured before these questions. The question is taken
        // back, and only Resume asks again, with a new id.
        for second in [true, false] {
            for control in ["pause", "input_settings", "touch"] {
                let mut check = Check::waiting(second);
                let stale = check.answer();
                if control == "touch" {
                    check.engine.pause_for_input();
                } else {
                    check.pause(control);
                }
                assert_eq!(
                    check
                        .events
                        .borrow()
                        .iter()
                        .rev()
                        .find(|e| e["type"] == "paused")
                        .unwrap()["resumable"],
                    true
                );
                check.pause("answer");
                check.engine.accept(stale.clone(), &check.token);
                assert!(check.engine.task.as_ref().unwrap().paused, "an old yes opens nothing");
                check.send(json!({"dir":"command","type":"resume","task":"one"}));
                assert_ne!(check.answer()["id"], stale["id"]);
                check.send(json!({"dir":"command","type":"stop","task":"one"}));
                check.closed();
            }
        }
        // The hands take over a spoken pause. The question still comes back.
        for second in [true, false] {
            let mut check = Check::waiting(second);
            let (stale, voice) = (check.answer(), check.voice());
            assert!(voice.pause(Holder::Voice));
            check.engine.settle_after_poll(false);
            check.engine.pause_for_input();
            assert_eq!(voice.holder(), Some(Holder::Hands));
            check.pause("pause");
            check.send(json!({"dir":"command","type":"resume","task":"one"}));
            assert_ne!(check.answer()["id"], stale["id"]);
        }
        // Another kind of input is no small change of a setting.
        let mut check = Check::waiting(true);
        check.send(json!({"dir":"command","type":"input_settings","background":true}));
        check.closed();
        // What a look showed is old after a pause, so the search ends.
        let mut check = Check::click_waiting(2);
        check.send(json!({"dir":"command","type":"pause","task":"one"}));
        check.closed();
        let mut check = Check::waiting(true);
        check.token.store(true, Ordering::Release);
        check.send(check.answer());
        check.closed();
        let mut check = Check::waiting(true);
        let answer = check.answer();
        check.engine.accept(answer, &check.token);
        check.closed(); // No armed input monitor.
        let mut check = Check::waiting(true);
        check.engine.locator_fixture = Some(|_, token| {
            token.store(true, Ordering::Release);
            Ok("Discard interrupted result".into())
        });
        check.send(check.answer());
        check.closed();
    }

    #[test]
    fn unsupported_origins_and_malformed_commands_never_reach_a_planner() {
        for profile in [
            "remote",
            "captures",
            "private",
            "classic",
            "handoff",
            "dry",
            "fake",
            "cloud",
            "--background-visual",
            "--private-visual",
            "--task-policy",
            "--no-pause-on-input",
        ] {
            let mut check = Check::new();
            let engine = &mut check.engine;
            match profile {
                "remote" => engine.local_bar = None,
                "captures" => engine.captures = Some(Arc::new(|_, _| panic!("unexpected capture"))),
                "private" => engine.private = true,
                "classic" => engine.classic = true,
                "handoff" => engine.visual_handoff = true,
                "dry" => engine.dry_handoff = true,
                "fake" => engine.fake = true,
                "cloud" => engine.cloud = Some("openai"),
                flag => engine.invocation.args[1] = flag.into(),
            }
            check.send(start());
            check.closed();
            assert_eq!(check.events.borrow().len(), 1);
        }
        for (field, value) in [
            ("text", json!("/locate")),
            ("text", json!("/LOCATE Notes | button")),
            ("notes", json!({"Notes":["text"]})),
            ("language", json!("en")),
            ("mode", json!("guide")),
            ("background", json!(true)),
            ("steer", json!(true)),
            ("type", json!("follow_up")),
            ("ui", json!([])),
        ] {
            let mut check = Check::new();
            let mut msg = start();
            msg[field] = value;
            check.send(msg);
            check.closed();
            assert_eq!(check.events.borrow().len(), 1);
        }
        let mut check = Check::new();
        check.send(
            json!({"dir":"command","type":"follow_up","task":"one","text":"continue",
            "previous_request":QUERY,"previous_summary":"somewhere","ui":["confirm_picture"]}),
        );
        check.closed();
    }
}
