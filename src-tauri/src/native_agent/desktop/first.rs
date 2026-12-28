//! One explicit foreground selection. Only the process name is exposed to
//! the session. The window title and native identifiers stay in this adapter.
use super::super::{input_monitor, private_drive};
use super::{check_cancel, AtomicBool, Desktop, Driver, Foreground, Result, WindowImage, STALE};
use std::sync::Arc;

enum Identity {
    Current(Foreground),
    #[cfg(test)]
    Fixture(String),
}

// Neither clonable nor serializable. Even a failed read consumes the pin.
pub(in crate::native_agent) struct FirstWindow(Identity);

impl FirstWindow {
    pub(in crate::native_agent) fn app(&self) -> &str {
        match &self.0 {
            Identity::Current(window) => &window.app,
            #[cfg(test)]
            Identity::Fixture(app) => app,
        }
    }

    #[cfg(test)]
    pub(in crate::native_agent) fn fixture(app: &str) -> Self {
        Self(Identity::Fixture(app.to_owned()))
    }

    fn verify(self, app: &str) -> Result<Foreground> {
        if self.app() != app {
            return Err(STALE);
        }
        match self.0 {
            Identity::Current(window) => {
                // Compare the foreground against the original HWND, PID,
                // app, title, focus and both window rectangles. Pass the
                // original snapshot, never a newly selected replacement.
                window.check()?;
                Ok(window)
            }
            #[cfg(test)]
            Identity::Fixture(_) => Err(STALE),
        }
    }
}

fn usable(app: &str) -> bool {
    private_drive::valid_name(app)
        && !app.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("vayun"))
        && !app.starts_with("วายุน")
        && !app.chars().any(|c| {
            matches!(
                c,
                '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '/' | '\\' | '|'
            )
        })
}

impl Desktop {
    // After wait_for_bar. No driver, application catalogue or pixels are
    // involved in identifying the current foreground for the question.
    pub(in crate::native_agent) fn first_window(cancelled: &AtomicBool) -> Result<FirstWindow> {
        check_cancel(cancelled)?;
        if !input_monitor::armed() {
            return Err(STALE);
        }
        input_monitor::before_dispatch()?;
        let window = Foreground::get()?;
        if !usable(&window.app) {
            return Err(STALE);
        }
        input_monitor::before_dispatch()?;
        check_cancel(cancelled)?;
        Ok(FirstWindow(Identity::Current(window)))
    }

    pub(in crate::native_agent) fn first_image(
        &mut self,
        pinned: FirstWindow,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<WindowImage> {
        let app = pinned.app().to_owned();
        self.one_image(&app, cancelled, || pinned.verify(&app), Driver::current_frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn only_a_plain_external_application_name_can_be_offered() {
        assert!(usable("Notes"));
        assert!(usable("สมุดบันทึก"));
        for name in [
            "",
            "-x",
            "VAYUN",
            "Vayun-Demo",
            "วายุน",
            "App\nX",
            "A\u{200b}",
            "A\u{202e}",
            "A/B",
        ] {
            assert!(!usable(name));
        }
    }

    #[test]
    fn cancellation_and_synthetic_pins_cannot_open_a_capture() {
        let cancelled = Arc::new(AtomicBool::new(true));
        assert!(matches!(
            Desktop::first_window(&cancelled),
            Err("Desktop operation cancelled.")
        ));
        for name in ["Notes", "Mail"] {
            let pin = FirstWindow::fixture("Notes");
            assert_eq!(pin.app(), "Notes");
            assert!(pin.verify(name).is_err());
        }
        let mut desktop = Desktop::new(Path::new(""));
        assert!(desktop.first_image(FirstWindow::fixture("Notes"), &cancelled).is_err());
        assert!(desktop.last_start.is_none() && !desktop.connected() && desktop.seen.is_none());
    }
}
