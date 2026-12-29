// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/Directed/DirectedPair.cs, tests/native/windows/DirectedInputTests.cs, tests/native/windows/AppHeldDragTests.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Whole gestures through a real session, on a desktop made of values. The
//! program behind the window is a closure, so it can change something at the
//! worst moment.
use super::{
    fake::{area, Fake, Lending},
    pair::World,
    State,
};
use crate::desktop_driver::{
    capture::registry::Geometry,
    directory::{
        binding::{Binding, Target},
        system::{fake::Fake as Directory, Hwnd},
        Windows,
    },
    request::{fake::Manual, Cancel, LastInput},
    screen::{fake::Fake as Screen, Desktop},
    serve::Runtime,
    session::{Context, Session},
    wire::{Code, Failure, Method, Result},
};
use serde_json::{json, Value};
use std::{rc::Rc, sync::Arc, time::Duration};

const APP: Hwnd = Hwnd(40);
const CHILD: Hwnd = Hwnd(41);
const FRONT: Hwnd = Hwnd(90);
/// The program's input thread in the fake.
const THREAD: u32 = 70;

const fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

struct Bench {
    session: Session,
    fake: Fake,
    directory: Directory,
    screen: Screen,
    clock: Manual,
    last_input: LastInput,
    target: Value,
}

impl Bench {
    /// "notes" lies at 100,100 with 800 by 600 pixels, behind another window.
    fn new() -> Self {
        let directory = Directory::new();
        directory.process(7, "notes");
        directory.window(APP.0, 7, "Draft");
        let mut windows = Windows::new("s".into(), Arc::new(directory.clone()), directory.registry.clone());
        let clock = Manual::new();
        let fake = Fake::with(directory.registry.clone(), clock.clone());
        fake.window(APP, 7, [100, 100, 800, 600]);
        fake.window(FRONT, 9, [0, 0, 1920, 1080]);
        fake.state().front = Some(FRONT);
        let request = clock.request(ms(5000)).0;
        let row = windows.catalogue("notes", &request).unwrap()["windows"][0]["window"].clone();
        let mut target = json!({"session": "s", "instance": row["instance"], "rootWindow": row["window"],
            "surface": row["surface"], "node": null, "capture": null});
        let Ok(Target::Window(binding)) = Target::parse(&target, "s") else {
            panic!("a bound window");
        };
        let screen = Screen::new();
        let mut cx = Context::new(windows, Rc::new(screen.clone()));
        target["capture"] = picture(&mut cx, &binding, &screen, 96).into();
        cx.directed = State {
            world: Some(World {
                win: Arc::new(fake.clone()),
                helpers: Arc::new(fake.clone()),
                events: fake.events().clone(),
                desktop: Rc::new(screen.clone()),
                last_input: cx.last_input.clone(),
                door: cx.door,
            }),
        };
        Self {
            last_input: cx.last_input.clone(),
            session: Session::new("s".into(), false, cx),
            fake,
            directory,
            screen,
            clock,
            target,
        }
    }

    /// A program that takes the mouse while a button is down, as most do.
    fn capturing(self) -> Self {
        self.fake.app(|fake, call| {
            match call.message.id {
                0x201 | 0x204 => fake.capture(THREAD, Some(call.to)),
                0x202 | 0x205 | 0x1f => fake.capture(THREAD, None),
                _ => {}
            }
            Some(0)
        });
        self
    }

    /// Two controls, so that no single window gets everything.
    fn with_child(self) -> Self {
        self.fake.child(CHILD, APP, [110, 110, 300, 200]);
        self
    }

    fn call(&mut self, method: Method, params: &Value, time: u64) -> (Result<Value>, Cancel) {
        let (request, cancel) = self.clock.request(ms(time));
        (self.session.perform(method, params, &request), cancel)
    }

    fn begin(&mut self, kind: &str, parameters: Value) -> Result<String> {
        let mut params = json!({"mode": "write", "target": self.target, "dispatchEvidence": "v1",
            "intent": {"kind": kind, "parameters": parameters}});
        if kind == "click" {
            params["clickContract"] = json!("v3");
        }
        let reply = self.call(Method::Begin, &params, 6000).0?;
        Ok(reply["operation"].as_str().unwrap().to_owned())
    }

    fn inspect(&mut self, operation: &str) -> Result<String> {
        let params = json!({"operation": operation, "target": self.target,
            "query": {"kind": "inputContext", "minimum": true, "within": []}});
        let reply = self.call(Method::Inspect, &params, 6000).0?;
        Ok(reply["primitives"][0]["id"].as_str().unwrap().to_owned())
    }

    fn execute(&mut self, operation: &str, primitive: &str) -> Result<Value> {
        let params = json!({"operation": operation, "step": 1, "command": {"kind": "pointer_sequence",
            "primitiveId": primitive, "target": self.target, "foreground": false}});
        self.call(Method::Execute, &params, 2500).0
    }

    /// As the client does it: begin, inspect, execute, finish.
    fn run(&mut self, kind: &str, parameters: Value) -> Result<Value> {
        let operation = self.begin(kind, parameters)?;
        let result = self
            .inspect(&operation)
            .and_then(|primitive| self.execute(&operation, &primitive));
        let end = self.call(Method::Finish, &json!({"operation": operation}), 1000).0;
        let clean = end.unwrap()["cleanup"] == "complete";
        assert_eq!(
            clean,
            result.as_ref().map_or(true, |reply| reply["cleanup"] == "complete")
        );
        result
    }

    fn click(&mut self, button: &str, count: u32) -> Result<Value> {
        self.run("click", json!({"button": button, "count": count, "x": 20, "y": 30}))
    }

    fn scroll(&mut self, direction: &str, pages: f64) -> Result<Value> {
        self.run(
            "scroll",
            json!({"x": 20, "y": 30, "direction": direction, "pages": pages}),
        )
    }

    /// 24 pixels to the right: three steps.
    fn drag(&mut self) -> Result<Value> {
        self.run("drag", json!({"fromX": 20, "fromY": 30, "toX": 44, "toY": 30}))
    }

    fn retired(&mut self) -> bool {
        let reply = self.click("left", 1);
        matches!(
            reply,
            Err(Failure {
                code: Code::ExecutionUnknown,
                ..
            })
        )
    }
}

