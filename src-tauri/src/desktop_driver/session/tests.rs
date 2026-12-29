// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Runtime/NativeRuntime.cs, Sources/Runtime/NativeWriteOperation.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! A session on a desktop made of values. The input is a recorder: these
//! tests are about when it may run and that it is always cleaned up.
use super::*;
use crate::desktop_driver::{
    directory::system::fake::Fake,
    request::{fake::Manual, Cancel},
    screen::fake::Fake as Screen,
    wire::{Dispatch, Effect},
};
use std::{
    cell::RefCell,
    sync::Arc,
    time::{Duration, Instant},
};

type Log = Rc<RefCell<Vec<&'static str>>>;

struct Desk {
    session: Session,
    fake: Fake,
    screen: Screen,
    clock: Manual,
}

const TIME: Duration = Duration::from_secs(6);

impl Desk {
    fn new(global_input: bool) -> Self {
        let fake = Fake::new();
        fake.process(4, "notes");
        fake.window(40, 4, "Draft");
        let windows = directory::Windows::new("s".into(), Arc::new(fake.clone()), fake.registry.clone());
        let screen = Screen::new();
        let session = Session::new("s".into(), global_input, Context::new(windows, Rc::new(screen.clone())));
        Self {
            session,
            fake,
            screen,
            clock: Manual::new(),
        }
    }

    fn request(&self) -> (Request, Cancel) {
        self.clock.request(TIME)
    }

    fn call(&mut self, method: Method, params: Value) -> Result<Value> {
        let request = self.request().0;
        self.session.perform(method, &params, &request)
    }

    fn code(&mut self, method: Method, params: Value) -> Code {
        self.call(method, params).expect_err("a refusal").code
    }

    fn read(&mut self, target: &Value) -> String {
        let reply = self.call(Method::Begin, read(target)).unwrap();
        assert_eq!(reply["target"], *target);
        reply["operation"].as_str().unwrap().to_owned()
    }

    /// The binding of the one window, as the client builds it.
    fn window(&mut self) -> Value {
        let operation = self.read(&nothing());
        let query = json!({"operation": operation, "target": nothing(),
            "query": {"kind": "windowCatalogue", "appName": "notes"}});
        let row = self.call(Method::Inspect, query).unwrap()["windows"][0]["window"].clone();
        self.call(Method::Finish, json!({"operation": operation})).unwrap();
        json!({"session": "s", "instance": row["instance"], "rootWindow": row["window"],
            "surface": row["surface"], "node": null, "capture": null})
    }

    /// Opens a write as `begin` does, with a recorder instead of real input.
    fn write(&mut self, target: &Value, area: Recorder) -> String {
        let request = self.request().0;
        let id = wire::token("operation").unwrap();
        let target = Target::parse(target, "s").unwrap();
        self.session.open = Some(Operation {
            id: id.clone(),
            deadline: request.deadline(),
            write: Some(Write {
                area: Box::new(area),
                lease: self.screen.lease(&request).unwrap(),
                click: true,
                primitive: (target == Target::Global).then(|| "global".to_owned()),
                executed: false,
            }),
            target,
        });
        id
    }

    fn log(&self) -> Vec<&'static str> {
        self.screen.0.borrow().log.clone()
    }
}

fn nothing() -> Value {
    json!({"session": "s", "instance": null, "rootWindow": null, "surface": null, "node": null, "capture": null})
}

fn global() -> Value {
    json!({"session": "s", "global": true})
}

fn read(target: &Value) -> Value {
    json!({"mode": "read", "target": target, "intent": {"kind": "read", "parameters": {}}})
}

fn global_key() -> Value {
    json!({"mode": "write", "target": global(),
        "intent": {"kind": "key", "globalInput": true, "parameters": {}}})
}

fn execute(operation: &str, target: &Value, primitive: &str) -> Value {
    let kind = if target.get("global").is_some() {
        "global_input"
    } else {
        "pointer_sequence"
    };
    json!({"operation": operation, "step": 1,
        "command": {"kind": kind, "primitiveId": primitive, "target": target, "foreground": false}})
}

