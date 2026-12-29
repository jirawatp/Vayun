//! Approved, one-shot actions against an observed foreground window. A picture
//! of a whole display is a kind of its own, in screen.rs. Opening an app,
//! bringing a window forward and waiting are separate steps in reach.rs and
//! send no input.
use crate::accessibility::Door;
use serde_json::Value;
use std::path::Path;
use std::sync::{atomic::AtomicBool, Arc};

#[cfg(any(windows, test))]
mod activate;
#[cfg(any(windows, test))]
mod apps;
#[cfg(windows)]
mod background;
mod beside;
mod brief;
mod caution;
#[cfg(any(windows, test))]
mod clipboard;
#[cfg(windows)]
mod control;
#[cfg(windows)]
mod driver;
#[cfg(any(windows, test))]
mod elements;
#[cfg(all(windows, feature = "native-runtime"))]
mod first;
pub(super) mod keys;
#[cfg(all(windows, feature = "native-runtime"))]
mod locator;
mod reach;
#[cfg(all(windows, feature = "native-runtime"))]
mod screen;
mod spot;
mod takeover;
#[cfg(any(windows, test))]
mod text;
#[cfg(windows)]
mod win32;

pub(super) use brief::{WindowList, UNREADABLE};
pub(super) use reach::Reach;
#[cfg(test)]
pub(super) use reach::Script;
#[cfg(all(windows, feature = "native-runtime"))]
pub(super) use screen::{whole, WHOLE};
pub(super) use takeover::Front;

#[cfg(windows)]
use crate::accessibility::Call;
#[cfg(windows)]
use driver::Driver;
#[cfg(all(windows, feature = "native-runtime"))]
pub(in crate::native_agent) use first::FirstWindow;
#[cfg(all(windows, feature = "native-runtime"))]
pub(in crate::native_agent) use locator::{AreaTerms, Candidate, Refused, Verified, Watch};
pub(in crate::native_agent) use spot::Spot;
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use win32::{check_integrity, process_name};
#[cfg(windows)]
use win32::{Foreground, Guard};

#[cfg(windows)]
use serde_json::json;
#[cfg(windows)]
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, &'static str>;

// No input was sent and nothing was captured in any of these. The session can
// then ask to bring the named window forward.
const NOT_FRONT: &str = "The named app is not the window in front.";
#[cfg(windows)]
const NO_FRONT: &str = "Show one unobscured foreground window before reading it.";
#[cfg(windows)]
const NO_TITLE: &str = "The foreground window has no usable native title.";
#[cfg(windows)]
const OURS: &str = "Vayun has focus. Return to the target window before requesting a read.";

/// The message has to say that nothing was sent, so that a client can wait.
#[cfg(any(windows, test))]
pub(super) const RESTARTING: &str =
    "The desktop driver was stopped. Wait 30 seconds before requesting another read. No input was sent.";

/// Windows handed an action to the app, and the app did not say that it is done:
/// it is busy, it opened a dialog, or it closed this one with its button. No key
/// or button is held, so the task may go on, but only after a new approved read.
pub(super) const UNANSWERED: &str = "The app did not answer about this control. The action may have happened, for example if a dialog opened or closed. Do not repeat it. Read the window again first.";

/// A read by name failed only because another window, or none, is in front.
pub(super) fn behind(reason: &str) -> bool {
    #[cfg(windows)]
    if matches!(reason, NO_FRONT | NO_TITLE | OURS) {
        return true;
    }
    reason == NOT_FRONT
}

/// Why a request of the client grammar cannot run here, with what to send
/// instead. None when it can, or when there is nothing more to say.
pub(super) fn refusal(action: &Value) -> Option<&'static str> {
    #[cfg(any(windows, test))]
    {
        protocol::refusal(action)
    }
    #[cfg(not(any(windows, test)))]
    {
        let _ = action;
        None
    }
}

type StreamApproval = Option<(std::time::Instant, Arc<AtomicBool>)>;
#[cfg(all(windows, feature = "native-runtime"))]
type ReadFrame = fn(&Path, &Foreground, &str, &Arc<AtomicBool>) -> Result<protocol::Frame>;

/// Chosen by the session, never by an action or a driver response.
/// Bar and Handoff each pin one window per task. Neither can use another
/// origin's observation or pin, even for the same application and editor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectedProfile {
    Mcp,
    McpEditor,
    Bar,
    BarEditor,
    Handoff,
    HandoffEditor,
}

#[cfg(windows)]
impl DirectedProfile {
    fn pinned(self) -> bool {
        matches!(self, Self::Bar | Self::BarEditor | Self::Handoff | Self::HandoffEditor)
    }

    fn editor(self) -> bool {
        matches!(self, Self::McpEditor | Self::BarEditor | Self::HandoffEditor)
    }

    // Check the trusted origin before starting a driver or resolving the app.
    // capture_exact separately matches the complete pinned window identity.
    fn permits_read(self, app: &str, image_shared: bool, pin: Option<(Self, &str)>) -> bool {
        if self.pinned() {
            image_shared && pin.is_none_or(|prior| prior == (self, app))
        } else {
            pin.is_none()
        }
    }
}

// No Clone, Debug or serialization. A visual observation belongs to a
// single approved local planner turn, never to a command or a tool result.
pub(super) struct WindowImage {
    app: String,
    png: String,
}

impl WindowImage {
    pub(super) fn into_png(self, expected_app: &str) -> Result<String> {
        if self.app != expected_app {
            return Err("The approved image belongs to another app.");
        }
        Ok(self.png)
    }

    /// It shows a whole screen and not one window.
    pub(super) fn whole(&self) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        return self.app == WHOLE;
        #[cfg(not(all(windows, feature = "native-runtime")))]
        false
    }

    /// A copy for a conversation the person shares this window with.
    pub(super) fn for_voice(&self) -> super::holds::Shot {
        super::holds::Shot::new(self.app.clone(), self.png.clone())
    }

    // The desktop adapter has already decoded this exact base64 string
    // and checked its dimensions against the current foreground binding.
    #[cfg(any(windows, test))]
    fn checked(app: &str, png: String, bytes: &[u8]) -> Result<Self> {
        if app.trim().is_empty()
            || png.len() > 6 * 1024 * 1024
            || !crate::decision::valid_png(bytes)
            || u32::from_be_bytes(bytes[16..20].try_into().unwrap()) > protocol::MAX_DIMENSION
            || u32::from_be_bytes(bytes[20..24].try_into().unwrap()) > protocol::MAX_DIMENSION
        {
            return Err("The window image is unsuitable for the local model.");
        }
        Ok(Self {
            app: app.to_owned(),
            png,
        })
    }

    #[cfg(test)]
    pub(crate) fn fixture(app: &str, png: String) -> Result<Self> {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let bytes = STANDARD.decode(&png).map_err(|_| "Invalid test image.")?;
        Self::checked(app, png, &bytes)
    }
}

