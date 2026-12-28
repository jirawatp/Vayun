//! `Vayun --doctor [--ping] [--json]` says what the agent needs, what is missing and how to fix it.
//! On packaged Windows, Rust handles the model and optional ping. A separate
//! helper checks imports in builds that ship an interpreter. The Windows
//! native runtime uses only its packaged driver and libraries.

#[cfg(any(test, windows))]
mod native;
#[cfg(any(test, all(windows, not(feature = "native-runtime"))))]
mod packaged;
#[cfg(all(any(test, windows), not(all(windows, feature = "native-runtime"))))]
mod runtime;
#[cfg(all(windows, target_arch = "x86_64", test, not(feature = "native-runtime")))]
mod settings_bench;

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::Path;
#[cfg(not(all(windows, feature = "native-runtime")))]
use std::time::Duration;

use serde::Deserialize;

#[cfg(not(all(windows, feature = "native-runtime")))]
use crate::backend::Invocation;
use crate::keys::{self, key_variable, KeySource, SystemVault};
use crate::login_env;
use crate::mcp_mode::after_flag;
use crate::model_ref::ModelRef;
#[cfg(not(all(windows, feature = "native-runtime")))]
use crate::permissions;
use crate::permissions::{tcc_services, Permission, Permissions, HELPER_BUNDLE, SETUP_ITEM};
use crate::providers::required_variable;

const FLAG: &str = "--doctor";
const PING: &str = "--ping";
const JSON: &str = "--json";
/// The probe imports every module of the agent, about 16 s warm on Windows; a cold start was not measured.
/// With `--ping` it waits up to 20 s for the model.
#[cfg(not(all(windows, feature = "native-runtime")))]
const PROBE_TIMEOUT: Duration = Duration::from_secs(90);
const HELPER_APP: &str = "Jiuwen CUA";
/// Where docs/local-model.md says how to add the local model, for an installed app and for a checkout.
const LOCAL_MODEL_INSTALLED: &str =
    "https://github.com/jirawatp/Vayun/blob/vayun/preview/docs/local-model.md#with-the-installed-app";
const LOCAL_MODEL_CHECKOUT: &str = "https://github.com/jirawatp/Vayun/blob/vayun/preview/docs/local-model.md#1-install-a-backend-into-the-bridges-environment-in-a-checkout";

/// What `--doctor` was asked to do: ping the model, and print JSON instead of the text report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    pub ping: bool,
    pub json: bool,
}

/// The options asked for, when the command line starts with `--doctor`.
pub fn options(command_line: &[OsString]) -> Option<Result<Options, String>> {
    let arguments = after_flag(FLAG, command_line)?;
    Some(match arguments {
        Ok(arguments) => {
            let mut asked = Options::default();
            for argument in &arguments {
                let slot = match argument.as_str() {
                    PING => &mut asked.ping,
                    JSON => &mut asked.json,
                    _ => return Some(Err(usage(&arguments))),
                };
                if *slot {
                    return Some(Err(usage(&arguments)));
                }
                *slot = true;
            }
            Ok(asked)
        }
        Err(bad) => Err(format!("this argument is not valid Unicode: {bad:?}")),
    })
}

