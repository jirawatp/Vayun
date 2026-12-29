//! Caption-only tasks and follow-ups in Private mode. Synthetic approvals
//! only: no model, driver, picture or input.
use super::*;
use crate::native_agent::{private_bar, Backend};
use std::cell::RefCell;

const APP: &str = "สมุดจด \"A\"";
type Events = RefCell<Vec<Value>>;

fn worker(flag: &str) -> Invocation {
    let plain = Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: vec!["--native-agent".into(), flag.into()],
        env: crate::model_ref::ModelRef::parse("ollama/offline-check")
            .unwrap()
            .env()
            .into(),
    };
    if flag == "--private-visual" {
        let mut visual = plain;
        visual.args.push(APP.into());
        return visual;
    }
    private_bar::confine(plain, APP).unwrap()
}

fn engine<'a>(launch: &Invocation, events: &'a Events) -> Engine<impl Fn(String) + 'a> {
    let handed_over = launch.args[1] == crate::native_agent::TEXT_HANDOFF;
    let (config, app) = match private_bar::plain(launch) {
        Some((config, app)) => (config, Some(app)),
        None => {
            let mut config = launch.clone();
            let app = handed_over.then(|| config.args.pop()).flatten();
            (config, app)
        }
    };
    let mut engine = Engine::new(config, move |line| {
        events.borrow_mut().push(serde_json::from_str(&line).unwrap())
    });
    engine.key_available = |_| panic!("a local task has no key");
    if !handed_over {
        engine.local_bar = Some(Arc::new(|_| panic!("no notes before a yes")));
    }
    engine.text_handoff = handed_over;
    engine.one_app = app;
    engine
}

fn token() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn send(e: &mut Engine<impl Fn(String)>, events: &Events, line: Value) -> Vec<Value> {
    e.accept(line, &token());
    events.take()
}

fn start(mode: &str) -> Value {
    json!({"dir":"command","type":"start","task":"p","mode":mode,"text":"What is open?","ui":["confirm_picture"]})
}

fn follow_up() -> Value {
    json!({"dir":"command","type":"follow_up","task":"p","text":"And now?","ui":["confirm_picture"],
        "previous_request":"What is open?","previous_summary":"A list."})
}

const PLAIN: [(&str, &str); 2] = [("--local-preview", "guide"), ("--local-act", "act")];

