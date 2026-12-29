//! Lets other agents (through the MCP server) start and watch tasks in the running app.
//! Listens on 127.0.0.1 only, and only clients that know the token written to a private file may talk.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

mod capture;
mod forms;
pub(crate) use forms::Form;
mod status;
pub(crate) mod vision;
pub use vision::{VisionCheck, VisionOption};
pub(crate) use vision::VisualRequest;
pub use status::DecisionCheck;
use status::StatusChecks;
pub(crate) use status::enabled as decision_enabled;

/// What a client asked for, after checking it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteAction {
    RunTask {
        text: String,
        mode: String,
    },
    /// The calling agent will drive the task itself, one step at a time.
    Begin {
        text: String,
        mode: String,
    },
    Step {
        task: String,
        id: String,
        title: String,
        code: String,
        /// Present only for a plan substep. A true mark adds to the bridge's own risk checks.
        risky: Option<bool>,
    },
    Finish {
        task: String,
        summary: String,
    },
    /// An advisory classification of a just-returned plan observation, on its own socket only.
    Decision(DecisionCheck),
    /// Only returns a number in a caller-authored set. The model cannot send a driver command.
    Vision(VisionCheck),
    Stop,
    SetMode(String),
}

impl RemoteAction {
    /// Whether this asks the overlay to start a task; its sender waits to hear the task's id.
    pub fn starts_task(&self) -> bool {
        matches!(self, RemoteAction::RunTask { .. } | RemoteAction::Begin { .. })
    }

    /// The request for the overlay, for the actions that go through it.
    pub fn overlay_request(&self) -> Option<Value> {
        let request = match self {
            RemoteAction::RunTask { text, mode } => {
                serde_json::json!({ "type": "run_task", "text": text, "mode": mode })
            }
            RemoteAction::Begin { text, mode } => serde_json::json!({ "type": "drive", "text": text, "mode": mode }),
            RemoteAction::Stop => serde_json::json!({ "type": "stop" }),
            RemoteAction::SetMode(mode) => serde_json::json!({ "type": "set_mode", "mode": mode }),
            RemoteAction::Step { .. } | RemoteAction::Finish { .. } | RemoteAction::Decision(_)
            | RemoteAction::Vision(_) => return None,
        };
        Some(request)
    }

    /// The command line for the bridge, for the actions that go to it without the overlay.
    pub fn bridge_line(&self) -> Option<String> {
        let command = match self {
            RemoteAction::Step { task, id, title, code, risky } => {
                let mut command = serde_json::json!({
                    "dir": "command", "type": "step", "task": task, "id": id, "title": title, "code": code,
                });
                if let Some(mark) = risky {
                    command["risky"] = Value::Bool(*mark);
                }
                command
            }
            RemoteAction::Finish { task, summary } => serde_json::json!({
                "dir": "command", "type": "finish", "task": task, "summary": summary,
            }),
            _ => return None,
        };
        Some(command.to_string())
    }
}

/// Requests for the bar's page, held until the page says it listens for them. The page of a bar that has never been
/// shown may not have run yet (on Linux, WebKitGTK runs it only once the window is first shown): an event sent then
/// is lost, and the client that began a task would wait for an answer that never comes.
///
/// A request is held for `ACCEPT_WITHIN` at most, as long as its client waits: an older one is dropped, never sent,
/// so a task nobody waits for any more does not start when the page comes up later. A start keeps the id its reply
/// waits under (`Waiting`), so the core can turn it down when it is dropped, or when the app became busy meanwhile.
#[derive(Debug, Default)]
pub struct BarInbox {
    listening: bool,
    held: VecDeque<Held>,
    generation: u64,
}

/// A request held for the bar's page: when it came, and for a start the id its reply waits under.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    pub request: Value,
    pub start: Option<String>,
    since: Instant,
}

/// At most this many requests wait for the page; an older one goes first.
pub const HELD_MAX: usize = 16;

impl BarInbox {
    /// A new page must install its own listener. Keep any requests already waiting for it.
    pub fn page_loading(&mut self) {
        self.listening = false;
    }

    /// The request to send the page now, or none while it is held for the page; and the ids of starts dropped to
    /// make room, to be turned down.
    pub fn take(&mut self, request: Value, start: Option<String>, now: Instant) -> (Option<Value>, Vec<String>) {
        if self.listening {
            return (Some(request), Vec::new());
        }
        let mut dropped = Vec::new();
        while self.held.len() >= HELD_MAX {
            dropped.extend(self.held.pop_front().and_then(|held| held.start));
        }
        self.held.push_back(Held { request, start, since: now });
        (None, dropped)
    }

    /// The page listens from now on: the requests held for it that are still waited for, in the order they came,
    /// and the ids of the starts dropped for their age, to be turned down.
    pub fn listening(&mut self, now: Instant) -> (Vec<Held>, Vec<String>) {
        self.listening = true;
        let (fresh, old): (Vec<Held>, Vec<Held>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|held| now.saturating_duration_since(held.since) < ACCEPT_WITHIN);
        (fresh, old.into_iter().filter_map(|held| held.start).collect())
    }

    /// Identifies the current MCP connection settings, including for work queued on the UI thread.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Forgets what is held, as when the door for other agents closes: nothing from before is sent later.
    pub fn clear(&mut self) {
        self.held.clear();
        self.generation = self.generation.wrapping_add(1);
    }
}

/// Decode routing fields once and skip screenshot data. Only the core may produce a client decision.
#[derive(serde::Deserialize)]
pub(crate) struct BridgeFrame {
    dir: String,
    #[serde(rename = "type")]
    pub kind: String,
    id: Option<String>,
}

impl BridgeFrame {
    pub fn parse(line: &str) -> Option<Self> {
        let frame: Self = serde_json::from_str(line).ok()?;
        (frame.kind != "client_answer").then_some(frame)
    }

    pub fn reply_id(&self) -> Option<&str> {
        self.id.as_deref().filter(|_| self.dir == "reply")
    }

    pub fn ends_question(&self) -> bool {
        matches!(self.kind.as_str(), "paused" | "done" | "failed" | "stopped" | "thinking" | "step" | "guide" | "undone")
    }
}

/// The id of a step's answer from the bridge, which goes to the one client that sent the step.
pub fn reply_id(line: &str) -> Option<String> {
    BridgeFrame::parse(line)?.reply_id().map(str::to_string)
}

/// Every task event carries these.
const LIFECYCLE: &[&str] = &["dir", "type", "task"];

/// What a remote client may learn of an event, by its type and whether a remote client started the task. For
/// its own task it gets what it needs to follow that task: step titles, the question it waits on, the result.
/// For a task the person started themselves it gets only where that task stands, so `task_status` and `stop`
/// still work. Coordinates on the screen, the picture and text of the person's window, what was heard, keys and
/// area agreements reach no remote client. `None`: the event is not sent at all.
fn remote_fields(kind: &str, own: bool) -> Option<&'static [&'static str]> {
    Some(match (kind, own) {
        ("thinking" | "resumed" | "stopped", _) | ("confirm" | "done" | "failed", false) => LIFECYCLE,
        ("step", true) => &["dir", "type", "task", "n", "title", "dry"],
        ("guide", true) => &["dir", "type", "task", "n", "total", "title"],
        ("confirm", true) => &["dir", "type", "task", "id", "question"],
        ("paused", true) => &["dir", "type", "task", "reason", "resumable"],
        ("paused", false) => &["dir", "type", "task", "resumable"],
        ("done", true) => &["dir", "type", "task", "summary", "steps"],
        ("failed", true) => &["dir", "type", "task", "reason", "detail"],
        _ => return None,
    })
}

/// A bridge line as remote clients get it: a task event cut down to `remote_fields`, where `own` says whether a
/// remote client started that task. Anything else (a line that is not a task event, or an event no remote
/// client needs) is not sent (`None`).
fn remote_event(line: &str, own: impl Fn(&str) -> bool) -> Option<Value> {
    let Ok(Value::Object(event)) = serde_json::from_str::<Value>(line) else {
        return None;
    };
    if event.get("dir").and_then(Value::as_str) != Some("event") {
        return None;
    }
    let kind = event.get("type").and_then(Value::as_str)?;
    let task = event.get("task").and_then(Value::as_str)?;
    // The step was sent before. This is its place on the screen, or that the person did it.
    if kind == "guide" && event.contains_key("next") {
        return None;
    }
    // Native approval text describes the exact proposed input. Only the local
    // UI and the originating socket's private form may receive it.
    let sensitive = kind == "confirm"
        && event.get("id").and_then(Value::as_str).is_some_and(|id| id.starts_with("native-"));
    let kept = remote_fields(kind, !sensitive && own(task))?;
    let sent: serde_json::Map<String, Value> =
        event.into_iter().filter(|(name, _)| kept.contains(&name.as_str())).collect();
    Some(Value::Object(sent))
}

pub fn for_remote(line: &str, own: impl Fn(&str) -> bool) -> Option<String> {
    remote_event(line, own).map(|event| event.to_string())
}

/// The task a command line from the overlay starts or continues (`start`, `drive` or `follow_up`), if any. Words
/// typed while the task runs (a `follow_up` with `"steer": true`) take it up only once the agent took them: the
/// bridge's `steer` event, `taken` (`RemoteHub::relay`).
pub fn task_taken_up(line: &str) -> Option<String> {
    task_admission(line).map(|(id, _)| id)
}

pub(crate) fn task_admission(line: &str) -> Option<(String, bool)> {
    let value: Value = serde_json::from_str(line).ok()?;
    let kind = value.get("type")?.as_str()?;
    if !["start", "drive", "follow_up"].contains(&kind) {
        return None;
    }
    if value.get("steer").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    Some((value.get("task")?.as_str()?.to_owned(), kind == "follow_up"))
}

/// The task of a bridge line saying the agent took the person's new words for it (`steer`, `taken`).
fn steered(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    if value.get("dir").and_then(Value::as_str) != Some("event") {
        return None;
    }
    let taken = value.get("type")?.as_str()? == "steer" && value.get("state")?.as_str()? == "taken";
    taken.then(|| value.get("task")?.as_str().map(str::to_string)).flatten()
}

const MODES: [&str; 3] = ["act", "dry", "guide"];

pub fn parse_action(line: &str) -> Option<RemoteAction> {
    let value: Value = serde_json::from_str(line).ok()?;
    action_from(value)
}

