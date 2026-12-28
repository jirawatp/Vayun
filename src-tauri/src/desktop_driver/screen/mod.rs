// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/NativePointerWin32.cs, Sources/Control/NativeDragInputWin32.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The desktop as a whole: is it ours to use right now, how are its displays
//! arranged, and who may send input. Shared by capture and both input parts.
use super::{
    request::Request,
    wire::{Code, Failure, Result},
};
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) mod win32;

/// Physical pixels. `right` and `bottom` are outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rect {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) right: i32,
    pub(crate) bottom: i32,
}

#[allow(dead_code, reason = "used by the capture and input parts")]
impl Rect {
    pub(crate) fn contains(&self, [x, y]: [i32; 2]) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }

    /// `None` when it is empty or turned around.
    pub(crate) fn size(&self) -> Option<[u32; 2]> {
        let width = i64::from(self.right) - i64::from(self.left);
        let height = i64::from(self.bottom) - i64::from(self.top);
        match (u32::try_from(width), u32::try_from(height)) {
            (Ok(width), Ok(height)) if width > 0 && height > 0 => Some([width, height]),
            _ => None,
        }
    }
}

/// How the displays are arranged. A point taken from a picture is only valid
/// while this stays equal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    /// The box around all displays. Parts of it can belong to none.
    pub(crate) canvas: Rect,
    /// Device name and area, ordered by name.
    pub(crate) displays: Vec<(String, Rect)>,
}

#[allow(dead_code, reason = "used by the capture and input parts")]
impl Layout {
    pub(crate) fn new(canvas: Rect, mut displays: Vec<(String, Rect)>) -> Result<Self> {
        displays.sort_by(|a, b| a.0.cmp(&b.0));
        let unique = displays.windows(2).all(|pair| pair[0].0 != pair[1].0);
        let sized = displays.iter().all(|(_, area)| area.size().is_some());
        if !(1..=32).contains(&displays.len()) || !unique || !sized || canvas.size().is_none() {
            return Err(Failure::new(
                Code::ObservationUnavailable,
                "the display layout could not be read",
            ));
        }
        Ok(Self { canvas, displays })
    }

    /// On a real display, not in a gap between two of different size: Windows
    /// would move the cursor to another place there.
    pub(crate) fn shows(&self, point: [i32; 2]) -> bool {
        self.displays.iter().any(|(_, area)| area.contains(point))
    }
}

/// The right to send input, shared by all computer-use drivers of this
/// person. Release it on the thread that took it. Dropping releases too.
pub(crate) trait Lease {
    /// `false`: Windows did not confirm it. The driver must then stop.
    fn release(&mut self) -> bool;
}

pub(crate) trait Desktop {
    /// The unlocked desktop that receives the person's input is the one this
    /// thread belongs to. Unknown is `false`.
    fn interactive(&self) -> bool;
    /// The lid is closed and the display is off. Unknown is `false`.
    fn asleep(&self) -> bool;
    #[allow(dead_code, reason = "used by the capture and input parts")]
    fn layout(&self) -> Result<Layout>;
    /// Waits for other drivers until the request stops.
    fn lease(&self, request: &Request) -> Result<Box<dyn Lease>>;
}

/// Call before and after a capture, and directly before input.
#[allow(dead_code, reason = "used by the capture and input parts")]
pub(crate) fn require_interactive(desktop: &dyn Desktop, request: &Request) -> Result<()> {
    request.check()?;
    match desktop.interactive() {
        true => Ok(()),
        false => Err(Failure::new(
            Code::DesktopUnavailable,
            "this needs the unlocked interactive desktop",
        )),
    }
}

/// Call directly before input, in addition to `require_interactive`.
#[allow(dead_code, reason = "used by the input parts")]
pub(crate) fn require_awake(desktop: &dyn Desktop) -> Result<()> {
    match desktop.asleep() {
        false => Ok(()),
        true => Err(Failure::new(
            Code::InputUnavailable,
            "the laptop lid is closed and the display is off",
        )),
    }
}

/// What Windows last said about the lid and this session's display. A closed
/// lid alone is normal with an external display, and a dark display can wake
/// on input. Only both together mean that nobody can see the input.
#[derive(Default)]
pub(crate) struct Power {
    display_off: AtomicBool,
    lid_closed: AtomicBool,
}

impl Power {
    /// 0 is off, 1 is on, 2 is dimmed.
    pub(crate) fn display(&self, value: u32) {
        if value <= 2 {
            self.display_off.store(value == 0, Ordering::Release);
        }
    }

    /// 0 is closed, 1 is open.
    pub(crate) fn lid(&self, value: u32) {
        if value <= 1 {
            self.lid_closed.store(value == 0, Ordering::Release);
        }
    }

