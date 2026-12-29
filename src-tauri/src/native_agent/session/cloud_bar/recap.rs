//! Inspect the consent boundary without answering yes, opening a provider,
//! reading a credential, starting a desktop or looking at real user data.
use super::super::{Engine, Invocation, Planner, Route, Scrubber, Task};
use crate::native_agent;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::sync::{atomic::AtomicBool, Arc, LazyLock};

const REQUEST: &str = "Check the draft.";
const SUMMARY: &str = "The draft says \"Ready\".\nNo changes made.";
type Events = RefCell<Vec<Value>>;

fn mode() -> Value {
    json!({"dir":"command","type":"set_mode","mode":"act"})
}

fn follow() -> Value {
    json!({"dir":"command","type":"follow_up","task":"bar","text":"What changed?",
           "previous_request":REQUEST,"previous_summary":SUMMARY,"ui":["confirm_picture"]})
}

fn worker(realtime: bool, events: &Events) -> Engine<Box<dyn Fn(String) + '_>> {
    let (flag, provider, model) = if realtime {
        (
            "--realtime-bar",
            crate::brain::Brain::QwenOmni.id(),
            crate::realtime::brain::QWEN_MODEL,
        )
    } else {
        ("--cloud-bar", "openai", "chosen-model")
    };
    let config = Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: vec!["--native-agent".into(), flag.into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), provider.into()),
            ("VAYUN_MODEL".into(), model.into()),
        ],
    };
    assert!(native_agent::follow_up_model(&config).is_none());
    let mut e = Engine::new(config, |s| events.borrow_mut().push(serde_json::from_str(&s).unwrap()));
    e.scrubber = LazyLock::new(Scrubber::fixture);
    e.key_available = |_| panic!("no credential lookup");
    e.local_bar = Some(Arc::new(|_| panic!("no app notes")));
    e
}

fn finish(e: &mut Engine<impl Fn(String)>) {
    let planner = Planner::new(&e.invocation, REQUEST).unwrap();
    let mut task = Task::new("bar", "act", Route::Model(Box::new(planner)), None);
    e.done(&mut task, SUMMARY);
    assert!(e.completed.is_some());
}

#[test]
fn hosted_recap_requires_one_completed_turn_and_new_network_consent() {
    let token = Arc::new(AtomicBool::new(false));
    for realtime in [false, true] {
        let events = Events::default();
        let mut e = worker(realtime, &events);
        let name = format!("{}/{}", e.invocation.env[0].1, e.invocation.env[1].1);
        let mut stale = Value::Null;
        for _ in 0..2 {
            // The first iteration has no prior task. The second follows
            // a denial. Neither may use client-supplied history.
            e.accept(mode(), &token);
            e.accept(follow(), &token);
            assert_eq!(events.take().last().unwrap()["type"], "failed");
            finish(&mut e);
            assert_eq!(events.take()[0]["summary"], SUMMARY);
            e.accept(mode(), &token);
            e.accept(follow(), &token);
            let trace = events.take();
            assert_eq!(trace.len(), 3);
            assert_eq!(trace[0]["type"], "thinking");
            assert_eq!(trace[1]["type"], "task_model");
            let question = &trace[2];
            assert_eq!(question["type"], "confirm");
            assert!(question["id"].as_str().unwrap().starts_with("native-private-"));
            let disclosure = question["question"].as_str().unwrap();
            for part in [
                name.as_str(),
                "network",
                "previous request and summary",
                "40 paid requests",
                "typed text",
                "No screenshots or OCR",
                "separate approval",
            ] {
                assert!(disclosure.contains(part));
            }
            assert!(!disclosure.contains("draft") && !disclosure.contains("Ready"));
            assert!(e.completed.is_none() && e.desktop.is_none());
            let task = e.task.as_ref().unwrap();
            assert!(task.observation.is_none() && task.notes.is_none());
            assert!(matches!(&task.route, Route::PlannerConsent(_, Some(r))
                if r.request == REQUEST && r.summary == SUMMARY));
            let deny = |id: &Value| json!({"dir":"command","type":"answer","task":"bar","allow":false,"id":id});
            if !stale.is_null() {
                assert_ne!(stale, question["id"]);
                e.accept(deny(&stale), &token);
                assert!(events.take().is_empty());
            }
            stale = question["id"].clone();
            e.accept(deny(&stale), &token);
            assert_eq!(events.take()[0]["type"], "stopped");
            assert!(e.task.is_none());
        }
    }
}

