//! Text-only Act and Guide routing. Mailboxes stand in for workers. The two
//! tests with a real Rust worker stop at its first question. No approval,
//! process, model, device or desktop.
use super::*;
use crate::native_agent::TEXT_HANDOFF;

const STOP: &str = r#"{"dir":"command","type":"stop","task":"current"}"#;

fn launch(flag: &str) -> Invocation {
    Invocation {
        program: Default::default(),
        args: vec!["--native-agent".into(), flag.into()],
        cwd: "absent-test-runtime".into(),
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    }
}

fn request(task: &str, mode: &str) -> Value {
    json!({"dir":"command","type":"start","task":task,"mode":mode,"text":"Read Notes","ui":["confirm_picture"]})
}

fn recap(task: &str) -> Value {
    json!({"dir":"command","type":"follow_up","task":task,"text":"What next?","ui":["confirm_picture"],
        "previous_request":"Read Notes","previous_summary":"Ready"})
}

fn steer(task: &str) -> String {
    json!({"dir":"command","type":"follow_up","task":task,"text":"Only titles","steer":true,"ui":["confirm_picture"]})
        .to_string()
}

fn set_mode(mode: &str) -> Value {
    json!({"dir":"command","type":"set_mode","mode":mode})
}

fn end(agent: &Agent, task: &str) {
    let done = json!({"dir":"event","type":"done","task":task}).to_string();
    agent.tracker.lock().unwrap().received(&done);
}

fn install(agent: &Agent, worker: Worker, listens: bool) -> mpsc::Receiver<Value> {
    let (tx, rx) = mpsc::sync_channel(8);
    *agent.running.lock().unwrap() = Some(Running {
        backend: Box::new(Mailbox(tx)),
        worker,
        alive: Arc::new(AtomicBool::new(true)),
        listens,
    });
    rx
}

/// A bar turn admitted through dispatch, still running on a mailbox.
fn admitted(mode: &str) -> (Agent, mpsc::Receiver<Value>, mpsc::Receiver<Value>) {
    let flag = if mode == "act" {
        "--local-act"
    } else {
        "--local-preview"
    };
    let (agent, events) = test_agent(|| panic!("a text turn cannot start a process"));
    let agent = agent.with_handoff(|_| None).with_overlay(move |command, _| {
        let mut config = launch(flag);
        match command["text"].as_str() {
            Some("unsupported") => return None,
            Some("model") => config.env[1].1 = "another-model".into(),
            _ => {}
        }
        Some(config)
    });
    let commands = active(&agent, Worker::UiLocal(launch(flag)), 8);
    end(&agent, "current");
    agent.send(&request("current", mode).to_string());
    assert_eq!(commands.try_recv().unwrap(), request("current", mode));
    assert!(agent.is_busy());
    (agent, events, commands)
}

fn refused(agent: &Agent, events: &mpsc::Receiver<Value>, task: &str) {
    let event = events.try_recv().unwrap();
    assert_eq!(event["type"], "failed");
    assert_eq!(event["task"], task);
    assert!(events.try_recv().is_err());
    assert!(!agent.is_busy());
}

fn not_taken(events: &mpsc::Receiver<Value>, task: &str) {
    assert_eq!(
        events.try_recv().unwrap(),
        json!({"dir":"event","type":"steer","task":task,"state":"not_taken"})
    );
    assert!(events.try_recv().is_err());
}

fn until(events: &mpsc::Receiver<Value>, task: &str, kind: &str) -> Value {
    loop {
        let event = events.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(event["task"], task);
        if event["type"] == kind {
            return event;
        }
        assert!(
            matches!(event["type"].as_str(), Some("thinking" | "task_model")),
            "{event}"
        );
    }
}

