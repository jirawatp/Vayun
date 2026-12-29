//! In-process task backend. The stdio adapter only runs synthetic tasks.
pub(crate) mod app_notes;
#[cfg(all(windows, feature = "native-runtime"))]
mod area;
mod aside;
#[cfg(all(windows, test))]
mod background_bench;
pub(crate) mod background_drive;
pub(crate) mod classic;
mod commitment;
#[cfg(any(windows, test))]
pub(crate) use commitment::commits;
pub(crate) mod conversation;
mod desktop;
mod drive_notice;
#[cfg(all(windows, test))]
mod dry_handoff_bench;
#[cfg(test)]
pub(crate) use desktop::read_capture;
#[cfg(any(test, all(windows, feature = "native-runtime")))]
pub(crate) use desktop::region;
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use desktop::{check_integrity, process_name};
#[cfg(all(test, windows, feature = "native-runtime"))]
pub(crate) mod fake_model;
pub(crate) mod hosted;
#[cfg(windows)]
pub(crate) use desktop::running_applications;
#[cfg(all(windows, test))]
pub(crate) use desktop::synthetic_observation;
#[cfg(any(test, all(windows, not(feature = "native-runtime"))))]
pub(crate) use desktop::WINDOWS_DRIVER_BUILD;
#[cfg(all(windows, test))]
pub(crate) use ocr::tests::SAMPLE as OCR_SAMPLE;
// A reference table. The engine asks for every read and input instead.
#[cfg(any(windows, test))]
#[cfg_attr(not(test), allow(dead_code))]
mod gate;
// Only the native build has a voice that holds a task.
#[cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]
pub(crate) mod holds;
mod input_monitor;
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) mod locator;
#[cfg(windows)]
mod ocr;
#[cfg(all(test, windows, feature = "native-runtime"))]
pub(crate) use ocr::painted;
mod planner;
#[cfg(any(test, all(windows, feature = "native-runtime")))]
mod policy;
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) mod policy_worker;
pub(crate) mod private_bar;
pub(crate) mod private_drive;
pub(crate) mod reply;
mod run_log;
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use planner::{language, takes_no_pictures};
pub(crate) use planner::{preview_goal, visual_model};
mod session;
#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod tests;
mod title;

use crate::accessibility::Door;
use crate::backend::{AgentBackend, Invocation};
use crate::mcp_native::parse_json;
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

const MAX_COMMAND: usize = 256 * 1024;
pub(crate) type NotePolicy = Arc<dyn Fn(&Value) -> bool + Send + Sync>;
pub(crate) type CaptureSource = Arc<dyn Fn(&str, &str) -> Option<Arc<AtomicBool>> + Send + Sync>;

pub(crate) fn follow_up_model(launch: &Invocation) -> Option<(&str, &str)> {
    if background_drive::planner(launch) || private_bar::requested(launch) {
        return None;
    }
    planner::overlay_model(launch, launch.args.get(1)?)
}

/// The local model that may get a previous turn again.
pub(crate) fn recap_model(launch: &Invocation) -> Option<(&str, &str)> {
    follow_up_model(launch)
        .or_else(|| private_bar::recap_model(launch))
        .or_else(|| background_drive::recap_model(launch))
}

// Keep hosted recap selection separate from local model privileges (steering,
// notes, visual previews and retries). The worker verifies the prior turn.
pub(super) fn hosted_follow_up_model(launch: &Invocation) -> Option<(&str, &str)> {
    if hosted::worker(launch)?.origin.remote() || !supports_cloud(launch) {
        return None;
    }
    // Checked just now: a provider, a model and, for the person's own server, its address.
    let [(_, provider), (_, model), ..] = launch.env.as_slice() else {
        return None;
    };
    Some((provider, model))
}

#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn bar_follow_up(command: &Value) -> bool {
    session::valid_recap(command)
}

pub(crate) fn visual_start(command: &Value) -> bool {
    overlay_start(command, "act")
}

fn dry_handoff_config(launch: &Invocation) -> bool {
    launch.args == ["--native-agent", "--local-dry"] && planner::overlay_model(launch, "--local-dry").is_some()
}

// A Core marker, never a planner capability or a flag accepted on the wire.
pub(crate) const TEXT_HANDOFF: &str = "--handoff-text";

pub(crate) fn text_handoff_requested(launch: &Invocation) -> bool {
    launch.args.iter().any(|arg| arg.starts_with(TEXT_HANDOFF))
}

