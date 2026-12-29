//! Tauri wiring: windows, tray, global shortcuts and the commands the web views call.
//! Decisions live in the tested modules; this file only connects them to the OS.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use tauri::menu::{Menu, MenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, Window,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::agent::{bridge_dir, Agent};
use crate::backend::Invocation;
use crate::bar_spot::SpotFile;
use crate::esc_esc::EscEsc;
use crate::focus::{system_focus, SystemFocus};
use crate::hands::{self, Hands, Received};
use crate::history::{History, HistoryEntry};
use crate::key_hold::{self, KeyLine};
use crate::keys::{self, key_variable, KeyVault, SystemVault};
use crate::layout::{
    bar_origin, clamp_size, dragged, mascot_frame, mascot_origin, mascot_shows, nearest_area, needs_move, popover_origin,
    spot_of, spot_origin, Area, MascotAway, Placement, Spot,
};
use crate::login_env;
use crate::login_item;
use crate::notes::{self, AppNotes, NotesFile};
use crate::permissions::{self, Permissions};
use crate::providers::{required_variable, ADDRESS_VARIABLE, PROVIDERS};
use crate::remote::{self, BarInbox, RemoteAction, RemoteHub, Reply};
use crate::ring::{self, Marks, Ring};
use crate::running_apps;
use crate::settings::{Appearance, FileStore, OverlayMode, Settings, SettingsStore, VoicePictures, VoiceSource};
use crate::shortcuts::{self, Platform};
use crate::update::{self, CheckError, Curl, Os, Update, Version};
use crate::voice_setup;

const BAR: &str = "bar";
const INK: &str = "ink";
const SETTINGS: &str = "settings";
const MASCOT: &str = "mascot";
const HIDE_MASCOT: &str = "hide-mascot";
const WELCOME: &str = "welcome";
const ESCAPE: &str = "Escape";

#[cfg(all(test, windows, feature = "native-drive"))]
mod drive_bench;
#[cfg(all(test, windows, feature = "native-drive"))]
mod quiet_drive_tests;
mod handoff;
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use handoff::classic_bar;
#[cfg(all(windows, feature = "native-runtime"))]
mod local_pause;
mod scope_epoch;
#[cfg(all(windows, feature = "portable-demo"))]
pub(crate) mod demo_window;

// A dedicated demo has no settings file, even when launched next to a full install.
struct AppSettings(Option<FileStore>);

impl AppSettings {
    fn writable(&self) -> std::io::Result<&FileStore> {
        self.0.as_ref().ok_or_else(|| std::io::ErrorKind::PermissionDenied.into())
    }

    fn mark_setup_seen(&self) -> std::io::Result<()> {
        self.writable()?.mark_setup_seen()
    }
}

impl SettingsStore for AppSettings {
    fn load(&self) -> Settings {
        self.0.as_ref().map(SettingsStore::load).unwrap_or_default()
    }

    fn save(&self, settings: &Settings) -> std::io::Result<()> {
        self.writable()?.save(settings)
    }
}

#[cfg(all(test, windows))]
pub(crate) use handoff::{timed_handoff, ui_demo};
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use handoff::refusal;

// The remote marker comes from a pending request claimed by the core. It is
// not a field that the webview or a model can supply on an agent command.
enum Queued {
    Command(String),
    RemoteStart {
        line: String,
        generation: u64,
        drive_epoch: Option<u64>,
        scope_revision: Option<u64>,
    },
    DriveStep { line: String, epoch: u64 },
}

struct Core {
    agent: Arc<Agent>,
    /// Commands for the bridge, handed to one worker thread so the UI never waits and order is kept.
    commands: Mutex<mpsc::Sender<Queued>>,
    /// Whether a task runs, so Esc should be held as a global shortcut.
    escape_on: AtomicBool,
    /// Whether a step of the agent is pressing keys, so Esc is let go until it is over.
    agent_keys: AtomicBool,
    /// Whether an area agreement holds Esc as its stop key.
    hands_esc: AtomicBool,
    mascot_away: Mutex<MascotAway>,
    /// The area agreement, while the bar lets the agent's clicks through. Used on the main thread only.
    hands: Mutex<Hands>,
    store: AppSettings,
    history: History,
    notes: NotesFile,
    focus: Mutex<SystemFocus>,
    esc: Mutex<EscEsc>,
    /// Shortcut id to action name.
    bound: Mutex<HashMap<u32, String>>,
    /// Present while other agents may connect (Settings → Privacy and safety).
    remote: Mutex<Option<RemoteHub>>,
    /// The client whose run_task or begin is waiting for the overlay to start it.
    /// Another agent's request to start a task, while the overlay has yet to take it up.
    pending_remote: remote::Waiting<handoff::Pending<Reply>>,
    /// Other agents' requests for the bar's page, held until the page listens for them.
    bar_inbox: Mutex<BarInbox>,
    /// A settings change fences the final status update and socket delivery.
    step_delivery: std::sync::RwLock<()>,
    pending_steps: Mutex<scope_epoch::Steps<Reply>>,
    handoff_scope: scope_epoch::HandoffScope,
    mcp_file: PathBuf,
    /// Where the bar was last put, so an unchanged size never touches the window.
    placed: Mutex<Option<Placement>>,
    /// Where the person dragged the bar; none puts it in its default place.
    spot: Mutex<Option<Spot>>,
    /// The spot when the current drag began, while one is under way.
    drag_from: Mutex<Option<Spot>>,
    spot_file: SpotFile,
    /// Where the person dragged the mascot; none puts it in the corner.
    mascot_spot: Mutex<Option<Spot>>,
    mascot_drag_from: Mutex<Option<Spot>>,
    mascot_spot_file: SpotFile,
    mascot_sheet_file: PathBuf,
    /// The compact frame for the ink and mascot, in case either finishes loading after the bar.
    overlay_frame: Mutex<serde_json::Value>,
    /// The newer release the last check found, for the tray and Settings.
    update: Mutex<Option<Update>>,
    /// Wakes the update watcher early, when its switch in Settings changes.
    update_nudge: mpsc::Sender<()>,
    /// Coalesce repeated first-use requests while creating a WebView.
    ink_pending: AtomicBool,
    mascot_pending: AtomicBool,
    /// The edge ring and whether the guide ink is up, as last asked by the overlay.
    marks: Mutex<Marks>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Milliseconds since the app's first call, on a clock that setting the time cannot move.
fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The overlay stays out of screenshots, so the agent never sees itself; a recording
/// made for development (scripts/record-overlay.sh) turns that off.
fn hidden_from_capture() -> bool {
    std::env::var_os("VAYUN_RECORDING").is_none()
}

/// True when the scripted demo agent runs instead of a model (scripts/start.sh --demo).
fn demo_from_env() -> bool {
    std::env::var("VAYUN_FAKE").is_ok_and(|v| v == "1")
}

fn background_input(settings: &Settings, env_fake: bool) -> bool {
    settings.background_input && !env_fake && !settings.model.is_demo()
}

/// Give the task and the tool availability probe the same policy, including an explicit off value.
pub(crate) fn background_input_env(windows: bool, enabled: bool) -> Option<(String, String)> {
    let value = if enabled { "1" } else { "0" };
    windows.then(|| ("VAYUN_BACKGROUND_INPUT".into(), value.into()))
}

/// In MCP mode the Rust server can answer discovery and status on its own.
/// Speech and explicit preloading still need the bridge before the first task.
fn defer_bridge(settings: &Settings, env_fake: bool) -> bool {
    !settings.early_start && mcp_without_voice(settings, env_fake)
}

fn mcp_without_voice(settings: &Settings, env_fake: bool) -> bool {
    settings.mcp_enabled
        && !env_fake
        && !settings.model.is_demo()
        && settings.brain().is_none()
        && !settings.mic_on
        && settings.voice_on != Some(true)
}

/// How to start the bridge for `settings`, before any key is added. Choosing the Demo model
/// starts the scripted agent (`--fake`), as `scripts/start.sh --demo` does: no model, no
/// network and no clicks, so no key is looked up for it.
fn invocation_for(settings: &Settings, dir: &std::path::Path, env_fake: bool, windows: bool) -> Invocation {
    let fake = env_fake || settings.model.is_demo();
    let mut invocation = Invocation::bridge(dir, fake, windows);
    invocation.env.extend(settings.model.env());
    if !settings.confirm_risky {
        invocation.args.push("--no-confirm".into());
    }
    if settings.confirm_all {
        invocation.args.push("--confirm-all".into());
    }
    if let Some(app) = settings.shared_app() {
        invocation.args.extend(["--private-app".into(), app.into()]);
    }
    let pause = if settings.pause_on_input { "1" } else { "0" };
    invocation.env.push(("VAYUN_PAUSE_ON_INPUT".into(), pause.into()));
    let early = if settings.early_start { "1" } else { "0" };
    invocation.env.push(("VAYUN_EARLY_START".into(), early.into()));
    invocation
        .env
        .extend(background_input_env(windows, background_input(settings, env_fake)));
    invocation.env.push(crate::brain::choice_env(settings));
    // Drive has its own desktop connection. Load the built-in agent on demand for
    // MCP starts, except when a voice session needs its short first response.
    let defer = defer_bridge(settings, env_fake);
    invocation.env.push(("VAYUN_DEFER_AGENT".into(), if defer { "1" } else { "0" }.into()));
    invocation.env.push(("PYTHONUNBUFFERED".into(), "1".into()));
    invocation
}

// Unknown values retain the legacy route. An explicit 0 is the opt-out.
fn native_drive_enabled(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_none_or(|s| s == "1")
}

/// The Rust MCP planner owns Decision and Vision. Neither needs the Python
/// agent. Select a worker only when admitting a new task, never during one.
fn foreground_drive(settings: &Settings, demo: bool, policy: bool) -> bool {
    defer_bridge(settings, demo) && !settings.private_mode && !settings.background_input && !policy
}

// The fixed-policy simulator always asks. Keep that contract for explicit
// opt-in and comparisons with the original Confirm All worker.
pub(crate) fn scripted_drive(
    settings: &Settings,
    fake: bool,
    policy: bool,
    enabled: Option<&std::ffi::OsStr>,
) -> Option<Invocation> {
    if enabled.is_none() && !settings.confirm_all {
        return None;
    }
    demo_drive_base(settings, fake, policy, enabled)
}

// Only the normal Settings route may follow changes during a task. A
// forced 1 stays strict, and 0 or an unknown flag retains the rollback.
pub(crate) fn demo_drive_profile(
    settings: &Settings,
    fake: bool,
    policy: bool,
    enabled: Option<&std::ffi::OsStr>,
) -> Option<Invocation> {
    if enabled.is_some() {
        return scripted_drive(settings, fake, policy, enabled);
    }
    let mut launch = demo_drive_base(settings, fake, policy, None)?;
    let mode = if settings.confirm_all {
        "all"
    } else if settings.confirm_risky {
        "risky"
    } else {
        "off"
    };
    launch.args.push(format!("--demo-policy={mode}"));
    Some(launch)
}

fn demo_drive_base(
    settings: &Settings,
    fake: bool,
    policy: bool,
    enabled: Option<&std::ffi::OsStr>,
) -> Option<Invocation> {
    if !cfg!(all(windows, feature = "native-drive"))
        || !native_drive_enabled(enabled)
        || !settings.mcp_enabled
        || !(fake || settings.model.is_demo())
        || policy
        || settings.private_mode
        || settings.background_input
        || settings.early_start
        || settings.mic_on
        || settings.voice_on == Some(true)
        || settings.brain().is_some()
    {
        return None;
    }
    // No provider settings, runtime directory, capture helper or driver path.
    Some(Invocation {
        program: Default::default(),
        args: vec!["--native-agent".into(), "--fake".into(), "--demo-drive".into()],
        cwd: Default::default(),
        env: Vec::new(),
    })
}

/// WebView dictation supplies text to the bar. Only the control routes below
/// and the bar's own planners may use this profile. It is never saved or passed
/// to an interpreter. Preserve the existing route for a live voice session.
fn local_dictation(settings: &Settings) -> bool {
    cfg!(all(windows, feature = "native-drive"))
        && settings.mic_on
        && settings.voice_source == Some(VoiceSource::Dictation)
        && settings.voice_on != Some(true)
        && !settings.voice_approvals
        && settings.brain().is_none()
        && !settings.early_start
        && !settings.private_mode
        && !settings.background_input
}

pub(crate) fn foreground_profile(mut settings: Settings, live: impl FnOnce() -> bool) -> Settings {
    if local_dictation(&settings) && !live() {
        // An invocation is restricted when the *worker* needs a microphone.
        // Dictation stays with the WebView and never grants a device to Rust.
        settings.mic_on = false;
    }
    settings
}

fn defer_dictation(agent: &Agent, settings: &Settings, fake: bool) -> bool {
    if !local_dictation(settings)
        || std::env::var_os("VAYUN_NATIVE_AGENT").is_some()
        || std::env::var_os("VAYUN_TASK_POLICY").is_some()
        || !native_drive_enabled(std::env::var_os("VAYUN_NATIVE_DRIVE").as_deref())
        || agent.duplex.requested_or_active()
    {
        return false;
    }
    let worker = Settings { mic_on: false, ..settings.clone() };
    if fake || settings.model.is_demo() {
        handoff::defer_overlay(&worker, fake, || false)
    } else {
        foreground_drive(&worker, false, false) || handoff::defer_text_preview(settings, fake)
    }
}

#[cfg(any(test, not(all(windows, feature = "native-runtime"))))]
fn private_drive_app(settings: &Settings, demo: bool, policy: bool) -> Option<&str> {
    if !defer_bridge(settings, demo) || settings.background_input || policy
        || !settings.pause_on_input || settings.voice_approvals
    {
        return None;
    }
    settings.shared_app()
}

// The legacy simulator disables background input unconditionally and
// never creates the live voice session that consumes early_start. Those
// saved preferences are meaningful again as soon as the user leaves Demo.
// Never change the persisted settings, an actual command or a live task.
pub(crate) fn inactive_demo_profile(
    settings: &Settings,
    fake: bool,
    policy: bool,
    live: impl FnOnce() -> bool,
) -> Option<Settings> {
    if !cfg!(all(windows, feature = "native-drive"))
        || policy
        || !(fake || settings.model.is_demo())
        || !(settings.background_input || settings.early_start)
        || settings.private_mode
        || settings.brain().is_some()
        || settings.voice_on == Some(true)
        || settings.voice_approvals
        || settings.mic_on
        || live()
    {
        return None;
    }
    Some(Settings { background_input: false, early_start: false, ..settings.clone() })
}

// Early start applies to a live spoken instruction. It is not needed to
// drive a foreground task submitted over MCP while voice is entirely off.
// This does not change the profile used by Handoff, Private mode or the bar.
fn dormant_early_start(settings: &Settings, demo: bool, policy: bool) -> bool {
    cfg!(all(windows, feature = "native-drive"))
        && settings.early_start
        && !settings.voice_approvals
        && !settings.private_mode
        && !settings.background_input
        && !policy
        && mcp_without_voice(settings, demo)
}

fn defer_dormant_drive(agent: &Agent, settings: &Settings, fake: bool) -> bool {
    // The selector is registered only if the Windows build, Drive switch
    // and native Agent override permit it. A rollback keeps its old startup.
    settings.early_start
        && agent.has_drive_selector()
        && dormant_early_start(settings, fake, std::env::var_os("VAYUN_TASK_POLICY").is_some())
        && !agent.duplex.requested_or_active()
}

// Background input is a saved Windows preference. A background task
// command is separate and never opts into these MCP workers.
#[cfg(any(test, not(all(windows, feature = "native-runtime"))))]
fn background_reads(
    settings: &Settings,
    demo: bool,
    policy: bool,
    silent_mcp: bool,
    opt_in: Option<&std::ffi::OsStr>,
) -> bool {
    cfg!(all(windows, feature = "native-drive"))
        && opt_in.is_some_and(|v| v == "1")
        && silent_mcp
        && defer_bridge(settings, demo)
        && settings.background_input
        && !settings.private_mode
        && !policy
        && settings.pause_on_input
        && !settings.voice_approvals
}

#[cfg(not(all(windows, feature = "native-runtime")))]
fn drive_invocation(app: &AppHandle, silent_mcp: bool) -> Option<Invocation> {
    let core = app.state::<Core>();
    let settings = foreground_profile(core.store.load(), || core.agent.duplex.requested_or_active());
    let demo = demo_from_env();
    let policy = std::env::var_os("VAYUN_TASK_POLICY").is_some();
    if demo || settings.model.is_demo() {
        let simulator = inactive_demo_profile(&settings, demo, policy, || core.agent.duplex.requested_or_active());
        return demo_drive_profile(
            simulator.as_ref().unwrap_or(&settings),
            demo,
            policy,
            std::env::var_os("VAYUN_NATIVE_DEMO_DRIVE").as_deref(),
        );
    }
    if let Some(name) = private_drive_app(&settings, demo, policy) {
        let dir = bridge_dir(app.path().resource_dir().ok());
        return Some(crate::native_agent::private_drive::launch(&dir, name));
    }
    let background = std::env::var_os("VAYUN_NATIVE_BACKGROUND_READ");
    if background_reads(&settings, demo, policy, silent_mcp, background.as_deref()) {
        let dir = bridge_dir(app.path().resource_dir().ok());
        return Some(crate::native_agent::background_drive::launch(&dir));
    }
    let silent = silent_mcp && (!settings.early_start || !core.agent.duplex.requested_or_active());
    foreground_launch(&settings, demo, policy, silent, || bridge_dir(app.path().resource_dir().ok()))
}

#[cfg(any(test, not(all(windows, feature = "native-runtime"))))]
fn foreground_launch(
    settings: &Settings,
    demo: bool,
    policy: bool,
    silent_mcp: bool,
    directory: impl FnOnce() -> PathBuf,
) -> Option<Invocation> {
    if !(foreground_drive(settings, demo, policy) || (silent_mcp && dormant_early_start(settings, demo, policy))) {
        return None;
    }
    let dir = directory();
    // A Drive worker has no model service. It only needs the packaged driver.
    let mut invocation = crate::native_agent::invocation(&dir, settings, false, false);
    invocation.env.clear();
    Some(invocation)
}

fn bridge_invocation(app: &AppHandle) -> Invocation {
    // Only an admitted task can choose a worker in this build. In
    // particular, a declined selector must never look up provider keys
    // or launch the developers' Python checkout.
    if cfg!(all(windows, feature = "native-runtime")) {
        return crate::native_agent::unavailable();
    }
    let settings = app.state::<Core>().store.load();
    let dir = bridge_dir(app.path().resource_dir().ok());
    if std::env::var("VAYUN_NATIVE_AGENT").as_deref() == Ok("1") {
        return crate::native_agent::invocation(
            &dir,
            &settings,
            demo_from_env(),
            std::env::var_os("VAYUN_TASK_POLICY").is_some(),
        );
    }
    let mut invocation = invocation_for(&settings, &dir, demo_from_env(), cfg!(windows));
    invocation.env.push(("VAYUN_BAR".into(), "1".into()));
    if invocation.args.iter().any(|arg| arg == "--fake") || std::env::var_os("VAYUN_TASK_POLICY").is_some() {
        return invocation;
    }
    let task_key = key_variable(&settings.model.provider);
    // A separate voice provider only needs a Keychain lookup on an explicit preview launch.
    let preview = std::env::var("VAYUN_GPT_LIVE").as_deref() == Ok("1") && task_key != Some("OPENAI_API_KEY");
    for name in task_key.into_iter().chain(preview.then_some("OPENAI_API_KEY")) {
        if let Some(value) = keys::find_key(name, &login_env::lookup, &SystemVault) {
            invocation.env.push((name.into(), value));
        }
    }
    invocation.env.extend(settings.address_env(&login_env::lookup));
    invocation.env.extend(crate::brain::credentials(&settings, &key_lookup(&login_env::lookup, &SystemVault)));
    invocation.env.extend(voice_setup::credentials(&settings, &login_env::lookup, &SystemVault));
    invocation
}

/// Prepare a bridge off the main thread when the current mode needs a warm start.
/// If a task is active, Agent::restart postpones bridge replacement until the next task.
fn start_bridge(app: &AppHandle) {
    if cfg!(all(windows, feature = "native-runtime")) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let core = app.state::<Core>();
        let settings = core.store.load();
        prepare_bridge(&core.agent, &settings, demo_from_env());
    });
}

