//! No worker shows, reads or sends anything of a task before the conversation
//! that listens has let it begin. Every kind of worker is started for real.
use super::super::holds::{TaskNote, VoiceFeed};
use super::super::{background_drive, locator, HANDOFF_PLAN, TEXT_HANDOFF};
use super::pause_off::launch;
use super::*;
use std::sync::mpsc;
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
