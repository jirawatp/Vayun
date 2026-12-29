//! A pretend voice worker holds, steers and stops tasks through the handle a
//! real one will use. No microphone, model, window or input.
use super::*;
use crate::native_agent::holds::{TaskControl, TaskNote, VoiceFeed};
use crate::native_agent::Message;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

struct Check {
    engine: Engine<Box<dyn Fn(String)>>,
    voice: TaskControl,
    mailbox: mpsc::Receiver<Message>,
    events: Rc<RefCell<Vec<Value>>>,
}

impl Check {
    fn new(args: &[&str]) -> Self {
        let launch = Invocation {
            program: Default::default(),
            cwd: "absent".into(),
            args: [&["--native-agent"], args]
                .concat()
                .iter()
                .map(|s| s.to_string())
                .collect(),
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        };
        let events = Rc::new(RefCell::new(Vec::new()));
        let log = events.clone();
        let mut engine: Engine<Box<dyn Fn(String)>> = Engine::with_sink(
            launch,
            Box::new(move |line| log.borrow_mut().push(serde_json::from_str(&line).unwrap())),
        );
        engine.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
        engine.local_bar = Some(Arc::new(|_| true));
        let (tx, mailbox) = mpsc::sync_channel(16);
        engine.controls.connect(tx);
        let voice = TaskControl::new(engine.controls.clone());
        Self {
            engine,
            voice,
            mailbox,
            events,
        }
    }

    /// A Drive of the demo: every input asks, and nothing is ever clicked.
    fn drive() -> Self {
        let mut check = Self::new(&["--fake"]);
        check.send(json!({"type":"drive","task":"one","mode":"act","text":"demo"}));
        check.take();
        check
    }

    /// A planner that has looked at Notes and proposes a click.
    fn planning() -> Self {
        let mut check = Self::new(&["--local-visual"]);
        check.propose();
        check
    }

    fn propose(&mut self) {
        self.send(json!({"type":"start","task":"one","mode":"act","text":"Draft A","ui":["confirm_picture"]}));
        let planner = Planner::fixture_pending_input(&self.engine.invocation);
        let task = self.engine.task.as_mut().unwrap();
        task.route = Route::Model(Box::new(planner));
        task.steps = 1;
        self.take();
    }

    /// A conversation begins to listen, with these two switches on or off.
    fn listen(&mut self, answers: bool, words: bool) -> Heard {
        let (tx, notes) = mpsc::sync_channel(64);
        self.voice.attach(VoiceFeed {
            send: Arc::new(move |note| tx.try_send(note).is_ok()),
            ready: Arc::new(AtomicBool::new(true)),
            answers,
            words,
        });
        let Ok(TaskNote::Worker(control)) = notes.try_recv() else {
            panic!("the worker comes first")
        };
        self.voice = control;
        Heard(notes)
    }

    fn send(&mut self, mut command: Value) {
        command["dir"] = json!("command");
        let token = self.engine.controls.token().clone();
        self.engine.accept(command, &token);
    }

    /// What the session thread does with the wakes of the voice worker.
    fn wake(&mut self) -> Vec<Value> {
        while let Ok(message) = self.mailbox.try_recv() {
            self.engine.accept(message.command, &message.cancelled);
        }
        self.take()
    }

    fn take(&mut self) -> Vec<Value> {
        self.events.take()
    }

    fn step(&mut self, id: &str) {
        self.send(json!({"type":"step","task":"one","id":id,"code":"computer.app(\"Demo\").element(1).click()"}));
    }

    fn answer(&mut self, id: &Value, allow: bool) -> Vec<Value> {
        self.send(json!({"type":"answer","task":"one","id":id,"allow":allow}));
        self.take()
    }
}

/// What the task told the conversation.
struct Heard(mpsc::Receiver<TaskNote>);

