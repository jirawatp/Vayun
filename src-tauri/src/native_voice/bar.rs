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

/// What this conversation may do with a task, after its provider's tag, always in this order and each once at most.
const ANSWERS: &str = "--voice-answers";
const TASK_PICTURE: &str = "--voice-task-picture";
const IDLE_PICTURE: &str = "--voice-screen";

const PICTURES_DIFFER: &str = "The saved picture choice differs. Tick the box again, then turn Cloud voice on.";
const ANSWERS_DIFFER: &str = "“Approve confirmations by voice” is off in the saved settings. Turn it on there again.";

/// What the person agreed to for this conversation, beyond talking.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Shares {
    /// "Approve confirmations by voice".
    pub(crate) answers: bool,
    /// "Show the task's window": its picture, its steps and the words of its questions.
    pub(crate) task: bool,
    /// "Show my screen when no task runs".
    pub(crate) idle: bool,
}

impl Shares {
    fn marks(self) -> [(&'static str, bool); 3] {
        [
            (ANSWERS, self.answers),
            (TASK_PICTURE, self.task),
            (IDLE_PICTURE, self.idle),
        ]
    }

    /// Exactly the marks that `select` writes, or nothing.
    fn parse(marks: &[String]) -> Option<Self> {
        let has = |mark| marks.iter().any(|m| m == mark);
        let shares = Self {
            answers: has(ANSWERS),
            task: has(TASK_PICTURE),
            idle: has(IDLE_PICTURE),
        };
        let written = shares.marks().into_iter().filter(|(_, on)| *on).map(|(mark, _)| mark);
        written.eq(marks.iter().map(String::as_str)).then_some(shares)
    }

    /// The page asks and the saved settings allow. The page alone grants nothing, and neither do the settings alone.
    fn agreed(settings: &Settings, source: VoiceSource, command: &Value) -> Result<Self, &'static str> {
        let one = |field: &str, saved: bool, differs| match command.get(field) {
            None | Some(Value::Bool(false)) => Ok(false),
            Some(Value::Bool(true)) if saved => Ok(true),
            Some(Value::Bool(true)) => Err(differs),
            Some(_) => Err(crate::app::refusal::VOICE_REQUEST),
        };
        let pictures = settings.voice_pictures.get(&source);
        Ok(Self {
            answers: one("voice_answers", settings.voice_approvals, ANSWERS_DIFFER)?,
            task: one("voice_screen", pictures.is_some_and(|p| p.task), PICTURES_DIFFER)?,
            idle: one("voice_screen_idle", pictures.is_some_and(|p| p.idle), PICTURES_DIFFER)?,
        })
    }
}

