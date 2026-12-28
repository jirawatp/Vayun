//! The bar's Background mode is Act with an explicit background flag.
//! Direct control input is a separate Windows preference. The caller sets
//! both once one of them asks for this worker.
use super::{Invocation, Path, Settings, Value};
use crate::native_agent::{self, background_drive, reply};
use crate::settings::OverlayMode;

// Separate local opt-in. The MCP editor flag is deliberately not read
// here and a request cannot provide a profile or elevate its capabilities.
fn bar_flag(
    gestures: Option<&std::ffi::OsStr>,
    editor: Option<&std::ffi::OsStr>,
    multi: Option<&std::ffi::OsStr>,
) -> &'static str {
    let on = Some(std::ffi::OsStr::new("1"));
    if gestures != on {
        background_drive::BAR
    } else if editor != on {
        background_drive::GESTURE_BAR
    } else if multi == on {
        background_drive::MULTI_EDITOR_BAR
    } else {
        background_drive::EDITOR_BAR
    }
}

/// Gestures and up to three edits, each with a question of its own. The
/// launcher can take one part out with a value other than 1.
pub(super) fn profile(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> &'static str {
    let on = |name: &str| var(name).is_none_or(|value| value == "1");
    bar_flag(
        on("VAYUN_NATIVE_BACKGROUND_GESTURES").then_some("1".as_ref()),
        on("VAYUN_NATIVE_BACKGROUND_BAR_EDITOR").then_some("1".as_ref()),
        on("VAYUN_BACKGROUND_MULTI_EDIT").then_some("1".as_ref()),
    )
}

/// The mode chosen for the next request is Act, here or in the background.
fn acts(line: &str) -> bool {
    crate::mcp_native::parse_json(line.as_bytes()).is_some_and(|mode| {
        mode["dir"] == "command"
            && mode["type"] == "set_mode"
            && mode["mode"] == "act"
            && mode.get("background").is_none_or(Value::is_boolean)
    })
}

