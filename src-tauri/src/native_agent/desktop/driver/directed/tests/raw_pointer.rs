//! Window pixels and synthetic v6 messages. No driver, mouse or live frame.
use super::*;

fn image() -> Image {
    Image::decode(json!({"kind":"capture","binding":{"surface":"pane"},
        "image":{"id":"old","kind":"window","scope":"pane","width":4,"height":3,
        "png":"iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAE0lEQVR4nGPUz/7PAANMcBY6BwA66QGfSfzMgAAAAABJRU5ErkJggg=="},
        "coordinates":{"space":"window-pixels","nativeSpace":"screen-pixels","origin":"top-left","toNative":[2,0,0,2,-8,20]}}),
        &json!({"surface":"pane"})).unwrap().0
}

fn gestures() -> [Gesture<'static>; 2] {
    let frame = image();
    [
        Gesture::checked(
            Input::Scroll {
                at: [1, 2],
                direction: "left",
                pages: 0.5,
            },
            &frame,
        )
        .unwrap(),
        Gesture::checked(
            Input::Drag {
                from: [0, 1],
                to: [3, 2],
            },
            &frame,
        )
        .unwrap(),
    ]
}

fn facts(target: &Value) -> Value {
    json!({"kind":"inputContext","binding":target,"observed":"now","targetLabel":"pane",
        "blockedBy":[],"enabled":"yes","identity":"yes","withinScope":"yes",
        "primitives":[{"id":"p","unit":"pointer_sequence","channel":"pointer","supported":"yes",
            "readiness":"yes","pending":[],"backgroundPreparation":"no","globalInput":"no","preparationOptions":[]}],
        "input":{"foregroundSurface":"other","keyboardSurface":"other","focusedNode":null,"focusAncestors":[],
            "editor":null,"editorOwner":null,"selectionKnown":"unknown","geometryCurrent":"yes",
            "windowRoute":"yes","pointerRoute":"yes"}})
}

#[test]
fn only_approved_window_pixels_can_enter_the_request() {
    let frame = image();
    let rejected = |input| Gesture::checked(input, &frame).is_err();
    for input in [
        Input::Point([0, 0]),
        Input::Key("a".into()),
        Input::Type("x"),
        Input::Drag {
            from: [0, 1],
            to: [0, 1],
        },
        Input::Drag {
            from: [-1, 1],
            to: [0, 1],
        },
        Input::Drag {
            from: [0, 1],
            to: [4, 2],
        },
        Input::Scroll {
            at: [1, 3],
            direction: "up",
            pages: 1.0,
        },
        Input::Scroll {
            at: [1, 1],
            direction: "other",
            pages: 1.0,
        },
    ] {
        assert!(rejected(input));
    }
    for pages in [0.0, -1.0, 10.1, f64::NAN, f64::INFINITY] {
        assert!(rejected(Input::Scroll {
            at: [1, 1],
            direction: "up",
            pages
        }));
    }
}

#[test]
fn a_raw_begin_freezes_the_entire_gesture_in_window_pixels() {
    let target = target();
    let allow = |body: &Value| permits("s", Some("v3"), "begin", body, None);
    let [scroll, drag] = gestures().map(|g| g.begin(&target, "v3"));
    assert_eq!(
        scroll["intent"],
        json!({"kind":"scroll","parameters":{"x":1,"y":2,"direction":"left","pages":0.5}})
    );
    assert_eq!(
        drag["intent"],
        json!({"kind":"drag","parameters":{"fromX":0,"fromY":1,"toX":3,"toY":2}})
    );
    for body in [&scroll, &drag] {
        assert!(allow(body));
        assert!(!background::permits("begin", body));
        assert_eq!(body["target"], target);
        assert_eq!(body["dispatchEvidence"], "v1");
        assert!(body.get("clickContract").is_none());
        for (path, value) in [
            ("/target/capture", Value::Null),
            ("/target/node", json!("element")),
            ("/dispatchEvidence", Value::Null),
            ("/intent/kind", json!("click")),
            ("/intent/kind", json!("drag_begin")),
        ] {
            let mut bad = body.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(!allow(&bad), "{path}");
        }
        let mut bad = body.clone();
        bad["intent"]["parameters"]["button"] = json!("left");
        assert!(!allow(&bad));
        let mut bad = body.clone();
        bad["intent"]["globalInput"] = json!(true);
        assert!(!allow(&bad));
        let mut bad = body.clone();
        bad["clickContract"] = json!("v3");
        assert!(!allow(&bad));
    }
    for (body, key, value) in [
        (&drag, "fromX", json!(-1)),
        (&drag, "toY", json!(MAX_DIMENSION)),
        (&scroll, "pages", json!(11.0)),
        (&scroll, "direction", json!("diagonal")),
    ] {
        let mut bad = body.clone();
        bad["intent"]["parameters"][key] = value;
        assert!(!allow(&bad), "{key}");
    }
}