/// Says what it was asked to do and answers as told.
struct Recorder {
    log: Log,
    answer: fn(&Request) -> Result<Receipt>,
    clean: bool,
    panics: bool,
}

impl Recorder {
    fn new() -> (Self, Log) {
        let log = Log::default();
        let area = Self {
            log: log.clone(),
            answer: |request| {
                request.sending()?;
                request.accepted();
                Ok(done(None))
            },
            clean: true,
            panics: false,
        };
        (area, log)
    }
}

fn done(error: Option<Failure>) -> Receipt {
    Receipt {
        dispatch: Dispatch::Dispatched,
        clean: true,
        error,
        extra: Map::new(),
    }
}

impl WriteOperation for Recorder {
    fn inspect(&mut self, _: &mut Context, _: &Request) -> Result<()> {
        self.log.borrow_mut().push("inspect");
        Ok(())
    }

    fn execute(&mut self, _: &mut Context, request: &Request) -> Result<Receipt> {
        self.log.borrow_mut().push("execute");
        assert!(!self.panics, "a broken part");
        (self.answer)(request)
    }

    fn finish(self: Box<Self>, _: &mut Context) -> bool {
        self.log.borrow_mut().push("finish");
        self.clean
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.log.borrow_mut().push("drop");
    }
}

#[test]
fn a_read_opens_one_operation_that_ends_once() {
    let mut desk = Desk::new(false);
    let target = nothing();
    let reply = desk.call(Method::Begin, read(&target)).unwrap();
    assert_eq!(reply["remainingMs"], 6000);
    assert_eq!(reply.as_object().unwrap().len(), 3);
    assert_eq!(desk.code(Method::Begin, read(&target)), Code::Busy);
    let finish = json!({"operation": reply["operation"]});
    for _ in 0..2 {
        let ended = desk.call(Method::Finish, finish.clone()).unwrap();
        assert_eq!(ended, json!({"cleanup": "complete"}));
    }
    assert_eq!(
        desk.code(Method::Finish, json!({"operation": "operation:0"})),
        Code::StaleTarget
    );
    assert!(desk.log().is_empty(), "a read never asks for the right to send input");
}

#[test]
fn only_the_eight_last_operations_still_answer_finish() {
    let mut desk = Desk::new(false);
    let ids: Vec<_> = (0..9)
        .map(|_| {
            let id = desk.read(&nothing());
            desk.call(Method::Finish, json!({"operation": id})).unwrap();
            id
        })
        .collect();
    assert_eq!(
        desk.code(Method::Finish, json!({"operation": ids[0]})),
        Code::StaleTarget
    );
    assert!(desk.call(Method::Finish, json!({"operation": ids[1]})).is_ok());
}

#[test]
fn the_three_directory_queries_are_exact() {
    let mut desk = Desk::new(false);
    let operation = desk.read(&nothing());
    let query = |query: Value| json!({"operation": operation, "target": nothing(), "query": query});
    for (good, kind) in [
        (json!({"kind": "applications"}), "applications"),
        (json!({"kind": "applications", "soon": true}), "applications"),
        (json!({"kind": "applications", "windowTitle": "Draft"}), "applications"),
        (
            json!({"kind": "windowCatalogue", "appName": "notes"}),
            "windowCatalogue",
        ),
    ] {
        assert_eq!(desk.call(Method::Inspect, query(good)).unwrap()["kind"], kind);
    }
    for (bad, code) in [
        (
            json!({"kind": "applications", "windowTitle": " "}),
            Code::InvalidRequest,
        ),
        (
            json!({"kind": "applications", "windowTitle": null}),
            Code::InvalidRequest,
        ),
        (json!({"kind": "applications", "soon": 1}), Code::InvalidRequest),
        (
            json!({"kind": "applications", "windowTitle": "Draft", "soon": true}),
            Code::InvalidRequest,
        ),
        (
            json!({"kind": "applications", "windowSummary": true}),
            Code::InvalidRequest,
        ),
        (json!({"kind": "windowCatalogue"}), Code::InvalidRequest),
        (
            json!({"kind": "windowCatalogue", "appName": "notes", "limit": 1}),
            Code::InvalidRequest,
        ),
        (json!({"kind": "surfaces"}), Code::UnsupportedOperation),
        (json!({"kind": "nodes"}), Code::UnsupportedOperation),
        (
            json!({"kind": "inputContext", "minimum": true, "within": []}),
            Code::UnsupportedOperation,
        ),
        (json!([]), Code::UnsupportedOperation),
    ] {
        assert_eq!(desk.code(Method::Inspect, query(bad.clone())), code, "{bad}");
    }
    // A refused query leaves the operation open.
    assert!(desk.call(Method::Finish, json!({"operation": operation})).is_ok());
}

