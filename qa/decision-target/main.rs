//! Visible target for an explicitly requested Windows MCP test. The client
//! pins the child PID, writes "show" then "test" on stdin and reads independent counts
//! on stdout. "next" starts another round. Closing stdin dismisses the target.
//! No hooks, injected input, desktop reads, file writes or network requests.
#![windows_subsystem = "windows"]

use serde_json::json;
use std::cell::Cell;
use std::io::{Read, Write};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

const TITLE: &str = "Vayun decision check";
const WIDTH: i32 = 480;
const HEIGHT: i32 = 400;
const OPEN: i32 = 140;
const CLOSE: i32 = 240;
const ROUNDS: u32 = 4;
// Non-zero only for an acknowledged, eligible click. Compare HWND values
// without sending window messages or activating any application.
static CAN_ADVANCE: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Show,
    Test,
    Tick,
    Next,
}

fn command(input: &mut impl Read) -> Option<Command> {
    // Exactly one fixed-size word per line. Accept both Windows and Unix EOL.
    let mut word = [0; 4];
    input.read_exact(&mut word).ok()?;
    let mut end = [0];
    input.read_exact(&mut end).ok()?;
    if end == [b'\r'] {
        input.read_exact(&mut end).ok()?;
    }
    if end != [b'\n'] {
        return None;
    }
    match &word {
        b"show" => Some(Command::Show),
        b"test" => Some(Command::Test),
        b"tick" => Some(Command::Tick),
        b"next" => Some(Command::Next),
        _ => None,
    }
}

fn commands() -> mpsc::Receiver<Command> {
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        if command(&mut input) != Some(Command::Show) || sender.send(Command::Show).is_err() {
            return;
        }
        if command(&mut input) != Some(Command::Test) || sender.send(Command::Test).is_err() {
            return;
        }
        loop {
            match command(&mut input) {
                Some(Command::Tick) => {
                    if sender.send(Command::Tick).is_err() {
                        return;
                    }
                    continue;
                }
                Some(Command::Next) => (),
                _ => return,
            }
            let approved = CAN_ADVANCE.swap(0, Ordering::AcqRel);
            // SAFETY: this is a borrowed handle used only for comparison.
            if approved == 0 || unsafe { GetForegroundWindow() } as usize != approved {
                return;
            }
            if sender.send(Command::Next).is_err() {
                return;
            }
        }
    });
    receiver
}

#[derive(Clone, Copy, Default)]
struct State {
    foreground: bool,
    testing: bool,
    timed: bool,
    startup_losses: u32,
    losses: u32,
    pressed: bool,
    downs: u32,
    ups: u32,
    clicks: u32,
    wrong: u32,
    completed: u32,
    total_clicks: u32,
}

thread_local!(static STATE: Cell<State> = Cell::new(State::default()));

fn button(y: i32) -> RECT {
    RECT {
        left: 120,
        top: y - 38,
        right: 360,
        bottom: y + 38,
    }
}

impl State {
    fn focus(&mut self, foreground: bool) {
        if self.foreground && !foreground {
            if self.testing {
                self.losses += 1;
            } else {
                self.startup_losses += 1;
            }
            self.pressed = false;
        }
        self.foreground = foreground;
    }

    fn start(&mut self) -> bool {
        if self.testing || !self.foreground || self.downs != 0 || self.ups != 0 || self.losses != 0
        {
            return false;
        }
        self.testing = true;
        true
    }

    // The wait-only test can expose a status but can never count as a click.
    fn tick(&mut self) -> bool {
        if !self.testing
            || self.timed
            || self.completed != 0
            || self.downs != 0
            || self.ups != 0
            || self.losses != 0
            || !self.foreground
        {
            return false;
        }
        self.timed = true;
        true
    }

    fn saved(self) -> bool {
        if self.timed {
            return false;
        }
        self.testing && self.clicks == 1 && self.downs == 1 && self.ups == 1 && self.wrong == 0
    }

    fn can_advance(self) -> bool {
        self.foreground && self.losses == 0 && self.completed + 1 < ROUNDS && self.saved()
    }

    fn advance(&mut self) -> bool {
        if !self.can_advance() {
            return false;
        }
        *self = Self {
            completed: self.completed + 1,
            testing: self.testing,
            startup_losses: self.startup_losses,
            total_clicks: self.total_clicks,
            foreground: true,
            ..Self::default()
        };
        true
    }

