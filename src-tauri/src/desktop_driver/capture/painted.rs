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
    request::Request,
    testbed::{pixel, wine, PICTURE},
    wire::Result,
};
use std::sync::Arc;
use windows_sys::Win32::UI::WindowsAndMessaging::GetPropW;

pub(super) struct Painted {
    pub(super) real: Box<dyn Source>,
    pub(super) surface: Arc<dyn Surface>,
}

impl Source for Painted {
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
}
