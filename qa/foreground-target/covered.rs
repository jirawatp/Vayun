//! A passive test receiver behind the authorized foreground fixture.
//! No real input, hooks, screen reads, provider calls or approval answers.
#![cfg_attr(not(test), windows_subsystem = "windows")]

use serde_json::json;
use std::cell::RefCell;
use std::io::{self, Write};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Input::KeyboardAndMouse::GetDoubleClickTime, WindowsAndMessaging::*},
};

const WIDTH: i32 = 320;
const HEIGHT: i32 = 120;
const X: [i32; 3] = [60, 160, 260];
const Y: i32 = 60;
const TIME_LIMIT: Duration = Duration::from_secs(180);

#[derive(Default)]
struct Sequence {
    next: usize,
    first: Option<Instant>,
    rejected: bool,
}

impl Sequence {
    fn completed(&self) -> usize {
        match self.next {
            0..=1 => 0,
            2..=3 => 1,
            4..=7 => 2,
            _ => 3,
        }
    }

    // Only complete pairs count. A Windows window class can receive either
    // the special double-click event or a second explicit down message.
    fn accept(
        &mut self,
        msg: u32,
        point: [i32; 2],
        stable: bool,
        now: Instant,
        interval: Duration,
    ) -> bool {
        let expected = match self.next {
            0 | 4 => msg == WM_LBUTTONDOWN,
            1 | 5 | 7 => msg == WM_LBUTTONUP,
            2 => msg == WM_RBUTTONDOWN,
            3 => msg == WM_RBUTTONUP,
            6 => {
                matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK)
                    && self
                        .first
                        .is_some_and(|first| now.saturating_duration_since(first) <= interval)
            }
            _ => false,
        };
        if self.rejected
            || !stable
            || !expected
            || X.get(self.completed())
                .is_none_or(|x| x.abs_diff(point[0]) > 16)
            || Y.abs_diff(point[1]) > 16
        {
            self.rejected = true;
            return false;
        }
        if self.next == 4 {
            self.first = Some(now);
        }
        self.next += 1;
        true
    }
}

struct Cover {
    hwnd: HWND,
    pid: u32,
    caption: Vec<u16>,
    mouse: POINT,
    origin: POINT,
}

impl Cover {
    // Read a caption only after the operator-supplied PID and HWND match
    // the foreground window. It must be the fixture's per-run caption.
    unsafe fn stable(&self) -> bool {
        let mut owner = 0;
        let mut caption = [0u16; 96];
        let mut mouse = POINT::default();
        let mut origin = POINT::default();
        let mut client = RECT::default();
        GetForegroundWindow() == self.hwnd
            && GetWindowThreadProcessId(self.hwnd, &mut owner) != 0
            && owner == self.pid
            && GetWindowTextW(self.hwnd, caption.as_mut_ptr(), caption.len() as i32) as usize
                == self.caption.len()
            && caption.get(..self.caption.len()) == Some(self.caption.as_slice())
            && IsWindowVisible(self.hwnd) != 0
            && IsIconic(self.hwnd) == 0
            && GetClientRect(self.hwnd, &mut client) != 0
            && client.right == 380
            && client.bottom == 160
            && ClientToScreen(self.hwnd, &mut origin) != 0
            && origin.x == self.origin.x
            && origin.y == self.origin.y
            && GetPhysicalCursorPos(&mut mouse) != 0
            && mouse.x == self.mouse.x
            && mouse.y == self.mouse.y
            && GetForegroundWindow() == self.hwnd
    }
}

struct Witness {
    cover: Cover,
    sequence: Sequence,
    start: Instant,
}

thread_local!(static LOCAL: RefCell<Option<Witness>> = const { RefCell::new(None) });

impl Witness {
    fn report(&self, hwnd: HWND, event: &str) -> bool {
        let data = json!({"event":event,"pid":std::process::id(),"hwnd":hwnd as usize,
            "messages":self.sequence.next,"completed":self.sequence.completed()});
        let mut stream = io::stdout().lock();
        writeln!(stream, "{data}")
            .and_then(|_| stream.flush())
            .is_ok()
    }

    unsafe fn stable(&self, hwnd: HWND) -> bool {
        let mut area = RECT::default();
        let x = self.cover.origin.x + 30;
        let y = self.cover.origin.y + 20;
        self.start.elapsed() < TIME_LIMIT
            && self.cover.stable()
            && GetWindowRect(hwnd, &mut area) != 0
            && (area.left, area.top, area.right, area.bottom) == (x, y, x + WIDTH, y + HEIGHT)
            && [
                POINT { x, y },
                POINT {
                    x: x + WIDTH - 1,
                    y: y + HEIGHT - 1,
                },
            ]
            .iter()
            .all(|p| WindowFromPoint(*p) == self.cover.hwnd)
    }
}