fn action_from(value: Value) -> Option<RemoteAction> {
    match value.get("type")?.as_str()? {
        "run_task" => task_request(&value).map(|(text, mode)| RemoteAction::RunTask { text, mode }),
        "begin" => task_request(&value).map(|(text, mode)| RemoteAction::Begin { text, mode }),
        "step" => step(&value, None),
        // A distinct request type keeps older apps from running a plan without its risk marks.
        "plan_step" => step(&value, Some(value.get("risky")?.as_bool()?)),
        "decision_check" => DecisionCheck::parse(value).map(RemoteAction::Decision),
        "vision_check" => VisionCheck::parse(value).map(RemoteAction::Vision),
        "finish" => finish(&value),
        "stop" => Some(RemoteAction::Stop),
        "set_mode" => Some(RemoteAction::SetMode(mode_of(&value, None)?)),
        _ => None,
    }
}

/// A known mode under "mode", or the default when there is none.
fn mode_of(value: &Value, default: Option<&str>) -> Option<String> {
    let mode = value.get("mode").and_then(Value::as_str).or(default)?;
    MODES.contains(&mode).then(|| mode.to_string())
}

/// A string under this key with something in it besides spaces.
fn filled(value: &Value, key: &str) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// The text and mode of a task to start; the mode is act unless named.
fn task_request(value: &Value) -> Option<(String, String)> {
    let text = filled(value, "text")?;
    // Reject local-only searches before a remote task can reach the bar,
    // appear in the retry UI or be retained in a task history.
    #[cfg(all(windows, feature = "native-runtime"))]
    if crate::native_agent::locator::reserved(&text) {
        return None;
    }
    Some((text, mode_of(value, Some("act"))?))
}

fn step(value: &Value, risky: Option<bool>) -> Option<RemoteAction> {
    Some(RemoteAction::Step {
        task: filled(value, "task")?,
        id: filled(value, "id")?,
        // The title may be blank: the overlay shows a plain word for it.
        title: value.get("title")?.as_str()?.to_string(),
        code: filled(value, "code")?,
        risky,
    })
}

fn finish(value: &Value) -> Option<RemoteAction> {
    Some(RemoteAction::Finish {
        task: filled(value, "task")?,
        summary: value.get("summary")?.as_str()?.trim().to_string(),
    })
}

const NO_SHARED_APP: &str = "Private mode is on and no app is picked. Pick one in Settings → Privacy and safety.";

/// What a remote client hears when the overlay did not take its task up (it was still showing another one).
pub const NOT_TAKEN: &str = "The overlay could not start it now. Check the app, then try again.";


/// A reply that turns a task from another agent down for this reason.
pub fn rejected(reason: &str) -> String {
    serde_json::json!({ "type": "rejected", "reason": reason }).to_string()
}

/// How long the overlay has to take up another agent's task; the MCP server waits as long for the answer.
pub const ACCEPT_WITHIN: Duration = Duration::from_secs(5);

/// The one request of another agent to start a task, while it waits for the overlay to take it up. It is held
/// under a new one-time id that goes to the overlay with the request; only a `start` or `drive` that brings the
/// same id back, in time, is that agent's task. Any other start is the person's, whatever is waiting.
pub struct Waiting<R> {
    held: Mutex<Option<(String, R, Instant)>>,
}

impl<R> Default for Waiting<R> {
    fn default() -> Self {
        Self { held: Mutex::new(None) }
    }
}

impl<R> Waiting<R> {
    pub fn current(&self, id: &str, now: Instant) -> bool {
        self.held.lock().unwrap().as_ref().is_some_and(|(held_id, _, since)| {
            held_id == id && now.saturating_duration_since(*since) < ACCEPT_WITHIN
        })
    }

    /// The UI thread may have been busy since the socket accepted a start. Do not show a stale
    /// request, and return the reply for immediate rejection if the page could not be reached.
    pub fn deliver(&self, id: &str, now: Instant, emit: impl FnOnce() -> bool) -> Option<R> {
        // Never hold the reply lock across a webview call. The final check is still in asker().
        if self.current(id, now) && !emit() {
            return self.take(id, Instant::now());
        }
        None
    }

    /// Holds a request's reply and returns its id; `Err` gives the reply back while another request still waits.
    pub fn hold(&self, reply: R, now: Instant) -> Result<String, R> {
        let mut held = self.held.lock().unwrap();
        if matches!(&*held, Some((_, _, since)) if now.saturating_duration_since(*since) < ACCEPT_WITHIN) {
            return Err(reply);
        }
        let id = new_token();
        *held = Some((id.clone(), reply, now));
        Ok(id)
    }

    /// The reply of the request this id names, if it still waits: to say the task was taken up or turned down.
    /// The id works once; a request older than `ACCEPT_WITHIN` is no longer waited for, and is dropped.
    pub fn take(&self, id: &str, now: Instant) -> Option<R> {
        let mut held = self.held.lock().unwrap();
        let (held_id, _, since) = held.as_ref()?;
        if now.saturating_duration_since(*since) >= ACCEPT_WITHIN {
            *held = None;
            return None;
        }
        if held_id != id {
            return None;
        }
        held.take().map(|(_, reply, _)| reply)
    }

    /// Forgets whatever waits, as when the door for other agents closes or opens again.
    pub fn clear(&self) {
        *self.held.lock().unwrap() = None;
    }
}

/// Whose start a command line from the overlay is, by the request id it names.
pub enum Asker<R> {
    /// It names no request: the person's.
    Person,
    /// It names the waiting request, in time: the task of the agent whose reply this is.
    Agent(R),
    /// It names a request no longer waited for (too late, a wrong id, or other agents turned off meanwhile). It is
    /// not made, neither as the agent's nor as the person's. The overlay gets this line, `stopped`, which clears the
    /// task and its text there: nothing is left to rerun or to follow up as the person's own.
    Lapsed(String),
}

/// Decides whose start `line` is (`asked` is the request id taken off it), and takes the waiting request it names.
/// Only a `start` or `drive` can answer a request; an id on any other line is ignored.
pub fn asker<R>(line: &str, asked: Option<&str>, waiting: &Waiting<R>, now: Instant) -> Asker<R> {
    let Some(id) = asked else { return Asker::Person };
    let Ok(command) = serde_json::from_str::<Value>(line) else { return Asker::Person };
    if !matches!(command.get("type").and_then(Value::as_str), Some("start" | "drive")) {
        return Asker::Person;
    }
    match waiting.take(id, now) {
        Some(reply) => Asker::Agent(reply),
        None => {
            let task = command.get("task").cloned().unwrap_or(Value::Null);
            Asker::Lapsed(serde_json::json!({ "dir": "event", "type": "stopped", "task": task }).to_string())
        }
    }
}

/// A command line from the overlay without the id of the request it answers (`remote`), and that id. The id
/// is the core's alone: it never reaches the bridge. A `remote` that is not text is an id no request has.
pub fn without_request(line: String) -> (String, Option<String>) {
    let Ok(Value::Object(mut command)) = serde_json::from_str::<Value>(&line) else {
        return (line, None);
    };
    match command.remove("remote") {
        None => (line, None),
        Some(id) => (Value::Object(command).to_string(), Some(id.as_str().unwrap_or_default().to_string())),
    }
}

/// The reply that turns a task from another agent down before the overlay sees it; none when it may start.
pub fn rejection(busy: bool, shared_app: Option<&str>) -> Option<String> {
    let reason = match (shared_app, busy) {
        (Some(""), _) => NO_SHARED_APP,
        (_, true) => "busy",
        _ => return None,
    };
    Some(rejected(reason))
}

/// 32 random bytes as hex.
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system has no source of randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn authenticates(line: &str, token: &str) -> bool {
    let given = serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|v| v.get("token").and_then(Value::as_str).map(str::to_string));
    given.is_some_and(|given| {
        given.len() == token.len() && given.bytes().zip(token.bytes()).fold(0, |acc, (a, b)| acc | (a ^ b)) == 0
    })
}

/// Writes where to connect, readable by this user only.
pub fn write_connection_file(path: &Path, port: u16, token: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(
        serde_json::json!({ "port": port, "token": token })
            .to_string()
            .as_bytes(),
    )
}

type Clients = Arc<Mutex<Vec<Arc<Client>>>>;

/// The reader and the hub share one socket. A broadcast and a step result must
/// write whole lines, even when they arrive on different threads.
struct Client {
    stream: TcpStream,
    writing: Mutex<()>,
    form: Mutex<Option<forms::Pending>>,
    captures: Option<Mutex<capture::Slot>>,
}

impl Client {
    fn revoke_captures(&self) {
        if let Some(slot) = &self.captures {
            slot.lock().unwrap().close();
        }
    }

    fn send(&self, line: &str) -> bool {
        let _writing = self.writing.lock().unwrap();
        let mut stream = &self.stream;
        if write_frame(&mut stream, line).is_err() {
            // A partial frame is unusable. Wake the reader and stop accepting requests.
            self.revoke_captures();
            let _ = stream.shutdown(Shutdown::Both);
            return false;
        }
        true
    }
}