/// `soon` is all that the client sends for it, so this is where its short wait begins.
#[test]
fn a_list_for_a_task_that_starts_waits_less_for_a_name_than_the_picker() {
    let mut desk = Desk::new(false);
    let window = directory::system::Hwnd(40);
    desk.fake
        .change(window, |window| window.application_id = Some("Notes!App".into()));
    desk.fake.desk().labels.insert("Notes!App".into(), "Notes".into());
    let (open, gate) = std::sync::mpsc::channel();
    *desk.fake.slow.lock().unwrap() = Some(gate);
    let operation = desk.read(&nothing());
    let mut names = |query: Value| {
        let query = json!({"operation": operation, "target": nothing(), "query": query});
        let reply = desk.call(Method::Inspect, query).unwrap();
        reply["applications"][0]["displayName"].as_str().unwrap().to_owned()
    };
    let begun = Instant::now();
    assert_eq!(names(json!({"kind": "applications", "soon": true})), "Notes!App");
    // The picker would have waited for 2.5 s.
    let waited = begun.elapsed();
    assert!(waited < Duration::from_secs(2), "{waited:?}");
    open.send(()).unwrap();
    for query in [
        json!({"kind": "applications", "soon": false}),
        json!({"kind": "applications"}),
    ] {
        assert_eq!(names(query), "Notes");
    }
}

#[test]
fn a_request_must_name_the_target_of_its_operation() {
    let mut desk = Desk::new(false);
    let window = desk.window();
    let operation = desk.read(&window);
    let query = |target: &Value| json!({"operation": operation, "target": target, "query": {"kind": "applications"}});
    assert_eq!(desk.code(Method::Inspect, query(&nothing())), Code::StaleTarget);
    assert_eq!(desk.code(Method::Inspect, query(&window)), Code::UnsupportedOperation);
    let capture =
        |target: &Value| json!({"operation": operation, "target": target, "kind": "window", "maxDimension": 1280});
    assert_eq!(desk.code(Method::Capture, capture(&nothing())), Code::StaleTarget);
    for (key, value) in [
        ("maxDimension", json!(0)),
        ("maxDimension", json!(4097)),
        ("operation", json!("")),
        ("extra", json!(1)),
    ] {
        let mut bad = capture(&window);
        bad[key] = value;
        assert_eq!(desk.code(Method::Capture, bad), Code::InvalidRequest, "{key}");
    }
    for digest in [
        json!(null),
        json!(true),
        json!(""),
        json!("Only"),
        json!("png"),
        json!(["only"]),
    ] {
        let mut bad = capture(&window);
        bad["digest"] = digest;
        assert_eq!(desk.code(Method::Capture, bad), Code::InvalidRequest);
    }
    let mut desktop = capture(&window);
    desktop["kind"] = json!("desktop");
    assert_eq!(desk.code(Method::Capture, desktop), Code::UnsupportedOperation);
}

/// A picture of a display is always looked at.
#[test]
fn only_a_window_has_a_digest() {
    let mut desk = Desk::new(false);
    let operation = desk.read(&nothing());
    let mut capture = json!({"operation": operation, "target": nothing(), "kind": "display",
        "display": "nowhere", "maxDimension": 1280});
    let reply = desk.call(Method::Capture, capture.clone()).unwrap();
    assert!(reply["image"]["stopReasons"].is_array(), "{reply}");
    for digest in ["beside", "only"] {
        capture["digest"] = json!(digest);
        assert_eq!(desk.code(Method::Capture, capture.clone()), Code::InvalidRequest);
    }
}