/// Target and reply of one finished gesture, for the tests of the client that
/// checks them.
#[cfg(windows)]
pub(crate) fn reply(kind: &str) -> (Value, Value) {
    let mut bench = Bench::new().with_child().capturing();
    let reply = match kind {
        "click" => bench.click("left", 2),
        "scroll" => bench.scroll("down", 2.0),
        _ => bench.drag(),
    };
    (bench.target.clone(), reply.unwrap())
}

fn picture(cx: &mut Context, binding: &Binding, screen: &Screen, dpi: u32) -> String {
    let geometry = Geometry::new([100, 100], [800, 600], 1280).unwrap();
    let layout = screen.layout().unwrap();
    cx.captures
        .add(binding, geometry, layout, area([100, 100, 800, 600]), dpi, None)
        .unwrap()
}

fn code(result: Result<Value>) -> Code {
    result.expect_err("a refusal").code
}

/// The input messages, without markers and helpers.
fn messages(bench: &Bench) -> Vec<String> {
    let sent = |line: &String| ["send", "post", "notify"].iter().any(|how| line.starts_with(how));
    bench.fake.log().into_iter().filter(sent).collect()
}

fn stages<'a>(reply: &'a Value, stage: &str) -> Vec<(&'a str, &'a str)> {
    let effects = reply["impact"]["effects"].as_array().unwrap();
    let text = |effect: &'a Value, key: &str| effect[key].as_str().unwrap();
    effects
        .iter()
        .filter(|effect| effect["stage"] == stage)
        .map(|effect| (text(effect, "mechanism"), text(effect, "state")))
        .collect()
}

#[test]
fn a_click_is_one_press_and_one_release_in_the_controls_own_units() {
    let mut bench = Bench::new().with_child().capturing();
    let reply = bench.click("left", 1).unwrap();
    // The point 120,130 on the screen is 10,20 in the control.
    assert_eq!(
        bench.fake.log(),
        [
            "borrow Some(Left)",
            "mark move 70 0 120,130",
            "send left 41 1 10,20",
            "give back",
            "mark move 70 0 120,130",
            "send left-up 41 0 10,20",
            "leave",
        ]
    );
    assert_eq!(reply["dispatch"], "dispatched");
    assert_eq!(reply["cleanup"], "complete");
    assert_eq!(reply["click"]["transportEvidence"]["submitted"], 2);
    assert_eq!(reply["click"]["transportEvidence"]["expected"], 2);
    assert_eq!(stages(&reply, "input"), [("SendMessageTimeoutW", "invoked")]);
    assert_eq!(
        stages(&reply, "preparation"),
        [("PostThreadMessageW(WM_MOUSEMOVE)", "invoked")]
    );
    assert!(stages(&reply, "cleanup").is_empty());
    let changes = reply["impact"]["desktopChanges"].as_object().unwrap();
    assert!(changes.values().all(|change| change == "no"), "{changes:?}");
    assert_eq!(bench.screen.0.borrow().log, ["lease", "release"]);
}

/// The frame of a store app, with the app of another program in `CHILD`.
fn store_app() -> Bench {
    let mut bench = Bench::new();
    bench.directory.process(8, "CalculatorApp");
    bench.directory.inside(CHILD.0, APP.0, 8);
    bench.directory.desk().apps.insert(APP, CHILD);
    bench.fake.child(CHILD, APP, [110, 110, 300, 200]);
    bench.fake.change(CHILD, |window| (window.pid, window.thread) = (8, 80));
    bench.fake.gui(80, |_| {});
    let cx = bench.session.context();
    let target = Target::parse(&bench.target, "s");
    let Ok(Target::Window(binding)) = target else {
        panic!("a bound window");
    };
    let whole = cx.windows.whole(cx.windows.resolve(&binding).unwrap()).unwrap();
    let old = cx.captures.find(&binding).unwrap();
    let (geometry, layout) = (old.geometry, old.layout.clone());
    let picture = cx
        .captures
        .add(&binding, geometry, layout, old.window, old.dpi, whole.inner());
    bench.target["capture"] = picture.unwrap().into();
    bench
}

#[test]
fn a_covered_store_app_gets_messages_through_its_frame() {
    let mut bench = store_app();
    let reply = bench.click("left", 1).unwrap();
    assert_eq!(messages(&bench), ["send left 41 1 10,20", "send left-up 41 0 10,20"]);
    assert_eq!(reply["dispatch"], "dispatched");
    // Only the app itself. Whatever else another program puts there gets nothing.
    type Change = fn(&Bench);
    let changes: [(&str, Change); 5] = [
        ("another program", |bench| {
            bench.directory.process(9, "other");
            bench.fake.change(CHILD, |window| window.pid = 9);
        }),
        ("no store app any more", |bench| bench.directory.desk().apps.clear()),
        ("the app ended", |bench| bench.directory.destroy(CHILD)),
        ("the process number was used again", |bench| {
            bench.directory.desk().processes.get_mut(&8).unwrap().created = Some(1);
        }),
        ("higher rights", |bench| {
            bench.fake.change(CHILD, |window| window.permitted = Some(false));
        }),
    ];
    for (name, change) in changes {
        let mut bench = store_app();
        change(&bench);
        assert!(bench.click("left", 1).is_err(), "{name}");
        assert_eq!(messages(&bench), [""; 0], "{name}");
    }
    // The picture showed the frame before the app was in it.
    let mut bench = store_app();
    bench.directory.desk().apps.clear();
    let picture = {
        let cx = bench.session.context();
        let Ok(Target::Window(binding)) = Target::parse(&bench.target, "s") else {
            panic!("a bound window");
        };
        picture(cx, &binding, &bench.screen.clone(), 96)
    };
    bench.target["capture"] = picture.into();
    bench.directory.desk().apps.insert(APP, CHILD);
    assert_eq!(code(bench.click("left", 1)), Code::StaleTarget);
}

