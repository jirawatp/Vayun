//! Synthetic approval state only. Never accept a prompt or call a model or driver.
use super::*;
use std::cell::RefCell;

const MODEL: &str = "qwen-vl:7b";
const APP: &str = "Synthetic Notes";
const GOAL: &str = "Check the sample status";
type Events = RefCell<Vec<Value>>;

fn launch(provider: &str) -> Invocation {
    Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: vec!["--native-agent".into(), "--local-visual".into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), provider.into()),
            ("VAYUN_MODEL".into(), MODEL.into()),
        ],
    }
}

fn engine(config: Invocation, events: &Events) -> Engine<impl Fn(String) + '_> {
    let mut engine = Engine::new(config, move |line| {
        let event: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(event["dir"], "event");
        assert!(matches!(
            event["type"].as_str(),
            Some("thinking" | "task_model" | "confirm" | "paused" | "resumed" | "failed" | "stopped")
        ));
        for field in ["content", "data", "image", "image_url", "mimeType", "step_id"] {
            assert!(event.get(field).is_none());
        }
        assert!(!line.contains("iVBORw0KGgo") && !line.contains("data:image/"));
        events.borrow_mut().push(event);
    });
    engine.key_available = |_| panic!("local visual tasks cannot request credentials");
    engine.captures = Some(Arc::new(|_, _| {
        panic!("local visual tasks cannot acquire a Drive lease")
    }));
    engine
}

fn token() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

fn start() -> Value {
    json!({"dir":"command","type":"start","task":"v","mode":"act","text":GOAL,"ui":["confirm_picture"]})
}

fn deny(id: &Value) -> Value {
    json!({"dir":"command","type":"answer","task":"v","allow":false,"id":id})
}

fn prompt(events: &Events, mentions: &[&str]) -> Value {
    let mut trace = events.take();
    let event = trace.pop().unwrap();
    assert_eq!(event["type"], "confirm");
    assert!(!trace.iter().any(|item| item["type"] == "confirm"));
    let question = event["question"].as_str().unwrap().to_lowercase();
    for word in mentions {
        assert!(question.contains(&word.to_lowercase()), "Missing {word} in {question}");
    }
    assert!(event["id"].as_str().unwrap().starts_with("native-visual-"));
    event["id"].clone()
}

#[test]
fn visual_planning_names_the_destination_and_limit_before_any_request() {
    for provider in ["ollama", "lmstudio"] {
        let events = Events::default();
        let mut e = engine(launch(provider), &events);
        e.begin(start(), &token());
        let id = prompt(&events, &[provider, MODEL, "image", "40"]);
        assert!(e.watching_input(true));
        e.accept(deny(&id), &token());
        assert_eq!(
            events.take().as_slice(),
            &[json!({"dir":"event","type":"stopped","task":"v"})]
        );
        assert!(e.task.is_none() && e.desktop.is_none());
    }
}

#[test]
fn pause_and_manual_input_invalidate_the_original_visual_question() {
    for control in ["pause", "hands_off", "input_settings"] {
        let events = Events::default();
        let mut e = engine(launch("ollama"), &events);
        e.begin(start(), &token());
        let old = prompt(&events, &["ollama", MODEL, "image", "40"]);
        if control == "hands_off" {
            e.pause_for_input();
        } else {
            e.accept(json!({"type":control,"task":"v"}), &token());
        }
        assert_eq!(events.take()[0]["type"], "paused");
        assert!(e.task.as_ref().unwrap().waiting.is_none());
        e.accept(json!({"type":"resume","task":"v"}), &token());
        let fresh = prompt(&events, &["ollama", MODEL, "image", "40"]);
        assert_ne!(fresh, old);
        // A stale refusal must not settle the new prompt either.
        e.accept(deny(&old), &token());
        assert!(events.take().is_empty());
        e.accept(deny(&fresh), &token());
        assert_eq!(events.take()[0]["type"], "stopped");
        assert!(e.task.is_none() && e.desktop.is_none());
    }
}

