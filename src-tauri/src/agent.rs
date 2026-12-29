//! Owns the bridge process: starts it when the app opens or on the first command, restarts it after it dies,
//! and reports a task the dead process left unfinished.

#[cfg(all(test, windows))]
pub(crate) mod demo_bench;
mod go_on;
#[cfg(all(windows, feature = "native-runtime"))]
mod local_pause;
mod text_turn;
#[cfg(all(windows, feature = "native-runtime"))]
mod voice_slot;

use crate::native_agent::{kind_of, profile};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::backend::{AgentBackend, Invocation};
#[cfg(not(all(windows, feature = "native-runtime")))]
use crate::backend::ProcessBackend;
use crate::tracker::TaskTracker;
use text_turn::TextTurn;

pub type Sink = Arc<dyn Fn(String) + Send + Sync>;
const VOICE_LOST: &str = r#"{"dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":"Voice stopped with the agent. Turn Cloud voice on again."}"#;
pub type ExitHook = Arc<dyn Fn() + Send + Sync>;
/// The worker for a task, or why there is none: a short text for the person
/// that names the setting in the way. It holds nothing of the request.
pub(crate) type Route = Result<Invocation, &'static str>;
type DriveRoute = dyn Fn(DriveCall) -> Route + Send + Sync;
type Handoff = dyn Fn(&serde_json::Value) -> Route + Send + Sync;
type OverlayRoute = dyn Fn(&serde_json::Value, Option<&str>) -> Route + Send + Sync;
#[cfg(all(windows, feature = "native-runtime"))]
const NOT_CONTINUED: &str =
    "This task cannot go on: the model, the mode or a setting changed since. Dismiss it, then send a new request.";
#[cfg(any(test, not(all(windows, feature = "native-runtime"))))]
const NO_WORKER: &str =
    "No worker in this Windows build takes this request. Check the model and mode in Settings, then send it again.";

/// What only the Agent knows of a Drive request. No command field sets it.
#[derive(Clone, Copy)]
pub(crate) struct DriveCall {
    /// An admitted MCP request that asks for no early, background or steered run.
    pub(crate) plain: bool,
    /// Cloud voice is on or starting. Without the bridge it ends before the
    /// task, so there it chooses nothing.
    #[cfg_attr(all(windows, feature = "native-runtime"), allow(dead_code))]
    pub(crate) live: bool,
}

/// Never reuse a Drive worker for Handoff. A native worker owns its launch
/// configuration, including its model and address. Do not retain process keys.
#[derive(PartialEq, Eq)]
enum Worker {
    Process,
    Drive(Invocation),
    Handoff(Invocation),
    UiDemo(Invocation),
    UiLocal(Invocation),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Revoke {
    Cloud,
    Handoff,
    Planners,
    Drive,
}

/// These planners work for another program, which may not end a conversation.
/// Only one that cannot control their task is in the way.
fn silent_handoff(worker: &Worker) -> Option<&'static str> {
    if worker.checked_handoff() || worker.background_handoff() {
        Some("Stop voice before requesting a visual handoff.")
    } else if worker.text_handoff() {
        Some("Stop voice before requesting a text handoff.")
    } else {
        worker.dry_handoff().then_some("Stop voice before requesting a dry run.")
    }
}

impl Worker {
    #[cfg(all(windows, feature = "native-runtime"))]
    fn cloud_bar(&self) -> bool {
        matches!(self, Self::UiLocal(config) if {
            let config = kind_of(config);
            config.args.get(1).is_some_and(|s| matches!(s.as_str(), "--cloud-bar" | "--realtime-bar"))
                && crate::native_agent::supports_cloud(&config)
        })
    }

    fn local_dry(&self) -> bool {
        matches!(self, Self::UiLocal(config) if config.args.iter().any(|a| a=="--local-dry"))
    }

    fn visual_handoff(&self) -> bool {
        self.checked_handoff()
            || matches!(self, Self::Handoff(config) if crate::native_agent::visual_model(&kind_of(config)).is_some())
    }

    fn checked_handoff(&self) -> bool {
        cfg!(all(windows, feature = "native-runtime"))
            && matches!(self, Self::Handoff(config)
                if config.program.as_os_str().is_empty()
                    && profile(config).args == ["--native-agent", "--local-visual", crate::native_agent::HANDOFF_PLAN])
    }

