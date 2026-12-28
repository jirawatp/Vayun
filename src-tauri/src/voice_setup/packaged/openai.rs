//! Only the OpenAI transport is connected to the native Windows bar.
//! Checking readiness never opens Duplex or contacts a provider.
use crate::keys::{self, KeyVault};
use crate::settings::{Settings, VoiceSource};
use crate::voice_setup::{self as setup, cloud_available as available, KeyState, Models, VoiceKey, CLOUD_UNAVAILABLE};
use vayun_realtime::{connection::Credential, voice::KEY_VARIABLE};

// Reuse the transport's header validation. This detects malformed local
// values only. A key's account and billing access require a real connection.
fn has_key(shell: &dyn Fn(&str) -> Option<String>, vault: &dyn KeyVault) -> bool {
    keys::find_key(KEY_VARIABLE, shell, vault)
        .and_then(Credential::new)
        .is_some()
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
        });
    }
    // Keep the existing environment/keychain lookup and Found vs Ready
    // distinction. Never borrow a separate decision provider credential.
    let missing = if has_key(shell, vault) {
        vec![]
    } else {
        vec![KEY_VARIABLE]
    };
    Ok(setup::key_status(source, settings, missing))
}

pub(crate) fn check_open(
    settings: impl Fn() -> Settings,
    shell: &dyn Fn(&str) -> Option<String>,
    vault: &dyn KeyVault,
    models: impl FnOnce() -> Result<Models, String>,
) -> Result<Option<VoiceSource>, String> {
    // Filter both reads. The user may switch providers during the local
    // model check. A different provider must never trigger a key lookup.
    let starting = || {
        let current = settings();
        let source = setup::in_use(&current);
        (available(source)
            && current.voice_on == Some(true)
            && !current.private_mode
            && !current.model.is_demo()
            && setup::audio_only(&current, source)
            && has_key(shell, vault))
        .then_some(source)
    };
    setup::recheck(starting, models)
}

#[cfg(test)]
mod tests;
