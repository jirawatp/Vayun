// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// tests/native/windows/IntentTests.cs, tests/native/windows/WindowKeyboardTests.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Whole operations on a desktop made of values. Nothing is really sent.
use super::{
    fake::{self, Fake},
    send::Event,
    system::{Answer, Queue},
    *,
};
use crate::desktop_driver::{
    capture::registry::Geometry,
    directory::{
        self,
        binding::Binding,
        system::{fake::Fake as Directory, Hwnd},
    },
    request::{fake::Manual, Cancel},
    screen::{fake::Fake as Screen, Layout, Rect},
    serve::Runtime,
    session::Session,
    wire::{Code, Dispatch, Method},
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

const WINDOW: Hwnd = Hwnd(40);
/// Fills the window below its caption.
const CHILD: Hwnd = Hwnd(41);
/// Another program, in front of the window's right edge.
const OTHER: Hwnd = Hwnd(50);
const PID: u32 = 4;

const fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
    Rect {
        left,
        top,
        right,
        bottom,
    }
}

/// On the screen. A picture of it has the same size.
const PLACE: Rect = rect(100, 100, 900, 700);

/// What other programs and the person can change at any time.
#[derive(Clone)]
struct World {
    input: Fake,
    directory: Directory,
    screen: Screen,
}

struct Desk {
    cx: Context,
    world: World,
    clock: Manual,
    binding: Binding,
}

/// Each call as one text: `@x,y` moves, `L+` presses, `w360` turns the wheel.
fn brief(canvas: Rect, events: &[Event]) -> String {
    let sign = |down: bool| if down { '+' } else { '-' };
    let [width, height] = canvas.size().unwrap().map(i64::from);
    let one = |event: &Event| match *event {
        Event::Move([x, y]) => {
            let x = i64::from(canvas.left) + i64::from(x) * width / 65536;
            let y = i64::from(canvas.top) + i64::from(y) * height / 65536;
            format!("@{x},{y}")
        }
        Event::Button { right, down } => format!("{}{}", if right { 'R' } else { 'L' }, sign(down)),
        Event::Wheel { sideways, delta } => format!("{}{delta}", if sideways { 'h' } else { 'w' }),
        Event::Key { code, down } => format!("k{code}{}", sign(down)),
        Event::Unit { unit, down } => format!("u{unit:x}{}", sign(down)),
    };
    events.iter().map(one).collect::<Vec<_>>().join(" ")
}

impl Desk {
    fn new() -> Self {
        let directory = Directory::new();
        directory.process(PID, "notes");
        directory.window(WINDOW.0, PID, "Draft");
        directory.process(5, "other");
        directory.window(OTHER.0, 5, "Other");
        let clock = Manual::new();
        let input = Fake::new(clock.clone());
        let window = |root, pid, rect| fake::Window {
            root,
            pid,
            shown: true,
            enabled: true,
            rect,
            protected: false,
            password: false,
            dpi: 96,
        };
        {
            let mut state = input.state();
            state.foreground = Some(WINDOW);
            state.queue = Some(Queue {
                focus: Some(CHILD),
                capture: None,
            });
            let inner = rect(100, 140, 900, 700);
            state.windows.insert(WINDOW, window(WINDOW, PID, PLACE));
            state.windows.insert(CHILD, window(WINDOW, PID, inner));
            state.windows.insert(OTHER, window(OTHER, 5, rect(850, 0, 1920, 1080)));
            state.hits = vec![(rect(850, 0, 1920, 1080), OTHER), (inner, CHILD), (PLACE, WINDOW)];
        }
        let screen = Screen::new();
        let windows = directory::Windows::new("s".into(), Arc::new(directory.clone()), directory.registry.clone());
        let mut cx = Context::new(windows, Rc::new(screen.clone()));
        cx.input = State::new(Rc::new(input.clone()));
        let request = clock.request(ms(1000)).0;
        let row = cx.windows.catalogue("notes", &request).unwrap()["windows"][0]["window"].clone();
        let name = |key: &str| row[key].as_str().unwrap().to_owned();
        let mut binding = Binding {
            session: "s".into(),
            instance: name("instance"),
            root: name("window"),
            surface: name("surface"),
            capture: None,
        };
        let geometry = Geometry::new([100, 100], [800, 600], 1280).unwrap();
        let layout = cx.desktop.layout().unwrap();
        let picture = cx.captures.add(&binding, geometry, layout, PLACE, 96, None).unwrap();
        binding.capture = Some(picture);
        Self {
            cx,
            world: World {
                input,
                directory,
                screen,
            },
            clock,
            binding,
        }
    }

    fn state(&self) -> std::cell::RefMut<'_, fake::State> {
        self.world.input.state()
    }

    /// At 200, 200 on the picture: 300, 300 on the screen, in the child.
    fn click(&self, button: &str, count: u64) -> Value {
        self.click_at(button, count, 200, 200)
    }

    fn click_at(&self, button: &str, count: u64, x: u32, y: u32) -> Value {
        json!({"button": button, "count": count,
            "windowPoint": {"target": self.binding.value(), "point": {"x": x, "y": y}}})
    }

    fn begin(&mut self, kind: &str, parameters: &Value) -> Result<Box<dyn WriteOperation>> {
        let request = self.clock.request(ms(6000)).0;
        begin(&mut self.cx, kind, parameters.as_object().unwrap(), &request)
    }

    fn execute(&mut self, operation: &mut dyn WriteOperation) -> Result<Receipt> {
        let request = self.clock.request(ms(2500)).0;
        operation.execute(&mut self.cx, &request)
    }

    fn run(&mut self, kind: &str, parameters: &Value) -> Result<Receipt> {
        let mut operation = self.begin(kind, parameters)?;
        self.execute(&mut *operation)
    }

    /// `run` with a stop this long after `execute` begins.
    fn stopped(&mut self, kind: &str, parameters: &Value, after: Duration) -> Result<Receipt> {
        let mut operation = self.begin(kind, parameters)?;
        let (request, cancel) = self.clock.request(ms(2500));
        self.clock.cancel_after(after, &cancel);
        operation.execute(&mut self.cx, &request)
    }

    fn sent(&self) -> Vec<String> {
        let state = self.state();
        state.sent.iter().map(|events| brief(state.canvas, events)).collect()
    }

    /// Something changes right after our call with this number.
    fn after(&self, call: usize, change: impl Fn(&World) + 'static) {
        let world = self.world.clone();
        self.state().after_send = Some(Box::new(move |n| {
            if n == call {
                change(&world);
            }
        }));
    }
}

#[track_caller]
fn confirmed(receipt: Result<Receipt>) {
    let receipt = receipt.unwrap();
    assert_eq!((receipt.dispatch, receipt.clean), (Dispatch::Dispatched, true));
    assert_eq!(receipt.error, None);
}

#[track_caller]
fn stopped(receipt: Result<Receipt>, dispatch: Dispatch, code: Code) {
    let receipt = receipt.unwrap();
    assert_eq!((receipt.dispatch, receipt.clean), (dispatch, true));
    assert_eq!(receipt.error.map(|failure| failure.code), Some(code));
}

