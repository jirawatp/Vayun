//! The input monitor uses synthetic ticks under cfg(test). All answers deny.
use super::*;
use crate::native_agent::Message;
use std::{cell::RefCell, rc::Rc};

fn launch() -> Invocation {
    Invocation {
        program: Default::default(),
        args: vec!["--native-agent".into(), "--private-drive".into(), "Notes".into()],
        cwd: Default::default(),
        env: Vec::new(),
    }
}

fn drive(mode: &str) -> Value {
    json!({"dir":"command","type":"drive","task":"p","mode":mode,"text":"Check sample"})
}

fn step(id: &str, code: &str) -> Value {
    json!({"dir":"command","type":"step","task":"p","id":id,"code":code,"title":"Check","risky":false})
}

fn deny(id: &Value) -> Value {
    json!({"dir":"command","type":"answer","task":"p","id":id,"allow":false})
}

struct Fixture {
    engine: Engine<Box<dyn Fn(String)>>,
    monitor: input_monitor::Monitor,
    events: Rc<RefCell<Vec<Value>>>,
}

impl Fixture {
    fn new(config: Invocation) -> Self {
        let monitor = input_monitor::Monitor::new(&config);
        let events = Rc::new(RefCell::new(Vec::new()));
        let out = events.clone();
        let emit: Box<dyn Fn(String)> = Box::new(move |line| {
            let event: Value = serde_json::from_str(&line).unwrap();
            assert!(!matches!(event["type"].as_str(), Some("ask_form" | "step" | "guide")));
            assert!(event.get("form_call").is_none() && event.get("challenge").is_none());
            if event["dir"] == "reply" {
                assert_eq!(event["type"], "step_result");
                // Only the window that run_plan confirms has an answer here.
                if event["outcome"] == "ran" {
                    let text = event["content"][0]["text"].as_str().unwrap();
                    assert!(event["content"].as_array().unwrap().len() == 1 && text.starts_with("app=0 window=7 "));
                } else {
                    assert_eq!(event["content"], json!([]));
                }
            }
            out.borrow_mut().push(event);
        });
        let mut engine = Engine::new(config, emit);
        engine.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
        engine.key_available = |_| panic!("private Drive cannot request a provider key");
        engine.captures = Some(Arc::new(|_, _| panic!("private Drive cannot acquire a stream")));
        Self {
            engine,
            monitor,
            events,
        }
    }

    fn send(&mut self, command: Value) -> Vec<Value> {
        self.monitor.accept(
            &mut self.engine,
            Message {
                command,
                cancelled: Arc::new(AtomicBool::new(false)),
            },
        );
        assert!(self.engine.desktop.is_none());
        self.events.take()
    }

    fn active(mode: &str) -> Self {
        let mut fixture = Self::new(launch());
        let trace = fixture.send(drive(mode));
        assert_eq!(trace.len(), 1);
        assert_eq!(trace[0]["type"], "thinking");
        assert!(fixture.engine.task.as_ref().unwrap().drive());
        fixture
    }

    fn question(&mut self, id: &str, source: &str) -> Value {
        let trace = self.send(step(id, source));
        assert_eq!(trace.len(), 1);
        let event = &trace[0];
        assert_eq!(event["dir"], "event");
        assert_eq!(event["type"], "confirm");
        assert_eq!(event["task"], "p");
        let question = event["question"].as_str().unwrap();
        assert!(question.contains("Notes") && !question.contains("3 local frames"));
        let task = self.engine.task.as_ref().unwrap();
        let pending = task.waiting.as_ref().unwrap();
        assert_eq!(event["id"], pending.id);
        let Approval::Operation(op) = &pending.kind else {
            panic!("expected a scoped read")
        };
        assert!(op.stream.is_none());
        assert_eq!(op.id.as_deref(), Some(id));
        assert_eq!(op.data["kind"], READ);
        assert_eq!(op.data["app"], "Notes");
        event["id"].clone()
    }
}

#[test]
fn background_reads_are_named_single_use_and_never_fall_through_to_a_foreground_action() {
    for mode in ["act", "dry", "guide"] {
        let mut f = Fixture::new(background_drive::launch(std::path::Path::new("absent")));
        assert_eq!(f.send(drive(mode))[0]["type"], "thinking");
        for (i, code) in [
            "computer.click(at=(10,20))",
            "computer.read()",
            "computer.app('Notes').click(at=(10,20))",
            "computer.app('Notes').element(1).click()",
            "computer.app('Notes').read(full=False)",
            "computer.app(' Notes').read()",
            "computer.app('Notes').type('hello')",
            "computer.app('Notes').press_key('a')",
            "computer.plan_window('Notes')",
        ]
        .iter()
        .enumerate()
        {
            let trace = f.send(step(&format!("blocked-{i}"), code));
            assert_eq!(trace.len(), 1);
            assert_eq!(trace[0]["outcome"], "not_run");
            assert_eq!(trace[0]["note"], background_drive::REFUSAL);
        }
        let code = "computer.app('Notes').read()";
        let id = f.question("first", code);
        assert_eq!(f.send(deny(&id)).last().unwrap()["outcome"], "not_run");
        assert_eq!(f.send(step("first", code))[0]["outcome"], "not_run");
        let next = f.question("second", code);
        assert_ne!(next, id);
        let mut stale = deny(&id);
        stale["allow"] = json!(true);
        assert!(f.send(stale).is_empty());
        let trace = f.send(json!({"type":"input_settings","pause_on_input":false}));
        assert_eq!(trace[0]["outcome"], "not_run");
        assert_eq!(trace.last().unwrap()["type"], "thinking");
        assert!(f.send(deny(&next)).is_empty());
        // Without the pause the scope and the question of each read stay.
        assert_eq!(
            f.send(step("other", "computer.read()"))[0]["note"],
            background_drive::REFUSAL
        );
        let later = f.question("later", code);
        assert_ne!(later, next);
        let trace = f.send(json!({"type":"private_mode","on":true}));
        assert_eq!(trace.last().unwrap()["type"], "failed");
        assert!(f.engine.task.is_none());
        assert!(f.send(deny(&later)).is_empty());
    }
}

