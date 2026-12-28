//! No device, interpreter or model. Use only completed WebView text.
use super::*;
use crate::language::Language;
use crate::model_ref::ModelRef;
use crate::settings::{OverlayMode, TaskModel, VoiceSource};
use serde_json::json;
use std::sync::{mpsc, Arc};
use std::time::Duration;

const PENDING: &str = r#"{"dir":"command","type":"set_mode","mode":"dry"}"#;

fn saved() -> Settings {
    Settings {
        model: ModelRef::parse("ollama/offline-check").unwrap(),
        mode: OverlayMode::Dry,
        mic_on: true,
        voice_source: Some(VoiceSource::Dictation),
        ..Settings::default()
    }
}

fn request() -> Value {
    json!({"dir":"command","type":"start","mode":"dry","text":"Export this report as a PDF",
        "task":"draft","ui":["confirm_picture"]})
}

fn recap() -> Value {
    json!({"dir":"command","type":"follow_up","task":"draft","text":"Show the export steps again",
        "ui":["confirm_picture"],"previous_request":"Export this report as a PDF","previous_summary":"Stopped"})
}

fn flags() -> BarOptions<'static> {
    BarOptions {
        dry: default_dry(Routing::Demo, None, |_| None),
        preview: None,
        visual: Some(OsStr::new("1")),
        live: false,
        fake: false,
    }
}

fn pick(settings: &Settings, input: &Value, pending: Option<&str>, flags: BarOptions<'_>) -> Option<Invocation> {
    bar_selection(settings.clone(), input, pending, flags, || Some("absent".into()))
}

#[test]
fn dictated_dry_start_and_recap_use_the_same_credential_free_text_planner_as_the_dry_benchmark() {
    let settings = saved();
    let worker = pick(&settings, &request(), None, flags()).unwrap();
    assert_eq!(worker.cwd, Path::new("absent"));
    assert!(worker.program.as_os_str().is_empty());
    assert_eq!(worker.args, ["--native-agent", "--local-dry"]);
    assert_eq!(
        worker.env,
        [
            ("VAYUN_PROVIDER".to_owned(), "ollama".to_owned()),
            ("VAYUN_MODEL".to_owned(), "offline-check".to_owned())
        ]
    );
    assert_eq!(settings, saved());
    assert!(defer_dictated_dry(&settings, false, true));
    assert!(!defer_dictated_dry(&settings, true, true));
    assert!(!defer_dictated_dry(&settings, false, false));
    assert!(dry_launch(Path::new("absent"), &settings).is_none());
    assert!(pick(&settings, &recap(), Some(PENDING), flags()).as_ref() == Some(&worker));
    for provider in ["ollama/offline-check", "lmstudio/offline-check"] {
        let profile = Settings {
            model: ModelRef::parse(provider).unwrap(),
            mcp_enabled: true,
            language: Language::Thai,
            ..saved()
        };
        let mut start = request();
        let mut next = recap();
        start["language"] = json!("th");
        next["language"] = json!("th");
        let launch = pick(&profile, &start, None, flags()).unwrap();
        assert_eq!(launch.args, ["--native-agent", "--local-dry", "--reply-language=th"]);
        assert!(pick(&profile, &next, Some(PENDING), flags()).as_ref() == Some(&launch));
        assert!(pick(&profile, &request(), None, flags()).is_none());
        assert!(select(Path::new("absent"), &profile, false, Routing::LocalPreview, &start).is_none());
    }
}