fn usage(arguments: &[String]) -> String {
    format!("unknown arguments {arguments:?}. Use {FLAG}, {FLAG} {PING}, {FLAG} {JSON}, or {FLAG} {PING} {JSON}.")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinuxSession {
    X11,
    Wayland,
    NoDisplay,
}

/// The session the agent would run in, judged as `scripts/start.sh` does.
pub fn linux_session(session_type: Option<&str>, wayland_display: Option<&str>, display: Option<&str>) -> LinuxSession {
    let set = |value: Option<&str>| value.is_some_and(|v| !v.is_empty());
    if session_type == Some("wayland") || set(wayland_display) {
        LinuxSession::Wayland
    } else if set(display) {
        LinuxSession::X11
    } else {
        LinuxSession::NoDisplay
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Desktop {
    MacOs(Result<Permissions, String>),
    Linux(LinuxSession),
    Windows,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Ping {
    pub ok: bool,
    pub reason: String,
}

/// Whether the agent would offer the local model's tools here (the bridge's `local_status`), with no user's
/// folder in the reasons. "Offered" is not "loads": the model loads at its first use.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LocalModel {
    /// The agent that runs uses them: the default one, not `VAYUN_AGENT=classic`. When false, `reason`
    /// says why and the tools say only what this machine could offer.
    pub agent: bool,
    pub locate: bool,
    pub watch_and_click: bool,
    /// Why the first tool missing is not offered.
    pub reason: Option<String>,
    /// What the area mode does without the screen stream, and why there is none.
    pub stream: Option<String>,
}

/// Each field describes a setup problem in plain words, or none.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Probe {
    pub runtime: Option<String>,
    pub model: Option<String>,
    pub ping: Option<Ping>,
    /// None from a bridge that does not report it, or when its code did not load.
    #[serde(default)]
    pub local_model: Option<LocalModel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub desktop: Desktop,
    pub model: ModelRef,
    /// The variable the provider's key lives in, and where it was found.
    pub key: Option<(&'static str, Option<KeySource>)>,
    /// The probe's answer, or why it could not run.
    pub probe: Result<Probe, String>,
    pub ping_asked: bool,
    /// A checkout sets the runtime up with `scripts/start.sh`; an installed app brings its own.
    pub checkout: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Missing,
    Warn,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Missing => "missing",
            Status::Warn => "warn",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// A stable name scripts can match on, whatever the wording of `text` becomes.
    pub name: &'static str,
    pub status: Status,
    pub text: String,
    pub fix: Option<String>,
}

fn line(name: &'static str, status: Status, text: String, fix: Option<String>) -> Line {
    Line {
        name,
        status,
        text,
        fix,
    }
}

fn permission(name: &'static str, label: &str, granted: bool, pane: &str, which: Permission) -> Line {
    if granted {
        return line(
            name,
            Status::Ok,
            format!("{label}: on for the agent's helper, {HELPER_APP}"),
            None,
        );
    }
    let reset: Vec<String> = tcc_services(which)
        .iter()
        .map(|service| format!("tccutil reset {service} {HELPER_BUNDLE}"))
        .collect();
    let fix = format!(
        "Open System Settings → Privacy & Security → {pane} and turn on {HELPER_APP}. \
         The menu bar's Permissions and key… opens it for you. If it is already on, it may belong to \
         another copy of {HELPER_APP}: run `{}`, then turn it on again.",
        reset.join(" && ")
    );
    line(
        name,
        Status::Missing,
        format!("{label}: off for the agent's helper, {HELPER_APP}"),
        Some(fix),
    )
}

fn desktop_lines(desktop: &Desktop) -> Vec<Line> {
    match desktop {
        Desktop::MacOs(Ok(granted)) => vec![
            permission(
                "accessibility_permission",
                "Accessibility",
                granted.accessibility,
                "Accessibility",
                Permission::Accessibility,
            ),
            permission(
                "screen_recording_permission",
                "Screen Recording",
                granted.screen,
                "Screen & System Audio Recording",
                Permission::Screen,
            ),
        ],
        Desktop::MacOs(Err(error)) => vec![line("permissions", Status::Warn, format!("Permissions: {error}"), None)],
        Desktop::Linux(LinuxSession::X11) => {
            vec![line("desktop_session", Status::Ok, "Desktop session: X11".into(), None)]
        }
        Desktop::Linux(LinuxSession::Wayland) => vec![line(
            "desktop_session",
            Status::Missing,
            "Desktop session: Wayland, where the agent can't take screenshots, click or type".into(),
            Some("Log out and pick an X11 session (\"GNOME on Xorg\" or \"Plasma (X11)\") at the login screen.".into()),
        )],
        Desktop::Linux(LinuxSession::NoDisplay) => {
            vec![line(
                "desktop_session",
                Status::Warn,
                "Desktop session: no display found in this terminal".into(),
                None,
            )]
        }
        Desktop::Windows => vec![],
    }
}

fn model_line(model: &ModelRef, probe: &Result<Probe, String>) -> Line {
    match probe.as_ref().ok().and_then(|p| p.model.as_ref()) {
        Some(problem) => line(
            "model",
            Status::Missing,
            format!("Model: {model}: {problem}"),
            Some("Pick a model in Settings → Models.".into()),
        ),
        None => line("model", Status::Ok, format!("Model: {model}"), None),
    }
}

fn key_line(provider: &str, key: Option<(&str, Option<KeySource>)>) -> Line {
    match key {
        None => line(
            "model_key",
            Status::Ok,
            format!("Model key: {provider} needs none"),
            None,
        ),
        Some((variable, Some(KeySource::Environment))) => line(
            "model_key",
            Status::Ok,
            format!("Model key: {variable} found in the environment"),
            None,
        ),
        Some((variable, Some(KeySource::Keychain))) => line(
            "model_key",
            Status::Ok,
            format!("Model key: {variable} found in the keychain"),
            None,
        ),
        Some((variable, None)) if required_variable(provider) != Some(variable) => line(
            "model_key",
            Status::Ok,
            format!("Model key: {variable} not set, and {provider} works without one"),
            None,
        ),
        Some((variable, None)) => line(
            "model_key",
            Status::Missing,
            format!("Model key: {variable} not found in the keychain or the environment"),
            Some(format!(
                "Paste a key in the {} {SETUP_ITEM}, or set the {variable} environment variable.",
                if cfg!(target_os = "macos") {
                    "menu bar's"
                } else {
                    "tray menu's"
                }
            )),
        ),
    }
}

fn runtime_line(probe: &Result<Probe, String>, checkout: bool) -> Line {
    let problem = match probe {
        Err(error) => Some(error.clone()),
        Ok(found) => found.runtime.clone(),
    };
    let fix = if checkout {
        "Run scripts/start.sh once to set up the agent."
    } else {
        "Reinstall Vayun from the latest release."
    };
    match problem {
        Some(problem) => line(
            "agent_runtime",
            Status::Missing,
            format!("Agent runtime: {problem}"),
            Some(fix.into()),
        ),
        None => line("agent_runtime", Status::Ok, "Agent runtime: ready".into(), None),
    }
}

fn ping_line(model: &ModelRef, probe: &Result<Probe, String>) -> Line {
    if model.is_demo() {
        return line(
            "model_reply",
            Status::Ok,
            "Model reply: not tried; Demo runs no model".into(),
            None,
        );
    }
    match probe.as_ref().map(|p| p.ping.as_ref()) {
        Err(_) => line(
            "model_reply",
            Status::Warn,
            "Model reply: not tried, the agent runtime did not start".into(),
            None,
        ),
        Ok(None) => line(
            "model_reply",
            Status::Warn,
            "Model reply: not tried until the model and its key are set".into(),
            None,
        ),
        Ok(Some(ping)) if ping.ok => line(
            "model_reply",
            Status::Ok,
            format!("Model reply: {model} answered"),
            None,
        ),
        Ok(Some(ping)) => line(
            "model_reply",
            Status::Missing,
            format!("Model reply: {}", ping.reason),
            Some(ping.reason.clone()),
        ),
    }
}

/// Verify the standalone Windows helper without requiring an interpreter,
/// a provider catalogue or any installed Python modules.
#[cfg(any(test, all(windows, not(feature = "native-runtime"))))]
pub(crate) fn verify_driver(bridge: &Path) -> bool {
    native::verify_driver(bridge)
}

#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use native::speech_installed;

#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn settings_local_model(_bridge_dir: &Path, _model: &ModelRef, _background: bool) -> Line {
    native::local_capability()
}

/// Settings asks about one optional model. Keep the full runtime check
/// for the doctor and for installations where the answer depends on Python.
#[cfg(not(all(windows, feature = "native-runtime")))]
pub(crate) fn settings_local_model(bridge_dir: &Path, model: &ModelRef, background: bool) -> Line {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if let Some(found) = packaged::inspect(bridge_dir, |key| std::env::var_os(key)) {
        return render_local_model(&found, false);
    }
    #[cfg(windows)]
    if runtime::packaged(bridge_dir) {
        // A non-stock package may need actual discovery. Do not walk
        // unrelated packages or resolve any model configuration here.
        return runtime::status_line(runtime::inspect(bridge_dir, background, runtime::Scope::Local));
    }
    let result = probe(bridge_dir, model, Vec::new(), Options::default(), background);
    local_model_line(&result, bridge_dir.join(".venv").is_dir())
}

/// The local model: optional, so it is never "missing"; off is a warning with the way to turn it on.
pub fn local_model_line(probe: &Result<Probe, String>, checkout: bool) -> Line {
    let Some(found) = probe.as_ref().ok().and_then(|p| p.local_model.as_ref()) else {
        return line(
            "local_model",
            Status::Warn,
            "Fast local model: not checked, the agent runtime did not start".into(),
            None,
        );
    };
    render_local_model(found, checkout)
}

fn render_local_model(found: &LocalModel, checkout: bool) -> Line {
    let reason = found.reason.as_deref().unwrap_or("no reason given");
    // The bridge's reasons name a checkout's commands (bridge/.venv, scripts/…), which an installed app has not.
    let checkout_only = !checkout && (reason.contains("bridge/.venv") || reason.contains("scripts/"));
    let guide = if checkout {
        LOCAL_MODEL_CHECKOUT
    } else {
        LOCAL_MODEL_INSTALLED
    };
    let fix = Some(if checkout_only {
        format!("The command above is for a checkout. For the installed app, see {guide}")
    } else {
        format!("To turn on the fast local model, see {guide}")
    });
    if !found.agent {
        return line(
            "local_model",
            Status::Warn,
            format!("Fast local model: not used: {reason}."),
            fix,
        );
    }
    match (found.locate, found.watch_and_click) {
        (true, true) => {
            let stream = found
                .stream
                .as_deref()
                .map(|effect| format!("; {effect}"))
                .unwrap_or_default();
            line(
                "local_model",
                Status::Ok,
                format!("Fast local model: on (locate and watch_and_click; the model loads at its first use){stream}."),
                None,
            )
        }
        (true, false) => line(
            "local_model",
            Status::Warn,
            format!("Fast local model: locate is on; watch_and_click is off: {reason}."),
            fix,
        ),
        _ => line(
            "local_model",
            Status::Warn,
            format!("Fast local model: off: {reason}."),
            fix,
        ),
    }
}

/// One line per check, in the order the report prints them.
pub fn lines(facts: &Facts) -> Vec<Line> {
    let mut lines = desktop_lines(&facts.desktop);
    lines.push(model_line(&facts.model, &facts.probe));
    lines.push(key_line(&facts.model.provider, facts.key));
    lines.push(runtime_line(&facts.probe, facts.checkout));
    lines.push(local_model_line(&facts.probe, facts.checkout));
    if facts.ping_asked {
        lines.push(ping_line(&facts.model, &facts.probe));
    }
    lines
}

/// The printed report, and whether everything the agent needs is in place.
pub fn report(lines: &[Line], ping_asked: bool) -> (String, bool) {
    let mut text = String::from("Vayun setup check\n");
    for check in lines {
        let _ = writeln!(text, "{:<8} {}", check.status.name(), check.text);
    }
    let fixes: Vec<&String> = lines.iter().filter_map(|check| check.fix.as_ref()).collect();
    if cfg!(all(windows, feature = "native-runtime"))
        && fixes.is_empty()
        && lines.iter().any(|item| item.status == Status::Warn)
    {
        text.push_str("\nReview the warnings above.\n");
    } else if fixes.is_empty() {
        text.push_str("\nEverything Vayun needs is in place.\n");
    } else {
        text.push_str("\nTo fix:\n");
        for (number, fix) in fixes.iter().enumerate() {
            let _ = writeln!(text, "{}. {fix}", number + 1);
        }
    }
    if !ping_asked {
        let _ = writeln!(text, "\nAdd {PING} to send the model one short request.");
    }
    (text, healthy(lines))
}

fn healthy(lines: &[Line]) -> bool {
    lines.iter().all(|check| check.status != Status::Missing)
}

/// The same checks as one JSON object for scripts, and whether everything the agent needs is in place.
/// Built from the same lines as the text report, which never carry a key's value, only its name and source.
pub fn json_report(lines: &[Line]) -> (String, bool) {
    let checks: Vec<serde_json::Value> = lines
        .iter()
        .map(|check| {
            serde_json::json!({
                "name": check.name,
                "status": check.status.name(),
                "text": check.text,
                "fix": check.fix,
            })
        })
        .collect();
    let healthy = healthy(lines);
    let mut text = serde_json::json!({ "healthy": healthy, "checks": checks }).to_string();
    text.push('\n');
    (text, healthy)
}

/// The probe's JSON line, among whatever else the runtime printed.
pub fn parse_probe(output: &str) -> Option<Probe> {
    output.lines().rev().find_map(|line| serde_json::from_str(line).ok())
}

#[cfg(not(all(windows, feature = "native-runtime")))]
fn desktop(bridge_dir: &Path) -> Desktop {
    if cfg!(target_os = "macos") {
        Desktop::MacOs(permissions::check(bridge_dir))
    } else if cfg!(windows) {
        Desktop::Windows
    } else {
        let var = |name: &str| std::env::var(name).ok();
        let (session, wayland, display) = (var("XDG_SESSION_TYPE"), var("WAYLAND_DISPLAY"), var("DISPLAY"));
        Desktop::Linux(linux_session(
            session.as_deref(),
            wayland.as_deref(),
            display.as_deref(),
        ))
    }
}

#[cfg(not(all(windows, feature = "native-runtime")))]
fn probe_invocation(bridge_dir: &Path, model: &ModelRef, ping: bool, windows: bool, background: bool) -> Invocation {
    let mut invocation = Invocation::doctor(bridge_dir, ping, windows);
    invocation.env.extend(model.env());
    invocation
        .env
        .extend(crate::app::background_input_env(windows, background));
    invocation
}

#[cfg(not(all(windows, feature = "native-runtime")))]
pub fn probe(
    bridge_dir: &Path,
    model: &ModelRef,
    given: Vec<(String, String)>,
    asked: Options,
    background: bool,
) -> Result<Probe, String> {
    let mut invocation = probe_invocation(bridge_dir, model, asked.ping, cfg!(windows), background);
    invocation.env.extend(given);
    let missing = || format!("not found or not working at {}", invocation.program.display());
    let output = login_env::output_within(invocation.command(), PROBE_TIMEOUT).ok_or_else(missing)?;
    parse_probe(&output).ok_or_else(missing)
}

#[cfg(not(all(windows, feature = "native-runtime")))]
#[test]
fn background_input_reaches_the_windows_tool_probe() {
    let model = crate::settings::Settings::default().model;
    let option = |windows, enabled| {
        probe_invocation(Path::new("/bridge"), &model, false, windows, enabled)
            .env
            .into_iter()
            .find(|(name, _)| name == "VAYUN_BACKGROUND_INPUT")
            .map(|(_, value)| value)
    };
    assert_eq!(option(true, true).as_deref(), Some("1"));
    assert_eq!(option(true, false).as_deref(), Some("0"));
    assert_eq!(option(false, true), None);
}

/// Checks the setup for `model`, prints the report and returns the exit code this process should end with.
pub fn check(
    bridge_dir: &Path,
    model: &ModelRef,
    address: Option<(String, String)>,
    asked: Options,
    background: bool,
) -> i32 {
    let variable = key_variable(&model.provider);
    let found = variable.and_then(|name| keys::locate_key(name, &login_env::lookup, &SystemVault));
    #[cfg(windows)]
    let windows_check = || {
        // A non-Unicode policy is invalid, never equivalent to an absent policy.
        let policy = std::env::var_os("VAYUN_TASK_POLICY");
        let input = native::Inputs {
            model,
            address: address
                .as_ref()
                .filter(|(name, _)| name == crate::providers::ADDRESS_VARIABLE)
                .map(|(_, value)| value.as_str()),
            key: found.as_ref().map(|(key, source)| (key.as_str(), *source)),
            policy: policy.as_ref().map(|raw| raw.to_str().unwrap_or_default()),
            ping: asked.ping,
        };
        #[cfg(all(windows, feature = "native-runtime"))]
        let checks = native::windows_checks(bridge_dir, input);
        #[cfg(not(feature = "native-runtime"))]
        let checks = if cfg!(target_arch = "x86_64")
            && native::selected(bridge_dir, std::env::var_os("VAYUN_NATIVE_DOCTOR").as_deref())
        {
            native::checks(bridge_dir, input)
        } else {
            native::full_checks(bridge_dir, background, input)
        };
        print_checks(&checks, asked)
    };
    #[cfg(all(windows, feature = "native-runtime"))]
    {
        let _ = background;
        windows_check()
    }
    #[cfg(not(all(windows, feature = "native-runtime")))]
    {
        #[cfg(windows)]
        if runtime::packaged(bridge_dir) {
            return windows_check();
        }
        let facts = Facts {
            desktop: desktop(bridge_dir),
            model: model.clone(),
            key: variable.map(|name| (name, found.as_ref().map(|(_, source)| *source))),
            probe: probe(
                bridge_dir,
                model,
                variable
                    .map(String::from)
                    .zip(found.map(|(value, _)| value))
                    .into_iter()
                    .chain(address)
                    .collect(),
                asked,
                background,
            ),
            ping_asked: asked.ping,
            checkout: bridge_dir.join(".venv").is_dir(),
        };
        print_checks(&lines(&facts), asked)
    }
}

fn print_checks(checks: &[Line], asked: Options) -> i32 {
    let (text, healthy) = if asked.json {
        json_report(checks)
    } else {
        report(checks, asked.ping)
    };
    print!("{text}");
    if healthy {
        0
    } else {
        1
    }
}
