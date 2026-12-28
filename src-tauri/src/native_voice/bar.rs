//! Voice-only launch. Nothing typed or spoken can choose a host, key,
//! task worker, microphone implementation, or desktop capability.
use crate::{
    backend::Invocation,
    settings::{Settings, VoiceSource},
    voice_setup,
};
use serde_json::Value;
use std::path::Path;

const TAG: &str = "--realtime-voice";

pub(crate) fn select(dir: &Path, settings: &Settings, command: &Value, demo: bool) -> Option<Invocation> {
    let source = voice_setup::in_use(settings);
    if demo
        || settings.model.is_demo()
        || settings.private_mode
        || source != VoiceSource::OpenAi
        || !voice_setup::cloud_available(source)
        || !voice_setup::audio_only(settings, source)
        || command["type"] != "set_live_voice"
        || command["dir"] != "command"
        || command["on"] != true
        || command["voice_provider"] != "openai"
        || command.as_object()?.iter().any(|(k, v)| match k.as_str() {
            "dir" | "type" | "on" | "voice_provider" => false,
            "voice_sound" => !v.is_boolean(),
            "voice_screen" | "voice_screen_idle" | "voice_answers" => v != false,
            "language" => v.as_str().is_none() || v.as_str() != settings.language.tag(),
            _ => true,
        })
    {
        return None;
    }
    // On the first explicit switch the page saves voice_on *after* the
    // request. Restoring the switch on open is gated by provider_on_open.
    Some(Invocation {
        program: Default::default(),
        cwd: dir.to_owned(),
        args: vec!["--native-agent".into(), TAG.into()],
        env: settings
            .language
            .tag()
            .map(|s| ("VAYUN_LANGUAGE".into(), s.to_owned()))
            .into_iter()
            .collect(),
    })
}

pub(crate) fn selected(config: &Invocation) -> bool {
    config.program.as_os_str().is_empty()
        && config.args == ["--native-agent", TAG]
        && match config.env.as_slice() {
            [] => true,
            [(key, tag)] => {
                key == "VAYUN_LANGUAGE"
                    && !tag.is_empty()
                    && tag.len() <= 32
                    && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }
            _ => false,
        }
}

// Rebuild the one supported control packet, even for a page that sent
// duplicate fields. No ambient task, provider or device settings cross over.
pub(crate) fn opening(sound: bool) -> &'static str {
    if sound {
        r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai"}"#
    } else {
        r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai","voice_sound":false}"#
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_the_picked_provider_and_audio_can_request_this_worker() {
        let mut settings = Settings::default();
        settings.model.provider = "ollama".into();
        let command = serde_json::from_str(opening(false)).unwrap();
        let dir = Path::new("fixture");
        assert!(select(dir, &settings, &command, false).is_none());
        settings.voice_source = Some(VoiceSource::OpenAi);
        assert!(selected(&select(dir, &settings, &command, false).unwrap()));
        assert!(select(dir, &settings, &command, true).is_none());
        for key in [
            "voice_answers",
            "voice_screen",
            "voice_screen_idle",
            "task",
            "remote",
            "early",
            "voice_continuous",
            "language",
            "provider",
        ] {
            let mut bad: Value = command.clone();
            bad[key] = json!(true);
            assert!(select(dir, &settings, &bad, false).is_none());
        }
        settings.voice_approvals = true;
        assert!(select(dir, &settings, &command, false).is_none());
        settings.voice_approvals = false;
        settings.private_mode = true;
        assert!(select(dir, &settings, &command, false).is_none());
        settings.private_mode = false;
        settings.voice_source = Some(VoiceSource::Qwen);
        assert!(select(dir, &settings, &command, false).is_none());
    }
}
