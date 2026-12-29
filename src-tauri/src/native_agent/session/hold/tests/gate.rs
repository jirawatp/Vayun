//! A task that begins while a conversation listens, and what it tells it. The
//! conversation is a list of notes.
use super::*;

/// The deadline of the gate is over, whatever the clock says.
fn later() -> Instant {
    Instant::now() + Duration::from_secs(3)
}

fn start(mode: &str) -> Value {
    json!({"type":"start","task":"one","mode":mode,"text":" Draft A ","ui":["confirm_picture"]})
}

fn change(text: &str) -> Value {
    json!({"type":"follow_up","task":"one","text":text,"steer":true,"ui":["confirm_picture"]})
}

fn drive() -> Value {
    json!({"type":"drive","task":"one","mode":"act","text":"demo"})
}

/// A planner that begins while a conversation with both switches on listens.
fn begun() -> (Check, Heard) {
    let mut check = Check::new(&["--local-visual"]);
    let heard = check.listen(true, true);
    check.send(start("act"));
    assert_eq!(kinds(&check.take()), ["thinking", "task_model"]);
    (check, heard)
}

/// The same task at its first question.
fn asking() -> (Check, Heard, Value) {
    let (mut check, heard) = begun();
    assert!(check.voice.open_gate());
    let id = question(&check.wake()).clone();
    assert_eq!(heard.notes(), ["begun", "asked"]);
    (check, heard, id)
}

#[test]
fn a_task_says_thinking_and_nothing_else_until_voice_let_it_go_on() {
    let (mut check, heard) = begun();
    let Ok(TaskNote::Begun { task, request }) = heard.0.try_recv() else {
        panic!("the task announces itself")
    };
    assert_eq!((task.as_str(), request.as_str()), ("one", "Draft A"));
    // Neither a poll nor another command gets a question out of it.
    check.engine.settle_after_poll(false);
    check.engine.advance_gate(Instant::now());
    check.send(json!({"type":"answer","task":"one","id":"native-1","allow":true}));
    check.send(json!({"type":"stop","task":"other"}));
    assert!(check.take().is_empty() && heard.notes().is_empty());
    assert!(check.voice.open_gate());
    let trace = check.wake();
    assert_eq!(
        kinds(&trace),
        ["confirm"],
        "without a \"resumed\" that nobody paused for"
    );
    assert_eq!(heard.notes(), ["asked"]);
    assert!(check.engine.gate_timeout().is_none() && !check.voice.open_gate());
    // A Drive waits with its first step, a script with its first line.
    let mut check = Check::new(&["--fake"]);
    let heard = check.listen(false, false);
    check.send(drive());
    check.step("a");
    assert_eq!(kinds(&check.take()), ["thinking"]);
    let Ok(TaskNote::Begun { request, .. }) = heard.0.try_recv() else {
        panic!()
    };
    assert!(request.is_empty(), "the words of an MCP client are not the person's");
    check.voice.open_gate();
    let trace = check.wake();
    assert_eq!((kinds(&trace), &trace[0]["step_id"]), (vec!["confirm"], &json!("a")));
    let mut check = Check::new(&["--fake"]);
    let _heard = check.listen(false, false);
    check.send(start("act"));
    assert_eq!(kinds(&check.take()), ["thinking"]);
    check.voice.open_gate();
    assert_eq!(kinds(&check.wake())[0], "step");
}

#[test]
fn without_a_conversation_that_listens_a_task_starts_as_ever() {
    let mut check = Check::new(&["--local-visual"]);
    check.send(start("act"));
    assert_eq!(kinds(&check.take()), ["thinking", "task_model", "confirm"]);
    assert!(check.engine.gate_timeout().is_none());
}

