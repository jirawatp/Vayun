use super::*;
use crate::native_agent::{Backend, Message, TEXT_HANDOFF};
use std::cell::RefCell;

fn launch() -> Invocation {
    Invocation {
        program: Default::default(),
        args: vec!["--native-agent".into(), TEXT_HANDOFF.into()],
        cwd: Default::default(),
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    }
}

fn start(mode: &str) -> Value {
    json!({"dir":"command","type":"start","task":"t","mode":mode,"text":"Export from Notes",
           "ui":["confirm_picture"],"background":false})
}

fn answer(prompt: &Value, allow: bool) -> Value {
    json!({"dir":"command","type":"answer","task":"t","id":prompt["id"],"allow":allow})
}

fn worker(events: &RefCell<Vec<Value>>) -> Engine<impl Fn(String) + '_> {
    let mut e = Engine::new(launch(), move |line| {
        events.borrow_mut().push(serde_json::from_str(&line).unwrap())
    });
    e.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
    e.text_handoff = true;
    e.key_available = |_| panic!("no credential");
    e.dry_response = Some(|_| panic!("no model request"));
    e
}

#[test]
fn text_handoff_needs_a_distinct_origin_and_exact_keyless_profile() {
    let mut spec = launch();
    for provider in ["ollama", "lmstudio"] {
        spec.env[0].1 = provider.into();
        assert!(text_handoff_profile(&spec));
        assert!(crate::native_agent::follow_up_model(&spec).is_none());
        assert!(Backend::start(&spec, |_| panic!(), || {}).is_err());
    }
    for change in 0..9 {
        let mut bad = launch();
        match change {
            0 => bad.program = "other".into(),
            1 => bad.args.push("--no-pause-on-input".into()),
            2 => bad.args[1] = "--local-act".into(),
            3 => bad.args[1] = "--handoff-text=act".into(),
            4 => bad.args.push("--reply-language=th".into()),
            5 => bad.env[0].1 = "custom".into(),
            6 => bad.env[0].1 = "openai".into(),
            7 => bad.env[1].1 = "hosted-cloud".into(),
            _ => bad.env.push(("VAYUN_API_BASE".into(), "http://localhost".into())),
        }
        assert!(!text_handoff_profile(&bad));
        assert!(Backend::start_text_handoff(&bad, |_| panic!(), || {}).is_err());
    }
}

#[test]
fn text_handoff_denies_other_origins_extra_fields_and_replayed_authority() {
    let events = RefCell::default();
    let flag = Arc::new(AtomicBool::new(false));
    for change in 0..5 {
        let mut e = worker(&events);
        match change {
            0 => e.text_handoff = false,
            1 => e.local_bar = Some(Arc::new(|_| false)),
            2 => e.captures = Some(Arc::new(|_, _| panic!())),
            3 => e.private = true,
            _ => e.visual_handoff = true,
        }
        e.accept(start("act"), &flag);
        assert_eq!(events.take()[0]["type"], "failed");
    }
    for field in [
        "notes",
        "front_app",
        "language",
        "steer",
        "early",
        "previous_request",
        "background",
    ] {
        let mut request = start("guide");
        request[field] = json!(true);
        worker(&events).accept(request, &flag);
        assert_eq!(events.take()[0]["type"], "failed");
    }
    for mut change in [
        json!({"type":"private_mode","on":true}),
        json!({"type":"input_settings","pause_on_input":false}),
        json!({"type":"follow_up","steer":true,"task":"t","text":"change"}),
        json!({"type":"set_live_voice","on":true}),
        json!({"type":"answer","task":"t","allow":true,"edit":"changed"}),
    ] {
        let mut e = worker(&events);
        e.accept(start("guide"), &flag);
        let prompt = events.take().pop().unwrap();
        e.accept(json!({"dir":"command","type":"set_mode","mode":"act"}), &flag);
        assert!(events.take().is_empty() && e.task.is_some());
        change["dir"] = json!("command");
        if change["type"] == "answer" {
            change["id"] = prompt["id"].clone();
        }
        // The switches for input grant nothing, and neither does a change that
        // is not the bar's own form. The task waits, unanswered.
        let kept = matches!(change["type"].as_str(), Some("input_settings" | "follow_up"));
        e.accept(change, &flag);
        assert_eq!(
            events.take().last().unwrap()["type"],
            if kept { "thinking" } else { "failed" }
        );
        e.accept(answer(&prompt, true), &flag);
        if kept {
            assert!(events.take().is_empty() && e.task.as_ref().unwrap().paused);
            e.accept(json!({"dir":"command","type":"stop","task":"t"}), &flag);
            events.take();
        }
        assert!(events.take().is_empty() && e.task.is_none() && !e.has_driver());
    }
}