pub(crate) fn text_handoff_profile(launch: &Invocation) -> bool {
    // In Private mode the picked app follows the marker. It is data, and only
    // the worker that starts with it can use it.
    let scope = match launch.args.as_slice() {
        [native, flag, scope @ ..] if native == "--native-agent" && flag == TEXT_HANDOFF => scope,
        _ => return false,
    };
    let confined = match scope {
        [] => true,
        [app] => cfg!(feature = "native-runtime") && private_bar::usable(app),
        _ => false,
    };
    cfg!(all(windows, feature = "native-drive"))
        && confined
        && planner::keyless_model(launch)
            .is_some_and(|(id, _)| crate::providers::find(id).is_some_and(|p| p.key_variable.is_none()))
}

// The marker is internal to the selected MCP worker. It is never passed to
// the planner, accepted from the wire or interpreted as a language option.
pub(crate) const HANDOFF_PLAN: &str = "--handoff-plan";

pub(crate) fn handoff_plan_requested(launch: &Invocation) -> bool {
    launch
        .args
        .iter()
        .any(|arg| arg == HANDOFF_PLAN || arg.starts_with("--handoff-plan="))
}

fn visual_handoff_profile(launch: &Invocation) -> bool {
    cfg!(all(windows, feature = "native-runtime"))
        && launch.args == ["--native-agent", "--local-visual"]
        && visual_model(launch)
            .is_some_and(|(id, _)| crate::providers::find(id).is_some_and(|p| p.key_variable.is_none()))
}

fn unpack_visual_handoff(launch: &Invocation) -> io::Result<Invocation> {
    if launch.args != ["--native-agent", "--local-visual", HANDOFF_PLAN] {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut local = launch.clone();
    local.args.pop();
    if !visual_handoff_profile(&local) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(local)
}

pub(crate) fn dry_start(command: &Value) -> bool {
    overlay_start(command, "dry")
}

pub(crate) fn overlay_start(command: &Value, mode: &str) -> bool {
    command["dir"] == "command"
        && command["type"] == "start"
        && command["mode"] == mode
        && command["task"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && id.len() <= 256 && id.trim() == id && !id.chars().any(char::is_control))
        && command["text"].as_str().is_some_and(preview_goal)
        && command["ui"]
            .as_array()
            .is_some_and(|ui| matches!(ui.as_slice(), [item] if item == "confirm_picture"))
        && command.get("background").is_none_or(|v| v == false)
        && command.as_object().is_some_and(|fields| {
            fields.keys().all(|field| {
                matches!(
                    field.as_str(),
                    "dir" | "type" | "task" | "mode" | "text" | "ui" | "background"
                )
            })
        })
}

/// Build this configuration before any interpreter discovery, provider key
/// lookup or voice setup. An in-process invocation has no child program.
pub(crate) fn invocation(
    dir: &std::path::Path,
    settings: &crate::settings::Settings,
    demo: bool,
    policy: bool,
) -> Invocation {
    let mut invocation = Invocation {
        program: Default::default(),
        args: vec!["--native-agent".into()],
        cwd: dir.to_owned(),
        env: settings.model.env().into_iter().collect(),
    };
    if demo || settings.model.is_demo() {
        invocation.args.push("--fake".into());
    }
    if !settings.pause_on_input {
        invocation.args.push(KEEP_ON.into());
    }
    if settings.private_mode
        || settings.brain().is_some()
        || settings.voice_on == Some(true)
        || settings.mic_on
        || policy
    {
        invocation.args.push("--restricted".into());
    } else if settings.model.provider == "custom" {
        if let Some(address) = &settings.custom_address {
            invocation
                .env
                .push((crate::providers::ADDRESS_VARIABLE.into(), address.clone()));
        }
    }
    invocation
}

// No environment or directory can turn this sentinel into an execution
// path. Engine::begin rejects it before accessing a model or a device.
pub(crate) fn unavailable() -> Invocation {
    Invocation {
        program: Default::default(),
        args: vec!["--native-agent".into(), "--restricted".into()],
        cwd: Default::default(),
        env: Vec::new(),
    }
}

pub(crate) fn selected(launch: &Invocation) -> bool {
    launch.program.as_os_str().is_empty() && launch.args.first().is_some_and(|arg| arg == "--native-agent")
}

/// The person's switch for pausing on their own input. It is a setting, not
/// a kind of worker, so a profile is checked without it. Core puts it right
/// after the first argument. Anywhere else, or twice, it is an unknown flag.
pub(crate) const KEEP_ON: &str = "--no-pause-on-input";

/// A model that gets no pictures reads the controls of a window as text. That
/// is what it reads, not a kind of worker either. Core puts it right behind
/// the person's switch. A hosted worker has `hosted::CONTROLS` instead.
pub(crate) const LISTS: &str = "--window-controls";

/// This worker for one background window may ask to take over the person's
/// mouse and keyboard for a step. Core adds it for the bar's Background mode,
/// unless input goes directly to controls: then nothing else may be used.
pub(crate) const TAKE_OVER: &str = "--may-take-over";

/// A model that gets a picture of each approved window also gets the window's
/// controls, each with a number. The questions of this worker say so. Core
/// puts it where the one for lists stands in a worker without pictures.
pub(crate) const NUMBERS: &str = "--picture-controls";

/// **Visible pixels only**: this worker never asks a program for its controls
/// and never works in a covered window. Core adds it last, to whatever worker
/// a route chose, and it can only take something away.
pub(crate) const PIXELS: &str = "--visible-pixels-only";

const SWITCHES: [&str; 5] = [KEEP_ON, LISTS, NUMBERS, TAKE_OVER, PIXELS];

/// Where the kind of worker stands, behind the switches.
fn kind_at(launch: &Invocation) -> usize {
    SWITCHES.into_iter().fold(1, |at, switch| {
        at + usize::from(launch.args.get(at).is_some_and(|arg| arg == switch))
    })
}

pub(crate) fn profile(launch: &Invocation) -> std::borrow::Cow<'_, Invocation> {
    let kind = kind_at(launch);
    if kind == 1 || launch.args[kind..].iter().any(|arg| SWITCHES.contains(&arg.as_str())) {
        return std::borrow::Cow::Borrowed(launch);
    }
    let mut plain = launch.clone();
    plain.args.drain(1..kind);
    std::borrow::Cow::Owned(plain)
}