#[test]
fn a_stop_or_pause_said_before_the_first_question_is_never_too_late() {
    for (say, end) in [
        ("stop", json!({"type":"stopped"})),
        ("withdraw", json!({"type":"stopped","withdrawn":true})),
        ("pause", json!({"type":"paused","reason":"Paused by voice"})),
        ("page stop", json!({"type":"stopped"})),
        ("page pause", json!({"type":"paused","reason":HOLDING})),
    ] {
        let (mut check, _heard) = begun();
        match say {
            "stop" => assert!(check.voice.stop()),
            "withdraw" => assert!(check.voice.withdraw()),
            "pause" => assert!(check.voice.pause(Holder::Voice) && check.voice.open_gate()),
            page => check.send(json!({"type":page.trim_start_matches("page "),"task":"one"})),
        }
        check.wake();
        check.voice.open_gate();
        check.wake();
        let trace: Vec<Value> = check.events.take();
        assert!(trace.is_empty(), "nothing comes after it: {say}");
        let (mut check, _heard) = begun();
        match say {
            "stop" => drop(check.voice.stop()),
            "withdraw" => drop(check.voice.withdraw()),
            "pause" => drop(check.voice.pause(Holder::Voice) && check.voice.open_gate()),
            page => check.send(json!({"type":page.trim_start_matches("page "),"task":"one"})),
        }
        let trace = check.wake();
        assert_eq!(kinds(&trace), [end["type"].as_str().unwrap()], "{say}");
        for key in ["reason", "withdrawn"] {
            assert_eq!(trace[0][key], end[key], "{say}");
        }
        if end["type"] == "stopped" {
            assert!(check.engine.task.is_none());
            continue;
        }
        check.voice.open_gate();
        check.wake();
        check.send(json!({"type":"resume","task":"one"}));
        assert_eq!(kinds(&check.take()), ["resumed", "confirm"], "{say}");
    }
}

thread_local! {
    static SAYS: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
    static VOICE: RefCell<Option<TaskControl>> = const { RefCell::new(None) };
}

// `begin` asks for the key after it told voice of the task and before it looks
// whether the task was cut. So these words fall right in between.
fn say_it_now(_: &str) -> bool {
    VOICE.with_borrow(|voice| {
        let voice = voice.as_ref().unwrap();
        match SAYS.get() {
            "stop" => voice.stop(),
            "withdraw" => voice.withdraw(),
            "pause" => voice.pause(Holder::Voice) && voice.open_gate(),
            _ => voice.pause(Holder::Voice) && voice.open_gate() && voice.resume(Holder::Voice, soon()),
        }
    })
}

#[test]
fn words_that_cut_a_task_as_it_begins_are_followed_as_they_were_meant() {
    for (say, expected) in [
        ("stop", &["thinking", "task_model", "stopped"][..]),
        ("withdraw", &["thinking", "task_model", "stopped"]),
        ("pause", &["thinking", "task_model", "paused"]),
        (
            "pause and go on",
            &["thinking", "task_model", "confirm", "paused", "resumed", "confirm"],
        ),
    ] {
        let mut check = Check::new(&["--cloud-handoff"]);
        check.engine.invocation.env = crate::model_ref::ModelRef::parse("openai/offline-check")
            .unwrap()
            .env()
            .into();
        check.engine.cloud = Some("openai");
        check.engine.local_bar = None;
        check.engine.key_available = say_it_now;
        let _heard = check.listen(false, false);
        VOICE.set(Some(check.voice.clone()));
        SAYS.set(say);
        check.send(start("act"));
        let mut trace = check.take();
        trace.extend(check.wake());
        assert_eq!(kinds(&trace), expected, "{say}: {trace:?}");
        assert_eq!(
            trace.last().unwrap()["withdrawn"] == true,
            say == "withdraw",
            "a withdrawal is told as one"
        );
        VOICE.set(None);
    }
}

#[test]
fn a_voice_that_never_answers_leaves_the_start_to_the_person() {
    let (mut check, heard) = begun();
    let wait = check.engine.gate_timeout().unwrap();
    assert!(wait <= Duration::from_secs(2) && wait > Duration::from_secs(1));
    check.engine.advance_gate(later());
    check.engine.settle_after_poll(false);
    let trace = check.take();
    assert_eq!(
        (kinds(&trace), &trace[0]["reason"]),
        (vec!["paused"], &json!(UNANSWERED))
    );
    assert_eq!(trace[0]["resumable"], true);
    // Its late answer starts nothing, and it cannot play the button.
    assert!(!check.voice.open_gate() && !check.voice.resume(Holder::Voice, soon()));
    assert!(check.wake().is_empty());
    assert_eq!(check.voice.holder(), Some(Holder::Button));
    check.send(json!({"type":"resume","task":"one"}));
    assert_eq!(kinds(&check.take()), ["resumed", "confirm"]);
    assert_eq!(heard.notes(), ["begun", "resumed", "asked"]);
    // A step that waited for it did not run, and says so once.
    let mut check = Check::new(&["--fake"]);
    let _heard = check.listen(false, false);
    check.send(drive());
    check.step("a");
    check.take();
    check.engine.advance_gate(later());
    let trace = check.take();
    assert_eq!(kinds(&trace), ["step_result", "paused"]);
    assert_eq!(trace[0]["outcome"], "not_run");
    // The person paused it meanwhile. That needs no second word.
    let (mut check, _heard) = begun();
    check.send(json!({"type":"pause","task":"one"}));
    check.take();
    check.engine.advance_gate(later());
    assert!(check.take().is_empty() && check.engine.gate_timeout().is_none());
}