    fn background_handoff(&self) -> bool {
        matches!(self, Self::Handoff(config)
            if crate::native_agent::background_drive::valid_handoff(&kind_of(config)))
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    fn background_bar(&self) -> bool {
        matches!(self, Self::UiLocal(config)
            if crate::native_agent::background_drive::bar(&kind_of(config)))
    }

    fn dry_handoff(&self) -> bool {
        matches!(self, Self::Handoff(config) if config.args.iter().any(|a| a == "--local-dry"))
    }

    fn text_handoff(&self) -> bool {
        matches!(self, Self::Handoff(config) if text_turn::requested(config))
    }

    fn hosted_handoff(&self) -> bool {
        matches!(self, Self::Handoff(config) if crate::native_agent::supports_cloud(&kind_of(config)))
    }

    /// A change of the running task without what this worker refused at the
    /// start. Core cannot tell who runs the task when it adds notes or the
    /// reply language. None: the line may go as it is.
    fn change(&self, line: &str) -> Option<String> {
        let refused: &[&str] = match self {
            Self::Handoff(_) => &["notes", "front_app", "language"],
            _ => return None,
        };
        let mut command = crate::mcp_native::parse_json(line.as_bytes())?;
        let fields = command.as_object_mut()?;
        let had = fields.len();
        fields.retain(|key, _| !refused.contains(&key.as_str()));
        (fields.len() < had).then(|| command.to_string())
    }
}

/// The command without a background flag, if it has one.
#[cfg(all(windows, feature = "native-runtime"))]
fn without_background(line: &str) -> Option<String> {
    let mut command = crate::mcp_native::parse_json(line.as_bytes())?;
    command.as_object_mut()?.remove("background")?;
    Some(command.to_string())
}

// Core can attach stored app preferences to a start before it knows
// which worker will run it. Remote plans have no access to them, whatever
// their model.
// Drop only these local fields. Every other field is checked by the
// strict start parser, including the supported UI contract.
fn without_saved_context(line: &str) -> Option<String> {
    let mut command = crate::mcp_native::parse_json(line.as_bytes())?;
    let fields = command.as_object_mut()?;
    fields.remove("notes");
    fields.remove("front_app");
    Some(command.to_string())
}

/// A request without its `early`, and whether it is one: the first words of a
/// sentence. The worker is chosen for it as for any other. A request that is
/// not early may say so, and the workers here take no key they do not know.
#[cfg(all(windows, feature = "native-runtime"))]
fn without_early(line: &str) -> Option<(String, bool)> {
    if !line.contains("early") {
        return None;
    }
    let mut command = crate::mcp_native::parse_json(line.as_bytes())?;
    let early = match command["type"].as_str()? {
        "start" | "drive" | "follow_up" if command["early"] == false => false,
        "start" | "follow_up" if command["early"] == true && command["steer"] != true => true,
        _ => return None,
    };
    command.as_object_mut()?.remove("early");
    Some((command.to_string(), early))
}

/// The same request again as its worker gets it.
#[cfg(all(windows, feature = "native-runtime"))]
fn with_early(line: &str) -> Option<String> {
    let mut command = crate::mcp_native::parse_json(line.as_bytes())?;
    command.as_object_mut()?.insert("early".into(), true.into());
    Some(command.to_string())
}

#[cfg(all(windows, feature = "native-runtime"))]
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum CloudTurn {
    #[default]
    Other,
    Bar,
    Revoked,
}

#[derive(Default)]
struct Admission {
    task: Option<String>,
    pending_mode: Option<String>,
    local_overlay: bool,
    #[cfg(all(windows, feature = "native-runtime"))]
    local_turn: u64,
    #[cfg(all(windows, feature = "native-runtime"))]
    cloud_turn: CloudTurn,
    text_turn: TextTurn,
    /// A text-only task was requested since the app opened, even if it was refused.
    text_seen: bool,
    local_dry: bool,
    stop_sent: bool,
    drive: bool,
}

struct Running {
    backend: Box<dyn AgentBackend>,
    worker: Worker,
    alive: Arc<AtomicBool>,
    /// Whether cloud voice was turned on in this process, so that it can hear a sentence to its end.
    listens: bool,
}

impl Running {
    fn is_up(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn hears(&self) -> bool {
        self.listens && self.is_up()
    }
}

fn turns_voice_on(command: &serde_json::Value) -> bool {
    command["type"] == "set_live_voice" && command["on"] == true
}

/// The overlay sends this immediately before a follow-up, which has no mode
/// of its own. Retain only the mode fields until the receiving worker is known.
fn deferred_mode(command: &serde_json::Value) -> Option<String> {
    if command["dir"] != "command" {
        return None;
    }
    let mode = command["mode"].as_str()?;
    if !matches!(mode, "dry" | "guide" | "act") {
        return None;
    }
    let mut next = serde_json::json!({"dir":"command", "type":"set_mode", "mode":mode});
    if let Some(background) = command.get("background") {
        next["background"] = background.as_bool()?.into();
    }
    Some(next.to_string())
}

// Check the original envelope before deferred_mode drops unrelated fields.
// A mode from MCP, steering or an old command is not authority to share a
// previous bar turn with a provider. The second value is the bar's switch for
// the background, which only Act has.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn cloud_mode(line: &str) -> Option<(&'static str, bool)> {
    let mode = crate::mcp_native::parse_json(line.as_bytes())?;
    let name = crate::native_agent::hosted::Mode::parse(mode["mode"].as_str()?)?.name();
    let background = match mode.get("background") {
        None => false,
        Some(value) => value.as_bool().filter(|on| !on || name == "act")?,
    };
    (mode["dir"] == "command"
        && mode["type"] == "set_mode"
        && mode.as_object()?.len() == 3 + usize::from(mode.get("background").is_some()))
    .then_some((name, background))
}

pub struct Agent {
    note_policy: crate::native_agent::NotePolicy,
    captures: Option<crate::native_agent::CaptureSource>,
    invocation: Box<dyn Fn() -> Invocation + Send + Sync>,
    drive: Option<Box<DriveRoute>>,
    handoff: Option<Box<Handoff>>,
    overlay: Option<Box<OverlayRoute>>,
    admission: Mutex<Admission>,
    sink: Sink,
    tracker: Arc<Mutex<TaskTracker>>,
    running: Arc<Mutex<Option<Running>>>,
    pub(crate) duplex: Arc<crate::voice::duplex::Duplex>,
    /// Cloud voice, or pause words without it. A task worker has nothing to
    /// do with the microphone.
    #[cfg(all(windows, feature = "native-runtime"))]
    voice: voice_slot::Slot,
    /// Which bridge process is the current one; lines and exits from a replaced one are ignored.
    generation: Arc<AtomicU64>,
    /// Set when the bridge must be replaced once the task it is running is over.
    stale: AtomicBool,
    /// Called when the current bridge process exits or its output closes, after any failure it left is sent.
    exit_hook: Arc<Mutex<Option<ExitHook>>>,
}

impl Agent {
    pub fn new(invocation: impl Fn() -> Invocation + Send + Sync + 'static, sink: Sink) -> Self {
        Self {
            invocation: Box::new(invocation),
            note_policy: Arc::new(|_| false),
            captures: None,
            drive: None,
            handoff: None,
            overlay: None,
            admission: Mutex::default(),
            sink,
            tracker: Arc::new(Mutex::new(TaskTracker::default())),
            running: Arc::default(),
            duplex: Arc::default(),
            #[cfg(all(windows, feature = "native-runtime"))]
            voice: voice_slot::Slot::default(),
            generation: Arc::new(AtomicU64::new(0)),
            stale: AtomicBool::new(false),
            exit_hook: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn has_drive_selector(&self) -> bool {
        self.drive.is_some()
    }

    /// The selector may treat saved early speech as idle only for an admitted,
    /// ordinary MCP request. This fact cannot be supplied by a command field.
    #[cfg(any(test, not(all(windows, feature = "native-runtime"))))]
    pub(crate) fn with_drive(self, route: impl Fn(bool) -> Option<Invocation> + Send + Sync + 'static) -> Self {
        self.with_drive_route(move |call| route(call.plain && !call.live).ok_or(NO_WORKER))
    }

    /// As `with_drive`, and says why there is no worker. A build without the
    /// bridge has nothing else to give the task to, so it tells the person.
    pub(crate) fn with_drive_route(mut self, route: impl Fn(DriveCall) -> Route + Send + Sync + 'static) -> Self {
        self.drive = Some(Box::new(route));
        self
    }

    pub(crate) fn with_capture_source(mut self, source: crate::native_agent::CaptureSource) -> Self {
        self.captures = Some(source);
        self
    }

    pub(crate) fn with_note_policy(
        mut self,
        check: impl Fn(&serde_json::Value) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.note_policy = Arc::new(check);
        self
    }

    #[cfg(any(test, not(all(windows, feature = "native-runtime"))))]
    pub(crate) fn with_overlay(
        self,
        route: impl Fn(&serde_json::Value, Option<&str>) -> Option<Invocation> + Send + Sync + 'static,
    ) -> Self {
        self.with_overlay_route(move |command, mode| route(command, mode).ok_or(NO_WORKER))
    }

    pub(crate) fn with_overlay_route(
        mut self,
        route: impl Fn(&serde_json::Value, Option<&str>) -> Route + Send + Sync + 'static,
    ) -> Self {
        self.overlay = Some(Box::new(route));
        self
    }

    #[cfg(any(test, not(all(windows, feature = "native-runtime"))))]
    pub(crate) fn with_handoff(
        self,
        route: impl Fn(&serde_json::Value) -> Option<Invocation> + Send + Sync + 'static,
    ) -> Self {
        self.with_handoff_route(move |command| route(command).ok_or(NO_WORKER))
    }

    pub(crate) fn with_handoff_route(
        mut self,
        route: impl Fn(&serde_json::Value) -> Route + Send + Sync + 'static,
    ) -> Self {
        self.handoff = Some(Box::new(route));
        self
    }

    /// Calls `hook` each time the current bridge process exits or closes its output.
    pub fn on_exit(&self, hook: ExitHook) {
        *self.exit_hook.lock().unwrap() = Some(hook);
    }

    pub fn send(&self, line: &str) {
        self.dispatch(line, false);
    }

    /// Only Core, after matching a still-pending request, knows the origin.
    /// A field on a command from the overlay can never opt it into Handoff.
    pub(crate) fn send_remote(&self, line: &str) {
        self.dispatch(line, true);
    }

    fn dispatch(&self, line: &str, remote: bool) {
        #[cfg(all(windows, feature = "native-runtime"))]
        let plain = without_early(line);
        #[cfg(all(windows, feature = "native-runtime"))]
        let (line, early) = plain.as_ref().map_or((line, false), |(plain, early)| (plain.as_str(), *early));
        let named = go_on::named(line);
        let line = named.as_ref().map_or(line, |(_, plain)| plain);
        let command = serde_json::from_str::<serde_json::Value>(line).unwrap_or_default();
        let kind = command["type"].as_str().unwrap_or("");
        let mut admission = self.admission.lock().unwrap();
        let idle = !self.is_busy();
        #[cfg(all(windows, feature = "native-runtime"))]
        if let Some((before, _)) = named.as_ref().filter(|_| idle && !remote) {
            go_on::rename(&mut admission, before, &command);
        }
        let starts = matches!(kind, "start" | "drive");
        let other = command["task"]
            .as_str()
            .filter(|t| Some(*t) != admission.task.as_deref());
        if !idle && (starts || (kind == "follow_up" && other.is_some())) {
            // Do not replace the live task in the tracker, even if the other
            // start was queued just before the first one reached us.
            if let Some(task) = other {
                drop(admission);
                self.report(
                    serde_json::json!({"dir":"event","type":"failed","task":task,
                    "reason":"Another task is running","detail":"nothing changed"})
                    .to_string(),
                );
            }
            return;
        }
        // Only the person at this computer changes a task that runs.
        #[cfg(all(windows, feature = "native-runtime"))]
        if remote && kind == "follow_up" && command["steer"] == true {
            drop(admission);
            if let Some(task) = command["task"].as_str() {
                // Not to voice, which would take it for the person's own.
                (self.sink)(
                    serde_json::json!({"dir":"event","type":"steer","task":task,"state":"not_taken"}).to_string(),
                );
            }
            return;
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if admission.cloud_turn != CloudTurn::Other && kind == "follow_up" {
            let steer = command["steer"] == true;
            // The bar may change its own running turn. Its worker asks again
            // before the changed text goes to the paid model.
            let plain = ["previous_request", "previous_summary"]
                .iter()
                .all(|key| command.get(*key).is_none());
            let live = !idle && !remote && !admission.stop_sent && admission.cloud_turn == CloudTurn::Bar;
            if steer && !(live && plain) {
                admission.pending_mode = None;
                drop(admission);
                if let Some(task) = command["task"].as_str() {
                    self.report(
                        serde_json::json!({"dir":"event","type":"steer","task":task,"state":"not_taken"}).to_string(),
                    );
                }
                return;
            }
            if !idle && !steer {
                return;
            }
        }
        // Settle a late change to a text-only turn here. A voice bridge that
        // started since must not read it. The bar can still steer its own run.
        let text_follow_up = kind == "follow_up" && admission.text_follow_up(&command);
        if text_follow_up && command["steer"] == true && (idle || remote || admission.stop_sent) {
            if idle {
                admission.pending_mode = None;
            }
            drop(admission);
            if let Some(task) = command["task"].as_str() {
                self.report(
                    serde_json::json!({"dir":"event","type":"steer","task":task,"state":"not_taken"}).to_string(),
                );
            }
            return;
        }
        if text_follow_up && !idle && command["steer"] != true {
            return; // The run already owns this turn. A repeat must not end it.
        }
        // A change typed during a run can arrive after its terminal event.
        // It must never select or start a worker, or consume a later set_mode.
        // Let an existing voice bridge settle its pending spoken instruction.
        if idle && kind == "follow_up" && command["steer"] == true {
            let mut running = self.running.lock().unwrap();
            if let Some(voice) = running.as_mut().filter(|r| r.hears() && r.worker == Worker::Process) {
                if voice.backend.send(line).is_ok() {
                    return;
                }
            }
            drop(running);
            drop(admission);
            if let Some(task) = command["task"].as_str() {
                self.report(
                    serde_json::json!({"dir":"event","type":"steer","task":task,"state":"not_taken"}).to_string(),
                );
            }
            return;
        }
        if idle && kind == "set_mode" && admission.text_turn != TextTurn::Other {
            admission.pending_mode =
                deferred_mode(&command).filter(|_| !remote && text_turn::foreground_mode(line).is_some());
            return;
        }
        if idle && self.handoff.is_some() && kind == "set_mode" {
            #[cfg(all(windows, feature = "native-runtime"))]
            if admission.cloud_turn != CloudTurn::Other && (remote || cloud_mode(line).is_none()) {
                admission.pending_mode = None;
                return;
            }
            admission.pending_mode = deferred_mode(&command);
            return;
        }
        if idle && admission.local_overlay {
            if kind != "follow_up" {
                admission.pending_mode = None;
            } else if admission.pending_mode.is_none() {
                // The process bridge defaults to Act. An old or malformed
                // client must never promote a preview by omitting its mode.
                drop(admission);
                if let Some(task) = command["task"].as_str() {
                    self.report(
                        serde_json::json!({"dir":"event","type":"failed","task":task,
                        "reason":"Select a mode before continuing this task.","detail":"nothing changed"})
                        .to_string(),
                    );
                }
                return;
            }
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if kind == "set_live_voice" || kind.starts_with("voice_") {
            return self.voice_command(admission, &command, line, remote, idle);
        }
        // Only a conversation can say how the sentence ends. Without one its
        // first words are not run.
        #[cfg(all(windows, feature = "native-runtime"))]
        if (starts && command["early"] == true) || (early && idle && (remote || !self.voice.hears_sentences())) {
            return self.take_back(admission, line);
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if early && !idle {
            return; // The task that runs is no part of it, so it must not end with it.
        }
        // Closing an overlay can send voice-off before anything has run. Reply
        // exactly as an uninitialized voice session would, without starting one.
        // A running bridge must handle its own voice teardown and usage totals.
        if command["type"] == "set_live_voice"
            && command["on"] == false
            && idle
            && !self.running.lock().unwrap().as_ref().is_some_and(Running::is_up)
        {
            drop(admission);
            (self.sink)(
                r#"{"dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":""}"#
                    .to_owned(),
            );
            return;
        }
        let opening = turns_voice_on(&command);
        let replacing = idle && self.stale.swap(false, Ordering::SeqCst);
        // Replacing a stale worker clears pending voice state. It must
        // not make a Drive or Dry request during voice startup look silent.
        let was_live = replacing && self.deaf_voice();
        if replacing {
            self.replace(opening);
        }
        let route = idle && (opening || starts || kind == "follow_up");
        let picked = match kind {
            "drive" if route => self.drive.as_ref().map(|select| {
                let plain = remote
                    && command["dir"] == "command"
                    && ["early", "background", "steer"]
                        .iter()
                        .all(|key| command.get(*key).is_none_or(|v| v == false));
                let live = was_live || self.deaf_voice();
                select(DriveCall { plain, live }).map(Worker::Drive)
            }),
            "start" | "follow_up" if route && !remote && command["dir"] == "command" => {
                self.overlay.as_ref().map(|select| {
                    // A fresh start owns its mode. Only a follow-up can inherit
                    // a pending set_mode, exactly as when forwarding below.
                    let pending = admission.pending_mode.as_deref().filter(|_| kind == "follow_up");
                    select(&command, pending).map(|config| {
                        if crate::native_agent::background_drive::bar(&kind_of(&config))
                            || config.args.iter().any(|a| {
                                matches!(
                                    a.as_str(),
                                    "--local-preview"
                                        | "--local-visual"
                                        | "--local-dry"
                                        | "--local-act"
                                        | "--policy-image"
                                        | "--cloud-bar"
                                        | "--realtime-bar"
                                        | "--private-visual"
                                        | "--private-guide"
                                        | "--private-text"
                                )
                            })
                        {
                            Worker::UiLocal(config)
                        } else {
                            Worker::UiDemo(config)
                        }
                    })
                })
            }
            "start" if route && remote && command["dir"] == "command" => self
                .handoff
                .as_ref()
                .map(|select| select(&command).map(Worker::Handoff)),
            _ => None,
        };
        #[cfg(all(windows, feature = "native-runtime"))]
        let unavailable = match &picked {
            // Nothing else runs a new task here. No worker or conversation is
            // touched, and the request goes nowhere.
            // The whole sentence gets the reason.
            Some(Err(_)) if early => return self.take_back(admission, line),
            Some(Err(reason)) if starts => return self.refuse(admission, &command, reason),
            Some(Err(reason)) => Some(*reason),
            _ => None,
        };
        let mut worker = picked.and_then(Result::ok).unwrap_or(Worker::Process);
        // The selector sees only current voice state. A deferred restart
        // can clear a pending request just before selection. Never share an
        // admitted remote request with a different backend after that race.
        #[cfg(all(windows, feature = "native-runtime"))]
        let floor = if route { self.floor(&worker) } else { voice_slot::Floor::Free };
        #[cfg(all(windows, feature = "native-runtime"))]
        let talking = match &floor {
            voice_slot::Floor::Refuse(reason) => Some(*reason),
            _ => None,
        };
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let talking = silent_handoff(&worker).filter(|_| was_live || self.duplex.requested_or_active());
        if let Some(reason) = talking {
            // The bar can still show a refused text request. Its follow-up
            // must not give that text to the voice bridge.
            admission.text_seen |= worker.text_handoff();
            drop(admission);
            if let Some(task) = command["task"].as_str() {
                self.report(
                    serde_json::json!({"dir":"event","type":"failed","task":task,
                    "reason":reason,"detail":"nothing changed"})
                    .to_string(),
                );
            }
            return;
        }
        // A local transcript can use the text-only planner solely while
        // voice is idle. Recheck after selection, including the state lost
        // to a deferred restart. The prior dry task guard below still
        // prevents a recap from spilling into another worker. A build without
        // the bridge ends the conversation further down instead.
        #[cfg(all(windows, feature = "native-runtime"))]
        let carried = idle && kind == "follow_up" && !remote && self.carries(&worker, line, other.is_none());
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let carried = false;
        #[cfg(all(windows, feature = "native-runtime"))]
        let cloud_follow_up =
            idle && !carried && kind == "follow_up" && (admission.cloud_turn != CloudTurn::Other || worker.cloud_bar());
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let cloud_follow_up = false;
        #[cfg(not(all(windows, feature = "native-runtime")))]
        {
            let silent_bar = matches!(&worker, Worker::UiLocal(config)
                if crate::native_agent::supports_cloud(config) || crate::native_agent::background_drive::bar(config)
                    || crate::native_agent::private_bar::requested(config) || crate::native_agent::classic::requested(config));
            // The compatibility build keeps a new request made during voice on
            // the voice bridge. A follow-up to a text turn is refused below.
            #[cfg(all(windows, feature = "native-drive"))]
            let silent_bar = silent_bar
                || (kind == "start"
                    && matches!(TextTurn::of(&worker, command["mode"].as_str().unwrap_or("")), TextTurn::Bar(_)));
            if (worker.local_dry() || silent_bar) && (was_live || self.duplex.requested_or_active()) {
                worker = Worker::Process;
            }
        }
        // Local recap is a continuation of an eligible overlay request.
        // A fresh worker, different model, new task or an MCP task keeps
        // its existing routing. No data crosses from such a turn to this planner.
        if kind == "follow_up"
            && !carried
            && matches!(worker, Worker::UiLocal(_))
            && (command["task"].as_str().is_none()
                || other.is_some()
                || !self
                    .running
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|active| active.is_up() && active.worker == worker))
        {
            worker = Worker::Process;
        }
        // A recap can only return to the exact live local worker that owns
        // the prior turn. Its session independently verifies the done event
        // and both recap fields. Never fall through to a replacement worker.
        #[cfg(all(windows, feature = "native-runtime"))]
        if cloud_follow_up && (remote
            || admission.cloud_turn != CloudTurn::Bar
            || !admission.local_overlay
            || admission.stop_sent
            || !worker.cloud_bar()
            || admission.pending_mode.as_deref().and_then(cloud_mode)
                .is_none_or(|(_, background)| background && !worker.background_bar())
            || crate::mcp_native::parse_json(line.as_bytes()).is_none())
        {
            admission.pending_mode = None;
            drop(admission);
            if let Some(task) = command["task"].as_str() {
                self.report(
                    serde_json::json!({"dir":"event","type":"failed","task":task,
                    "reason":"Start a new request without the previous cloud turn.","detail":"nothing changed"})
                    .to_string(),
                );
            }
            return;
        }
        // Refuse before anything can be replaced or started. A follow-up that
        // passes goes to the worker that is up now, or fails. While a run is
        // active, only its own steering gets here and it needs no new turn.
        let text_follow_up = idle && text_follow_up && !carried;
        let live = cfg!(not(all(windows, feature = "native-runtime")))
            && (was_live || self.duplex.requested_or_active());
        if text_follow_up
            && (remote
                || live
                || !admission.continues_text(&command, line, &worker))
        {
            admission.pending_mode = None;
            drop(admission);
            if let Some(task) = command["task"].as_str() {
                self.report(
                    serde_json::json!({"dir":"event","type":"failed","task":task,
                    "reason":"Start a new request without the previous text task.","detail":"nothing changed"})
                    .to_string(),
                );
            }
            return;
        }
        // A stopped overlay can reappear under a new task id. A declined
        // request must never be handed to a process as follow-up context.
        if idle && kind == "follow_up" && admission.local_dry && !worker.local_dry() && !carried {
            admission.pending_mode = None;
            drop(admission);
            if let Some(task) = command["task"].as_str() {
                self.report(
                    serde_json::json!({"dir":"event","type":"failed","task":task,
                    "reason":"Start a new request without the previous dry run.","detail":"nothing changed"})
                    .to_string(),
                );
            }
            return;
        }
        if !remote && matches!(&worker, Worker::Drive(config) if {
            let config = kind_of(config);
            crate::native_agent::private_drive::requested(&config)
                || crate::native_agent::background_drive::requested(&config)
        }) {
            drop(admission);
            if let Some(task) = command["task"].as_str() {
                self.report(
                    serde_json::json!({"dir":"event","type":"failed","task":task,
                    "reason":"This Drive profile requires an admitted MCP task.","detail":"nothing changed"})
                    .to_string(),
                );
            }
            return;
        }
        // With a selector for its sender, a task never goes to a worker that
        // the selector did not name.
        #[cfg(all(windows, feature = "native-runtime"))]
        if route && worker == Worker::Process {
            let selects = match kind {
                "drive" => self.drive.is_some(),
                _ if remote => self.handoff.is_some(),
                _ => self.overlay.is_some(),
            };
            if selects && early {
                return self.take_back(admission, line);
            }
            if selects {
                return self.refuse(admission, &command, unavailable.unwrap_or(NOT_CONTINUED));
            }
        }
        // A script has nothing to get ready.
        #[cfg(all(windows, feature = "native-runtime"))]
        if early && !matches!(worker, Worker::UiLocal(_)) {
            return self.take_back(admission, line);
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if matches!(floor, voice_slot::Floor::End) {
            self.end_voice_for_task();
        }
        if route
            && self
                .running
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|r| r.worker != worker)
        {
            self.replace(opening);
        }
        let mode = if idle && (starts || kind == "follow_up") {
            #[cfg(all(windows, feature = "native-runtime"))]
            {
                admission.local_turn = admission.local_turn.wrapping_add(1);
                admission.cloud_turn = if !remote && worker.cloud_bar() { CloudTurn::Bar } else { CloudTurn::Other };
            }
            admission.task = command["task"].as_str().map(str::to_owned);
            admission.stop_sent = false;
            admission.drive = kind == "drive";
            admission.local_overlay = matches!(&worker, Worker::UiLocal(_));
            // Only an identical UiLocal worker can continue a Dry request.
            // A Handoff turn has no local recap owner.
            admission.local_dry = worker.local_dry() || worker.dry_handoff();
            let mode = admission.pending_mode.take().filter(|_| kind == "follow_up");
            admission.bind_text(&worker, &command, mode.as_deref());
            mode
        } else {
            None
        };
        let mut running = self.running.lock().unwrap();
        if !running.as_ref().is_some_and(Running::is_up) {
            // A control command belongs to the current task. It must never
            // boot a different worker after a failure or during idle setup.
            if !idle {
                drop(running);
                drop(admission);
                return self.fail("The agent stopped unexpectedly");
            }
            if !route && self.handoff.is_some() {
                return;
            }
        }
        // A script does the same in the background, and its session takes no
        // such flag, neither on a request nor on the mode before a follow-up.
        #[cfg(all(windows, feature = "native-runtime"))]
        let (shown, mode) = if matches!(worker, Worker::UiDemo(_)) {
            (without_background(line), mode.map(|mode| without_background(&mode).unwrap_or(mode)))
        } else {
            (None, mode)
        };
        #[cfg(all(windows, feature = "native-runtime"))]
        let line = shown.as_deref().unwrap_or(line);
        let isolated;
        let line = if remote
            && starts
            && (worker.visual_handoff()
                || worker.dry_handoff()
                || worker.text_handoff()
                || worker.hosted_handoff())
            && (command.get("notes").is_some() || command.get("front_app").is_some())
        {
            isolated = without_saved_context(line);
            // Invalid encodings retain the original line for rejection.
            isolated.as_deref().unwrap_or(line)
        } else if !idle && kind == "follow_up" && command["steer"] == true {
            isolated = running.as_ref().and_then(|active| active.worker.change(line));
            isolated.as_deref().unwrap_or(line)
        } else {
            line
        };
        #[cfg(all(windows, feature = "native-runtime"))]
        let first;
        #[cfg(all(windows, feature = "native-runtime"))]
        let line = if early {
            first = with_early(line);
            // Never half a sentence as a whole request.
            let Some(first) = first.as_deref() else {
                drop(running);
                return self.take_back(admission, line);
            };
            first
        } else {
            line
        };
        self.tracker.lock().unwrap().sent(line);
        drop(admission);
        // Only the bridge that heard a sentence's first words gets the rest of it.
        if command["early"] == true && !running.as_ref().is_some_and(Running::hears) {
            drop(running);
            return self.withdraw();
        }
        if idle && !cloud_follow_up && !text_follow_up && (route || self.handoff.is_none()) {
            if let Err(error) = self.ensure_running(&mut running, worker, || (self.invocation)()) {
                drop(running);
                if opening && self.duplex.stop() {
                    (self.sink)(VOICE_LOST.to_owned());
                }
                return self.fail(&format!("Couldn't start the agent: {error}"));
            }
        }
        if let Some(started) = running.as_mut() {
            started.listens |= opening;
            let send_mode = mode.as_deref().map_or(Ok(()), |mode| started.backend.send(mode));
            if let Err(error) = send_mode.and_then(|()| started.backend.send(line)) {
                drop(running);
                if opening && self.duplex.stop() {
                    (self.sink)(VOICE_LOST.to_owned());
                }
                self.fail(&format!("Couldn't reach the agent: {error}"));
            }
        }
    }

    /// Starts the bridge if none runs and `ready` accepts how, so that it is up before the first command. A failure
    /// is only logged: the next command tries again and reports it.
    pub fn start(&self, ready: impl FnOnce(&Invocation) -> bool) {
        if self.is_busy() {
            return;
        }
        // Finding the key may take seconds, so it is done before the lock that saving the settings waits for.
        let generation = self.generation.load(Ordering::SeqCst);
        let invocation = (self.invocation)();
        if !ready(&invocation) {
            return;
        }
        let _admission = self.admission.lock().unwrap();
        let mut running = self.running.lock().unwrap();
        if self.generation.load(Ordering::SeqCst) != generation || self.is_busy() {
            return; // started or replaced meanwhile: this invocation may have old settings
        }
        if let Err(error) = self.ensure_running(&mut running, Worker::Process, || invocation) {
            diagnostic!("Vayun: couldn't start the agent early: {error}");
        }
    }

    /// Whether a new worker, for another model or mode, can take over the
    /// bar's last conversation. The app kept it, the command only names it,
    /// and that worker asks before anything of it goes to its model. The
    /// worker that is up now has its own proof of the turn, if it had it.
    #[cfg(all(windows, feature = "native-runtime"))]
    fn carries(&self, worker: &Worker, line: &str, admitted: bool) -> bool {
        let running = self.running.lock().unwrap();
        let same = running.as_ref().is_some_and(|active| active.is_up() && active.worker == *worker);
        !(same && admitted)
            && matches!(worker, Worker::UiLocal(config)
                if crate::mcp_native::parse_json(line.as_bytes())
                    .is_some_and(|command| crate::native_agent::conversation::remembers(config, &command)))
    }

    fn ensure_running(
        &self,
        running: &mut Option<Running>,
        worker: Worker,
        invocation: impl FnOnce() -> Invocation,
    ) -> std::io::Result<()> {
        if !running.as_ref().is_some_and(Running::is_up) {
            *running = None;
            *running = Some(self.spawn(worker, invocation)?);
        }
        Ok(())
    }

    /// Gives a line to the bridge that runs now, if one does; starts none. For news the core alone has, such as
    /// Private mode being chosen while a task keeps the old bridge.
    pub fn tell_if_running(&self, line: &str) -> std::io::Result<()> {
        #[cfg(all(windows, feature = "native-runtime"))]
        self.tell_voice(line);
        let mut running = self.running.lock().unwrap();
        if let Some(started) = running.as_mut().filter(|r| r.is_up()) {
            return started.backend.send(line);
        }
        // A future bridge reads the saved settings at startup. A busy one must receive them now.
        if self.is_busy() {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }

    /// True while a task the bridge was given has not ended.
    pub fn is_busy(&self) -> bool {
        self.tracker.lock().unwrap().is_busy()
    }

    /// Revoke a native cloud task without dispatching a new command to a
    /// replacement worker. Take the same locks in the same order as dispatch.
    pub(crate) fn cancel_cloud(&self) {
        #[cfg(all(windows, feature = "native-runtime"))]
        self.cancel_realtime_voice();
        self.cancel_worker(Revoke::Cloud)
    }

    pub(crate) fn cancel_handoff(&self) {
        self.cancel_worker(Revoke::Handoff)
    }

    pub(crate) fn cancel_planner(&self) {
        self.cancel_worker(Revoke::Planners)
    }

    /// A scope change must also revoke the running Drive when the old
    /// profile required a child process. Never stop an unrelated task.
    pub(crate) fn cancel_drive(&self) {
        self.cancel_worker(Revoke::Drive)
    }

    fn cancel_worker(&self, scope: Revoke) {
        let drive = scope == Revoke::Drive;
        let failure = {
            let mut admission = self.admission.lock().unwrap();
            #[cfg(all(windows, feature = "native-runtime"))]
            if admission.cloud_turn == CloudTurn::Bar && matches!(scope, Revoke::Cloud | Revoke::Planners) {
                // This also covers changes while idle, including a quick
                // switch back to an identical profile before the next turn.
                admission.cloud_turn = CloudTurn::Revoked;
                admission.pending_mode = None;
            }
            // The same applies to a text-only bar turn, idle or running.
            // Only a new request can bind the restored profile again.
            if scope == Revoke::Planners && matches!(admission.text_turn, TextTurn::Bar(_)) {
                admission.text_turn = TextTurn::Revoked;
                admission.pending_mode = None;
            }
            let Some(task) = admission.task.as_deref() else { return };
            if admission.stop_sent || !self.is_busy() {
                return;
            }
            let mut running = self.running.lock().unwrap();
            let Some(active) = running.as_mut() else { return };
            let cloud_handoff =
                matches!(&active.worker, Worker::Handoff(config) if crate::native_agent::supports_cloud(&kind_of(config)));
            let cloud = cloud_handoff
                || matches!(&active.worker, Worker::UiLocal(config) if crate::native_agent::supports_cloud(&kind_of(config)));
            let remote = active.worker.visual_handoff()
                || active.worker.dry_handoff()
                || active.worker.text_handoff()
                || matches!(&active.worker, Worker::Handoff(config)
                    if crate::native_agent::supports_local(config) || config.args.iter().any(|arg| arg=="--local-preview"));
            let revoke = match scope {
                Revoke::Cloud => cloud,
                Revoke::Handoff => cloud_handoff || remote,
                Revoke::Planners => cloud || remote || matches!(&active.worker, Worker::UiLocal(_)),
                Revoke::Drive => true,
            };
            if drive != admission.drive || !revoke {
                return;
            }
            let mut tracker = self.tracker.lock().unwrap();
            if !tracker.is_busy() {
                return; // Finished while waiting for a concurrent start to deliver its command.
            }
            // Native send interrupts the current I/O token before a nonblocking
            // enqueue. Do not admit the next task until the worker confirms Stop.
            let stop = serde_json::json!({"dir":"command","type":"stop","task":task});
            if active.is_up() && active.backend.send(&stop.to_string()).is_ok() {
                admission.stop_sent = true;
                return;
            }
            // A full or disconnected queue cannot deliver a terminal event
            // reliably. Retire the worker and suppress late callbacks from it.
            self.generation.fetch_add(1, Ordering::SeqCst);
            *running = None;
            tracker.failure(if drive {
                "Drive could not confirm cancellation. Check the window before continuing."
            } else if cloud {
                "The cloud task could not confirm cancellation"
            } else {
                "The local planner could not confirm cancellation"
            })
        };
        if let Some(event) = failure {
            self.report(event);
        }
    }

    /// Ends the bridge so that the next task uses new settings, for example a new model.
    /// A task that is running is left to finish on the bridge it started on.
    pub fn restart(&self) {
        let _admission = self.admission.lock().unwrap();
        if self.is_busy() {
            self.stale.store(true, Ordering::SeqCst);
        } else {
            self.replace(false);
        }
    }

    fn replace(&self, opening: bool) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        // Keep a pending click for the new process. Never re-arm a request revoked by close or Private.
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let lost = if opening {
            self.duplex.stop_device()
        } else {
            self.duplex.stop()
        };
        // A conversation has its own slot and goes on with the next worker.
        #[cfg(all(windows, feature = "native-runtime"))]
        let (_, lost) = (opening, false);
        if lost {
            (self.sink)(VOICE_LOST.to_owned());
        }
        self.stale.store(false, Ordering::SeqCst);
        #[cfg(all(windows, feature = "native-runtime"))]
        self.voice.seat.lock().unwrap().no_worker();
        *self.running.lock().unwrap() = None;
    }

    /// What the Agent itself says of a task goes where the worker's lines go.
    fn report(&self, event: String) {
        #[cfg(all(windows, feature = "native-runtime"))]
        {
            crate::native_agent::conversation::lost(&event);
            self.voice.tee(true)(&event);
        }
        (self.sink)(event);
    }

    /// Ends a request that no worker took. Nothing was started or sent.
    #[cfg(all(windows, feature = "native-runtime"))]
    fn refuse(&self, mut admission: std::sync::MutexGuard<'_, Admission>, command: &serde_json::Value, reason: &str) {
        admission.pending_mode = None;
        drop(admission);
        if let Some(task) = command["task"].as_str() {
            self.report(
                serde_json::json!({"dir":"event","type":"failed","task":task,
                "reason":reason,"detail":"nothing changed"})
                .to_string(),
            );
        }
    }

    /// Ends a request on the first words of a sentence, which nobody took. The
    /// overlay goes back to its prompt, and voice sends the whole of it later.
    #[cfg(all(windows, feature = "native-runtime"))]
    fn take_back(&self, mut admission: std::sync::MutexGuard<'_, Admission>, line: &str) {
        admission.pending_mode = None;
        self.tracker.lock().unwrap().sent(line);
        drop(admission);
        self.withdraw();
    }

    fn fail(&self, reason: &str) {
        let failure = self.tracker.lock().unwrap().failure(reason);
        if let Some(event) = failure {
            self.report(event);
        }
    }

    fn withdraw(&self) {
        let withdrawal = self.tracker.lock().unwrap().withdrawal();
        if let Some(event) = withdrawal {
            self.report(event);
        }
    }

    /// Voice that is on or starting and cannot hear "stop" for a task.
    fn deaf_voice(&self) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.voice.controls_tasks() {
            return false;
        }
        self.duplex.requested_or_active()
    }

    /// The conversation gets the worker before the worker gets its first line,
    /// so no task can begin unseen.
    fn seated(&self, backend: crate::native_agent::Backend) -> Box<dyn AgentBackend> {
        #[cfg(all(windows, feature = "native-runtime"))]
        self.voice.seat.lock().unwrap().worker(backend.control());
        Box::new(backend)
    }

    fn spawn(&self, worker: Worker, process: impl FnOnce() -> Invocation) -> std::io::Result<Running> {
        let fallback;
        let invocation = match &worker {
            Worker::Process => {
                fallback = process();
                &fallback
            }
            Worker::Drive(config) | Worker::Handoff(config) | Worker::UiDemo(config) | Worker::UiLocal(config) => {
                config
            }
        };
        let alive = Arc::new(AtomicBool::new(true));
        let mine = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let current = self.generation.clone();
        let (sink, tracker) = (self.sink.clone(), self.tracker.clone());
        // The microphone writes to the bridge that opened it. Without the
        // bridge only the voice slot has one.
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let running = Arc::downgrade(&self.running);
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let generation = current.clone();
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let write: crate::voice::duplex::SendLine = Arc::new(move |line| {
            if let Some(running) = running.upgrade() {
                let mut slot = running.lock().unwrap();
                if generation.load(Ordering::Acquire) == mine {
                    if let Some(child) = slot.as_mut().filter(|r| r.alive.load(Ordering::Acquire)) {
                        let _ = child.backend.send(line);
                    }
                }
            }
        });
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let duplex = self.duplex.clone();
        #[cfg(all(windows, feature = "native-runtime"))]
        let tee = self.voice.tee(false);
        let on_line = move |line: String| {
            if current.load(Ordering::SeqCst) == mine {
                #[cfg(not(all(windows, feature = "native-runtime")))]
                if duplex.receive_current(&line, write.clone(), &|| current.load(Ordering::SeqCst) == mine) {
                    return;
                }
                #[cfg(all(windows, feature = "native-runtime"))]
                if voice_slot::is_audio(&line) {
                    return; // Neither the conversation's microphone nor its speaker.
                }
                {
                    let mut tracker = tracker.lock().unwrap();
                    if current.load(Ordering::SeqCst) != mine {
                        return; // Retired while waiting for cancellation to release the tracker.
                    }
                    tracker.received(&line);
                }
                #[cfg(all(windows, feature = "native-runtime"))]
                tee(&line);
                sink(line);
            }
        };
        let (sink, tracker, flag) = (self.sink.clone(), self.tracker.clone(), alive.clone());
        let current = self.generation.clone();
        let hook = self.exit_hook.clone();
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let duplex = self.duplex.clone();
        #[cfg(all(windows, feature = "native-runtime"))]
        let tee = self.voice.tee(false);
        let on_exit = move || {
            flag.store(false, Ordering::SeqCst);
            if current.load(Ordering::SeqCst) != mine {
                return;
            }
            #[cfg(not(all(windows, feature = "native-runtime")))]
            if duplex.stop() {
                sink(VOICE_LOST.to_owned());
            }
            let failure = {
                let mut tracker = tracker.lock().unwrap();
                if current.load(Ordering::SeqCst) != mine {
                    return;
                }
                tracker.failure("The agent stopped unexpectedly")
            };
            if let Some(event) = failure {
                #[cfg(all(windows, feature = "native-runtime"))]
                {
                    crate::native_agent::conversation::lost(&event);
                    tee(&event);
                }
                sink(event);
            }
            let hook = hook.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook();
            }
        };
        // A conversation has its own slot and never runs as a task's worker.
        #[cfg(all(windows, feature = "native-runtime"))]
        if crate::native_voice::bar::selected(invocation) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let plain = kind_of(invocation);
        let backend: Box<dyn AgentBackend> = if text_turn::requested(invocation) {
            // Check the origin, profile and voice again at the last moment.
            // No other origin can use this marker, and none falls back.
            if !worker.text_handoff()
                || !crate::native_agent::text_handoff_profile(&plain)
                || self.deaf_voice()
            {
                return Err(std::io::ErrorKind::PermissionDenied.into());
            }
            self.seated(crate::native_agent::Backend::start_text_handoff(
                invocation, on_line, on_exit,
            )?)
        } else if crate::native_agent::handoff_plan_requested(invocation)
            || crate::native_agent::background_drive::handoff(&plain)
        {
            if !(worker.checked_handoff() || worker.background_handoff()) || self.deaf_voice() {
                return Err(std::io::ErrorKind::PermissionDenied.into());
            }
            self.seated(crate::native_agent::Backend::start_visual_handoff(
                invocation, on_line, on_exit,
            )?)
        } else if worker.dry_handoff() {
            self.seated(crate::native_agent::Backend::start_dry_handoff(
                invocation, on_line, on_exit,
            )?)
        } else if crate::native_agent::selected(invocation) {
            let captures = if matches!(worker, Worker::Drive(_))
                && !invocation
                    .args
                    .iter()
                    .any(|arg| arg == "--fake" || arg == "--demo-drive")
            {
                self.captures.clone()
            } else {
                None
            };
            self.seated(crate::native_agent::Backend::start_scoped(
                invocation,
                on_line,
                on_exit,
                captures,
                matches!(worker, Worker::UiLocal(_)).then(|| self.note_policy.clone()),
            )?)
        } else {
            #[cfg(not(all(windows, feature = "native-runtime")))]
            {
                Box::new(ProcessBackend::spawn(invocation, on_line, on_exit)?)
            }
            #[cfg(all(windows, feature = "native-runtime"))]
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "This Windows build has no external task worker.",
                ));
            }
        };
        Ok(Running {
            backend,
            worker,
            alive,
            listens: false,
        })
    }
}