#[test]
fn dictation_does_not_waive_other_mode_policy_voice_or_request_checks() {
    for invalid in [
        Settings {
            mode: OverlayMode::Act,
            ..saved()
        },
        Settings {
            mode: OverlayMode::Guide,
            ..saved()
        },
        Settings {
            mode: OverlayMode::Background,
            ..saved()
        },
        Settings {
            voice_source: None,
            ..saved()
        },
        Settings {
            voice_source: Some(VoiceSource::OpenAi),
            ..saved()
        },
        Settings {
            voice_on: Some(true),
            ..saved()
        },
        Settings {
            voice_approvals: true,
            ..saved()
        },
        Settings {
            pause_on_input: false,
            ..saved()
        },
        Settings {
            private_mode: true,
            ..saved()
        },
        Settings {
            early_start: true,
            ..saved()
        },
        Settings {
            background_input: true,
            ..saved()
        },
        Settings {
            task_model: TaskModel::GeminiLive,
            ..saved()
        },
        Settings {
            model: ModelRef::parse("openai/remote").unwrap(),
            ..saved()
        },
        Settings {
            model: ModelRef::parse("ollama/test:cloud").unwrap(),
            ..saved()
        },
    ] {
        assert!(!defer_dictated_dry(&invalid, false, true));
        assert!(pick(&invalid, &request(), None, flags()).is_none());
        assert!(pick(&invalid, &recap(), Some(PENDING), flags()).is_none());
    }
    let saved = saved();
    for options in [
        BarOptions { live: true, ..flags() },
        BarOptions { fake: true, ..flags() },
        BarOptions { dry: false, ..flags() },
        BarOptions {
            dry: false,
            preview: Some(OsStr::new("0")),
            ..flags()
        },
    ] {
        assert!(pick(&saved, &request(), None, options).is_none());
    }
    let preview = BarOptions {
        dry: false,
        preview: Some(OsStr::new("1")),
        ..flags()
    };
    assert_eq!(
        pick(&saved, &request(), None, preview).unwrap().args,
        ["--native-agent", "--local-preview"]
    );
    for (key, value) in [
        ("mode", json!("act")),
        ("mode", json!("guide")),
        ("early", json!(true)),
        ("background", json!(true)),
        ("steer", json!(true)),
        ("voice", json!(true)),
        ("ui", json!([])),
    ] {
        let mut invalid = request();
        invalid[key] = value;
        assert!(pick(&saved, &invalid, None, flags()).is_none());
    }
    for mode in [
        None,
        Some(r#"{"dir":"command","type":"set_mode","mode":"act"}"#),
        Some(r#"{"dir":"command","type":"set_mode","mode":"dry","background":true}"#),
    ] {
        assert!(pick(&saved, &recap(), mode, flags()).is_none());
    }
}

#[test]
fn a_pending_voice_request_cannot_look_like_completed_dictation_after_a_worker_restart() {
    let (tx, rx) = mpsc::channel();
    let (picked, fallback) = mpsc::channel();
    let agent = Agent::new(
        move || {
            picked.send(()).unwrap();
            crate::native_agent::invocation(Path::new("absent"), &Settings::default(), true, false)
        },
        Arc::new(move |line| tx.send(serde_json::from_str::<Value>(&line).unwrap()).unwrap()),
    )
    .with_handoff(|_| panic!("unexpected remote request"))
    .with_overlay(|cmd, pending| pick(&saved(), cmd, pending, flags()))
    .with_capture_source(Arc::new(|_, _| panic!("unexpected screen access")));
    let next = || rx.recv_timeout(Duration::from_secs(4)).unwrap();
    let start = request().to_string();
    let stop = json!({"dir":"command","type":"stop","task":"draft"}).to_string();
    agent.send(&start);
    assert_eq!(next()["type"], "thinking");
    assert_eq!(next()["type"], "task_model");
    assert_eq!(next()["type"], "confirm");
    assert!(fallback.try_recv().is_err());
    agent.restart();
    agent.send(&stop);
    assert_eq!(next()["type"], "stopped");
    agent.duplex.request();
    agent.send(&start);
    let ended = next();
    assert_eq!((&ended["type"], &ended["on"]), (&json!("live_voice"), &json!(false)));
    assert!(!agent.duplex.requested_or_active());
    if cfg!(feature = "native-runtime") {
        // No bridge can take it: voice ends first, then the Dry planner asks.
        assert_eq!(next()["type"], "thinking");
        assert_eq!(next()["type"], "task_model");
        assert_eq!(next()["type"], "confirm");
        assert!(fallback.try_recv().is_err());
        return agent.restart();
    }
    assert!(fallback.try_recv().is_ok());
    // The in-process fallback simulates two reads, each of which
    // returns to thinking, and previews the two intervening writes.
    for expected in [
        "thinking", "step", "thinking", "step", "step", "step", "thinking", "done",
    ] {
        assert_eq!(next()["type"], expected);
    }
    agent.restart();
}
