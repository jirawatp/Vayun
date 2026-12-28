//! Only an explicit Qwen task-model selection can start this worker.
//! Never borrow a saved chat, voice or decision-model credential.
use super::{Invocation, Path, Settings, Value};
use crate::{
    brain::Brain,
    native_agent::{self, reply},
    realtime::brain::QWEN_MODEL,
};

pub(super) fn select(
    dir: &Path,
    settings: &Settings,
    command: &Value,
    pending: Option<&str>,
    fake: bool,
    live: bool,
) -> Option<Invocation> {
    if fake
        || live
        || settings.model.is_demo()
        || settings.brain() != Some(Brain::QwenOmni)
        || !settings.pause_on_input
        || settings.private_mode
        || settings.background_input
        || settings.early_start
        || settings.mic_on
        || settings.voice_on == Some(true)
        || settings.voice_approvals
    {
        return None;
    }
    let mode = super::hosted::bar_mode(settings, command, pending)?;
    let mut launch = Invocation {
        program: Default::default(),
        cwd: dir.to_owned(),
        args: vec!["--native-agent".into(), "--realtime-bar".into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), Brain::QwenOmni.id().into()),
            ("VAYUN_MODEL".into(), QWEN_MODEL.into()),
        ],
    };
    launch.args.extend(mode.flag().map(str::to_owned));
    let launch = reply::bind(launch, settings.language)?;
    native_agent::supports_cloud(&launch).then_some(launch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        language::Language,
        model_ref::ModelRef,
        settings::{OverlayMode, TaskModel},
    };
    use serde_json::json;

    #[test]
    fn only_the_saved_brain_and_a_fresh_typed_request_can_select_a_realtime_worker() {
        let mut settings = Settings {
            task_model: TaskModel::QwenOmni,
            model: ModelRef::parse("ollama/local").unwrap(),
            mode: OverlayMode::Act,
            language: Language::Thai,
            ..Settings::default()
        };
        let command = json!({"dir":"command","type":"start","mode":"act","task":"t","text":"อ่าน A",
            "language":"th","ui":["confirm_picture"]});
        let choose = |s: &Settings, msg: &Value| select(Path::new(""), s, msg, None, false, false);
        let worker = choose(&settings, &command).unwrap();
        assert_eq!(worker.args, ["--native-agent", "--realtime-bar", "--reply-language=th"]);
        assert_eq!(worker.env.len(), 2);
        assert!(native_agent::supports_cloud(&worker));
        assert!(!native_agent::supports_local(&worker));
        assert!(native_agent::follow_up_model(&worker).is_none());
        let mut invalid = worker.clone();
        invalid.args[1] = "--cloud-handoff".into();
        invalid.args.truncate(2);
        assert!(!native_agent::supports_cloud(&invalid));
        invalid = worker.clone();
        invalid.env.push(("VAYUN_API_BASE".into(), "http://localhost".into()));
        assert!(!native_agent::supports_cloud(&invalid));
        invalid = worker.clone();
        invalid.env[1].1 = "another-model".into();
        assert!(!native_agent::supports_cloud(&invalid));
        invalid = worker;
        invalid.args.push("--no-pause-on-input".into());
        assert!(!native_agent::supports_cloud(&invalid));
        for (k, v) in [
            ("language", json!("en")),
            ("mode", json!("guide")),
            ("type", json!("follow_up")),
            ("notes", json!({})),
            ("previous_request", json!("other")),
            ("background", json!(true)),
        ] {
            let mut msg = command.clone();
            msg[k] = v;
            assert!(choose(&settings, &msg).is_none());
        }
        for (pending, fake, live) in [(Some("act"), false, false), (None, true, false), (None, false, true)] {
            assert!(select(Path::new(""), &settings, &command, pending, fake, live).is_none());
        }
        for flag in [
            "private",
            "background",
            "voice",
            "mic",
            "interrupt",
            "approval",
            "early",
            "gemini",
            "chat",
            "demo",
        ] {
            let mut s = settings.clone();
            match flag {
                "private" => s.private_mode = true,
                "background" => s.background_input = true,
                "voice" => s.voice_on = Some(true),
                "mic" => s.mic_on = true,
                "interrupt" => s.pause_on_input = false,
                "approval" => s.voice_approvals = true,
                "early" => s.early_start = true,
                "gemini" => s.task_model = TaskModel::GeminiLive,
                "chat" => s.task_model = TaskModel::Configured,
                _ => s.model = ModelRef::parse("demo/scripted").unwrap(),
            }
            assert!(choose(&s, &command).is_none(), "{flag}");
        }
        for (mode, name) in [(OverlayMode::Guide, "guide"), (OverlayMode::Dry, "dry")] {
            settings.mode = mode;
            assert!(choose(&settings, &command).is_none());
            let mut request = command.clone();
            request["mode"] = json!(name);
            let worker = choose(&settings, &request).unwrap();
            assert_eq!(
                worker.args,
                [
                    "--native-agent",
                    "--realtime-bar",
                    &format!("--hosted-{name}"),
                    "--reply-language=th"
                ]
            );
            assert!(native_agent::supports_cloud(&worker));
        }
        settings.mode = OverlayMode::Act;
        settings.language = Language::Auto;
        assert!(choose(&settings, &command).is_none());
    }
}
