//! A visible Win32 test surface. It only observes events delivered to its own
//! client area. No clipboard, input injection, hooks, or text collection.
#![windows_subsystem = "windows"]

use serde_json::json;
use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

const TEXT: &[u8] = b"Vayun42";
const GREEN: i32 = 96;
const RED: i32 = 284;
const Y: i32 = 80;

struct State {
    file: PathBuf,
    title: String,
    start: Instant,
    cursor: POINT,
    focus: bool,
    lost: u32,
    entered: bool,
    moves: u32,
    pressed: bool,
    clicks: u32,
    armed: bool,
    count: usize,
    exact: bool,
    prev: String,
}
thread_local!(static LOCAL: RefCell<Option<State>>=const{RefCell::new(None)});

fn on_point(param: LPARAM, center: i32) -> bool {
    let x = param as i16 as i32;
    let y = (param >> 16) as i16 as i32;
    (x - center).abs() < 22 && (y - Y).abs() < 22
}

impl State {
    // SAFETY: only called by the thread handling messages for this HWND.
    unsafe fn update(&mut self, hwnd: HWND) {
        let mut client = POINT::default();
        let mut rect = RECT::default();
        if ClientToScreen(hwnd, &mut client) == 0 || GetWindowRect(hwnd, &mut rect) == 0 {
            return;
        }
        let foreground = GetForegroundWindow() == hwnd;
        if self.focus && !foreground {
            self.lost += 1;
            self.armed = false;
        }
        self.focus = foreground;
        let data=json!({"title":self.title,"pid":std::process::id(),"app":"vayun-fixture",
            "hwnd":hwnd as usize,"window":{"x":rect.left,"y":rect.top,"width":rect.right-rect.left,"height":rect.bottom-rect.top},
            "client":{"x":client.x,"y":client.y,"width":380,"height":160},
            "initialCursor":{"x":self.cursor.x,"y":self.cursor.y},
            "move":{"x":client.x+GREEN,"y":client.y+Y},"click":{"x":client.x+RED,"y":client.y+Y},
            "foreground":foreground,"focusLosses":self.lost,"moves":self.moves,"clicks":self.clicks,
            "typedCount":self.count,"typedExact":self.count==TEXT.len() && self.exact,"closed":false}).to_string();
        if data != self.prev {
            let pending = self.file.with_extension("pending");
            if std::fs::write(&pending, &data)
                .and_then(|_| std::fs::rename(&pending, &self.file))
                .is_ok()
            {
                self.prev = data;
            }
        }
    }
}

// SAFETY: Windows calls this procedure on the owning thread. Handles are
// borrowed, brushes are paired with DeleteObject and only WM_PAINT draws.
unsafe extern "system" fn window(hwnd: HWND, msg: u32, key: WPARAM, param: LPARAM) -> LRESULT {
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return 0;
    }
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        if !dc.is_null() {
            for (x, color) in [(GREEN, 0xa5bf00), (RED, 0x5b62ff)] {
                let square = RECT {
                    left: x - 22,
                    top: Y - 22,
                    right: x + 22,
                    bottom: Y + 22,
                };
                let brush = CreateSolidBrush(color);
                FillRect(dc, &square, brush);
                DeleteObject(brush);
            }
        }
        EndPaint(hwnd, &ps);
        return 0;
    }
    if msg == WM_KEYDOWN && key == 27 {
        DestroyWindow(hwnd);
        return 0;
    }
    if !matches!(
        msg,
        WM_TIMER | WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CHAR | WM_KILLFOCUS
    ) {
        return DefWindowProcW(hwnd, msg, key, param);
    }
    let close = LOCAL.with(|holder| {
        let Ok(mut slot) = holder.try_borrow_mut() else {
            return false;
        };
        let Some(s) = slot.as_mut() else { return false };
        if s.start.elapsed() > Duration::from_secs(600)
            || s.file.with_extension("json.stop").exists()
        {
            return true;
        }
        match msg {
            WM_MOUSEMOVE => {
                let active = on_point(param, GREEN);
                if active && !s.entered {
                    s.moves += 1;
                }
                s.entered = active;
            }
            WM_LBUTTONDOWN => {
                s.armed = false;
                s.pressed = on_point(param, RED);
            }
            WM_LBUTTONUP => {
                if s.pressed && on_point(param, RED) && GetForegroundWindow() == hwnd {
                    s.armed = true;
                    s.clicks += 1;
                }
                s.pressed = false;
            }
            WM_CHAR if s.armed => {
                s.exact &= TEXT.get(s.count).map(|v| *v as usize) == Some(key);
                s.count += 1;
            }
            WM_KILLFOCUS => {
                s.armed = false;
                if s.focus {
                    s.focus = false;
                    s.lost += 1;
                }
            }
            _ => {}
        }
        s.update(hwnd);
        false
    });
    if close {
        DestroyWindow(hwnd);
    }
    0
}

fn main() {
    let file = PathBuf::from(std::env::args_os().nth(1).expect("missing status file"));
    let suffix = std::env::args().nth(2).unwrap();
    if !file.is_absolute()
        || file.exists()
        || suffix.len() != 12
        || !suffix.bytes().all(|v| v.is_ascii_hexdigit())
    {
        return;
    }
    let start = Instant::now();
    while !file.with_extension("json.start").exists() {
        if start.elapsed() > Duration::from_secs(180) || file.with_extension("json.stop").exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let title = format!("Vayun input check {suffix}");
    let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
    // SAFETY: all buffers are held through the API calls. The window class
    // has process lifetime and owns its background brush.
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            return;
        }
        let mut cursor = POINT::default();
        if GetPhysicalCursorPos(&mut cursor) == 0 {
            return;
        }
        LOCAL.with(|s| {
            *s.borrow_mut() = Some(State {
                file,
                title,
                cursor,
                start: Instant::now(),
                focus: false,
                lost: 0,
                entered: false,
                moves: 0,
                pressed: false,
                clicks: 0,
                armed: false,
                count: 0,
                exact: true,
                prev: String::new(),
            })
        });
        let class = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: GetModuleHandleW(null_mut()),
            lpszClassName: wide.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: CreateSolidBrush(0x33241d),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return;
        }
        let style = WS_CAPTION | WS_SYSMENU;
        let mut area = RECT {
            left: 0,
            top: 0,
            right: 380,
            bottom: 160,
        };
        if AdjustWindowRectExForDpi(&mut area, style, 0, 0, GetDpiForSystem()) == 0 {
            return;
        }
        let width = area.right - area.left;
        let height = area.bottom - area.top;
        // Keep the test surface visible, including above the transparent ink layer.
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            wide.as_ptr(),
            wide.as_ptr(),
            style,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 6,
            (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
            width,
            height,
            null_mut(),
            null_mut(),
            class.hInstance,
            null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        SetTimer(hwnd, 1, 100, None);
        ShowWindow(hwnd, SW_SHOWNORMAL);
        UpdateWindow(hwnd);
        let mut event = MSG::default();
        while GetMessageW(&mut event, null_mut(), 0, 0) > 0 {
            TranslateMessage(&event);
            DispatchMessageW(&event);
        }
    }
}