#[test]
fn a_right_and_a_double_click_use_their_own_messages() {
    let mut bench = Bench::new().with_child().capturing();
    bench.click("right", 1).unwrap();
    assert_eq!(messages(&bench), ["send right 41 2 10,20", "send right-up 41 0 10,20"]);
    for (wants, second) in [(true, "left-again"), (false, "left")] {
        let mut bench = Bench::new().with_child().capturing();
        bench.fake.change(CHILD, |window| window.double_clicks = wants);
        let reply = bench.click("left", 2).unwrap();
        assert_eq!(
            messages(&bench),
            [
                "send left 41 1 10,20".to_owned(),
                "send left-up 41 0 10,20".into(),
                format!("send {second} 41 1 10,20"),
                "send left-up 41 0 10,20".into(),
            ]
        );
        assert_eq!(reply["click"]["transportEvidence"]["expected"], 4);
    }
}

/// QueuedClickReceipt: one surface alone gets its buttons through its queue.
#[test]
fn a_window_without_controls_gets_a_posted_click() {
    let mut bench = Bench::new().capturing();
    let reply = bench.click("left", 1).unwrap();
    assert_eq!(messages(&bench), ["post left 40 1 20,30", "post left-up 40 0 20,30"]);
    assert_eq!(stages(&reply, "input"), [("PostMessageW", "invoked")]);
    assert!(!reply["detail"].as_str().unwrap().contains("handled"));
    assert_eq!(reply["click"]["transportEvidence"]["submitted"], 2);
    let mut bench = Bench::new().capturing();
    bench.click("right", 1).unwrap();
    assert!(messages(&bench).iter().all(|line| line.starts_with("send")));
}

/// PointerDelivery.PreferQueue: only a click by itself waits in the queue. A
/// second press that is sent could overtake a first one that still waits.
#[test]
fn both_halves_of_a_double_click_take_the_same_way() {
    let mut bench = Bench::new().capturing();
    let reply = bench.click("left", 2).unwrap();
    assert_eq!(
        messages(&bench),
        [
            "send left 40 1 20,30",
            "send left-up 40 0 20,30",
            "send left-again 40 1 20,30",
            "send left-up 40 0 20,30",
        ]
    );
    assert_eq!(stages(&reply, "input"), [("SendMessageTimeoutW", "invoked")]);
}

#[test]
fn a_full_queue_is_a_refusal_and_nothing_was_sent() {
    let mut bench = Bench::new();
    bench.fake.app(|_, call| (call.how != "post").then_some(0));
    let failure = bench.click("left", 1).unwrap_err();
    assert_eq!(failure.code, Code::InputUnavailable);
    assert_eq!(messages(&bench).len(), 1, "never tried again");
    assert!(!bench.retired());
}

#[test]
fn a_scroll_is_one_wheel_message_for_each_page() {
    let mut bench = Bench::new().with_child();
    let reply = bench.scroll("down", 2.5).unwrap();
    let wheel = |delta: i32| format!("send wheel 41 {} 120,130", delta << 16);
    assert_eq!(messages(&bench), [wheel(-360), wheel(-360), wheel(-180)]);
    assert_eq!(reply["dispatch"], "dispatched");
    assert!(reply.get("click").is_none());
    let mut bench = Bench::new().with_child();
    bench.scroll("right", 0.5).unwrap();
    assert_eq!(messages(&bench), [format!("send hwheel 41 {} 120,130", 180 << 16)]);
}

#[test]
fn a_wheel_hides_the_persons_keys_from_the_window() {
    let mut bench = Bench::new().with_child();
    bench.fake.state().keys.insert(0x11);
    bench.scroll("up", 1.0).unwrap();
    let log = bench.fake.log();
    assert_eq!(log.first().unwrap(), "borrow None");
    assert_eq!(log.last().unwrap(), "leave");
}

#[test]
fn a_takeover_ends_a_scroll_between_two_pages() {
    let mut bench = Bench::new().with_child();
    bench.fake.app(|fake, call| {
        if call.message.id == 0x20a {
            fake.state().cursor = Some([500, 500]);
            fake.change(FRONT, |window| window.visible = false);
            fake.state().keys.insert(1);
        }
        Some(0)
    });
    let reply = bench.scroll("down", 3.0).unwrap();
    assert_eq!(messages(&bench).len(), 1);
    assert_eq!(reply["dispatch"], "partial");
    assert_eq!(reply["cleanup"], "complete", "a wheel holds nothing");
}

/// QueuedDragReceipts and the shield around them.
#[test]
fn a_drag_goes_under_a_shield_from_the_first_to_the_last_message() {
    let mut bench = Bench::new().with_child().capturing();
    let reply = bench.drag().unwrap();
    let log = bench.fake.log();
    let log: Vec<_> = log
        .iter()
        .map(String::as_str)
        .filter(|line| !line.starts_with("mark"))
        .collect();
    assert_eq!(
        log,
        [
            "cover",
            "borrow Some(Left)",
            "send left 41 1 10,20",
            "send move 41 1 18,20",
            "send move 41 1 26,20",
            "send move 41 1 34,20",
            "give back",
            "send left-up 41 0 34,20",
            "leave",
            "uncover",
        ]
    );
    assert_eq!(reply["preparation"], json!(["dragHandoff"]));
    assert_eq!(reply["dispatch"], "dispatched");
    assert_eq!(stages(&reply, "preparation")[0], ("dragHandoff", "invoked"));
    // The same, with the button through the queue and the moves directly.
    let mut bench = Bench::new().capturing();
    let reply = bench.drag().unwrap();
    assert_eq!(
        messages(&bench),
        [
            "post left 40 1 20,30",
            "send move 40 1 28,30",
            "send move 40 1 36,30",
            "send move 40 1 44,30",
            "notify move 40 0 44,30",
            "post left-up 40 0 44,30",
        ]
    );
    assert_eq!(stages(&reply, "input").len(), 1);
}

#[test]
fn a_drag_without_a_visible_sign_does_not_begin() {
    let mut bench = Bench::new().capturing();
    bench.fake.state().shield_fails = true;
    assert_eq!(code(bench.drag()), Code::InputUnavailable);
    assert!(messages(&bench).is_empty());
}

