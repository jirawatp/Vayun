//! Win32 interlocks and a single move-only input for MCP point. The driver
//! owns capture, pointer gestures and foreground keyboard input. The
//! opt-in background editor never activates a window or sends global keys.
mod background;
pub(super) use background::{BackgroundWindow, Editor, Receiver};

use super::{
    check_cancel,
    protocol::{normalized_pointer, Image, STALE},
    Result,
};
use std::{
    mem::size_of,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HWND as DwmWindow,
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND, POINT, RECT},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid, TokenIntegrityLevel,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    },
    System::{
        SystemInformation::GetTickCount,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetLastInputInfo, IsWindowEnabled, SendInput, INPUT, INPUT_0, INPUT_MOUSE, LASTINPUTINFO,
            MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT,
        },
        WindowsAndMessaging::{
            GetAncestor, GetClassNameW, GetClipCursor, GetForegroundWindow, GetGUIThreadInfo, GetPhysicalCursorPos,
            GetSystemMetrics, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
            IsIconic, IsWindowVisible, WindowFromPhysicalPoint, ES_PASSWORD, ES_READONLY, GA_ROOT, GUITHREADINFO,
            GWL_STYLE, GW_HWNDPREV, SM_CXDRAG, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYDRAG, SM_CYSCREEN,
            SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        },
    },
};

const BUSY: &str = "Manual input detected or input state unavailable. Read the foreground window again.";
const OBSCURED: &str = "Show one unobscured foreground window before reading it.";
const ACCESS: &str = "Input cannot verify the target's Windows integrity level or the target is elevated.";
const FOCUS: &str = "Focus the requested native control and read it again before keyboard input.";
const MOVEMENT_UNKNOWN: &str = "Pointer movement could not be confirmed. Inspect the window before continuing.";

// Apply the same integrity boundary as the driver's NativeInputAccess.
// A missing identity denies input. Never request elevation or UIAccess.
fn integrity(handle: HANDLE) -> Result<u32> {
    let mut token = std::ptr::null_mut();
    let mut bytes = [0usize; 64];
    let mut count = 0;
    // SAFETY: the handle is live and query-only. The token is owned here.
    // Windows returns a TOKEN_MANDATORY_LABEL followed by its SID in the
    // caller's pointer-aligned buffer. Read only after a successful query.
    unsafe {
        if OpenProcessToken(handle, TOKEN_QUERY, &mut token) == 0 || token.is_null() {
            return Err(ACCESS);
        }
        let _token = OwnedHandle::from_raw_handle(token);
        if GetTokenInformation(
            token,
            TokenIntegrityLevel,
            bytes.as_mut_ptr().cast(),
            std::mem::size_of_val(&bytes) as u32,
            &mut count,
        ) == 0
            || count < size_of::<TOKEN_MANDATORY_LABEL>() as u32
        {
            return Err(ACCESS);
        }
        let sid = (*bytes.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        if sid.is_null() || IsValidSid(sid) == 0 {
            return Err(ACCESS);
        }
        let n = *GetSidSubAuthorityCount(sid).as_ref().ok_or(ACCESS)?;
        let index = u32::from(n.checked_sub(1).ok_or(ACCESS)?);
        GetSidSubAuthority(sid, index).as_ref().copied().ok_or(ACCESS)
    }
}

fn check_integrity(pid: u32) -> Result<()> {
    // SAFETY: OpenProcess grants only query access. Own and close the
    // returned handle. GetCurrentProcess returns a borrowed pseudo-handle.
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if raw.is_null() {
            return Err(ACCESS);
        }
        let _process = OwnedHandle::from_raw_handle(raw);
        if integrity(raw)? > integrity(GetCurrentProcess())? {
            return Err(ACCESS);
        }
    }
    Ok(())
}