impl Heard {
    /// One word for each note since the last look. An answer that counted as
    /// no has a "-" before it.
    fn notes(&self) -> Vec<&'static str> {
        self.0
            .try_iter()
            .map(|note| match note {
                TaskNote::Worker(_) => "worker",
                TaskNote::Begun { .. } => "begun",
                TaskNote::Asked { words: None, .. } => "asked without words",
                TaskNote::Asked { .. } => "asked",
                TaskNote::Answered { allow: true, .. } => "answered",
                TaskNote::Answered { .. } => "-answered",
                TaskNote::Steered { taken: true, .. } => "steered",
                TaskNote::Steered { .. } => "-steered",
                TaskNote::Resumed { .. } => "resumed",
                TaskNote::Ended { .. } => "ended",
                TaskNote::NotTaken { .. } => "not taken",
            })
            .collect()
    }

    fn fates(&self) -> Vec<(String, bool)> {
        self.0
            .try_iter()
            .filter_map(|note| match note {
                TaskNote::Steered { text, taken, .. } => Some((text, taken)),
                _ => None,
            })
            .collect()
    }
}

fn kinds(trace: &[Value]) -> Vec<&str> {
    trace.iter().filter_map(|event| event["type"].as_str()).collect()
}

fn question(trace: &[Value]) -> &Value {
    let last = trace.last().unwrap();
    assert_eq!(last["type"], "confirm", "{trace:?}");
    &last["id"]
}

fn soon() -> Instant {
    Instant::now() + Duration::from_millis(5)
}

#[test]
fn a_step_that_comes_while_the_person_speaks_waits_for_the_sentence() {
    let mut check = Check::drive();
    assert!(check.voice.soft_hold());
    let held = check.wake();
    assert_eq!(kinds(&held), ["paused"]);
    assert_eq!(held[0]["reason"], HOLDING);
    check.step("a");
    assert!(check.take().is_empty(), "no question and no answer yet");
    check.step("b");
    assert_eq!(check.take()[0]["outcome"], "not_run", "one step at a time");
    assert!(check.voice.release_soft_hold());
    let trace = check.wake();
    assert_eq!(kinds(&trace), ["resumed", "confirm"]);
    assert_eq!(trace[1]["step_id"], "a");
    let done = check.answer(question(&trace), true);
    assert!(done.iter().any(|event| event["id"] == "a" && event["outcome"] == "ran"));
    check.step("a");
    assert_eq!(check.take()[0]["outcome"], "not_run", "and it runs once");
}

#[test]
fn a_hold_that_becomes_a_pause_or_a_stop_answers_the_waiting_step() {
    for stop in [false, true] {
        let mut check = Check::drive();
        check.voice.soft_hold();
        check.wake();
        check.step("a");
        assert!(if stop {
            check.voice.stop()
        } else {
            check.voice.pause(Holder::Voice)
        });
        let trace = check.wake();
        assert_eq!(kinds(&trace), ["step_result", if stop { "stopped" } else { "paused" }]);
        assert_eq!(trace[0]["outcome"], if stop { "stopped" } else { "not_run" });
        assert_eq!(check.engine.task.is_none(), stop);
        if stop {
            continue;
        }
        assert_eq!(trace[1]["reason"], "Paused by voice");
        check.step("b");
        assert_eq!(check.take()[0]["outcome"], "not_run");
        assert!(check.voice.resume(Holder::Voice, soon()));
        assert_eq!(kinds(&check.wake()), ["resumed", "thinking"]);
        assert!(!check.voice.paused());
    }
}

#[test]
fn a_yes_given_into_a_sentence_is_void_and_the_question_comes_again() {
    let mut check = Check::drive();
    check.step("a");
    let trace = check.take();
    let first = question(&trace).clone();
    assert!(check.voice.soft_hold());
    // The yes is in the mailbox before the wake: the record alone decides.
    assert_eq!(kinds(&check.answer(&first, true)), ["paused"]);
    assert!(check.voice.open_question().is_none());
    check.wake();
    check.voice.release_soft_hold();
    let trace = check.wake();
    assert_eq!(kinds(&trace), ["resumed", "confirm"]);
    let second = question(&trace).clone();
    assert_ne!(first, second);
    assert!(check.answer(&first, true).is_empty());
    // A no is a no, whoever speaks.
    check.voice.soft_hold();
    let trace = check.answer(&second, false);
    assert!(trace.iter().any(|event| event["outcome"] == "not_run"));
}