/// MovingEndpoints and Coordinates: the points belong to the picture.
#[test]
fn a_gesture_follows_a_moved_window_and_not_a_resized_one() {
    let mut bench = Bench::new().capturing();
    bench
        .fake
        .change(APP, |window| window.rect = area([-60, 400, 800, 600]));
    bench.drag().unwrap();
    assert_eq!(messages(&bench)[0], "post left 40 1 20,30");
    // It moves with every step it handles.
    let mut bench = Bench::new().with_child();
    bench.fake.app(|fake, call| {
        if call.message.id == 0x200 && call.how == "send" {
            for window in [APP, CHILD] {
                fake.change(window, |window| {
                    window.rect.left += 5;
                    window.rect.right += 5;
                });
            }
        }
        Some(0)
    });
    bench.drag().unwrap();
    assert_eq!(messages(&bench).last().unwrap(), "send left-up 41 0 34,20");
    let mut bench = Bench::new().capturing();
    bench
        .fake
        .change(APP, |window| window.rect = area([100, 100, 801, 600]));
    assert_eq!(code(bench.click("left", 1)), Code::SnapshotExpired);
    assert!(messages(&bench).is_empty());
}

/// Every reason to refuse, before anything has been sent.
#[test]
fn an_unfit_window_gets_nothing() {
    type Change = fn(&mut Bench);
    let cases: [(&str, Code, Change); 16] = [
        ("in front", Code::InputUnavailable, |b| b.fake.state().front = Some(APP)),
        ("nothing in front", Code::InputUnavailable, |b| {
            b.fake.state().front = None
        }),
        ("own window in front", Code::InputUnavailable, |b| {
            b.fake.window(Hwnd(42), 7, [0, 0, 10, 10]);
            b.fake.state().front = Some(Hwnd(42));
        }),
        ("hidden", Code::InputUnavailable, |b| {
            b.fake.change(APP, |w| w.visible = false)
        }),
        ("minimised", Code::InputUnavailable, |b| {
            b.fake.change(APP, |w| w.minimised = true)
        }),
        ("disabled", Code::InputUnavailable, |b| {
            b.fake.change(APP, |w| w.enabled = false)
        }),
        ("on another desktop", Code::InputUnavailable, |b| {
            b.fake.change(APP, |w| w.cloaked = Some(true))
        }),
        ("cloaking unknown", Code::InputUnavailable, |b| {
            b.fake.change(APP, |w| w.cloaked = None)
        }),
        ("protected", Code::InputUnavailable, |b| {
            b.fake.change(APP, |w| w.protected = Some(true))
        }),
        ("more rights", Code::InputUnavailable, |b| {
            b.fake.change(APP, |w| w.permitted = Some(false))
        }),
        ("rights unknown", Code::InputUnavailable, |b| {
            b.fake.change(APP, |w| w.permitted = None)
        }),
        ("another scale", Code::SnapshotExpired, |b| {
            b.fake.change(APP, |w| w.dpi = 144)
        }),
        ("another program", Code::UnsupportedOperation, |b| {
            b.fake.change(APP, |w| w.class = "HwndWrapper[App;;1]".into());
        }),
        ("locked", Code::DesktopUnavailable, |b| {
            b.screen.0.borrow_mut().interactive = false
        }),
        ("asleep", Code::InputUnavailable, |b| {
            b.screen.0.borrow_mut().asleep = true
        }),
        ("ended", Code::StaleTarget, |b| b.directory.destroy(APP)),
    ];
    for (name, wanted, change) in cases {
        for kind in ["click", "scroll", "drag"] {
            let mut bench = Bench::new().capturing();
            change(&mut bench);
            let result = match kind {
                "click" => bench.click("left", 1),
                "scroll" => bench.scroll("up", 1.0),
                _ => bench.drag(),
            };
            assert_eq!(code(result), wanted, "{name}: {kind}");
            assert!(bench.fake.log().is_empty(), "{name}: {kind}: {:?}", bench.fake.log());
        }
    }
}

#[test]
fn a_window_that_windows_says_nothing_about_is_not_called_protected() {
    let mut bench = Bench::new().capturing();
    bench.fake.change(APP, |window| window.protected = None);
    assert!(bench.click("left", 1).is_ok());
    assert!(!messages(&bench).is_empty());
}

#[test]
fn a_busy_window_is_left_alone() {
    type Change = fn(&Bench);
    let cases: [(&str, Change); 4] = [
        ("a menu", |b| b.fake.gui(THREAD, |gui| gui.busy = true)),
        ("a drag of its own", |b| {
            b.fake.gui(THREAD, |gui| gui.capture = Some(APP))
        }),
        ("no answer", |b| {
            b.fake.state().silent.insert(THREAD);
        }),
        ("the person presses it", |b| {
            b.fake.state().keys.insert(1);
            b.fake.state().cursor = Some([500, 500]);
            b.fake.change(FRONT, |window| window.visible = false);
        }),
    ];
    for (name, change) in cases {
        for drag in [false, true] {
            let mut bench = Bench::new();
            change(&bench);
            let result = if drag { bench.drag() } else { bench.click("left", 1) };
            assert_eq!(code(result), Code::InputUnavailable, "{name}");
            assert!(messages(&bench).is_empty(), "{name}");
        }
    }
}

#[test]
fn strange_requests_are_refused() {
    let odd = [
        ("click", json!({"button": "left", "count": 3, "x": 1, "y": 1})),
        ("click", json!({"button": "right", "count": 2, "x": 1, "y": 1})),
        ("click", json!({"button": "middle", "count": 1, "x": 1, "y": 1})),
        ("click", json!({"button": "left", "count": 1, "x": 800, "y": 1})),
        ("click", json!({"button": "left", "count": 1, "x": -1, "y": 1})),
        ("click", json!({"button": "left", "count": 1, "x": 1.5, "y": 1})),
        (
            "click",
            json!({"button": "left", "count": 1, "x": 1, "y": 1, "modifiers": []}),
        ),
        ("click", json!({"button": "left", "count": 1, "x": 1})),
        ("scroll", json!({"x": 1, "y": 1, "direction": "down", "pages": 0})),
        ("scroll", json!({"x": 1, "y": 1, "direction": "down", "pages": 10.1})),
        ("scroll", json!({"x": 1, "y": 1, "direction": "in", "pages": 1})),
        ("drag", json!({"fromX": 1, "fromY": 1, "toX": 1, "toY": 1})),
        ("drag", json!({"fromX": 1, "fromY": 1, "toX": 1, "toY": 600})),
    ];
    for (kind, parameters) in odd {
        let mut bench = Bench::new();
        assert_eq!(
            code(bench.run(kind, parameters.clone())),
            Code::InvalidRequest,
            "{parameters}"
        );
        assert!(bench.fake.log().is_empty());
        assert_eq!(bench.screen.0.borrow().log, ["lease", "release"]);
    }
}