#[track_caller]
fn refused(receipt: Result<Receipt>, code: Code) {
    assert_eq!(receipt.err().map(|failure| failure.code), Some(code));
}

fn scroll(direction: &str, pages: f64) -> Value {
    json!({"x": 300, "y": 300, "direction": direction, "pages": pages})
}

fn drag() -> Value {
    json!({"fromX": 300, "fromY": 300, "toX": 540, "toY": 420})
}

fn insert(text: &str) -> Value {
    json!({"text": text})
}

fn key(key: &str) -> Value {
    json!({"key": key})
}

// ---- click ----

#[test]
fn a_click_is_one_batch_and_a_double_click_two() {
    let mut desk = Desk::new();
    confirmed(desk.run("click", &desk.click("left", 1)));
    assert_eq!(desk.sent(), ["@300,300 L+ L-"]);
    let mut desk = Desk::new();
    confirmed(desk.run("click", &desk.click("right", 1)));
    assert_eq!(desk.sent(), ["@300,300 R+ R-"]);
    let mut desk = Desk::new();
    confirmed(desk.run("click", &desk.click("left", 2)));
    assert_eq!(desk.sent(), ["@300,300 L+ L-"; 2]);
    assert_eq!(desk.clock.waits(), [ms(60)]);
    assert!(desk.cx.last_input.settle(&desk.clock.request(ms(900)).0).unwrap());
}

/// The window as the frame of a store app, whose program owns `CHILD`.
fn store_app() -> Desk {
    let mut desk = Desk::new();
    desk.world.directory.process(6, "CalculatorApp");
    desk.world.directory.inside(CHILD.0, WINDOW.0, 6);
    desk.world.directory.desk().apps.insert(WINDOW, CHILD);
    edit(&desk.world, CHILD, |window| window.pid = 6);
    let window = desk.cx.windows.resolve(&desk.binding).unwrap();
    let inner = desk.cx.windows.whole(window).unwrap().inner();
    let old = desk.cx.captures.find(&desk.binding).unwrap();
    let (geometry, layout) = (old.geometry, old.layout.clone());
    let picture = desk.cx.captures.add(&desk.binding, geometry, layout, PLACE, 96, inner);
    desk.binding.capture = Some(picture.unwrap());
    desk
}

#[test]
fn a_store_app_gets_every_input_through_its_frame() {
    let mut desk = store_app();
    confirmed(desk.run("click", &desk.click("left", 1)));
    for (kind, parameters) in [
        ("scroll", scroll("down", 1.0)),
        ("drag", drag()),
        ("insert", insert("a")),
        ("key", key("Return")),
    ] {
        confirmed(store_app().run(kind, &parameters));
    }
    // The title of the frame belongs to the frame's own program.
    let mut desk = store_app();
    confirmed(desk.run("click", &desk.click_at("left", 1, 200, 10)));
    // Any other window with two programs stays refused, and so does an app
    // that is not the one in the picture.
    let changes: &[Change] = &[
        ("no store app", |w| w.directory.desk().apps.clear(), Code::StaleTarget),
        (
            "a third program",
            |w| edit(w, CHILD, |w| w.pid = 5),
            Code::InputUnavailable,
        ),
        ("the app ended", |w| w.directory.destroy(CHILD), Code::StaleTarget),
        (
            "higher rights",
            |w| w.input.state().elevated.push(6),
            Code::InputUnavailable,
        ),
    ];
    for (what, change, code) in changes {
        let mut desk = store_app();
        let click = desk.click("left", 1);
        let mut operation = desk.begin("click", &click).ok().unwrap();
        change(&desk.world);
        refused(desk.execute(&mut *operation), *code);
        assert!(desk.sent().is_empty(), "{what} between");
        let mut desk = store_app();
        change(&desk.world);
        let click = desk.click("left", 1);
        refused(desk.run("click", &click), *code);
        assert!(desk.sent().is_empty(), "{what} before");
    }
}

/// IntentTests.cs: a click that Windows accepts in part.
#[test]
fn a_partly_accepted_click_releases_its_button_once() {
    for (button, accepted, dispatch, code, release) in [
        ("left", 0, Dispatch::NotDispatched, Code::InputUnavailable, None),
        ("left", 1, Dispatch::Partial, Code::ExecutionUnknown, None),
        ("left", 2, Dispatch::Partial, Code::ExecutionUnknown, Some("L-")),
        ("right", 2, Dispatch::Partial, Code::ExecutionUnknown, Some("R-")),
        ("left", 99, Dispatch::Unknown, Code::ExecutionUnknown, Some("L-")),
    ] {
        let mut desk = Desk::new();
        desk.state().accept.push_back(accepted);
        let count = if button == "left" { 2 } else { 1 };
        stopped(desk.run("click", &desk.click(button, count)), dispatch, code);
        assert_eq!(
            desk.sent()[1..],
            release.into_iter().collect::<Vec<_>>(),
            "{button} {accepted}"
        );
        assert_eq!(desk.cx.input.pressed.is_some(), accepted >= 2);
    }
}

