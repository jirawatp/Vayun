//! The person's saved task model when it runs elsewhere: a cloud provider, or
//! a server at an address of their own. Shared by the bar and by approved MCP
//! requests, which stay separate workers with separate questions.
use super::{Invocation, Path, Settings, Value};
use crate::native_agent::{self, hosted::Mode};

/// Ollama and LM Studio have workers of their own. Demo has no model.
pub(super) fn chosen(settings: &Settings) -> bool {
    !settings.model.is_demo()
        && !matches!(settings.model.provider.as_str(), "ollama" | "lmstudio")
        && crate::providers::find(&settings.model.provider).is_some()
}

/// The mode of a request typed in the bar, after a check of the whole command. A recap takes its mode from the
/// `set_mode` just before it. Agent and the worker still hold the proof that the earlier turn was theirs.
#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn bar_mode(settings: &Settings, command: &Value, pending: Option<&str>) -> Option<Mode> {
    use crate::settings::OverlayMode;
    // The worker selects and checks the notes again. Here they only must not hide an unknown field.
    let stripped;
    let command = if command.get("notes").is_some() {
        native_agent::app_notes::select_local(command).ok()?;
        stripped = native_agent::app_notes::without_notes(command)?;
        &stripped
    } else {
        command
    };
    let plain = native_agent::reply::request(settings.language, command)?;
    let mode = match pending {
        None => {
            let mode = Mode::parse(plain["mode"].as_str()?)?;
            native_agent::overlay_start(&plain, mode.name()).then_some(mode)?
        }
        Some(line) => native_agent::bar_follow_up(&plain)
            .then(|| crate::agent::cloud_mode(line))
            .flatten()
            .filter(|(_, background)| !background)
            .map(|(mode, _)| mode)
            .and_then(Mode::parse)?,
    };
    matches!(
        (settings.mode, mode),
        (OverlayMode::Act, Mode::Act) | (OverlayMode::Guide, Mode::Guide) | (OverlayMode::Dry, Mode::Dry)
    )
    .then_some(mode)
}

/// Only the saved provider and model, and for a server of the person's own the address from Settings or the shell.
/// The transport rejects every other field and never tries another address or key.
pub(super) fn worker(dir: &Path, settings: &Settings, marker: &str, mode: Mode) -> Option<Invocation> {
    let mut launch = native_agent::invocation(dir, settings, false, false);
    if settings.custom_address.is_none() {
        launch.env.extend(settings.address_env(&crate::login_env::lookup));
    }
    launch.args.push(marker.into());
    launch.args.extend(mode.flag().map(str::to_owned));
    if native_agent::supports_cloud(&launch) {
        return Some(launch);
    }
    (settings.model.provider == "custom").then(native_agent::hosted::bad_address)
}

/// An approved MCP request. Its own mode counts, not the bar's. It names no provider, model or address, and Agent
/// removes the person's notes and the app in front before the worker sees it.
pub(super) fn handoff(dir: &Path, settings: &Settings, command: &Value) -> Option<Invocation> {
    let mode = Mode::parse(command["mode"].as_str()?)?;
    if mode != Mode::Act && !settings.pause_on_input {
        return None;
    }
    worker(dir, settings, "--cloud-handoff", mode)
}
