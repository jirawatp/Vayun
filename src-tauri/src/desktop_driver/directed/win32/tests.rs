//! Real messages to a window of another process that belongs to these tests.
//! No real input anywhere: the test program plays the target and says what
//! it got. Every test asks again while other tests change the desktop.
use super::*;
use crate::desktop_driver::{
    capture::registry::Geometry,
    directory::{self, binding::Target},
    request::{Cancel, Request, System as Clock},
    screen,
    serve::Runtime,
    session::{Context, Session},
    testbed::Program,
    wire::Method,
};
use serde_json::{json, Value};
use std::{
    rc::Rc,
    sync::{Mutex, OnceLock},
    time::Instant,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow;

const LONG: Duration = Duration::from_secs(20);
const TIME: Duration = Duration::from_millis(2500);

fn request(time: Duration) -> (Request, Cancel) {
    let cancel = Cancel::default();
    (Request::new(Arc::new(Clock), cancel.clone(), time), cancel)
}

/// Everything as in the driver process, except that no picture is taken.
struct Driver {
    session: Session,
    target: Value,
    root: Window,
}

/// Two gestures at once would see each other.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ONE: OnceLock<Mutex<()>> = OnceLock::new();
    let one = ONE.get_or_init(Mutex::default);
    one.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Driver {
    fn connect(program: &Program) -> Self {
        let observer = Arc::new(Observer::start().unwrap());
        let live = Arc::new(directory::win32::Live);
        let mut windows = directory::Windows::new("s".into(), live, observer.registry().clone());
        let desktop = Rc::new(screen::win32::Live::new(observer.power().clone()));
        let own = std::env::current_exe().unwrap();
        let own = own.file_stem().unwrap().to_str().unwrap();
        let end = Instant::now() + LONG;
        let row = loop {
            // Other tests open and close windows meanwhile.
            let rows = windows.catalogue(own, &request(LONG).0);
            let rows = rows.as_ref().ok().and_then(|rows| rows["windows"].as_array());
            let mine = |row: &&Value| row["window"]["title"] == *program.title;
            if let Some(row) = rows.and_then(|rows| rows.iter().find(mine)) {
                break row["window"].clone();
            }
            assert!(Instant::now() < end, "the test window is not listed: {rows:?}");
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut target = json!({"session": "s", "instance": row["instance"], "rootWindow": row["window"],
            "surface": row["surface"], "node": null, "capture": null});
        let Ok(Target::Window(binding)) = Target::parse(&target, "s") else {
            panic!("a bound window");
        };
        let root = windows.resolve(&binding).unwrap();
        let mut cx = Context::new(windows, desktop);
        cx.observer = Some(observer);
        let win = Live { observer: None };
        let rect = win.rect(program.hwnd).unwrap();
        let geometry = Geometry::new([rect.left, rect.top], rect.size().unwrap(), 1280).unwrap();
        let layout = cx.desktop.layout().unwrap();
        let dpi = win.dpi(program.hwnd);
        target["capture"] = cx.captures.add(&binding, geometry, layout, rect, dpi).unwrap().into();
        Self {
            session: Session::new("s".into(), false, cx),
            target,
            root,
        }
    }

    fn call(&mut self, method: Method, params: &Value) -> Result<Value> {
        self.session.perform(method, params, &request(TIME).0)
    }

    fn run(&mut self, kind: &str, parameters: &Value, stop: Option<Duration>) -> Result<Value> {
        let mut params = json!({"mode": "write", "target": self.target, "dispatchEvidence": "v1",
            "intent": {"kind": kind, "parameters": parameters}});
        if kind == "click" {
            params["clickContract"] = json!("v3");
        }
        let operation = self.call(Method::Begin, &params)?["operation"].clone();
        let mut act = || {
            let params = json!({"operation": operation, "target": self.target,
                "query": {"kind": "inputContext", "minimum": true, "within": []}});
            let facts = self.call(Method::Inspect, &params)?;
            let params = json!({"operation": operation, "step": 1, "command": {"kind": "pointer_sequence",
                "primitiveId": facts["primitives"][0]["id"], "target": self.target, "foreground": false}});
            let (request, cancel) = request(TIME);
            let stopper = stop.map(|time| {
                std::thread::spawn(move || {
                    std::thread::sleep(time);
                    cancel.set();
                })
            });
            let reply = self.session.perform(Method::Execute, &params, &request);
            if let Some(stopper) = stopper {
                stopper.join().unwrap();
            }
            reply
        };
        let reply = act();
        self.call(Method::Finish, &json!({"operation": operation})).unwrap();
        reply
    }

    /// A refusal before anything was sent can come from another test that
    /// closed the window in front. Then ask again, as a person would.
    fn act(&mut self, kind: &str, parameters: Value, stop: Option<Duration>) -> Value {
        let end = Instant::now() + LONG;
        let mut front = self.front();
        loop {
            match self.run(kind, &parameters, stop) {
                Ok(reply) => return reply,
                Err(failure) => {
                    assert!(Instant::now() < end, "{failure:?}");
                    std::thread::sleep(Duration::from_millis(50));
                    front = self.front().or(front);
                }
            }
        }
    }

    /// Another program in front, if there is none. Some other one is good
    /// enough and is left alone.
    fn front(&self) -> Option<Program> {
        // SAFETY: no arguments.
        let desktop = Hwnd::from(unsafe { GetDesktopWindow() });
        let front = Live { observer: None }.foreground();
        front
            .is_none_or(|front| front == desktop || front == self.root.hwnd())
            .then(|| Program::start("front"))
    }
}

#[test]
fn a_click_reaches_the_window_with_its_button_held() {
    let _alone = alone();
    let mut program = Program::start("whole");
    let mut driver = Driver::connect(&program);
    let reply = driver.act("click", json!({"button": "left", "count": 1, "x": 20, "y": 30}), None);
    assert_eq!(reply["dispatch"], "dispatched", "{reply}");
    assert_eq!(reply["cleanup"], "complete", "{reply}");
    // While it handles DOWN it also sees the button as held, and not later.
    assert_eq!(program.seen(), ["0x201 0x1 20,30 10", "0x202 0x0 20,30 00"]);
    assert_eq!(program.ask("capture"), "0");
    assert_eq!(reply["impact"]["desktopChanges"]["globalInput"], "no");
}

#[test]
fn a_control_gets_its_own_coordinates_and_the_wheel_those_of_the_screen() {
    let _alone = alone();
    let mut program = Program::start("child");
    let mut driver = Driver::connect(&program);
    driver.act("click", json!({"button": "right", "count": 1, "x": 20, "y": 30}), None);
    assert_eq!(program.seen(), ["0x204 0x2 10,20 01", "0x205 0x0 10,20 00"]);
    driver.act(
        "scroll",
        json!({"x": 20, "y": 30, "direction": "down", "pages": 1.5}),
        None,
    );
    // What a control does not use, it passes on to its parent.
    let seen = program.seen();
    let wheels = |delta: i32| {
        let line = format!("0x20a {:#x} 60,90 00", (delta << 16) as u32);
        seen.iter().filter(|seen| **seen == line).count()
    };
    assert_eq!((wheels(-360), wheels(-180)), (2, 2), "{seen:?}");
}

#[test]
fn a_drag_runs_under_its_shield_and_a_stop_makes_the_window_drop_it() {
    let _alone = alone();
    let mut program = Program::start("child");
    let mut driver = Driver::connect(&program);
    let drag = json!({"fromX": 20, "fromY": 30, "toX": 44, "toY": 30});
    let reply = driver.act("drag", drag, None);
    assert_eq!(reply["preparation"], json!(["dragHandoff"]), "{reply}");
    assert_eq!(reply["dispatch"], "dispatched", "{reply}");
    assert_eq!(
        program.seen(),
        [
            "0x201 0x1 10,20 10",
            "0x200 0x1 18,20 10",
            "0x200 0x1 26,20 10",
            "0x200 0x1 34,20 10",
            "0x202 0x0 34,20 00",
        ]
    );
    // Long enough to be stopped while the button is down.
    for time in [150, 220, 300, 400, 550, 700] {
        let drag = json!({"fromX": 12, "fromY": 12, "toX": 105, "toY": 65});
        let reply = driver.act("drag", drag, Some(Duration::from_millis(time)));
        let seen = program.seen();
        if !seen.first().is_some_and(|line| line.starts_with("0x201 ")) || reply["errorCode"].is_null() {
            continue;
        }
        assert_eq!(reply["errorCode"], "cancelled", "{reply}");
        assert_eq!(reply["cleanup"], "complete", "{reply}");
        assert!(
            !seen.iter().any(|line| line.starts_with("0x202 ")),
            "never a drop: {seen:?}"
        );
        assert!(seen.last().unwrap().starts_with("0x1f "), "{seen:?}");
        assert_eq!(program.ask("capture"), "0");
        return;
    }
    panic!("no drag was stopped in the middle");
}

#[test]
fn the_shield_lies_directly_over_its_window_and_goes_away() {
    let _alone = alone();
    let program = Program::start("whole");
    let driver = Driver::connect(&program);
    let root = driver.root.clone();
    let win = Live { observer: None };
    let mut shield = win.shield(&root, LONG, &mut || Ok(())).unwrap();
    // Other windows come and go. It takes its place again each time.
    let end = Instant::now() + LONG;
    let ours = |above: &Hwnd| win.owner(*above).0 == std::process::id();
    let above = loop {
        if let Some(above) = win.above(program.hwnd).filter(ours) {
            break above;
        }
        assert!(Instant::now() < end && !shield.lost());
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(win.class(above).unwrap(), "VayunDragShield");
    assert_eq!(win.rect(above), win.rect(program.hwnd));
    assert!(win.visible(above) && !shield.lost());
    assert_ne!(win.foreground(), Some(above));
    assert!(shield.close());
    assert!(!win.exists(above));
    // It cannot stay without its window.
    let mut shield = win.shield(&root, LONG, &mut || Ok(())).unwrap();
    drop(program);
    let end = Instant::now() + LONG;
    while !shield.lost() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(shield.lost() && shield.close());
}
