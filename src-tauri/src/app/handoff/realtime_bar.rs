//! Only an explicit choice of Qwen Omni or Streaming as the task model can start these workers: one for the bar, and
//! one for a task that another agent hands over.
//! Never borrow a saved chat, voice or decision-model credential.
use super::{Invocation, Path, Settings, Value};
use crate::brain::Brain;
use crate::native_agent::{
    self,
    hosted::{brain_model, Mode, REALTIME_HANDOFF},
    reply,
};

pub(super) fn select(
    dir: &Path,
    settings: &Settings,
    command: &Value,
    pending: Option<&str>,
    fake: bool,
    live: bool,
) -> Option<Invocation> {
    // None in Private mode.
    let brain = settings.brain()?;
    if fake
        || live
        || settings.model.is_demo()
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
    let launch = reply::bind(worker(dir, brain, "--realtime-bar", mode), settings.language)?;
    native_agent::supports_cloud(&launch).then_some(launch)
}

/// The worker finds the key itself. No other setting goes along.
fn worker(dir: &Path, brain: Brain, marker: &str, mode: Mode) -> Invocation {
    let mut launch = Invocation {
        program: Default::default(),
        cwd: dir.to_owned(),
        args: vec!["--native-agent".into(), marker.into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), brain.id().into()),
            ("VAYUN_MODEL".into(), brain_model(brain).into()),
        ],
    };
    launch.args.extend(mode.flag().map(str::to_owned));
    launch
}

/// An approved MCP request, in its own mode. As for a chat model it names no model and no key, and the bar's language
/// is not its own.
pub(super) fn handoff(dir: &Path, settings: &Settings, command: &Value) -> Option<Invocation> {
    let brain = settings.brain()?;
    if settings.model.is_demo()
        || !settings.mcp_enabled
        || command["dir"] != "command"
        || command["type"] != "start"
        || super::has_overrides(command)
    {
        return None;
    }
    let launch = worker(dir, brain, REALTIME_HANDOFF, Mode::parse(command["mode"].as_str()?)?);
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

    #[test]
    fn streaming_runs_a_typed_request_and_no_mcp_task_or_private_one() {
        let mut settings = Settings {
            task_model: TaskModel::GeminiLive,
            model: ModelRef::parse("openai/chosen").unwrap(),
            ..Settings::default()
        };
        let choose = |s: &Settings, msg: &Value| select(Path::new(""), s, msg, None, false, false);
        for (mode, name, flags) in [
            (OverlayMode::Act, "act", &["--native-agent", "--realtime-bar"][..]),
            (
                OverlayMode::Guide,
                "guide",
                &["--native-agent", "--realtime-bar", "--hosted-guide"],
            ),
            (
                OverlayMode::Dry,
                "dry",
                &["--native-agent", "--realtime-bar", "--hosted-dry"],
            ),
        ] {
            settings.mode = mode;
            let command = json!({"dir":"command","type":"start","mode":name,"task":"t","text":"Check A",
                "ui":["confirm_picture"]});
            let worker = choose(&settings, &command).unwrap();
            assert_eq!(worker.args, flags);
            // The configured chat model and its key have no part in it.
            assert_eq!(
                worker.env,
                [
                    ("VAYUN_PROVIDER".to_owned(), "gemini-live".to_owned()),
                    ("VAYUN_MODEL".to_owned(), "gemini-4-live".to_owned())
                ]
            );
            assert!(native_agent::supports_cloud(&worker));
            for change in [
                (|s| s.private_mode = true) as fn(&mut Settings),
                |s| s.voice_on = Some(true),
                |s| s.early_start = true,
                |s| s.background_input = true,
            ] {
                let mut other = settings.clone();
                change(&mut other);
                assert!(choose(&other, &command).is_none());
            }
        }
    }
}
