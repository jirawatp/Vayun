// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/NativeClientPoint.cs, Sources/Control/NativeAppDragInputWin32.cs, Sources/Control/NativeDragSession.cs, Sources/Control/NativeWindowWheel.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! From a point on the screen to the control of the target that gets it, and
//! the numbers in a message. Never asks which window is visible there.
use super::system::{Point, Win32};
use crate::desktop_driver::{
    directory::{
        events::{Registry, Watch},
        system::Hwnd,
        whole::Whole,
    },
    screen::Rect,
    wire::{Code, Failure, Result},
};
use std::sync::Arc;

const DEPTH: usize = 32;

pub(super) const fn unavailable(detail: &'static str) -> Failure {
    Failure::new(Code::InputUnavailable, detail)
}

pub(super) const ENDED: Failure = Failure::stale("the control that receives the input left its window");

/// One control of the bound window, or the window itself, for as long as it
/// lives.
#[derive(Clone)]
pub(super) struct Recipient {
    pub(super) hwnd: Hwnd,
    pub(super) thread: u32,
    /// In a store app that of the app, not of its frame.
    pub(super) pid: u32,
    root: Whole,
    watch: Arc<Watch>,
}

impl Recipient {
    pub(super) fn bind(win: &dyn Win32, registry: &Arc<Registry>, root: &Whole, hwnd: Hwnd) -> Result<Self> {
        // Watch first, so that an end while we look is noticed.
        let watch = Arc::new(registry.watch(hwnd));
        let (pid, thread) = win.owner(hwnd);
        let bound = Self {
            hwnd,
            thread,
            pid,
            root: root.clone(),
            watch,
        };
        bound.check(win)?;
        Ok(bound)
    }

    /// Still the same control of the same window, and we may send to it.
    /// Call it directly before every message.
    pub(super) fn check(&self, win: &dyn Win32) -> Result<()> {
        if !self.watch.reliable() {
            return Err(Failure::new(
                Code::ObservationIncomplete,
                "Windows does not report ended windows",
            ));
        }
        if !win.exists(self.hwnd)
            || self.watch.ended()
            || !win.inside(self.root.hwnd(), self.hwnd)
            || win.owner(self.hwnd) != (self.pid, self.thread)
            || !self.root.owns(self.hwnd, self.pid)
            || self.thread == 0
        {
            return Err(ENDED);
        }
        match win.permitted(self.hwnd) {
            Some(true) => Ok(()),
            Some(false) => Err(unavailable("the window runs with higher rights than this app")),
            None => Err(unavailable("Windows did not say which rights the window has")),
        }
    }
}

impl PartialEq for Recipient {
    fn eq(&self, other: &Self) -> bool {
        self.hwnd == other.hwnd
    }
}

/// WPF draws everything into one window and needs the real cursor. A menu
/// has its own message loop.
fn unsupported(class: &str) -> bool {
    class.starts_with("HwndWrapper[") || class == "#32768"
}

pub(super) fn to_client(win: &dyn Win32, window: Hwnd, screen: Point) -> Result<Point> {
    win.to_client(window, screen)
        .ok_or(unavailable("the point could not be converted for the window"))
}

/// Which control of `root` a press at this point goes to. A disabled one is
/// refused: a real click would not reach anything behind it either.
pub(super) fn recipient(win: &dyn Win32, registry: &Arc<Registry>, root: &Whole, screen: Point) -> Result<Recipient> {
    let mut window = root.hwnd();
    for _ in 0..DEPTH {
        let class = win.class(window).ok_or(ENDED)?;
        if unsupported(&class) {
            return Err(Failure::unsupported("this kind of window takes no background input"));
        }
        let ([x, y], [width, height]) = (to_client(win, window, screen)?, win.client(window).ok_or(ENDED)?);
        if !(0..width).contains(&x) || !(0..height).contains(&y) {
            return Err(unavailable("the point is outside the window's content"));
        }
        if !win.enabled(window) || !win.visible(window) {
            return Err(unavailable("the control at this point is disabled"));
        }
        match win.child_at(window, [x, y]) {
            Some(child) if child != window => {
                if !win.inside(root.hwnd(), child) {
                    return Err(unavailable("the point belongs to another window"));
                }
                window = child;
            }
            _ => return Recipient::bind(win, registry, root, window),
        }
    }
    Err(unavailable("the window changed while its control was looked up"))
}

/// Two signed 16-bit numbers in one message parameter. A larger value would
/// arrive as another point.
pub(super) fn pack([x, y]: Point) -> Result<isize> {
    match (i16::try_from(x), i16::try_from(y)) {
        (Ok(x), Ok(y)) => Ok(((i32::from(y) << 16) | i32::from(x as u16)) as isize),
        _ => Err(unavailable("the point does not fit into a mouse message")),
    }
}

