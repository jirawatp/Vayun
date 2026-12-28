//! Accept a fresh typed request only. Core owns the app selection and the
//! language. No recap, notes, background route or MCP request can opt in.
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
        || pending.is_some()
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
    let plain = reply::request(settings.language, command)?;
    if !native_agent::visual_start(&plain) {
        return None;
    }
    reply::bind(private_bar::launch(dir, settings)?, settings.language)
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