#[test]
fn an_open_question_survives_a_sentence_and_voice_learns_no_more_than_allowed() {
    let mut check = Check::drive();
    check.step("a");
    let trace = check.take();
    let id = question(&trace).clone();
    let open = check.voice.open_question().unwrap();
    assert_eq!(
        (open.id.as_str(), open.kind, open.text),
        (id.as_str().unwrap(), QuestionKind::Input, None)
    );
    // The person shares the task's window with voice.
    check.listen(false, true);
    assert!(check.voice.open_question().unwrap().text.is_some());
    check.engine.private = true;
    check.engine.controls.answered("q", true);
    let mut task = check.engine.task.take().unwrap();
    assert!(check
        .engine
        .confirmation(&mut task, Approval::Model, "Private words".into()));
    assert_eq!(check.voice.open_question().unwrap().text, None);
    check.engine.private = false;
    let mut check = Check::drive();
    check.step("a");
    let trace = check.take();
    let id = question(&trace).clone();
    check.voice.soft_hold();
    check.voice.release_soft_hold();
    assert!(check.wake().is_empty(), "both came at once, so nothing changed");
    assert!(check.answer(&id, true).iter().any(|event| event["outcome"] == "ran"));
}

#[test]
fn hands_take_over_what_voice_held_and_only_a_later_sentence_undoes_them() {
    let mut check = Check::planning();
    check.voice.pause(Holder::Voice);
    let trace = check.wake();
    assert_eq!(trace.last().unwrap()["reason"], "Paused by voice");
    let before = Instant::now();
    std::thread::sleep(Duration::from_millis(2));
    check.engine.pause_for_input();
    let trace = check.take();
    assert_eq!(kinds(&trace), ["paused"]);
    assert_eq!(trace[0]["reason"], TOUCHED_IN_VOICE);
    assert_eq!(check.voice.holder(), Some(Holder::Hands));
    assert!(!check.voice.resume(Holder::Voice, before), "said before the touch");
    assert!(!check.voice.pause(Holder::Voice) && check.wake().is_empty());
    assert!(check.voice.resume(Holder::Voice, soon()));
    let trace = check.wake();
    assert_eq!(kinds(&trace), ["resumed", "confirm"]);
    assert!(
        trace[1]["question"].as_str().unwrap().contains("Capture"),
        "a fresh look"
    );
    // The button's pause is the person's alone.
    check.send(json!({"type":"pause","task":"one"}));
    assert_eq!(kinds(&check.take()), ["paused"]);
    assert!(!check.voice.resume(Holder::Voice, soon()));
    check.send(json!({"type":"resume","task":"one"}));
    assert_eq!(kinds(&check.take()), ["resumed", "confirm"]);
}

#[test]
fn the_button_ends_the_hold_of_speaking() {
    let mut check = Check::drive();
    check.voice.soft_hold();
    check.wake();
    check.step("a");
    check.send(json!({"type":"resume","task":"one"}));
    assert_eq!(kinds(&check.take()), ["resumed", "confirm"]);
    assert_eq!(check.voice.holder(), None);
}

