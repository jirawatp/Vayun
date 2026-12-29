//! The person goes on working while a covered window gets input. These looks
//! tell whether they work in that very window. No key is looked at.
use super::{press::MOUSE_BUTTONS, BackgroundWindow, Image, Result, STALE};
use crate::native_agent::desktop::win32::cursor;
use std::{mem::size_of, ptr::null_mut, time::Duration};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    UI::{
        Input::KeyboardAndMouse::GetAsyncKeyState,
        WindowsAndMessaging::{
            GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, WindowFromPhysicalPoint,
            GA_ROOT, GUITHREADINFO,
        },
    },
};

const LOOKS: usize = 10;
const TURN: Duration = Duration::from_millis(10);

/// Windows has no window in front for a moment while the person changes it.
/// That says nothing about the covered window, so look again, but not for long.
pub(super) fn front() -> HWND {
    for _ in 1..LOOKS {
        // SAFETY: reads one window number.
        let front = unsafe { GetForegroundWindow() };
        if !front.is_null() {
            return front;
        }
        std::thread::sleep(TURN);
    }
    null_mut()
}

impl BackgroundWindow {
    /// What has the focus inside this window, whatever is in front. Zero: nothing.
    pub(in crate::native_agent::desktop) fn focus(&self) -> Result<usize> {
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: a borrowed window number, then its thread, which is never
        // zero here, and a buffer that states its size.
        let read = unsafe {
            let thread = GetWindowThreadProcessId(self.hwnd as HWND, null_mut());
            thread != 0 && GetGUIThreadInfo(thread, &mut gui) != 0
        };
        read.then_some(gui.hwndFocus as usize).ok_or(STALE)
    }

    /// The person holds a mouse button down over this window. In doubt they do.
    pub(in crate::native_agent::desktop) fn pressed(&self) -> bool {
        // SAFETY: a value-only query for each button.
        if MOUSE_BUTTONS
            .iter()
            .all(|button| unsafe { GetAsyncKeyState(*button) } >= 0)
        {
            return false;
        }
        cursor().map_or(true, |[x, y]| {
            // SAFETY: a point by value, and the window number it gives.
            unsafe { GetAncestor(WindowFromPhysicalPoint(POINT { x, y }), GA_ROOT) as usize == self.hwnd }
        })
    }

    /// As `check_directed`, while the person may change to another window.
    pub(in crate::native_agent::desktop) fn check_beside(&self, image: &Image) -> Result<()> {
        for _ in 0..3 {
            self.check(image)?;
            let before = front();
            if self.covered() {
                return Ok(());
            }
            // SAFETY: reads one window number.
            if unsafe { GetForegroundWindow() } == before {
                break;
            }
        }
        Err(STALE)
    }
}
