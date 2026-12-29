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
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc, LazyLock, Mutex,
    },
};
use windows_sys::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM},
        Graphics::{
            Dwm::DwmFlush,
            Gdi::{
                BeginPaint, EndPaint, FillRect, GetDC, GetPixel, GetStockObject, InvalidateRect, ReleaseDC,
                SetDCBrushColor, SetDIBitsToDevice, UpdateWindow, BITMAPINFO, BITMAPINFOHEADER, DC_BRUSH,
                DIB_RGB_COLORS, PAINTSTRUCT,
            },
        },
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetCapture, GetFocus, GetKeyState, ReleaseCapture, SendInput, SetCapture, SetFocus, INPUT, INPUT_MOUSE,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetMessageW, PostMessageW,
                PostQuitMessage, RegisterClassW, SetForegroundWindow, SetPropW, SetWindowPos, SetWindowTextW,
                ShowWindow, TranslateMessage, CS_DBLCLKS, MSG, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOW,
                SW_SHOWNOACTIVATE, WM_APP, WM_CANCELMODE, WM_DESTROY, WM_GETOBJECT, WM_KEYFIRST, WM_KEYLAST,
                WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP,
                WNDCLASSW, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
            },
        },
    },
};

pub(crate) fn wine() -> bool {
    // SAFETY: two fixed names. The library is always loaded and the function
    // is only looked for, never called.
    unsafe { GetProcAddress(GetModuleHandleW(w!("ntdll.dll")), c"wine_get_version".as_ptr().cast()).is_some() }
}

/// Set by one step of `.github/workflows/windows-desktop.yml` and by nothing
/// else: the tests may take over the desktop they run on.
const SWITCH: &str = "VAYUN_TESTS_USE_THIS_DESKTOP";
const WORD: &str = "hosted-runner";

/// Nobody sits at a runner that GitHub hosts, and it is thrown away after the
/// job. A runner of one's own can be somebody's computer.
fn hosted(variable: impl Fn(&str) -> Option<String>) -> Result<bool, &'static str> {
    let is = |name, value: &str| variable(name).as_deref() == Some(value);
    let runner =
        is("GITHUB_ACTIONS", "true") && is("RUNNER_ENVIRONMENT", "github-hosted") && is("RUNNER_OS", "Windows");
    match variable(SWITCH) {
        None => Ok(false),
        Some(word) if word == WORD && runner => Ok(true),
        Some(_) => Err("VAYUN_TESTS_USE_THIS_DESKTOP is only for the hosted runner of windows-desktop.yml."),
    }
}

static HOSTED: LazyLock<bool> =
    LazyLock::new(|| hosted(|name| std::env::var(name).ok()).unwrap_or_else(|reason| panic!("{reason}")));

/// Whether a test may move the pointer, type and open windows in front. All of
/// it goes to whatever is there, so never where a person works: only on the
/// virtual display of Wine and on a hosted runner whose job asks for it.
pub(crate) fn real_input() -> bool {
    let allowed = wine() || *HOSTED;
    if !allowed {
        println!("SKIPPED: this test uses the real mouse and keyboard, see qa/windows-runtime/rust-driver.md.");
    }
    allowed
}