#[test]
fn a_task_that_waits_for_voice_when_the_conversation_ends_is_not_left_alone() {
    for clean in [true, false] {
        let (mut check, _heard) = begun();
        check.voice.let_go(clean);
        let trace = check.wake();
        if clean {
            assert_eq!(kinds(&trace), ["confirm"]);
            continue;
        }
        assert_eq!((kinds(&trace), &trace[0]["reason"]), (vec!["paused"], &json!(LEFT)));
        check.send(json!({"type":"resume","task":"one"}));
        assert_eq!(kinds(&check.take()), ["resumed", "confirm"]);
    }
    // A hold for a sentence that nobody will finish.
    let (mut check, _heard, _) = asking();
    check.voice.pause(Holder::VoiceSoft);
    let mut check = {
        check.wake();
        check
    };
    check.voice.let_go(false);
    check.wake();
    assert!(
        !check.voice.soft_hold(),
        "the conversation that left holds nothing any more"
    );
}

// The hold of a sentence comes just before the question and goes just after.
// Its two wakes then find nothing held, and nothing else brings the question.
#[test]
fn a_hold_that_starts_and_ends_around_the_first_question_does_not_lose_it() {
    let mut check = Check::planning();
    let token = check.engine.controls.token().clone();
    let mut task = check.engine.task.take().unwrap();
    task.waiting = None;
    assert!(check.voice.soft_hold());
    let read = json!({"version":1,"kind":"read","app":"Notes","view":"image"});
    assert!(check.engine.planned(&mut task, Ok(Turn::Action(read)), &token));
    assert!(matches!(task.deferred.as_deref(), Some(Deferred::Ask(_))));
    assert!(check.voice.release_soft_hold());
    check.engine.task = Some(task);
    assert_eq!(kinds(&check.wake()), ["confirm"]);
    assert!(check.engine.task.as_ref().unwrap().deferred.is_none());
}

#[test]
fn private_mode_or_a_setting_while_the_task_waits_asks_nothing() {
    for (command, end) in [
        (json!({"type":"private_mode","on":true}), "failed"),
        (json!({"type":"input_settings","pause_on_input":true}), "paused"),
    ] {
        let (mut check, heard) = begun();
        // As the app does it: the conversation may learn nothing more first.
        check.voice.mute();
        check.send(command);
        let trace = check.take();
        assert_eq!(kinds(&trace), [end]);
        check.voice.open_gate();
        assert!(!kinds(&check.wake()).contains(&"confirm"));
        assert_eq!(heard.notes(), ["begun"]);
        assert!(!check.voice.may_leave() && check.voice.progress().is_none());
    }
    // The same with a question open: it is over, and voice hears that alone.
    let (mut check, heard, id) = asking();
    check.voice.mute();
    check.send(json!({"type":"private_mode","on":true}));
    assert_eq!(kinds(&check.take()), ["failed"]);
    assert_eq!(heard.notes(), ["-answered"]);
    assert!(check.answer(&id, true).is_empty() && check.voice.open_question().is_none());
}