/// Windows releases and native-only development builds stay in their own folder.
/// A missing installation should point to the missing runtime, not a different interpreter.
pub fn bridge_dir(resources: Option<PathBuf>) -> PathBuf {
    // A packaged native worker loads code only from the packaged directory.
    #[cfg(not(all(windows, feature = "native-runtime")))]
    if let Ok(dir) = std::env::var("VAYUN_BRIDGE_DIR") {
        return PathBuf::from(dir);
    }
    let bundled = resources.map(|dir| without_verbatim_prefix(dir).join("bridge"));
    #[cfg(all(windows, any(not(debug_assertions), feature = "native-runtime")))]
    {
        bundled.unwrap_or_else(|| {
            let exe = std::env::current_exe().expect("the path of the running Windows application");
            without_verbatim_prefix(exe).with_file_name("bridge")
        })
    }
    #[cfg(any(not(windows), all(debug_assertions, not(feature = "native-runtime"))))]
    match bundled {
        Some(dir) if dir.join("runtime").is_dir() => dir,
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("bridge"),
    }
}

/// The path without Windows' `\\?\` prefix, which the app's resource folder comes with (Tauri canonicalizes the
/// executable's path). Every program the bridge starts inherits that prefix through the runtime's own path, and the
/// computer-use driver, a .NET Framework program, cannot start from such a path ("Illegal characters in path"). Kept
/// when the plain form would not be a path Windows reads as the same file: not a drive or a share, or MAX_PATH or
/// longer.
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    const MAX_PATH: usize = 260;
    let Some(text) = path.to_str() else { return path };
    let plain = match text.strip_prefix(r"\\?\") {
        Some(rest) if matches!(rest.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic()) => {
            rest.to_string()
        }
        // The first four bytes are ASCII, so `rest[4..]` starts on a character.
        Some(rest) if rest.len() > 4 && rest.as_bytes()[..4].eq_ignore_ascii_case(b"UNC\\") => {
            format!(r"\\{}", &rest[4..])
        }
        _ => return path,
    };
    if plain.len() >= MAX_PATH {
        return path;
    }
    PathBuf::from(plain)
}

