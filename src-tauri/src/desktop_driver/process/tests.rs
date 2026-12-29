//! The library's test program can play the driver, so that tests start a real
//! second process, also through the client's own code. It can play a window
//! too: a small one off the screen that is never activated.
use super::*;
use crate::desktop_driver::{stream::win32::tests as painted, testbed::Alone, wire};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::Instant,
};
use windows_sys::{
    core::w,
    Win32::Foundation::HWND,
    Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetDesktopWindow, GetForegroundWindow, PeekMessageW,
        SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos, SetWindowTextW, ShowWindow, HWND_TOPMOST, MSG,
        PM_REMOVE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
        WDA_EXCLUDEFROMCAPTURE, WS_EX_NOACTIVATE, WS_POPUP,
    },
};

const WINDOW: &str = "--driver-test-window";
const PARENT: &str = "--driver-test-parent";
const LONG: Duration = Duration::from_secs(20);

/// The C runtime calls this before libtest looks at the arguments.
#[used]
#[link_section = ".CRT$XCU"]
static EARLY: extern "C" fn() = early;

extern "C" fn early() {
    let code = match std::env::args().nth(1).as_deref() {
        Some(WINDOW) => window(),
        Some(PARENT) => parent(),
        Some(painted::PAINTED) => {
            let rest: Vec<_> = std::env::args_os().skip(2).collect();
            Some(painted::painted(&rest))
        }
        _ => run(),
    };
    if let Some(code) = code {
        std::process::exit(code);
    }
}

/// Starts a driver on its own pipes and stays its parent until it is killed.
fn parent() -> Option<i32> {
    let driver = Command::new(std::env::current_exe().ok()?).arg(DRIVER).spawn();
    std::thread::sleep(LONG * 3);
    drop(driver);
    Some(0)
}

