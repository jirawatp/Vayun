//! The native Windows bar supports Gemini Live, OpenAI Realtime, OpenRouter and Qwen audio.
//! Checking readiness never opens Duplex or contacts a provider.
use crate::keys::{self, KeyVault};
use crate::settings::{Settings, VoiceSource};
use crate::voice_setup::{self as setup, cloud_available as available, KeyState, Models, VoiceKey, CLOUD_UNAVAILABLE};
use vayun_realtime::{
    brain::Region,
    connection::{Credential, Endpoint},
    voice::{gemini, KEY_VARIABLE, OPENROUTER_KEY_VARIABLE},
};

// The shared spending limit needs known rates. Only check the voice
// override for Gemini, without consulting the vault or the task model.
fn priced(source: VoiceSource, shell: &dyn Fn(&str) -> Option<String>) -> bool {
    source != VoiceSource::Gemini || gemini::model(shell(gemini::MODEL_VARIABLE).as_deref()).is_some()
}

// Validate only local syntax using the same rules as the transport.
// Return names, never the key, workspace or endpoint.
fn missing(source: VoiceSource, shell: &dyn Fn(&str) -> Option<String>, vault: &dyn KeyVault) -> Vec<&'static str> {
    let lookup = |name: &str| keys::find_key(name, shell, vault);
    let mut gaps = Vec::new();
    let [qwen_key, region_var, workspace_var] = crate::brain::NEEDS;
    let variable = match source {
        VoiceSource::Gemini => gemini::KEY_VARIABLE,
        VoiceSource::OpenAi => KEY_VARIABLE,
        VoiceSource::OpenRouter => OPENROUTER_KEY_VARIABLE,
        VoiceSource::Qwen => qwen_key,
        _ => return setup::needs(source).to_vec(),
    };
    if lookup(variable).and_then(Credential::new).is_none() {
        gaps.push(variable);
    }
    if source == VoiceSource::Qwen {
        let region = lookup(region_var).as_deref().and_then(Region::parse);
        if region.is_none() {
            gaps.push(region_var);
        }
        let workspace = lookup(workspace_var);
        if workspace.is_none_or(|name| region.is_some_and(|r| Endpoint::qwen(r, &name).is_none())) {
            gaps.push(workspace_var);
        }
    }
    gaps
}

pub(crate) fn key(
    source: VoiceSource,
    settings: &Settings,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
) -> Result<VoiceKey, String> {
    if !available(source) {
        return Err(CLOUD_UNAVAILABLE.into());
    }
    if settings.private_mode {
        return Err("Cloud voice is off in Private mode.".into());
    }
    if settings.model.is_demo() {
        return Ok(VoiceKey {
            state: KeyState::Missing,
            variables: setup::needs(source).to_vec(),
            demo: true,
            audio_only_blocked: None,
        });
    }
    if !priced(source, shell) {
        return Err(
            "Gemini Live cannot track spending for that voice model. Clear VAYUN_LIVE_MODEL to use the default.".into(),
        );
    }
    // Keep the existing environment/keychain lookup and Found vs Ready
    // distinction. Never borrow a separate decision provider credential.
    let selected = setup::in_use(settings) == source;
    let mut status = setup::key_status(source, settings, missing(source, shell, vault), selected);
    status.audio_only_blocked = Some(!setup::audio_only(settings, source));
    Ok(status)
}

pub(crate) fn check_open(
    settings: impl Fn() -> Settings,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
    models: impl FnOnce() -> Result<Models, String>,
) -> Result<Option<VoiceSource>, String> {
    // Filter both reads. The user may switch providers during the local
    // model check. A different provider must never trigger a key lookup.
    let starting = |current: &Settings| {
        let source = setup::in_use(current);
        (available(source)
            && current.voice_on == Some(true)
            && !current.private_mode
            && !current.model.is_demo()
            && setup::audio_only(current, source)
            && priced(source, shell)
            && missing(source, shell, vault).is_empty())
        .then_some(source)
    };
    setup::recheck(settings, starting, models)
}

#[cfg(test)]
mod tests;
