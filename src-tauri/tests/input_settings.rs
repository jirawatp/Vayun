//! Exercises the real bridge pipe with a scripted desktop. No model or desktop input.
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use vayun_lib::agent::Agent;
use vayun_lib::backend::Invocation;

#[test]
#[ignore = "requires VAYUN_TEST_BRIDGE pointing to the development or release bridge"]
fn saved_switches_reach_a_single_running_drive_task() {
    let dir = PathBuf::from(std::env::var_os("VAYUN_TEST_BRIDGE").unwrap());
    assert!(dir.is_absolute() && dir.join("openskydive_bridge/__main__.py").is_file());
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(
        move || {
            let mut child = Invocation::bridge(&dir, true, cfg!(windows));
            child
                .args
                .extend(["--confirm-all".into(), "--step-delay".into(), "0".into()]);
            child.env.push(("VAYUN_PROVIDER".into(), "demo".into()));
            child
        },
        Arc::new(move |line| tx.send(line).unwrap()),
    );
    let receive = |kind: &str| loop {
        let line = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        let event: Value = serde_json::from_str(&line).unwrap();
        match event["type"].as_str().unwrap() {
            "thinking" | "step" => continue,
            other => {
                assert_eq!(other, kind);
                break event;
            }
        }
    };
    let click = |id: &str, title: &str| {
        agent.send(
            &json!({
                "dir":"command", "type":"step", "task":"demo", "id":id, "title":title,
                "code":"computer.app('Mail').element(2).click()"
            })
            .to_string(),
        );
    };
    let skip = |question: &Value| {
        agent.send(
            &json!({
                "dir":"command", "type":"answer", "task":"demo", "id":question["id"], "allow":false
            })
            .to_string(),
        );
    };
    agent.send(r#"{"dir":"command","type":"drive","task":"demo","text":"Try settings","mode":"act"}"#);
    click("first", "Choose");
    let first = receive("confirm");
    let snapshot = include_str!("../../protocol/fixtures.jsonl")
        .lines()
        .find(|line| line.contains("\"input_settings\""))
        .unwrap();
    agent.tell_if_running(snapshot).unwrap();
    agent.restart(); // The normal refresh is deferred while this Drive task is active.
    assert!(agent.is_busy());
    skip(&first);
    assert_eq!(receive("step_result")["outcome"], "not_run");
    click("second", "Choose");
    let second = receive("step_result");
    assert_eq!(second["id"], "second");
    assert_eq!(second["outcome"], "ran");
    click("third", "Send message");
    let third = receive("confirm");
    assert_ne!(third["id"], first["id"]);
    skip(&third);
    assert_eq!(receive("step_result")["outcome"], "not_run");
    let mut strict: Value = serde_json::from_str(snapshot).unwrap();
    strict["confirm_all"] = json!(true);
    agent.tell_if_running(&strict.to_string()).unwrap();
    click("fourth", "Choose");
    skip(&receive("confirm"));
    assert_eq!(receive("step_result")["outcome"], "not_run");
    agent.send(r#"{"dir":"command","type":"finish","task":"demo","summary":"Finished"}"#);
    assert_eq!(receive("done")["steps"], 1);
    assert!(!agent.is_busy());
}
