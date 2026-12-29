//! Protocol 6, one outstanding request per persistent driver. No launcher,
//! raw MCP payloads, retry on timeout, or desktop-wide screenshot method.
use super::{
    check_cancel,
    protocol::{binding, confirmed, token, twin_binding, Frame, Image, INVALID, MAX_DIMENSION, NOT_FRONT},
    win32::{Foreground, Guard, Press, Windows},
    Result,
};
use crate::{accessibility::Door, desktop_driver::digest};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::windows::{io::OwnedHandle, process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

mod background;
mod directed;
mod elements;
#[cfg(test)]
pub(super) mod joined;
mod screen;
mod spare;
#[cfg(test)]
pub(crate) mod tally;
pub(super) use directed::{Directed, Pin};
pub(super) use spare::Spare;

const UNAVAILABLE: &str = "The Windows desktop driver could not be started.";
const UNKNOWN: &str = "Input may have been sent. Do not replay it. Inspect the window before continuing.";
// Only the pipe writer's own checks, before it writes, say BLOCKED.
fn outcome(reason: &'static str) -> &'static str {
    if reason == BLOCKED {
        super::super::input_monitor::withheld();
        BLOCKED
    } else {
        UNKNOWN
    }
}
const BLOCKED: &str = "Window, focus or input state changed before dispatch. No input was sent.";
// Windows remembered per driver session.
const KNOWN: usize = 32;
const MAX_LINE: usize = 12 * 1024 * 1024;
/// As much as one look at the pipe can bring. A picture is more than a megabyte.
const PIPE: usize = 64 * 1024;
const TIMEOUT_MS: u64 = 6_000;

/// Lifetime of one consent. Keep the same bound through resolution, begin,
/// capture and cleanup. The writer checks it again at the pipe boundary.
pub(super) struct CaptureScope {
    until: Instant,
    revoked: Arc<AtomicBool>,
    /// None while the person works on and their hands pause nothing, or still
    /// move off the button that allowed this.
    tick: Option<u32>,
    window: Foreground,
}

impl CaptureScope {
    pub(super) fn new(approved: Instant, revoked: Arc<AtomicBool>, window: &Foreground) -> Result<Arc<Self>> {
        Self::until(approved + super::stream::WINDOW, revoked, window)
    }

    fn until(until: Instant, revoked: Arc<AtomicBool>, window: &Foreground) -> Result<Arc<Self>> {
        let moving = super::super::input_monitor::hands_may_move();
        let tick = super::super::input_monitor::observed_tick().ok_or(BLOCKED)?;
        let scope = Arc::new(Self {
            until,
            revoked,
            tick: (!moving).then_some(tick),
            window: window.clone(),
        });
        scope.active()?;
        Ok(scope)
    }

    pub(super) fn active(&self) -> Result<()> {
        check_cancel(&self.revoked)?;
        if Instant::now() >= self.until {
            return Err(super::stream::TIMEOUT);
        }
        Ok(())
    }

    fn verify(&self) -> Result<()> {
        self.active()?;
        self.window.check()?;
        if self
            .tick
            .is_some_and(|tick| !super::super::input_monitor::unchanged(tick))
        {
            return Err(BLOCKED);
        }
        self.active()
    }
}

fn request_budget(start: Instant, max_ms: u64, until: Option<Instant>) -> Result<(u64, Instant)> {
    let limit = start + Duration::from_millis(max_ms);
    let deadline = until.map_or(limit, |end| end.min(limit));
    let ms = deadline.saturating_duration_since(start).as_millis() as u64;
    (ms > 0).then_some((ms, deadline)).ok_or(super::stream::TIMEOUT)
}

enum WriteGuard {
    Foreground(Box<Guard>),
    Over(super::win32::OverGuard),
    Directed(directed::Submission),
    Control(directed::control::Submission),
}

struct Packet {
    background_tick: Option<u32>,
    capture: Option<Arc<CaptureScope>>,
    line: Vec<u8>,
    guard: Option<WriteGuard>,
    cancel: Option<Arc<AtomicBool>>,
    deadline: Instant,
}

// Keep ordinary responses on the existing strict parser. Only the answer to a
// request for the names of running apps is a bounded line for typed decoding.
enum Incoming {
    Frame(Value),
    Picker(Vec<u8>),
}

enum Response {
    Result(Value),
    Names(Vec<String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    // Neither the picker nor the connection benchmark captures pixels.
    Metadata,
    Background,
    Directed,
    ForegroundRead,
    // A separate, single-use foreground connection. All reads still need
    // the exact-window permission and only a consuming call may dispatch.
    LocatorClick,
    // Same narrow wire allowlist, independent authority for a bounded run.
    Watch,
    Foreground,
}

impl Access {
    /// The driver of a worker that keeps it for its task.
    pub(super) fn start(self, exe: &Path, cancelled: &Arc<AtomicBool>, door: Door) -> Result<Driver> {
        match self {
            Self::Directed => Driver::connect_directed(exe, cancelled, door),
            _ => Driver::connect_behind(exe, cancelled, self, None, door),
        }
    }

    // Only these two can resolve a covered window.
    fn window_only(self) -> bool {
        matches!(self, Self::Background | Self::Directed)
    }

    fn pinned_capture(self) -> bool {
        self.window_only() || self.pinned_foreground()
    }

    fn locator(self) -> bool {
        self == Self::LocatorClick || self == Self::Watch
    }

    fn pinned_foreground(self) -> bool {
        self == Self::ForegroundRead || self.locator()
    }

    fn allows_input(self) -> bool {
        self == Self::Foreground || self.locator()
    }

    /// It may send input, and before that it takes the picture again. The others only look.
    fn compares(self) -> bool {
        self.allows_input() || self == Self::Directed
    }

    // The others only take pictures or the names of apps.
    fn may_list(self) -> bool {
        matches!(self, Self::Foreground | Self::Directed | Self::Background)
    }

    fn accepts(self, hello: &Value) -> bool {
        let Some(capabilities) = hello["capabilities"].as_array() else {
            return false;
        };
        let supports = |names: &[&str]| {
            names
                .iter()
                .all(|name| capabilities.iter().any(|v| v.as_str() == Some(*name)))
        };
        hello["platform"] == "windows"
            && hello["globalInputAllowed"] == self.allows_input()
            && supports(&["cancel", "requestDedup", "nativeOperations"])
            && (self == Self::Metadata
                || supports(&["nativeWindowCatalogue", "nativeWindowTitleSelection", "nativeCapture"]))
            && (!self.pinned_capture() || supports(&["nativeDirectory", "nativeCaptureKinds"]))
            && (self != Self::Directed
                || (supports(&["nativeDirectedFallbackV1", "nativeDispatchEvidenceV1"])
                    && directed::contract(hello).is_some()))
            && (!self.allows_input()
                || supports(&[
                    "nativeGlobalWindowClickV1",
                    "nativeGlobalInputIntentsV1",
                    "nativeGlobalInput:click",
                ]))
            && (self != Self::Foreground
                || supports(&[
                    "nativeGlobalInput:scroll",
                    "nativeGlobalInput:drag",
                    "nativeGlobalInput:insert",
                    "nativeGlobalInput:key",
                ]))
    }
}

fn digest_offered(hello: &Value) -> bool {
    hello["capabilities"]
        .as_array()
        .is_some_and(|names| names.iter().any(|name| name == digest::CAPABILITY))
}

/// What the driver is asked for at the start.
fn greeting(input: bool, door: Door) -> Value {
    let mut params = json!({"globalInputAllowed": input});
    if door.closed() {
        params["pixelsOnly"] = true.into();
    }
    params
}

/// A driver that was started for pixels only has to say that it is, and must
/// not offer the controls of a window at all.
fn keeps(hello: &Value, door: Door) -> bool {
    match door.closed() {
        true => hello["pixelsOnly"] == true && !elements::offered(hello) && directed::contract(hello).is_none(),
        false => hello.get("pixelsOnly").is_none(),
    }
}

// Outside an exact foreground capture scope, the connection can negotiate
// once, then only a single deadline-bound click can issue write packets.
fn locator_write_permits(session: &str, approved: bool, method: &str, params: &Value) -> bool {
    if method == "hello" {
        return !approved && session.is_empty() && params == &greeting(true, Door::Closed);
    }
    if !approved || session.is_empty() {
        return false;
    }
    let global = json!({"session":session,"global":true});
    match method {
        "begin" => {
            params.as_object().is_some_and(|obj| obj.len() == 3)
                && params["mode"] == "write"
                && params["target"] == global
                && single_left(&params["intent"], session)
        }
        "execute" => {
            params.as_object().is_some_and(|obj| obj.len() == 3)
                && token(&params["operation"]).is_ok()
                && params["step"] == 1
                && params["command"]
                    == json!({"kind":"global_input","primitiveId":"global",
                    "target":global,"foreground":false})
        }
        "finish" => params.as_object().is_some_and(|obj| obj.len() == 1) && token(&params["operation"]).is_ok(),
        _ => false,
    }
}

/// What names no window.
fn directory(session: &str) -> Value {
    json!({"session":session, "instance":null, "rootWindow":null, "surface":null, "node":null, "capture":null})
}

/// `soon`: a task that is about to start waits for them. It can do without a name that takes long.
fn names_query(session: &str, operation: &str, soon: bool) -> Value {
    let mut query = json!({"kind":"applications"});
    if soon {
        query["soon"] = json!(true);
    }
    json!({"operation":operation, "target":directory(session), "query":query})
}

fn single_left(intent: &Value, session: &str) -> bool {
    let params = &intent["parameters"];
    let window = &params["windowPoint"];
    let target = &window["target"];
    let point = &window["point"];
    let fields = |v: &Value, n: usize| v.as_object().is_some_and(|obj| obj.len() == n);
    !session.is_empty()
        && fields(intent, 3)
        && intent["globalInput"] == true
        && intent["kind"] == "click"
        && fields(params, 3)
        && params["button"] == "left"
        && params["count"].as_u64() == Some(1)
        && fields(window, 2)
        && fields(target, 6)
        && target["session"] == session
        && target.get("node").is_some_and(Value::is_null)
        && ["instance", "rootWindow", "surface", "capture"]
            .iter()
            .all(|field| token(&target[*field]).is_ok())
        && fields(point, 2)
        && ["x", "y"]
            .iter()
            .all(|axis| point[*axis].as_u64().is_some_and(|n| n < u64::from(MAX_DIMENSION)))
}

// Reuse the exact-window read allowlist. Additionally require the active
// foreground pin on every operation and the current session on every target.
fn foreground_read_permits(session: &str, pin: Option<(&str, &str)>, method: &str, params: &Value) -> bool {
    if !background::permits(method, params) {
        return false;
    }
    if method == "hello" {
        return session.is_empty() && pin.is_none();
    }
    let Some((app, title)) = pin else {
        return false;
    };
    if session.is_empty() || (method != "finish" && params["target"]["session"] != session) {
        return false;
    }
    match method {
        "inspect" => match params["query"]["kind"].as_str() {
            Some("applications") => params["query"]["windowTitle"] == title,
            Some("windowCatalogue") => params["query"]["appName"] == app,
            _ => false,
        },
        "begin" | "capture" | "finish" => true,
        _ => false,
    }
}

// The shared binding check below establishes uniqueness and the session,
// native surface and foreground identity. Also reject partial or supplemented
// directory entries for this one-shot capture.
fn native_foreground_rows(directory: &Value, catalogue: &Value, title: &str) -> bool {
    use super::protocol::complete;
    directory["scope"] == "runningWindows"
        && [directory, catalogue]
            .iter()
            .all(|reply| reply["stopReasons"].as_array().is_some_and(Vec::is_empty) && complete(reply))
        && complete(&directory["applications"][0]["windows"][0])
        && catalogue["windows"].as_array().is_some_and(|rows| {
            rows.iter().any(|row| {
                let window = &row["window"];
                window["title"] == title
                    && complete(row)
                    && complete(window)
                    && window.get("node").is_some_and(Value::is_null)
                    && window.get("parent").is_some_and(Value::is_null)
            })
        })
}

// A process name is never an alternative spelling for a Private picker
// choice or a locator request. Only the dedicated current-frame entry can
// select it, without retrying the directory query under a different name.
#[derive(Clone, Copy)]
enum ReadName {
    Display,
    PinnedProcess,
}

impl ReadName {
    fn accepts(self, directory: &Value, requested: Option<&str>, _process: &str) -> bool {
        match self {
            Self::Display => super::protocol::private_directory(directory, requested),
            Self::PinnedProcess => {
                requested == Some(_process) && super::protocol::current_directory(directory, _process)
            }
        }
    }
}

pub(super) struct Driver {
    access: Access,
    click_contract: Option<&'static str>,
    /// It can list the controls of a window.
    elements: bool,
    /// It can compare a window by a digest of its pixels, and somebody here may ask for that.
    digests: bool,
    /// Why it refused a request about a control. It goes on after that.
    declined: Option<&'static str>,
    until: Option<Instant>,
    scope: Option<Arc<CaptureScope>>,
    // Closing this job kills our driver and its private helpers, including on
    // a stuck pipe or worker crash. No route here launches user applications.
    job: Option<OwnedHandle>,
    process: Child,
    /// The last request got no answer, so nobody knows how far it went.
    unanswered: bool,
    /// The request under way is for the names of running apps.
    naming: Arc<AtomicBool>,
    requests: SyncSender<Packet>,
    replies: Receiver<Result<Incoming>>,
    aborted: Arc<AtomicBool>,
    session: String,
    id: u64,
    pub(super) retired: bool,
    /// It was asked for more than the names of running apps.
    #[cfg(test)]
    pub(super) looked: bool,
    // What this session bound while a window's title was its own. The driver
    // keeps the tokens of a handle, so they tell equal titles apart later.
    known: Vec<((usize, u32), Value)>,
}

fn write_loop(
    mut input: impl Write,
    queue: Receiver<Packet>,
    failures: SyncSender<Result<Incoming>>,
    aborted: &AtomicBool,
) {
    while let Ok(packet) = queue.recv() {
        let sent = (|| {
            if let Some(guard) = packet.guard {
                match guard {
                    WriteGuard::Foreground(g) => g.check(),
                    WriteGuard::Over(g) => g.check(),
                    WriteGuard::Directed(g) => g.check(),
                    WriteGuard::Control(g) => g.check(),
                }
                .map_err(|_| BLOCKED)?;
            }
            if let Some(scope) = packet.capture {
                scope.verify()?;
            }
            if packet
                .background_tick
                .is_some_and(|tick| !super::super::input_monitor::unchanged(tick))
            {
                return Err(BLOCKED);
            }
            if Instant::now() >= packet.deadline {
                return Err(UNAVAILABLE);
            }
            if let Some(cancel) = packet.cancel {
                check_cancel(&cancel)?;
                check_cancel(aborted)?;
            }
            input
                .write_all(&packet.line)
                .and_then(|_| input.flush())
                .map_err(|_| UNAVAILABLE)
        })();
        if let Err(reason) = sent {
            let _ = failures.try_send(Err(reason));
            break;
        }
    }
}

fn parse_frame(line: &[u8]) -> Result<Option<Value>> {
    let frame = crate::mcp_native::parse_json(line).ok_or(INVALID)?;
    let notice = frame
        .as_object()
        .is_some_and(|obj| obj.len() == 1 && obj.contains_key("visualPointer"));
    Ok((!notice).then_some(frame))
}

fn read_loop(output: impl Read, replies: SyncSender<Result<Incoming>>, naming: &AtomicBool) {
    let mut stream = BufReader::with_capacity(PIPE, output);
    loop {
        let mut line = Vec::new();
        let complete = stream
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)
            .is_ok_and(|n| n <= MAX_LINE && line.last() == Some(&b'\n'));
        if !complete {
            let _ = replies.try_send(Err(INVALID));
            return;
        }
        let incoming = if naming.load(Ordering::Acquire) {
            Incoming::Picker(line)
        } else {
            match parse_frame(&line) {
                Ok(None) => continue,
                Ok(Some(value)) => Incoming::Frame(value),
                Err(reason) => {
                    let _ = replies.try_send(Err(reason));
                    return;
                }
            }
        };
        if replies.send(Ok(incoming)).is_err() {
            return;
        }
    }
}

fn driver_command(exe: &Path, dir: &Path) -> Command {
    // The same program, but only its driver mode.
    helper_command(exe, dir, &[crate::desktop_driver::DRIVER])
}

/// A second process of ours that only talks over its pipes.
pub(super) fn helper_command(exe: &Path, dir: &Path, arguments: &[impl AsRef<std::ffi::OsStr>]) -> Command {
    let mut command = Command::new(exe);
    command.args(arguments);
    // No inherited provider secrets.
    command
        .current_dir(dir)
        .env_clear()
        .creation_flags(0x0800_0000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in [
        "SystemRoot",
        "SystemDrive",
        "WINDIR",
        "TEMP",
        "TMP",
        "LOCALAPPDATA",
        "USERPROFILE",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
}

impl Driver {
    pub(super) fn scoped<T>(
        &mut self,
        scope: Option<Arc<CaptureScope>>,
        read: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.scope = scope;
        let result = read(self);
        self.scope = None;
        result
    }

    /// For tests that also read the controls of a window.
    #[cfg(test)]
    pub(super) fn start(exe: &Path, cancelled: &Arc<AtomicBool>) -> Result<Self> {
        Access::Foreground.start(exe, cancelled, Door::Open)
    }

    /// It is up and answers. False after a crash, a refusal or a stop in the middle of a request.
    pub(super) fn works(&self) -> bool {
        !self.retired
    }

    /// It works and its process is there. One that crashed while nobody asked it for anything has told nobody.
    pub(super) fn lives(&mut self) -> bool {
        self.works() && matches!(self.process.try_wait(), Ok(None))
    }

    /// The windows of a task that is over.
    pub(super) fn forget(&mut self) {
        self.known.clear();
    }

    /// Its last request got an answer, if only to its cancellation.
    pub(super) fn answers(&self) -> bool {
        !self.unanswered
    }

    pub(super) fn start_locator(exe: &Path, cancelled: &Arc<AtomicBool>) -> Result<Self> {
        Self::connect_until(exe, cancelled, Access::LocatorClick, None)
    }

    /// Puts another process of ours under the driver's own lifetime. It ends
    /// with the driver, and at the latest with the app.
    pub(super) fn adopt(&self, child: &mut Child) -> Result<()> {
        let job = self.job.as_ref().ok_or(UNAVAILABLE)?;
        crate::child_job::join_or_stop(job, child).map_err(|_| UNAVAILABLE)
    }

    pub(super) fn start_watch(exe: &Path, cancelled: &Arc<AtomicBool>) -> Result<Self> {
        Self::connect_until(exe, cancelled, Access::Watch, None)
    }

    /// Nothing will be compared with its pictures any more.
    pub(super) fn only_looks(&mut self) {
        self.digests = false;
    }

    pub(super) fn locator_sample(
        &mut self,
        window: &Foreground,
        app: &str,
        previous: Option<&Value>,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<(Value, Frame)> {
        self.locator_take(window, app, previous, cancel, deadline, |driver, binding| {
            driver.capture_bound(binding, cancel)
        })
    }

    /// The same window again, only to compare it with this picture.
    pub(super) fn locator_again(
        &mut self,
        window: &Foreground,
        app: &str,
        (binding, seen): (&Value, &Image),
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<Image> {
        let take = |driver: &mut Self, binding: &Value| driver.compare_bound(binding, seen, cancel);
        let (_, image) = self.locator_take(window, app, Some(binding), cancel, deadline, take)?;
        Ok(image)
    }

    fn locator_take<T: AsRef<Image>>(
        &mut self,
        window: &Foreground,
        app: &str,
        previous: Option<&Value>,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
        take: impl FnOnce(&mut Self, &Value) -> Result<T>,
    ) -> Result<(Value, T)> {
        if !self.access.locator() || self.scope.is_some() || self.until.is_some() {
            return Err(INVALID);
        }
        let until = deadline.min(Instant::now() + super::stream::WINDOW);
        let scope = CaptureScope::until(until, cancel.clone(), window)?;
        self.scoped(Some(scope.clone()), |driver| {
            scope.verify()?;
            let binding = driver.resolve(window, Some(app), true, cancel)?;
            if previous.is_some_and(|prior| prior != &binding) {
                return Err(BLOCKED);
            }
            scope.verify()?;
            let taken = take(driver, &binding)?;
            scope.verify()?;
            window.check_geometry(taken.as_ref())?;
            Ok((binding, taken))
        })
    }

    // Keep the connection local to this call. There is exactly one pull,
    // no stream or input lease, and no retry via a normal foreground driver.
    pub(super) fn locator_frame(
        exe: &Path,
        window: &Foreground,
        app: &str,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Frame> {
        Self::read_frame(exe, window, app, ReadName::Display, cancelled)
    }

    pub(super) fn current_frame(
        exe: &Path,
        window: &Foreground,
        app: &str,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Frame> {
        if app != window.app {
            return Err(INVALID);
        }
        Self::read_frame(exe, window, app, ReadName::PinnedProcess, cancelled)
    }

    fn read_frame(
        exe: &Path,
        window: &Foreground,
        app: &str,
        name: ReadName,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Frame> {
        check_cancel(cancelled)?;
        super::super::input_monitor::before_dispatch()?;
        window.check()?;
        let mut driver = Self::connect_until(exe, cancelled, Access::ForegroundRead, None)?;
        let scope = CaptureScope::new(Instant::now(), cancelled.clone(), window)?;
        driver.scoped(Some(scope.clone()), |driver| {
            scope.verify()?;
            let target = driver.resolve_named(window, Some(app), true, name, cancelled)?;
            scope.verify()?;
            let frame = driver.capture_bound(&target, cancelled)?;
            scope.verify()?;
            window.check_geometry(&frame.image)?;
            Ok(frame)
        })
    }

    pub(super) fn connect(exe: &Path, cancelled: &Arc<AtomicBool>) -> Result<Self> {
        Self::connect_until(exe, cancelled, Access::Metadata, None)
    }

    /// For connections that never ask for the controls of a window. The others
    /// have to say which door they stand behind.
    fn connect_until(exe: &Path, cancelled: &Arc<AtomicBool>, access: Access, until: Option<Instant>) -> Result<Self> {
        Self::connect_behind(exe, cancelled, access, until, Door::new(!access.may_list()))
    }

    fn connect_behind(
        exe: &Path,
        cancelled: &Arc<AtomicBool>,
        access: Access,
        until: Option<Instant>,
        door: Door,
    ) -> Result<Self> {
        let dir = exe.parent().ok_or(UNAVAILABLE)?;
        if !exe.is_absolute() || !exe.is_file() {
            return Err("The program file of Vayun is no longer there. Restart the app or install it again.");
        }
        let mut command = driver_command(exe, dir);
        check_cancel(cancelled)?;
        let mut child = command.spawn().map_err(|_| UNAVAILABLE)?;
        #[cfg(test)]
        tally::start(access, child.id());
        let job = crate::child_job::attach_or_stop(&mut child).map_err(|_| UNAVAILABLE)?;
        let input = child.stdin.take().ok_or(UNAVAILABLE)?;
        let output = child.stdout.take().ok_or(UNAVAILABLE)?;
        #[cfg(test)]
        let output = joined::forged::Forged::new(tally::Counted::new(output));
        let (requests, queue) = mpsc::sync_channel(1);
        let (tx, replies) = mpsc::sync_channel(1);
        let failures = tx.clone();
        let aborted = Arc::new(AtomicBool::new(false));
        let writer_aborted = aborted.clone();
        let naming = Arc::new(AtomicBool::new(false));
        let names = naming.clone();
        thread::Builder::new()
            .name("desktop-driver-in".into())
            .spawn(move || write_loop(input, queue, failures, &writer_aborted))
            .map_err(|_| UNAVAILABLE)?;
        thread::Builder::new()
            .name("desktop-driver-out".into())
            .spawn(move || read_loop(output, tx, &names))
            .map_err(|_| UNAVAILABLE)?;
        let mut driver = Self {
            access,
            click_contract: None,
            elements: false,
            digests: false,
            declined: None,
            until,
            scope: None,
            // The job, not the handle in Child, now owns driver lifetime.
            job: Some(job),
            process: child,
            unanswered: false,
            naming,
            requests,
            replies,
            aborted,
            session: String::new(),
            id: 0,
            retired: false,
            #[cfg(test)]
            looked: false,
            known: Vec::new(),
        };
        let hello = driver.call("hello", greeting(access.allows_input(), door), None, cancelled)?;
        if !access.accepts(&hello) || !keeps(&hello, door) {
            return Err("The Windows driver did not negotiate the required protocol 6 capabilities.");
        }
        driver.elements = elements::offered(&hello);
        driver.digests = access.compares() && digest_offered(&hello);
        if access == Access::Directed {
            driver.click_contract = directed::contract(&hello);
        }
        Ok(driver)
    }

    /// Dedicated, short-lived read session for the Private mode picker. It has no input capability, target or
    /// capture.
    pub(super) fn running_applications(
        exe: &Path,
        budget: Duration,
        cancelled: &Arc<AtomicBool>,
    ) -> Result<Vec<String>> {
        let until = Instant::now() + budget;
        Self::connect_until(exe, cancelled, Access::Metadata, Some(until))?.names(until, false, cancelled)
    }

    /// The names of the running apps and nothing else: no title, window or picture. Only this call may ask for them,
    /// whatever else the connection may do.
    pub(super) fn names(&mut self, until: Instant, soon: bool, cancelled: &Arc<AtomicBool>) -> Result<Vec<String>> {
        if self.access.pinned_foreground() || self.scope.is_some() {
            return Err(INVALID);
        }
        self.until = Some(until);
        let target = self.directory();
        let names = self.begin(&target, None, cancelled).and_then(|operation| {
            let params = names_query(&self.session, &operation, soon);
            self.naming.store(true, Ordering::Release);
            let reply = self.request("inspect", params, None, cancelled);
            self.naming.store(false, Ordering::Release);
            let reply = reply?;
            self.finish(&operation, cancelled)?;
            match reply {
                Response::Names(names) => Ok(names),
                Response::Result(_) => Err(INVALID),
            }
        });
        self.until = None;
        names
    }

    /// No window: the list of them.
    fn directory(&self) -> Value {
        directory(&self.session)
    }

    /// The titles of one app's windows, to find them in the list that Windows
    /// gives. They stay on this PC and never go into a result.
    pub(super) fn captions(&mut self, app: &str, cancel: &Arc<AtomicBool>) -> Result<Vec<String>> {
        if self.access != Access::Foreground || !super::activate::app_name(app) {
            return Err(INVALID);
        }
        let target = self.directory();
        let operation = self.begin(&target, None, cancel)?;
        let reply = self.call(
            "inspect",
            json!({"operation":operation, "target":target,
                "query":{"kind":"windowCatalogue", "appName":app}}),
            None,
            cancel,
        )?;
        self.finish(&operation, cancel)?;
        super::protocol::captions(&self.session, app, &reply)
    }

    pub(super) fn empty_read(&mut self, cancel: &Arc<AtomicBool>) -> Result<()> {
        let target = self.directory();
        let operation = self.begin(&target, None, cancel)?;
        self.finish(&operation, cancel)
    }

    fn call(
        &mut self,
        method: &str,
        params: Value,
        guard: Option<WriteGuard>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Value> {
        match self.request(method, params, guard, cancel)? {
            Response::Result(result) => Ok(result),
            Response::Names(_) => Err(INVALID),
        }
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        guard: Option<WriteGuard>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Response> {
        // Give a useful stage without copying an untrusted error, caption,
        // typed text, token, or screenshot out of the driver.
        let failed = match method {
            "hello" => "Windows driver handshake failed.",
            "begin" if params["mode"] == "write" => "The driver rejected preparation of the approved input.",
            "begin" => "The driver could not open the requested window read.",
            "inspect" if self.until.is_some() => "The driver could not read the application list.",
            "inspect" if params["query"]["kind"] == "applications" => "The driver rejected the exact title lookup.",
            "inspect" if params["query"]["kind"] == "inputContext" => "The driver could not verify directed input.",
            "inspect" => "The driver rejected the window catalogue query.",
            "capture" if self.access.window_only() => "The driver could not capture the approved window.",
            "capture" if params["kind"] == "display" => "The driver could not capture the screen.",
            "capture" => "The driver could not capture the approved foreground window.",
            "finish" => "The driver could not close the current operation.",
            _ => INVALID,
        };
        let reply =
            self.exchange(method, params, guard, cancel).map_err(
                |reason| {
                    if reason == INVALID {
                        failed
                    } else {
                        reason
                    }
                },
            );
        if let Some(reason) = self.declined.take() {
            return Err(reason);
        }
        if reply.is_err() {
            self.retired = true;
        }
        reply
    }

    fn exchange(
        &mut self,
        method: &str,
        params: Value,
        guard: Option<WriteGuard>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Response> {
        self.unanswered = false;
        check_cancel(cancel)?;
        let hello = method == "hello";
        let names = self.naming.load(Ordering::Acquire)
            && params["operation"].as_str().is_some_and(|operation| {
                [false, true]
                    .map(|soon| names_query(&self.session, operation, soon))
                    .contains(&params)
            });
        if self.access == Access::Background && !names && !background::permits(method, &params) {
            return Err(INVALID);
        }
        if self.access.locator()
            && self.scope.is_none()
            && !locator_write_permits(&self.session, self.until.is_some(), method, &params)
        {
            return Err(INVALID);
        }
        if self.access == Access::ForegroundRead || (self.access.locator() && self.scope.is_some()) {
            let pin = self
                .scope
                .as_ref()
                .map(|s| (s.window.app.as_str(), s.window.title.as_str()));
            if !foreground_read_permits(&self.session, pin, method, &params) {
                return Err(INVALID);
            }
        }
        if self.access == Access::Directed
            && !names
            && !directed::permits(&self.session, self.click_contract, method, &params, guard.as_ref())
        {
            return Err(INVALID);
        }
        // Only the window named in a question about the whole screen.
        let over = self.access == Access::Foreground && matches!(guard, Some(WriteGuard::Over(_)));
        if !matches!(
            (self.access, &guard),
            (_, None)
                | (
                    Access::Foreground | Access::LocatorClick | Access::Watch,
                    Some(WriteGuard::Foreground(_))
                )
                | (Access::Directed, Some(WriteGuard::Directed(_) | WriteGuard::Control(_)))
        ) && !over
        {
            return Err(INVALID);
        }
        if self.retired || hello != self.session.is_empty() || (method == "execute") != guard.is_some() {
            return Err(INVALID);
        }
        if !hello {
            self.id = self.id.checked_add(1).ok_or(INVALID)?;
        }
        let id = self.id;
        // Never ask a driver that did not offer it.
        let controls = elements::watched(method, &params);
        let beside = matches!(&guard, Some(WriteGuard::Directed(sent)) if sent.beside());
        if (controls && !self.elements) || (params.get("digest").is_some() && !self.digests) {
            return Err(INVALID);
        }
        let timeout = match method {
            "hello" => 10_000,
            "finish" => 1_000,
            "inspect" if self.until.is_some() => 20_000,
            "execute" => 2_500,
            _ => TIMEOUT_MS,
        };
        // Background reads have no stream lease. Pin the approved input
        // tick across native lookup, queueing and the final pipe write.
        let background_tick = if self.access.window_only() && !hello {
            super::super::input_monitor::before_dispatch()?;
            // A look may go on while the hand moves off the button, an input not.
            let moving = guard.is_none() && super::super::input_monitor::hands_may_move();
            let tick = super::super::input_monitor::observed_tick().ok_or(BLOCKED)?;
            // Where the person goes on working, the guard of an input looks at
            // its window, and a read needs no more than that.
            (!moving && !super::super::input_monitor::lenient()).then_some(tick)
        } else {
            None
        };
        let capture = if method == "capture" || self.access.pinned_foreground() {
            self.scope.clone()
        } else {
            None
        };
        if let Some(scope) = &self.scope {
            scope.active()?;
            super::super::input_monitor::before_dispatch()?;
        }
        let limit = self.scope.as_ref().map(|s| s.until).or(self.until);
        let (timeout, deadline) = request_budget(Instant::now(), timeout, limit)?;
        let mut request = json!({"version":6, "id":id, "method":method, "params":params});
        if !hello {
            request["session"] = json!(self.session);
            let patience = if method == "elements" {
                elements::PATIENCE
            } else {
                timeout
            };
            request["timeoutMs"] = json!(timeout.min(patience));
        }
        let mut line = serde_json::to_vec(&request).map_err(|_| INVALID)?;
        if line.len() > 32 * 1024 {
            return Err(INVALID);
        }
        line.push(b'\n');
        #[cfg(test)]
        {
            tally::sent(method, &request["params"], line.len());
            self.looked |= !names && !matches!(method, "hello" | "begin" | "finish");
        }
        let mut motion = match &guard {
            Some(WriteGuard::Foreground(g)) => g.motion,
            _ => None,
        };
        self.requests
            .try_send(Packet {
                background_tick,
                capture,
                line,
                guard,
                cancel: Some(cancel.clone()),
                deadline,
            })
            .inspect_err(|_| self.unanswered = true)
            .map_err(|_| UNAVAILABLE)?;
        let mut response = loop {
            if cancel.load(Ordering::Acquire)
                || self.scope.as_ref().is_some_and(|s| s.revoked.load(Ordering::Acquire))
                || Instant::now() >= deadline
                || super::super::input_monitor::interrupted()
                || motion.as_mut().is_some_and(|path| path.check_progress(false).is_err())
            {
                // The writer may still be checking the route. Invalidate
                // queued input too, while leaving the cancel packet usable.
                self.aborted.store(true, Ordering::Release);
                if !hello {
                    // Allow the driver's paired button/key release to run
                    // before dropping the job. Do not issue a second input.
                    let mut line = json!({"version":6, "session":self.session, "cancel":id})
                        .to_string()
                        .into_bytes();
                    line.push(b'\n');
                    let grace = Duration::from_millis(900);
                    let _ = self.requests.try_send(Packet {
                        background_tick: None,
                        capture: None,
                        line,
                        guard: None,
                        cancel: None,
                        deadline: Instant::now() + grace,
                    });
                    self.unanswered = !matches!(self.replies.recv_timeout(grace), Ok(Ok(_)));
                }
                return Err("Desktop driver timed out or was cancelled. Read again before continuing.");
            }
            match self.replies.recv_timeout(Duration::from_millis(15)) {
                Ok(reply) => match reply.inspect_err(|_| self.unanswered = true)? {
                    Incoming::Frame(value) => break value,
                    Incoming::Picker(bytes) if names => {
                        let names =
                            crate::running_apps::picker::decode(&bytes, id, &self.session).map_err(|_| INVALID)?;
                        let Some(names) = names else { continue };
                        check_cancel(cancel)?;
                        if Instant::now() >= deadline {
                            return Err(UNAVAILABLE);
                        }
                        return Ok(Response::Names(names));
                    }
                    // Something the driver said unasked, before the reader knew that the names were there.
                    Incoming::Picker(bytes) => {
                        if let Some(value) = parse_frame(&bytes)? {
                            break value;
                        }
                    }
                },
                Err(RecvTimeoutError::Timeout) => {
                    #[cfg(test)]
                    tally::idle("reply");
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.unanswered = true;
                    return Err(UNAVAILABLE);
                }
            }
        };
        if response["version"] != 6
            || response["id"].as_u64() != Some(id)
            || response.get("error").is_some()
            || !response["result"].is_object()
        {
            if response["version"] == 6 && response["id"].as_u64() == Some(id) && response["session"] == self.session {
                let error = &response["error"];
                self.declined = elements::declined(method, controls, error)
                    .or_else(|| directed::beside::declined(error).filter(|_| beside));
            }
            return Err(INVALID);
        }
        let session = token(&response["session"])?;
        if hello {
            self.session = session.to_owned();
        } else if session != self.session {
            return Err(INVALID);
        }
        if let Some(mut path) = motion {
            path.check_progress(true)?;
        }
        Ok(Response::Result(response["result"].take()))
    }

    /// The driver ended, or does not answer, while it may hold a press in a
    /// covered window. End it, so that it can send no more, then ask that
    /// window once to drop the press. Never a release: that could be a click.
    fn let_go(&mut self, press: &Press, windows: &impl Windows) {
        let held = press.held(windows);
        self.job = None;
        let end = Instant::now() + Duration::from_millis(500);
        while !matches!(self.process.try_wait(), Ok(Some(_))) {
            if Instant::now() >= end {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        if let Some(window) = held.filter(|_| press.held(windows) == held) {
            windows.cancel(window);
        }
    }

    fn begin(&mut self, target: &Value, intent: Option<Value>, cancel: &Arc<AtomicBool>) -> Result<String> {
        let mode = if intent.is_some() { "write" } else { "read" };
        let intent = intent.unwrap_or_else(|| json!({"kind":"read", "parameters":{}}));
        let reply = self.call(
            "begin",
            json!({"mode":mode, "target":target, "intent":intent}),
            None,
            cancel,
        )?;
        if reply["target"] != *target || token(&reply["operation"]).is_err() {
            self.retired = true;
            return Err("The driver returned a different operation or target binding.");
        }
        Ok(token(&reply["operation"])?.to_owned())
    }

    fn finish(&mut self, operation: &str, cancel: &Arc<AtomicBool>) -> Result<()> {
        let reply = self.call("finish", json!({"operation":operation}), None, cancel)?;
        if reply["cleanup"] != "complete" || reply.get("foregroundPending").is_some() {
            self.retired = true;
            return Err("The driver could not verify operation cleanup.");
        }
        Ok(())
    }

    pub(super) fn resolve(
        &mut self,
        window: &Foreground,
        app: Option<&str>,
        private: bool,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Value> {
        self.resolve_named(window, app, private, ReadName::Display, cancel)
    }

    fn resolve_named(
        &mut self,
        window: &Foreground,
        app: Option<&str>,
        private: bool,
        name: ReadName,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Value> {
        if matches!(name, ReadName::PinnedProcess)
            && (self.access != Access::ForegroundRead || app != Some(window.app.as_str()))
        {
            return Err(INVALID);
        }
        if self.access.pinned_foreground() {
            if !private
                || !app.is_some_and(super::super::private_drive::valid_name)
                || self.scope.as_ref().is_none_or(|s| &s.window != window)
            {
                return Err(INVALID);
            }
        } else if self.access != Access::Foreground {
            return Err(INVALID);
        }
        let target = self.directory();
        let operation = self.begin(&target, None, cancel)?;
        let params = |query| json!({"operation": operation, "target": target, "query": query});
        // These two narrow queries avoid the driver's UIA supplement to a
        // general applications query. The title never leaves this machine.
        let exact = self.call(
            "inspect",
            params(json!({"kind":"applications", "windowTitle":window.title})),
            None,
            cancel,
        )?;
        if private && !name.accepts(&exact, app, &window.app) {
            self.finish(&operation, cancel)?;
            // Tells only that the selected app is not in front, so that the
            // session can ask to bring it forward. Nothing else was read.
            if self.access == Access::Foreground && super::protocol::other_app(&exact, app) {
                return Err(NOT_FRONT);
            }
            return Err(super::super::private_drive::REFUSAL);
        }
        let catalogue = self.call(
            "inspect",
            params(json!({"kind":"windowCatalogue", "appName":window.app})),
            None,
            cancel,
        )?;
        self.finish(&operation, cancel)?;
        if private && !super::protocol::complete(&catalogue) {
            return Err(super::super::private_drive::REFUSAL);
        }
        if self.access.pinned_foreground() && !native_foreground_rows(&exact, &catalogue, &window.title) {
            return Err(INVALID);
        }
        let identity = window.identity();
        let known = self.known.iter().position(|(id, _)| *id == identity);
        if !private && self.access == Access::Foreground && exact["windowTitle"]["complete"] == false {
            return twin_binding(
                &self.session,
                &window.title,
                &window.app,
                app,
                &exact,
                &catalogue,
                known.map(|at| &self.known[at].1),
            );
        }
        let bound = binding(&self.session, &window.title, &window.app, app, &exact, &catalogue)?;
        if let Some(at) = known {
            self.known.remove(at);
        } else if self.known.len() >= KNOWN {
            self.known.remove(0);
        }
        self.known.push((identity, bound.clone()));
        Ok(bound)
    }

    pub(super) fn capture(&mut self, target: &Value, cancel: &Arc<AtomicBool>) -> Result<Frame> {
        if self.access != Access::Foreground {
            return Err(INVALID);
        }
        self.capture_bound(target, cancel)
    }

    /// The same window again right before an input, only to compare it with the picture that was approved.
    pub(super) fn capture_again(&mut self, target: &Value, seen: &Image, cancel: &Arc<AtomicBool>) -> Result<Image> {
        if self.access != Access::Foreground {
            return Err(INVALID);
        }
        self.compare_bound(target, seen, cancel)
    }

    /// A picture to look at, with a digest of its pixels for the next comparison if the driver has one.
    fn capture_bound(&mut self, target: &Value, cancel: &Arc<AtomicBool>) -> Result<Frame> {
        let digest = self.digests.then_some(digest::BESIDE);
        Image::unpack(self.pixels(target, digest, cancel)?, target)
    }

    /// A new picture that nobody looks at. It is taken like any other, and compared by the digest of the same pixels.
    /// Without a digest of the approved one there is nothing to compare that with, so then the PNG comes again.
    fn compare_bound(&mut self, target: &Value, seen: &Image, cancel: &Arc<AtomicBool>) -> Result<Image> {
        if !self.digests || !seen.has_digest() {
            return Ok(self.capture_bound(target, cancel)?.image);
        }
        Image::compared(&self.pixels(target, Some(digest::ONLY), cancel)?, target)
    }

    fn pixels(&mut self, target: &Value, digest: Option<&str>, cancel: &Arc<AtomicBool>) -> Result<Value> {
        let operation = self.begin(target, None, cancel)?;
        let mut params = json!({"operation":operation, "target":target,
            "kind":"window", "maxDimension":MAX_DIMENSION});
        if let Some(digest) = digest {
            params["digest"] = digest.into();
        }
        let pixels = self.call("capture", params, None, cancel)?;
        self.finish(&operation, cancel)?;
        if self.access.pinned_capture()
            && (!super::protocol::complete(&pixels)
                || pixels.get("windowScopeChanged").is_some_and(|value| value != false))
        {
            return Err(INVALID);
        }
        Ok(pixels)
    }

    pub(super) fn click_once(
        mut self,
        intent: Value,
        guard: Guard,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<()> {
        if self.access != Access::LocatorClick {
            return Err(INVALID);
        }
        self.single_click(intent, guard, cancel, deadline)
    }

    pub(super) fn watch_click(
        &mut self,
        intent: Value,
        guard: Guard,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<()> {
        if self.access != Access::Watch {
            return Err(INVALID);
        }
        let result = self.single_click(intent, guard, cancel, deadline);
        self.until = None;
        if result.is_err() {
            self.retired = true;
        }
        result
    }

    fn single_click(&mut self, intent: Value, guard: Guard, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<()> {
        if !self.access.locator()
            || self.scope.is_some()
            || self.until.is_some()
            || Instant::now() >= deadline
            || !single_left(&intent, &self.session)
        {
            return Err(INVALID);
        }
        self.until = Some(deadline);
        self.dispatch_checked(intent, guard, cancel)
    }

    pub(super) fn dispatch(&mut self, intent: Value, guard: Guard, cancel: &Arc<AtomicBool>) -> Result<()> {
        if self.access != Access::Foreground {
            return Err(INVALID);
        }
        self.dispatch_checked(intent, guard, cancel)
    }

    fn dispatch_checked(&mut self, intent: Value, mut guard: Guard, cancel: &Arc<AtomicBool>) -> Result<()> {
        guard.bind_intent(&intent)?;
        guard.check()?;
        self.send_global(intent, WriteGuard::Foreground(Box::new(guard)), cancel)
    }

    fn send_global(&mut self, intent: Value, guard: WriteGuard, cancel: &Arc<AtomicBool>) -> Result<()> {
        let pointer = matches!(intent["kind"].as_str(), Some("click" | "scroll" | "drag"));
        let target = json!({"session":self.session, "global":true});
        let operation = self.begin(&target, Some(intent), cancel)?;
        // The driver only dispatches on execute. Re-check at the pipe write,
        // after any time spent preparing the operation.
        let command = json!({"kind":"global_input", "primitiveId":"global",
            "target":target, "foreground":false});
        let params = json!({"operation":operation, "step":1, "command":command});
        if let Err(reason) = super::super::input_monitor::still_quiet() {
            self.finish(&operation, cancel)?;
            return Err(reason);
        }
        if let Err(reason) = super::super::input_monitor::dispatch_sent(pointer) {
            self.retired = true;
            return Err(reason);
        }
        let reply = self.call("execute", params, Some(guard), cancel).map_err(outcome)?;
        // An RPC can succeed even if the driver declined or only partially
        // dispatched the input. Never absorb user input during cleanup.
        let dispatched = confirmed(&reply, &target);
        super::super::input_monitor::after_dispatch(dispatched);
        self.finish(&operation, cancel).map_err(|_| UNKNOWN)?;
        if !dispatched {
            self.retired = true;
            return Err(UNKNOWN);
        }
        Ok(())
    }
}

#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod tests {
    use super::*;

    #[test]
    fn locator_click_only_allows_a_single_window_bound_left_button() {
        let intent = json!({"globalInput":true,"kind":"click","parameters":{"button":"left","count":1,
            "windowPoint":{"target":{"session":"s","instance":"i","rootWindow":"w","surface":"a",
              "node":null,"capture":"c"},"point":{"x":7,"y":8}}}});
        assert!(single_left(&intent, "s"));
        assert!(!single_left(&intent, "other"));
        let target = json!({"session":"s","global":true});
        let begin = json!({"mode":"write","target":target,"intent":intent});
        let execute = json!({"operation":"op","step":1,"command":{
            "kind":"global_input","primitiveId":"global","target":target,"foreground":false}});
        for (method, packet) in [("begin", &begin), ("execute", &execute)] {
            assert!(!locator_write_permits("s", false, method, packet));
            assert!(!locator_write_permits("other", true, method, packet));
            assert!(locator_write_permits("s", true, method, packet));
        }
        let mut altered = execute;
        altered["command"]["foreground"] = json!(true);
        assert!(!locator_write_permits("s", true, "execute", &altered));
        assert!(!locator_write_permits("s", true, "capture", &begin));
        for (path, value) in [
            ("/kind", json!("drag")),
            ("/parameters/count", json!(2)),
            ("/parameters/button", json!("right")),
            ("/parameters/windowPoint/target/capture", Value::Null),
            ("/parameters/windowPoint/target/node", json!("node")),
            ("/parameters/windowPoint/point/y", json!(-1)),
        ] {
            let mut invalid = intent.clone();
            *invalid.pointer_mut(path).unwrap() = value;
            assert!(!single_left(&invalid, "s"));
        }
    }

    #[test]
    fn only_restricted_locator_sessions_allow_a_pinned_foreground_click() {
        let mut hello = json!({"platform":"windows","globalInputAllowed":true,"capabilities":[
            "cancel","requestDedup","nativeOperations","nativeDirectory","nativeWindowTitleSelection",
            "nativeWindowCatalogue","nativeCapture","nativeCaptureKinds","nativeGlobalWindowClickV1",
            "nativeGlobalInputIntentsV1","nativeGlobalInput:click"]});
        assert!(!Access::ForegroundRead.accepts(&hello));
        assert!(!Access::Foreground.accepts(&hello));
        for access in [Access::LocatorClick, Access::Watch] {
            assert!(access.accepts(&hello));
            assert!(access.pinned_foreground() && access.locator() && !access.window_only());
        }
        assert!(hello["capabilities"].as_array_mut().unwrap().pop().is_some());
        assert!(!Access::Watch.accepts(&hello));
        assert!(!Access::LocatorClick.accepts(&hello));
    }

    #[test]
    fn foreground_read_requires_native_capabilities_and_disallows_global_input() {
        let hello = json!({"platform":"windows","globalInputAllowed":false,"capabilities":[
            "cancel","requestDedup","nativeOperations","nativeDirectory","nativeWindowTitleSelection",
            "nativeWindowCatalogue","nativeCapture","nativeCaptureKinds"]});
        let access = Access::ForegroundRead;
        assert!(access.accepts(&hello));
        assert!(!access.window_only());
        for i in 0..hello["capabilities"].as_array().unwrap().len() {
            let mut partial = hello.clone();
            partial["capabilities"].as_array_mut().unwrap().remove(i);
            assert!(!access.accepts(&partial));
        }
        for bad in [json!(true), json!(null), json!(0)] {
            let mut other = hello.clone();
            other["globalInputAllowed"] = bad;
            assert!(!access.accepts(&other));
        }
        assert!(foreground_read_permits(
            "",
            None,
            "hello",
            &json!({"globalInputAllowed":false})
        ));
        assert!(foreground_read_permits(
            "",
            None,
            "hello",
            &greeting(false, Door::Closed)
        ));
        assert!(!foreground_read_permits(
            "",
            None,
            "hello",
            &greeting(true, Door::Closed)
        ));
        assert!(!foreground_read_permits(
            "",
            None,
            "hello",
            &json!({"globalInputAllowed":true})
        ));
    }

    #[test]
    fn foreground_read_pins_title_and_process_and_never_accepts_an_input_packet() {
        let pin = Some(("editor", "Note 📖"));
        let allow = |method, value: &Value| foreground_read_permits("s", pin, method, value);
        let root = json!({"session":"s","instance":null,"rootWindow":null,"surface":null,"node":null,"capture":null});
        let query = |kind| json!({"operation":"r","target":root,"query":kind});
        let lookup = query(json!({"kind":"applications","windowTitle":"Note 📖"}));
        assert!(allow("inspect", &lookup));
        assert!(!foreground_read_permits("s", None, "inspect", &lookup));
        assert!(!foreground_read_permits("other", pin, "inspect", &lookup));
        assert!(allow(
            "inspect",
            &query(json!({"kind":"windowCatalogue","appName":"editor"}))
        ));
        for other in [
            json!({"kind":"applications","windowTitle":"Other"}),
            json!({"kind":"windowCatalogue","appName":"Editor"}),
            json!({"kind":"applications"}),
            json!({"kind":"inputContext"}),
            json!({"kind":"tree"}),
        ] {
            assert!(!allow("inspect", &query(other)));
        }
        let begin = json!({"target":root,"mode":"read","intent":{"kind":"read","parameters":{}}});
        assert!(allow("begin", &begin));
        let mut write = begin;
        write["mode"] = json!("write");
        assert!(!allow("begin", &write));
        write["mode"] = json!("read");
        write["intent"]["kind"] = json!("click");
        assert!(!allow("begin", &write));
        assert!(!allow(
            "execute",
            &json!({"operation":"r","command":{"kind":"global_input"}})
        ));
        assert!(!allow(
            "execute",
            &json!({"operation":"r","command":{"kind":"pointer_sequence"}})
        ));
        let target = json!({"session":"s","instance":"i","rootWindow":"w","surface":"p","node":null,"capture":null});
        let capture = json!({"operation":"r","target":target,"kind":"window","maxDimension":MAX_DIMENSION});
        assert!(allow("capture", &capture));
        assert!(allow("finish", &json!({"operation":"r"})));
        for (path, value) in [
            ("/kind", json!("screen")),
            ("/target/session", json!("old")),
            ("/target/node", json!("button")),
            ("/target/rootWindow", json!(null)),
        ] {
            let mut wrong = capture.clone();
            *wrong.pointer_mut(path).unwrap() = value;
            assert!(!allow("capture", &wrong));
        }
    }

    #[test]
    fn locator_rejects_partial_and_supplemented_foreground_rows() {
        let directory = json!({"scope":"runningWindows","stopReasons":[],
            "applications":[{"windows":[{"selector":"i","window":"w"}]}]});
        let catalogue = json!({"stopReasons":[],"windows":[{"window":{"title":"Note","node":null,"parent":null}}]});
        assert!(native_foreground_rows(&directory, &catalogue, "Note"));
        assert!(!native_foreground_rows(&directory, &catalogue, "other"));
        let mut partial = directory.clone();
        partial["applications"][0]["windows"][0]["complete"] = json!(false);
        assert!(!native_foreground_rows(&partial, &catalogue, "Note"));
        for (path, value) in [
            ("/stopReasons", json!(["partial"])),
            ("/windows/0/window/node", json!("node")),
            ("/windows/0/window/parent", json!("parent")),
        ] {
            let mut wrong = catalogue.clone();
            *wrong.pointer_mut(path).unwrap() = value;
            assert!(!native_foreground_rows(&directory, &wrong, "Note"));
        }
    }

    #[test]
    fn only_a_pinned_current_window_can_use_the_exact_process_in_place_of_its_shell_label() {
        let directory = json!({"platform":"windows","session":"s","kind":"applications",
            "scope":"runningWindows","stopReasons":[],"windowTitle":{"title":"Draft","complete":true},
            "applications":[{"id":"app","displayName":"Text Editor","aliases":["editor"],"isRunning":true,
                "windows":[{"selector":"i","window":"w"}]}]});
        let catalogue = json!({"platform":"windows","session":"s","kind":"windowCatalogue",
            "appName":"editor","stopReasons":[],"windows":[{"selector":"app","appIsForeground":true,
                "window":{"kind":"window","title":"Draft","instance":"i","window":"w","surface":"p",
                    "node":null,"parent":null,"nativeWindow":true,"accessibility":false}}]});
        let pinned = ReadName::PinnedProcess;
        let display = ReadName::Display;
        assert!(pinned.accepts(&directory, Some("editor"), "editor"));
        assert!(!display.accepts(&directory, Some("editor"), "editor"));
        assert!(display.accepts(&directory, Some("Text Editor"), "editor"));
        for other in [None, Some("Editor"), Some("Text Editor"), Some("other")] {
            assert!(!pinned.accepts(&directory, other, "editor"));
        }
        assert!(!pinned.accepts(&directory, Some("editor"), "other"));
        for (key, value) in [
            ("aliases", json!(["Editor"])),
            ("aliases", json!(["editor", "second"])),
            ("aliases", json!(null)),
            ("displayName", json!("")),
            ("isRunning", json!(false)),
            ("complete", json!(false)),
            ("stopReasons", json!(["partial"])),
        ] {
            let mut bad = directory.clone();
            bad["applications"][0][key] = value;
            assert!(!pinned.accepts(&bad, Some("editor"), "editor"));
        }
        let mut plain = directory.clone();
        plain["applications"][0].as_object_mut().unwrap().remove("aliases");
        assert!(!pinned.accepts(&plain, Some("editor"), "editor"));
        plain["applications"][0]["displayName"] = json!("editor");
        assert!(pinned.accepts(&plain, Some("editor"), "editor"));
        assert!(native_foreground_rows(&directory, &catalogue, "Draft"));
        let bind = |rows: &Value| binding("s", "Draft", "editor", Some("editor"), &directory, rows);
        assert_eq!(bind(&catalogue).unwrap()["rootWindow"], "w");
        for (path, value) in [
            ("/appName", json!("Text Editor")),
            ("/windows/0/appIsForeground", json!(false)),
            ("/windows/0/selector", json!("other")),
            ("/windows/0/window/window", json!("other")),
            ("/windows/0/window/accessibility", json!(true)),
        ] {
            let mut wrong = catalogue.clone();
            *wrong.pointer_mut(path).unwrap() = value;
            assert!(bind(&wrong).is_err());
        }
    }

    #[test]
    fn the_driver_mode_is_named_and_inherits_no_secret_of_the_environment() {
        let cmd = driver_command(Path::new("driver.exe"), Path::new("."));
        let arguments: Vec<_> = cmd.get_args().collect();
        assert_eq!(arguments, ["--desktop-driver"]);
        // Names only. A failure must not print a value.
        let kept: Vec<_> = cmd.get_envs().map(|(key, _)| key.to_owned()).collect();
        assert!(kept
            .iter()
            .all(|key| !key.to_string_lossy().to_ascii_uppercase().contains("KEY")));
    }

    #[test]
    fn a_slow_begin_cannot_grant_a_capture_a_new_timeout() {
        let start = Instant::now();
        let until = start + Duration::from_secs(3);
        assert_eq!(request_budget(start, 6000, Some(until)), Ok((3000, until)));
        assert_eq!(
            request_budget(until - Duration::from_millis(9), 6000, Some(until)),
            Ok((9, until))
        );
        assert!(request_budget(until, 6000, Some(until)).is_err());
        assert!(request_budget(until + Duration::from_secs(1), 6000, Some(until)).is_err());
        assert_eq!(request_budget(start, 6000, None).unwrap().0, 6000);
    }

    #[test]
    fn a_background_packet_expires_if_the_user_moves_before_the_pipe_write() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (failures, result) = mpsc::sync_channel(1);
        let stale = (0..=1)
            .find(|tick| !super::super::super::input_monitor::unchanged(*tick))
            .unwrap();
        assert!(tx
            .try_send(Packet {
                background_tick: Some(stale),
                capture: None,
                line: b"capture\n".to_vec(),
                guard: None,
                cancel: Some(Arc::new(AtomicBool::new(false))),
                deadline: Instant::now() + Duration::from_secs(2),
            })
            .is_ok());
        drop(tx);
        let mut output = Vec::new();
        write_loop(&mut output, rx, failures, &AtomicBool::new(false));
        assert!(matches!(result.try_recv(), Ok(Err(BLOCKED))));
        assert!(output.is_empty());
    }

    #[test]
    fn cancellation_after_queueing_prevents_a_pipe_write() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (failures, result) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let packet = Packet {
            background_tick: None,
            capture: None,
            line: b"unused\n".to_vec(),
            guard: None,
            cancel: Some(cancelled.clone()),
            deadline: Instant::now() + Duration::from_secs(2),
        };
        assert!(tx.try_send(packet).is_ok());
        drop(tx);
        cancelled.store(true, Ordering::Release);
        let mut output = Vec::new();
        write_loop(&mut output, rx, failures, &AtomicBool::new(false));
        assert!(result.try_recv().unwrap().is_err());
        assert!(output.is_empty());
    }

    #[test]
    fn a_manual_interruption_blocks_queued_input_but_not_cancellation() {
        for stop in [false, true] {
            let (tx, rx) = mpsc::sync_channel(1);
            let (failures, result) = mpsc::sync_channel(1);
            let packet = Packet {
                background_tick: None,
                capture: None,
                line: b"request\n".to_vec(),
                guard: None,
                cancel: (!stop).then(|| Arc::new(AtomicBool::new(false))),
                deadline: Instant::now() + Duration::from_secs(2),
            };
            assert!(tx.try_send(packet).is_ok());
            drop(tx);
            let mut output = Vec::new();
            write_loop(&mut output, rx, failures, &AtomicBool::new(true));
            if stop {
                assert_eq!(output, b"request\n");
            } else {
                assert!(output.is_empty());
                assert!(result.try_recv().unwrap().is_err());
            }
        }
    }

    #[test]
    fn the_picker_only_transfers_complete_lines_to_its_typed_parser() {
        let (tx, rx) = mpsc::sync_channel(3);
        let notice = "{\"visualPointer\":{}}\r\n";
        let data = "{\"version\":6,\"id\":2,\"session\":\"s\",\"result\":{\"session\":\"s\",\
                    \"kind\":\"applications\",\"platform\":\"windows\",\"applications\":[],\"stopReasons\":[]}}\n";
        let input = format!("{notice}{data}{{");
        read_loop(input.as_bytes(), tx, &AtomicBool::new(true));
        for expected in [None, Some(Vec::new())] {
            let Incoming::Picker(bytes) = rx.try_recv().unwrap().unwrap() else {
                panic!("picker lines must reach the typed validator");
            };
            assert_eq!(crate::running_apps::picker::decode(&bytes, 2, "s").unwrap(), expected);
        }
        assert!(rx.try_recv().unwrap().is_err());
    }

    #[test]
    fn a_pointer_notice_is_not_a_reply_and_a_truncated_line_is_invalid() {
        let (tx, rx) = mpsc::sync_channel(2);
        let input = b"{\"visualPointer\":{}}\n{\"id\":8}\r\n{\"id\":9}";
        read_loop(input.as_slice(), tx, &AtomicBool::new(false));
        let Incoming::Frame(frame) = rx.try_recv().unwrap().unwrap() else {
            panic!("a normal driver returned an unparsed line");
        };
        assert_eq!(frame, json!({"id":8}));
        assert!(rx.try_recv().unwrap().is_err());
    }

    /// The pipe never gives more than its own buffer holds.
    struct Pipe<'a>(&'a [u8], &'a std::cell::Cell<usize>);

    impl Read for Pipe<'_> {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            self.1.set(self.1.get() + 1);
            let size = into.len().min(64 * 1024);
            self.0.read(&mut into[..size])
        }
    }

    #[test]
    fn a_picture_takes_few_looks_at_the_pipe() {
        let png = "x".repeat(1_300_000);
        let line = format!("{}\n", json!({"id":8, "png":png}));
        let (reads, (tx, rx)) = (std::cell::Cell::new(0), mpsc::sync_channel(2));
        read_loop(Pipe(line.as_bytes(), &reads), tx, &AtomicBool::new(false));
        let Incoming::Frame(frame) = rx.try_recv().unwrap().unwrap() else {
            panic!("a normal driver returned an unparsed line");
        };
        assert_eq!(frame["png"], png);
        // The last one finds the end. With a small buffer there were 160.
        assert_eq!(reads.get(), 21);
    }

    /// A child that waits for its input, in the job of a driver.
    fn scripted(access: Access) -> (Driver, Receiver<Packet>, SyncSender<Result<Incoming>>, impl Sized) {
        let mut process = Command::new(std::env::var_os("COMSPEC").unwrap())
            .args(["/d", "/q", "/c", "set /p line="])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let input = process.stdin.take();
        let (requests, queue) = mpsc::sync_channel(1);
        let (sender, replies) = mpsc::sync_channel(1);
        let driver = Driver {
            access,
            click_contract: None,
            elements: true,
            digests: false,
            declined: None,
            until: None,
            scope: None,
            job: Some(crate::child_job::attach_or_stop(&mut process).unwrap()),
            process,
            unanswered: false,
            naming: Arc::default(),
            requests,
            replies,
            aborted: Arc::default(),
            session: "s".into(),
            id: 0,
            retired: false,
            looked: false,
            known: Vec::new(),
        };
        (driver, queue, sender, input)
    }

    #[test]
    fn a_press_in_a_window_is_dropped_once_and_only_after_the_driver_ended() {
        use crate::native_agent::desktop::win32::press_for_test::fake;
        // What had the mouse before and after the driver was ended. A press
        // that nothing held when it failed is not ours later.
        for (first, second, dropped) in [(2, 2, vec![2]), (2, 0, vec![]), (2, 1, vec![]), (0, 2, vec![])] {
            let (mut driver, _queue, _sender, _input) = scripted(Access::Directed);
            let (windows, press) = fake();
            windows.capture.set(Some(first));
            windows.later.set(Some(second));
            driver.let_go(&press, &windows);
            assert!(driver.process.try_wait().unwrap().is_some() && driver.job.is_none());
            assert_eq!(*windows.cancelled.borrow(), dropped);
        }
    }

    #[test]
    fn only_a_missing_answer_counts_as_unanswered() {
        let finish = |driver: &mut Driver| driver.finish("operation:1", &Arc::default());
        let answer = json!({"version":6, "id":1, "session":"s", "result":{"cleanup":"complete"}});
        let (mut driver, queue, sender, _input) = scripted(Access::Metadata);
        sender.send(Ok(Incoming::Frame(answer))).unwrap();
        assert!(finish(&mut driver).is_ok() && !driver.unanswered);
        // A refusal is an answer too.
        let refusal = json!({"version":6, "id":2, "error":{}});
        sender.send(Ok(Incoming::Frame(refusal))).unwrap();
        let _ = queue.try_recv();
        assert!(finish(&mut driver).is_err() && !driver.unanswered);
        // The pipe ended.
        let (mut driver, _queue, sender, _input) = scripted(Access::Metadata);
        sender.send(Err(INVALID)).unwrap();
        assert!(finish(&mut driver).is_err() && driver.unanswered);
        let (mut driver, _queue, sender, _input) = scripted(Access::Metadata);
        drop(sender);
        assert!(finish(&mut driver).is_err() && driver.unanswered);
        // No answer, not even to the cancellation.
        let (mut driver, _queue, _sender, _input) = scripted(Access::Metadata);
        assert!(finish(&mut driver).is_err() && driver.unanswered);
    }

    const TARGET: &str = r#"{"session":"s","instance":"i","rootWindow":"w","surface":"p","node":null,"capture":null}"#;

    /// Takes a picture of a window, or compares it with one. `reply` is what the driver answers to the capture. Gives
    /// what it was asked for, and the picture.
    fn answered(driver: Access, digests: bool, seen: Option<&Image>, reply: Value) -> (Value, Result<Image>) {
        let (mut driver, queue, sender, _input) = scripted(driver);
        driver.digests = digests;
        crate::native_agent::input_monitor::arm_for_test();
        let target: Value = serde_json::from_str(TARGET).unwrap();
        let answers = [
            json!({"operation":"op","target":target}),
            reply,
            json!({"cleanup":"complete"}),
        ];
        thread::scope(|threads| {
            let asked = threads.spawn(move || {
                let mut asked = Value::Null;
                for (at, result) in answers.into_iter().enumerate() {
                    // A refused reply can end it early.
                    let Ok(packet) = queue.recv() else { break };
                    let line: Value = serde_json::from_slice(&packet.line).unwrap();
                    if line["method"] == "capture" {
                        asked = line["params"].clone();
                    }
                    let reply = json!({"version":6,"id":at + 1,"session":"s","result":result});
                    sender.send(Ok(Incoming::Frame(reply))).unwrap();
                }
                asked
            });
            let cancel = Arc::default();
            let image = match seen {
                None => driver.capture_bound(&target, &cancel).map(|frame| frame.image),
                Some(seen) => driver.compare_bound(&target, seen, &cancel),
            };
            drop(driver);
            (asked.join().unwrap(), image)
        })
    }

    const SHOWN: [char; 2] = ['a', 'b'];

    /// A reply with a picture whose digest says one of `SHOWN`, or that has only one of the two.
    fn shows(id: &str, digest: Option<char>, png: bool) -> Value {
        // Same 4x3 PNG as protocol/fixtures.jsonl.
        const PNG: &str =
            "iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAE0lEQVR4nGPUz/7PAANMcBY6BwA66QGfSfzMgAAAAABJRU5ErkJggg==";
        let mut reply = json!({"kind":"capture","binding":serde_json::from_str::<Value>(TARGET).unwrap(),
            "image":{"id":id,"kind":"window","scope":"p","width":4,"height":3},
            "coordinates":{"space":"window-pixels","nativeSpace":"screen-pixels","origin":"top-left",
                "toNative":[1,0,0,1,0,0]}});
        if let Some(digest) = digest {
            reply["image"]["digest"] = format!("vayun-pixels-1:{}", String::from(digest).repeat(64)).into();
        }
        if png {
            reply["image"]["png"] = PNG.into();
        }
        reply
    }

    const ACTING: [Access; 4] = [
        Access::Foreground,
        Access::Directed,
        Access::LocatorClick,
        Access::Watch,
    ];

    #[test]
    fn a_comparison_asks_only_for_the_digest_and_counts_only_the_same_one() {
        let [a, b] = SHOWN;
        let (asked, seen) = answered(Access::Foreground, true, None, shows("one", Some(a), true));
        assert_eq!(asked["digest"], "beside");
        let seen = seen.unwrap();
        for (now, same) in [(a, true), (b, false)] {
            let (asked, image) = answered(Access::Foreground, true, Some(&seen), shows("two", Some(now), false));
            assert_eq!(asked["digest"], "only");
            let image = image.unwrap();
            assert!(image.successor_of(&seen));
            assert_eq!(image.matches(&seen), same);
            // It never had the file, so it has no hash of it to show.
            assert!(image.fingerprint().is_err());
        }
        // An old answer again is no new look.
        let (_, image) = answered(Access::Foreground, true, Some(&seen), shows("one", Some(a), false));
        assert!(!image.unwrap().successor_of(&seen));
    }

    #[test]
    fn an_unclear_digest_is_refused_and_never_a_match() {
        const REFUSED: &str = "The driver could not compare the window with the approved picture. Read it again.";
        const PLACE: &str = "The window image has an invalid physical coordinate mapping.";
        let [a, _] = SHOWN;
        let seen = answered(Access::Foreground, true, None, shows("one", Some(a), true))
            .1
            .unwrap();
        let good = shows("two", Some(a), false);
        let text = good["image"]["digest"].as_str().unwrap();
        for (path, value, reason) in [
            ("/image/digest", Value::Null, REFUSED),
            ("/image/digest", json!(""), REFUSED),
            ("/image/digest", json!(text.to_uppercase()), REFUSED),
            ("/image/digest", json!(text[..text.len() - 1]), REFUSED),
            ("/image/digest", json!(text.replace("pixels-1", "pixels-2")), REFUSED),
            ("/image/digest", json!([text]), REFUSED),
            ("/image", shows("two", None, false)["image"].clone(), REFUSED),
            // Not what it was asked for.
            ("/image", shows("two", Some(a), true)["image"].clone(), REFUSED),
            ("/image", shows("two", None, true)["image"].clone(), REFUSED),
            ("/coordinates/toNative", json!([0, 0, 0, 1, 0, 0]), PLACE),
            ("/coordinates", Value::Null, PLACE),
            (
                "/binding/surface",
                json!("other"),
                "Window capture returned a different binding or surface.",
            ),
        ] {
            let mut reply = good.clone();
            *reply.pointer_mut(path).unwrap() = value;
            let (_, image) = answered(Access::Foreground, true, Some(&seen), reply);
            assert_eq!(image.err(), Some(reason), "{path}");
        }
        let mut stopped = good.clone();
        stopped["image"]["stopReasons"] = json!([]);
        assert!(answered(Access::Foreground, true, Some(&seen), stopped).1.is_err());
        for (path, value) in [("/image/width", json!(5)), ("/coordinates/toNative/4", json!(1))] {
            let mut moved = good.clone();
            *moved.pointer_mut(path).unwrap() = value;
            let image = answered(Access::Foreground, true, Some(&seen), moved).1.unwrap();
            assert!(!image.matches(&seen) && !image.successor_of(&seen), "{path}");
        }
        // Without a size it is no picture at all.
        let mut flat = good;
        flat["image"]["width"] = json!(0);
        assert!(answered(Access::Foreground, true, Some(&seen), flat).1.is_err());
    }

    #[test]
    fn without_a_good_digest_the_pictures_are_compared() {
        let [a, b] = SHOWN;
        // A driver that does not offer it is not asked for one, and what it says about one does not count.
        let (asked, seen) = answered(Access::Foreground, false, None, shows("one", None, true));
        assert!(asked.get("digest").is_none() && asked.as_object().unwrap().len() == 4);
        let (asked, image) = answered(
            Access::Foreground,
            false,
            Some(&seen.unwrap()),
            shows("two", None, true),
        );
        assert!(asked.get("digest").is_none() && image.is_ok());
        // The approved picture came with none, or with one that is no digest.
        let mut broken = shows("one", Some(a), true);
        broken["image"]["digest"] = json!("vayun-pixels-1:");
        for first in [shows("one", None, true), broken] {
            let seen = answered(Access::Foreground, true, None, first).1.unwrap();
            assert!(!seen.has_digest());
            let (asked, image) = answered(Access::Foreground, true, Some(&seen), shows("two", Some(b), true));
            assert_eq!(asked["digest"], "beside", "the PNG comes again");
            assert!(image.unwrap().matches(&seen));
            // A digest alone says nothing about a picture without one.
            let alone = Image::compared(&shows("two", Some(a), false), &serde_json::from_str(TARGET).unwrap());
            assert!(!alone.unwrap().matches(&seen));
        }
        // The same file with two digests, or two files with the same digest: one of them is wrong.
        let seen = answered(Access::Foreground, true, None, shows("one", Some(a), true))
            .1
            .unwrap();
        let image = answered(Access::Foreground, true, None, shows("two", Some(b), true))
            .1
            .unwrap();
        assert!(!image.matches(&seen));
    }

    #[test]
    fn only_a_connection_that_acts_asks_for_digests() {
        let hello = json!({"capabilities":["nativeCapture","nativeCaptureDigestV1"]});
        assert!(digest_offered(&hello));
        for other in [
            json!({"capabilities":["nativeCapture"]}),
            json!({"capabilities":["nativeCaptureDigestV2"]}),
            json!({"capabilities":"nativeCaptureDigestV1"}),
            json!({}),
        ] {
            assert!(!digest_offered(&other));
        }
        for access in [Access::Metadata, Access::Background, Access::ForegroundRead] {
            assert!(!access.compares());
        }
        assert!(ACTING.iter().all(|access| access.compares()));
        // Nothing goes to a driver that did not offer it.
        let (mut driver, queue, _sender, _input) = scripted(Access::Foreground);
        let asked = json!({"operation":"op","target":{"session":"s"},"kind":"window","digest":"only"});
        assert!(driver.call("capture", asked, None, &Arc::default()).is_err());
        assert!(queue.try_recv().is_err());
    }
}
