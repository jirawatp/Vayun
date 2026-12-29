//! What Windows says of a point on the whole screen: which window is there and
//! whose it is. Also the proof, right before a click, that it still is.
use super::{
    bounds, check_cancel, check_integrity, hand_at_rest, input_tick, ours, part, process_name, still, uncloaked, Image, Result, BUSY,
};
use crate::store_app::Content;
use std::{sync::atomic::AtomicBool, time::Instant};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    UI::WindowsAndMessaging::{
        GetAncestor, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, WindowFromPhysicalPoint, GA_ROOT, GWL_EXSTYLE, GW_HWNDNEXT, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    },
};

const NOBODY: &str = "No window that takes a click is at this point. Read the screen again. No input was sent.";
const OURS: &str = "Vayun's own window covers this point. Move it and read the screen again. No input was sent.";
const GONE: &str = "Another window is at this point now. Read the screen again. No input was sent.";

fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: a borrowed window number that Windows checks, and one output.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

fn class(window: HWND) -> String {
    let mut name = [0u16; 256];
    // SAFETY: the buffer has the length that is passed.
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0).min(name.len())])
}

/// The windows from this one down that a person can see, without our own.
fn down(first: HWND) -> impl Iterator<Item = HWND> {
    // SAFETY: borrowed window numbers that Windows checks. The order can
    // change meanwhile, so the walk is bounded.
    let next = |window: &HWND| Some(unsafe { GetWindow(*window, GW_HWNDNEXT) }).filter(|next| !next.is_null());
    let first = Some(first).filter(|window| !window.is_null());
    let seen = |window: &HWND| unsafe { IsWindowVisible(*window) != 0 && IsIconic(*window) == 0 };
    std::iter::successors(first, next)
        .take(512)
        .filter(move |window| seen(window) && !ours(owner(*window)) && uncloaked(*window) == Ok(true))
}

fn style(window: HWND) -> u32 {
    // SAFETY: a borrowed window number and a constant.
    unsafe { GetWindowLongW(window, GWL_EXSTYLE) as u32 }
}

/// The window in front, for the choice of a display, and its program. If that
/// is Vayun itself, the first one below that does not always stay on top.
pub(in super::super) fn front() -> Option<([i32; 4], String)> {
    // SAFETY: no arguments. The number is only borrowed.
    let first = unsafe { GetForegroundWindow() };
    let over = !first.is_null() && ours(owner(first));
    let window = down(first).find(|window| !over || style(*window) & WS_EX_TOPMOST == 0)?;
    let content = crate::store_app::content(window as usize);
    let program = process_name(content.map_or(owner(window), |app| app.pid)).ok()?;
    Some((bounds(window).ok()?, program))
}

/// The window under a point of the desktop, of whichever program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Over {
    at: [i32; 2],
    window: usize,
    pid: u32,
    content: Option<Content>,
    program: String,
    part: &'static str,
}

impl Over {
    /// What a click there would reach now.
    fn at(at: [i32; 2]) -> Result<Self> {
        let [x, y] = at;
        // SAFETY: plain values, and borrowed window numbers.
        let (hit, root) = unsafe {
            let hit = WindowFromPhysicalPoint(POINT { x, y });
            (hit, GetAncestor(hit, GA_ROOT))
        };
        if hit.is_null() || root.is_null() {
            return Err(NOBODY);
        }
        if ours(owner(hit)) || ours(owner(root)) {
            return Err(OURS);
        }
        let over = Self::of(root, at)?;
        // As for the window in front: a window of a second program inside is
        // proved only for a store app.
        if !part(over.pid, over.content, hit, owner(hit)) {
            return Err(NOBODY);
        }
        Ok(over)
    }

    /// The same for the question. The bar can be over the point now and is out
    /// of the way of an approved click, so look below it. The click itself is
    /// checked with `at`.
    pub(in super::super) fn below(at: [i32; 2]) -> Result<Self> {
        match Self::at(at) {
            Err(OURS) => {
                let [x, y] = at;
                // SAFETY: no arguments, plain values and a borrowed number.
                let top = unsafe { GetAncestor(WindowFromPhysicalPoint(POINT { x, y }), GA_ROOT) };
                let inside = |window: &HWND| {
                    bounds(*window).is_ok_and(|[l, t, r, b]| (l..r).contains(&x) && (t..b).contains(&y))
                        && style(*window) & WS_EX_TRANSPARENT == 0
                };
                Self::of(down(top).find(inside).ok_or(OURS)?, at)
            }
            other => other,
        }
    }

    fn of(root: HWND, at: [i32; 2]) -> Result<Self> {
        let (pid, content) = (owner(root), crate::store_app::content(root as usize));
        let part = match class(root).as_str() {
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" => " (the Windows taskbar)",
            "Progman" | "WorkerW" => " (the Windows desktop)",
            "NotifyIconOverflowWindow" | "TopLevelWindowForOverflowXamlIsland" => " (the hidden icons of the taskbar)",
            _ => "",
        };
        Ok(Self {
            at,
            window: root as usize,
            pid,
            content,
            program: process_name(content.map_or(pid, |app| app.pid)).map_err(|_| NOBODY)?,
            part,
        })
    }

    /// The program's file name, and what part of Windows it is there. Windows
    /// says both, never the window.
    pub(in super::super) fn name(&self) -> String {
        format!("{}{}", self.program, self.part)
    }

    pub(in super::super) fn point(&self) -> [i32; 2] {
        self.at
    }

    /// Window numbers have 32 bits. Windows keeps their sign.
    pub(in super::super) fn identity(&self) -> (u32, u32) {
        (self.window as u32, self.pid)
    }
}

/// Goes with the click to the pipe, where it is checked once more.
pub(in super::super) struct OverGuard {
    pub(in super::super) over: Over,
    captured: Instant,
    tick: u32,
}

impl OverGuard {
    pub(in super::super) fn arm(over: Over, captured: Instant, cancel: &AtomicBool) -> Result<Self> {
        hand_at_rest(cancel)?;
        let tick = input_tick()?;
        let guard = Self { over, captured, tick };
        guard.check()?;
        check_integrity(guard.over.pid)?;
        if let Some(app) = guard.over.content {
            check_integrity(app.pid)?;
        }
        still(tick, cancel)?;
        guard.check()?;
        check_cancel(cancel)?;
        Ok(guard)
    }

    pub(in super::super) fn check(&self) -> Result<()> {
        Image::fresh(self.captured)?;
        if input_tick()? != self.tick {
            return Err(BUSY);
        }
        if Over::at(self.over.at)? != self.over {
            return Err(GONE);
        }
        Ok(())
    }
}
