//! Voice-only launch. Nothing typed or spoken can choose a host, key,
//! task worker, microphone implementation, or desktop capability.
use crate::{
    backend::Invocation,
    settings::{Settings, VoiceSource},
    voice_setup,
};
use serde_json::Value;
use std::path::Path;

const OPENAI: &str = "--realtime-voice";
const QWEN: &str = "--realtime-voice-qwen";
const GEMINI: &str = "--realtime-voice-gemini";
const OPENROUTER: &str = "--realtime-voice-openrouter";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Provider {
    OpenAi,
    Qwen,
    Gemini,
    OpenRouter,
}

impl Provider {
    /// Whether a person can pause and stop a running task by talking to it.
    /// None can yet, so the Agent ends a conversation before each task.
    pub(crate) fn controls_tasks(self) -> bool {
        false
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Qwen => "qwen",
            Self::Gemini => "gemini",
            Self::OpenRouter => "openrouter",
        }
    }

    // Rebuild the complete switch instead of forwarding any untrusted fields.
    pub(crate) fn opening(self, sound: bool) -> &'static str {
        match (self, sound) {
            (Self::OpenAi, true) => r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai"}"#,
            (Self::OpenAi, false) => {
                r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai","voice_sound":false}"#
            }
            (Self::Qwen, true) => r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"qwen"}"#,
            (Self::Qwen, false) => {
                r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"qwen","voice_sound":false}"#
            }
            (Self::Gemini, true) => r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"gemini"}"#,
            (Self::Gemini, false) => {
                r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"gemini","voice_sound":false}"#
            }
            (Self::OpenRouter, true) => {
                r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openrouter"}"#
            }
            (Self::OpenRouter, false) => {
                r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openrouter","voice_sound":false}"#
            }
        }
    }
}

/// As `select`, with the reason when no conversation can start. Which task is
/// running, and which agent runs tasks, is not asked here.
pub(crate) fn choose(dir: &Path, saved: &Settings, command: &Value, demo: bool) -> crate::agent::Route {
    use crate::app::refusal as why;
    let source = voice_setup::in_use(saved);
    select(dir, saved, command, demo).ok_or(if saved.private_mode {
        why::VOICE_PRIVATE
    } else if demo || saved.model.is_demo() {
        why::VOICE_DEMO
    } else if !voice_setup::cloud_available(source) {
        why::VOICE_SOURCE
    } else if !voice_setup::audio_only(saved, source) {
        why::VOICE_EXTRAS
    } else {
        why::VOICE_REQUEST
    })
}

pub(crate) fn select(dir: &Path, settings: &Settings, command: &Value, demo: bool) -> Option<Invocation> {
    let source = voice_setup::in_use(settings);
    let (provider, tag) = match source {
        VoiceSource::OpenAi => (Provider::OpenAi, OPENAI),
        VoiceSource::Qwen => (Provider::Qwen, QWEN),
        VoiceSource::Gemini => (Provider::Gemini, GEMINI),
        VoiceSource::OpenRouter => (Provider::OpenRouter, OPENROUTER),
        _ => return None,
    };
    if demo
        || settings.model.is_demo()
        || settings.private_mode
        || !voice_setup::cloud_available(source)
        || !voice_setup::audio_only(settings, source)
        || command["type"] != "set_live_voice"
        || command["dir"] != "command"
        || command["on"] != true
        || command["voice_provider"] != provider.id()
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
        args: vec!["--native-agent".into(), tag.into()],
        env: settings
            .language
            .tag()
            .map(|s| ("VAYUN_LANGUAGE".into(), s.to_owned()))
            .into_iter()
            .collect(),
    })
}

pub(crate) fn selected(config: &Invocation) -> bool {
    provider(config).is_some()
}