#[test]
fn a_confined_text_task_names_its_app_and_ends_on_any_change_of_scope() {
    for (flag, mode) in PLAIN {
        for control in ["private_mode", "input_settings"] {
            let launch = worker(flag);
            assert!(launch.args[1].starts_with("--private-") && launch.args[2] == APP);
            let events = Events::default();
            let mut e = engine(&launch, &events);
            let asked = send(&mut e, &events, start(mode));
            let ask = asked.last().unwrap();
            assert_eq!(ask["type"], "confirm", "{ask}");
            assert!(ask["id"].as_str().unwrap().starts_with("native-private-"));
            let question = ask["question"].as_str().unwrap();
            assert!(question.contains(&format!("selected Private app “{APP}”")));
            assert!(question.contains("app name") && question.contains("No screenshots") || mode == "guide");
            // Other words change no scope. They need a new yes, for the same app.
            let steer = json!({"dir":"command","type":"follow_up","task":"p","text":"Open Mail","steer":true,"ui":["confirm_picture"]});
            let changed = send(&mut e, &events, steer.clone());
            assert_eq!(changed[0]["state"], "taken");
            let again = changed.last().unwrap();
            let question = again["question"].as_str().unwrap();
            assert!(again["id"].as_str().unwrap().starts_with("native-private-") && again["id"] != ask["id"]);
            assert!(question.starts_with("The task now also says: “Open Mail”."));
            assert!(question.contains(&format!("Private mode: only the selected app “{APP}” is used, and its name goes along.")));
            assert!(question.contains(if mode == "act" { "No screenshots" } else { "No input" }));
            assert!(send(&mut e, &events, json!({"dir":"command","type":"set_mode","mode":"dry"})).is_empty());
            assert!(e.within_scope(&json!({"version":1,"kind":"read","app":APP,"view":"image"})));
            assert!(!e.within_scope(&json!({"version":1,"kind":"read","app":"Mail","view":"image"})));
            // The change names Mail, but only the notes of the picked app go along.
            let mut noted = steer;
            for (notes, count) in [
                (json!({"Mail":["a"]}), None),
                (json!({"Mail":["a"], APP:["b", "c"]}), Some(2)),
            ] {
                noted["notes"] = notes;
                let taken = send(&mut e, &events, noted.clone());
                assert_eq!(taken[0]["state"], "taken");
                let question = taken.last().unwrap()["question"].as_str().unwrap();
                match count {
                    Some(count) => assert!(question.contains(&format!(
                        "Include {count} saved app note(s) for the selected app “{APP}” with each call"
                    ))),
                    None => assert!(!question.contains("note(s)"), "{question}"),
                }
            }
            // One that cannot be read takes the change with it.
            noted["notes"] = json!({"Mail":["two\nlines"]});
            let refused = send(&mut e, &events, noted);
            assert_eq!(refused[0]["state"], "not_taken");
            assert_eq!(refused[1]["type"], "paused");
            let command = json!({"dir":"command","type":control,"on":false,"mode":mode,"pause_on_input":true});
            let ended = send(&mut e, &events, command);
            // An input switch may only take the open question back.
            if control != "input_settings" {
                assert_eq!(ended.last().unwrap()["type"], "failed");
                assert!(e.task.is_none());
            }
            assert!(e.task.as_ref().is_none_or(|task| task.waiting.is_none()));
            let late = json!({"dir":"command","type":"answer","task":"p","id":ask["id"],"allow":true});
            assert!(send(&mut e, &events, late).is_empty() && e.desktop.is_none());
            if control == "private_mode" {
                // This worker had one app for its whole life. It gets no other.
                assert_eq!(send(&mut e, &events, start(mode)).last().unwrap()["type"], "failed");
            }
        }
    }
}

#[test]
fn a_confined_text_task_takes_no_other_origin_mode_context_or_app() {
    for (flag, mode) in PLAIN {
        let events = Events::default();
        let mut e = engine(&worker(flag), &events);
        for (key, bad) in [
            ("type", json!("drive")),
            ("type", json!("follow_up")),
            ("mode", json!(if mode == "act" { "guide" } else { "act" })),
            ("mode", json!("dry")),
            ("background", json!(true)),
            ("notes", json!({"Mail":["two\nlines"]})),
            ("language", json!("th")),
        ] {
            let mut wrong = start(mode);
            wrong[key] = bad;
            let trace = send(&mut e, &events, wrong);
            assert_eq!(trace.last().unwrap()["type"], "failed", "{flag} {key}");
        }
        for remote in [true, false] {
            let mut e = engine(&worker(flag), &events);
            if remote {
                e.local_bar = None;
            } else {
                e.captures = Some(Arc::new(|_, _| None));
            }
            assert_eq!(send(&mut e, &events, start(mode)).last().unwrap()["type"], "failed");
        }
        let e = engine(&worker(flag), &events);
        // As the session offers it: a local picture, of which only the caption goes on.
        let read = json!({"version":1,"kind":"read","app":APP,"view":"image"});
        let click = json!({"version":1,"kind":"click","app":APP,"x":1,"y":2});
        assert!(!e.within_scope(&json!({"version":1,"kind":"read","app":APP})));
        assert!(e.within_scope(&read) && e.within_scope(&click));
        let mut viewed = click.clone();
        viewed["view"] = json!("image");
        assert!(!e.within_scope(&viewed));
        for (key, value) in [
            ("app", json!("Mail")),
            ("app", json!("สมุดจด")),
            ("view", json!("tree")),
            ("view", json!("both")),
            ("full", json!(true)),
        ] {
            let mut other = read.clone();
            other[key] = value;
            assert!(!e.within_scope(&other), "{other}");
        }
        assert!(!e.within_scope(&json!({"version":1,"kind":"list_apps"})));
    }
}