#[test]
fn a_read_of_a_window_that_ended_does_not_open() {
    let mut desk = Desk::new(false);
    let window = desk.window();
    desk.fake.destroy(directory::system::Hwnd(40));
    assert_eq!(desk.code(Method::Begin, read(&window)), Code::StaleTarget);
    assert!(desk.session.open.is_none());
}

#[test]
fn an_unclear_begin_is_refused_before_anything_happens() {
    let mut desk = Desk::new(true);
    let window = desk.window();
    let mut pictured = window.clone();
    pictured["capture"] = json!("capture:1");
    let directed = |kind: &str| {
        json!({"mode": "write", "target": pictured, "dispatchEvidence": "v1",
            "intent": {"kind": kind, "parameters": {}}})
    };
    let with = |mut params: Value, key: &str, value: Value| {
        params[key] = value;
        params
    };
    for (n, (params, code)) in [
        (with(read(&window), "mode", json!("write")), Code::InvalidRequest),
        (with(read(&window), "mode", json!("launch")), Code::InvalidRequest),
        (
            with(read(&window), "intent", json!({"kind": "read"})),
            Code::InvalidRequest,
        ),
        (with(read(&window), "clickContract", json!("v3")), Code::InvalidRequest),
        (with(read(&window), "intentEvidence", json!("v1")), Code::InvalidRequest),
        (read(&pictured), Code::InvalidRequest),
        (read(&global()), Code::InvalidRequest),
        (
            with(global_key(), "dispatchEvidence", json!("v1")),
            Code::InvalidRequest,
        ),
        (
            with(
                global_key(),
                "intent",
                json!({"kind": "key", "globalInput": false, "parameters": {}}),
            ),
            Code::InvalidRequest,
        ),
        (
            with(
                global_key(),
                "intent",
                json!({"kind": "launch", "globalInput": true, "parameters": {}}),
            ),
            Code::UnsupportedOperation,
        ),
        (directed("click"), Code::InvalidRequest),
        (
            with(directed("click"), "clickContract", json!("v1")),
            Code::InvalidRequest,
        ),
        (
            with(directed("scroll"), "clickContract", json!("v3")),
            Code::InvalidRequest,
        ),
        (
            with(directed("drag"), "dispatchEvidence", json!("v2")),
            Code::InvalidRequest,
        ),
        (directed("insert"), Code::UnsupportedOperation),
        (with(directed("scroll"), "target", window.clone()), Code::InvalidRequest),
        (with(directed("scroll"), "target", nothing()), Code::InvalidRequest),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(desk.code(Method::Begin, params), code, "case {n}");
    }
    assert!(desk.log().is_empty(), "nobody waited for the desktop");
    assert!(desk.session.open.is_none());
}

#[test]
fn desktop_input_needs_the_permission_of_hello() {
    let mut desk = Desk::new(false);
    assert_eq!(desk.code(Method::Begin, global_key()), Code::PermissionRequired);
    assert!(desk.log().is_empty());
}

/// Not by accident of a missing window or list: the same requests reach the
/// next check in a session of the other kind.
#[test]
fn a_session_for_pixels_refuses_every_way_past_the_picture() {
    let element = |target: &Value| {
        json!({"mode": "write", "target": target, "intent": {"kind": "element", "parameters": {
            "snapshot": "elements:1", "element": 1, "action": "invoke"}}})
    };
    let gesture = |target: &Value| {
        let mut target = target.clone();
        target["capture"] = "capture:1".into();
        json!({"mode": "write", "target": target, "clickContract": "v3", "dispatchEvidence": "v1",
            "intent": {"kind": "click", "parameters": {"button": "left", "count": 1, "x": 5, "y": 5}}})
    };
    let mut codes = Vec::new();
    for door in [Door::Open, Door::Closed] {
        let mut desk = Desk::new(true);
        desk.session.cx.door = door;
        let window = desk.window();
        let operation = desk.read(&window);
        let list = json!({"operation": operation, "target": window,
            "read": {"maxElements": 5, "maxDepth": 5, "maxText": 5, "offscreen": false}});
        codes.push([
            desk.code(Method::Elements, list),
            {
                desk.call(Method::Finish, json!({"operation": operation})).unwrap();
                desk.code(Method::Begin, element(&window))
            },
            desk.code(Method::Begin, gesture(&window)),
        ]);
        // Neither the lease nor the operation of the desktop is left behind.
        assert!(desk.session.open.is_none() && !desk.session.retired);
        assert_ne!(
            desk.call(Method::Begin, global_key()).err().map(|failure| failure.code),
            Some(Code::PermissionRequired),
            "input in front stays possible"
        );
    }
    assert_eq!(codes[1], [Code::PermissionRequired; 3]);
    assert!(!codes[0].contains(&Code::PermissionRequired), "{:?}", codes[0]);
}