// The receiver cannot act until the newline arrives. Send both slices in one
// operation even for large replies, without allocating a second frame.
fn write_frame(writer: &mut impl Write, line: &str) -> std::io::Result<()> {
    use std::io::{ErrorKind, IoSlice};
    let mut frame = [IoSlice::new(line.as_bytes()), IoSlice::new(b"\n")];
    let mut remaining = frame.as_mut_slice();
    while !remaining.is_empty() {
        match writer.write_vectored(remaining) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => IoSlice::advance_slices(&mut remaining, n),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    writer.flush()
}

/// An outstanding reply must not keep a disconnected client's socket alive.
#[derive(Clone)]
pub struct Reply(Weak<Client>, Option<String>, Option<Arc<capture::Lease>>);

impl Reply {
    pub fn send(&self, line: &str) {
        if let Some(client) = self.0.upgrade() {
            client.send(line);
        }
    }
}

pub const HELLO: &str = r#"{"type":"hello"}"#;

/// The longest login line read before giving up on a client.
const MAX_LOGIN: u64 = 4096;
/// How long a client may take to log in.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(3);
/// A client that cannot take an event this fast is dropped, so it never holds up the overlay.
const WRITE_TIMEOUT: Duration = Duration::from_millis(250);

/// The listening socket and the clients that passed the token check. Dropping it closes both.
pub struct RemoteHub {
    port: u16,
    clients: Clients,
    closed: Arc<AtomicBool>,
    /// The latest tasks a remote client started, which their events are followed for in full.
    own: Mutex<VecDeque<String>>,
    /// Only this socket may return a form for the current task. `own` is for status, never for consent.
    owner: Arc<Mutex<Option<(String, Reply)>>>,
    pub(crate) checks: Arc<Mutex<StatusChecks>>,
}

/// How many tasks a remote client started are remembered.
const OWN_TASKS: usize = 20;

impl RemoteHub {
    pub fn start(
        token: String,
        on_action: impl Fn(RemoteAction, Reply) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let captures = cfg!(windows) && std::env::var_os("VAYUN_LOCAL_FRAME_STREAM").is_some_and(|v| v == "1");
        Self::start_with_capture(token, captures, on_action)
    }

    fn start_with_capture(
        token: String,
        captures: bool,
        on_action: impl Fn(RemoteAction, Reply) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let clients: Clients = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (owner, checks) = (Arc::default(), Arc::default());
        let hub = Hub {
            owner: Arc::downgrade(&owner),
            checks: Arc::downgrade(&checks),
            token,
            captures,
            clients: clients.clone(),
            closed: closed.clone(),
            on_action: Arc::new(on_action),
        };
        thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                if hub.closed.load(Ordering::SeqCst) {
                    break;
                }
                let hub = hub.clone();
                thread::spawn(move || hub.serve(stream));
            }
        });
        Ok(Self { port, clients, closed, own: Mutex::default(), owner, checks })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Marks a task as started by a remote client, or, when the person started or continued it in the overlay,
    /// as theirs.
    pub fn started(&self, task: &str, by_remote: bool) {
        self.cancel_form();
        self.checks.lock().unwrap().clear();
        *self.owner.lock().unwrap() = None;
        let mut own = self.own.lock().unwrap();
        own.retain(|known| known != task);
        if by_remote {
            own.push_back(task.to_string());
            while own.len() > OWN_TASKS {
                own.pop_front();
            }
        }
    }

    /// A completion can contain the planner's reply. Only the authenticated
    /// socket that submitted this task gets its contents, even after reconnect.
    pub fn relay(&self, line: &str) {
        if let Some(task) = steered(line) {
            self.started(&task, false); // the person's words now steer it: it is theirs
        }
        let event = {
            let own = self.own.lock().unwrap();
            remote_event(line, |task| own.iter().any(|known| known == task))
        };
        if let Some(mut event) = event {
            let sent = event.to_string();
            if event.get("summary").is_none() {
                return self.broadcast(&sent);
            }
            let recipient = self.owner.lock().unwrap().as_ref()
                .filter(|(task, _)| event["task"].as_str() == Some(task.as_str()))
                .and_then(|(_, reply)| reply.0.upgrade());
            let Some(fields) = event.as_object_mut() else { return };
            fields.retain(|name, _| LIFECYCLE.contains(&name.as_str()));
            let public = event.to_string();
            self.clients.lock().unwrap().retain(|client| {
                let own = recipient.as_ref().is_some_and(|owner| Arc::ptr_eq(owner, client));
                client.send(if own { &sent } else { &public })
            });
        }
    }

    /// Sends a line to every client; clients that went away or stopped reading are forgotten.
    pub fn broadcast(&self, line: &str) {
        self.clients.lock().unwrap().retain(|client| client.send(line));
    }
}