fn desktop_bounds() -> Result<[i32; 4]> {
    const CLIPPED: &str = "Pointer movement is blocked while the cursor is confined.";
    let mut clip = RECT::default();
    // SAFETY: the metric queries take value arguments. GetClipCursor writes
    // one caller-owned RECT. Never change or disable a cursor restriction.
    unsafe {
        if GetClipCursor(&mut clip) == 0 {
            return Err(CLIPPED);
        }
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let right = left.checked_add(GetSystemMetrics(SM_CXVIRTUALSCREEN)).ok_or(CLIPPED)?;
        let bottom = top.checked_add(GetSystemMetrics(SM_CYVIRTUALSCREEN)).ok_or(CLIPPED)?;
        if [clip.left, clip.top, clip.right, clip.bottom] != [left, top, right, bottom] {
            return Err(CLIPPED);
        }
        Ok([left, top, right, bottom])
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Foreground {
    hwnd: usize,
    pid: u32,
    focus: usize,
    rect: [i32; 4],
    frame: [i32; 4],
    pub(super) app: String,
    pub(super) title: String,
}

fn process_name(pid: u32) -> Result<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: query-only process handle, closed on all paths. The UTF-16
    // buffer lives through the call and len is its capacity in code units.
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if raw.is_null() {
            return Err("The foreground process identity is unavailable.");
        }
        let _process = OwnedHandle::from_raw_handle(raw);
        if QueryFullProcessImageNameW(raw, 0, buf.as_mut_ptr(), &mut len) == 0 {
            return Err("The foreground executable name is unavailable.");
        }
    }
    let path = String::from_utf16(buf.get(..len as usize).ok_or(STALE)?).map_err(|_| STALE)?;
    let stem = Path::new(&path).file_stem().and_then(|s| s.to_str()).ok_or(STALE)?;
    if stem.is_empty() || stem.chars().any(char::is_control) {
        return Err(STALE);
    }
    Ok(stem.to_owned())
}

fn bounds(hwnd: HWND) -> Result<[i32; 4]> {
    let mut rect = RECT::default();
    // SAFETY: the API checks the HWND and fills one caller-owned RECT.
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return Err(OBSCURED);
    }
    Ok([rect.left, rect.top, rect.right, rect.bottom])
}

fn frame(hwnd: HWND) -> Result<[i32; 4]> {
    let mut rect = RECT::default();
    // SAFETY: DWMWA_EXTENDED_FRAME_BOUNDS returns one RECT of exactly this size.
    unsafe {
        DwmGetWindowAttribute(
            DwmWindow(hwnd),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            std::ptr::from_mut(&mut rect).cast(),
            size_of::<RECT>() as u32,
        )
        .map_err(|_| "The desktop compositor could not verify the window's physical bounds.")?;
    }
    Ok([rect.left, rect.top, rect.right, rect.bottom])
}

/// The size of the main screen, whose top left corner is the origin.
pub(super) fn main_screen() -> [i32; 2] {
    // SAFETY: both queries take a value and return one.
    unsafe { [GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)] }
}

fn uncloaked(hwnd: HWND) -> Result<bool> {
    let mut flags = 0u32;
    // SAFETY: DWMWA_CLOAKED returns one DWORD.
    unsafe {
        DwmGetWindowAttribute(
            DwmWindow(hwnd),
            DWMWA_CLOAKED,
            std::ptr::from_mut(&mut flags).cast(),
            size_of::<u32>() as u32,
        )
        .map_err(|_| "The desktop compositor could not verify window visibility.")?;
    }
    Ok(flags == 0)
}

fn unobscured(hwnd: HWND, [l, t, r, b]: [i32; 4]) -> Result<()> {
    if r <= l || b <= t || !uncloaked(hwnd)? {
        return Err(OBSCURED);
    }
    let mut above = hwnd;
    // Bound enumeration if z-order keeps changing. Even a topmost popup
    // owned by this same process can intercept a click.
    for _ in 0..256 {
        // SAFETY: these are borrowed window identifiers, never dereferenced.
        unsafe {
            above = GetWindow(above, GW_HWNDPREV);
            if above.is_null() {
                return Ok(());
            }
            if IsWindowVisible(above) == 0 || IsIconic(above) != 0 {
                continue;
            }
        }
        let [x, y, right, bottom] = bounds(above)?;
        if x < r && y < b && right > l && bottom > t && uncloaked(above)? {
            return Err("A higher window overlaps the foreground window. Uncover it before reading.");
        }
    }
    Err(OBSCURED)
}

impl Foreground {
    // A bar approval can reach the worker one event before the UI
    // relinquishes focus. Never activate a window or wait for a third app.
    pub(super) fn overlay_active() -> bool {
        let mut pid = 0;
        // SAFETY: only read the foreground owner. No handle is retained.
        unsafe {
            let window = GetForegroundWindow();
            !window.is_null() && GetWindowThreadProcessId(window, &mut pid) != 0 && pid == std::process::id()
        }
    }

