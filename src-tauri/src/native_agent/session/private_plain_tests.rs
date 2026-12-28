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
    let (config, app) = match private_bar::plain(launch) {
        Some((config, app)) => (config, Some(app)),
        None => (launch.clone(), None),
    };
    let mut engine = Engine::new(config, move |line| {
        events.borrow_mut().push(serde_json::from_str(&line).unwrap())
    });
    engine.key_available = |_| panic!("a local task has no key");
    engine.local_bar = Some(Arc::new(|_| panic!("Private mode reads no notes")));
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
        for control in ["set_mode", "private_mode", "input_settings"] {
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
            // A change of the words is not taken, and needs a decision first.
            let steer = json!({"dir":"command","type":"follow_up","task":"p","text":"Open Mail","steer":true,"ui":["confirm_picture"]});
            let changed = send(&mut e, &events, steer);
            assert_eq!(changed[0]["state"], "not_taken");
            assert_eq!(changed[1]["type"], "paused");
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
            ("notes", json!({"Mail":["a"]})),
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
        let read = json!({"version":1,"kind":"read","app":APP});
        let click = json!({"version":1,"kind":"click","app":APP,"x":1,"y":2});
        assert!(e.within_scope(&read));
        assert_eq!(e.within_scope(&click), mode == "act");
        for (key, value) in [
            ("app", json!("Mail")),
            ("app", json!("สมุดจด")),
            ("view", json!("image")),
            ("full", json!(true)),
        ] {
            let mut other = read.clone();
            other[key] = value;
            assert!(!e.within_scope(&other), "{other}");
        }
        assert!(!e.within_scope(&json!({"version":1,"kind":"list_apps"})));
    }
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
        assert!(question.contains(&format!("only the selected app “{APP}”")));
        let answer = json!({"dir":"command","type":"answer","task":"p","id":ask["id"],"allow":false});
        assert_eq!(send(&mut e, &events, answer).last().unwrap()["type"], "stopped");
        // Notes never come along, and a change of Private mode ends it for good.
        let mut noted = follow_up();
        noted["notes"] = json!({"Mail":["a"]});
        send(&mut e, &events, choose.clone());
        assert_eq!(send(&mut e, &events, noted).last().unwrap()["type"], "failed");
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
    assert!(private_bar::confine(dry.clone(), APP).unwrap() == dry);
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
