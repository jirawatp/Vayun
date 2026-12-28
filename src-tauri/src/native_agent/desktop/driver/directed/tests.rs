//! Scripted protocol 6 messages only. No driver process or Win32 calls.
use super::*;

mod beside;
mod raw_pointer;

fn target() -> Value {
    json!({"session":"s","instance":"instance","rootWindow":"root","surface":"pane","node":null,"capture":"new"})
}

/// The Rust driver writes this reply. Both ends must keep the same shape.
#[test]
fn the_reply_of_the_rust_driver_offers_exactly_one_gesture() {
    let target = target();
    let click = crate::desktop_driver::input_context_for_test(&target, "primitive:1", true);
    assert_eq!(surface_offer(&click, &target), Ok(("primitive:1", "windows.windowMessage")));
    let gesture = crate::desktop_driver::input_context_for_test(&target, "primitive:1", false);
    let [offer] = pointer_context(&gesture, &target).unwrap() else {
        panic!("one offer");
    };
    assert!(ready_pointer(offer));
    assert_eq!(offer["preparationOptions"], json!([]));
    // A click offer is no permission for a drag, nor the other way round.
    assert!(surface_offer(&gesture, &target).is_err());
    let mut other = target.clone();
    other["capture"] = json!("older");
    assert!(surface_offer(&click, &other).is_err());
}

#[test]
fn a_finished_gesture_of_the_rust_driver_is_confirmed() {
    use crate::desktop_driver::gesture_reply_for_test;
    let raw = |drag| gesture::Offer::Raw("primitive:1", drag);
    let click = || gesture::Offer::Click {
        id: "primitive:1",
        family: "windows.windowMessage",
    };
    for (kind, [as_click, as_scroll, as_drag]) in [
        ("click", [true, false, false]),
        // A drag may do without the shield, so the reply looks the same.
        ("scroll", [false, true, true]),
        ("drag", [false, false, true]),
    ] {
        let (target, reply) = gesture_reply_for_test(kind);
        assert_eq!(click().confirmed(&reply, &target), as_click, "{kind}: {reply}");
        assert_eq!(raw(false).confirmed(&reply, &target), as_scroll, "{kind}: {reply}");
        assert_eq!(raw(true).confirmed(&reply, &target), as_drag, "{kind}: {reply}");
    }
}