impl Drop for RemoteHub {
    fn drop(&mut self) {
        // Closing under the clients lock means a client either registers first and is shut down here,
        // or registers after and sees the hub closed.
        let mut clients = self.clients.lock().unwrap();
        self.closed.store(true, Ordering::SeqCst);
        for client in clients.drain(..) {
            client.revoke_captures();
            let _ = client.stream.shutdown(Shutdown::Both);
        }
        drop(clients);
        // Wakes the listener so it sees it is closed and lets go of the port.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

#[derive(Clone)]
struct Hub {
    owner: Weak<Mutex<Option<(String, Reply)>>>,
    checks: Weak<Mutex<StatusChecks>>,
    token: String,
    captures: bool,
    clients: Clients,
    closed: Arc<AtomicBool>,
    on_action: Arc<dyn Fn(RemoteAction, Reply) + Send + Sync>,
}

impl Hub {
    /// Nobody else can ask about the window that this client has read, so its picture goes with it.
    fn forget_screen(&self, client: &Arc<Client>) {
        let (Some(owner), Some(checks)) = (self.owner.upgrade(), self.checks.upgrade()) else { return };
        let owned = owner.lock().unwrap().as_ref().is_some_and(|(_, reply)| reply.0.as_ptr() == Arc::as_ptr(client));
        if owned {
            checks.lock().unwrap().clear();
        }
    }

    fn serve(&self, stream: TcpStream) {
        let client = Arc::new(Client {
            stream,
            writing: Mutex::new(()),
            form: Mutex::default(),
            captures: self.captures.then(Mutex::default),
        });
        let stream = &client.stream;
        let mut reader = BufReader::new(stream);
        if !self.logs_in(stream, &mut reader) {
            let _ = stream.shutdown(Shutdown::Both);
            return;
        }
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        // A short progress event often immediately precedes the reply.
        let _ = stream.set_nodelay(true);
        {
            let mut clients = self.clients.lock().unwrap();
            let greeting = if self.captures { capture::HELLO } else { HELLO };
            if self.closed.load(Ordering::SeqCst) || !client.send(greeting) {
                return;
            }
            clients.push(client.clone());
        }
        for line in reader.lines().map_while(Result::ok) {
            if self.closed.load(Ordering::SeqCst) {
                break;
            }
            let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
            if value["type"] == "form_result" {
                client.receive_form(&value);
                continue;
            }
            if value["type"] == "cancel_capture" {
                if let Some(slot) = &client.captures {
                    slot.lock().unwrap().cancel(&value);
                }
                continue;
            }
            let cancellable = value["cancel_capture"] == true;
            let form = forms::call_of(&value);
            if let Some(action) = action_from(value) {
                let lease = match (&client.captures, &action) {
                    (Some(slot), RemoteAction::Step { task, id, .. }) => slot.lock().unwrap().step(task, id, cancellable),
                    _ => None,
                };
                (self.on_action)(action, Reply(Arc::downgrade(&client), form, lease));
            }
        }
        client.revoke_captures();
        client.form.lock().unwrap().take();
        self.forget_screen(&client);
        // Idle hubs may never broadcast again. Reclaim the exact connection at EOF.
        self.clients.lock().unwrap().retain(|other| !Arc::ptr_eq(other, &client));
    }

    /// Reads one bounded login line, within the time allowed.
    fn logs_in(&self, stream: &TcpStream, reader: &mut BufReader<&TcpStream>) -> bool {
        if self.closed.load(Ordering::SeqCst) || stream.set_read_timeout(Some(LOGIN_TIMEOUT)).is_err() {
            return false;
        }
        let mut first = String::new();
        let complete = reader.take(MAX_LOGIN).read_line(&mut first).is_ok() && first.ends_with('\n');
        complete && authenticates(&first, &self.token) && stream.set_read_timeout(None).is_ok()
    }
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    const WAIT: Duration = Duration::from_secs(5);

    fn mine(task: &str) -> bool {
        task == "t1"
    }

    fn remote_view(line: &str) -> Option<Value> {
        for_remote(line, mine).map(|sent| serde_json::from_str(&sent).unwrap())
    }

    #[test]
    fn native_confirmation_never_broadcasts_input_or_a_prompt_id() {
        let event = r#"{"dir":"event","type":"confirm","task":"t","id":"native-123","question":"type a private line"}"#;
        let sent: Value = serde_json::from_str(&for_remote(event, |_| true).unwrap()).unwrap();
        assert_eq!(sent, serde_json::json!({"dir":"event","type":"confirm","task":"t"}));
    }

    #[test]
    fn a_confirm_on_a_remote_clients_own_task_keeps_only_its_question() {
        let line = r#"{"dir":"event","type":"confirm","task":"t1","id":"c2","question":"Click inside the area?","allow":"Allow","preview":"data:image/png;base64,iVBORw0KGgo=","screen_text":["Cell 3"],"target":"the lit cell"}"#;
        assert_eq!(
            remote_view(line),
            Some(serde_json::json!({"dir":"event","type":"confirm","task":"t1","id":"c2","question":"Click inside the area?"}))
        );
        let text = for_remote(line, mine).unwrap();
        assert!(!text.contains("base64") && !text.contains("Cell 3") && !text.contains("the lit cell"));
    }

    #[test]
    fn a_guide_on_a_remote_clients_own_task_has_no_place_on_the_screen() {
        let line = r#"{"dir":"event","type":"guide","task":"t1","n":1,"total":2,"title":"Click Export, top right","shape":"circle","x":1088,"y":295,"w":116,"h":56,"label":"1 · Click here"}"#;
        assert_eq!(
            remote_view(line),
            Some(serde_json::json!({"dir":"event","type":"guide","task":"t1","n":1,"total":2,"title":"Click Export, top right"}))
        );
        // The same step again, with its circle or done, is for the bar.
        for again in [r#""next":"guide-1""#, r#""next":"guide-1","acted":true"#] {
            assert_eq!(
                remote_view(&line.replace(r#""n":1"#, &format!(r#""n":1,{again}"#))),
                None
            );
        }
    }

    #[test]
    fn a_remote_client_follows_its_own_task_with_titles_reasons_and_result() {
        for (line, expected) in [
            (
                r#"{"dir":"event","type":"step","task":"t1","n":1,"title":"Open File menu","dry":false,"preview":"x"}"#,
                serde_json::json!({"dir":"event","type":"step","task":"t1","n":1,"title":"Open File menu","dry":false}),
            ),
            (
                r#"{"dir":"event","type":"paused","task":"t1","reason":"You are using the window","resumable":true}"#,
                serde_json::json!({"dir":"event","type":"paused","task":"t1","reason":"You are using the window","resumable":true}),
            ),
            (
                r#"{"dir":"event","type":"done","task":"t1","summary":"Saved it","steps":3}"#,
                serde_json::json!({"dir":"event","type":"done","task":"t1","summary":"Saved it","steps":3}),
            ),
            (
                r#"{"dir":"event","type":"failed","task":"t1","reason":"No Export","detail":"nothing changed"}"#,
                serde_json::json!({"dir":"event","type":"failed","task":"t1","reason":"No Export","detail":"nothing changed"}),
            ),
            (r#"{"dir":"event",  "type":"thinking","task":"t1"}"#, serde_json::json!({"dir":"event","type":"thinking","task":"t1"})),
        ] {
            assert_eq!(remote_view(line), Some(expected), "{line}");
        }
    }

    #[test]
    fn of_a_task_the_person_started_a_remote_client_learns_only_where_it_stands() {
        for (line, expected) in [
            (r#"{"dir":"event","type":"thinking","task":"t9"}"#, Some(serde_json::json!({"dir":"event","type":"thinking","task":"t9"}))),
            (r#"{"dir":"event","type":"step","task":"t9","n":1,"title":"Reply to Mara","dry":false}"#, None),
            (r#"{"dir":"event","type":"guide","task":"t9","n":1,"total":2,"title":"Click Export","x":1,"y":2,"w":3,"h":4}"#, None),
            (
                r#"{"dir":"event","type":"confirm","task":"t9","id":"c1","question":"Send this reply to Mara?","allow":"Send"}"#,
                Some(serde_json::json!({"dir":"event","type":"confirm","task":"t9"})),
            ),
            (
                r#"{"dir":"event","type":"paused","task":"t9","reason":"You are using Mail","resumable":true}"#,
                Some(serde_json::json!({"dir":"event","type":"paused","task":"t9","resumable":true})),
            ),
            (r#"{"dir":"event","type":"resumed","task":"t9"}"#, Some(serde_json::json!({"dir":"event","type":"resumed","task":"t9"}))),
            (
                r#"{"dir":"event","type":"done","task":"t9","summary":"Sent the reply to Mara","steps":4}"#,
                Some(serde_json::json!({"dir":"event","type":"done","task":"t9"})),
            ),
            (
                r#"{"dir":"event","type":"failed","task":"t9","reason":"Couldn't open /Users/mara/x.pdf","detail":"d"}"#,
                Some(serde_json::json!({"dir":"event","type":"failed","task":"t9"})),
            ),
            (r#"{"dir":"event","type":"stopped","task":"t9"}"#, Some(serde_json::json!({"dir":"event","type":"stopped","task":"t9"}))),
        ] {
            assert_eq!(remote_view(line), expected, "{line}");
        }
    }

    #[test]
    fn what_was_heard_keys_area_agreements_and_anything_not_a_task_event_reach_no_remote_client() {
        for task in ["t1", "t9"] {
            for line in [
                format!(r#"{{"dir":"event","type":"heard","task":"{task}","text":"Export this report","final":true}}"#),
                format!(r#"{{"dir":"event","type":"keys","task":"{task}","active":true}}"#),
                format!(r#"{{"dir":"event","type":"hands","task":"{task}","state":"busy","agreement":"a1","until_ms":1}}"#),
                format!(r#"{{"dir":"event","type":"hands","task":"{task}","state":"free","agreement":"a1"}}"#),
                format!(r#"{{"dir":"event","type":"undone","task":"{task}","summary":"Moved 3 files back"}}"#),
                format!(r#"{{"dir":"event","type":"steer","task":"{task}","state":"taken"}}"#),
                format!(r#"{{"dir":"event","type":"steer","task":"{task}","state":"read"}}"#),
                format!(r#"{{"dir":"event","type":"steer","task":"{task}","state":"not_taken"}}"#),
                format!(r#"{{"dir":"reply","type":"step","task":"{task}","id":"s1","content":[]}}"#),
                format!(r#"{{"type":"confirm","task":"{task}","question":"Send?"}}"#),
            ] {
                assert_eq!(for_remote(&line, mine), None, "{line}");
            }
        }
        for line in [
            r#"{"dir":"event","type":"thinking"}"#,
            r#"{"dir":"event","type":"confirm","task":"t1","preview":"data:image/png;base64,iVBOR"#,
            r#"["confirm",{"preview":"x"}]"#,
            "not json",
            "",
        ] {
            assert_eq!(for_remote(line, mine), None, "{line}");
        }
    }

    #[test]
    fn cloud_voices_lines_never_reach_remote_clients() {
        for own in [true, false] {
            for line in [
                r#"{"dir":"event","type":"voice_intent","task":"t1","intent":"steer","text":"use my work email","heard":"use my work email","done":true,"note":""}"#,
                r#"{"dir":"event","type":"voice_request","text":"open the calculator","heard":"open the calculator","submit":true}"#,
                r#"{"dir":"event","type":"voice_steer","task":"t1","text":"use my work email"}"#,
                r#"{"dir":"event","type":"voice_answer","task":"t1","id":"c1","allow":true}"#,
                r#"{"dir":"event","type":"live_voice","on":true,"connected":true,"spent_usd":0.1,"reason":""}"#,
                r#"{"dir":"event","type":"voice_intent","text":"broken"#,
            ] {
                assert!(for_remote(line, |_| own).is_none(), "{line}");
            }
        }
    }

    #[test]
    fn a_remote_client_cannot_turn_cloud_voice_on() {
        // Only the overlay's switch sends set_live_voice; no remote action becomes it, in any shape.
        for line in [
            r#"{"type":"set_live_voice","on":true}"#,
            r#"{"dir":"command","type":"set_live_voice","on":true}"#,
        ] {
            assert!(parse_action(line).is_none());
        }
    }

    #[test]
    fn no_fixture_event_reaches_a_remote_client_with_a_picture_a_place_or_what_was_heard() {
        const FIXTURES: &str = include_str!("../../protocol/fixtures.jsonl");
        const NEVER: [&str; 11] =
            ["preview", "screen_text", "target", "x", "y", "w", "h", "shape", "label", "text", "agreement"];
        let mut sent = 0;
        for line in FIXTURES.lines() {
            for own in [true, false] {
                let Some(remote) = for_remote(line, |_| own) else { continue };
                sent += 1;
                let remote: Value = serde_json::from_str(&remote).unwrap();
                let kind = remote["type"].as_str().unwrap();
                let allowed = remote_fields(kind, own).unwrap();
                for name in remote.as_object().unwrap().keys() {
                    assert!(allowed.contains(&name.as_str()) && !NEVER.contains(&name.as_str()), "{name} in {line}");
                }
            }
        }
        assert!(sent > 10);
    }

    #[test]
    fn the_hub_relays_a_task_in_full_only_while_a_remote_client_owns_it() {
        let hub = RemoteHub::start("secret".into(), |_, _| {}).unwrap();
        let (_stream, mut reader) = connect(hub.port(), "secret");
        let mut hello = String::new();
        reader.read_line(&mut hello).unwrap();
        let step = |task: &str| format!(r#"{{"dir":"event","type":"step","task":"{task}","n":1,"title":"Reply to Mara","dry":false}}"#);
        let done = |task: &str| format!(r#"{{"dir":"event","type":"done","task":"{task}","summary":"Sent it"}}"#);
        hub.relay(&step("t1"));
        hub.started("t1", true);
        hub.relay(&step("t1"));
        hub.relay(r#"{"dir":"event","type":"heard","task":"t1","text":"Export","final":true}"#);
        // The person continued the task in the overlay: from then on it is theirs.
        hub.started("t1", false);
        hub.relay(&step("t1"));
        hub.relay(&done("t1"));
        let mut lines = Vec::new();
        for _ in 0..2 {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            lines.push(serde_json::from_str::<Value>(line.trim()).unwrap());
        }
        assert_eq!(
            lines,
            [
                serde_json::json!({"dir":"event","type":"step","task":"t1","n":1,"title":"Reply to Mara","dry":false}),
                serde_json::json!({"dir":"event","type":"done","task":"t1"}),
            ]
        );
    }

    #[test]
    fn words_typed_into_a_remote_task_make_it_the_persons_only_once_the_agent_took_them() {
        let hub = RemoteHub::start("secret".into(), |_, _| {}).unwrap();
        let (_stream, mut reader) = connect(hub.port(), "secret");
        let mut hello = String::new();
        reader.read_line(&mut hello).unwrap();
        let typed = r#"{"dir":"command","type":"follow_up","task":"t1","text":"Not 30","steer":true}"#;
        assert_eq!(task_taken_up(typed), None);
        let step = |n: u32| format!(r#"{{"dir":"event","type":"step","task":"t1","n":{n},"title":"Reply to Mara","dry":false}}"#);
        hub.started("t1", true);
        hub.relay(r#"{"dir":"event","type":"steer","task":"t1","state":"not_taken"}"#);
        hub.relay(&step(1));
        hub.relay(r#"{"dir":"event","type":"steer","task":"t1","state":"taken"}"#);
        hub.relay(&step(2));
        hub.relay(r#"{"dir":"event","type":"done","task":"t1","summary":"Sent it"}"#);
        let mut lines = Vec::new();
        for _ in 0..2 {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            lines.push(serde_json::from_str::<Value>(line.trim()).unwrap());
        }
        assert_eq!(
            lines,
            [
                serde_json::json!({"dir":"event","type":"step","task":"t1","n":1,"title":"Reply to Mara","dry":false}),
                serde_json::json!({"dir":"event","type":"done","task":"t1"}),
            ]
        );
    }

    #[test]
    fn only_a_steer_event_from_the_bridge_says_the_agent_took_the_words() {
        assert_eq!(steered(r#"{"dir":"event","type":"steer","task":"t1","state":"taken"}"#).as_deref(), Some("t1"));
        for line in [
            r#"{"dir":"command","type":"steer","task":"t1","state":"taken"}"#,
            r#"{"dir":"reply","type":"steer","task":"t1","state":"taken"}"#,
            r#"{"type":"steer","task":"t1","state":"taken"}"#,
            r#"{"dir":"event","type":"steer","task":"t1","state":"read"}"#,
            r#"{"dir":"event","type":"steer","task":"t1","state":"not_taken"}"#,
            "not json",
        ] {
            assert_eq!(steered(line), None, "{line}");
        }
    }

    #[test]
    fn the_hub_remembers_only_the_latest_remote_tasks() {
        let hub = RemoteHub::start("secret".into(), |_, _| {}).unwrap();
        for n in 0..=OWN_TASKS {
            hub.started(&format!("r{n}"), true);
        }
        let own = hub.own.lock().unwrap();
        assert_eq!(own.len(), OWN_TASKS);
        assert!(!own.contains(&"r0".to_string()) && own.contains(&format!("r{OWN_TASKS}")));
    }

    #[test]
    fn a_start_a_drive_or_a_follow_up_names_the_task_it_takes_up() {
        assert_eq!(task_taken_up(r#"{"dir":"command","type":"start","task":"t1","text":"x","mode":"act"}"#).as_deref(), Some("t1"));
        assert_eq!(task_taken_up(r#"{"dir":"command","type":"drive","task":"t2","text":"x","mode":"act"}"#).as_deref(), Some("t2"));
        assert_eq!(task_taken_up(r#"{"dir":"command","type":"follow_up","task":"t3","text":"x"}"#).as_deref(), Some("t3"));
        assert_eq!(task_taken_up(r#"{"dir":"command","type":"stop","task":"t1"}"#), None);
        assert_eq!(task_taken_up("not json"), None);
    }

    /// What became of a command line from the overlay that `send_command` was given.
    #[derive(Debug, PartialEq)]
    enum Sent {
        /// To the bridge, as the person's.
        Persons,
        /// To the bridge, as the task of the agent whose reply this is.
        Agents(&'static str),
        /// Not to the bridge: it named a request no longer waited for. The overlay gets this line.
        Refused(String),
    }

    /// What `send_command` does with a command line from the overlay: its start is another agent's task only when it
    /// names the waiting request. The hub then follows the task as `send_command` tells it.
    fn overlay_sends(line: &str, waiting: &Waiting<&'static str>, hub: &RemoteHub, now: Instant) -> Sent {
        let (line, asked) = without_request(line.to_string());
        let reply = match asker(&line, asked.as_deref(), waiting, now) {
            Asker::Person => None,
            Asker::Agent(reply) => Some(reply),
            Asker::Lapsed(to_overlay) => return Sent::Refused(to_overlay),
        };
        let on_main: crate::hands::OnMain = Arc::new(|_| {});
        let command = crate::hands::from_webview(line, move || reply, &on_main).unwrap();
        assert!(!command.line.contains("\"remote\""), "the request id reached the bridge: {}", command.line);
        if let Some(task) = task_taken_up(&command.line) {
            hub.started(&task, command.remote.is_some());
        }
        match command.remote {
            Some((_, reply)) => Sent::Agents(reply),
            None => Sent::Persons,
        }
    }

    const PERSONS_CONFIRM: &str = r#"{"dir":"event","type":"confirm","task":"user-1","id":"c1","question":"Send this reply to Mara: 'I accept 120k'?","allow":"Send"}"#;

    fn persons_start(remote: Option<&str>) -> String {
        let mut start = serde_json::json!({"dir":"command","type":"start","task":"user-1","text":"Reply to Mara about the offer","mode":"act"});
        if let Some(id) = remote {
            start["remote"] = id.into();
        }
        start.to_string()
    }

    /// What a remote client hears of the person's confirm: the line it gets before a marker relayed after it.
    fn heard_of(hub: &RemoteHub, reader: &mut BufReader<TcpStream>) -> String {
        hub.relay(PERSONS_CONFIRM);
        hub.relay(r#"{"dir":"event","type":"thinking","task":"marker"}"#);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut marker = String::new();
        reader.read_line(&mut marker).unwrap();
        assert!(marker.contains("marker"), "{marker}");
        line
    }

    fn listening_hub() -> (RemoteHub, TcpStream, BufReader<TcpStream>) {
        let hub = RemoteHub::start("secret".into(), |_, _| {}).unwrap();
        let (stream, mut reader) = connect(hub.port(), "secret");
        let mut hello = String::new();
        reader.read_line(&mut hello).unwrap();
        (hub, stream, reader)
    }

    #[test]
    fn a_request_the_overlay_never_took_up_does_not_make_the_persons_next_task_a_remote_one() {
        let (hub, _stream, mut reader) = listening_hub();
        let waiting = Waiting::default();
        let t0 = Instant::now();
        // The overlay was still showing a task and ignored the request; the MCP server gave up on it.
        let _ignored = waiting.hold("reply of the ignored run_task", t0).unwrap();
        for later in [t0 + Duration::from_millis(10), t0 + ACCEPT_WITHIN * 3] {
            assert_eq!(overlay_sends(&persons_start(None), &waiting, &hub, later), Sent::Persons);
            let line = heard_of(&hub, &mut reader);
            let heard: Value = serde_json::from_str(line.trim()).unwrap();
            assert_eq!(heard, serde_json::json!({"dir":"event","type":"confirm","task":"user-1"}));
            assert!(!line.contains("120k"));
        }
    }

    #[test]
    fn a_person_who_starts_a_task_while_a_remote_request_waits_keeps_it_and_the_agent_hears_it_was_not_taken() {
        let (hub, _stream, mut reader) = listening_hub();
        let waiting = Waiting::default();
        let t0 = Instant::now();
        let id = waiting.hold("reply of the run_task", t0).unwrap();
        // The person pressed Return first: their start names no request.
        assert_eq!(overlay_sends(&persons_start(None), &waiting, &hub, t0), Sent::Persons);
        assert!(!heard_of(&hub, &mut reader).contains("120k"));
        // The overlay, now running, turns the request down; the agent is told, once.
        assert_eq!(waiting.take(&id, t0), Some("reply of the run_task"));
        assert_eq!(waiting.take(&id, t0), None);
        assert_eq!(serde_json::from_str::<Value>(&rejected(NOT_TAKEN)).unwrap()["type"], "rejected");
    }

    /// The overlay is told the start was not made, so it does not show a task the bridge never got.
    fn refused_start() -> Sent {
        Sent::Refused(serde_json::json!({"dir":"event","type":"stopped","task":"user-1"}).to_string())
    }

    #[test]
    fn a_start_naming_a_request_from_before_the_door_closed_is_refused_not_made_the_persons() {
        let (hub, _stream, mut reader) = listening_hub();
        let waiting = Waiting::default();
        let t0 = Instant::now();
        let id = waiting.hold("reply on the old door", t0).unwrap();
        // The person turned other agents off before the overlay took the request up.
        waiting.clear();
        assert_eq!(overlay_sends(&persons_start(Some(&id)), &waiting, &hub, t0), refused_start());
        assert!(!heard_of(&hub, &mut reader).contains("120k"));
    }

    #[test]
    fn only_a_start_or_drive_answers_a_request_and_a_refused_one_is_the_line_the_overlay_parses() {
        let waiting: Waiting<()> = Waiting::default();
        let drive = r#"{"dir":"command","type":"drive","task":"r1","text":"x","mode":"act"}"#;
        let Asker::Lapsed(line) = asker(drive, Some("gone"), &waiting, Instant::now()) else { panic!("not refused") };
        // tests/controller.test.ts feeds the overlay this same line.
        let overlay_test = r#"{"dir":"event","task":"r1","type":"stopped"}"#;
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), serde_json::from_str::<Value>(overlay_test).unwrap());
        let stop = r#"{"dir":"command","type":"stop","task":"r1"}"#;
        assert!(matches!(asker(stop, Some("gone"), &waiting, Instant::now()), Asker::Person));
        // A request id that is not text names no request, even while one waits.
        let held = Waiting::default();
        held.hold((), Instant::now()).unwrap();
        for id in ["7", "null", "{}"] {
            let (line, asked) = without_request(format!(r#"{{"dir":"command","type":"drive","task":"r1","text":"x","mode":"act","remote":{id}}}"#));
            assert_eq!(asked.as_deref(), Some(""));
            assert!(matches!(asker(&line, asked.as_deref(), &held, Instant::now()), Asker::Lapsed(_)));
        }
    }

    #[test]
    fn a_start_naming_a_request_that_ran_out_of_time_is_refused_not_made_the_persons() {
        let (hub, _stream, mut reader) = listening_hub();
        let waiting = Waiting::default();
        let t0 = Instant::now();
        let id = waiting.hold("reply of the run_task", t0).unwrap();
        // The agent's text would become a task the person started, with an area agreement open to it.
        assert_eq!(overlay_sends(&persons_start(Some(&id)), &waiting, &hub, t0 + ACCEPT_WITHIN), refused_start());
        assert!(!heard_of(&hub, &mut reader).contains("120k"));
        // A wrong id is no better than a late one.
        let next = waiting.hold("reply of the next run_task", t0 + ACCEPT_WITHIN).unwrap();
        assert_eq!(overlay_sends(&persons_start(Some("not-the-id")), &waiting, &hub, t0 + ACCEPT_WITHIN), refused_start());
        assert_eq!(waiting.take(&next, t0 + ACCEPT_WITHIN), Some("reply of the next run_task"));
    }

    #[test]
    fn a_start_that_names_the_waiting_request_in_time_is_the_agents_task() {
        let (hub, _stream, mut reader) = listening_hub();
        let waiting = Waiting::default();
        let t0 = Instant::now();
        let id = waiting.hold("reply of the run_task", t0).unwrap();
        assert_eq!(
            overlay_sends(&persons_start(Some(&id)), &waiting, &hub, t0 + Duration::from_secs(1)),
            Sent::Agents("reply of the run_task")
        );
        assert!(heard_of(&hub, &mut reader).contains("120k"));
    }

    #[test]
    fn one_request_waits_at_a_time_and_a_new_one_may_wait_once_the_old_one_is_over() {
        let waiting = Waiting::default();
        let t0 = Instant::now();
        let first = waiting.hold(1, t0).unwrap();
        assert_eq!(waiting.hold(2, t0 + Duration::from_secs(1)), Err(2));
        let second = waiting.hold(3, t0 + ACCEPT_WITHIN).unwrap();
        assert_ne!(first, second);
        assert_eq!(waiting.take(&first, t0 + ACCEPT_WITHIN), None);
        assert_eq!(waiting.take(&second, t0 + ACCEPT_WITHIN), Some(3));
    }

    #[test]
    fn the_request_id_is_taken_off_the_line_and_other_lines_pass_unchanged() {
        let (line, id) = without_request(r#"{"dir":"command","type":"drive","task":"t1","text":"x","mode":"act","remote":"r1"}"#.into());
        assert_eq!(id.as_deref(), Some("r1"));
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), serde_json::json!({"dir":"command","type":"drive","task":"t1","text":"x","mode":"act"}));
        for line in [r#"{"dir":"command","type":"stop","task":"t1"}"#, "not json"] {
            assert_eq!(without_request(line.into()), (line.to_string(), None));
        }
    }

    #[test]
    fn a_remote_client_can_send_only_the_closed_set_of_actions_and_never_hands_or_hands_ready() {
        let accepted = [
            r#"{"type":"run_task","text":"x"}"#,
            r#"{"type":"begin","text":"x","mode":"dry"}"#,
            r#"{"type":"step","task":"t1","id":"s1","title":"x","code":"print(1)"}"#,
            r#"{"type":"finish","task":"t1","summary":"ok"}"#,
            r#"{"type":"stop"}"#,
            r#"{"type":"set_mode","mode":"guide"}"#,
            // Extra fields that name the agreement change nothing about what goes out.
            r#"{"type":"step","task":"t1","id":"s1","title":"x","code":"x","dir":"command","agreement":"a1","ok":true}"#,
            r#"{"type":"stop","dir":"command","task":"t1","agreement":"a1","ok":true}"#,
        ];
        for line in accepted {
            let action = parse_action(line).unwrap_or_else(|| panic!("refused {line}"));
            if let Some(request) = action.overlay_request() {
                let kind = request["type"].as_str().unwrap();
                assert!(["run_task", "drive", "stop", "set_mode"].contains(&kind), "{line} -> {kind}");
                assert!(request.get("agreement").is_none() && request.get("ok").is_none(), "{line}");
            }
            if let Some(command) = action.bridge_line() {
                let command: Value = serde_json::from_str(&command).unwrap();
                let kind = command["type"].as_str().unwrap();
                assert!(["step", "finish"].contains(&kind), "{line} -> {kind}");
                assert!(command.get("agreement").is_none() && command.get("ok").is_none(), "{line}");
            }
            assert!(action.overlay_request().is_some() != action.bridge_line().is_some(), "{line}");
        }
        for line in [
            r#"{"type":"hands_ready","task":"t1","agreement":"a1","ok":true}"#,
            r#"{"dir":"command","type":"hands_ready","task":"t1","agreement":"a1","ok":true}"#,
            r#"{"type":"hands","task":"t1","state":"free","agreement":"a1"}"#,
            r#"{"dir":"event","type":"hands","task":"t1","state":"busy","agreement":"a1","until_ms":1}"#,
            r#"{"type":"keys_ready","task":"t1"}"#,
            r#"{"type":"answer","task":"t1","id":"c1","allow":true}"#,
        ] {
            assert_eq!(parse_action(line), None, "{line}");
        }
    }

    #[test]
    fn reads_a_run_task_with_its_mode() {
        assert_eq!(
            parse_action(r#"{"type":"run_task","text":"Export it","mode":"dry"}"#),
            Some(RemoteAction::RunTask {
                text: "Export it".into(),
                mode: "dry".into()
            })
        );
    }

    #[test]
    fn a_run_task_without_a_mode_acts() {
        assert_eq!(
            parse_action(r#"{"type":"run_task","text":"Export it"}"#),
            Some(RemoteAction::RunTask {
                text: "Export it".into(),
                mode: "act".into()
            })
        );
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn local_image_queries_never_reach_the_remote_retry_ui() {
        for kind in ["run_task", "begin"] {
            for text in [
                "/locate Notes | Save",
                "  /Locate",
                "/LOCATE-broken",
                r#"/watch_and_click {"app":"Notes","target":"Save"}"#,
                "  /WATCH_AND_CLICK",
            ] {
                let request = serde_json::json!({"type":kind,"text":text});
                assert_eq!(parse_action(&request.to_string()), None);
            }
            let request = serde_json::json!({"type":kind,"text":"Please locate Save in Notes."});
            assert!(parse_action(&request.to_string()).is_some());
        }
    }

    #[test]
    fn refuses_an_empty_task_or_an_unknown_mode() {
        assert_eq!(parse_action(r#"{"type":"run_task","text":"  "}"#), None);
        assert_eq!(parse_action(r#"{"type":"run_task","text":"x","mode":"fly"}"#), None);
        assert_eq!(parse_action(r#"{"type":"set_mode","mode":"fly"}"#), None);
    }

    #[test]
    fn reads_stop_and_set_mode() {
        assert_eq!(parse_action(r#"{"type":"stop"}"#), Some(RemoteAction::Stop));
        assert_eq!(
            parse_action(r#"{"type":"set_mode","mode":"guide"}"#),
            Some(RemoteAction::SetMode("guide".into()))
        );
    }

    #[test]
    fn reads_a_begin_with_its_mode_acting_unless_told() {
        assert_eq!(
            parse_action(r#"{"type":"begin","text":"Mail it to Dana"}"#),
            Some(RemoteAction::Begin {
                text: "Mail it to Dana".into(),
                mode: "act".into()
            })
        );
        assert_eq!(parse_action(r#"{"type":"begin","text":" "}"#), None);
        assert_eq!(parse_action(r#"{"type":"begin","text":"x","mode":"fly"}"#), None);
    }

    #[test]
    fn a_step_needs_its_task_id_and_code() {
        let step = r#"{"type":"step","task":"t1","id":"s1","title":"Look","code":"computer.read()"}"#;
        assert_eq!(
            parse_action(step),
            Some(RemoteAction::Step {
                task: "t1".into(),
                id: "s1".into(),
                title: "Look".into(),
                code: "computer.read()".into(),
                risky: None
            })
        );
        assert_eq!(
            parse_action(r#"{"type":"step","task":"t1","id":"s1","title":"Look","code":" "}"#),
            None
        );
        assert_eq!(
            parse_action(r#"{"type":"step","task":"t1","title":"Look","code":"x"}"#),
            None
        );
    }

    #[test]
    fn a_plan_step_keeps_its_required_risk_flag_and_form_on_the_step_route() {
        let mut input: Value = serde_json::from_str(include_str!("../../protocol/mcp-plan.jsonl")).unwrap();
        let mut expected: Value = include_str!("../../protocol/fixtures.jsonl")
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|value| value["type"] == "step" && value.get("risky").is_some())
            .unwrap();
        assert_eq!(forms::call_of(&input).as_deref(), input["form_call"].as_str());
        for mark in [true, false] {
            input["risky"] = mark.into();
            expected["risky"] = mark.into();
            let action = parse_action(&input.to_string()).unwrap();
            assert!(matches!(action, RemoteAction::Step { .. }));
            assert!(action.overlay_request().is_none());
            let command: Value = serde_json::from_str(&action.bridge_line().unwrap()).unwrap();
            assert_eq!(command, expected);
        }
        input.as_object_mut().unwrap().remove("risky");
        assert!(parse_action(&input.to_string()).is_none());
        for invalid in [Value::Null, "true".into(), 1.into()] {
            input["risky"] = invalid;
            assert!(parse_action(&input.to_string()).is_none());
        }
    }

    #[test]
    fn a_step_and_a_finish_go_to_the_bridge_as_commands_and_nothing_else_does() {
        let step = parse_action(r#"{"type":"step","task":"t1","id":"s1","title":"Look","code":"x()"}"#).unwrap();
        let line: Value = serde_json::from_str(&step.bridge_line().unwrap()).unwrap();
        assert_eq!(
            line,
            serde_json::json!({"dir":"command","type":"step","task":"t1","id":"s1","title":"Look","code":"x()"})
        );
        let finish = parse_action(r#"{"type":"finish","task":"t1","summary":"Sent"}"#).unwrap();
        let line: Value = serde_json::from_str(&finish.bridge_line().unwrap()).unwrap();
        assert_eq!(
            line,
            serde_json::json!({"dir":"command","type":"finish","task":"t1","summary":"Sent"})
        );
        assert_eq!(RemoteAction::Stop.bridge_line(), None);
    }

    #[test]
    fn a_begin_reaches_the_overlay_as_a_drive_and_waits_like_a_run_task() {
        let begin = parse_action(r#"{"type":"begin","text":"Mail it","mode":"guide"}"#).unwrap();
        assert!(begin.starts_task());
        assert_eq!(
            begin.overlay_request(),
            Some(serde_json::json!({"type":"drive","text":"Mail it","mode":"guide"}))
        );
        let run = parse_action(r#"{"type":"run_task","text":"Export it"}"#).unwrap();
        assert!(run.starts_task());
        assert_eq!(
            run.overlay_request(),
            Some(serde_json::json!({"type":"run_task","text":"Export it","mode":"act"}))
        );
        assert!(!RemoteAction::Stop.starts_task());
        assert_eq!(
            RemoteAction::Stop.overlay_request(),
            Some(serde_json::json!({"type":"stop"}))
        );
    }

    #[test]
    fn a_step_and_a_finish_never_reach_the_overlay() {
        let step = parse_action(r#"{"type":"step","task":"t1","id":"s1","title":"","code":"x()"}"#).unwrap();
        assert_eq!(step.overlay_request(), None);
        assert!(!step.starts_task());
        let finish = parse_action(r#"{"type":"finish","task":"t1","summary":""}"#).unwrap();
        assert_eq!(finish.overlay_request(), None);
    }

    #[test]
    fn a_bridge_event_cannot_supply_a_client_decision() {
        assert!(BridgeFrame::parse(r#"{"dir":"event","type":"clien\u0074_answer","decision":"allow"}"#).is_none());
        assert!(BridgeFrame::parse(r#"{"dir":"event","type":"thinking"}"#).unwrap().ends_question());
    }

    #[test]
    fn only_a_reply_line_names_a_client_to_answer() {
        assert_eq!(
            reply_id(r#"{"dir":"reply","type":"step_result","id":"s1"}"#),
            Some("s1".into())
        );
        assert_eq!(reply_id(r#"{"dir":"event","type":"step","id":"s1"}"#), None);
        assert_eq!(reply_id("garbage"), None);
    }

    #[test]
    fn ignores_anything_else() {
        assert_eq!(parse_action("garbage"), None);
        assert_eq!(parse_action(r#"{"type":"answer","allow":true}"#), None);
    }

    #[test]
    fn a_token_is_long_and_differs_each_time() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }

    #[test]
    fn only_the_exact_token_authenticates() {
        assert!(authenticates(r#"{"token":"abc"}"#, "abc"));
        assert!(!authenticates(r#"{"token":"abd"}"#, "abc"));
        assert!(!authenticates("abc", "abc"));
    }

    /// True for a connection the other side closed; false for a timeout.
    fn closed(result: std::io::Result<usize>) -> bool {
        use std::io::ErrorKind::{ConnectionAborted, ConnectionReset};
        match result {
            Ok(0) => true,
            Err(error) => matches!(error.kind(), ConnectionReset | ConnectionAborted),
            Ok(_) => false,
        }
    }

    fn connect(port: u16, token: &str) -> (TcpStream, BufReader<TcpStream>) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        writeln!(stream, r#"{{"token":"{token}"}}"#).unwrap();
        let reader = BufReader::new(stream.try_clone().unwrap());
        (stream, reader)
    }

    #[test]
    fn only_the_originating_socket_receives_the_planner_summary() {
        let (tx, rx) = mpsc::channel();
        let hub = RemoteHub::start("test".into(), move |_, reply| { let _ = tx.send(reply); }).unwrap();
        let (mut client, mut reader) = connect(hub.port(), "test");
        let (_other, mut observer) = connect(hub.port(), "test");
        let line = |reader: &mut BufReader<TcpStream>| {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(line.trim()).unwrap()
        };
        assert_eq!(line(&mut reader)["type"], "hello");
        assert_eq!(line(&mut observer)["type"], "hello");
        writeln!(client, r#"{{"type":"run_task","text":"sample","mode":"act"}}"#).unwrap();
        let owner = rx.recv_timeout(WAIT).unwrap();
        hub.started_by("t6", Some(&owner));
        hub.relay(r#"{"dir":"event","type":"done","task":"t6","summary":"owner only","steps":1}"#);
        assert_eq!(line(&mut reader)["summary"], "owner only");
        assert_eq!(line(&mut observer), serde_json::json!({"dir":"event","type":"done","task":"t6"}));
    }

    #[test]
    fn a_decision_is_bound_to_the_connection_and_invalidation_discards_its_late_result() {
        let (tx, rx) = mpsc::channel();
        let hub = RemoteHub::start("test".into(), move |a, reply| { let _ = tx.send((a, reply)); }).unwrap();
        let (mut client, _reader) = connect(hub.port(), "test");
        let (mut other, _watcher) = connect(hub.port(), "test");
        let fixture = include_str!("../../protocol/mcp-decision.jsonl").lines().next().unwrap();
        writeln!(client, "{fixture}").unwrap();
        let (RemoteAction::Decision(check), owner) = rx.recv_timeout(WAIT).unwrap() else { panic!() };
        writeln!(other, "{fixture}").unwrap();
        let (_, foreign) = rx.recv_timeout(WAIT).unwrap();
        hub.started_by("t6", Some(&owner));
        let id = "ffeeddccbbaa99887766554433221100";
        {
            let mut checks = hub.checks.lock().unwrap();
            checks.configure(&crate::settings::Settings {
                mcp_enabled: true, local_decision_model: true, decision_provider: "lmstudio".into(),
                decision_model: "helper".into(), ..Default::default()
            });
            checks.step(&RemoteAction::Step {
                task: "t6".into(), id: id.into(), title: String::new(), risky: Some(false),
                code: r#"computer.app("Display").read(view="tree", full=True)"#.into(),
            });
            let answer = serde_json::json!({"dir":"reply","type":"step_result","id":id,"outcome":"ran",
                "is_error":false,"note":"","content":[{"type":"text","text":"Tree: full\n2 status Export in progress"}]});
            checks.answered(id, &answer.to_string());
        }
        assert_eq!(hub.take_check(&check, &foreign), None);
        let ticket = hub.take_check(&check, &owner).unwrap();
        assert!(hub.checking(&check, &owner, ticket));
        assert!(!hub.checking(&check, &foreign, ticket));
        assert_eq!(hub.take_check(&check, &owner), None);
        hub.checks.lock().unwrap().clear();
        assert!(!hub.checking(&check, &owner, ticket));
    }

    #[test]
    fn only_the_step_owner_can_collect_one_answer_on_the_same_socket() {
        let (tx, rx) = mpsc::channel();
        let hub = RemoteHub::start("test".into(), move |_, reply| { let _ = tx.send(reply); }).unwrap();
        let (mut first, mut reader) = connect(hub.port(), "test");
        let (mut other, mut watcher) = connect(hub.port(), "test");
        let read = |r: &mut BufReader<TcpStream>| {
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        assert_eq!(read(&mut reader)["type"], "hello");
        assert_eq!(read(&mut watcher)["type"], "hello");
        let fixture = include_str!("../../protocol/mcp-forms.jsonl");
        let step = fixture.lines().next().unwrap();
        writeln!(first, r#"{{"type":"begin","text":"Save my draft"}}"#).unwrap();
        let begin = rx.recv_timeout(WAIT).unwrap();
        hub.started_by("t6", Some(&begin));
        writeln!(first, "{step}").unwrap();
        let owner = rx.recv_timeout(WAIT).unwrap();
        writeln!(other, "{step}").unwrap();
        let foreign = rx.recv_timeout(WAIT).unwrap();
        assert!(hub.owns_task("t6", &owner));
        assert!(!hub.owns_task("other", &owner));
        assert!(!hub.owns_task("t6", &foreign));
        let mut question: Value = serde_json::from_str(include_str!("../../protocol/fixtures.jsonl")
            .lines().find(|l| l.contains("step_id")).unwrap()).unwrap();
        // The model's words for the step. The request below must not have them.
        question["called"] = "The model calls this step “Save the letter to Mara”.".into();
        assert!(hub.form(&question, |_| None).is_none());
        assert!(hub.form(&question, |_| Some(foreign)).is_none());
        for name in ["preview", "screen_text", "target", "unknown"] {
            let mut picture = question.clone();
            picture[name] = Value::Null;
            assert!(hub.form(&picture, |_| Some(owner.clone())).is_none());
        }
        let open = || hub.form(&question, |step_id| {
            assert_eq!(step_id, "s1");
            Some(owner.clone())
        }).unwrap();
        let asking = |form: Form| thread::spawn(move || {
            let decision = form.wait();
            (form, decision)
        });
        let pending = asking(open());
        let mut expected: Value = serde_json::from_str(fixture.lines().nth(2).unwrap()).unwrap();
        let request = read(&mut reader);
        expected["challenge"] = request["challenge"].clone();
        assert_eq!(request, expected);
        let mut answer: Value = serde_json::from_str(fixture.lines().nth(3).unwrap()).unwrap();
        answer["challenge"] = request["challenge"].clone();
        assert!(parse_action(&answer.to_string()).is_none());
        writeln!(other, "{answer}").unwrap();
        writeln!(other, r#"{{"type":"stop"}}"#).unwrap();
        rx.recv_timeout(WAIT).unwrap(); // the other socket has processed the attempted answer
        for field in ["id", "task", "form_call", "challenge"] {
            let mut stale = answer.clone();
            stale[field] = "wrong".into();
            writeln!(first, "{stale}").unwrap();
        }
        answer["decision"] = "skip".into();
        writeln!(first, "{answer}").unwrap();
        answer["decision"] = "allow".into();
        writeln!(first, "{answer}").unwrap();
        let (form, decision) = pending.join().unwrap();
        assert_eq!(decision, "skip");
        let event: Value = serde_json::from_str(&form.finish(decision, true)).unwrap();
        assert_eq!(event, serde_json::json!({"dir":"event","type":"client_answer","task":"t6","id":"c3","decision":"skip"}));

        let pending = asking(open());
        let second = read(&mut reader);
        assert_ne!(second["challenge"], answer["challenge"]);
        writeln!(first, "{answer}").unwrap(); // a delayed answer cannot authorize the next question
        answer["challenge"] = second["challenge"].clone();
        writeln!(first, "{answer}").unwrap();
        let (form, decision) = pending.join().unwrap();
        assert_eq!(decision, "allow");
        hub.cancel_form();
        assert!(form.finish(decision, true).contains("local"));

        let pending = asking(open());
        assert_eq!(read(&mut reader)["type"], "ask_form");
        hub.started_by("t6", None);
        assert!(!hub.owns_task("t6", &owner));
        let (form, decision) = pending.join().unwrap();
        assert_eq!(decision, "local");
        assert!(form.finish(decision, true).contains("local"));
        assert_eq!(read(&mut reader)["type"], "cancel_form");
        assert!(hub.form(&question, |_| Some(owner.clone())).is_none());
        hub.broadcast(r#"{"type":"end"}"#);
        assert_eq!(read(&mut watcher)["type"], "end"); // no challenge or cancellation leaked
    }

    #[test]
    fn a_handoff_form_falls_back_on_disconnect_without_waiting_for_another_event() {
        let (tx, rx) = mpsc::channel();
        let hub = RemoteHub::start("test".into(), move |_, reply| { let _ = tx.send(reply); }).unwrap();
        let (mut stream, mut reader) = connect(hub.port(), "test");
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        writeln!(stream, "{}", include_str!("../../protocol/mcp-forms.jsonl").lines().nth(1).unwrap()).unwrap();
        let origin = rx.recv_timeout(WAIT).unwrap();
        hub.started_by("t1", Some(&origin));
        let question = serde_json::json!({"dir":"event","type":"confirm","id":"c1","task":"t1","question":"Save?","allow":"Save"});
        let form = hub.form(&question, |_| panic!()).unwrap();
        let pending = thread::spawn(move || form.wait());
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("ask_form"));
        drop((stream, reader));
        let start = Instant::now();
        assert_eq!(pending.join().unwrap(), "local");
        assert!(start.elapsed() < WAIT);
    }

    #[test]
    fn a_client_with_the_token_can_start_a_task_and_hears_events() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let hub = RemoteHub::start("secret".into(), move |action, _reply| {
            tx.lock().unwrap().send(action).unwrap()
        })
        .unwrap();
        let (mut stream, mut reader) = connect(hub.port(), "secret");
        let mut hello = String::new();
        reader.read_line(&mut hello).unwrap();
        writeln!(stream, r#"{{"type":"stop"}}"#).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), RemoteAction::Stop);
        hub.broadcast(r#"{"dir":"event","type":"thinking","task":"t1"}"#);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), r#"{"dir":"event","type":"thinking","task":"t1"}"#);
    }

    #[test]
    fn a_client_without_the_token_is_dropped_and_cannot_act() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let hub = RemoteHub::start("secret".into(), move |action, _reply| {
            tx.lock().unwrap().send(action).unwrap()
        })
        .unwrap();
        let (mut stream, mut reader) = connect(hub.port(), "wrong");
        let _ = writeln!(stream, r#"{{"type":"stop"}}"#);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        hub.broadcast("event");
        let mut line = String::new();
        assert_eq!(reader.read_line(&mut line).unwrap_or(0), 0);
    }

    #[test]
    fn a_client_with_the_token_is_greeted_so_it_knows_it_got_in() {
        let hub = RemoteHub::start("secret".into(), |_, _| {}).unwrap();
        let (_stream, mut reader) = connect(hub.port(), "secret");
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), r#"{"type":"hello"}"#);
    }

    #[test]
    fn whole_lines_survive_interrupted_and_partial_writes() {
        struct Piece(Vec<u8>, bool);
        impl Write for Piece {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if std::mem::take(&mut self.1) {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                self.0.write(&bytes[..bytes.len().min(2)])
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut writer = Piece(Vec::new(), true);
        write_frame(&mut writer, "ทดสอบ").unwrap();
        write_frame(&mut writer, "").unwrap();
        assert_eq!(writer.0, "ทดสอบ\n\n".as_bytes());
        assert_eq!(write_frame(&mut &mut [0u8; 1][..], "ab").unwrap_err().kind(), std::io::ErrorKind::WriteZero);
    }

    #[test]
    fn local_hub_sends_follow_up_replies_without_nagle_delay() {
        let token = new_token();
        let hub = RemoteHub::start(token.clone(), |_, _| {}).unwrap();
        let (_stream, mut reader) = connect(hub.port(), &token);
        let mut hello = String::new();
        reader.read_line(&mut hello).unwrap();
        assert_eq!(hello.trim(), HELLO);
        assert!(hub.clients.lock().unwrap()[0].stream.nodelay().unwrap());
    }

    /// Measure the desktop half in isolation. No overlay, bridge, model or real input.
    #[test]
    #[ignore = "manual loopback latency measurement"]
    fn local_hub_timings() {
        let token = new_token();
        let hub = RemoteHub::start(token.clone(), |action, reply| {
            assert!(matches!(action, RemoteAction::RunTask { mode, .. } if mode == "dry"));
            reply.send(r#"{"dir":"event","type":"thinking","task":"t"}"#);
            reply.send(r#"{"type":"accepted","task":"t"}"#);
        })
        .unwrap();
        let addr = ([127, 0, 0, 1], hub.port()).into();
        let login = format!("{}\n", serde_json::json!({"token":token}));
        let mut open_us = Vec::new();
        let mut task_us = Vec::new();
        let mut line = String::new();
        for i in 0..96 {
            let start = Instant::now();
            let mut stream = TcpStream::connect_timeout(&addr, WAIT).unwrap();
            stream.set_nodelay(true).unwrap();
            stream.set_read_timeout(Some(WAIT)).unwrap();
            stream.write_all(login.as_bytes()).unwrap();
            let mut reader = BufReader::new(stream);
            line.clear();
            reader.read_line(&mut line).unwrap();
            open_us.push(start.elapsed().as_micros() as u64);
            assert_eq!(line.trim(), HELLO);
            if i % 4 == 0 {
                for _ in 0..8 {
                    let start = Instant::now();
                    reader.get_mut().write_all(b"{\"type\":\"run_task\",\"text\":\"probe\",\"mode\":\"dry\"}\n").unwrap();
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    assert_eq!(line.trim(), r#"{"dir":"event","type":"thinking","task":"t"}"#);
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    task_us.push(start.elapsed().as_micros() as u64);
                    assert_eq!(line.trim(), r#"{"type":"accepted","task":"t"}"#);
                }
            }
        }
        println!("HUB_TIMINGS {}", serde_json::json!({"open_us": open_us, "task_us": task_us}));
    }

    #[test]
    fn a_reply_reaches_the_client_that_asked() {
        let hub = RemoteHub::start("secret".into(), |_, reply: Reply| {
            reply.send(r#"{"type":"accepted","task":"t1"}"#)
        })
        .unwrap();
        let (mut stream, mut reader) = connect(hub.port(), "secret");
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        writeln!(stream, r#"{{"type":"run_task","text":"x"}}"#).unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), r#"{"type":"accepted","task":"t1"}"#);
    }

    #[test]
    fn disconnected_clients_are_released_even_without_a_broadcast() {
        let token = new_token();
        let hub = RemoteHub::start(token.clone(), |_, _| {}).unwrap();
        let (_live, mut reader) = connect(hub.port(), &token);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), HELLO);
        for _ in 0..128 {
            let (_stream, mut short) = connect(hub.port(), &token);
            line.clear();
            short.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), HELLO);
        }
        let limit = Instant::now() + WAIT;
        while hub.clients.lock().unwrap().len() > 1 && Instant::now() < limit {
            thread::sleep(Duration::from_millis(10));
        }
        let retained = hub.clients.lock().unwrap().len();
        assert_eq!(retained, 1);
        hub.broadcast("still here");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "still here");
    }

    #[test]
    fn an_unanswered_step_cannot_keep_a_disconnected_socket_open() {
        let token = new_token();
        let (tx, rx) = mpsc::channel();
        let hub = RemoteHub::start(token.clone(), move |_, reply| tx.send(reply).unwrap()).unwrap();
        let (mut stream, mut reader) = connect(hub.port(), &token);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        writeln!(stream, r#"{{"type":"step","task":"t1","id":"s1","title":"test","code":"test"}}"#).unwrap();
        let pending = rx.recv_timeout(WAIT).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        line.clear();
        assert!(closed(reader.read_line(&mut line)));
        pending.send("too late");
    }

    #[test]
    fn closing_the_hub_disconnects_its_clients() {
        let hub = RemoteHub::start("secret".into(), |_, _| {}).unwrap();
        let (_stream, mut reader) = connect(hub.port(), "secret");
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        drop(hub);
        line.clear();
        assert!(closed(reader.read_line(&mut line)));
    }

    #[test]
    fn a_client_that_logs_in_while_the_hub_closes_is_disconnected() {
        let hub = RemoteHub::start("secret".into(), |_, _| {}).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", hub.port())).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        // Lets the hub accept the connection and wait for the token before it closes.
        thread::sleep(Duration::from_millis(200));
        drop(hub);
        let _ = writeln!(stream, r#"{{"token":"secret"}}"#);
        let mut line = String::new();
        assert!(closed(BufReader::new(stream).read_line(&mut line)), "got {line:?}");
    }

    #[test]
    fn a_closed_hub_takes_no_new_requests_even_with_the_old_token() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let hub = RemoteHub::start("secret".into(), move |action, _| {
            tx.lock().unwrap().send(action).unwrap()
        })
        .unwrap();
        let port = hub.port();
        drop(hub);
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = writeln!(stream, r#"{{"token":"secret"}}"#);
            let _ = writeln!(stream, r#"{{"type":"stop"}}"#);
        }
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn a_login_line_that_never_ends_is_cut_off() {
        let hub = RemoteHub::start("secret".into(), |_, _| {}).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", hub.port())).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let _ = stream.write_all(&vec![b'a'; 64 * 1024]);
        let mut rest = Vec::new();
        assert!(closed(std::io::Read::read_to_end(&mut stream, &mut rest)));
    }

    #[cfg(unix)]
    #[test]
    fn the_connection_file_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("mcp.json");
        write_connection_file(&path, 4242, "secret").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let value: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            (value["port"].as_u64(), value["token"].as_str()),
            (Some(4242), Some("secret"))
        );
    }

    #[test]
    fn a_task_from_another_agent_is_turned_down_when_busy_or_when_private_mode_has_no_app() {
        let reason = |busy, shared| {
            rejection(busy, shared)
                .map(|line| serde_json::from_str::<serde_json::Value>(&line).unwrap()["reason"].clone())
        };
        assert_eq!(reason(true, None), Some("busy".into()));
        assert_eq!(reason(false, Some("")), Some(NO_SHARED_APP.into()));
        assert_eq!(reason(true, Some("")), Some(NO_SHARED_APP.into()));
        assert_eq!(rejection(false, None), None);
        assert_eq!(rejection(false, Some("Mail")), None);
        assert_eq!(
            rejection(true, Some("Mail")).unwrap(),
            r#"{"reason":"busy","type":"rejected"}"#
        );
    }

    fn drive(n: u32) -> Value {
        serde_json::json!({"type": "drive", "text": format!("t{n}"), "mode": "act"})
    }

    #[test]
    fn a_failed_delivery_frees_the_next_begin_and_neither_expired_nor_failed_starts_replay() {
        let waiting = Waiting::default();
        let now = Instant::now();
        let old = waiting.hold(1, now).unwrap();
        let later = now + ACCEPT_WITHIN;
        assert!(waiting.current(&old, now));
        assert!(!waiting.current(&old, later));
        assert_eq!(waiting.deliver(&old, later, || panic!("expired request reached the bar")), None);
        let failed = waiting.hold(2, later).unwrap();
        assert_eq!(waiting.deliver(&failed, later, || false), Some(2));
        let next = waiting.hold(3, later).unwrap();
        assert!(!waiting.current(&failed, later));
        assert_eq!(waiting.deliver(&failed, later, || panic!("failed request replayed")), None);
        assert_eq!(waiting.deliver(&next, later, || true), None);
        assert_eq!(waiting.take(&failed, later), None);
        assert_eq!(waiting.take(&next, later), Some(3));
        assert_eq!(waiting.take(&next, later), None);
    }

    #[test]
    fn a_reloading_bar_must_listen_again_before_it_gets_the_next_drive() {
        let (mut inbox, now) = (BarInbox::default(), Instant::now());
        inbox.listening(now);
        inbox.page_loading();
        assert_eq!(inbox.take(drive(2), Some("r2".into()), now), (None, vec![]));
        let (fresh, old) = inbox.listening(now);
        assert!(old.is_empty());
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].request, drive(2));
        assert_eq!(inbox.listening(now), (vec![], vec![]));
    }

    #[test]
    fn a_request_before_the_bar_page_listens_is_held_and_handed_over_in_order_once_it_does() {
        let (mut inbox, now) = (BarInbox::default(), Instant::now());
        let stop = serde_json::json!({"type": "stop"});
        assert_eq!(inbox.take(drive(1), Some("r1".into()), now), (None, vec![]));
        assert_eq!(inbox.take(stop.clone(), None, now), (None, vec![]));
        let (fresh, old) = inbox.listening(now + Duration::from_secs(1));
        let sent: Vec<_> = fresh.iter().map(|held| (held.request.clone(), held.start.clone())).collect();
        assert_eq!(sent, vec![(drive(1), Some("r1".to_string())), (stop, None)]);
        assert!(old.is_empty());
        assert_eq!(inbox.take(drive(2), None, now), (Some(drive(2)), vec![]));
        assert_eq!(inbox.listening(now), (vec![], vec![]));
    }

    #[test]
    fn a_request_held_as_long_as_its_client_waits_or_longer_is_dropped_and_a_start_is_named_to_turn_it_down() {
        let (mut inbox, now) = (BarInbox::default(), Instant::now());
        inbox.take(drive(1), Some("r1".into()), now);
        inbox.take(serde_json::json!({"type": "set_mode", "mode": "guide"}), None, now);
        inbox.take(drive(2), Some("r2".into()), now + Duration::from_secs(3));
        let (fresh, old) = inbox.listening(now + ACCEPT_WITHIN);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].start.as_deref(), Some("r2"));
        assert_eq!(old, vec!["r1".to_string()]);
    }

    #[test]
    fn the_held_requests_are_bounded_the_oldest_goes_first_and_a_start_that_goes_is_named() {
        let (mut inbox, now) = (BarInbox::default(), Instant::now());
        assert_eq!(inbox.take(drive(0), Some("r0".into()), now), (None, vec![]));
        for n in 1..HELD_MAX as u32 {
            assert_eq!(inbox.take(serde_json::json!({"n": n}), None, now), (None, vec![]));
        }
        assert_eq!(inbox.take(serde_json::json!({"n": 99}), None, now), (None, vec!["r0".to_string()]));
        let (fresh, _) = inbox.listening(now);
        assert_eq!(fresh.len(), HELD_MAX);
        assert_eq!(fresh[0].request, serde_json::json!({"n": 1}));
    }

    #[test]
    fn clearing_forgets_what_is_held() {
        let (mut inbox, now) = (BarInbox::default(), Instant::now());
        let queued = inbox.generation();
        inbox.take(serde_json::json!({"type": "stop"}), None, now);
        inbox.clear();
        assert_ne!(inbox.generation(), queued);
        assert_eq!(inbox.listening(now), (vec![], vec![]));
    }
}