#[test]
fn hosted_recap_rejects_tampering_stale_mode_and_intervening_commands() {
    let events = Events::default();
    let token = Arc::new(AtomicBool::new(false));
    let mut e = worker(false, &events);
    let mut reject = |before: Vec<Value>, msg: Value| {
        finish(&mut e);
        events.take();
        for command in before {
            e.accept(command, &token);
        }
        e.accept(msg, &token);
        assert_eq!(events.take().last().unwrap()["type"], "failed");
        assert!(e.completed.is_none() && e.task.is_none());
        e.accept(mode(), &token);
        e.accept(follow(), &token);
        assert_eq!(events.take().last().unwrap()["type"], "failed");
    };
    reject(vec![], follow());
    reject(vec![mode(), mode()], follow());
    reject(
        vec![mode(), json!({"dir":"command","type":"stop","task":"bar"})],
        follow(),
    );
    for (field, value) in [
        ("mode", json!("guide")),
        ("background", json!(true)),
        ("remote", json!("external")),
        ("steer", json!(true)),
    ] {
        let mut altered = mode();
        altered[field] = value;
        reject(vec![altered], follow());
    }
    for (field, value) in [
        ("previous_request", json!("A different goal")),
        ("previous_summary", json!("Ready")),
        ("task", json!("new")),
        ("notes", json!({})),
        ("language", json!("th")),
        ("steer", json!(true)),
        ("text", json!("x".repeat(16 * 1024 + 1))),
    ] {
        let mut altered = follow();
        altered[field] = value;
        reject(vec![mode()], altered);
    }
}

#[test]
fn hosted_recap_honours_the_saved_language_and_a_change_needs_a_new_paid_consent() {
    let events = Events::default();
    let token = Arc::new(AtomicBool::new(false));
    let mut e = worker(true, &events);
    e.invocation.args.push("--reply-language=th".into());
    finish(&mut e);
    let mut message = follow();
    message["language"] = json!("th");
    e.accept(mode(), &token);
    e.accept(message, &token);
    assert_eq!(events.take().last().unwrap()["type"], "confirm");
    e.accept(
        json!({"dir":"command","type":"follow_up","task":"bar","text":"Different goal",
            "steer":true,"language":"th","ui":["confirm_picture"]}),
        &token,
    );
    let trace = events.take();
    assert!(trace.iter().any(|v| v["type"] == "steer" && v["state"] == "taken"));
    let question = trace.last().unwrap()["question"].as_str().unwrap();
    for part in [
        "“Different goal”",
        "over the network",
        "paid requests",
        "previous request and summary",
        "Up to 40",
        "already made count",
    ] {
        assert!(question.contains(part), "{part}: {question}");
    }
    let task = e.task.as_ref().unwrap();
    assert!(!task.paused && task.waiting.is_some());
    assert!(matches!(&task.route, Route::PlannerConsent(goal, Some(_))
        if goal == "What changed?\n\nChanged while it ran: Different goal"));
    // Saved notes may come with a change, and the new question names them.
    let noted = json!({"dir":"command","type":"follow_up","task":"bar","text":"Use Paint",
        "steer":true,"language":"th","ui":["confirm_picture"],"notes":{"Paint":["Small brush"],"Mail":["None"]}});
    e.accept(noted, &token);
    let trace = events.take();
    assert!(trace.iter().any(|v| v["type"] == "steer" && v["state"] == "taken"));
    let question = trace.last().unwrap()["question"].as_str().unwrap();
    assert!(question.contains("“Different goal\nUse Paint”") && question.contains("Include 1 saved app note(s)"));
    // A change of the wrong shape, or for a worker without a bar, is refused.
    for (key, value) in [("language", json!("ja")), ("mode", json!("act")), ("notes", json!(["B"]))] {
        let mut bad = json!({"dir":"command","type":"follow_up","task":"bar","text":"Other",
            "steer":true,"language":"th","ui":["confirm_picture"]});
        bad[key] = value;
        e.accept(bad, &token);
        assert!(events.take().iter().any(|v| v["state"] == "not_taken"));
        assert!(e.task.as_ref().unwrap().paused);
    }
}

#[test]
fn a_follow_up_keeps_the_mode_of_the_turn_that_ended() {
    let token = Arc::new(AtomicBool::new(false));
    for (name, flag) in [
        ("guide", native_agent::hosted::GUIDE),
        ("dry", native_agent::hosted::DRY),
    ] {
        for realtime in [false, true] {
            let events = Events::default();
            let mut e = worker(realtime, &events);
            e.invocation.args.push(flag.into());
            for asked in ["act", "guide", "dry"] {
                let planner = Planner::new(&e.invocation, REQUEST).unwrap();
                let mut task = Task::new("bar", name, Route::Model(Box::new(planner)), None);
                e.done(&mut task, SUMMARY);
                events.take();
                let mut mode = mode();
                mode["mode"] = json!(asked);
                e.accept(mode, &token);
                e.accept(follow(), &token);
                let last = events.take().pop().unwrap();
                if asked != name {
                    assert_eq!(last["type"], "failed");
                    assert!(e.task.is_none() && e.completed.is_none());
                    continue;
                }
                assert_eq!(last["type"], "confirm");
                let question = last["question"].as_str().unwrap();
                assert!(question.contains("previous request and summary") && !question.contains("Ready"));
                assert!(question.contains(if name == "dry" {
                    "one dry run"
                } else {
                    "one step at a time"
                }));
                e.accept(
                    json!({"dir":"command","type":"answer","task":"bar","allow":false,"id":last["id"]}),
                    &token,
                );
                events.take();
                assert!(e.task.is_none() && e.desktop.is_none());
            }
        }
    }
}