#[cfg(windows)]
struct Readout {
    label: String,
    png: String,
    bytes: Vec<u8>,
}

#[cfg(windows)]
impl Readout {
    fn blocks(self, text_only: bool) -> Vec<Value> {
        let text = json!({"type":"text", "text":self.label});
        if text_only {
            return vec![text];
        }
        let mut block = json!({"type":"image", "mimeType":"image/png"});
        block["data"] = Value::String(self.png);
        vec![text, block]
    }
}

pub(super) struct Desktop {
    #[cfg(windows)]
    bridge: std::path::PathBuf,
    #[cfg(windows)]
    shared: Option<String>,
    #[cfg(windows)]
    driver: Option<Driver>,
    #[cfg(windows)]
    last_start: Option<Instant>,
    #[cfg(windows)]
    seen: Option<Observation>,
    #[cfg(all(windows, feature = "native-runtime"))]
    screen: screen::Screen,
    #[cfg(windows)]
    directed: Option<Box<background::Observed>>,
    #[cfg(windows)]
    background_pin: Option<Box<driver::Pin>>,
    #[cfg(windows)]
    document: Option<Foreground>,
    #[cfg(windows)]
    serial: u64,
    /// The next read recognizes text, also in a window with a list.
    #[cfg(windows)]
    lines_only: bool,
    /// The next picture brings the window's controls.
    #[cfg(windows)]
    beside: bool,
    #[cfg(windows)]
    warned: elements::Warned,
    #[cfg(windows)]
    door: Door,
    #[cfg(test)]
    pub(super) script: Option<reach::Script>,
}

#[cfg(windows)]
pub(crate) fn running_applications(bridge: &Path) -> Result<Vec<String>> {
    let budget = crate::running_apps::TIMEOUT;
    Driver::running_applications(&driver_program(bridge)?, budget, &Arc::new(AtomicBool::new(false)))
}

/// The same names for a task that is about to start. It waits for a short time only, and stops with the task.
#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn apps_at_start(bridge: &Path, cancelled: &Arc<AtomicBool>) -> Result<Vec<String>> {
    check_cancel(cancelled)?;
    Driver::running_applications(&driver_program(bridge)?, Duration::from_secs(5), cancelled)
}

#[cfg(any(test, all(windows, not(feature = "native-runtime"))))]
pub(crate) const WINDOWS_DRIVER_BUILD: &str = "windows-driver/os_adapter/windows/.build";

/// The program to start as the computer-use driver.
#[cfg(windows)]
fn driver_program(bridge: &Path) -> Result<std::path::PathBuf> {
    // This very program has the driver as a second mode. There is no other
    // file to look for, to verify or to be replaced.
    #[cfg(feature = "native-runtime")]
    {
        let _ = bridge;
        std::env::current_exe().map_err(|_| "Vayun could not find its own program to start the Windows driver.")
    }
    #[cfg(not(feature = "native-runtime"))]
    verified_driver_path(bridge)
}