type Change = (&'static str, fn(&World), Code);

/// Everything that can be wrong with the place of a pointer input.
const NOT_THERE: &[Change] = &[
    ("no scale", |w| edit(w, WINDOW, |w| w.dpi = 0), Code::InputUnavailable),
    ("shift", |w| w.input.state().held.push(16), Code::InputUnavailable),
    ("right win", |w| w.input.state().held.push(92), Code::InputUnavailable),
    ("left button", |w| w.input.state().held.push(1), Code::InputUnavailable),
    ("fifth button", |w| w.input.state().held.push(6), Code::InputUnavailable),
    (
        "asleep",
        |w| w.screen.0.borrow_mut().asleep = true,
        Code::InputUnavailable,
    ),
    (
        "locked",
        |w| w.screen.0.borrow_mut().interactive = false,
        Code::DesktopUnavailable,
    ),
    (
        "other window",
        |w| w.input.state().foreground = Some(OTHER),
        Code::InputUnavailable,
    ),
    (
        "no window",
        |w| w.input.state().foreground = None,
        Code::InputUnavailable,
    ),
    (
        "hidden",
        |w| edit(w, WINDOW, |w| w.shown = false),
        Code::InputUnavailable,
    ),
    (
        "blocked root",
        |w| edit(w, WINDOW, |w| w.enabled = false),
        Code::InputUnavailable,
    ),
    (
        "blocked child",
        |w| edit(w, CHILD, |w| w.enabled = false),
        Code::InputUnavailable,
    ),
    (
        "protected",
        |w| edit(w, WINDOW, |w| w.protected = true),
        Code::InputUnavailable,
    ),
    (
        "elevated",
        |w| w.input.state().elevated.push(PID),
        Code::InputUnavailable,
    ),
    (
        "foreign child",
        |w| edit(w, CHILD, |w| w.pid = 5),
        Code::InputUnavailable,
    ),
    (
        "covered",
        |w| w.input.state().hits.insert(0, (PLACE, OTHER)),
        Code::InputUnavailable,
    ),
    (
        "nothing there",
        |w| w.input.state().hits.clear(),
        Code::InputUnavailable,
    ),
    ("captured", |w| capture(w, Some(OTHER)), Code::InputUnavailable),
    ("no queue", |w| w.input.state().queue = None, Code::InputUnavailable),
    (
        "confined",
        |w| w.input.state().clip = Some(rect(0, 0, 300, 1080)),
        Code::InputUnavailable,
    ),
    ("no clip", |w| w.input.state().clip = None, Code::InputUnavailable),
];

/// These show only against an earlier state.
const CHANGED: &[Change] = &[
    (
        "moved",
        |w| edit(w, WINDOW, |w| w.rect.left += 1),
        Code::InputUnavailable,
    ),
    (
        "resized",
        |w| edit(w, WINDOW, |w| w.rect.bottom -= 1),
        Code::InputUnavailable,
    ),
    ("displays", |w| displays(w, 1920, 1200), Code::InputUnavailable),
    // Its frame can stay the same while everything in it moves.
    ("scale", |w| edit(w, WINDOW, |w| w.dpi = 144), Code::InputUnavailable),
    ("ended", |w| w.directory.destroy(WINDOW), Code::StaleTarget),
    (
        "observer",
        |w| w.directory.registry.set_active(false),
        Code::ObservationIncomplete,
    ),
];

fn edit(world: &World, window: Hwnd, change: fn(&mut fake::Window)) {
    change(world.input.state().windows.get_mut(&window).unwrap());
}

fn capture(world: &World, window: Option<Hwnd>) {
    world.input.state().queue.as_mut().unwrap().capture = window;
}

fn focus(world: &World, window: Option<Hwnd>) {
    world.input.state().queue.as_mut().unwrap().focus = window;
}

fn displays(world: &World, width: i32, height: i32) {
    let area = rect(0, 0, width, height);
    world.screen.0.borrow_mut().layout = Layout::new(area, vec![(r"\\.\DISPLAY1".into(), area)]).ok();
}

#[test]
fn a_changed_or_blocked_place_gets_no_pointer_input() {
    type Parameters = fn(&Desk) -> Value;
    let kinds: [(&str, Parameters); 3] = [
        ("click", |desk| desk.click("left", 2)),
        ("scroll", |_| scroll("down", 2.0)),
        ("drag", |_| drag()),
    ];
    for (kind, parameters) in kinds {
        for (what, change, code) in NOT_THERE {
            let mut desk = Desk::new();
            change(&desk.world);
            let result = desk.begin(kind, &parameters(&desk));
            assert_eq!(result.err().map(|f| f.code), Some(*code), "{kind}, {what} before");
            assert!(desk.sent().is_empty());
        }
        for (what, change, code) in NOT_THERE.iter().chain(CHANGED) {
            let mut desk = Desk::new();
            let mut operation = desk.begin(kind, &parameters(&desk)).ok().unwrap();
            change(&desk.world);
            let result = desk.execute(&mut *operation);
            assert_eq!(result.err().map(|f| f.code), Some(*code), "{kind}, {what} between");
            assert!(desk.sent().is_empty());
            assert!(operation.finish(&mut desk.cx), "a refusal leaves nothing behind");
        }
    }
    // A click also compares with the picture, which is older than `begin`.
    for (what, change, code) in CHANGED {
        let mut desk = Desk::new();
        change(&desk.world);
        let result = desk.begin("click", &desk.click("left", 1));
        assert_eq!(result.err().map(|f| f.code), Some(*code), "{what}");
    }
}

#[test]
fn a_point_in_a_gap_between_displays_is_refused() {
    let mut desk = Desk::new();
    let small = rect(0, 0, 1000, 400);
    let large = rect(1000, 0, 1920, 1080);
    let two = vec![("A".into(), small), ("B".into(), large)];
    desk.world.screen.0.borrow_mut().layout = Layout::new(rect(0, 0, 1920, 1080), two).ok();
    let mut parameters = scroll("down", 1.0);
    parameters["y"] = json!(450);
    assert!(desk.begin("scroll", &parameters).is_err());
    parameters["y"] = json!(399);
    assert!(desk.begin("scroll", &parameters).is_ok());
    // Both ends are on a display, the way between them is not.
    desk.state().hits = vec![(rect(0, 0, 1920, 1080), CHILD)];
    let mut parameters = json!({"fromX": 900, "fromY": 390, "toX": 1100, "toY": 450});
    assert!(desk.begin("drag", &parameters).is_err());
    parameters["toY"] = json!(395);
    assert!(desk.begin("drag", &parameters).is_ok());
}

#[test]
fn the_windows_own_capture_gets_the_click() {
    let mut desk = Desk::new();
    capture(&desk.world, Some(CHILD));
    confirmed(desk.run("click", &desk.click_at("left", 1, 200, 10)));
    assert_eq!(desk.sent(), ["@300,110 L+ L-"]);
}

#[test]
fn a_click_needs_a_known_picture_of_its_window() {
    let mut desk = Desk::new();
    let mut parameters = desk.click("left", 1);
    parameters["windowPoint"]["target"]["capture"] = json!("capture:0");
    refused(desk.run("click", &parameters), Code::SnapshotExpired);
    let mut parameters = desk.click("left", 1);
    parameters["windowPoint"]["target"]["instance"] = json!("instance:0");
    refused(desk.run("click", &parameters), Code::StaleTarget);
    refused(
        desk.run("click", &desk.click_at("left", 1, 800, 0)),
        Code::InvalidRequest,
    );
    refused(
        desk.run("click", &desk.click_at("left", 1, 0, 600)),
        Code::InvalidRequest,
    );
    assert!(desk.sent().is_empty());
}

#[test]
fn two_clicks_never_become_a_double_click() {
    for (button, x, waits) in [
        ("left", 200, true),
        // Half of 4 pixels is still near.
        ("left", 202, true),
        ("left", 203, false),
        ("right", 200, false),
    ] {
        let mut desk = Desk::new();
        confirmed(desk.run("click", &desk.click("left", 1)));
        desk.clock.advance(ms(100));
        confirmed(desk.run("click", &desk.click_at(button, 1, x, 200)));
        let expected: &[_] = if waits { &[ms(402)] } else { &[] };
        assert_eq!(desk.clock.waits(), expected, "{button} {x}");
        assert_eq!(desk.sent().len(), 2);
    }
    // Another recipient at the same place, and one that comes late enough.
    let mut desk = Desk::new();
    confirmed(desk.run("click", &desk.click("left", 1)));
    desk.state().hits.remove(1);
    confirmed(desk.run("click", &desk.click("left", 1)));
    desk.clock.advance(ms(502));
    confirmed(desk.run("click", &desk.click("left", 1)));
    assert!(desk.clock.waits().is_empty());
    // A drag that starts there would select words instead of characters.
    confirmed(desk.run("drag", &drag()));
    assert_eq!(desk.clock.waits()[0], ms(502));
}

#[test]
fn a_click_that_cannot_be_kept_apart_is_refused() {
    let mut desk = Desk::new();
    confirmed(desk.run("click", &desk.click("left", 1)));
    for (time, size) in [(0, [4, 4]), (5001, [4, 4]), (500, [0, 4]), (500, [4, -1])] {
        desk.state().double_click = super::system::DoubleClick { time, size };
        let result = desk.begin("click", &desk.click("left", 1));
        assert_eq!(result.err().unwrap().code, Code::InputUnavailable, "{time} {size:?}");
    }
    desk.state().double_click.time = 4000;
    desk.state().double_click.size = [4, 4];
    let request = desk.clock.request(ms(3000)).0;
    let parameters = desk.click("left", 1);
    let result = begin(&mut desk.cx, "click", parameters.as_object().unwrap(), &request);
    assert_eq!(
        result.err().unwrap().detail,
        "the last click is too recent; both would count as a double click"
    );
    // Longer than `begin` thought: nothing waits once the app has let go.
    let mut operation = desk.begin("click", &desk.click("left", 1)).ok().unwrap();
    desk.state().double_click.time = 5000;
    refused(desk.execute(&mut *operation), Code::InputUnavailable);
    assert_eq!(desk.sent().len(), 1);
}

#[test]
fn the_second_click_needs_everything_the_first_one_needed() {
    for (what, change, code) in NOT_THERE.iter().chain(CHANGED) {
        let mut desk = Desk::new();
        desk.after(1, *change);
        let receipt = desk.run("click", &desk.click("left", 2));
        assert_eq!(receipt.as_ref().unwrap().error.unwrap().code, *code, "{what}");
        stopped(receipt, Dispatch::Partial, *code);
        assert_eq!(desk.sent(), ["@300,300 L+ L-"], "{what}");
    }
    // The same window, but another child came to the point.
    let mut desk = Desk::new();
    desk.after(1, |world| {
        world.input.state().hits.remove(1);
    });
    let receipt = desk.run("click", &desk.click("left", 2));
    stopped(receipt, Dispatch::Partial, Code::InputUnavailable);
    // Too late to be joined with the first.
    let mut desk = Desk::new();
    let clock = desk.clock.clone();
    desk.after(1, move |_| clock.advance(ms(440)));
    let receipt = desk.run("click", &desk.click("left", 2));
    stopped(receipt, Dispatch::Partial, Code::InputUnavailable);
    assert_eq!(desk.sent().len(), 1);
}

// ---- click on a picture of the whole screen ----

/// `OTHER` is beside the window in front and is not brought there. Its
/// program is the one the person was told about.
fn on_screen(desk: &mut Desk) -> Value {
    let layout = desk.cx.desktop.layout().unwrap();
    let area = rect(0, 0, 1920, 1080);
    let id = desk.cx.screens.add(area, layout).unwrap();
    json!({"button": "left", "count": 1,
        "screenPoint": {"capture": id, "x": 1000, "y": 20, "window": OTHER.0, "process": 5}})
}

#[test]
fn a_click_on_the_whole_screen_goes_to_the_named_window_alone() {
    let mut desk = Desk::new();
    let click = on_screen(&mut desk);
    confirmed(desk.run("click", &click));
    assert_eq!(desk.sent(), ["@1000,20 L+ L-"]);
    let parts: [(&str, &str, Value, Code); 8] = [
        ("another window", "window", json!(WINDOW.0), Code::StaleTarget),
        ("another program", "process", json!(PID), Code::StaleTarget),
        ("another place", "x", json!(300), Code::InputUnavailable),
        ("off the picture", "x", json!(1920), Code::InvalidRequest),
        ("no such picture", "capture", json!("display:0"), Code::SnapshotExpired),
        (
            "a window's picture",
            "capture",
            json!(desk.binding.capture),
            Code::SnapshotExpired,
        ),
        ("no window", "window", json!(0), Code::InvalidRequest),
        ("no process", "process", Value::Null, Code::InvalidRequest),
    ];
    for (what, key, value, code) in parts {
        let mut desk = Desk::new();
        let mut click = on_screen(&mut desk);
        click["screenPoint"][key] = value;
        assert_eq!(desk.run("click", &click).err().map(|f| f.code), Some(code), "{what}");
        assert!(desk.sent().is_empty(), "{what}");
    }
    let mut both = on_screen(&mut desk);
    both["windowPoint"] = desk.click("left", 1)["windowPoint"].clone();
    refused(desk.run("click", &both), Code::InvalidRequest);
}

#[test]
fn whatever_changes_on_the_screen_stops_the_click() {
    let changes: &[Change] = &[
        (
            "covered",
            |w| {
                let over = (rect(990, 0, 1010, 40), WINDOW);
                w.input.state().hits.insert(0, over);
            },
            Code::InputUnavailable,
        ),
        (
            "hidden",
            |w| edit(w, OTHER, |w| w.shown = false),
            Code::InputUnavailable,
        ),
        (
            "blocked",
            |w| edit(w, OTHER, |w| w.enabled = false),
            Code::InputUnavailable,
        ),
        (
            "protected",
            |w| edit(w, OTHER, |w| w.protected = true),
            Code::InputUnavailable,
        ),
        (
            "higher rights",
            |w| w.input.state().elevated.push(5),
            Code::InputUnavailable,
        ),
        (
            "higher rights in front",
            |w| w.input.state().elevated.push(PID),
            Code::InputUnavailable,
        ),
        (
            "a menu of another program",
            |w| capture(w, Some(CHILD)),
            Code::InputUnavailable,
        ),
        ("a held key", |w| w.input.state().held.push(17), Code::InputUnavailable),
        ("displays", |w| displays(w, 1920, 1200), Code::InputUnavailable),
        ("ended", |w| w.directory.destroy(OTHER), Code::StaleTarget),
        (
            "locked",
            |w| w.screen.0.borrow_mut().interactive = false,
            Code::DesktopUnavailable,
        ),
    ];
    for (what, change, code) in changes {
        let mut desk = Desk::new();
        let click = on_screen(&mut desk);
        let mut operation = desk.begin("click", &click).ok().unwrap();
        change(&desk.world);
        assert_eq!(
            desk.execute(&mut *operation).err().map(|f| f.code),
            Some(*code),
            "{what} between"
        );
        assert!(desk.sent().is_empty(), "{what} between");
        let mut desk = Desk::new();
        let click = on_screen(&mut desk);
        change(&desk.world);
        assert!(
            desk.run("click", &click).is_err() && desk.sent().is_empty(),
            "{what} before"
        );
    }
    // Its own open menu may hold the mouse, and another window may be in front.
    let mut desk = Desk::new();
    let click = on_screen(&mut desk);
    capture(&desk.world, Some(OTHER));
    desk.state().foreground = Some(CHILD);
    confirmed(desk.run("click", &click));
}

#[test]
fn a_stop_during_a_click() {
    for time in [1, 59] {
        let mut desk = Desk::new();
        let receipt = desk.stopped("click", &desk.click("left", 2), ms(time));
        stopped(receipt, Dispatch::Partial, Code::Cancelled);
        assert_eq!(desk.sent(), ["@300,300 L+ L-"]);
    }
    // After the last event it changes nothing, but the app must hear of it.
    let mut desk = Desk::new();
    let mut operation = desk.begin("click", &desk.click("left", 1)).ok().unwrap();
    let (request, cancel) = desk.clock.request(ms(2500));
    desk.after(1, move |_| cancel.set());
    let receipt = operation.execute(&mut desk.cx, &request);
    stopped(receipt, Dispatch::Dispatched, Code::Cancelled);
    // Before the first event it is a refusal.
    let mut operation = desk.begin("click", &desk.click("right", 1)).ok().unwrap();
    refused(operation.execute(&mut desk.cx, &request), Code::Cancelled);
    assert_eq!(desk.sent().len(), 1);
    assert_eq!(
        operation.execute(&mut desk.cx, &request).err().unwrap().code,
        Code::InvalidRequest
    );
}

#[test]
fn swapped_buttons_are_translated_and_released_alike() {
    let mut desk = Desk::new();
    desk.state().swapped = true;
    confirmed(desk.run("click", &desk.click("left", 1)));
    confirmed(desk.run("click", &desk.click("right", 1)));
    assert_eq!(desk.sent(), ["@300,300 R+ R-", "@300,300 L+ L-"]);
    // The person changes the setting while our button is down.
    let mut desk = Desk::new();
    desk.state().swapped = true;
    desk.after(3, |world| world.input.state().swapped = false);
    confirmed(desk.run("drag", &drag()));
    let sent = desk.sent();
    assert_eq!((&*sent[0], &**sent.last().unwrap()), ("@300,300 R+", "R-"));
}

// ---- drag ----

#[test]
fn a_drag_follows_25_points_and_ends_at_the_last() {
    let mut desk = Desk::new();
    confirmed(desk.run("drag", &drag()));
    let sent = desk.sent();
    assert_eq!(sent.len(), 26);
    assert_eq!(sent[..3], ["@300,300 L+", "@310,305", "@320,310"]);
    assert_eq!(sent[23..], ["@530,415", "@540,420", "L-"]);
    assert_eq!(desk.clock.waits(), [ms(15); 24]);
}

/// IntentTests.cs: the drag of the original's test, left of the main display.
#[test]
fn a_drag_works_at_negative_coordinates() {
    let mut desk = Desk::new();
    let canvas = rect(-1000, 0, 1920, 1080);
    let (left, right) = (rect(-1000, 0, 0, 1080), rect(0, 0, 1920, 1080));
    desk.world.screen.0.borrow_mut().layout = Layout::new(canvas, vec![("A".into(), left), ("B".into(), right)]).ok();
    desk.state().canvas = canvas;
    desk.state().clip = Some(canvas);
    desk.state().hits = vec![(canvas, CHILD)];
    let parameters = json!({"fromX": -10, "fromY": 20, "toX": 70, "toY": 60});
    confirmed(desk.run("drag", &parameters));
    let sent = desk.sent();
    // -10 + 80 * 3 / 24, and halves go to the even number: 80 / 24 is 3.3.
    assert_eq!(sent[..4], ["@-10,20 L+", "@-7,22", "@-3,23", "@0,25"]);
    assert_eq!(sent[24..], ["@70,60", "L-"]);
}

#[test]
fn a_stop_at_any_point_of_a_drag_releases_once() {
    for step in 0..24 {
        let mut desk = Desk::new();
        let receipt = desk.stopped("drag", &drag(), ms(15 * step + 7));
        stopped(receipt, Dispatch::Partial, Code::Cancelled);
        let sent = desk.sent();
        assert_eq!(sent.len() as u64, step + 2);
        assert_eq!(sent.iter().filter(|call| *call == "L-").count(), 1);
        assert_eq!(sent.last().unwrap(), "L-");
    }
    let mut desk = Desk::new();
    let mut operation = desk.begin("drag", &drag()).ok().unwrap();
    let request = desk.clock.request(ms(100)).0;
    stopped(
        operation.execute(&mut desk.cx, &request),
        Dispatch::Partial,
        Code::DeadlineExceeded,
    );
    assert_eq!(desk.sent().last().unwrap(), "L-");
}

#[test]
fn a_drag_stops_when_anything_changes() {
    let elsewhere = [
        "blocked child",
        "foreign child",
        "covered",
        "nothing there",
        "captured",
        "no queue",
    ];
    let confined = ["confined", "no clip"];
    for (what, change, code) in NOT_THERE.iter().chain(CHANGED) {
        // Our own button, and what lies under the cursor: an app may show
        // other windows there while it drags.
        if *what == "left button" || elsewhere.contains(what) || confined.contains(what) {
            continue;
        }
        let mut desk = Desk::new();
        desk.after(5, *change);
        stopped(desk.run("drag", &drag()), Dispatch::Partial, *code);
        let sent = desk.sent();
        assert_eq!((sent.len(), &**sent.last().unwrap()), (6, "L-"), "{what}");
    }
    let mut desk = Desk::new();
    desk.after(5, |world| world.input.state().held.push(2));
    stopped(desk.run("drag", &drag()), Dispatch::Partial, Code::InputUnavailable);
}

#[test]
fn a_partly_accepted_drag_releases() {
    for (accept, calls, dispatch, code) in [
        (&[0][..], 1, Dispatch::NotDispatched, Code::InputUnavailable),
        (&[1], 1, Dispatch::Partial, Code::ExecutionUnknown),
        (&[2, 0], 3, Dispatch::Partial, Code::ExecutionUnknown),
        (&[2, 9], 3, Dispatch::Unknown, Code::ExecutionUnknown),
        (&[9], 2, Dispatch::Unknown, Code::ExecutionUnknown),
    ] {
        let mut desk = Desk::new();
        desk.state().accept = accept.iter().copied().collect();
        stopped(desk.run("drag", &drag()), dispatch, code);
        assert_eq!(desk.sent().len(), calls, "{accept:?}");
    }
    // The last release is refused, so it is sent once more.
    let mut desk = Desk::new();
    desk.state().accept = [vec![2], vec![1; 24], vec![0]].concat().into();
    stopped(desk.run("drag", &drag()), Dispatch::Partial, Code::ExecutionUnknown);
    assert_eq!(desk.sent()[25..], ["L-", "L-"]);
}

#[test]
fn a_button_that_stays_down_retires_the_driver() {
    let mut desk = Desk::new();
    desk.state().accept = [vec![2], vec![1; 24], vec![0; 9]].concat().into();
    let mut operation = desk.begin("drag", &drag()).ok().unwrap();
    let receipt = desk.execute(&mut *operation).unwrap();
    assert!(!receipt.clean && receipt.error.is_some());
    assert!(!operation.finish(&mut desk.cx));
}

#[test]
fn a_panic_releases_what_is_down() {
    for (kind, parameters, call, release) in [
        ("drag", drag(), 1, "L-"),
        ("drag", drag(), 7, "L-"),
        ("drag", drag(), 26, "L-"),
        ("key", key("ctrl+shift+a"), 1, "k65- k16- k17-"),
        ("insert", insert("ab"), 2, "u62-"),
    ] {
        let mut desk = Desk::new();
        desk.state().panics = Some(call);
        let mut operation = desk.begin(kind, &parameters).ok().unwrap();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = desk.execute(&mut *operation);
        }));
        assert!(caught.is_err());
        let sent = desk.sent();
        assert_eq!(
            (sent.len(), &**sent.last().unwrap()),
            (call + 1, release),
            "{kind} {call}"
        );
        assert!(!operation.finish(&mut desk.cx), "nobody knows how far it came");
    }
}