#[test]
fn editor_mode_requires_a_dedicated_directed_profile_and_a_plain_edit() {
    let dir = std::path::Path::new("absent");
    let enabled = background_drive::editor_launch(dir);
    let supported = cfg!(all(windows, feature = "native-runtime"));
    assert_eq!(background_drive::editor(&enabled), supported);
    assert!(background_drive::requested(&enabled));
    for (kind, text, accepted) in [
        ("type", "ทดสอบ Vayun", true),
        ("type", "x\n", false),
        ("type", "\u{2066}a", false),
        ("type", "x😀", false),
        ("key", "backspace", true),
        ("key", "End", true),
        ("key", "ArrowLeft", true),
        ("key", "space", true),
        ("key", "Ctrl+A", false),
        ("key", "Tab", false),
        ("key", "Ctrl+V", false),
        ("key", "Return", false),
        ("key", "Enter", false),
        ("key", "a", false),
        ("key", "Escape", false),
    ] {
        let v = json!({"version":1, "kind":kind, "app":"Notes", "text":text});
        assert!(!background_drive::permits(&background_drive::launch(dir), &v));
        assert!(!background_drive::permits(&background_drive::directed_launch(dir), &v));
        assert_eq!(
            background_drive::permits(&enabled, &v),
            supported && accepted,
            "{text:?}"
        );
        for (key, val) in [("app", Value::Null), ("element", json!(1)), ("global", json!(true))] {
            let mut other = v.clone();
            other[key] = val;
            assert!(!background_drive::permits(&enabled, &other));
        }
    }
    for arg in [
        "--private-drive",
        "--background-read",
        "--background-directed",
        "--no-pause-on-input",
        "--local-visual",
    ] {
        let mut different = enabled.clone();
        different.args.push(arg.into());
        assert!(!background_drive::valid(&different));
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn editor_settings_are_local_and_missing_evidence_cannot_authorize_typing() {
    let mut f = Fixture::new(background_drive::editor_launch(std::path::Path::new("absent")));
    f.send(drive("act"));
    let edit = "computer.app('Notes').type_text('abc')";
    assert_eq!(f.send(step("prior", edit))[0]["outcome"], "not_run");
    let trace = f.send(step("image", "computer.app('Notes').read(view='image')"));
    let approval = &trace[0];
    assert!(approval["id"].as_str().unwrap().starts_with("native-private-"));
    assert!(approval["question"].as_str().unwrap().contains("masks passwords"));
    let id = &approval["id"];
    f.send(deny(id));
    f.engine.task.as_mut().unwrap().observation = Some(("Notes".into(), Instant::now()));
    assert_eq!(f.send(step("missing", edit))[0]["outcome"], "not_run");
    assert!(f.engine.task.as_ref().unwrap().observation.is_none());
    assert_eq!(
        f.send(step("again", "computer.app('Notes').press_key('Enter')"))[0]["outcome"],
        "not_run"
    );
    let next = f.question("next", "computer.app('Notes').read(view='image')");
    let revoked = f.send(json!({"type":"input_settings","pause_on_input":false}));
    assert_eq!(revoked[0]["outcome"], "not_run");
    assert_eq!(revoked.last().unwrap()["type"], "thinking");
    assert!(f.send(deny(&next)).is_empty());
    assert_eq!(f.send(step("still", edit))[0]["outcome"], "not_run");
}

#[test]
fn directed_profile_keeps_read_only_and_other_workers_separate() {
    let dir = std::path::Path::new("absent");
    let config = background_drive::directed_launch(dir);
    assert!(background_drive::requested(&config));
    let supported = cfg!(all(windows, feature = "native-runtime"));
    assert_eq!(background_drive::valid(&config), supported);
    for flag in [
        "--background-read",
        "--private-drive",
        "--no-pause-on-input",
        "--cloud-bar",
        "--local-act",
    ] {
        let mut other = config.clone();
        other.args.push(flag.into());
        assert!(!background_drive::valid(&other));
    }
    for (code, allowed) in [
        ("computer.app('Notes').click(at=(10,20))", true),
        ("computer.app('Notes').element(1).click()", true),
        ("computer.click(at=(10,20))", false),
        ("computer.app('Notes').scroll('down', at=(10,20), pages=0.5)", true),
        ("computer.app('Notes').element(1).scroll('up')", true),
        ("computer.app('Notes').drag((1, 2), (3, 4))", true),
        ("computer.scroll('down', at=(10,20), pages=0.5)", false),
        ("computer.drag((1, 2), (3, 4))", false),
        ("computer.app('Notes').type_text('hello')", false),
        ("computer.app('Notes').press_key('a')", false),
        ("computer.app('Notes').click(ClickOption(count=2), at=(10,20))", true),
        (
            "computer.app('Notes').click(ClickOption(button='right'), at=(10,20))",
            true,
        ),
        ("computer.click(ClickOption(count=2), at=(10,20))", false),
        ("computer.click(ClickOption(button='right'), at=(10,20))", false),
    ] {
        let data = action::decode(code).unwrap_or_else(|| panic!("invalid fixture {code}"));
        assert!(!background_drive::permits(&background_drive::launch(dir), &data));
        assert_eq!(background_drive::permits(&config, &data), supported && allowed);
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn directed_requires_a_fresh_approved_image_and_its_driver_proof() {
    let mut f = Fixture::new(background_drive::directed_launch(std::path::Path::new("absent")));
    f.send(drive("act"));
    let click = "computer.app('Notes').click(at=(10,20))";
    assert_eq!(f.send(step("before", click))[0]["outcome"], "not_run");
    let id = f.question("read", "computer.app('Notes').read(view='image')");
    f.send(deny(&id));
    assert_eq!(f.send(step("denied", click))[0]["outcome"], "not_run");
    // Even a task-level timestamp cannot manufacture the driver's binding.
    f.engine.task.as_mut().unwrap().observation = Some(("Notes".into(), Instant::now()));
    assert_eq!(f.send(step("missing", click))[0]["outcome"], "not_run");
    assert!(f.engine.task.as_ref().unwrap().observation.is_none());
    let id = f.question("next", "computer.app('Notes').read(view='image')");
    let trace = f.send(json!({"type":"input_settings","pause_on_input":false}));
    assert_eq!(trace[0]["outcome"], "not_run");
    assert_eq!(trace.last().unwrap()["type"], "thinking");
    assert!(f.send(deny(&id)).is_empty());
    assert_eq!(f.send(step("still", click))[0]["outcome"], "not_run");
}

#[cfg(windows)]
#[test]
fn a_question_for_a_covered_control_names_the_effect_and_no_pointer() {
    use crate::native_agent::desktop::Script;
    let code = "computer.app('Notes').element(3).click()";
    let data = json!({"version":1,"kind":"click","app":"Notes","element":3});
    let place = " · checkbox \"Wrap\", now off, control 3, at (10, 20)";
    let directed = background_drive::directed_launch(std::path::Path::new("absent"));
    for (launch, control, sensitive) in [
        (directed.clone(), Some("one switch"), false),
        (directed.clone(), Some("one press"), true),
        (directed, None, false),
        (self::launch(), Some("one press"), false),
    ] {
        let covered = background_drive::directed(&launch);
        let mut f = Fixture::new(launch);
        let mut desktop = Desktop::new(std::path::Path::new("absent"));
        desktop.script = Some(Script {
            control,
            ..Script::default()
        });
        f.engine.desktop = Some(desktop);
        let question = f.engine.control_question(None, &data, [code, place], sensitive);
        let Some(effect) = control.filter(|_| covered) else {
            assert_eq!(question, None);
            continue;
        };
        let question = question.unwrap();
        assert_eq!(question.starts_with(CAUTION), sensitive);
        for part in [
            effect,
            "background window of Notes",
            code,
            place,
            "still the same control",
            "MCP client",
        ] {
            assert!(question.contains(part), "{part} {question}");
        }
        assert!(!question.contains("pointer"), "{question}");
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn a_read_of_text_names_the_controls_that_can_be_in_it() {
    for (view, named) in [("tree", true), ("both", true), ("image", false)] {
        // Nobody asks for the controls with "Visible pixels only", so the question does not name them.
        let mut f = Fixture::new(launch());
        f.engine.door = Door::Closed;
        f.send(drive("act"));
        let trace = f.send(step("r", &format!("computer.app('Notes').read(view='{view}')")));
        let question = trace.last().unwrap()["question"].as_str().unwrap().to_owned();
        assert!(!question.contains("controls"), "{question}");
        assert_eq!(question.contains("text recognized locally"), named, "{question}");

        let mut f = Fixture::new(launch());
        f.send(drive("act"));
        let full = if view == "tree" { ", full=True" } else { "" };
        let trace = f.send(step("r", &format!("computer.app('Notes').read(view='{view}'{full})")));
        let question = trace.last().unwrap()["question"].as_str().unwrap().to_owned();
        assert_eq!(
            question.contains("the names, states and text of its controls"),
            named,
            "{question}"
        );
        assert_eq!(question.contains("text recognized locally"), named, "{question}");
        assert!(question.contains("the window image"), "{question}");
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn classic_bar_has_no_batch_authority_and_edits_discard_the_old_prompt() {
    for (flag, mode) in [
        ("--local-visual", "act"),
        ("--local-act", "act"),
        ("--local-preview", "guide"),
        ("--local-dry", "dry"),
    ] {
        let mut config = launch();
        config.args = vec!["--native-agent".into(), flag.into(), "--classic-bar".into()];
        config.env = crate::model_ref::ModelRef::parse("ollama/offline-check")
            .unwrap()
            .env()
            .into();
        let unpacked = crate::native_agent::classic::unpack(&config, true, false, false)
            .unwrap()
            .unwrap();
        let mut f = Fixture::new(unpacked);
        f.engine.classic = true;
        f.engine.local_bar = Some(Arc::new(|_| panic!("notes read")));
        f.engine.captures = None;
        let start = json!({"dir":"command","type":"start","task":"p","mode":mode,"text":"inspect Notes","ui":["confirm_picture"]});
        let mut other = start.clone();
        other["notes"] = json!({"Notes":["private"]});
        assert_eq!(f.send(other).last().unwrap()["type"], "failed");
        let trace = f.send(start);
        let ask = trace.last().unwrap();
        assert_eq!(ask["type"], "confirm", "{flag}");
        assert!(ask["question"].as_str().unwrap().starts_with("Classic mode."));
        assert!(!f.engine.bar_plans(f.engine.task.as_ref().unwrap()));
        let changed = f.send(json!({"dir":"command","type":"follow_up","task":"p","text":"another task","steer":true,"ui":["confirm_picture"]}));
        assert!(changed
            .iter()
            .any(|e| e["type"] == "steer" && e["state"] == "not_taken"));
        assert_eq!(changed.last().unwrap()["type"], "failed");
        assert!(f.send(deny(&ask["id"])).is_empty());
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn private_bar_needs_fresh_consent_and_revokes_before_any_desktop_work() {
    let mut config = launch();
    config.args[1] = "--private-visual".into();
    config.env = crate::model_ref::ModelRef::parse("ollama/offline-check")
        .unwrap()
        .env()
        .into();
    let start =
        json!({"dir":"command","type":"start","task":"p","mode":"act","text":"inspect Notes","ui":["confirm_picture"]});
    for revoke in [
        json!({"type":"private_mode","dir":"command","on":false}),
        json!({"type":"input_settings","dir":"command","pause_on_input":true}),
    ] {
        let mut f = Fixture::new(config.clone());
        assert_eq!(f.send(start.clone()).last().unwrap()["type"], "failed");
        f.engine.local_bar = Some(Arc::new(|_| panic!("notes read")));
        assert_eq!(f.send(start.clone()).last().unwrap()["type"], "failed");
        f.engine.captures = None;
        for (key, bad) in [
            ("type", json!("drive")),
            ("type", json!("follow_up")),
            ("background", json!(true)),
            ("notes", json!({"Notes":["two\nlines"]})),
        ] {
            let mut wrong = start.clone();
            wrong[key] = bad;
            assert_eq!(f.send(wrong).last().unwrap()["type"], "failed");
        }
        let mut noted = start.clone();
        noted["text"] = json!("Copy it to Mail");
        noted["notes"] = json!({"Notes":["a"], "Mail":["b", "c"]});
        let trace = f.send(noted);
        let ask = trace.last().unwrap();
        assert_eq!(ask["type"], "confirm");
        assert!(ask["id"].as_str().unwrap().starts_with("native-private-"));
        let question = ask["question"].as_str().unwrap();
        assert!(
            question.starts_with("Include 1 saved app note(s) for the selected app “Notes” with each call to ollama/")
        );
        assert!(question.contains("Private app “Notes”"));
        assert!(!f.engine.bar_plans(f.engine.task.as_ref().unwrap()));
        assert!(!f
            .engine
            .within_scope(&json!({"version":1,"kind":"read","app":"Mail","view":"image"})));
        assert!(f
            .engine
            .within_scope(&json!({"version":1,"kind":"read","app":"Notes","view":"image"})));
        assert!(f
            .send(json!({"type":"set_mode","dir":"command","mode":"guide"}))
            .is_empty());
        let kept = revoke["type"] == "input_settings";
        let trace = f.send(revoke);
        assert_eq!(trace.last().unwrap()["type"], if kept { "thinking" } else { "failed" });
        assert!(f.send(deny(&ask["id"])).is_empty());
        assert_eq!(f.engine.task.as_ref().is_some_and(|task| task.paused), kept);
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn background_bar_needs_typed_consent_and_cannot_become_foreground() {
    let mut config = launch();
    config.args = vec!["--native-agent".into(), "--background-visual".into()];
    config.env = crate::model_ref::ModelRef::parse("ollama/offline-check")
        .unwrap()
        .env()
        .into();
    assert!(crate::native_agent::follow_up_model(&config).is_none());
    let start = json!({"dir":"command","type":"start","task":"p","mode":"act","text":"inspect Notes","background":true,"ui":["confirm_picture"]});
    let mut f = Fixture::new(config);
    assert_eq!(f.send(start.clone()).last().unwrap()["type"], "failed");
    f.engine.local_bar = Some(Arc::new(|_| panic!("unexpected note read")));
    f.engine.captures = None;
    for (key, value) in [
        ("background", json!(false)),
        ("mode", json!("guide")),
        ("type", json!("follow_up")),
        ("notes", json!({"Notes":["two\nlines"]})),
        ("type", json!("drive")),
        ("previous_summary", json!("unknown")),
    ] {
        let mut invalid = start.clone();
        invalid[key] = value;
        assert_eq!(f.send(invalid).last().unwrap()["type"], "failed");
    }
    let mut noted = start;
    noted["notes"] = json!({"Notes":["a"], "Mail":["b", "c"]});
    let trace = f.send(noted);
    let event = trace.last().unwrap();
    assert_eq!(event["type"], "confirm");
    assert!(event["id"].as_str().unwrap().starts_with("native-private-"));
    let question = event["question"].as_str().unwrap();
    assert!(question.starts_with("Include 1 saved app note(s) for apps named in this request or in front "));
    assert!(question.contains("background window"));
    assert!(!f.engine.bar_plans(f.engine.task.as_ref().unwrap()));
    assert!(!f
        .engine
        .within_scope(&json!({"version":1,"kind":"read","app":"Notes","view":"tree","full":true})));
    // Act is for the next task. This one stays in the background.
    assert!(f
        .send(json!({"type":"set_mode","dir":"command","mode":"act","background":false}))
        .is_empty());
    assert!(f.engine.hands_free() && f.engine.task.as_ref().unwrap().waiting.is_some());
    let trace = f.send(json!({"type":"private_mode","dir":"command","on":false}));
    assert_eq!(trace.last().unwrap()["type"], "failed");
    assert!(f.send(deny(&event["id"])).is_empty());
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn handoff_requires_a_claimed_origin_and_never_consumes_bar_context_or_a_stream() {
    use crate::native_agent::Backend;
    let start =
        json!({"dir":"command","type":"start","task":"p","mode":"act","text":"Read Notes","ui":["confirm_picture"]});
    for flag in [background_drive::HANDOFF, background_drive::HANDOFF_EDITOR] {
        let mut config = launch();
        config.args = vec!["--native-agent".into(), flag.into()];
        config.env = crate::model_ref::ModelRef::parse("lmstudio/offline-check")
            .unwrap()
            .env()
            .into();
        assert!(Backend::start(&config, |_| panic!(), || {}).is_err());
        for marker in [
            "--reply-language=th",
            "--local-visual",
            "--handoff-plan",
            "--background-read",
        ] {
            let mut forged = config.clone();
            forged.args.push(marker.into());
            assert!(!background_drive::valid_handoff(&forged));
            assert!(Backend::start_visual_handoff(&forged, |_| panic!(), || {}).is_err());
        }
        let mut f = Fixture::new(config);
        f.engine.background_handoff = true;
        assert_eq!(f.send(start.clone()).last().unwrap()["type"], "failed");
        f.engine.captures = None;
        f.engine.local_bar = Some(Arc::new(|_| panic!("no local note reads")));
        assert_eq!(f.send(start.clone()).last().unwrap()["type"], "failed");
        f.engine.local_bar = None;
        f.engine.background_handoff = false;
        assert_eq!(f.send(start.clone()).last().unwrap()["type"], "failed");
        f.engine.background_handoff = true;
        for (key, value) in [
            ("type", json!("drive")),
            ("type", json!("follow_up")),
            ("background", json!(true)),
            ("mode", json!("dry")),
            ("language", json!("th")),
            ("notes", json!({"Notes":["private"]})),
            ("front_app", json!("Notes")),
            ("previous_summary", json!("previous")),
            ("allow", json!(true)),
            ("ui", json!([])),
        ] {
            let mut invalid = start.clone();
            invalid[key] = value;
            assert_eq!(f.send(invalid).last().unwrap()["type"], "failed");
        }
        let trace = f.send(start.clone());
        let event = trace.last().unwrap();
        assert_eq!(event["type"], "confirm");
        assert!(event["id"].as_str().unwrap().starts_with("native-private-"));
        assert!(!f.engine.bar_plans(f.engine.task.as_ref().unwrap()));
        let read = json!({"version":1,"kind":"read","app":"Notes","view":"image"});
        assert!(f.engine.within_scope(&read));
        f.engine.background_handoff = false;
        assert!(!f.engine.within_scope(&read));
        f.engine.background_handoff = true;
        let revoke = json!({"dir":"command","type":"private_mode","on":true});
        assert_eq!(f.send(revoke).last().unwrap()["type"], "failed");
        assert!(f.send(deny(&event["id"])).is_empty());
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn extended_background_planning_still_requires_one_local_approval_per_action() {
    for (flag, extended, edits) in [
        (background_drive::BAR, false, false),
        (background_drive::GESTURE_BAR, true, false),
        (background_drive::EDITOR_BAR, true, true),
        (background_drive::HANDOFF, true, false),
        (background_drive::HANDOFF_EDITOR, true, true),
    ] {
        let mut config = launch();
        config.args = vec!["--native-agent".into(), flag.into()];
        config.env = crate::model_ref::ModelRef::parse("ollama/offline-check")
            .unwrap()
            .env()
            .into();
        let remote = background_drive::handoff(&config);
        let mut f = Fixture::new(config);
        if remote {
            f.engine.background_handoff = true;
        } else {
            f.engine.local_bar = Some(Arc::new(|_| panic!("unexpected note read")));
        }
        f.engine.captures = None;
        let trace = f.send(json!({"dir":"command","type":"start","task":"p","mode":"act",
            "text":"inspect Notes","background":!remote,"ui":["confirm_picture"]}));
        let event = trace.last().unwrap();
        assert_eq!(event["type"], "confirm");
        assert!(event["id"].as_str().unwrap().starts_with("native-private-"));
        let question = event["question"].as_str().unwrap();
        assert_eq!(question.contains("scroll"), extended);
        assert_eq!(question.contains("at most one edit"), edits);
        assert_eq!(question.contains("show typed text"), edits);
        assert_eq!(question.contains("MCP client"), remote);
        assert_eq!(question.contains("summary"), remote);
        for (action, ok) in [
            (json!({"kind":"click","x":1,"y":3}), true),
            (json!({"kind":"right_click","x":1,"y":3}), extended),
            (json!({"kind":"double_click","x":1,"y":3}), extended),
            (
                json!({"kind":"scroll","x":1,"y":3,"direction":"up","pages":0.5}),
                extended,
            ),
            (json!({"kind":"drag","x":1,"y":3,"end_x":4,"end_y":6}), extended),
            (json!({"kind":"type","text":"abc"}), edits),
            (json!({"kind":"key","text":"Home"}), edits),
            (json!({"kind":"type","text":"abc","element":1}), false),
            (json!({"kind":"key","text":"Ctrl+V"}), false),
            (json!({"kind":"key","text":"Return"}), false),
            (json!({"kind":"click","element":3}), false),
        ] {
            let mut data = action;
            data["app"] = json!("Notes");
            data["version"] = json!(1);
            assert_eq!(f.engine.within_scope(&data), ok, "{data}");
            data.as_object_mut().unwrap().remove("app");
            assert!(!f.engine.within_scope(&data));
        }
        let refused = f.send(deny(&event["id"]));
        assert_eq!(refused.last().unwrap()["type"], "stopped");
        assert!(refused.iter().all(|v| v["type"] != "confirm"));
        assert!(f.send(deny(&event["id"])).is_empty());
        assert!(f.engine.task.is_none());
    }
}

#[test]
fn background_approval_describes_covered_pixels_and_revokes_on_scope_changes() {
    let mut f = Fixture::new(background_drive::launch(std::path::Path::new("absent")));
    f.send(drive("act"));
    let trace = f.send(step("image", "computer.app('Notes').read(view='image')"));
    let question = trace[0]["question"].as_str().unwrap();
    assert!(trace[0]["id"].as_str().unwrap().starts_with("native-visual-"));
    assert!(question.contains("another window covers it") && question.contains("MCP client"));
    assert!(!question.contains("recognized") && !question.contains("foreground"));
    let trace = f.send(json!({"type":"private_mode","on":true}));
    assert_eq!(trace.last().unwrap()["type"], "failed");
    assert!(f.engine.task.is_none());
}

#[test]
fn background_read_worker_never_admits_a_planner_or_background_task_command() {
    for msg in [
        json!({"dir":"command","type":"start","task":"p","mode":"act","text":"check"}),
        json!({"dir":"command","type":"drive","task":"p","mode":"act","background":true}),
        json!({"dir":"command","type":"drive","task":"p","mode":"act","early":true}),
        json!({"dir":"command","type":"drive","task":"p","mode":"act","steer":"bad"}),
    ] {
        let mut f = Fixture::new(background_drive::launch(std::path::Path::new("absent")));
        assert_eq!(f.send(msg).last().unwrap()["type"], "failed");
        assert!(f.engine.task.is_none());
    }
}

#[test]
fn drive_pauses_on_verification_and_only_a_new_complete_read_of_the_same_app_clears_review() {
    let mut f = Fixture::active("act");
    let mut task = f.engine.task.take().unwrap();
    task.observation = Some(("Notes".into(), Instant::now()));
    let block = |text: &str| json!({"type":"text","text":text});
    let note = f
        .engine
        .review_read(
            &mut task,
            "Notes",
            &[block("1 visual Please verify you are human\n2 visual Private text")],
        )
        .unwrap();
    assert!(task.paused && task.observation.is_none());
    assert!(note.contains("Verification required") && !note.contains("Private text"));
    f.engine.task = Some(task);
    let trace = f.events.take();
    assert_eq!(trace.len(), 1);
    assert_eq!(trace[0]["type"], "paused");
    assert!(!trace[0].to_string().contains("Private text"));
    let read = "computer.app('Notes').read()";
    assert_eq!(f.send(step("paused", read))[0]["outcome"], "not_run");
    assert_eq!(f.send(json!({"type":"resume","task":"p"}))[0]["type"], "resumed");
    for (id, code) in [
        ("other", "computer.app('Mail').read()"),
        ("image", "computer.app('Notes').read(view='image')"),
        ("press", "computer.app('Notes').element(1).click()"),
        ("partial", "computer.app('Notes').read(full=False)"),
        ("list", "computer.list_apps()"),
    ] {
        let denied = f.send(step(id, code));
        assert_eq!(denied[0]["outcome"], "not_run");
        assert_eq!(denied[0]["note"], review::LOOK);
    }
    let id = f.question("retry", read);
    f.send(deny(&id));
    let mut task = f.engine.task.take().unwrap();
    for response in ["Window image only", "Window 1, App: Notes; Visual: abc\nTree: full"] {
        assert!(f.engine.review_read(&mut task, "Notes", &[block(response)]).is_some());
        assert!(task.review.is_some() && task.observation.is_none());
    }
    assert!(f
        .engine
        .review_read(
            &mut task,
            "Notes",
            &[block("Window 1, App: Notes; Visual: abc\nTree: full\n1 visual Done")]
        )
        .is_none());
    assert!(task.review.is_none() && !task.paused && f.engine.desktop.is_none());
}

#[test]
fn drive_retry_after_applies_across_settings_and_does_not_schedule_a_retry() {
    let mut f = Fixture::active("act");
    let mut task = f.engine.task.take().unwrap();
    let blocked = [json!({"type":"text","text":"1 visual HTTP 429\n2 visual Retry-After: 3600"})];
    let note = f.engine.review_read(&mut task, "Notes", &blocked).unwrap();
    assert!(note.contains("Wait 3600 seconds"));
    f.engine.task = Some(task);
    f.events.take();
    f.send(
        json!({"dir":"command","type":"input_settings","pause_on_input":true,"confirm_all":true,"confirm_risky":true}),
    );
    let trace = f.send(json!({"type":"resume","task":"p"}));
    assert_eq!(trace.len(), 1);
    assert_eq!(trace[0]["type"], "paused");
    assert!(trace[0]["reason"].as_str().unwrap().contains("Wait "));
    let task = f.engine.task.as_ref().unwrap();
    assert!(task.paused && task.waiting.is_none() && task.review.is_some());
    assert_eq!(f.send(json!({"type":"stop","task":"p"}))[0]["type"], "stopped");
    assert!(f.engine.task.is_none());
}

#[test]
fn named_reads_need_a_new_local_prompt_in_every_mode() {
    for mode in ["act", "dry", "guide"] {
        let mut f = Fixture::active(mode);
        let mut old = None;
        for (index, action) in [
            json!({"version":1,"kind":"read","app":"Notes","view":"image"}),
            json!({"version":1,"kind":"read","app":"Notes","view":"tree","full":true}),
            json!({"version":1,"kind":"read","app":"Notes","view":"both"}),
            json!({"version":1,"kind":"read","app":"Notes"}),
        ]
        .iter()
        .enumerate()
        {
            let id = index.to_string();
            let code = action::render(action).unwrap();
            let new = f.question(&id, &code);
            if let Some(prior) = old {
                assert_ne!(new, prior);
                assert!(f.send(deny(&prior)).is_empty());
            }
            let output = f.send(deny(&new));
            assert!(output.iter().any(|v| v["id"] == id && v["outcome"] == "not_run"));
            assert!(f.engine.task.as_ref().unwrap().observation.is_none());
            old = Some(new);
        }
        let legacy = f.question("legacy", "computer.app('Notes').read()");
        assert_ne!(legacy, old.unwrap());
        assert_eq!(f.send(deny(&legacy)).last().unwrap()["outcome"], "not_run");
    }
}

#[test]
fn private_steps_cannot_enumerate_escape_or_use_an_alias_even_in_preview() {
    for mode in ["act", "dry", "guide"] {
        for source in [
            "computer.read()",
            "computer.list_apps()",
            "computer.app('Other').read()",
            "computer.app('notes').read()",
            "computer.app('Notes.exe').read()",
            "computer.app('Notes Helper').read()",
            "computer.app('Notes ').read()",
            "computer.app('Notes\u{202e}').read()",
            "computer.app('Notes').read(); computer.read()",
            "computer.app(name).read()",
            "computer.app('Notes').unknown()",
            "computer.app('Other').click(at=(2, 3))",
            "computer.click(at=(2, 3))",
            "computer.app('Other').type_text('sample')",
            "computer.point((1, 1))",
            "unknown",
        ] {
            let mut f = Fixture::active(mode);
            let trace = f.send(step("outside", source));
            assert_eq!(trace.len(), 1, "{mode} {source}");
            assert_eq!(trace[0]["outcome"], "not_run", "{mode} {source}");
            assert!(f.engine.task.as_ref().unwrap().waiting.is_none());
        }
    }
}

#[test]
fn a_plan_cannot_confirm_the_scoped_window_without_the_proof_of_the_desktop() {
    for (app, note) in [
        ("Notes", EXPIRED),
        ("Other", crate::native_agent::private_drive::REFUSAL),
    ] {
        let mut f = Fixture::active("act");
        // A synthetic freshness marker isolates the scope check. The desktop
        // stays absent, so a fall-through to the foreground probe yields EXPIRED.
        f.engine.task.as_mut().unwrap().observation = Some((app.into(), Instant::now()));
        let source = format!(r#"print(computer.list_windows(app_name="{app}"))"#);
        let trace = f.send(step("guard", &source));
        assert_eq!(trace.len(), 1);
        assert_eq!(trace[0]["outcome"], "not_run");
        assert_eq!(trace[0]["note"], note);
        assert!(f.engine.task.as_ref().unwrap().observation.is_none());
    }
}

#[test]
fn a_paused_read_cannot_be_settled_after_resume_or_by_another_task() {
    let mut f = Fixture::active("act");
    let code = "computer.app('Notes').read()";
    let first = f.question("one", code);
    let paused = f.send(json!({"type":"pause","task":"p"}));
    assert!(paused.iter().any(|v| v["id"] == "one" && v["outcome"] == "not_run"));
    assert!(f.engine.task.as_ref().unwrap().waiting.is_none());
    let resumed = f.send(json!({"type":"resume","task":"p"}));
    assert!(!resumed.iter().any(|v| v["type"] == "confirm"));
    assert_eq!(f.send(step("one", code))[0]["outcome"], "not_run");
    let fresh = f.question("two", code);
    assert_ne!(first, fresh);
    let mut other = deny(&fresh);
    other["task"] = json!("unrelated");
    assert!(f.send(other).is_empty());
    assert!(f.send(deny(&first)).is_empty());
    assert_eq!(f.send(deny(&fresh)).last().unwrap()["id"], "two");
}

#[test]
fn either_private_mode_transition_revokes_the_pending_read_and_ends_its_owner() {
    for on in [true, false] {
        let mut f = Fixture::active("act");
        let id = f.question("one", "computer.app('Notes').read()");
        let trace = f.send(json!({"type":"private_mode","on":on,"app":"Other"}));
        assert!(trace.iter().any(|v| v["dir"] == "reply" && v["id"] == "one"));
        assert!(trace
            .iter()
            .any(|v| matches!(v["type"].as_str(), Some("failed" | "stopped"))));
        assert!(f.engine.task.is_none());
        assert!(f.send(deny(&id)).is_empty());
        assert_eq!(
            f.send(step("late", "computer.app('Notes').read()"))[0]["outcome"],
            "no_task"
        );
    }
}

fn rejected(config: Invocation, command: Value) {
    let mut f = Fixture::new(config);
    let trace = f.send(command);
    assert!(f.engine.task.is_none());
    assert!(trace.iter().all(|v| v["type"] != "confirm"));
    assert_eq!(trace.last().unwrap()["type"], "failed");
}

#[test]
fn invalid_private_invocations_cannot_fall_through_to_another_worker() {
    for scope in [
        "",
        " ",
        " Notes",
        "Notes ",
        "No\ntes",
        "Notes\u{202e}",
        "--fake",
        &"a".repeat(257),
    ] {
        let mut config = launch();
        config.args[2] = scope.into();
        rejected(config, drive("act"));
    }
    let mut config = launch();
    config.args.pop();
    rejected(config, drive("act"));
    let mut config = launch();
    config.args = vec!["--native-agent".into(), "--private-drive=Notes".into()];
    rejected(config, drive("act"));
    for extra in [
        "--private-drive",
        "--private-app",
        "--fake",
        "--demo-drive",
        "--no-pause-on-input",
        "--local-visual",
        "--local-preview",
        "--cloud-handoff",
        "--restricted",
        "Other",
    ] {
        let mut config = launch();
        config.args.push(extra.into());
        rejected(config, drive("act"));
    }
    let mut config = launch();
    config.env.push(("VAYUN_PROVIDER".into(), "ollama".into()));
    rejected(config, drive("act"));
    let mut config = launch();
    config.program = "unexpected".into();
    rejected(config, drive("act"));
}

#[test]
fn scoped_worker_rejects_planning_and_unsupported_drive_modes() {
    for (key, value) in [
        ("type", json!("start")),
        ("type", json!("follow_up")),
        ("mode", json!("unknown")),
        ("background", json!(true)),
        ("early", json!(true)),
        ("steer", json!(true)),
    ] {
        let mut request = drive("act");
        request[key] = value;
        rejected(launch(), request);
    }
}

fn probe(id: &str, app: &str) -> Value {
    let mut msg = step(id, &format!("print(computer.list_windows(app_name={}))", json!(app)));
    msg["risky"] = json!(false);
    msg
}

#[test]
fn run_plan_confirms_only_the_approved_window_of_the_worker_and_asks_for_the_rest() {
    let dir = std::path::Path::new("absent");
    let directed = cfg!(all(windows, feature = "native-runtime"));
    for (config, label) in [
        (private_drive::launch(dir, "Notes"), "app=0 window=7 foreground"),
        (background_drive::directed_launch(dir), "app=0 window=7 background"),
    ] {
        let background = label.ends_with("background");
        if background && !directed {
            continue;
        }
        let mut f = Fixture::new(config);
        f.send(drive("act"));
        // Before an approved read there is no window to confirm.
        let trace = f.send(probe("early", "Notes"));
        assert_eq!((trace.len(), &trace[0]["outcome"]), (1, &json!("not_run")));
        assert_eq!(trace[0]["note"], EXPIRED);
        let read = |f: &mut Fixture, age: Duration| {
            let at = Instant::now().checked_sub(age).unwrap();
            f.engine.task.as_mut().unwrap().observation = Some(("Notes".into(), at));
        };
        // The worker's own time is not the desktop's proof of a window.
        read(&mut f, Duration::ZERO);
        assert_eq!(f.send(probe("no-desktop", "Notes"))[0]["outcome"], "not_run");
        assert!(f.engine.task.as_ref().unwrap().observation.is_none());

        f.engine.window_answer = Some(if background {
            |_| Ok("app=0 window=7 background".into())
        } else {
            |_| Ok("app=0 window=7 foreground".into())
        });
        read(&mut f, Duration::ZERO);
        let trace = f.send(probe("window", "Notes"));
        assert_eq!(trace.len(), 1, "a look at the approved window asks nothing");
        assert_eq!(trace[0]["outcome"], "ran");
        assert_eq!(trace[0]["content"][0]["text"], label);
        // It neither uses up nor renews the read, and never repeats an id.
        assert!(f.engine.task.as_ref().unwrap().observation.is_some());
        assert_eq!(f.send(probe("window", "Notes"))[0]["outcome"], "not_run");
        // The first step of the plan still asks.
        f.question("click", "computer.app('Notes').read(view='tree', full=True)");
        f.send(json!({"type":"pause","task":"p"}));
        assert_eq!(f.send(probe("paused", "Notes"))[0]["outcome"], "not_run");
        f.send(json!({"type":"resume","task":"p"}));

        // Another app, an old read, another form of the call and a changed
        // window never confirm anything.
        read(&mut f, Duration::ZERO);
        assert_eq!(f.send(probe("other", "Mail"))[0]["outcome"], "not_run");
        read(&mut f, FRESH + Duration::from_secs(1));
        assert_eq!(f.send(probe("old", "Notes"))[0]["note"], EXPIRED);
        read(&mut f, Duration::ZERO);
        let mut marked = probe("marked", "Notes");
        marked["risky"] = json!(true);
        assert_eq!(f.send(marked)[0]["outcome"], "not_run");
        // The names of all apps are never part of the plan. Private mode has
        // none to give, and any other worker asks its own question.
        if background {
            let ask = f.send(step("list", "computer.list_apps()"));
            assert_eq!((ask.len(), &ask[0]["type"]), (1, &json!("confirm")));
            f.send(json!({"type":"answer","task":"p","id":ask[0]["id"],"allow":false}));
        } else {
            assert_eq!(f.send(step("list", "computer.list_apps()"))[0]["outcome"], "not_run");
        }
        f.engine.window_answer = Some(|_| Err(EXPIRED));
        read(&mut f, Duration::ZERO);
        assert_eq!(f.send(probe("moved", "Notes"))[0]["outcome"], "not_run");
        assert!(f.engine.task.as_ref().unwrap().observation.is_none());
    }
    // A read-only background worker keeps no window.
    let mut f = Fixture::new(background_drive::launch(dir));
    f.engine.window_answer = Some(|_| panic!("no window to answer from"));
    f.send(drive("act"));
    f.engine.task.as_mut().unwrap().observation = Some(("Notes".into(), Instant::now()));
    assert_eq!(f.send(probe("read-only", "Notes"))[0]["note"], background_drive::REFUSAL);
}
