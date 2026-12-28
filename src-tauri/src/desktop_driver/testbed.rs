//! What the tests with real windows and the real driver process share: a
//! program with one window that says what it got, a picture of that window
//! where the system has none, and turns at the one display.
use super::{directory::system::Hwnd, wire};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Mutex,
    },
    time::Duration,
};
use windows_sys::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM},
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
        },
        UI::{
            Input::KeyboardAndMouse::{GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetPropW, PeekMessageW,
                PostQuitMessage, RegisterClassW, SetForegroundWindow, SetPropW, SetWindowPos, SetWindowTextW,
                ShowWindow, TranslateMessage, CS_DBLCLKS, MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
                SW_SHOW, SW_SHOWNOACTIVATE, WM_CANCELMODE, WM_DESTROY, WM_KEYFIRST, WM_KEYLAST, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP, WNDCLASSW, WS_CHILD,
                WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
            },
        },
    },
};

/// Real input goes to whatever is in front. Only on the virtual display of
/// Wine is that never a person's window.
pub(crate) fn wine() -> bool {
    // SAFETY: two fixed names. The library is always loaded and the function
    // is only looked for, never called.
    unsafe { GetProcAddress(GetModuleHandleW(w!("ntdll.dll")), c"wine_get_version".as_ptr().cast()).is_some() }
}

/// Only one test at a time may use the display. The next one would open its
/// window over this one and get its input.
pub(crate) struct Alone(OwnedHandle);