#[test]
fn a_model_request_waits_for_the_sentence_and_is_never_sent_twice() {
    let mut check = Check::planning();
    let token = check.engine.controls.token().clone();
    check.voice.soft_hold();
    check.wake();
    let mut task = check.engine.task.take().unwrap();
    task.waiting = None;
    // Neither a request nor a question may start.
    assert!(check.engine.plan(&mut task, Some("Clicked."), None, &token));
    assert!(
        matches!(task.deferred.as_deref(), Some(Deferred::Plan { feedback: Some(text), image: None }) if text == "Clicked.")
    );
    let read = json!({"version":1,"kind":"read","app":"Notes","view":"image"});
    task.deferred = None;
    assert!(check.engine.planned(&mut task, Ok(Turn::Action(read)), &token));
    assert!(matches!(task.deferred.as_deref(), Some(Deferred::Ask(_))) && task.waiting.is_none());
    check.engine.task = Some(task);
    assert!(check.take().is_empty());
    check.voice.release_soft_hold();
    assert_eq!(kinds(&check.wake()), ["resumed", "confirm"]);
}

#[test]
fn a_pause_while_the_model_thinks_keeps_the_task_and_asks_for_a_fresh_look() {
    for by in ["button", "touch", "voice"] {
        let mut check = Check::planning();
        let token = check.engine.controls.token().clone();
        let mut task = check.engine.task.take().unwrap();
        task.waiting = None;
        task.observation = Some(("Notes".into(), Instant::now()));
        // The control cuts the request first. Its command comes next.
        if by == "voice" {
            assert!(check.voice.pause(Holder::Voice));
        } else {
            check.engine.controls.revoke();
        }
        let late = json!({"version":1,"kind":"click","app":"Notes","x":4,"y":5});
        assert!(check.engine.planned(&mut task, Ok(Turn::Action(late)), &token));
        assert!(task.waiting.is_none() && task.observation.is_none());
        check.engine.task = Some(task);
        assert!(check.take().is_empty(), "the late reply is not shown or used");
        match by {
            "button" => check.send(json!({"type":"pause","task":"one"})),
            "touch" => check.engine.pause_for_input(),
            _ => {}
        }
        assert_eq!(kinds(&check.wake()), ["paused"], "{by}");
        check.send(json!({"type":"resume","task":"one"}));
        let trace = check.take();
        assert_eq!(kinds(&trace), ["resumed", "confirm"]);
        let task = check.engine.task.as_ref().unwrap();
        assert!(matches!(&task.waiting.as_ref().unwrap().kind,
            Approval::Operation(op) if op.data["kind"] == "read" && op.data["app"] == "Notes"));
    }
}

#[test]
fn the_time_of_a_task_stands_still_while_it_is_held() {
    let deadline = |check: &Check| match &check.engine.task.as_ref().unwrap().route {
        Route::Model(planner) => planner.deadline(),
        _ => panic!("no planner"),
    };
    let wait = Duration::from_millis(20);
    let mut check = Check::planning();
    let before = deadline(&check);
    check.send(json!({"type":"pause","task":"one"}));
    std::thread::sleep(wait);
    check.send(json!({"type":"resume","task":"one"}));
    question(&check.take());
    let resumed = deadline(&check);
    assert!(resumed >= before + wait);
    // The same while a request waits for the end of a sentence.
    let mut check = Check::planning();
    let before = deadline(&check);
    check.voice.soft_hold();
    check.wake();
    let mut task = check.engine.task.take().unwrap();
    let token = check.engine.controls.token().clone();
    assert!(check.engine.plan(&mut task, Some("Clicked."), None, &token));
    std::thread::sleep(wait);
    if let Route::Model(planner) = &mut task.route {
        planner.check_budget().unwrap();
        assert!(planner.deadline() >= before + wait);
    }
}

#[test]
fn a_cut_request_nobody_owns_ends_in_a_pause_and_never_hangs() {
    let mut check = Check::planning();
    check.engine.task.as_mut().unwrap().waiting = None;
    check.send(json!({"type":"set_live_voice","on":false}));
    let trace = check.take();
    assert_eq!(trace.last().unwrap()["reason"], INTERRUPTED);
    assert!(check.engine.task.as_ref().unwrap().paused);
}

