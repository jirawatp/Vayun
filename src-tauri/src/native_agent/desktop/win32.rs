//! Win32 interlocks and a single move-only input for MCP point. The driver
//! owns capture, pointer gestures and foreground keyboard input. The
//! opt-in background editor never activates a window or sends global keys.
mod background;
#[cfg(feature = "native-runtime")]
mod screen;
#[cfg(test)]
pub(super) use background::press_for_test;
pub(super) use background::{BackgroundWindow, Editor, Live, Press, Receiver, Windows};

#[cfg(feature = "native-runtime")]
pub(super) use screen::{front, Over, OverGuard};

use super::{
    check_cancel,
    protocol::{normalized_pointer, Image, STALE},
    Result,
};
use crate::{accessibility::Pass, store_app::Content};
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
            IsIconic, IsWindowVisible, SendMessageTimeoutW, WindowFromPhysicalPoint, ES_PASSWORD, ES_READONLY, GA_ROOT,
            GUITHREADINFO, GWL_STYLE, GW_HWNDPREV, SMTO_ABORTIFHUNG, SM_CXDRAG, SM_CXSCREEN, SM_CXVIRTUALSCREEN,
            SM_CYDRAG, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WM_NULL,
        },
    },
};

pub(super) const CHANGED: &str = "Foreground window identity, focus or geometry changed during the operation.";
const BUSY: &str = "Manual input detected or input state unavailable. Read the foreground window again.";
const OBSCURED: &str = super::NO_FRONT;
pub(super) const HIGHER: &str = "A higher window overlaps the foreground window. Uncover it before reading.";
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

pub(crate) fn check_integrity(pid: u32) -> Result<()> {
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
    /// The store app in this window, if it is the frame of one.
    content: Option<Content>,
    focus: usize,
    rect: [i32; 4],
    frame: [i32; 4],
    pub(super) app: String,
    pub(super) title: String,
}

/// Whether a window inside the approved one belongs to it: to the program `own`
/// of that window, or to the store app in it. The driver uses the same rule.
fn part(own: u32, content: Option<Content>, hit: HWND, pid: u32) -> bool {
    pid != 0 && (pid == own || content.is_some_and(|app| app.holds(hit as usize, pid)))
}

/// The driver uses the same rule: both sides compare this name.
pub(crate) fn process_name(pid: u32) -> Result<String> {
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
    let answer = unsafe {
        DwmGetWindowAttribute(
            DwmWindow(hwnd),
            DWMWA_CLOAKED,
            std::ptr::from_mut(&mut flags).cast(),
            size_of::<u32>() as u32,
        )
    };
    // Wine, where the tests run, does not know this attribute and never cloaks
    // a window. Windows always answers.
    #[cfg(test)]
    if answer
        .as_ref()
        .is_err_and(|e| e.code() == windows::Win32::Foundation::E_NOTIMPL)
    {
        return Ok(true);
    }
    answer.map_err(|_| "The desktop compositor could not verify window visibility.")?;
    Ok(flags == 0)
}

/// Only this very process. A helper, a second copy of Vayun or an unknown
/// owner still counts as an overlap.
fn ours(pid: u32) -> bool {
    pid != 0 && pid == std::process::id()
}

