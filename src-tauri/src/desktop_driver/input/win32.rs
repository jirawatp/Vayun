// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/System/Native.cs, Sources/Control/NativePointerWin32.cs, Sources/Contracts/NativeKeyboardPorts.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The real mouse and keyboard behind `System`.
use super::{
    keys::extended,
    send::Event,
    system::{Answer, DoubleClick, Point, Queue, System},
};
use crate::desktop_driver::{
    directory::{
        system::{Hwnd, System as _},
        win32::Live as Windows,
    },
    screen::Rect,
};
use std::{ptr::null_mut, time::Duration};
use windows_sys::Win32::{
    Foundation::{GetLastError, SetLastError, ERROR_TIMEOUT, HWND, POINT, RECT},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetDoubleClickTime, IsWindowEnabled, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD,
            INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE,
            MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
            MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT,
        },
        WindowsAndMessaging::{
            GetClassNameW, GetClipCursor, GetGUIThreadInfo, GetPhysicalCursorPos, GetSystemMetrics,
            GetWindowDisplayAffinity, GetWindowLongW, GetWindowRect, IsIconic, SendMessageTimeoutW,
            SystemParametersInfoW, WindowFromPhysicalPoint, ES_PASSWORD, GUITHREADINFO, GWL_STYLE, SMTO_BLOCK,
            SMTO_ERRORONEXIT, SM_CXDOUBLECLK, SM_CYDOUBLECLK, SM_SWAPBUTTON, SPI_GETMOUSEWHEELROUTING, WDA_NONE,
            WM_NULL,
        },
    },
};

/// `SPI_GETMOUSEWHEELROUTING`: to the window under the cursor. The other two
/// send the wheel to the keyboard focus.
const UNDER_CURSOR: u32 = 2;

pub(super) struct Live;