pub(super) fn select_with(
    dir: &Path,
    settings: &Settings,
    command: &Value,
    pending: Option<&str>,
    fake: bool,
    live: bool,
    flag: &'static str,
) -> Option<Invocation> {
    if !cfg!(all(windows, feature = "native-runtime"))
        || fake
        || live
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
    {
        return None;
    }
    // Check every remaining field with the foreground grammar. Preserve
    // the original wire command for the independent worker admission.
    let admitted = match pending {
        None => {
            let mut request = command.clone();
            request["type"] == "start"
                && request.as_object_mut()?.remove("background")? == true
                && native_agent::visual_start(&*reply::request(settings.language, &request)?)
        }
        // The worker asks before it reuses the last request and answer.
        Some(line) => acts(line) && super::plain_recap(&*reply::request(settings.language, command)?),
    };
    if !admitted {
        return None;
    }
    let mut launch = native_agent::invocation(dir, settings, false, false);
    if !native_agent::supports_local(&launch) {
        return None;
    }
    launch.args.push(flag.into());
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
        select_with(
            Path::new(""),
            settings,
            command,
            None,
            false,
            false,
            bar_flag(None, None, None),
        )
    }

    #[test]
    fn editor_is_a_separate_opt_in_on_the_local_bar() {
        use std::ffi::OsStr;
        let on = Some(OsStr::new("1"));
        for bad in [
            None,
            Some(OsStr::new("0")),
            Some(OsStr::new("true")),
            Some(OsStr::new("1 ")),
        ] {
            assert_eq!(bar_flag(bad, on, None), background_drive::BAR);
            assert_eq!(bar_flag(on, bad, None), background_drive::GESTURE_BAR);
            assert_eq!(bar_flag(bad, on, on), background_drive::BAR);
            assert_eq!(bar_flag(on, bad, on), background_drive::GESTURE_BAR);
            assert_eq!(bar_flag(on, on, bad), background_drive::EDITOR_BAR);
        }
        let flag = bar_flag(on, on, None);
        assert_eq!(flag, background_drive::EDITOR_BAR);
        let choose = |settings: &Settings, request: &Value| {
            select_with(Path::new(""), settings, request, None, false, false, flag)
        };
        let settings = profile();
        let launch = choose(&settings, &start()).unwrap();
        assert_eq!(launch.args, ["--native-agent", "--background-visual-editor"]);
        assert!(background_drive::bar(&launch));
        assert!(!background_drive::requested(&launch));
        assert!(native_agent::follow_up_model(&launch).is_none());
        assert!(!native_agent::supports_cloud(&launch));
        for key in [
            "editor",
            "multi_edit",
            "gestures",
            "args",
            "api_key",
            "local_preview",
            "steer",
        ] {
            let mut forged = start();
            forged[key] = json!(true);
            assert!(choose(&settings, &forged).is_none());
        }
        for change in [
            Settings {
                pause_on_input: false,
                ..profile()
            },
            Settings {
                private_mode: true,
                ..profile()
            },
            Settings {
                background_input: false,
                ..profile()
            },
            Settings {
                mic_on: true,
                ..profile()
            },
            Settings {
                voice_approvals: true,
                ..profile()
            },
        ] {
            assert!(choose(&change, &start()).is_none());
        }
    }

    #[test]
    fn multiple_edits_still_require_the_direct_bar_profile_and_a_fresh_typed_request() {
        let on = Some(std::ffi::OsStr::new("1"));
        let flag = bar_flag(on, on, on);
        assert_eq!(flag, background_drive::MULTI_EDITOR_BAR);
        let mut settings = profile();
        settings.language = Language::Thai;
        let mut request = start();
        request["language"] = json!("th");
        let choose = |s: &Settings, msg: &Value| select_with(Path::new(""), s, msg, None, false, false, flag);
        let launch = choose(&settings, &request).unwrap();
        assert_eq!(
            launch.args,
            [
                "--native-agent",
                "--background-visual-multi-editor",
                "--reply-language=th"
            ]
        );
        assert!(background_drive::bar(&launch) && !background_drive::handoff(&launch));
        assert!(native_agent::follow_up_model(&launch).is_none());
        assert!(!native_agent::supports_cloud(&launch));
        for key in ["multi_edit", "args", "previous_request", "steer", "api_key"] {
            let mut forged = request.clone();
            forged[key] = json!(true);
            assert!(choose(&settings, &forged).is_none());
        }
        settings.pause_on_input = false;
        assert!(choose(&settings, &request).is_none());
    }

    #[test]
    fn background_gestures_require_the_explicit_setting_and_valid_direct_request() {
        let select = |s: &Settings, request: &Value, flag: &str| {
            select_with(
                Path::new(""),
                s,
                request,
                None,
                false,
                false,
                bar_flag(Some(flag.as_ref()), None, None),
            )
        };
        let mut settings = profile();
        for flag in ["", "0", "true", " 1"] {
            let launch = select(&settings, &start(), flag).unwrap();
            assert_eq!(launch.args, ["--native-agent", "--background-visual"]);
        }
        let mut request = start();
        settings.language = Language::Thai;
        request["language"] = json!("th");
        let launch = select(&settings, &request, "1").unwrap();
        assert_eq!(
            launch.args,
            ["--native-agent", "--background-visual-gestures", "--reply-language=th"]
        );
        assert!(background_drive::bar(&launch));
        assert!(native_agent::follow_up_model(&launch).is_none());
        for (key, value) in [
            ("background", json!(false)),
            ("gestures", json!(true)),
            ("type", json!("drive")),
            ("notes", json!({})),
        ] {
            let mut invalid = request.clone();
            invalid[key] = value;
            assert!(select(&settings, &invalid, "1").is_none());
        }
        settings.pause_on_input = false;
        assert!(select(&settings, &request, "1").is_none());
        settings.pause_on_input = true;
        settings.private_mode = true;
        assert!(select(&settings, &request, "1").is_none());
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
            let flag = background_drive::BAR;
            assert!(select_with(Path::new(""), &settings, &command, pending, demo, live, flag).is_none());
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