    pub(super) fn get() -> Result<Self> {
        let mut pid = 0;
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut buf = [0u16; 4096];
        // SAFETY: Win32 validates the borrowed handles. Each output pointer
        // refers to a local of the declared type and sufficient length.
        let (hwnd, length) = unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() || IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
                return Err(OBSCURED);
            }
            let thread = GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == std::process::id() {
                return Err("Vayun has focus. Return to the target window before requesting a read.");
            }
            if thread == 0 || pid == 0 || GetGUIThreadInfo(thread, &mut gui) == 0 || gui.hwndActive != hwnd {
                return Err("The active Windows input queue does not confirm the foreground window.");
            }
            if !gui.hwndCapture.is_null() || !gui.hwndMoveSize.is_null() || !gui.hwndMenuOwner.is_null() {
                return Err(BUSY);
            }
            let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if !(1..4095).contains(&len) {
                return Err("The foreground window has no usable native title.");
            }
            (hwnd, len as usize)
        };
        let title = String::from_utf16(&buf[..length]).map_err(|_| STALE)?;
        // Optional extra constraint for isolated Windows runs. A focus switch
        // must never permit even a read of a different foreground application.
        if let Some(only) = std::env::var_os("VAYUN_FOREGROUND_PID") {
            if only.to_str().and_then(|id| id.parse::<u32>().ok()) != Some(pid) {
                return Err("The foreground process changed. No access to this window.");
            }
        }
        let app = process_name(pid)?;
        let rect = bounds(hwnd)?;
        let frame = frame(hwnd)?;
        unobscured(hwnd, frame)?;
        // SAFETY: only compare window identifiers.
        if unsafe { GetForegroundWindow() } != hwnd {
            return Err(STALE);
        }
        Ok(Self {
            hwnd: hwnd as usize,
            pid,
            focus: gui.hwndFocus as usize,
            rect,
            frame,
            title,
            app,
        })
    }

    // A plan can change focus between observations. An individual input
    // must still match the entire original snapshot in check() below.
    pub(super) fn same_document(&self, other: &Self) -> bool {
        self.hwnd == other.hwnd
            && self.pid == other.pid
            && self.app == other.app
            && self.title == other.title
            && self.rect == other.rect
            && self.frame == other.frame
    }

    pub(super) fn check(&self) -> Result<()> {
        if &Self::get()? != self {
            return Err("Foreground window identity, focus or geometry changed during the operation.");
        }
        Ok(())
    }

    /// For a circle drawn over the window, not for input: the same window is in
    /// front, where it was, and nothing of another program covers the point.
    /// Vayun's own circle does, and lets every click through.
    pub(super) fn stands(&self, at: [i32; 2]) -> bool {
        let hwnd = self.hwnd as HWND;
        let (mut pid, mut above) = (0, 0);
        // SAFETY: borrowed window identifiers that may no longer exist. Each
        // query checks them, and the outputs are locals of the right type.
        let same = unsafe {
            let hit = WindowFromPhysicalPoint(POINT { x: at[0], y: at[1] });
            GetForegroundWindow() == hwnd
                && IsIconic(hwnd) == 0
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == self.pid
                && !hit.is_null()
                && (GetAncestor(hit, GA_ROOT) == hwnd
                    || (GetWindowThreadProcessId(hit, &mut above) != 0 && above == std::process::id()))
        };
        if !same || bounds(hwnd) != Ok(self.rect) {
            return false;
        }
        // Another page or document in the same window has another title.
        let mut buf = [0u16; 4096];
        // SAFETY: the buffer is a local, and its size is passed with it.
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        let title = usize::try_from(len).ok().and_then(|len| buf.get(..len));
        title.is_some_and(|title| String::from_utf16_lossy(title) == self.title)
    }

    pub(super) fn check_geometry(&self, image: &Image) -> Result<()> {
        let [x, y, width, height] = image.rect;
        let rect = [
            x,
            y,
            x.checked_add(width).ok_or(STALE)?,
            y.checked_add(height).ok_or(STALE)?,
        ];
        if self.rect != rect && self.frame != rect {
            return Err("Capture coordinates do not match the foreground window or compositor frame.");
        }
        Ok(())
    }
}

