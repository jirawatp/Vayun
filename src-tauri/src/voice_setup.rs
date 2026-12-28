//! What cloud voice needs before it can be turned on: the picked provider's key and its local speech files.
//! Windows checks and downloads the models without starting an interpreter, including in a checkout.

#[cfg(windows)]
mod packaged;

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::keys::{self, key_variable, KeyVault};
use crate::settings::{Settings, VoiceSource};

#[cfg(any(not(windows), all(test, not(feature = "native-runtime"))))]
const MODELS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(not(all(windows, feature = "native-runtime")))]
pub const NO_ANSWER: &str =
    "The agent's runtime did not answer. Reinstall Vayun, or run scripts/start.sh in a checkout.";
#[cfg(all(windows, feature = "native-runtime"))]
pub const NO_ANSWER: &str = "Could not locate the local speech model folder. Check your Windows profile.";

#[cfg(not(all(windows, feature = "native-runtime", target_arch = "x86_64")))]
pub const CLOUD_UNAVAILABLE: &str = "Realtime cloud voice is not available in this build.";
#[cfg(all(windows, feature = "native-runtime", target_arch = "x86_64"))]
pub const CLOUD_UNAVAILABLE: &str =
    "This build supports audio-only conversations with Gemini Live, OpenAI Realtime, OpenRouter and Qwen. Check voice setup in Settings.";

/// Transport availability alone grants no permission to listen or use a key.
pub fn cloud_available(source: VoiceSource) -> bool {
    if cfg!(all(windows, feature = "native-runtime")) {
        cfg!(target_arch = "x86_64")
            && matches!(source, VoiceSource::Gemini | VoiceSource::OpenAi | VoiceSource::OpenRouter | VoiceSource::Qwen)
    } else {
        source != VoiceSource::Dictation
    }
}

/// The native conversation worker cannot share a screen or answer prompts.
/// Keep other providers' saved picture choices independent of this one.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn audio_only(settings: &Settings, source: VoiceSource) -> bool {
    !settings.voice_approvals && !settings.voice_pictures.get(&source).is_some_and(|p| p.task || p.idle)
}

