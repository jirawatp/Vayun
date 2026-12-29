//! Synthetic local Chat replies. No desktop, real model, keys or external prompts.
use super::*;
use std::cell::RefCell;
use std::io::{BufRead, Read, Write};
use std::time::Instant;

const GOAL: &str = "Export this report as a PDF";
const FOLLOW: &str = "Show the export steps again";
const SUMMARY: &str = "Previewed 3 steps. No input was sent.";

fn config() -> Invocation {
    Invocation {
        cwd: "absent".into(),
        program: Default::default(),
        args: vec!["--native-agent".into(), "--local-dry".into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    }
}

fn start(task: &str) -> Value {
    json!({"dir":"command","type":"start","task":task,"mode":"dry","text":GOAL,"ui":["confirm_picture"]})
}

fn answer(event: &Value) -> Value {
    assert_eq!(event["type"], "confirm");
    json!({"dir":"command","type":"answer","task":event["task"],"id":event["id"],"allow":true})
}

fn response(value: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop","message":{
        "role":"assistant","content":value.to_string()}}]}))
    .unwrap()
}

fn request(body: &Value) -> Value {
    assert_eq!(body["model"], "offline-check");
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    assert!(body["messages"][0]["content"]
        .as_str()
        .unwrap()
        .starts_with("Propose a dry run only."));
    parse_json(body["messages"][1]["content"].as_str().unwrap().as_bytes()).unwrap()
}

fn synthetic(body: &Value) -> Vec<u8> {
    let input = request(body);
    if input["goal"] == FOLLOW {
        assert_eq!(
            input,
            json!({"goal":FOLLOW,"recent_steps":[],"previous_turn":{"request":GOAL,"summary":SUMMARY}})
        );
    } else {
        assert_eq!(input, json!({"goal":GOAL,"recent_steps":[]}));
    }
    response(json!({"plan":[
        {"version":1,"kind":"click","app":"Notes","x":2,"y":1},
        {"version":1,"kind":"key","app":"Notes","text":"tab"},
        {"version":1,"kind":"type","app":"Notes","text":"draft words","title":"Type the first line"}
    ]}))
}

fn worker(launch: Invocation, events: &RefCell<Vec<String>>) -> session::Engine<impl Fn(String) + '_> {
    let mut engine = session::Engine::new(launch, |line| events.borrow_mut().push(line));
    engine.local_bar = Some(Arc::new(|_| false));
    engine.key_available = |_| panic!("unexpected credential lookup");
    engine.captures = Some(Arc::new(|_, _| panic!("unexpected capture")));
    engine.dry_response = Some(synthetic);
    engine
}

fn drain(events: &RefCell<Vec<String>>) -> Vec<Value> {
    events
        .take()
        .into_iter()
        .map(|line| {
            // A title says enough, and what would be typed then stays out.
            assert!(!line.contains("never-display-input") && !line.contains("draft words"));
            parse_json(line.as_bytes()).unwrap()
        })
        .collect()
}

fn validate(events: &RefCell<Vec<String>>, task: &str, stopped: bool) {
    let trace = drain(events);
    assert!(trace
        .iter()
        .all(|event| event["task"] == task && event["dir"] == "event"));
    assert_eq!(trace[0]["type"], "thinking");
    assert_eq!(trace[1]["type"], "task_model");
    assert_eq!(trace[1]["model"], "ollama/offline-check");
    assert_eq!(trace[2]["type"], "confirm");
    let question = trace[2]["question"].as_str().unwrap();
    assert_eq!(
        question.contains("previous request and summary"),
        task.starts_with("follow-")
    );
    if stopped {
        assert_eq!(trace.len(), 4);
        assert_eq!(trace[3]["type"], "stopped");
        return;
    }
    assert_eq!(trace.len(), 7);
    for (i, title) in [
        "Notes · click",
        "Notes · press “tab”",
        "Notes · type · “Type the first line”",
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
        json!({"dir":"event","task":task,"type":"done","steps":3,"summary":SUMMARY})
    );
}