#[test]
fn a_session_for_pixels_does_not_offer_the_methods_at_all() {
    let offered = |pixels_only| {
        crate::desktop_driver::capabilities(wire::Permits {
            global_input: true,
            pixels_only,
        })
    };
    let (all, few) = (offered(false), offered(true));
    let gone: Vec<_> = all.iter().filter(|name| !few.contains(name)).collect();
    assert_eq!(
        gone,
        [
            &"nativeDirectedFallbackV1",
            &"nativeDispatchEvidenceV1",
            &"nativeClickPipelineV3",
            &"nativeElementsV1"
        ]
    );
    assert!(few.iter().all(|name| all.contains(name)) && few.contains(&"nativeGlobalWindowClickV1"));
}

#[test]
fn a_refused_preparation_gives_the_desktop_back() {
    let mut desk = Desk::new(true);
    let mut window = desk.window();
    window["capture"] = json!("capture:1");
    let scroll = json!({"mode": "write", "target": window, "dispatchEvidence": "v1",
        "intent": {"kind": "scroll", "parameters": {}}});
    for params in [global_key(), scroll.clone()] {
        assert!(desk.call(Method::Begin, params).is_err());
        assert_eq!(desk.log(), ["lease", "release"]);
        desk.screen.0.borrow_mut().log.clear();
    }
    // The window is looked at after the wait for the desktop.
    desk.fake.destroy(directory::system::Hwnd(40));
    assert_eq!(desk.code(Method::Begin, scroll), Code::StaleTarget);
    assert_eq!(desk.log(), ["lease", "release"]);
    // A lease that Windows did not take back retires the driver.
    desk.screen.0.borrow_mut().release_fails = true;
    assert!(desk.call(Method::Begin, global_key()).is_err());
    assert_eq!(desk.code(Method::Begin, read(&nothing())), Code::ExecutionUnknown);
}

#[test]
fn waiting_for_another_driver_ends_with_the_request() {
    let mut desk = Desk::new(true);
    desk.screen.0.borrow_mut().taken = true;
    assert_eq!(desk.code(Method::Begin, global_key()), Code::DeadlineExceeded);
    let (request, cancel) = desk.request();
    desk.clock.cancel_after(Duration::from_millis(100), &cancel);
    let stopped = desk.session.perform(Method::Begin, &global_key(), &request);
    assert_eq!(stopped.unwrap_err().code, Code::Cancelled);
    assert!(desk.log().is_empty());
}

#[test]
fn an_approved_input_runs_once_and_is_cleaned_up_before_the_lease() {
    let mut desk = Desk::new(true);
    let (area, log) = Recorder::new();
    let id = desk.write(&global(), area);
    let command = execute(&id, &global(), "global");
    let reply = desk.call(Method::Execute, command.clone()).unwrap();
    assert_eq!(reply["dispatch"], "dispatched");
    assert_eq!(reply["cleanup"], "complete");
    assert_eq!(reply["target"], global());
    assert_eq!(reply.get("errorCode"), Some(&Value::Null));
    assert!(reply.get("click").is_none());
    assert_eq!(desk.code(Method::Execute, command), Code::InvalidRequest);
    assert_eq!(*log.borrow(), ["execute"]);
    assert_eq!(desk.log(), ["lease"]);
    let ended = desk.call(Method::Finish, json!({"operation": id})).unwrap();
    assert_eq!(ended["cleanup"], "complete");
    assert_eq!(*log.borrow(), ["execute", "finish", "drop"]);
    assert_eq!(desk.log(), ["lease", "release"]);
}

