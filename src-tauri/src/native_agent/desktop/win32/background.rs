//! Non-activating interlocks for a single native caption resolved by the driver.
//! No activation, accessibility lookup or foreground fallback.
mod beside;
mod editor;
mod press;
mod receiver;
pub(in crate::native_agent::desktop) use editor::Editor;
#[cfg(test)]
pub(in crate::native_agent::desktop) use press::tests as press_for_test;
pub(in crate::native_agent::desktop) use press::{Live, Press, Windows};
pub(in crate::native_agent::desktop) use receiver::Receiver;

use super::{
    bounds, check_integrity, frame, process_name, uncloaked, GetForegroundWindow, Image, IsWindowEnabled, Result, STALE,
};
use crate::store_app::{content, Content};
use std::ptr::{null, null_mut};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetAncestor, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, GA_ROOT,
};

#[derive(Clone, PartialEq, Eq)]
pub(in crate::native_agent::desktop) struct BackgroundWindow {
    hwnd: usize,
    pid: u32,
    /// The store app in this window, if it is the frame of one.
    app: Option<Content>,
    title: String,
    process: String,
    rect: [i32; 4],
    extended: [i32; 4],
}

fn same_rectangle([x, y, width, height]: [i32; 4], rect: [i32; 4], extended: [i32; 4]) -> Result<()> {
    let pixels = [
        x,
        y,
        x.checked_add(width).ok_or(STALE)?,
        y.checked_add(height).ok_or(STALE)?,
    ];
    if width > 0 && height > 0 && (pixels == rect || pixels == extended) {
        Ok(())
    } else {
        Err(STALE)
    }
}

fn owner_allowed(pid: u32, own: u32, limit: Option<&std::ffi::OsStr>) -> bool {
    pid != 0 && pid != own && limit.is_none_or(|s| s.to_str().and_then(|id| id.parse::<u32>().ok()) == Some(pid))
}

impl BackgroundWindow {
    pub(in crate::native_agent::desktop) fn get(title: &str, process: &str) -> Result<Self> {
        if title.trim().is_empty() || title.encode_utf16().count() > 4094 || title.chars().any(char::is_control) {
            return Err(STALE);
        }
        let needle: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let mut pid = 0;
        let mut caption = [0u16; 4096];
        // SAFETY: FindWindowExW receives a nul-terminated caption and only
        // borrowed HWNDs. The stack buffers outlive the calls. Compare the
        // exact title again because FindWindowExW ignores case.
        let hwnd = unsafe {
            let hwnd = FindWindowExW(null_mut(), null_mut(), null(), needle.as_ptr());
            if hwnd.is_null()
                || !FindWindowExW(null_mut(), hwnd, null(), needle.as_ptr()).is_null()
                || GetAncestor(hwnd, GA_ROOT) != hwnd
                || IsIconic(hwnd) != 0
                || IsWindowVisible(hwnd) == 0
                || GetWindowThreadProcessId(hwnd, &mut pid) == 0
                || !owner_allowed(
                    pid,
                    std::process::id(),
                    std::env::var_os("VAYUN_FOREGROUND_PID").as_deref(),
                )
            {
                return Err(STALE);
            }
            let n = GetWindowTextW(hwnd, caption.as_mut_ptr(), caption.len() as i32);
            if n <= 0 || caption.get(..n as usize) != Some(&needle[..needle.len() - 1]) {
                return Err(STALE);
            }
            hwnd
        };
        if !uncloaked(hwnd)? || !process_name(pid)?.eq_ignore_ascii_case(process) {
            return Err(STALE);
        }
        check_integrity(pid)?;
        let app = content(hwnd as usize);
        if let Some(app) = app {
            check_integrity(app.pid)?;
        }
        Ok(Self {
            hwnd: hwnd as usize,
            pid,
            app,
            title: title.to_owned(),
            process: process.to_owned(),
            rect: bounds(hwnd)?,
            extended: frame(hwnd)?,
        })
    }

    pub(in crate::native_agent::desktop) fn identity(&self) -> (usize, u32) {
        (self.hwnd, self.pid)
    }

    /// The very same window, which may have another title or size by now. The
    /// frame of a store app is another one with another app in it.
    pub(in crate::native_agent::desktop) fn same(&self, other: &Self) -> bool {
        self.identity() == other.identity() && self.process == other.process && self.app == other.app
    }

    /// Whether the store app in this frame is still the one of the read.
    pub(in crate::native_agent::desktop) fn same_app(&self) -> bool {
        content(self.hwnd) == self.app
    }

    pub(in crate::native_agent::desktop) fn check(&self, image: &Image) -> Result<()> {
        same_rectangle(image.rect, self.rect, self.extended)?;
        if &Self::get(&self.title, &self.process)? != self {
            return Err(STALE);
        }
        Ok(())
    }

    /// A text box of this window on the desktop: left, top, width and height.
    pub(in crate::native_agent::desktop) fn place(&self, editor: &Editor) -> Option<[i32; 4]> {
        let [x, y, width, height] = editor.area();
        Some([
            self.rect[0].checked_add(x)?,
            self.rect[1].checked_add(y)?,
            width,
            height,
        ])
    }

    pub(in crate::native_agent::desktop) fn check_directed(&self, image: &Image) -> Result<()> {
        self.check(image)?;
        self.covered().then_some(()).ok_or(STALE)
    }

    /// Another program is in front, and this window takes input.
    fn covered(&self) -> bool {
        // SAFETY: Re-query the current foreground without activating either
        // window. A disabled owner may have a modal child taking its input.
        let mut owner = 0;
        unsafe {
            let front = GetForegroundWindow();
            !front.is_null()
                && front as usize != self.hwnd
                && GetWindowThreadProcessId(front, &mut owner) != 0
                && owner != 0
                && owner != self.pid
                && IsWindowEnabled(self.hwnd as _) != 0
                && GetForegroundWindow() == front
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_background_read_still_respects_the_isolated_process_and_excludes_self() {
        assert!(owner_allowed(12, 11, None));
        assert!(owner_allowed(12, 11, Some("12".as_ref())));
        assert!(!owner_allowed(12, 11, Some("13".as_ref())));
        assert!(!owner_allowed(12, 11, Some("".as_ref())));
        assert!(!owner_allowed(11, 11, None));
        assert!(!owner_allowed(0, 11, None));
    }

    #[test]
    fn only_exact_native_or_compositor_geometry_can_be_shared() {
        let check = |image| same_rectangle(image, [-50, 0, 50, 60], [-49, 1, 49, 59]);
        assert!(check([-50, 0, 100, 60]).is_ok());
        assert!(check([-49, 1, 98, 58]).is_ok());
        for rect in [[-50, 0, 99, 60], [-50, 1, 100, 60], [0, 0, 0, 0], [i32::MAX, 0, 1, 1]] {
            assert!(check(rect).is_err());
        }
    }
}