fn unobscured(hwnd: HWND, [l, t, r, b]: [i32; 4]) -> Result<()> {
    if r <= l || b <= t || !uncloaked(hwnd)? {
        return Err(OBSCURED);
    }
    let mut above = hwnd;
    // Bound enumeration if z-order keeps changing. Even a topmost popup
    // owned by this same process can intercept a click.
    for _ in 0..256 {
        let mut pid = 0;
        // SAFETY: these are borrowed window identifiers, never dereferenced.
        // The process identifier goes to a local of the right type.
        unsafe {
            above = GetWindow(above, GW_HWNDPREV);
            if above.is_null() {
                return Ok(());
            }
            if IsWindowVisible(above) == 0 || IsIconic(above) != 0 {
                continue;
            }
            GetWindowThreadProcessId(above, &mut pid);
        }
        // The driver captures the window alone, so our own bar over it hides
        // nothing in the image. A click still has to reach the target itself:
        // Guard::check and Motion ask Windows what is under each point.
        if ours(pid) {
            continue;
        }
        let [x, y, right, bottom] = bounds(above)?;
        if x < r && y < b && right > l && bottom > t && uncloaked(above)? {
            return Err(HIGHER);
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
                return Err(super::OURS);
            }
            if thread == 0 || pid == 0 || GetGUIThreadInfo(thread, &mut gui) == 0 || gui.hwndActive != hwnd {
                return Err("The active Windows input queue does not confirm the foreground window.");
            }
            if !gui.hwndCapture.is_null() || !gui.hwndMoveSize.is_null() || !gui.hwndMenuOwner.is_null() {
                return Err(BUSY);
            }
            let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if !(1..4095).contains(&len) {
                return Err(super::NO_TITLE);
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
        let content = crate::store_app::content(hwnd as usize);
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
            content,
            focus: gui.hwndFocus as usize,
            rect,
            frame,
            title,
            app,
        })
    }

    pub(super) fn is(&self, hwnd: usize, pid: u32) -> bool {
        self.hwnd == hwnd && self.pid == pid
    }

    pub(super) fn identity(&self) -> (usize, u32) {
        (self.hwnd, self.pid)
    }

    /// The window as the compositor draws it: left, top, right, bottom.
    #[cfg(feature = "native-runtime")]
    pub(super) fn drawn(&self) -> [i32; 4] {
        self.frame
    }

    // Typed text can change the title, for example to mark an unsaved file.
    // Everything else has to stay as it was.
    fn same_field(&self, other: &Self) -> bool {
        self.hwnd == other.hwnd
            && self.pid == other.pid
            && self.content == other.content
            && self.focus == other.focus
            && self.app == other.app
            && self.rect == other.rect
            && self.frame == other.frame
    }

    // A plan can change focus between observations. An individual input
    // must still match the entire original snapshot in check() below.
    pub(super) fn same_document(&self, other: &Self) -> bool {
        self.hwnd == other.hwnd
            && self.pid == other.pid
            && self.content == other.content
            && self.app == other.app
            && self.title == other.title
            && self.rect == other.rect
            && self.frame == other.frame
    }

    pub(super) fn check(&self) -> Result<()> {
        if &Self::get()? != self {
            return Err(CHANGED);
        }
        Ok(())
    }

    /// Of the screen this window is on. 96 is 100 percent.
    pub(super) fn dpi(&self) -> u32 {
        #[cfg(feature = "native-runtime")]
        // SAFETY: a borrowed window identifier. For one that is gone the answer is 0.
        return unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(self.hwnd as HWND) };
        // Only the build that ships gives a model pictures, and only those have points.
        #[cfg(not(feature = "native-runtime"))]
        96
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

pub(super) fn input_tick() -> Result<u32> {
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

/// The hand may still be on its way off the button that allowed this.
fn hand_at_rest(cancel: &AtomicBool) -> Result<()> {
    use crate::native_agent::input_monitor::{settle, SPOKEN};
    settle(cancel).map_err(|reason| if reason == SPOKEN { SPOKEN } else { BUSY })
}

/// Waits until nobody has touched the mouse or keyboard for a moment. `tick`
/// is the last input known. Refuses if the person speaks by then.
fn still(tick: u32, cancel: &AtomicBool) -> Result<()> {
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
    crate::native_agent::input_monitor::quiet()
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

/// Whether the focused control hides its text. None when Windows does not say.
/// `ask` is false once accessibility gave no answer for this field. A program
/// that hangs would otherwise cost a thread and the full wait at every part.
pub(super) fn password(window: &Foreground, ask: Option<Pass>) -> Option<bool> {
    let focus = window.focus as HWND;
    let mut name = [0u16; 64];
    // SAFETY: reads only the class and style of the focused control. Windows
    // writes at most the buffer's length.
    let (len, style) = unsafe {
        (
            GetClassNameW(focus, name.as_mut_ptr(), name.len() as i32),
            GetWindowLongW(focus, GWL_STYLE),
        )
    };
    let class = usize::try_from(len)
        .ok()
        .and_then(|len| name.get(..len))
        .map(String::from_utf16_lossy);
    let class = class.unwrap_or_default().to_ascii_lowercase();
    if hides_text(&class, style) {
        return Some(true);
    }
    match ask {
        Some(pass) => accessible_password(pass),
        // Nobody may be asked, but a text box of Windows itself has the answer
        // in its style.
        None => text_box(&class).then_some(false),
    }
}

fn text_box(class: &str) -> bool {
    class == "edit" || class.starts_with("richedit")
}

fn hides_text(class: &str, style: i32) -> bool {
    text_box(class) && style & ES_PASSWORD != 0
}

// Browsers and most new apps draw their own fields. Only accessibility knows
// about those. Another program answers this call, so it has a time limit.
fn accessible_password(_: Pass) -> Option<bool> {
    use windows::Win32::{
        System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
        UI::Accessibility::{CUIAutomation, IUIAutomation},
    };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("vayun-focus".into())
        .spawn(move || {
            let ask = || {
                // SAFETY: calls on interfaces that this closure owns and
                // releases before the thread leaves its COM apartment.
                unsafe {
                    let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
                    automation.GetFocusedElement()?.CurrentIsPassword()
                }
            };
            // SAFETY: first COM call on a new thread, undone after its use.
            let answer = unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).is_ok().then(|| {
                    let answer = ask().ok().map(|found| found.as_bool());
                    CoUninitialize();
                    answer
                })
            };
            let _ = tx.send(answer.flatten());
        })
        .ok()?;
    rx.recv_timeout(Duration::from_millis(800)).ok().flatten()
}