#[test]
fn a_wrong_command_runs_nothing_and_does_not_use_up_the_approval() {
    let mut desk = Desk::new(true);
    let (area, log) = Recorder::new();
    let id = desk.write(&global(), area);
    let good = execute(&id, &global(), "global");
    for (path, value) in [
        ("/step", json!(2)),
        ("/step", json!(0)),
        ("/command/kind", json!("pointer_sequence")),
        ("/command/primitiveId", json!("other")),
        ("/command/foreground", json!(true)),
        ("/command/target", nothing()),
        ("/command", json!({})),
        ("/operation", json!("operation:0")),
    ] {
        let mut bad = good.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(desk.call(Method::Execute, bad).is_err(), "{path}");
    }
    assert!(log.borrow().is_empty());
    assert!(desk.call(Method::Execute, good).is_ok());
}

#[test]
fn window_input_needs_a_fresh_offer() {
    let mut desk = Desk::new(false);
    let mut window = desk.window();
    window["capture"] = json!("capture:1");
    let (area, log) = Recorder::new();
    let id = desk.write(&window, area);
    assert_eq!(
        desk.code(Method::Execute, execute(&id, &window, "global")),
        Code::StaleTarget
    );
    let query = |query: Value| json!({"operation": id, "target": window, "query": query});
    let context = json!({"kind": "inputContext", "minimum": true, "within": []});
    for bad in [
        json!({"kind": "inputContext", "minimum": false, "within": []}),
        json!({"kind": "inputContext", "minimum": true, "within": ["node"]}),
        json!({"kind": "applications", "minimum": true, "within": []}),
        json!({"kind": "applications"}),
    ] {
        assert!(desk.call(Method::Inspect, query(bad)).is_err());
    }
    assert!(log.borrow().is_empty());
    let first = desk.call(Method::Inspect, query(context.clone())).unwrap();
    let second = desk.call(Method::Inspect, query(context.clone())).unwrap();
    assert_eq!(second["binding"], window);
    let offer = |reply: &Value| reply["primitives"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        desk.code(Method::Execute, execute(&id, &window, &offer(&first))),
        Code::StaleTarget
    );
    let reply = desk
        .call(Method::Execute, execute(&id, &window, &offer(&second)))
        .unwrap();
    assert_eq!(reply["target"], window);
    assert_eq!(*log.borrow(), ["inspect", "inspect", "execute"]);
    assert_eq!(desk.code(Method::Inspect, query(context)), Code::UnsupportedOperation);
}

#[test]
fn a_failed_or_uncertain_input_ends_the_operation_at_once() {
    let partial = Failure::new(Code::InputUnavailable, "one event was refused");
    let answers: [fn(&Request) -> Result<Receipt>; 3] = [
        |request| {
            request.accepted();
            Err(Failure::stale("the window changed"))
        },
        |_| {
            Ok(Receipt {
                dispatch: Dispatch::Partial,
                ..done(Some(Failure::new(Code::InputUnavailable, "one event was refused")))
            })
        },
        |request| {
            request.sending()?;
            request.wait(TIME * 2)?;
            Ok(done(None))
        },
    ];
    for (n, answer) in answers.into_iter().enumerate() {
        let mut desk = Desk::new(true);
        let (mut area, log) = Recorder::new();
        area.answer = answer;
        let id = desk.write(&global(), area);
        let result = desk.call(Method::Execute, execute(&id, &global(), "global"));
        match n {
            0 => assert_eq!(
                result.unwrap_err(),
                Failure::stale("the window changed").with_effect(Effect::Partial)
            ),
            1 => {
                let reply = result.unwrap();
                assert_eq!(reply["errorCode"], partial.code.text());
                assert_eq!(reply["dispatch"], "partial");
            }
            _ => {
                let failure = result.unwrap_err();
                assert_eq!(
                    (failure.code, failure.effect),
                    (Code::DeadlineExceeded, Effect::Possible)
                );
            }
        }
        assert_eq!(*log.borrow(), ["execute", "finish", "drop"], "case {n}");
        assert_eq!(desk.log(), ["lease", "release"]);
        let ended = desk.call(Method::Finish, json!({"operation": id})).unwrap();
        assert_eq!(ended["cleanup"], "complete");
        assert!(
            desk.call(Method::Begin, read(&nothing())).is_ok(),
            "clean, so still usable"
        );
    }
}