/// The profile of a worker without the marker for its local tools, which says nothing about its model.
#[cfg(any(test, all(windows, feature = "native-runtime")))]
pub(crate) fn without_tools(launch: &Invocation) -> std::borrow::Cow<'_, Invocation> {
    let mut plain = profile(launch);
    if plain.args.last().is_some_and(|arg| arg == hosted::TOOLS) {
        plain.to_mut().args.pop();
    }
    plain
}

/// The same worker with lists of controls, if it is one that can use them.
/// The route decides whether the model needs them.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn with_lists(mut launch: Invocation) -> Invocation {
    if !launch.args.iter().any(|arg| arg == LISTS) && planner::works_with_lists(&kind_of(&launch)) {
        launch.args.insert(kind_at(&launch), LISTS.into());
    }
    launch
}

/// The same worker, if it is the bar's for one background window.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn with_takeover(mut launch: Invocation) -> Invocation {
    if !launch.args.iter().any(|arg| arg == TAKE_OVER) && background_drive::valid_bar(&kind_of(&launch)) {
        launch.args.insert(kind_at(&launch), TAKE_OVER.into());
    }
    launch
}

/// Whether this kind of worker gets the pictures of windows, with the mark of local tools or without.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn gets_pictures(kind: &Invocation) -> bool {
    planner::works_with_numbers(kind)
}

/// The same worker with numbered controls beside its pictures, if it gets any.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn with_numbers(mut launch: Invocation) -> Invocation {
    if !launch.args.iter().any(|arg| arg == NUMBERS) && gets_pictures(&kind_of(&launch)) {
        launch.args.insert(kind_at(&launch), NUMBERS.into());
    }
    launch
}

/// The same worker, for pixels only. A conversation is no worker, and has no
/// desktop.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn with_pixels(mut launch: Invocation) -> Invocation {
    if selected(&launch) && !launch.args.iter().any(|arg| arg == PIXELS) {
        launch.args.insert(kind_at(&launch), PIXELS.into());
    }
    launch
}

/// What kind of worker this is, without the switches and the app picked in Private mode. To look at only: a
/// worker that started from it could use every app.
pub(crate) fn kind_of(launch: &Invocation) -> std::borrow::Cow<'_, Invocation> {
    let plain = profile(launch);
    match private_bar::picked(&plain) {
        Some((kind, _)) => std::borrow::Cow::Owned(kind),
        None => plain,
    }
}

