//! Only in tests. Wine has no capture of a window, so a test window can ask for
//! a painted picture there. Everything before and after the pixels stays real.
//! All other windows go to the compositor, and on Windows every window does.
use super::{
    place, unavailable,
    worker::{Pixels, Source},
    Surface,
};
use crate::desktop_driver::{
    directory::identity::Window,
    request::{Request, Settle},
    screen::Rect,
    testbed::{pixel, wine, PICTURE},
    wire::{Failure, Result},
};
use std::sync::Arc;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetPropW};

pub(super) struct Painted {
    pub(super) real: Box<dyn Source>,
    pub(super) surface: Arc<dyn Surface>,
}

impl Source for Painted {
    fn prepare(&mut self, window: &Window, settle: &Settle, request: &Request) -> Result<bool> {
        match wine() {
            true => Ok(false),
            false => self.real.prepare(window, settle, request),
        }
    }

    fn forget(&mut self) {
        self.real.forget();
    }

    fn limit(&mut self, max: u32) {
        self.real.limit(max);
    }

    fn grab(&mut self, window: &Window, request: &Request) -> Result<Pixels> {
        let hwnd = window.hwnd();
        // SAFETY: a static name. The value is a number, nothing is behind it.
        let number = unsafe { GetPropW(hwnd.raw(), PICTURE) }.addr() as u32;
        if number == 0 || !wine() {
            return self.real.grab(window, request);
        }
        let bounds = self.surface.bounds(hwnd);
        let size = bounds.and_then(|area| area.size()).ok_or(unavailable("no size"))?;
        let area = place(size, self.surface.frame(hwnd), bounds)?;
        let [width, height] = size;
        let row = |y: u32| (0..width).map(move |x| pixel(x, y, number));
        Ok(Pixels {
            area,
            rgb: (0..height).flat_map(row).collect(),
        })
    }

    fn sound(&mut self, failure: &Failure) -> bool {
        self.real.sound(failure)
    }

    /// A plain screen with the window in front on it, if that is a painted one.
    fn grab_display(&mut self, area: Rect, request: &Request) -> Result<Pixels> {
        if !wine() {
            return self.real.grab_display(area, request);
        }
        // SAFETY: no arguments, then a static name. The value is a number.
        let (front, number) = unsafe {
            let front = GetForegroundWindow();
            (front, GetPropW(front, PICTURE).addr() as u32)
        };
        let painted = self.surface.bounds(front.into()).filter(|_| number != 0);
        let at = |x: i32, y: i32| match painted {
            Some(window) if window.contains([x, y]) => pixel(x.abs_diff(window.left), y.abs_diff(window.top), number),
            _ => pixel(0, 0, 1),
        };
        let row = |y: i32| (area.left..area.right).map(move |x| at(x, y));
        Ok(Pixels {
            area,
            rgb: (area.top..area.bottom).flat_map(row).collect(),
        })
    }
}
