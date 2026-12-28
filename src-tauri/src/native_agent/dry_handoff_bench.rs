//! Session-only MCP Dry Handoff for qa/bench_dry_plan.py --handoff.
//! The host accepts phase names only. All requests and replies are synthetic.
use super::{input_monitor, parse_json, session, Invocation, Message};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::io::{BufRead, Read, Write};
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Instant;

const GOAL: &str = "Export this report as a PDF";
const PAYLOAD: &str = "never-display-input";

fn synthetic(body: &Value) -> Vec<u8> {
    assert_eq!(body["model"], "offline-check");
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    assert!(body["messages"][0]["content"]
        .as_str()
        .unwrap()
        .starts_with("Propose a dry run only."));
    let request = parse_json(body["messages"][1]["content"].as_str().unwrap().as_bytes()).unwrap();
    // No bar recap, app notes, images or context from an earlier task.
    assert_eq!(request, json!({"goal":GOAL,"recent_steps":[]}));
    let content = json!({"plan":[
        {"version":1,"kind":"click","app":"Notes","x":2,"y":1},
        {"version":1,"kind":"key","app":"Notes","text":"tab"},
        {"version":1,"kind":"type","app":"Notes","text":PAYLOAD}
    ]});
    serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop","message":{
        "role":"assistant","content":content.to_string()}}]}))
    .unwrap()
}

fn start(task: &str) -> String {
    json!({"dir":"command","type":"start","task":task,"mode":"dry","text":GOAL,"ui":["confirm_picture"]}).to_string()
}

fn validate(events: &RefCell<Vec<String>>, task: &str, stopped: bool) {
    let trace: Vec<_> = events
        .take()
        .into_iter()
        .map(|line| {
            assert!(!line.contains(PAYLOAD));
            let event = parse_json(line.as_bytes()).unwrap();
            assert!(event["dir"] == "event" && event["task"] == task);
            event
        })
        .collect();
    assert_eq!(trace[0]["type"], "thinking");
    assert_eq!(trace[1]["type"], "task_model");
    assert_eq!(trace[1]["model"], "ollama/offline-check");
    assert_eq!(trace[2]["type"], "confirm");
    let question = trace[2]["question"].as_str().unwrap();
    assert!(question.contains("MCP") && question.contains("dry run"));
    assert!(!question.contains("previous request and summary"));
    if stopped {
        assert_eq!(trace.len(), 4);
        assert_eq!(trace[3], json!({"dir":"event","type":"stopped","task":task}));
        return;
    }
    assert_eq!(trace.len(), 7);
    for (i, title) in [
        "Preview a click",
        "Preview a key press or shortcut",
        "Preview typing in the focused field",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(
            trace[i + 3],
            json!({"dir":"event","task":task,"type":"step","n":i+1,"title":title,"dry":true})
        );
    }
    assert_eq!(
        trace[6],
        json!({"dir":"event","task":task,"type":"done","steps":3,
        "summary":"Previewed 3 steps. No input was sent."})
    );
}

fn run(mut expect: impl FnMut(&str), mut report: impl FnMut(&str, Value), warm: usize) {
    let launch = Invocation {
        cwd: "absent".into(),
        program: Default::default(),
        args: vec!["--native-agent".into(), "--local-dry".into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    };
    let events = RefCell::new(Vec::new());
    let mut monitor = input_monitor::Monitor::new(&launch);
    let mut engine = session::Engine::new(launch, |line| events.borrow_mut().push(line));
    engine.dry_handoff = true;
    engine.dry_response = Some(synthetic);
    engine.key_available = |_| panic!("unexpected credential lookup");
    engine.captures = None;
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut send = |line: &str| {
        monitor.accept(
            &mut engine,
            Message {
                command: parse_json(line.as_bytes()).unwrap(),
                cancelled: cancelled.clone(),
            },
        );
        assert!(!engine.has_driver());
    };
    report("READY", Value::Null);
    for (phase, first, count) in [("cold", 0, 1), ("warm", 1, warm)] {
        expect(phase);
        let mut starts = Vec::with_capacity(count);
        let mut stops = Vec::with_capacity(count);
        for i in first..first + count {
            let task = format!("dry-{i}");
            let request = start(&task);
            let began = Instant::now();
            send(&request);
            let prompt = parse_json(events.borrow().last().unwrap().as_bytes()).unwrap();
            assert!(prompt["type"] == "confirm" && prompt["task"] == task);
            send(&json!({"dir":"command","type":"answer","task":task,"id":prompt["id"],"allow":true}).to_string());
            starts.push(began.elapsed().as_nanos() as u64);
            validate(&events, &task, false);

            let pending = format!("cancel-{i}");
            send(&start(&pending));
            let stop = json!({"dir":"command","type":"stop","task":pending}).to_string();
            let began = Instant::now();
            send(&stop);
            stops.push(began.elapsed().as_nanos() as u64);
            validate(&events, &pending, true);
        }
        report("RESULT", json!({"phase":phase,"start_ns":starts,"stop_ns":stops}));
    }
    expect("quit");
}

#[test]
fn dry_handoff_proposes_then_stops_without_local_context() {
    run(|_| {}, |_, _| {}, 1);
}

#[test]
#[ignore = "offline MCP Dry Handoff session measurement"]
fn dry_handoff_benchmark() {
    assert!(std::env::var_os("VAYUN_BENCH_DRY_HANDOFF").is_some_and(|v| v == "1"));
    assert!(std::env::var_os("PATH").is_none() && std::env::var_os("VAYUN_TASK_POLICY").is_none());
    let cwd = std::env::current_dir().unwrap();
    for key in [
        "TEMP",
        "TMP",
        "USERPROFILE",
        "HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "VAYUN_HOME",
    ] {
        assert!(std::env::var_os(key).is_some_and(|p| p == cwd.as_os_str()));
    }
    let mut reader = std::io::stdin().lock();
    run(
        |phase| {
            let mut line = String::new();
            reader.by_ref().take(32).read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), phase);
        },
        |kind, result| {
            if kind == "READY" {
                println!("\nVAYUN_DRY_READY");
            } else {
                println!("VAYUN_DRY_RESULT {result}");
            }
            std::io::stdout().flush().unwrap();
        },
        30,
    );
    assert_eq!(reader.read(&mut [0]).unwrap(), 0);
    println!("VAYUN_DRY_CLOSED");
    std::io::stdout().flush().unwrap();
}