/// The app has taken its messages, so it is not stuck before a paste.
pub(super) fn responsive(window: &Foreground) -> bool {
    // SAFETY: an empty message without pointers, with a time limit.
    unsafe {
        SendMessageTimeoutW(
            window.hwnd as HWND,
            WM_NULL,
            0,
            0,
            SMTO_ABORTIFHUNG,
            1000,
            std::ptr::null_mut(),
        ) != 0
    }
}

pub(super) fn cursor() -> Result<[i32; 2]> {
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
    content: Option<Content>,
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
            content: window.content,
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
                    || !part(self.pid, self.content, hit, pid)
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

    /// The mouse button the driver may hold. A scroll holds none. Key states
    /// name the physical button, and the Rust driver presses the one that
    /// reaches the app as the main one.
    fn held(&self, swapped: bool) -> Option<i32> {
        (self.start != self.end).then_some(if swapped { 2 } else { 1 })
    }

    pub(super) fn check_progress(&mut self, done: bool) -> Result<()> {
        let hwnd = self.hwnd as HWND;
        let mut pid = 0;
        // SAFETY: a plain number. The driver in C# always presses the left one.
        let swapped = cfg!(feature = "native-runtime") && unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
        let ours = self.held(swapped);
        // SAFETY: the original HWND may cease to exist. Fail closed on
        // identity, geometry or focus loss, even if the pointer stayed put.
        unsafe {
            if GetForegroundWindow() != hwnd
                || GetWindowThreadProcessId(hwnd, &mut pid) == 0
                || pid != self.pid
                || bounds(hwnd)? != self.rect
                || desktop_bounds()? != self.screen
                || [1, 2, 4, 5, 6, 16, 17, 18, 91, 92]
                    .iter()
                    .any(|k| Some(*k) != ours && GetAsyncKeyState(*k) < 0)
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
    /// Only a click of an agreed run has it: too late to be sent after this.
    before: Option<Instant>,
}

impl Guard {
    pub(super) fn arm(window: Foreground, captured: Instant, cancel: &AtomicBool) -> Result<Self> {
        hand_at_rest(cancel)?;
        let tick = input_tick()?;
        window.check()?;
        check_integrity(window.pid)?;
        if let Some(app) = window.content {
            check_integrity(app.pid)?;
        }
        still(tick, cancel)?;
        let guard = Self {
            window,
            captured,
            tick,
            point: None,
            focus_target: None,
            typing: false,
            motion: None,
            before: None,
        };
        guard.check_window()?;
        Ok(guard)
    }

    /// The guard for the next click of a run that `arm` began. There is no
    /// quiet time: the last input must be the run's own click before it, whose
    /// counter is `tick`. `window` was looked at just now.
    #[cfg(feature = "native-runtime")]
    pub(super) fn next_click(window: Foreground, tick: u32, point: [i32; 2], before: Instant) -> Result<Self> {
        let guard = Self {
            window,
            captured: Instant::now(),
            tick,
            point: Some(point),
            focus_target: None,
            typing: false,
            motion: None,
            before: Some(before),
        };
        guard.check()?;
        Ok(guard)
    }

    /// The guard for the next part of one approved text. The last input must
    /// be the part before it, whose counter is `tick`, in the same field of
    /// the same window. That is newer proof than the read, so its age starts
    /// again and a long text does not stop halfway only because it is long.
    pub(super) fn again(&self, tick: u32, cancel: &AtomicBool) -> Result<Self> {
        check_cancel(cancel)?;
        let window = Foreground::get()?;
        if !self.window.same_field(&window) || input_tick()? != tick {
            return Err(BUSY);
        }
        let guard = Self {
            window,
            captured: Instant::now(),
            tick,
            ..self.clone()
        };
        guard.check_window()?;
        Ok(guard)
    }

    /// When the read was taken that this guard belongs to.
    pub(super) fn captured(&self) -> Instant {
        self.captured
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
        if self.before.is_some_and(|before| Instant::now() >= before) {
            return Err(STALE);
        }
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
                || !part(self.window.pid, self.window.content, recipient, pid)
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
            content: None,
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
        after.frame[0] = 0;
        assert!(before.same_document(&after));
        after.content = Some(Content { window: 5, pid: 6 });
        assert!(!before.same_document(&after), "another app came into the frame");
    }

    #[test]
    fn a_store_app_belongs_to_its_frame_and_no_other_program_does() {
        let app = Some(Content { window: 5, pid: 6 });
        let hit = |window: usize| window as HWND;
        assert!(part(2, None, hit(1), 2) && part(2, app, hit(1), 2) && part(2, app, hit(5), 6));
        for (content, window, pid) in [(None, 5, 6), (app, 5, 7), (app, 9, 6), (app, 9, 7), (app, 5, 0)] {
            assert!(!part(2, content, hit(window), pid), "{window} {pid}");
        }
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
    fn only_this_process_may_overlap_the_window() {
        assert!(ours(std::process::id()));
        for other in [0, std::process::id() ^ 4] {
            assert!(!ours(other));
        }
    }

    #[test]
    fn the_next_part_of_a_text_allows_a_new_title_and_nothing_else() {
        let before = Foreground {
            hwnd: 1,
            pid: 2,
            content: None,
            focus: 3,
            rect: [0, 0, 100, 100],
            frame: [0, 0, 100, 100],
            app: "Edit".into(),
            title: "Document".into(),
        };
        let mut after = before.clone();
        after.title = "*Document".into();
        assert!(before.same_field(&after));
        for change in 0..7 {
            let mut other = after.clone();
            match change {
                0 => other.hwnd = 9,
                1 => other.pid = 9,
                2 => other.focus = 9,
                3 => other.rect[0] = 9,
                4 => other.frame[0] = 9,
                5 => other.content = Some(Content { window: 5, pid: 6 }),
                _ => other.app = "Mail".into(),
            }
            assert!(!before.same_field(&other));
        }
    }

    #[test]
    fn a_password_control_is_known_by_its_style() {
        let child = 0x4000_0000;
        assert!(hides_text("edit", child | ES_PASSWORD));
        assert!(hides_text("richedit50w", child | ES_PASSWORD));
        assert!(!hides_text("edit", child) && !hides_text("button", child | ES_PASSWORD));
    }

    #[test]
    fn cursor_samples_must_match_the_drivers_rounded_forward_path() {
        let mut path = Motion {
            hwnd: 1,
            pid: 2,
            content: None,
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
        // The person's own mouse button stays foreign, whichever it is.
        assert_eq!([path.held(false), path.held(true)], [Some(1), Some(2)]);
        path.progress = None;
        path.end = path.start;
        assert_eq!(path.samples().count(), 1);
        path.observe(path.start).unwrap();
        assert!(path.observe([1, 0]).is_err());
        assert_eq!([path.held(false), path.held(true)], [None; 2]);
    }
}