#[test]
fn a_stop_or_withdrawal_ends_one_task_and_never_the_next() {
    for withdrawn in [false, true] {
        let mut check = Check::planning();
        assert!(if withdrawn {
            check.voice.withdraw()
        } else {
            check.voice.stop()
        });
        assert!(!check.engine.controls.free(), "nothing is admitted from here on");
        let trace = check.wake();
        assert_eq!(kinds(&trace), ["stopped"]);
        assert_eq!(trace[0]["withdrawn"] == true, withdrawn);
        assert!(check.engine.task.is_none() && !check.voice.running());
    }
    // The task ended by itself before the wake, and another one began.
    let mut check = Check::drive();
    assert!(check.voice.stop());
    let wakes: Vec<_> = check.mailbox.try_iter().collect();
    check.engine.task = None;
    check.engine.settle(false, &Arc::default());
    check.send(json!({"type":"drive","task":"two","mode":"act","text":"demo"}));
    check.take();
    for wake in wakes {
        check.engine.accept(wake.command, &wake.cancelled);
    }
    assert!(check.take().is_empty() && check.voice.running());
}

#[test]
fn a_lost_wake_still_stops_and_pauses_the_task() {
    for stop in [true, false] {
        let mut check = Check::drive();
        let _ = if stop {
            check.voice.stop()
        } else {
            check.voice.pause(Holder::Voice)
        };
        while check.mailbox.try_recv().is_ok() {}
        check.engine.settle_after_poll(false);
        assert_eq!(kinds(&check.take()), [if stop { "stopped" } else { "paused" }]);
    }
}

#[test]
fn a_spoken_change_goes_through_the_overlay_and_reports_its_fate() {
    let mut check = Check::planning();
    let heard = check.listen(false, false);
    assert!(check.voice.steerable() && check.wake().is_empty());
    let change =
        |text: &str| json!({"type":"follow_up","task":"one","text":text,"steer":true,"ui":["confirm_picture"]});
    check.send(change("Use draft B"));
    let trace = check.take();
    assert_eq!(kinds(&trace), ["steer", "confirm"]);
    assert_eq!(trace[0]["state"], "taken");
    assert!(trace[1]["question"].as_str().unwrap().contains("“Use draft B”"));
    assert_eq!(heard.fates(), [("Use draft B".to_owned(), true)]);
    // Declining to share the change ends the task. Nothing was sent.
    let trace = check.answer(question(&trace), false);
    assert_eq!(kinds(&trace), ["stopped"]);
    // A Drive has no model here that could read it.
    let mut check = Check::drive();
    let heard = check.listen(false, false);
    assert!(!check.voice.steerable());
    check.send(change("Use draft B"));
    let trace = check.take();
    assert_eq!(
        (kinds(&trace), trace[0]["state"].as_str()),
        (vec!["steer"], Some("not_taken"))
    );
    assert_eq!(heard.fates(), [("Use draft B".to_owned(), false)]);
    assert!(check.engine.task.is_some(), "and the Drive goes on");
}

#[test]
fn a_change_during_a_request_is_applied_next_and_its_yes_asks_for_a_new_look() {
    let mut check = Check::planning();
    let token = check.engine.controls.token().clone();
    let mut task = check.engine.task.take().unwrap();
    task.waiting = None;
    check.engine.controls.revoke();
    assert!(check
        .engine
        .planned(&mut task, Ok(Turn::Done("Too early".into())), &token));
    check.engine.task = Some(task);
    check.send(json!({"type":"follow_up","task":"one","text":"Use B","steer":true,"ui":["confirm_picture"]}));
    let trace = check.take();
    assert_eq!(
        kinds(&trace),
        ["steer", "confirm"],
        "the old answer never counts as done"
    );
    let trace = check.answer(question(&trace), true);
    assert_eq!(kinds(&trace), ["confirm"]);
    assert!(trace[0]["question"].as_str().unwrap().contains("Capture"));
}