fn trials(first: usize, count: usize, mut send: impl FnMut(&str), events: &RefCell<Vec<String>>) -> [Vec<u64>; 3] {
    let mut samples = [vec![], vec![], vec![]];
    for i in first..first + count {
        let task = format!("dry-{i}");
        let follow = format!("follow-{i}");
        let pending = format!("cancel-{i}");
        let select = json!({"dir":"command","type":"set_mode","mode":"dry"}).to_string();
        let next = json!({"dir":"command","type":"follow_up","task":follow,"text":FOLLOW,"ui":["confirm_picture"],
                        "previous_request":GOAL,"previous_summary":SUMMARY})
        .to_string();
        for (index, name, text) in [(0, &task, start(&task).to_string()), (1, &follow, next)] {
            let began = Instant::now();
            if index == 1 {
                send(&select);
            }
            send(&text);
            let prompt = parse_json(events.borrow().last().unwrap().as_bytes()).unwrap();
            send(&answer(&prompt).to_string());
            samples[index].push(began.elapsed().as_nanos() as u64);
            validate(events, name, false);
        }
        send(&start(&pending).to_string());
        let stop = json!({"dir":"command","type":"stop","task":pending}).to_string();
        let began = Instant::now();
        send(&stop);
        samples[2].push(began.elapsed().as_nanos() as u64);
        validate(events, &pending, true);
    }
    samples
}

fn run(mut report: impl FnMut(&str, Value), mut expect: impl FnMut(&str), warm: usize) {
    let events = RefCell::default();
    let launch = config();
    let mut monitor = input_monitor::Monitor::new(&launch);
    let mut engine = worker(launch, &events);
    let cancelled = token();
    report("READY", Value::Null);
    for (phase, first, count) in [("cold", 0, 1), ("warm", 1, warm)] {
        expect(phase);
        let [start, follow, stop] = trials(
            first,
            count,
            |line| {
                monitor.accept(
                    &mut engine,
                    Message {
                        command: parse_json(line.as_bytes()).unwrap(),
                        cancelled: cancelled.clone(),
                    },
                )
            },
            &events,
        );
        assert!(!engine.has_driver());
        report(
            "RESULT",
            json!({"phase":phase,"start_ns":start,"follow_ns":follow,"stop_ns":stop}),
        );
    }
    expect("quit");
}

pub(super) fn benchmark() {
    assert!(std::env::var_os("VAYUN_BENCH_DRY_PLAN").is_some_and(|v| v == "1"));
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
        |kind, result| {
            if kind == "READY" {
                println!("\nVAYUN_DRY_READY");
            } else {
                println!("VAYUN_DRY_RESULT {result}");
            }
            std::io::stdout().flush().unwrap();
        },
        |phase| {
            let mut line = String::new();
            reader.by_ref().take(32).read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), phase);
        },
        30,
    );
    assert!(reader.bytes().next().is_none());
    println!("VAYUN_DRY_CLOSED");
    std::io::stdout().flush().unwrap();
}

#[test]
fn three_previews_then_recap_and_stop_without_desktop() {
    run(|_, _| {}, |_| {}, 1);
}
// A mock transport cancels the active token at the instant a response arrives.
thread_local! {
    static INTERRUPT: RefCell<Option<Arc<AtomicBool>>> = const {RefCell::new(None)};
}

fn cancel_response(_: &Value) -> Vec<u8> {
    INTERRUPT.with(|slot| slot.take().unwrap().store(true, std::sync::atomic::Ordering::Release));
    response(json!({"done":"stale response"}))
}

#[test]
fn interrupted_before_sending_keeps_the_original_budget() {
    let mut planner = planner::Planner::new(&config(), GOAL).unwrap();
    assert!(planner
        .dry_fixture(None, |_| panic!("cancelled before send"), &AtomicBool::new(true))
        .is_err());
    assert!(planner.editable().is_some());
    assert!(planner.dry_fixture(None, synthetic, &AtomicBool::new(false)).is_ok());
}