// ---- wheel ----

/// IntentTests.cs: directions and amounts.
#[test]
fn a_scroll_sends_a_page_as_three_notches() {
    for (direction, pages, expected) in [
        ("right", 0.125, vec!["h45"]),
        ("left", 1e-6, vec!["h-1"]),
        ("up", 1.0, vec!["w360"]),
        ("down", 2.5, vec!["w-360", "w-360", "w-180"]),
        ("down", 10.0, vec!["w-360"; 10]),
    ] {
        let mut desk = Desk::new();
        confirmed(desk.run("scroll", &scroll(direction, pages)));
        assert_eq!(desk.sent()[0], "@300,300");
        assert_eq!(desk.sent()[1..], expected);
        assert!(desk.clock.waits().is_empty());
    }
    let mut desk = Desk::new();
    desk.state().cursor = Some([300, 300]);
    desk.state().wheel_follows_cursor = true;
    confirmed(desk.run("scroll", &scroll("up", 1.0)));
    assert_eq!(desk.sent(), ["w360"], "the cursor was there already");
    assert!(desk.state().asked.is_empty());
}

#[test]
fn the_wheel_waits_for_the_cursor() {
    let mut desk = Desk::new();
    desk.state().lag = 3;
    confirmed(desk.run("scroll", &scroll("right", 1.0)));
    assert_eq!(desk.sent(), ["@300,300", "h360"]);
    assert_eq!(desk.clock.waits(), [ms(5); 2]);
    // It never arrives.
    let mut desk = Desk::new();
    desk.state().lag = 1000;
    stopped(
        desk.run("scroll", &scroll("right", 1.0)),
        Dispatch::NotDispatched,
        Code::InputUnavailable,
    );
    assert_eq!(desk.sent(), ["@300,300"]);
    assert_eq!(desk.clock.waits().len(), 50);
    // The person takes it away between two wheel events.
    let mut desk = Desk::new();
    desk.after(2, |world| world.input.state().cursor = Some([299, 300]));
    stopped(
        desk.run("scroll", &scroll("up", 3.0)),
        Dispatch::Partial,
        Code::InputUnavailable,
    );
    assert_eq!(desk.sent(), ["@300,300", "w360"]);
}