#[test]
fn a_model_is_told_why_a_step_did_not_run_and_looks_again_three_times() {
    let mut check = Check::planning();
    let token = check.engine.controls.token().clone();
    let mut task = check.engine.task.take().unwrap();
    task.waiting = None;
    for _ in 0..REFUSALS {
        assert!(check.engine.not_sent(&mut task, None, EXPIRED, &token));
        assert!(task.waiting.take().is_some_and(|p| p.question.contains(EXPIRED)));
        assert_eq!(kinds(&check.take()), ["confirm"]);
    }
    assert!(!check.engine.not_sent(&mut task, None, EXPIRED, &token));
    assert_eq!(kinds(&check.take()), ["failed"]);
    // A Drive only hears that nothing ran.
    let mut check = Check::drive();
    let mut task = check.engine.task.take().unwrap();
    check.engine.fake = false;
    task.observation = Some(("Demo".into(), Instant::now()));
    assert!(check.engine.not_sent(&mut task, Some("a"), EXPIRED, &token));
    let trace = check.take();
    assert_eq!(
        (trace[0]["outcome"].as_str(), trace[0]["note"].as_str()),
        (Some("not_run"), Some(EXPIRED))
    );
    assert!(task.observation.is_none());
}

#[test]
fn the_page_cannot_forge_a_wake() {
    let check = Check::drive();
    check.voice.stop();
    check.mailbox.try_iter().for_each(drop);
    check.engine.controls.next_request();
    assert!(!wake(&json!({"dir":"command","type":WAKE})));
    assert!(!wake(&json!({"dir":"event","type":WAKE})) && wake(&json!({"type":WAKE})));
}

#[test]
fn a_spoken_resume_never_undoes_a_pause_made_after_it() {
    for by in ["button", "touch"] {
        let mut check = Check::planning();
        check.voice.pause(Holder::Voice);
        check.wake();
        // The record is free at once. Its wake is still on the way when the
        // person presses Pause or touches the mouse.
        assert!(check.voice.resume(Holder::Voice, soon()));
        if by == "button" {
            check.send(json!({"type":"pause","task":"one"}));
        } else {
            check.engine.pause_for_input();
        }
        let trace = check.wake();
        assert_eq!(kinds(&trace), ["paused"], "{by}");
        let holder = if by == "button" { Holder::Button } else { Holder::Hands };
        assert_eq!(check.voice.holder(), Some(holder));
        assert!(check.engine.task.as_ref().unwrap().paused);
        check.send(json!({"type":"resume","task":"one"}));
        assert_eq!(kinds(&check.take()), ["resumed", "confirm"]);
        assert!(check.wake().is_empty() && check.voice.holder().is_none());
    }
}

#[test]
fn a_pause_that_ends_before_the_session_looks_still_drops_the_work_it_cut() {
    for by in ["voice", "button"] {
        // A request to the model was under way.
        let mut check = Check::planning();
        let token = check.engine.controls.token().clone();
        let mut task = check.engine.task.take().unwrap();
        task.waiting = None;
        task.observation = Some(("Notes".into(), Instant::now()));
        assert!(check.voice.pause(Holder::Voice));
        if by == "voice" {
            assert!(check.voice.resume(Holder::Voice, soon()));
        }
        let late = json!({"version":1,"kind":"click","app":"Notes","x":4,"y":5});
        assert!(check.engine.planned(&mut task, Ok(Turn::Action(late)), &token));
        check.engine.task = Some(task);
        assert!(check.take().is_empty());
        if by == "button" {
            check.send(json!({"type":"resume","task":"one"}));
        }
        let trace = check.wake();
        assert_eq!(kinds(&trace), ["paused", "resumed", "confirm"], "{by}");
        assert!(trace[2]["question"].as_str().unwrap().contains("Capture"));
        assert!(!check.engine.task.as_ref().unwrap().paused && check.voice.holder().is_none());
        // A question was open. Its old yes opens nothing.
        let mut check = Check::drive();
        check.step("a");
        let trace = check.take();
        let id = question(&trace).clone();
        assert!(check.voice.pause(Holder::Voice));
        if by == "voice" {
            assert!(check.voice.resume(Holder::Voice, soon()));
        } else {
            check.send(json!({"type":"resume","task":"one"}));
        }
        let trace = check.wake();
        assert_eq!(kinds(&trace), ["step_result", "paused", "resumed", "thinking"], "{by}");
        assert_eq!(trace[0]["outcome"], "not_run");
        assert!(check.answer(&id, true).is_empty());
    }
    // Also when both wakes are lost. Then only the person goes on.
    let mut check = Check::planning();
    check.engine.task.as_mut().unwrap().waiting = None;
    assert!(check.voice.pause(Holder::Voice) && check.voice.resume(Holder::Voice, soon()));
    while check.mailbox.try_recv().is_ok() {}
    while check.engine.controls.next_request().is_some() {}
    check.engine.settle_after_poll(false);
    let trace = check.take();
    assert_eq!(
        (kinds(&trace), &trace[0]["reason"]),
        (vec!["paused"], &json!(INTERRUPTED))
    );
    check.send(json!({"type":"resume","task":"one"}));
    assert_eq!(kinds(&check.take()), ["resumed", "confirm"]);
    assert!(!check.engine.task.as_ref().unwrap().paused);
}