#[test]
fn paused_request_repeats_disclosure_and_rechecks_saved_notes() {
    let events = RefCell::default();
    let mut engine = worker(config(), &events);
    let mut msg = start("t");
    msg["text"] = json!("Open Notes");
    msg["notes"] = json!({"Notes":["use the test folder"]});
    let current = token();
    engine.local_bar = Some(Arc::new(|_| true));
    engine.accept(msg, &current);
    let first = drain(&events).pop().unwrap();
    assert!(first["question"].as_str().unwrap().contains("1 saved app note"));
    INTERRUPT.with(|slot| slot.replace(Some(current.clone())));
    engine.dry_response = Some(cancel_response);
    engine.accept(answer(&first), &current);
    assert!(drain(&events).is_empty());
    let new = token();
    engine.accept(json!({"dir":"command","type":"pause","task":"t"}), &new);
    assert_eq!(drain(&events).last().unwrap()["type"], "paused");
    engine.accept(json!({"dir":"command","type":"resume","task":"t"}), &new);
    let second = drain(&events).pop().unwrap();
    assert_ne!(first["id"], second["id"]);
    assert!(second["question"].as_str().unwrap().contains("1 saved app note"));
    engine.local_bar = Some(Arc::new(|_| false));
    engine.dry_response = Some(|body| {
        assert!(request(body).get("app_notes").is_none());
        response(json!({"done":"No actions."}))
    });
    engine.accept(answer(&first), &new);
    assert!(drain(&events).is_empty());
    engine.accept(answer(&second), &new);
    let result = drain(&events);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["type"], "done");
    assert_eq!(result[0]["steps"], 0);
    assert!(!engine.has_driver());
}

#[test]
fn correction_discards_inflight_reply_and_asks_again_in_the_same_language_profile() {
    let out = RefCell::default();
    let mut engine = worker(reply::bind(config(), crate::language::Language::Thai).unwrap(), &out);
    let mut msg = start("t");
    msg["language"] = json!("th");
    let old = token();
    engine.accept(msg, &old);
    let first = drain(&out).pop().unwrap();
    INTERRUPT.with(|slot| slot.replace(Some(old.clone())));
    engine.dry_response = Some(cancel_response);
    engine.accept(answer(&first), &old);
    assert!(drain(&out).is_empty());
    let fresh = token();
    engine.accept(json!({"dir":"command","type":"follow_up","task":"t","text":"แก้เป็นไฟล์ภาพ","language":"th","steer":true,"ui":["confirm_picture"]}),&fresh);
    let trace = drain(&out);
    assert_eq!(trace[0]["state"], "taken");
    let prompt = trace.last().unwrap();
    assert_ne!(first["id"], prompt["id"]);
    assert!(prompt["question"].as_str().unwrap().contains("updated request"));
    engine.dry_response = Some(|body| {
        assert!(body["messages"][0]["content"].as_str().unwrap().contains("in Thai"));
        assert_eq!(
            request(body)["goal"],
            format!("{GOAL}\n\nChanged while it ran: แก้เป็นไฟล์ภาพ")
        );
        response(json!({"done":"แสดงตัวอย่าง"}))
    });
    engine.accept(answer(prompt), &fresh);
    let trace = drain(&out);
    assert_eq!(trace[0]["state"], "read");
    assert_eq!(trace[1]["summary"], "Dry run only. No input was sent.\nแสดงตัวอย่าง");
    assert!(!engine.has_driver());
}

#[test]
fn invalid_tail_refuses_every_preview_and_never_runs_an_action() {
    let events = RefCell::default();
    let mut engine = worker(config(), &events);
    engine.dry_response = Some(|_| {
        response(json!({"plan":[
            {"version":1,"kind":"click","app":"Notes","x":1,"y":1},
            {"version":1,"kind":"run","app":"Notes","text":"never-display-input"}
        ]}))
    });
    engine.accept(start("t"), &token());
    engine.accept(answer(drain(&events).last().unwrap()), &token());
    let trace = drain(&events);
    assert_eq!(trace.len(), 1);
    assert_eq!(trace[0]["type"], "failed");
    assert!(!engine.has_driver());
}

