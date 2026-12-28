//! Scripted protocol 6 messages only. No driver process or Win32 calls.
use super::*;

fn target() -> Value {
    json!({"session":"s","instance":"instance","rootWindow":"root","surface":"pane","node":null,"capture":"new"})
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
fn only_minimum_inspection_and_one_bound_left_click() {
    let target = target();
    let start = begin(&target, "v3", [2, 1]);
    let survey = inspect(&target, "op");
    let command = execute(&target, "op", "primitive");
    let allow = |method, body: &Value| permits("s", Some("v3"), method, body, None);
    assert!(allow("begin", &start));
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
        ("/intent/parameters/count", json!(2)),
        ("/intent/parameters/button", json!("right")),
        ("/intent/parameters/x", json!(-1)),
        ("/intent/parameters/y", json!(MAX_DIMENSION)),
        ("/clickContract", json!("v2")),
    ] {
        let mut bad = start.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(!allow("begin", &bad), "{path}");
    }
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
    let facts = json!({"kind":"inputContext","binding":target,"observed":"now","blockedBy":[],"enabled":"yes",
        "identity":"yes","withinScope":"yes","primitives":[offer],
        "input":{"foregroundSurface":"other","geometryCurrent":"yes","windowRoute":"yes"}});
    assert_eq!(surface_offer(&facts, &target), Ok(("p", "posted")));
    for (path, value) in [
        ("/binding/session", json!("other")),
        ("/binding/instance", json!("other")),
        ("/binding/surface", json!("other")),
        ("/binding/rootWindow", json!("other")),
        ("/binding/capture", json!("old")),
        ("/blockedBy", json!(["modal"])),
        ("/input/foregroundSurface", json!("pane")),
        ("/input/foregroundSurface", json!(false)),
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

#[test]
fn an_rpc_success_cannot_confirm_partial_or_global_delivery() {
    let target = target();
    let reply = json!({"target":target,"dispatch":"dispatched","cleanup":"complete","confirmation":"notRequested",
        "preparation":[],"retryReason":null,"errorCode":null,
        "click":{"preparationEvidence":[],"continuation":{"target":target,"kind":"observe","routeFamily":"posted"},
            "transportEvidence":{"kind":"posted","callEntered":true,"callReturned":true,"submitted":2,"expected":2}},
        "impact":{"coverage":"complete","foregroundChanged":"no","effects":[],"clipboardRestoration":"notUsed",
            "desktopChanges":{"globalInput":"no","cursor":"no","keyboardFocus":"no","inputActivity":"no","targetOrder":"no","clipboard":"no"}}});
    assert!(confirmed(&reply, &target, "posted"));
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
        ("/click/transportEvidence/callReturned", json!(false)),
        ("/impact/foregroundChanged", json!("yes")),
        ("/impact/clipboardRestoration", json!("restored")),
        ("/impact/desktopChanges/globalInput", json!("yes")),
    ] {
        let mut bad = reply.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(!confirmed(&bad, &target, "posted"), "{path}");
    }
}
