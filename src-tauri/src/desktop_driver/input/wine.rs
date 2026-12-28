//! Real input into a window of this test, on the virtual display of Wine.
//! Never on real Windows: a person may be using that desktop. What Wine does
//! is no proof of what Windows does.
use super::*;
use crate::desktop_driver::{
    capture::registry::Geometry,
    directory::{self, binding::Binding, system::Hwnd},
    observer::Observer,
    request::{self, Cancel},
    screen,
    wire::{token, Code, Dispatch},
    DRIVER,
};
use serde_json::json;
use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{ChildStdin, ChildStdout, Command, Stdio},
    ptr::{null, null_mut},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM},
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
        },
        UI::{
            Input::KeyboardAndMouse::SetFocus,
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW,
                PostQuitMessage, RegisterClassW, SetForegroundWindow, TranslateMessage, CS_DBLCLKS, MSG, WM_APP,
                WM_CHAR, WM_DESTROY, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
                WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WNDCLASSW, WS_EX_TOPMOST,
                WS_POPUP, WS_VISIBLE,
            },
        },
    },
};

const LONG: Duration = Duration::from_secs(40);
/// Tells the window to come to the front, and to close.
const FRONT: u32 = WM_APP;
const CLOSE: u32 = WM_APP + 1;
const AT: [i32; 2] = [200, 160];
const SIZE: [i32; 2] = [400, 300];

fn wine() -> bool {
    // SAFETY: two fixed names. The library is always loaded and the function
    // is only looked for, never called.
    unsafe { GetProcAddress(GetModuleHandleW(w!("ntdll.dll")), c"wine_get_version".as_ptr().cast()).is_some() }
}

thread_local! {
    static SEEN: RefCell<Option<Sender<String>>> = const { RefCell::new(None) };
}