/// Only select an in-process local task if the planner would accept this
/// exact destination. No client, credential lookup or network probe here.
pub(crate) fn supports_local(launch: &Invocation) -> bool {
    let switches = || launch.args.iter().skip(1).all(|arg| arg == KEEP_ON || arg == PIXELS);
    selected(launch) && switches() && planner::endpoint(launch).is_ok()
}

pub(crate) fn supports_cloud(launch: &Invocation) -> bool {
    selected(launch) && planner::cloud_provider(launch).is_some()
}

struct Message {
    command: Value,
    cancelled: Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkerOrigin {
    Standard,
    DryHandoff,
    TextHandoff,
    VisualHandoff,
    BackgroundHandoff,
}

pub(crate) struct Backend {
    tx: Option<mpsc::SyncSender<Message>>,
    planning_task: Option<String>,
    #[cfg(all(windows, feature = "native-runtime"))]
    locating: bool,
    #[cfg(all(windows, feature = "native-runtime"))]
    planner_locator: bool,
    // Holds the flag of the work under way, and who holds the task.
    token: Arc<holds::Controls>,
    closed: Arc<AtomicBool>,
    aside: aside::Signal,
}

impl Backend {
    pub(crate) fn start(
        launch: &Invocation,
        emit: impl Fn(String) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_scoped(launch, emit, on_exit, None, None)
    }

    pub(crate) fn start_scoped(
        launch: &Invocation,
        emit: impl Fn(String) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
        captures: Option<CaptureSource>,
        local_bar: Option<NotePolicy>,
    ) -> io::Result<Self> {
        Self::start_worker(launch, emit, on_exit, captures, local_bar, WorkerOrigin::Standard)
    }

