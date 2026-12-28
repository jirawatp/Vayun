//! Keep authenticated MCP admission separate from direct overlay requests.
//! The caller keeps its chosen model. The local bar can plan Dry runs
//! without an interpreter. Handoff has a separate origin and model.
use super::{bridge_dir, demo_from_env, Agent, AppHandle, Core, Invocation, Manager, Settings};
use crate::remote::{self, RemoteAction};
use crate::settings::SettingsStore;
use serde_json::Value;
use std::ffi::{OsStr, OsString};
use std::path::Path;

/// Only one start can wait for the overlay. Retain the original request until
/// its one-time ID is claimed. Nothing supplied by the page can upgrade Dry.
#[derive(Debug)]
pub(super) struct Pending<R> {
    pub reply: R,
    pub generation: u64,
    pub scope_revision: Option<u64>,
    pub request: RemoteAction,
}

fn matches_start(request: &RemoteAction, command: &Value) -> bool {
    let (kind, text, mode) = match request {
        RemoteAction::RunTask { text, mode } => ("start", text, mode),
        RemoteAction::Begin { text, mode } => ("drive", text, mode),
        _ => return false,
    };
    command["dir"] == "command"
        && command["type"] == kind
        && command["task"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 256)
        && command["mode"].as_str() == Some(mode.as_str())
        && command["text"].as_str() == Some(text.as_str())
        && !has_overrides(command)
}

fn has_overrides(command: &Value) -> bool {
    ["background", "early", "steer"]
        .iter()
        .any(|key| command.get(key).is_some_and(|v| v != false))
}

pub(super) fn claim<R>(
    line: &str,
    asked: Option<&str>,
    waiting: &remote::Waiting<Pending<R>>,
    now: std::time::Instant,
    reject: impl FnOnce(R),
) -> remote::Asker<Pending<R>> {
    let result = remote::asker(line, asked, waiting, now);
    let remote::Asker::Agent(pending) = result else {
        return result;
    };
    let command = serde_json::from_str::<Value>(line).unwrap_or_default();
    if matches_start(&pending.request, &command) {
        remote::Asker::Agent(pending)
    } else {
        reject(pending.reply);
        remote::Asker::Lapsed(stopped(&command))
    }
}

pub(super) fn stopped(command: &Value) -> String {
    serde_json::json!({"dir":"event","type":"stopped","task":command["task"]}).to_string()
}