    pub(crate) fn asleep(&self) -> bool {
        self.display_off.load(Ordering::Acquire) && self.lid_closed.load(Ordering::Acquire)
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    pub(crate) struct State {
        pub(crate) interactive: bool,
        pub(crate) asleep: bool,
        pub(crate) layout: Option<Layout>,
        /// Held by another driver.
        pub(crate) taken: bool,
        pub(crate) release_fails: bool,
        /// What happened, in order: `lease`, `release`.
        pub(crate) log: Vec<&'static str>,
    }

    #[derive(Clone)]
    pub(crate) struct Fake(pub(crate) Rc<RefCell<State>>);

    impl Fake {
        /// One display of 1920 by 1080, unlocked.
        pub(crate) fn new() -> Self {
            let area = Rect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            };
            Self(Rc::new(RefCell::new(State {
                interactive: true,
                asleep: false,
                layout: Layout::new(area, vec![(r"\\.\DISPLAY1".into(), area)]).ok(),
                taken: false,
                release_fails: false,
                log: Vec::new(),
            })))
        }
    }

    struct Held(Fake, bool);

    impl Lease for Held {
        fn release(&mut self) -> bool {
            let mut state = self.0 .0.borrow_mut();
            if !std::mem::replace(&mut self.1, true) {
                state.log.push("release");
            }
            !state.release_fails
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            self.release();
        }
    }

    impl Desktop for Fake {
        fn interactive(&self) -> bool {
            self.0.borrow().interactive
        }
        fn asleep(&self) -> bool {
            self.0.borrow().asleep
        }
        fn layout(&self) -> Result<Layout> {
            let layout = self.0.borrow().layout.clone();
            layout.ok_or(Failure::new(Code::ObservationUnavailable, "no layout"))
        }
        fn lease(&self, request: &Request) -> Result<Box<dyn Lease>> {
            while self.0.borrow().taken {
                request.wait(std::time::Duration::from_millis(25))?;
            }
            request.check()?;
            self.0.borrow_mut().log.push("lease");
            Ok(Box::new(Held(self.clone(), false)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: i32, top: i32, width: i32, height: i32) -> Rect {
        Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    #[test]
    fn a_gap_between_two_displays_is_not_on_screen() {
        let small = ("B".to_owned(), area(-800, 0, 800, 600));
        let large = ("A".to_owned(), area(0, 0, 1920, 1080));
        let layout = Layout::new(area(-800, 0, 2720, 1080), vec![small.clone(), large.clone()]).unwrap();
        assert!(layout.shows([-800, 599]) && layout.shows([0, 1079]) && layout.shows([1919, 0]));
        assert!(!layout.shows([-1, 600]) && !layout.shows([1920, 0]) && !layout.shows([-801, 0]));
        assert!(layout.canvas.contains([-1, 600]));
        let reordered = Layout::new(layout.canvas, vec![large, small]).unwrap();
        assert_eq!(layout, reordered, "the order Windows reports does not matter");
    }

    #[test]
    fn a_layout_without_distinct_real_displays_is_refused() {
        let canvas = area(0, 0, 100, 100);
        let one = |name: &str| (name.to_owned(), canvas);
        for displays in [
            vec![],
            vec![one("A"), one("A")],
            vec![("A".to_owned(), area(0, 0, 0, 10))],
            (0..33).map(|n| one(&n.to_string())).collect(),
        ] {
            assert_eq!(
                Layout::new(canvas, displays).unwrap_err().code,
                Code::ObservationUnavailable
            );
        }
        assert!(Layout::new(area(0, 0, -5, 10), vec![one("A")]).is_err());
        let huge = Rect {
            left: i32::MIN,
            top: 0,
            right: i32::MAX,
            bottom: 1,
        };
        assert_eq!(huge.size(), Some([u32::MAX, 1]));
    }

    #[test]
    fn only_a_closed_lid_with_a_dark_display_means_asleep() {
        let power = Power::default();
        assert!(!power.asleep(), "unknown allows");
        power.display(0);
        assert!(!power.asleep());
        power.lid(0);
        assert!(power.asleep());
        power.lid(7);
        power.display(9);
        assert!(power.asleep(), "an unknown value changes nothing");
        power.display(2);
        assert!(!power.asleep());
        power.display(0);
        power.lid(1);
        assert!(!power.asleep());
    }

    #[test]
    fn a_locked_or_sleeping_desktop_refuses() {
        use crate::desktop_driver::request::fake::Manual;
        let desktop = fake::Fake::new();
        let (request, cancel) = Manual::new().request(std::time::Duration::from_secs(1));
        assert!(require_interactive(&desktop, &request).is_ok() && require_awake(&desktop).is_ok());
        desktop.0.borrow_mut().interactive = false;
        desktop.0.borrow_mut().asleep = true;
        assert_eq!(
            require_interactive(&desktop, &request).unwrap_err().code,
            Code::DesktopUnavailable
        );
        assert_eq!(require_awake(&desktop).unwrap_err().code, Code::InputUnavailable);
        cancel.set();
        assert_eq!(
            require_interactive(&desktop, &request).unwrap_err().code,
            Code::Cancelled
        );
    }
}