fn mouse([dx, dy]: Point, data: i32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                // The wheel's distance keeps its sign in these bits.
                mouseData: data.cast_unsigned(),
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn keyboard(code: u16, scan: u16, flags: u32, down: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                wScan: scan,
                dwFlags: if down { flags } else { flags | KEYEVENTF_KEYUP },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn input(event: Event) -> INPUT {
    const HERE: Point = [0, 0];
    match event {
        Event::Move(to) => mouse(to, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
        Event::Button { right, down } => {
            let flags = match (right, down) {
                (false, true) => MOUSEEVENTF_LEFTDOWN,
                (false, false) => MOUSEEVENTF_LEFTUP,
                (true, true) => MOUSEEVENTF_RIGHTDOWN,
                (true, false) => MOUSEEVENTF_RIGHTUP,
            };
            mouse(HERE, 0, flags)
        }
        Event::Wheel { sideways, delta } => {
            let flags = if sideways {
                MOUSEEVENTF_HWHEEL
            } else {
                MOUSEEVENTF_WHEEL
            };
            mouse(HERE, delta, flags)
        }
        Event::Key { code, down } => {
            let flags = if extended(code) { KEYEVENTF_EXTENDEDKEY } else { 0 };
            keyboard(code, 0, flags, down)
        }
        Event::Unit { unit, down } => keyboard(0, unit, KEYEVENTF_UNICODE, down),
    }
}

fn window(raw: HWND) -> Option<Hwnd> {
    (!raw.is_null()).then(|| raw.into())
}

fn area(rect: RECT) -> Rect {
    Rect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

impl System for Live {
    fn send(&self, events: &[Event]) -> usize {
        let inputs: Vec<INPUT> = events.iter().copied().map(input).collect();
        // A batch holds at most ten events.
        let (Ok(count), Ok(size)) = (u32::try_from(inputs.len()), i32::try_from(size_of::<INPUT>())) else {
            return 0;
        };
        // SAFETY: `count` complete records of the size Windows is told. It
        // reads them during the call and keeps nothing.
        unsafe { SendInput(count, inputs.as_ptr(), size) as usize }
    }

    fn held(&self, key: u16) -> bool {
        // SAFETY: a plain number. The top bit, the sign, means down.
        unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
    }

    fn swapped(&self) -> bool {
        // SAFETY: a plain number.
        unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 }
    }

    fn double_click(&self) -> DoubleClick {
        // SAFETY: plain numbers.
        unsafe {
            DoubleClick {
                time: GetDoubleClickTime(),
                size: [GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK)],
            }
        }
    }

    fn cursor(&self) -> Option<Point> {
        let mut point = POINT::default();
        // SAFETY: one exclusive, valid buffer.
        (unsafe { GetPhysicalCursorPos(&mut point) } != 0).then_some([point.x, point.y])
    }

    fn clip(&self) -> Option<Rect> {
        let mut rect = RECT::default();
        // SAFETY: one exclusive, valid buffer.
        (unsafe { GetClipCursor(&mut rect) } != 0).then(|| area(rect))
    }

    fn foreground(&self) -> Option<Hwnd> {
        Windows.foreground()
    }

    fn queue(&self) -> Option<Queue> {
        let mut info = GUITHREADINFO {
            cbSize: u32::try_from(size_of::<GUITHREADINFO>()).ok()?,
            ..Default::default()
        };
        // SAFETY: one exclusive, valid buffer that states its size. Zero asks
        // for the thread of the foreground window.
        (unsafe { GetGUIThreadInfo(0, &mut info) } != 0).then(|| Queue {
            focus: window(info.hwndFocus),
            capture: window(info.hwndCapture),
        })
    }

    fn hit(&self, [x, y]: Point) -> Option<Hwnd> {
        // SAFETY: two plain numbers.
        window(unsafe { WindowFromPhysicalPoint(POINT { x, y }) })
    }

    fn root(&self, window: Hwnd) -> Option<Hwnd> {
        Windows.root(window)
    }

    fn pid(&self, window: Hwnd) -> u32 {
        Windows.owner(window).0
    }

    fn shown(&self, window: Hwnd) -> bool {
        // SAFETY: Windows checks the window number.
        Windows.visible(window) && unsafe { IsIconic(window.raw()) } == 0
    }

    fn enabled(&self, window: Hwnd) -> bool {
        // SAFETY: Windows checks the window number.
        unsafe { IsWindowEnabled(window.raw()) != 0 }
    }

    fn rect(&self, window: Hwnd) -> Option<Rect> {
        let mut rect = RECT::default();
        // SAFETY: Windows checks the window number. One valid buffer.
        (unsafe { GetWindowRect(window.raw(), &mut rect) } != 0).then(|| area(rect))
    }

    fn dpi(&self, window: Hwnd) -> u32 {
        // SAFETY: Windows checks the window number.
        unsafe { GetDpiForWindow(window.raw()) }
    }

    fn protected(&self, window: Hwnd) -> bool {
        let mut affinity = WDA_NONE;
        // SAFETY: Windows checks the window number. One valid buffer.
        let known = unsafe { GetWindowDisplayAffinity(window.raw(), &mut affinity) } != 0;
        known && affinity != WDA_NONE
    }

    fn drivable(&self, pid: u32) -> bool {
        pid != 0 && crate::native_agent::check_integrity(pid).is_ok()
    }

    fn password(&self, window: Hwnd) -> bool {
        let mut name = [0; 64];
        // SAFETY: Windows checks the window number. The buffer is valid for
        // the length it is given with. Neither call sends a message.
        let (length, style) = unsafe {
            (
                GetClassNameW(window.raw(), name.as_mut_ptr(), name.len() as i32),
                GetWindowLongW(window.raw(), GWL_STYLE),
            )
        };
        let name = name.get(..usize::try_from(length).unwrap_or(0)).unwrap_or_default();
        // Also a class derived from the system's one, such as `TEdit`. In
        // other classes this bit means something else.
        String::from_utf16_lossy(name).to_ascii_lowercase().contains("edit") && style & ES_PASSWORD != 0
    }

    fn wheel_follows_cursor(&self) -> bool {
        let mut routing = 0u32;
        // SAFETY: this query writes one 32-bit number to a valid buffer.
        let known = unsafe { SystemParametersInfoW(SPI_GETMOUSEWHEELROUTING, 0, (&raw mut routing).cast(), 0) } != 0;
        known && routing == UNDER_CURSOR
    }

    fn answers(&self, window: Hwnd, limit: Duration) -> Answer {
        let limit = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX).max(1);
        // SAFETY: Windows checks the window number. The message carries no
        // pointer and no result is asked for. The error is read at once.
        unsafe {
            SetLastError(0);
            let flags = SMTO_BLOCK | SMTO_ERRORONEXIT;
            if SendMessageTimeoutW(window.raw(), WM_NULL, 0, 0, flags, limit, null_mut()) != 0 {
                return Answer::Handled;
            }
            match GetLastError() {
                ERROR_TIMEOUT => Answer::TimedOut,
                _ => Answer::Failed,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// type, two coordinates or key and scan code, data, flags
    fn parts(event: Event) -> (u32, [i32; 2], u32, u32) {
        let input = input(event);
        // SAFETY: the type says which record was written, and all of it was.
        unsafe {
            match input.r#type {
                INPUT_MOUSE => {
                    let mi = input.Anonymous.mi;
                    assert_eq!((mi.time, mi.dwExtraInfo), (0, 0));
                    (0, [mi.dx, mi.dy], mi.mouseData, mi.dwFlags)
                }
                _ => {
                    let ki = input.Anonymous.ki;
                    assert_eq!((ki.time, ki.dwExtraInfo), (0, 0));
                    (1, [ki.wVk.into(), ki.wScan.into()], 0, ki.dwFlags)
                }
            }
        }
    }

    /// Windows gives no answer for this one, as it may for an ordinary window.
    #[test]
    fn a_window_that_windows_says_nothing_about_is_not_called_protected() {
        assert!(!Live.protected(Hwnd(0)));
    }

    #[test]
    fn every_event_has_the_record_of_the_original() {
        let button = |right, down| Event::Button { right, down };
        let wheel = |sideways, delta| Event::Wheel { sideways, delta };
        let key = |code, down| Event::Key { code, down };
        let unit = |unit, down| Event::Unit { unit, down };
        for (event, expected) in [
            (Event::Move([7, 65535]), (0, [7, 65535], 0, 0xc001)),
            (button(false, true), (0, [0, 0], 0, 2)),
            (button(false, false), (0, [0, 0], 0, 4)),
            (button(true, true), (0, [0, 0], 0, 8)),
            (button(true, false), (0, [0, 0], 0, 16)),
            (wheel(false, 360), (0, [0, 0], 360, 0x800)),
            (wheel(true, -360), (0, [0, 0], 0xffff_fe98, 0x1000)),
            (key(17, true), (1, [17, 0], 0, 0)),
            (key(17, false), (1, [17, 0], 0, 2)),
            (key(37, true), (1, [37, 0], 0, 1)),
            (key(91, false), (1, [91, 0], 0, 3)),
            (unit(0xe01, true), (1, [0, 0xe01], 0, 4)),
            (unit(0xe01, false), (1, [0, 0xe01], 0, 6)),
        ] {
            assert_eq!(parts(event), expected, "{event:?}");
        }
        assert_eq!(size_of::<INPUT>(), 40);
    }
}