/// Answers with a read of the picked app, then with a click in it or a guide.
fn plan(body: &Value) -> Vec<u8> {
    let data: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        (&data["goal"], &data["private_app"]),
        (&json!("What is open?"), &json!(APP))
    );
    assert_eq!(data.as_object().unwrap().len(), 3);
    let rules = body["messages"][0]["content"].as_str().unwrap();
    let content = if data["recent_steps"] == json!([]) {
        json!({"action":{"version":1,"kind":"read","app":APP}})
    } else if rules.contains("Guide the user") {
        assert_eq!(data["recent_steps"][0]["feedback"], "Caption");
        json!({"app":APP,"step":{"title":"Click File"}})
    } else {
        assert_eq!(data["recent_steps"][0]["feedback"], "Caption");
        json!({"action":{"version":1,"kind":"click","app":APP,"x":3,"y":4}})
    };
    serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop",
        "message":{"role":"assistant","content":content.to_string()}}]}))
    .unwrap()
}

/// The worker of an MCP request in Private mode, as its constructor makes it.
fn handed_over() -> Invocation {
    let mut launch = worker("--local-act");
    launch.args = vec![
        "--native-agent".into(),
        crate::native_agent::TEXT_HANDOFF.into(),
        APP.into(),
    ];
    launch
}

#[test]
fn a_confined_text_task_asks_for_its_read_and_then_for_its_next_step() {
    let bar = PLAIN.map(|(flag, mode)| (Some(flag), mode));
    for (flag, mode) in bar.into_iter().chain([(None, "guide"), (None, "act")]) {
        let events = Events::default();
        let launch = flag.map_or_else(handed_over, worker);
        let mut e = engine(&launch, &events);
        e.dry_response = Some(plan);
        let mut monitor = input_monitor::Monitor::new(&worker("--local-act"));
        let flag = token();
        let mut say = |e: &mut Engine<_>, command| {
            let cancelled = flag.clone();
            monitor.accept(e, crate::native_agent::Message { command, cancelled });
            events.take().pop().unwrap()
        };
        let allow =
            |ask: &Value, allow: bool| json!({"dir":"command","type":"answer","task":"p","id":ask["id"],"allow":allow});
        let ask = say(&mut e, start(mode));
        let read = say(&mut e, allow(&ask, true));
        assert_eq!(read["type"], "confirm", "{mode}: {read}");
        assert_ne!(read["id"], ask["id"]);
        let question = read["question"].as_str().unwrap();
        assert!(question.contains(APP) && question.contains("nly a short"), "{question}");
        // Stand in for the approved read. No window is opened here.
        let mut task = e.task.take().unwrap();
        assert!(matches!(task.waiting.take().unwrap().kind, Approval::Operation(op)
            if op.data["view"] == "image" && op.data["app"] == APP && op.stream.is_none()));
        task.observation = Some((APP.to_owned(), Instant::now()));
        task.steps = 1;
        task.walk = (mode == "guide").then(Default::default);
        assert!(e.plan(&mut task, Some("Caption"), None, &flag));
        let next = events.take();
        if mode == "guide" {
            let shown = next.last().unwrap();
            assert_eq!(
                (&shown["type"], &shown["title"]),
                (&json!("guide"), &json!("Click File"))
            );
            assert!(next.iter().all(|event| event["type"] != "confirm"));
        } else {
            let click = next.last().unwrap();
            assert_eq!(click["type"], "confirm", "{click}");
            e.task = Some(task);
            assert_eq!(say(&mut e, allow(click, false))["type"], "stopped");
        }
        assert!(e.desktop.is_none());
    }
}