fn prepare_bridge(agent: &Agent, settings: &Settings, env_fake: bool) {
    // Check before Agent::start constructs an invocation and looks up credentials.
    // Agent::send reads current settings and starts the bridge on first use.
    if !defer_bridge(settings, env_fake)
        && !defer_dormant_drive(agent, settings, env_fake)
        && !handoff::defer_overlay(settings, env_fake, || agent.duplex.requested_or_active())
        && !defer_dictation(agent, settings, env_fake)
        && !inactive_demo_profile(
            settings,
            env_fake,
            std::env::var_os("VAYUN_TASK_POLICY").is_some(),
            || agent.duplex.requested_or_active(),
        ).is_some_and(|profile| handoff::defer_overlay(&profile, env_fake, || false))
    {
        agent.start(|invocation| has_what_it_needs(settings, invocation));
    }
}

/// Whether the bridge gets the key, or the server's address, its agent needs. One started without it would keep
/// failing after the key can be read, such as once the keychain is unlocked.
fn has_what_it_needs(settings: &Settings, invocation: &Invocation) -> bool {
    let given = |needed: &str| invocation.env.iter().any(|(name, _)| name == needed);
    match settings.brain() {
        _ if settings.model.is_demo() => true,
        Some(brain) => brain.needs().iter().all(|needed| given(needed)),
        None => required_variable(&settings.model.provider).is_none_or(given),
    }
}

/// Finds a variable as a model's key is found: the environment, the login shell, then the keychain.
fn key_lookup<'a>(
    shell: &'a dyn Fn(&str) -> Option<String>,
    vault: &'a dyn KeyVault,
) -> impl Fn(&str) -> Option<String> + 'a {
    move |name| keys::find_key(name, shell, vault)
}

fn window(app: &AppHandle, label: &str) -> Option<WebviewWindow> {
    app.get_webview_window(label)
}

/// A monitor's work area in logical pixels.
fn logical_work_area(monitor: &tauri::Monitor) -> Area {
    let scale = monitor.scale_factor();
    let rect = monitor.work_area();
    Area {
        x: rect.position.x as f64 / scale,
        y: rect.position.y as f64 / scale,
        w: rect.size.width as f64 / scale,
        h: rect.size.height as f64 / scale,
    }
}

fn work_area(win: &WebviewWindow) -> Option<(Area, f64)> {
    let monitor = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten())?;
    Some((logical_work_area(&monitor), monitor.scale_factor()))
}

// ponytail: exact on macOS, where tao scales each screen's points by its own factor; on Windows and Linux,
// screens with different scales leave gaps or overlaps in this space. Placing in physical pixels fixes that.
fn work_areas(win: &WebviewWindow) -> Vec<Area> {
    win.available_monitors()
        .map(|monitors| monitors.iter().map(logical_work_area).collect())
        .unwrap_or_default()
}

fn cover_screen(win: &Window) {
    if let Some(monitor) = win.primary_monitor().ok().flatten() {
        let _ = win.set_position(*monitor.position());
        let _ = win.set_size(*monitor.size());
    }
}

// ---- commands -------------------------------------------------------------

#[tauri::command]
fn send_command(app: AppHandle, window: WebviewWindow, core: tauri::State<'_, Core>, line: String) {
    if window.label() != BAR {
        return;
    }
    // Only the core answers an area agreement, and a new instruction ends one. A task another agent asked for is
    // started by the overlay while that agent's request waits, and gets no agreement. It is that agent's task only
    // when the overlay's start names the waiting request's id, and the person's when it names none. A start that
    // names a request no longer waited for is neither: it is not made, and the overlay hears so.
    let admission = core.store.load();
    if !voice_line_allowed(&line, admission.private_mode) {
        diagnostic!("Vayun: dropped a restricted command from the overlay's page");
        return;
    }
    if line.contains("set_live_voice") {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) {
            if value["type"] == "set_live_voice" {
                if value["on"] == true {
                    core.agent.duplex.request();
                } else {
                    core.agent.duplex.stop();
                }
            }
        }
    }
    let (line, asked) = remote::without_request(line);
    let reply = match handoff::claim(&line, asked.as_deref(), &core.pending_remote, Instant::now(), |reply| {
        reply.send(&remote::rejected(remote::NOT_TAKEN));
    }) {
        remote::Asker::Person => None,
        remote::Asker::Agent(reply) => Some(reply),
        remote::Asker::Lapsed(to_overlay) => {
            diagnostic!("Vayun: did not start another agent's task: its request was no longer waited for");
            let _ = app.emit_to(BAR, "agent-event", to_overlay);
            return;
        }
    };
    let Some(command) = hands::from_webview(line, move || reply, &hands_on_main(&app)) else {
        diagnostic!("Vayun: dropped a hands_ready from the overlay's page");
        return;
    };
    // A local image query is a separate read-only request. Never enrich a
    // rejected query with notes, previous window metadata or a provider.
    #[cfg(all(windows, feature = "native-runtime"))]
    let locator_query = if let Some(value) = serde_json::from_str::<serde_json::Value>(&command.line)
        .ok().filter(crate::native_agent::locator::marked)
    {
        let dir = bridge_dir(app.path().resource_dir().ok());
        let person = command.remote.is_none();
        let refused = if person {
            handoff::locator_refusal(&dir, &admission, core.agent.voiced(), &value)
        } else {
            Some(refusal::LOCATE_REMOTE)
        };
        if let Some(reason) = refused {
            if let Some((_, pending)) = command.remote {
                pending.reply.send(&remote::rejected(remote::NOT_TAKEN));
            }
            let ended = if value["steer"] == true {
                serde_json::json!({"dir":"event","type":"steer","state":"not_taken","task":value["task"]}).to_string()
            } else if person {
                serde_json::json!({"dir":"event","type":"failed","task":value["task"],
                    "reason":reason,"detail":"nothing changed"}).to_string()
            } else {
                handoff::stopped(&value)
            };
            let _ = app.emit_to(BAR, "agent-event", ended);
            return;
        }
        true
    } else { false };
    #[cfg(not(all(windows, feature = "native-runtime")))]
    let locator_query = false;
    // A task another agent started is followed in full by remote clients; one the person started or continued
    // here is theirs, and remote clients learn only where it stands.
    let mut drive_epoch = None;
    if let Some((task, follow_up)) = remote::task_admission(&command.line) {
        let remote = core.remote.lock().unwrap();
        if let Some((_, pending)) = &command.remote {
            // Never wait on a settings writer while holding the remote lock.
            let current = remote.is_some() && core.bar_inbox.lock().unwrap().generation() == pending.generation;
            if !current || pending.scope_revision.is_some_and(|r| core.handoff_scope.current(r).is_none()) {
                drop(remote);
                if current {
                    pending.reply.send(&remote::rejected(remote::NOT_TAKEN));
                }
                let stopped = handoff::stopped(&serde_json::json!({"task": task}));
                let _ = app.emit_to(BAR, "agent-event", stopped);
                return;
            }
        }
        if let Some(hub) = remote.as_ref() {
            hub.started_by(&task, command.remote.as_ref().map(|(_, pending)| &pending.reply));
            let drive = command.remote.as_ref().is_some_and(|(_, p)| matches!(p.request, RemoteAction::Begin { .. }));
            drive_epoch = core.pending_steps.lock().unwrap().begin(drive.then_some(task.as_str()));
        }
        drop(remote);
        core.history.begin(task, locator_query || admission.private_mode || !admission.keep_history, follow_up);
    } else if let Some(hub) = core.remote.lock().unwrap().as_ref() {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&command.line) {
            if matches!(value["type"].as_str(), Some("stop" | "pause" | "follow_up" | "answer")) {
                hub.cancel_form();
            }
        }
    }
    let language = crate::language::for_request(command.remote.is_some(), core.store.load().language);
    let policy = cfg!(all(windows, feature = "native-runtime")) && std::env::var_os("VAYUN_TASK_POLICY").is_some();
    let picked = admission.private_app.as_deref().filter(|_| policy);
    let line = if locator_query {
        // A search cannot acquire saved window context.
        command.line
    } else if let Some(app) = picked {
        // A task policy reads one app, so only that app's notes belong to it.
        crate::language::with_language(with_notes_of(&core, command.line, app), language)
    } else {
        let skip_notes = cfg!(all(windows, feature = "native-runtime"))
            && command.remote.is_none()
            && std::env::var("VAYUN_AGENT").is_ok_and(|v| v.trim().eq_ignore_ascii_case("classic"));
        // The worker leaves out what is not for the apps of the request or, in Private mode, for the picked app.
        let body = if skip_notes { command.line } else { with_app_notes(&core, command.line) };
        crate::language::with_language(body, language)
    };
    let queued = if let Some((_, pending)) = &command.remote {
        Queued::RemoteStart {
            line, generation: pending.generation, drive_epoch, scope_revision: pending.scope_revision,
        }
    } else {
        Queued::Command(line)
    };
    let queued = core.commands.lock().unwrap().send(queued).is_ok();
    if let Some((task, pending)) = command.remote {
        if queued {
            pending.reply.send(&serde_json::json!({ "type": "accepted", "task": task }).to_string());
        } else {
            pending.reply.send(&remote::rejected(remote::NOT_TAKEN));
            let _ = app.emit_to(BAR, "agent-event", handoff::stopped(&serde_json::json!({"task": task})));
        }
    }
}

/// The overlay did not take up another agent's task (it was still showing one): that agent hears so now.
#[tauri::command]
fn remote_declined(core: tauri::State<'_, Core>, request: String) {
    if let Some(pending) = core.pending_remote.take(&request, Instant::now()) {
        pending.reply.send(&remote::rejected(remote::NOT_TAKEN));
    }
}

/// Only the core sends input preferences, Private mode and device data. The page may not turn on
/// cloud voice while Private mode is chosen.
fn voice_line_allowed(line: &str, private_mode: bool) -> bool {
    use serde_json::Value;
    // The bridge reads one line at a time. Even a single valid object must fit on one line.
    if line.contains(['\r', '\n']) {
        return false;
    }
    let Ok(Value::Object(command)) = serde_json::from_str::<Value>(line) else {
        return false; // never accept multiple commands packed into one line
    };
    // Only Core can attach saved context, after checking the command.
    if command.contains_key("notes") || command.contains_key("front_app") {
        return false;
    }
    match command.get("type").and_then(Value::as_str) {
        Some("input_settings" | "private_mode" | "voice_pcm" | "voice_device_failed") => false,
        Some("set_live_voice") => !private_mode || command.get("on") == Some(&Value::Bool(false)),
        _ => true,
    }
}

/// A request line with the person's app notes for the bridge; without them when the notes file cannot be read.
fn with_app_notes(core: &Core, line: String) -> String {
    match notes::line_for_bridge(&line, &core.notes, || core.focus.lock().unwrap().previous_name()) {
        Ok(with_notes) => with_notes,
        Err(error) => {
            diagnostic!("Vayun: {error}");
            line
        }
    }
}

/// The same with the notes of this one app.
fn with_notes_of(core: &Core, line: String, app: &str) -> String {
    notes::line_for_app(&line, &core.notes, app).unwrap_or_else(|error| {
        diagnostic!("Vayun: {error}");
        line
    })
}

#[tauri::command]
fn place_bar(app: AppHandle, width: f64, height: f64) {
    let Some(bar) = window(&app, BAR) else { return };
    let core = app.state::<Core>();
    let appearance = core.store.load().appearance;
    // The popover hangs from the tray icon, so a spot dragged in another style does not apply to it.
    let spot = (*core.spot.lock().unwrap()).filter(|_| appearance != Appearance::Popover);
    let area = spot.and_then(|spot| nearest_area((spot.centre_x, spot.top), &work_areas(&bar)));
    let Some(area) = area.or_else(|| work_area(&bar).map(|(area, _)| area)) else {
        return;
    };
    let (w, h) = clamp_size(area, width.ceil(), height.ceil());
    let (x, y) = match (appearance, spot) {
        (Appearance::Popover, _) => match tray_icon_area(&app) {
            Some(icon) => popover_origin(icon, area, w, h),
            None => bar_origin(area, w),
        },
        (_, Some(spot)) => spot_origin(spot, area, w, h),
        (_, None) => bar_origin(area, w),
    };
    move_bar(&bar, &core, (x, y, w, h));
}

fn move_bar(bar: &WebviewWindow, core: &Core, next: Placement) {
    let mut last = core.placed.lock().unwrap();
    if !needs_move(*last, next) {
        return;
    }
    *last = Some(next);
    let (x, y, w, h) = next;
    if std::env::var_os("VAYUN_TRACE_LAYOUT").is_some() {
        diagnostic!("Vayun layout: place_bar {w}x{h} at {x},{y}");
    }
    let _ = bar.set_size(LogicalSize::new(w, h));
    let _ = bar.set_position(LogicalPosition::new(x, y));
}

#[tauri::command]
fn begin_bar_drag(core: tauri::State<'_, Core>) {
    let placed = *core.placed.lock().unwrap();
    *core.drag_from.lock().unwrap() = placed.map(spot_of);
}

/// Moves the bar by the pointer's offset from where the drag began.
#[tauri::command]
fn drag_bar(app: AppHandle, dx: f64, dy: f64) {
    let Some(bar) = window(&app, BAR) else { return };
    let core = app.state::<Core>();
    // The style can switch to the popover mid-drag; the popover stays under the tray icon.
    if core.store.load().appearance == Appearance::Popover {
        return;
    }
    let from = *core.drag_from.lock().unwrap();
    let placed = *core.placed.lock().unwrap();
    let (Some(from), Some((_, _, w, h))) = (from, placed) else {
        return;
    };
    let spot = dragged(from, dx, dy, &work_areas(&bar), w, h);
    *core.spot.lock().unwrap() = Some(spot);
    move_bar(&bar, &core, (spot.centre_x - w / 2.0, spot.top, w, h));
}

#[tauri::command]
fn end_bar_drag(core: tauri::State<'_, Core>) {
    if core.drag_from.lock().unwrap().take().is_none() {
        return;
    }
    save_spot(&core.spot_file, &core.spot);
}

/// Sends the bar back to its default place, now and after a restart.
#[tauri::command]
fn reset_bar_spot(app: AppHandle) {
    let core = app.state::<Core>();
    *core.spot.lock().unwrap() = None;
    save_spot(&core.spot_file, &core.spot);
    place_again(&app);
}

/// Places the bar again at its current size, after something other than its size changed where it goes.
fn place_again(app: &AppHandle) {
    let placed = *app.state::<Core>().placed.lock().unwrap();
    if let Some((_, _, w, h)) = placed {
        place_bar(app.clone(), w, h);
    }
}

fn save_spot(file: &SpotFile, spot: &Mutex<Option<Spot>>) {
    let spot = *spot.lock().unwrap();
    if let Err(error) = file.save(spot) {
        diagnostic!("Vayun: could not save where a window was dragged: {error}");
    }
}

fn saved_spot(file: &SpotFile) -> Option<Spot> {
    file.load().unwrap_or_else(|error| {
        diagnostic!("Vayun: ignoring a saved window spot: {error}");
        None
    })
}

#[tauri::command]
fn show_bar(app: AppHandle) {
    if let Some(bar) = window(&app, BAR) {
        let _ = bar.show();
    }
}

/// The bar's page listens for other agents' requests: those held for it go now, and the rest as they come. A start
/// held too long is turned down, not sent: its client stopped waiting. One still waited for is checked again, as on
/// its arrival: the app may have become busy, or Private mode been turned on, while it was held.
#[tauri::command]
fn bar_listening(app: AppHandle, core: tauri::State<'_, Core>) {
    let (fresh, old) = core.bar_inbox.lock().unwrap().listening(Instant::now());
    turn_down(&core, old);
    for held in fresh {
        deliver_to_bar(&app, &core, held.request);
    }
}

/// Both the initial drain and subsequent deliveries run on the UI thread. Never wait for
/// webview script execution while holding the inbox lock needed by a page load or settings change.
fn deliver_to_bar(app: &AppHandle, core: &Core, request: serde_json::Value) {
    let send = || window(app, BAR).is_some() && app.emit_to(BAR, "remote", &request).is_ok();
    if let Some(id) = request.get("request").and_then(|value| value.as_str()) {
        let settings = core.store.load();
        if let Some(line) = remote::rejection(core.agent.is_busy(), settings.shared_app()) {
            if let Some(pending) = core.pending_remote.take(id, Instant::now()) {
                pending.reply.send(&line);
            }
        } else if let Some(pending) = core.pending_remote.deliver(id, Instant::now(), || {
            // A late or declined start must not change how a newer task handles clicks.
            with_hands(app, |hands, host| hands.remote_instruction(host));
            send()
        }) {
            pending.reply.send(&remote::rejected(remote::NOT_TAKEN));
        }
    } else {
        send();
    }
}

/// Turns down the starts with these ids that still wait: the overlay will not see them.
fn turn_down(core: &Core, starts: impl IntoIterator<Item = String>) {
    for id in starts {
        if let Some(pending) = core.pending_remote.take(&id, Instant::now()) {
            pending.reply.send(&remote::rejected(remote::NOT_TAKEN));
        }
    }
}

/// A task request is held because the bar's page has not run yet. On Linux it runs only once the window is first
/// shown: show it now, as the page itself would for the task (`show_bar`, no focus), so the page runs and takes the
/// request. Elsewhere a hidden window's page runs anyway and shows the bar when it starts the task.
fn show_bar_for_held_task(app: &AppHandle) {
    if !cfg!(target_os = "linux") {
        return;
    }
    match window(app, BAR) {
        Some(bar) => {
            if let Err(error) = bar.show() {
                diagnostic!("Vayun: could not show the bar for another agent's task: {error}");
            }
        }
        None => diagnostic!("Vayun: no bar window for another agent's task"),
    }
}

#[tauri::command]
fn hide_bar(app: AppHandle) {
    if let Some(bar) = window(&app, BAR) {
        let _ = bar.hide();
    }
}

#[tauri::command]
fn take_focus(app: AppHandle, core: tauri::State<'_, Core>) {
    core.focus.lock().unwrap().remember();
    if let Some(bar) = window(&app, BAR) {
        let _ = bar.show();
        let _ = bar.set_focus();
    }
}

#[tauri::command]
fn return_focus(core: tauri::State<'_, Core>) {
    core.focus.lock().unwrap().restore();
}

#[tauri::command]
fn set_escape(app: AppHandle, on: bool) {
    let core = app.state::<Core>();
    core.escape_on.store(on, Ordering::SeqCst);
    if on {
        core.esc.lock().unwrap().reset();
    }
    sync_escape(&app);
}

/// Whether Esc should be held: for an area agreement always, for a running task unless a step presses keys.
fn esc_wanted(core: &Core) -> bool {
    key_hold::esc_wanted(
        core.escape_on.load(Ordering::SeqCst),
        core.hands_esc.load(Ordering::SeqCst),
        core.agent_keys.load(Ordering::SeqCst),
    )
}

/// Holds Esc or lets it go, as the task and the agent's current step need.
fn sync_escape(app: &AppHandle) {
    if esc_wanted(&app.state::<Core>()) {
        register_escape(app);
    } else if let Ok(shortcut) = ESCAPE.parse::<Shortcut>() {
        let _ = app.global_shortcut().unregister(shortcut);
    }
}

/// The bar window and the Esc shortcut, as the area agreement uses them.
struct HandsHost<'a>(&'a AppHandle);