/// Windows keeps a window back for a while after somebody used another one,
/// except if its own program made the last input. So make one that does
/// nothing. A desktop that is not ours keeps its window in front.
pub(crate) fn to_front(window: HWND) -> bool {
    // SAFETY: a borrowed window number, one complete record and its size.
    unsafe {
        SetForegroundWindow(window);
        if GetForegroundWindow() != window && !wine() && *HOSTED {
            let nothing = INPUT {
                r#type: INPUT_MOUSE,
                ..Default::default()
            };
            SendInput(1, &nothing, size_of::<INPUT>() as i32);
            SetForegroundWindow(window);
        }
        GetForegroundWindow() == window
    }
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

/// The number of the picture that a window shows. In Wine the picture of the
/// window is painted from it, see `capture/painted.rs`.
pub(super) const PICTURE: PCWSTR = w!("VayunTestPicture");

/// From here on the number is a turn in a game: a flat picture with one block.
/// A press on the block moves it to the next of its places.
pub(crate) const GAME: u32 = 1000;
/// A picture of the game without its block.
pub(crate) const OVER: u32 = 9999;
const PLACES: [[u32; 2]; 3] = [[110, 80], [260, 110], [160, 210]];
pub(crate) const BLOCK: u32 = 40;
pub(crate) const LIT: [u8; 3] = [47, 107, 255];

/// The colour of one pixel in the game, if this is one.
pub(super) fn game(turn: u32, x: u32, y: u32) -> Option<[u8; 3]> {
    let [left, top] = place_of(turn.checked_sub(GAME)?);
    let on = turn != OVER && (left..left + BLOCK).contains(&x) && (top..top + BLOCK).contains(&y);
    Some(if on { LIT } else { [200; 3] })
}

/// Whether these are the pixels of the whole game, in any turn.
pub(crate) fn is_game(rgb: &[u8]) -> bool {
    let (pixels, rest) = rgb.as_chunks();
    let known = |pixel: &[u8; 3]| [[200; 3], LIT].contains(pixel);
    rest.is_empty() && pixels.len() as i32 == SIZE[0] * SIZE[1] && pixels.iter().all(known)
}

/// Where the block lies in this turn, counted from zero.
pub(crate) fn place_of(turn: u32) -> [u32; 2] {
    PLACES[turn as usize % PLACES.len()]
}

/// What the picture with this number shows at a place, in red, green, blue.
pub(crate) fn pixel(x: u32, y: u32, number: u32) -> [u8; 3] {
    game(number, x, y).unwrap_or([x as u8, y as u8, number as u8])
}

/// A window with this property gets a tree of elements, see
/// `elements/planted.rs`, and this message for each action on one: its number
/// and the place of the action in `Action::ALL`.
pub(super) const ELEMENTS: PCWSTR = w!("VayunTestElements");
pub(super) const DONE: u32 = WM_APP + 1;

/// Where the window of the role `app` is, and how large.
pub(crate) const AT: [i32; 2] = [200, 160];
pub(crate) const SIZE: [i32; 2] = [400, 300];
/// Where the windows of the roles `content` and `guest` are in it.
const CONTENT: [i32; 4] = [0, 40, 400, 260];
const GUEST: [i32; 4] = [200, 0, 100, 40];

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
/// How often any program asked this window for its accessibility object.
static ASKED: AtomicU32 = AtomicU32::new(0);
/// Whether the window takes the mouse with a press, as a button does. Wine
/// moves the mouse when a window gives it back, and that counts as input.
static HOLDS: AtomicBool = AtomicBool::new(false);
/// The number of the picture the window paints. Zero: none.
static SHOWS: AtomicU32 = AtomicU32::new(0);
/// Where the last mouse message was.
static LAST: AtomicU32 = AtomicU32::new(u32::MAX);
/// Tells the window's thread that a command is waiting.
const COMMAND: u32 = WM_APP;

/// Shows the picture with this number, on the window and in its name.
fn show(window: HWND, number: u32) -> i32 {
    SHOWS.store(number, Ordering::Relaxed);
    // SAFETY: a window of this thread, a static name and a number in place of a pointer.
    unsafe {
        InvalidateRect(window, null(), 0);
        UpdateWindow(window);
        SetPropW(window, PICTURE, std::ptr::without_provenance_mut(number as usize))
    }
}

/// A turn of the game. Two areas, because a window that paints for long takes
/// the next press late.
fn paint_game(window: HWND, turn: u32) {
    let [left, top] = place_of(turn.wrapping_sub(GAME)).map(|side| side as i32);
    let whole = [0, 0, SIZE[0], SIZE[1]];
    let block = [left, top, left + BLOCK as i32, top + BLOCK as i32];
    let mut place = PAINTSTRUCT::default();
    // SAFETY: a window of this thread, complete records and a stock brush.
    unsafe {
        let device = BeginPaint(window, &mut place);
        for [left, top, right, bottom] in [whole, block] {
            let [red, green, blue] = game(turn, left as u32, top as u32).unwrap_or_default();
            SetDCBrushColor(device, u32::from_le_bytes([red, green, blue, 0]));
            let area = RECT {
                left,
                top,
                right,
                bottom,
            };
            FillRect(device, &area, GetStockObject(DC_BRUSH));
        }
        EndPaint(window, &place);
    }
}

/// The picture for a real compositor.
fn paint(window: HWND) {
    let (number, [width, height]) = (SHOWS.load(Ordering::Relaxed), SIZE);
    if game(number, 0, 0).is_some() {
        return paint_game(window, number);
    }
    let row = |y| (0..width as u32).flat_map(move |x| pixel(x, y, number).into_iter().rev().chain([0]));
    let pixels: Vec<u8> = (0..height as u32).flat_map(row).collect();
    let format = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: the first row is the top one.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut place = PAINTSTRUCT::default();
    // SAFETY: a window of this thread. The pixels are as many as the format
    // says and outlive the call.
    unsafe {
        let device = BeginPaint(window, &mut place);
        let (wide, rows) = (width as u32, height as u32);
        SetDIBitsToDevice(
            device,
            0,
            0,
            wide,
            rows,
            0,
            0,
            0,
            rows,
            pixels.as_ptr().cast(),
            &format,
            DIB_RGB_COLORS,
        );
        EndPaint(window, &place);
    }
}

unsafe extern "system" fn record(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = (lparam as i16, (lparam >> 16) as i16);
    // SAFETY: calls with plain values about the window that got the message.
    unsafe {
        if message == WM_GETOBJECT {
            ASKED.fetch_add(1, Ordering::Relaxed);
        }
        let mouse = (WM_MOUSEMOVE..=WM_MOUSEHWHEEL).contains(&message);
        let last = if mouse {
            LAST.swap(lparam as u32, Ordering::Relaxed)
        } else {
            0
        };
        let line = if message == WM_MOUSEMOVE && last == lparam as u32 {
            // Windows also says so when a window under the pointer comes or
            // goes. Nothing moved.
            None
        } else if message == WM_CANCELMODE || mouse {
            let held = [1, 2].map(|key| u8::from(GetKeyState(key) < 0));
            Some(format!(
                "{message:#x} {:#x} {x},{y} {}{}",
                wparam as u32, held[0], held[1]
            ))
        } else if message == DONE {
            Some(format!("element {wparam} {lparam}"))
        } else {
            (WM_KEYFIRST..=WM_KEYLAST)
                .contains(&message)
                .then(|| format!("{message:#x} {wparam:#x}"))
        };
        SEEN.lock().unwrap().extend(line);
        if message == WM_LBUTTONDOWN {
            let turn = SHOWS.load(Ordering::Relaxed);
            let [x, y] = [x, y].map(|side| u32::try_from(side).unwrap_or(u32::MAX));
            if game(turn, x, y) == Some(LIT) {
                show(window, turn + 1);
            }
        }
        match message {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN if HOLDS.load(Ordering::Relaxed) => drop(SetCapture(window)),
            WM_LBUTTONUP | WM_RBUTTONUP if HOLDS.load(Ordering::Relaxed) => drop(ReleaseCapture()),
            WM_DESTROY => PostQuitMessage(0),
            WM_PAINT if SHOWS.load(Ordering::Relaxed) != 0 => {
                paint(window);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

/// One window. `whole` and `child` are small and never activated, the second
/// one has a control. `front` is off the screen and comes to the front, `cover`
/// does so over a part of the window of `app`, which is as large as the one of
/// a real program and can be in front or not. `frame` is the same as the frame
/// of a store app. `content N` is the window of such an app in the window N,
/// and `guest N` one that only has another program.
fn open(title: &[u16], role: &str) -> HWND {
    let (role, parent) = role.split_once(' ').unwrap_or((role, "0"));
    let parent: HWND = std::ptr::without_provenance_mut(parent.parse().unwrap());
    HOLDS.store(
        !matches!(role, "app" | "frame" | "content" | "guest"),
        Ordering::Relaxed,
    );
    let class = match role {
        "frame" => w!("ApplicationFrameWindow"),
        "content" => w!("Windows.UI.Core.CoreWindow"),
        _ => w!("VayunTestTarget"),
    };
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
            "app" | "frame" => (0, [AT[0], AT[1], SIZE[0], SIZE[1]]),
            "content" => (0, CONTENT),
            "guest" => (0, GUEST),
            _ => (quiet, [40, 60, 120, 80]),
        };
        if !parent.is_null() {
            return make(0, WS_CHILD | WS_VISIBLE, area, parent);
        }
        let window = make(extended, WS_POPUP, area, null_mut());
        if role == "child" {
            make(0, WS_CHILD | WS_VISIBLE, [10, 10, 100, 60], window);
        }
        if extended == 0 {
            ShowWindow(window, SW_SHOW);
            to_front(window);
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
            "asked" => return ASKED.load(Ordering::Relaxed).to_string(),
            "front" => {
                let front = to_front(window);
                SetFocus(window);
                return u8::from(front).to_string();
            }
            // Something else in this window, as after a click of the person.
            "focus" => {
                let other = if GetFocus() == window { null_mut() } else { window };
                SetFocus(other);
                i32::from(GetFocus() == other)
            }
            "hold" => i32::from(HOLDS.swap(true, Ordering::Relaxed)),
            "title" => SetWindowTextW(window, wide(rest).as_ptr()),
            "picture" => {
                let named = show(window, numbers.first().map_or(0, |number| *number as u32));
                if wine() {
                    named
                } else {
                    // The next picture of the screen already has it.
                    i32::from(DwmFlush() == 0)
                }
            }
            "pixel" => {
                let device = GetDC(window);
                let [x, y] = [0, 1].map(|at| numbers.get(at).copied().unwrap_or_default());
                let colour = GetPixel(device, x, y);
                ReleaseDC(window, device);
                return format!("{:?}", &colour.to_le_bytes()[..3]);
            }
            "elements" => SetPropW(
                window,
                ELEMENTS,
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
    let address = window.addr();
    std::thread::spawn(move || {
        let wake = || {
            // SAFETY: a window number and no pointers.
            unsafe { PostMessageW(std::ptr::without_provenance_mut(address), COMMAND, 0, 0) };
        };
        for line in BufReader::new(std::io::stdin()).lines().map_while(std::io::Result::ok) {
            if lines.send(line).is_err() {
                return;
            }
            wake();
        }
        drop(lines);
        wake();
    });
    println!("{address}");
    let mut message = MSG::default();
    // It sleeps until there is something: a program that looks only now and
    // then gets several moves of the mouse as one.
    // SAFETY: a valid, exclusive buffer, filled before it is dispatched.
    while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
        if message.message == COMMAND {
            match commands.try_recv() {
                Ok(line) => println!("{}", obey(window, &line)),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
            continue;
        }
        // SAFETY: as above.
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// A drag does not jump: its moves lie on the line between two points, in this
/// order, and there are several. Which ones arrive is only certain in Wine.
/// Windows makes one of two that nobody fetched in between.
pub(crate) fn on_the_way(lines: &[String], start: &str, [from, to]: [[i32; 2]; 2]) {
    let place = |line: &String| {
        let (x, y) = line.strip_prefix(start)?.split(' ').next()?.split_once(',')?;
        Some([x.parse::<i32>().ok()?, y.parse::<i32>().ok()?])
    };
    let moves: Vec<_> = lines.iter().filter_map(place).collect();
    let [width, height] = [to[0] - from[0], to[1] - from[1]];
    // The distance from the line, times its length: a pixel for rounding.
    let straight =
        |[x, y]: &[i32; 2]| ((x - from[0]) * height - (y - from[1]) * width).abs() <= 2 * width.abs().max(height.abs());
    let onward = moves.is_sorted_by_key(|[x, _]| (x - from[0]) * width.signum());
    assert!(moves.len() > 2 && moves.iter().all(straight) && onward, "{lines:?}");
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

    /// The window as a number, for a program that puts its own into it.
    pub(crate) fn number(&self) -> isize {
        self.hwnd.0
    }

    fn answer(&mut self) -> String {
        let mut line = String::new();
        self.answers.read_line(&mut line).unwrap();
        line.trim().to_owned()
    }

    /// `seen` gives everything it got since the last time, `capture` says who
    /// holds its mouse and `asked` how often it was asked for its accessibility
    /// object. `front`, `focus`, `hold`, `title X`, `move X,Y`, `picture N` and
    /// `elements N` do that. `pixel X,Y` is what the window really shows there.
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

#[test]
fn the_desktop_is_only_used_on_a_hosted_runner_that_asks_for_it() {
    let runner = [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("RUNNER_OS", "Windows"),
        (SWITCH, WORD),
    ];
    let ask = |known: &[(&str, &str)]| {
        hosted(|name| {
            let found = known.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        })
    };
    assert_eq!(ask(&runner), Ok(true));
    // Nobody asked: at home, and in every other job.
    assert_eq!(ask(&[]), Ok(false));
    assert_eq!(ask(&runner[..3]), Ok(false));
    // Asked for in the wrong place. The switch alone never does it.
    assert!(ask(&runner[3..]).is_err());
    for (at, other) in [(0, "false"), (1, "self-hosted"), (2, "Linux"), (3, "1"), (3, "")] {
        let mut changed = runner;
        changed[at].1 = other;
        assert!(ask(&changed).is_err(), "{changed:?}");
        let (without, _) = changed.split_at(at);
        let rest = [without, &runner[at + 1..]].concat();
        assert_ne!(ask(&rest), Ok(true));
    }
}

#[test]
fn the_window_shows_the_picture_that_the_tests_expect() {
    if !real_input() {
        return;
    }
    let _alone = Alone::wait();
    let mut app = Program::start("app");
    for number in [7, 8] {
        app.ask(&format!("picture {number}"));
        for [x, y] in [[0, 0], [1, 0], [0, 1], [299, 260], [399, 299]] {
            let shown = app.ask(&format!("pixel {x},{y}"));
            assert_eq!(shown, format!("{:?}", pixel(x, y, number)), "{x},{y}");
        }
    }
}