#[test]
fn a_private_caption_task_names_no_other_app_and_voice_hears_no_question() {
    use crate::native_agent::desktop::{Reach, Script};
    for launch in [worker("--local-act"), handed_over()] {
        let events = Events::default();
        let mut e = engine(&launch, &events);
        e.dry_response = Some(plan);
        let mut desktop = Desktop::new(std::path::Path::new("absent"));
        desktop.script = Some(Script {
            acts: [Err("The named app is not the window in front.")].into(),
            steps: [Ok(Reach::Several(vec!["Mail".into()]))].into(),
            ..Script::default()
        });
        e.desktop = Some(desktop);
        assert!(!e.words_may_leave());
        let mut monitor = input_monitor::Monitor::new(&worker("--local-act"));
        let mut say = |e: &mut Engine<_>, command| {
            monitor.accept(
                e,
                crate::native_agent::Message {
                    command,
                    cancelled: token(),
                },
            );
            events.take()
        };
        let yes = |ask: &Value| json!({"dir":"command","type":"answer","task":"p","id":ask["id"],"allow":true});
        let mut trace = say(&mut e, start("act"));
        for part in ["work only in", "Capture", "is not the window in front"] {
            let ask = trace.last().unwrap();
            let question = ask["question"].as_str().unwrap();
            assert!(question.contains(part) || launch.args.len() == 3, "{question}");
            assert!(question.contains(APP) && !question.contains("names go to") && !question.contains("program names"));
            trace = say(&mut e, yes(ask));
        }
        let end = trace.last().unwrap();
        assert_eq!(end["type"], "failed", "{end}");
        assert!(end["reason"]
            .as_str()
            .unwrap()
            .starts_with("More than one window matches"));
        assert!(!json!(trace).to_string().contains("Mail"));
        let calls = &e.desktop.as_ref().unwrap().script.as_ref().unwrap().calls;
        assert_eq!(*calls, ["read".to_owned(), format!("front {APP}")]);
    }
}

#[test]
fn a_confined_preview_shows_a_suggested_input_and_can_never_send_it() {
    let events = Events::default();
    let mut e = engine(&worker("--local-preview"), &events);
    let mut monitor = input_monitor::Monitor::new(&worker("--local-act"));
    let cancelled = token();
    let first = crate::native_agent::Message {
        command: start("guide"),
        cancelled: cancelled.clone(),
    };
    monitor.accept(&mut e, first);
    assert_eq!(events.take().last().unwrap()["type"], "confirm");
    let mut task = e.task.take().unwrap();
    (task.waiting, task.observation) = (None, Some((APP.to_owned(), Instant::now())));
    let click = json!({"version":1,"kind":"click","app":APP,"x":1,"y":2});
    assert!(!e.offer(&mut task, None, None, click.clone(), &cancelled));
    let shown = events.take();
    assert_eq!((&shown[0]["type"], shown.len()), (&json!("guide"), 2), "{shown:?}");
    assert_eq!(shown[1]["type"], "done");
    assert!(shown[1]["summary"].as_str().unwrap().contains("No input was sent"));
    assert!(task.waiting.is_none());
    let forced = Operation {
        stream: None,
        id: None,
        title: "Click".into(),
        code: action::render(&click).unwrap(),
        data: click,
    };
    assert!(!e.execute(&mut task, forced, &cancelled));
    assert_eq!(events.take().last().unwrap()["type"], "failed");
    let mut other = json!({"version":1,"kind":"click","app":"Mail","x":1,"y":2});
    let mut task = Task::new("q", "guide", Route::PlannerConsent(String::new(), None), None);
    task.observation = Some(("Mail".to_owned(), Instant::now()));
    assert!(!e.offer(&mut task, None, None, other.take(), &cancelled));
    assert_eq!(events.take().last().unwrap()["reason"], private_drive::REFUSAL);
    assert!(e.desktop.is_none());
}