impl hands::Host for HandsHost<'_> {
    fn hold_esc(&mut self) -> Result<(), String> {
        let core = self.0.state::<Core>();
        if core.agent_keys.load(Ordering::SeqCst) {
            return Err("a step is pressing keys".into());
        }
        let shortcut = ESCAPE.parse::<Shortcut>().map_err(|e| e.to_string())?;
        let registry = self.0.global_shortcut();
        if !registry.is_registered(shortcut) {
            registry.register(shortcut).map_err(|e| e.to_string())?;
        }
        core.bound.lock().unwrap().insert(shortcut.id(), "escape".into());
        core.hands_esc.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn release_esc(&mut self) -> Result<(), String> {
        let core = self.0.state::<Core>();
        core.hands_esc.store(false, Ordering::SeqCst);
        if esc_wanted(&core) {
            return Ok(());
        }
        let shortcut = ESCAPE.parse::<Shortcut>().map_err(|e| e.to_string())?;
        let registry = self.0.global_shortcut();
        if registry.is_registered(shortcut) {
            registry.unregister(shortcut).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn show(&mut self, line: &str) -> Result<(), String> {
        self.0.emit_to(BAR, "agent-event", line).map_err(|e| e.to_string())
    }

    // ponytail: Tauri only queues this for the event loop, so an error here means the queue is gone; on Windows and
    // Linux the call has not been tried on a real window.
    fn click_through(&mut self, on: bool) -> Result<(), String> {
        self.step_through(on)?;
        let app = self.0;
        app.state::<Core>().mascot_away.lock().unwrap().step_aside(on);
        place_mascot(app);
        Ok(())
    }

    // ponytail: on Linux tao makes the change a moment after this returns, and leaves a corner pixel that takes clicks.
    fn step_through(&mut self, on: bool) -> Result<(), String> {
        let bar = window(self.0, BAR).ok_or("the bar window is missing")?;
        bar.set_ignore_cursor_events(on).map_err(|e| e.to_string())
    }

    fn send(&mut self, line: &str) {
        let core = self.0.state::<Core>();
        let _ = core.commands.lock().unwrap().send(Queued::Command(line.to_string()));
    }

    fn log(&mut self, message: &str) {
        diagnostic!("Vayun: {message}");
    }

    fn clock_ms(&mut self) -> u64 {
        clock_ms()
    }

    fn put_back_at(&mut self, at_ms: u64) {
        let handle = self.0.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(at_ms.saturating_sub(clock_ms())));
            on_main_with_hands(&handle, |hands, host| hands.tick(host));
        });
    }
}

/// Runs `act` on the area agreement. Only on the main thread, where window and shortcut changes happen: the
/// shortcut calls wait for the main thread, so holding the lock anywhere else could deadlock.
fn with_hands<T>(app: &AppHandle, act: impl FnOnce(&mut Hands, &mut HandsHost<'_>) -> T) -> T {
    let core = app.state::<Core>();
    let mut hands = core.hands.lock().unwrap();
    act(&mut hands, &mut HandsHost(app))
}

/// `on_main_with_hands` as `hands::OnMain`, for the wiring that lives in `hands`.
fn hands_on_main(app: &AppHandle) -> hands::OnMain {
    let handle = app.clone();
    Arc::new(move |act| on_main_with_hands(&handle, move |hands, host| act(hands, host)))
}

/// Runs `act` on the area agreement on the main thread, from any thread.
fn on_main_with_hands(app: &AppHandle, act: impl FnOnce(&mut Hands, &mut HandsHost<'_>) + Send + 'static) {
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || with_hands(&handle, act)) {
        diagnostic!("Vayun: could not reach the main thread for the area agreement: {error}");
    }
}

/// Handles the bridge's lines about Esc. True when the line is for the core alone.
fn handle_key_line(app: &AppHandle, line: &str) -> bool {
    let core = app.state::<Core>();
    match key_hold::read(line) {
        KeyLine::Hold(task) => {
            core.agent_keys.store(true, Ordering::SeqCst);
            let handle = app.clone();
            // Shortcuts are changed on the main thread; the bridge is told only once Esc is free. While an area
            // agreement holds, Esc stays the stop key and the bridge is not told it is free.
            let _ = app.run_on_main_thread(move || {
                sync_escape(&handle);
                with_hands(&handle, |hands, host| hands.keys_let_go(&task, host));
            });
            true
        }
        seen @ (KeyLine::Free | KeyLine::Ended) => {
            if core.agent_keys.swap(false, Ordering::SeqCst) {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    handle.state::<Core>().esc.lock().unwrap().reset();
                    sync_escape(&handle);
                });
            }
            seen == KeyLine::Free
        }
        KeyLine::Other => false,
    }
}

fn register_escape(app: &AppHandle) {
    let Ok(shortcut) = ESCAPE.parse::<Shortcut>() else {
        return;
    };
    let _ = app.global_shortcut().register(shortcut);
    app.state::<Core>()
        .bound
        .lock()
        .unwrap()
        .insert(shortcut.id(), "escape".into());
}

/// Only the bar supplies frames. An auxiliary window that just started listening asks for a replay.
#[tauri::command]
fn forward_state(app: AppHandle, window: WebviewWindow, state: Option<serde_json::Value>) {
    let core = app.state::<Core>();
    if matches!(window.label(), MASCOT | INK) {
        let frame = core.overlay_frame.lock().unwrap().clone();
        if !frame.is_null() {
            let _ = app.emit_to(window.label(), "overlay-state", frame);
        }
        return;
    }
    let Some(mut next) = state.filter(|value| window.label() == BAR && value.is_object()) else {
        return;
    };
    let resize = {
        let mut last = core.overlay_frame.lock().unwrap();
        let resize = last["confirm"].is_null() != next["confirm"].is_null();
        if !resize && last["questionRight"] == true {
            next["questionRight"] = true.into();
        }
        *last = next;
        resize
    };
    if resize {
        if let Some(mascot) = app.get_webview_window(MASCOT) {
            move_mascot(&mascot, &core, MascotMove::NewFrame);
        }
    }
    // Missing WebViews replay the cached frame when they subscribe. Skip
    // the clone and Tauri serialization while neither auxiliary is in use.
    let ink = app.get_webview_window(INK);
    let mascot = app.get_webview_window(MASCOT);
    if ink.is_some() || mascot.is_some() {
        let frame = core.overlay_frame.lock().unwrap().clone();
        for target in [ink, mascot].into_iter().flatten() {
            let _ = app.emit_to(target.label(), "overlay-state", &frame);
        }
    }
}

/// The overlay's marks: the edge ring while the agent acts, and the full-screen ink only while a guide shows a mark.
#[tauri::command]
fn set_marks(app: AppHandle, core: tauri::State<'_, Core>, marks: Marks) {
    let mut held = core.marks.lock().unwrap();
    let change = ring::change(*held, marks);
    *held = marks;
    drop(held);
    if let Some(next) = change.ring {
        show_ring(&app, next);
        let_agent_click_past_mascot(&app, next);
    }
    if change.ink.is_some() {
        apply_ink(&app);
    }
}

/// Only the mascot may ask for its local artwork. Never accept a path from a web view.
#[tauri::command]
async fn mascot_sheet(window: WebviewWindow) -> Option<String> {
    if window.label() != MASCOT {
        return None;
    }
    let path = window.state::<Core>().mascot_sheet_file.clone();
    tauri::async_runtime::spawn_blocking(move || crate::mascot_sheet::load(&path))
        .await
        .ok()
        .flatten()
}

#[tauri::command]
fn mascot_clicked(app: AppHandle, review: Option<bool>) {
    shortcut_fired(&app, if review == Some(true) { "review" } else { "toggle" });
}

/// Opens the mascot's own menu at the pointer.
#[tauri::command]
fn mascot_menu(app: AppHandle, kept: tauri::State<'_, MascotMenu>) -> Result<(), String> {
    let mascot = window(&app, MASCOT).ok_or("the mascot window is missing")?;
    mascot.popup_menu(&kept.menu).map_err(|e| e.to_string())
}

/// Takes the mascot off the screen until the next start, or until its switch is turned on again.
fn hide_mascot(app: &AppHandle) {
    app.state::<Core>().mascot_away.lock().unwrap().hide();
    place_mascot(app);
}

#[tauri::command]
fn begin_mascot_drag(app: AppHandle, core: tauri::State<'_, Core>) {
    let origin = window(&app, MASCOT).and_then(|mascot| origin_of_mascot(&mascot, &core));
    *core.mascot_drag_from.lock().unwrap() = origin.map(|(x, y)| spot_of((x, y, MASCOT_PX, MASCOT_PX)));
}

/// Moves the mascot by the pointer's offset from where the drag began.
#[tauri::command]
fn drag_mascot(app: AppHandle, core: tauri::State<'_, Core>, dx: f64, dy: f64) {
    let Some(mascot) = window(&app, MASCOT) else { return };
    let Some(from) = *core.mascot_drag_from.lock().unwrap() else { return };
    let spot = dragged(from, dx, dy, &work_areas(&mascot), MASCOT_PX, MASCOT_PX);
    *core.mascot_spot.lock().unwrap() = Some(spot);
    move_mascot(&mascot, &core, MascotMove::Drag);
}

#[tauri::command]
fn end_mascot_drag(core: tauri::State<'_, Core>) {
    if core.mascot_drag_from.lock().unwrap().take().is_some() {
        save_spot(&core.mascot_spot_file, &core.mascot_spot);
    }
}

#[tauri::command]
fn get_settings(core: tauri::State<'_, Core>) -> Settings {
    core.store.load()
}

#[tauri::command]
fn save_settings(
    app: AppHandle,
    window: WebviewWindow,
    core: tauri::State<'_, Core>,
    settings: Settings,
) -> Result<(), String> {
    let settings = settings_from_page(window.label(), settings, &core.store.load())?;
    keep_settings(app, core, settings)
}

fn settings_from_page(label: &str, mut settings: Settings, before: &Settings) -> Result<Settings, String> {
    match label {
        SETTINGS => {
            // Never show a promise that this build does not keep.
            if settings.pixels_only && !before.pixels_only && !crate::settings::KEEPS_TO_PIXELS {
                return Err("“Visible pixels only” needs the Windows app without Python.".into());
            }
            if settings.decision_vision && settings.decision_provider == "builtin" {
                return Err("Select a vision-capable model before allowing window images.".into());
            }
            if settings.decision_provider != before.decision_provider
                || settings.decision_address != before.decision_address
                || settings.decision_model != before.decision_model
                || (settings.decision_vision && !before.decision_vision)
                || (settings.local_decision_model && !before.local_decision_model)
            {
                crate::decision::validate(
                    &settings.decision_provider,
                    &settings.decision_address,
                    &settings.decision_model,
                )?;
            }
        }
        WELCOME => {
            // Setup saves the model and voice. Its copy of the input switches may be stale.
            settings.confirm_all = before.confirm_all;
            settings.confirm_risky = before.confirm_risky;
            settings.pause_on_input = before.pause_on_input;
            settings.mcp_approvals = before.mcp_approvals;
            settings.local_decision_model = before.local_decision_model;
            settings.decision_vision = before.decision_vision;
            settings.decision_provider.clone_from(&before.decision_provider);
            settings.decision_model.clone_from(&before.decision_model);
            settings.decision_address.clone_from(&before.decision_address);
            settings.pixels_only = before.pixels_only;
        }
        _ => return Err("Open Settings to change these preferences.".into()),
    }
    Ok(settings.from_window(before))
}

/// Deliver only the three input switches, together, so the next decision sees one saved policy.
fn update_input_settings(
    before: &Settings,
    after: &Settings,
    send: impl FnOnce(&str) -> std::io::Result<()>,
) -> Result<(), String> {
    if before.confirm_all == after.confirm_all
        && before.confirm_risky == after.confirm_risky
        && before.pause_on_input == after.pause_on_input
    {
        return Ok(());
    }
    let line = serde_json::json!({
        "dir": "command", "type": "input_settings",
        "confirm_all": after.confirm_all, "confirm_risky": after.confirm_risky,
        "pause_on_input": after.pause_on_input,
    });
    send(&line.to_string()).map_err(|_| "Settings saved, but the running agent could not receive the changes.".into())
}

/// Saves the settings and puts what changed into effect.
fn keep_settings(app: AppHandle, core: tauri::State<'_, Core>, settings: Settings) -> Result<(), String> {
    let clashes = shortcuts::find_clashes(&shortcuts::resolve(Platform::current(), &settings.shortcuts));
    if let Some(clash) = clashes.first() {
        return Err(format!("{} is used by {}", clash.keys, clash.actions.join(" and ")));
    }
    let before = core.store.load();
    let settings = settings.with_voice_consent_since(&before);
    crate::brain::check(&before, &settings, cfg!(target_os = "linux"), &key_lookup(&login_env::lookup, &SystemVault))?;
    let scope_changed = scope_epoch::changed(&before, &settings);
    if scope_changed {
        revoke_drive_steps(&core);
    }
    {
        // Only fence the file commit. Do not hold a write lock during
        // cancellation, socket delivery, UI updates or a task callback.
        let _scope = (cfg!(all(windows, feature = "native-drive")) && scope_epoch::handoff_changed(&before, &settings))
            .then(|| core.handoff_scope.change());
        core.store.save(&settings).map_err(|e| e.to_string())?;
    }
    if settings.private_mode || !settings.keep_history {
        core.history.restrict();
    }
    if settings.private_mode {
        // A running worker is told below. This also holds without one.
        crate::native_agent::conversation::forget();
    }
    #[cfg(all(windows, feature = "native-runtime"))]
    if scope_epoch::voice_changed(&before, &settings) {
        core.agent.cancel_realtime_voice();
    }
    // Revoke a local plan before a changed provider or scope can use
    // the previous consent. Credential revocation remains cloud-only.
    if scope_epoch::planner_changed(&before, &settings) {
        core.agent.cancel_planner();
    } else if scope_epoch::handoff_changed(&before, &settings) {
        core.agent.cancel_handoff();
    }
    if !same_adviser(&before, &settings) {
        if let Some(hub) = core.remote.lock().unwrap().as_ref() {
            hub.checks.lock().unwrap().configure(&settings);
        }
    }
    if !client_forms_enabled(&settings) {
        if let Some(hub) = core.remote.lock().unwrap().as_ref() {
            hub.cancel_form();
        }
    }
    if before.private_mode != settings.private_mode {
        core.agent.duplex.stop();
        // A running task keeps its bridge until it ends: that bridge is told now, and turns cloud voice off.
        let line = serde_json::json!({ "dir": "command", "type": "private_mode", "on": settings.private_mode });
        let _ = core.agent.tell_if_running(&line.to_string());
    }
    // A busy bridge stays in place. Keep the normal restart for the next task even if the pipe failed.
    let input_update = update_input_settings(&before, &settings, |line| core.agent.tell_if_running(line));
    if before.restarts_bridge(&settings) {
        core.agent.restart();
        start_bridge(&app);
    }
    apply_look(&app, &before, &settings);
    if before.mcp_enabled != settings.mcp_enabled {
        set_remote(&app, &settings);
    }
    nudge_update_check(&core, &before, &settings);
    if before.shortcuts != settings.shortcuts {
        bind_shortcuts(&app, &settings);
    }
    let _ = app.emit("settings-changed", &settings);
    input_update
}

#[tauri::command]
fn get_bindings(core: tauri::State<'_, Core>) -> shortcuts::Bindings {
    shortcuts::resolve(Platform::current(), &core.store.load().shortcuts)
}

/// The running version, and the newer release the last check found.
#[tauri::command]
fn update_status(app: AppHandle) -> serde_json::Value {
    let available = app.state::<Core>().update.lock().unwrap().clone();
    serde_json::json!({ "current": app.package_info().version.to_string(), "available": available })
}

#[tauri::command]
fn open_update(core: tauri::State<'_, Core>) -> Result<(), String> {
    let found = core.update.lock().unwrap().clone();
    let update = found.ok_or("No update is available.")?;
    update::open_link(&update.url).map_err(|e| format!("could not open {}: {e}", update.url))
}

#[tauri::command]
fn platform() -> &'static str {
    Platform::current().name()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewEntry {
    task: String,
    request: String,
    mode: String,
    outcome: String,
    summary: String,
    steps: u32,
    #[serde(default)]
    duration_ms: Option<u64>,
}

#[tauri::command]
fn record_history(core: tauri::State<'_, Core>, entry: NewEntry) {
    let settings = core.store.load();
    if !settings.keep_history || settings.private_mode || std::env::var_os("VAYUN_TASK_POLICY").is_some() {
        return;
    }
    let task = entry.task;
    let entry = HistoryEntry {
        at_ms: now_ms(),
        request: entry.request,
        mode: entry.mode,
        outcome: entry.outcome,
        summary: entry.summary,
        steps: entry.steps,
        duration_ms: entry.duration_ms,
    };
    let _ = core.history.record(&task, &entry);
}

#[tauri::command]
fn get_app_notes(core: tauri::State<'_, Core>) -> Result<AppNotes, String> {
    core.notes.load()
}

#[tauri::command]
fn add_app_note(core: tauri::State<'_, Core>, app: String, note: String) -> Result<AppNotes, String> {
    core.notes.change(|notes| notes.add(&app, &note))
}

#[tauri::command]
fn remove_app_note(core: tauri::State<'_, Core>, app: String, index: usize) -> Result<AppNotes, String> {
    core.notes.change(|notes| notes.remove(&app, index))
}

#[tauri::command]
fn set_never_send_notes(core: tauri::State<'_, Core>, on: bool) -> Result<AppNotes, String> {
    core.notes.change(|notes| {
        notes.never_send = on;
        Ok(())
    })
}

#[tauri::command]
fn list_history(core: tauri::State<'_, Core>) -> Vec<HistoryEntry> {
    core.history.list(200)
}

#[tauri::command]
fn clear_history(core: tauri::State<'_, Core>) -> Result<(), String> {
    core.history.clear().map_err(|e| e.to_string())
}

/// Whether this provider's key was found, chosen in Settings or not. Async, so a slow login shell never holds up the
/// main thread.
#[tauri::command]
async fn key_status(provider: String) -> KeyStatus {
    key_status_of(&provider, &login_env::lookup, &SystemVault)
}

/// Names only, never a value.
#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyStatus {
    variable: Option<&'static str>,
    found: bool,
    /// Where the key is; none without one.
    source: Option<keys::KeySource>,
    /// Whether the shell gives an address for a provider without one of its own.
    address_found: bool,
    /// Whether that address is plain http on another computer, which Settings warns of.
    address_open: bool,
}

fn key_status_of(provider: &str, shell: &dyn Fn(&str) -> Option<String>, vault: &dyn KeyVault) -> KeyStatus {
    let variable = key_variable(provider);
    let source = variable.and_then(|name| keys::locate_key(name, shell, vault)).map(|(_, source)| source);
    let address = (required_variable(provider) == Some(ADDRESS_VARIABLE)).then(|| shell(ADDRESS_VARIABLE)).flatten();
    KeyStatus {
        variable,
        found: variable.is_none() || source.is_some(),
        source,
        address_open: address.as_deref().and_then(crate::decision::task_server) == Some(crate::decision::Reach::Open),
        address_found: address.is_some(),
    }
}

/// Looks again for the keys in the person's environment variables, for one set or changed while the app runs. It may ask
/// the login shell, so it runs off the async threads.
#[tauri::command]
async fn recheck_keys(app: AppHandle) -> Result<(), String> {
    let changed = tauri::async_runtime::spawn_blocking(|| {
        let mut names: Vec<&str> = PROVIDERS.iter().filter_map(|provider| provider.key_variable.as_deref()).collect();
        names.push(ADDRESS_VARIABLE);
        names.extend(crate::brain::NEEDS);
        login_env::recheck(&names)
    })
    .await
    .map_err(|error| error.to_string())?;
    if changed {
        app.state::<Core>().agent.cancel_cloud();
        app.state::<Core>().agent.restart();
        start_bridge(&app);
    }
    Ok(())
}

/// Whether each brain can be picked, and its spending cap, for Settings. Names only, never a value. Async, so a slow
/// login shell never holds up the main thread; its answers are kept for `save_settings`'s own check.
#[tauri::command]
async fn brain_status() -> BTreeMap<&'static str, crate::brain::Status> {
    crate::brain::statuses(cfg!(target_os = "linux"), &key_lookup(&login_env::lookup, &SystemVault))
}