/// Obeys one line at a time: `title X`, `front X`, `reopen X`, `add X`,
/// `move X,Y`, `top X,Y`, `hide X`, `protect X` or `close X`. Answers with the number of its
/// window. Ends with its input.
fn window() -> Option<i32> {
    let (lines, commands) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(std::io::stdin()).lines().map_while(std::io::Result::ok) {
            if lines.send(line).is_err() {
                return;
            }
        }
    });
    let mut shown: HWND = std::ptr::null_mut();
    loop {
        match commands.recv_timeout(Duration::from_millis(5)) {
            Ok(line) => {
                let (verb, title) = line.split_once(' ')?;
                let place = title
                    .split_once(',')
                    .and_then(|(x, y)| x.parse().ok().zip(y.parse().ok()));
                let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
                // SAFETY: the title ends with a zero and outlives the calls.
                // The window belongs to this thread.
                unsafe {
                    if matches!(verb, "reopen" | "close") && !shown.is_null() {
                        DestroyWindow(shown);
                        shown = std::ptr::null_mut();
                    }
                    if verb == "close" {
                        println!("0");
                        continue;
                    }
                    // An added window lives until the program ends.
                    if shown.is_null() || verb == "add" {
                        let front = verb == "front";
                        let style = if front { 0 } else { WS_EX_NOACTIVATE };
                        shown = CreateWindowExW(
                            style,
                            w!("STATIC"),
                            title.as_ptr(),
                            WS_POPUP,
                            -4000,
                            -4000,
                            120,
                            80,
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null(),
                        );
                        ShowWindow(shown, if front { SW_SHOW } else { SW_SHOWNOACTIVATE });
                        if front {
                            SetForegroundWindow(shown);
                        }
                    } else if verb == "move" {
                        let same = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                        let (x, y) = place.unwrap_or((-3990, -4000));
                        SetWindowPos(shown, std::ptr::null_mut(), x, y, 0, 0, same);
                    } else if verb == "top" {
                        let (x, y) = place.unwrap_or_default();
                        SetWindowPos(shown, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                    } else if verb == "hide" {
                        ShowWindow(shown, SW_HIDE);
                    } else if verb == "protect" {
                        SetWindowDisplayAffinity(shown, WDA_EXCLUDEFROMCAPTURE);
                    } else {
                        SetWindowTextW(shown, title.as_ptr());
                    }
                }
                println!("{}", shown as isize);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Some(0),
        }
        let mut message = MSG::default();
        // SAFETY: a valid, exclusive buffer, filled before it is dispatched.
        unsafe {
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
    }
}

/// A window of another program with a name nobody else has.
pub(crate) struct TestWindow {
    child: Child,
    answers: BufReader<std::process::ChildStdout>,
    /// Our own copy of the program, if it needed another name.
    copy: Option<PathBuf>,
    /// The program's name as the driver shows it.
    pub(crate) app: String,
    hwnd: u32,
    /// Only for a window that takes the front.
    _alone: Option<Alone>,
}

impl TestWindow {
    pub(crate) fn open(title: &str) -> Self {
        let own = std::env::current_exe().unwrap();
        let app = wire::token("driver-test").unwrap().replace(':', "-");
        let exe = own.with_file_name(format!("{app}.exe"));
        std::fs::copy(&own, &exe).unwrap();
        Self::start(exe, true, "open", title)
    }

    /// The same from a program file that the test put somewhere itself.
    pub(crate) fn open_from(exe: PathBuf, title: &str) -> Self {
        Self::start(exe, false, "open", title)
    }

    /// Queries need to know which program is in front. A bare test display
    /// has none, so make one there. A desktop in use is left alone. A test
    /// that sends input has a moment without one too, so this waits for its
    /// turn and looks again.
    pub(crate) fn front() -> Option<Self> {
        let none = || {
            // SAFETY: no arguments.
            let (front, desktop) = unsafe { (GetForegroundWindow(), GetDesktopWindow()) };
            front.is_null() || front == desktop
        };
        if !none() {
            return None;
        }
        let alone = Alone::wait();
        none().then(|| {
            let own = std::env::current_exe().unwrap();
            let mut window = Self::start(own, false, "front", "Vayun test front");
            window._alone = Some(alone);
            window
        })
    }

    fn start(exe: PathBuf, copied: bool, verb: &str, title: &str) -> Self {
        let mut child = Command::new(&exe)
            .arg(WINDOW)
            .creation_flags(0x0800_0000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let answers = BufReader::new(child.stdout.take().unwrap());
        let mut window = Self {
            child,
            answers,
            app: exe.file_stem().unwrap().to_str().unwrap().to_owned(),
            copy: copied.then_some(exe),
            hwnd: 0,
            _alone: None,
        };
        window.tell(verb, title);
        window
    }

    /// The window it used last.
    pub(crate) fn hwnd(&self) -> u32 {
        self.hwnd
    }

    /// `title` changes the title, `reopen` replaces the window by another one
    /// and `add` opens one more. `move` takes two numbers, and so does `top`,
    /// which also puts it over all others. `hide`, `protect` and `close` ignore
    /// the title.
    pub(crate) fn tell(&mut self, verb: &str, title: &str) {
        let input = self.child.stdin.as_mut().unwrap();
        writeln!(input, "{verb} {title}").unwrap();
        let mut answer = String::new();
        self.answers.read_line(&mut answer).unwrap();
        self.hwnd = answer.trim().parse().unwrap();
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(copy) = &self.copy {
            let _ = std::fs::remove_file(copy);
        }
    }
}

/// A driver process without the client, for what the client never does.
pub(in crate::desktop_driver) struct Raw {
    child: Child,
    replies: Receiver<Value>,
}

impl Raw {
    pub(in crate::desktop_driver) fn start(mode: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg(mode)
            .creation_flags(0x0800_0000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (lines, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(std::io::Result::ok) {
                let _ = lines.send(serde_json::from_str(&line).unwrap());
            }
        });
        Self { child, replies }
    }

    fn send(&mut self, frame: &Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{frame}").unwrap();
    }

    pub(in crate::desktop_driver) fn hello(&mut self) -> Value {
        self.send(&json!({"version": 6, "id": 0, "method": "hello", "params": {"globalInputAllowed": false}}));
        self.replies.recv_timeout(LONG).expect("a hello")
    }

    /// One request of an open session and its whole reply.
    pub(in crate::desktop_driver) fn call(&mut self, session: &Value, id: u32, method: &str, params: &Value) -> Value {
        let frame = json!({"version": 6, "session": session, "id": id, "method": method, "params": params,
            "timeoutMs": 10_000});
        self.send(&frame);
        self.replies.recv_timeout(LONG).expect("a reply")
    }

    /// The pipe only ends when the driver process has ended.
    fn gone(&self) -> bool {
        self.replies.recv_timeout(LONG) == Err(mpsc::RecvTimeoutError::Disconnected)
    }

    fn code(&mut self) -> Option<i32> {
        let end = Instant::now() + LONG;
        while Instant::now() < end {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_driver_ends_with_its_pipe_and_says_nothing_else() {
    let mut driver = Raw::start(DRIVER);
    let hello = driver.hello();
    assert_eq!(hello["result"]["platform"], "windows");
    let mut permits = Permits {
        global_input: false,
        pixels_only: false,
    };
    assert_eq!(hello["result"]["capabilities"], json!(capabilities(permits)));
    permits.pixels_only = true;
    assert_ne!(hello["result"]["capabilities"], json!(capabilities(permits)));
    drop(driver.child.stdin.take());
    assert!(driver.gone());
    assert_eq!(driver.code(), Some(0));
    let mut errors = String::new();
    let mut stream = driver.child.stderr.take().unwrap();
    stream.read_to_string(&mut errors).unwrap();
    assert_eq!(errors, "");
}

#[test]
fn a_broken_line_ends_the_driver_without_an_answer() {
    let mut driver = Raw::start(DRIVER);
    driver.hello();
    let input = driver.child.stdin.as_mut().unwrap();
    input.write_all(b"{\"version\":6,\"version\":6}\n").unwrap();
    assert!(driver.gone());
    assert_eq!(driver.code(), Some(0));
}

#[test]
fn the_driver_ends_with_the_app_even_if_the_pipe_stays_open() {
    let mut app = Raw::start(PARENT);
    assert_eq!(app.hello()["result"]["platform"], "windows");
    app.child.kill().unwrap();
    // Our end of its input is still open.
    assert!(app.gone());
    assert!(app.child.stdin.is_some());
}

#[test]
fn a_start_by_hand_or_with_another_argument_does_nothing() {
    let start = |arguments: &[&str], input: Stdio, output: Stdio| {
        Command::new(std::env::current_exe().unwrap())
            .args(arguments)
            .creation_flags(0x0800_0000)
            .stdin(input)
            .stdout(output)
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .code()
    };
    let refused = Some(REFUSED);
    assert_eq!(start(&[DRIVER, "x"], Stdio::piped(), Stdio::piped()), refused);
    assert_eq!(start(&[DRIVER], Stdio::null(), Stdio::piped()), refused);
    assert_eq!(start(&[DRIVER], Stdio::piped(), Stdio::null()), refused);
    assert_eq!(start(&[stream::MODE], Stdio::piped(), Stdio::piped()), refused);
}