#[test]
fn a_task_of_another_agent_keeps_to_the_picked_app_and_ends_on_any_change() {
    for mode in ["act", "guide"] {
        let events = Events::default();
        let asked = |e: &mut Engine<_>| send(e, &events, start(mode)).pop().unwrap();
        let mut e = engine(&handed_over(), &events);
        let ask = asked(&mut e);
        assert_eq!(ask["type"], "confirm", "{ask}");
        // A question that names the Private app stays on this computer.
        assert!(ask["id"].as_str().unwrap().starts_with("native-private-"));
        let question = ask["question"].as_str().unwrap();
        assert!(question.contains(&format!("the selected Private app “{APP}”")));
        for part in [
            "MCP task",
            "ollama/offline-check",
            "the app name",
            "No images or OCR",
            "step titles",
        ] {
            assert!(question.contains(part), "{part}: {question}");
        }
        assert!(!question.contains("Client forms"));
        let read = json!({"version":1,"kind":"read","app":APP,"view":"image"});
        let click = json!({"version":1,"kind":"click","app":APP,"x":1,"y":2});
        assert!(e.within_scope(&read) && e.within_scope(&click));
        // The mode, not the scope, holds a Guide back from input.
        let task = e.task.take().unwrap();
        assert!(!e.text_operation(&task, &click));
        e.task = Some(task);
        for other in ["Mail", "สมุดจด", ""] {
            for mut action in [read.clone(), click.clone()] {
                action["app"] = json!(other);
                assert!(!e.within_scope(&action), "{action}");
            }
        }
        let mut tree = read.clone();
        tree["view"] = json!("tree");
        assert!(!e.within_scope(&tree) && !e.within_scope(&json!({"version":1,"kind":"list_apps"})));
        for control in [
            json!({"type":"private_mode","on":false}),
            json!({"type":"private_mode","on":true}),
            json!({"type":"input_settings","pause_on_input":true,"background":true}),
        ] {
            let mut e = engine(&handed_over(), &events);
            let ask = asked(&mut e);
            assert!(send(&mut e, &events, json!({"dir":"command","type":"set_mode","mode":mode})).is_empty());
            let mut control = control;
            control["dir"] = json!("command");
            assert_eq!(send(&mut e, &events, control).last().unwrap()["type"], "failed");
            let late = json!({"dir":"command","type":"answer","task":"p","id":ask["id"],"allow":true});
            assert!(send(&mut e, &events, late).is_empty() && e.task.is_none() && e.desktop.is_none());
        }
        // Without its own origin, or with the bar's as well, it has no task.
        for both in [true, false] {
            let mut e = engine(&handed_over(), &events);
            e.text_handoff = both;
            e.local_bar = both.then(|| Arc::new(|_: &Value| false) as crate::native_agent::NotePolicy);
            assert_eq!(asked(&mut e)["type"], "failed");
        }
        let mut dry = start("dry");
        dry["text"] = json!("x");
        assert_eq!(
            send(&mut engine(&handed_over(), &events), &events, dry).pop().unwrap()["type"],
            "failed"
        );
        // It has no second turn, so nothing of the first can reach another app.
        let mut e = engine(&handed_over(), &events);
        send(&mut e, &events, json!({"dir":"command","type":"set_mode","mode":mode}));
        assert_eq!(send(&mut e, &events, follow_up()).pop().unwrap()["type"], "failed");
    }
}

#[test]
fn only_an_admitted_mcp_request_starts_the_confined_text_worker_with_one_usable_name() {
    let begin = |launch: &Invocation| Backend::start_text_handoff(launch, |_| {}, || {}).is_ok();
    let launch = handed_over();
    assert!(begin(&launch));
    assert!(Backend::start(&launch, |_| {}, || {}).is_err());
    let notes: crate::native_agent::NotePolicy = Arc::new(|_| panic!());
    assert!(Backend::start_scoped(&launch, |_| {}, || {}, None, Some(notes)).is_err());
    for name in [
        "",
        " Notes",
        "--fake",
        "--handoff-text",
        "A\u{202e}B",
        r"C:\Notes",
        "Notes\nMail",
    ] {
        let mut other = launch.clone();
        other.args[2] = name.into();
        assert!(!begin(&other), "{name}");
    }
    for extra in ["Mail", "--reply-language=th", "--no-pause-on-input"] {
        let mut other = launch.clone();
        other.args.push(extra.into());
        assert!(!begin(&other), "{extra}");
    }
    let mut hosted = launch;
    hosted.env[0].1 = "openai".into();
    assert!(!begin(&hosted));
}

fn answered(_: &Value) -> Vec<u8> {
    let done = json!({"done":"A list."}).to_string();
    serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop",
        "message":{"role":"assistant","content":done}}]}))
    .unwrap()
}

