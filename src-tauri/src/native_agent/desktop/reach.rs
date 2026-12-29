//! Steps that send no input: bring a named window forward, open an app and
//! wait. Each one runs only after its own question.
use super::{Desktop, Result};
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;

/// What a step found. Names are for the question's reader only when the
/// question said so.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::native_agent) enum Reach {
    Front,
    Missing(Vec<String>),
    Several(Vec<String>),
}

/// Answers for the session's tests. They stand in for Windows.
#[cfg(test)]
#[derive(Default)]
pub(in crate::native_agent) struct Script {
    pub(in crate::native_agent) acts: std::collections::VecDeque<Result<&'static str>>,
    pub(in crate::native_agent) steps: std::collections::VecDeque<Result<Reach>>,
    pub(in crate::native_agent) names: Vec<String>,
    pub(in crate::native_agent) calls: Vec<String>,
    /// What Windows would hand to a control of a covered window.
    pub(in crate::native_agent) control: Option<&'static str>,
    /// The rows of the last list. Numbers count in it alone.
    pub(in crate::native_agent) listed: &'static str,
    /// What becomes of each takeover. One without an answer here works.
    pub(in crate::native_agent) forward: std::collections::VecDeque<Result<()>>,
    /// The person has gone to another window since.
    pub(in crate::native_agent) away: bool,
    /// The rows that go with each picture, if the read asked for them.
    pub(in crate::native_agent) beside: std::collections::VecDeque<&'static str>,
    pub(in crate::native_agent) numbered: bool,
    /// Whose window the last picture was.
    pub(in crate::native_agent) pictured: String,
    /// Whose window is under each point of the whole screen that is asked about.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(in crate::native_agent) under: std::collections::VecDeque<Result<&'static str>>,
}

#[cfg(test)]
impl Script {
    fn next(&mut self, action: &serde_json::Value) -> Result<&'static str> {
        self.calls.push(action["kind"].as_str().unwrap().to_owned());
        self.acts.pop_front().expect("an unexpected read or input")
    }

    pub(super) fn act(&mut self, action: &serde_json::Value) -> Result<Vec<serde_json::Value>> {
        let result = self.next(action);
        // As the driver does: an input counts as sent unless its refusal says otherwise.
        let refused = result.is_err_and(|reason| reason.ends_with("No input was sent."));
        if action["kind"] != "read" && !refused {
            super::super::input_monitor::dispatching();
        }
        let text = result?;
        Ok(vec![serde_json::json!({"type":"text","text":text})])
    }

    pub(super) fn image(&mut self, action: &serde_json::Value) -> Result<(String, super::WindowImage)> {
        const PNG: &str =
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let text = self.next(action)?;
        self.listed = match self.numbered {
            true => self.beside.pop_front().unwrap_or_default(),
            false => "",
        };
        self.pictured = action["app"].as_str().unwrap().into();
        let image = super::WindowImage::fixture(action["app"].as_str().unwrap(), PNG.into())?;
        Ok((text.into(), image))
    }

    pub(super) fn list(&mut self, action: &serde_json::Value) -> Result<super::WindowList> {
        assert_eq!(action["view"], "tree");
        self.calls.push("list".into());
        self.listed = "";
        let rows = self.next(action)?;
        self.listed = rows;
        Ok(super::WindowList::fixture(action["app"].as_str().unwrap(), rows))
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn screen(&mut self) -> Result<String> {
        self.calls.push("screen".into());
        Ok("the whole main screen (1920 x 1080 pixels), where msedge is in front".into())
    }

    /// The picture is half as wide and high as the screen.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn under(&mut self, action: &serde_json::Value) -> Result<(String, Option<[i32; 2]>)> {
        self.calls.push("under".into());
        let name = self.under.pop_front().expect("an unexpected point")?.to_owned();
        let scale = if action["app"] == super::WHOLE { 2 } else { 1 };
        let side = |key: &str| Some(i32::try_from(action[key].as_i64()?).ok()? * scale);
        Ok((name, side("x").zip(side("y")).map(|(x, y)| [x, y])))
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn beside(&self) -> Option<super::WindowList> {
        let list = super::WindowList::fixture(&self.pictured, self.listed);
        (self.numbered && !list.empty()).then_some(list)
    }

    /// What the desktop says of a number: the control, and whether its label
    /// asks for the warning.
    #[cfg(windows)]
    pub(super) fn row(&self, action: &serde_json::Value) -> Result<(String, bool)> {
        let list = super::WindowList::fixture(action["app"].as_str().unwrap(), self.listed);
        let row = list.row(&action["element"]).ok_or("Observe the window again.")?;
        Ok((row.to_owned(), super::super::commitment::label::risky_visual(row)))
    }

    #[cfg(windows)]
    /// Notes that the next read or input is for one window that may be covered.
    pub(super) fn background(&mut self) -> &mut Self {
        self.calls.push("background".into());
        self
    }

    fn step(&mut self, kind: &str, app: &str) -> Result<Reach> {
        self.calls.push(format!("{kind} {app}"));
        self.steps.pop_front().expect("an unexpected step")
    }
}

impl Desktop {
    pub(in crate::native_agent) fn bring_front(&mut self, app: &str, cancelled: &Arc<AtomicBool>) -> Result<Reach> {
        // What the person still types would land in the window that comes forward.
        #[cfg(any(windows, test))]
        super::super::input_monitor::settle(cancelled)?;
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            return script.step("front", app);
        }
        self.front(app, cancelled)
    }

    /// Opens an installed app by its Start menu name, never by a path.
    pub(in crate::native_agent) fn open_app(&mut self, app: &str, cancelled: &Arc<AtomicBool>) -> Result<Reach> {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            return script.step("open", app);
        }
        self.open(app, cancelled)
    }

    /// The running apps' names, never a window title.
    pub(in crate::native_agent) fn app_names(&mut self, cancelled: &Arc<AtomicBool>) -> Result<Vec<String>> {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            script.calls.push("list".into());
            return Ok(script.names.clone());
        }
        self.running_names(cancelled)
    }
}

