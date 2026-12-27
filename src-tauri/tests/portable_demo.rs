//! Historical compatibility check for an archived Python preview. The new
//! Rust preview is exercised by portable::tests and qa/check_windows_demo.py.
#![cfg(windows)]

use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;
use vayun_lib::backend::{AgentBackend, Invocation, ProcessBackend};

#[test]
#[ignore = "requires an archived pre-Rust Windows Demo in VAYUN_LEGACY_DEMO_DIR"]
fn scripted_export_through_windows_backend() {
    let directory = PathBuf::from(std::env::var_os("VAYUN_LEGACY_DEMO_DIR").expect("set VAYUN_LEGACY_DEMO_DIR"));
    assert!(directory.is_absolute());
    assert!(directory.join("Start-Vayun-Demo.cmd").is_file());
    let bridge = directory.join("bridge");
    assert!(!bridge.join(".venv").exists());
    assert!(bridge.join("runtime/python312._pth").is_file());
    let mut invocation = Invocation::bridge(&bridge, true, true);
    invocation.args.push("--confirm-all".into());
    invocation.env.push(("VAYUN_BAR".into(), "1".into()));
    invocation.env.push(("VAYUN_PROVIDER".into(), "demo".into()));
    for allow in [false, true] {
        let (events, received) = mpsc::channel();
        let (ended, exited) = mpsc::channel();
        let mut backend = ProcessBackend::spawn(
            &invocation,
            move |line| {
                let _ = events.send(line);
            },
            move || {
                let _ = ended.send(());
            },
        )
        .unwrap();
        let start = json!({
            "dir":"command", "type":"start", "task":"demo", "mode":"act",
            "text":"ส่งออกรายงานตัวอย่าง", "language":"th"
        });
        backend.send(&start.to_string()).unwrap();
        let mut requests = Vec::new();
        let mut steps = Vec::new();
        let mut done = false;
        for _ in 0..50 {
            let line = received.recv_timeout(Duration::from_secs(30)).unwrap();
            let event: Value = serde_json::from_str(&line).unwrap();
            match event["type"].as_str().unwrap() {
                "confirm" => {
                    let id = event["id"].clone();
                    assert!(!id.is_null() && !requests.contains(&id));
                    let answer = json!({
                        "dir":"command", "type":"answer", "task":"demo", "id":id, "allow":allow
                    });
                    requests.push(id);
                    backend.send(&answer.to_string()).unwrap();
                }
                "step" => steps.push(event["title"].as_str().unwrap().to_owned()),
                "done" => {
                    assert_eq!(event["steps"], steps.len());
                    done = true;
                    break;
                }
                "failed" | "paused" => panic!("scripted preview did not complete"),
                _ => {}
            }
        }
        assert!(done);
        assert_eq!(requests.len(), 2);
        let mut expected = vec!["Reading the window"];
        if allow {
            expected.extend(["Opening the File menu", "Clicking Export"]);
        }
        expected.push("Checking the saved file");
        assert_eq!(steps, expected);
        drop(backend);
        exited.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