/// The person's cursor is over another program, and the wheel follows it.
fn crossing() -> Desk {
    let desk = Desk::new();
    desk.state().cursor = Some([1000, 500]);
    desk.state().wheel_follows_cursor = true;
    desk
}

#[test]
fn the_wheel_waits_until_the_new_window_knows_the_cursor() {
    let mut desk = crossing();
    desk.state().answers = [(Answer::TimedOut, ms(60)), (Answer::Handled, ms(1))].into();
    confirmed(desk.run("scroll", &scroll("up", 1.0)));
    assert_eq!(desk.state().asked, [(CHILD, ms(60)); 2]);
    assert_eq!(desk.clock.waits(), [ms(16)]);
    // A window that ended cannot answer. The checks that follow decide.
    let mut desk = crossing();
    desk.state().answers = [(Answer::Failed, ms(0))].into();
    confirmed(desk.run("scroll", &scroll("up", 1.0)));
    assert!(desk.clock.waits().is_empty());
    // Nothing to wait for.
    let quiet: [fn(&mut fake::State); 3] = [
        |state| state.wheel_follows_cursor = false,
        |state| state.cursor = Some([301, 301]),
        |state| {
            state.hits.remove(0);
        },
    ];
    for change in quiet {
        let mut desk = crossing();
        change(&mut desk.state());
        confirmed(desk.run("scroll", &scroll("up", 1.0)));
        assert!(desk.state().asked.is_empty());
        assert_eq!(desk.sent(), ["@300,300", "w360"]);
    }
}