#[cfg(windows)]
mod system {
    use super::super::{
        activate::{self, Pick},
        apps::{self, Found, Opened},
        check_cancel,
        win32::{password, Foreground},
    };
    use super::*;
    use crate::accessibility::Pass;
    use crate::native_agent::input_monitor;
    use std::time::Instant;

    const LOST: &str = "The window did not stay in front. Click it, then read again.";

    fn still(cancelled: &AtomicBool) -> Result<()> {
        check_cancel(cancelled)?;
        input_monitor::before_dispatch()
    }

    // The bar gives focus back to the earlier app after an answer, and a
    // restored window moves for a moment. Wait for two equal looks.
    fn settle(window: &activate::Window, cancelled: &AtomicBool) -> Result<bool> {
        let until = Instant::now() + Duration::from_secs(2);
        let mut last: Option<Foreground> = None;
        while Instant::now() < until {
            still(cancelled)?;
            let now = Foreground::get().ok().filter(|f| f.is(window.hwnd, window.pid));
            if now.is_some() && now == last {
                return Ok(true);
            }
            last = now;
            std::thread::sleep(Duration::from_millis(120));
        }
        Ok(activate::front() == window.hwnd)
    }

    pub(in crate::native_agent::desktop) fn forward(
        window: &activate::Window,
        cancelled: &AtomicBool,
    ) -> Result<Reach> {
        for _ in 0..2 {
            activate::bring_forward(window, || still(cancelled))?;
            if settle(window, cancelled)? {
                return Ok(Reach::Front);
            }
        }
        Err(LOST)
    }

    impl Desktop {
        pub(super) fn front(&mut self, app: &str, cancelled: &Arc<AtomicBool>) -> Result<Reach> {
            self.invalidate();
            still(cancelled)?;
            let windows = activate::windows();
            // The driver knows which windows belong to a display name. In
            // Private mode only its answer counts.
            let titles = self.connect(cancelled)?.captions(app, cancelled);
            let titles = self.finish_request(titles, cancelled)?;
            match activate::pick(&windows, app, &titles, self.shared.is_some()) {
                Pick::One(window) => forward(&window, cancelled),
                Pick::Missing => Ok(Reach::Missing(Vec::new())),
                Pick::Several(names) => Ok(Reach::Several(names)),
            }
        }

        pub(super) fn open(&mut self, app: &str, cancelled: &Arc<AtomicBool>) -> Result<Reach> {
            self.invalidate();
            match apps::open_app(app, || still(cancelled))? {
                Opened::Window(window) => forward(&window, cancelled).map_err(|_| apps::UNKNOWN),
                Opened::Not(Found::Several(names)) => Ok(Reach::Several(names)),
                Opened::Not(Found::Missing(names)) => Ok(Reach::Missing(names)),
                Opened::Not(Found::One(_)) => Err(apps::UNKNOWN),
            }
        }

        pub(in crate::native_agent) fn wait(time: Duration, cancelled: &AtomicBool) -> Result<()> {
            let until = Instant::now() + time.min(Duration::from_secs(10));
            loop {
                still(cancelled)?;
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(());
                }
                std::thread::sleep(left.min(Duration::from_millis(15)));
            }
        }

        // A separate session that cannot capture a window or send input.
        pub(super) fn running_names(&self, cancelled: &Arc<AtomicBool>) -> Result<Vec<String>> {
            if self.shared.is_some() {
                return Err(crate::native_agent::private_drive::REFUSAL);
            }
            check_cancel(cancelled)?;
            super::super::Driver::running_applications(
                &super::super::driver_program(&self.bridge)?,
                crate::running_apps::TIMEOUT,
                cancelled,
            )
        }
    }

    /// Text never goes into a field that hides it. Windows can fail to say
    /// what has the focus, and nobody may be asked without a `Pass`. A paste
    /// then stops, because its text would be on the clipboard for nothing. The
    /// result says whether it is known.
    pub(in crate::native_agent::desktop) fn not_password(
        window: &Foreground,
        paste: bool,
        ask: Option<Pass>,
    ) -> Result<bool> {
        match password(window, ask) {
            Some(true) => Err("Vayun does not type into a password field. Fill it in yourself. No input was sent."),
            None if paste => Err(
                "Vayun could not check that this is not a password field. Type the text instead. No input was sent.",
            ),
            known => Ok(known.is_some()),
        }
    }
}

#[cfg(windows)]
pub(super) use system::{forward, not_password};

#[cfg(not(windows))]
impl Desktop {
    fn front(&mut self, _: &str, _: &Arc<AtomicBool>) -> Result<Reach> {
        Err("Bringing an app to the front requires Windows.")
    }

    fn open(&mut self, _: &str, _: &Arc<AtomicBool>) -> Result<Reach> {
        Err("Opening an app requires Windows.")
    }

    pub(in crate::native_agent) fn wait(_: Duration, _: &AtomicBool) -> Result<()> {
        Err("Waiting for a window requires Windows.")
    }

    fn running_names(&self, _: &Arc<AtomicBool>) -> Result<Vec<String>> {
        Err("The list of running apps requires Windows.")
    }
}