    // Only Agent can choose this constructor after claiming an MCP
    // request. The wire format cannot grant the caller a Dry planner.
    pub(crate) fn start_dry_handoff(
        launch: &Invocation,
        emit: impl Fn(String) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        if !dry_handoff_config(&kind_of(launch)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Self::start_worker(launch, emit, on_exit, None, None, WorkerOrigin::DryHandoff)
    }

    pub(crate) fn start_text_handoff(
        launch: &Invocation,
        emit: impl Fn(String) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_worker(launch, emit, on_exit, None, None, WorkerOrigin::TextHandoff)
    }

    // Agent selects this entry point only for an authenticated visual
    // Handoff. Validate the complete environment before retaining any keys.
    pub(crate) fn start_visual_handoff(
        launch: &Invocation,
        emit: impl Fn(String) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        let origin = if background_drive::handoff(&kind_of(launch)) {
            WorkerOrigin::BackgroundHandoff
        } else {
            WorkerOrigin::VisualHandoff
        };
        Self::start_worker(launch, emit, on_exit, None, None, origin)
    }

    fn start_worker(
        launch: &Invocation,
        emit: impl Fn(String) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
        captures: Option<CaptureSource>,
        local_bar: Option<NotePolicy>,
        origin: WorkerOrigin,
    ) -> io::Result<Self> {
        let pausing = !launch.args.iter().any(|arg| arg == KEEP_ON);
        let lists = launch.args.iter().any(|arg| arg == LISTS);
        let takes_over = launch.args.iter().any(|arg| arg == TAKE_OVER);
        let numbers = launch.args.iter().any(|arg| arg == NUMBERS);
        let door = Door::new(launch.args.iter().any(|arg| arg == PIXELS));
        let plain = profile(launch);
        // From here on the picked app is no argument. The session holds it, and only a new worker changes it.
        let picked = private_bar::picked(&plain);
        if picked.is_none() && private_bar::app_requested(&plain) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (launch, picked) = match picked {
            Some((kind, app)) => (std::borrow::Cow::Owned(kind), Some(app)),
            None => (plain, None),
        };
        let launch = launch.as_ref();
        if lists && (launch.args.iter().any(|arg| arg == LISTS) || !planner::works_with_lists(launch)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        let numbered = planner::works_with_numbers(launch);
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let numbered = false;
        if numbers && (launch.args.iter().any(|arg| arg == NUMBERS) || !numbered) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // Core refuses such a request with a reason before it gets here.
        if door.closed()
            && (launch.args.iter().any(|arg| arg == PIXELS)
                || background_drive::requested(launch)
                || background_drive::planner(launch))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if takes_over
            && (door.closed()
                || local_bar.is_none()
                || origin != WorkerOrigin::Standard
                || !background_drive::valid_bar(launch))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let text_handoff = origin == WorkerOrigin::TextHandoff;
        if text_handoff_requested(launch) != text_handoff
            || (text_handoff && (local_bar.is_some() || captures.is_some() || !text_handoff_profile(launch)))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        let locator_watch = launch.args.last().is_some_and(|v| v == locator::WATCH);
        #[cfg(all(windows, feature = "native-runtime"))]
        let locator_click = launch.args.last().is_some_and(|v| v == locator::CLICK);
        #[cfg(all(windows, feature = "native-runtime"))]
        let finder = locator::unpack(
            launch,
            origin == WorkerOrigin::Standard && local_bar.is_some() && captures.is_none(),
        )?;
        #[cfg(all(windows, feature = "native-runtime"))]
        let planner_locator = finder.is_some() && !locator_click && !locator_watch;
        #[cfg(all(windows, feature = "native-runtime"))]
        let launch = finder.as_ref().unwrap_or(launch);
        let dry_handoff = origin == WorkerOrigin::DryHandoff;
        let visual_handoff = origin == WorkerOrigin::VisualHandoff;
        let background_handoff = origin == WorkerOrigin::BackgroundHandoff;
        if background_drive::handoff(launch) != background_handoff
            || (background_handoff
                && (local_bar.is_some() || captures.is_some() || !background_drive::valid_handoff(launch)))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let handoff = if visual_handoff {
            if local_bar.is_some() || captures.is_some() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Some(unpack_visual_handoff(launch)?)
        } else if handoff_plan_requested(launch) {
            return Err(io::ErrorKind::PermissionDenied.into());
        } else {
            None
        };
        let original = launch;
        let launch = handoff.as_ref().unwrap_or(original);
        let (tx, rx) = mpsc::sync_channel::<Message>(16);
        let closed = Arc::new(AtomicBool::new(false));
        let done = closed.clone();
        let classic = classic::unpack(launch, local_bar.is_some(), dry_handoff, captures.is_some())?;
        let launch = classic.as_ref().unwrap_or(launch);
        // Check the original invocation before stripping unused variables.
        // No matching credential or capture lease is permitted in Private mode.
        if !private_bar::admitted(launch, local_bar.is_some(), dry_handoff, captures.is_some()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if background_drive::bar(launch)
            && (local_bar.is_none() || dry_handoff || captures.is_some() || !background_drive::valid_bar(launch))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if !session::cloud_bar::admitted(launch, local_bar.is_some(), dry_handoff, captures.is_some()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let captures = if background_drive::requested(launch) {
            if !background_drive::valid(launch) || local_bar.is_some() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            None
        } else if private_drive::requested(launch) {
            if private_drive::scope(launch).is_none() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            None
        } else {
            captures
        };
        // Check the original environment before stripping unrelated keys.
        // The bar and the MCP origin have disjoint permissions.
        if launch.args.iter().any(|a| a == "--local-dry")
            && (local_bar.is_some() == dry_handoff || planner::overlay_model(launch, "--local-dry").is_none())
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if launch.args.iter().any(|a| a == "--local-act")
            && (local_bar.is_none() || dry_handoff || planner::overlay_model(launch, "--local-act").is_none())
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if policy_worker::requested(launch)
            && (local_bar.is_none()
                || dry_handoff
                || captures.is_some()
                || policy_worker::from_environment(launch).is_err())
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let is_classic = classic.is_some();
        let controls = Arc::new(holds::Controls::default());
        controls.connect(tx.clone());
        let shared = controls.clone();
        let mut config = classic.or(handoff).unwrap_or_else(|| original.clone());
        let mut one_app = picked;
        if let Some((local, app)) = private_bar::plain(&config) {
            (config, one_app) = (local, Some(app));
        } else if text_handoff {
            // Checked above: the marker, and at most one usable app behind it.
            one_app = config.args.drain(2..).next();
        }
        config
            .env
            .retain(|(key, _)| matches!(key.as_str(), "VAYUN_MODEL" | "VAYUN_PROVIDER" | "VAYUN_API_BASE"));
        let aside = aside::Signal::default();
        let signal = aside.clone();
        #[cfg(test)]
        let watched = crate::accessibility::record::watched();
        #[cfg(all(test, windows, feature = "native-runtime"))]
        let (port, eye) = (fake_model::PORT.get(), locator::eye::EYE.get());
        std::thread::Builder::new().name("vayun-agent".into()).spawn(move || {
            #[cfg(test)]
            crate::accessibility::record::join(watched);
            #[cfg(all(test, windows, feature = "native-runtime"))]
            {
                fake_model::PORT.set(port);
                locator::eye::EYE.set(eye);
            }
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut monitor = input_monitor::Monitor::new(&config);
                monitor.pause_on_input(pausing);
                let emit: std::rc::Rc<dyn Fn(String)> = std::rc::Rc::new(emit);
                let lines = emit.clone();
                let mut engine = session::Engine::with_sink(config, move |line| lines(line));
                engine.aside = Some(aside::Aside::new(signal, emit));
                engine.controls = shared;
                engine.seat = conversation::Seat::shared();
                #[cfg(all(windows, feature = "native-runtime"))]
                {
                    engine.planner_locator = planner_locator;
                    engine.locator_click = locator_click;
                    engine.locator_watch = locator_watch;
                }
                engine.captures = captures;
                // This comes from the admitted worker, never a field on the wire.
                engine.local_bar = local_bar;
                engine.dry_handoff = dry_handoff;
                engine.text_handoff = text_handoff;
                engine.visual_handoff = visual_handoff;
                engine.background_handoff = background_handoff;
                engine.classic = is_classic;
                engine.one_app = one_app;
                engine.lists = lists;
                engine.takeover.allowed = takes_over;
                engine.numbers = numbers;
                engine.door = door;
                loop {
                    let message = if let Some(timeout) = monitor.timeout(&engine) {
                        match rx.recv_timeout(timeout) {
                            Ok(message) => message,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                monitor.poll(&mut engine);
                                continue;
                            }
                            Err(_) => break,
                        }
                    } else if let Ok(message) = rx.recv() {
                        message
                    } else {
                        break;
                    };
                    if done.load(Ordering::Acquire) {
                        break;
                    }
                    monitor.accept(&mut engine, message);
                }
            }));
            done.store(true, Ordering::Release);
            on_exit();
        })?;
        Ok(Self {
            tx: Some(tx),
            planning_task: None,
            #[cfg(all(windows, feature = "native-runtime"))]
            locating: false,
            #[cfg(all(windows, feature = "native-runtime"))]
            planner_locator,
            token: controls,
            closed,
            aside,
        })
    }