#[test]
fn a_stop_before_the_wheel_leaves_only_the_move() {
    let hung = || -> Desk {
        let desk = crossing();
        desk.state().answers = [(Answer::TimedOut, ms(60)); 60].into();
        desk
    };
    let mut desk = hung();
    let receipt = desk.stopped("scroll", &scroll("up", 1.0), ms(100));
    stopped(receipt, Dispatch::NotDispatched, Code::Cancelled);
    assert_eq!(desk.sent(), ["@300,300"]);
    let mut desk = hung();
    let receipt = desk.run("scroll", &scroll("up", 1.0));
    stopped(receipt, Dispatch::NotDispatched, Code::DeadlineExceeded);
    assert_eq!(desk.sent(), ["@300,300"]);
    assert_eq!(desk.state().asked.last().unwrap().1, ms(40), "never past the deadline");
}

#[test]
fn a_wheel_event_is_never_repeated() {
    for (accept, sent, dispatch, code) in [
        (&[0][..], 1, Dispatch::NotDispatched, Code::InputUnavailable),
        (&[9], 1, Dispatch::Unknown, Code::ExecutionUnknown),
        (&[1, 0], 2, Dispatch::NotDispatched, Code::InputUnavailable),
        (&[1, 9], 2, Dispatch::Unknown, Code::ExecutionUnknown),
        (&[1, 1, 0], 3, Dispatch::Partial, Code::ExecutionUnknown),
    ] {
        let mut desk = Desk::new();
        desk.state().accept = accept.iter().copied().collect();
        stopped(desk.run("scroll", &scroll("down", 3.0)), dispatch, code);
        assert_eq!(desk.sent().len(), sent, "{accept:?}");
    }
}

#[test]
fn a_stop_after_the_last_wheel_event_or_drag_changes_nothing() {
    for (kind, parameters, last) in [("scroll", scroll("up", 2.0), 3), ("drag", drag(), 26)] {
        let mut desk = Desk::new();
        let mut operation = desk.begin(kind, &parameters).ok().unwrap();
        let (request, cancel) = desk.clock.request(ms(2500));
        desk.after(last, move |_| cancel.set());
        confirmed(operation.execute(&mut desk.cx, &request));
        assert_eq!(desk.sent().len(), last);
    }
}