/// Click: the person takes over after the n-th event.
#[test]
fn a_takeover_ends_a_double_click_without_a_made_up_release() {
    for stop in 1..=4 {
        let mut bench = Bench::new().with_child();
        let mut seen = 0;
        bench.fake.app(move |fake, call| {
            match call.message.id {
                0x201 | 0x203 => fake.capture(THREAD, Some(call.to)),
                0x202 | 0x1f => fake.capture(THREAD, None),
                _ => {}
            }
            if (0x201..=0x203).contains(&call.message.id) {
                seen += 1;
                if seen == stop {
                    // Their hand is on the window now, with a button.
                    fake.state().cursor = Some([500, 500]);
                    fake.change(FRONT, |window| window.visible = false);
                    fake.state().keys.insert(4);
                }
            }
            Some(0)
        });
        let result = bench.click("left", 2);
        let sent = messages(&bench);
        let buttons = sent.iter().filter(|line| line.contains(" left")).count();
        assert_eq!(buttons, stop as usize, "{sent:?}");
        let reply = result.unwrap();
        assert_eq!(reply["dispatch"], if stop == 4 { "dispatched" } else { "partial" });
        assert_eq!(reply["errorCode"].is_null(), stop == 4, "{reply}");
        // A button that is down while they press as well is theirs to end.
        assert_eq!(
            reply["cleanup"],
            if stop % 2 == 1 { "failed" } else { "complete" },
            "{stop}"
        );
        assert_eq!(bench.retired(), stop % 2 == 1);
    }
}

/// PointReceiver: the picture chose the control once. What appears at the point
/// later gets no part of the gesture.
#[test]
fn another_control_at_the_point_gets_nothing() {
    // The control moves away or closes after its n-th message.
    let leaving = |id: u32, nth: u32| {
        let bench = Bench::new().with_child();
        bench.fake.child(Hwnd(44), APP, [600, 400, 100, 100]);
        let mut seen = 0;
        bench.fake.app(move |fake, call| {
            seen += u32::from(call.message.id == id);
            if call.message.id == id && seen == nth {
                fake.change(CHILD, |window| window.rect = area([600, 400, 100, 100]));
                fake.change(Hwnd(44), |window| window.rect = area([110, 110, 300, 200]));
            }
            Some(0)
        });
        bench
    };
    let mut bench = leaving(0x201, 1);
    let reply = bench.click("left", 1).unwrap();
    assert_eq!(messages(&bench), ["send left 41 1 10,20", "send cancel 41 0 0,0"]);
    assert_eq!(reply["dispatch"], "partial");
    assert_eq!(reply["errorCode"], "input_unavailable");
    // Between the two halves of a double click.
    let mut bench = leaving(0x202, 1);
    let reply = bench.click("left", 2).unwrap();
    assert_eq!(messages(&bench), ["send left 41 1 10,20", "send left-up 41 0 10,20"]);
    assert_eq!(
        (&reply["dispatch"], &reply["cleanup"]),
        (&json!("partial"), &json!("complete"))
    );
    // Between two pages.
    let mut bench = leaving(0x20a, 1);
    let reply = bench.scroll("down", 3.0).unwrap();
    assert_eq!(messages(&bench).len(), 1, "{:?}", messages(&bench));
    assert_eq!(reply["dispatch"], "partial");
    // A drag without a capture stays with the control it began on.
    let mut bench = leaving(0x201, 1);
    bench.drag().unwrap();
    assert!(
        messages(&bench).iter().all(|line| line.contains(" 41 ")),
        "{:?}",
        messages(&bench)
    );
}

/// UnknownRelease: never a second UP, and never a click that did not happen.
#[test]
fn a_release_without_an_answer_is_unknown_and_not_repeated() {
    let mut bench = Bench::new().with_child();
    bench.fake.app(|fake, call| {
        match call.message.id {
            0x201 => fake.capture(THREAD, Some(call.to)),
            0x202 => {
                fake.capture(THREAD, None);
                return None;
            }
            _ => {}
        }
        Some(0)
    });
    let reply = bench.click("left", 2).unwrap();
    assert_eq!(messages(&bench), ["send left 41 1 10,20", "send left-up 41 0 10,20"]);
    assert_eq!(reply["dispatch"], "unknown");
    assert_eq!(reply["errorCode"], "execution_unknown");
    assert_eq!(reply["cleanup"], "complete");
    assert_eq!(reply["click"]["transportEvidence"]["callReturned"], false);
    assert_eq!(stages(&reply, "input"), [("SendMessageTimeoutW", "possible")]);
}

#[test]
fn a_press_without_an_answer_is_cancelled_and_never_released() {
    for child in [true, false] {
        let mut bench = Bench::new();
        if child {
            bench = bench.with_child();
        }
        // Handled, but too late for us.
        bench.fake.app(|fake, call| match (call.message.id, call.how) {
            (0x204, _) => {
                fake.capture(THREAD, Some(call.to));
                None
            }
            (0x1f, _) => {
                fake.capture(THREAD, None);
                Some(0)
            }
            _ => Some(0),
        });
        let window = if child { 41 } else { 40 };
        let reply = bench.click("right", 1).unwrap();
        let sent = messages(&bench);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(sent[0].starts_with(&format!("send right {window} ")));
        assert_eq!(sent[1], format!("send cancel {window} 0 0,0"));
        assert_eq!(reply["dispatch"], "unknown");
        assert_eq!(reply["cleanup"], "complete");
        assert_eq!(stages(&reply, "cleanup"), [("WM_CANCELMODE", "invoked")]);
        assert!(!bench.retired());
    }
}

