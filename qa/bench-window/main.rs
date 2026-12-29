//! The window that qa/phase_bench.py lets a build look at, so that no window of a person is ever read.
//!
//! It shows ten names on ordinary controls, and a strip of squares that says in the picture itself when it was painted.
//! It takes one word a line on its input and answers each once the screen has it. No hook, file, network or input.
#![windows_subsystem = "windows"]

use std::cell::Cell;
use std::io::{stdin, stdout, BufRead, Write};
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::DwmFlush, Gdi::*},
    System::{LibraryLoader::GetModuleHandleW, Performance::*},
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

const TITLE: &str = "Vayun bench window";
// The size of the content at 100% scaling.
const WIDTH: i32 = 560;
const HEIGHT: i32 = 390;
// The strip: a green square, sixteen for the number and a red one. qa/bench_window.py reads it back.
const CELL: i32 = 30;
const ROW: i32 = 22;
const LEFT: i32 = 10;
const TOP: i32 = 12;
const CONTROLS_TOP: i32 = 80;
const GREEN: u32 = 0x00a5_bf00;
const RED: u32 = 0x005b_62ff;
const BLACK: u32 = 0;
const WHITE: u32 = 0x00ff_ffff;
// The kind of each control, its name and whether it is on. Short common words: some builds read them off the picture.
const CONTROLS: [(&str, i32, &str, bool); 10] = [
    ("BUTTON", BS_PUSHBUTTON, "Harbor", false),
    ("BUTTON", BS_PUSHBUTTON, "Lantern", false),
    ("BUTTON", BS_PUSHBUTTON, "Meadow", false),
    ("BUTTON", BS_PUSHBUTTON, "Orchard", false),
    ("BUTTON", BS_AUTOCHECKBOX, "Pepper", false),
    ("BUTTON", BS_AUTOCHECKBOX, "Quarry", true),
    ("BUTTON", BS_AUTORADIOBUTTON, "Ribbon", true),
    ("BUTTON", BS_AUTORADIOBUTTON, "Saddle", false),
    ("STATIC", 0, "Thunder", false),
    ("STATIC", 0, "Velvet", false),
];
const SHOW: u32 = WM_APP;
const CLOCK: u32 = WM_APP + 1;
const FRONT: u32 = WM_APP + 2;

thread_local! {
    /// What the strip shows: a fixed number, or the time of each paint.
    static SHOWN: Cell<Option<u16>> = const { Cell::new(Some(0)) };
    /// In percent, as the person set it for this screen.
    static SCALE: Cell<i32> = const { Cell::new(100) };
}

/// The squares of one row from the left. The second row has the opposite of each, so a damaged picture shows.
fn squares(number: u16, second: bool) -> [bool; 16] {
    std::array::from_fn(|at| (number >> (15 - at)) & 1 == u16::from(!second))
}

/// Milliseconds of the clock that Python's perf_counter reads too, without the high part.
fn now() -> u16 {
    let (mut count, mut every) = (0, 0);
    // SAFETY: both write one number into a local.
    unsafe {
        QueryPerformanceCounter(&mut count);
        QueryPerformanceFrequency(&mut every);
    }
    (i128::from(count) * 1000 / i128::from(every.max(1))) as u16
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn scaled(length: i32) -> i32 {
    length * SCALE.get() / 100
}

fn strip() -> RECT {
    RECT {
        left: scaled(LEFT),
        top: scaled(TOP),
        right: scaled(LEFT) + 18 * scaled(CELL),
        bottom: scaled(TOP) + 2 * scaled(ROW),
    }
}

/// Paints the whole strip at once, so that no picture catches half of it.
fn paint(dc: HDC) {
    let number = SHOWN.get().unwrap_or_else(now);
    let (area, cell, row) = (strip(), scaled(CELL), scaled(ROW));
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    // SAFETY: every object made here is taken out of the device context again and deleted before the end.
    unsafe {
        let memory = CreateCompatibleDC(dc);
        let picture = CreateCompatibleBitmap(dc, width, height);
        let before = SelectObject(memory, picture);
        let fill = |left, top, right, bottom, color| {
            let brush = CreateSolidBrush(color);
            FillRect(
                memory,
                &RECT {
                    left,
                    top,
                    right,
                    bottom,
                },
                brush,
            );
            DeleteObject(brush);
        };
        fill(0, 0, cell, height, GREEN);
        fill(17 * cell, 0, width, height, RED);
        for (line, second) in [(0, false), (1, true)] {
            for (at, white) in (1..).zip(squares(number, second)) {
                let color = if white { WHITE } else { BLACK };
                fill(
                    at * cell,
                    line * row,
                    (at + 1) * cell,
                    (line + 1) * row,
                    color,
                );
            }
        }
        BitBlt(
            dc, area.left, area.top, width, height, memory, 0, 0, SRCCOPY,
        );
        SelectObject(memory, before);
        DeleteObject(picture);
        DeleteDC(memory);
    }
}

/// Paints now and waits until the desktop has composed it. The answer says whether this window is the one in front.
fn answer(hwnd: HWND) {
    // SAFETY: a window of this thread.
    let front = unsafe {
        RedrawWindow(
            hwnd,
            null(),
            std::ptr::null_mut(),
            RDW_INVALIDATE | RDW_UPDATENOW,
        );
        DwmFlush();
        DwmFlush();
        GetForegroundWindow() == hwnd
    };
    say(if front { "front" } else { "behind" });
}

fn say(word: &str) {
    let mut out = stdout().lock();
    // Nobody listens any more: the input ends too, and with it this window.
    let _ = writeln!(out, "{word}").and_then(|()| out.flush());
}

// SAFETY: Windows calls this on the thread that made the window, with its handle.
unsafe extern "system" fn window(hwnd: HWND, message: u32, key: WPARAM, param: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => {
            let mut paint_struct = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint_struct);
            if !dc.is_null() {
                paint(dc);
            }
            EndPaint(hwnd, &paint_struct);
        }
        WM_TIMER => {
            InvalidateRect(hwnd, &strip(), 0);
        }
        SHOW => {
            KillTimer(hwnd, 1);
            SHOWN.set(Some(key as u16));
            answer(hwnd);
        }
        CLOCK => {
            SHOWN.set(None);
            SetTimer(hwnd, 1, 15, None);
            answer(hwnd);
        }
        FRONT => {
            // Windows allows this after a person clicked here last. Otherwise it does nothing.
            SetForegroundWindow(hwnd);
            answer(hwnd);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, message, key, param),
    }
    0
}