#[test]
fn voice_hears_one_answer_for_each_question_and_only_a_yes_that_counted() {
    let ended = |check: &mut Check, by: &str, id: &Value| match by {
        "no" => drop(check.answer(id, false)),
        "stop" => check.send(json!({"type":"stop","task":"one"})),
        "pause" => check.send(json!({"type":"pause","task":"one"})),
        "settings" => check.send(json!({"type":"input_settings","pause_on_input":true})),
        "change" => check.send(change("Use B")),
        "refused change" => check.send(change("data:image/none")),
        "another task" => check.send(json!({"type":"start","task":"one","mode":"act","text":"x"})),
        "time" => {
            let until = Instant::now() + expiry::LIFETIME;
            check.engine.expire_approval(until);
        }
        "spoken pause" => {
            check.voice.pause(Holder::Voice);
            check.wake();
        }
        "yes in a sentence" => {
            // Voice may not answer here, so it holds the task while asking.
            check.voice.soft_hold();
            check.answer(id, true);
        }
        _ => {
            check.voice.stop();
            check.wake();
        }
    };
    for by in [
        "no",
        "stop",
        "pause",
        "settings",
        "change",
        "refused change",
        "another task",
        "time",
        "spoken pause",
        "yes in a sentence",
        "spoken stop",
    ] {
        let mut check = Check::new(&["--local-visual"]);
        let heard = check.listen(false, true);
        check.send(start("act"));
        check.voice.open_gate();
        let id = question(&check.wake()).clone();
        heard.notes();
        ended(&mut check, by, &id);
        let notes = heard.notes();
        let answers = notes.iter().filter(|note| note.ends_with("answered")).count();
        assert!(notes.contains(&"-answered") && answers == 1, "{by}: {notes:?}");
    }
    let mut check = Check::drive();
    let heard = check.listen(true, true);
    check.step("a");
    let id = question(&check.take()).clone();
    assert_eq!(heard.notes(), ["asked"]);
    check.answer(&id, true);
    check.answer(&id, true);
    assert_eq!(heard.notes(), ["answered"], "the button and voice give one answer");
}

#[test]
fn words_of_a_task_for_one_app_never_reach_voice() {
    type Close = fn(&mut Engine<Box<dyn Fn(String)>>);
    let one: [(&str, Close); 4] = [
        ("private", |engine| engine.private = true),
        ("one app", |engine| engine.one_app = Some("Notes".into())),
        ("scoped", |engine| engine.scoped_drive = true),
        ("policy", |engine| engine.invocation.args.push("--task-policy".into())),
    ];
    for (name, close) in one {
        let mut check = Check::planning();
        check.engine.controls.drop_question();
        let heard = check.listen(true, true);
        let mut task = check.engine.task.take().unwrap();
        task.waiting = None;
        close(&mut check.engine);
        check.engine.event(&task, "step", json!({"title":"Open Notes","n":1}));
        assert!(check
            .engine
            .confirmation(&mut task, Approval::Model, "Look at Notes?".into()));
        assert_eq!(heard.notes(), ["asked without words"], "{name}");
        check.engine.task = Some(task);
        check.engine.publish();
        assert_eq!(check.voice.open_question().unwrap().text, None, "{name}");
        assert!(!check.voice.may_leave() && check.voice.progress().is_none(), "{name}");
        assert!(!check.engine.controls.wants_shot(), "{name}");
    }
}

#[test]
fn voice_follows_the_steps_and_the_resume_button_of_an_open_task() {
    let mut check = Check::drive();
    let heard = check.listen(true, true);
    assert_eq!(check.voice.progress(), Some(None), "no step yet");
    check.step("a");
    let id = question(&check.take()).clone();
    let trace = check.answer(&id, true);
    let step = trace.iter().find(|event| event["type"] == "step").unwrap();
    let title = step["title"].as_str().unwrap().to_owned();
    assert_eq!(check.voice.progress(), Some(Some((1, title))));
    heard.notes();
    check.send(json!({"type":"pause","task":"one"}));
    check.send(json!({"type":"resume","task":"one"}));
    check.send(json!({"type":"resume","task":"one"}));
    assert_eq!(heard.notes(), ["resumed"], "a second press resumes nothing");
}

#[test]
fn a_change_after_the_end_or_beside_another_is_told_once_and_to_the_right_task() {
    let (mut check, heard, _) = asking();
    check.send(change("Use B"));
    check.send(change("Use C"));
    assert_eq!(
        heard.fates(),
        [("Use B".to_owned(), true), ("Use C".to_owned(), true)],
        "a spoken one and a typed one keep their order"
    );
    check.send(json!({"type":"stop","task":"one"}));
    heard.notes();
    check.take();
    check.send(change("Too late"));
    // The page gets its words back. Voice knows that the task is over.
    let trace = check.take();
    assert_eq!(
        (kinds(&trace), &trace[0]["state"]),
        (vec!["steer"], &json!("not_taken"))
    );
    assert!(heard.notes().is_empty() && check.engine.task.is_none());
}

