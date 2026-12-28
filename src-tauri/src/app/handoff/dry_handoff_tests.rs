//! Synthetic admission and revocation only. No approval grants, process,
//! device access, app notes lookup, model or desktop.
use super::*;
use crate::language::Language;
use crate::model_ref::ModelRef;
use crate::settings::{TaskModel, VoiceSource};
use serde_json::json;
use std::sync::{mpsc, Arc};
use std::time::Duration;

fn saved() -> Settings {
    Settings {
        model: ModelRef::parse("ollama/offline-check").unwrap(),
        language: Language::Thai,
        mcp_enabled: true,
        ..Settings::default()
    }
}

fn start(id: &str) -> Value {
    json!({"dir":"command","type":"start","mode":"dry","task":id,"text":"Draft a plan","ui":["confirm_picture"]})
}

fn pick(profile: &Settings, cmd: &Value) -> Option<Invocation> {
    dry_handoff(Path::new("absent"), profile, cmd, true, false)
}

#[test]
fn handoff_dry_respects_rollbacks_preview_and_all_silent_profile_requirements() {
    for route in [Routing::Demo, Routing::Local, Routing::Cloud, Routing::LocalAndCloud] {
        assert!(handoff_dry_enabled(route, |_| None));
        for (name, value) in [
            ("VAYUN_NATIVE_DRIVE", "0"),
            ("VAYUN_AGENT", "classic"),
            ("VAYUN_NATIVE_HANDOFF_PREVIEW", "0"),
            ("VAYUN_NATIVE_HANDOFF_PREVIEW", "1"),
            ("VAYUN_NATIVE_HANDOFF_PREVIEW", "unknown"),
        ] {
            assert!(!handoff_dry_enabled(route, |key| (key == name).then(|| value.into())));
        }
    }
    for route in [Routing::Legacy, Routing::LocalPreview, Routing::LocalPreviewAndCloud] {
        assert!(!handoff_dry_enabled(route, |_| None));
    }
    let cmd = start("dry");
    let dir = Path::new("absent");
    assert!(dry_handoff(dir, &saved(), &cmd, false, false).is_none());
    assert!(dry_handoff(dir, &saved(), &cmd, true, true).is_none());
    for model in ["ollama/offline-check", "lmstudio/offline-check"] {
        let profile = Settings {
            model: ModelRef::parse(model).unwrap(),
            ..saved()
        };
        let launch = pick(&profile, &cmd).unwrap();
        assert!(launch.program.as_os_str().is_empty());
        assert_eq!(launch.args, ["--native-agent", "--local-dry"]);
        assert_eq!(launch.env, profile.model.env());
        assert!(crate::native_agent::visual_model(&launch).is_none());
        assert!(!crate::native_agent::supports_cloud(&launch));
        assert!(crate::native_agent::Backend::start(&launch, |_| panic!(), || {}).is_err());
    }
    for invalid in [
        Settings {
            mcp_enabled: false,
            ..saved()
        },
        Settings {
            private_mode: true,
            ..saved()
        },
        Settings {
            background_input: true,
            ..saved()
        },
        Settings {
            early_start: true,
            ..saved()
        },
        Settings {
            voice_approvals: true,
            ..saved()
        },
        Settings {
            voice_on: Some(true),
            ..saved()
        },
        Settings {
            mic_on: true,
            voice_source: Some(VoiceSource::Dictation),
            ..saved()
        },
        Settings {
            task_model: TaskModel::GeminiLive,
            ..saved()
        },
        Settings {
            pause_on_input: false,
            ..saved()
        },
        Settings {
            model: ModelRef::demo(),
            ..saved()
        },
        Settings {
            model: ModelRef::parse("ollama/test:cloud").unwrap(),
            ..saved()
        },
        Settings {
            model: ModelRef::parse("custom/local").unwrap(),
            ..saved()
        },
        Settings {
            model: ModelRef::parse("openai/model").unwrap(),
            ..saved()
        },
    ] {
        assert!(pick(&invalid, &cmd).is_none());
    }
    for (key, value) in [
        ("dir", json!("event")),
        ("type", json!("drive")),
        ("type", json!("follow_up")),
        ("mode", json!("act")),
        ("mode", json!("guide")),
        ("background", json!(true)),
        ("early", json!(true)),
        ("steer", json!(true)),
    ] {
        let mut invalid = cmd.clone();
        invalid[key] = value;
        assert!(pick(&saved(), &invalid).is_none());
    }
}