pub(crate) fn provider(config: &Invocation) -> Option<Provider> {
    let [native, tag] = config.args.as_slice() else {
        return None;
    };
    if !config.program.as_os_str().is_empty() || native != "--native-agent" {
        return None;
    }
    let valid = match config.env.as_slice() {
        [] => true,
        [(key, tag)] => {
            key == "VAYUN_LANGUAGE"
                && !tag.is_empty()
                && tag.len() <= 32
                && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }
        _ => false,
    };
    match tag.as_str() {
        OPENAI if valid => Some(Provider::OpenAi),
        QWEN if valid => Some(Provider::Qwen),
        GEMINI if valid => Some(Provider::Gemini),
        OPENROUTER if valid => Some(Provider::OpenRouter),
        _ => None,
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use serde_json::json;

    // Holds before and after `voice_setup::cloud_available` offers Gemini here.
    #[test]
    fn gemini_is_a_worker_of_its_own_that_only_talks() {
        let dir = Path::new("fixture");
        let mut settings = Settings::default();
        settings.model.provider = "ollama".into();
        settings.voice_source = Some(VoiceSource::Gemini);
        let offered = voice_setup::cloud_available(VoiceSource::Gemini).then_some(Provider::Gemini);
        let picked =
            |settings: &Settings, packet: &Value| select(dir, settings, packet, false).as_ref().and_then(provider);
        for sound in [true, false] {
            let mut packet: Value = serde_json::from_str(Provider::Gemini.opening(sound)).unwrap();
            assert_eq!(packet["voice_sound"] != false, sound);
            assert_eq!(picked(&settings, &packet), offered);
            for field in ["voice_screen", "voice_answers", "model", "address"] {
                let mut bad = packet.clone();
                bad[field] = json!(true);
                assert_eq!(picked(&settings, &bad), None, "{field}");
            }
            settings.private_mode = true;
            assert_eq!(picked(&settings, &packet), None);
            settings.private_mode = false;
            packet["voice_provider"] = json!("openai");
            assert_eq!(picked(&settings, &packet), None, "another provider's switch");
        }
        let mut config = Invocation {
            program: Default::default(),
            cwd: dir.to_owned(),
            args: vec!["--native-agent".into(), GEMINI.into()],
            env: vec![],
        };
        assert_eq!(provider(&config), Some(Provider::Gemini));
        config.env.push(("VAYUN_LIVE_MODEL".into(), "another-model".into()));
        assert_eq!(provider(&config), None);
    }

    // Holds before and after `voice_setup::cloud_available` offers OpenRouter here.
    #[test]
    fn openrouter_is_a_worker_of_its_own_that_only_talks() {
        let dir = Path::new("fixture");
        let mut settings = Settings::default();
        settings.model.provider = "ollama".into();
        settings.voice_source = Some(VoiceSource::OpenRouter);
        let offered = voice_setup::cloud_available(VoiceSource::OpenRouter).then_some(Provider::OpenRouter);
        let picked =
            |settings: &Settings, packet: &Value| select(dir, settings, packet, false).as_ref().and_then(provider);
        for sound in [true, false] {
            let mut packet: Value = serde_json::from_str(Provider::OpenRouter.opening(sound)).unwrap();
            assert_eq!(packet["voice_sound"] != false, sound);
            assert_eq!(picked(&settings, &packet), offered);
            for field in ["voice_screen", "voice_answers", "model", "address"] {
                let mut bad = packet.clone();
                bad[field] = json!(true);
                assert_eq!(picked(&settings, &bad), None, "{field}");
            }
            settings.private_mode = true;
            assert_eq!(picked(&settings, &packet), None);
            settings.private_mode = false;
            packet["voice_provider"] = json!("openai");
            assert_eq!(picked(&settings, &packet), None, "another provider's switch");
        }
        let mut config = Invocation {
            program: Default::default(),
            cwd: dir.to_owned(),
            args: vec!["--native-agent".into(), OPENROUTER.into()],
            env: vec![],
        };
        assert_eq!(provider(&config), Some(Provider::OpenRouter));
        config.env.push(("VAYUN_LIVE_MODEL".into(), "another-model".into()));
        assert_eq!(provider(&config), None);
    }

    #[test]
    fn only_the_picked_provider_and_audio_can_request_this_worker() {
        let mut settings = Settings::default();
        settings.model.provider = "ollama".into();
        let command = serde_json::from_str(Provider::OpenAi.opening(false)).unwrap();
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
        for sound in [true, false] {
            let mut packet: Value = serde_json::from_str(Provider::Qwen.opening(sound)).unwrap();
            let mut config = select(dir, &settings, &packet, false).unwrap();
            assert_eq!(provider(&config), Some(Provider::Qwen));
            assert_eq!(packet["voice_sound"] != false, sound);
            config.env.push(("address".into(), "example.invalid".into()));
            assert!(!selected(&config));
            packet["voice_screen"] = json!(true);
            assert!(select(dir, &settings, &packet, false).is_none());
            packet["voice_screen"] = json!(false);
            settings.private_mode = true;
            assert!(select(dir, &settings, &packet, false).is_none());
            settings.private_mode = false;
        }
    }
}