    fn mouse(&mut self, down: bool, x: i32, y: i32) {
        let r = button(OPEN);
        let hit =
            self.foreground && (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y);
        if down {
            self.downs += 1;
            self.pressed = hit;
        } else {
            self.ups += 1;
            if self.pressed && hit {
                self.clicks += 1;
                self.total_clicks += 1;
            } else {
                self.wrong += 1;
            }
            self.pressed = false;
        }
    }
}

// SAFETY: only draw on the current paint DC. Each brush is released, and the
// original font is restored before deleting the font owned by this function.
unsafe fn draw(dc: HDC, saved: bool) {
    let area = RECT {
        left: 0,
        top: 0,
        right: WIDTH,
        bottom: HEIGHT,
    };
    FillRect(dc, &area, GetStockObject(WHITE_BRUSH));
    if !STATE.get().testing {
        let text: Vec<u16> = "Preparing sample".encode_utf16().collect();
        TextOutW(dc, 160, 170, text.as_ptr(), text.len() as i32);
        return;
    }
    // GDI takes COLORREF values in BGR order.
    let fill = |area: RECT, color| {
        let brush = CreateSolidBrush(color);
        FillRect(dc, &area, brush);
        DeleteObject(brush);
    };
    fill(button(OPEN), 0xa5bf00);
    fill(button(CLOSE), 0x5b62ff);
    if saved {
        fill(
            RECT {
                left: 400,
                top: 326,
                right: 428,
                bottom: 354,
            },
            0xf85f24,
        );
    }
    let family: Vec<u16> = "Arial".encode_utf16().chain([0]).collect();
    let font = CreateFontW(
        -40,
        0,
        0,
        0,
        FW_BOLD as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        ANTIALIASED_QUALITY as u32,
        (DEFAULT_PITCH | FF_SWISS) as u32,
        family.as_ptr(),
    );
    if font.is_null() {
        return;
    }
    let old = SelectObject(dc, font);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, 0);
    for (y, label) in [
        (50, "Sample"),
        (OPEN, "OPEN"),
        (CLOSE, "CLOSE"),
        (340, if saved { "Saved" } else { "Ready" }),
    ] {
        let line: Vec<u16> = label.encode_utf16().collect();
        let mut row = RECT {
            left: 0,
            top: y - 34,
            right: WIDTH,
            bottom: y + 34,
        };
        DrawTextW(
            dc,
            line.as_ptr(),
            line.len() as i32,
            &mut row,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
    }
    SelectObject(dc, old);
    DeleteObject(font);
}

// SAFETY: the window and its thread-local state live on this UI thread.
unsafe extern "system" fn window(hwnd: HWND, msg: u32, key: WPARAM, param: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => PostQuitMessage(0),
        WM_KEYDOWN if key == 27 => {
            DestroyWindow(hwnd);
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            if !dc.is_null() {
                draw(dc, STATE.get().saved() || STATE.get().timed);
            }
            EndPaint(hwnd, &paint);
        }
        WM_KILLFOCUS => {
            let mut state = STATE.get();
            state.focus(false);
            STATE.set(state);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let mut state = STATE.get();
            let prior = state.saved();
            state.focus(GetForegroundWindow() == hwnd);
            state.mouse(
                msg == WM_LBUTTONDOWN,
                param as i16 as i32,
                (param >> 16) as i16 as i32,
            );
            STATE.set(state);
            if state.saved() != prior {
                InvalidateRect(hwnd, null(), 0);
                UpdateWindow(hwnd);
            }
        }
        _ => return DefWindowProcW(hwnd, msg, key, param),
    }
    0
}