fn input_tick() -> Result<u32> {
    let mut input = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: LASTINPUTINFO reports its full size. The key-state query takes
    // virtual-key integers; reject held mouse buttons, Ctrl/Shift/Alt/Win.
    unsafe {
        if GetLastInputInfo(&mut input) == 0
            || [1, 2, 4, 5, 6, 16, 17, 18, 91, 92]
                .iter()
                .any(|k| GetAsyncKeyState(*k) < 0)
        {
            return Err(BUSY);
        }
    }
    Ok(input.dwTime)
}

// OCR provides a position, not a keyboard recipient. Only a distinct native
// child control already holding focus can establish that correspondence.
fn supported_control(class: &str, style: i32, typing: bool) -> bool {
    if style == 0 {
        return false;
    }
    match class {
        "edit" | "richedit" | "richedit20a" | "richedit20w" | "richedit50w" => style & (ES_PASSWORD | ES_READONLY) == 0,
        "button" | "combobox" | "listbox" => !typing,
        _ => false,
    }
}

fn check_control(focus: HWND, root: usize, [x, y]: [i32; 2], typing: bool) -> Result<()> {
    let mut name = [0u16; 64];
    // SAFETY: read only the focused HWND's class/style. No control messages,
    // content retrieval, tree traversal, focus changes or implicit clicks.
    let (len, style) = unsafe {
        if focus as usize == root || WindowFromPhysicalPoint(POINT { x, y }) != focus {
            return Err(FOCUS);
        }
        (
            GetClassNameW(focus, name.as_mut_ptr(), name.len() as i32),
            GetWindowLongW(focus, GWL_STYLE),
        )
    };
    let class = String::from_utf16(name.get(..len as usize).ok_or(FOCUS)?).map_err(|_| FOCUS)?;
    if !supported_control(&class.to_ascii_lowercase(), style, typing) {
        return Err(FOCUS);
    }
    Ok(())
}

fn cursor() -> Result<[i32; 2]> {
    let mut p = POINT::default();
    // SAFETY: GetPhysicalCursorPos writes one caller-owned point.
    if unsafe { GetPhysicalCursorPos(&mut p) } == 0 {
        return Err(BUSY);
    }
    Ok([p.x, p.y])
}

// Global protocol 6 scroll and drag use physical pixels. Keep the exact
// NativePointer.GesturePlan samples so a move off the requested path can
// cancel the in-flight gesture via the driver's paired-release path.
#[derive(Clone, Copy)]
pub(super) struct Motion {
    hwnd: usize,
    pid: u32,
    rect: [i32; 4],
    frame: [i32; 4],
    screen: [i32; 4],
    initial: [i32; 2],
    start: [i32; 2],
    end: [i32; 2],
    progress: Option<usize>,
}

impl Motion {
    fn new(window: &Foreground, start: [i32; 2], end: [i32; 2]) -> Result<Self> {
        Ok(Self {
            hwnd: window.hwnd,
            pid: window.pid,
            rect: window.rect,
            frame: window.frame,
            screen: desktop_bounds()?,
            initial: cursor()?,
            start,
            end,
            progress: None,
        })
    }

    fn samples(&self) -> impl Iterator<Item = [i32; 2]> {
        let (from, to) = (self.start, self.end);
        let steps = if from == to { 0 } else { 24 };
        (0..=steps).map(move |i| {
            std::array::from_fn(|k| {
                let distance = f64::from(to[k]) - f64::from(from[k]);
                (f64::from(from[k]) + (distance * f64::from(i) / 24.0).round_ties_even()) as i32
            })
        })
    }

    fn check_route(&self) -> Result<()> {
        if self.screen != desktop_bounds()? || cursor()? != self.initial {
            return Err(BUSY);
        }
        for [x, y] in self.samples() {
            normalized_pointer([x, y], self.screen)?;
            let mut pid = 0;
            // SAFETY: borrow only window identifiers at the approved points.
            // Exclude holes, owned popups, foreign child windows and disabled controls.
            unsafe {
                let hit = WindowFromPhysicalPoint(POINT { x, y });
                if hit.is_null()
                    || IsWindowEnabled(hit) == 0
                    || GetAncestor(hit, GA_ROOT) as usize != self.hwnd
                    || GetWindowThreadProcessId(hit, &mut pid) == 0
                    || pid != self.pid
                {
                    return Err(STALE);
                }
            }
        }
        Ok(())
    }