#[test]
fn a_typed_follow_up_stays_on_the_admitted_text_worker_and_mode() {
    for mode in ["act", "guide"] {
        let (agent, events, commands) = admitted(mode);
        let generation = agent.generation.load(Ordering::SeqCst);
        let change = steer("current");
        agent.send(&change);
        assert_eq!(
            commands.try_recv().unwrap(),
            serde_json::from_str::<Value>(&change).unwrap()
        );
        // A remote change or a repeated follow-up leaves the run as it is.
        agent.send_remote(&change);
        not_taken(&events, "current");
        agent.send(&recap("current").to_string());
        assert!(agent.is_busy() && commands.try_recv().is_err());
        end(&agent, "current");
        for _ in 0..2 {
            agent.send(&set_mode(mode).to_string());
            assert!(commands.try_recv().is_err());
            agent.send(&recap("current").to_string());
            assert_eq!(commands.try_recv().unwrap(), set_mode(mode));
            assert_eq!(commands.try_recv().unwrap(), recap("current"));
            assert!(agent.is_busy());
            end(&agent, "current");
        }
        assert!(events.try_recv().is_err() && commands.try_recv().is_err());
        assert_eq!(agent.generation.load(Ordering::SeqCst), generation);
    }
}

#[test]
fn a_text_turn_refuses_other_modes_senders_models_tasks_and_malformed_lines() {
    for (mode, other) in [("act", "guide"), ("guide", "act")] {
        let (agent, events, commands) = admitted(mode);
        end(&agent, "current");
        let valid = set_mode(mode).to_string();
        let follow = recap("current").to_string();
        let mut background = set_mode(mode);
        background["background"] = json!(true);
        let mut extra = set_mode(mode);
        extra["extra"] = json!(true);
        let mut event = set_mode(mode);
        event["dir"] = json!("event");
        for line in [
            set_mode(other).to_string(),
            set_mode("dry").to_string(),
            background.to_string(),
            extra.to_string(),
            event.to_string(),
            format!(r#"{{"dir":"command","type":"set_mode","mode":"{other}","mode":"{mode}"}}"#),
        ] {
            agent.send(&valid); // An earlier choice must not outlive a bad one.
            agent.send(&line);
            agent.send(&follow);
            refused(&agent, &events, "current");
        }
        agent.send(&follow);
        refused(&agent, &events, "current");
        agent.send_remote(&valid);
        agent.send(&follow);
        refused(&agent, &events, "current");
        agent.send(&valid);
        agent.send_remote(&follow);
        refused(&agent, &events, "current");
        for (key, value) in [
            ("task", json!("other")),
            ("text", json!("model")),
            ("text", json!("unsupported")),
            ("background", json!(true)),
        ] {
            let mut changed = recap("current");
            changed[key] = value;
            agent.send(&valid);
            agent.send(&changed.to_string());
            refused(&agent, &events, changed["task"].as_str().unwrap());
        }
        // Nobody is there who could say the rest of this sentence.
        let mut half = recap("current");
        half["early"] = json!(true);
        agent.send(&valid);
        agent.send(&half.to_string());
        if cfg!(all(windows, feature = "native-runtime")) {
            let event = events.try_recv().unwrap();
            assert_eq!((&event["type"], &event["withdrawn"]), (&json!("stopped"), &json!(true)));
            assert!(events.try_recv().is_err() && !agent.is_busy());
        } else {
            refused(&agent, &events, "current");
        }
        agent.send(&valid);
        agent.send(&follow.replacen('{', r#"{"task":"old","#, 1));
        refused(&agent, &events, "current");
        agent.send(&valid);
        agent.send(&steer("current"));
        not_taken(&events, "current");
        agent.send(&follow); // The late change consumed the mode.
        refused(&agent, &events, "current");
        assert!(commands.try_recv().is_err());
        // None of these refusals ended the turn itself.
        agent.send(&valid);
        agent.send(&follow);
        assert_eq!(commands.try_recv().unwrap(), set_mode(mode));
        assert_eq!(commands.try_recv().unwrap(), recap("current"));
    }
}

#[test]
fn a_settings_change_ends_a_text_turn_even_if_it_is_undone() {
    for mode in ["act", "guide"] {
        for busy in [false, true] {
            let (agent, events, commands) = admitted(mode);
            if !busy {
                end(&agent, "current");
                agent.send(&set_mode(mode).to_string());
            }
            agent.cancel_cloud();
            agent.cancel_handoff();
            assert!(commands.try_recv().is_err()); // These settings belong to other workers.
            agent.cancel_planner();
            agent.cancel_planner();
            if busy {
                assert_eq!(
                    commands.try_recv().unwrap(),
                    serde_json::from_str::<Value>(STOP).unwrap()
                );
                agent.send(&steer("current"));
                not_taken(&events, "current");
                assert!(agent.is_busy());
                end(&agent, "current");
            }
            // The selector and the live worker are identical again.
            agent.send(&set_mode(mode).to_string());
            agent.send(&recap("current").to_string());
            refused(&agent, &events, "current");
            assert!(commands.try_recv().is_err());
            agent.send(&request("next", mode).to_string());
            assert_eq!(commands.try_recv().unwrap(), request("next", mode));
            end(&agent, "next");
            agent.send(&set_mode(mode).to_string());
            agent.send(&recap("next").to_string());
            assert_eq!(commands.try_recv().unwrap(), set_mode(mode));
            assert_eq!(commands.try_recv().unwrap(), recap("next"));
        }
    }
}

#[test]
fn a_missing_stale_or_dead_worker_never_boots_another_for_a_text_turn() {
    for case in ["missing", "stale", "dead"] {
        let (agent, events, _commands) = admitted("act");
        if case == "stale" {
            agent.restart();
        }
        end(&agent, "current");
        match case {
            "missing" => agent.restart(),
            "dead" => {
                let running = agent.running.lock().unwrap();
                running.as_ref().unwrap().alive.store(false, Ordering::SeqCst);
            }
            _ => {}
        }
        for _ in 0..2 {
            agent.send(&set_mode("act").to_string());
            agent.send(&recap("current").to_string());
            refused(&agent, &events, "current");
            agent.send(&steer("current"));
            not_taken(&events, "current");
        }
        assert!(!agent.running.lock().unwrap().as_ref().is_some_and(Running::is_up));
    }
}

#[test]
fn a_voice_bridge_never_recalls_a_text_turn_but_keeps_its_own() {
    let (agent, events, commands) = admitted("act");
    end(&agent, "current");
    let voice = install(&agent, Worker::Process, true);
    agent.duplex.request();
    agent.send(&steer("current"));
    not_taken(&events, "current");
    agent.send(&set_mode("act").to_string());
    agent.send(&recap("current").to_string());
    refused(&agent, &events, "current");
    assert!(voice.try_recv().is_err() && commands.try_recv().is_err());

    let mut spoken = request("spoken", "act");
    spoken["text"] = json!("unsupported");
    agent.send(&spoken.to_string());
    if cfg!(feature = "native-runtime") {
        // Voice has its own worker there and no task goes to another one.
        refused(&agent, &events, "spoken");
        agent.send(&set_mode("act").to_string());
        agent.send(&recap("current").to_string());
        refused(&agent, &events, "current");
        assert!(voice.try_recv().is_err() && commands.try_recv().is_err());
        agent.duplex.stop();
        return;
    }
    assert_eq!(voice.try_recv().unwrap(), spoken);
    end(&agent, "spoken");
    // The earlier text stays private after another worker took a task.
    agent.send(&steer("current"));
    not_taken(&events, "current");
    agent.send(&set_mode("act").to_string());
    agent.send(&recap("current").to_string());
    refused(&agent, &events, "current");
    assert!(voice.try_recv().is_err());
    let own = steer("spoken");
    agent.send(&own);
    assert_eq!(voice.try_recv().unwrap(), serde_json::from_str::<Value>(&own).unwrap());
    agent.send(&set_mode("act").to_string());
    agent.send(&recap("spoken").to_string());
    assert_eq!(voice.try_recv().unwrap(), set_mode("act"));
    assert_eq!(voice.try_recv().unwrap(), recap("spoken"));
    assert!(events.try_recv().is_err());
    agent.duplex.stop();
}

#[test]
fn a_pending_voice_request_refuses_a_follow_up_on_the_same_text_worker() {
    let (agent, events, commands) = admitted("guide");
    end(&agent, "current");
    agent.duplex.request();
    agent.send(&set_mode("guide").to_string());
    agent.send(&recap("current").to_string());
    if cfg!(feature = "native-runtime") {
        // Voice is a worker of its own there. It ends before the text goes on.
        let ended = events.try_recv().unwrap();
        assert_eq!((&ended["type"], &ended["on"]), (&json!("live_voice"), &json!(false)));
        assert!(!agent.duplex.requested_or_active());
        assert_eq!(commands.try_recv().unwrap(), set_mode("guide"));
        assert_eq!(commands.try_recv().unwrap(), recap("current"));
        end(&agent, "current");
        agent.duplex.request();
        agent.send(&recap("current").to_string());
        assert!(agent.duplex.requested_or_active(), "a refused request leaves voice alone");
    }
    refused(&agent, &events, "current");
    agent.duplex.stop();
    agent.send(&recap("current").to_string());
    refused(&agent, &events, "current"); // The mode was not kept for later.
    assert!(commands.try_recv().is_err());
}

#[cfg(not(feature = "native-runtime"))]
#[test]
fn a_new_text_request_during_voice_startup_keeps_the_compatibility_worker() {
    // The fallback is the scripted in-process worker, not a child process.
    let (agent, events) = test_agent(demo);
    let agent = agent
        .with_handoff(|_| None)
        .with_overlay(|_, _| Some(launch("--local-act")));
    agent.stale.store(true, Ordering::SeqCst);
    agent.duplex.request();
    agent.send(&request("voice", "act").to_string());
    let lost = events.recv_timeout(Duration::from_secs(4)).unwrap();
    assert_eq!(lost["type"], "live_voice");
    assert!(matches!(
        agent.running.lock().unwrap().as_ref().unwrap().worker,
        Worker::Process
    ));
}

#[test]
fn a_real_text_worker_asks_again_for_each_follow_up() {
    for (mode, flag) in [("act", "--local-act"), ("guide", "--local-preview")] {
        let (agent, events) = test_agent(|| panic!("a text turn cannot start a process"));
        let agent = agent
            .with_handoff(|_| None)
            .with_overlay(move |_, _| Some(launch(flag)))
            .with_capture_source(Arc::new(|_, _| panic!("text cannot capture")));
        agent.send(&request("current", mode).to_string());
        let first = until(&events, "current", "confirm");
        let generation = agent.generation.load(Ordering::SeqCst);
        agent.send(STOP);
        until(&events, "current", "stopped");
        agent.send(&set_mode(mode).to_string());
        agent.send(&recap("current").to_string());
        let next = until(&events, "current", "confirm");
        assert_ne!(first["id"], next["id"]);
        assert_eq!(agent.generation.load(Ordering::SeqCst), generation);
        agent.cancel_planner();
        until(&events, "current", "stopped");
        agent.send(&set_mode(mode).to_string());
        agent.send(&recap("current").to_string());
        refused(&agent, &events, "current");
    }
}

fn remote(task: &str, mode: &str) -> String {
    let mut start = request(task, mode);
    start["notes"] = json!({"Mail":["LOCAL_CONTEXT"]});
    start["front_app"] = json!("LOCAL_CONTEXT");
    start.to_string()
}

fn handoff_agent() -> (Agent, mpsc::Receiver<Value>) {
    let (agent, events) = test_agent(|| panic!("a text Handoff cannot start a process"));
    let agent = agent
        .with_handoff(|_| Some(launch(TEXT_HANDOFF)))
        .with_overlay(|_, _| Some(launch("--local-act")))
        .with_note_policy(|_| panic!("a text Handoff cannot read saved notes"))
        .with_capture_source(Arc::new(|_, _| panic!("a text Handoff cannot capture")));
    (agent, events)
}

#[test]
fn an_mcp_text_task_omits_saved_context_and_ends_with_its_settings() {
    for mode in ["act", "guide"] {
        for planners in [false, true] {
            let (agent, events) = handoff_agent();
            agent.send_remote(&remote("current", mode));
            let ask = until(&events, "current", "confirm");
            assert!(!ask.to_string().contains("LOCAL_CONTEXT"));
            assert!(agent.running.lock().unwrap().as_ref().unwrap().worker.text_handoff());
            agent.cancel_cloud();
            agent.cancel_drive();
            assert!(agent.is_busy());
            for _ in 0..2 {
                if planners {
                    agent.cancel_planner();
                } else {
                    agent.cancel_handoff();
                }
            }
            until(&events, "current", "stopped");
            let generation = agent.generation.load(Ordering::SeqCst);
            for task in ["current", "reopened"] {
                agent.send(&steer(task));
                not_taken(&events, task);
                agent.send(&set_mode(mode).to_string());
                agent.send(&recap(task).to_string());
                refused(&agent, &events, task);
            }
            agent.send_remote(&recap("current").to_string());
            refused(&agent, &events, "current");
            assert_eq!(agent.generation.load(Ordering::SeqCst), generation);
        }
    }
}

#[test]
fn a_text_handoff_waits_for_silence_and_its_refusal_is_not_recalled() {
    let (agent, events) = handoff_agent();
    for stale in [false, true] {
        agent.stale.store(stale, Ordering::SeqCst);
        agent.duplex.request();
        agent.send_remote(&remote("current", "act"));
        // With a worker of its own, voice does not end with a deferred restart.
        if stale && cfg!(not(feature = "native-runtime")) {
            assert_eq!(events.try_recv().unwrap()["type"], "live_voice");
        } else {
            assert!(agent.duplex.requested_or_active());
        }
        let denied = events.try_recv().unwrap();
        assert_eq!(denied["type"], "failed");
        assert!(denied["reason"].as_str().unwrap().contains("voice"));
        agent.duplex.stop();
        agent.send(&steer("current"));
        not_taken(&events, "current");
        agent.send(&set_mode("act").to_string());
        agent.send(&recap("current").to_string());
        refused(&agent, &events, "current");
        assert!(agent.running.lock().unwrap().is_none());
    }
}

#[test]
fn only_a_valid_mcp_worker_can_start_with_the_text_marker() {
    let (agent, events) = handoff_agent();
    let denied = |worker: Worker| {
        let error = agent.spawn(worker, || panic!("no process")).err().unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    };
    denied(Worker::Drive(launch(TEXT_HANDOFF)));
    denied(Worker::UiDemo(launch(TEXT_HANDOFF)));
    denied(Worker::UiLocal(launch(TEXT_HANDOFF)));
    denied(Worker::Handoff(launch("--handoff-text=act")));
    let mut extra = launch(TEXT_HANDOFF);
    extra.args.push("--fake".into());
    denied(Worker::Handoff(extra));
    let mut hosted = launch(TEXT_HANDOFF);
    hosted.env[0].1 = "openai".into();
    denied(Worker::Handoff(hosted));
    agent.duplex.request();
    denied(Worker::Handoff(launch(TEXT_HANDOFF)));
    agent.duplex.stop();
    // A wrong local selection fails, and its text still goes nowhere else.
    let agent = agent.with_overlay(|command, _| (command["type"] == "start").then(|| launch(TEXT_HANDOFF)));
    agent.send(&request("current", "act").to_string());
    refused(&agent, &events, "current");
    agent.send(&set_mode("act").to_string());
    agent.send(&recap("current").to_string());
    refused(&agent, &events, "current");
    assert!(agent.running.lock().unwrap().is_none());
}