#[test]
fn settings_and_rejections_revoke_the_pending_prompt() {
    for change in [
        json!({"type":"private_mode","on":true}),
        json!({"type":"input_settings","background":true}),
        json!({"type":"input_settings","pause_on_input":false}),
        json!({"type":"answer","allow":false,"task":"t"}),
    ] {
        let events = RefCell::default();
        let mut engine = worker(config(), &events);
        engine.dry_response = Some(|_| panic!("revoked"));
        engine.accept(start("t"), &token());
        let prompt = drain(&events).pop().unwrap();
        // That is for the next task.
        engine.accept(json!({"dir":"command","type":"set_mode","mode":"act"}), &token());
        assert!(drain(&events).is_empty());
        let mut change = change;
        change["dir"] = json!("command");
        if change["type"] == "answer" {
            change["id"] = prompt["id"].clone();
        }
        let kept = change["pause_on_input"] == false;
        engine.accept(change, &token());
        let last = drain(&events).pop().unwrap();
        assert_eq!(last["type"] == "thinking", kept);
        assert!(kept || matches!(last["type"].as_str(), Some("failed" | "stopped" | "done")));
        engine.accept(answer(&prompt), &token());
        assert!(drain(&events).is_empty() && !engine.has_driver());
    }
}

#[test]
fn mcp_dry_requires_an_admitted_origin_with_no_saved_context_and_no_recap() {
    let cancel = Arc::new(AtomicBool::new(false));
    let events = RefCell::new(Vec::new());
    for bad in [
        "language",
        "notes",
        "front_app",
        "previous_request",
        "previous_summary",
        "steer",
        "early",
    ] {
        let mut engine = worker(config(), &events);
        engine.local_bar = None;
        engine.captures = None;
        engine.dry_handoff = true;
        let mut message = start("invalid");
        message[bad] = json!("untrusted");
        engine.accept(message, &cancel);
        let result = drain(&events);
        assert!(matches!(result.as_slice(), [event] if event["type"]=="failed"));
    }
    for (bar, captures, handoff) in [(true, false, true), (false, true, true), (false, false, false)] {
        let mut engine = worker(config(), &events);
        if !bar {
            engine.local_bar = None;
        }
        if !captures {
            engine.captures = None;
        }
        engine.dry_handoff = handoff;
        engine.accept(start("bad-origin"), &cancel);
        let result = drain(&events);
        assert!(matches!(result.as_slice(), [event] if event["type"]=="failed"));
    }
    let mut engine = worker(config(), &events);
    engine.local_bar = None;
    engine.captures = None;
    engine.dry_handoff = true;
    engine.accept(start("mcptest"), &cancel);
    let mut pending = drain(&events);
    let prompt = pending.pop().unwrap();
    let question = prompt["question"].as_str().unwrap();
    assert!(question.contains("MCP") && question.contains("dry run"));
    assert!(!question.contains(GOAL) && !question.contains("previous"));
    engine.accept(answer(&prompt), &cancel);
    let result = drain(&events);
    assert_eq!(
        result
            .iter()
            .filter(|e| e["type"] == "step" && e["dry"] == true)
            .count(),
        3
    );
    assert_eq!(result.last().unwrap()["summary"], SUMMARY);
    assert!(!engine.has_driver());
    engine.accept(json!({"dir":"command","type":"set_mode","mode":"dry"}), &cancel);
    engine.accept(
        json!({"dir":"command","type":"follow_up","task":"fresh","text":FOLLOW,
        "ui":["confirm_picture"],"previous_request":GOAL,"previous_summary":SUMMARY}),
        &cancel,
    );
    let result = drain(&events);
    assert!(matches!(result.as_slice(), [event] if event["type"]=="failed"));
}

#[test]
fn mcp_dry_does_not_accept_a_language_override_extra_env_or_an_unadmitted_backend() {
    assert!(super::super::Backend::start(&config(), |_| panic!(), || {}).is_err());
    for (i, mut launch) in [config(), config(), config()].into_iter().enumerate() {
        match i {
            0 => launch.args.push("--reply-language=th".into()),
            1 => launch.env.push(("UNRELATED".into(), "other".into())),
            _ => launch.args[1] = "--local-visual".into(),
        }
        assert!(super::super::Backend::start_dry_handoff(&launch, |_| panic!(), || {}).is_err());
    }
}