pub(super) fn current(core: &Core, generation: u64) -> bool {
    let server = core.remote.lock().unwrap();
    server.is_some() && core.bar_inbox.lock().unwrap().generation() == generation
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Routing {
    Legacy,
    Demo,
    Local,
    Cloud,
    LocalAndCloud,
    LocalPreview,
    LocalPreviewAndCloud,
}

fn routing(value: Option<&OsStr>) -> Routing {
    match value {
        None => Routing::Demo,
        Some(v) if v == "1" => Routing::Local,
        _ => Routing::Legacy,
    }
}

fn with_cloud(route: Routing, flag: Option<&OsStr>) -> Routing {
    if flag != Some(OsStr::new("1")) {
        return route;
    }
    match route {
        Routing::Demo => Routing::Cloud,
        Routing::Local => Routing::LocalAndCloud,
        Routing::LocalPreview => Routing::LocalPreviewAndCloud,
        other => other,
    }
}

fn with_preview(route: Routing, flag: Option<&OsStr>) -> Routing {
    match (route, flag) {
        (Routing::Local, Some(v)) if v == "1" => Routing::LocalPreview,
        _ => route,
    }
}

fn configured() -> Routing {
    if !cfg!(all(windows, feature = "native-drive"))
        || std::env::var_os("VAYUN_NATIVE_AGENT").is_some()
        || std::env::var_os("VAYUN_TASK_POLICY").is_some()
    {
        return Routing::Legacy;
    }
    with_cloud(
        with_preview(
            match std::env::var_os("VAYUN_NATIVE_HANDOFF") {
                None if cfg!(all(windows, feature = "native-runtime")) => Routing::Local,
                value => routing(value.as_deref()),
            },
            std::env::var_os("VAYUN_NATIVE_HANDOFF_PREVIEW").as_deref(),
        ),
        cloud_flag(std::env::var_os("VAYUN_NATIVE_CLOUD_HANDOFF")).as_deref(),
    )
}

// A hosted task model serves approved MCP tasks in the final Windows build
// without a switch. "0" turns it off there, and any other value but "1" does too.
fn cloud_flag(value: Option<OsString>) -> Option<OsString> {
    value.or_else(|| cfg!(all(windows, feature = "native-runtime")).then(|| "1".into()))
}

fn with_hosted(route: Routing) -> bool {
    matches!(
        route,
        Routing::Cloud | Routing::LocalAndCloud | Routing::LocalPreviewAndCloud
    )
}

/// Why an approved request for a hosted model has no worker, instead of a general refusal.
fn hosted_off(settings: &Settings, route: Routing, command: &Value) -> Option<Invocation> {
    (cfg!(all(windows, feature = "native-runtime"))
        && route != Routing::Legacy
        && !with_hosted(route)
        && eligible(settings)
        && hosted::chosen(settings)
        && command["type"] == "start")
        .then(|| crate::native_agent::hosted::refuse(crate::native_agent::hosted::Refusal::HandoffOff))
}

fn supported_profile(settings: &Settings) -> bool {
    !settings.private_mode
        && !settings.background_input
        && settings.brain().is_none()
        && !settings.early_start
        && !settings.mic_on
        && settings.voice_on != Some(true)
}

fn eligible(settings: &Settings) -> bool {
    settings.mcp_enabled && supported_profile(settings)
}

fn scripted(settings: &Settings, fake: bool) -> bool {
    (fake || settings.model.is_demo()) && supported_profile(settings)
}

fn local_profile(settings: &Settings) -> bool {
    matches!(settings.model.provider.as_str(), "ollama" | "lmstudio") && supported_profile(settings)
}

// Only an unset preview switch selects the full Dry planner. An explicit
// 1 retains the single-suggestion worker, 0 and unknown values opt out.
// configured() already excludes other platforms and external task policy.
fn default_dry(route: Routing, preview: Option<&OsStr>, var: impl Fn(&str) -> Option<OsString>) -> bool {
    route != Routing::Legacy
        && preview.is_none()
        && super::native_drive_enabled(var("VAYUN_NATIVE_DRIVE").as_deref())
        && standard_agent(var("VAYUN_AGENT").as_deref())
}

fn dry_launch(dir: &Path, settings: &Settings) -> Option<Invocation> {
    if !local_profile(settings) || !settings.pause_on_input || settings.voice_approvals {
        return None;
    }
    let mut launch = crate::native_agent::invocation(dir, settings, false, false);
    launch.args.push("--local-dry".into());
    crate::native_agent::follow_up_model(&launch)?;
    Some(launch)
}

// A pending set_mode is the only source of a follow-up's mode. Agent
// separately checks the task identity and the original worker and model.
fn dry_request(command: &Value, pending: Option<&str>) -> bool {
    let Some(pending) = pending else {
        return crate::native_agent::dry_start(command);
    };
    if !plain_recap(command) {
        return false;
    }
    crate::mcp_native::parse_json(pending.as_bytes()).is_some_and(|mode| {
        mode["dir"] == "command"
            && mode["type"] == "set_mode"
            && mode["mode"] == "dry"
            && mode.get("background").is_none_or(|v| v == false)
            && mode.as_object().is_some_and(|fields| {
                fields
                    .keys()
                    .all(|k| matches!(k.as_str(), "dir" | "type" | "mode" | "background"))
            })
    })
}

// Select a local preview independently of MCP and its hosted model switch.
// A model id, command field, or remote request cannot opt in.
fn preview_profile(settings: &Settings, fake: bool, flag: Option<&OsStr>) -> bool {
    flag == Some(OsStr::new("1")) && !fake && settings.language.tag().is_none() && local_profile(settings)
}

// Dictation supplies plain text to the local bar. Never alter the saved
// profile, authenticated Handoff or an active voice session.
fn preview_worker(dir: &Path, settings: &Settings, fake: bool, flag: Option<&OsStr>, live: bool) -> Option<Invocation> {
    if live || flag != Some(OsStr::new("1")) || fake {
        return None;
    }
    let text;
    let profile = if settings.mic_on {
        if !settings.pause_on_input || !super::local_dictation(settings) {
            return None;
        }
        text = super::foreground_profile(settings.clone(), || live);
        &text
    } else {
        settings
    };
    if !preview_profile(profile, fake, flag) {
        return None;
    }
    let mut launch = crate::native_agent::invocation(dir, profile, false, false);
    if !settings.mic_on && !crate::native_agent::supports_local(&launch) {
        return None;
    }
    launch.args.push("--local-preview".into());
    if settings.mic_on {
        // Dictation also requires an exact local launch and model, as for a recap.
        crate::native_agent::follow_up_model(&launch)?;
    }
    Some(launch)
}

// Preloading is the only point without a submitted command. For an
// explicit language, require the same exact local launch as admission.
// Leave profiles with no opt-in alone without cloning their settings.
fn defer_named(
    settings: &Settings,
    fake: bool,
    route: Routing,
    preview: Option<&OsStr>,
    visual: Option<&OsStr>,
) -> bool {
    use crate::settings::OverlayMode;
    let on = Some(OsStr::new("1"));
    if route == Routing::Legacy || fake || settings.model.is_demo() {
        return false;
    }
    match settings.mode {
        OverlayMode::Act if visual != on => return false,
        OverlayMode::Dry | OverlayMode::Guide if preview != on => return false,
        OverlayMode::Background => return false,
        _ => {}
    }
    let dir = Path::new("");
    let worker = Settings {
        language: Default::default(),
        ..settings.clone()
    };
    let launch = if worker.mode == OverlayMode::Act {
        visual_launch(dir, &worker, fake, visual)
    } else {
        preview_worker(dir, &worker, fake, preview, false)
    };
    launch
        .and_then(|spec| crate::native_agent::reply::bind(spec, settings.language))
        .is_some()
}

pub(super) fn defer_text_preview(settings: &Settings, fake: bool) -> bool {
    // defer_dictation has already ruled out a pending or active voice session.
    // Neither the general overlay preloader nor Handoff gets this exception.
    if settings.mode == crate::settings::OverlayMode::Act {
        let Some(flag) = visual_flag() else { return false };
        return defer_dictated_act(settings, fake, configured(), Some(&flag));
    }
    let flag = std::env::var_os("VAYUN_LOCAL_PREVIEW");
    if flag.is_none() && settings.mode == crate::settings::OverlayMode::Dry {
        let enabled = default_dry(configured(), None, |key| std::env::var_os(key));
        return defer_dictated_dry(settings, fake, enabled);
    }
    if flag.as_deref() != Some(OsStr::new("1")) {
        return false;
    }
    if settings.language.tag().is_some() {
        return defer_named(settings, fake, configured(), flag.as_deref(), None);
    }
    matches!(
        settings.mode,
        crate::settings::OverlayMode::Dry | crate::settings::OverlayMode::Guide
    ) && configured() != Routing::Legacy
        && preview_worker(Path::new(""), settings, fake, flag.as_deref(), false).is_some()
}

fn defer_dictated_act(settings: &Settings, fake: bool, route: Routing, visual: Option<&OsStr>) -> bool {
    if route == Routing::Legacy || fake || visual != Some(OsStr::new("1")) {
        return false;
    }
    let Some(mut worker) = dictated_act_profile(settings.clone(), false) else {
        return false;
    };
    let language = std::mem::take(&mut worker.language);
    visual_launch(Path::new(""), &worker, fake, visual)
        .and_then(|launch| crate::native_agent::reply::bind(launch, language))
        .is_some()
}

fn overlay_preview(
    dir: &Path,
    settings: &Settings,
    fake: bool,
    flag: Option<&OsStr>,
    command: &Value,
    live: bool,
) -> Option<Invocation> {
    if command["dir"] != "command"
        || command["type"] != "start"
        || !matches!(command["mode"].as_str(), Some("dry" | "guide"))
        || !command["task"]
            .as_str()
            .is_some_and(|id| !id.trim().is_empty() && id.len() <= 256)
        || !command["text"].as_str().is_some_and(crate::native_agent::preview_goal)
        || !command.as_object()?.keys().all(|key| {
            matches!(
                key.as_str(),
                "dir" | "type" | "mode" | "task" | "text" | "ui" | "background"
            )
        })
        || has_overrides(command)
    {
        return None;
    }
    preview_worker(dir, settings, fake, flag, live)
}

// A preview opt-in must never select a worker that can send input. The
// platform, native-agent override and task policy are gated by configured().
fn visual_flag() -> Option<OsString> {
    std::env::var_os("VAYUN_LOCAL_VISUAL_AGENT")
        .filter(|flag| flag == "1" && super::native_drive_enabled(std::env::var_os("VAYUN_NATIVE_DRIVE").as_deref()))
}

fn visual_launch(dir: &Path, settings: &Settings, fake: bool, flag: Option<&OsStr>) -> Option<Invocation> {
    if !preview_profile(settings, fake, flag) || !settings.pause_on_input || settings.voice_approvals {
        return None;
    }
    let mut launch = crate::native_agent::invocation(dir, settings, false, false);
    if !crate::native_agent::supports_local(&launch) {
        return None;
    }
    launch.args.push("--local-visual".into());
    crate::native_agent::visual_model(&launch).is_some().then_some(launch)
}

// The local bar has its own preview switch. An explicit Handoff preview
// setting (including an opt-out) keeps the existing route for this mode.
fn handoff_dry_enabled(route: Routing, var: impl Fn(&str) -> Option<OsString>) -> bool {
    !matches!(route, Routing::LocalPreview | Routing::LocalPreviewAndCloud)
        && default_dry(route, var("VAYUN_NATIVE_HANDOFF_PREVIEW").as_deref(), var)
}

// Called only after an authenticated remote start. Validate the profile
// here. The dedicated worker checks the entire start after removal of
// Core's note fields. No fallback on malformed context or after denial.
fn dry_handoff(
    dir: &Path,
    settings: &Settings,
    command: &Value,
    enabled: bool,
    live: bool,
) -> Option<Invocation> {
    if !enabled
        || live
        || !settings.mcp_enabled
        || command["dir"] != "command"
        || command["type"] != "start"
        || command["mode"] != "dry"
        || has_overrides(command)
    {
        return None;
    }
    // Unlike a local bar request this never binds a reply language.
    dry_launch(dir, settings)
}

// Only an authenticated MCP start may use this selector. The standalone
// bar flag, client payload and provider name cannot enable image Handoff.
// The engine checks the exact wire fields and asks before contacting the
// local model. A malformed request cannot be retried on the text worker.
fn visual_handoff(
    dir: &Path,
    settings: &Settings,
    route: Routing,
    command: &Value,
    enabled: bool,
    live: bool,
    background: Option<&OsStr>,
) -> Option<Invocation> {
    if !enabled
        || live
        || !settings.mcp_enabled
        || !matches!(
            route,
            Routing::Local | Routing::LocalAndCloud | Routing::LocalPreview | Routing::LocalPreviewAndCloud
        )
        || command["dir"] != "command"
        || command["type"] != "start"
        || command["mode"] != "act"
        || has_overrides(command)
    {
        return None;
    }
    if settings.background_input {
        // The configured launcher, never the MCP task or the bar's editor
        // preference, selects the permitted operations on a covered window.
        use crate::native_agent::{self, background_drive};
        if !cfg!(all(windows, feature = "native-runtime"))
            || settings.private_mode
            || !settings.pause_on_input
            || settings.early_start
            || settings.voice_approvals
        {
            return None;
        }
        let flag = match background?.to_str()? {
            "gestures" => background_drive::HANDOFF,
            "editor" => background_drive::HANDOFF_EDITOR,
            "multi-editor" => background_drive::HANDOFF_MULTI_EDITOR,
            _ => return None,
        };
        let mut launch = native_agent::invocation(dir, settings, false, false);
        launch.args.push(flag.into());
        return background_drive::valid_handoff(&launch).then_some(launch);
    }
    // The local user's reply preference never applies to another
    // agent's task, matching language::for_request.
    let mut profile = settings.clone();
    profile.language = crate::language::for_request(true, settings.language);
    visual_launch(dir, &profile, false, Some(OsStr::new("1")))
}

// Only a new request from the local bar. Agent::dispatch keeps
// authenticated remote starts on a different route. Reject any additional
// context, including app notes, a previous turn or a second task identity.
fn visual_request(command: &Value, pending_mode: Option<&str>, live_voice: bool) -> bool {
    pending_mode.is_none() && !live_voice && crate::native_agent::visual_start(command)
}

// A follow-up has no mode field. Only the immediately preceding set_mode
// can supply it. Agent also requires the same task and local worker.
fn local_follow_up(
    dir: &Path,
    settings: &Settings,
    fake: bool,
    pending: &str,
    preview: Option<&OsStr>,
    visual: Option<&OsStr>,
    live: bool,
) -> Option<Invocation> {
    let mode = serde_json::from_str::<Value>(pending).ok()?;
    if live
        || mode["dir"] != "command"
        || mode["type"] != "set_mode"
        || has_overrides(&mode)
        || !settings.pause_on_input
        || settings.voice_approvals
    {
        return None;
    }
    let launch = match mode["mode"].as_str()? {
        "act" => visual_launch(dir, settings, fake, visual)?,
        "dry" | "guide" => preview_worker(dir, settings, fake, preview, live)?,
        _ => return None,
    };
    crate::native_agent::follow_up_model(&launch)
        .is_some()
        .then_some(launch)
}

fn defer_for(settings: &Settings, fake: bool, route: Routing, preview: Option<&OsStr>, visual: Option<&OsStr>) -> bool {
    route != Routing::Legacy
        && (scripted(settings, fake)
            || preview_profile(settings, fake, preview)
            || (settings.mode == crate::settings::OverlayMode::Act
                && visual_launch(Path::new(""), settings, fake, visual).is_some()))
}

fn defer_dry(settings: &Settings, enabled: bool, fake: bool, live: impl FnOnce() -> bool) -> bool {
    enabled
        && !fake
        && settings.mode == crate::settings::OverlayMode::Dry
        && dry_launch(Path::new(""), settings)
            .and_then(|spec| crate::native_agent::reply::bind(spec, settings.language))
            .is_some()
        && !live()
}

pub(super) fn defer_overlay(settings: &Settings, fake: bool, live: impl FnOnce() -> bool) -> bool {
    let route = configured();
    let preview = std::env::var_os("VAYUN_LOCAL_PREVIEW");
    let default = default_dry(route, preview.as_deref(), |key| std::env::var_os(key));
    if default && !cfg!(feature = "native-runtime")
        && text::defer(settings, fake, std::env::var_os("VAYUN_LOCAL_VISUAL_AGENT").is_some())
    {
        return !live();
    }
    if defer_dry(settings, default, fake, live) {
        return true;
    }
    let visual = visual_flag();
    if settings.language.tag().is_some() && !fake && !settings.model.is_demo() {
        if settings.mic_on {
            // Only defer_dictation may decide about requested or active voice.
            return false;
        }
        return defer_named(settings, fake, route, preview.as_deref(), visual.as_deref());
    }
    defer_for(settings, fake, route, preview.as_deref(), visual.as_deref())
}

// The Demo overlay shares only the fixed four-step script. Never use an
// overlay command or a saved model name to opt into a native planner.
pub(crate) fn ui_demo(
    settings: &Settings,
    fake: bool,
    command: &Value,
    pending_mode: Option<&str>,
) -> Option<Invocation> {
    if !scripted(settings, fake) || command["dir"] != "command" || has_overrides(command) {
        return None;
    }
    let follow_up;
    let request = match command["type"].as_str()? {
        "start" => command,
        "follow_up" => {
            // The overlay sends set_mode just before each follow-up. Ignore
            // any mode carried on the follow-up itself, as the engine does.
            follow_up = serde_json::from_str::<Value>(pending_mode?).ok()?;
            &follow_up
        }
        _ => return None,
    };
    if !matches!(request["mode"].as_str(), Some("act" | "dry" | "guide")) || has_overrides(request) {
        return None;
    }
    let mut launch = crate::native_agent::invocation(Path::new(""), settings, true, false);
    launch.env.clear();
    launch.args.push("--ui-demo".into());
    if settings.confirm_all {
        launch.args.push("--confirm-all".into());
    }
    Some(launch)
}

fn select(dir: &Path, settings: &Settings, fake: bool, route: Routing, command: &Value) -> Option<Invocation> {
    if route == Routing::Legacy
        || !eligible(settings)
        || command["type"] != "start"
        || !matches!(command["mode"].as_str(), Some("act" | "dry" | "guide"))
        || has_overrides(command)
    {
        return None;
    }
    let demo = fake || settings.model.is_demo();
    let preview = matches!(route, Routing::LocalPreview | Routing::LocalPreviewAndCloud);
    if !demo && with_hosted(route) && hosted::chosen(settings) {
        return hosted::handoff(dir, settings, command);
    }
    if !demo && (route == Routing::Demo || (command["mode"] != "act" && !preview)) {
        return None;
    }
    let mut launch = crate::native_agent::invocation(dir, settings, demo, false);
    if demo {
        // A scripted task never needs the selected provider, address or credentials.
        launch.env.clear();
        return Some(launch);
    }
    if preview && command["mode"] != "act" {
        if !crate::native_agent::supports_local(&launch) {
            return None;
        }
        launch.args.push("--local-preview".into());
        return Some(launch);
    }
    if (preview || matches!(route, Routing::Local | Routing::LocalAndCloud))
        && crate::native_agent::supports_local(&launch)
    {
        return Some(launch);
    }
    None
}

// Only the local bar supplies a Core-selected response language. Keep
// command admission and the model choice independent of that selection.
struct BarOptions<'a> {
    dry: bool,
    preview: Option<&'a OsStr>,
    visual: Option<&'a OsStr>,
    live: bool,
    fake: bool,
}

// Dictation is completed in the WebView. Keep the microphone setting on
// every profile except this disposable local text-only Dry invocation.
fn dictated_dry(settings: &Settings) -> bool {
    settings.mode == crate::settings::OverlayMode::Dry && settings.pause_on_input && super::local_dictation(settings)
}

fn defer_dictated_dry(settings: &Settings, fake: bool, enabled: bool) -> bool {
    enabled
        && dictated_dry(settings)
        && defer_dry(&super::foreground_profile(settings.clone(), || false), enabled, fake, || false)
}

fn bar_selection(
    settings: Settings,
    command: &Value,
    pending: Option<&str>,
    flags: BarOptions<'_>,
    directory: impl FnOnce() -> Option<std::path::PathBuf>,
) -> Option<Invocation> {
    if flags.dry && flags.preview.is_none() && !flags.live && !flags.fake && dictated_dry(&settings) {
        // Never reuse the transcript exception for an Act request or a
        // pending Act follow-up, even with the visual experiment enabled.
        // bar_worker verifies the exact Dry start/recap after stripping
        // only Core-owned language and note fields.
        let text = super::foreground_profile(settings, || false);
        return bar_worker(text, command, pending, BarOptions { visual: None, ..flags }, directory);
    }
    bar_worker(settings, command, pending, flags, directory)
}

// Only use a completed WebView transcript for the foreground Act profile.
// A mic-bearing invocation must still fail the ordinary visual selectors.
fn dictated_act_profile(settings: Settings, live: bool) -> Option<Settings> {
    if live
        || settings.mode != crate::settings::OverlayMode::Act
        || !settings.pause_on_input
        || !super::local_dictation(&settings)
    {
        return None;
    }
    Some(super::foreground_profile(settings, || live))
}

// Only a plain recap may use the text profile. The engine independently
// checks length, sensitive text and fresh consent before sharing context.
fn plain_recap(command: &Value) -> bool {
    command["dir"] == "command"
        && command["type"] == "follow_up"
        && command["task"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 256 && s.trim() == s && !s.chars().any(char::is_control))
        && command["ui"]
            .as_array()
            .is_some_and(|ui| matches!(ui.as_slice(), [v] if v == "confirm_picture"))
        && ["text", "previous_request", "previous_summary"]
            .iter()
            .all(|key| command[*key].as_str().is_some_and(crate::native_agent::preview_goal))
        && command.as_object().is_some_and(|fields| fields.len() == 7)
}