fn seen(message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<String> {
    let low = |value: isize| value as u16 as i16;
    let at = format!("{},{}", low(lparam), low(lparam >> 16));
    let turned = low((wparam >> 16) as isize);
    Some(match message {
        WM_LBUTTONDOWN => format!("L+ {at}"),
        WM_LBUTTONUP => format!("L- {at}"),
        WM_LBUTTONDBLCLK => format!("L++ {at}"),
        WM_RBUTTONDOWN => format!("R+ {at}"),
        WM_RBUTTONUP => format!("R- {at}"),
        // Only with our left button down.
        WM_MOUSEMOVE if wparam & 1 != 0 => format!("@ {at}"),
        WM_MOUSEWHEEL => format!("w{turned}"),
        WM_MOUSEHWHEEL => format!("h{turned}"),
        // The bit of an extended key.
        WM_KEYDOWN => format!("k{wparam}+{}", if lparam & 1 << 24 != 0 { "x" } else { "" }),
        WM_KEYUP => format!("k{wparam}-"),
        WM_CHAR => format!("c{wparam:x}"),
        _ => return None,
    })
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let Some(line) = seen(message, wparam, lparam) {
        SEEN.with_borrow(|seen| seen.as_ref().map(|seen| seen.send(line)));
        return 0;
    }
    // SAFETY: a live window of this thread and exactly what Windows handed in.
    unsafe {
        match message {
            FRONT => {
                SetForegroundWindow(window);
                SetFocus(window);
            }
            CLOSE => drop(DestroyWindow(window)),
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(window, message, wparam, lparam),
        }
    }
    0
}

/// A window on a thread of its own, so that it handles input while the test
/// waits inside an operation.
struct Pane {
    window: Hwnd,
    title: String,
    seen: Receiver<String>,
    thread: Option<JoinHandle<()>>,
}

impl Pane {
    fn open() -> Self {
        let title = token("input-test").unwrap();
        let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let (lines, seen) = mpsc::channel();
        let (opened, window) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            SEEN.set(Some(lines));
            // SAFETY: the class and both names outlive the calls. The window
            // and its messages stay on this thread.
            unsafe {
                let class = WNDCLASSW {
                    style: CS_DBLCLKS,
                    lpfnWndProc: Some(procedure),
                    lpszClassName: w!("VayunInputTest"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let [x, y] = AT;
                let [width, height] = SIZE;
                let window = CreateWindowExW(
                    WS_EX_TOPMOST,
                    class.lpszClassName,
                    wide.as_ptr(),
                    WS_POPUP | WS_VISIBLE,
                    x,
                    y,
                    width,
                    height,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null(),
                );
                opened.send(Hwnd::from(window)).unwrap();
                let mut message = MSG::default();
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        });
        Self {
            window: window.recv().unwrap(),
            title,
            seen,
            thread: Some(thread),
        }
    }

    fn tell(&self, message: u32) {
        // SAFETY: a window number and no pointers.
        unsafe { PostMessageW(self.window.raw(), message, 0, 0) };
    }

    /// What arrived until nothing more came for a moment.
    fn seen(&self) -> Vec<String> {
        std::iter::from_fn(|| self.seen.recv_timeout(Duration::from_millis(150)).ok()).collect()
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        self.tell(CLOSE);
        let _ = self.thread.take().map(JoinHandle::join);
    }
}

/// Only one run of this test at a time may use the display. The next one would
/// open its window over ours and get our keys.
struct Alone(OwnedHandle);

impl Alone {
    fn wait() -> Self {
        // SAFETY: a fixed name. The new handle is owned here.
        let mutex = unsafe { OwnedHandle::from_raw_handle(CreateMutexW(null(), 0, w!("Local\\VayunInputTest"))) };
        // SAFETY: an owned handle.
        let waited = unsafe { WaitForSingleObject(mutex.as_raw_handle(), 180_000) };
        // A run that failed leaves the mutex abandoned, which is free too.
        assert!(
            matches!(waited, WAIT_OBJECT_0 | WAIT_ABANDONED),
            "another run did not end"
        );
        Self(mutex)
    }
}

impl Drop for Alone {
    fn drop(&mut self) {
        // SAFETY: an owned handle, held by this thread since `wait`.
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

struct Desk {
    pane: Pane,
    cx: Context,
    binding: Binding,
}

impl Desk {
    fn new() -> Self {
        let pane = Pane::open();
        let observer = Arc::new(Observer::start().unwrap());
        let live = Arc::new(directory::win32::Live);
        let windows = directory::Windows::new("s".into(), live, observer.registry().clone());
        let desktop = screen::win32::Live::new(observer.power().clone());
        let mut cx = Context::new(windows, Rc::new(desktop));
        cx.observer = Some(observer);
        let request = Request::new(Arc::new(request::System), Cancel::default(), LONG);
        let name = std::env::current_exe().unwrap();
        let name = name.file_stem().unwrap().to_str().unwrap();
        let reply = cx.windows.catalogue(name, &request).unwrap();
        let rows = reply["windows"].as_array().unwrap();
        let row = rows
            .iter()
            .map(|row| &row["window"])
            .find(|row| row["title"] == pane.title);
        let row = row.expect("the window in the list");
        let name = |key: &str| row[key].as_str().unwrap().to_owned();
        let mut binding = Binding {
            session: "s".into(),
            instance: name("instance"),
            root: name("window"),
            surface: name("surface"),
            capture: None,
        };
        // The capture part is not there yet, so describe the picture here.
        let [x, y] = AT;
        let [width, height] = SIZE;
        let area = screen::Rect {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        let geometry = Geometry::new(AT, area.size().unwrap(), 1280).unwrap();
        let layout = cx.desktop.layout().unwrap();
        binding.capture = Some(cx.captures.add(&binding, geometry, layout, area, 96).unwrap());
        Self { pane, cx, binding }
    }

    fn click(&self, button: &str, count: u64) -> Value {
        json!({"button": button, "count": count,
            "windowPoint": {"target": self.binding.value(), "point": {"x": 50, "y": 60}}})
    }

    fn once(&mut self, kind: &str, parameters: &Value, stop: Option<Duration>) -> Result<Receipt> {
        let request = |time, cancel| Request::new(Arc::new(request::System), cancel, Duration::from_millis(time));
        let parameters = parameters.as_object().unwrap();
        let mut operation = begin(&mut self.cx, kind, parameters, &request(6000, Cancel::default()))?;
        let cancel = Cancel::default();
        let running = request(2500, cancel.clone());
        let timer = stop.map(|time| {
            std::thread::spawn(move || {
                std::thread::sleep(time);
                cancel.set();
            })
        });
        let receipt = operation.execute(&mut self.cx, &running);
        timer.map(JoinHandle::join);
        assert!(operation.finish(&mut self.cx));
        receipt
    }

    /// Other tests share the display and can take the foreground at any time.
    /// Then this refuses or stops, as it should, and is tried again.
    fn run(&mut self, kind: &str, parameters: &Value, stop: Option<Duration>) -> (Receipt, Vec<String>) {
        let end = Instant::now() + LONG;
        loop {
            self.pane.tell(FRONT);
            self.pane.seen();
            let result = self.once(kind, parameters, stop);
            let seen = self.pane.seen();
            match result {
                Ok(receipt) if receipt.error.map(|failure| failure.code) == stop.map(|_| Code::Cancelled) => {
                    return (receipt, seen);
                }
                Ok(Receipt { error, .. }) => assert!(Instant::now() < end, "{kind}: {error:?} {seen:?}"),
                Err(failure) => assert!(Instant::now() < end, "{kind}: {failure:?} {seen:?}"),
            }
        }
    }

    fn sent(&mut self, kind: &str, parameters: &Value) -> Vec<String> {
        let (receipt, seen) = self.run(kind, parameters, None);
        assert_eq!((receipt.dispatch, receipt.clean), (Dispatch::Dispatched, true));
        seen
    }
}

#[test]
fn a_window_gets_exactly_the_approved_input() {
    if !wine() {
        return;
    }
    let _alone = Alone::wait();
    let mut desk = Desk::new();
    let click = desk.sent("click", &desk.click("left", 1));
    assert_eq!(click, ["L+ 50,60", "L- 50,60"]);
    // Close to the first one, but still a double click of its own.
    let double = desk.sent("click", &desk.click("left", 2));
    assert_eq!(double, ["L+ 50,60", "L- 50,60", "L++ 50,60", "L- 50,60"]);
    let right = desk.sent("click", &desk.click("right", 1));
    assert_eq!(right, ["R+ 50,60", "R- 50,60"]);
    let place = json!({"x": AT[0] + 9, "y": AT[1] + 8, "direction": "down", "pages": 1.5});
    assert_eq!(desk.sent("scroll", &place), ["w-360", "w-180"]);

    let drag = json!({"fromX": AT[0] + 10, "fromY": AT[1] + 20, "toX": AT[0] + 250, "toY": AT[1] + 140});
    let dragged = desk.sent("drag", &drag);
    assert_eq!((&*dragged[0], &**dragged.last().unwrap()), ("L+ 10,20", "L- 250,140"));
    assert!(dragged.contains(&"@ 130,80".to_owned()), "{dragged:?}");
    let (receipt, stopped) = desk.run("drag", &drag, Some(Duration::from_millis(150)));
    assert_eq!((receipt.dispatch, receipt.clean), (Dispatch::Partial, true));
    assert_eq!(stopped[0], "L+ 10,20");
    assert!(stopped.last().unwrap().starts_with("L- ") && !stopped.contains(&"L- 250,140".to_owned()));
    assert!([1, 2, 16, 17].iter().all(|key| !desk.cx.input.system.held(*key)));

    let typed = desk.sent("insert", &json!({"text": "a\u{e01}\u{1f600}"}));
    let characters: Vec<_> = typed.iter().filter(|line| line.starts_with('c')).collect();
    assert_eq!(characters, ["c61", "ce01", "cd83d", "cde00"], "{typed:?}");
    let keys = desk.sent("key", &json!({"key": "ctrl+shift+Left"}));
    assert_eq!(keys, ["k17+", "k16+", "k37+x", "k37-", "k16-", "k17-"]);
    // In the same test, because only one window can be in front.
    through_a_process(&desk.pane);
}

struct Pipes {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Pipes {
    fn call(&mut self, session: Option<&str>, method: &str, params: Value) -> Value {
        let mut frame = json!({"version": 6, "id": self.id, "method": method, "params": params});
        if let Some(session) = session {
            frame["session"] = session.into();
            frame["timeoutMs"] = 6000.into();
        }
        self.id += 1;
        writeln!(self.input, "{frame}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
}

/// The same through the real process, its pipes and its session.
fn through_a_process(pane: &Pane) {
    let mut driver = Command::new(std::env::current_exe().unwrap())
        .arg(DRIVER)
        .creation_flags(0x0800_0000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut pipes = Pipes {
        input: driver.stdin.take().unwrap(),
        output: BufReader::new(driver.stdout.take().unwrap()),
        id: 0,
    };
    let hello = pipes.call(None, "hello", json!({"globalInputAllowed": true}));
    let session = hello["session"].as_str().unwrap().to_owned();
    let target = json!({"session": session, "global": true});
    let begin = json!({"mode": "write", "target": target,
        "intent": {"kind": "insert", "globalInput": true, "parameters": {"text": "ok"}}});
    let end = Instant::now() + LONG;
    let (reply, seen) = loop {
        pane.tell(FRONT);
        pane.seen();
        let opened = pipes.call(Some(&session), "begin", begin.clone());
        let operation = &opened["result"]["operation"];
        let command = json!({"kind": "global_input", "primitiveId": "global", "target": target, "foreground": false});
        let execute = json!({"operation": operation, "step": 1, "command": command});
        let reply = pipes.call(Some(&session), "execute", execute);
        let seen = pane.seen();
        if opened.get("error").is_none() {
            pipes.call(Some(&session), "finish", json!({"operation": operation}));
        }
        if reply["result"]["errorCode"].is_null() && reply.get("result").is_some() {
            break (reply, seen);
        }
        assert!(Instant::now() < end, "{opened} {reply}");
    };
    assert_eq!(reply["result"]["dispatch"], "dispatched");
    assert_eq!(reply["result"]["cleanup"], "complete");
    let characters: Vec<_> = seen.iter().filter(|line| line.starts_with('c')).collect();
    assert_eq!(characters, ["c6f", "c6b"]);
    drop(pipes);
    assert_eq!(driver.wait().unwrap().code(), Some(0));
}