#[test]
fn an_image_read_needs_a_separate_window_prompt_and_cannot_survive_revocation() {
    for (control, terminal) in [
        (None, "stopped"),
        (Some(json!({"type":"stop","task":"v"})), "stopped"),
        (Some(json!({"type":"private_mode","on":true})), "failed"),
        // The task stays paused. Only its question goes.
        (
            Some(json!({"type":"input_settings","pause_on_input":false})),
            "thinking",
        ),
    ] {
        let events = Events::default();
        let mut e = engine(launch("ollama"), &events);
        e.begin(start(), &token());
        let initial = prompt(&events, &["ollama", MODEL, "image", "40"]);

        // Inject a proposed read without approving the model or running Planner::next.
        let mut task = e.task.take().unwrap();
        assert!(matches!(task.waiting.take().unwrap().kind, Approval::Model));
        task.route = Route::Model(Box::new(Planner::new(&e.invocation, GOAL).unwrap()));
        let read = json!({"version":1,"kind":"read","app":APP,"view":"image"});
        assert!(e.offer(&mut task, None, None, read, &token()));
        let id = prompt(&events, &[MODEL, APP, "image"]);
        assert_ne!(id, initial);
        let Approval::Operation(op) = &task.waiting.as_ref().unwrap().kind else {
            panic!("expected an individual read");
        };
        assert!(op.stream.is_none() && op.id.is_none());
        assert_eq!(op.data["app"], APP);
        assert_eq!(op.data["view"], "image");
        e.task = Some(task);
        e.accept(deny(&initial), &token());
        assert!(events.take().is_empty());
        // A mode for the next task leaves this question open.
        e.accept(json!({"type":"set_mode","mode":"dry"}), &token());
        assert!(events.take().is_empty());
        e.accept(control.unwrap_or_else(|| deny(&id)), &token());
        assert_eq!(events.take().last().unwrap()["type"], terminal);
        e.accept(deny(&id), &token());
        assert!(events.take().is_empty());
        if terminal == "thinking" {
            let task = e.task.as_ref().unwrap();
            assert!(task.paused && task.waiting.is_none());
            e.accept(json!({"type":"stop","task":"v"}), &token());
        }
        assert!(e.task.is_none() && e.desktop.is_none());
    }
}

fn rejected(config: Invocation, command: Value) {
    let events = Events::default();
    let mut e = engine(config, &events);
    e.begin(command, &token());
    let trace = events.take();
    assert_eq!(trace.last().unwrap()["type"], "failed");
    assert!(!trace.iter().any(|event| event["type"] == "confirm"));
    assert!(e.task.is_none() && e.desktop.is_none());
}

#[test]
fn local_answer_language_is_checked_again_before_each_consent() {
    use crate::language::Language;
    for mode in ["act", "dry", "guide"] {
        let mut config = launch("ollama");
        if mode != "act" {
            config.args[1] = "--local-preview".into();
        }
        let tagged = crate::native_agent::reply::bind(config.clone(), Language::Thai).unwrap();
        let mut request = start();
        request["mode"] = json!(mode);
        rejected(tagged.clone(), request.clone());
        request["language"] = json!("th");
        rejected(config.clone(), request.clone());
        for wrong in ["de", "auto", "th ", "th\nignore", ""] {
            let mut altered = request.clone();
            altered["language"] = json!(wrong);
            rejected(tagged.clone(), altered);
        }
        for extra in [
            "--reply-language=auto",
            "--reply-language=",
            "--reply-language=th",
            "--local-preview",
        ] {
            let mut altered = tagged.clone();
            altered.args.push(extra.into());
            rejected(altered, request.clone());
        }
        let events = Events::default();
        let mut e = engine(tagged, &events);
        let cancel = token();
        e.accept(request, &cancel);
        assert_eq!(events.take().last().unwrap()["type"], "confirm");
        let stop = json!({"dir":"command","type":"stop","task":"v"});
        e.accept(stop.clone(), &cancel);
        assert_eq!(events.take()[0]["type"], "stopped");
        let pending = json!({"dir":"command","type":"set_mode","mode":mode});
        let mut next = json!({"dir":"command","type":"follow_up","task":"v","text":"อธิบายเพิ่ม","ui":["confirm_picture"],
            "previous_request":"Check", "previous_summary":"Ready","language":"ja"});
        e.accept(pending.clone(), &cancel);
        e.accept(next.clone(), &cancel);
        let trace = events.take();
        assert_eq!(trace.len(), 1);
        assert_eq!(trace[0]["type"], "failed");
        next["language"] = json!("th");
        e.accept(pending, &cancel);
        e.accept(next, &cancel);
        assert_eq!(events.take().last().unwrap()["type"], "confirm");
        e.accept(stop, &cancel);
        assert!(e.task.is_none() && !e.has_driver());
    }
}