#[test]
fn an_input_that_may_still_be_held_retires_the_driver() {
    for case in 0..3 {
        let mut desk = Desk::new(true);
        let (mut area, _log) = Recorder::new();
        match case {
            0 => area.clean = false,
            1 => {
                area.answer = |_| {
                    Ok(Receipt {
                        clean: false,
                        ..done(None)
                    })
                }
            }
            _ => desk.screen.0.borrow_mut().release_fails = true,
        }
        let id = desk.write(&global(), area);
        let reply = desk.call(Method::Execute, execute(&id, &global(), "global")).unwrap();
        assert_eq!(reply["cleanup"] == "failed", case == 1);
        let ended = desk.call(Method::Finish, json!({"operation": id})).unwrap();
        assert_eq!(ended, json!({"cleanup": "failed"}), "case {case}");
        assert_eq!(desk.code(Method::Begin, read(&nothing())), Code::ExecutionUnknown);
    }
}

#[test]
fn an_operation_ends_with_the_time_of_its_begin() {
    let mut desk = Desk::new(true);
    let (area, log) = Recorder::new();
    let id = desk.write(&global(), area);
    assert!(desk.session.expires().is_some());
    desk.clock.advance(TIME);
    assert_eq!(
        desk.code(Method::Execute, execute(&id, &global(), "global")),
        Code::StaleTarget
    );
    assert_eq!(*log.borrow(), ["finish", "drop"], "released without being sent");
    assert_eq!(desk.session.expires(), None);
    // An execute that starts just before the end does not outlast it.
    let (mut area, _log) = Recorder::new();
    area.answer = |request| {
        assert_eq!(request.remaining(), Duration::from_secs(1));
        Ok(done(None))
    };
    let id = desk.write(&global(), area);
    desk.clock.advance(TIME - Duration::from_secs(1));
    assert!(desk.call(Method::Execute, execute(&id, &global(), "global")).is_ok());
    // Without any further request the loop calls `expire`.
    desk.session.expire();
    assert_eq!(desk.log(), ["lease", "release", "lease", "release"]);
}

#[test]
fn a_cancel_between_inspect_and_execute_sends_nothing() {
    let mut desk = Desk::new(true);
    let (area, log) = Recorder::new();
    let id = desk.write(&global(), area);
    let (request, cancel) = desk.request();
    cancel.set();
    let result = desk
        .session
        .perform(Method::Execute, &execute(&id, &global(), "global"), &request);
    assert_eq!(result.unwrap_err().code, Code::Cancelled);
    assert_eq!(*log.borrow(), ["finish", "drop"]);
    assert_eq!(desk.log(), ["lease", "release"]);
}

#[test]
fn a_panic_in_a_part_releases_everything_and_accepts_no_more_work() {
    let mut desk = Desk::new(true);
    let (mut area, log) = Recorder::new();
    area.panics = true;
    let id = desk.write(&global(), area);
    let command = execute(&id, &global(), "global");
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| desk.call(Method::Execute, command)));
    assert!(crashed.is_err());
    // What the loop does next. See `serve`.
    desk.session.abandon();
    assert_eq!(*log.borrow(), ["execute", "finish", "drop"]);
    assert_eq!(desk.log(), ["lease", "release"]);
    assert_eq!(desk.code(Method::Begin, read(&nothing())), Code::ExecutionUnknown);
    assert!(desk.call(Method::Finish, json!({"operation": id})).is_ok());
}

#[test]
fn a_session_that_is_dropped_releases_too() {
    let mut desk = Desk::new(true);
    let (area, log) = Recorder::new();
    desk.write(&global(), area);
    let screen = desk.screen.clone();
    drop(desk);
    assert_eq!(*log.borrow(), ["drop"]);
    assert_eq!(screen.0.borrow().log, ["lease", "release"]);
}