/// The same point after the window was moved. Refused after a resize: then
/// something else is at this place.
pub(super) fn follow([x, y]: Point, was: Rect, now: Rect) -> Result<Point> {
    let moved = |axis: i32, was: i32, now: i32| i32::try_from(i64::from(axis) + i64::from(now) - i64::from(was));
    match (
        was.size() == now.size(),
        moved(x, was.left, now.left),
        moved(y, was.top, now.top),
    ) {
        (true, Ok(x), Ok(y)) if was.size().is_some() => Ok([x, y]),
        _ => Err(Failure::new(
            Code::SnapshotExpired,
            "the window was resized after the picture was taken",
        )),
    }
}

/// Only for the release of a drag: the window may have grown by it.
pub(super) fn shift([x, y]: Point, was: Rect, now: Rect) -> Point {
    let moved = |axis: i32, was: i32, now: i32| axis.saturating_add(now.saturating_sub(was));
    [moved(x, was.left, now.left), moved(y, was.top, now.top)]
}

/// One message per page. A page is three notches of a wheel.
pub(super) fn notches(pages: f64, forward: bool) -> Vec<i32> {
    let mut left = pages;
    let mut deltas = Vec::new();
    while left > 0.0 {
        let page = left.min(1.0);
        let delta = ((page * 360.0).round_ties_even() as i32).max(1);
        deltas.push(if forward { delta } else { -delta });
        left -= page;
    }
    deltas
}

/// The places a drag visits after its press. The last one is the end.
pub(super) fn path(from: Point, to: Point) -> Vec<Point> {
    let [from, to] = [from, to].map(|point| point.map(f64::from));
    let distance = (to[0] - from[0]).hypot(to[1] - from[1]);
    let count = (distance / 8.0).ceil().clamp(1.0, 60.0) as u32;
    let at = |step: u32, axis: usize| {
        (from[axis] + (to[axis] - from[axis]) * f64::from(step) / f64::from(count)).round_ties_even() as i32
    };
    (1..=count).map(|step| [at(step, 0), at(step, 1)]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_are_packed_as_two_signed_halves() {
        assert_eq!(pack([0, 0]), Ok(0));
        assert_eq!(pack([10, 20]), Ok(0x0014_000a));
        assert_eq!(pack([-1, 0]), Ok(0xffff));
        assert_eq!(pack([0, -1]), Ok(-0x1_0000));
        assert_eq!(pack([-2, -3]), Ok(0xfffd_fffe_u32 as i32 as isize));
        assert_eq!(pack([32_767, -32_768]), Ok(0x8000_7fff_u32 as i32 as isize));
        for outside in [[32_768, 0], [-32_769, 0], [0, 32_768], [0, i32::MIN]] {
            assert_eq!(pack(outside).unwrap_err().code, Code::InputUnavailable);
        }
    }

    #[test]
    fn a_page_is_three_notches_and_fractions_round_to_even() {
        assert_eq!(notches(1.0, true), [360]);
        assert_eq!(notches(10.0, false), [-360; 10]);
        assert_eq!(notches(2.5, false), [-360, -360, -180]);
        assert_eq!(notches(0.0125, true), [4], "4.5 goes to the even side");
        assert_eq!(notches(0.0001, true), [1], "never nothing");
    }

    /// The step counts of the driver's AppHeldDragTests.cs.
    #[test]
    fn a_drag_has_one_step_for_eight_pixels_and_at_most_sixty() {
        assert_eq!(path([0, 0], [8, 0]), [[8, 0]]);
        assert_eq!(path([0, 0], [9, 0]).len(), 2);
        assert_eq!(path([0, 0], [1, 1]), [[1, 1]]);
        assert_eq!(path([0, 0], [480, 0]).len(), 60);
        let long = path([-1000, 5], [3000, 2000]);
        assert_eq!((long.len(), long.last()), (60, Some(&[3000, 2000])));
        // 2.5 and 7.5 go to the even side.
        assert_eq!(path([0, 0], [10, 0]), [[5, 0], [10, 0]]);
        assert_eq!(path([0, 0], [5, 15]), [[2, 8], [5, 15]]);
        let far = path([i32::MIN, 0], [i32::MAX, 0]);
        assert_eq!(far.last(), Some(&[i32::MAX, 0]));
    }

    #[test]
    fn a_point_follows_a_moved_window_and_not_a_resized_one() {
        let rect = |left, top, width, height| Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        let was = rect(100, 100, 50, 40);
        assert_eq!(follow([120, 110], was, was), Ok([120, 110]));
        assert_eq!(follow([120, 110], was, rect(-300, 90, 50, 40)), Ok([-280, 100]));
        assert_eq!(
            follow([120, 110], was, rect(100, 100, 51, 40)).unwrap_err().code,
            Code::SnapshotExpired
        );
        let empty = rect(0, 0, 0, 0);
        assert!(follow([0, 0], empty, empty).is_err());
        assert!(follow([i32::MAX, 0], was, rect(i32::MAX - 60, 0, 50, 40)).is_err());
    }
}