impl Alone {
    pub(crate) fn wait() -> Self {
        // SAFETY: a fixed name. The new handle is owned here.
        let mutex = unsafe { OwnedHandle::from_raw_handle(CreateMutexW(null(), 0, w!("Local\\VayunInputTest"))) };
        // SAFETY: an owned handle.
        let waited = unsafe { WaitForSingleObject(mutex.as_raw_handle(), 300_000) };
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

/// A stream of painted pictures, as the first argument of this program.
pub(crate) use super::stream::win32::tests::PAINTED as STREAM;

/// A window with this property gets a painted picture, see `capture/painted.rs`.
pub(super) const PICTURE: PCWSTR = w!("VayunTestPicture");

/// From here on the number is a turn in a game: a flat picture with one block.
/// A press on the block moves it to the next of its places.
pub(super) const GAME: usize = 1000;
/// A picture of the game without its block.
pub(crate) const OVER: usize = 9999;
const PLACES: [[i32; 2]; 3] = [[110, 80], [260, 110], [160, 210]];
pub(crate) const BLOCK: i32 = 40;

/// The colour of one pixel in the game, if this is one.
pub(super) fn game(turn: usize, x: i32, y: i32) -> Option<[u8; 3]> {
    let [left, top] = place_of(turn.checked_sub(GAME)?);
    let on = turn != OVER && (left..left + BLOCK).contains(&x) && (top..top + BLOCK).contains(&y);
    Some(if on { [47, 107, 255] } else { [200; 3] })
}

/// Where the block lies in this turn, counted from zero.
pub(crate) fn place_of(turn: usize) -> [i32; 2] {
    PLACES[turn % PLACES.len()]
}

/// Where the window of the role `app` is, and how large.
pub(crate) const AT: [i32; 2] = [200, 160];
pub(crate) const SIZE: [i32; 2] = [400, 300];

const TARGET: &str = "--driver-test-target";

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
/// Whether the window takes the mouse with a press, as a button does. Wine
/// moves the mouse when a window gives it back, and that counts as input.
static HOLDS: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn record(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = (lparam as i16, (lparam >> 16) as i16);
    // SAFETY: calls with plain values about the window that got the message.
    unsafe {
        let line = if message == WM_CANCELMODE || (WM_MOUSEMOVE..=WM_MOUSEHWHEEL).contains(&message) {
            let held = [1, 2].map(|key| u8::from(GetKeyState(key) < 0));
            Some(format!(
                "{message:#x} {:#x} {x},{y} {}{}",
                wparam as u32, held[0], held[1]
            ))
        } else {
            (WM_KEYFIRST..=WM_KEYLAST)
                .contains(&message)
                .then(|| format!("{message:#x} {wparam:#x}"))
        };
        SEEN.lock().unwrap().extend(line);
        let turn = GetPropW(window, PICTURE).addr();
        if message == WM_LBUTTONDOWN && game(turn, x.into(), y.into()) == Some([47, 107, 255]) {
            SetPropW(window, PICTURE, std::ptr::without_provenance_mut(turn + 1));
        }
        match message {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN if HOLDS.load(Ordering::Relaxed) => drop(SetCapture(window)),
            WM_LBUTTONUP | WM_RBUTTONUP if HOLDS.load(Ordering::Relaxed) => drop(ReleaseCapture()),
            WM_DESTROY => PostQuitMessage(0),
            _ => {}
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

/// One window. `whole` and `child` are small and never activated, the second
/// one has a control. `front` is off the screen and comes to the front, `cover`
/// does so over a part of the window of `app`, which is as large as the one of
/// a real program and can be in front or not.
fn open(title: &[u16], role: &str) -> HWND {
    HOLDS.store(role != "app", Ordering::Relaxed);
    let class = w!("VayunTestTarget");
    // SAFETY: static names, a title that ends with a zero and outlives the
    // calls, a static procedure with the required signature.
    unsafe {
        let instance = GetModuleHandleW(null());
        RegisterClassW(&WNDCLASSW {
            style: if role == "app" { CS_DBLCLKS } else { 0 },
            lpfnWndProc: Some(record),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        });
        let make = |extended, style, area: [i32; 4], parent| {
            let [x, y, width, height] = area;
            let (title, menu) = (title.as_ptr(), null_mut());
            CreateWindowExW(
                extended,
                class,
                title,
                style,
                x,
                y,
                width,
                height,
                parent,
                menu,
                instance,
                null(),
            )
        };
        let quiet = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let (extended, area) = match role {
            "front" => (0, [-4000, -4000, 120, 80]),
            "cover" => (0, [AT[0] + 40, AT[1] + 30, 120, 90]),
            "app" => (0, [AT[0], AT[1], SIZE[0], SIZE[1]]),
            _ => (quiet, [40, 60, 120, 80]),
        };
        let window = make(extended, WS_POPUP, area, null_mut());
        if role == "child" {
            make(0, WS_CHILD | WS_VISIBLE, [10, 10, 100, 60], window);
        }
        if extended == 0 {
            ShowWindow(window, SW_SHOW);
            SetForegroundWindow(window);
        } else {
            ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        window
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Does one thing and says how it went.
fn obey(window: HWND, line: &str) -> String {
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    let numbers: Vec<i32> = rest.split(',').filter_map(|number| number.parse().ok()).collect();
    // SAFETY: the window of this thread and plain values. The title ends with
    // a zero and outlives its call.
    unsafe {
        match verb {
            "seen" => return std::mem::take(&mut *SEEN.lock().unwrap()).join(";"),
            "capture" => return GetCapture().addr().to_string(),
            "front" => {
                SetForegroundWindow(window);
                SetFocus(window);
                return u8::from(GetForegroundWindow() == window).to_string();
            }
            "hold" => i32::from(HOLDS.swap(true, Ordering::Relaxed)),
            "title" => SetWindowTextW(window, wide(rest).as_ptr()),
            "picture" => SetPropW(
                window,
                PICTURE,
                std::ptr::without_provenance_mut(numbers.first().map_or(0, |seed| *seed as usize)),
            ),
            "move" => {
                let same = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                match numbers[..] {
                    [x, y] => SetWindowPos(window, null_mut(), x, y, 0, 0, same),
                    _ => 0,
                }
            }
            _ => 0,
        }
        .to_string()
    }
}

fn play(title: &str, role: &str) {
    let window = open(&wide(title), role);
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
            Ok(line) => println!("{}", obey(window, &line)),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        let mut message = MSG::default();
        // SAFETY: a valid, exclusive buffer, filled before it is dispatched.
        unsafe {
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

/// The program that plays the target, as its own process.
pub(crate) struct Program {
    child: Child,
    answers: BufReader<ChildStdout>,
    /// Our own copy of the program, if it needed another name.
    copy: Option<PathBuf>,
    pub(super) hwnd: Hwnd,
    pub(crate) title: String,
    /// The program's name as the driver shows it.
    pub(crate) app: String,
}

impl Program {
    pub(crate) fn start(role: &str) -> Self {
        Self::run(std::env::current_exe().unwrap(), None, role)
    }

    /// The same with a name nobody else has, so that it can be asked for.
    pub(crate) fn named(role: &str) -> Self {
        let own = std::env::current_exe().unwrap();
        let name = wire::token("driver-test").unwrap().replace(':', "-");
        let exe = own.with_file_name(format!("{name}.exe"));
        // A hard link will not do: Wine then reports the first name.
        std::fs::copy(&own, &exe).unwrap();
        Self::run(exe.clone(), Some(exe), role)
    }

    fn run(exe: PathBuf, copy: Option<PathBuf>, role: &str) -> Self {
        let title = wire::token("target").unwrap();
        let mut process = Command::new(&exe)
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
            copy,
            hwnd: Hwnd(0),
            title,
            app: exe.file_stem().unwrap().to_str().unwrap().to_owned(),
        };
        program.hwnd = Hwnd(program.answer().parse().unwrap());
        program
    }

    fn answer(&mut self) -> String {
        let mut line = String::new();
        self.answers.read_line(&mut line).unwrap();
        line.trim().to_owned()
    }

    /// `seen` gives everything it got since the last time and `capture` says who
    /// holds its mouse. `front`, `hold`, `title X`, `move X,Y` and `picture N` do
    /// that.
    pub(crate) fn ask(&mut self, what: &str) -> String {
        writeln!(self.child.stdin.as_mut().unwrap(), "{what}").unwrap();
        self.answer()
    }

    /// Without moves that the test's own display may add.
    pub(crate) fn seen(&mut self) -> Vec<String> {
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
        if let Some(copy) = &self.copy {
            let _ = std::fs::remove_file(copy);
        }
    }
}