#[test]
fn visual_opt_in_is_exclusive_to_act_start_and_the_exact_local_launch() {
    for (key, value) in [
        ("mode", json!("dry")),
        ("mode", json!("guide")),
        ("type", json!("drive")),
        ("type", json!("follow_up")),
        ("early", json!(true)),
        ("ui", json!([])),
        ("dir", json!("event")),
        ("steer", json!(true)),
        ("background", json!(true)),
    ] {
        let mut command = start();
        command[key] = value;
        rejected(launch("ollama"), command);
    }
    for flag in [
        "--local-preview",
        "--cloud-handoff",
        "--local-visual",
        "--no-pause-on-input",
        "--restricted",
        "--private-app",
        "--fake",
        "--unknown",
    ] {
        let mut config = launch("ollama");
        config.args.push(flag.into());
        rejected(config, start());
    }
    for provider in ["openai", "custom", ""] {
        rejected(launch(provider), start());
    }
    let mut config = launch("lmstudio");
    config.env.push((
        crate::providers::ADDRESS_VARIABLE.into(),
        "http://localhost:1234/v1".into(),
    ));
    rejected(config, start());
    let mut config = launch("ollama");
    config.env.push(("VAYUN_MODEL".into(), MODEL.into()));
    rejected(config, start());
    let mut config = launch("ollama");
    config.env.pop();
    rejected(config, start());
    let mut config = launch("ollama");
    config.env[1].1 = "not a model".into();
    rejected(config, start());
}

#[test]
fn completed_visual_input_requests_a_new_image_without_dispatch_or_a_model_turn() {
    for valid in [true, false] {
        let events = Events::default();
        let mut e = engine(launch("ollama"), &events);
        let monitor = input_monitor::Monitor::new(&e.invocation);
        e.begin(start(), &token());
        let original = prompt(&events, &[MODEL, "40"]);
        let task = e.task.as_mut().unwrap();
        assert!(matches!(task.waiting.take().unwrap().kind, Approval::Model));
        task.route = Route::Model(Box::new(Planner::fixture_pending_input(&e.invocation)));
        monitor.timeout(&e);
        assert!(input_monitor::armed());
        let mut task = e.task.take().unwrap();
        let ok = e.verify_input(
            &mut task,
            "Checked dispatch",
            if valid { "Notes" } else { "Other" },
            &token(),
        );
        assert_eq!(ok, valid);
        assert!(e.desktop.is_none());
        if valid {
            let id = prompt(&events, &[MODEL, "Notes", "image"]);
            assert_ne!(id, original);
            assert!(task.observation.is_none());
            let Approval::Operation(op) = &task.waiting.as_ref().unwrap().kind else {
                panic!("must offer a read")
            };
            assert_eq!(op.data, json!({"version":1,"kind":"read","app":"Notes","view":"image"}));
            assert!(op.stream.is_none());
            e.task = Some(task);
            e.accept(deny(&original), &token());
            assert!(events.take().is_empty());
            e.accept(deny(&id), &token());
            assert_eq!(events.take().last().unwrap()["type"], "stopped");
        } else {
            assert_eq!(events.take().last().unwrap()["type"], "failed");
        }
    }
}