fn response(body: &Value) -> Vec<u8> {
    let text = body["messages"][1]["content"].as_str().unwrap();
    let context: Value = serde_json::from_str(text).unwrap();
    assert_eq!(context.as_object().unwrap().len(), 2);
    assert_eq!(context["goal"], "Export from Notes");
    let content = if context["recent_steps"] == json!([]) {
        json!({"action":{"version":1,"kind":"read","app":"Notes"}})
    } else {
        assert_eq!(context["recent_steps"][0]["feedback"], "Notes caption");
        if body["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("Guide the user")
        {
            json!({"app":"Notes","step":{"title":"Click File"}})
        } else {
            json!({"action":{"version":1,"kind":"click","app":"Notes","x":3,"y":4}})
        }
    };
    serde_json::to_vec(&json!({"choices":[{"finish_reason":"stop",
        "message":{"role":"assistant","content":content.to_string()}}]}))
    .unwrap()
}

#[test]
fn text_handoff_uses_caption_only_and_keeps_guide_display_only_and_act_gated() {
    for mode in ["act", "guide"] {
        let events = RefCell::default();
        let mut e = worker(&events);
        let mut monitor = input_monitor::Monitor::new(&launch());
        let flag = Arc::new(AtomicBool::new(false));
        let message = |command| Message {
            command,
            cancelled: flag.clone(),
        };
        e.dry_response = Some(response);
        monitor.accept(&mut e, message(start(mode)));
        let ask = events.take().pop().unwrap();
        let question = ask["question"].as_str().unwrap();
        assert!(question.contains("ollama/offline-check") && question.contains("MCP client"));
        assert!(!ask["id"].as_str().unwrap().starts_with("native-private-"));
        monitor.accept(&mut e, message(answer(&ask, true)));
        let read = events.take().pop().unwrap();
        assert_eq!(read["type"], "confirm");
        assert_ne!(read["id"], ask["id"]);
        assert!(read["question"].as_str().unwrap().contains("short caption"));
        // Never dispatch a desktop operation. Substitute a completed,
        // synthetic caption for the pending read to exercise the next turn.
        let mut task = e.task.take().unwrap();
        assert!(matches!(task.waiting.take().unwrap().kind, Approval::Operation(op)
            if op.data["view"] == "image" && op.stream.is_none()));
        task.observation = Some(("Notes".to_owned(), Instant::now()));
        task.steps = 1;
        task.walk = (mode == "guide").then(Default::default);
        assert!(e.plan(&mut task, Some("Notes caption"), None, &flag));
        let result = events.take();
        if mode == "guide" {
            let shown = result.last().unwrap();
            assert_eq!((&shown["type"], &shown["next"]), (&json!("guide"), &json!("guide-1")));
            // The person is done with it. That is no answer to a question, and the look after it is allowed.
            e.task = Some(task);
            monitor.accept(&mut e, message(answer(&json!({"id":"guide-1"}), true)));
            assert_eq!(events.take().last().unwrap()["acted"], true);
            let mut task = e.task.take().unwrap();
            let look = json!({"version":1,"kind":"read","app":"Notes","view":"image"});
            assert!(e.offer(&mut task, None, None, look, &flag));
            assert_eq!(events.take().last().unwrap()["type"], "confirm");
            e.end(&mut task, INTERRUPTED);
            events.take();
        } else {
            let click = result.last().unwrap();
            assert_eq!(click["type"], "confirm");
            assert_ne!(click["id"], read["id"]);
            e.task = Some(task);
            monitor.accept(&mut e, message(answer(click, false)));
            assert_eq!(events.take().last().unwrap()["type"], "stopped");
        }
        assert!(!e.has_driver());
        monitor.accept(&mut e, message(json!({"dir":"command","type":"set_mode","mode":"act"})));
        monitor.accept(
            &mut e,
            message(json!({"dir":"command","type":"follow_up","task":"t",
            "text":"Continue","previous_request":"Export from Notes","previous_summary":"Checked",
            "ui":["confirm_picture"]})),
        );
        assert_eq!(events.take()[0]["type"], "failed");
        let _ = monitor.timeout(&e);
    }
}
