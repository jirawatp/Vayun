//! No driver, model, keys, microphone or system input in these admission tests.
use super::{Agent, Settings};
use crate::backend::Invocation;
use crate::model_ref::ModelRef;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::Duration;

/// The worker for steps that another agent plans, without a model of its own.
fn launch() -> Invocation {
    let saved = Settings {
        model: ModelRef::parse("ollama/unused").unwrap(),
        ..Default::default()
    };
    let mut launch = crate::native_agent::invocation(std::path::Path::new("absent"), &saved, false, false);
    launch.env.clear();
    launch
}

fn start(task: &str) -> String {
    json!({"dir":"command","type":"drive","mode":"act","text":"Offline","task":task}).to_string()
}

fn stop(agent: &Agent, task: &str, receive: &impl Fn() -> Value) {
    agent.send(&json!({"dir":"command","type":"stop","task":task}).to_string());
    assert_eq!(receive(), json!({"dir":"event","type":"stopped","task":task}));
    assert!(!agent.is_busy());
}

#[test]
fn a_stop_during_a_question_ends_the_task_and_a_new_one_can_start() {
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(Arc::new(move |line| {
        tx.send(serde_json::from_str(&line).unwrap()).unwrap()
    }))
    .with_drive(|_| Some(launch()))
    .with_capture_source(Arc::new(|_, _| panic!("unexpected capture")));
    let next = || -> Value { rx.recv_timeout(Duration::from_secs(4)).unwrap() };
    agent.restart();
    agent.send_remote(&start("first"));
    assert_eq!(next()["type"], "thinking");
    agent.send(
        &json!({"dir":"command","type":"step","task":"first","title":"Check","id":"read","code":"computer.read()"})
            .to_string(),
    );
    let pending = next();
    assert_eq!(pending["type"], "confirm");
    assert_eq!(pending["step_id"], "read");
    // Model a delayed voice request already queued before the UI showed
    // that the task was busy. It must not steal the pending read.
    agent.duplex.request();
    agent.send(r#"{"dir":"command","type":"set_live_voice","on":true}"#);
    let refused = next();
    assert_eq!(refused["type"], "live_voice");
    assert_eq!(refused["on"], false);
    assert!(refused["reason"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(!agent.duplex.requested_or_active());
    assert!(agent.is_busy());
    agent.restart();
    assert!(agent.is_busy());
    agent.send(&json!({"dir":"command","type":"stop","task":"first"}).to_string());
    let reply = next();
    assert_eq!(reply["id"], "read");
    assert_eq!(reply["outcome"], "stopped");
    assert_eq!(next()["type"], "stopped");
    assert!(!agent.is_busy());
    agent.send_remote(&start("second"));
    assert_eq!(next()["type"], "thinking");
    stop(&agent, "second", &next);
    agent.restart();
}

#[test]
fn a_refused_task_leaves_the_next_one_its_own_choice() {
    let allowed = Arc::new(AtomicBool::new(true));
    let now = allowed.clone();
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(Arc::new(move |line| {
        tx.send(serde_json::from_str(&line).unwrap()).unwrap()
    }))
    .with_drive(move |_| now.load(Ordering::SeqCst).then(launch));
    let next = || -> Value { rx.recv_timeout(Duration::from_secs(4)).unwrap() };
    for (task, allow) in [("one", true), ("two", false), ("three", true)] {
        allowed.store(allow, Ordering::SeqCst);
        agent.send_remote(&start(task));
        // No other worker can take the second one.
        if allow {
            assert_eq!(next()["type"], "thinking");
            stop(&agent, task, &next);
        } else {
            let refused = next();
            assert_eq!((&refused["type"], &refused["task"]), (&json!("failed"), &json!(task)));
            assert_eq!(refused["detail"], "nothing changed");
            assert!(!agent.is_busy());
        }
    }
    agent.restart();
}

#[test]
fn only_a_plain_request_of_another_agent_reaches_the_selector_as_one() {
    let (tx, rx) = mpsc::channel();
    let (selected, picks) = mpsc::channel();
    let agent = Agent::new(Arc::new(move |line| {
        tx.send(serde_json::from_str(&line).unwrap()).unwrap()
    }))
    .with_drive(move |plain| {
        selected.send(plain).unwrap();
        // Observe selection only. No live worker or microphone is needed.
        Some(launch())
    });
    let next = || -> Value { rx.recv_timeout(Duration::from_secs(4)).unwrap() };
    agent.send(&start("local"));
    assert!(!picks.try_recv().unwrap());
    assert_eq!(next()["type"], "thinking");
    agent.restart();
    stop(&agent, "local", &next);
    agent.duplex.request();
    agent.send_remote(&start("requested"));
    assert!(picks.try_recv().unwrap(), "voice is no part of the request");
    assert_eq!(next()["type"], "live_voice");
    assert_eq!(next()["type"], "thinking");
    stop(&agent, "requested", &next);
    agent.send_remote(&start("after"));
    assert!(picks.try_recv().unwrap());
    assert_eq!(next()["type"], "thinking");
    stop(&agent, "after", &next);
    agent.restart();
}
