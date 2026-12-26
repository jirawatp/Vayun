//! Read-only Win32 interlocks. All actual capture and input is the driver's.
use super::{
    check_cancel,
    protocol::{Image, STALE},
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
    Foundation::{HWND, POINT, RECT},
    System::{
        SystemInformation::GetTickCount,
        Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    },
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO},
        WindowsAndMessaging::{
            GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetWindow, GetWindowRect, GetWindowTextW,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible, WindowFromPoint, GA_ROOT, GUITHREADINFO, GW_HWNDPREV,
        },
    },
};

const BUSY: &str = "Manual input detected or input state unavailable. Read the foreground window again.";
const OBSCURED: &str = "Show one unobscured foreground window before reading it.";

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
            return Err(STALE);
        }
        let _process = OwnedHandle::from_raw_handle(raw);
        if QueryFullProcessImageNameW(raw, 0, buf.as_mut_ptr(), &mut len) == 0 {
            return Err(STALE);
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
        .map_err(|_| OBSCURED)?;
    }
    Ok([rect.left, rect.top, rect.right, rect.bottom])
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
        .map_err(|_| OBSCURED)?;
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
            return Err(OBSCURED);
        }
    }
    Err(OBSCURED)
}

impl Foreground {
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
            if thread == 0
                || pid == 0
                || pid == std::process::id()
                || GetGUIThreadInfo(thread, &mut gui) == 0
                || gui.hwndActive != hwnd
                || !gui.hwndCapture.is_null()
                || !gui.hwndMoveSize.is_null()
                || !gui.hwndMenuOwner.is_null()
            {
                return Err(BUSY);
            }
            let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if !(1..4095).contains(&len) {
                return Err(STALE);
            }
            (hwnd, len as usize)
        };
        let title = String::from_utf16(&buf[..length]).map_err(|_| STALE)?;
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

    pub(super) fn check(&self) -> Result<()> {
        if &Self::get()? != self {
            return Err(STALE);
        }
        Ok(())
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
            return Err(STALE);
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

#[derive(Clone)]
pub(super) struct Guard {
    pub(super) window: Foreground,
    captured: Instant,
    tick: u32,
    point: Option<[i32; 2]>,
}

impl Guard {
    pub(super) fn arm(window: Foreground, captured: Instant, cancel: &AtomicBool) -> Result<Self> {
        let tick = input_tick()?;
        window.check()?;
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
        };
        guard.check_window()?;
        Ok(guard)
    }

    pub(super) fn with_point(mut self, point: Option<[i32; 2]>) -> Self {
        self.point = point;
        self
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
        // SAFETY: WindowFromPoint and GetAncestor take value arguments;
        // the PID output is a writable u32. Never re-focus another window.
        unsafe {
            let recipient = if let Some([x, y]) = self.point {
                WindowFromPoint(POINT { x, y })
            } else {
                self.window.focus as HWND
            };
            if recipient.is_null()
                || GetAncestor(recipient, GA_ROOT) as usize != self.window.hwnd
                || GetWindowThreadProcessId(recipient, &mut pid) == 0
                || pid != self.window.pid
            {
                return Err(STALE);
            }
        }
        if input_tick()? != self.tick {
            return Err(BUSY);
        }
        Ok(())
    }
}
