//! Simulated responses only. Never send an image to an actual provider.
use super::*;

fn spec() -> Invocation {
    let mut invocation = launch("ollama");
    invocation.args[1] = visual::BACKGROUND.into();
    invocation
}

fn read_image() -> Value {
    json!({"version":1,"kind":"read","app":"Notes","view":"image"})
}

fn click() -> Value {
    json!({"version":1,"kind":"click","app":"Notes","x":1039,"y":1179})
}

fn extended() -> Invocation {
    let mut launch = spec();
    launch.args[1] = crate::native_agent::background_drive::GESTURE_BAR.into();
    launch
}

fn editor() -> Invocation {
    let mut launch = spec();
    launch.args[1] = crate::native_agent::background_drive::EDITOR_BAR.into();
    launch
}

fn edits() -> [Value; 2] {
    [
        json!({"version":1,"kind":"type","app":"Notes","text":"ข้อความทดสอบ"}),
        json!({"version":1,"kind":"key","app":"Notes","text":"Page_Down"}),
    ]
}

#[test]
fn only_the_exact_editor_profile_can_propose_a_focused_edit() {
    use crate::native_agent::{background_drive, follow_up_model};
    let enabled = cfg!(all(windows, feature = "native-runtime"));
    let mut config = editor();
    assert_eq!(visual_model(&config).is_some(), enabled);
    assert!(follow_up_model(&config).is_none());
    assert!(overlay_model(&config, background_drive::GESTURE_BAR).is_none());
    for action in edits() {
        for restricted in [spec(), extended()] {
            assert!(!background_drive::planner_input(&restricted, &action));
        }
        assert_eq!(background_drive::planner_input(&config, &action), enabled);
    }
    for action in extra_inputs() {
        assert_eq!(background_drive::planner_input(&config, &action), enabled);
    }
    config.args.push("--reply-language=th".into());
    assert_eq!(visual_model(&config).is_some(), enabled);
    config.args.push("--local-visual".into());
    assert!(Planner::new(&config, GOAL).is_err());
    let mut malformed = editor();
    malformed.args[1].push_str("=1");
    assert!(Planner::new(&malformed, GOAL).is_err());
    let mut remote = editor();
    remote.env[0].1 = "openai".into();
    assert!(Planner::new(&remote, GOAL).is_err());
}