    /// For a voice worker of this task worker, never for a remote client.
    #[cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]
    pub(crate) fn control(&self) -> holds::TaskControl {
        holds::TaskControl::new(self.token.clone())
    }

    fn shutdown(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.token.close();
        self.tx.take();
    }
}

impl AgentBackend for Backend {
    fn send(&mut self, line: &str) -> io::Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let Some(command) = (line.len() <= MAX_COMMAND)
            .then(|| parse_json(line.as_bytes()))
            .flatten()
            .filter(|c| c["dir"] == "command" && c["type"].is_string())
        else {
            self.shutdown();
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid native task command",
            ));
        };
        // The worker waits for this answer inside a step, not at its mailbox.
        if self.aside.take(&command) {
            return Ok(());
        }
        let kind = command["type"].as_str();
        let task = command["task"].as_str();
        let steering = kind == Some("follow_up") && command["steer"] == true;
        #[cfg(all(windows, feature = "native-runtime"))]
        if matches!(kind, Some("start" | "drive")) || (kind == Some("follow_up") && !steering) {
            // A new admission must revoke a previously approved one-shot
            // lookup even if this worker is still hashing or computing.
            if self.locating {
                self.token.revoke();
            }
            // The same for a search or a run of clicks that the planner of
            // a bar request may propose in any of its turns.
            self.locating = locator::marked(&command) || self.planner_locator;
        }
        if kind == Some("drive") {
            self.planning_task = None;
        } else if kind == Some("start") || (kind == Some("follow_up") && !steering) {
            self.planning_task = task.filter(|t| t.len() <= 256).map(str::to_owned);
        }
        let interrupts_plan = steering && task.is_some() && self.planning_task.as_deref() == task;
        // Interrupt blocked model and driver I/O immediately. Never reset a flag
        // held by an earlier operation or let a queued answer cross a pause.
        // The session ignores a previous task's control. Do not strand
        // the current planner waiting for a control it will never receive.
        // Preserve cancellation for global settings, Drive and unscoped stops.
        let stale = matches!((self.planning_task.as_deref(), task), (Some(owner), Some(id)) if owner != id);
        if interrupts_plan {
            self.token.revoke_for_change();
        } else if (matches!(kind, Some("stop" | "pause")) && !stale)
            || matches!(kind, Some("private_mode" | "input_settings"))
        {
            self.token.revoke();
        }
        if self
            .tx
            .as_ref()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .try_send(Message {
                command,
                cancelled: self.token.token().clone(),
            })
            .is_err()
        {
            self.shutdown();
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "Native task queue closed"));
        }
        Ok(())
    }
}