#[test]
fn a_marker_alone_cannot_grant_visual_handoff_authority() {
    use crate::native_agent::{handoff_plan_requested, unpack_visual_handoff, Backend, HANDOFF_PLAN};
    let mut config = launch("ollama");
    assert!(!handoff_plan_requested(&config));
    assert!(unpack_visual_handoff(&config).is_err());
    config.args.push(HANDOFF_PLAN.into());
    assert!(handoff_plan_requested(&config));
    assert!(Backend::start(&config, |_| panic!(), || {}).is_err());
    assert_eq!(
        unpack_visual_handoff(&config).is_ok(),
        cfg!(all(windows, feature = "native-runtime"))
    );
    assert_eq!(config.args.len(), 3);
    for flag in [
        "--local-dry",
        "--cloud-bar",
        "--background-visual",
        "--background-visual-gestures",
        "--background-visual-editor",
        "--background-visual-multi-editor",
        "--handoff-background-multi-editor",
        "--private-visual",
        "--fake",
    ] {
        let mut other = config.clone();
        other.args[1] = flag.into();
        assert!(unpack_visual_handoff(&other).is_err());
    }
    for extra in [
        HANDOFF_PLAN,
        "--no-pause-on-input",
        "--classic-bar",
        "--reply-language=th",
    ] {
        let mut other = config.clone();
        other.args.push(extra.into());
        assert!(unpack_visual_handoff(&other).is_err());
    }
    let mut override_env = config.clone();
    override_env.env.push(("VAYUN_API_BASE".into(), "custom".into()));
    assert!(unpack_visual_handoff(&override_env).is_err());
    config.args[2] = "--handoff-plan=1".into();
    assert!(handoff_plan_requested(&config));
    assert!(unpack_visual_handoff(&config).is_err());
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn repeated_edit_consent_is_origin_specific_and_denial_stops_before_capture() {
    for flag in [
        background_drive::MULTI_EDITOR_BAR,
        background_drive::HANDOFF_MULTI_EDITOR,
    ] {
        let mut config = launch("ollama");
        config.args[1] = flag.into();
        let remote = background_drive::handoff(&config);
        let events = Events::default();
        let mut e = engine(config, &events);
        e.captures = None;
        let mut request = start();
        request["background"] = json!(!remote);
        assert!(!e.background_origin());
        if remote {
            e.background_handoff = true;
        } else {
            e.local_bar = Some(Arc::new(|_| panic!("unexpected note read")));
        }
        assert!(e.background_origin());
        e.begin(request, &token());
        let event = events.take().pop().unwrap();
        assert_eq!(event["type"], "confirm");
        assert!(event["id"].as_str().unwrap().starts_with("native-private-"));
        let question = event["question"].as_str().unwrap();
        for phrase in [
            "three distinct edits",
            "fresh images",
            "already focused",
            "show typed text",
        ] {
            assert!(question.contains(phrase));
        }
        assert!(!question.contains("at most one edit"));
        assert_eq!(question.contains("MCP client"), remote);
        assert!(!e.bar_plans(e.task.as_ref().unwrap()));
        assert!(e.within_scope(&json!({"version":1,"app":"Notes","kind":"key","text":"Home"})));
        for key in ["ArrowLeft", "Ctrl+V", "Enter", "Tab"] {
            assert!(!e.within_scope(&json!({"version":1,"app":"Notes","kind":"key","text":key})));
        }
        e.accept(deny(&event["id"]), &token());
        assert_eq!(events.take().last().unwrap()["type"], "stopped");
        assert!(e.task.is_none() && e.desktop.is_none());
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn checked_handoff_uses_local_prompts_and_throws_away_the_plan_on_interrupt() {
    for change in ["pause", "stop", "private_mode", "input_settings"] {
        let events = Events::default();
        let mut e = engine(launch("ollama"), &events);
        e.visual_handoff = true;
        e.begin(start(), &token());
        assert_eq!(events.take().last().unwrap()["type"], "failed");
        e.captures = None;
        for (key, value) in [
            ("type", json!("follow_up")),
            ("type", json!("drive")),
            ("previous_request", json!("earlier")),
            ("notes", json!({})),
            ("language", json!("th")),
        ] {
            let mut wrong = start();
            wrong[key] = value;
            e.begin(wrong, &token());
            assert_eq!(events.take().last().unwrap()["type"], "failed");
        }
        e.begin(start(), &token());
        let initial = events.take().pop().unwrap();
        assert_eq!(initial["type"], "confirm");
        // The client's form may ask this one. Every check of a plan names what was read, and stays here.
        assert!(initial["id"].as_str().unwrap().starts_with("native-visual-"));
        let mut task = e.task.take().unwrap();
        assert!(matches!(task.waiting.take().unwrap().kind, Approval::Model));
        assert!(e.bar_plans(&task));
        let (planner, read) = Planner::fixture_bar_plan(&e.invocation, APP);
        task.route = Route::Model(Box::new(planner));
        assert!(e.planned(&mut task, Ok(read), &token()));
        let check = events.take().pop().unwrap();
        assert!(check["id"].as_str().unwrap().starts_with("native-private-"));
        assert_ne!(check["id"], initial["id"]);
        assert!(check["question"]
            .as_str()
            .unwrap()
            .contains("no image or recognized text"));
        assert!(check.get("client_form").is_none());
        e.task = Some(task);
        e.accept(deny(&initial["id"]), &token());
        assert!(events.take().is_empty());
        e.accept(json!({"type":"set_mode","mode":"act"}), &token());
        assert!(events.take().is_empty() && e.task.as_ref().unwrap().checking_plan());
        e.accept(json!({"type":change,"task":"v"}), &token());
        if matches!(change, "pause" | "input_settings") {
            assert!(events.take().iter().any(|event| event["type"] == "paused"));
            assert!(!e.task.as_ref().unwrap().checking_plan());
            e.accept(json!({"type":"resume","task":"v"}), &token());
            let fresh = events.take().pop().unwrap();
            assert!(fresh["id"].as_str().unwrap().starts_with("native-visual-"));
            assert_ne!(check["id"], fresh["id"]);
            e.accept(deny(&fresh["id"]), &token());
        }
        assert!(e.task.is_none() && e.desktop.is_none());
    }
}

#[cfg(windows)]
#[test]
fn bar_plan_checks_use_individual_approvals_and_no_drive_or_provider_authority() {
    for control in ["refuse", "pause", "manual", "private", "settings", "handoff", "stop"] {
        let events = Events::default();
        let mut e = engine(launch("ollama"), &events);
        if control != "handoff" {
            e.local_bar = Some(Arc::new(|_| false));
        }
        e.begin(start(), &token());
        let initial = prompt(&events, &[MODEL, "image"]);
        let mut task = e.task.take().unwrap();
        assert!(matches!(task.waiting.take().unwrap().kind, Approval::Model));
        assert_eq!(e.bar_plans(&task), control != "handoff");
        let (p, read) = Planner::fixture_bar_plan(&e.invocation, APP);
        task.route = Route::Model(Box::new(p));
        if control == "handoff" {
            assert!(!e.planned(&mut task, Ok(read), &token()));
            assert_eq!(events.take().last().unwrap()["type"], "failed");
            assert!(e.desktop.is_none());
            continue;
        }
        assert!(e.planned(&mut task, Ok(read), &token()));
        let id = prompt(
            &events,
            &[APP, "check the proposed plan targets", "no image or recognized text"],
        );
        assert_ne!(initial, id);
        let Approval::Operation(op) = &task.waiting.as_ref().unwrap().kind else {
            panic!()
        };
        assert_eq!(op.data["view"], "tree");
        assert_eq!(op.data["full"], true);
        assert!(op.id.is_none() && op.stream.is_none());
        e.task = Some(task);
        e.accept(deny(&initial), &token());
        assert!(events.take().is_empty());
        match control {
            "refuse" => e.accept(deny(&id), &token()),
            "manual" => e.pause_for_input(),
            "private" => e.accept(json!({"type":"private_mode","on":true}), &token()),
            "settings" => e.accept(json!({"type":"input_settings","pause_on_input":false}), &token()),
            other => e.accept(json!({"type":other,"task":"v"}), &token()),
        }
        if matches!(control, "pause" | "manual" | "settings") {
            assert!(events.take().iter().any(|event| event["type"] == "paused"));
            assert!(!e.task.as_ref().unwrap().checking_plan());
            e.accept(json!({"type":"resume","task":"v"}), &token());
            let fresh = prompt(&events, &[APP, MODEL, "image"]);
            assert_ne!(fresh, id);
            e.accept(deny(&id), &token());
            assert!(events.take().is_empty());
            e.accept(deny(&fresh), &token());
        }
        assert!(e.task.is_none() && e.desktop.is_none());
    }
}

#[cfg(windows)]
#[test]
fn local_plan_warning_is_not_a_model_title_or_an_ocr_label() {
    let events = Events::default();
    let mut e = engine(launch("ollama"), &events);
    e.local_bar = Some(Arc::new(|_| false));
    e.begin(start(), &token());
    let mut task = e.task.take().unwrap();
    let (mut p, _) = Planner::fixture_bar_plan(&e.invocation, APP);
    let frame = crate::native_agent::desktop::fixture_rows(APP, 33, [0x15; 32], &["SyntheticTarget"]);
    let Turn::Action(op) = p.local_check(&frame, Some((33, [0x15; 32])), &token()).unwrap() else {
        panic!()
    };
    task.route = Route::Model(Box::new(p));
    let code = action::render(&op).unwrap();
    let question = batch::question(&task, &op, &code, " · OCR #1 at (60, 7)", false).unwrap();
    assert!(question.starts_with(CAUTION) && question.contains("this one action"));
    assert!(!question.contains("SyntheticTarget"));
    assert!(batch::question(&task, &op, &code, "", false).is_none());
    assert!(e.desktop.is_none());
}

#[cfg(windows)]
mod waits {
    use super::*;

    fn scheduled<'a>(events: &'a Events, owner: &Arc<AtomicBool>) -> (Engine<impl Fn(String) + 'a>, Instant) {
        let mut e = Engine::new(launch("ollama"), |line| {
            assert!(!line.contains("Private wait title") && !line.contains("NeverForward"));
            let item: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(item["dir"], "event");
            events.borrow_mut().push(item);
        });
        e.local_bar = Some(Arc::new(|_| true));
        let monitor = input_monitor::Monitor::new(&e.invocation);
        e.begin(start(), owner);
        prompt(events, &[MODEL, "image"]);
        let task = e.task.as_mut().unwrap();
        assert!(matches!(task.waiting.take().unwrap().kind, Approval::Model));
        monitor.timeout(&e);
        assert!(input_monitor::armed());
        let (mut planner, _) = Planner::fixture_wait(&e.invocation, APP);
        let rows = crate::native_agent::desktop::fixture_rows(APP, 5, [11; 32], &["NeverForward"]);
        let next = planner.local_check(&rows, Some((5, [11; 32])), owner);
        assert!(matches!(next, Ok(Turn::Waiting)));
        let until = planner.plan_delay().unwrap().0;
        let mut task = e.task.take().unwrap();
        task.route = Route::Model(Box::new(planner));
        task.observation = Some((APP.into(), Instant::now()));
        assert!(e.planned(&mut task, next, owner));
        assert!(task.waiting.is_none() && task.observation.is_none());
        assert!(task.plan_delay().is_some());
        e.task = Some(task);
        assert!(monitor.timeout(&e).unwrap() <= Duration::from_millis(100));
        assert_eq!(
            events
                .take()
                .iter()
                .map(|item| item["type"].clone())
                .collect::<Vec<_>>(),
            vec![json!("thinking")]
        );
        (e, until)
    }

    #[test]
    fn timer_wakes_once_for_a_new_question_without_a_capture_or_a_driver() {
        let events = Events::default();
        let owner = token();
        let (mut e, until) = scheduled(&events, &owner);
        e.advance_plan(until - Duration::from_nanos(1));
        assert!(events.take().is_empty() && e.desktop.is_none());
        assert!(e.watching_input(false));
        e.advance_plan(until);
        let id = prompt(&events, &[APP, "after waiting", "no image or recognized text"]);
        let task = e.task.as_ref().unwrap();
        let Approval::Operation(op) = &task.waiting.as_ref().unwrap().kind else {
            panic!()
        };
        assert_eq!(
            op.data,
            json!({"version":1,"app":APP,"kind":"read","view":"tree","full":true})
        );
        assert!(op.id.is_none() && op.stream.is_none());
        assert!(e.plan_timeout().is_none() && !e.watching_input(false));
        e.advance_plan(until + Duration::from_secs(1));
        assert!(events.take().is_empty() && e.desktop.is_none());
        e.accept(deny(&id), &owner);
        assert!(e.task.is_none() && e.desktop.is_none());
    }

    #[test]
    fn controls_and_manual_input_discard_wait_and_cannot_resume_the_old_plan() {
        for control in ["manual", "pause", "settings", "stop", "private", "background", "edit"] {
            let events = Events::default();
            let owner = token();
            let (mut e, until) = scheduled(&events, &owner);
            if control != "manual" {
                owner.store(true, Ordering::Release);
                assert!(e.plan_timeout().is_none());
                e.advance_plan(until);
                assert!(events.take().is_empty());
            }
            let new = token();
            match control {
                "manual" => e.pause_for_input(),
                "settings" => e.accept(json!({"type":"input_settings","pause_on_input":true}), &new),
                "background" => e.accept(json!({"type":"input_settings","background":true}), &new),
                "private" => e.accept(json!({"type":"private_mode","on":true}), &new),
                "edit" => e.accept(
                    json!({"dir":"command","type":"follow_up","task":"v","steer":true,
                    "text":"Read the revised status", "ui":["confirm_picture"]}),
                    &new,
                ),
                other => e.accept(json!({"type":other,"task":"v"}), &new),
            }
            assert!(e.plan_timeout().is_none());
            assert!(!e.task.as_ref().is_some_and(Task::checking_plan));
            let trace = events.take();
            e.advance_plan(until + Duration::from_secs(1));
            assert!(events.take().is_empty() && e.desktop.is_none());
            if control == "edit" {
                assert!(
                    trace.iter().any(|ev| ev["type"] == "steer" && ev["state"] == "taken"),
                    "{trace:?}"
                );
                assert_eq!(trace.last().unwrap()["type"], "confirm");
                assert!(matches!(
                    e.task.as_ref().unwrap().waiting.as_ref().unwrap().kind,
                    Approval::Model
                ));
            } else if matches!(control, "manual" | "pause" | "settings") {
                assert_eq!(trace.last().unwrap()["type"], "paused");
                e.accept(json!({"type":"resume","task":"v"}), &new);
                prompt(&events, &[MODEL, "image", APP]);
            } else {
                assert!(e.task.is_none());
            }
        }
    }

    #[test]
    fn stop_and_a_late_answer_cannot_reactivate_a_read_at_either_edge_of_expiry() {
        for release_first in [true, false] {
            let events = Events::default();
            let owner = token();
            let (mut e, until) = scheduled(&events, &owner);
            let id = if release_first {
                e.advance_plan(until);
                prompt(&events, &[APP, "after waiting"])
            } else {
                json!("previous-approval")
            };
            owner.store(true, Ordering::Release);
            e.advance_plan(until);
            assert!(events.take().is_empty());
            e.accept(deny(&id), &owner);
            assert!(events.take().is_empty());
            let fresh = token();
            e.accept(json!({"type":"stop","task":"v"}), &fresh);
            assert_eq!(events.take().last().unwrap()["type"], "stopped");
            e.advance_plan(until + Duration::from_secs(10));
            e.accept(deny(&id), &fresh);
            assert!(events.take().is_empty() && e.task.is_none() && e.desktop.is_none());
        }
    }

    #[test]
    fn losing_the_input_monitor_at_the_deadline_stops_before_any_question() {
        let events = Events::default();
        let (mut e, until) = scheduled(&events, &token());
        // A new monitor drops the existing thread-local input baseline.
        let _reset = input_monitor::Monitor::new(&e.invocation);
        assert!(!input_monitor::armed());
        e.advance_plan(until);
        let trace = events.take();
        assert_eq!(trace.len(), 1);
        assert_eq!(trace[0]["type"], "failed");
        assert!(e.task.is_none() && e.desktop.is_none());
    }

    #[test]
    fn a_rotated_token_does_not_strand_the_timer_and_expiration_cannot_trigger_a_read() {
        for expired in [true, false] {
            let events = Events::default();
            let owner = token();
            let (mut e, until) = scheduled(&events, &owner);
            owner.store(true, Ordering::Release);
            let new = token();
            e.accept(json!({"type":"stop"}), &new);
            assert!(e.plan_timeout().is_some());
            e.advance_plan(if expired {
                until + super::super::super::planner::limits::TASK_TIME
            } else {
                until
            });
            if expired {
                assert_eq!(events.take().last().unwrap()["type"], "failed");
                assert!(e.task.is_none());
            } else {
                prompt(&events, &[APP, "after waiting"]);
            }
            assert!(e.desktop.is_none());
        }
    }
}
