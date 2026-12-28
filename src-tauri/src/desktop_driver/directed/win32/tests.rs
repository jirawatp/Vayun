//! Real messages to a window of another process that belongs to these tests.
//! No real input anywhere: the test program plays the target and says what
//! it got. Every test asks again while other tests change the desktop.
use super::*;
use crate::desktop_driver::directed::system::{WM_CANCELMODE, WM_MOUSEHWHEEL, WM_MOUSEMOVE};
use crate::desktop_driver::{
    capture::registry::Geometry,
    directory::{self, binding::Target},
    request::{Cancel, Request, System as Clock},
    screen,
    serve::Runtime,
    session::{Context, Session},
    wire::{self, Method},
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdout, Command, Stdio},
    rc::Rc,
    sync::{mpsc, Mutex, OnceLock},
    time::Instant,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::SetCapture,
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DispatchMessageW, GetDesktopWindow, RegisterClassW,
                SetForegroundWindow, ShowWindow, PM_REMOVE, SW_SHOW, SW_SHOWNOACTIVATE, WNDCLASSW, WS_CHILD,
                WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
            },
        },
    },
};

const TARGET: &str = "--driver-test-target";
const LONG: Duration = Duration::from_secs(20);
const TIME: Duration = Duration::from_millis(2500);

/// Runs before libtest looks at the arguments, see `process/tests.rs`.
#[used]
#[link_section = ".CRT$XCU"]
static EARLY: extern "C" fn() = early;

extern "C" fn early() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let [verb, title, role] = &arguments[..] {
        if verb == TARGET {
            play(title, role);
            std::process::exit(0);
        }
    }
}

static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

unsafe extern "system" fn record(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = (lparam as i16, (lparam >> 16) as i16);
    // SAFETY: calls with plain values about the window that got the message.
    unsafe {
        if message == WM_CANCELMODE || (WM_MOUSEMOVE..=WM_MOUSEHWHEEL).contains(&message) {
            let held = [1, 2].map(|key| GetKeyState(key) < 0);
            let line = format!(
                "{message:#x} {:#x} {x},{y} {}{}",
                wparam as u32, held[0] as u8, held[1] as u8
            );
            SEEN.lock().unwrap().push(line);
        }
        match message {
            0x201 | 0x204 => drop(SetCapture(window)),
            0x202 | 0x205 => drop(ReleaseCapture()),
            _ => {}
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

/// A small window that is never activated, with a control or without, or one
/// off the screen that comes to the front. It answers `seen` with everything
/// it got since the last time, and `capture` with who holds its mouse.
fn play(title: &str, role: &str) {
    let class = w!("VayunTestTarget");
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    // SAFETY: static names, a title that ends with a zero and outlives the
    // calls, a static procedure with the required signature.
    let window = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(record),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        });
        let make = |extended, style, area: [i32; 4], parent| {
            let [x, y, width, height] = area;
            let menu = null_mut();
            CreateWindowExW(
                extended,
                class,
                title.as_ptr(),
                style,
                x,
                y,
                width,
                height,
                parent,
                menu,
                instance,
                std::ptr::null(),
            )
        };
        let (extended, area) = match role {
            "front" => (0, [-4000, -4000, 120, 80]),
            _ => (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, [40, 60, 120, 80]),
        };
        let window = make(extended, WS_POPUP, area, null_mut());
        if role == "child" {
            make(0, WS_CHILD | WS_VISIBLE, [10, 10, 100, 60], window);
        }
        if role == "front" {
            ShowWindow(window, SW_SHOW);
            SetForegroundWindow(window);
        } else {
            ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        window
    };
    let (lines, commands) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(std::io::stdin()).lines().map_while(std::io::Result::ok) {
            if lines.send(line).is_err() {
                return;
            }
        }
    });
    println!("{}", window.addr());
    loop {
        match commands.recv_timeout(Duration::from_millis(2)) {
            Ok(line) if line == "seen" => println!("{}", std::mem::take(&mut *SEEN.lock().unwrap()).join(";")),
            // SAFETY: no arguments.
            Ok(_) => println!("{}", unsafe { GetCapture() }.addr()),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        let mut message = MSG::default();
        // SAFETY: a valid, exclusive buffer, filled before it is dispatched.
        unsafe {
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
    }
}

struct Program {
    child: Child,
    answers: BufReader<ChildStdout>,
    hwnd: Hwnd,
    title: String,
}

impl Program {
    fn start(role: &str) -> Self {
        let title = wire::token("target").unwrap();
        let mut process = Command::new(std::env::current_exe().unwrap())
            .args([TARGET, &title, role])
            .creation_flags(0x0800_0000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let answers = BufReader::new(process.stdout.take().unwrap());
        let mut program = Self {
            child: process,
            answers,
            hwnd: Hwnd(0),
            title,
        };
        program.hwnd = Hwnd(program.answer().parse().unwrap());
        program
    }

    fn answer(&mut self) -> String {
        let mut line = String::new();
        self.answers.read_line(&mut line).unwrap();
        line.trim().to_owned()
    }

    fn ask(&mut self, what: &str) -> String {
        writeln!(self.child.stdin.as_mut().unwrap(), "{what}").unwrap();
        self.answer()
    }

    /// Without moves that the test's own display may add.
    fn seen(&mut self) -> Vec<String> {
        self.ask("seen")
            .split(';')
            .filter(|line| !line.is_empty() && !line.starts_with("0x200 0x0 "))
            .map(str::to_owned)
            .collect()
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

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