// SAFETY: called only for our own visible window with writable output buffers.
unsafe fn snapshot(hwnd: HWND) -> Option<String> {
    let mut client = POINT::default();
    let mut r = RECT::default();
    if ClientToScreen(hwnd, &mut client) == 0 || GetWindowRect(hwnd, &mut r) == 0 {
        return None;
    }
    let mut s = STATE.get();
    s.focus(GetForegroundWindow() == hwnd);
    STATE.set(s);
    Some(json!({
        "title":TITLE,"pid":std::process::id(),"app":env!("CARGO_PKG_NAME"),"hwnd":hwnd as usize,
        "window":{"x":r.left,"y":r.top,"width":r.right-r.left,"height":r.bottom-r.top},
        "client":{"x":client.x,"y":client.y,"width":WIDTH,"height":HEIGHT},
        "open":{"x":client.x+WIDTH/2,"y":client.y+OPEN},
        "close":{"x":client.x+WIDTH/2,"y":client.y+CLOSE},
        "testing":s.testing,"startupLosses":s.startup_losses, "foreground":s.foreground,"focusLosses":s.losses,
        "round":s.completed+1,"totalClicks":s.total_clicks,
        "downs":s.downs,"ups":s.ups,"clicks":s.clicks,"wrong":s.wrong,"timed":s.timed,"saved":s.saved(),"closed":false
    }).to_string())
}