#[tauri::command]
fn store_key(app: AppHandle, core: tauri::State<'_, Core>, variable: String, key: String) -> Result<(), String> {
    // A new credential must never carry over a previous plan's consent.
    let settings = core.store.load();
    let used = key_variable(&settings.model.provider) == Some(variable.as_str())
        || settings.brain().is_some_and(|brain| brain.needs().contains(&variable.as_str()));
    if used && !key.trim().is_empty() {
        core.agent.cancel_cloud();
    }
    keys::store_key(&SystemVault, &variable, &key)?;
    #[cfg(all(windows, feature = "native-runtime"))]
    if scope_epoch::voice_reads(&core.store.load(), &variable) {
        core.agent.cancel_realtime_voice();
    }
    core.agent.restart();
    start_bridge(&app);
    Ok(())
}

/// The status adviser never receives a task model key, and its keys never restart a running task.
#[tauri::command]
async fn decision_key_status(window: WebviewWindow, provider: String, address: String) -> Result<bool, String> {
    if window.label() != SETTINGS {
        return Err("Open Settings to check this key.".into());
    }
    tauri::async_runtime::spawn_blocking(move || crate::decision::key_status(&provider, &address, &SystemVault))
        .await
        .map_err(|_| "Could not check the decision model key.".to_string())?
}

/// Only Settings can request a probe. Decisions sends a fixed question, never task input.
#[tauri::command]
async fn test_decision_key(
    window: WebviewWindow,
    provider: String,
    address: String,
    key: String,
    model: String,
) -> Result<(), String> {
    if window.label() != SETTINGS {
        return Err("key_denied".into());
    }
    // Separate from the decision slot so a user testing a key does not block an active plan.
    static KEY_TEST: Mutex<()> = Mutex::new(());
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = KEY_TEST.try_lock().map_err(|_| "key_busy")?;
        tauri::async_runtime::block_on(crate::decision::test_key(&provider, &address, &key, &model, &SystemVault))
    })
    .await
    .map_err(|_| "key_unavailable".to_string())?
    .map_err(String::from)
}

#[tauri::command]
async fn store_decision_key(
    window: WebviewWindow,
    provider: String,
    address: String,
    key: String,
) -> Result<(), String> {
    if window.label() != SETTINGS {
        return Err("Open Settings to change this key.".into());
    }
    tauri::async_runtime::spawn_blocking(move || crate::decision::store_key(&provider, &address, &key, &SystemVault))
        .await
        .map_err(|_| "Could not save the decision model key.".to_string())?
}

/// Whether cloud voice can use this provider's key. Async, so a slow login shell never holds up the main thread.
#[tauri::command]
async fn voice_key(app: AppHandle, source: VoiceSource) -> Result<voice_setup::VoiceKey, String> {
    if cfg!(all(windows, feature = "native-runtime")) && demo_from_env() {
        return Err("Cloud voice is off in Demo mode.".into());
    }
    let settings = app.state::<Core>().store.load();
    voice_setup::provider_key(source, &settings, &login_env::lookup, &SystemVault)
}

/// The voice selected by the person. Keys never select a voice.
#[tauri::command]
async fn voice_in_use(app: AppHandle) -> VoiceSource {
    voice_setup::in_use(&app.state::<Core>().store.load())
}

/// The cloud voice to turn on as the person opens the bar, if any. Check local speech model status outside the async runtime.
#[tauri::command]
async fn voice_on_open(app: AppHandle) -> Result<Option<VoiceSource>, String> {
    if cfg!(all(windows, feature = "native-runtime")) && demo_from_env() {
        return Ok(None);
    }
    let dir = bridge_dir(app.path().resource_dir().ok());
    tauri::async_runtime::spawn_blocking(move || {
        let settings = || app.state::<Core>().store.load();
        voice_setup::provider_on_open(&dir, settings, &login_env::lookup, &SystemVault)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Keeps the voice the person picked, and with it the consent to use its key.
#[tauri::command]
fn choose_voice(app: AppHandle, core: tauri::State<'_, Core>, source: VoiceSource) -> Result<(), String> {
    if source != VoiceSource::Dictation && !voice_setup::cloud_available(source) {
        return Err(voice_setup::CLOUD_UNAVAILABLE.into());
    }
    let settings = Settings { voice_source: Some(source), ..core.store.load() };
    keep_settings(app, core, settings)
}

/// Keeps where the person left cloud voice's switch, for the next time they open the bar: on with `source`, or off.
#[tauri::command]
fn keep_voice_on(app: AppHandle, core: tauri::State<'_, Core>, source: Option<VoiceSource>) -> Result<(), String> {
    if source.is_some_and(|s| !voice_setup::cloud_available(s)) {
        return Err(voice_setup::CLOUD_UNAVAILABLE.into());
    }
    let settings = core.store.load().with_voice_on(source)?;
    keep_settings(app, core, settings)
}

/// Keeps the mode the person picked in the overlay, for the next start.
#[tauri::command]
fn keep_mode(app: AppHandle, core: tauri::State<'_, Core>, mode: OverlayMode) -> Result<(), String> {
    let settings = Settings { mode, ..core.store.load() };
    keep_settings(app, core, settings)
}

/// Keeps the picture boxes ticked for one provider.
#[tauri::command]
fn keep_voice_pictures(
    app: AppHandle,
    core: tauri::State<'_, Core>,
    source: VoiceSource,
    pictures: VoicePictures,
) -> Result<(), String> {
    let mut settings = core.store.load();
    settings.voice_pictures.insert(source, pictures);
    keep_settings(app, core, settings)
}

/// Which speech models are missing. Check the model files off the async threads.
#[tauri::command]
async fn voice_models(app: AppHandle, source: Option<VoiceSource>) -> Result<voice_setup::Models, String> {
    let dir = bridge_dir(app.path().resource_dir().ok());
    tauri::async_runtime::spawn_blocking(move || voice_setup::models_for(&dir, source))
        .await
        .map_err(|error| error.to_string())?
}

/// Fetches the missing speech models, telling every window how far it is, and `null` when it ends. The bridge looks for
/// them once, when it starts, so it starts again after.
#[tauri::command]
async fn download_voice_models(app: AppHandle, source: Option<VoiceSource>) -> Result<(), String> {
    static ONE_AT_A_TIME: tauri::async_runtime::Mutex<()> = tauri::async_runtime::Mutex::const_new(());
    let _busy = ONE_AT_A_TIME.try_lock().map_err(|_| "The speech models are already downloading.")?;
    let dir = bridge_dir(app.path().resource_dir().ok());
    let teller = app.clone();
    let ended = tauri::async_runtime::spawn_blocking(move || {
        voice_setup::download_for(&dir, source, |progress| {
            let _ = teller.emit("voice-models", progress);
        })
    })
    .await;
    let _ = app.emit("voice-models", ());
    ended.map_err(|error| error.to_string())??;
    app.state::<Core>().agent.restart();
    start_bridge(&app);
    Ok(())
}

/// How long Settings shows the last answer instead of asking again: opening the Models pane twice in a row does
/// not start the bridge's Python twice, and a backend installed meanwhile shows within a minute.
const LOCAL_MODEL_FRESH: std::time::Duration = std::time::Duration::from_secs(60);

/// The last answer and when it came. Held across the check, so calls that arrive meanwhile wait for its answer
/// instead of starting their own.
static LOCAL_MODEL_LAST: tauri::async_runtime::Mutex<Option<LocalModelAnswer>> =
    tauri::async_runtime::Mutex::const_new(None);

struct LocalModelAnswer {
    when: std::time::Instant,
    background: bool,
    answer: serde_json::Value,
}

impl LocalModelAnswer {
    fn fresh_for(&self, background: bool) -> bool {
        self.background == background && self.when.elapsed() < LOCAL_MODEL_FRESH
    }
}

/// Only Settings receives this answer. The standard Windows bundle can
/// report missing local dependencies directly. A full probe may still take
/// seconds, so check off the async threads and keep the result for a minute.
#[tauri::command]
async fn local_model_status(app: AppHandle) -> serde_json::Value {
    let mut last = LOCAL_MODEL_LAST.lock().await;
    let settings = app.state::<Core>().store.load();
    let background = cfg!(windows) && background_input(&settings, demo_from_env());
    if let Some(found) = last.as_ref().filter(|found| found.fresh_for(background)) {
        return found.answer.clone();
    }
    let dir = bridge_dir(app.path().resource_dir().ok());
    let line = tauri::async_runtime::spawn_blocking(move || {
        crate::doctor::settings_local_model(&dir, &settings.model, background)
    })
    .await;
    match line {
        Ok(line) => {
            let answer = serde_json::json!({ "status": line.status.name(), "text": line.text, "fix": line.fix });
            *last = Some(LocalModelAnswer {
                when: std::time::Instant::now(),
                background,
                answer: answer.clone(),
            });
            answer
        }
        Err(error) => {
            serde_json::json!({ "status": "warn", "text": format!("Fast local model: not checked ({error})"), "fix": null })
        }
    }
}

/// Whether the system has Vayun's login item switched on. The system is the only place that holds it.
#[tauri::command]
fn start_at_login(app: AppHandle) -> Result<bool, String> {
    login_item::for_app(&app)?
        .is_enabled()
        .map_err(|error| error.to_string())
}

/// Adds or removes Vayun's login item. The item passes no argument: a start at login is an ordinary start.
#[tauri::command]
fn set_start_at_login(app: AppHandle, on: bool) -> Result<(), String> {
    let item = login_item::for_app(&app)?;
    let done = if on { item.enable() } else { item.disable() };
    done.map_err(|error| error.to_string())
}

/// Async: listing starts the helper, which takes a moment.
#[tauri::command]
async fn list_running_apps(app: AppHandle) -> Result<Vec<String>, String> {
    let dir = bridge_dir(app.path().resource_dir().ok());
    tauri::async_runtime::spawn_blocking(move || running_apps::list(&dir))
        .await
        .map_err(|_| "Could not query running applications.".to_owned())?
}

/// Async: the check starts the helper, which takes a moment.
#[tauri::command]
async fn permission_status(app: AppHandle) -> Result<Permissions, String> {
    permissions::check(&bridge_dir(app.path().resource_dir().ok()))
}

#[tauri::command]
async fn open_permission_guide(app: AppHandle) -> Result<(), String> {
    permissions::request(&bridge_dir(app.path().resource_dir().ok()))
}

#[tauri::command]
async fn reset_permission(permission: permissions::Permission) -> Result<(), String> {
    permissions::reset(permission)
}

#[tauri::command]
fn close_welcome(app: AppHandle) {
    if let Some(welcome) = window(&app, WELCOME) {
        let _ = welcome.close();
    }
}

/// Whether the welcome window should open: the agent is missing a permission or what its model needs, or the person has
/// not seen the instructions for Demo yet, or setup on Windows and Linux.
fn needs_welcome(app: &AppHandle) -> bool {
    let granted = || permissions::check(&bridge_dir(app.path().resource_dir().ok())).is_ok_and(|given| given.all());
    let settings = app.state::<Core>().store.load();
    setup_is_needed(&settings, cfg!(target_os = "macos"), &login_env::lookup, &SystemVault, granted)
}

/// Demo clicks nothing and calls no model, so it needs neither permission nor a key.
fn setup_is_needed(
    settings: &Settings,
    mac: bool,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
    granted: impl FnOnce() -> bool,
) -> bool {
    let unseen = !settings.setup_seen && (!mac || settings.model.is_demo());
    unseen || (!settings.model.is_demo() && !(model_is_ready(settings, shell, vault) && granted()))
}

/// Whether the model in use has its key, or its address when it is a server of the person's own.
fn model_is_ready(settings: &Settings, shell: &dyn Fn(&str) -> Option<String>, vault: &dyn KeyVault) -> bool {
    match required_variable(&settings.model.provider) {
        None => true,
        Some(ADDRESS_VARIABLE) => settings.address_env(shell).is_some(),
        Some(key) => keys::find_key(key, shell, vault).is_some(),
    }
}

fn show_welcome(app: &AppHandle) {
    if let Some(existing) = window(app, WELCOME) {
        let _ = existing.show();
        let _ = existing.set_focus();
        return;
    }
    let url = WebviewUrl::App("index.html?view=welcome".into());
    // Windows and Linux list the providers with the keys found, which takes more room.
    let height = if cfg!(target_os = "macos") { 590.0 } else { 680.0 };
    let shown = WebviewWindowBuilder::new(app, WELCOME, url)
        .title("Welcome to Vayun")
        .inner_size(520.0, height)
        .resizable(false)
        .center()
        .build()
        .map(|w| w.set_focus());
    let core = app.state::<Core>();
    if shown.is_ok() && !core.store.load().setup_seen {
        if let Err(error) = core.store.mark_setup_seen() {
            diagnostic!("Vayun: could not note that setup was shown: {error}");
        }
    }
}

/// Async: building a window from a sync command can deadlock on Windows.
#[tauri::command]
async fn open_settings(app: AppHandle, pane: Option<String>) {
    show_settings(&app, pane.as_deref().unwrap_or("start"));
}

// ---- windows, tray, shortcuts ---------------------------------------------

/// The address of a page that has to know whether the agent is part of this program (`isNative` in native.ts).
fn page_url(view: &str) -> String {
    let native = cfg!(all(windows, feature = "native-runtime"));
    format!("index.html?view={view}{}", if native { "&native=1" } else { "" })
}

fn show_settings(app: &AppHandle, pane: &str) {
    if let Some(existing) = window(app, SETTINGS) {
        let _ = existing.emit("show-pane", pane);
        let _ = existing.show();
        let _ = existing.set_focus();
        return;
    }
    let url = WebviewUrl::App(page_url(&format!("settings&pane={pane}")).into());
    let _ = WebviewWindowBuilder::new(app, SETTINGS, url)
        .title("Vayun Settings")
        .inner_size(860.0, 620.0)
        .min_inner_size(720.0, 520.0)
        .build()
        .map(|w| w.set_focus());
}

/// Native glass behind the bar: vibrancy on macOS. It is square here; `round_corners` clips the whole window,
/// anti-aliased. On Windows `round_corners` draws the glass itself (glass.rs).
#[cfg(target_os = "macos")]
fn glass_effect() -> tauri::utils::config::WindowEffectsConfig {
    use tauri::window::{Effect, EffectState, EffectsBuilder};
    EffectsBuilder::new().effect(Effect::HudWindow).state(EffectState::Active).build()
}

/// Built once and kept: on Linux the menu must outlive the call that opens it.
struct MascotMenu {
    menu: Menu<tauri::Wry>,
}

fn hides_mascot(menu_choice: &str) -> bool {
    menu_choice == HIDE_MASCOT
}

fn build_mascot_menu(app: &AppHandle) -> tauri::Result<()> {
    let menu = MenuBuilder::new(app).text(HIDE_MASCOT, "Hide until next start").build()?;
    app.manage(MascotMenu { menu });
    // This hears every menu's choices, the tray's too.
    app.on_menu_event(|app, event| {
        if hides_mascot(event.id.as_ref()) {
            hide_mascot(app);
        }
    });
    Ok(())
}

fn build_ink(app: &AppHandle) -> tauri::Result<()> {
    let ink = WebviewWindowBuilder::new(app, INK, WebviewUrl::App("index.html?view=ink".into()))
        .title("Vayun ink")
        .transparent(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .focused(false)
        .focusable(false)
        .visible_on_all_workspaces(true)
        // Kept out of screen captures, so the agent never sees the overlay in its screenshots.
        .content_protected(hidden_from_capture())
        .visible(false)
        .build()?;
    let ink = ink.as_ref().window();
    above_the_dock(&ink);
    keep_click_through(&ink);
    follow_compositor(&ink);
    Ok(())
}

fn build_mascot(app: &AppHandle) -> tauri::Result<()> {
    if app.try_state::<MascotMenu>().is_none() {
        build_mascot_menu(app)?;
    }
    WebviewWindowBuilder::new(app, MASCOT, WebviewUrl::App("index.html?view=mascot".into()))
        .title("Vayun mascot")
        .transparent(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        // As for the bar: GTK keeps a window that is not resizable at least 200 pixels tall.
        .resizable(cfg!(target_os = "linux"))
        .shadow(false)
        .focused(false)
        .visible_on_all_workspaces(true)
        // Kept out of screen captures, so the agent never sees the overlay in its screenshots.
        .content_protected(hidden_from_capture())
        .accept_first_mouse(true)
        .inner_size(MASCOT_PX, MASCOT_PX)
        .visible(false)
        .build()?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Auxiliary {
    Ink,
    Mascot,
}

impl Auxiliary {
    fn pending(self, core: &Core) -> &AtomicBool {
        match self {
            Self::Ink => &core.ink_pending,
            Self::Mascot => &core.mascot_pending,
        }
    }

    // A synchronous WebView command cannot create another WebView on
    // Windows. Coalesce toggles and keep the UI and stop shortcut responsive.
    fn request(self, app: &AppHandle) {
        if !cfg!(windows) || self.pending(&app.state::<Core>()).swap(true, Ordering::AcqRel) {
            return;
        }
        let owner = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let core = owner.state::<Core>();
            let result = match self {
                Self::Ink => build_ink(&owner),
                Self::Mascot => build_mascot(&owner),
            };
            self.pending(&core).store(false, Ordering::Release);
            if let Err(error) = result {
                diagnostic!("Vayun: could not create overlay window: {error}");
                return;
            }
            // The mark or the user's preference may have changed during
            // WebView startup. Replay only the current state, on the UI thread.
            let ui = owner.clone();
            let _ = owner.run_on_main_thread(move || match self {
                Self::Ink => apply_ink(&ui),
                Self::Mascot => place_mascot(&ui),
            });
        });
    }
}

fn apply_ink(app: &AppHandle) {
    let wanted = app.state::<Core>().marks.lock().unwrap().ink;
    if let Some(ink) = app.get_webview_window(INK) {
        let ink = ink.as_ref().window();
        let _ = if wanted && see_through(&ink) { show_ink(&ink) } else { ink.hide() };
    } else if wanted {
        Auxiliary::Ink.request(app);
    }
}

// During startup the ink has no guide mark. A saved mascot preference
// determines whether a visible avatar is needed at launch.
fn initial_auxiliaries(windows: bool, mascot: bool) -> (bool, bool) {
    (!windows, !windows || mascot)
}

#[cfg(test)]
#[test]
fn cold_start_only_preloads_visible_windows_on_windows() {
    assert_eq!(initial_auxiliaries(true, false), (false, false));
    assert_eq!(initial_auxiliaries(true, true), (false, true));
    assert_eq!(initial_auxiliaries(false, false), (true, true));
    assert_eq!(initial_auxiliaries(false, true), (true, true));
}

fn build_overlay_windows(app: &AppHandle, show_mascot: bool) -> tauri::Result<()> {
    let page = if app.state::<Core>().store.0.is_none() {
        "index.html?view=bar&portable=1".into()
    } else {
        page_url("bar")
    };
    let bar = WebviewWindowBuilder::new(app, BAR, WebviewUrl::App(page.into()))
        .on_page_load(|bar, page| {
            if matches!(page.event(), tauri::webview::PageLoadEvent::Started) {
                bar.state::<Core>().bar_inbox.lock().unwrap().page_loading();
            }
        })
        .title("Vayun")
        .transparent(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .visible(false)
        .visible_on_all_workspaces(true)
        // Kept out of screen captures, so the agent never sees the overlay in its screenshots.
        .content_protected(hidden_from_capture())
        .accept_first_mouse(true)
        .inner_size(600.0, 92.0);
    #[cfg(target_os = "macos")]
    let bar = bar.effects(glass_effect());
    // On Linux a window that is not resizable stays at least 200 pixels tall (GTK), as the edge ring's strips did:
    // the bar's pill (48 px while a task acts) kept a 200 px window, and its clear lower part lay over the window
    // being worked on, so the screen stream counted that window as covered. The bar has no frame to drag it larger.
    #[cfg(target_os = "linux")]
    let bar = bar.resizable(true);
    let bar = bar.build()?;
    round_corners(&bar);
    let (ink, mascot) = initial_auxiliaries(cfg!(windows), show_mascot);
    if ink {
        build_ink(app)?;
    }
    if mascot {
        build_mascot(app)?;
    }
    Ok(())
}

fn build_ring(app: &AppHandle) -> tauri::Result<()> {
    for side in ring::SIDES {
        let strip = tauri::window::WindowBuilder::new(app, side)
            .title("Vayun ring")
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .shadow(false)
            .focused(false)
            .focusable(false)
            .visible_on_all_workspaces(true)
            // Kept out of screen captures, so the agent never sees the overlay in its screenshots.
            .content_protected(hidden_from_capture())
            .visible(false);
        // On Linux a strip that is not resizable stays at least 200 pixels thick (GTK), and one built at the default
        // 800 by 600 is pushed inside the screen's edge when placed (ring::BUILT_PX).
        // Windows also needs only a placeholder until the first mark.
        // Avoid allocating four full default-sized layered surfaces.
        #[cfg(any(windows, target_os = "linux"))]
        let strip = strip.inner_size(ring::BUILT_PX, ring::BUILT_PX);
        #[cfg(target_os = "linux")]
        let strip = strip.resizable(true);
        let strip = strip.build()?;
        above_the_dock(&strip);
        keep_click_through(&strip);
    }
    Ok(())
}

/// Shows the four edge strips in the ring's colour, or hides them. A strip is a plain window with no web view.
fn show_ring(app: &AppHandle, next: Ring) {
    let strips: Vec<Window> = ring::SIDES.iter().filter_map(|side| app.get_window(side)).collect();
    let Some(color) = next.color() else {
        for strip in &strips {
            let _ = strip.hide();
        }
        return;
    };
    let Some(screen) = strips.first().and_then(|strip| strip.primary_monitor().ok().flatten()) else {
        return;
    };
    let (at, size) = (screen.position(), screen.size());
    let rects = ring::strips(at.x, at.y, size.width, size.height, screen.scale_factor());
    for (strip, rect) in strips.iter().zip(rects) {
        let _ = strip.set_background_color(Some(color.into()));
        if !strip.is_visible().unwrap_or(false) {
            let _ = show_click_through(strip);
        }
        // Placed once it is up: at this level, showing it moves it off the top of the screen.
        let _ = strip.set_position(PhysicalPosition::new(rect.x, rect.y));
        let _ = strip.set_size(PhysicalSize::new(rect.w, rect.h));
        opaque_layer(strip);
    }
}

/// Windows: click-through makes a window layered (WS_EX_LAYERED), and a layered window that was never given its
/// layer's opacity is not drawn at all: the strips were there, took no clicks, and showed nothing. They are solid.
#[cfg(windows)]
fn opaque_layer(win: &Window) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetLayeredWindowAttributes, LWA_ALPHA};
    if let Ok(hwnd) = win.hwnd() {
        // SAFETY: the handle is this live window's; the call only sets its layer's opacity.
        unsafe { SetLayeredWindowAttributes(hwnd.0 as _, 0, 255, LWA_ALPHA) };
    }
}

#[cfg(not(windows))]
fn opaque_layer(_win: &Window) {}

/// Shows a window that never takes the mouse.
fn show_click_through(win: &Window) -> tauri::Result<()> {
    #[cfg(not(target_os = "linux"))]
    win.set_ignore_cursor_events(true)?;
    win.show()?;
    // Shown first on Linux: tao panics on click-through for a window that is not shown yet (tao#1409).
    #[cfg(target_os = "linux")]
    {
        win.set_ignore_cursor_events(true)?;
        pass_every_click(win);
    }
    Ok(())
}

/// On top of tao's click-through, which is set first and stays if this fails: an empty input shape, so the X server
/// sends the window no click at all. tao's leaves the top-left pixel taking clicks (its "empty" shape is 1 by 1 px);
/// an empty one is also what the screen stream's helper looks for before it lets an edge strip lie over the window
/// it streams (`--own-pid` in bridge/native/screen-stream-linux). Should this not apply, the helper counts the strip
/// as over the window, as before.
#[cfg(target_os = "linux")]
fn pass_every_click(win: &Window) {
    let again = win.clone();
    let queued = win.run_on_main_thread(move || {
        // At idle priority: after the show and tao's click-through, queued before this on the main loop, so that
        // neither runs after it (tao's would put its 1 by 1 px shape back).
        gtk::glib::idle_add_local_once(move || {
            use gtk::prelude::WidgetExt;
            match again.gtk_window().ok().and_then(|gtk| gtk.window()) {
                Some(window) => window.input_shape_combine_region(&gtk::cairo::Region::create(), 0, 0),
                None => diagnostic!("Vayun: {} has no X window to give an empty input shape", again.label()),
            }
        });
    });
    if let Err(error) = queued {
        diagnostic!("Vayun: could not give {} an empty input shape: {error}", win.label());
    }
}

fn show_ink(ink: &Window) -> tauri::Result<()> {
    show_click_through(ink)?;
    // Placed once it is up: at this level, showing it moves it off the top of the screen.
    cover_screen(ink);
    Ok(())
}

/// Openbox reads a click-through shape only when it changes after the window manager takes the window, which is
/// after `show` returns, so its frame would catch every click: set the shape again on the resize that follows.
#[cfg(target_os = "linux")]
fn keep_click_through(win: &Window) {
    let again = win.clone();
    win.on_window_event(move |event| {
        if let tauri::WindowEvent::Resized(_) = event {
            if again.is_visible().unwrap_or(false) {
                let _ = again.set_ignore_cursor_events(true);
                pass_every_click(&again);
            }
        }
    });
}

#[cfg(not(target_os = "linux"))]
fn keep_click_through(_win: &Window) {}

/// Without a compositor, X draws the see-through ink as a black screen over everything, so it stays hidden there.
#[cfg(target_os = "linux")]
fn see_through(ink: &Window) -> bool {
    use gtk::prelude::WidgetExt;
    ink.gtk_window()
        .is_ok_and(|window| window.screen().is_some_and(|screen| screen.is_composited()))
}

#[cfg(not(target_os = "linux"))]
fn see_through(_ink: &Window) -> bool {
    true
}

/// The compositor can stop or start while the app runs: the ink hides with it and comes back with it, if a guide
/// mark still wants it. The edge strips are solid, so they need no compositor.
#[cfg(target_os = "linux")]
fn follow_compositor(ink: &Window) {
    use gtk::prelude::WidgetExt;
    let Some(screen) = ink.gtk_window().ok().and_then(|window| window.screen()) else {
        return;
    };
    let ink = ink.clone();
    screen.connect_composited_changed(move |screen| {
        if screen.is_composited() && ink.state::<Core>().marks.lock().unwrap().ink {
            let _ = show_ink(&ink);
        } else {
            let _ = ink.hide();
        }
        place_mascot(ink.app_handle());
    });
}

#[cfg(not(target_os = "linux"))]
fn follow_compositor(_ink: &Window) {}

/// macOS window levels: the Dock draws at 20, so the ink must sit higher to mark a Dock icon.
const DOCK_LEVEL: isize = 20;
/// NSStatusWindowLevel: above the Dock, below menus and system alerts.
const INK_LEVEL: isize = 25;
/// NSPopUpMenuWindowLevel: menus must still open over the ink.
const POP_UP_MENU_LEVEL: isize = 101;
const _: () = assert!(INK_LEVEL > DOCK_LEVEL && INK_LEVEL < POP_UP_MENU_LEVEL);

/// Raises the ink and the edge strips above the Dock, so a guide circle around a Dock icon is not hidden under it.
#[cfg(target_os = "macos")]
fn above_the_dock(window: &Window) {
    let Ok(ns_window) = window.ns_window() else { return };
    let ns_window = ns_window.cast::<objc2::runtime::AnyObject>();
    if ns_window.is_null() {
        return;
    }
    // SAFETY: Tauri hands back this window's live NSWindow, and setup runs on the main thread.
    unsafe {
        let _: () = objc2::msg_send![ns_window, setLevel: INK_LEVEL];
    }
}

#[cfg(not(target_os = "macos"))]
fn above_the_dock(_window: &Window) {}

/// Matches `--radius` in glass.css, so the window's edge and the CSS border share one curve.
#[cfg(any(windows, target_os = "macos"))]
pub(crate) const BAR_RADIUS: f64 = 24.0;

/// Rounds the bar by clipping its content view's layer, which Core Animation anti-aliases at any scale.
#[cfg(target_os = "macos")]
fn round_corners(window: &WebviewWindow) {
    let Ok(ns_window) = window.ns_window() else { return };
    let ns_window = ns_window.cast::<objc2::runtime::AnyObject>();
    if ns_window.is_null() {
        return;
    }
    // SAFETY: Tauri hands back this window's live NSWindow, setup runs on the main thread, and a
    // window always has a content view.
    unsafe {
        let view: *mut objc2::runtime::AnyObject = objc2::msg_send![ns_window, contentView];
        clip_view(view);
    }
}

/// Makes the view layer-backed and clips it, and everything drawn inside it, to `BAR_RADIUS`.
///
/// # Safety
/// `view` must be a live NSView.
#[cfg(target_os = "macos")]
unsafe fn clip_view(view: *mut objc2::runtime::AnyObject) {
    let _: () = objc2::msg_send![view, setWantsLayer: true];
    let layer: *mut objc2::runtime::AnyObject = objc2::msg_send![view, layer];
    if layer.is_null() {
        return;
    }
    let _: () = objc2::msg_send![layer, setCornerRadius: BAR_RADIUS];
    let _: () = objc2::msg_send![layer, setMasksToBounds: true];
}

#[cfg(windows)]
use crate::glass::round_corners;

#[cfg(not(any(windows, target_os = "macos")))]
fn round_corners(_window: &WebviewWindow) {}

/// As `.mascot` in glass.css. Reserve space beside the picture only while a question is open.
const MASCOT_PX: f64 = 136.0;
const QUESTION_PX: f64 = 276.0;

/// Moves the bar and shows or hides the mascot, each only when its own setting changed.
fn apply_look(app: &AppHandle, before: &Settings, after: &Settings) {
    let change = before.look_change(after);
    if change.moves_bar {
        place_again(app);
    }
    if change.mascot {
        app.state::<Core>().mascot_away.lock().unwrap().switched();
        if after.show_mascot && window(app, MASCOT).is_none() {
            Auxiliary::Mascot.request(app);
        } else {
            place_mascot(app);
        }
    }
}

fn origin_of_mascot(mascot: &WebviewWindow, core: &Core) -> Option<(f64, f64)> {
    let (home, _) = work_area(mascot)?;
    let spot = *core.mascot_spot.lock().unwrap();
    Some(mascot_origin(spot, home, &work_areas(mascot), MASCOT_PX))
}

enum MascotMove {
    NewFrame,
    Show,
    Drag,
}

fn move_mascot(mascot: &WebviewWindow, core: &Core, reason: MascotMove) {
    let Some((home, _)) = work_area(mascot) else { return };
    let areas = work_areas(mascot);
    let spot = *core.mascot_spot.lock().unwrap();
    let origin = mascot_origin(spot, home, &areas, MASCOT_PX);
    let area = nearest_area((origin.0 + MASCOT_PX / 2.0, origin.1), &areas).unwrap_or(home);
    let asking = !core.overlay_frame.lock().unwrap()["confirm"].is_null();
    let extra = if asking { QUESTION_PX } else { 0.0 };
    let ((x, y, w, h), right) = mascot_frame(origin, area, MASCOT_PX, extra);
    if !matches!(reason, MascotMove::Drag) {
        let _ = mascot.set_size(LogicalSize::new(w, h));
    }
    let _ = mascot.set_position(LogicalPosition::new(x, y));
    if asking {
        let mut frame = core.overlay_frame.lock().unwrap();
        if !frame["confirm"].is_null() && (frame["questionRight"] == true) != right {
            frame["questionRight"] = right.into();
            // A newly enabled mascot may have read the pending question before placement.
            // Only the bar's frame handler already broadcasts the corrected position.
            if !matches!(reason, MascotMove::NewFrame) {
                let next = frame.clone();
                drop(frame);
                let _ = mascot.app_handle().emit_to(MASCOT, "overlay-state", next);
            }
        }
    }
}

/// Shows the mascot in its corner or where it was dragged, or hides it, as its switch, its menu and the desktop ask.
fn place_mascot(app: &AppHandle) {
    let Some(mascot) = window(app, MASCOT) else { return };
    let core = app.state::<Core>();
    let can_draw = see_through(&mascot.as_ref().window());
    let away = *core.mascot_away.lock().unwrap();
    if mascot_shows(core.store.load().show_mascot, can_draw, away) {
        move_mascot(&mascot, &core, MascotMove::Show);
        let _ = mascot.show();
        // Queued after the show, which Linux needs (tao#1409); asked here, a window just shown may still say hidden.
        let ring = core.marks.lock().unwrap().ring;
        let_clicks_past(&mascot, ring.agent_clicks());
    } else {
        let _ = mascot.hide();
    }
}

/// The agent's clicks go through the mascot while it acts; yours land on it the rest of the time.
fn let_agent_click_past_mascot(app: &AppHandle, ring: Ring) {
    let Some(mascot) = window(app, MASCOT) else { return };
    if mascot.is_visible().is_ok_and(|shown| shown) {
        let_clicks_past(&mascot, ring.agent_clicks());
    }
}

fn let_clicks_past(mascot: &WebviewWindow, on: bool) {
    if let Err(error) = mascot.set_ignore_cursor_events(on) {
        diagnostic!("Vayun: could not change whether the mascot takes clicks: {error}");
    }
    opaque_layer(&mascot.as_ref().window());
}

/// Where the tray icon is now, read from the system; none where it does not say (Linux).
fn tray_icon_area(app: &AppHandle) -> Option<Area> {
    let rect = app.tray_by_id(TRAY)?.rect().ok().flatten()?;
    let scale = window(app, BAR).and_then(|bar| bar.scale_factor().ok()).unwrap_or(1.0);
    let position = rect.position.to_logical::<f64>(scale);
    let size = rect.size.to_logical::<f64>(scale);
    Some(Area {
        x: position.x,
        y: position.y,
        w: size.width,
        h: size.height,
    })
}

/// The menu bar glyph: one colour, drawn as a template so macOS tints it for light and dark menu bars.
const TRAY_GLYPH: tauri::image::Image<'static> = tauri::include_image!("icons/tray-template.png");
/// The app icon, shown beside the name at the top of the tray menu.
const MENU_ICON: tauri::image::Image<'static> = tauri::include_image!("icons/32x32.png");

const TRAY: &str = "main";

fn tray_menu(app: &AppHandle, update: Option<&Update>) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = MenuBuilder::new(app).icon("about", "Vayun", MENU_ICON);
    let menu = match update {
        Some(update) => menu.text("update", format!("Update available: {}", update.version)),
        None => menu,
    };
    #[cfg(all(windows, feature = "native-runtime"))]
    let menu = if local_pause::enabled() {
        menu.text("local-pause", "Local pause words…")
    } else {
        menu
    };
    menu.separator()
        .text("open", "Open Vayun")
        .text("history", "History")
        .text("settings", "Settings…")
        .text("welcome", permissions::SETUP_ITEM)
        .separator()
        .text("quit", "Quit Vayun")
        .build()
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let tray = TrayIconBuilder::with_id(TRAY)
        .menu(&tray_menu(app, None)?)
        .tooltip("Vayun")
        .show_menu_on_left_click(false);
    // macOS menu bars take a template glyph; Windows trays show the full-colour app icon.
    let tray = if cfg!(target_os = "macos") {
        tray.icon_templated(TRAY_GLYPH)
    } else {
        match app.default_window_icon() {
            Some(icon) => tray.icon(icon.clone()),
            None => tray,
        }
    };
    tray.on_tray_icon_event(|tray, event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            shortcut_fired(tray.app_handle(), "toggle");
        }
    })
    .on_menu_event(|app, event| match event.id.as_ref() {
        #[cfg(all(windows, feature = "native-runtime"))]
        "local-pause" => local_pause::choose(app),
        "open" | "about" => shortcut_fired(app, "toggle"),
        "history" => show_settings(app, "history"),
        "settings" => show_settings(app, "start"),
        "welcome" => show_welcome(app),
        "update" => {
            if let Err(error) = open_update(app.state::<Core>()) {
                diagnostic!("Vayun: {error}");
            }
        }
        "quit" => quit(app),
        _ => {}
    })
    .build(app)?;
    Ok(())
}