/// The whole switch, built from what `select` admitted. No text of the page is in it.
#[cfg_attr(not(test), allow(dead_code))] // The Agent sends it once a conversation may share something.
pub(crate) fn opening(config: &Invocation, sound: bool) -> Option<String> {
    let mut line = serde_json::json!({
        "dir": "command", "type": "set_live_voice", "on": true, "voice_provider": provider(config)?.id(),
    });
    let shares = shares(config)?;
    let extras = [
        ("voice_sound", false, !sound),
        ("voice_screen", true, shares.task),
        ("voice_screen_idle", true, shares.idle),
        ("voice_answers", true, shares.answers),
    ];
    for (field, value, _) in extras.into_iter().filter(|(_, _, said)| *said) {
        line[field] = value.into();
    }
    Some(line.to_string())
}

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
        Shares::agreed(saved, source, command)
            .err()
            .unwrap_or(why::VOICE_REQUEST)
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
            "voice_screen" | "voice_screen_idle" | "voice_answers" => !v.is_boolean(),
            "language" => v.as_str().is_none() || v.as_str() != settings.language.tag(),
            _ => true,
        })
    {
        return None;
    }
    let shares = Shares::agreed(settings, source, command).ok()?;
    let marks = shares.marks().into_iter().filter(|(_, on)| *on).map(|(mark, _)| mark);
    // On the first explicit switch the page saves voice_on *after* the
    // request. Restoring the switch on open is gated by provider_on_open.
    Some(Invocation {
        program: Default::default(),
        cwd: dir.to_owned(),
        args: ["--native-agent", tag]
            .into_iter()
            .chain(marks)
            .map(str::to_owned)
            .collect(),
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
    parse(config).map(|(provider, _)| provider)
}

pub(super) fn shares(config: &Invocation) -> Option<Shares> {
    parse(config).map(|(_, shares)| shares)
}

fn parse(config: &Invocation) -> Option<(Provider, Shares)> {
    let [native, tag, marks @ ..] = config.args.as_slice() else {
        return None;
    };
    let shares = Shares::parse(marks)?;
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
    let provider = match tag.as_str() {
        OPENAI if valid => Provider::OpenAi,
        QWEN if valid => Provider::Qwen,
        GEMINI if valid => Provider::Gemini,
        OPENROUTER if valid => Provider::OpenRouter,
        _ => return None,
    };
    Some((provider, shares))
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

    fn talking(marks: &[&str]) -> Invocation {
        Invocation {
            program: Default::default(),
            cwd: "fixture".into(),
            args: ["--native-agent", GEMINI]
                .iter()
                .chain(marks)
                .map(|s| s.to_string())
                .collect(),
            env: vec![],
        }
    }

    #[test]
    fn what_is_shared_is_read_back_exactly_or_not_at_all() {
        for bits in 0..8 {
            let shares = Shares {
                answers: bits & 1 != 0,
                task: bits & 2 != 0,
                idle: bits & 4 != 0,
            };
            let marks: Vec<&str> = shares
                .marks()
                .into_iter()
                .filter(|(_, on)| *on)
                .map(|(m, _)| m)
                .collect();
            let config = talking(&marks);
            assert_eq!(super::shares(&config), Some(shares));
            let line: Value = serde_json::from_str(&opening(&config, bits % 2 == 0).unwrap()).unwrap();
            assert_eq!(line["voice_provider"], "gemini");
            let said = |field: &str| line.get(field).cloned().unwrap_or(Value::Null);
            let on = |on: bool| if on { json!(true) } else { Value::Null };
            assert_eq!(said("voice_answers"), on(shares.answers));
            assert_eq!(said("voice_screen"), on(shares.task));
            assert_eq!(said("voice_screen_idle"), on(shares.idle));
            assert_eq!(
                said("voice_sound"),
                if bits % 2 == 0 { Value::Null } else { json!(false) }
            );
        }
        for marks in [
            &[ANSWERS, ANSWERS][..],
            &[TASK_PICTURE, ANSWERS],
            &[IDLE_PICTURE, TASK_PICTURE],
            &["--voice"],
            &[ANSWERS, ""],
            &[ANSWERS, TASK_PICTURE, IDLE_PICTURE, "--bar"],
        ] {
            let config = talking(marks);
            assert!(
                provider(&config).is_none() && super::shares(&config).is_none(),
                "{marks:?}"
            );
            assert!(opening(&config, true).is_none());
        }
    }

    // A provider without sharing is built as before.
    #[test]
    fn a_switch_without_sharing_is_the_one_sent_today() {
        for sound in [true, false] {
            let today: Value = serde_json::from_str(Provider::Gemini.opening(sound)).unwrap();
            let built: Value = serde_json::from_str(&opening(&talking(&[]), sound).unwrap()).unwrap();
            assert_eq!(built, today);
        }
    }

    #[test]
    fn the_page_and_the_saved_settings_must_both_share() {
        use crate::settings::VoicePictures;
        let source = VoiceSource::Gemini;
        let agreed = |saved: &Settings, page: &[&str]| {
            let mut command: Value = serde_json::from_str(Provider::Gemini.opening(true)).unwrap();
            for field in page {
                command[*field] = json!(true);
            }
            Shares::agreed(saved, source, &command)
        };
        let nothing = Settings::default();
        assert_eq!(agreed(&nothing, &[]), Ok(Shares::default()));
        for (field, why) in [
            ("voice_answers", ANSWERS_DIFFER),
            ("voice_screen", PICTURES_DIFFER),
            ("voice_screen_idle", PICTURES_DIFFER),
        ] {
            assert_eq!(agreed(&nothing, &[field]), Err(why), "the page alone");
        }
        let mut saved = Settings {
            voice_approvals: true,
            ..Settings::default()
        };
        let both = VoicePictures { task: true, idle: true };
        saved.voice_pictures.insert(source, both);
        assert_eq!(agreed(&saved, &[]), Ok(Shares::default()), "the file alone");
        let all = ["voice_answers", "voice_screen", "voice_screen_idle"];
        let shared = Shares {
            answers: true,
            task: true,
            idle: true,
        };
        assert_eq!(agreed(&saved, &all), Ok(shared));
        saved.voice_pictures.insert(
            source,
            VoicePictures {
                task: true,
                idle: false,
            },
        );
        assert_eq!(agreed(&saved, &all), Err(PICTURES_DIFFER), "each box is its own");
        let another = saved.voice_pictures.remove(&source).unwrap();
        saved.voice_pictures.insert(VoiceSource::Qwen, another);
        assert_eq!(
            agreed(&saved, &["voice_screen"]),
            Err(PICTURES_DIFFER),
            "another voice's box"
        );
        let odd = json!({"voice_answers": "yes"});
        assert!(Shares::agreed(&saved, source, &odd).is_err());
    }

    #[test]
    fn nothing_can_be_shared_while_voice_controls_no_task() {
        let mut settings = Settings::default();
        settings.model.provider = "ollama".into();
        settings.voice_source = Some(VoiceSource::OpenAi);
        settings.voice_approvals = true;
        let mut command: Value = serde_json::from_str(Provider::OpenAi.opening(true)).unwrap();
        command["voice_answers"] = json!(true);
        assert!(select(Path::new("fixture"), &settings, &command, false).is_none());
        let refused = choose(Path::new("fixture"), &settings, &command, false);
        assert_eq!(refused.unwrap_err(), crate::app::refusal::VOICE_EXTRAS);
        settings.voice_approvals = false;
        let refused = choose(Path::new("fixture"), &settings, &command, false);
        assert_eq!(refused.unwrap_err(), ANSWERS_DIFFER);
    }
}