#[cfg(test)]
mod bridge_dir_tests {
    use super::*;

    #[cfg(any(not(windows), all(debug_assertions, not(feature = "native-runtime"))))]
    fn checkout_bridge() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("bridge")
    }

    #[test]
    fn an_app_with_a_bundled_runtime_uses_it_even_beside_a_checkout() {
        let resources = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(resources.path().join("bridge").join("runtime")).unwrap();
        assert_eq!(
            bridge_dir(Some(resources.path().to_path_buf())),
            resources.path().join("bridge")
        );
    }

    #[test]
    fn the_resource_folder_loses_the_verbatim_prefix_the_driver_cannot_start_from() {
        let plain = |text: &str| without_verbatim_prefix(PathBuf::from(text));
        assert_eq!(
            plain(r"\\?\C:\Users\me\AppData\Local\Vayun"),
            PathBuf::from(r"C:\Users\me\AppData\Local\Vayun")
        );
        assert_eq!(
            plain(r"\\?\UNC\server\share\Vayun"),
            PathBuf::from(r"\\server\share\Vayun")
        );
        // Paths without the prefix, and prefixed ones with no plain equivalent, stay as they are.
        for kept in [
            r"C:\Program Files\Vayun",
            "/Applications/Vayun.app/Contents/Resources",
            r"\\?\Volume{0b1c2d3e-0000-0000-0000-100000000000}\Vayun",
        ] {
            assert_eq!(plain(kept), PathBuf::from(kept));
        }
        let long = format!(r"\\?\C:\{}", "a".repeat(260));
        assert_eq!(plain(&long), PathBuf::from(&long));
    }

    #[cfg(windows)]
    #[test]
    fn a_canonicalized_resource_folder_gives_a_bridge_without_the_prefix() {
        let resources = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(resources.path().join("bridge").join("runtime")).unwrap();
        let canonical = std::fs::canonicalize(resources.path()).unwrap();
        assert!(canonical.to_str().unwrap().starts_with(r"\\?\"));
        assert!(!bridge_dir(Some(canonical)).to_str().unwrap().starts_with(r"\\?\"));
    }

    #[cfg(any(not(windows), all(debug_assertions, not(feature = "native-runtime"))))]
    #[test]
    fn an_app_without_a_bundled_runtime_uses_the_checkout() {
        let resources = tempfile::tempdir().unwrap();
        assert_eq!(bridge_dir(Some(resources.path().to_path_buf())), checkout_bridge());
        assert_eq!(bridge_dir(None), checkout_bridge());
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn native_runtime_never_selects_the_checkout_when_resources_are_missing_or_incomplete() {
        let resources = tempfile::tempdir().unwrap();
        let root = resources.path();
        let package = root.join("bridge");
        assert_eq!(bridge_dir(Some(root.to_owned())), package);
        std::fs::create_dir_all(package.join(".venv")).unwrap();
        std::fs::write(package.join("windows-driver"), b"broken").unwrap();
        assert_eq!(bridge_dir(Some(root.to_owned())), package);
        let exe = without_verbatim_prefix(std::env::current_exe().unwrap());
        assert_eq!(bridge_dir(None), exe.with_file_name("bridge"));
    }

    #[cfg(all(windows, not(debug_assertions)))]
    #[test]
    fn a_windows_release_without_a_runtime_stays_in_its_own_folder() {
        let resources = tempfile::tempdir().unwrap();
        assert_eq!(
            bridge_dir(Some(resources.path().to_owned())),
            resources.path().join("bridge")
        );
        let exe = without_verbatim_prefix(std::env::current_exe().unwrap());
        assert_eq!(bridge_dir(None), exe.with_file_name("bridge"));
    }
}

#[test]
fn a_live_update_never_starts_a_bridge_or_succeeds_for_an_unreachable_task() {
    let agent = Agent::new(
        || panic!("unexpected startup"),
        Arc::new(|_| panic!("unexpected event")),
    );
    agent.tell_if_running("{}").unwrap();
    agent
        .tracker
        .lock()
        .unwrap()
        .sent(r#"{"dir":"command","type":"drive","task":"t1"}"#);
    let error = agent.tell_if_running("{}").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    assert!(agent.is_busy());
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod handoff_tests {
    #[cfg(all(windows, feature = "native-runtime"))]
    mod changes;
    #[cfg(all(windows, feature = "native-drive"))]
    mod text;

    use super::*;
    use serde_json::{json, Value};
    use std::sync::mpsc;
    use std::time::Duration;

    fn demo() -> Invocation {
        crate::native_agent::invocation(
            std::path::Path::new("absent-test-runtime"),
            &crate::settings::Settings::default(),
            true,
            false,
        )
    }

    fn test_agent(fallback: impl Fn() -> Invocation + Send + Sync + 'static) -> (Agent, mpsc::Receiver<Value>) {
        let (tx, rx) = mpsc::channel();
        let sink = Arc::new(move |line: String| {
            let _ = tx.send(serde_json::from_str(&line).unwrap());
        });
        (Agent::new(fallback, sink), rx)
    }

    fn start(task: &str) -> String {
        json!({"dir":"command","type":"start","task":task,"mode":"dry","text":"Demo"}).to_string()
    }

    fn expect(rx: &mpsc::Receiver<Value>, task: &str, kind: &str) {
        loop {
            let event = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(event["task"], task);
            if event["type"] == kind {
                return;
            }
            assert!(matches!(event["type"].as_str(), Some("thinking" | "step")));
        }
    }

    // Install a bounded in-memory mailbox directly. Even a routing regression
    // must not start a planner, inspect a credential or reach a desktop here.
    struct Mailbox(mpsc::SyncSender<Value>);

    impl AgentBackend for Mailbox {
        fn send(&mut self, line: &str) -> std::io::Result<()> {
            self.0
                .try_send(serde_json::from_str(line).unwrap())
                .map_err(|_| std::io::ErrorKind::BrokenPipe.into())
        }
    }

    fn cloud() -> Invocation {
        Invocation {
            program: Default::default(),
            args: vec!["--native-agent".into(), "--cloud-handoff".into()],
            cwd: "absent-test-runtime".into(),
            env: vec![
                ("VAYUN_PROVIDER".into(), "openai".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        }
    }

    fn active(agent: &Agent, worker: Worker, capacity: usize) -> mpsc::Receiver<Value> {
        let (tx, rx) = mpsc::sync_channel(capacity);
        *agent.running.lock().unwrap() = Some(Running {
            backend: Box::new(Mailbox(tx)),
            worker,
            alive: Arc::new(AtomicBool::new(true)),
            listens: false,
        });
        agent.admission.lock().unwrap().task = Some("current".into());
        agent.tracker.lock().unwrap().sent(&start("current"));
        rx
    }

    #[cfg(all(windows, feature = "native-runtime", target_arch = "x86_64"))]
    #[test]
    fn voice_needs_a_local_pending_switch_and_never_accepts_remote_or_task_input() {
        use crate::native_voice::bar;
        let mut settings = crate::settings::Settings::default();
        settings.model.provider = "ollama".into();
        settings.voice_source = Some(crate::settings::VoiceSource::OpenAi);
        let select = move |cmd: &Value, _: Option<&str>| {
            bar::select(std::path::Path::new("absent-test-runtime"), &settings, cmd, false)
        };
        let on = bar::Provider::OpenAi.opening(false);
        let config = select(&serde_json::from_str(on).unwrap(), None).unwrap();
        let (agent, events) = test_agent(|| panic!("voice cannot use a process"));
        let mut agent = agent.with_overlay(select);
        let (opened, talks) = mpsc::channel();
        let opened = Mutex::new(opened);
        agent.voice.open = Box::new(move |provider, picked, _, _| {
            assert!(provider == bar::Provider::OpenAi && picked.args == config.args);
            let (tx, rx) = mpsc::sync_channel(3);
            opened.lock().unwrap().send(rx).unwrap();
            Ok(voice_slot::Opened { backend: Box::new(Mailbox(tx)), controls_tasks: false, feed: None })
        });
        agent.send(on);
        agent.duplex.request();
        agent.send_remote(on);
        agent.duplex.request();
        agent.send(r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai","task":"wrong"}"#);
        assert!(!agent.duplex.requested_or_active() && talks.try_recv().is_err());
        assert_eq!(events.try_iter().filter(|e| e["type"] == "live_voice" && e["on"] == false).count(), 3);
        agent.duplex.request();
        agent.send(on);
        let rx = talks.try_recv().unwrap();
        assert_eq!(rx.try_recv().unwrap(), serde_json::from_str::<Value>(on).unwrap());
        assert!(!agent.is_busy() && agent.running.lock().unwrap().is_none());
        agent.duplex.stop();
        agent.send(r#"{"dir":"command","type":"set_live_voice","on":false,"why":"switch"}"#);
        assert_eq!(rx.try_recv().unwrap()["on"], false);
        assert!(events.try_recv().is_err());
        agent.cancel_cloud();
        assert!(!agent.voice.is_up());
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn cloud_revocation_only_stops_the_active_cloud_task() {
        let (agent, events) = test_agent(|| panic!("unexpected worker launch"));
        agent.cancel_cloud();
        for worker in [Worker::Process, Worker::Drive(cloud()), Worker::Handoff(demo())] {
            let commands = active(&agent, worker, 1);
            agent.cancel_cloud();
            assert!(agent.is_busy());
            assert_eq!(commands.try_recv(), Err(mpsc::TryRecvError::Empty));
        }
        let commands = active(&agent, Worker::Handoff(cloud()), 1);
        agent.cancel_cloud();
        agent.cancel_cloud(); // Two settings can revoke the same approval.
        assert_eq!(
            commands.try_recv().unwrap(),
            json!({"dir":"command","type":"stop","task":"current"})
        );
        assert!(agent.is_busy()); // Keep admission closed until the worker acknowledges Stop.
        agent
            .tracker
            .lock()
            .unwrap()
            .received(r#"{"type":"stopped","task":"current"}"#);
        agent.cancel_cloud();
        assert_eq!(commands.try_recv(), Err(mpsc::TryRecvError::Empty));
        assert!(events.try_recv().is_err());
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn cloud_recap_stays_on_the_admitted_bar_mailbox_and_never_restarts_it() {
        const ACT: &str = r#"{"dir":"command","type":"set_mode","mode":"act"}"#;
        let mut config = cloud();
        config.args[1] = "--cloud-bar".into();
        let selected = config.clone();
        let (agent, events) = test_agent(|| panic!("no process fallback"));
        let agent = agent.with_handoff(|_| None).with_overlay(move |cmd, _| {
            let mut worker = selected.clone();
            if cmd["text"] == "switch" {
                worker.env[1].1 = "another-model".into();
            }
            Some(worker)
        });
        let commands = active(&agent, Worker::UiLocal(config), 4);
        let ended = || agent.tracker.lock().unwrap().received(r#"{"type":"done","task":"current"}"#);
        let first = json!({"dir":"command","type":"start","mode":"act","task":"current",
            "text":"Read Notes","ui":["confirm_picture"]});
        let recap = json!({"dir":"command","type":"follow_up","task":"current","text":"What next?",
            "previous_request":"Read Notes","previous_summary":"Ready","ui":["confirm_picture"]});
        let follow = recap.to_string();
        ended();
        // Even an identical running configuration is insufficient without
        // the originating local request.
        agent.send(ACT);
        agent.send(&follow);
        expect(&events, "current", "failed");
        agent.send(&first.to_string());
        assert_eq!(commands.try_recv().unwrap(), first);
        let mut steer = recap.clone();
        steer["steer"] = json!(true);
        agent.send(&steer.to_string());
        assert_eq!(events.try_recv().unwrap()["state"], "not_taken");
        assert!(agent.is_busy() && commands.try_recv().is_err());
        // The bar may change its own running turn. Nobody else may.
        let change = json!({"dir":"command","type":"follow_up","task":"current","text":"Read Mail",
            "steer":true,"ui":["confirm_picture"]});
        agent.send_remote(&change.to_string());
        assert_eq!(events.try_recv().unwrap()["state"], "not_taken");
        agent.send(&change.to_string());
        assert_eq!(commands.try_recv().unwrap(), change);
        assert!(events.try_recv().is_err());
        ended();
        for mode in [
            r#"{"dir":"command","type":"set_mode","mode":"act","extra":true}"#,
            r#"{"dir":"command","type":"set_mode","mode":"act","background":true}"#,
            r#"{"dir":"command","type":"set_mode","mode":"guide","mode":"act"}"#,
        ] {
            agent.send(mode);
            agent.send(&follow);
            expect(&events, "current", "failed");
        }
        agent.send_remote(ACT);
        agent.send(&follow);
        expect(&events, "current", "failed");
        agent.send(ACT);
        agent.send_remote(&follow);
        expect(&events, "current", "failed");
        agent.send(ACT);
        agent.send(&steer.to_string());
        assert_eq!(events.try_recv().unwrap()["state"], "not_taken");
        agent.send(&follow);
        expect(&events, "current", "failed");
        for (key, value) in [("task", "other"), ("text", "switch")] {
            let mut other = recap.clone();
            other[key] = json!(value);
            agent.send(ACT);
            agent.send(&other.to_string());
            expect(&events, other["task"].as_str().unwrap(), "failed");
        }
        assert!(!agent.is_busy() && commands.try_recv().is_err());
        agent.send(ACT);
        agent.send(&follow);
        assert_eq!(commands.try_recv().unwrap()["type"], "set_mode");
        assert_eq!(commands.try_recv().unwrap(), recap);
        ended();
        agent.send(&follow);
        expect(&events, "current", "failed");
        agent.cancel_planner();
        agent.send(ACT);
        agent.send(&follow);
        expect(&events, "current", "failed");
        assert!(!agent.is_busy() && commands.try_recv().is_err());
        agent.restart();
        agent.send(ACT);
        agent.send(&follow);
        expect(&events, "current", "failed");
        assert!(agent.running.lock().unwrap().is_none());
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn cloud_bar_owns_only_its_own_revocation() {
        let (agent, _) = test_agent(|| panic!("unexpected worker launch"));
        let mut launch = cloud();
        launch.args[1] = "--cloud-bar".into();
        let commands = active(&agent, Worker::UiLocal(launch), 1);
        agent.cancel_handoff();
        assert_eq!(commands.try_recv(), Err(mpsc::TryRecvError::Empty));
        agent.cancel_cloud();
        agent.cancel_cloud();
        assert_eq!(commands.try_recv().unwrap(), json!({"dir":"command","type":"stop","task":"current"}));
        assert_eq!(commands.try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn a_picked_app_or_a_window_profile_does_not_hide_what_kind_of_worker_it_is() {
        use crate::native_agent::{background_drive, hosted, private_bar};
        let hosted = |marker: &str, profile: Option<&'static str>| {
            let mut launch = cloud();
            launch.args[1] = marker.into();
            match profile {
                Some(profile) => hosted::in_background(launch, profile).unwrap(),
                None => launch,
            }
        };
        let local = |flag: &str| {
            let mut launch = hosted("--cloud-bar", None);
            launch.args[1] = flag.into();
            launch.env[0].1 = "ollama".into();
            launch
        };
        for (launch, background, runs_here) in [
            (hosted("--cloud-bar", None), false, false),
            (hosted("--cloud-bar", Some(background_drive::MULTI_EDITOR_BAR)), true, false),
            (local(background_drive::MULTI_EDITOR_BAR), true, true),
        ] {
            for config in [private_bar::confine(launch.clone(), "Notes").unwrap(), launch] {
                let worker = Worker::UiLocal(config);
                assert_eq!((worker.background_bar(), worker.cloud_bar()), (background, !runs_here));
                let (agent, _) = test_agent(|| panic!("unexpected worker launch"));
                let commands = active(&agent, worker, 1);
                agent.cancel_cloud();
                assert_eq!(commands.try_recv().is_ok(), !runs_here, "a key was replaced");
                agent.cancel_planner();
                assert_eq!(commands.try_recv().is_ok(), runs_here, "the app or the model changed");
            }
        }
        for (launch, background, runs_here) in [
            (hosted("--cloud-handoff", None), false, false),
            (hosted("--cloud-handoff", Some(background_drive::HANDOFF)), true, false),
            (local(background_drive::HANDOFF), true, true),
        ] {
            for config in [private_bar::confine(launch.clone(), "Notes").unwrap(), launch] {
                let worker = Worker::Handoff(config);
                assert_eq!((worker.background_handoff(), worker.hosted_handoff()), (background, !runs_here));
                assert!(runs_here || !worker.visual_handoff());
                let (agent, _) = test_agent(|| panic!("unexpected worker launch"));
                let commands = active(&agent, worker, 1);
                agent.cancel_handoff();
                assert_eq!(commands.try_recv().unwrap()["type"], "stop");
            }
        }
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn only_the_bars_own_act_mode_can_name_the_background() {
        let read = |fields: &str| cloud_mode(&format!(r#"{{"dir":"command","type":"set_mode",{fields}}}"#));
        assert_eq!(read(r#""mode":"act""#), Some(("act", false)));
        assert_eq!(read(r#""mode":"guide","background":false"#), Some(("guide", false)));
        assert_eq!(read(r#""mode":"act","background":true"#), Some(("act", true)));
        for other in [
            r#""mode":"guide","background":true"#,
            r#""mode":"dry","background":true"#,
            r#""mode":"act","background":"yes""#,
            r#""mode":"act","background":true,"extra":1"#,
            r#""mode":"act","extra":true"#,
        ] {
            assert_eq!(read(other), None, "{other}");
        }
    }

    #[test]
    fn cloud_revocation_retires_an_unreachable_worker_and_reports_failure_once() {
        for disconnected in [false, true] {
            let (agent, events) = test_agent(|| panic!("unexpected worker launch"));
            let commands = active(&agent, Worker::Handoff(cloud()), 0);
            if disconnected {
                drop(commands);
            }
            agent.cancel_cloud();
            agent.cancel_cloud();
            assert!(!agent.is_busy());
            assert!(agent.running.lock().unwrap().is_none());
            let failed = events.try_recv().unwrap();
            assert_eq!(failed["type"], "failed");
            assert_eq!(failed["task"], "current");
            assert!(events.try_recv().is_err());
        }
    }

    #[test]
    fn overlay_preview_asks_before_connecting_and_cancels_without_a_fallback() {
        let (agent, rx) = test_agent(|| panic!("unexpected worker startup"));
        let agent = agent
            .with_overlay(|request, pending| {
                assert_eq!(request["type"], "start");
                assert_eq!(pending, None, "deferred modes apply only to follow-ups");
                Some(Invocation {
                    program: Default::default(),
                    args: vec!["--native-agent".into(), "--local-preview".into()],
                    cwd: "absent-test-runtime".into(),
                    env: vec![
                        ("VAYUN_PROVIDER".into(), "ollama".into()),
                        ("VAYUN_MODEL".into(), "offline-check".into()),
                    ],
                })
            })
            .with_handoff(|_| Some(demo()));
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"dry"}"#);
        agent.send(&start("local-preview"));
        expect(&rx, "local-preview", "confirm");
        assert!(matches!(
            agent.running.lock().unwrap().as_ref().unwrap().worker,
            Worker::UiLocal(_)
        ));
        agent.cancel_cloud();
        assert!(agent.is_busy());
        agent.cancel_planner();
        agent.cancel_planner();
        expect(&rx, "local-preview", "stopped");
        assert!(!agent.is_busy());
        agent.send_remote(&start("remote"));
        expect(&rx, "remote", "done");
        assert!(matches!(
            agent.running.lock().unwrap().as_ref().unwrap().worker,
            Worker::Handoff(_)
        ));
    }

    #[test]
    fn visual_bar_start_waits_for_consent_and_revokes_without_a_process() {
        let (agent, rx) = test_agent(|| panic!("unexpected worker startup"));
        let agent = agent.with_handoff(|_| Some(demo())).with_overlay(|request, mode| {
            assert!(crate::native_agent::visual_start(request));
            assert!(mode.is_none());
            Some(Invocation {
                program: Default::default(),
                args: vec!["--native-agent".into(), "--local-visual".into()],
                cwd: "absent-test-runtime".into(),
                env: vec![
                    ("VAYUN_PROVIDER".into(), "ollama".into()),
                    ("VAYUN_MODEL".into(), "offline-check".into()),
                ],
            })
        });
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"dry"}"#);
        agent.send(r#"{"dir":"command","type":"start","task":"bar","mode":"act","text":"Read Notes","ui":["confirm_picture"]}"#);
        expect(&rx, "bar", "thinking");
        let prompt = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(prompt["task"], "bar");
        assert_eq!(prompt["type"], "confirm");
        assert!(!prompt["question"].as_str().unwrap().contains("MCP client"));
        assert!(matches!(
            agent.running.lock().unwrap().as_ref().unwrap().worker,
            Worker::UiLocal(_)
        ));
        agent.cancel_planner();
        expect(&rx, "bar", "stopped");
        assert!(!agent.is_busy());
        agent.send_remote(&start("other"));
        expect(&rx, "other", "done");
    }

    #[test]
    fn only_an_admitted_private_drive_can_start_and_revocation_stops_it_once() {
        let (agent, rx) = test_agent(|| panic!("unexpected child process"));
        let agent = agent.with_drive(|_| {
            Some(crate::native_agent::private_drive::launch(
                std::path::Path::new("absent"),
                "Notes",
            ))
        });
        let start = r#"{"dir":"command","type":"drive","task":"p","mode":"dry","text":"Check Notes"}"#;
        agent.send(start);
        expect(&rx, "p", "failed");
        assert!(!agent.is_busy());
        agent.send_remote(start);
        expect(&rx, "p", "thinking");
        agent.cancel_planner();
        assert!(agent.is_busy());
        agent.cancel_drive();
        agent.cancel_drive();
        expect(&rx, "p", "stopped");
        assert!(!agent.is_busy());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn saved_notes_cannot_disrupt_demo_or_attach_to_native_handoff() {
        let (agent, rx) = test_agent(|| panic!("unexpected bridge"));
        let agent = agent
            .with_handoff(|_| Some(demo()))
            .with_overlay(|_, _| Some(demo()))
            .with_note_policy(|_| panic!("non-local worker tried to authorize app notes"));
        let mut notes = crate::notes::AppNotes::default();
        notes.add("Mail", "Synthetic preference").unwrap();
        let local = crate::notes::with_notes(&start("sample"), &notes, Some("Mail"));
        agent.send(&local);
        expect(&rx, "sample", "done");
        let remote = crate::notes::with_notes(&start("external"), &notes, None);
        agent.send_remote(&remote);
        expect(&rx, "external", "done");
    }

    fn handoff_visual() -> Invocation {
        Invocation {
            program: Default::default(),
            cwd: "absent-test-runtime".into(),
            args: vec!["--native-agent".into(), "--local-visual".into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        }
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn checked_visual_handoff_rejects_voice_and_keeps_its_own_local_approval() {
        let mut launch = handoff_visual();
        launch.args.push(crate::native_agent::HANDOFF_PLAN.into());
        assert!(Worker::Handoff(launch.clone()).checked_handoff());
        assert!(!Worker::Drive(launch.clone()).checked_handoff());
        assert!(!Worker::UiLocal(launch.clone()).checked_handoff());
        check_visual_worker(launch, false);
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn background_handoff_is_silent_and_revoked_on_either_settings_change() {
        use crate::native_agent::background_drive::{HANDOFF, HANDOFF_EDITOR};
        for flag in [HANDOFF, HANDOFF_EDITOR] {
            let mut launch = handoff_visual();
            launch.args[1] = flag.into();
            assert!(Worker::Handoff(launch.clone()).background_handoff());
            assert!(!Worker::Drive(launch.clone()).background_handoff());
            assert!(!Worker::UiLocal(launch.clone()).background_handoff());
            check_visual_worker(launch, flag == HANDOFF_EDITOR);
        }
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    fn check_visual_worker(launch: Invocation, cancel_planner: bool) {
        let background = crate::native_agent::background_drive::handoff(&launch);
        let (agent, rx) = test_agent(|| panic!("unexpected process"));
        let agent = agent
            .with_handoff(move |_| Some(launch.clone()))
            .with_overlay(|_, _| panic!("Handoff cannot inherit the local bar"))
            .with_note_policy(|_| panic!("Handoff cannot read saved notes"))
            .with_capture_source(Arc::new(|_, _| panic!("Handoff cannot stream")));
        let start = json!({"dir":"command","type":"start","task":"remote","mode":"act",
            "text":"Read Mail","ui":["confirm_picture"],"front_app":"Mail","notes":{"Mail":["private"]}});
        for stale in [false, true] {
            agent.stale.store(stale, Ordering::SeqCst);
            agent.duplex.request();
            agent.send_remote(&start.to_string());
            let denied = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            // Another program's request leaves the person's conversation alone.
            assert!(agent.duplex.requested_or_active());
            assert_eq!(denied["type"], "failed");
            assert!(denied["reason"].as_str().unwrap().contains("voice"));
            assert!(agent.running.lock().unwrap().is_none());
            agent.duplex.stop();
        }
        agent.send_remote(&start.to_string());
        expect(&rx, "remote", "thinking");
        let ask = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(ask["type"], "confirm");
        // The client's form may ask about the model, but nothing about a window behind others.
        assert_eq!(ask["id"].as_str().unwrap().starts_with("native-private-"), background);
        assert!(ask["question"].as_str().unwrap().contains("MCP client"));
        assert!(agent.running.lock().unwrap().as_ref().unwrap().worker.visual_handoff());
        assert_eq!(ask["question"].as_str().unwrap().contains("background window"), background);
        assert!(!ask.to_string().contains("Mail"));
        if cancel_planner {
            agent.cancel_planner();
        } else {
            agent.cancel_handoff();
        }
        expect(&rx, "remote", "stopped");
        assert!(!agent.is_busy());
    }

    #[test]
    fn local_visual_handoff_requires_fresh_consent_and_omits_the_bars_saved_context() {
        for scope in [Revoke::Handoff, Revoke::Planners] {
            let (agent, rx) = test_agent(|| panic!("unexpected process"));
            let agent = agent
                .with_handoff(|_| Some(handoff_visual()))
                .with_overlay(|_, _| panic!("remote cannot use the bar worker"))
                .with_note_policy(|_| panic!("remote cannot use app preferences"))
                .with_capture_source(Arc::new(|_, _| panic!("remote cannot lease frames")));
            let mut notes = crate::notes::AppNotes::default();
            notes.add("Mail", "Synthetic private preference").unwrap();
            let start = json!({"dir":"command","type":"start","task":"remote","mode":"act","text":"Read Mail","ui":["confirm_picture"]});
            let with_notes = crate::notes::with_notes(&start.to_string(), &notes, Some("Mail"));
            let clean = without_saved_context(&with_notes).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&clean).unwrap(), start);
            agent.send_remote(&with_notes);
            expect(&rx, "remote", "thinking");
            let prompt = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(prompt["type"], "confirm");
            assert!(prompt["id"].as_str().unwrap().starts_with("native-visual-"));
            let question = prompt["question"].as_str().unwrap();
            assert!(question.contains("ollama/offline-check") && question.contains("image"));
            assert!(question.contains("MCP client") && question.contains("summary"));
            assert!(question.contains("proposed text") && question.contains("before approval"));
            assert!(!prompt.to_string().contains("Synthetic private preference"));
            assert!(agent.running.lock().unwrap().as_ref().unwrap().worker.visual_handoff());
            agent.cancel_cloud();
            agent.cancel_drive();
            assert!(agent.is_busy());
            if scope == Revoke::Handoff {
                agent.cancel_handoff();
            } else {
                agent.cancel_planner();
            }
            expect(&rx, "remote", "stopped");
            assert!(!agent.is_busy());
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn hosted_handoff_omits_the_bars_saved_context_and_asks_in_every_mode() {
        // A server of the person's own needs no key, so nothing looks one up here.
        for mode in ["act", "guide", "dry"] {
            let (agent, rx) = test_agent(|| panic!("unexpected process"));
            let agent = agent
                .with_handoff(move |_| {
                    let mut worker = cloud();
                    worker.env[0].1 = "custom".into();
                    worker.env.push(("VAYUN_API_BASE".into(), "http://127.0.0.1:9/v1".into()));
                    if mode != "act" {
                        worker.args.push(format!("--hosted-{mode}"));
                    }
                    Some(worker)
                })
                .with_overlay(|_, _| panic!("remote cannot use the bar worker"))
                .with_note_policy(|_| panic!("remote cannot use app preferences"))
                .with_capture_source(Arc::new(|_, _| panic!("remote cannot lease frames")));
            let mut notes = crate::notes::AppNotes::default();
            notes.add("Mail", "Synthetic private preference").unwrap();
            let start = json!({"dir":"command","type":"start","task":"remote","mode":mode,"text":"Read Mail","ui":["confirm_picture"]});
            agent.send_remote(&crate::notes::with_notes(&start.to_string(), &notes, Some("Mail")));
            expect(&rx, "remote", "thinking");
            let mut prompt = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if mode == "dry" {
                assert_eq!(prompt["type"], "task_model");
                prompt = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            }
            assert_eq!(prompt["type"], "confirm");
            let question = prompt["question"].as_str().unwrap();
            assert!(question.contains("custom/offline-check at 127.0.0.1:9") && question.contains("MCP client"));
            assert!(!prompt.to_string().contains("Synthetic private preference"));
            agent.cancel_handoff();
            expect(&rx, "remote", "stopped");
            assert!(!agent.is_busy() && rx.try_recv().is_err());
        }
    }

    #[test]
    fn a_remote_visual_worker_cannot_accept_recap_or_client_fields() {
        for (name, value) in [
            ("previous_summary", json!("Already done")),
            ("language", json!("th")),
            ("ui", json!([])),
            ("provider", json!("custom")),
            ("allow", json!(true)),
            ("notes_override", json!(true)),
        ] {
            let (agent, rx) = test_agent(|| panic!("unexpected fallback"));
            let agent = agent.with_handoff(|_| Some(handoff_visual()));
            let mut command = json!({"dir":"command","type":"start","task":"restricted","mode":"act","text":"Read Mail",
                "notes":{"Mail":["Never share this"]},"ui":["confirm_picture"]});
            command[name] = value;
            agent.send_remote(&command.to_string());
            expect(&rx, "restricted", "failed");
            assert!(!agent.is_busy());
        }
    }

    #[test]
    fn only_a_core_remote_start_can_select_handoff() {
        // Both paths use an in-memory scripted backend. No desktop or child process.
        let (agent, rx) = test_agent(demo);
        let agent = agent.with_handoff(|command| {
            assert_eq!(command["type"], "start");
            match command["task"].as_str() {
                Some("trusted") => Some(demo()),
                Some("other_provider") => None,
                _ => panic!("untrusted handoff"),
            }
        });
        agent.send_remote(&start("trusted"));
        expect(&rx, "trusted", "done");
        let generation = agent.generation.load(Ordering::SeqCst);
        let mut forged: Value = serde_json::from_str(&start("local")).unwrap();
        forged["remote"] = json!("request");
        forged["handoff"] = json!(true);
        agent.send(&forged.to_string());
        expect(&rx, "local", "done");
        let local = agent.generation.load(Ordering::SeqCst);
        assert_ne!(generation, local);
        agent.send_remote(&start("other_provider"));
        if cfg!(all(windows, feature = "native-runtime")) {
            // Nothing else runs it there, and the worker that is up stays.
            let refused = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(refused["type"], "failed");
            assert_eq!(refused["detail"], "nothing changed");
            assert!(refused["reason"].as_str().unwrap().contains("Settings"));
            assert!(!agent.is_busy() && rx.try_recv().is_err());
        } else {
            expect(&rx, "other_provider", "done");
        }
        assert_eq!(agent.generation.load(Ordering::SeqCst), local);
    }

    #[test]
    fn handoff_reuses_only_the_same_configuration_and_never_takes_over_drive() {
        let (agent, rx) = test_agent(|| panic!("unexpected process startup"));
        let agent = agent.with_drive(|_| Some(demo())).with_handoff(|command| {
            assert_ne!(command["task"], "busy");
            let mut config = demo();
            if command["task"] == "changed" {
                config.env.push(("VAYUN_API_BASE".into(), "http://127.0.0.1:1".into()));
            }
            Some(config)
        });
        agent.send_remote(&start("first"));
        expect(&rx, "first", "done");
        let first = agent.generation.load(Ordering::SeqCst);
        agent.send_remote(&start("second"));
        expect(&rx, "second", "done");
        assert_eq!(agent.generation.load(Ordering::SeqCst), first);
        agent.send_remote(&start("changed"));
        expect(&rx, "changed", "done");
        assert_ne!(agent.generation.load(Ordering::SeqCst), first);
        agent.send_remote(&start("third"));
        expect(&rx, "third", "done");
        let handoff = agent.generation.load(Ordering::SeqCst);
        agent.send_remote(r#"{"dir":"command","type":"drive","task":"drive","mode":"dry","text":"Demo"}"#);
        expect(&rx, "drive", "thinking");
        let drive = agent.generation.load(Ordering::SeqCst);
        assert_ne!(handoff, drive);
        agent.restart();
        agent.start(|_| panic!("prewarm during Drive"));
        agent.send_remote(&start("busy"));
        expect(&rx, "busy", "failed");
        assert!(agent.is_busy());
        assert_eq!(agent.generation.load(Ordering::SeqCst), drive);
        agent.send(r#"{"dir":"command","type":"stop","task":"drive"}"#);
        expect(&rx, "drive", "stopped");
        agent.send_remote(&start("last"));
        expect(&rx, "last", "done");
        assert!(!agent.is_busy());
        assert_ne!(agent.generation.load(Ordering::SeqCst), drive);
    }

    #[test]
    fn overlay_demo_and_remote_tasks_never_share_a_worker_or_boot_a_process() {
        let (agent, rx) = test_agent(|| panic!("unexpected process startup"));
        let agent = agent
            .with_handoff(|command| {
                assert_eq!(command["task"], "remote");
                Some(demo())
            })
            .with_overlay(|command, mode| {
                assert_eq!(command["task"], "overlay");
                if command["type"] == "follow_up" {
                    assert_eq!(serde_json::from_str::<Value>(mode.unwrap()).unwrap()["mode"], "dry");
                }
                let mut launch = demo();
                launch.args.push("--ui-demo".into());
                Some(launch)
            });
        agent.send(&start("overlay"));
        expect(&rx, "overlay", "step");
        let local = agent.generation.load(Ordering::SeqCst);
        agent.send(r#"{"dir":"command","type":"stop","task":"overlay"}"#);
        expect(&rx, "overlay", "stopped");
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"dry"}"#);
        agent.send(r#"{"dir":"command","type":"follow_up","task":"overlay","text":"again"}"#);
        expect(&rx, "overlay", "step");
        assert_eq!(local, agent.generation.load(Ordering::SeqCst));
        agent.send(r#"{"dir":"command","type":"stop","task":"overlay"}"#);
        expect(&rx, "overlay", "stopped");
        agent.send_remote(&start("remote"));
        expect(&rx, "remote", "done");
        assert_ne!(local, agent.generation.load(Ordering::SeqCst));
    }

    #[test]
    fn typed_changes_stay_on_the_active_local_bar_worker_and_renew_consent() {
        for (mode, flag) in [
            ("dry", "--local-preview"),
            ("guide", "--local-preview"),
            ("act", "--local-visual"),
        ] {
            let (agent, rx) = test_agent(|| panic!("unexpected process"));
            let agent = agent.with_handoff(|_| None).with_overlay(move |command, _| {
                assert_eq!(command["type"], "start");
                Some(Invocation {
                    program: Default::default(),
                    cwd: "absent-test-runtime".into(),
                    args: vec!["--native-agent".into(), flag.into()],
                    env: vec![
                        ("VAYUN_PROVIDER".into(), "ollama".into()),
                        ("VAYUN_MODEL".into(), "offline-check".into()),
                    ],
                })
            });
            let next = |kind: &str| {
                let event = rx.recv_timeout(Duration::from_secs(3)).unwrap();
                assert_eq!(event["task"], "bar");
                assert_eq!(event["type"], kind);
                event
            };
            let deny = |id: &Value| {
                agent.send(&json!({"dir":"command","type":"answer","task":"bar","id":id,"allow":false}).to_string());
            };
            agent.send(
                &json!({"dir":"command","type":"start","task":"bar","mode":mode,
                "text":"Read Notes","ui":["confirm_picture"]})
                .to_string(),
            );
            expect(&rx, "bar", "thinking");
            let first = next("confirm");
            let generation = agent.generation.load(Ordering::SeqCst);
            if mode == "guide" {
                agent.send(r#"{"dir":"command","type":"pause","task":"bar"}"#);
                expect(&rx, "bar", "paused");
            }
            agent.send(r#"{"dir":"command","type":"follow_up","task":"bar","text":"Only titles","steer":true,"ui":["confirm_picture"]}"#);
            assert_eq!(next("steer")["state"], "taken");
            if mode == "guide" {
                deny(&first["id"]);
                agent.send(r#"{"dir":"command","type":"resume","task":"bar"}"#);
                next("resumed");
            }
            let revised = next("confirm");
            assert_ne!(first["id"], revised["id"]);
            assert!(revised["question"].as_str().unwrap().contains("updated task"));
            assert_eq!(agent.generation.load(Ordering::SeqCst), generation);
            assert!(agent.is_busy());
            deny(&revised["id"]);
            next("stopped");
            assert!(!agent.is_busy());
        }
    }

    #[test]
    fn late_steering_does_not_launch_a_worker_for_a_finished_task() {
        let (agent, events) = test_agent(|| panic!("late steering started a new process"));
        let agent = agent
            .with_handoff(|_| None)
            .with_overlay(|_, _| panic!("late steering selected a worker"));
        agent.send(r#"{"dir":"command","type":"follow_up","task":"ended","text":"change","steer":true}"#);
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            json!({"dir":"event","type":"steer","task":"ended","state":"not_taken"})
        );
        assert!(!agent.is_busy());
        assert!(agent.running.lock().unwrap().is_none());
    }

    #[test]
    fn a_local_overlay_worker_handles_the_next_turn_without_opening_an_interpreter() {
        let (agent, rx) = test_agent(|| panic!("unexpected process"));
        let agent = agent.with_handoff(|_| None).with_overlay(|command, mode| {
            if command["type"] == "follow_up" {
                assert_eq!(serde_json::from_str::<Value>(mode.unwrap()).unwrap()["mode"], "act");
            }
            Some(Invocation {
                program: Default::default(),
                cwd: "absent".into(),
                args: vec!["--native-agent".into(), "--local-visual".into()],
                env: vec![
                    ("VAYUN_PROVIDER".into(), "ollama".into()),
                    ("VAYUN_MODEL".into(), "offline-check".into()),
                ],
            })
        });
        agent.send(r#"{"dir":"command","type":"start","task":"bar","mode":"act","text":"Read Notes","ui":["confirm_picture"]}"#);
        expect(&rx, "bar", "confirm");
        let generation = agent.generation.load(Ordering::SeqCst);
        agent.send(r#"{"dir":"command","type":"stop","task":"bar"}"#);
        expect(&rx, "bar", "stopped");
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"act"}"#);
        agent.send(r#"{"dir":"command","type":"follow_up","task":"bar","text":"Status?","ui":["confirm_picture"],"previous_request":"Read Notes","previous_summary":"Stopped."}"#);
        expect(&rx, "bar", "confirm");
        assert!(agent.is_busy());
        assert_eq!(agent.generation.load(Ordering::SeqCst), generation);
        agent.cancel_planner();
        expect(&rx, "bar", "stopped");
        assert!(!agent.is_busy());
    }

    #[cfg(windows)]
    #[test]
    fn stopped_dry_plan_never_transfers_a_recap_to_a_different_task_or_worker() {
        let (agent, rx) = test_agent(|| panic!("unexpected process"));
        let agent = agent.with_handoff(|_| None).with_overlay(|command, _| {
            if command["text"] == "Unsupported" {
                return None;
            }
            Some(Invocation {
                program: Default::default(),
                cwd: "absent".into(),
                args: vec!["--native-agent".into(), "--local-dry".into()],
                env: vec![
                    ("VAYUN_PROVIDER".into(), "ollama".into()),
                    ("VAYUN_MODEL".into(), "offline-check".into()),
                ],
            })
        });
        let prompt = || {
            expect(&rx, "bar", "task_model");
            let ask = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(ask["type"], "confirm");
            assert!(ask["id"].as_str().unwrap().starts_with("native-recap-"));
            ask
        };
        agent.send(r#"{"dir":"command","type":"start","task":"bar","mode":"dry","text":"Read Notes","ui":["confirm_picture"]}"#);
        let first = prompt();
        let generation = agent.generation.load(Ordering::SeqCst);
        agent.send(&json!({"dir":"command","type":"answer","task":"bar","id":first["id"],"allow":false}).to_string());
        expect(&rx, "bar", "stopped");
        for (id, text) in [("new", "Retry"), ("bar", "Unsupported"), ("bar", "Retry")] {
            agent.send(r#"{"dir":"command","type":"set_mode","mode":"dry"}"#);
            agent.send(
                &json!({"dir":"command","type":"follow_up","task":id,"text":text,
                "ui":["confirm_picture"],"previous_request":"Read Notes","previous_summary":"Stopped"})
                .to_string(),
            );
            if id == "new" || text == "Unsupported" {
                expect(&rx, id, "failed");
                assert!(!agent.is_busy());
            } else {
                let next = prompt();
                assert_ne!(next["id"], first["id"]);
                assert!(next["question"].as_str().unwrap().contains("previous request"));
                agent.send(r#"{"dir":"command","type":"stop","task":"bar"}"#);
                expect(&rx, "bar", "stopped");
            }
            assert_eq!(agent.generation.load(Ordering::SeqCst), generation);
        }
    }

    #[test]
    fn local_preview_follow_up_without_a_fresh_valid_mode_cannot_default_to_act() {
        let (agent, rx) = test_agent(|| panic!("unsafe default to a new worker"));
        let agent = agent.with_handoff(|_| None).with_overlay(|cmd, _| {
            if cmd["type"] != "start" {
                return None;
            }
            Some(Invocation {
                program: Default::default(),
                cwd: "absent".into(),
                args: vec!["--native-agent".into(), "--local-preview".into()],
                env: vec![
                    ("VAYUN_PROVIDER".into(), "lmstudio".into()),
                    ("VAYUN_MODEL".into(), "offline-check".into()),
                ],
            })
        });
        agent.send(&start("bar"));
        expect(&rx, "bar", "confirm");
        agent.send(r#"{"dir":"command","type":"stop","task":"bar"}"#);
        expect(&rx, "bar", "stopped");
        let follow = r#"{"dir":"command","type":"follow_up","task":"bar","text":"And now?","previous_request":"Demo","previous_summary":"Stopped","ui":["confirm_picture"]}"#;
        agent.send(follow);
        expect(&rx, "bar", "failed");
        agent.restart();
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"act"}"#);
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"invalid"}"#);
        agent.send(follow);
        expect(&rx, "bar", "failed");
        assert!(!agent.is_busy());
        assert!(agent.running.lock().unwrap().is_none());
    }

    #[test]
    fn invalid_idle_mode_revokes_the_previous_pending_selection() {
        let (agent, _) = test_agent(|| panic!("unexpected worker"));
        let agent = agent.with_handoff(|_| None);
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"act"}"#);
        assert!(agent.admission.lock().unwrap().pending_mode.is_some());
        agent.send(r#"{"dir":"event","type":"set_mode","mode":"act"}"#);
        assert!(agent.admission.lock().unwrap().pending_mode.is_none());
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"dry","background":1}"#);
        assert!(agent.admission.lock().unwrap().pending_mode.is_none());
    }

    #[test]
    fn idle_mode_never_warms_a_process_and_follow_up_keeps_only_mode_fields() {
        let (agent, rx) = test_agent(demo);
        let agent = agent.with_handoff(|_| Some(demo()));
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"act","background":true,"text":"discard"}"#);
        assert!(agent.running.lock().unwrap().is_none());
        let mode = agent.admission.lock().unwrap().pending_mode.clone().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&mode).unwrap(),
            json!({"dir":"command","type":"set_mode","mode":"act","background":true})
        );
        agent.send_remote(&start("first"));
        expect(&rx, "first", "done");
        assert!(agent.admission.lock().unwrap().pending_mode.is_none());
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"dry"}"#);
        agent.restart();
        // The default fake worker would ask before the first input in Act.
        agent.send(r#"{"dir":"command","type":"follow_up","task":"first","text":"Demo"}"#);
        expect(&rx, "first", "done");
        assert!(agent.admission.lock().unwrap().pending_mode.is_none());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    const START: &str = r#"{"dir":"command","type":"start","task":"t1","text":"x","mode":"act"}"#;
    const WAIT: Duration = Duration::from_secs(5);

    fn shell(script: &'static str) -> impl Fn() -> Invocation + Send + Sync {
        move || Invocation {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: "/".into(),
            env: vec![],
        }
    }

    fn agent(script: &'static str) -> (Agent, mpsc::Receiver<String>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        (
            Agent::new(
                shell(script),
                Arc::new(move |line| tx.lock().unwrap().send(line).unwrap()),
            ),
            rx,
        )
    }

    #[test]
    fn passes_lines_both_ways() {
        let (agent, rx) = agent("read line; echo \"$line\"; sleep 5");
        agent.send(START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
    }

    #[test]
    fn replacing_a_stale_bridge_keeps_only_the_new_request_for_the_microphone() {
        let (agent, rx) =
            agent(r#"read line; echo '{"dir":"event","type":"voice_ready"}'; read line; echo "$line"; sleep 1"#);
        agent.stale.store(true, Ordering::SeqCst);
        agent.duplex.request();
        agent.send(r#"{"dir":"command","type":"set_live_voice","on":true}"#);
        // No real device in tests: the new request got as far as the permission check.
        let line = rx.recv_timeout(WAIT).unwrap();
        assert!(line.contains("voice_device_failed"), "{line}");
    }

    #[test]
    fn a_bridge_that_dies_mid_task_is_reported_as_a_failure() {
        let (agent, rx) = agent("read line; exit 1");
        agent.send(START);
        let event: serde_json::Value = serde_json::from_str(&rx.recv_timeout(WAIT).unwrap()).unwrap();
        assert_eq!(
            (event["type"].as_str(), event["task"].as_str()),
            (Some("failed"), Some("t1"))
        );
        assert_eq!(event["reason"], "The agent stopped unexpectedly");
    }

    #[test]
    fn the_exit_hook_runs_when_the_bridge_exits_even_with_no_task_running() {
        let (agent, _rx) = agent("read line; exit 0");
        let (tx, exits) = mpsc::channel();
        let tx = Mutex::new(tx);
        agent.on_exit(Arc::new(move || tx.lock().unwrap().send(()).unwrap()));
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"act"}"#);
        exits.recv_timeout(WAIT).unwrap();
    }

    #[test]
    fn a_bridge_that_cannot_start_is_reported_as_a_failure() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let missing = || Invocation {
            program: "/no/such/python".into(),
            args: vec![],
            cwd: "/".into(),
            env: vec![],
        };
        let agent = Agent::new(missing, Arc::new(move |line| tx.lock().unwrap().send(line).unwrap()));
        agent.send(START);
        let event: serde_json::Value = serde_json::from_str(&rx.recv_timeout(WAIT).unwrap()).unwrap();
        assert!(event["reason"]
            .as_str()
            .unwrap()
            .starts_with("Couldn't start the agent"));
    }

    const DONE: &str = r#"{"dir":"event","type":"done","task":"t1","summary":"","steps":0}"#;

    #[test]
    fn a_replaced_bridge_ending_late_does_not_fail_the_new_task() {
        // The shell's own child keeps the old output open after the shell is killed.
        let (agent, rx) = agent(
            "read line; echo \"$line\"; echo '{\"dir\":\"event\",\"type\":\"done\",\"task\":\"t1\",\"summary\":\"\",\"steps\":0}'; sleep 4",
        );
        agent.send(START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), DONE);
        agent.restart();
        let next = START.replace("t1", "t2");
        agent.send(&next);
        let deadline = std::time::Instant::now() + Duration::from_millis(1500);
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(line) => assert!(!(line.contains("failed") && line.contains("t2")), "{line}"),
                Err(_) => break,
            }
        }
    }

    /// Prints its process id, then echoes every line it is sent.
    const ECHO: &str = "echo \"pid $$\"; while read line; do echo \"$line\"; done";

    #[test]
    fn a_restart_during_a_task_leaves_the_task_running() {
        let (agent, rx) = agent(ECHO);
        agent.send(START);
        let first = rx.recv_timeout(WAIT).unwrap();
        assert!(first.starts_with("pid "), "{first}");
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
        agent.restart();
        let pause = r#"{"dir":"command","type":"pause","task":"t1"}"#;
        agent.send(pause);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), pause, "the running bridge was replaced");
        assert!(agent.is_busy());
    }

    #[test]
    fn a_running_drive_task_gets_the_saved_input_settings_on_its_own_bridge() {
        let (agent, rx) = agent(ECHO);
        let drive = START.replace("start", "drive");
        agent.send(&drive);
        assert_eq!(echoed(&rx), drive);
        let line = include_str!("../../protocol/fixtures.jsonl")
            .lines()
            .find(|line| line.contains("\"input_settings\""))
            .unwrap();
        agent.tell_if_running(line).unwrap();
        agent.restart();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), line);
        assert!(agent.is_busy());
        let pause = r#"{"dir":"command","type":"pause","task":"t1"}"#;
        agent.send(pause);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), pause);
    }

    #[test]
    fn a_restart_during_a_task_takes_effect_once_the_task_is_over() {
        let (agent, rx) = agent(ECHO);
        agent.send(START);
        let first = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
        agent.restart();
        // The echo bridge ends the task by sending the ending back.
        agent.send(DONE);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), DONE);
        assert!(!agent.is_busy());
        let next = START.replace("t1", "t2");
        agent.send(&next);
        let second = rx.recv_timeout(WAIT).unwrap();
        assert!(second.starts_with("pid ") && second != first, "{first} then {second}");
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), next);
    }

    const VOICE_ON: &str = r#"{"dir":"command","type":"set_live_voice","on":true}"#;
    const EARLY: &str = r#"{"dir":"command","type":"follow_up","task":"t1","text":"type the","early":true}"#;

    /// The next line that is not a new bridge's own greeting.
    fn echoed(rx: &mpsc::Receiver<String>) -> String {
        rx.iter().find(|line| !line.starts_with("pid ")).unwrap()
    }

    #[test]
    fn the_bridge_that_listens_takes_the_first_words_of_a_sentence() {
        let (agent, rx) = agent(ECHO);
        for line in [VOICE_ON, EARLY] {
            agent.send(line);
            assert_eq!(echoed(&rx), line);
        }
        assert!(agent.is_busy());
    }

    #[test]
    fn a_bridge_that_did_not_hear_the_sentence_begin_never_gets_its_first_words() {
        let mode = r#"{"dir":"command","type":"set_mode","mode":"act"}"#;
        let voice_off = r#"{"dir":"command","type":"set_live_voice","on":false}"#;
        // The overlay sends a follow-up's mode first, and that starts the new bridge.
        for before in [&[][..], &[mode][..], &[voice_off][..]] {
            let (agent, rx) = agent(ECHO);
            for line in [VOICE_ON, START] {
                agent.send(line);
                assert_eq!(echoed(&rx), line);
            }
            agent.restart();
            agent.send(DONE);
            assert_eq!(echoed(&rx), DONE);
            for line in before {
                agent.send(line);
                assert_eq!(echoed(&rx), *line);
            }
            agent.send(EARLY);
            let ended: serde_json::Value = serde_json::from_str(&echoed(&rx)).unwrap();
            assert_eq!(
                ended,
                serde_json::json!({"dir": "event", "type": "stopped", "task": "t1", "withdrawn": true})
            );
            assert!(!agent.is_busy());
            agent.send(START);
            assert_eq!(echoed(&rx), START, "the whole sentence said again runs");
        }
    }

    #[test]
    fn a_restart_when_idle_replaces_the_bridge_at_once() {
        let (agent, rx) = agent(ECHO);
        let line = r#"{"dir":"command","type":"set_mode","mode":"dry"}"#;
        agent.send(line);
        let first = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), line);
        agent.restart();
        agent.send(line);
        let second = rx.recv_timeout(WAIT).unwrap();
        assert!(second.starts_with("pid ") && second != first, "{first} then {second}");
    }

    #[test]
    fn a_bridge_started_early_takes_the_first_command() {
        let (agent, rx) = agent(ECHO);
        agent.start(|_| true);
        let early = rx.recv_timeout(WAIT).unwrap();
        assert!(early.starts_with("pid "), "{early}");
        agent.start(|_| true);
        agent.send(START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START, "a second bridge was started");
    }

    #[test]
    fn an_early_start_that_fails_shows_nothing_and_the_first_command_tries_again() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let tries = AtomicU64::new(0);
        let echo = shell(ECHO);
        let missing_once = move || {
            let mut invocation = echo();
            if tries.fetch_add(1, Ordering::SeqCst) == 0 {
                invocation.program = "/no/such/python".into();
            }
            invocation
        };
        let agent = Agent::new(
            missing_once,
            Arc::new(move |line| tx.lock().unwrap().send(line).unwrap()),
        );
        agent.start(|_| true);
        assert!(rx.try_recv().is_err());
        agent.send(START);
        assert!(rx.recv_timeout(WAIT).unwrap().starts_with("pid "));
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
    }

    #[test]
    fn a_start_after_a_restart_runs_a_new_bridge_before_any_command() {
        let (agent, rx) = agent(ECHO);
        agent.start(|_| true);
        let first = rx.recv_timeout(WAIT).unwrap();
        agent.restart();
        agent.start(|_| true);
        let second = rx.recv_timeout(WAIT).unwrap();
        assert!(second.starts_with("pid ") && second != first, "{first} then {second}");
    }

    #[test]
    fn a_start_after_a_restart_during_a_task_leaves_the_task_running() {
        let (agent, rx) = agent(ECHO);
        agent.send(START);
        rx.recv_timeout(WAIT).unwrap();
        rx.recv_timeout(WAIT).unwrap();
        agent.restart();
        agent.start(|_| true);
        let pause = r#"{"dir":"command","type":"pause","task":"t1"}"#;
        agent.send(pause);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), pause, "the running bridge was replaced");
    }

    #[test]
    fn an_early_start_that_is_not_ready_leaves_the_start_to_the_first_command() {
        let (agent, rx) = agent(ECHO);
        agent.start(|_| false);
        assert!(agent.running.lock().unwrap().is_none());
        agent.send(START);
        assert!(rx.recv_timeout(WAIT).unwrap().starts_with("pid "));
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
    }

    #[test]
    fn settings_saved_while_an_early_start_looks_up_the_key_neither_wait_nor_get_the_old_bridge() {
        let (agent, _rx) = agent(ECHO);
        agent.start(|_| {
            // As save_settings does, on another thread: both take the lock on the running bridge.
            agent.tell_if_running("{}").unwrap();
            agent.restart();
            true
        });
        assert!(
            agent.running.lock().unwrap().is_none(),
            "a bridge with the old settings was started"
        );
    }

    #[test]
    fn a_dead_bridge_is_started_again_for_the_next_command() {
        let (agent, rx) = agent("read line; echo \"$line\"; exit 0");
        agent.send(START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
        let _failure = rx.recv_timeout(WAIT).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let again = START.replace("t1", "t2");
        agent.send(&again);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), again);
    }
}