fn fixture() -> (Agent, mpsc::Receiver<Value>) {
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(
        || panic!("unexpected process"),
        Arc::new(move |line| {
            assert!(!line.contains("LOCAL_CONTEXT"));
            tx.send(serde_json::from_str(&line).unwrap()).unwrap();
        }),
    )
    .with_handoff(|cmd| pick(&saved(), cmd))
    .with_note_policy(|_| panic!("Handoff must not read saved context"))
    .with_capture_source(Arc::new(|_, _| panic!("Handoff Dry cannot capture")))
    .with_overlay(|_, _| None);
    (agent, rx)
}

fn next(rx: &mpsc::Receiver<Value>, id: &str, kind: &str) -> Value {
    let event = rx.recv_timeout(Duration::from_secs(4)).unwrap();
    assert_eq!(event["task"], id);
    assert_eq!(event["type"], kind);
    event
}

fn ask(agent: &Agent, rx: &mpsc::Receiver<Value>, id: &str) -> Value {
    let mut request = start(id);
    request["notes"] = json!({"Example":["LOCAL_CONTEXT"]});
    request["front_app"] = json!("LOCAL_CONTEXT");
    agent.send_remote(&request.to_string());
    next(rx, id, "thinking");
    assert_eq!(next(rx, id, "task_model")["model"], "ollama/offline-check");
    let event = next(rx, id, "confirm");
    let question = event["question"].as_str().unwrap();
    assert!(question.contains("MCP") && question.contains("dry run"));
    assert!(event.get("step_id").is_none() && event.get("client_form").is_none());
    assert!(agent.is_busy());
    event["id"].clone()
}

#[test]
fn dry_handoff_omits_local_context_and_requires_fresh_consent_after_stop_or_settings_change() {
    let (agent, rx) = fixture();
    let first = ask(&agent, &rx, "first");
    agent.cancel_handoff();
    next(&rx, "first", "stopped");
    let next_id = ask(&agent, &rx, "second");
    assert_ne!(first, next_id);
    agent.cancel_planner();
    next(&rx, "second", "stopped");
    let denied = ask(&agent, &rx, "denied");
    agent.send(&json!({"dir":"command","type":"answer","task":"denied","id":denied,"allow":false}).to_string());
    next(&rx, "denied", "stopped");
    agent.send(r#"{"dir":"command","type":"set_mode","mode":"dry"}"#);
    agent.send(r#"{"dir":"command","type":"follow_up","task":"denied","text":"again","ui":["confirm_picture"],"previous_request":"LOCAL_CONTEXT","previous_summary":"Stopped"}"#);
    next(&rx, "denied", "failed");
    assert!(!agent.is_busy() && rx.try_recv().is_err());
    agent.restart();
}

#[test]
fn stale_voice_and_forged_context_never_call_the_model_or_a_different_worker() {
    let (agent, rx) = fixture();
    for (key, value) in [
        ("language", json!("th")),
        ("previous_request", json!("LOCAL_CONTEXT")),
        ("ui", json!([])),
        ("remote", json!("forged")),
    ] {
        let mut invalid = start(key);
        invalid[key] = value;
        agent.send_remote(&invalid.to_string());
        next(&rx, key, "failed");
        assert!(!agent.is_busy());
    }
    ask(&agent, &rx, "prior");
    agent.restart();
    agent.send(r#"{"dir":"command","type":"stop","task":"prior"}"#);
    next(&rx, "prior", "stopped");
    agent.duplex.request();
    agent.send_remote(&start("race").to_string());
    if cfg!(not(feature = "native-runtime")) {
        assert_eq!(rx.recv_timeout(Duration::from_secs(4)).unwrap()["type"], "live_voice");
    }
    next(&rx, "race", "failed");
    // Voice has its own worker there: the refused request leaves it alone.
    assert_eq!(agent.duplex.requested_or_active(), cfg!(feature = "native-runtime"));
    assert!(!agent.is_busy());
}

#[test]
fn an_accidental_drive_selection_cannot_gain_a_dry_handoff_worker() {
    let (agent, rx) = fixture();
    let agent = agent.with_drive(|_| pick(&saved(), &start("not_a_handoff")));
    agent.send_remote(r#"{"dir":"command","type":"drive","task":"drive","mode":"dry","text":"Test"}"#);
    next(&rx, "drive", "failed");
    assert!(!agent.is_busy() && rx.try_recv().is_err());
}