// SAFETY: Called by the owning thread. No window operation with a possible
// nested callback is performed while holding a mutable borrow across cleanup.
unsafe extern "system" fn window(hwnd: HWND, msg: u32, key: WPARAM, param: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            PostQuitMessage(0);
            return 0;
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            if !dc.is_null() {
                let done = LOCAL.with(|slot| {
                    slot.try_borrow()
                        .ok()
                        .and_then(|s| s.as_ref().map(|v| v.sequence.completed()))
                        .unwrap_or(0)
                });
                for (i, x) in X.iter().copied().enumerate() {
                    let area = RECT {
                        left: x - 24,
                        top: Y - 24,
                        right: x + 24,
                        bottom: Y + 24,
                    };
                    let color = if i < done {
                        0x333333
                    } else {
                        [0x22bc4a, 0x3535dd, 0xdf8535][i]
                    };
                    let brush = CreateSolidBrush(color);
                    if !brush.is_null() {
                        FillRect(dc, &area, brush);
                        DeleteObject(brush);
                    }
                }
            }
            EndPaint(hwnd, &ps);
            return 0;
        }
        WM_TIMER | WM_SETFOCUS | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK
        | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MOUSEWHEEL
        | WM_KEYDOWN => {}
        _ => return DefWindowProcW(hwnd, msg, key, param),
    }
    let keep = LOCAL.with(|slot| {
        let Ok(mut guard) = slot.try_borrow_mut() else {
            return false;
        };
        let Some(s) = guard.as_mut() else {
            return false;
        };
        let stable = s.stable(hwnd);
        if msg == WM_TIMER && stable {
            return true;
        }
        let point = [param as i16 as i32, (param >> 16) as i16 as i32];
        if !s.sequence.accept(
            msg,
            point,
            stable,
            Instant::now(),
            Duration::from_millis(GetDoubleClickTime().into()),
        ) {
            s.report(hwnd, "rejected");
            return false;
        }
        InvalidateRect(hwnd, null_mut(), 1);
        s.report(hwnd, "received")
    });
    if !keep {
        DestroyWindow(hwnd);
    }
    0
}

fn main() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--witness") {
        return;
    }
    let Some(pid) = args.next().and_then(|s| s.parse::<u32>().ok()) else {
        return;
    };
    let Some(owner) = args.next().and_then(|s| s.parse::<usize>().ok()) else {
        return;
    };
    let Some(suffix) = args.next() else { return };
    if pid == 0
        || pid == std::process::id()
        || owner == 0
        || args.next().is_some()
        || suffix.len() != 12
        || !suffix.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return;
    }
    let title: Vec<u16> = format!("Vayun covered check {suffix}")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut cover = Cover {
        hwnd: owner as HWND,
        pid,
        caption: format!("Vayun input check {suffix}")
            .encode_utf16()
            .collect(),
        mouse: POINT::default(),
        origin: POINT::default(),
    };
    // SAFETY: Window handles are borrowed. The class name lives through the
    // event loop. The cover always owns the foreground, including on show.
    unsafe {
        let mut actual = 0;
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0
            || GetForegroundWindow() != cover.hwnd
            || GetWindowThreadProcessId(cover.hwnd, &mut actual) == 0
            || actual != pid
            || GetPhysicalCursorPos(&mut cover.mouse) == 0
            || ClientToScreen(cover.hwnd, &mut cover.origin) == 0
            || !cover.stable()
        {
            return;
        }
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window),
            lpszClassName: title.as_ptr(),
            hInstance: GetModuleHandleW(null_mut()),
            hbrBackground: CreateSolidBrush(0x241c12),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return;
        }
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE,
            title.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            cover.origin.x + 30,
            cover.origin.y + 20,
            WIDTH,
            HEIGHT,
            null_mut(),
            null_mut(),
            class.hInstance,
            null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        let witness = Witness {
            cover,
            sequence: Sequence::default(),
            start: Instant::now(),
        };
        if SetTimer(hwnd, 1, 100, None) == 0 {
            DestroyWindow(hwnd);
            return;
        }
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        UpdateWindow(hwnd);
        if !witness.stable(hwnd) || !witness.report(hwnd, "ready") {
            DestroyWindow(hwnd);
            return;
        }
        LOCAL.with(|slot| *slot.borrow_mut() = Some(witness));
        let mut event = MSG::default();
        while GetMessageW(&mut event, null_mut(), 0, 0) > 0 {
            TranslateMessage(&event);
            DispatchMessageW(&event);
        }
    }
}

#[cfg(test)]
#[path = "covered_tests.rs"]
mod tests;
