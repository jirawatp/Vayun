//! No driver, model, keys, microphone or system input in these admission tests.
use super::{
    defer_dormant_drive, dormant_early_start, foreground_drive, foreground_launch, invocation_for, prepare_bridge,
    Agent, Settings,
};
use crate::backend::Invocation;
use crate::model_ref::ModelRef;
use crate::settings::{TaskModel, VoiceSource};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::Duration;

fn profile() -> Settings {
    Settings {
        model: ModelRef::parse("ollama/unused").unwrap(),
        mcp_enabled: true,
        early_start: true,
        ..Default::default()
    }
}

fn choose(settings: &Settings, silent: bool) -> Option<Invocation> {
    foreground_launch(settings, false, false, silent, || "absent".into())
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
fn only_an_idle_speech_preference_gets_a_native_foreground_worker() {
    let base = profile();
    assert!(!foreground_drive(&base, false, false));
    assert!(choose(&base, false).is_none());
    assert!(dormant_early_start(&base, false, false));
    assert!(!dormant_early_start(&base, true, false));
    assert!(!dormant_early_start(&base, false, true));
    for excluded in [
        Settings {
            model: ModelRef::demo(),
            ..base.clone()
        },
        Settings {
            mcp_enabled: false,
            ..base.clone()
        },
        Settings {
            private_mode: true,
            private_app: Some("Notes".into()),
            ..base.clone()
        },
        Settings {
            background_input: true,
            ..base.clone()
        },
        Settings {
            voice_approvals: true,
            ..base.clone()
        },
        Settings {
            voice_on: Some(true),
            ..base.clone()
        },
        Settings {
            mic_on: true,
            ..base.clone()
        },
        Settings {
            mic_on: true,
            voice_source: Some(VoiceSource::Dictation),
            ..base.clone()
        },
        Settings {
            task_model: TaskModel::GeminiLive,
            ..base.clone()
        },
    ] {
        assert!(!dormant_early_start(&excluded, false, false));
        assert!(choose(&excluded, true).is_none());
    }
    for pause_on_input in [false, true] {
        let saved = Settings {
            voice_on: Some(false),
            pause_on_input,
            voice_source: Some(VoiceSource::OpenAi),
            local_decision_model: true,
            decision_vision: true,
            ..base.clone()
        };
        let normal = Settings {
            early_start: false,
            ..saved.clone()
        };
        let launch = choose(&saved, true).unwrap();
        assert!(launch == choose(&normal, false).unwrap());
        assert!(launch.program.as_os_str().is_empty() && launch.env.is_empty());
        assert_eq!(launch.args.iter().any(|a| a == "--no-pause-on-input"), !pause_on_input);
        assert!(saved.early_start);
        let old = invocation_for(&saved, std::path::Path::new("absent"), false, true);
        assert!(old.env.iter().any(|(k, v)| k == "VAYUN_EARLY_START" && v == "1"));
    }
}

#[test]
fn idle_startup_and_stop_during_confirmation_do_not_require_python() {
    let saved = profile();
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(
        || panic!("unexpected process lookup"),
        Arc::new(move |line| tx.send(serde_json::from_str(&line).unwrap()).unwrap()),
    );
    assert!(!defer_dormant_drive(&agent, &saved, false));
    let agent = agent
        .with_drive(|silent| choose(&profile(), silent))
        .with_capture_source(Arc::new(|_, _| panic!("unexpected capture")));
    let next = || -> Value { rx.recv_timeout(Duration::from_secs(4)).unwrap() };
    agent.duplex.request();
    assert!(!defer_dormant_drive(&agent, &saved, false));
    assert!(agent.duplex.stop());
    prepare_bridge(&agent, &saved, false);
    agent.restart();
    prepare_bridge(&agent, &saved, false);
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
fn voice_changes_are_rechecked_between_tasks_without_a_settings_restart() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let settings = Arc::new(Mutex::new(profile()));
    let saved = settings.clone();
    let (tx, rx) = mpsc::channel();
    let agent = Agent::new(
        move || {
            count.fetch_add(1, Ordering::SeqCst);
            // Record an interpreter selection, substitute a synthetic backend.
            crate::native_agent::invocation(std::path::Path::new("absent"), &Settings::default(), true, false)
        },
        Arc::new(move |line| tx.send(serde_json::from_str(&line).unwrap()).unwrap()),
    )
    .with_drive(move |silent| choose(&saved.lock().unwrap(), silent));
    let next = || -> Value { rx.recv_timeout(Duration::from_secs(4)).unwrap() };
    for (task, mic, expected) in [("one", false, 0), ("two", true, 1), ("three", false, 1)] {
        settings.lock().unwrap().mic_on = mic;
        agent.send_remote(&start(task));
        // A build without the bridge has no other worker for the second one.
        if cfg!(feature = "native-runtime") {
            if mic {
                let refused = next();
                assert_eq!((&refused["type"], &refused["task"]), (&json!("failed"), &json!(task)));
                assert_eq!(refused["detail"], "nothing changed");
                assert!(!agent.is_busy());
                continue;
            }
            assert_eq!(next()["type"], "thinking");
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            stop(&agent, task, &next);
            continue;
        }
        assert_eq!(next()["type"], "thinking");
        assert_eq!(calls.load(Ordering::SeqCst), expected);
        stop(&agent, task, &next);
    }
    assert!(settings.lock().unwrap().early_start);
    agent.restart();
}

#[test]
fn stale_worker_replacement_cannot_turn_a_pending_voice_request_into_silent_drive() {
    let (tx, rx) = mpsc::channel();
    let (selected, picks) = mpsc::channel();
    let agent = Agent::new(
        || panic!("unexpected process lookup"),
        Arc::new(move |line| tx.send(serde_json::from_str(&line).unwrap()).unwrap()),
    )
    .with_drive(move |silent| {
        selected.send(silent).unwrap();
        // Observe selection only. No live worker or microphone is needed.
        choose(&profile(), true)
    });
    let next = || -> Value { rx.recv_timeout(Duration::from_secs(4)).unwrap() };
    agent.send(&start("local"));
    assert!(!picks.try_recv().unwrap());
    assert_eq!(next()["type"], "thinking");
    agent.restart();
    stop(&agent, "local", &next);
    agent.duplex.request();
    agent.send_remote(&start("requested"));
    assert!(!picks.try_recv().unwrap());
    assert_eq!(next()["type"], "live_voice");
    assert_eq!(next()["type"], "thinking");
    stop(&agent, "requested", &next);
    agent.send_remote(&start("after"));
    assert!(picks.try_recv().unwrap());
    assert_eq!(next()["type"], "thinking");
    stop(&agent, "after", &next);
    agent.restart();
}
