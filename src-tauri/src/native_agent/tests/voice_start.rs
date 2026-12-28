//! No worker shows, reads or sends anything of a task before the conversation
//! that listens has let it begin. Every kind of worker is started for real.
use super::super::holds::{TaskNote, VoiceFeed};
use super::super::{background_drive, locator, HANDOFF_PLAN, TEXT_HANDOFF};
use super::pause_off::launch;
use super::*;
use std::sync::{mpsc, Mutex};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);
const VOICE: &str = "voice says go on";

#[test]
fn no_worker_asks_or_steps_before_the_conversation_lets_it_begin() {
    const LOCAL: Option<&str> = Some("ollama/offline-check");
    const CLOUD: Option<&str> = Some("openai/offline-check");
    for (kind, model, args, mode) in [
        ("bar", LOCAL, &["--local-visual"][..], "act"),
        ("bar", LOCAL, &["--local-visual", "--classic-bar"], "act"),
        ("bar", LOCAL, &["--local-visual", locator::PLANNER], "act"),
        ("bar", LOCAL, &["--local-act"], "act"),
        ("bar", LOCAL, &["--local-preview"], "guide"),
        ("bar", LOCAL, &["--local-dry"], "dry"),
        ("bar", LOCAL, &["--private-visual", "Notes"], "act"),
        ("bar", LOCAL, &["--private-guide", "Notes"], "guide"),
        ("bar", LOCAL, &["--private-text", "Notes"], "act"),
        ("bar", LOCAL, &[background_drive::BAR], "act"),
        ("bar", LOCAL, &[background_drive::EDITOR_BAR], "act"),
        ("bar", CLOUD, &["--cloud-bar"], "act"),
        ("bar", None, &["--fake"], "act"),
        ("dry", LOCAL, &["--local-dry"], "dry"),
        ("text", LOCAL, &[TEXT_HANDOFF], "act"),
        ("text", LOCAL, &[TEXT_HANDOFF, "Notes"], "act"),
        ("visual", LOCAL, &["--local-visual", HANDOFF_PLAN], "act"),
        ("visual", LOCAL, &[background_drive::HANDOFF], "act"),
        ("drive", None, &["--fake"], "act"),
    ] {
        let launch = launch(model, args);
        let (seen, trace) = mpsc::channel();
        let (says, out) = (seen.clone(), seen.clone());
        let emit = move |line: String| {
            let event: Value = serde_json::from_str(&line).unwrap();
            let _ = out.send(event["type"].as_str().unwrap_or_default().to_owned());
        };
        let (left, gone) = mpsc::channel();
        let exit = move || {
            let _ = left.send(());
        };
        let mut worker = match kind {
            "bar" => Backend::start_scoped(&launch, emit, exit, None, Some(Arc::new(|_| false))),
            "dry" => Backend::start_dry_handoff(&launch, emit, exit),
            "text" => Backend::start_text_handoff(&launch, emit, exit),
            "visual" => Backend::start_visual_handoff(&launch, emit, exit),
            _ => Backend::start(&launch, emit, exit),
        }
        .unwrap();
        let (tell, notes) = mpsc::sync_channel(16);
        worker.control().attach(VoiceFeed {
            send: Arc::new(move |note| tell.try_send(note).is_ok()),
            ready: Arc::new(AtomicBool::new(true)),
            answers: false,
            words: false,
        });
        let Ok(TaskNote::Worker(voice)) = notes.recv_timeout(WAIT) else {
            panic!("the worker comes first")
        };
        let command = if kind == "drive" {
            json!({"dir":"command","type":"drive","task":"one","mode":mode,"text":"demo"})
        } else {
            json!({"dir":"command","type":"start","task":"one","mode":mode,"text":"Draft A","ui":["confirm_picture"]})
        };
        worker.send(&command.to_string()).unwrap();
        if kind == "drive" {
            let step = json!({"dir":"command","type":"step","task":"one","id":"a",
                "code":"computer.app(\"Demo\").element(1).click()"});
            worker.send(&step.to_string()).unwrap();
        }
        let Ok(TaskNote::Begun { request, .. }) = notes.recv_timeout(WAIT) else {
            panic!("the task announces itself: {args:?}")
        };
        assert_eq!(request, if kind == "drive" { "" } else { "Draft A" }, "{args:?}");
        // Time enough to do it wrong.
        std::thread::sleep(Duration::from_millis(30));
        says.send(VOICE.to_owned()).unwrap();
        assert!(voice.open_gate(), "{args:?}");
        let mut order = Vec::new();
        while order.last().is_none_or(|kind| kind != "confirm" && kind != "step") {
            order.push(trace.recv_timeout(WAIT).unwrap());
        }
        order.pop();
        let brain = args.contains(&"--local-dry");
        let expected: &[&str] = if brain {
            &["thinking", "task_model", VOICE]
        } else {
            &["thinking", VOICE]
        };
        assert_eq!(order, expected, "{kind} {args:?}");
        // The worker goes away with a hold in force. Voice can do no more.
        assert!(voice.soft_hold());
        drop(worker);
        gone.recv_timeout(WAIT).unwrap();
        assert!(!voice.running() && !voice.stop() && !voice.release_soft_hold());
    }
}

/// The rest of a request that a breath split: voice hands it on as the task says that it begins.
#[test]
fn a_change_that_comes_as_the_task_begins_is_taken_and_a_stop_still_stops() {
    let launch = launch(Some("ollama/offline-check"), &["--local-visual"]);
    let stop = json!({"dir":"command","type":"stop","task":"one"});
    let change = json!({"dir":"command","type":"follow_up","task":"one","text":"Draft B","steer":true,
        "ui":["confirm_picture"]});
    for (sent, ends) in [
        (vec![change.clone()], "confirm"),
        (vec![stop.clone()], "stopped"),
        (vec![change, stop], "stopped"),
    ] {
        let worker: Arc<Mutex<Option<Backend>>> = Arc::default();
        let (out, trace) = mpsc::channel();
        let begins = worker.clone();
        let emit = move |line: String| {
            let event: Value = serde_json::from_str(&line).unwrap();
            if event["type"] == "thinking" {
                let mut worker = begins.lock().unwrap();
                for command in &sent {
                    worker.as_mut().unwrap().send(&command.to_string()).unwrap();
                }
            }
            let _ = out.send(event);
        };
        let backend = Backend::start_scoped(&launch, emit, || {}, None, Some(Arc::new(|_| false))).unwrap();
        let mut slot = worker.lock().unwrap();
        let start = json!({"dir":"command","type":"start","task":"one","mode":"act","text":"Draft A",
            "ui":["confirm_picture"]});
        slot.insert(backend).send(&start.to_string()).unwrap();
        drop(slot);
        let mut seen: Vec<Value> = Vec::new();
        let last = loop {
            let event = trace
                .recv_timeout(WAIT)
                .unwrap_or_else(|_| panic!("it ends after {seen:?}"));
            let taken = seen.iter().any(|e| e["type"] == "steer" && e["state"] == "taken");
            if event["type"] == "stopped" || (event["type"] == "confirm" && taken) {
                break event;
            }
            seen.push(event);
        };
        assert_eq!(last["type"], ends, "{seen:?}");
        if ends == "confirm" {
            assert!(last["question"].as_str().unwrap().contains("Draft B"), "{last}");
        }
        drop(worker.lock().unwrap().take());
    }
}