#[test]
fn a_task_taken_back_after_the_first_words_says_so() {
    let mut check = Check::planning();
    assert!(check.voice.soft_hold() && check.voice.withdraw());
    let trace = check.wake();
    assert_eq!((kinds(&trace), &trace[0]["withdrawn"]), (vec!["stopped"], &json!(true)));
}

#[test]
fn a_drive_that_ends_during_a_sentence_still_answers_its_waiting_step() {
    let mut check = Check::drive();
    check.voice.soft_hold();
    check.wake();
    check.step("a");
    check.send(json!({"type":"finish","task":"one","summary":"Done"}));
    assert!(check.take().is_empty() && check.engine.task.is_some());
    check.voice.release_soft_hold();
    assert_eq!(kinds(&check.wake()), ["resumed", "confirm"]);
}

#[test]
fn a_question_asked_again_repeats_no_note_and_keeps_its_warning() {
    let mut check = Check::planning();
    check.voice.soft_hold();
    check.wake();
    let mut task = check.engine.task.take().unwrap();
    task.waiting = None;
    task.cut_note = Some("One request was cut. ".into());
    assert!(check
        .engine
        .confirmation(&mut task, Approval::Model, "Ask the model again?".into()));
    check.engine.task = Some(task);
    check.voice.release_soft_hold();
    let trace = check.wake();
    question(&trace);
    assert_eq!(trace[1]["question"], "One request was cut. Ask the model again?");
    // A warning stays a warning behind the reason for a refused step.
    let mut check = Check::drive();
    let mut task = check.engine.task.take().unwrap();
    for refused in [None, Some(EXPIRED)] {
        task.refused = refused;
        let op = Operation {
            stream: None,
            id: None,
            data: json!({"version":1,"kind":"click","app":"Demo","element":1}),
            title: String::new(),
            code: String::new(),
        };
        let asked = format!("{CAUTION}Click Delete?");
        assert!(check.engine.confirmation(&mut task, Approval::Operation(op), asked));
        let trace = check.take();
        assert!(question(&trace).as_str().unwrap().starts_with("native-visual-"));
        task.waiting = None;
    }
}

#[test]
fn a_check_that_cannot_start_pauses_the_task_instead_of_waiting_for_nobody() {
    let mut check = Check::planning();
    let token = check.engine.controls.token().clone();
    let mut task = check.engine.task.take().unwrap();
    task.waiting = None;
    // The input went out, and then the counter of input could not be read.
    assert!(!input_monitor::armed() && !interrupted(&token));
    assert!(check.engine.verify_input(&mut task, "Clicked.", "Notes", &token));
    let trace = check.take();
    assert_eq!((kinds(&trace), &trace[0]["resumable"]), (vec!["paused"], &json!(true)));
    assert!(task.paused);
}

mod cases;
mod gate;
mod sentence;
