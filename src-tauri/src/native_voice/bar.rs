//! Voice-only launch. Nothing typed or spoken can choose a host, key,
//! task worker, microphone implementation, or desktop capability.
use crate::{
    backend::Invocation,
    brain::Brain,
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
const EARLY: &str = "--voice-early";

/// What the person agreed to for this conversation, beyond talking.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Shares {
    /// "Approve confirmations by voice".
    pub(crate) answers: bool,
    /// "Show the task's window": its picture, its steps and the words of its questions.
    pub(crate) task: bool,
    /// "Show my screen when no task runs".
    pub(crate) idle: bool,
    /// "Start while I am still speaking". It gives the voice service nothing more: the task begins to get ready.
    pub(crate) early: bool,
}

impl Shares {
    fn marks(self) -> [(&'static str, bool); 4] {
        [
            (ANSWERS, self.answers),
            (TASK_PICTURE, self.task),
            (IDLE_PICTURE, self.idle),
            (EARLY, self.early),
        ]
    }

    /// Exactly the marks that `select` writes, or nothing.
    fn parse(marks: &[String]) -> Option<Self> {
        let has = |mark| marks.iter().any(|m| m == mark);
        let shares = Self {
            answers: has(ANSWERS),
            task: has(TASK_PICTURE),
            idle: has(IDLE_PICTURE),
            early: has(EARLY),
        };
        let written = shares.marks().into_iter().filter(|(_, on)| *on).map(|(mark, _)| mark);
        written.eq(marks.iter().map(String::as_str)).then_some(shares)
    }

    /// The page asks and the saved settings allow. The page alone grants nothing, and neither do the settings alone.
    fn agreed(settings: &Settings, source: VoiceSource, command: &Value) -> Result<Self, &'static str> {
        use crate::app::refusal::{VOICE_ANSWERS, VOICE_PICTURES, VOICE_REQUEST};
        let one = |field: &str, saved: bool, differs| match command.get(field) {
            None | Some(Value::Bool(false)) => Ok(false),
            Some(Value::Bool(true)) if saved => Ok(true),
            Some(Value::Bool(true)) => Err(differs),
            Some(_) => Err(VOICE_REQUEST),
        };
        let pictures = settings.voice_pictures.get(&source);
        Ok(Self {
            answers: one("voice_answers", settings.voice_approvals, VOICE_ANSWERS)?,
            task: one("voice_screen", pictures.is_some_and(|p| p.task), VOICE_PICTURES)?,
            idle: one("voice_screen_idle", pictures.is_some_and(|p| p.idle), VOICE_PICTURES)?,
            // The page does not ask for it. As in Python, Qwen Omni gets whole requests only.
            early: settings.early_start && settings.brain() != Some(Brain::QwenOmni),
        })
    }
}

/// The whole switch, built from what `select` admitted. No text of the page is in it.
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
    /// The Agent would end a conversation without that before each task.
    pub(crate) fn controls_tasks(self) -> bool {
        match self {
            Self::OpenAi | Self::Qwen | Self::Gemini | Self::OpenRouter => true,
        }
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Qwen => "qwen",
            Self::Gemini => "gemini",
            Self::OpenRouter => "openrouter",
        }
    }

    /// The switch of a conversation that shares nothing.
    #[cfg(test)]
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

pub(crate) fn shares(config: &Invocation) -> Option<Shares> {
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
    fn gemini_is_a_worker_of_its_own() {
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
    fn openrouter_is_a_worker_of_its_own() {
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
        for bits in 0..16 {
            let shares = Shares {
                answers: bits & 1 != 0,
                task: bits & 2 != 0,
                idle: bits & 4 != 0,
                early: bits & 8 != 0,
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
            assert!(
                !line.to_string().contains("early"),
                "the worker has it from its arguments"
            );
            assert_eq!(
                said("voice_sound"),
                if bits % 2 == 0 { Value::Null } else { json!(false) }
            );
        }
        for marks in [
            &[ANSWERS, ANSWERS][..],
            &[TASK_PICTURE, ANSWERS],
            &[IDLE_PICTURE, TASK_PICTURE],
            &[EARLY, ANSWERS],
            &[EARLY, EARLY],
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
        use crate::app::refusal::{VOICE_ANSWERS, VOICE_PICTURES};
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
            ("voice_answers", VOICE_ANSWERS),
            ("voice_screen", VOICE_PICTURES),
            ("voice_screen_idle", VOICE_PICTURES),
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
            early: false,
        };
        assert_eq!(agreed(&saved, &all), Ok(shared));
        saved.voice_pictures.insert(
            source,
            VoicePictures {
                task: true,
                idle: false,
            },
        );
        assert_eq!(agreed(&saved, &all), Err(VOICE_PICTURES), "each box is its own");
        let another = saved.voice_pictures.remove(&source).unwrap();
        saved.voice_pictures.insert(VoiceSource::Qwen, another);
        assert_eq!(
            agreed(&saved, &["voice_screen"]),
            Err(VOICE_PICTURES),
            "another voice's box"
        );
        let odd = json!({"voice_answers": "yes"});
        assert!(Shares::agreed(&saved, source, &odd).is_err());
    }

    #[test]
    fn only_the_saved_setting_lets_a_task_begin_early_and_never_for_qwen_omni() {
        use crate::settings::TaskModel;
        let agreed = |saved: &Settings| {
            let command = serde_json::from_str(Provider::Gemini.opening(true)).unwrap();
            Shares::agreed(saved, VoiceSource::Gemini, &command)
        };
        assert_eq!(
            agreed(&Settings::default()),
            Ok(Shares::default()),
            "off unless it is turned on"
        );
        let mut saved = Settings {
            early_start: true,
            ..Settings::default()
        };
        let early = Shares {
            early: true,
            ..Shares::default()
        };
        assert_eq!(agreed(&saved), Ok(early));
        saved.task_model = TaskModel::QwenOmni;
        assert_eq!(agreed(&saved), Ok(Shares::default()));
    }

    #[test]
    fn a_worker_is_told_what_the_page_and_the_saved_settings_share() {
        use crate::app::refusal::{VOICE_ANSWERS, VOICE_PICTURES};
        use crate::settings::VoicePictures;
        let dir = Path::new("fixture");
        for (source, tag) in [
            (VoiceSource::OpenAi, Provider::OpenAi),
            (VoiceSource::Qwen, Provider::Qwen),
            (VoiceSource::Gemini, Provider::Gemini),
            (VoiceSource::OpenRouter, Provider::OpenRouter),
        ] {
            assert!(tag.controls_tasks());
            let mut settings = Settings {
                voice_source: Some(source),
                ..Settings::default()
            };
            settings.model.provider = "ollama".into();
            let mut command: Value = serde_json::from_str(tag.opening(true)).unwrap();
            command["voice_answers"] = json!(true);
            assert_eq!(choose(dir, &settings, &command, false).unwrap_err(), VOICE_ANSWERS);
            settings.voice_approvals = true;
            command["voice_screen"] = json!(true);
            assert_eq!(choose(dir, &settings, &command, false).unwrap_err(), VOICE_PICTURES);
            let task_only = VoicePictures {
                task: true,
                idle: false,
            };
            settings.voice_pictures.insert(source, task_only);
            let config = choose(dir, &settings, &command, false).unwrap();
            let shared = Shares {
                answers: true,
                task: true,
                idle: false,
                early: false,
            };
            assert_eq!(parse(&config), Some((tag, shared)));
            settings.private_mode = true;
            assert!(select(dir, &settings, &command, false).is_none());
        }
    }
}