fn bar_worker(
    mut settings: Settings,
    command: &Value,
    pending: Option<&str>,
    flags: BarOptions<'_>,
    directory: impl FnOnce() -> Option<std::path::PathBuf>,
) -> Option<Invocation> {
    use crate::native_agent::reply;
    #[cfg(all(windows, feature = "native-runtime"))]
    let typed = !settings.mic_on && settings.mode == crate::settings::OverlayMode::Act;
    let dry = flags.dry
        && flags.preview.is_none()
        && (command["mode"] == "dry" || pending.is_some())
        && local_profile(&settings);
    if flags.live || flags.fake || (!dry && flags.preview.is_none() && flags.visual.is_none()) {
        return None;
    }
    // This is the disposable Settings snapshot owned by this admission.
    // The underlying selectors still reject unverified language overrides.
    let selected = std::mem::take(&mut settings.language);
    // Only the local overlay may select a worker for a Core-enriched
    // request. Validate the original command again inside the worker.
    let stripped;
    let command = if command.get("notes").is_some() {
        if !cfg!(windows) || settings.private_mode {
            return None;
        }
        crate::native_agent::app_notes::select_local(command).ok()?;
        stripped = crate::native_agent::app_notes::without_notes(command)?;
        &stripped
    } else {
        command
    };
    let plain = reply::request(selected, command)?;
    let command = plain.as_ref();
    let launch = if dry && dry_request(command, pending) {
        dry_launch(&directory()?, &settings)?
    } else if command["type"] == "follow_up" {
        let mode = pending?;
        if settings.mic_on
            && flags.visual == Some(OsStr::new("1"))
            && serde_json::from_str::<Value>(mode).ok()?["mode"] == "act"
        {
            if !plain_recap(command) {
                return None;
            }
            settings = dictated_act_profile(settings, flags.live)?;
        }
        local_follow_up(
            &directory()?,
            &settings,
            flags.fake,
            mode,
            flags.preview,
            flags.visual,
            flags.live,
        )?
    } else if command["mode"] == "act" {
        let flag = flags.visual?;
        if flag != "1" || !visual_request(command, pending, flags.live) {
            return None;
        }
        if settings.mic_on {
            settings = dictated_act_profile(settings, flags.live)?;
        }
        visual_launch(&directory()?, &settings, flags.fake, Some(flag))?
    } else {
        let flag = flags.preview?;
        if pending.is_some() || flag != "1" {
            return None;
        }
        overlay_preview(&directory()?, &settings, flags.fake, Some(flag), command, flags.live)?
    };
    let launch = reply::bind(launch, selected)?;
    #[cfg(all(windows, feature = "native-runtime"))]
    let launch = crate::native_agent::locator::bind(launch, typed, crate::native_agent::locator::enabled());
    Some(launch)
}

// Only Demo shares microphone normalization with authenticated Handoff.
fn overlay_settings(core: &Core, fake: bool) -> Settings {
    let settings = core.store.load();
    if fake || settings.model.is_demo() {
        super::foreground_profile(settings, || core.agent.duplex.requested_or_active())
    } else {
        settings
    }
}

// The previously deferred profiles ran the same timed Python script on
// either side of the bar. Keep its prompts and hold times for both routes.
// The ordinary native Handoff still uses its own immediate script.
fn saved_demo(settings: &Settings, fake: bool, core: &Core) -> Option<Settings> {
    super::inactive_demo_profile(settings, fake, std::env::var_os("VAYUN_TASK_POLICY").is_some(), || {
        core.agent.duplex.requested_or_active()
    })
}

pub(crate) fn timed_handoff(profile: &Settings, fake: bool, command: &Value) -> Option<Invocation> {
    if !profile.mcp_enabled || command["type"] != "start" {
        return None;
    }
    ui_demo(profile, fake, command, None)
}

fn standard_agent(value: Option<&OsStr>) -> bool {
    crate::native_agent::classic::choice(value) == crate::native_agent::classic::Choice::Standard
}

#[cfg(all(windows, feature = "native-runtime"))]
#[test]
fn an_unrecognized_agent_cannot_claim_default_or_classic_tasks() {
    use std::os::windows::ffi::OsStringExt;
    assert!(standard_agent(None));
    for option in ["", " Default ", "jiuWen", "  "] {
        assert!(standard_agent(Some(OsStr::new(option))));
    }
    for name in [OsString::from("clas sic"), OsString::from("other"), OsString::from_wide(&[0xd800])] {
        assert!(!classic_bar::requested(Some(&name)));
        assert!(!standard_agent(Some(&name)));
    }
    assert!(!standard_agent(Some(OsStr::new(" classic "))));
}

#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn locator_launch(
    dir: &Path,
    settings: &Settings,
    command: &Value,
    pending: Option<&str>,
    live: bool,
) -> Option<Invocation> {
    if configured() == Routing::Legacy
        || !standard_agent(std::env::var_os("VAYUN_AGENT").as_deref())
        || settings.mode != crate::settings::OverlayMode::Act
        || !visual_request(command, pending, live)
        || !crate::native_agent::locator::requested(command)
    {
        return None;
    }
    // No model server or saved language is used. Keep every other
    // foreground visual profile check, including input interruption.
    let mut profile = settings.clone();
    profile.language = Default::default();
    let mut launch = visual_launch(dir, &profile, demo_from_env(), visual_flag().as_deref())?;
    if crate::native_agent::locator::click_requested(command) {
        launch.args.push(crate::native_agent::locator::CLICK.into());
    } else if crate::native_agent::locator::watch_requested(command) {
        launch.args.push(crate::native_agent::locator::WATCH.into());
    }
    Some(launch)
}

pub(super) fn attach(agent: Agent, app: &AppHandle) -> Agent {
    #[cfg(all(windows, feature = "native-runtime"))]
    {
        use crate::native_agent::classic::{choice, Choice};
        // Select before policy, preview and remote planner admission. The
        // isolated build cannot spawn a generic worker on a refusal.
        match choice(std::env::var_os("VAYUN_AGENT").as_deref()) {
            Choice::Classic => return classic_bar::attach(agent, app),
            Choice::Invalid => return agent.with_handoff(|_| None).with_overlay(|_, _| None),
            Choice::Standard => {}
        }
    }
    #[cfg(all(windows, feature = "native-runtime"))]
    if let Some(raw) = std::env::var_os("VAYUN_TASK_POLICY") {
        let overlay = app.clone();
        let claimed = std::sync::atomic::AtomicBool::new(false);
        return agent.with_overlay(move |request, pending| {
            if pending.is_some() || demo_from_env() || std::env::var_os("VAYUN_NATIVE_AGENT").is_some()
                || !super::native_drive_enabled(std::env::var_os("VAYUN_NATIVE_DRIVE").as_deref())
            {
                return None;
            }
            let core = overlay.state::<Core>();
            if core.agent.duplex.requested_or_active() {
                return None;
            }
            let dir = bridge_dir(overlay.path().resource_dir().ok());
            let launch = crate::native_agent::policy_image::launch(&dir, &raw, &core.store.load(), request)?;
            (!claimed.swap(true, std::sync::atomic::Ordering::AcqRel)).then_some(launch)
        });
    }
    let route = configured();
    if route == Routing::Legacy {
        return agent;
    }
    let notes = app.clone();
    let agent = agent.with_note_policy(move |approved| {
        notes
            .try_state::<Core>()
            .is_some_and(|core| core.notes.load().is_ok_and(|saved| saved.permits(approved)))
    });
    let overlay = app.clone();
    let preview = std::env::var_os("VAYUN_LOCAL_PREVIEW");
    let dry = default_dry(route, preview.as_deref(), |key| std::env::var_os(key));
    let visual = visual_flag();
    let native_default = cfg!(all(windows, feature = "native-runtime")) && dry;
    let visual_configured = std::env::var_os("VAYUN_LOCAL_VISUAL_AGENT").is_some();
    let agent = agent.with_overlay(move |command, pending_mode| {
        let fake = demo_from_env();
        let core = overlay.state::<Core>();
        #[cfg(all(windows, feature = "native-runtime"))]
        if command["type"] == "set_live_voice" {
            if !standard_agent(std::env::var_os("VAYUN_AGENT").as_deref()) || pending_mode.is_some() {
                return None;
            }
            let dir = bridge_dir(overlay.path().resource_dir().ok());
            return crate::native_voice::bar::select(&dir, &core.store.load(), command, fake);
        }
        let settings = overlay_settings(&core, fake);
        #[cfg(all(windows, feature = "native-runtime"))]
        if crate::native_agent::locator::marked(command) {
            let dir = bridge_dir(overlay.path().resource_dir().ok());
            return locator_launch(&dir, &settings, command, pending_mode, core.agent.duplex.requested_or_active());
        }
        if let Some(profile) = saved_demo(&settings, fake, &core) {
            return ui_demo(&profile, fake, command, pending_mode);
        }
        ui_demo(&settings, fake, command, pending_mode).or_else(|| {
            if !dry && preview.is_none() && visual.is_none() {
                return None;
            }
            if dry && visual.is_some() && settings.private_mode
                && cfg!(all(windows, feature = "native-runtime"))
                && std::env::var_os("VAYUN_PRIVATE_VISUAL_AGENT").is_some_and(|v| v == "1")
            {
                let dir = bridge_dir(overlay.path().resource_dir().ok());
                return private_bar::select(
                    &dir, &settings, command, pending_mode, fake, core.agent.duplex.requested_or_active(),
                );
            }
            if dry && visual.is_some() && settings.background_input && super::directed_background_enabled() {
                let dir = bridge_dir(overlay.path().resource_dir().ok());
                return background_bar::select(
                    &dir, &settings, command, pending_mode, fake, core.agent.duplex.requested_or_active(),
                );
            }
            if dry && !native_default {
                if let Some(mode) = requested_mode(command, pending_mode) {
                    let live = core.agent.duplex.requested_or_active();
                    if native_bar::default_mode(&settings, &mode, fake, live, visual_configured) {
                        let dir = bridge_dir(overlay.path().resource_dir().ok());
                        return native_bar::select(&dir, settings, command, pending_mode, &mode, fake, live);
                    }
                }
            }
            if native_default {
                let mode = requested_mode(command, pending_mode)?;
                // A model that runs elsewhere has the same three modes, and no image route to defer to.
                #[cfg(all(windows, feature = "native-runtime"))]
                if settings.brain().is_some() || hosted::chosen(&settings) {
                    let dir = bridge_dir(overlay.path().resource_dir().ok());
                    let live = core.agent.duplex.requested_or_active();
                    let select = if settings.brain().is_some() { realtime_bar::select } else { cloud_bar::select };
                    return select(&dir, &settings, command, pending_mode, fake, live);
                }
                if native_text_mode(&mode, visual_configured) {
                    let dir = bridge_dir(overlay.path().resource_dir().ok());
                    return native_bar::select(&dir, settings, command, pending_mode, &mode,
                        fake, core.agent.duplex.requested_or_active());
                }
            }
            bar_selection(
                settings,
                command,
                pending_mode,
                BarOptions {
                    dry,
                    preview: preview.as_deref(),
                    visual: visual.as_deref(),
                    live: core.agent.duplex.requested_or_active(),
                    fake,
                },
                || Some(bridge_dir(overlay.path().resource_dir().ok())),
            )
        })
    });
    let handle = app.clone();
    let dry_remote = handoff_dry_enabled(route, |key| std::env::var_os(key));
    let text_remote = dry_remote && text::default_handoff(|key| std::env::var_os(key));
    let visual_remote = std::env::var_os("VAYUN_NATIVE_HANDOFF_VISUAL").is_some_and(|v| v == "1")
        && super::native_drive_enabled(std::env::var_os("VAYUN_NATIVE_DRIVE").as_deref());
    agent.with_handoff(move |command| {
        #[cfg(all(windows, feature = "native-runtime"))]
        if crate::native_agent::locator::marked(command) {
            return None;
        }
        let fake = demo_from_env();
        let core = handle.state::<Core>();
        let settings = overlay_settings(&core, fake);
        if let Some(profile) = saved_demo(&settings, fake, &core) {
            return timed_handoff(&profile, fake, command);
        }
        let dir = bridge_dir(handle.path().resource_dir().ok());
        if !fake && !settings.model.is_demo() && (dry_remote || visual_remote) {
            let live = core.agent.duplex.requested_or_active();
            if let Some(launch) = dry_handoff(&dir, &settings, command, dry_remote, live) {
                return Some(launch);
            }
            if let Some(launch) = text::handoff(&dir, &settings, command, text_remote, live) {
                return Some(launch);
            }
            let background = if settings.background_input && super::directed_background_enabled() {
                std::env::var_os("VAYUN_NATIVE_HANDOFF_BACKGROUND").or_else(|| Some("multi-editor".into()))
            } else {
                None
            };
            if let Some(mut launch) = visual_handoff(
                &dir, &settings, route, command, visual_remote, live, background.as_deref(),
            ) {
                if settings.background_input {
                    return Some(launch);
                }
                // Only this claimed, opted-in local Act request can use
                // checked plans. Keep the base visual selector unchanged.
                if cfg!(all(windows, feature = "native-runtime")) {
                    launch.args.push(crate::native_agent::HANDOFF_PLAN.into());
                }
                return Some(launch);
            }
        }
        let shown = cfg!(all(windows, feature = "native-runtime")) && dry_remote && command["mode"] == "guide";
        let route = match route {
            Routing::Local if shown => Routing::LocalPreview,
            Routing::LocalAndCloud if shown => Routing::LocalPreviewAndCloud,
            _ => route,
        };
        select(&dir, &settings, fake, route, command).or_else(|| hosted_off(&settings, route, command))
    })
}

