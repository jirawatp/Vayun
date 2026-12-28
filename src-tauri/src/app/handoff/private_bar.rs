//! Accept a typed request, or one that continues the last task in Act. Core
//! owns the app selection and the language. No background route or MCP request
//! can opt in. The worker takes only the notes of that app.
use super::{Invocation, Path, Settings, Value};
use crate::native_agent::{self, private_bar, reply};
use crate::settings::OverlayMode;

pub(super) fn select(
    dir: &Path,
    settings: &Settings,
    command: &Value,
    pending: Option<&str>,
    fake: bool,
    live: bool,
) -> Option<Invocation> {
    if !cfg!(all(windows, feature = "native-runtime"))
        || fake
        || live
        || settings.mode != OverlayMode::Act
        || !settings.private_mode
        || settings.background_input
        || !settings.pause_on_input
        || settings.mic_on
        || settings.voice_on == Some(true)
        || settings.voice_approvals
        || settings.early_start
        || settings.brain().is_some()
        || !matches!(settings.model.provider.as_str(), "ollama" | "lmstudio")
    {
        return None;
    }
    let stripped;
    let command = if command.get("notes").is_some() {
        native_agent::app_notes::select_local(command).ok()?;
        stripped = native_agent::app_notes::without_notes(command)?;
        &stripped
    } else {
        command
    };
    let plain = reply::request(settings.language, command)?;
    let admitted = match pending {
        None => native_agent::visual_start(&plain),
        // The worker asks before it reuses the last request and answer.
        Some(line) => acts(line) && super::plain_recap(&plain),
    };
    if !admitted {
        return None;
    }
    reply::bind(private_bar::launch(dir, settings)?, settings.language)
}

/// The mode chosen for the next request is Act, in the foreground.
fn acts(line: &str) -> bool {
    crate::mcp_native::parse_json(line.as_bytes()).is_some_and(|mode| {
        mode["dir"] == "command"
            && mode["type"] == "set_mode"
            && mode["mode"] == "act"
            && mode.get("background").is_none_or(|background| background == false)
    })
}

#[cfg(all(test, windows, feature = "native-runtime"))]
mod tests {
    use super::*;
    use crate::{language::Language, model_ref::ModelRef};
    use serde_json::json;

    fn profile() -> Settings {
        Settings {
            model: ModelRef::parse("ollama/offline-check").unwrap(),
            mode: OverlayMode::Act,
            private_mode: true,
            private_app: Some("สมุดจด".into()),
            ..Settings::default()
        }
    }

    fn start() -> Value {
        json!({
            "dir":"command","type":"start","task":"t","text":"inspect Notes",
            "mode":"act","ui":["confirm_picture"]
        })
    }

    fn choose(settings: &Settings, command: &Value) -> Option<Invocation> {
        select(Path::new(""), settings, command, None, false, false)
    }

    #[test]
    fn private_selection_and_language_come_from_saved_settings_only() {
        for provider in ["ollama", "lmstudio"] {
            let mut settings = profile();
            settings.model = ModelRef::parse(&format!("{provider}/offline-check")).unwrap();
            let mut command = start();
            let launch = choose(&settings, &command).unwrap();
            assert_eq!(launch.args, ["--native-agent", "--private-visual", "สมุดจด"]);
            assert_eq!(launch.env, settings.model.env());
            assert!(!native_agent::supports_cloud(&launch));
            assert!(native_agent::follow_up_model(&launch).is_none());
            command["language"] = json!("th");
            assert!(choose(&settings, &command).is_none());
            settings.language = Language::Thai;
            assert!(choose(&settings, &start()).is_none());
            let launch = choose(&settings, &command).unwrap();
            assert_eq!(private_bar::scope(&launch), settings.shared_app());
            assert_eq!(launch.args[3], "--reply-language=th");
            assert_eq!(native_agent::visual_model(&launch), Some((provider, "offline-check")));
        }
    }

    #[test]
    fn a_follow_up_keeps_the_app_and_needs_act_and_both_parts_of_the_last_turn() {
        let settings = profile();
        let follow_up = json!({
            "dir":"command","type":"follow_up","task":"t","text":"and now","ui":["confirm_picture"],
            "previous_request":"inspect Notes","previous_summary":"A list."
        });
        let choose = |command: &Value, pending| select(Path::new(""), &settings, command, pending, false, false);
        let act = r#"{"dir":"command","type":"set_mode","mode":"act"}"#;
        assert_eq!(
            choose(&follow_up, Some(act)).unwrap().args,
            choose(&start(), None).unwrap().args
        );
        for pending in [
            None,
            Some("act"),
            Some(r#"{"dir":"command","type":"set_mode","mode":"guide"}"#),
            Some(r#"{"dir":"command","type":"set_mode","mode":"act","background":true}"#),
            Some(r#"{"dir":"event","type":"set_mode","mode":"act"}"#),
        ] {
            assert!(choose(&follow_up, pending).is_none(), "{pending:?}");
        }
        assert!(choose(&start(), Some(act)).is_none());
        for key in ["previous_request", "previous_summary", "ui"] {
            let mut altered = follow_up.clone();
            altered.as_object_mut().unwrap().remove(key);
            assert!(choose(&altered, Some(act)).is_none(), "{key}");
        }
        for (key, value) in [("notes", json!({})), ("steer", json!(true)), ("app", json!("Mail"))] {
            let mut altered = follow_up.clone();
            altered[key] = value;
            assert!(choose(&altered, Some(act)).is_none(), "{key}");
        }
    }

    #[test]
    fn reject_other_origins_modes_and_history_before_creating_the_worker() {
        let settings = profile();
        let command = start();
        for (pending, demo, live) in [(Some("act"), false, false), (None, true, false), (None, false, true)] {
            assert!(select(Path::new(""), &settings, &command, pending, demo, live).is_none());
        }
        for (key, value) in [
            ("type", json!("follow_up")),
            ("mode", json!("dry")),
            ("app", json!("Notes")),
            ("background", json!(true)),
            ("steer", json!(true)),
            ("notes", json!({})),
            ("previous_request", json!("old")),
            ("previous_summary", json!("old")),
        ] {
            let mut altered = start();
            altered[key] = value;
            assert!(choose(&settings, &altered).is_none());
        }
        let reject = |change: fn(&mut Settings)| {
            let mut altered = profile();
            change(&mut altered);
            assert!(choose(&altered, &command).is_none());
        };
        reject(|s| s.mode = OverlayMode::Background);
        reject(|s| s.private_mode = false);
        reject(|s| s.private_app = None);
        reject(|s| s.private_app = Some("--fake".into()));
        reject(|s| s.background_input = true);
        reject(|s| s.pause_on_input = false);
        reject(|s| s.early_start = true);
        reject(|s| s.mic_on = true);
        reject(|s| s.voice_on = Some(true));
        reject(|s| s.voice_approvals = true);
        reject(|s| s.model = ModelRef::parse("ollama/example-cloud").unwrap());
        reject(|s| s.model = ModelRef::parse("openai/example").unwrap());
    }
}