#[cfg(windows)]
#[test]
fn only_the_image_the_model_was_given_is_kept_for_voice() {
    const PNG: &str =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
    for (shares, leaves) in [(true, true), (false, true), (true, false)] {
        let mut check = Check::planning();
        let _heard = check.listen(false, shares);
        // Its next request fails before anything is sent.
        let planner = Planner::fixture_bar_plan(&check.engine.invocation, "Notes").0;
        let task = check.engine.task.as_mut().unwrap();
        task.route = Route::Model(Box::new(planner));
        task.waiting = None;
        // Watch the input like the worker does between two steps.
        input_monitor::Monitor::new(&check.engine.invocation).timeout(&check.engine);
        assert!(input_monitor::armed());
        check.engine.scoped_drive = !leaves;
        check.engine.publish();
        assert!(check.voice.shot().is_none());
        let mut task = check.engine.task.take().unwrap();
        let token = check.engine.controls.token().clone();
        let image = WindowImage::fixture("Notes", PNG.into()).unwrap();
        assert!(!check.engine.plan(&mut task, Some("Looked."), Some(image), &token));
        let shot = check.voice.shot();
        assert_eq!(shot.is_some(), shares && leaves);
        if let Some(shot) = shot {
            assert_eq!((shot.app(), shot.png()), ("Notes", PNG));
        }
        // The next task starts without it.
        check.engine.task = None;
        check.engine.settle(false, &token);
        assert!(check.voice.shot().is_none());
    }
}

// Tasks of a single look or search never get to `begin`. They wait as well.
#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn a_search_a_watch_and_a_read_by_policy_wait_for_voice_too() {
    use crate::native_agent::{policy_worker, session::policy_read::Reads};
    const POLICY: &str = r#"{"app":"Notes","actions":["image"],"model_origin":"http://localhost:11434"}"#;
    for (kind, text) in [
        ("search", "/locate Notes | draft indicator"),
        (
            "watch",
            r#"/watch_and_click {"app":"Notes","target":"Save","max_clicks":2,"max_seconds":10}"#,
        ),
        ("policy", "summarize"),
    ] {
        for say in ["go on", "stop", "pause", "nothing"] {
            let mut check = if kind == "policy" {
                let mut check = Check::new(&["--task-policy", "Notes"]);
                let launch = &check.engine.invocation;
                let gate = policy_worker::bind(launch, std::ffi::OsStr::new(POLICY)).unwrap();
                check.engine.policy = Some(Reads::new(gate));
                check
            } else {
                Check::new(&["--local-visual"])
            };
            check.engine.locator_watch = kind == "watch";
            check.engine.locator_fixture = Some(|_, _| panic!("no capture before a yes"));
            let heard = check.listen(true, true);
            let mut command = start("act");
            command["text"] = json!(text);
            check.send(command);
            // Only the reading asks a task model.
            let first: &[&str] = if kind == "policy" {
                &["thinking", "task_model"]
            } else {
                &["thinking"]
            };
            assert_eq!(kinds(&check.take()), first, "{kind}");
            let Ok(TaskNote::Begun { request, .. }) = heard.0.try_recv() else {
                panic!("{kind}")
            };
            assert_eq!(request, text);
            assert!(!check.voice.steerable(), "a change would end this task");
            match say {
                "go on" => assert!(check.voice.open_gate()),
                "stop" => assert!(check.voice.stop()),
                "pause" => assert!(check.voice.pause(Holder::Voice) && check.voice.open_gate()),
                _ => check.engine.advance_gate(later()),
            }
            let trace = check.wake();
            let expected = match say {
                "go on" => "confirm",
                "stop" => "stopped",
                _ => "paused",
            };
            assert_eq!(kinds(&trace), [expected], "{kind} {say}");
            if expected == "paused" {
                check.send(json!({"type":"resume","task":"one"}));
                assert_eq!(kinds(&check.take()), ["resumed", "confirm"], "{kind} {say}");
            }
            assert!(check.engine.desktop.is_none());
        }
    }
}