/// Voice and the task end first, so that what a conversation cost is booked. Not on this thread: whatever hangs there,
/// the app is gone a moment later.
fn quit(app: &AppHandle) {
    #[cfg(all(windows, feature = "native-runtime"))]
    {
        let (ended, end) = std::sync::mpsc::sync_channel::<()>(1);
        let handle = app.clone();
        std::thread::spawn(move || {
            handle.state::<Core>().agent.end_voice_at_exit();
            drop(ended);
        });
        let _ = end.recv_timeout(std::time::Duration::from_millis(1500));
    }
    app.exit(0);
}

/// Keeps what the last check found and shows it in the tray menu.
fn set_update(app: &AppHandle, found: Option<Update>) {
    app.state::<Core>().update.lock().unwrap().clone_from(&found);
    let handle = app.clone();
    let shown = app.run_on_main_thread(move || {
        let menu = tray_menu(&handle, found.as_ref());
        match (handle.tray_by_id(TRAY), menu) {
            (Some(tray), Ok(menu)) => {
                if let Err(error) = tray.set_menu(Some(menu)) {
                    diagnostic!("Vayun: could not update the tray menu: {error}");
                }
            }
            (None, _) => diagnostic!("Vayun: the tray icon is missing"),
            (_, Err(error)) => diagnostic!("Vayun: could not build the tray menu: {error}"),
        }
    });
    if let Err(error) = shown {
        diagnostic!("Vayun: could not update the tray menu: {error}");
    }
}

struct UpdateHost(AppHandle);

impl update::Host for UpdateHost {
    fn checks_on(&self) -> bool {
        std::env::var_os("VAYUN_TASK_POLICY").is_none() && self.0.state::<Core>().store.load().check_updates
    }
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
    fn show(&self, update: Option<Update>) {
        set_update(&self.0, update);
    }
    fn log(&self, error: &CheckError) {
        diagnostic!("Vayun: update check: {error}");
    }
}

/// Checks for a newer release at launch and every day after, while the Settings switch is on.
fn watch_updates(app: AppHandle, nudges: mpsc::Receiver<()>) {
    let running = app.package_info().version.to_string();
    match Version::parse(&running) {
        Some(current) => update::watch(&UpdateHost(app), &Curl, current, Os::current(), &nudges, update::DAILY),
        None => diagnostic!("Vayun: not checking for updates, {running} is not a release version"),
    }
}

fn nudge_update_check(core: &Core, before: &Settings, after: &Settings) {
    if let Err(error) = update::nudge_on_change(&core.update_nudge, before.check_updates, after.check_updates) {
        diagnostic!("Vayun: the update check is not running: {error}");
    }
}

fn client_forms_enabled(settings: &Settings) -> bool {
    settings.mcp_enabled && settings.mcp_approvals && !settings.private_mode
}

// Revoke before writing the file. Even a failed save cannot revive a prior
// approval. Wait only for a delivery already in progress, never call back
// into the worker while holding the remote, pending or delivery locks.
fn revoke_drive_steps(core: &Core) {
    let (task, revoked) = {
        let _delivery = core.step_delivery.write().unwrap();
        let server = core.remote.lock().unwrap();
        let (task, revoked) = core.pending_steps.lock().unwrap().revoke();
        if let Some(hub) = server.as_ref() {
            hub.checks.lock().unwrap().clear();
            if task.is_some() {
                hub.cancel_form();
            }
        }
        (task, revoked)
    };
    if let Some(task) = task {
        for (wire, step) in &revoked {
            if let Some(lease) = step.origin.capture_lease(&task, step.id(wire)) {
                lease.store(true, Ordering::Release);
            }
        }
    }
    core.agent.cancel_drive();
    if !revoked.is_empty() {
        tauri::async_runtime::spawn_blocking(move || {
            for (wire, step) in revoked {
                step.origin.send(&scope_epoch::stopped(step.id(&wire)));
            }
        });
    }
}