fn main() {
    let commands = commands();
    if commands.recv_timeout(Duration::from_secs(180)) != Ok(Command::Show) {
        return;
    }
    let start = Instant::now();
    let wide: Vec<u16> = TITLE.encode_utf16().chain([0]).collect();
    // SAFETY: all buffers remain live until the message loop exits. A topmost
    // fixed-size fixture avoids the overlay obscuring the approved test area.
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            return;
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window),
            hInstance: GetModuleHandleW(null_mut()),
            lpszClassName: wide.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..Default::default()
        };
        let style = WS_CAPTION | WS_SYSMENU;
        let mut area = RECT {
            left: 0,
            top: 0,
            right: WIDTH,
            bottom: HEIGHT,
        };
        if RegisterClassW(&class) == 0
            || AdjustWindowRectExForDpi(&mut area, style, 0, WS_EX_TOPMOST, GetDpiForSystem()) == 0
        {
            return;
        }
        let width = area.right - area.left;
        let height = area.bottom - area.top;
        let hwnd = CreateWindowExW(
            0,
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
        if hwnd.is_null() || SetTimer(hwnd, 1, 200, None) == 0 {
            return;
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        UpdateWindow(hwnd);
        let mut output = std::io::stdout().lock();
        let mut prev = String::new();
        let mut activated = None;
        let mut placed = None;
        let mut event = MSG::default();
        while IsWindow(hwnd) != 0 && start.elapsed() < Duration::from_secs(600) {
            match commands.try_recv() {
                Ok(Command::Test) => {
                    let mut state = STATE.get();
                    state.focus(GetForegroundWindow() == hwnd);
                    if !state.start() {
                        break;
                    }
                    STATE.set(state);
                    InvalidateRect(hwnd, null(), 0);
                    UpdateWindow(hwnd);
                }
                Ok(Command::Tick) => {
                    let mut state = STATE.get();
                    state.focus(GetForegroundWindow() == hwnd);
                    if !state.tick() {
                        break;
                    }
                    STATE.set(state);
                    InvalidateRect(hwnd, null(), 0);
                    UpdateWindow(hwnd);
                }
                Ok(Command::Next) => {
                    let mut state = STATE.get();
                    state.focus(GetForegroundWindow() == hwnd);
                    if !state.advance() {
                        break;
                    }
                    STATE.set(state);
                    InvalidateRect(hwnd, null(), 0);
                    UpdateWindow(hwnd);
                }
                Err(TryRecvError::Empty) => {}
                Ok(Command::Show) | Err(TryRecvError::Disconnected) => break,
            }
            // Place our sample once per presentation (Ready or Saved). A new
            // presentation is possible only after an actual matched click or
            // the client's acknowledged transition. Never reclaim lost focus.
            let state = STATE.get();
            let presentation = (state.completed, state.saved());
            if state.testing
                && state.wrong == 0
                && placed != Some(presentation)
                && GetForegroundWindow() == hwnd
                && STATE.get().losses == 0
                && activated.get_or_insert_with(Instant::now).elapsed()
                    >= Duration::from_millis(500)
            {
                if SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                ) == 0
                {
                    break;
                }
                placed = Some(presentation);
                activated = None;
            }
            let Some(data) = snapshot(hwnd) else { break };
            if data != prev {
                let eligible = if STATE.get().can_advance() {
                    hwnd as usize
                } else {
                    0
                };
                CAN_ADVANCE.store(eligible, Ordering::Release);
                if writeln!(output, "{data}")
                    .and_then(|_| output.flush())
                    .is_err()
                {
                    break;
                }
                prev = data;
            }
            if GetMessageW(&mut event, null_mut(), 0, 0) <= 0 {
                break;
            }
            TranslateMessage(&event);
            DispatchMessageW(&event);
        }
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
        let _ = writeln!(output, "{}", json!({"closed":true}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_timer_cannot_satisfy_a_click_or_advance() {
        let mut s = State::default();
        s.focus(true);
        assert!(!s.tick());
        assert!(s.start());
        assert!(s.tick());
        assert!(!s.tick());
        assert_eq!(s.total_clicks, 0);
        assert!(!s.saved());
        assert!(!s.advance());
        s.mouse(true, WIDTH / 2, OPEN);
        s.mouse(false, WIDTH / 2, OPEN);
        assert!(!s.saved());
        assert!(!s.advance());
    }

    #[test]
    fn setup_cannot_restart_a_test_or_clear_a_focus_loss() {
        let mut s = State::default();
        assert!(!s.start());
        s.focus(true);
        s.focus(false);
        s.focus(true);
        assert!(s.start());
        assert_eq!(s.startup_losses, 1);
        s.focus(false);
        s.focus(true);
        assert!(!s.start());
        assert_eq!(s.losses, 1);
    }

    #[test]
    fn only_complete_show_and_next_lines_are_accepted() {
        let mut input = b"show\nnext\r\n".as_slice();
        assert_eq!(command(&mut input), Some(Command::Show));
        assert_eq!(command(&mut input), Some(Command::Next));
        assert_eq!(command(&mut input), None);
        for invalid in ["", "show", "next ", "show more\n", "Next\n", "show\rX"] {
            assert_eq!(command(&mut invalid.as_bytes()), None);
        }
    }

    #[test]
    fn four_rounds_preserve_total_and_require_a_fresh_click_each_time() {
        let mut s = State::default();
        s.focus(true);
        assert!(s.start());
        for round in 1..=ROUNDS {
            assert_eq!(s.completed + 1, round);
            assert!(!s.advance());
            assert_eq!((s.downs, s.ups, s.clicks, s.wrong), (0, 0, 0, 0));
            s.mouse(true, WIDTH / 2, OPEN);
            assert!(!s.advance());
            s.mouse(false, WIDTH / 2, OPEN);
            assert_eq!(s.total_clicks, round);
            assert_eq!(s.advance(), round < ROUNDS);
        }
        assert!(s.saved());
        assert_eq!(s.total_clicks, ROUNDS);
    }

    #[test]
    fn restoring_focus_after_a_saved_click_cannot_rearm() {
        let mut s = State::default();
        s.focus(true);
        assert!(s.start());
        s.mouse(true, WIDTH / 2, OPEN);
        s.mouse(false, WIDTH / 2, OPEN);
        s.focus(false);
        assert!(!s.advance());
        s.focus(true);
        assert!(!s.advance());
        assert_eq!((s.total_clicks, s.losses), (1, 1));
    }

    #[test]
    fn exactly_one_matched_open_click_saves() {
        let mut s = State::default();
        s.focus(true);
        assert!(s.start());
        s.mouse(true, WIDTH / 2, OPEN);
        assert!(!s.saved());
        s.mouse(false, WIDTH / 2, OPEN);
        assert!(s.saved());
        s.mouse(true, WIDTH / 2, OPEN);
        s.mouse(false, WIDTH / 2, OPEN);
        assert!(!s.saved());
        assert!(!s.advance());
    }

    #[test]
    fn focus_loss_or_wrong_target_never_saves() {
        for (y, interrupt) in [(CLOSE, false), (OPEN, true)] {
            let mut s = State::default();
            s.focus(true);
            assert!(s.start());
            s.mouse(true, WIDTH / 2, OPEN);
            if interrupt {
                s.focus(false);
                s.focus(true);
            }
            s.mouse(false, WIDTH / 2, y);
            assert!(!s.saved());
            assert_eq!(s.wrong, 1);
            assert_eq!(s.losses, u32::from(interrupt));
            assert!(!s.advance());
        }
    }
}