#[test]
fn never_upgrade_an_ordinary_read_connection() {
    let mut hello = json!({"platform":"windows","globalInputAllowed":false,"capabilities":[
        "cancel","requestDedup","nativeOperations","nativeDirectory","nativeWindowTitleSelection",
        "nativeWindowCatalogue","nativeCapture","nativeCaptureKinds","nativeClickPipelineV1"]});
    assert!(Access::Background.accepts(&hello));
    assert!(!Access::Directed.accepts(&hello));
    hello["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!("nativeDirectedFallbackV1"));
    assert!(!Access::Directed.accepts(&hello));
    hello["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!("nativeDispatchEvidenceV1"));
    assert!(Access::Directed.accepts(&hello));
    assert_eq!(contract(&hello), Some("v1"));
    hello["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!("nativeClickPipelineV3"));
    assert_eq!(contract(&hello), Some("v3"));
    hello["globalInputAllowed"] = json!(true);
    assert!(!Access::Directed.accepts(&hello));
}

#[test]
fn only_minimum_inspection_and_one_bound_click_gesture() {
    let target = target();
    let start = begin(&target, "v3", [2, 1], "left", 1);
    let survey = inspect(&target, "op");
    let command = execute(&target, "op", "primitive");
    let allow = |method, body: &Value| permits("s", Some("v3"), method, body, None);
    for (button, count) in [("left", 1), ("right", 1), ("left", 2)] {
        let gesture = begin(&target, "v3", [2, 1], button, count);
        assert_eq!(gesture["dispatchEvidence"], "v1");
        assert_eq!(
            gesture["intent"]["parameters"],
            json!({"x":2,"y":1,"button":button,"count":count})
        );
        assert!(allow("begin", &gesture));
        assert!(!background::permits("begin", &gesture));
    }
    for (button, count) in [("left", 0), ("left", 3), ("right", 2), ("middle", 1)] {
        assert!(!allow("begin", &begin(&target, "v3", [2, 1], button, count)));
    }
    assert!(allow("inspect", &survey));
    assert!(!allow("execute", &command)); // a command alone has no writer guard
    assert!(!background::permits("begin", &start));
    assert!(!background::permits("inspect", &survey));
    assert!(!background::permits("execute", &command));
    assert_eq!(command["command"]["foreground"], false);
    assert_eq!(command["command"]["target"], target);
    assert_eq!(command["command"]["kind"], "pointer_sequence");
    for (path, value) in [
        ("/target/session", json!("elsewhere")),
        ("/target/capture", Value::Null),
        ("/target/node", json!("id")),
        ("/target/instance", Value::Null),
        ("/target/rootWindow", json!("")),
        ("/target/surface", Value::Null),
        ("/intent/kind", json!("key")),
        ("/intent/parameters/count", json!(257)),
        ("/intent/parameters/button", json!("secondary")),
        ("/intent/parameters/x", json!(-1)),
        ("/intent/parameters/y", json!(MAX_DIMENSION)),
        ("/clickContract", json!("v2")),
        ("/dispatchEvidence", Value::Null),
    ] {
        let mut bad = start.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(!allow("begin", &bad), "{path}");
    }
    let mut downgrade = start.clone();
    downgrade.as_object_mut().unwrap().remove("dispatchEvidence");
    assert!(!allow("begin", &downgrade));
    let mut global = start;
    global["intent"]["globalInput"] = json!(true);
    assert!(!allow("begin", &global));
    for query in [
        json!({"kind":"inputContext","within":[]}),
        json!({"kind":"nodes"}),
        json!({"kind":"applications"}),
    ] {
        let mut bad = survey.clone();
        bad["query"] = query;
        assert!(!allow("inspect", &bad));
    }
}

#[test]
fn require_evidence_acknowledgement_before_inspecting_a_route() {
    let target = target();
    let opened =
        json!({"target":target,"operation":"op","clickContract":"v3","dispatchEvidence":"v1","remainingMs":500});
    let check = |reply: &Value| acknowledged(reply, &target, "v3").is_ok();
    assert!(check(&opened));
    for key in [
        "operation",
        "remainingMs",
        "target",
        "clickContract",
        "dispatchEvidence",
    ] {
        let mut bad = opened.clone();
        bad.as_object_mut().unwrap().remove(key);
        assert!(!check(&bad), "{key}");
    }
    for (key, value) in [
        ("dispatchEvidence", json!("v2")),
        ("clickContract", json!("v1")),
        ("remainingMs", json!(0)),
        ("target", json!({"global":true})),
        ("actionIntentOffers", json!("v1")),
        ("intentEvidence", json!("v1")),
        ("windowVisibilityPrepared", json!(true)),
    ] {
        let mut bad = opened.clone();
        bad[key] = value;
        assert!(!check(&bad), "{key}");
    }
}

#[test]
fn verification_needs_new_capture_id_and_matching_geometry() {
    let image = |id, x| {
        Image::decode(json!({"kind":"capture","binding":{"surface":"pane"},
        "image":{"id":id,"kind":"window","scope":"pane","width":4,"height":3,
        "png":"iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAE0lEQVR4nGPUz/7PAANMcBY6BwA66QGfSfzMgAAAAABJRU5ErkJggg=="},
        "coordinates":{"space":"window-pixels","nativeSpace":"screen-pixels","origin":"top-left","toNative":[2,0,0,2,x,20]}}),
        &json!({"surface":"pane"})).unwrap().0
    };
    let approved = image("old", -8);
    assert!(verified_capture(&approved, &image("new", -8)).is_ok());
    assert!(verified_capture(&approved, &approved).is_err());
    assert!(verified_capture(&approved, &image("new", -7)).is_err());
    assert!(approved.physical([4, 2], true).is_err());
}

#[test]
fn no_inference_from_generic_or_ambiguous_pointer_offers() {
    let target = target();
    let offer = json!({"id":"p","unit":"pointer_sequence","channel":"pointer","supported":"yes",
        "readiness":"yes","pending":[],"backgroundPreparation":"no","globalInput":"no",
        "click":{"interaction":"pointer","delivery":"surface_pointer","admission":"ready","reason":null,
            "preparationOptions":[],"preferenceProfile":"windowDirectedPreferred","routeFamily":"posted"}});
    let facts = json!({"kind":"inputContext","binding":target,"observed":"now","targetLabel":"pane",
        "blockedBy":[],"enabled":"yes",
        "identity":"yes","withinScope":"yes","primitives":[offer],
        "input":{"foregroundSurface":"other","keyboardSurface":"other","focusedNode":null,"focusAncestors":[],
            "editor":null,"editorOwner":null,"selectionKnown":"unknown","geometryCurrent":"yes","windowRoute":"yes"}});
    assert_eq!(surface_offer(&facts, &target), Ok(("p", "posted")));
    for key in facts["input"].as_object().unwrap().keys() {
        let mut bad = facts.clone();
        bad["input"].as_object_mut().unwrap().remove(key);
        assert!(surface_offer(&bad, &target).is_err(), "{key}");
    }
    for key in [
        "action",
        "satisfiesIntent",
        "mechanismFamily",
        "textRoute",
        "keyboardEditing",
    ] {
        let mut bad = facts.clone();
        bad["primitives"][0][key] = json!("insert");
        assert!(surface_offer(&bad, &target).is_err(), "{key}");
    }
    for (path, value) in [
        ("/binding/session", json!("other")),
        ("/binding/instance", json!("other")),
        ("/binding/surface", json!("other")),
        ("/binding/rootWindow", json!("other")),
        ("/binding/capture", json!("old")),
        ("/blockedBy", json!(["modal"])),
        ("/input/foregroundSurface", json!("pane")),
        ("/input/foregroundSurface", json!(false)),
        ("/input/keyboardSurface", json!("pane")),
        ("/targetLabel", json!("")),
        ("/input/geometryCurrent", json!("unknown")),
        ("/input/windowRoute", json!("no")),
        ("/identity", json!("unknown")),
        ("/enabled", json!("no")),
        ("/withinScope", json!("unknown")),
        ("/primitives", json!([offer, offer])),
        ("/primitives/0/globalInput", Value::Null),
        ("/primitives/0/globalInput", json!("yes")),
        ("/primitives/0/supported", json!("unknown")),
        ("/primitives/0/backgroundPreparation", json!("unknown")),
        ("/primitives/0/unit", json!("native_action")),
        ("/primitives/0/pending", json!(["foreground"])),
        ("/primitives/0/click/delivery", json!("desktop_pointer")),
        ("/primitives/0/click/admission", json!("preparationRequired")),
        ("/primitives/0/click/preparationOptions", json!(["foreground"])),
    ] {
        let mut bad = facts.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(surface_offer(&bad, &target).is_err(), "{path}");
    }
}

fn receipt(target: &Value) -> Value {
    json!({"target":target,"dispatch":"dispatched","cleanup":"complete","confirmation":"notRequested",
        "detail":"posted","context":null,
        "preparation":[],"retryReason":null,"errorCode":null,
        "click":{"preparationEvidence":[],"continuation":{"target":target,"kind":"observe","routeFamily":"posted"},
            "transportEvidence":{"kind":"posted","callEntered":true,"callReturned":true,"submitted":2,"expected":2}},
        "impact":{"coverage":"complete","foregroundChanged":"no","clipboardRestoration":"notUsed",
            "effects":[{"stage":"input","device":"mouse","transport":"process","mechanism":"posted","state":"invoked"}],
            "desktopChanges":{"globalInput":"no","cursor":"no","keyboardFocus":"no",
                "inputActivity":"no","targetOrder":"no","clipboard":"no"}}})
}

#[test]
fn a_click_needs_explicit_desktop_and_delivery_evidence() {
    let target = target();
    let reply = receipt(&target);
    let check = |v: &Value| confirmed(v, &target, "posted");
    assert!(check(&reply));
    for (path, key) in [
        ("", "detail"),
        ("", "context"),
        ("", "impact"),
        ("/impact", "desktopChanges"),
        ("/impact", "effects"),
        ("/impact", "coverage"),
        ("/impact", "foregroundChanged"),
        ("/impact/effects/0", "mechanism"),
        ("/click/transportEvidence", "expected"),
    ] {
        let mut bad = reply.clone();
        bad.pointer_mut(path).unwrap().as_object_mut().unwrap().remove(key);
        assert!(!check(&bad), "{path}/{key}");
    }
    for key in reply["impact"]["desktopChanges"].as_object().unwrap().keys() {
        let mut bad = reply.clone();
        bad["impact"]["desktopChanges"].as_object_mut().unwrap().remove(key);
        assert!(!check(&bad), "{key}");
        bad["impact"]["desktopChanges"][key.as_str()] = json!("unknown");
        assert!(!check(&bad), "{key}");
    }
    let mut full = reply;
    full["impact"]["desktopChanges"]["capture"] = json!("no");
    full["impact"]["desktopChanges"]["cursorClip"] = json!("no");
    full["impact"]["observations"] = json!([{"stage":"after","timeMs":1.0,"source":"desktop",
        "foreground":"other","activations":0,"focusKnown":true,"activityKnown":true}]);
    assert!(check(&full));
    for (path, value) in [
        ("/impact/desktopChanges/capture", json!("yes")),
        ("/impact/desktopChanges/cursorClip", json!("unknown")),
        ("/impact/observations/0/activations", json!(1)),
        ("/impact/observations/0/focusKnown", json!(false)),
        ("/impact/observations/0/foreground", json!("target")),
    ] {
        let mut bad = full.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(!check(&bad), "{path}");
    }
}

#[test]
fn an_rpc_success_cannot_confirm_partial_or_global_delivery() {
    let target = target();
    let reply = receipt(&target);
    assert!(confirmed(&reply, &target, "posted"));
    for key in ["systemInput", "clipboardProgress", "revocationReason", "omittedEffects"] {
        let mut bad = reply.clone();
        bad["impact"][key] = json!(1);
        assert!(!confirmed(&bad, &target, "posted"), "{key}");
    }
    let mut conflicting = reply.clone();
    conflicting["impact"]["effects"].as_array_mut().unwrap().push(
        json!({"stage":"cleanup","device":"focus","transport":"activation","mechanism":"focus","state":"possible"}),
    );
    assert!(!confirmed(&conflicting, &target, "posted"));
    for (path, value) in [
        ("/target/capture", json!("old")),
        ("/dispatch", json!("partial")),
        ("/cleanup", json!("unknown")),
        ("/confirmation", json!("contradicted")),
        ("/preparation", json!(["activate"])),
        ("/click/continuation/target/rootWindow", json!("other")),
        ("/click/continuation/routeFamily", json!("other")),
        ("/click/continuation/kind", json!("sameCandidateRefresh")),
        ("/click/transportEvidence/kind", json!("inserted")),
        ("/click/transportEvidence/submitted", json!(1)),
        ("/click/transportEvidence/submitted", Value::Null),
        ("/click/transportEvidence/callReturned", json!(false)),
        ("/impact/coverage", json!("partial")),
        ("/impact/desktopChanges", json!({})),
        ("/impact/foregroundChanged", json!("yes")),
        ("/impact/clipboardRestoration", json!("restored")),
        ("/impact/desktopChanges/globalInput", json!("yes")),
        ("/impact/effects", json!([])),
        ("/impact/effects/0/state", json!("notInvoked")),
        ("/impact/effects/0/state", json!("possible")),
        ("/impact/effects/0/transport", json!("globalHID")),
        ("/impact/effects/0/transport", json!("accessibility")),
        ("/impact/effects/0/device", json!("keyboard")),
    ] {
        let mut bad = reply.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(!confirmed(&bad, &target, "posted"), "{path}");
    }
}