#[test]
fn a_change_around_the_wheel_stops_it() {
    // Our own move is already there, but nothing was scrolled yet.
    for (what, change, code) in NOT_THERE.iter().chain(CHANGED) {
        let mut desk = Desk::new();
        desk.after(1, *change);
        let receipt = desk.run("scroll", &scroll("up", 3.0));
        assert_eq!(receipt.as_ref().unwrap().error.map(|f| f.code), Some(*code), "{what}");
        stopped(receipt, Dispatch::NotDispatched, *code);
        assert_eq!(desk.sent(), ["@300,300"], "{what}");
    }
    let mut desk = Desk::new();
    desk.after(2, |world| world.input.state().held.push(17));
    stopped(
        desk.run("scroll", &scroll("up", 3.0)),
        Dispatch::Partial,
        Code::InputUnavailable,
    );
    assert_eq!(desk.sent().len(), 2, "with Ctrl the rest would zoom");
}

// ---- keys ----

/// WindowKeyboardTests.cs, except that a held modifier is never borrowed.
#[test]
fn a_chord_is_one_batch() {
    let mut desk = Desk::new();
    desk.state().held.push(1);
    confirmed(desk.run("key", &key("ctrl+v")));
    assert_eq!(desk.sent(), ["k17+ k86+ k86- k17-"]);
    assert_eq!(desk.state().held, [1]);
    for held in [16, 17, 18, 91, 92, 78] {
        let mut desk = Desk::new();
        desk.state().held.push(held);
        refused(desk.run("key", &key("ctrl+n")), Code::InputUnavailable);
        assert!(desk.sent().is_empty());
        assert_eq!(desk.state().held, [held], "what the person holds stays held");
    }
}

/// What can be wrong with the field that would get typed input.
const NO_READER: &[Change] = &[
    ("alt", |w| w.input.state().held.push(18), Code::InputUnavailable),
    (
        "asleep",
        |w| w.screen.0.borrow_mut().asleep = true,
        Code::InputUnavailable,
    ),
    (
        "locked",
        |w| w.screen.0.borrow_mut().interactive = false,
        Code::DesktopUnavailable,
    ),
    (
        "no window",
        |w| w.input.state().foreground = None,
        Code::InputUnavailable,
    ),
    (
        "blocked root",
        |w| edit(w, WINDOW, |w| w.enabled = false),
        Code::InputUnavailable,
    ),
    (
        "minimised",
        |w| edit(w, WINDOW, |w| w.shown = false),
        Code::InputUnavailable,
    ),
    (
        "elevated",
        |w| w.input.state().elevated.push(PID),
        Code::InputUnavailable,
    ),
    ("no queue", |w| w.input.state().queue = None, Code::InputUnavailable),
    (
        "blocked field",
        |w| edit(w, CHILD, |w| w.enabled = false),
        Code::InputUnavailable,
    ),
    (
        "foreign field",
        |w| edit(w, CHILD, |w| w.pid = 5),
        Code::InputUnavailable,
    ),
    (
        "field elsewhere",
        |w| edit(w, CHILD, |w| w.root = OTHER),
        Code::InputUnavailable,
    ),
    (
        "password",
        |w| edit(w, CHILD, |w| w.password = true),
        Code::InputUnavailable,
    ),
    (
        "observer",
        |w| w.directory.registry.set_active(false),
        Code::ObservationIncomplete,
    ),
];

/// These show only against an earlier state.
const NEW_READER: &[Change] = &[
    (
        "other window",
        |w| w.input.state().foreground = Some(OTHER),
        Code::InputUnavailable,
    ),
    ("other field", |w| focus(w, Some(WINDOW)), Code::InputUnavailable),
    ("ended window", |w| w.directory.destroy(WINDOW), Code::StaleTarget),
    (
        "ended field",
        |w| w.directory.registry.destroyed(CHILD),
        Code::InputUnavailable,
    ),
];

#[test]
fn a_changed_or_blocked_field_gets_nothing() {
    let lost: Change = ("no focus", |w| focus(w, None), Code::InputUnavailable);
    for (kind, parameters) in [("key", key("a")), ("insert", insert("abc"))] {
        for (what, change, code) in NO_READER {
            let mut desk = Desk::new();
            change(&desk.world);
            let result = desk.begin(kind, &parameters);
            assert_eq!(result.err().map(|f| f.code), Some(*code), "{kind}, {what} before");
        }
        for (what, change, code) in NO_READER.iter().chain(NEW_READER).chain([&lost]) {
            let mut desk = Desk::new();
            let mut operation = desk.begin(kind, &parameters).ok().unwrap();
            change(&desk.world);
            let result = desk.execute(&mut *operation);
            assert_eq!(result.err().map(|f| f.code), Some(*code), "{kind}, {what} between");
            assert!(desk.sent().is_empty());
        }
    }
    let mut desk = Desk::new();
    focus(&desk.world, None);
    refused(desk.run("insert", &insert("a")), Code::InputUnavailable);
    // A window without a field still understands keys, until one appears.
    confirmed(desk.run("key", &key("a")));
    let mut operation = desk.begin("key", &key("a")).ok().unwrap();
    focus(&desk.world, Some(CHILD));
    refused(desk.execute(&mut *operation), Code::InputUnavailable);
}

#[test]
fn a_password_field_gets_no_text_but_can_be_left() {
    let mut desk = Desk::new();
    edit(&desk.world, CHILD, |window| window.password = true);
    for name in ["a", "space", "ctrl+v", "shift+Insert"] {
        refused(desk.run("key", &key(name)), Code::InputUnavailable);
    }
    for name in ["Return", "Tab", "Escape", "BackSpace"] {
        confirmed(desk.run("key", &key(name)));
    }
}

#[test]
fn a_key_cut_short_or_stopped_late_is_not_confirmed() {
    for (accept, dispatch, code, released) in [
        (0, Dispatch::NotDispatched, Code::InputUnavailable, None),
        (1, Dispatch::Partial, Code::ExecutionUnknown, Some("k17-")),
        (2, Dispatch::Partial, Code::ExecutionUnknown, Some("k86- k17-")),
        (3, Dispatch::Partial, Code::ExecutionUnknown, Some("k17-")),
    ] {
        let mut desk = Desk::new();
        desk.state().accept.push_back(accept);
        stopped(desk.run("key", &key("ctrl+v")), dispatch, code);
        assert_eq!(desk.sent()[1..], released.into_iter().collect::<Vec<_>>());
    }
    let mut desk = Desk::new();
    let mut operation = desk.begin("key", &key("Return")).ok().unwrap();
    let (request, cancel) = desk.clock.request(ms(2500));
    desk.after(1, move |_| cancel.set());
    let receipt = operation.execute(&mut desk.cx, &request);
    stopped(receipt, Dispatch::Dispatched, Code::Cancelled);
}

// ---- text ----

#[test]
fn text_is_typed_character_by_character() {
    let mut desk = Desk::new();
    confirmed(desk.run("insert", &insert("a\u{e01}\r\u{1f600}")));
    let sent = desk.sent();
    assert_eq!(
        sent,
        ["u61+ u61-", "ue01+ ue01-", "ud+ ud-", "ud83d+ ud83d- ude00+ ude00-"]
    );
    assert_eq!(desk.clock.waits(), [ms(10); 3], "none after the last");
    // The most one request of the app holds fits in its time.
    let mut desk = Desk::new();
    confirmed(desk.run("insert", &insert(&"x".repeat(200))));
    refused(desk.run("insert", &insert(&"x".repeat(230))), Code::InputUnavailable);
    assert_eq!(desk.sent().len(), 200, "text that cannot be finished is not begun");
}