/// One word a line: `show NUMBER`, `clock` or `front`. The end of the input closes the window.
fn message(line: &str) -> Option<(u32, WPARAM)> {
    match line.trim().split_once(' ') {
        Some(("show", number)) => number
            .parse::<u16>()
            .ok()
            .map(|number| (SHOW, number.into())),
        None if line.trim() == "clock" => Some((CLOCK, 0)),
        None if line.trim() == "front" => Some((FRONT, 0)),
        _ => None,
    }
}

fn listen(hwnd: usize) {
    for line in stdin().lock().lines().map_while(Result::ok) {
        let Some((kind, value)) = message(&line) else {
            break;
        };
        // SAFETY: Windows checks the handle, and refuses one that is gone.
        unsafe { PostMessageW(hwnd as HWND, kind, value, 0) };
    }
    // SAFETY: as above.
    unsafe { PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0) };
}

fn open() -> Option<HWND> {
    let (title, class_name) = (wide(TITLE), wide("vayun-bench-window"));
    // SAFETY: every text and structure is a local that outlives its call. The class, its brush and the font last as
    // long as the process.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dpi = GetDpiForSystem();
        SCALE.set(dpi as i32 * 100 / 96);
        let class = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: class_name.as_ptr(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return None;
        }
        let style = WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
        let mut area = RECT {
            left: 0,
            top: 0,
            right: scaled(WIDTH),
            bottom: scaled(HEIGHT),
        };
        AdjustWindowRectExForDpi(&mut area, style, 0, WS_EX_TOPMOST, dpi);
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        // On top, and away from the edge where the bar of Vayun is.
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            class_name.as_ptr(),
            title.as_ptr(),
            style,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 6,
            (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
            width,
            height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            class.hInstance,
            null(),
        );
        if hwnd.is_null() {
            return None;
        }
        let font = CreateFontW(
            -scaled(20),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            wide("Segoe UI").as_ptr(),
        );
        for (at, (kind, look, name, on)) in (0..).zip(CONTROLS) {
            let control = CreateWindowExW(
                0,
                wide(kind).as_ptr(),
                wide(name).as_ptr(),
                WS_CHILD | WS_VISIBLE | look as u32,
                scaled(LEFT + at % 2 * 275),
                scaled(CONTROLS_TOP + at / 2 * 60),
                scaled(250),
                scaled(44),
                hwnd,
                std::ptr::null_mut(),
                class.hInstance,
                null(),
            );
            if control.is_null() {
                return None;
            }
            SendMessageW(control, WM_SETFONT, font as WPARAM, 1);
            SendMessageW(control, BM_SETCHECK, on.into(), 0);
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        Some(hwnd)
    }
}

fn main() {
    let Some(hwnd) = open() else { return };
    answer(hwnd);
    let own = hwnd as usize;
    std::thread::spawn(move || listen(own));
    let mut event = MSG::default();
    // SAFETY: the message is a local, and this thread made the window.
    unsafe {
        while GetMessageW(&mut event, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&event);
            DispatchMessageW(&event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_square_is_the_highest_bit_and_the_rows_are_opposite() {
        let first = squares(0b1010_0000_0000_0001, false);
        assert_eq!(
            first.map(u8::from),
            [1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]
        );
        assert_eq!(
            squares(0b1010_0000_0000_0001, true),
            first.map(|white| !white)
        );
    }

    #[test]
    fn only_the_three_words_mean_something() {
        assert_eq!(message("show 65535\n"), Some((SHOW, 65535)));
        assert_eq!(message("clock"), Some((CLOCK, 0)));
        assert_eq!(message("front"), Some((FRONT, 0)));
        for other in ["", "show", "show 65536", "show -1", "clock 1", "type a"] {
            assert_eq!(message(other), None, "{other}");
        }
    }

    #[test]
    fn the_strip_ends_above_the_controls() {
        let area = strip();
        assert!(area.right <= WIDTH && area.bottom < CONTROLS_TOP);
        const { assert!(CONTROLS_TOP + 4 * 60 + 44 <= HEIGHT) };
    }

    #[test]
    fn the_clock_runs_in_milliseconds() {
        let before = now();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!((40..2000).contains(&now().wrapping_sub(before)));
    }
}