/// Only the core marks a question for the client. Keep the overlay on its usual answer path.
fn show_question(app: &AppHandle, line: &str) -> bool {
    let Ok(mut event) = serde_json::from_str::<serde_json::Value>(line) else { return false };
    if event["type"] != "confirm" {
        return false;
    }
    let core = app.state::<Core>();
    if let Some(id) = event["step_id"].as_str() {
        if core.pending_steps.lock().unwrap().get(id).is_none() {
            return true; // A late question cannot open a local prompt or a client form.
        }
    }
    let private = event["id"].as_str().is_some_and(|id| id.starts_with("native-private-"));
    let form = if !private && client_forms_enabled(&core.store.load()) {
        core.remote.lock().unwrap().as_ref().and_then(|hub| {
            hub.form(&event, |id| core.pending_steps.lock().unwrap().get(id).map(|step| step.origin.clone()))
        })
    } else {
        None
    };
    if let Some(form) = form {
        event["client_form"] = true.into();
        let _ = app.emit_to(BAR, "agent-event", event.to_string());
        wait_for_client(app.clone(), form);
    } else {
        event.as_object_mut().unwrap().remove("client_form");
        let _ = app.emit_to(BAR, "agent-event", event.to_string());
    }
    true
}

fn wait_for_client(app: AppHandle, form: remote::Form) {
    tauri::async_runtime::spawn_blocking(move || {
        let decision = form.wait();
        let ui = app.clone();
        let _ = app.run_on_main_thread(move || {
            let settings = ui.state::<Core>().store.load();
            let line = form.finish(decision, client_forms_enabled(&settings));
            let _ = ui.emit_to(BAR, "agent-event", line);
        });
    });
}

fn same_adviser(before: &Settings, after: &Settings) -> bool {
    remote::decision_enabled(before) == remote::decision_enabled(after)
        && before.decision_vision == after.decision_vision
        && before.decision_provider == after.decision_provider
        && before.decision_address == after.decision_address
        && before.decision_model == after.decision_model
}

// A slow keychain or provider must never block Stop on the MCP reader or queue paid requests.
static DECISION_SLOT: Mutex<()> = Mutex::new(());

fn choose_action(app: AppHandle, check: remote::VisionCheck, reply: Reply, request: remote::VisualRequest) {
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(_slot) = DECISION_SLOT.try_lock() else { return reply.send(&check.result(-1)) };
        let core = app.state::<Core>();
        let settings = core.store.load();
        let current = || {
            let saved = core.store.load();
            same_adviser(&settings, &saved)
                && core.remote.lock().unwrap().as_ref().is_some_and(|hub| hub.viewing(&check, &reply, &request, &saved))
        };
        if !current() {
            return reply.send(&check.result(-1));
        }
        let index = tauri::async_runtime::block_on(crate::decision::choose(
            &settings.decision_provider,
            &settings.decision_address,
            &settings.decision_model,
            crate::decision::Vision { image: &request.image, goal: &check.goal, options: &check.options },
            &SystemVault,
            current,
        ));
        reply.send(&check.result(if current() { index } else { -1 }));
    });
}

fn check_status(app: AppHandle, check: remote::DecisionCheck, reply: Reply, ticket: u64) {
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(_slot) = DECISION_SLOT.try_lock() else { return reply.send(&check.result("unavailable")) };
        let core = app.state::<Core>();
        let settings = core.store.load();
        let current = || {
            remote::decision_enabled(&settings)
                && same_adviser(&settings, &core.store.load())
                && core.remote.lock().unwrap().as_ref().is_some_and(|hub| hub.checking(&check, &reply, ticket))
        };
        if !current() {
            return reply.send(&check.result("unavailable"));
        }
        let state = tauri::async_runtime::block_on(crate::decision::check(
            &settings.decision_provider,
            &settings.decision_address,
            &settings.decision_model,
            &check.labels,
            &SystemVault,
            current,
        ));
        reply.send(&check.result(if current() { state } else { "unavailable" }));
    });
}

/// Opens or closes the door for other agents. The token changes every time it opens.
fn set_remote(app: &AppHandle, settings: &Settings) {
    let core = app.state::<Core>();
    let mut remote = core.remote.lock().unwrap();
    if let Some(hub) = remote.take() {
        hub.cancel_form();
    }
    // A request from before belongs to a door that is closed now; its client is gone with it.
    core.pending_remote.clear();
    let generation = {
        let mut inbox = core.bar_inbox.lock().unwrap();
        inbox.clear();
        inbox.generation()
    };
    let _ = std::fs::remove_file(&core.mcp_file);
    if !settings.mcp_enabled || std::env::var_os("VAYUN_TASK_POLICY").is_some() {
        return;
    }
    let token = remote::new_token();
    let handle = app.clone();
    let hub = RemoteHub::start(token.clone(), move |mut action, reply| {
        let core = handle.state::<Core>();
        let scope_revision = (cfg!(all(windows, feature = "native-drive"))
            && matches!(&action, RemoteAction::RunTask { .. }))
            .then(|| core.handoff_scope.revision());
        if action.starts_task() {
            let settings = core.store.load();
            if let Some(reason) = remote::rejection(core.agent.is_busy(), settings.shared_app()) {
                return reply.send(&reason);
            }
        }
        // Switching MCP off must not race a command entering the bridge queue or a start
        // claiming the new server's pending slot. Release before any socket or UI operation.
        let server = core.remote.lock().unwrap();
        let Some(hub) = server.as_ref() else { return };
        if core.bar_inbox.lock().unwrap().generation() != generation {
            return;
        }
        if let RemoteAction::Vision(check) = action {
            let request = hub.take_vision(&check, &reply);
            drop(server);
            return match request {
                Some(request) => choose_action(handle.clone(), check, reply, request),
                None => reply.send(&check.result(-1)),
            };
        }
        if let RemoteAction::Decision(check) = action {
            let ticket = hub.take_check(&check, &reply);
            drop(server);
            return match ticket {
                Some(ticket) => check_status(handle.clone(), check, reply, ticket),
                None => reply.send(&check.result("unavailable")),
            };
        }
        if let RemoteAction::Step { task, .. } | RemoteAction::Finish { task, .. } = &action {
            if !hub.owns_task(task, &reply) {
                drop(server);
                if let RemoteAction::Step { id, .. } = &action {
                    reply.send(&serde_json::json!({"dir":"reply","type":"step_result","id":id,
                        "outcome":"no_task","note":"This connection does not own that Drive task."}).to_string());
                }
                return;
            }
        }
        if matches!(action, RemoteAction::Stop | RemoteAction::Finish { .. } | RemoteAction::SetMode(_)) {
            hub.checks.lock().unwrap().clear();
        }
        if let RemoteAction::Step { id, task, .. } = &action {
            let mut pending = core.pending_steps.lock().unwrap();
            if !pending.active(task) {
                drop(pending);
                drop(server);
                return reply.send(&scope_epoch::stopped(id));
            }
            let Some(wire) = pending.insert(id, reply) else { return };
            let epoch = pending.epoch();
            drop(pending);
            hub.checks.lock().unwrap().step(&action);
            if let (Some(wire), RemoteAction::Step { id, .. }) = (wire, &mut action) {
                *id = wire;
            }
            if let Some(line) = action.bridge_line() {
                let _ = core.commands.lock().unwrap().send(Queued::DriveStep { line, epoch });
            }
            return;
        }
        if let Some(line) = action.bridge_line() {
            let _ = core.commands.lock().unwrap().send(Queued::Command(line));
            return;
        }
        let mut request_id = None;
        if action.starts_task() {
            let start = handoff::Pending { reply, request: action.clone(), generation, scope_revision };
            match core.pending_remote.hold(start, Instant::now()) {
                Ok(id) => request_id = Some(id),
                Err(pending) => {
                    drop(server);
                    return pending.reply.send(&remote::rejected("busy"));
                }
            }
        }
        drop(server);
        if let Some(mut request) = action.overlay_request() {
            // The overlay names this id when it starts the task, or tells the core it could not.
            if let Some(id) = &request_id {
                request["request"] = id.clone().into();
            }
            // Order with bar_listening on the UI thread, without blocking the socket reader on WebView.
            let arrived = Instant::now();
            let ui = handle.clone();
            let start = request_id.clone();
            let stopping = action == RemoteAction::Stop;
            let queued = handle.run_on_main_thread(move || {
                let core = ui.state::<Core>();
                if core.bar_inbox.lock().unwrap().generation() != generation {
                    return turn_down(&core, start);
                }
                if start.as_ref().is_some_and(|id| !core.pending_remote.current(id, Instant::now())) {
                    return;
                }
                if stopping {
                    with_hands(&ui, |hands, host| hands.remote_instruction(host));
                }
                if window(&ui, BAR).is_none() {
                    return turn_down(&core, start);
                }
                let starting = start.is_some();
                let (ready, dropped) = core.bar_inbox.lock().unwrap().take(request, start, arrived);
                turn_down(&core, dropped);
                match ready {
                    Some(request) => deliver_to_bar(&ui, &core, request),
                    None if starting => show_bar_for_held_task(&ui),
                    None => {}
                }
            });
            if queued.is_err() {
                turn_down(&core, request_id);
            }
        }
    });
    match hub {
        Ok(hub) => {
            hub.checks.lock().unwrap().configure(settings);
            if remote::write_connection_file(&core.mcp_file, hub.port(), &token).is_ok() {
                *remote = Some(hub);
            }
        }
        Err(error) => diagnostic!("Vayun: could not open the MCP socket: {error}"),
    }
}

fn bind_shortcuts(app: &AppHandle, settings: &Settings) {
    let registry = app.global_shortcut();
    let core = app.state::<Core>();
    if !core.bound.lock().unwrap().is_empty() {
        let _ = registry.unregister_all();
    }
    let mut bound = core.bound.lock().unwrap();
    bound.clear();
    let resolved = shortcuts::resolve(Platform::current(), &settings.shortcuts);
    let second = shortcuts::second_open_key(Platform::current(), &resolved);
    let second = second.map(|keys| ("toggle".to_string(), keys.to_string()));
    for (action, keys) in shortcuts::global_bindings(&resolved).into_iter().chain(second) {
        match keys.parse::<Shortcut>() {
            Ok(shortcut) if registry.register(shortcut).is_ok() => {
                bound.insert(shortcut.id(), action);
            }
            _ => diagnostic!("Vayun: could not bind {keys} for {action}"),
        }
    }
    drop(bound);
    if esc_wanted(&core) {
        register_escape(app);
    }
}

fn shortcut_fired(app: &AppHandle, action: &str) {
    match action {
        "escape" => {
            // While the bar lets clicks through, Esc is the stop key the pill names: one press puts the bar back and
            // stops the bridge from here; the overlay hears it too, to show the stop.
            let handle = app.clone();
            on_main_with_hands(app, move |hands, host| {
                let press_twice = || handle.state::<Core>().esc.lock().unwrap().press(Instant::now());
                if hands.esc_pressed(press_twice, host) {
                    let _ = handle.emit_to(BAR, "shortcut", "stop");
                }
            });
        }
        other => {
            let _ = app.emit_to(BAR, "shortcut", other);
        }
    }
}

/// Checks the setup and exits instead of starting the app when the command line starts with `--doctor`.
fn check_setup_if_asked(context: &tauri::Context) {
    let command_line: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let asked = match crate::doctor::options(&command_line) {
        None => return,
        Some(Ok(asked)) => asked,
        Some(Err(message)) => {
            diagnostic!("Vayun --doctor: {message}");
            std::process::exit(2);
        }
    };
    // The folder the app's path resolver gives as its config folder, which needs a running app.
    let platform = dirs::config_dir().unwrap_or_default().join(&context.config().identifier);
    let home = std::env::var(crate::dev_home::VARIABLE).ok();
    let (config, _) = crate::dev_home::folders(home.as_deref(), platform.clone(), platform);
    let settings = FileStore::new(config.join("settings.json")).load();
    let resources = tauri::utils::platform::resource_dir(context.package_info(), &tauri::Env::default());
    let background = background_input(&settings, demo_from_env());
    std::process::exit(crate::doctor::check(
        &bridge_dir(resources.ok()),
        &settings.model,
        settings.address_env(&login_env::lookup),
        asked,
        background,
    ));
}

// An MCP client can immediately send its next task upon receiving a
// terminal frame. Order the bar's cleanup ahead of that request on the
// same UI queue. Keep socket writes off the UI thread and register a
// confirmation with the client before asking the bar to present it.
fn deliver_event(kind: &str, line: String, relay: impl FnOnce(&str), overlay: impl FnOnce(String)) {
    if matches!(kind, "done" | "failed" | "stopped") {
        overlay(line.clone());
        relay(&line);
    } else {
        relay(&line);
        overlay(line);
    }
}

#[cfg(test)]
#[test]
fn finish_reaches_the_ui_queue_before_a_client_can_start_the_next_task() {
    use std::cell::RefCell;
    for kind in ["failed", "done", "stopped", "confirm", "thinking"] {
        let order = RefCell::new(Vec::new());
        deliver_event(kind, kind.into(), |_| order.borrow_mut().push("client"), |_| order.borrow_mut().push("ui"));
        let expected = if matches!(kind, "failed" | "done" | "stopped") {
            ["ui", "client"]
        } else {
            ["client", "ui"]
        };
        assert_eq!(order.into_inner(), expected, "{kind}");
    }
}

fn manage_core(
    app: &AppHandle,
    agent: Arc<Agent>,
    commands: mpsc::Sender<Queued>,
    config: &std::path::Path,
    data: &std::path::Path,
    store: Option<FileStore>,
    mcp_file: PathBuf,
) -> mpsc::Receiver<()> {
    let spot_file = SpotFile::new(config.join("bar-spot.json"));
    let mascot_spot_file = SpotFile::new(config.join("mascot-spot.json"));
    let (nudge, nudges) = mpsc::channel::<()>();
    app.manage(Core {
        agent,
        commands: Mutex::new(commands),
        escape_on: AtomicBool::new(false),
        agent_keys: AtomicBool::new(false),
        hands_esc: AtomicBool::new(false),
        mascot_away: Mutex::default(),
        hands: Mutex::new(Hands::new()),
        store: AppSettings(store),
        history: History::new(data.join("history.jsonl")),
        notes: NotesFile::new(data.join("app-notes.json")),
        focus: Mutex::new(system_focus()),
        esc: Mutex::new(EscEsc::new()),
        bound: Mutex::new(HashMap::new()),
        remote: Mutex::new(None),
        pending_remote: remote::Waiting::default(),
        bar_inbox: Mutex::new(BarInbox::default()),
        step_delivery: std::sync::RwLock::new(()),
        pending_steps: Mutex::default(),
        handoff_scope: Default::default(),
        placed: Mutex::new(None),
        spot: Mutex::new(saved_spot(&spot_file)),
        drag_from: Mutex::new(None),
        spot_file,
        mascot_spot: Mutex::new(saved_spot(&mascot_spot_file)),
        mascot_drag_from: Mutex::new(None),
        mascot_spot_file,
        mascot_sheet_file: config.join("mascot-spritesheet.png"),
        overlay_frame: Mutex::default(),
        update: Mutex::new(None),
        update_nudge: nudge,
        mcp_file,
        ink_pending: AtomicBool::new(false),
        mascot_pending: AtomicBool::new(false),
        marks: Mutex::new(Marks::default()),
    });
    nudges
}

fn shortcut_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, shortcut, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let action = app.state::<Core>().bound.lock().unwrap().get(&shortcut.id()).cloned();
            if let Some(action) = action {
                shortcut_fired(app, &action);
            }
        })
        .build()
}