#[test]
fn typing_stops_when_the_field_changes() {
    for (what, change, code) in NO_READER.iter().chain(NEW_READER) {
        let mut desk = Desk::new();
        desk.after(2, *change);
        let receipt = desk.run("insert", &insert("abc"));
        assert_eq!(receipt.as_ref().unwrap().error.map(|f| f.code), Some(*code), "{what}");
        stopped(receipt, Dispatch::Partial, *code);
        assert_eq!(desk.sent(), ["u61+ u61-", "u62+ u62-"], "{what}");
    }
    // Some fields report no focus for a moment while they handle a key.
    let mut desk = Desk::new();
    desk.after(1, |world| focus(world, None));
    confirmed(desk.run("insert", &insert("abc")));
}

#[test]
fn a_stop_while_typing_keeps_what_is_there() {
    for step in 0..4 {
        let mut desk = Desk::new();
        let receipt = desk.stopped("insert", &insert("abcde"), ms(10 * step + 5));
        stopped(receipt, Dispatch::Partial, Code::Cancelled);
        assert_eq!(desk.sent().len() as u64, step + 1);
    }
    for (accept, release) in [(1, "ud83d-"), (3, "ude00-")] {
        let mut desk = Desk::new();
        desk.state().accept.push_back(accept);
        let receipt = desk.run("insert", &insert("\u{1f600}x"));
        stopped(receipt, Dispatch::Partial, Code::ExecutionUnknown);
        assert_eq!(desk.sent()[1..], [release]);
    }
}

// ---- the request ----

#[test]
fn only_exact_parameters_are_accepted() {
    let mut desk = Desk::new();
    let picture = desk.binding.value();
    let mut window = picture.clone();
    window["capture"] = Value::Null;
    let point = json!({"x": 200, "y": 200});
    let click = |button: Value, count: Value, target: &Value, point: Value| json!({"button": button, "count": count, "windowPoint": {"target": target, "point": point}});
    let global = json!({"session": "s", "global": true});
    let mut foreign = picture.clone();
    foreign["session"] = json!("t");
    let mut extra = scroll("up", 1.0);
    extra["amount"] = json!(1);
    let bad = [
        ("click", json!({})),
        ("click", json!({"button": "left", "count": 1, "x": 5, "y": 5})),
        ("click", click(json!("middle"), json!(1), &picture, point.clone())),
        ("click", click(json!("left"), json!(0), &picture, point.clone())),
        ("click", click(json!("left"), json!(3), &picture, point.clone())),
        ("click", click(json!("left"), json!(1.0), &picture, point.clone())),
        ("click", click(json!("right"), json!(2), &picture, point.clone())),
        ("click", click(json!("left"), json!(1), &window, point.clone())),
        ("click", click(json!("left"), json!(1), &global, point.clone())),
        ("click", click(json!("left"), json!(1), &foreign, point.clone())),
        ("click", click(json!("left"), json!(1), &picture, json!({"x": 200}))),
        (
            "click",
            click(json!("left"), json!(1), &picture, json!({"x": -1, "y": 0})),
        ),
        (
            "click",
            click(json!("left"), json!(1), &picture, json!({"x": 1.5, "y": 0})),
        ),
        (
            "click",
            click(json!("left"), json!(1), &picture, json!({"x": 4294967296u64, "y": 0})),
        ),
        ("scroll", scroll("sideways", 1.0)),
        ("scroll", scroll("up", 0.0)),
        ("scroll", scroll("up", -1.0)),
        ("scroll", scroll("up", 10.5)),
        ("scroll", extra),
        (
            "scroll",
            json!({"x": 2147483648u64, "y": 0, "direction": "up", "pages": 1}),
        ),
        ("scroll", json!({"x": 300.5, "y": 0, "direction": "up", "pages": 1})),
        ("drag", json!({"fromX": 300, "fromY": 300, "toX": 300, "toY": 300})),
        ("drag", json!({"fromX": 300, "fromY": 300, "toX": 400})),
        ("drag", json!({"fromX": 300, "fromY": 300, "toX": 400, "toY": null})),
        ("insert", insert("")),
        ("insert", insert("a\tb")),
        ("insert", json!({"text": 5})),
        ("insert", json!({"text": "a", "replace": true})),
        ("key", key("")),
        ("key", key("ctrl+")),
        ("key", json!({"key": ["a"]})),
        ("move", json!({})),
    ];
    for (kind, parameters) in bad {
        assert!(desk.begin(kind, &parameters).is_err(), "{kind} {parameters}");
    }
    assert!(desk.sent().is_empty());
    for (kind, parameters) in [
        ("click", desk.click("left", 2)),
        ("scroll", json!({"x": 300, "y": 300, "direction": "up", "pages": 1})),
        ("drag", drag()),
        ("insert", insert("a")),
        ("key", key("shift+ctrl+Home")),
    ] {
        assert!(desk.begin(kind, &parameters).is_ok(), "{kind}");
    }
}

/// The three requests of the app, and the reply it takes for a confirmation.
#[test]
fn a_session_confirms_and_gives_the_desktop_back() {
    fn call(session: &mut Session, clock: &Manual, method: Method, params: Value) -> Result<Value> {
        let (request, _): (_, Cancel) = clock.request(ms(2500));
        session.perform(method, &params, &request)
    }
    let target = json!({"session": "s", "global": true});
    for (accept, error, dispatch) in [
        (4, Value::Null, "dispatched"),
        (1, json!("execution_unknown"), "partial"),
    ] {
        let desk = Desk::new();
        desk.state().accept.push_back(accept);
        let (world, clock) = (desk.world.clone(), desk.clock.clone());
        let mut session = Session::new("s".into(), true, desk.cx);
        let begin = json!({"mode": "write", "target": target,
            "intent": {"kind": "key", "globalInput": true, "parameters": {"key": "ctrl+v"}}});
        let reply = call(&mut session, &clock, Method::Begin, begin).unwrap();
        assert_eq!(reply["target"], target);
        assert!(world.input.state().sent.is_empty(), "nothing is sent before `execute`");
        let execute = json!({"operation": reply["operation"], "step": 1, "command": {"kind": "global_input",
            "primitiveId": "global", "target": target, "foreground": false}});
        let answer = call(&mut session, &clock, Method::Execute, execute).unwrap();
        assert_eq!(answer["target"], target);
        assert_eq!(answer["dispatch"], dispatch);
        assert_eq!(answer["cleanup"], "complete");
        assert_eq!(answer.get("errorCode"), Some(&error));
        assert_eq!(answer.get("click"), None);
        let finish = json!({"operation": reply["operation"]});
        let ended = call(&mut session, &clock, Method::Finish, finish).unwrap();
        assert_eq!(ended, json!({"cleanup": "complete"}));
        assert_eq!(world.screen.0.borrow().log, ["lease", "release"]);
    }
}