#[test]
fn a_private_turn_is_never_kept_for_another_worker() {
    use crate::native_agent::conversation::Seat;
    for (flag, mode) in PLAIN {
        let events = Events::default();
        let mut shelf = Seat::default();
        let mut e = engine(&worker(flag), &events);
        e.seat = Seat::beside(&shelf);
        e.dry_response = Some(answered);
        let mut monitor = input_monitor::Monitor::new(&worker("--local-act"));
        let mut say = |e: &mut Engine<_>, command| {
            let cancelled = token();
            monitor.accept(e, crate::native_agent::Message { command, cancelled });
            events.take().pop().unwrap()
        };
        let ask = say(&mut e, start(mode));
        let allow = json!({"dir":"command","type":"answer","task":"p","id":ask["id"],"allow":true});
        let end = say(&mut e, allow);
        assert_eq!(end["type"], "done", "{flag}: {end}");
        let mut next = follow_up();
        next["previous_summary"] = end["summary"].clone();
        assert!(shelf.take(&e.invocation, &next).is_none(), "{flag}");
        // Only the picked app keeps this worker's turns out.
        assert!(!e.converses());
        e.one_app = None;
        assert!(e.converses());
    }
}

fn recapped(body: &Value) -> Vec<u8> {
    let data: Value = serde_json::from_str(body["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        data,
        json!({"goal":"And now?","recent_steps":[],"private_app":APP,
            "previous_turn":{"request":"What is open?","summary":"A list."}})
    );
    let read = json!({"action":{"version":1,"kind":"read","app":APP}}).to_string();
    serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop",
        "message":{"role":"assistant","content":read}}]}))
    .unwrap()
}

#[test]
fn a_private_follow_up_asks_again_with_the_app_and_needs_its_mode() {
    for (flag, mode) in [
        ("--private-visual", "act"),
        ("--local-act", "act"),
        ("--local-preview", "guide"),
    ] {
        let launch = worker(flag);
        let events = Events::default();
        let mut e = engine(&launch, &events);
        assert_eq!(send(&mut e, &events, follow_up()).last().unwrap()["type"], "failed");
        let choose = json!({"dir":"command","type":"set_mode","mode":mode});
        assert!(send(&mut e, &events, choose.clone()).is_empty());
        let trace = send(&mut e, &events, follow_up());
        let ask = trace.last().unwrap();
        assert_eq!(ask["type"], "confirm", "{flag}: {ask}");
        assert!(ask["id"].as_str().unwrap().starts_with("native-private-"));
        let question = ask["question"].as_str().unwrap();
        assert!(question.contains("previous request and summary"));
        assert!(question.contains(&format!("only the selected app “{APP}”, and its name is shared")));
        let answer =
            |ask: &Value, allow: bool| json!({"dir":"command","type":"answer","task":"p","id":ask["id"],"allow":allow});
        assert_eq!(
            send(&mut e, &events, answer(ask, false)).last().unwrap()["type"],
            "stopped"
        );
        // The previous turn goes along only after this question, with the app.
        if flag != "--private-visual" {
            e.dry_response = Some(recapped);
            let mut monitor = input_monitor::Monitor::new(&worker("--local-act"));
            let mut say = |e: &mut Engine<_>, command| {
                let cancelled = token();
                monitor.accept(e, crate::native_agent::Message { command, cancelled });
                events.take().pop()
            };
            assert!(say(&mut e, choose.clone()).is_none());
            let ask = say(&mut e, follow_up()).unwrap();
            let read = say(&mut e, answer(&ask, true)).unwrap();
            assert_eq!(read["type"], "confirm", "{flag}: {read}");
            assert_eq!(say(&mut e, answer(&read, false)).unwrap()["type"], "stopped");
            e.dry_response = Some(|_| panic!("nothing was approved"));
        }
        // The app's notes come along, counted. A change of Private mode ends it for good.
        let mut noted = follow_up();
        noted["notes"] = json!({"Mail":["a"], APP:["b"]});
        send(&mut e, &events, choose.clone());
        let ask = send(&mut e, &events, noted).pop().unwrap();
        let question = ask["question"].as_str().unwrap();
        assert!(question.starts_with(&format!("Include 1 saved app note(s) for the selected app “{APP}” ")));
        assert!(question.contains("previous request and summary"));
        assert_eq!(
            send(&mut e, &events, answer(&ask, false)).last().unwrap()["type"],
            "stopped"
        );
        send(
            &mut e,
            &events,
            json!({"dir":"command","type":"private_mode","on":true}),
        );
        send(&mut e, &events, choose);
        assert_eq!(send(&mut e, &events, follow_up()).last().unwrap()["type"], "failed");
        assert!(e.desktop.is_none());
    }
}