    fn observe(&mut self, position: [i32; 2]) -> Result<()> {
        if self.progress.is_none() && position == self.initial {
            return Ok(());
        }
        let index = self
            .samples()
            .enumerate()
            .skip(self.progress.unwrap_or(0))
            .find_map(|(i, pixel)| (pixel == position).then_some(i))
            .ok_or(BUSY)?;
        self.progress = Some(index);
        Ok(())
    }

    pub(super) fn check_progress(&mut self, done: bool) -> Result<()> {
        let hwnd = self.hwnd as HWND;
        let mut pid = 0;
        // SAFETY: the original HWND may cease to exist. Fail closed on
        // identity, geometry or focus loss, even if the pointer stayed put.
        unsafe {
            if GetForegroundWindow() != hwnd
                || GetWindowThreadProcessId(hwnd, &mut pid) == 0
                || pid != self.pid
                || bounds(hwnd)? != self.rect
                || desktop_bounds()? != self.screen
                || [2, 4, 5, 6, 16, 17, 18, 91, 92]
                    .iter()
                    .any(|k| GetAsyncKeyState(*k) < 0)
                || (self.start == self.end && GetAsyncKeyState(1) < 0)
            {
                return Err(BUSY);
            }
        }
        unobscured(hwnd, self.frame)?;
        let position = cursor()?;
        if done && position != self.end {
            return Err(BUSY);
        }
        self.observe(position)
    }
}

#[derive(Clone)]
pub(super) struct Guard {
    pub(super) window: Foreground,
    captured: Instant,
    tick: u32,
    point: Option<[i32; 2]>,
    focus_target: Option<[i32; 2]>,
    typing: bool,
    pub(super) motion: Option<Motion>,
}