#[cfg(all(windows, test, feature = "native-runtime"))]
#[test]
fn a_dropped_worker_ends_its_thread() {
    let (tx, rx) = mpsc::channel();
    let launch = invocation(
        std::path::Path::new(""),
        &crate::settings::Settings::default(),
        true,
        false,
    );
    let worker = Backend::start(
        &launch,
        |_| panic!("unexpected request"),
        move || {
            let _ = tx.send(());
        },
    )
    .unwrap();
    drop(worker);
    rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
}

impl Drop for Backend {
    fn drop(&mut self) {
        // Do not join while Agent holds the lifecycle lock.
        self.shutdown();
    }
}

#[cfg(test)]
#[test]
fn steering_interrupts_only_the_owning_planner_before_its_next_io() {
    let (tx, rx) = mpsc::sync_channel(4);
    let mut backend = Backend {
        tx: Some(tx),
        planning_task: None,
        #[cfg(all(windows, feature = "native-runtime"))]
        locating: false,
        #[cfg(all(windows, feature = "native-runtime"))]
        planner_locator: false,
        token: Arc::default(),
        closed: Arc::default(),
        aside: Default::default(),
    };
    for kind in ["start", "drive"] {
        backend
            .send(&serde_json::json!({"dir":"command","type":kind,"task":"first"}).to_string())
            .unwrap();
        let active = rx.recv().unwrap();
        for task in ["wrong", "first"] {
            backend
                .send(&serde_json::json!({"dir":"command","type":"follow_up","steer":true,"task":task}).to_string())
                .unwrap();
            assert_eq!(
                active.cancelled.load(Ordering::Acquire),
                kind == "start" && task == "first"
            );
            assert!(!rx.recv().unwrap().cancelled.load(Ordering::Acquire));
        }
    }
}

