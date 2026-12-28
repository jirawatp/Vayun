//! The bar's Background mode is Act with an explicit background flag.
//! Direct control input is a separate Windows preference. Require both,
//! in addition to the runtime opt-ins checked by the overlay dispatcher.
use super::{Invocation, Path, Settings, Value};
use crate::native_agent::{self, reply};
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
        || settings.mode != OverlayMode::Background
        || !settings.background_input
        || !settings.pause_on_input
        || settings.private_mode
        || settings.mic_on
        || settings.voice_on == Some(true)
        || settings.voice_approvals
        || settings.early_start
        || settings.brain().is_some()
        || !matches!(settings.model.provider.as_str(), "ollama" | "lmstudio")
        || command["background"] != true
        || command["type"] != "start"
        || command["mode"] != "act"
    {
        return None;
    }
    // Check every remaining field with the foreground grammar. Preserve
    // the original wire command for the independent worker admission.
    let mut request = command.clone();
    request.as_object_mut()?.remove("background")?;
    let plain = reply::request(settings.language, &request)?;
    if !native_agent::visual_start(&plain) {
        return None;
    }
    let mut launch = native_agent::invocation(dir, settings, false, false);
    if !native_agent::supports_local(&launch) {
        return None;
    }
    launch.args.push("--background-visual".into());
    native_agent::visual_model(&launch)?;
    reply::bind(launch, settings.language)
}

#[cfg(all(test, windows, feature = "native-runtime"))]
mod tests {
    use super::*;
    use crate::{language::Language, model_ref::ModelRef};
    use serde_json::json;

    fn profile() -> Settings {
        Settings {
            model: ModelRef::parse("ollama/offline-check").unwrap(),
            mode: OverlayMode::Background,
            background_input: true,
            mcp_enabled: false,
            ..Settings::default()
        }
    }

    fn start() -> Value {
        json!({
            "dir":"command","type":"start","task":"t","text":"inspect A",
            "mode":"act","background":true,"ui":["confirm_picture"]
        })
    }

    fn choose(settings: &Settings, command: &Value) -> Option<Invocation> {
        select(Path::new(""), settings, command, None, false, false)
    }

    #[test]
    fn background_bar_keeps_the_selected_local_model_language_and_origin() {
        for provider in ["ollama", "lmstudio"] {
            let mut settings = profile();
            settings.model = ModelRef::parse(&format!("{provider}/offline-check")).unwrap();
            let mut command = start();
            let launch = choose(&settings, &command).unwrap();
            assert_eq!(launch.args, ["--native-agent", "--background-visual"]);
            assert_eq!(launch.env, settings.model.env());
            assert!(!native_agent::supports_cloud(&launch));
            assert!(super::super::visual_launch(Path::new(""), &settings, false, Some("1".as_ref())).is_none());
            command["language"] = json!("th");
            assert!(choose(&settings, &command).is_none());
            settings.language = Language::Thai;
            assert!(choose(&settings, &start()).is_none());
            let launch = choose(&settings, &command).unwrap();
            assert_eq!(
                launch.args,
                ["--native-agent", "--background-visual", "--reply-language=th"]
            );
            assert_eq!(native_agent::visual_model(&launch), Some((provider, "offline-check")));
            assert_eq!(command["background"], true);
            command["language"] = json!("en");
            assert!(choose(&settings, &command).is_none());
        }
    }

    #[test]
    fn background_bar_requires_both_settings_and_an_unmodified_typed_start() {
        let command = start();
        let settings = profile();
        for (pending, demo, live) in [(Some("act"), false, false), (None, true, false), (None, false, true)] {
            assert!(select(Path::new(""), &settings, &command, pending, demo, live).is_none());
        }
        for altered in [
            Settings {
                mode: OverlayMode::Act,
                ..profile()
            },
            Settings {
                background_input: false,
                ..profile()
            },
            Settings {
                pause_on_input: false,
                ..profile()
            },
            Settings {
                private_mode: true,
                ..profile()
            },
            Settings {
                early_start: true,
                ..profile()
            },
            Settings {
                mic_on: true,
                ..profile()
            },
            Settings {
                voice_on: Some(true),
                ..profile()
            },
            Settings {
                voice_approvals: true,
                ..profile()
            },
        ] {
            assert!(choose(&altered, &command).is_none());
        }
        for provider in [
            "demo/scripted",
            "custom/test",
            "openai/test",
            "ollama/test:cloud",
            "lmstudio/invalid model",
        ] {
            let altered = Settings {
                model: ModelRef::parse(provider).unwrap(),
                ..profile()
            };
            assert!(choose(&altered, &command).is_none());
        }
        for field in ["background", "task", "mode", "ui", "text"] {
            let mut missing = command.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(choose(&settings, &missing).is_none());
        }
        for (key, value) in [
            ("background", json!(false)),
            ("background", json!("true")),
            ("type", json!("drive")),
            ("type", json!("follow_up")),
            ("mode", json!("guide")),
            ("mode", json!("background")),
            ("ui", json!([])),
            ("remote", json!("request")),
            ("early", json!(true)),
            ("steer", json!(true)),
            ("notes", json!({"A":["private note"]})),
            ("front_app", json!("A")),
            ("previous_request", json!("prior task")),
            ("previous_summary", json!("prior reply")),
            ("policy", json!(true)),
            ("provider", json!("ollama")),
        ] {
            let mut altered = command.clone();
            altered[key] = value;
            assert!(choose(&settings, &altered).is_none(), "{key}");
        }
    }
}