#[cfg(any(test, all(windows, not(feature = "native-runtime"))))]
fn driver_path(bridge: &Path) -> std::path::PathBuf {
    const DRIVER: &str = "computer-use-driver.exe";
    // A checkout may use the SDK's development build. An incomplete
    // package, broken link or failed metadata check is never a checkout.
    // Releases and native-only builds always use the verified standalone package.
    #[cfg(all(debug_assertions, not(all(windows, feature = "native-runtime"))))]
    {
        let absent = |name: &str| matches!(bridge.join(name).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        if absent("windows-driver") && absent("runtime") && bridge.join(".venv").is_dir() {
            return bridge
                .join(".venv/Lib/site-packages/computer_use/_resources/os_adapter/windows/.build")
                .join(DRIVER);
        }
    }
    bridge.join(WINDOWS_DRIVER_BUILD).join(DRIVER)
}

// Verify the four binaries once per launch, never per request. The debug
// checkout has no package manifest of its own. Its SDK path is selected
// only if neither deployment directory is present.
#[cfg(any(test, all(windows, not(feature = "native-runtime"))))]
fn verified_driver_path(bridge: &Path) -> Result<std::path::PathBuf> {
    let exe = driver_path(bridge);
    #[cfg(all(debug_assertions, not(all(windows, feature = "native-runtime"))))]
    if exe.starts_with(bridge.join(".venv")) {
        return Ok(exe);
    }
    if !crate::doctor::verify_driver(bridge) {
        return Err("The packaged Windows driver is incomplete or does not match its manifest.");
    }
    Ok(exe)
}

impl Desktop {
    /// Every worker says here whether it may ask programs for their controls.
    pub(super) fn with_door(bridge: &Path, door: Door) -> Self {
        #[cfg(not(windows))]
        let _ = (bridge, door);
        Self {
            #[cfg(windows)]
            bridge: bridge.to_path_buf(),
            #[cfg(windows)]
            shared: None,
            #[cfg(windows)]
            driver: None,
            #[cfg(windows)]
            last_start: None,
            #[cfg(windows)]
            seen: None,
            #[cfg(all(windows, feature = "native-runtime"))]
            screen: Default::default(),
            #[cfg(windows)]
            directed: None,
            #[cfg(windows)]
            background_pin: None,
            #[cfg(windows)]
            document: None,
            #[cfg(windows)]
            serial: 0,
            #[cfg(windows)]
            lines_only: false,
            #[cfg(windows)]
            warned: Default::default(),
            #[cfg(windows)]
            beside: false,
            #[cfg(windows)]
            door,
            #[cfg(test)]
            script: None,
        }
    }

    /// The driver of an ordinary task, started before its first step. It is
    /// asked for nothing but what it can do. None: that step starts one.
    pub(super) fn warm(bridge: &Path, door: Door, cancelled: &Arc<AtomicBool>) -> Option<Self> {
        if cfg!(test) {
            return None; // a test has no driver beside it
        }
        #[cfg(windows)]
        {
            let mut desktop = Self::with_door(bridge, door);
            desktop.connect(cancelled).is_ok().then_some(desktop)
        }
        #[cfg(not(windows))]
        {
            let _ = (bridge, door, cancelled);
            None
        }
    }

    /// Only for tests: the setting is off.
    #[cfg(test)]
    pub(super) fn new(bridge: &Path) -> Self {
        Self::with_door(bridge, Door::Open)
    }

    /// Time the actual protocol without inspecting a window. No target,
    /// capture, execute, user-provided path, or credential is accepted here.
    #[cfg(windows)]
    pub(super) fn probe() -> Result<()> {
        use std::io::{self, BufRead, Read, Write};
        const FAILED: &str = "Driver benchmark failed.";
        let exe = std::env::current_exe().map_err(|_| FAILED)?;
        let root = exe.parent().ok_or(FAILED)?.join("bridge");
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut driver = Driver::connect(&driver_program(&root)?, &cancelled)?;
        let mut input = io::stdin().lock();
        let mut output = io::stdout().lock();
        let mut send = |data: &[u8]| output.write_all(data).and_then(|_| output.flush()).map_err(|_| FAILED);
        send(b"ready\n")?;
        for _ in 0..=64 {
            let mut line = String::new();
            if input.by_ref().take(8).read_line(&mut line).map_err(|_| FAILED)? == 0 {
                return Ok(());
            }
            if !matches!(line.as_str(), "read\n" | "read\r\n") {
                return Err(FAILED);
            }
            driver.empty_read(&cancelled)?;
            send(b"ok\n")?;
        }
        Err(FAILED)
    }

    pub(super) fn supports_editor(action: &Value) -> bool {
        #[cfg(any(windows, test))]
        {
            use super::background_drive::editor_input;
            use protocol::{Action, Input};
            match Action::parse(action) {
                Ok(Action::Write(Some(_), Input::Type(text))) => editor_input("type", text),
                Ok(Action::Write(Some(_), Input::Key(key))) => editor_input("key", &key),
                _ => false,
            }
        }
        #[cfg(not(any(windows, test)))]
        {
            let _ = action;
            false
        }
    }

    /// The same edit for a field with a number.
    pub(super) fn supports_field(action: &Value) -> bool {
        let mut edit = action.clone();
        edit.as_object_mut()
            .and_then(|fields| fields.remove("element"))
            .and_then(|number| number.as_u64())
            .is_some_and(|number| number > 0)
            && Self::supports_editor(&edit)
    }

    /// Whether a failed read says that its window is gone, changed or not the app asked for. A read sends no input.
    pub(super) fn window_gone(reason: &str) -> bool {
        #[cfg(windows)]
        {
            use protocol::{CATALOGUE, NO_CAPTION, TITLE};
            [CATALOGUE, NO_CAPTION, NOT_FRONT, TITLE, win32::CHANGED].contains(&reason)
        }
        #[cfg(not(windows))]
        {
            let _ = reason;
            false
        }
    }

    pub(super) fn supports(action: &Value) -> bool {
        #[cfg(any(windows, test))]
        {
            if action.get("element").is_some() {
                // Shape only. No dispatch ever uses these placeholder coordinates.
                return visual::project(action, [0, 0]).is_ok_and(|(v, _)| protocol::Action::parse(&v).is_ok());
            }
            protocol::Action::parse(action).is_ok()
        }
        #[cfg(not(any(windows, test)))]
        {
            let _ = action;
            false
        }
    }

    pub(super) fn connected(&self) -> bool {
        #[cfg(windows)]
        {
            self.driver.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    #[cfg(not(windows))]
    pub(super) fn directed_act(&self, _: &Value, _: DirectedProfile) -> Option<&'static str> {
        None
    }

    #[cfg(not(windows))]
    pub(super) fn directed_target(&self, _: &Value, _: DirectedProfile) -> Result<(String, bool)> {
        Err(super::background_drive::DIRECTED_REFUSAL)
    }

    #[cfg(not(windows))]
    pub(super) fn background_window(&self, _: &str, _: DirectedProfile) -> Result<String> {
        Err(super::background_drive::DIRECTED_REFUSAL)
    }

    #[cfg(not(windows))]
    pub(super) fn perform_directed(
        &mut self,
        _: &Value,
        _: DirectedProfile,
        _: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        Err(super::background_drive::DIRECTED_REFUSAL)
    }

    #[cfg(not(windows))]
    pub(super) fn read_background(&mut self, _: &Value, _: &Arc<AtomicBool>) -> Result<Vec<Value>> {
        Err(super::background_drive::REFUSAL)
    }

    pub(super) fn retire(&mut self) {
        // Do not recycle a window id or reset the launch cooldown when the
        // driver idles out during a long-running verification prompt.
        self.invalidate();
        #[cfg(windows)]
        {
            self.driver = None;
        }
    }

    /// Ends a driver that works, because another one gets the window. The
    /// wait before the next start is for a driver that failed.
    #[cfg(all(windows, any(test, feature = "native-runtime")))]
    pub(super) fn step_aside(&mut self) {
        if self.driver.as_ref().is_some_and(|driver| !driver.retired) {
            self.last_start = None;
        }
        self.retire();
    }

    pub(super) fn reset_background(&mut self) {
        self.invalidate();
        #[cfg(windows)]
        {
            self.background_pin = None;
        }
    }

    pub(super) fn invalidate(&mut self) {
        #[cfg(windows)]
        {
            self.seen = None;
            #[cfg(feature = "native-runtime")]
            self.screen.forget();
            self.directed = None;
            self.document = None;
        }
    }

    #[cfg(not(windows))]
    pub(super) fn target(&self, _: &Value) -> Result<(String, bool)> {
        Err("No visual targets.")
    }

    #[cfg(not(windows))]
    pub(super) fn foreground(&self, _: &str) -> Result<String> {
        Err("No Windows foreground target.")
    }

    #[cfg(not(windows))]
    pub(super) fn batch_read(&mut self, _: &Value, _: &Arc<AtomicBool>) -> Result<(String, Vec<u8>)> {
        Err("The native desktop driver is unavailable.")
    }

    #[cfg(not(windows))]
    pub(super) fn batch_point(&self, _: &Value) -> Result<[i32; 2]> {
        Err("The native desktop driver is unavailable.")
    }

    #[cfg(not(windows))]
    pub(super) fn batch_origin(&self, _: &str) -> Result<(u64, [u8; 32])> {
        Err("Local visual tasks require Windows.")
    }

    /// The controls that the approved window itself reports. None if it reports none: text recognized in its picture is
    /// something else, and this read is not for it.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn controls_only(
        &mut self,
        app: &str,
        action: &Value,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Option<WindowList>> {
        let list = self.window_list(action, Some(app), cancelled)?;
        let reported = self.seen.as_ref().is_some_and(|seen| seen.controls.is_some());
        #[cfg(test)]
        let reported = reported || self.script.is_some();
        Ok(Some(list).filter(|list| reported && !list.empty()))
    }

    // One fresh Desktop per approved lookup. Never borrow a worker with
    // input privileges, or leave an observation that could authorize input.
    #[cfg(all(windows, feature = "native-runtime"))]
    fn fresh_locator(&self, app: &str) -> bool {
        super::private_drive::valid_name(app)
            && self.driver.is_none()
            && self.last_start.is_none()
            && self.shared.is_none()
            && self.directed.is_none()
            && self.background_pin.is_none()
            && self.seen.is_none()
            && self.document.is_none()
            && self.serial == 0
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn locator_image(&mut self, app: &str, cancelled: &Arc<AtomicBool>) -> Result<WindowImage> {
        self.one_image(app, cancelled, Foreground::get, Driver::locator_frame)
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    fn one_image(
        &mut self,
        app: &str,
        cancelled: &Arc<AtomicBool>,
        select: impl FnOnce() -> Result<Foreground>,
        capture: ReadFrame,
    ) -> Result<WindowImage> {
        check_cancel(cancelled)?;
        if !self.fresh_locator(app) || !super::input_monitor::armed() {
            return Err(STALE);
        }
        super::input_monitor::before_dispatch()?;
        let window = select()?;
        let exe = driver_program(&self.bridge)?;
        self.last_start = Some(Instant::now());
        let frame = capture(&exe, &window, app, cancelled)?;
        let image = WindowImage::checked(app, frame.png, &frame.bytes)?;
        window.check()?;
        super::input_monitor::before_dispatch()?;
        check_cancel(cancelled)?;
        Ok(image)
    }

    pub(super) fn bind_private(&mut self, shared: &str, action: &Value) -> Result<()> {
        if !super::private_drive::allowed(shared, action) || !super::input_monitor::armed() {
            return Err(super::private_drive::REFUSAL);
        }
        #[cfg(windows)]
        match self.shared.as_deref() {
            None if self.seen.is_none() && self.driver.is_none() => self.shared = Some(shared.into()),
            Some(bound) if bound == shared => {}
            _ => return Err(super::private_drive::REFUSAL),
        }
        Ok(())
    }

    pub(super) fn private_image(
        &mut self,
        shared: &str,
        action: &Value,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<(String, WindowImage)> {
        if action["kind"] != "read" || action["view"] != "image" {
            return Err(super::private_drive::REFUSAL);
        }
        self.bind_private(shared, action)?;
        self.local_image(action, cancelled)
    }

    pub(super) fn perform_private(
        &mut self,
        shared: &str,
        action: &Value,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        self.bind_private(shared, action)?;
        self.perform(action, None, cancelled)
    }

    #[cfg(not(windows))]
    pub(super) fn wait_for_bar(_: &AtomicBool) -> Result<()> {
        Err("Local visual tasks require Windows.")
    }

    #[cfg(not(windows))]
    pub(super) fn background_image(
        &mut self,
        _: &Value,
        _: DirectedProfile,
        _: &Arc<AtomicBool>,
    ) -> Result<(String, WindowImage)> {
        Err("Local background tasks require Windows.")
    }

    #[cfg(not(windows))]
    pub(super) fn covered_list(&mut self, _: &Value, _: DirectedProfile, _: &Arc<AtomicBool>) -> Result<WindowList> {
        Err("Local background tasks require Windows.")
    }

    #[cfg(not(windows))]
    fn list_front(&mut self, _: &Value, _: &Arc<AtomicBool>) -> Result<WindowList> {
        Err("This native desktop adapter requires Windows.")
    }

    #[cfg(not(windows))]
    fn capture_image(&mut self, _: &Value, _: &Arc<AtomicBool>) -> Result<(String, WindowImage)> {
        Err("Local visual tasks require Windows.")
    }

    #[cfg(not(windows))]
    fn run(&mut self, _: &Value, _: StreamApproval, _: &Arc<AtomicBool>) -> Result<Vec<Value>> {
        Err("This native desktop adapter requires Windows.")
    }

    // Capture from the same approved, named foreground window as Drive.
    // Never accept encoded pixels supplied by the model, client or overlay.
    pub(super) fn local_image(&mut self, action: &Value, cancelled: &Arc<AtomicBool>) -> Result<(String, WindowImage)> {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            return script.image(action);
        }
        self.capture_image(action, cancelled)
    }

    /// The approved window in front as text, for a model that gets no picture
    /// of it. `only`: the one app picked in Private mode.
    pub(super) fn window_list(
        &mut self,
        action: &Value,
        only: Option<&str>,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<WindowList> {
        if let Some(app) = only {
            self.bind_private(app, action)?;
        }
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            return script.list(action);
        }
        self.list_front(action, cancelled)
    }

    pub(super) fn perform(
        &mut self,
        action: &Value,
        stream: StreamApproval,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        #[cfg(test)]
        if let Some(script) = &mut self.script {
            return script.act(action);
        }
        self.run(action, stream, cancelled)
    }
}

#[cfg(all(test, windows))]
mod frame_bench;
#[cfg(any(windows, test))]
mod protocol;
#[cfg(test)]
pub(crate) use protocol::read_capture;
// Both sides of the region stream use it. The driver's stream mode writes what
// the area mode of `watch_and_click` reads.
#[cfg(any(test, all(windows, feature = "native-runtime")))]
pub(crate) mod region;
#[cfg(any(windows, test))]
mod stream;
#[cfg(any(windows, test))]
mod visual;
#[cfg(windows)]
use control::Place;
#[cfg(windows)]
use protocol::{Action, Dispatch, Image, Input, STALE};

#[cfg(windows)]
const SENT: &str = "Input dispatched. Read the window again to verify its effect.";

#[cfg(windows)]
struct Observation {
    window: Foreground,
    app: Option<String>,
    binding: Value,
    image: Image,
    lines: Option<visual::Index>,
    /// The window's own controls. Then there are no lines.
    controls: Option<elements::List>,
    local_image: bool,
    captured: Instant,
}

#[cfg(windows)]
impl Observation {
    fn point(&self, data: &Value) -> Result<[i32; 2]> {
        Image::fresh(self.captured)?;
        if self.app.is_none() || self.app.as_deref() != data["app"].as_str() {
            return Err(STALE);
        }
        self.lines
            .as_ref()
            .ok_or(STALE)?
            .point(data["element"].as_u64().ok_or(STALE)?)
    }
}

#[cfg(windows)]
fn image_caption(app: &str, window: u64, [width, height]: [u32; 2]) -> String {
    format!(
        "Image: window {width}x{height} px\nWindow {window}, App: {}\n\
         Window state (independent samples during capture): onScreen=true; ownerForeground=true.",
        json!(app)
    )
}

#[cfg(all(windows, test))]
pub(crate) fn synthetic_observation(png: &[u8], size: [u32; 2]) -> (String, String) {
    use ring::digest::{digest, SHA256};
    let index = visual::Index::new(super::ocr::lines(png, size).unwrap(), size).unwrap();
    let [x, y] = index.point(1).unwrap();
    assert!(x > 0 && y > 0 && (x as u32) < size[0] && (y as u32) < size[1]);
    let hash = digest(&SHA256, png);
    (
        index.render("Notes", 1, hash.as_ref().try_into().unwrap()),
        image_caption("Notes", 1, size),
    )
}

#[cfg(windows)]
fn check_cancel(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return Err("Desktop operation cancelled.");
    }
    Ok(())
}

#[cfg(windows)]
impl Desktop {
    pub(super) fn target(&self, data: &Value) -> Result<(String, bool)> {
        #[cfg(test)]
        if let Some(script) = &self.script {
            return script.row(data);
        }
        let seen = self.seen.as_ref().ok_or(STALE)?;
        if let (Some(aim), Some(list)) = (seen.aim(data)?, &seen.controls) {
            return Ok((list.describe(&aim, false), list.sensitive(&aim)));
        }
        let [x, y] = seen.point(data)?;
        let id = data["element"].as_u64().ok_or(STALE)?;
        let sensitive = seen.lines.as_ref().ok_or(STALE)?.sensitive(id)?;
        Ok((format!("OCR #{id} at ({x}, {y})"), sensitive))
    }

    pub(super) fn foreground(&self, app: &str) -> Result<String> {
        let seen = self.seen.as_ref().ok_or(STALE)?;
        Image::fresh(seen.captured)?;
        if seen.app.as_deref() != Some(app) || (seen.lines.is_none() && seen.controls.is_none()) {
            return Err(STALE);
        }
        seen.window.check()?;
        Ok(format!("app=0 window={} foreground", self.serial))
    }

    // Bind the first separately approved OCR read to the image seen by
    // this planner. Drive reads (including failed OCR) cannot seed a plan.
    pub(super) fn batch_origin(&self, app: &str) -> Result<(u64, [u8; 32])> {
        let seen = self.seen.as_ref().ok_or(STALE)?;
        Image::fresh(seen.captured)?;
        if self.shared.is_some()
            || !seen.local_image
            || seen.lines.is_some()
            || seen.app.as_deref() != Some(app)
            || self
                .document
                .as_ref()
                .is_none_or(|doc| !doc.same_document(&seen.window))
        {
            return Err(STALE);
        }
        // A consent prompt may hold focus. This only returns a comparison
        // value. The approved read must still check the actual foreground.
        if !Foreground::overlay_active() {
            seen.window.check()?;
        }
        Ok((self.serial, *seen.image.fingerprint()))
    }

    pub(super) fn batch_point(&self, action: &Value) -> Result<[i32; 2]> {
        self.seen.as_ref().ok_or(STALE)?.point(action)
    }

    // The crop and the text must refer to the same approved capture. Consume
    // the PNG here without creating an image block or asking for another frame.
    pub(super) fn batch_read(&mut self, data: &Value, cancelled: &Arc<AtomicBool>) -> Result<(String, Vec<u8>)> {
        let previous = self.seen.take();
        check_cancel(cancelled)?;
        let Action::Read(Some(app)) = Action::parse(data)? else {
            return Err(STALE);
        };
        if self.shared.is_some() || data["view"] != "tree" || data["full"] != true {
            return Err(STALE);
        }
        // The crop belongs to a recognized line, never to a control.
        self.lines_only = true;
        let result = Foreground::get().and_then(|w| self.read(w, Some(app), data, previous, None, cancelled));
        self.lines_only = false;
        self.finish_request(result, cancelled).map(|out| (out.label, out.bytes))
    }

    fn connect(&mut self, cancelled: &Arc<AtomicBool>) -> Result<&mut Driver> {
        self.open_driver(cancelled, Driver::start_behind)
    }

    fn open_driver(
        &mut self,
        cancelled: &Arc<AtomicBool>,
        start: fn(&Path, &Arc<AtomicBool>, Door) -> Result<Driver>,
    ) -> Result<&mut Driver> {
        if self.driver.is_none() {
            if self.last_start.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
                return Err(RESTARTING);
            }
            check_cancel(cancelled)?;
            self.last_start = Some(Instant::now());
            self.driver = Some(start(&driver_program(&self.bridge)?, cancelled, self.door)?);
        }
        self.driver.as_mut().ok_or(STALE)
    }

    fn run(&mut self, action: &Value, stream: StreamApproval, cancelled: &Arc<AtomicBool>) -> Result<Vec<Value>> {
        // No retry on partial/unknown dispatch. Each input consumes a read,
        // even on validation failure or cancellation.
        let seen = self.seen.take();
        #[cfg(feature = "native-runtime")]
        let screen = std::mem::take(&mut self.screen);
        check_cancel(cancelled)?;
        #[cfg(feature = "native-runtime")]
        if whole(action) && self.shared.is_none() {
            let result = match Action::parse(action)? {
                _ if stream.is_some() => return Err(STALE),
                Action::Read(_) => self
                    .read_screen(screen, action, cancelled)
                    .map(|read| read.blocks(false)),
                Action::Write(_, input) => self.click_screen(screen, action, &input, cancelled),
                _ => return Err(STALE),
            };
            return self.finish_request(result, cancelled);
        }
        let resolved;
        let mut place = Place::Free;
        let action = if action.get("element").is_some() {
            let seen = seen.as_ref().ok_or(STALE)?;
            let focus;
            if let Some(aim) = seen.aim(action)? {
                (resolved, _) = visual::project(action, aim.at)?;
                place = Place::Control(aim.mark, aim.way);
            } else {
                (resolved, focus) = visual::project(action, seen.point(action)?)?;
                place = focus.map_or(Place::Free, Place::Line);
            }
            &resolved
        } else {
            action
        };
        let parsed = Action::parse(action)?;
        if let Some(name) = &self.shared {
            if !super::private_drive::allowed(name, action)
                || stream.is_some()
                || !matches!(parsed, Action::Read(Some(_)) | Action::Write(Some(_), _))
            {
                return Err(super::private_drive::REFUSAL);
            }
        }
        if stream.is_some() && !matches!(parsed, Action::Read(Some(_))) {
            return Err(STALE);
        }
        let result = match parsed {
            // The session runs these with their own questions.
            Action::List | Action::Reach => return Err(STALE),
            Action::Read(app) => self
                .read(Foreground::get()?, app, action, seen, stream, cancelled)
                .map(|result| result.blocks(action["view"] == "tree")),
            Action::Write(app, input) => {
                let previous = seen.ok_or("Input requires a fresh approved window read.")?;
                if previous.app.as_deref() != app {
                    return Err("The input app differs from the last approved read.");
                }
                match place {
                    Place::Control(mark, elements::Way::Act(act)) => self.act(previous, (&mark, act), cancelled),
                    place => self.write(previous, app, input, &place, cancelled),
                }
            }
        };
        self.finish_request(result, cancelled)
    }

    pub(super) fn wait_for_bar(cancelled: &AtomicBool) -> Result<()> {
        let start = Instant::now();
        loop {
            check_cancel(cancelled)?;
            super::input_monitor::before_dispatch()?;
            if !Foreground::overlay_active() {
                return Ok(());
            }
            // Windows can take a while to give the focus back after an answer.
            if start.elapsed() >= Duration::from_secs(1) {
                return Err(OURS);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn capture_image(&mut self, action: &Value, cancelled: &Arc<AtomicBool>) -> Result<(String, WindowImage)> {
        self.seen = None;
        #[cfg(feature = "native-runtime")]
        let screen = std::mem::take(&mut self.screen);
        check_cancel(cancelled)?;
        let Action::Read(Some(app)) = Action::parse(action)? else {
            return Err(STALE);
        };
        if action["view"] != "image" || !super::input_monitor::armed() {
            return Err(STALE);
        }
        super::input_monitor::before_dispatch()?;
        #[cfg(feature = "native-runtime")]
        if whole(action) {
            let result = self.read_screen(screen, action, cancelled).and_then(|read| {
                super::input_monitor::before_dispatch()?;
                Ok((read.label, WindowImage::checked(app, read.png, &read.bytes)?))
            });
            if result.is_err() {
                self.invalidate();
            }
            return self.finish_request(result, cancelled);
        }
        let result = self
            .read(Foreground::get()?, Some(app), action, None, None, cancelled)
            .and_then(|Readout { label, png, bytes }| {
                let image = WindowImage::checked(app, png, &bytes)?;
                super::input_monitor::before_dispatch()?;
                self.seen.as_mut().ok_or(STALE)?.local_image = true;
                Ok((label, image))
            });
        if result.is_err() {
            self.invalidate();
        }
        self.finish_request(result, cancelled)
    }

    /// The picture stays here. Without a control or a line in it the caption
    /// is all there is, as before there were lists.
    fn list_front(&mut self, action: &Value, cancelled: &Arc<AtomicBool>) -> Result<WindowList> {
        self.seen = None;
        check_cancel(cancelled)?;
        let Action::Read(Some(app)) = Action::parse(action)? else {
            return Err(STALE);
        };
        if action["view"] != "tree" || action.get("full").is_some() || !super::input_monitor::armed() {
            return Err(STALE);
        }
        super::input_monitor::before_dispatch()?;
        // With this view a window without any text is no error.
        let read = json!({"version":1,"kind":"read","app":app,"view":"both","words":true});
        let result = Foreground::get()
            .and_then(|window| self.read(window, Some(app), &read, None, None, cancelled))
            .and_then(|_| {
                super::input_monitor::before_dispatch()?;
                let seen = self.seen.as_ref().ok_or(STALE)?;
                Ok(match (&seen.controls, &seen.lines) {
                    (Some(list), _) => list.brief(app, &seen.image),
                    (_, Some(lines)) => lines.brief(app, &seen.image, self.door),
                    _ => brief::nothing(app, &seen.image, self.door),
                })
            });
        if result.is_err() {
            self.invalidate();
        }
        self.finish_request(result, cancelled)
    }

    fn finish_request<T>(&mut self, result: Result<T>, cancelled: &Arc<AtomicBool>) -> Result<T> {
        if self.driver.as_ref().is_some_and(|d| d.retired) {
            self.driver = None;
        }
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            self.seen = None;
            self.driver = None;
            return Err("Desktop operation cancelled. Read again before continuing.");
        }
        result
    }

    fn read(
        &mut self,
        window: Foreground,
        app: Option<&str>,
        data: &Value,
        previous: Option<Observation>,
        stream: StreamApproval,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Readout> {
        let scope = stream
            .map(|(approved, revoked)| driver::CaptureScope::new(approved, revoked, &window))
            .transpose()?;
        let private = self.shared.is_some();
        let driver = self.connect(cancel)?;
        let (binding, latest) = driver.scoped(scope.clone(), |driver| {
            let binding = driver.resolve(&window, app, private, cancel)?;
            let latest = stream::sample(
                scope.is_some(),
                || {
                    window.check()?;
                    let frame = driver.capture(&binding, cancel)?;
                    window.check()?;
                    window.check_geometry(&frame.image)?;
                    Ok(frame)
                },
                || {
                    check_cancel(cancel)?;
                    if let Some(scope) = &scope {
                        scope.active()?;
                    }
                    super::input_monitor::before_dispatch()
                },
            )?;
            Ok((binding, latest))
        })?;
        let captured = latest.captured;
        let protocol::Frame { image, png, bytes } = latest.frame;
        if !self.document.as_ref().is_some_and(|last| last.same_document(&window)) {
            self.serial = self.serial.checked_add(1).ok_or(STALE)?;
            self.document = Some(window.clone());
        }
        let (width, height) = (image.width, image.height);
        let mut lines = None;
        let only_text = data["view"] == "tree";
        let listed = app.is_some() && (data["view"] != "image" || self.beside) && !self.lines_only;
        let list = if listed { self.list(&binding, cancel)? } else { None };
        // Without the picture a list that lacks the page says too little, and
        // the text in the picture says more. A plan has to see all of it.
        let words = only_text || data["words"] == true;
        let half = list
            .as_ref()
            .is_some_and(|list| words && list.falls_short(data["full"] == true));
        let (mut controls, spare) = if half { (None, list) } else { (list, None) };
        let recognized = listed && self.driver.as_ref().is_some_and(Driver::lists);
        let label = if let Some(name) = app {
            let caption = image_caption(name, self.serial, [width, height]);
            if data["view"] == "image" {
                caption
            } else if let Some(list) = &controls {
                let text = list.render(name, self.serial, &image, false);
                if only_text {
                    text
                } else {
                    format!(
                        "{text}\nFor run_plan use the number and the exact label after it. For coordinates use this \
                         app and image pixels. Read again after input.\n{caption}"
                    )
                }
            } else {
                // Reuse OCR only after a newly approved capture of identical
                // pixels, geometry and binding. Never reuse an input permission.
                let cached = previous
                    .filter(|p| {
                        p.app.as_deref() == Some(name)
                            && p.binding == binding
                            && p.window == window
                            && p.image.matches(&image)
                            && Image::fresh(p.captured).is_ok()
                    })
                    .and_then(|p| p.lines);
                let scan = cached.map_or_else(
                    || {
                        let size = [width, height];
                        visual::Index::new(super::ocr::lines(&bytes, size)?, size)
                    },
                    Ok,
                );
                match scan {
                    Ok(index) => {
                        let mut text = index.render(name, self.serial, image.fingerprint());
                        if recognized || self.door.closed() {
                            text = visual::noted(&text, self.door);
                        }
                        lines = Some(index);
                        if only_text {
                            text
                        } else {
                            format!(
                                "{text}\nThese are local OCR lines. For run_plan use the number and the exact \
                                 label after visual or status. For coordinates use this app and image pixels. \
                                 Read again after input.\n{caption}"
                            )
                        }
                    }
                    Err(e) if only_text || spare.is_some() => {
                        let list = spare.ok_or(e)?;
                        let text = list.render(name, self.serial, &image, false);
                        controls = Some(list);
                        text
                    }
                    Err(e) => format!("{caption}\n{e} Use the same app and image pixels. Read again after input."),
                }
            }
        } else {
            let [left, top, w, h] = image.rect;
            format!("Foreground app {}. Window image {width} x {height}. Desktop rectangle ({left}, {top}), {w} x {h}. Use absolute desktop pixels, or read with an app name first. Read again after input.",window.app)
        };
        check_cancel(cancel)?;
        window.check()?;
        Image::fresh(captured)?;
        self.seen = Some(Observation {
            lines,
            controls,
            local_image: false,
            window,
            app: app.map(str::to_owned),
            binding,
            image,
            captured,
        });
        Ok(Readout { label, png, bytes })
    }

    fn write(
        &mut self,
        seen: Observation,
        app: Option<&str>,
        input: Input<'_>,
        place: &Place,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        Image::fresh(seen.captured)?;
        let driver = self.driver.as_mut().ok_or(STALE)?;
        let mut guard = Guard::arm(seen.window, seen.captured, cancel)?;
        // A consent click may have occurred after observation. Only accept
        // the same focused window and identical pixels after approval. Any
        // further input during these checks invalidates the action.
        let target = driver.resolve(&guard.window, app, self.shared.is_some(), cancel)?;
        if target != seen.binding {
            return Err("The window binding changed since the approved read. Read it again.");
        }
        guard.check_window()?;
        let image = if let Place::Control(mark, elements::Way::Keys { focus }) = place {
            // A caret blinks, and a control looks different with the focus.
            // So the driver compares the control instead of the pixels.
            if *focus {
                guard = control::focus(driver, &target, mark, guard, cancel)?;
            }
            seen.image
        } else {
            let image = driver.capture(&target, cancel)?.image;
            if !image.matches(&seen.image) {
                return Err("Window pixels or geometry changed since the approved read. Read it again.");
            }
            image
        };
        let focus = match place {
            Place::Line(xy) => Some(image.physical(*xy, true)?),
            Place::Control(mark, elements::Way::Point(_)) => {
                driver.prove(&target, mark, false, cancel)?;
                None
            }
            _ => None,
        };
        if let Input::Paste(_) = input {
            reach::not_password(&guard.window, true, self.door.pass(Call::Focus))?;
        }
        if let Input::Type(text) = input {
            let mut ask = true;
            text::send(text, win32::input_tick, |after, text| {
                let Dispatch::Driver(intent, None) = image.intent(target.clone(), Input::Type(text), app.is_some())?
                else {
                    return Err(STALE);
                };
                // The text itself can move the focus on, so every part looks
                // at the field again.
                let guard = match after {
                    None => guard.clone(),
                    Some(tick) => guard.again(tick, cancel)?,
                };
                control::holds(driver, &target, place, cancel)?;
                let pass = ask.then(|| self.door.pass(Call::Focus)).flatten();
                ask &= reach::not_password(&guard.window, false, pass)?;
                super::input_monitor::before_dispatch()?;
                let result = driver.dispatch(intent, guard.with_focus_target(focus), cancel);
                super::input_monitor::after_dispatch(result.is_ok());
                result
            })?;
            return Ok(vec![json!({"type":"text","text":SENT})]);
        }
        let loan = match input {
            Input::Paste(text) => Some(clipboard::Loan::take(text, || {
                cancel.load(std::sync::atomic::Ordering::Acquire) || super::input_monitor::interrupted()
            })?),
            _ => None,
        };
        control::holds(driver, &target, place, cancel)?;
        let window = guard.window.clone();
        let dispatch = image.intent(target, input, app.is_some())?;
        super::input_monitor::before_dispatch()?;
        let result = match dispatch {
            Dispatch::Move(point) => {
                super::input_monitor::still_quiet()?;
                super::input_monitor::dispatch_sent(true)?;
                guard.with_point(Some(point)).move_pointer(cancel)
            }
            Dispatch::Driver(intent, point) => {
                driver.dispatch(intent, guard.with_point(point).with_focus_target(focus), cancel)
            }
        };
        super::input_monitor::after_dispatch(result.is_ok());
        let mut read = true;
        let returned = loan.map(|loan| {
            read = clipboard::settle(result, || win32::responsive(&window), std::thread::sleep);
            loan.give_back()
        });
        result?;
        if !read {
            return Err(clipboard::SLOW);
        }
        let text = returned.map_or_else(|| SENT.to_owned(), |r| format!("{SENT} {}", r.note()));
        Ok(vec![json!({"type":"text","text":text})])
    }
}

#[cfg(test)]
pub(super) fn fixture_rows(app: &str, serial: u64, digest: [u8; 32], labels: &[&str]) -> String {
    let rows = labels
        .iter()
        .enumerate()
        .map(|(i, s)| (s.to_string(), [5, i as u32 * 20, 110, 15]))
        .collect();
    visual::Index::new(rows, [200, 300])
        .unwrap()
        .render(app, serial, &digest)
}

#[cfg(test)]
#[test]
fn a_batch_cannot_create_its_own_observation() {
    let desktop = Desktop::new(Path::new("absent-test-runtime"));
    assert!(desktop.batch_origin("Notes").is_err());
    assert!(!desktop.connected());
}

#[cfg(all(windows, test))]
#[test]
fn idle_retirement_preserves_window_numbers_and_launch_cooldown() {
    let mut desktop = Desktop::new(Path::new("bridge"));
    desktop.serial = 8;
    let prior = Instant::now();
    desktop.last_start = Some(prior);
    desktop.retire();
    // A driver that is gone by itself did not work.
    desktop.step_aside();
    assert_eq!(desktop.serial, 8);
    assert_eq!(desktop.last_start, Some(prior));
    assert!(!desktop.connected());
    assert!(desktop.document.is_none() && desktop.seen.is_none());
}

#[cfg(test)]
mod driver_paths {
    use super::*;
    use std::fs;

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn a_locator_never_borrows_a_previous_session_or_opens_after_cancellation() {
        let cancelled = Arc::new(AtomicBool::new(true));
        let mut fresh = Desktop::new(Path::new(""));
        assert!(fresh.fresh_locator("Notes"));
        assert!(matches!(
            fresh.locator_image("Notes", &cancelled),
            Err("Desktop operation cancelled.")
        ));
        assert!(fresh.last_start.is_none());
        for app in ["", "-app", "Notes\nMail", " Notes", "Notes\u{202e}"] {
            assert!(!fresh.fresh_locator(app));
        }
        for prior in 0..3 {
            let mut desktop = Desktop::new(Path::new(""));
            match prior {
                0 => desktop.last_start = Some(Instant::now()),
                1 => desktop.shared = Some("Notes".to_owned()),
                _ => desktop.serial = 1,
            }
            assert!(!desktop.fresh_locator("Notes"));
            assert!(desktop.seen.is_none() && !desktop.connected());
        }
    }

    const PACKAGE: &str = "windows-driver/os_adapter/windows/.build/computer-use-driver.exe";
    const SDK: &str = "Lib/site-packages/computer_use/_resources/os_adapter/windows/.build/computer-use-driver.exe";

    fn selected(root: &Path, expected: &Path) {
        assert_eq!(driver_path(root), expected);
        #[cfg(windows)]
        assert_eq!(driver_path(&Desktop::new(root).bridge), expected);
    }

    #[cfg(not(all(windows, feature = "native-runtime")))]
    #[test]
    fn checkout_uses_the_driver_in_the_venv_without_starting_an_interpreter() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        let dev = root.join(".venv").join(SDK);
        let packaged = root.join(PACKAGE);
        selected(root, &packaged);
        fs::create_dir_all(dev.parent().unwrap()).unwrap();
        selected(root, if cfg!(debug_assertions) { &dev } else { &packaged });
        // An incomplete old package must not be mistaken for a checkout.
        fs::create_dir(root.join("runtime")).unwrap();
        selected(root, &packaged);
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn native_runtime_refuses_an_sdk_driver_even_when_no_package_markers_exist() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        let dev = root.join(".venv").join(SDK);
        fs::create_dir_all(dev.parent().unwrap()).unwrap();
        fs::write(dev, b"test fixture").unwrap();
        selected(root, &root.join(PACKAGE));
        assert!(verified_driver_path(root).is_err());
    }

    #[test]
    fn standalone_driver_is_selected_without_python_and_with_stale_sdk_copies() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        let packaged = root.join(PACKAGE);
        fs::create_dir_all(packaged.parent().unwrap()).unwrap();
        selected(root, &packaged);
        assert!(verified_driver_path(root).is_err());
        for folder in [".venv", "runtime"] {
            let stale = root.join(folder).join(SDK);
            fs::create_dir_all(stale.parent().unwrap()).unwrap();
            fs::write(stale, b"stale test fixture").unwrap();
            // The packaged executable is still missing. Never search elsewhere.
            selected(root, &packaged);
        }
        fs::write(&packaged, b"damaged test fixture").unwrap();
        selected(root, &packaged);
    }

    #[test]
    fn broken_package_marker_prevents_checkout_fallback() {
        for marker in ["windows-driver", "runtime"] {
            let base = tempfile::tempdir().unwrap();
            let root = base.path();
            fs::create_dir(root.join(".venv")).unwrap();
            fs::write(root.join(marker), b"not a directory").unwrap();
            selected(root, &root.join(PACKAGE));
        }
    }

    #[cfg(all(unix, debug_assertions))]
    #[test]
    fn a_dangling_package_marker_is_not_absent() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path();
        fs::create_dir(root.join(".venv")).unwrap();
        std::os::unix::fs::symlink(root.join("missing"), root.join("windows-driver")).unwrap();
        selected(root, &root.join(PACKAGE));
    }
}