/// ConfirmedEmptyDispatch: an event that was not sent is not counted.
#[test]
fn time_that_runs_out_before_an_event_counts_only_the_ones_before() {
    // The clock jumps while the target handles the wait before that event.
    for pages in 0..2 {
        let mut bench = Bench::new().with_child();
        let clock = bench.clock.clone();
        let mut wheels = 0;
        bench.fake.app(move |_, call| {
            if call.message.id == 0x20a {
                wheels += 1;
            }
            if call.message.id == 0 && wheels == pages {
                clock.advance(ms(3000));
            }
            Some(0)
        });
        let result = bench.scroll("down", 2.0);
        assert_eq!(messages(&bench).len(), pages);
        match pages {
            0 => assert_eq!(code(result), Code::DeadlineExceeded),
            _ => {
                let reply = result.unwrap();
                assert_eq!(reply["dispatch"], "partial");
                assert_eq!(reply["errorCode"], "deadline_exceeded");
                assert_eq!(reply["cleanup"], "complete");
            }
        }
    }
}

/// Every message has its own limit. What the wait before it took is not
/// taken off, or a slow program would lose its drag in the middle.
#[test]
fn a_program_that_answers_slowly_gets_the_whole_drag() {
    let slow = |bench: &Bench| {
        let clock = bench.clock.clone();
        bench.fake.app(move |fake, call| {
            clock.advance(ms(30));
            match call.message.id {
                0x201 => fake.capture(THREAD, Some(call.to)),
                0x202 | 0x1f => fake.capture(THREAD, None),
                _ => {}
            }
            Some(0)
        });
    };
    for child in [true, false] {
        let mut bench = if child { Bench::new().with_child() } else { Bench::new() };
        slow(&bench);
        let reply = bench.drag().unwrap();
        assert_eq!(
            (&reply["dispatch"], &reply["errorCode"]),
            (&json!("dispatched"), &Value::Null),
            "{reply}"
        );
        let limits = bench.fake.state().limits.clone();
        let moves: Vec<_> = limits.iter().filter(|(id, _)| *id == 0x200).collect();
        assert_eq!(moves, vec![&(0x200, ms(100)); 3]);
    }
    // The request as a whole still ends in time, and the button with it.
    let mut bench = Bench::new().with_child();
    slow(&bench);
    let long = json!({"fromX": 20, "fromY": 30, "toX": 270, "toY": 30});
    let reply = bench.run("drag", long).unwrap();
    assert_eq!(
        (&reply["dispatch"], &reply["errorCode"]),
        (&json!("partial"), &json!("deadline_exceeded"))
    );
    assert_eq!(reply["cleanup"], "complete");
    let sent = messages(&bench);
    assert!(sent.iter().any(|line| line.starts_with("send left ")), "{sent:?}");
    assert!(
        !sent.iter().any(|line| line.contains("left-up")),
        "never a drop: {sent:?}"
    );
    assert!(sent.last().unwrap().contains("cancel"), "{sent:?}");
}

#[test]
fn a_cancel_during_a_drag_lets_the_window_drop_it() {
    let mut bench = Bench::new().with_child().capturing();
    let operation = bench
        .begin("drag", json!({"fromX": 20, "fromY": 30, "toX": 200, "toY": 30}))
        .unwrap();
    let primitive = bench.inspect(&operation).unwrap();
    let (request, cancel) = bench.clock.request(ms(2500));
    bench.clock.cancel_after(ms(30), &cancel);
    let params = json!({"operation": operation, "step": 1, "command": {"kind": "pointer_sequence",
        "primitiveId": primitive, "target": bench.target, "foreground": false}});
    let reply = bench.session.perform(Method::Execute, &params, &request).unwrap();
    assert_eq!(reply["errorCode"], "cancelled");
    assert_eq!(reply["dispatch"], "partial");
    assert_eq!(reply["cleanup"], "complete");
    let log = bench.fake.log();
    assert!(!log.iter().any(|line| line.contains("left-up")), "{log:?}");
    let place = |wanted: &str| log.iter().position(|line| line.starts_with(wanted)).unwrap();
    assert!(place("give back") < place("send cancel 41"));
    assert!(place("send cancel 41") < place("leave") && place("leave") < place("uncover"));
    assert_eq!(bench.fake.gui(THREAD, |gui| gui.capture), None);
    assert!(!bench.retired());
}

/// A posted DOWN waits in the window's queue. What we send afterwards, also
/// the request to drop the press, can be handled before it.
#[test]
fn a_cancel_does_not_overtake_a_posted_press() {
    // When the window gets to it, and what the reply can say then.
    let cases = [(8, "complete"), (25, "complete"), (60, "complete"), (400, "failed")];
    for (after, cleanup) in cases {
        for (kind, parameters) in [
            ("click", json!({"button": "left", "count": 1, "x": 20, "y": 30})),
            ("drag", json!({"fromX": 20, "fromY": 30, "toX": 200, "toY": 30})),
        ] {
            let mut bench = Bench::new();
            let operation = bench.begin(kind, parameters).unwrap();
            let primitive = bench.inspect(&operation).unwrap();
            let (request, cancel) = bench.clock.request(ms(2500));
            bench.fake.app(move |fake, call| {
                match call.message.id {
                    0x201 => {
                        fake.later(ms(after), |fake| fake.capture(THREAD, Some(APP)));
                        fake.clock.cancel_after(ms(5), &cancel);
                    }
                    0x1f => fake.capture(THREAD, None),
                    _ => {}
                }
                Some(0)
            });
            let params = json!({"operation": operation, "step": 1, "command": {"kind": "pointer_sequence",
                "primitiveId": primitive, "target": bench.target, "foreground": false}});
            let reply = bench.session.perform(Method::Execute, &params, &request).unwrap();
            bench.fake.pass(ms(1000));
            let name = format!("{kind} after {after} ms: {:?}", bench.fake.log());
            assert_eq!(
                messages(&bench),
                ["post left 40 1 20,30", "send cancel 40 0 0,0"],
                "{name}"
            );
            let held = bench.fake.gui(THREAD, |gui| gui.capture).is_some();
            assert_eq!(
                (&reply["cleanup"], held),
                (&json!(cleanup), cleanup == "failed"),
                "{name}"
            );
            assert_eq!(reply["errorCode"], "cancelled", "{name}");
            assert_eq!(reply["dispatch"], "partial", "{name}");
            assert_eq!(bench.retired(), cleanup == "failed", "{name}");
        }
    }
}