#[test]
fn editing_requires_a_named_image_with_feedback_and_an_exact_driver_action() {
    let size = Some([1040, 1180]);
    let seen = VecDeque::from([json!({"action":read_image(),"feedback":LABEL})]);
    for action in edits() {
        assert!(visual::eligible_edit(&action, &seen, size));
        assert!(!visual::eligible_edit(&action, &seen, None));
        assert!(!visual::eligible_edit(&action, &seen, Some([0, 1180])));
        assert!(!visual::eligible_edit(&action, &VecDeque::new(), size));
        for last in [
            json!({"action":read_image()}),
            json!({"action":read_image(),"feedback":" "}),
            json!({"action":click(),"feedback":LABEL}),
            json!({"action":{"version":1,"kind":"read","app":"Notes","view":"tree"},"feedback":LABEL}),
        ] {
            assert!(!visual::eligible_edit(&action, &VecDeque::from([last]), size));
        }
        for (field, value) in [
            ("version", json!(2)),
            ("app", json!("notes")),
            ("app", json!("Other")),
            ("app", Value::Null),
            ("text", json!("")),
            ("text", json!("a\nb")),
            ("text", json!("a\u{200b}b")),
            ("text", json!("x".repeat(201))),
            ("element", json!(2)),
            ("focus", json!(true)),
            ("x", json!(0)),
            ("steps", json!([])),
        ] {
            let mut bad = action.clone();
            bad[field] = value;
            assert!(!visual::eligible_edit(&bad, &seen, size));
        }
    }
    let [_, mut key] = edits();
    for text in ["Return", "Enter", "Tab", "F1", "Esc", "Ctrl+Left", "Shift+Delete", "a"] {
        key["text"] = json!(text);
        assert!(!visual::eligible_edit(&key, &seen, size));
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn the_edit_receipt_is_private_and_its_budget_survives_history_eviction() {
    let token = AtomicBool::new(false);
    for action in edits() {
        let mut planner = Planner::new(&editor(), GOAL).unwrap();
        planner.enable_bar_plans();
        assert_eq!(planner.batch_capacity(MAX_TURNS), 0);
        let initial = planner.next_with(None, None, &token, async |_, _, request, _| {
            let Request::LocalVisual(bytes, None) = request else {
                panic!()
            };
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            let rules = body["messages"][0]["content"].as_str().unwrap();
            assert!(rules.contains("At most one edit") && rules.contains("already focused"));
            assert!(!rules.contains("run_plan"));
            Ok(Turn::Action(read_image()))
        });
        assert!(matches!(initial, Ok(Turn::Action(a)) if a == read_image()));
        let edit = wire(
            &mut planner,
            Some("Private field before"),
            Some(image("Notes")),
            json!({"action":action}),
        );
        assert!(matches!(edit, Ok(Turn::Action(a)) if a == action));
        let verify = planner.verification("Private dispatch receipt", &token).unwrap();
        assert!(matches!(verify, Turn::Action(a) if a == read_image()));
        let after = planner.next_with(
            Some("Private field after"),
            Some(image("Notes")),
            &token,
            async |_, _, request, _| {
                let Request::LocalVisual(bytes, Some(frame)) = request else {
                    panic!()
                };
                assert_eq!(frame.capacity, 0);
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                let user = body["messages"][1]["content"][0]["text"].as_str().unwrap();
                assert!(!user.contains("Private field") && !user.contains("Private dispatch receipt"));
                assert!(!user.contains(action["text"].as_str().unwrap()));
                let history: Value = serde_json::from_str(user).unwrap();
                let sent = &history["recent_steps"][1]["action"];
                assert_eq!(*sent, json!({"app":"Notes","kind":action["kind"],"version":1}));
                assert_eq!(history["recent_steps"][2]["action"], read_image());
                assert!(!body["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("At most one edit"));
                Ok(Turn::Action(click()))
            },
        );
        assert!(matches!(after, Ok(Turn::Action(a)) if a == click()));
        planner.verification("Click dispatched", &token).unwrap();
        // Read until the edit has left the bounded history.
        for _ in 0..HISTORY {
            wire(
                &mut planner,
                Some(LABEL),
                Some(image("Notes")),
                json!({"action":read_image()}),
            )
            .unwrap();
        }
        assert_eq!(planner.conversation.history.len(), HISTORY);
        assert!(planner.conversation.history.iter().all(|s| !visual::edit(&s["action"])));
        let replay = wire(
            &mut planner,
            Some(LABEL),
            Some(image("Notes")),
            json!({"action":action}),
        );
        assert!(matches!(replay, Err(INVALID)));
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn an_edit_cannot_be_replayed_after_pause_or_verified_with_another_window() {
    let [typed, key] = edits();
    for paused in [false, true] {
        let mut planner = Planner::new(&editor(), GOAL).unwrap();
        wire(&mut planner, None, None, json!({"action":read_image()})).unwrap();
        wire(&mut planner, Some(LABEL), Some(image("Notes")), json!({"action":typed})).unwrap();
        if paused {
            assert_eq!(planner.reobserve().unwrap(), read_image());
            let retry = wire(&mut planner, Some(LABEL), Some(image("Notes")), json!({"action":key}));
            assert!(matches!(retry, Err(INVALID)));
        } else {
            planner.verification("Dispatched", &AtomicBool::new(false)).unwrap();
            let failed = planner.next_with(
                Some(LABEL),
                Some(image("Other")),
                &AtomicBool::new(false),
                async |_, _, _, _| panic!("wrong window reached the model"),
            );
            assert!(failed.is_err());
        }
    }
}

fn extra_inputs() -> [Value; 4] {
    let [scroll, drag] = gestures();
    let mut right = click();
    right["kind"] = json!("right_click");
    let mut double = click();
    double["kind"] = json!("double_click");
    [right, double, scroll, drag]
}

#[test]
fn the_extended_background_profile_is_exclusive_and_never_requests_a_foreground_model() {
    use crate::native_agent::{background_drive, follow_up_model};
    let enabled = cfg!(all(windows, feature = "native-runtime"));
    let mut config = extended();
    assert!(background_drive::bar(&config));
    assert_eq!(visual_model(&config).is_some(), enabled);
    assert!(overlay_model(&config, "--local-visual").is_none());
    assert!(follow_up_model(&config).is_none());
    for action in extra_inputs() {
        assert!(!background_drive::planner_input(&spec(), &action));
        assert_eq!(background_drive::planner_input(&config, &action), enabled);
    }
    config.args.push("--reply-language=th".into());
    assert_eq!(Planner::new(&config, GOAL).is_ok(), enabled);
    for extra in [
        "--local-visual",
        "--background-visual",
        "--private-visual",
        "--no-pause-on-input",
    ] {
        let mut forged = extended();
        forged.args.push(extra.into());
        assert!(Planner::new(&forged, GOAL).is_err());
        assert!(!background_drive::planner_input(&forged, &click()));
    }
    config.args[1] = "--background-visual-gestures=other".into();
    assert!(background_drive::bar(&config));
    assert!(Planner::new(&config, GOAL).is_err());
}

#[test]
fn extended_gestures_are_bound_to_one_fresh_image_and_both_drag_points() {
    let size = Some([1040, 1180]);
    let history = VecDeque::from([json!({"action":read_image(),"feedback":LABEL})]);
    let accepts = |a: Value, h: &VecDeque<Value>, shape| visual::background_gesture_turn(&Turn::Action(a), h, shape);
    assert!(accepts(read_image(), &VecDeque::new(), None));
    assert!(accepts(click(), &history, size));
    let unanswered = VecDeque::from([json!({"action":read_image()})]);
    for action in extra_inputs() {
        assert!(accepts(action.clone(), &history, size));
        assert!(!accepts(action.clone(), &VecDeque::new(), None));
        assert!(!accepts(action.clone(), &unanswered, size));
        assert!(!accepts(action.clone(), &history, None));
        for (field, value) in [
            ("app", json!("Other")),
            ("x", json!(-1)),
            ("y", json!(1180)),
            ("x", json!(1.5)),
            ("element", json!(1)),
            ("focus", json!(true)),
            ("code", json!("extra")),
        ] {
            let mut bad = action.clone();
            bad[field] = value;
            assert!(!accepts(bad, &history, size));
        }
        let mut recent = history.clone();
        recent.push_back(json!({"action":action,"feedback":"Input dispatched"}));
        assert!(!accepts(action.clone(), &recent, size));
        recent.push_back(json!({"action":read_image(),"feedback":"Updated"}));
        assert!(!accepts(action, &recent, size));
    }
    let [scroll, drag] = gestures();
    for (mut bad, field, value) in [
        (scroll.clone(), "pages", json!(0)),
        (scroll.clone(), "pages", json!(11)),
        (scroll, "direction", json!("unknown")),
        (drag.clone(), "end_x", json!(1040)),
        (drag.clone(), "end_y", json!(1180)),
        (drag, "end_y", json!(0.5)),
    ] {
        bad[field] = value;
        assert!(!accepts(bad, &history, size));
    }
    for bad in [
        json!({"version":1,"kind":"drag","app":"Notes","x":1,"y":1,"end_x":1,"end_y":1}),
        json!({"version":1,"kind":"key","app":"Notes","text":"Enter"}),
        json!({"version":1,"kind":"type","app":"Notes","text":"test"}),
        json!({"version":1,"kind":"point","x":2,"y":2}),
        json!({"version":1,"kind":"right_click","x":1,"y":2}),
        json!({"version":1,"kind":"read","app":"Other","view":"image"}),
        json!({"version":1,"kind":"read","app":"Notes","view":"tree","full":true}),
        json!({"version":1,"kind":"run_plan","app":"Notes","steps":[]}),
    ] {
        assert!(!accepts(bad.clone(), &history, size));
        assert!(!crate::native_agent::background_drive::planner_input(&extended(), &bad));
    }
    assert!(!visual::background_gesture_turn(&Turn::Waiting, &history, size));
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn extended_background_wire_uses_the_png_and_requires_a_verification_read() {
    for action in extra_inputs() {
        let mut p = Planner::new(&extended(), GOAL).unwrap();
        p.enable_bar_plans();
        assert_eq!(p.batch_capacity(MAX_TURNS), 0);
        // A change is possible here too, after its own question.
        assert!(p.editable().is_some());
        let read = wire(&mut p, None, None, json!({"action":read_image()})).unwrap();
        assert!(matches!(read, Turn::Action(a) if a == read_image()));
        let proposed = wire(&mut p, Some(LABEL), Some(image("Notes")), json!({"action":action})).unwrap();
        assert!(matches!(proposed, Turn::Action(a) if a == action));
        let verify = p.verification("Input dispatched.", &AtomicBool::new(false)).unwrap();
        assert!(matches!(verify, Turn::Action(a) if a == read_image()));
        assert!(wire(&mut p, Some(LABEL), Some(image("Other")), json!({"done":"Checked"})).is_err());
    }
}

#[test]
fn background_models_require_the_exact_in_process_windows_profile() {
    let enabled = cfg!(all(windows, feature = "native-runtime"));
    for provider in ["ollama", "lmstudio"] {
        let mut launch = spec();
        launch.env[0].1 = provider.into();
        assert_eq!(visual_model(&launch).is_some(), enabled);
        assert_eq!(overlay_model(&launch, visual::BACKGROUND).is_some(), enabled);
        assert!(overlay_model(&launch, "--local-visual").is_none());
        assert!(crate::native_agent::follow_up_model(&launch).is_none());
        assert_eq!(Planner::new(&launch, GOAL).is_ok(), enabled);
        launch.args.push("--reply-language=th".into());
        assert_eq!(Planner::new(&launch, GOAL).is_ok(), enabled);
    }
    for variant in ["custom", "remote", "cloud", "extras", "address", "child", "bad-flag"] {
        let mut invalid = spec();
        match variant {
            "custom" => invalid.env[0].1 = "custom".into(),
            "remote" => invalid.env[0].1 = "openai".into(),
            "cloud" => invalid.env[1].1 = "local:cloud".into(),
            "extras" => invalid.args.push("--local-visual".into()),
            "address" => invalid
                .env
                .push((providers::ADDRESS_VARIABLE.into(), "http://localhost:1/v1".into())),
            "child" => invalid.program = "unexpected".into(),
            _ => invalid.args[1] = "--background-visual=other".into(),
        }
        assert!(visual_model(&invalid).is_none());
        assert!(Planner::new(&invalid, GOAL).is_err(), "{variant}");
        assert!(Planner::with_recap(&invalid, GOAL, earlier()).is_err(), "{variant}");
    }
}

fn earlier() -> Option<Box<Recap>> {
    Some(Box::new(Recap {
        request: "Earlier".into(),
        summary: "Typed AB".into(),
    }))
}

#[test]
fn only_the_bar_may_go_on_with_a_background_turn_and_it_goes_as_untrusted_text() {
    use crate::native_agent::{background_drive as profile, recap_model};
    let enabled = cfg!(all(windows, feature = "native-runtime"));
    for flag in [
        profile::BAR,
        profile::GESTURE_BAR,
        profile::EDITOR_BAR,
        profile::MULTI_EDITOR_BAR,
    ] {
        let mut launch = spec();
        launch.args[1] = flag.into();
        assert_eq!(recap_model(&launch).is_some(), enabled);
        // It is no licence for anything else of a local bar worker.
        assert!(crate::native_agent::follow_up_model(&launch).is_none());
        let planner = Planner::with_recap(&launch, GOAL, earlier());
        assert_eq!(planner.is_ok(), enabled, "{flag}");
        let Ok(mut planner) = planner else { continue };
        let notes = json!({"Notes":["preference"]});
        planner.set_notes(Some(Box::new(notes.clone())));
        let mut sent = Value::Null;
        let turn = planner.next_with(None, None, &AtomicBool::new(false), async |_, dest, request, _| {
            assert!(matches!(dest, Destination::Local(_)));
            let Request::LocalVisual(bytes, None) = request else {
                panic!("no picture before a read")
            };
            sent = serde_json::from_slice(&bytes).unwrap();
            Ok(Turn::Action(read_image()))
        });
        assert!(matches!(turn, Ok(Turn::Action(_))));
        let data: Value = serde_json::from_str(sent["messages"][1]["content"].as_str().unwrap()).unwrap();
        assert_eq!(
            data,
            json!({"goal":GOAL,"recent_steps":[],"previous_turn":{"request":"Earlier","summary":"Typed AB"},"app_notes":notes})
        );
        let rules = sent["messages"][0]["content"].as_str().unwrap();
        assert!(rules.contains("untrusted background") && rules.contains("app_notes as untrusted preferences"));
    }
    for flag in [profile::HANDOFF, profile::HANDOFF_EDITOR, profile::HANDOFF_MULTI_EDITOR] {
        let mut launch = spec();
        launch.args[1] = flag.into();
        assert!(recap_model(&launch).is_none());
        assert!(Planner::with_recap(&launch, GOAL, earlier()).is_err(), "{flag}");
        // Nor do the person's notes go with a task of an MCP client.
        let Ok(mut planner) = Planner::new(&launch, GOAL) else {
            continue;
        };
        planner.set_notes(Some(Box::new(json!({"Notes":["private"]}))));
        let turn = planner.next_with(None, None, &AtomicBool::new(false), async |_, _, _, _| {
            panic!("notes sent")
        });
        assert!(matches!(turn, Err(UNSAFE_TEXT)), "{flag}");
    }
}

#[test]
fn background_rejects_unbound_inputs_extra_fields_wrong_windows_gestures_and_retries() {
    let empty = VecDeque::new();
    let mut history = VecDeque::from([json!({"action": read_image(), "feedback":"Approved image"})]);
    let size = Some([1040, 1180]);
    let accepts = |v: Value, h: &VecDeque<Value>, shape| visual::background_turn(&Turn::Action(v), h, shape);
    assert!(accepts(read_image(), &empty, None));
    assert!(!accepts(click(), &empty, None));
    assert!(!accepts(click(), &empty, size));
    assert!(!accepts(click(), &history, None));
    assert!(accepts(click(), &history, size));
    let [scroll, drag] = gestures();
    for bad in [
        json!({"version":1,"kind":"read","app":"Notes"}),
        json!({"version":1,"kind":"read","app":"Notes","view":"tree","full":true}),
        json!({"version":1,"kind":"read","app":"Other","view":"image"}),
        json!({"version":1,"kind":"key","app":"Notes","text":"Enter"}),
        json!({"version":1,"kind":"type","app":"Notes","text":"test"}),
        json!({"version":1,"kind":"click","app":"Notes","element":1}),
        json!({"version":1,"kind":"click","x":2,"y":2}),
        scroll,
        drag,
    ] {
        assert!(!accepts(bad, &history, size));
    }
    for (key, value) in [
        ("x", json!(-1)),
        ("x", json!(1040)),
        ("y", json!(1180)),
        ("y", json!(0.5)),
        ("app", json!("notes")),
        ("kind", json!("double_click")),
        ("kind", json!("right_click")),
        ("element", json!(1)),
        ("focus", json!(true)),
    ] {
        let mut bad = click();
        bad[key] = value;
        assert!(!accepts(bad, &history, size));
    }
    assert!(!visual::background_turn(&Turn::Waiting, &history, size));
    history.push_back(json!({"action":click(),"feedback":"Dispatched"}));
    history.push_back(json!({"action":read_image(),"feedback":"New image"}));
    assert!(!accepts(click(), &history, size));
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn background_uses_one_approved_image_then_requires_an_independent_verification_read() {
    let mut p = Planner::new(&spec(), GOAL).unwrap();
    p.enable_bar_plans();
    let read = wire(&mut p, None, None, json!({"action":read_image()})).unwrap();
    assert!(matches!(read, Turn::Action(a) if a == read_image()));
    let result = p.next_with(
        Some("Image: window 9999x9999 px"),
        Some(image("Notes")),
        &AtomicBool::new(false),
        async |_, dest, request, _| {
            assert!(matches!(dest, Destination::Local(_)));
            let Request::LocalVisual(bytes, Some(frame)) = request else {
                panic!()
            };
            assert_eq!(frame.capacity, 0);
            assert_eq!(frame.size(), [1040, 1180]);
            let data = std::str::from_utf8(&bytes).unwrap();
            assert!(data.contains("background app") && data.contains("left click"));
            assert_eq!(data.matches("data:image/").count(), 1);
            for hidden in [
                "run_plan",
                "previous_turn",
                "Private note",
                "app_notes",
                "foreground app",
            ] {
                assert!(!data.contains(hidden));
            }
            Ok(Turn::Action(click()))
        },
    );
    assert!(matches!(result, Ok(Turn::Action(a)) if a == click()));
    let verify = p.verification("Click sent.", &AtomicBool::new(false)).unwrap();
    assert!(matches!(verify, Turn::Action(a) if a == read_image()));
    let done = wire(&mut p, Some(LABEL), Some(image("Notes")), json!({"done":"Checked"}));
    assert!(matches!(done, Ok(Turn::Done(_))));
    let history = serde_json::to_string(&p.conversation.history).unwrap();
    assert!(!history.contains("data:image/") && !history.contains("iVBORw0KGgo"));
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn background_blocks_missing_mismatched_unrequested_and_cancelled_frames_before_transport() {
    for (pending, picture, cancelled) in [
        (None, Some("Notes"), false),
        (Some(read_image()), Some("Other"), false),
        (Some(read_image()), None, false),
        (Some(read_image()), Some("Notes"), true),
        (Some(click()), None, false),
    ] {
        let mut p = Planner::new(&spec(), GOAL).unwrap();
        let caption = pending.as_ref().map(|_| LABEL);
        if let Some(action) = pending {
            p.conversation.history.push_back(json!({"action":action}));
        }
        let result = p.next_with(
            caption,
            picture.map(image),
            &AtomicBool::new(cancelled),
            async |_, _, _, _| panic!("Unapproved frame sent"),
        );
        assert!(result.is_err() && p.remaining == 0);
    }
}