#[test]
fn a_raw_operation_cannot_reuse_click_evidence_or_another_capture() {
    let target = target();
    let context = facts(&target);
    let opened = json!({"target":target,"operation":"op","dispatchEvidence":"v1","remainingMs":1000});
    let mut click_ack = opened.clone();
    click_ack["clickContract"] = json!("v3");
    let mut click_context = context.clone();
    let primitive = &mut click_context["primitives"][0];
    primitive.as_object_mut().unwrap().remove("preparationOptions");
    primitive["click"] = json!({"interaction":"pointer","delivery":"surface_pointer","admission":"ready",
        "reason":null,"preparationOptions":[],"preferenceProfile":"windowDirectedPreferred","routeFamily":"posted"});
    assert!(surface_offer(&context, &target).is_err());
    assert!(surface_offer(&click_context, &target).is_ok());
    assert!(acknowledged(&opened, &target, "v3").is_err());
    for gesture in gestures() {
        assert_eq!(gesture.operation(&opened, &target, "v3"), Ok("op"));
        assert!(gesture.operation(&click_ack, &target, "v3").is_err());
        let mut missing = opened.clone();
        missing.as_object_mut().unwrap().remove("dispatchEvidence");
        assert!(gesture.operation(&missing, &target, "v3").is_err());
        assert!(gesture.select(&click_context, &target).is_err());
        let offer = gesture.select(&context, &target).unwrap();
        assert_eq!(offer.id(), "p");
        assert!(!offer.confirmed(&receipt(&target), &target));
        for (path, value) in [
            ("/binding/capture", json!("old")),
            ("/input/foregroundSurface", json!("pane")),
            ("/input/pointerRoute", json!("unknown")),
            (
                "/primitives",
                json!([context["primitives"][0], context["primitives"][0]]),
            ),
            ("/primitives/0/globalInput", json!("yes")),
            ("/primitives/0/globalInput", json!("unknown")),
            ("/primitives/0/readiness", json!("unknown")),
            ("/primitives/0/unit", json!("native_scroll")),
            ("/primitives/0/unit", json!("app_drag")),
            ("/primitives/0/pending", json!(["foreground"])),
            ("/primitives/0/preparationOptions", json!(["background"])),
            ("/primitives/0/backgroundPreparation", json!("yes")),
        ] {
            let mut bad = context.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(gesture.select(&bad, &target).is_err(), "{path}");
        }
    }
}

#[test]
fn windows_minimum_point_reports_window_enablement_separately() {
    let target = target();
    let mut context = facts(&target);
    context["targetLabel"] = json!("Original window point");
    context["enabled"] = json!("unknown");
    context["within"] = json!([]);
    context["input"]["foregroundSurface"] = Value::Null;
    context["input"]["keyboardSurface"] = Value::Null;
    for gesture in gestures() {
        assert!(gesture.select(&context, &target).is_ok());
        for (path, value) in [
            ("/within", json!(["id"])),
            ("/targetLabel", json!("other")),
            ("/input/pointerRoute", Value::Null),
            ("/enabled", json!("no")),
            ("/enabled", Value::Null),
        ] {
            let mut bad = context.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(gesture.select(&bad, &target).is_err(), "{path}");
        }
    }
}

