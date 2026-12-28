//! A window together with the app inside it. For all but store apps that is
//! the window alone, see `store_app.rs`.
use super::{
    identity::Window,
    system::{Hwnd, System},
    Windows,
};
use crate::desktop_driver::wire::{Failure, Result};
use std::sync::Arc;

/// Which app was in the frame: its window, its process and when that began.
/// A picture remembers it, so that input goes to the app that was seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Inner(Hwnd, u32, u64);

#[derive(Clone)]
pub(crate) struct Whole {
    window: Window,
    app: Option<Window>,
    system: Arc<dyn System>,
}

impl Windows {
    /// This window and the app in it as they are now. Check it again with
    /// `validate` directly before every step.
    pub(crate) fn whole(&self, window: Window) -> Result<Whole> {
        let app = self.system.app_inside(window.hwnd());
        Ok(Whole {
            app: app.map(|app| self.identify(app)).transpose()?,
            window,
            system: self.system.clone(),
        })
    }
}

impl Whole {
    pub(crate) fn window(&self) -> &Window {
        &self.window
    }

    pub(crate) fn hwnd(&self) -> Hwnd {
        self.window.hwnd()
    }

    /// The program of the window itself, for a store app that of its frame.
    pub(crate) fn pid(&self) -> u32 {
        self.window.pid()
    }

    pub(crate) fn inner(&self) -> Option<Inner> {
        let app = self.app.as_ref()?;
        Some(Inner(app.hwnd(), app.pid(), app.created()))
    }

    /// Every program that has a part in it. Input needs the rights for each.
    pub(crate) fn programs(&self) -> impl Iterator<Item = u32> {
        [Some(self.pid()), self.app.as_ref().map(Window::pid)]
            .into_iter()
            .flatten()
    }

    /// Whether a window in it, which this process owns, is a part of it.
    /// Another program's window inside the same frame is not.
    pub(crate) fn owns(&self, window: Hwnd, pid: u32) -> bool {
        let app = |app: &Window| pid == app.pid() && (window == app.hwnd() || self.system.inside(app.hwnd(), window));
        pid != 0 && (pid == self.pid() || self.app.as_ref().is_some_and(app))
    }

    /// Still the same window with the same app in it.
    pub(crate) fn validate(&self) -> Result<()> {
        self.window.validate()?;
        if let Some(app) = &self.app {
            app.validate()?;
        }
        match self.system.app_inside(self.hwnd()) == self.app.as_ref().map(Window::hwnd) {
            true => Ok(()),
            false => Err(CHANGED),
        }
    }

    /// The app is the one that the picture showed.
    pub(crate) fn shows(&self, inner: Option<Inner>) -> Result<()> {
        match self.inner() == inner {
            true => Ok(()),
            false => Err(CHANGED),
        }
    }
}

const CHANGED: Failure = Failure::stale("another app is in this window now");

#[cfg(test)]
mod tests {
    use super::{super::system::fake::Fake, *};
    use crate::desktop_driver::wire::Code;

    /// The frame 40 of program 4 with the app 41 of program 6 and its field 42.
    fn calculator() -> (Fake, Windows) {
        let fake = Fake::new();
        fake.process(4, "ApplicationFrameHost");
        fake.process(6, "CalculatorApp");
        fake.process(7, "other");
        fake.window(40, 4, "Calculator");
        fake.inside(41, 40, 6);
        fake.inside(42, 41, 6);
        fake.desk().apps.insert(Hwnd(40), Hwnd(41));
        let windows = Windows::new("s".into(), Arc::new(fake.clone()), fake.registry.clone());
        (fake, windows)
    }

    fn whole(windows: &Windows) -> Whole {
        windows.whole(windows.identify(Hwnd(40)).unwrap()).unwrap()
    }

    #[test]
    fn the_frame_and_the_app_in_it_count_as_one_and_nothing_else_does() {
        let (fake, windows) = calculator();
        // A window of a third program, and another one of the app's program
        // that is not in the app's window.
        fake.inside(43, 40, 7);
        fake.inside(44, 40, 6);
        let whole = whole(&windows);
        assert_eq!(whole.programs().collect::<Vec<_>>(), [4, 6]);
        for (window, pid, owns) in [
            (40, 4, true),
            (41, 6, true),
            (42, 6, true),
            (43, 7, false),
            (44, 6, false),
            (41, 0, false),
        ] {
            assert_eq!(whole.owns(Hwnd(window), pid), owns, "{window}");
        }
        assert_eq!(whole.validate(), Ok(()));
        assert_eq!(whole.shows(whole.inner()), Ok(()));
        assert!(whole.shows(None).is_err());
        // Without an app in it a window has one program.
        fake.window(50, 7, "Plain");
        let plain = windows.whole(windows.identify(Hwnd(50)).unwrap()).unwrap();
        assert_eq!((plain.inner(), plain.programs().count()), (None, 1));
        assert!(plain.owns(Hwnd(50), 7) && !plain.owns(Hwnd(41), 6));
    }

    #[test]
    fn an_app_that_changes_inside_its_frame_ends_both() {
        type Change = fn(&Fake);
        let changes: [(&str, Change); 5] = [
            ("the app left", |fake| {
                fake.desk().apps.clear();
            }),
            ("another app came", |fake| {
                fake.inside(45, 40, 7);
                fake.desk().apps.insert(Hwnd(40), Hwnd(45));
            }),
            ("its window ended", |fake| fake.destroy(Hwnd(41))),
            ("its process number was used again", |fake| {
                fake.desk().processes.get_mut(&6).unwrap().created = Some(1);
            }),
            ("the frame ended", |fake| fake.destroy(Hwnd(40))),
        ];
        for (name, change) in changes {
            let (fake, windows) = calculator();
            let whole = whole(&windows);
            change(&fake);
            assert_eq!(whole.validate().unwrap_err().code, Code::StaleTarget, "{name}");
        }
        // An app that comes later was not in the picture.
        let (fake, windows) = calculator();
        fake.desk().apps.clear();
        let empty = whole(&windows);
        assert_eq!(empty.inner(), None);
        fake.desk().apps.insert(Hwnd(40), Hwnd(41));
        assert!(empty.validate().is_err());
    }
}