#[cfg(test)]
#[test]
fn stale_controls_cannot_cancel_another_planner_without_delivering_its_stop() {
    let (tx, rx) = mpsc::sync_channel(4);
    let mut backend = Backend {
        tx: Some(tx),
        planning_task: None,
        #[cfg(all(windows, feature = "native-runtime"))]
        locating: false,
        #[cfg(all(windows, feature = "native-runtime"))]
        planner_locator: false,
        token: Arc::default(),
        closed: Arc::default(),
        aside: Default::default(),
    };
    for kind in ["pause", "stop"] {
        backend
            .send(r#"{"dir":"command","type":"start","task":"current"}"#)
            .unwrap();
        let active = rx.recv().unwrap();
        for task in ["old", "current"] {
            backend
                .send(&serde_json::json!({"dir":"command","type":kind,"task":task}).to_string())
                .unwrap();
            assert_eq!(active.cancelled.load(Ordering::Acquire), task == "current");
            assert!(!rx.recv().unwrap().cancelled.load(Ordering::Acquire));
        }
    }
}

#[cfg(test)]
#[test]
fn a_mode_for_the_next_task_cancels_nothing_and_private_mode_does() {
    let (tx, rx) = mpsc::sync_channel(4);
    let mut backend = Backend {
        tx: Some(tx),
        planning_task: None,
        #[cfg(all(windows, feature = "native-runtime"))]
        locating: false,
        #[cfg(all(windows, feature = "native-runtime"))]
        planner_locator: false,
        token: Arc::default(),
        closed: Arc::default(),
        aside: Default::default(),
    };
    for kind in ["start", "drive"] {
        backend
            .send(&serde_json::json!({"dir":"command","type":kind,"task":"t"}).to_string())
            .unwrap();
        let active = rx.recv().unwrap();
        backend
            .send(r#"{"dir":"command","type":"set_mode","mode":"dry"}"#)
            .unwrap();
        assert_eq!(rx.recv().unwrap().command["mode"], "dry");
        assert!(!active.cancelled.load(Ordering::Acquire));
        backend
            .send(r#"{"dir":"command","type":"private_mode","on":true}"#)
            .unwrap();
        rx.recv().unwrap();
        assert!(active.cancelled.load(Ordering::Acquire));
    }
}

#[cfg(all(windows, test, feature = "native-runtime"))]
#[test]
fn replacing_an_inflight_locator_revokes_only_its_original_token() {
    let (tx, rx) = mpsc::sync_channel(3);
    let mut backend = Backend {
        tx: Some(tx),
        planning_task: None,
        locating: false,
        #[cfg(all(windows, feature = "native-runtime"))]
        planner_locator: false,
        token: Arc::default(),
        closed: Arc::default(),
        aside: Default::default(),
    };
    backend
        .send(r#"{"dir":"command","type":"start","task":"a","text":"/locate Notes | Save"}"#)
        .unwrap();
    let first = rx.recv().unwrap();
    backend
        .send(r#"{"dir":"command","type":"answer","task":"a","id":"prompt","allow":true}"#)
        .unwrap();
    let accepted = rx.recv().unwrap();
    assert!(Arc::ptr_eq(&first.cancelled, &accepted.cancelled));
    assert!(!first.cancelled.load(Ordering::Acquire));
    backend
        .send(r#"{"dir":"command","type":"start","task":"b","text":"unrelated"}"#)
        .unwrap();
    assert!(accepted.cancelled.load(Ordering::Acquire));
    assert!(!rx.recv().unwrap().cancelled.load(Ordering::Acquire));
}

#[cfg(test)]
#[test]
fn an_answer_about_esc_or_the_bar_reaches_a_waiting_step_and_not_its_mailbox() {
    let (tx, rx) = mpsc::sync_channel(1);
    let mut backend = Backend {
        tx: Some(tx),
        planning_task: None,
        #[cfg(all(windows, feature = "native-runtime"))]
        locating: false,
        #[cfg(all(windows, feature = "native-runtime"))]
        planner_locator: false,
        token: Arc::default(),
        closed: Arc::default(),
        aside: Default::default(),
    };
    // More answers than the mailbox can hold, and none cancels the step.
    for _ in 0..4 {
        for kind in ["keys_ready", "pointer_ready"] {
            backend
                .send(&serde_json::json!({"dir":"command","type":kind,"task":"t"}).to_string())
                .unwrap();
        }
    }
    assert!(rx.try_recv().is_err() && !backend.token.token().load(Ordering::Acquire));
    backend.send(r#"{"dir":"command","type":"stop","task":"t"}"#).unwrap();
    assert_eq!(rx.recv().unwrap().command["type"], "stop");
}

/// Only synthetic tasks and an input-disabled, empty driver transaction.
pub(crate) fn offline_stdio(args: &[std::ffi::OsString]) -> i32 {
    #[cfg(windows)]
    if args == ["--probe-driver"] {
        return i32::from(desktop::Desktop::probe().is_err());
    }
    if std::env::var_os("VAYUN_BENCH_CLOCK").is_some() {
        if let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            diagnostic!("native-entry-ns {}", now.as_nanos());
        }
    }
    if args != ["--fake", "--step-delay", "0", "--confirm-all"] {
        return 2;
    }
    let mut invocation = invocation(
        std::path::Path::new("."),
        &crate::settings::Settings::default(),
        true,
        false,
    );
    invocation.args.push("--confirm-all".into());
    let Ok(mut server) = Backend::start(
        &invocation,
        |line| {
            let mut out = io::stdout().lock();
            if writeln!(out, "{line}").and_then(|_| out.flush()).is_err() {
                std::process::exit(1);
            }
        },
        || {},
    ) else {
        return 1;
    };
    let mut input = io::stdin().lock();
    let mut line = String::new();
    loop {
        line.clear();
        match input.by_ref().take(MAX_COMMAND as u64 + 1).read_line(&mut line) {
            Ok(0) => return 0,
            Ok(_) if line.len() <= MAX_COMMAND && server.send(&line).is_ok() => {}
            _ => return 1,
        }
    }
}