#[test]
fn windows_raw_dispatch_does_not_claim_confirmation_of_the_effect() {
    let target = target();
    let context = facts(&target);
    let mut raw = receipt(&target);
    raw.as_object_mut().unwrap().remove("click");
    raw["confirmation"] = json!("unavailable");
    for gesture in gestures() {
        let check = |reply: &Value| gesture.select(&context, &target).unwrap().confirmed(reply, &target);
        assert!(check(&raw));
        for (key, value) in [
            ("cleanup", json!("failed")),
            ("confirmation", json!("contradicted")),
            ("dispatch", json!("partial")),
            ("impact", Value::Null),
        ] {
            let mut bad = raw.clone();
            bad[key] = value;
            assert!(!check(&bad));
        }
    }
}

#[test]
fn the_takeover_shield_is_only_valid_for_an_acknowledged_drag() {
    let target = target();
    let context = facts(&target);
    let [scroll, drag] = gestures();
    let mut raw = receipt(&target);
    raw.as_object_mut().unwrap().remove("click");
    raw["confirmation"] = json!("unavailable");
    let sent = |g: Gesture<'_>, v: &Value| g.select(&context, &target).unwrap().confirmed(v, &target);
    let prep = |mechanism: &str| {
        json!({"stage":"preparation","device":"mouse",
            "transport":"process","mechanism":mechanism,"state":"invoked"})
    };
    raw["impact"]["effects"]
        .as_array_mut()
        .unwrap()
        .insert(0, prep("PostThreadMessageW(WM_MOUSEMOVE)"));
    assert!(sent(scroll, &raw));
    raw["preparation"] = json!(["dragHandoff"]);
    assert!(!sent(drag, &raw));
    raw["impact"]["effects"]
        .as_array_mut()
        .unwrap()
        .insert(0, prep("dragHandoff"));
    assert!(sent(drag, &raw));
    assert!(!sent(scroll, &raw));
    for (path, value) in [
        ("/preparation", json!([])),
        ("/preparation", json!(["dragHandoff", "localMouseEntry"])),
        ("/impact/effects/0/state", json!("possible")),
        ("/impact/effects/0/transport", json!("globalHID")),
        ("/impact/effects/1/mechanism", json!("localMouseEntry")),
        ("/impact/effects/1/state", json!("possible")),
        ("/impact/desktopChanges/keyboardFocus", json!("yes")),
        ("/impact/desktopChanges/targetOrder", json!("unknown")),
    ] {
        let mut bad = raw.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(!sent(drag, &bad), "{path}");
    }
}

#[test]
fn a_cumulative_activation_stamp_must_cover_the_operation_and_stay_unchanged() {
    let sample = |stage: &str| {
        json!({"stage":stage,"timeMs":2.0,"source":"desktop",
        "foreground":"other","activations":19,"focusKnown":true,"activityKnown":true})
    };
    for mut trace in [
        json!([sample("start"), sample("before"), sample("after")]),
        json!([sample("start"), sample("finish")]),
    ] {
        assert!(consistent_observations(&trace));
        trace[0]["activations"] = json!(18);
        assert!(!consistent_observations(&trace));
        trace[0]["activations"] = Value::Null;
        assert!(!consistent_observations(&trace));
        trace[0] = sample("after");
        assert!(!consistent_observations(&trace));
    }
}

#[test]
fn raw_pointer_delivery_requires_complete_process_local_impact() {
    let target = target();
    let context = facts(&target);
    let mut raw = receipt(&target);
    raw.as_object_mut().unwrap().remove("click");
    assert!(!confirmed(&raw, &target, "posted"));
    for gesture in gestures() {
        let check = |reply: &Value| gesture.select(&context, &target).unwrap().confirmed(reply, &target);
        assert!(check(&raw));
        let mut missing = raw.clone();
        missing.as_object_mut().unwrap().remove("impact");
        assert!(!check(&missing));
        for (path, value) in [
            ("/target/capture", json!("stale")),
            ("/dispatch", json!("partial")),
            ("/cleanup", json!("failed")),
            ("/preparation", json!(["activate"])),
            ("/impact/coverage", json!("partial")),
            ("/impact/foregroundChanged", json!("yes")),
            ("/impact/desktopChanges/keyboardFocus", json!("yes")),
            ("/impact/desktopChanges/globalInput", json!("unknown")),
            ("/impact/effects", json!([])),
            ("/impact/effects/0/transport", json!("globalHID")),
            ("/impact/effects/0/transport", json!("accessibility")),
        ] {
            let mut bad = raw.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(!check(&bad), "{path}");
        }
    }
}