mod background_bar;
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) mod classic_bar;
#[cfg(all(windows, feature = "native-runtime"))]
mod cloud_bar;
mod hosted;
#[cfg(all(windows, feature = "native-runtime"))]
mod realtime_bar;
mod native_bar;
mod text;
mod private_bar;

// An explicit visual Act setting must never disable caption-only Guide.
fn native_text_mode(mode: &str, visual_configured: bool) -> bool {
    mode == "guide" || (mode == "act" && !visual_configured)
}

fn requested_mode(command: &Value, pending: Option<&str>) -> Option<String> {
    match command["type"].as_str()? {
        "start" if pending.is_none() => Some(command["mode"].as_str()?.to_owned()),
        "follow_up" => {
            let mode = crate::mcp_native::parse_json(pending?.as_bytes())?;
            if mode["dir"] != "command" || mode["type"] != "set_mode" || has_overrides(&mode) {
                return None;
            }
            Some(mode["mode"].as_str()?.to_owned())
        }
        _ => None,
    }
}

#[cfg(all(test, windows, feature = "native-drive"))]
mod dictated_dry_tests;
#[cfg(all(test, windows, feature = "native-drive"))]
mod dry_handoff_tests;

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;
    use crate::model_ref::ModelRef;
    use serde_json::json;

    #[test]
    fn local_guide_remains_available_with_an_explicit_visual_act_setting() {
        for configured in [false, true] {
            assert!(native_text_mode("guide", configured));
            assert_eq!(native_text_mode("act", configured), !configured);
            for mode in ["dry", "background", "unknown"] {
                assert!(!native_text_mode(mode, configured));
            }
        }
    }

    fn example(model: &str) -> Settings {
        Settings {
            model: ModelRef::parse(model).unwrap(),
            mcp_enabled: true,
            ..Settings::default()
        }
    }

    fn start(mode: &str) -> Value {
        json!({"type":"start", "mode":mode, "task":"sample", "text":"sample"})
    }

    fn dry_bar(
        settings: &Settings,
        msg: &Value,
        pending: Option<&str>,
        preview: Option<&OsStr>,
        live: bool,
    ) -> Option<Invocation> {
        bar_worker(
            settings.clone(),
            msg,
            pending,
            BarOptions {
                dry: default_dry(Routing::Demo, preview, |_| None),
                preview,
                visual: None,
                live,
                fake: false,
            },
            || Some("absent".into()),
        )
    }

    #[test]
    fn local_bar_dry_and_recap_share_the_selected_worker_without_preloading_python() {
        use crate::language::Language;
        use crate::settings::OverlayMode;
        let enabled = default_dry(Routing::Demo, None, |_| None);
        assert!(enabled);
        for provider in ["ollama/local", "lmstudio/local"] {
            for language in [Language::Auto, Language::Thai] {
                let settings = Settings {
                    mode: OverlayMode::Dry,
                    mcp_enabled: false,
                    language,
                    ..example(provider)
                };
                assert!(defer_dry(&settings, enabled, false, || false));
                let mut first = json!({"dir":"command","type":"start","task":"one","mode":"dry",
                    "text":"แนะนำขั้นตอน","ui":["confirm_picture"],"background":false});
                let mut next = json!({"dir":"command","type":"follow_up","task":"one","text":"อธิบายเพิ่ม",
                    "ui":["confirm_picture"],"previous_request":"แนะนำขั้นตอน","previous_summary":"คำแนะนำ"});
                if let Some(tag) = language.tag() {
                    first["language"] = json!(tag);
                    next["language"] = json!(tag);
                }
                let launch = dry_bar(&settings, &first, None, None, false).unwrap();
                assert!(launch.program.as_os_str().is_empty());
                assert_eq!(launch.cwd, Path::new("absent"));
                assert_eq!(launch.env, settings.model.env());
                if language == Language::Thai {
                    assert_eq!(launch.args, ["--native-agent", "--local-dry", "--reply-language=th"]);
                } else {
                    assert_eq!(launch.args, ["--native-agent", "--local-dry"]);
                }
                assert!(!crate::native_agent::supports_cloud(&launch));
                assert!(crate::native_agent::visual_model(&launch).is_none());
                for pending in [
                    r#"{"dir":"command","type":"set_mode","mode":"dry"}"#,
                    r#"{"dir":"command","type":"set_mode","mode":"dry","background":false}"#,
                ] {
                    assert_eq!(
                        dry_bar(&settings, &next, Some(pending), None, false).as_ref(),
                        Some(&launch)
                    );
                    assert!(dry_bar(&settings, &first, Some(pending), None, false).is_none());
                }
                assert!(dry_bar(&settings, &next, None, None, false).is_none());
                let mcp = Settings {
                    mcp_enabled: true,
                    ..settings.clone()
                };
                assert_eq!(dry_bar(&mcp, &first, None, None, false).as_ref(), Some(&launch));
                assert!(select(Path::new("absent"), &mcp, false, Routing::Demo, &first).is_none());
                if language == Language::Thai {
                    first["language"] = json!("ja");
                    assert!(dry_bar(&settings, &first, None, None, false).is_none());
                }
            }
        }
    }

    #[test]
    fn dry_defaults_obey_rollbacks_and_leave_the_explicit_preview_unchanged() {
        let settings = Settings {
            mode: crate::settings::OverlayMode::Dry,
            ..example("ollama/local")
        };
        let first = json!({"dir":"command","type":"start","task":"one","mode":"dry",
            "text":"Plan a task","ui":["confirm_picture"]});
        assert!(!default_dry(Routing::Legacy, None, |_| None));
        for (name, value) in [
            ("VAYUN_NATIVE_DRIVE", "0"),
            ("VAYUN_NATIVE_DRIVE", "unknown"),
            ("VAYUN_AGENT", " Classic "),
            ("VAYUN_AGENT", "unknown"),
        ] {
            assert!(!default_dry(Routing::Demo, None, |key| (key == name).then(|| value.into())));
        }
        for value in ["", "0", "unknown", "1"] {
            let preview = Some(OsStr::new(value));
            let enabled = default_dry(Routing::Demo, preview, |_| None);
            assert!(!defer_dry(&settings, enabled, false, || false));
            let selected = dry_bar(&settings, &first, None, preview, false);
            if value == "1" {
                assert_eq!(selected.unwrap().args, ["--native-agent", "--local-preview"]);
            } else {
                assert!(selected.is_none());
            }
        }
    }

    #[test]
    fn default_dry_never_takes_over_other_modes_or_a_voice_session() {
        use crate::settings::{OverlayMode, TaskModel, VoiceSource};
        let base = Settings {
            mode: OverlayMode::Dry,
            ..example("ollama/local")
        };
        let request = json!({"dir":"command","type":"start","task":"one","mode":"dry",
            "text":"Check Mail","ui":["confirm_picture"]});
        assert!(!defer_dry(&base, true, true, || false));
        assert!(!defer_dry(&base, true, false, || true));
        assert!(dry_bar(&base, &request, None, None, true).is_none());
        for mode in [OverlayMode::Act, OverlayMode::Background, OverlayMode::Guide] {
            assert!(!defer_dry(&Settings { mode, ..base.clone() }, true, false, || false));
        }
        for other in [
            Settings {
                private_mode: true,
                ..base.clone()
            },
            Settings {
                mic_on: true,
                voice_source: Some(VoiceSource::Dictation),
                ..base.clone()
            },
            Settings {
                voice_on: Some(true),
                ..base.clone()
            },
            Settings {
                voice_approvals: true,
                ..base.clone()
            },
            Settings {
                pause_on_input: false,
                ..base.clone()
            },
            Settings {
                early_start: true,
                ..base.clone()
            },
            Settings {
                background_input: true,
                ..base.clone()
            },
            Settings {
                task_model: TaskModel::GeminiLive,
                ..base.clone()
            },
        ]
        .into_iter()
        .chain(
            ["demo/scripted", "openai/model", "custom/test", "ollama/local:cloud"].map(|name| Settings {
                model: example(name).model,
                ..base.clone()
            }),
        ) {
            assert!(!defer_dry(&other, true, false, || false));
            assert!(dry_bar(&other, &request, None, None, false).is_none());
        }
        for (field, value) in [
            ("mode", json!("act")),
            ("mode", json!("guide")),
            ("type", json!("drive")),
            ("ui", json!(["other"])),
            ("task", json!(" bad")),
            ("text", json!("data:image/png")),
            ("background", json!(true)),
            ("early", json!(true)),
            ("steer", json!(true)),
            ("remote", json!("id")),
            ("language", json!("th")),
            ("notes", json!([])),
            ("previous_request", json!("new")),
        ] {
            let mut changed = request.clone();
            changed[field] = value;
            assert!(dry_bar(&base, &changed, None, None, false).is_none(), "{field}");
        }
        let mut next = json!({"dir":"command","type":"follow_up","task":"one","text":"Explain",
            "ui":["confirm_picture"],"previous_request":"Check Mail","previous_summary":"Plan"});
        for pending in [
            "invalid",
            r#"{"type":"set_mode","mode":"dry"}"#,
            r#"{"dir":"command","type":"set_mode","mode":"act"}"#,
            r#"{"dir":"command","type":"set_mode","mode":"guide"}"#,
            r#"{"dir":"command","type":"set_mode","mode":"dry","background":true}"#,
            r#"{"dir":"command","type":"set_mode","mode":"dry","other":false}"#,
        ] {
            assert!(dry_bar(&base, &next, Some(pending), None, false).is_none());
        }
        next["steer"] = json!(true);
        let pending = r#"{"dir":"command","type":"set_mode","mode":"dry"}"#;
        assert!(dry_bar(&base, &next, Some(pending), None, false).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn default_dry_keeps_local_notes_out_of_the_invocation() {
        let settings = example("ollama/local");
        let mut request = json!({"dir":"command","type":"start","task":"one","mode":"dry",
            "text":"Check Mail","ui":["confirm_picture"]});
        let worker = dry_bar(&settings, &request, None, None, false).unwrap();
        request["notes"] = json!({"Mail":["Use short titles"]});
        assert_eq!(dry_bar(&settings, &request, None, None, false).as_ref(), Some(&worker));
        // The app in front may only come with the notes. Neither reaches the worker's arguments.
        request["front_app"] = json!("Mail");
        assert_eq!(dry_bar(&settings, &request, None, None, false), Some(worker));
        request.as_object_mut().unwrap().remove("notes");
        assert!(dry_bar(&settings, &request, None, None, false).is_none());
    }

    #[test]
    fn local_recap_requires_the_selected_mode_and_an_eligible_foreground_profile() {
        let on = Some(OsStr::new("1"));
        let mut settings = example("ollama/test");
        settings.pause_on_input = true;
        settings.voice_approvals = false;
        for mode in ["act", "dry", "guide"] {
            let pending = json!({"dir":"command","type":"set_mode","mode":mode}).to_string();
            let route = |settings: &Settings, pending: &str, preview: Option<&OsStr>, visual: Option<&OsStr>, live| {
                local_follow_up(Path::new(""), settings, false, pending, preview, visual, live)
            };
            let selected = route(&settings, &pending, on, on, false).unwrap();
            assert_eq!(
                selected.args[1],
                if mode == "act" {
                    "--local-visual"
                } else {
                    "--local-preview"
                }
            );
            assert!(route(&settings, &pending, on, on, true).is_none());
            let wrong = if mode == "act" { (on, None) } else { (None, on) };
            assert!(route(&settings, &pending, wrong.0, wrong.1, false).is_none());
            for changed in [
                Settings {
                    private_mode: true,
                    ..settings.clone()
                },
                Settings {
                    pause_on_input: false,
                    ..settings.clone()
                },
                Settings {
                    voice_approvals: true,
                    ..settings.clone()
                },
                Settings {
                    mic_on: true,
                    ..settings.clone()
                },
                example("openai/test"),
                example("ollama/cloud-test"),
            ] {
                assert!(route(&changed, &pending, on, on, false).is_none());
            }
            let background = json!({"dir":"command","type":"set_mode","mode":mode,"background":true}).to_string();
            assert!(route(&settings, &background, on, on, false).is_none());
        }
    }

    #[test]
    fn local_handoff_cannot_change_the_request_during_overlay_delivery() {
        use crate::remote::{Asker, Waiting};
        use std::time::Instant;
        for drive in [false, true] {
            let text = "sample".to_owned();
            let mode = "dry".to_owned();
            let action = if drive {
                RemoteAction::Begin { text, mode }
            } else {
                RemoteAction::RunTask { text, mode }
            };
            let kind = if drive { "drive" } else { "start" };
            for (key, value) in [
                ("type", json!(if drive { "start" } else { "drive" })),
                ("mode", json!("act")),
                ("text", json!("substitution")),
                ("background", json!(true)),
                ("early", json!(true)),
                ("steer", json!(true)),
                ("mode", json!("dry")),
            ] {
                let held = Waiting::default();
                let now = Instant::now();
                let id = held
                    .hold(
                        Pending {
                            request: action.clone(),
                            reply: (),
                            generation: 7,
                            scope_revision: None,
                        },
                        now,
                    )
                    .unwrap();
                let mut message = start("dry");
                message["dir"] = json!("command");
                message["type"] = json!(kind);
                message[key] = value;
                let line = message.to_string();
                let mut declined = false;
                let result = claim(&line, Some(&id), &held, now, |()| declined = true);
                assert_eq!(declined, matches!(result, Asker::Lapsed(_)));
                assert_eq!(
                    matches!(result, Asker::Agent(_)),
                    message["mode"] == "dry" && key == "mode",
                    "{key}"
                );
                assert!(!held.current(&id, now));
            }
        }
    }

    #[test]
    fn direct_demo_is_scripted_even_without_mcp_and_cannot_select_a_real_planner() {
        let settings = Settings::default();
        let mut command = start("act");
        command["dir"] = json!("command");
        let selected = ui_demo(&settings, false, &command, None).unwrap();
        assert!(crate::native_agent::selected(&selected));
        assert!(!crate::native_agent::supports_local(&selected));
        assert!(!crate::native_agent::supports_cloud(&selected));
        assert!(selected.env.is_empty());
        for marker in ["--fake", "--ui-demo", "--confirm-all"] {
            assert!(selected.args.iter().any(|arg| arg == marker));
        }
        assert!(select(Path::new(""), &settings, false, Routing::Demo, &command).is_none());

        let real = example("openai/never-contact");
        assert!(ui_demo(&real, false, &command, None).is_none());
        assert!(ui_demo(&real, true, &command, None).unwrap().env.is_empty());
        for key in ["background", "early", "steer"] {
            let mut other = command.clone();
            other[key] = json!(true);
            assert!(ui_demo(&settings, false, &other, None).is_none());
        }
        for other in [
            Settings {
                private_mode: true,
                ..settings.clone()
            },
            Settings {
                background_input: true,
                ..settings.clone()
            },
            Settings {
                early_start: true,
                ..settings.clone()
            },
            Settings {
                voice_on: Some(true),
                ..settings.clone()
            },
            Settings {
                mic_on: true,
                ..settings.clone()
            },
            Settings {
                task_model: crate::settings::TaskModel::GeminiLive,
                ..settings.clone()
            },
        ] {
            assert!(ui_demo(&other, false, &command, None).is_none());
        }
        command["type"] = json!("drive");
        assert!(ui_demo(&settings, false, &command, None).is_none());
        command["type"] = json!("follow_up");
        assert!(ui_demo(&settings, false, &command, None).is_none());
        assert!(ui_demo(&settings, false, &command, Some(r#"{"mode":"act","background":true}"#)).is_none());
        assert!(ui_demo(&settings, false, &command, Some(r#"{"mode":"guide"}"#)).is_some());
    }

    #[cfg(all(windows, feature = "native-drive"))]
    #[test]
    fn dictated_text_can_only_preview_on_the_local_bar_without_a_voice_session() {
        use crate::settings::{OverlayMode, VoiceSource};
        let dir = Path::new("absent");
        let on = Some(OsStr::new("1"));
        for provider in ["ollama/local", "lmstudio/local"] {
            let mut settings = Settings {
                mic_on: true,
                voice_source: Some(VoiceSource::Dictation),
                mode: OverlayMode::Guide,
                ..example(provider)
            };
            let original = settings.clone();
            for mode in ["dry", "guide"] {
                let request = json!({"dir":"command","type":"start","mode":mode,"task":"t",
                    "text":"ตรวจข้อความนี้", "ui":["confirm_picture"], "background":false});
                let pending = json!({"dir":"command","type":"set_mode","mode":mode}).to_string();
                let first = overlay_preview(dir, &settings, false, on, &request, false).unwrap();
                let next = local_follow_up(dir, &settings, false, &pending, on, on, false).unwrap();
                assert_eq!(first, next);
                assert_eq!(first.args, ["--native-agent", "--local-preview"]);
                assert_eq!(first.env, settings.model.env());
                assert!(first.program.as_os_str().is_empty());
                assert!(overlay_preview(dir, &settings, false, on, &request, true).is_none());
                assert!(local_follow_up(dir, &settings, false, &pending, on, on, true).is_none());
                assert!(select(dir, &settings, false, Routing::LocalPreview, &request).is_none());
                for flag in [None, Some(OsStr::new("0")), Some(OsStr::new("true"))] {
                    assert!(overlay_preview(dir, &settings, false, flag, &request, false).is_none());
                    assert!(local_follow_up(dir, &settings, false, &pending, flag, on, false).is_none());
                }
            }
            assert_eq!(settings, original);
            assert!(visual_launch(dir, &settings, false, on).is_none());
            let act = r#"{"dir":"command","type":"set_mode","mode":"act"}"#;
            assert!(local_follow_up(dir, &settings, false, act, on, on, false).is_none());
            settings.mcp_enabled = false;
            assert!(preview_worker(dir, &settings, false, on, false).is_some());
            assert!(preview_worker(dir, &settings, true, on, false).is_none());
            for excluded in [
                Settings {
                    voice_source: None,
                    ..settings.clone()
                },
                Settings {
                    voice_source: Some(VoiceSource::OpenAi),
                    ..settings.clone()
                },
                Settings {
                    voice_approvals: true,
                    ..settings.clone()
                },
                Settings {
                    voice_on: Some(true),
                    ..settings.clone()
                },
                Settings {
                    private_mode: true,
                    ..settings.clone()
                },
                Settings {
                    pause_on_input: false,
                    ..settings.clone()
                },
                Settings {
                    background_input: true,
                    ..settings.clone()
                },
                Settings {
                    early_start: true,
                    ..settings.clone()
                },
                Settings {
                    task_model: crate::settings::TaskModel::GeminiLive,
                    ..settings.clone()
                },
                Settings {
                    language: crate::language::Language::Thai,
                    ..settings.clone()
                },
                Settings {
                    model: example("ollama/cloud-test").model,
                    ..settings.clone()
                },
                Settings {
                    model: example("openai/example").model,
                    ..settings.clone()
                },
            ] {
                assert!(preview_worker(dir, &excluded, false, on, false).is_none());
            }
        }
    }

    #[cfg(all(windows, feature = "native-drive"))]
    #[test]
    fn visual_dictation_selects_the_same_local_worker_only_for_completed_bar_text() {
        use crate::language::Language;
        use crate::settings::{OverlayMode, VoiceSource};
        let on = Some(OsStr::new("1"));
        let act = r#"{"dir":"command","type":"set_mode","mode":"act"}"#;
        let choose = |s: &Settings, command: &Value, pending: Option<&str>, visual: Option<&OsStr>, live| {
            bar_worker(
                s.clone(),
                command,
                pending,
                BarOptions {
                    dry: false,
                    preview: None,
                    visual,
                    live,
                    fake: false,
                },
                || Some("absent".into()),
            )
        };
        for (model, language) in [("ollama/local", Language::Auto), ("lmstudio/local", Language::Thai)] {
            let settings = Settings {
                mic_on: true,
                voice_source: Some(VoiceSource::Dictation),
                mode: OverlayMode::Act,
                language,
                ..example(model)
            };
            let mut first = json!({"dir":"command","type":"start","task":"test","text":"อ่านบันทึก",
                "mode":"act","ui":["confirm_picture"],"background":false});
            let mut next = json!({"dir":"command","type":"follow_up","task":"test","text":"อ่านอีกครั้ง",
                "previous_request":"อ่านบันทึก","previous_summary":"บันทึกเดิม","ui":["confirm_picture"]});
            if let Some(tag) = language.tag() {
                first["language"] = json!(tag);
                next["language"] = json!(tag);
            }
            let worker = choose(&settings, &first, None, on, false).unwrap();
            assert_eq!(worker, choose(&settings, &next, Some(act), on, false).unwrap());
            assert_eq!(worker.args[1], "--local-visual");
            assert_eq!(
                worker.args.get(2).map(String::as_str),
                language.tag().map(|_| "--reply-language=th")
            );
            assert_eq!(worker.env, settings.model.env());
            assert!(worker.program.as_os_str().is_empty());
            assert!(!crate::native_agent::supports_cloud(&worker));
            assert!(defer_dictated_act(&settings, false, Routing::Demo, on));
            assert!(!defer_dictated_act(&settings, false, Routing::Legacy, on));
            assert!(!defer_dictated_act(&settings, true, Routing::Demo, on));
            assert!(select(Path::new(""), &settings, false, Routing::LocalAndCloud, &first).is_none());
            assert!(visual_launch(Path::new(""), &settings, false, on).is_none());
            assert!(choose(&settings, &next, None, on, false).is_none());
            assert!(choose(&settings, &first, Some(act), on, false).is_none());
            for pending in [
                r#"{"dir":"command","type":"set_mode","mode":"dry"}"#,
                r#"{"dir":"command","type":"set_mode","mode":"act","background":true}"#,
            ] {
                assert!(choose(&settings, &next, Some(pending), on, false).is_none());
            }
            for (command, pending) in [(&first, None), (&next, Some(act))] {
                assert!(choose(&settings, command, pending, on, true).is_none());
                for flag in [None, Some(OsStr::new("0")), Some(OsStr::new("true"))] {
                    assert!(choose(&settings, command, pending, flag, false).is_none());
                    assert!(!defer_dictated_act(&settings, false, Routing::Demo, flag));
                }
                for (field, value) in [
                    ("early", json!(true)),
                    ("steer", json!(true)),
                    ("remote", json!("id")),
                    ("notes", json!({})),
                    ("front_app", json!("Draft")),
                    ("background", json!(true)),
                    ("language", json!("fr")),
                    ("ui", json!([])),
                    ("text", json!(" ")),
                ] {
                    let mut invalid = command.clone();
                    invalid[field] = value;
                    assert!(choose(&settings, &invalid, pending, on, false).is_none(), "{field}");
                }
            }
            assert!(settings.mic_on);
            assert_eq!(settings.language, language);
        }
    }

    #[cfg(all(windows, feature = "native-drive"))]
    #[test]
    fn visual_dictation_requires_foreground_with_pause_and_no_audio_worker() {
        use crate::settings::{OverlayMode, TaskModel, VoiceSource};
        let settings = Settings {
            mic_on: true,
            voice_source: Some(VoiceSource::Dictation),
            mode: OverlayMode::Act,
            mcp_enabled: false,
            ..example("ollama/local")
        };
        let on = Some(OsStr::new("1"));
        assert!(defer_dictated_act(&settings, false, Routing::Demo, on));
        assert!(dictated_act_profile(settings.clone(), true).is_none());
        for blocked in [
            Settings {
                mic_on: false,
                ..settings.clone()
            },
            Settings {
                voice_source: None,
                ..settings.clone()
            },
            Settings {
                voice_source: Some(VoiceSource::OpenAi),
                ..settings.clone()
            },
            Settings {
                voice_on: Some(true),
                ..settings.clone()
            },
            Settings {
                voice_approvals: true,
                ..settings.clone()
            },
            Settings {
                task_model: TaskModel::GeminiLive,
                ..settings.clone()
            },
            Settings {
                early_start: true,
                ..settings.clone()
            },
            Settings {
                private_mode: true,
                ..settings.clone()
            },
            Settings {
                background_input: true,
                ..settings.clone()
            },
            Settings {
                mode: OverlayMode::Background,
                ..settings.clone()
            },
            Settings {
                mode: OverlayMode::Guide,
                ..settings.clone()
            },
            Settings {
                pause_on_input: false,
                ..settings.clone()
            },
        ] {
            assert!(!defer_dictated_act(&blocked, false, Routing::Demo, on));
            assert!(dictated_act_profile(blocked, false).is_none());
        }
        for name in [
            "custom/example",
            "openai/example",
            "ollama/model:cloud",
            "demo/scripted",
        ] {
            let blocked = Settings {
                model: example(name).model,
                ..settings.clone()
            };
            assert!(!defer_dictated_act(&blocked, false, Routing::Demo, on));
        }
    }

    #[test]
    fn explicit_language_defers_only_for_the_selected_local_mode() {
        use crate::settings::OverlayMode;
        let on = Some(OsStr::new("1"));
        for mode in [
            OverlayMode::Act,
            OverlayMode::Dry,
            OverlayMode::Guide,
            OverlayMode::Background,
        ] {
            let mut settings = Settings {
                mode,
                mcp_enabled: false,
                language: crate::language::Language::Thai,
                ..example("lmstudio/local")
            };
            assert_eq!(
                defer_named(&settings, false, Routing::Demo, on, None),
                matches!(mode, OverlayMode::Dry | OverlayMode::Guide)
            );
            assert_eq!(
                defer_named(&settings, false, Routing::Demo, None, on),
                mode == OverlayMode::Act
            );
            assert!(!defer_named(&settings, false, Routing::Legacy, on, on));
            assert!(!defer_named(&settings, false, Routing::Demo, None, None));
            assert!(!defer_named(&settings, true, Routing::Demo, on, on));
            assert_eq!(settings.language, crate::language::Language::Thai);
            for other in ["openai/model", "custom/test", "ollama/model:cloud"] {
                settings.model = example(other).model;
                assert!(!defer_named(&settings, false, Routing::Demo, on, on));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_overlay_selects_only_reviewable_note_requests() {
        let on = OsStr::new("1");
        let choose = |settings, command: &Value| {
            bar_worker(
                settings,
                command,
                None,
                BarOptions {
                    dry: false,
                    preview: Some(on),
                    visual: Some(on),
                    live: false,
                    fake: false,
                },
                || Some("absent".into()),
            )
        };
        for mode in ["act", "dry", "guide"] {
            let mut settings = example("ollama/local");
            let mut msg = json!({"dir":"command","type":"start","mode":mode,"task":"one",
                "text":"Read Mail","ui":["confirm_picture"],"notes":{"Mail":["Use short titles"]}});
            let launch = choose(settings.clone(), &msg).unwrap();
            msg["text"] = json!("Read Calendar");
            assert_eq!(choose(settings.clone(), &msg).as_ref(), Some(&launch));
            msg["front_app"] = json!("Mail");
            assert_eq!(choose(settings.clone(), &msg), Some(launch));
            let mut alone = msg.clone();
            alone.as_object_mut().unwrap().remove("notes");
            assert!(choose(settings.clone(), &alone).is_none());
            msg.as_object_mut().unwrap().remove("front_app");
            settings.private_mode = true;
            assert!(choose(settings, &msg).is_none());
        }
    }

    #[test]
    fn selected_answer_language_is_bound_to_a_local_worker_and_the_matching_bar_request() {
        use crate::language::{for_request, with_language, Language};
        let on = OsStr::new("1");
        let mut settings = example("ollama/local");
        settings.language = Language::Thai;
        let choose = |s: &Settings, command: &Value, pending: Option<&str>, preview: bool, visual: bool, live| {
            bar_worker(
                s.clone(),
                command,
                pending,
                BarOptions {
                    dry: false,
                    preview: preview.then_some(on),
                    visual: visual.then_some(on),
                    live,
                    fake: false,
                },
                || Some("missing".into()),
            )
        };
        for mode in ["act", "dry", "guide"] {
            let mut start =
                json!({"dir":"command","type":"start","task":"t","mode":mode,"text":"สรุป","ui":["confirm_picture"]});
            let pending = json!({"dir":"command","type":"set_mode","mode":mode}).to_string();
            let next = json!({"dir":"command","type":"follow_up","task":"t","text":"แล้วต่อไปล่ะ","ui":["confirm_picture"],
                "language":"th","previous_request":"สรุป","previous_summary":"ตัวอย่าง"});
            assert!(choose(&settings, &start, None, true, true, false).is_none());
            start["language"] = json!("th");
            let worker = choose(&settings, &start, None, true, true, false).unwrap();
            let again = choose(&settings, &next, Some(&pending), true, true, false).unwrap();
            assert_eq!(worker, again);
            assert_eq!(
                worker.args[1],
                if mode == "act" {
                    "--local-visual"
                } else {
                    "--local-preview"
                }
            );
            assert_eq!(worker.args[2], "--reply-language=th");
            assert_eq!(worker.env, settings.model.env());
            assert!(worker.program.as_os_str().is_empty());
            assert!(choose(&settings, &start, None, mode == "act", mode != "act", false).is_none());
            assert!(choose(&settings, &start, None, true, true, true).is_none());
            assert!(choose(&settings, &next, None, true, true, false).is_none());
            for (field, invalid) in [
                ("language", json!(null)),
                ("language", json!("ja")),
                ("language", json!("auto")),
                ("language", json!(["th"])),
                ("notes", json!([])),
                ("front_app", json!("Untrusted")),
                ("background", json!(true)),
                ("early", json!(true)),
                ("steer", json!(true)),
                ("remote", json!("r")),
                ("provider", json!("custom")),
                ("ui", json!(["other"])),
            ] {
                for (mut command, mode_line) in [(start.clone(), None), (next.clone(), Some(pending.as_str()))] {
                    command[field] = invalid.clone();
                    assert!(
                        choose(&settings, &command, mode_line, true, true, false).is_none(),
                        "{field}"
                    );
                }
            }
            let mut japanese = settings.clone();
            japanese.language = Language::Japanese;
            assert!(choose(&japanese, &next, Some(&pending), true, true, false).is_none());
            start["language"] = json!("ja");
            let changed = choose(&japanese, &start, None, true, true, false).unwrap();
            assert_ne!(worker, changed);
            let wire = with_language(start.to_string(), for_request(true, settings.language));
            let remote: Value = serde_json::from_str(&wire).unwrap();
            let selected = select(Path::new("missing"), &settings, false, Routing::LocalPreview, &remote).unwrap();
            assert!(!selected.args.iter().any(|a| a.starts_with("--reply-language")));
            assert_eq!(settings.language, Language::Thai);
        }
    }

    #[test]
    fn direct_preview_needs_its_own_opt_in_and_an_ordinary_first_request() {
        let dir = Path::new("absent");
        let flag = Some(OsStr::new("1"));
        let request = |mode| {
            json!({"dir":"command","task":"preview","type":"start","mode":mode,
            "ui":["confirm"],"text":"ตรวจบันทึก","background":false})
        };
        for model in ["ollama/example", "lmstudio/example"] {
            let mut settings = example(model);
            settings.mcp_enabled = false;
            for mode in ["dry", "guide"] {
                let msg = request(mode);
                let launch = overlay_preview(dir, &settings, false, flag, &msg, false).unwrap();
                assert!(crate::native_agent::selected(&launch));
                assert!(!crate::native_agent::supports_cloud(&launch));
                assert!(launch.args.iter().any(|arg| arg == "--local-preview"));
                assert!(launch
                    .env
                    .iter()
                    .all(|(key, _)| matches!(key.as_str(), "VAYUN_PROVIDER" | "VAYUN_MODEL")));
                for off in [None, Some(OsStr::new("0")), Some(OsStr::new("true"))] {
                    assert!(overlay_preview(dir, &settings, false, off, &msg, false).is_none());
                }
                assert!(overlay_preview(dir, &settings, true, flag, &msg, false).is_none());
            }
            assert!(overlay_preview(dir, &settings, false, flag, &request("act"), false).is_none());
            for (field, value) in [
                ("type", json!("drive")),
                ("type", json!("follow_up")),
                ("early", json!(true)),
                ("remote", json!("id")),
                ("notes", json!([])),
                ("front_app", json!("Demo")),
                ("language", json!("th")),
                ("background", json!(true)),
                ("recap", json!({})),
                ("steer", json!(true)),
                ("text", json!("ก".repeat(1366))),
                ("text", json!(" ")),
                ("text", json!("data:image/png")),
                ("text", json!("bad\u{0}text")),
            ] {
                let mut msg = request("dry");
                msg[field] = value;
                assert!(
                    overlay_preview(dir, &settings, false, flag, &msg, false).is_none(),
                    "{field}"
                );
            }
            settings.language = crate::language::Language::Thai;
            assert!(overlay_preview(dir, &settings, false, flag, &request("guide"), false).is_none());
        }
        for name in ["demo/scripted", "openai/example", "custom/example"] {
            let settings = example(name);
            assert!(overlay_preview(dir, &settings, false, flag, &request("dry"), false).is_none());
        }
        let settings = example("ollama/example");
        for excluded in [
            Settings {
                mic_on: true,
                ..settings.clone()
            },
            Settings {
                early_start: true,
                ..settings.clone()
            },
            Settings {
                private_mode: true,
                ..settings.clone()
            },
            Settings {
                background_input: true,
                ..settings.clone()
            },
            Settings {
                voice_on: Some(true),
                ..settings.clone()
            },
        ] {
            assert!(!preview_profile(&excluded, false, flag));
        }
    }

    #[test]
    fn visual_act_requires_an_independent_local_opt_in_and_never_upgrades_handoff_or_preview() {
        let dir = Path::new("absent");
        let on = Some(OsStr::new("1"));
        let mut command = start("act");
        command["dir"] = json!("command");
        command["ui"] = json!(["confirm_picture"]);
        for model in ["ollama/qwen-vl:7b", "lmstudio/local-vl"] {
            let mut settings = example(model);
            let handoff = select(dir, &settings, false, Routing::Local, &command).unwrap();
            assert!(!handoff.args.iter().any(|arg| arg == "--local-visual"));
            settings.mcp_enabled = false;
            assert!(overlay_preview(dir, &settings, false, on, &command, false).is_none());
            let launch = visual_launch(dir, &settings, false, on).unwrap();
            assert_eq!(launch.args, ["--native-agent", "--local-visual"]);
            assert_eq!(launch.cwd, dir);
            assert!(launch.program.as_os_str().is_empty());
            assert_eq!(launch.env, settings.model.env());
            assert!(!crate::native_agent::supports_cloud(&launch));
            assert!(defer_for(&settings, false, Routing::Demo, None, on));
            assert!(!defer_for(&settings, false, Routing::Legacy, None, on));
            assert!(visual_launch(dir, &settings, true, on).is_none());
            for off in [
                None,
                Some(OsStr::new("0")),
                Some(OsStr::new("true")),
                Some(OsStr::new("")),
            ] {
                assert!(visual_launch(dir, &settings, false, off).is_none());
                assert!(!defer_for(&settings, false, Routing::Demo, None, off));
            }
            settings.mode = crate::settings::OverlayMode::Dry;
            assert!(!defer_for(&settings, false, Routing::Demo, None, on));
            assert!(defer_for(&settings, false, Routing::Demo, on, None));
        }
    }

    #[test]
    fn visual_act_never_relaxes_the_local_profile_for_voice_or_unsafe_input() {
        let settings = example("ollama/qwen-vl:7b");
        let on = Some(OsStr::new("1"));
        let excluded = [
            example("custom/local-vl"),
            example("openai/local-vl"),
            example("ollama/example:cloud"),
            Settings {
                pause_on_input: false,
                ..settings.clone()
            },
            Settings {
                language: crate::language::Language::Thai,
                ..settings.clone()
            },
            Settings {
                background_input: true,
                ..settings.clone()
            },
            Settings {
                private_mode: true,
                ..settings.clone()
            },
            Settings {
                early_start: true,
                ..settings.clone()
            },
            Settings {
                task_model: crate::settings::TaskModel::GeminiLive,
                ..settings.clone()
            },
            Settings {
                voice_approvals: true,
                ..settings.clone()
            },
            Settings {
                voice_on: Some(true),
                ..settings.clone()
            },
            Settings {
                mic_on: true,
                voice_source: Some(crate::settings::VoiceSource::Dictation),
                ..settings.clone()
            },
        ];
        for blocked in excluded {
            assert!(visual_launch(Path::new("absent"), &blocked, false, on).is_none());
            assert!(!defer_for(&blocked, false, Routing::Demo, None, on));
        }
    }

    #[test]
    fn visual_act_only_takes_the_direct_bar_start_with_no_extra_context_or_live_session() {
        let mut command = json!({"dir":"command","type":"start","task":"sample","mode":"act",
            "text":"ตรวจบันทึก","ui":["confirm_picture"]});
        assert!(visual_request(&command, None, false));
        command["background"] = json!(false);
        assert!(visual_request(&command, None, false));
        assert!(!visual_request(&command, None, true));
        assert!(!visual_request(&command, Some(r#"{"mode":"act"}"#), false));
        for field in ["dir", "type", "task", "mode", "text", "ui"] {
            let mut missing = command.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(!visual_request(&missing, None, false), "{field}");
        }
        for (field, value) in [
            ("dir", json!("event")),
            ("type", json!("drive")),
            ("type", json!("follow_up")),
            ("mode", json!("dry")),
            ("mode", json!("guide")),
            ("task", json!(" x ")),
            ("task", json!("a\nb")),
            ("task", json!("x".repeat(257))),
            ("text", json!(" ")),
            ("text", json!("ก".repeat(1366))),
            ("text", json!("data:image/png")),
            ("background", json!(true)),
            ("background", json!(0)),
            ("ui", json!([])),
            ("ui", json!(["confirm_picture", "extra"])),
            ("ui", json!([{"request":"other"}])),
            ("early", json!(false)),
            ("steer", json!(true)),
            ("notes", json!({})),
            ("front_app", json!("Demo")),
            ("language", json!("th")),
            ("request", json!("other")),
            ("remote", json!("other")),
            ("previous_request", json!("earlier")),
            ("previous_summary", json!("earlier")),
            ("model", json!("local-vl")),
        ] {
            let mut other = command.clone();
            other[field] = value;
            assert!(!visual_request(&other, None, false), "{field}");
        }
    }

    #[cfg(all(windows, feature = "native-drive"))]
    #[test]
    fn inactive_demo_preferences_are_local_to_the_script_and_preserve_task_admission() {
        let mut command = start("act");
        command["dir"] = json!("command");
        for (background_input, early_start) in [(true, false), (false, true), (true, true)] {
            for confirm_all in [false, true] {
                let saved = Settings {
                    background_input,
                    early_start,
                    confirm_all,
                    ..example("demo/scripted")
                };
                let initial = saved.clone();
                assert!(!defer_for(&saved, false, Routing::Demo, None, None));
                assert!(select(Path::new(""), &saved, false, Routing::Demo, &command).is_none());
                let worker = super::super::inactive_demo_profile(&saved, false, false, || false).unwrap();
                assert_eq!(saved, initial);
                assert_eq!(
                    worker,
                    Settings {
                        background_input: false,
                        early_start: false,
                        ..initial
                    }
                );
                assert!(defer_for(&worker, false, Routing::Demo, None, None));
                assert!(!defer_for(&worker, false, Routing::Legacy, None, None));
                let ui = ui_demo(&worker, false, &command, None).unwrap();
                let handoff = timed_handoff(&worker, false, &command).unwrap();
                assert_eq!(ui, handoff);
                assert!(handoff.env.is_empty() && handoff.cwd.as_os_str().is_empty());
                assert_eq!(handoff.args.iter().any(|a| a == "--confirm-all"), confirm_all);
                let drive = super::super::demo_drive_profile(&worker, false, false, None).unwrap();
                assert!(drive.env.is_empty() && drive.args.iter().any(|a| a == "--demo-drive"));
                assert!(super::super::demo_drive_profile(&worker, false, false, Some("0".as_ref())).is_none());
                for key in ["background", "early", "steer"] {
                    let mut other = command.clone();
                    other[key] = json!(true);
                    assert!(timed_handoff(&worker, false, &other).is_none());
                    assert!(ui_demo(&worker, false, &other, None).is_none());
                }
                let disabled = Settings {
                    mcp_enabled: false,
                    ..worker
                };
                assert!(timed_handoff(&disabled, false, &command).is_none());
                assert!(super::super::demo_drive_profile(&disabled, false, false, None).is_none());
            }
        }
    }

    #[cfg(all(windows, feature = "native-drive"))]
    #[test]
    fn timed_demo_handoff_stops_during_the_first_held_step_without_booting_a_process() {
        use crate::remote::{Asker, Waiting};
        use std::time::{Duration, Instant};

        let held = Waiting::default();
        let now = Instant::now();
        let id = held
            .hold(
                Pending {
                    request: RemoteAction::RunTask {
                        text: "sample".into(),
                        mode: "act".into(),
                    },
                    reply: (),
                    generation: 7,
                    scope_revision: None,
                },
                now,
            )
            .unwrap();
        let mut message = start("act");
        message["dir"] = json!("command");
        let line = message.to_string();
        let result = claim(&line, Some(&id), &held, now, |()| panic!("rejected"));
        assert!(matches!(result, Asker::Agent(_)));
        assert!(!held.current(&id, now));

        let (tx, rx) = std::sync::mpsc::channel::<Value>();
        let agent = Agent::new(
            || panic!("unexpected process"),
            std::sync::Arc::new(move |line| tx.send(serde_json::from_str(&line).unwrap()).unwrap()),
        )
        .with_capture_source(std::sync::Arc::new(|_, _| panic!("unexpected capture")))
        .with_handoff(|request| {
            let saved = Settings {
                background_input: true,
                early_start: true,
                ..example("demo/scripted")
            };
            let profile = super::super::inactive_demo_profile(&saved, false, false, || false).unwrap();
            timed_handoff(&profile, false, request)
        });
        let next = || rx.recv_timeout(Duration::from_secs(3)).unwrap();
        agent.send_remote(&line);
        assert_eq!(next()["type"], "thinking");
        let event = next();
        assert_eq!(event["type"], "step");
        assert_eq!(event["n"], 1);
        assert!(agent.is_busy());
        agent.send(r#"{"dir":"command","type":"stop","task":"sample"}"#);
        assert_eq!(next()["type"], "stopped");
        assert!(!agent.is_busy());
    }

    #[cfg(all(windows, feature = "native-drive"))]
    #[test]
    fn saved_preferences_do_not_opt_in_other_profiles() {
        use super::super::inactive_demo_profile;
        let demo = Settings {
            background_input: true,
            early_start: true,
            ..example("demo/scripted")
        };
        for excluded in [
            Settings {
                private_mode: true,
                ..demo.clone()
            },
            Settings {
                voice_on: Some(true),
                ..demo.clone()
            },
            Settings {
                voice_approvals: true,
                ..demo.clone()
            },
            Settings {
                mic_on: true,
                ..demo.clone()
            },
            Settings {
                task_model: crate::settings::TaskModel::GeminiLive,
                ..demo.clone()
            },
        ] {
            for forced in [true, false] {
                assert!(inactive_demo_profile(&excluded, forced, false, || false).is_none());
            }
        }
        assert!(inactive_demo_profile(&demo, false, true, || false).is_none());
        assert!(inactive_demo_profile(&demo, false, false, || true).is_none());
        assert!(inactive_demo_profile(&example("demo/scripted"), false, false, || false).is_none());
        let real = Settings {
            background_input: true,
            early_start: true,
            ..example("ollama/local")
        };
        assert!(inactive_demo_profile(&real, false, false, || false).is_none());
        let forced = inactive_demo_profile(&real, true, false, || false).unwrap();
        let mut command = start("act");
        command["dir"] = json!("command");
        let worker = timed_handoff(&forced, true, &command).unwrap();
        assert!(worker.env.is_empty() && worker.args.iter().any(|a| a == "--fake"));
        assert!(timed_handoff(&forced, false, &command).is_none());
    }

    #[test]
    fn visual_handoff_requires_explicit_local_act_policy_and_an_isolated_profile() {
        let dir = Path::new("empty-test-directory");
        let mut command = start("act");
        command["dir"] = json!("command");
        command["ui"] = json!(["confirm_picture"]);
        let choose =
            |s: &Settings, route, request: &Value, flag, live| visual_handoff(dir, s, route, request, flag, live, None);
        for model in ["ollama/local-test", "lmstudio/local-test"] {
            let mut settings = example(model);
            settings.language = crate::language::Language::Thai;
            for route in [
                Routing::Local,
                Routing::LocalPreview,
                Routing::LocalAndCloud,
                Routing::LocalPreviewAndCloud,
            ] {
                let selected = choose(&settings, route, &command, true, false).unwrap();
                assert_eq!(selected.args, ["--native-agent", "--local-visual"]);
                assert!(crate::native_agent::visual_model(&selected).is_some());
                assert!(!crate::native_agent::supports_cloud(&selected));
                assert_eq!(selected.env.len(), 2);
                assert_eq!(settings.language, crate::language::Language::Thai);
                assert!(choose(&settings, route, &command, false, false).is_none());
                assert!(choose(&settings, route, &command, true, true).is_none());
            }
            for route in [Routing::Legacy, Routing::Demo, Routing::Cloud] {
                assert!(choose(&settings, route, &command, true, false).is_none());
            }
            for (key, value) in [
                ("mode", json!("dry")),
                ("mode", json!("guide")),
                ("background", json!(true)),
                ("early", json!(true)),
                ("steer", json!(true)),
                ("type", json!("drive")),
                ("type", json!("follow_up")),
            ] {
                let mut other = command.clone();
                other[key] = value;
                assert!(choose(&settings, Routing::Local, &other, true, false).is_none());
            }
            for excluded in [
                Settings {
                    mcp_enabled: false,
                    ..settings.clone()
                },
                Settings {
                    private_mode: true,
                    ..settings.clone()
                },
                Settings {
                    background_input: true,
                    ..settings.clone()
                },
                Settings {
                    early_start: true,
                    ..settings.clone()
                },
                Settings {
                    mic_on: true,
                    ..settings.clone()
                },
                Settings {
                    voice_on: Some(true),
                    ..settings.clone()
                },
                Settings {
                    voice_approvals: true,
                    ..settings.clone()
                },
                Settings {
                    pause_on_input: false,
                    ..settings.clone()
                },
                Settings {
                    task_model: crate::settings::TaskModel::GeminiLive,
                    ..settings.clone()
                },
            ] {
                assert!(choose(&excluded, Routing::Local, &command, true, false).is_none());
            }
        }
        for model in [
            "ollama/test:cloud",
            "custom/local-test",
            "openai/local-test",
            "demo/scripted",
        ] {
            assert!(choose(&example(model), Routing::Local, &command, true, false).is_none());
        }
    }

    #[test]
    fn background_handoff_requires_an_independent_local_opt_in_and_unmodified_act() {
        use crate::native_agent::background_drive;
        let mut command = start("act");
        command["dir"] = json!("command");
        command["ui"] = json!(["confirm_picture"]);
        let choose = |s: &Settings, cmd: &Value, profile: &str, enabled, live| {
            visual_handoff(Path::new(""), s, Routing::Local, cmd, enabled, live, Some(OsStr::new(profile)))
        };
        let mut settings = example("ollama/local-test");
        settings.language = crate::language::Language::Thai;
        settings.background_input = true;
        for profile in ["", "1", "true", "0", "editor ", "EDITOR"] {
            assert!(choose(&settings, &command, profile, true, false).is_none());
        }
        for (name, expected) in [
            ("gestures", background_drive::HANDOFF),
            ("editor", background_drive::HANDOFF_EDITOR),
            ("multi-editor", background_drive::HANDOFF_MULTI_EDITOR),
        ] {
            let launch = choose(&settings, &command, name, true, false);
            if cfg!(all(windows, feature = "native-runtime")) {
                let launch = launch.unwrap();
                assert_eq!(launch.args, ["--native-agent", expected]);
                assert!(background_drive::valid_handoff(&launch));
                assert!(!background_drive::bar(&launch) && !background_drive::requested(&launch));
                assert!(crate::native_agent::follow_up_model(&launch).is_none());
            } else {
                assert!(launch.is_none());
            }
            assert!(choose(&settings, &command, name, false, false).is_none());
            assert!(choose(&settings, &command, name, true, true).is_none());
            for (key, value) in [
                ("type", json!("drive")), ("mode", json!("dry")), ("mode", json!("guide")),
                ("background", json!(true)), ("early", json!(true)), ("steer", json!(true)),
            ] {
                let mut bad = command.clone();
                bad[key] = value;
                assert!(choose(&settings, &bad, name, true, false).is_none());
            }
            for excluded in [
                Settings { private_mode: true, ..settings.clone() },
                Settings { mcp_enabled: false, ..settings.clone() },
                Settings { mic_on: true, ..settings.clone() },
                Settings { early_start: true, ..settings.clone() },
                Settings { voice_approvals: true, ..settings.clone() },
                Settings { pause_on_input: false, ..settings.clone() },
                Settings { model: example("openai/test").model, ..settings.clone() },
                Settings { model: example("ollama/test:cloud").model, ..settings.clone() },
            ] {
                assert!(choose(&excluded, &command, name, true, false).is_none());
            }
        }
    }

    #[test]
    fn handoff_demo_is_keyless_and_has_an_independent_rollback() {
        let settings = example("demo/scripted");
        let dir = Path::new("bridge");
        for mode in ["act", "guide", "dry"] {
            let launch = select(dir, &settings, false, routing(None), &start(mode)).unwrap();
            assert!(crate::native_agent::selected(&launch));
            assert!(launch.args.iter().any(|a| a == "--fake"));
            assert!(launch.env.is_empty());
        }
        for value in ["0", "", "unknown"] {
            assert!(select(dir, &settings, false, routing(Some(value.as_ref())), &start("dry")).is_none());
        }
        let launch = select(dir, &example("openrouter/example"), true, Routing::Demo, &start("dry")).unwrap();
        assert!(launch.env.is_empty());
        assert!(launch.args.iter().any(|a| a == "--fake"));
    }

    #[test]
    fn preview_is_opt_in_and_never_sends_dry_or_guide_to_a_hosted_model() {
        let dir = Path::new("unused");
        let on = Some("1".as_ref());
        assert!(matches!(with_preview(routing(None), on), Routing::Demo));
        assert!(matches!(with_preview(routing(on), None), Routing::Local));
        let route = with_preview(routing(on), on);
        for (on, cloud) in [(route, false), (with_cloud(route, Some("1".as_ref())), true)] {
            for mode in ["dry", "guide"] {
                let mut local = example("ollama/example");
                let cmd = start(mode);
                let launch = select(dir, &local, false, on, &cmd).unwrap();
                assert!(launch.args.iter().any(|s| s == "--local-preview"));
                assert!(!launch.args.iter().any(|s| s == "--cloud-handoff"));
                // A hosted model never gets the local preview worker. Its own needs its own consent.
                let hosted = select(dir, &example("openai/example"), false, on, &cmd);
                assert_eq!(hosted.is_some(), cloud);
                assert!(hosted.is_none_or(|it| it.args[1] == "--cloud-handoff"));
                local.private_mode = true;
                assert!(select(dir, &local, false, on, &cmd).is_none());
            }
            let normal = select(dir, &example("lmstudio/example"), false, on, &start("act")).unwrap();
            assert!(!normal.args.iter().any(|s| s == "--local-preview"));
        }
    }

    #[test]
    fn handoff_local_requires_act_opt_in_and_a_supported_loopback_model() {
        let dir = Path::new("bridge");
        let on = routing(Some("1".as_ref()));
        for model in ["ollama/example", "lmstudio/example"] {
            let s = example(model);
            assert!(select(dir, &s, false, Routing::Demo, &start("act")).is_none());
            assert!(select(dir, &s, false, on, &start("dry")).is_none());
            assert!(select(dir, &s, false, on, &start("guide")).is_none());
            let launch = select(dir, &s, false, on, &start("act")).unwrap();
            assert!(launch.env.iter().any(|(k, v)| k == "VAYUN_MODEL" && v == "example"));
            assert!(launch
                .env
                .iter()
                .all(|(k, _)| matches!(k.as_str(), "VAYUN_MODEL" | "VAYUN_PROVIDER")));
        }
        assert!(select(dir, &example("openai/example"), false, on, &start("act")).is_none());
        let mut custom = example("custom/example");
        for base in [
            "https://external.invalid/v1",
            "http://192.0.2.1/v1",
            "http://user@localhost/v1",
        ] {
            custom.custom_address = Some(base.into());
            assert!(select(dir, &custom, false, on, &start("act")).is_none());
        }
        custom.custom_address = Some("http://127.0.0.1:8123/v1".into());
        assert!(select(dir, &custom, false, on, &start("act")).is_some());
    }

    #[test]
    fn cloud_handoff_requires_separate_consent_and_preserves_the_selected_model() {
        let dir = Path::new("bridge");
        let enabled = Some(OsStr::new("1"));
        let cloud = with_cloud(routing(None), enabled);
        let both = with_cloud(Routing::Local, enabled);
        assert!(with_cloud(Routing::Legacy, enabled) == Routing::Legacy);
        assert!(with_cloud(Routing::Demo, Some(OsStr::new("true"))) == Routing::Demo);
        let local = example("ollama/offline-check");
        assert!(select(dir, &local, false, cloud, &start("act")).is_none());
        assert!(select(dir, &local, false, both, &start("act")).is_some());
        for provider in ["openai", "anthropic", "google", "deepseek", "openrouter"] {
            let s = example(&format!("{provider}/offline-check"));
            for route in [Routing::Legacy, Routing::Demo, Routing::Local] {
                assert!(select(dir, &s, false, route, &start("act")).is_none());
            }
            for route in [cloud, both] {
                let launch = select(dir, &s, false, route, &start("act")).unwrap();
                assert_eq!(launch.env, s.model.env());
                assert!(crate::native_agent::supports_cloud(&launch));
                assert!(!crate::native_agent::supports_local(&launch));
                for mode in ["guide", "dry"] {
                    let shown = select(dir, &s, false, route, &start(mode)).unwrap();
                    assert_eq!(shown.args, ["--native-agent", "--cloud-handoff", &format!("--hosted-{mode}")]);
                    assert_eq!(shown.env, s.model.env());
                    let unguarded = Settings {
                        pause_on_input: false,
                        ..s.clone()
                    };
                    assert!(select(dir, &unguarded, false, route, &start(mode)).is_none());
                }
                let mut private = s.clone();
                private.private_mode = true;
                assert!(select(dir, &private, false, route, &start("act")).is_none());
                let fake = select(dir, &s, true, route, &start("act")).unwrap();
                assert!(!crate::native_agent::supports_cloud(&fake) && fake.env.is_empty());
            }
        }
        let mut custom = example("custom/offline-check");
        // A server of the person's own is asked about by its host. It never gets a provider's key.
        custom.custom_address = Some("https://api.openai.com/v1".into());
        let own = select(dir, &custom, false, both, &start("act")).unwrap();
        assert_eq!(own.args, ["--native-agent", "--cloud-handoff"]);
        assert_eq!(own.env[0].1, "custom");
        assert_eq!(own.env[2], ("VAYUN_API_BASE".into(), "https://api.openai.com/v1".into()));
        assert!(select(dir, &custom, false, Routing::Local, &start("act")).is_none());
    }

    #[test]
    fn hosted_handoff_needs_no_switch_in_the_final_build_and_zero_names_why_it_is_off() {
        let dir = Path::new("bridge");
        let final_build = cfg!(all(windows, feature = "native-runtime"));
        let route = |value: Option<&str>| with_cloud(Routing::Local, cloud_flag(value.map(Into::into)).as_deref());
        assert!(route(None) == if final_build { Routing::LocalAndCloud } else { Routing::Local });
        assert!(route(Some("1")) == Routing::LocalAndCloud);
        let saved = example("anthropic/offline-check");
        for value in ["0", "", "true"] {
            let off = route(Some(value));
            assert!(off == Routing::Local);
            for mode in ["act", "guide", "dry"] {
                let request = start(mode);
                assert!(select(dir, &saved, false, off, &request).is_none());
                let refusal = hosted_off(&saved, off, &request);
                assert_eq!(refusal.is_some(), final_build);
                if let Some(refusal) = refusal {
                    assert!(refusal.env.is_empty() && !crate::native_agent::supports_cloud(&refusal));
                    let reason = crate::native_agent::hosted::refused(&refusal).unwrap();
                    assert!(reason.contains("VAYUN_NATIVE_CLOUD_HANDOFF"));
                }
            }
        }
        // Another reason for a refusal keeps its own words.
        for settings in [
            example("ollama/offline-check"),
            Settings {
                private_mode: true,
                ..saved.clone()
            },
            Settings {
                mcp_enabled: false,
                ..saved.clone()
            },
        ] {
            assert!(hosted_off(&settings, Routing::Local, &start("act")).is_none());
        }
        assert!(hosted_off(&saved, Routing::LocalAndCloud, &start("act")).is_none());
        assert!(hosted_off(&saved, Routing::Legacy, &start("act")).is_none());
    }

    #[test]
    fn handoff_incompatible_settings_and_commands_stay_on_the_existing_backend() {
        let base = example("demo/scripted");
        let dir = Path::new("bridge");
        for s in [
            Settings {
                mcp_enabled: false,
                ..base.clone()
            },
            Settings {
                private_mode: true,
                ..base.clone()
            },
            Settings {
                background_input: true,
                ..base.clone()
            },
            Settings {
                mic_on: true,
                ..base.clone()
            },
            Settings {
                early_start: true,
                ..base.clone()
            },
            Settings {
                voice_on: Some(true),
                ..base.clone()
            },
            Settings {
                task_model: crate::settings::TaskModel::GeminiLive,
                ..base.clone()
            },
        ] {
            assert!(select(dir, &s, false, Routing::Local, &start("act")).is_none());
        }
        for key in ["background", "early", "steer"] {
            let mut message = start("act");
            message[key] = Value::Bool(true);
            assert!(select(dir, &base, false, Routing::Local, &message).is_none());
        }
        for kind in ["drive", "follow_up", "step", "answer", "set_mode"] {
            let mut message = start("act");
            message["type"] = json!(kind);
            assert!(select(dir, &base, false, Routing::Local, &message).is_none());
        }
    }
}