/// The window gets to the press between two of our later events. The gesture
/// ends there, and the press is known as ours and taken back.
#[test]
fn a_press_that_is_handled_very_late_is_dropped() {
    let mut bench = Bench::new();
    bench.fake.app(|fake, call| {
        match call.message.id {
            0x201 => fake.later(ms(75), |fake| fake.capture(THREAD, Some(APP))),
            0x1f => fake.capture(THREAD, None),
            0 => fake.pass(ms(10)),
            _ => {}
        }
        Some(0)
    });
    let reply = bench.drag().unwrap();
    assert_eq!(messages(&bench), ["post left 40 1 20,30", "send cancel 40 0 0,0"]);
    assert_eq!(bench.fake.gui(THREAD, |gui| gui.capture), None);
    assert_eq!(
        (&reply["dispatch"], &reply["cleanup"], &reply["errorCode"]),
        (&json!("partial"), &json!("complete"), &json!("input_unavailable"))
    );
}

/// The person touches the window before it took the press. It is theirs then,
/// but nobody knows whether the press is still to come.
#[test]
fn a_press_nobody_saw_arrive_is_never_called_complete() {
    let mut bench = Bench::new();
    bench.fake.app(|fake, call| {
        fake.state().touched |= call.message.id == 0x201;
        Some(0)
    });
    let reply = bench.drag().unwrap();
    assert_eq!(messages(&bench), ["post left 40 1 20,30"]);
    assert_eq!(reply["dispatch"], "unknown");
    assert_eq!(reply["cleanup"], "failed");
    assert!(bench.retired());
}

/// Takeover: the shield takes the person's first touch.
#[test]
fn a_touch_on_the_shield_ends_the_drag_at_once() {
    let mut bench = Bench::new().with_child();
    bench.fake.app(|fake, call| {
        match call.message.id {
            0x201 => fake.capture(THREAD, Some(call.to)),
            0x1f => fake.capture(THREAD, None),
            0x200 if call.how == "send" => fake.state().touched = true,
            _ => {}
        }
        Some(0)
    });
    let reply = bench.drag().unwrap();
    assert_eq!(
        messages(&bench),
        ["send left 41 1 10,20", "send move 41 1 18,20", "send cancel 41 0 0,0"]
    );
    assert_eq!(reply["dispatch"], "partial");
    assert_eq!(reply["errorCode"], "input_unavailable");
    assert_eq!(reply["cleanup"], "complete");
}

#[test]
fn a_shield_that_is_gone_ends_the_drag() {
    let mut bench = Bench::new().with_child();
    bench.fake.app(|fake, call| {
        match call.message.id {
            0x201 => {
                fake.capture(THREAD, Some(call.to));
                fake.state().shield_lost = true;
            }
            0x1f => fake.capture(THREAD, None),
            _ => {}
        }
        Some(0)
    });
    let reply = bench.drag().unwrap();
    assert_eq!(messages(&bench), ["send left 41 1 10,20", "send cancel 41 0 0,0"]);
    assert_eq!(reply["cleanup"], "complete");
}

/// ChangedDuringTakeover: the window comes to the front and takes the mouse
/// again, now for the person. That capture is not ours to cancel.
#[test]
fn a_capture_that_was_renewed_for_the_person_is_not_cancelled() {
    let mut bench = Bench::new().with_child();
    bench.fake.app(|fake, call| {
        match call.message.id {
            0x201 => fake.capture(THREAD, Some(call.to)),
            0x200 if call.how == "send" => {
                fake.bring_to_front(APP);
                fake.state().cursor = Some([500, 500]);
                fake.capture(THREAD, None);
                fake.capture(THREAD, Some(call.to));
            }
            _ => {}
        }
        Some(0)
    });
    let reply = bench.drag().unwrap();
    let sent = messages(&bench);
    assert!(
        sent.iter().all(|line| !line.contains("cancel") && !line.contains("up")),
        "{sent:?}"
    );
    assert_eq!(reply["cleanup"], "failed", "nobody knows who holds the button now");
    assert_eq!(reply["impact"]["foregroundChanged"], "yes");
    assert!(bench.retired());
}

#[test]
fn another_window_that_takes_the_mouse_ends_the_gesture() {
    let mut bench = Bench::new().with_child();
    bench.fake.child(Hwnd(43), APP, [500, 500, 20, 20]);
    bench.fake.app(|fake, call| {
        match call.message.id {
            0x201 => fake.capture(THREAD, Some(call.to)),
            0x1f => fake.capture(THREAD, None),
            0 if fake.gui(THREAD, |gui| gui.capture) == Some(CHILD) => fake.capture(THREAD, Some(Hwnd(43))),
            _ => {}
        }
        Some(0)
    });
    let reply = bench.click("left", 1).unwrap();
    assert_eq!(messages(&bench)[0], "send left 41 1 10,20");
    assert!(
        messages(&bench).iter().all(|line| !line.contains("up")),
        "{:?}",
        messages(&bench)
    );
    assert_eq!(reply["dispatch"], "partial");
}

/// A window that ends between two messages takes everything along.
#[test]
fn a_window_that_ends_gets_no_further_message() {
    let mut bench = Bench::new().with_child();
    let directory = bench.directory.clone();
    bench.fake.app(move |fake, call| {
        if call.message.id == 0x201 {
            directory.destroy(APP);
            fake.state().windows.remove(&APP);
            fake.state().windows.remove(&CHILD);
        }
        Some(0)
    });
    let reply = bench.click("left", 1).unwrap();
    assert_eq!(messages(&bench), ["send left 41 1 10,20"]);
    assert_eq!(reply["dispatch"], "partial");
    assert_eq!(reply["errorCode"], "stale_target");
    assert_eq!(reply["cleanup"], "complete");
}

