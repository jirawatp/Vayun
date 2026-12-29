//! What the agent's bridge says of itself: its probe, and the desktop it would run in.
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use super::{key_line, line, model_line, ping_line, runtime_line, KeySource, Line, ModelRef, Options, Probe, Status};
use crate::backend::Invocation;
use crate::permissions::{self, tcc_services, Permission, Permissions, HELPER_BUNDLE};
use crate::login_env;

/// The probe imports every module of the agent, so it can take many seconds.
/// With `--ping` it waits up to 20 s for the model.
const PROBE_TIMEOUT: Duration = Duration::from_secs(90);
const HELPER_APP: &str = "Jiuwen CUA";
/// Where docs/local-model.md says how to add the local model, for an installed app and for a checkout.
const LOCAL_MODEL_INSTALLED: &str =
    "https://github.com/jirawatp/Vayun/blob/vayun/preview/docs/local-model.md#with-the-installed-app";
const LOCAL_MODEL_CHECKOUT: &str = "https://github.com/jirawatp/Vayun/blob/vayun/preview/docs/local-model.md#1-install-a-backend-into-the-bridges-environment-in-a-checkout";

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
    }
}

/// Settings asks about the optional local model alone.
pub(crate) fn settings_local_model(bridge_dir: &Path, model: &ModelRef) -> Line {
    let result = probe(bridge_dir, model, Vec::new(), Options::default());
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

/// The probe's JSON line, among whatever else the runtime printed.
pub fn parse_probe(output: &str) -> Option<Probe> {
    output.lines().rev().find_map(|line| serde_json::from_str(line).ok())
}

pub(super) fn desktop(bridge_dir: &Path) -> Desktop {
    if cfg!(target_os = "macos") {
        Desktop::MacOs(permissions::check(bridge_dir))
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

pub fn probe(
    bridge_dir: &Path,
    model: &ModelRef,
    given: Vec<(String, String)>,
    asked: Options,
) -> Result<Probe, String> {
    let mut invocation = Invocation::doctor(bridge_dir, asked.ping);
    invocation.env.extend(model.env());
    invocation.env.extend(given);
    let missing = || format!("not found or not working at {}", invocation.program.display());
    let output = login_env::output_within(invocation.command(), PROBE_TIMEOUT).ok_or_else(missing)?;
    parse_probe(&output).ok_or_else(missing)
}