#[test]
fn only_the_local_bar_can_start_a_confined_worker_with_one_usable_name() {
    let notes = || -> Option<crate::native_agent::NotePolicy> { Some(Arc::new(|_| panic!())) };
    let begin = |launch: &Invocation, bar| Backend::start_scoped(launch, |_| {}, || {}, None, bar).is_ok();
    for (flag, _) in PLAIN {
        let launch = worker(flag);
        assert!(begin(&launch, notes()));
        assert!(!begin(&launch, None));
        assert!(crate::native_agent::follow_up_model(&launch).is_none());
        for name in ["", " Notes", "--local-act", "A\u{202e}B", r"C:\Notes"] {
            let mut other = launch.clone();
            other.args[2] = name.into();
            assert!(private_bar::plain(&other).is_none());
            assert!(!begin(&other, notes()), "{name}");
        }
        for args in [
            vec![launch.args[1].clone()],
            vec![format!("{}={APP}", launch.args[1])],
            vec![launch.args[1].clone(), APP.into(), "--fake".into()],
        ] {
            let mut other = launch.clone();
            other.args.truncate(1);
            other.args.extend(args);
            assert!(!begin(&other, notes()), "{:?}", other.args);
        }
        let mut hosted = launch.clone();
        hosted.env[0].1 = "openai".into();
        assert!(!begin(&hosted, notes()));
    }
    let dry = Invocation {
        args: vec!["--native-agent".into(), "--local-dry".into()],
        ..worker("--local-act")
    };
    let kept = private_bar::confine(dry.clone(), APP).unwrap();
    assert_eq!(kept.args[1..], ["--local-dry", private_bar::APP, APP]);
    assert!(begin(&kept, notes()) && !begin(&kept, None));
    assert!(private_bar::confine(dry, "").is_none());
}

#[test]
fn an_act_request_reaches_the_background_worker_without_its_flag() {
    for (flag, admitted) in [
        (None, true),
        (Some(json!(false)), false),
        (Some(json!(true)), true),
        (Some(json!("yes")), false),
    ] {
        let events = Events::default();
        let mut e = engine(
            &Invocation {
                args: vec!["--native-agent".into(), background_drive::EDITOR_BAR.into()],
                ..worker("--local-act")
            },
            &events,
        );
        let mut request = start("act");
        if let Some(flag) = flag {
            request["background"] = flag;
        }
        let last = send(&mut e, &events, request).pop().unwrap();
        assert_eq!(last["type"], if admitted { "confirm" } else { "failed" });
        if admitted {
            assert!(last["question"]
                .as_str()
                .unwrap()
                .contains("work in one background window"));
        }
    }
}

/// The word right before `mark`, as in “Up to 16 requests”.
fn before<'a>(question: &'a str, mark: &str) -> Option<&'a str> {
    question.split_once(mark)?.0.rsplit(' ').next()
}

#[test]
fn a_private_question_states_the_same_limits_as_the_worker_outside_private_mode() {
    let events = Events::default();
    let ask = |launch: &Invocation| {
        let mut e = engine(launch, &events);
        let asked = send(&mut e, &events, start("act")).pop().unwrap();
        asked["question"].as_str().unwrap().to_owned()
    };
    let open = Invocation {
        args: vec!["--native-agent".into(), "--local-act".into()],
        ..worker("--local-act")
    };
    let usual = ask(&open);
    let confined = ask(&worker("--local-act"));
    let visual = ask(&worker("--private-visual"));
    for mark in [" requests", " recent actions"] {
        let limit = before(&usual, mark).unwrap();
        assert_eq!(before(&confined, mark), Some(limit));
        assert_eq!(before(&visual, mark), Some(limit));
    }
}
