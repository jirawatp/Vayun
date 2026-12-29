//! Each run says which model it asks, right after "thinking" and before any question.
use super::{lists::config, *};
use crate::native_agent::{
    background_drive::BAR,
    hosted::{DRY, REALTIME_HANDOFF},
    private_bar,
};

const LOCAL: &str = "ollama/llama3.2";
const CHAT: &str = "openai/offline-check";

fn begin(mut case: Case, remote: bool, only: Option<&str>, start: Value) -> Vec<Value> {
    let engine = &mut case.engine;
    engine.local_bar = (!remote).then(|| -> crate::native_agent::NotePolicy { Arc::new(|_| false) });
    engine.dry_handoff = remote && engine.invocation.args.iter().any(|arg| arg == "--local-dry");
    engine.one_app = only.map(Into::into);
    case.send(start)
}

fn start(mode: &str) -> Value {
    json!({"type":"start","text":"Save the note","mode":mode,"ui":["confirm_picture"]})
}

#[test]
fn each_run_says_its_model_right_after_thinking() {
    for (args, model, mode, remote) in [
        (&["--local-visual"][..], LOCAL, "act", false),
        (&["--local-act"], LOCAL, "act", false),
        (&["--local-dry"], LOCAL, "dry", false),
        (&["--local-dry"], LOCAL, "dry", true),
        (&["--cloud-bar", PICTURES], CHAT, "act", false),
        (&["--cloud-bar", PICTURES, BAR], CHAT, "act", false),
        (&["--cloud-bar", GUIDE, PICTURES], CHAT, "guide", false),
        (&["--cloud-bar", DRY], CHAT, "dry", false),
        (&["--cloud-handoff", PICTURES], CHAT, "act", true),
        (&["--realtime-bar", PICTURES], "qwen-omni", "act", false),
        (&["--realtime-bar", DRY], "qwen-omni", "dry", false),
        (&[REALTIME_HANDOFF, GUIDE, PICTURES], "qwen-omni", "guide", true),
    ] {
        let trace = begin(Case::at(config(args, model), Vec::new()), remote, None, start(mode));
        let kinds: Vec<_> = trace.iter().map(|event| event["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["thinking", "task_model", "confirm"], "{args:?} {trace:?}");
        // A realtime model has a name of its own in the panel.
        let live = model == "qwen-omni";
        let brain = crate::native_agent::hosted::brain_model(crate::brain::Brain::QwenOmni);
        let shown = if live { brain } else { model };
        assert_eq!(
            trace[1],
            json!({"dir":"event","type":"task_model","task":"t","model":shown,"brain":live})
        );
    }
    let launch = private_bar::confine(config(&["--cloud-bar", PICTURES], CHAT), "Notes").unwrap();
    let (launch, app) = private_bar::picked(&launch).unwrap();
    let trace = begin(Case::at(launch, Vec::new()), false, Some(&app), start("act"));
    assert_eq!(
        (&trace[1]["model"], &trace[2]["type"]),
        (&json!(CHAT), &json!("confirm"))
    );
}

#[test]
fn no_label_without_a_model_and_none_with_a_key_or_an_address() {
    for command in [
        start("act"),
        json!({"type":"drive","text":"Save the note","mode":"act"}),
    ] {
        let mut launch = config(&["--fake"], CHAT);
        launch.env.clear();
        let trace = begin(Case::at(launch, Vec::new()), false, None, command);
        assert!(trace.iter().all(|event| event["type"] != "task_model"), "{trace:?}");
    }
    // A server of the person's own is named, and where it is stays in the question.
    let mut own = launch(
        &["--cloud-bar", PICTURES],
        "custom/chosen",
        Some("http://127.0.0.1:9/v1"),
    );
    let trace = begin(Case::at(own.clone(), Vec::new()), false, None, start("act"));
    assert_eq!(trace[1]["model"], "custom/chosen");
    assert!(trace[2]["question"].as_str().unwrap().contains("127.0.0.1"));
    let key = format!("sk-{}", "a1B2c3D4".repeat(5));
    own.env[1].1 = key.clone();
    let trace = begin(Case::at(own, Vec::new()), false, None, start("act"));
    assert!(!json!(trace).to_string().contains(&key), "{trace:?}");
    assert!(trace.iter().all(|event| event["type"] != "task_model"));
}
