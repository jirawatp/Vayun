//! Gives the keyboard back to the app a person was in, so the agent acts there and not in the bar.

#[cfg(windows)]
mod app_name;

/// Which app is in front, and how to bring one back. Each platform has one.
pub trait FrontApp {
    type Handle: Copy;
    /// The app in front, unless it is this one.
    fn frontmost(&self) -> Option<Self::Handle>;
    fn activate(&self, handle: Self::Handle);
    /// The app's name as the person sees it, where the platform says.
    fn name(&self, handle: Self::Handle) -> Option<String>;
}

/// The last app other than this one that was in front.
pub struct FocusMemo<P: FrontApp> {
    platform: P,
    previous: Option<P::Handle>,
}

impl<P: FrontApp> FocusMemo<P> {
    pub fn new(platform: P) -> Self {
        Self {
            platform,
            previous: None,
        }
    }

    /// Remembers the app in front. When this app is in front (the bar was clicked), the earlier one is kept.
    pub fn remember(&mut self) {
        if let Some(handle) = self.platform.frontmost() {
            self.previous = Some(handle);
        }
    }

    /// The name of the app the person was last in, other than this one.
    pub fn previous_name(&self) -> Option<String> {
        self.previous.and_then(|handle| self.platform.name(handle))
    }

    /// Puts the remembered app back in front. It stays remembered for the next time.
    pub fn restore(&mut self) {
        self.remember();
        if let Some(handle) = self.previous {
            self.platform.activate(handle);
        }
    }
}

pub type SystemFocus = FocusMemo<platform::System>;

pub fn system_focus() -> SystemFocus {
    FocusMemo::new(platform::System)
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};

    pub struct System;

    impl super::FrontApp for System {
        type Handle = i32;

        fn frontmost(&self) -> Option<i32> {
            let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
            let pid = app.processIdentifier();
            (pid != std::process::id() as i32).then_some(pid)
        }

        fn activate(&self, pid: i32) {
            if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
                app.activateWithOptions(NSApplicationActivationOptions::empty());
            }
        }

        fn name(&self, pid: i32) -> Option<String> {
            let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
            Some(app.localizedName()?.to_string())
        }
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    };

    pub struct System;

    impl super::FrontApp for System {
        type Handle = isize;

        fn frontmost(&self) -> Option<isize> {
            // SAFETY: plain Win32 calls without pointers we own.
            unsafe {
                let window = GetForegroundWindow();
                if window.is_null() {
                    return None;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(window, &mut pid);
                (pid != std::process::id()).then_some(window as isize)
            }
        }

        fn activate(&self, window: isize) {
            // SAFETY: the handle came from GetForegroundWindow; a stale handle makes the call fail harmlessly.
            unsafe {
                SetForegroundWindow(window as _);
            }
        }

        fn name(&self, window: isize) -> Option<String> {
            super::app_name::of_window(window)
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    pub struct System;

    impl super::FrontApp for System {
        type Handle = ();
        fn frontmost(&self) -> Option<()> {
            None
        }
        fn activate(&self, _: ()) {}
        fn name(&self, _: ()) -> Option<String> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// `front` is the app in front; `None` means this app is.
    #[derive(Clone, Default)]
    struct Desk {
        front: Rc<RefCell<Option<u32>>>,
        activated: Rc<RefCell<Vec<u32>>>,
    }

    impl FrontApp for Desk {
        type Handle = u32;
        fn frontmost(&self) -> Option<u32> {
            *self.front.borrow()
        }
        fn activate(&self, handle: u32) {
            self.activated.borrow_mut().push(handle);
            *self.front.borrow_mut() = Some(handle);
        }
        fn name(&self, handle: u32) -> Option<String> {
            Some(format!("App {handle}"))
        }
    }

    #[test]
    fn names_the_app_the_person_was_in_before_the_bar_was_clicked() {
        let desk = Desk::default();
        *desk.front.borrow_mut() = Some(7);
        let mut memo = FocusMemo::new(desk.clone());
        memo.remember();
        *desk.front.borrow_mut() = None;
        memo.remember();
        assert_eq!(memo.previous_name().as_deref(), Some("App 7"));
    }

    #[test]
    fn names_no_app_when_none_was_in_front() {
        assert_eq!(FocusMemo::new(Desk::default()).previous_name(), None);
    }

    #[test]
    fn gives_the_keyboard_back_to_the_app_that_had_it() {
        let desk = Desk::default();
        *desk.front.borrow_mut() = Some(7);
        let mut memo = FocusMemo::new(desk.clone());
        memo.remember();
        *desk.front.borrow_mut() = None;
        memo.restore();
        assert_eq!(*desk.activated.borrow(), [7]);
    }

    #[test]
    fn keeps_the_earlier_app_when_this_one_was_clicked() {
        let desk = Desk::default();
        *desk.front.borrow_mut() = Some(7);
        let mut memo = FocusMemo::new(desk.clone());
        memo.remember();
        *desk.front.borrow_mut() = None;
        memo.remember();
        memo.restore();
        assert_eq!(*desk.activated.borrow(), [7]);
    }

    #[test]
    fn can_give_it_back_again_after_a_click_on_the_bar() {
        let desk = Desk::default();
        *desk.front.borrow_mut() = Some(7);
        let mut memo = FocusMemo::new(desk.clone());
        memo.remember();
        memo.restore();
        *desk.front.borrow_mut() = None;
        memo.restore();
        assert_eq!(*desk.activated.borrow(), [7, 7]);
    }

    #[test]
    fn follows_the_person_to_another_app() {
        let desk = Desk::default();
        *desk.front.borrow_mut() = Some(7);
        let mut memo = FocusMemo::new(desk.clone());
        memo.remember();
        *desk.front.borrow_mut() = Some(9);
        memo.restore();
        assert_eq!(*desk.activated.borrow(), [9]);
    }

    #[test]
    fn does_nothing_when_no_other_app_was_ever_in_front() {
        let desk = Desk::default();
        let mut memo = FocusMemo::new(desk.clone());
        memo.restore();
        assert!(desk.activated.borrow().is_empty());
    }
}