impl Guard {
    pub(super) fn arm(window: Foreground, captured: Instant, cancel: &AtomicBool) -> Result<Self> {
        let tick = input_tick()?;
        window.check()?;
        check_integrity(window.pid)?;
        let start = Instant::now();
        // SAFETY: GetTickCount is a value-only query. LASTINPUTINFO uses
        // the same wrapping counter; never assume a future sample is idle.
        while unsafe { GetTickCount() }.wrapping_sub(tick) < 400 {
            check_cancel(cancel)?;
            if start.elapsed() > Duration::from_millis(600) || input_tick()? != tick {
                return Err(BUSY);
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let guard = Self {
            window,
            captured,
            tick,
            point: None,
            focus_target: None,
            typing: false,
            motion: None,
        };
        guard.check_window()?;
        Ok(guard)
    }

    pub(super) fn with_point(mut self, point: Option<[i32; 2]>) -> Self {
        self.point = point;
        self
    }

    pub(super) fn with_focus_target(mut self, point: Option<[i32; 2]>) -> Self {
        self.focus_target = point;
        self
    }

    pub(super) fn bind_intent(&mut self, intent: &serde_json::Value) -> Result<()> {
        let kind = intent["kind"].as_str().ok_or(STALE)?;
        self.typing = kind == "insert";
        if self.focus_target.is_some() && (!matches!(kind, "key" | "insert") || self.point.is_some()) {
            return Err(FOCUS);
        }
        if matches!(kind, "scroll" | "drag") {
            let p = &intent["parameters"];
            let number = |key: &str| p[key].as_i64().and_then(|n| i32::try_from(n).ok()).ok_or(STALE);
            let (start, end) = if kind == "drag" {
                let from = [number("fromX")?, number("fromY")?];
                let to = [number("toX")?, number("toY")?];
                // SAFETY: read the current Win32 drag threshold. A smaller
                // displacement could become an unintended ordinary click.
                let (dx, dy) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
                if dx <= 0 || dy <= 0 || (from[0].abs_diff(to[0]) <= dx as u32 && from[1].abs_diff(to[1]) <= dy as u32)
                {
                    return Err("The requested movement is too small for a safe drag.");
                }
                (from, to)
            } else {
                let at = [number("x")?, number("y")?];
                (at, at)
            };
            if self.point != Some(start) {
                return Err(STALE);
            }
            self.motion = Some(Motion::new(&self.window, start, end)?);
        }
        Ok(())
    }

    pub(super) fn check_window(&self) -> Result<()> {
        self.window.check()?;
        Image::fresh(self.captured)?;
        if input_tick()? != self.tick {
            return Err(BUSY);
        }
        Ok(())
    }

    pub(super) fn check(&self) -> Result<()> {
        self.check_window()?;
        let mut pid = 0;
        // SAFETY: WindowFromPhysicalPoint and GetAncestor take value arguments;
        // the PID output is a writable u32. Never re-focus another window.
        unsafe {
            let recipient = if let Some([x, y]) = self.point {
                WindowFromPhysicalPoint(POINT { x, y })
            } else {
                self.window.focus as HWND
            };
            if recipient.is_null()
                || IsWindowEnabled(recipient) == 0
                || GetAncestor(recipient, GA_ROOT) as usize != self.window.hwnd
                || GetWindowThreadProcessId(recipient, &mut pid) == 0
                || pid != self.window.pid
            {
                return Err("The input recipient is unavailable or outside the approved window.");
            }
            if let Some(target) = self.focus_target {
                check_control(recipient, self.window.hwnd, target, self.typing)?;
            }
        }
        if let Some(motion) = &self.motion {
            motion.check_route()?;
        }
        if input_tick()? != self.tick {
            return Err(BUSY);
        }
        Ok(())
    }

    pub(super) fn move_pointer(self, cancel: &AtomicBool) -> Result<()> {
        check_cancel(cancel)?;
        let [x, y] = self.point.ok_or(STALE)?;
        let bounds = desktop_bounds()?;
        let [dx, dy] = normalized_pointer([x, y], bounds)?;
        let event = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    ..Default::default()
                },
            },
        };
        self.check()?;
        if desktop_bounds()? != bounds || input_tick()? != self.tick {
            return Err(BUSY);
        }
        check_cancel(cancel)?;
        let mut actual = POINT::default();
        // SAFETY: send precisely one move-only INPUT with normal UIPI
        // enforcement. No button/key flags, drag or automatic retry.
        unsafe {
            if SendInput(1, &event, size_of::<INPUT>() as i32) != 1
                || GetPhysicalCursorPos(&mut actual) == 0
                || [actual.x, actual.y] != [x, y]
                || GetForegroundWindow() as usize != self.window.hwnd
            {
                return Err(MOVEMENT_UNKNOWN);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_can_change_focus_but_must_stay_in_the_same_document() {
        let before = Foreground {
            hwnd: 1,
            pid: 2,
            focus: 3,
            rect: [0, 0, 100, 100],
            frame: [0, 0, 100, 100],
            app: "Edit".into(),
            title: "Document".into(),
        };
        let mut after = before.clone();
        after.focus = 4;
        assert!(before.same_document(&after));
        assert!(before != after);
        after.title = "Other".into();
        assert!(!before.same_document(&after));
        after.title.clone_from(&before.title);
        after.frame[0] = 1;
        assert!(!before.same_document(&after));
    }

    #[test]
    fn ocr_cannot_target_a_canvas_or_a_protected_edit_control_for_typing() {
        let child = 0x4000_0000;
        assert!(supported_control("edit", child, true));
        assert!(supported_control("richedit50w", child, true));
        assert!(supported_control("button", child, false));
        assert!(!supported_control("button", child, true));
        assert!(!supported_control("canvas", child, true));
        for style in [0, child | ES_PASSWORD, child | ES_READONLY] {
            assert!(!supported_control("edit", style, true));
            assert!(!supported_control("edit", style, false));
        }
    }

    #[test]
    fn cursor_samples_must_match_the_drivers_rounded_forward_path() {
        let mut path = Motion {
            hwnd: 1,
            pid: 2,
            rect: [0, 0, 100, 100],
            frame: [0, 0, 100, 100],
            screen: [-100, -100, 100, 100],
            initial: [-1, -1],
            start: [0, 0],
            end: [24, 12],
            progress: None,
        };
        let samples: Vec<_> = path.samples().collect();
        assert_eq!(samples.len(), 25);
        assert_eq!(samples[1], [1, 0]);
        assert_eq!(samples[3], [3, 2]);
        assert_eq!(samples[24], path.end);
        path.observe(path.initial).unwrap();
        path.observe(samples[3]).unwrap();
        assert!(path.observe([4, 3]).is_err());
        assert!(path.observe(samples[2]).is_err());
        assert!(path.observe(path.initial).is_err());
        path.observe(path.end).unwrap();
        path.progress = None;
        path.end = path.start;
        assert_eq!(path.samples().count(), 1);
        path.observe(path.start).unwrap();
        assert!(path.observe([1, 0]).is_err());
    }
}