pub fn run() {
    // A stdio client never needs a WebView, the desktop resources or the Python bridge.
    let line: Vec<_> = std::env::args_os().skip(1).collect();
    if line.first().is_some_and(|arg| arg == "--native-bridge") {
        std::process::exit(crate::native_agent::offline_stdio(&line[1..]));
    }
    if let Some(code) = crate::mcp_mode::launch(&line) {
        std::process::exit(code);
    }
    let context = tauri::generate_context!();
    check_setup_if_asked(&context);
    tauri::Builder::default()
        .plugin(shortcut_plugin())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let home = std::env::var(crate::dev_home::VARIABLE).ok();
            let (config, data) = crate::dev_home::folders(
                home.as_deref(),
                app.path().app_config_dir()?,
                app.path().app_data_dir()?,
            );
            let handle = app.handle().clone();
            let sink_handle = handle.clone();
            let sink = Arc::new(move |line: String| {
                let Some(frame) = remote::BridgeFrame::parse(&line) else { return };
                if frame.kind == "live_voice" {
                    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) {
                        if value["type"] == "live_voice" && value["on"] == true {
                            sink_handle.state::<crate::voice::Voice>().stop();
                        }
                    }
                }
                // A step's answer may carry screenshots: it goes to its sender only, never to the overlay.
                if let Some(id) = frame.reply_id() {
                    let core = sink_handle.state::<Core>();
                    let _delivery = core.step_delivery.read().unwrap();
                    let Some(step) = core.pending_steps.lock().unwrap().take(id) else { return };
                    let mut line = line;
                    if step.restore(id, &mut line).is_none() {
                        return step.origin.send(&scope_epoch::stopped(step.id(id)));
                    }
                    if let Some(hub) = core.remote.lock().unwrap().as_ref() {
                        hub.checks.lock().unwrap().answered(step.id(id), &line);
                    }
                    step.origin.send(&line);
                    return;
                }
                if handle_key_line(&sink_handle, &line) {
                    return;
                }
                let relay = |line: &str| {
                    if let Some(hub) = sink_handle.state::<Core>().remote.lock().unwrap().as_ref() {
                        if matches!(frame.kind.as_str(), "paused" | "stopped" | "failed" | "done") {
                            hub.checks.lock().unwrap().clear();
                        }
                        if frame.ends_question() {
                            hub.cancel_form();
                        }
                        hub.relay(line);
                    }
                };
                let confirm = frame.kind == "confirm";
                deliver_event(&frame.kind, line, relay, |line| {
                    if hands::concerns(&line) {
                        // Restore click handling before showing the event.
                        let shown = sink_handle.clone();
                        on_main_with_hands(&sink_handle, move |hands, host| {
                            if hands.received(&line, now_ms(), host) == Received::Forward
                                && !(confirm && show_question(&shown, &line))
                            {
                                let _ = shown.emit_to(BAR, "agent-event", line);
                            }
                        });
                    } else {
                        let _ = sink_handle.emit_to(BAR, "agent-event", line);
                    }
                });
            });
            let invocation_handle = handle.clone();
            let invocation = move || bridge_invocation(&invocation_handle);
            let agent = hands::new_agent(invocation, sink, hands_on_main(&handle));
            let agent = if cfg!(all(windows, feature = "native-drive"))
                && std::env::var_os("VAYUN_NATIVE_AGENT").is_none()
                && native_drive_enabled(std::env::var_os("VAYUN_NATIVE_DRIVE").as_deref())
            {
                // The build without the bridge gets its selectors from attach.
                #[cfg(not(all(windows, feature = "native-runtime")))]
                let drive_handle = handle.clone();
                #[cfg(not(all(windows, feature = "native-runtime")))]
                let agent = agent.with_drive(move |silent_mcp| drive_invocation(&drive_handle, silent_mcp));
                if std::env::var_os("VAYUN_LOCAL_FRAME_STREAM").is_some_and(|v| v == "1") {
                    let owner = handle.clone();
                    agent.with_capture_source(Arc::new(move |task, step| {
                        let core = owner.state::<Core>();
                        let pending = core.pending_steps.lock().unwrap();
                        let request = pending.get(step)?;
                        request.origin.capture_lease(task, request.id(step))
                    }))
                } else {
                    agent
                }
            } else {
                agent
            };
            let agent = Arc::new(handoff::attach(agent, &handle));
            let (commands, queue) = mpsc::channel::<Queued>();
            let worker = agent.clone();
            let owner = handle.clone();
            std::thread::spawn(move || {
                for item in queue {
                    match item {
                        Queued::RemoteStart { line, generation, drive_epoch, scope_revision } => {
                            let core = owner.state::<Core>();
                            let current = || drive_epoch.is_none_or(|value| {
                                core.pending_steps.lock().unwrap().epoch() == value
                            });
                            let started = handoff::current(&core, generation) && current() && match scope_revision {
                                Some(revision) => core.handoff_scope.admit(revision, || worker.send_remote(&line)),
                                None => {
                                    worker.send_remote(&line);
                                    true
                                }
                            };
                            if started {
                                // A save may have raced Drive admission. No step can follow
                                // on this queue until the stale owner has been stopped.
                                if !current() {
                                    worker.cancel_drive();
                                }
                            } else {
                                let cmd = serde_json::from_str(&line).unwrap_or_default();
                                let stopped = handoff::stopped(&cmd);
                                if drive_epoch.is_some() || scope_revision.is_some() {
                                    let server = core.remote.lock().unwrap();
                                    if cmd["task"].as_str().is_some_and(|id| core.pending_steps.lock().unwrap().active(id)) {
                                        continue; // The id now belongs to a fresh begin.
                                    }
                                    if let Some(hub) = server.as_ref() {
                                        if core.bar_inbox.lock().unwrap().generation() == generation {
                                            hub.relay(&stopped);
                                        }
                                    }
                                }
                                let _ = owner.emit_to(BAR, "agent-event", stopped);
                            }
                        }
                        Queued::DriveStep { line, epoch } => {
                            if owner.state::<Core>().pending_steps.lock().unwrap().epoch() == epoch {
                                worker.send(&line);
                            }
                        }
                        Queued::Command(line) => worker.send(&line),
                    }
                }
            });
            app.manage(crate::voice::Voice::default());
            let store = FileStore::new(config.join("settings.json"));
            store.move_work_in_background();
            let mcp_file = std::env::var_os("VAYUN_MCP_FILE").map(PathBuf::from).unwrap_or(data.join("mcp.json"));
            let nudges = manage_core(&handle, agent, commands, &config, &data, Some(store), mcp_file);
            let settings = handle.state::<Core>().store.load();
            // Finish native window creation before WebView2 starts loading
            // the bar. Avoid competing with its renderer for the startup CPU
            // budget. The connection file still requires all safety UI.
            if !cfg!(windows) {
                build_overlay_windows(&handle, settings.show_mascot)?;
            }
            build_ring(&handle)?;
            build_tray(&handle)?;
            bind_shortcuts(&handle, &settings);
            if cfg!(windows) {
                build_overlay_windows(&handle, settings.show_mascot)?;
            }
            set_remote(&handle, &settings);
            let watcher = handle.clone();
            std::thread::spawn(move || watch_updates(watcher, nudges));
            place_mascot(&handle);
            start_bridge(&handle);
            if !demo_from_env() {
                // The check starts the helper and may ask the login shell for the key: off the main thread.
                let checking = handle.clone();
                std::thread::spawn(move || {
                    if needs_welcome(&checking) {
                        let shown = checking.clone();
                        let _ = checking.run_on_main_thread(move || show_welcome(&shown));
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            send_command,
            remote_declined,
            place_bar,
            begin_bar_drag,
            drag_bar,
            end_bar_drag,
            reset_bar_spot,
            show_bar,
            bar_listening,
            hide_bar,
            take_focus,
            return_focus,
            set_escape,
            permission_status,
            list_running_apps,
            local_model_status,
            start_at_login,
            set_start_at_login,
            open_permission_guide,
            reset_permission,
            close_welcome,
            forward_state,
            set_marks,
            mascot_sheet,
            mascot_clicked,
            mascot_menu,
            begin_mascot_drag,
            drag_mascot,
            end_mascot_drag,
            get_settings,
            keep_mode,
            save_settings,
            get_bindings,
            platform,
            record_history,
            list_history,
            clear_history,
            get_app_notes,
            add_app_note,
            remove_app_note,
            set_never_send_notes,
            key_status,
            recheck_keys,
            brain_status,
            store_key,
            decision_key_status,
            store_decision_key,
            test_decision_key,
            voice_key,
            choose_voice,
            voice_in_use,
            voice_on_open,
            keep_voice_on,
            keep_voice_pictures,
            voice_models,
            download_voice_models,
            open_settings,
            update_status,
            open_update,
            crate::voice::voice_status,
            crate::voice::voice_start,
            crate::voice::voice_stop,
        ])
        .run(context)
        .expect("Vayun failed to start");
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    #[test]
    fn only_its_own_menu_choice_hides_the_mascot() {
        assert!(hides_mascot(HIDE_MASCOT));
        assert!(!hides_mascot("quit"));
    }

    #[test]
    fn only_core_attaches_stored_app_notes() {
        for field in ["notes", "front_app"] {
            for kind in ["start", "follow_up"] {
                let mut msg = serde_json::json!({"dir":"command","type":kind,"text":"Notes"});
                assert!(super::voice_line_allowed(&msg.to_string(), false));
                msg[field] = serde_json::Value::Null;
                assert!(!super::voice_line_allowed(&msg.to_string(), false));
                assert!(!super::voice_line_allowed(&msg.to_string(), true));
            }
        }
    }

    #[test]
    fn the_page_cannot_say_private_mode_or_turn_cloud_voice_on_in_it() {
        let on = r#"{"dir":"command","type":"set_live_voice","on":true}"#;
        let off = r#"{"dir":"command","type":"set_live_voice","on":false}"#;
        let private = r#"{"dir":"command","type":"private_mode","on":false}"#;
        assert!(super::voice_line_allowed(on, false) && super::voice_line_allowed(off, true));
        assert!(!super::voice_line_allowed(on, true));
        for kind in ["voice_pcm", "voice_device_failed", "input_settings"] {
            let frame = serde_json::json!({"type":kind,"dir":"command"}).to_string();
            assert!(!super::voice_line_allowed(&frame, false));
            assert!(!super::voice_line_allowed(&format!("{off}\n{frame}"), false));
        }
        assert!(!super::voice_line_allowed(private, false) && !super::voice_line_allowed("private_mode{", false));
        assert!(super::voice_line_allowed(r#"{"type":"pause"}"#, true));
    }

    use super::*;

    #[test]
    fn only_explicit_mcp_consent_outside_private_mode_can_route_a_question() {
        let mut settings = Settings::default();
        assert!(!client_forms_enabled(&settings));
        settings.mcp_enabled = true;
        assert!(!client_forms_enabled(&settings));
        settings.mcp_approvals = true;
        assert!(client_forms_enabled(&settings));
        settings.private_mode = true;
        assert!(!client_forms_enabled(&settings));
        settings.private_mode = false;
        settings.mcp_enabled = false;
        assert!(!client_forms_enabled(&settings));
    }

    #[test]
    fn only_the_settings_window_can_edit_input_switches() {
        let before = Settings::default();
        let changed = Settings {
            confirm_all: false,
            confirm_risky: false,
            pause_on_input: false,
            mcp_approvals: true,
            local_decision_model: true,
            decision_provider: "ollama".into(),
            decision_model: "local-helper".into(),
            ..before.clone()
        };
        assert_eq!(settings_from_page(SETTINGS, changed.clone(), &before).unwrap(), changed);
        assert_eq!(settings_from_page(WELCOME, changed.clone(), &before).unwrap(), before);
        for label in [BAR, MASCOT, INK] {
            assert!(settings_from_page(label, changed.clone(), &before).is_err());
        }
    }

    #[test]
    fn screenshot_permission_is_separate_from_status_checks_and_scoped_to_the_adviser() {
        let old: Settings = serde_json::from_str(
            r#"{"mcpEnabled":true,"localDecisionModel":true,"decisionProvider":"ollama","decisionModel":"fixture"}"#,
        ).unwrap();
        assert!(remote::decision_enabled(&old));
        assert!(!old.decision_vision);
        let active = Settings { decision_vision: true, ..old.clone() };
        assert_eq!(settings_from_page(WELCOME, active.clone(), &old).unwrap(), old);
        assert_eq!(settings_from_page(SETTINGS, active.clone(), &old).unwrap(), active);
        assert_eq!(settings_from_page(WELCOME, old.clone(), &active).unwrap(), active);
        assert_eq!(serde_json::to_value(&active).unwrap()["decisionVision"], true);
        assert!(!old.restarts_bridge(&active));
        assert!(!same_adviser(&active, &old));
        assert!(!same_adviser(&active, &Settings { decision_model: "other".into(), ..active.clone() }));
        let invalid = Settings { decision_vision: true, ..Settings::default() };
        assert!(settings_from_page(SETTINGS, invalid, &old).is_err());
        for malformed in ["true", "yes"] {
            let s: Settings = serde_json::from_value(serde_json::json!({"decisionVision":malformed})).unwrap();
            assert!(!s.decision_vision);
        }
    }

    #[test]
    fn visible_pixels_only_is_saved_from_settings_alone_and_only_where_it_holds() {
        let off = Settings::default();
        assert!(!off.pixels_only && !serde_json::from_str::<Settings>(r#"{"pixelsOnly":"yes"}"#).unwrap().pixels_only);
        let on: Settings = serde_json::from_value(serde_json::json!({"pixelsOnly":true})).unwrap();
        assert_eq!(serde_json::to_value(&on).unwrap()["pixelsOnly"], true);
        let holds = cfg!(all(windows, feature = "native-runtime"));
        assert_eq!(on.sees_pixels_only(), holds);
        assert_eq!(settings_from_page(SETTINGS, on.clone(), &off).is_ok(), holds);
        // A file from another build may have it, and it can always be turned off.
        assert_eq!(settings_from_page(SETTINGS, on.clone(), &on).unwrap(), on);
        assert_eq!(settings_from_page(SETTINGS, off.clone(), &on).unwrap(), off);
        // Setup may have read the settings before the person changed them.
        assert_eq!(settings_from_page(WELCOME, off.clone(), &on).unwrap(), on);
        assert_eq!(settings_from_page(WELCOME, on.clone(), &off).unwrap(), off);
    }

    #[test]
    fn changing_the_status_adviser_is_independent_and_private_mode_cancels_it() {
        let before = Settings { mcp_enabled: true, local_decision_model: true, ..Settings::default() };
        let changed = Settings { decision_provider: "custom".into(), decision_model: "assistant".into(),
            decision_address: "https://example.test/api/v1".into(), ..before.clone() };
        let saved = settings_from_page(SETTINGS, changed.clone(), &before).unwrap();
        assert_eq!(saved, changed);
        assert!(!before.restarts_bridge(&saved));
        assert_eq!(before.model, saved.model);
        assert!(!same_adviser(&before, &saved));
        assert!(!same_adviser(&saved, &Settings { private_mode: true, ..saved.clone() }));
        assert!(!same_adviser(&saved, &Settings { local_decision_model: false, ..saved.clone() }));
        assert_eq!(settings_from_page(WELCOME, before.clone(), &saved).unwrap(), saved);
        let insecure = Settings { decision_address: "http://example.test".into(), ..changed };
        assert!(settings_from_page(SETTINGS, insecure, &before).is_err());
    }

    #[test]
    fn a_saved_input_change_sends_only_the_three_switches_and_only_from_the_core() {
        let before = Settings::default();
        let after = Settings { confirm_all: false, ..before.clone() };
        let mut sent = String::new();
        update_input_settings(&before, &after, |line| {
            sent = line.to_string();
            Ok(())
        })
        .unwrap();
        let fixture = include_str!("../../protocol/fixtures.jsonl")
            .lines()
            .find(|line| line.contains("\"input_settings\""))
            .unwrap();
        let parse = |line: &str| serde_json::from_str::<serde_json::Value>(line).unwrap();
        assert_eq!(parse(&sent), parse(fixture));
        assert!(remote::parse_action(&sent).is_none());
        assert!(!voice_line_allowed(&sent, false));
        for separator in ["\n", "\r", "\r\n"] {
            let nested = format!(r#"{{"type":"pause","value":{separator}{sent}{separator}}}"#);
            assert!(!voice_line_allowed(&nested, false));
        }
    }

    #[test]
    fn every_input_switch_can_report_a_delivery_failure_and_other_edits_send_nothing() {
        let before = Settings::default();
        for after in [
            Settings { confirm_all: false, ..before.clone() },
            Settings { confirm_risky: false, ..before.clone() },
            Settings { pause_on_input: false, ..before.clone() },
        ] {
            assert!(before.restarts_bridge(&after));
            for (from, to) in [(&before, &after), (&after, &before)] {
                let result = update_input_settings(from, to, |_| Err(std::io::ErrorKind::BrokenPipe.into()));
                assert!(result.is_err());
            }
        }
        let unrelated = Settings { show_mascot: !before.show_mascot, ..before.clone() };
        update_input_settings(&before, &unrelated, |_| panic!("unexpected update")).unwrap();
    }

    /// The highest alpha among the four corner pixels, and whether any pixel is fully drawn.
    fn corner_and_mark(image: &tauri::image::Image<'_>) -> (u8, bool) {
        let (w, h, rgba) = (image.width() as usize, image.height() as usize, image.rgba());
        let alpha = |x: usize, y: usize| rgba[(y * w + x) * 4 + 3];
        let corners = [alpha(0, 0), alpha(w - 1, 0), alpha(0, h - 1), alpha(w - 1, h - 1)];
        (corners.into_iter().max().unwrap(), rgba.chunks(4).any(|pixel| pixel[3] == 255))
    }

    #[test]
    fn windows_drive_is_on_by_default_with_an_explicit_rollback() {
        assert!(native_drive_enabled(None));
        assert!(native_drive_enabled(Some("1".as_ref())));
        for value in ["0", "", "off", "unknown"] {
            assert!(!native_drive_enabled(Some(value.as_ref())));
        }
    }

    #[test]
    fn demo_drive_follows_local_settings_only_in_the_simulator() {
        let demo = Settings { mcp_enabled: true, ..Settings::default() };
        for (confirm_all, confirm_risky, expected) in [
            (true, true, "all"), (true, false, "all"), (false, true, "risky"), (false, false, "off"),
        ] {
            let profile = Settings { confirm_all, confirm_risky, ..demo.clone() };
            let select = |flag| demo_drive_profile(&profile, false, false, flag);
            for flag in ["0", "", "true", "unknown"] {
                assert!(select(Some(flag.as_ref())).is_none());
            }
            assert!(demo_drive_profile(&profile, false, true, None).is_none());
            let launch = select(None);
            assert_eq!(launch.is_some(), cfg!(all(windows, feature = "native-drive")));
            if let Some(launch) = launch {
                assert!(crate::native_agent::selected(&launch));
                assert!(launch.env.is_empty() && launch.cwd.as_os_str().is_empty());
                assert_eq!(&launch.args[..3], ["--native-agent", "--fake", "--demo-drive"]);
                assert_eq!(launch.args[3..], [format!("--demo-policy={expected}")]);
                assert_eq!(select(Some("1".as_ref())).unwrap().args, launch.args[..3]);
            }
        }
        let real = Settings { mcp_enabled: true, confirm_all: false, ..configured_model() };
        assert!(demo_drive_profile(&real, false, false, None).is_none());
    }

    #[test]
    fn scripted_drive_has_a_separate_rollback_and_no_real_target() {
        let demo = Settings { mcp_enabled: true, ..Settings::default() };
        let real = Settings { mcp_enabled: true, ..configured_model() };
        let enabled = Some(std::ffi::OsStr::new("1"));
        assert!(!foreground_drive(&demo, false, false));
        assert!(scripted_drive(&real, false, false, enabled).is_none());
        assert!(scripted_drive(&demo, false, true, enabled).is_none());
        assert!(scripted_drive(&real, false, false, None).is_none());
        assert!(scripted_drive(&demo, false, true, None).is_none());
        let selective = Settings { confirm_all: false, ..demo.clone() };
        assert!(scripted_drive(&selective, false, false, None).is_none());
        assert_eq!(
            scripted_drive(&selective, false, false, enabled).is_some(),
            cfg!(all(windows, feature = "native-drive"))
        );
        for flag in ["0", "", "true", "unknown"] {
            assert!(scripted_drive(&demo, false, false, Some(flag.as_ref())).is_none());
        }
        for excluded in [
            Settings { mcp_enabled: false, ..demo.clone() },
            Settings { private_mode: true, ..demo.clone() },
            Settings { mic_on: true, ..demo.clone() },
            Settings { voice_on: Some(true), ..demo.clone() },
            Settings { early_start: true, ..demo.clone() },
            Settings { background_input: true, ..demo.clone() },
            Settings { task_model: crate::settings::TaskModel::GeminiLive, ..demo.clone() },
            Settings { task_model: crate::settings::TaskModel::QwenOmni, ..demo.clone() },
        ] {
            assert!(scripted_drive(&excluded, true, false, enabled).is_none());
            assert!(scripted_drive(&excluded, true, false, None).is_none());
            assert!(demo_drive_profile(&excluded, true, false, None).is_none());
        }
        for (settings, forced) in [(demo, false), (real, true)] {
            let selected = scripted_drive(&settings, forced, false, None);
            assert_eq!(selected, scripted_drive(&settings, forced, false, enabled));
            if !cfg!(all(windows, feature = "native-drive")) {
                assert!(selected.is_none());
                continue;
            }
            let launch = selected.unwrap();
            assert!(crate::native_agent::selected(&launch));
            assert_eq!(launch.args, ["--native-agent", "--fake", "--demo-drive"]);
            assert!(launch.cwd.as_os_str().is_empty() && launch.env.is_empty());
            assert!(!crate::native_agent::supports_local(&launch));
            assert!(!crate::native_agent::supports_cloud(&launch));
        }
    }

    #[cfg(all(windows, feature = "native-drive"))]
    #[test]
    fn scripted_drive_mcp_admission_cannot_start_a_process_or_lease_a_frame() {
        let (tx, rx) = std::sync::mpsc::channel();
        let agent = Agent::new(
            || panic!("Demo Drive must not start Python"),
            Arc::new(move |line| {
                let _ = tx.send(serde_json::from_str::<serde_json::Value>(&line).unwrap());
            }),
        )
        .with_capture_source(Arc::new(|_, _| panic!("no live frames in Demo")))
        .with_drive(|_| {
            let demo = Settings { mcp_enabled: true, ..Settings::default() };
            scripted_drive(&demo, false, false, None)
        });
        let recv = || rx.recv_timeout(std::time::Duration::from_secs(4)).unwrap();
        agent.send_remote(r#"{"dir":"command","type":"drive","task":"demo","text":"test","mode":"act"}"#);
        assert_eq!(recv()["type"], "thinking");
        agent.send(r#"{"dir":"command","type":"step","task":"demo","title":"Check","id":"s","code":"computer.app(\"Demo\").element(2).click()"}"#);
        let prompt = recv();
        assert_eq!(prompt["type"], "confirm");
        assert_eq!(prompt["step_id"], "s");
        agent.send(r#"{"dir":"command","type":"stop","task":"demo"}"#);
        assert_eq!(recv()["outcome"], "stopped");
        assert_eq!(recv()["type"], "stopped");
        assert!(!agent.is_busy());
    }

    #[cfg(all(windows, feature = "native-drive"))]
    #[test]
    fn only_local_dictation_can_supply_text_without_worker_audio() {
        let mic = Settings {
            mic_on: true,
            voice_source: Some(VoiceSource::Dictation),
            mcp_enabled: true,
            ..configured_model()
        };
        let active = foreground_profile(mic.clone(), || true);
        assert_eq!(active, mic);
        assert!(!foreground_drive(&active, false, false));
        let worker = foreground_profile(mic.clone(), || false);
        assert!(mic.mic_on);
        assert_eq!(worker, Settings { mic_on: false, ..mic.clone() });
        assert!(foreground_drive(&worker, false, false));
        assert!(!foreground_drive(&worker, false, true));
        let launch = crate::native_agent::invocation(std::path::Path::new("absent"), &worker, false, false);
        assert_eq!(launch.args, ["--native-agent"]);
        let agent = Agent::new(|| panic!("unexpected interpreter discovery"), Arc::new(|_| {}));
        prepare_bridge(&agent, &mic, false);
        agent.restart();
        prepare_bridge(&agent, &mic, false);
        let demo = Settings { model: crate::model_ref::ModelRef::demo(), ..mic.clone() };
        prepare_bridge(&agent, &demo, false);
        agent.duplex.request();
        assert!(!defer_dictation(&agent, &mic, false));
        let listening = foreground_profile(mic.clone(), || agent.duplex.requested_or_active());
        assert_eq!(listening, mic);
        assert!(agent.duplex.stop());
        assert!(defer_dictation(&agent, &mic, false));
        let start = serde_json::json!({"dir":"command","type":"start","mode":"act","task":"t","text":"Demo"});
        for live in [false, true] {
            let profile = foreground_profile(demo.clone(), || live);
            assert_eq!(scripted_drive(&profile, false, false, None).is_some(), !live);
            assert_eq!(handoff::ui_demo(&profile, false, &start, None).is_some(), !live);
        }
        for excluded in [
            Settings { voice_source: None, ..mic.clone() },
            Settings { voice_source: Some(VoiceSource::OpenAi), ..mic.clone() },
            Settings { voice_on: Some(true), ..mic.clone() },
            Settings { voice_approvals: true, ..mic.clone() },
            Settings { early_start: true, ..mic.clone() },
            Settings { private_mode: true, ..mic.clone() },
            Settings { background_input: true, ..mic.clone() },
        ] {
            assert_eq!(foreground_profile(excluded.clone(), || panic!("not a candidate")), excluded);
            assert!(!foreground_drive(&excluded, false, false));
        }
    }

    #[test]
    fn background_observation_requires_explicit_and_silent_windows_drive() {
        let base = Settings {
            mcp_enabled: true, background_input: true, pause_on_input: true, voice_approvals: false,
            ..configured_model()
        };
        let enabled = Some("1".as_ref());
        assert_eq!(background_reads(&base, false, false, true, enabled), cfg!(all(windows, feature = "native-drive")));
        for off in [None, Some("true".as_ref()), Some("0".as_ref())] {
            assert!(!background_reads(&base, false, false, true, off));
        }
        assert!(!background_reads(&base, false, false, false, enabled));
        assert!(!background_reads(&base, true, false, true, enabled));
        assert!(!background_reads(&base, false, true, true, enabled));
        for excluded in [
            Settings { private_mode:true, ..base.clone() },
            Settings { mcp_enabled:false, ..base.clone() },
            Settings { pause_on_input:false, ..base.clone() },
            Settings { voice_approvals:true, ..base.clone() },
            Settings { background_input:false, ..base.clone() },
            Settings { early_start:true, ..base.clone() },
            Settings { mic_on:true, ..base.clone() },
            Settings { voice_on:Some(true), ..base.clone() },
        ] {
            assert!(!background_reads(&excluded, false, false, true, enabled));
        }
    }

    #[test]
    fn private_drive_is_an_independent_one_app_route_without_model_credentials() {
        let base = Settings {
            mcp_enabled: true, private_mode: true, private_app: Some("Notes".into()),
            pause_on_input: true, voice_approvals:false, ..configured_model()
        };
        assert!(!foreground_drive(&base, false, false));
        assert_eq!(private_drive_app(&base, false, false), Some("Notes"));
        assert_eq!(private_drive_app(&base, true, false), None);
        assert_eq!(private_drive_app(&base, false, true), None);
        for excluded in [
            Settings { private_mode:false, ..base.clone() },
            Settings { mcp_enabled:false, ..base.clone() },
            Settings { pause_on_input:false, ..base.clone() },
            Settings { voice_approvals:true, ..base.clone() },
            Settings { background_input:true, ..base.clone() },
            Settings { early_start:true, ..base.clone() },
            Settings { mic_on:true, ..base.clone() },
            Settings { voice_on:Some(true), ..base.clone() },
        ] {
            assert_eq!(private_drive_app(&excluded, false, false), None);
        }
        let launch = crate::native_agent::private_drive::launch(std::path::Path::new("absent"),"Notes");
        assert!(launch.env.is_empty() && launch.program.as_os_str().is_empty());
        assert!(crate::native_agent::selected(&launch));
    }

    #[test]
    fn foreground_drive_handles_decisions_and_vision_without_an_interpreter() {
        let base = Settings { mcp_enabled: true, ..configured_model() };
        assert!(foreground_drive(&base, false, false));
        assert!(!foreground_drive(&base, false, true));
        assert!(!foreground_drive(&base, true, false));
        for (local_decision_model, decision_vision) in [(true, false), (true, true), (false, true)] {
            let enabled = Settings { local_decision_model, decision_vision, ..base.clone() };
            assert!(foreground_drive(&enabled, false, false));
            let launch = crate::native_agent::invocation(std::path::Path::new("bridge"), &enabled, false, false);
            assert!(crate::native_agent::selected(&launch));
            assert!(!launch.args.iter().any(|s| s == "--restricted"));
        }
        for excluded in [
            Settings { private_mode: true, ..base.clone() },
            Settings { background_input: true, ..base.clone() },
            Settings { early_start: true, ..base.clone() },
            Settings { mic_on: true, ..base.clone() },
            Settings { voice_on: Some(true), ..base.clone() },
            Settings { mcp_enabled: false, ..base.clone() },
        ] {
            assert!(!foreground_drive(&excluded, false, false));
        }
    }

    fn configured_model() -> Settings {
        Settings {
            model: crate::model_ref::ModelRef::parse("openrouter/example").unwrap(),
            ..Settings::default()
        }
    }

    #[test]
    fn first_launch_starts_the_bridge_with_fake_and_no_key_variable() {
        let settings = Settings::default();
        let invocation = invocation_for(&settings, std::path::Path::new("/bridge"), false, false);
        assert!(invocation.args.iter().any(|arg| arg == "--fake"), "{:?}", invocation.args);
        assert!(invocation
            .env
            .contains(&("VAYUN_PROVIDER".to_string(), "demo".to_string())));
        assert_eq!(key_variable(&settings.model.provider), None);
    }

    #[test]
    fn the_bridge_is_not_told_at_launch_whether_to_work_in_the_background() {
        // Each task says so with its mode (the overlay's Background mode), not the bridge's environment.
        let invocation = invocation_for(&Settings::default(), std::path::Path::new("/bridge"), false, false);
        assert!(!invocation.env.iter().any(|(name, _)| name == "VAYUN_WORK_IN_BACKGROUND"));
    }

    #[test]
    fn changing_background_input_invalidates_the_local_tool_status() {
        let old = LocalModelAnswer {
            when: std::time::Instant::now(),
            background: false,
            answer: serde_json::Value::Null,
        };
        assert!(old.fresh_for(false));
        assert!(!old.fresh_for(true));
    }

    #[test]
    fn background_input_is_opt_in_for_real_windows_tasks_only() {
        let background = |settings: &Settings, fake, windows| {
            invocation_for(settings, std::path::Path::new("/bridge"), fake, windows)
                .env
                .into_iter()
                .find(|(name, _)| name == "VAYUN_BACKGROUND_INPUT")
                .map(|(_, value)| value)
        };
        let picked = Settings { background_input: true, ..configured_model() };
        assert_eq!(background(&Settings::default(), false, true).as_deref(), Some("0"));
        assert_eq!(background(&picked, false, true).as_deref(), Some("1"));
        assert_eq!(background(&picked, true, true).as_deref(), Some("0"));
        assert_eq!(background(&picked, false, false), None);
    }

    #[test]
    fn a_spoken_task_starts_early_only_when_settings_turn_it_on() {
        let early = |settings: &Settings| {
            invocation_for(settings, std::path::Path::new("/bridge"), false, false)
                .env
                .into_iter()
                .filter(|(name, _)| name == "VAYUN_EARLY_START")
                .map(|(_, value)| value)
                .collect::<Vec<_>>()
        };
        // Always set, so a value the app was started with never overrides the switch.
        assert_eq!(early(&Settings::default()), ["0"]);
        let picked: Settings = serde_json::from_str(r#"{"earlyStart":true}"#).unwrap();
        assert_eq!(early(&picked), ["1"]);
    }

    #[test]
    fn a_bridge_is_started_early_only_with_the_key_its_agent_needs() {
        use crate::settings::TaskModel;
        let ready = |settings: &Settings, key: Option<&str>| {
            let mut invocation = invocation_for(settings, std::path::Path::new("/bridge"), false, false);
            invocation
                .env
                .extend(key.map(|name| (name.to_string(), "test-key".to_string())));
            has_what_it_needs(settings, &invocation)
        };
        let openrouter = configured_model();
        assert!(ready(&openrouter, Some("OPENROUTER_API_KEY")));
        assert!(!ready(&openrouter, None));
        assert!(!ready(&openrouter, Some("OPENAI_API_KEY")));
        let local: Settings = serde_json::from_str(r#"{"model":{"provider":"ollama","model":"qwen"}}"#).unwrap();
        assert!(ready(&local, None));
        // A server of the person's own needs its address; its key is optional.
        let custom: Settings = serde_json::from_str(r#"{"model":{"provider":"custom","model":"m"}}"#).unwrap();
        assert!(ready(&custom, Some("VAYUN_API_BASE")));
        assert!(!ready(&custom, Some("VAYUN_API_KEY")));
        // A brain replaces the configured provider: its own key counts, and the configured model's does not.
        let streaming = Settings { task_model: TaskModel::GeminiLive, ..configured_model() };
        assert!(ready(&streaming, Some("GEMINI_API_KEY")));
        assert!(!ready(&streaming, Some("OPENROUTER_API_KEY")));
        assert!(!ready(&Settings { task_model: TaskModel::QwenOmni, ..configured_model() }, Some("DASHSCOPE_API_KEY")));
        assert!(ready(&Settings { model: crate::model_ref::ModelRef::demo(), ..streaming }, None));
    }

    #[test]
    fn a_gemini_key_kept_in_the_keychain_is_enough_for_streaming() {
        use crate::settings::TaskModel;
        let streaming = Settings { task_model: TaskModel::GeminiLive, ..configured_model() };
        let vault = OneKey("GEMINI_API_KEY");
        let lookup = key_lookup(&|_| None, &vault);
        assert_eq!(crate::brain::check(&Settings::default(), &streaming, false, &lookup), Ok(()));
        let given = crate::brain::credentials(&streaming, &lookup);
        assert!(given.contains(&("GEMINI_API_KEY".into(), "test-key".into())), "{given:?}");
    }

    /// A keychain that has one key and stores nothing.
    struct OneKey(&'static str);

    impl KeyVault for OneKey {
        fn get(&self, variable: &str) -> Option<String> {
            (variable == self.0).then(|| "test-key".into())
        }
        fn set(&self, _: &str, _: &str) -> Result<(), String> {
            Err("not in this test".into())
        }
    }

    fn address_in_shell(name: &str) -> Option<String> {
        (name == ADDRESS_VARIABLE).then(|| "http://from-shell/v1".into())
    }

    #[test]
    fn the_key_status_names_the_providers_variable_and_what_was_found() {
        let status = |provider, shell: &dyn Fn(&str) -> Option<String>| {
            serde_json::to_value(key_status_of(provider, shell, &OneKey("OPENAI_API_KEY"))).unwrap()
        };
        let expected = |variable: Option<&str>, found: bool, address_found: bool| {
            let source = (found && variable.is_some()).then_some("keychain");
            // The address in this shell is plain http on another computer.
            serde_json::json!({ "variable": variable, "found": found, "source": source, "addressFound": address_found, "addressOpen": address_found })
        };
        let in_shell = |name: &str| (name == "OPENAI_API_KEY").then(|| "test-key".to_string());
        assert_eq!(status("openai", &in_shell)["source"], "environment");
        assert_eq!(status("openai", &address_in_shell), expected(Some("OPENAI_API_KEY"), true, false));
        assert_eq!(status("anthropic", &|_| None), expected(Some("ANTHROPIC_API_KEY"), false, false));
        assert_eq!(status("ollama", &|_| None), expected(None, true, false));
        assert_eq!(status("custom", &address_in_shell), expected(Some("VAYUN_API_KEY"), false, true));
        assert_eq!(status("custom", &|_| None), expected(Some("VAYUN_API_KEY"), false, false));
        for private in ["https://from-shell/v1", "http://localhost:8000/v1"] {
            let shell = |name: &str| (name == ADDRESS_VARIABLE).then(|| private.to_owned());
            let told = status("custom", &shell);
            assert_eq!((&told["addressFound"], &told["addressOpen"]), (&true.into(), &false.into()), "{private}");
        }
    }

    #[test]
    fn a_model_is_ready_with_its_key_or_the_address_of_a_persons_own_server() {
        let settings = |json: &str| serde_json::from_str::<Settings>(json).unwrap();
        let ready = |json, shell: &dyn Fn(&str) -> Option<String>, key| model_is_ready(&settings(json), shell, &OneKey(key));
        let custom = r#"{"model":{"provider":"custom","model":"m"}}"#;
        let entered = r#"{"model":{"provider":"custom","model":"m"},"customAddress":"https://my-server/v1"}"#;
        let openrouter = r#"{"model":{"provider":"openrouter","model":"m"}}"#;
        assert!(ready("{}", &|_| None, ""));
        assert!(ready(openrouter, &|_| None, "OPENROUTER_API_KEY"));
        assert!(!ready(openrouter, &address_in_shell, "OPENAI_API_KEY"));
        assert!(ready(r#"{"model":{"provider":"ollama","model":"m"}}"#, &|_| None, ""));
        assert!(!ready(custom, &|_| None, "VAYUN_API_KEY"));
        assert!(ready(custom, &address_in_shell, ""));
        assert!(ready(entered, &|_| None, ""));
    }

    #[test]
    fn setup_opens_without_a_permission_or_a_ready_model_and_once_in_demo() {
        let needed = |settings: &Settings, granted: bool, key| {
            setup_is_needed(settings, true, &|_| None, &OneKey(key), || granted)
        };
        let openrouter = configured_model();
        assert!(!needed(&openrouter, true, "OPENROUTER_API_KEY"));
        assert!(needed(&openrouter, false, "OPENROUTER_API_KEY"));
        assert!(needed(&openrouter, true, ""));
        for mac in [false, true] {
            for setup_seen in [false, true] {
                let demo = Settings { setup_seen, ..Settings::default() };
                assert_eq!(
                    setup_is_needed(&demo, mac, &|_| None, &OneKey(""), || panic!("Demo needs no permissions")),
                    !setup_seen
                );
            }
        }
    }

    #[test]
    fn setup_opens_once_off_the_mac_even_with_a_key() {
        let needed = |settings: &Settings, mac: bool, key| setup_is_needed(settings, mac, &|_| None, &OneKey(key), || true);
        let new = configured_model();
        let seen = Settings { setup_seen: true, ..configured_model() };
        assert!(needed(&new, false, "OPENROUTER_API_KEY"));
        assert!(!needed(&new, true, "OPENROUTER_API_KEY"));
        assert!(!needed(&seen, false, "OPENROUTER_API_KEY"));
        assert!(needed(&seen, false, ""));
    }

    #[test]
    fn the_bridge_runs_the_brain_only_when_settings_pick_it_outside_private_mode() {
        use crate::settings::TaskModel;
        let brain = |settings: &Settings| {
            invocation_for(settings, std::path::Path::new("/bridge"), false, false)
                .env
                .into_iter()
                .filter(|(name, _)| name == "VAYUN_BRAIN")
                .map(|(_, value)| value)
                .collect::<Vec<_>>()
        };
        // Always set, so a value the app was started with never turns it on.
        assert_eq!(brain(&Settings::default()), [""]);
        let picked = Settings { task_model: TaskModel::QwenOmni, ..configured_model() };
        assert_eq!(brain(&picked), ["qwen-omni"]);
        assert_eq!(brain(&Settings { private_mode: true, ..picked }), [""]);
        let streaming = Settings { task_model: TaskModel::GeminiLive, ..configured_model() };
        assert_eq!(brain(&streaming), ["gemini-live"]);
        assert_eq!(brain(&Settings { private_mode: true, ..streaming }), [""]);
    }

    #[test]
    fn idle_mcp_skips_bridge_setup_until_the_first_real_command() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let home = tempfile::tempdir().unwrap();
        let agent = Agent::new(
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Invocation::bridge(home.path(), false, cfg!(windows))
            },
            Arc::new(|_| {}),
        );
        let mcp = Settings { mcp_enabled: true, ..configured_model() };
        prepare_bridge(&agent, &mcp, false);
        agent.restart();
        prepare_bridge(&agent, &mcp, false);
        assert_eq!(calls.load(Ordering::SeqCst), 0, "idle startup or settings reload asked for an invocation");
        // A first task must still try to start the bridge. This directory has no interpreter.
        agent.send(r#"{"dir":"command","type":"drive","task":"first","text":"Dry run","mode":"act"}"#);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!agent.is_busy());
    }

    #[test]
    fn idle_mcp_closing_the_overlay_acknowledges_voice_off_without_launching_python() {
        let (tx, rx) = mpsc::channel();
        let agent = Agent::new(|| panic!("voice off started Python"), Arc::new(move |line| tx.send(line).unwrap()));
        agent.send(r#"{"dir":"command","type":"set_live_voice","on":false,"why":"overlay_closed"}"#);
        let event: serde_json::Value = serde_json::from_str(&rx.try_recv().unwrap()).unwrap();
        assert_eq!(event, serde_json::json!({
            "dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":""
        }));
        assert!(!agent.is_busy());
    }

    #[test]
    fn mcp_starts_without_the_builtin_agent_unless_voice_is_active() {
        let deferred = |settings: &Settings| {
            invocation_for(settings, std::path::Path::new("/bridge"), false, false)
                .env
                .iter()
                .any(|(name, value)| name == "VAYUN_DEFER_AGENT" && value == "1")
        };
        let mcp = Settings { mcp_enabled: true, ..configured_model() };
        assert!(deferred(&mcp));
        assert!(!defer_bridge(&mcp, true));
        assert!(!deferred(&configured_model()));
        assert!(!deferred(&Settings { mcp_enabled: true, ..Settings::default() }));
        assert!(!deferred(&Settings { mic_on: true, ..mcp.clone() }));
        assert!(!deferred(&Settings { early_start: true, ..mcp.clone() }));
        assert!(!deferred(&Settings { voice_on: Some(true), ..mcp.clone() }));
        assert!(!deferred(&Settings { task_model: crate::settings::TaskModel::GeminiLive, ..mcp }));
    }

    #[test]
    fn a_real_model_does_not_start_the_bridge_with_fake() {
        let invocation = invocation_for(&configured_model(), std::path::Path::new("/bridge"), false, false);
        assert!(invocation.args.iter().any(|arg| arg == "--confirm-all"));
        assert!(!invocation.args.iter().any(|arg| arg == "--fake"), "{:?}", invocation.args);
        let from_env = invocation_for(&configured_model(), std::path::Path::new("/bridge"), true, false);
        assert!(from_env.args.iter().any(|arg| arg == "--fake"));
    }

    #[test]
    fn the_tray_glyph_is_see_through_around_the_mark() {
        assert_eq!(corner_and_mark(&TRAY_GLYPH), (0, true));
    }

    #[test]
    fn the_app_icons_have_see_through_corners() {
        let large = tauri::include_image!("icons/icon.png");
        assert_eq!(corner_and_mark(&MENU_ICON), (0, true));
        assert_eq!(corner_and_mark(&large), (0, true));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_clipped_view_draws_inside_the_bar_radius() {
        use objc2::runtime::AnyObject;
        // SAFETY: the view is created here, used only here and released at the end. It runs on a test
        // thread, which AppKit does not promise to allow for NSView; it never joins a window or draws.
        unsafe {
            let view: *mut AnyObject = objc2::msg_send![objc2::class!(NSView), new];
            clip_view(view);
            let layer: *mut AnyObject = objc2::msg_send![view, layer];
            let radius: f64 = objc2::msg_send![layer, cornerRadius];
            let clipped: bool = objc2::msg_send![layer, masksToBounds];
            let _: () = objc2::msg_send![view, release];
            assert_eq!((radius, clipped), (BAR_RADIUS, true));
        }
    }
}