#[test]
fn a_window_that_ignores_the_cancel_loses_the_mouse() {
    for works in [true, false] {
        let mut bench = Bench::new().with_child();
        bench.fake.app(move |fake, call| {
            if call.message.id == 0x201 {
                fake.capture(THREAD, Some(call.to));
                // Then the borrowed queue is gone for the next step.
                fake.state().shield_lost = true;
                if !works {
                    fake.state().lending = Lending::Refused;
                }
            }
            Some(0)
        });
        let reply = bench.drag().unwrap();
        let log = bench.fake.log();
        assert_eq!(log.iter().filter(|line| line.contains("cancel")).count(), 1, "{log:?}");
        assert_eq!(log.iter().filter(|line| *line == "uncapture 41").count(), 1);
        assert_eq!(reply["cleanup"], if works { "complete" } else { "failed" });
    }
}

#[test]
fn an_edit_control_with_a_selection_is_not_shown_a_held_button() {
    for (selection, borrowed) in [(0x0005_0005, true), (0x0009_0005, false), (0xffff_ffff, false)] {
        let mut bench = Bench::new().with_child();
        bench.fake.change(CHILD, |window| window.base = "Edit".into());
        bench
            .fake
            .app(move |_, call| Some(if call.message.id == 0xb0 { selection } else { 0 }));
        bench.click("left", 1).unwrap();
        let log = bench.fake.log();
        assert_eq!(
            log.contains(&"borrow Some(Left)".into()),
            borrowed,
            "{selection:#x} {log:?}"
        );
    }
}

#[test]
fn a_queue_that_cannot_be_shared_still_gets_the_messages() {
    let mut bench = Bench::new().with_child().capturing();
    bench.fake.state().lending = Lending::Refused;
    let reply = bench.click("left", 1).unwrap();
    assert_eq!(reply["dispatch"], "dispatched");
}

/// A thread of ours that may still share the window's queue ends everything:
/// only a new process is certainly out of it.
#[test]
fn a_queue_that_was_not_left_is_reported_and_ends_the_driver() {
    let click: fn(&mut Bench) -> Result<Value> = |bench| bench.click("left", 1);
    let scroll: fn(&mut Bench) -> Result<Value> = |bench| {
        bench.fake.state().keys.insert(0x11);
        bench.scroll("up", 2.0)
    };
    for gesture in [click, scroll] {
        let mut bench = Bench::new().with_child().capturing();
        bench.fake.state().lending = Lending::Stuck;
        let reply = gesture(&mut bench).unwrap();
        assert!(messages(&bench).is_empty());
        assert_eq!(reply["dispatch"], "notDispatched");
        assert_eq!(reply["errorCode"], "execution_unknown");
        assert_eq!(reply["cleanup"], "failed");
        assert!(bench.retired());
    }
    // The same if the window became busy meanwhile, so that nothing is sent.
    let mut bench = Bench::new().with_child();
    bench.fake.later(Duration::ZERO, |fake| {
        fake.gui(THREAD, |gui| gui.busy = true);
        fake.state().lending = Lending::Stuck;
    });
    let reply = scroll(&mut bench).unwrap();
    assert!(messages(&bench).is_empty());
    assert_eq!(bench.fake.log(), ["borrow None", "leave"]);
    assert_eq!(reply["cleanup"], "failed");
    assert!(bench.retired());
}

#[test]
fn a_panic_in_the_middle_of_a_press_still_cancels_it() {
    let mut bench = Bench::new().with_child();
    let operation = bench
        .begin("drag", json!({"fromX": 20, "fromY": 30, "toX": 44, "toY": 30}))
        .unwrap();
    let primitive = bench.inspect(&operation).unwrap();
    let mut pressed = false;
    bench.fake.app(move |fake, call| {
        match call.message.id {
            0x201 => {
                fake.capture(THREAD, Some(call.to));
                pressed = true;
            }
            0x1f => fake.capture(THREAD, None),
            0 if pressed && std::mem::take(&mut pressed) => {
                fake.note("mistake");
                panic!("a mistake while the button is down");
            }
            _ => {}
        }
        Some(0)
    });
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| bench.execute(&operation, &primitive)));
    assert!(caught.is_err());
    let log = bench.fake.log();
    let after = &log[log.iter().position(|line| line == "mistake").unwrap()..];
    assert!(after.iter().any(|line| line == "give back"), "{after:?}");
    assert!(after.iter().any(|line| line.starts_with("send cancel 41")), "{after:?}");
    assert!(after.iter().any(|line| line == "uncover"), "{after:?}");
    // What the loop around the session does next. Nobody saw how the cancel
    // went, so it is not called complete.
    bench.session.abandon();
    let end = bench.call(Method::Finish, &json!({"operation": operation}), 1000).0;
    assert_eq!(end.unwrap()["cleanup"], "failed");
    assert!(bench.retired());
}

#[test]
fn a_change_on_the_desktop_is_reported_even_if_it_was_undone() {
    type Change = fn(&Fake, bool);
    let cases: [(&str, Change); 4] = [
        ("clipboard", |fake, on| fake.state().clipboard = if on { 4 } else { 3 }),
        ("cursor", |fake, on| {
            fake.state().cursor = Some(if on { [1, 1] } else { [1500, 900] })
        }),
        ("inputActivity", |fake, _| fake.state().activity = Some(78)),
        ("targetOrder", |fake, _| fake.state().order.swap(0, 1)),
    ];
    for (name, change) in cases {
        let mut bench = Bench::new().with_child().capturing();
        let operation = bench
            .begin("scroll", json!({"x": 20, "y": 30, "direction": "down", "pages": 1}))
            .unwrap();
        change(&bench.fake, true);
        let primitive = bench.inspect(&operation).unwrap();
        bench.fake.app(move |fake, call| {
            if call.message.id == 0x20a {
                change(fake, false);
            }
            Some(0)
        });
        let reply = bench.execute(&operation, &primitive).unwrap();
        assert_eq!(reply["impact"]["desktopChanges"][name], "yes", "{name}");
        assert_eq!(reply["impact"]["desktopChanges"]["globalInput"], "no");
    }
}

#[test]
fn an_accepted_message_starts_the_pause_after_our_own_input() {
    let mut bench = Bench::new().with_child().capturing();
    let request = bench.clock.request(ms(5000)).0;
    assert!(!bench.last_input.settle(&request).unwrap());
    bench.click("left", 1).unwrap();
    assert!(bench.last_input.settle(&request).unwrap());
}