/// The compatibility bridge can check models without selecting a provider.
/// Native cloud voice requires an explicit supported provider first.
pub fn cloud_models(bridge_dir: &Path) -> Result<Models, String> {
    if !cfg!(all(windows, feature = "native-runtime")) {
        models(bridge_dir)
    } else {
        Ok(Models {
            missing_bytes: 0,
            problem: Some(CLOUD_UNAVAILABLE.into()),
        })
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use packaged::cloud::key as provider_key;

#[cfg(not(all(windows, feature = "native-runtime")))]
pub(crate) fn provider_key(
    source: VoiceSource,
    settings: &Settings,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
) -> Result<VoiceKey, String> {
    Ok(key(source, settings, shell, vault))
}

pub(crate) fn provider_on_open(
    bridge_dir: &Path,
    settings: impl Fn() -> Settings,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
) -> Result<Option<VoiceSource>, String> {
    #[cfg(all(windows, feature = "native-runtime"))]
    {
        packaged::cloud::check_open(settings, shell, vault, || packaged::detector_status(bridge_dir))
    }
    #[cfg(not(all(windows, feature = "native-runtime")))]
    {
        on_open(settings, shell, vault, || cloud_models(bridge_dir))
    }
}

/// The variables a provider needs. Qwen's say which workspace to reach as well.
pub(crate) fn needs(source: VoiceSource) -> &'static [&'static str] {
    match source {
        VoiceSource::Dictation => &[],
        VoiceSource::Gemini => &["GEMINI_API_KEY"],
        VoiceSource::OpenAi => &["OPENAI_API_KEY"],
        VoiceSource::OpenRouter => &["OPENROUTER_API_KEY"],
        VoiceSource::Qwen => &crate::brain::NEEDS,
    }
}

/// A saved API key never selects a voice. Dictation itself requires a separate microphone opt-in.
pub fn in_use(settings: &Settings) -> VoiceSource {
    settings.voice_source.unwrap_or(VoiceSource::Dictation)
}

/// Only a voice the person explicitly switched on can resume when the bar opens.
fn starting(settings: &Settings, shell: &dyn Fn(&str) -> Option<String>, vault: &dyn KeyVault) -> Option<VoiceSource> {
    let source = in_use(settings);
    let starts = settings.voice_on == Some(true) && source != VoiceSource::Dictation;
    (starts && credentials(settings, shell, vault).len() == needs(source).len()).then_some(source)
}

/// The cloud voice that starts when the person opens the bar (`starting`), with its key and the speech models there.
/// Looking for the models takes a moment in which the person may pick another voice, so `settings` is read again after.
pub fn on_open(
    settings: impl Fn() -> Settings,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
    models: impl FnOnce() -> Result<Models, String>,
) -> Result<Option<VoiceSource>, String> {
    recheck(settings, |current| starting(current, shell, vault), models)
}

fn recheck(
    settings: impl Fn() -> Settings,
    start: impl Fn(&Settings) -> Option<VoiceSource>,
    models: impl FnOnce() -> Result<Models, String>,
) -> Result<Option<VoiceSource>, String> {
    let Some(source) = start(&settings()) else {
        return Ok(None);
    };
    let Models { missing_bytes, problem } = models()?;
    // A change of voice must cancel this request before any lookup for the new provider.
    let current = settings();
    let still = in_use(&current) == source && start(&current) == Some(source);
    Ok((missing_bytes == 0 && problem.is_none() && still).then_some(source))
}

/// The variables of the voice in use for the bridge, where they were found; none in Private mode or Demo, which keep voice off.
pub fn credentials(
    settings: &Settings,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
) -> Vec<(String, String)> {
    if settings.private_mode || settings.model.is_demo() {
        return vec![];
    }
    needs(in_use(settings))
        .iter()
        .filter_map(|name| keys::find_key(name, shell, vault).map(|value| ((*name).into(), value)))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyState {
    /// The bridge has it.
    Ready,
    /// It is on this computer, and the person has not said voice may use it.
    Found,
    Missing,
}

/// Names only, never a value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VoiceKey {
    pub state: KeyState,
    /// The variables that are missing, or else the ones that were found.
    pub variables: Vec<&'static str>,
    /// Demo runs no model, so cloud voice is off in it whatever key there is.
    pub demo: bool,
    /// Present only for audio-only providers. A valid key can still be selected
    /// while saved screen or spoken approval options prevent starting a session.
    #[serde(rename = "audioOnlyBlocked", skip_serializing_if = "Option::is_none")]
    pub audio_only_blocked: Option<bool>,
}

pub fn key(
    source: VoiceSource,
    settings: &Settings,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
) -> VoiceKey {
    let missing: Vec<&'static str> = needs(source)
        .iter()
        .copied()
        .filter(|name| keys::find_key(name, shell, vault).is_none())
        .collect();
    let task_key = key_variable(&settings.model.provider);
    let given = in_use(settings) == source || needs(source).iter().all(|name| task_key == Some(name));
    key_status(source, settings, missing, given)
}

fn key_status(source: VoiceSource, settings: &Settings, missing: Vec<&'static str>, given: bool) -> VoiceKey {
    let (state, variables) = match (missing.is_empty(), given) {
        (false, _) => (KeyState::Missing, missing),
        (true, true) => (KeyState::Ready, needs(source).to_vec()),
        (true, false) => (KeyState::Found, needs(source).to_vec()),
    };
    VoiceKey {
        state,
        variables,
        demo: settings.model.is_demo(),
        audio_only_blocked: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Models {
    pub missing_bytes: u64,
    /// What a download cannot fix, in words for the person.
    pub problem: Option<String>,
}

/// The checklist can preview a provider before the person selects it. The
/// source changes only the local assets needed, never any saved settings.
pub fn models_for(bridge_dir: &Path, source: Option<VoiceSource>) -> Result<Models, String> {
    #[cfg(all(windows, feature = "native-runtime"))]
    match source {
        None | Some(VoiceSource::Dictation) => {}
        Some(provider) if cloud_available(provider) => return packaged::detector_status(bridge_dir),
        Some(_) => return cloud_models(bridge_dir),
    }
    #[cfg(not(all(windows, feature = "native-runtime")))]
    let _ = source;
    models(bridge_dir)
}

/// Use the same environment, folders and overrides as the Windows speech worker.
#[cfg(windows)]
pub fn models(bridge_dir: &Path) -> Result<Models, String> {
    packaged::inspect(bridge_dir, |key| std::env::var_os(key)).ok_or_else(|| NO_ANSWER.to_owned())
}

#[cfg(not(windows))]
pub fn models(bridge_dir: &Path) -> Result<Models, String> {
    let output = crate::login_env::output_within(command(bridge_dir, false), MODELS_TIMEOUT).ok_or(NO_ANSWER)?;
    output
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())
        .ok_or_else(|| NO_ANSWER.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

/// One line the download prints.
#[cfg(not(windows))]
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum Said {
    Progress(Progress),
    Failed { error: String },
    Finished { ok: bool },
}

/// Never download a recognizer on behalf of a detector-only selection.
pub fn download_for(
    bridge_dir: &Path,
    source: Option<VoiceSource>,
    on_progress: impl Fn(Progress),
) -> Result<(), String> {
    #[cfg(all(windows, feature = "native-runtime"))]
    match source {
        None | Some(VoiceSource::Dictation) => {}
        Some(provider) if cloud_available(provider) => {
            return packaged::download_detector(bridge_dir, on_progress)
                .map_err(|error| format!("Couldn't download the speech detector: {error}"));
        }
        Some(_) => return Err(CLOUD_UNAVAILABLE.into()),
    }
    #[cfg(not(all(windows, feature = "native-runtime")))]
    let _ = source;
    download(bridge_dir, on_progress)
}

/// Fetches the missing models, and returns once they are in place or with why they are not.
#[cfg(windows)]
pub fn download(bridge_dir: &Path, on_progress: impl Fn(Progress)) -> Result<(), String> {
    packaged::download(bridge_dir, on_progress).map_err(|error| format!("Couldn't download the models: {error}"))
}

#[cfg(not(windows))]
pub fn download(bridge_dir: &Path, on_progress: impl Fn(Progress)) -> Result<(), String> {
    use std::{process::Stdio, sync::Mutex};

    let mut child = command(bridge_dir, true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("Couldn't start the download: {error}"))?;
    let output = child.stdout.take().ok_or(NO_ANSWER)?;
    let ended = Mutex::new(Err("The download stopped before it finished. Try again.".to_string()));
    crate::backend::pump(
        output,
        |line| match serde_json::from_str(&line) {
            Ok(Said::Progress(progress)) => on_progress(progress),
            Ok(Said::Failed { error }) => {
                *ended.lock().unwrap() = Err(format!("Couldn't download the models: {error}"))
            }
            Ok(Said::Finished { ok: true }) => *ended.lock().unwrap() = Ok(()),
            Ok(Said::Finished { ok: false }) | Err(_) => {}
        },
        || {},
    );
    let _ = child.wait();
    ended.into_inner().unwrap()
}

#[cfg(any(not(windows), all(test, not(feature = "native-runtime"))))]
fn command(bridge_dir: &Path, download: bool) -> std::process::Command {
    let mut command = crate::backend::Invocation::voice_models(bridge_dir, download, cfg!(windows)).command();
    crate::update::hide_console(&mut command);
    command
}
