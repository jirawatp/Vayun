//! Default local foreground text profiles. An explicit Handoff override,
//! an independent visual opt-in, or another agent retains its prior routing.
use super::*;
use crate::native_agent;
use crate::settings::OverlayMode;

// Both entry points have already checked configured() and default_dry().
// No bridge preloading, keychain lookup or model contact for this profile.
pub(super) fn defer(settings: &Settings, fake: bool, visual_configured: bool) -> bool {
    let mode = match settings.mode {
        OverlayMode::Act => "act",
        OverlayMode::Guide => "guide",
        _ => return false,
    };
    native_bar::default_mode(settings, mode, fake, false, visual_configured)
}

#[cfg(any(test, not(all(windows, feature = "native-runtime"))))]
pub(super) fn default_handoff(var: impl Fn(&str) -> Option<OsString>) -> bool {
    cfg!(all(windows, feature = "native-drive"))
        && [
            "VAYUN_NATIVE_HANDOFF",
            "VAYUN_NATIVE_HANDOFF_VISUAL",
            "VAYUN_NATIVE_HANDOFF_PREVIEW",
            "VAYUN_NATIVE_HANDOFF_BACKGROUND",
        ]
        .iter()
        .all(|key| var(key).is_none())
}

// The pending MCP request owns its mode. The user's bar mode does not
// choose it. Inspect the complete start again in the worker after Core
// removes its local notes and foreground hint. Never copy them into env.
pub(super) fn handoff(
    dir: &Path,
    settings: &Settings,
    command: &Value,
    enabled: bool,
    live: bool,
) -> Option<Invocation> {
    if !enabled
        || live
        || !settings.mcp_enabled
        || !local_profile(settings)
        || !settings.pause_on_input
        || settings.voice_approvals
        || command["dir"] != "command"
        || command["type"] != "start"
        || !matches!(command["mode"].as_str(), Some("act" | "guide"))
        || has_overrides(command)
    {
        return None;
    }
    let mut launch = native_agent::invocation(dir, settings, false, false);
    launch.args.push(native_agent::TEXT_HANDOFF.into());
    native_agent::text_handoff_profile(&launch).then_some(launch)
}

/// Keep such a worker to the app picked for Private mode, or give none.
#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn confine(mut launch: Invocation, app: &str) -> Option<Invocation> {
    launch.args.push(app.to_owned());
    native_agent::text_handoff_profile(&launch).then_some(launch)
}

#[cfg(all(test, windows, feature = "native-drive"))]
mod tests {
    use super::*;
    use crate::model_ref::ModelRef;
    use serde_json::json;

    fn local() -> Settings {
        Settings {
            mcp_enabled: true,
            model: ModelRef::parse("lmstudio/offline-test").unwrap(),
            ..Settings::default()
        }
    }

    #[test]
    fn no_preload_only_for_the_same_silent_foreground_modes() {
        let mut s = local();
        assert!(defer(&s, false, false));
        assert!(!defer(&s, false, true));
        assert!(!defer(&s, true, false));
        s.mode = OverlayMode::Guide;
        assert!(defer(&s, false, true));
        s.mic_on = true;
        assert!(!defer(&s, false, false));
        s.mic_on = false;
        s.mode = OverlayMode::Background;
        assert!(!defer(&s, false, false));
    }

    #[test]
    fn text_handoff_keeps_an_explicit_override_and_never_enables_hosted_or_image_routes() {
        assert!(default_handoff(|_| None));
        for flag in [
            "VAYUN_NATIVE_HANDOFF",
            "VAYUN_NATIVE_HANDOFF_PREVIEW",
            "VAYUN_NATIVE_HANDOFF_VISUAL",
            "VAYUN_NATIVE_HANDOFF_BACKGROUND",
        ] {
            for value in ["0", "1", "other"] {
                assert!(!default_handoff(|key| (key == flag).then(|| value.into())));
            }
        }
        for mode in ["act", "guide"] {
            let request = json!({"dir":"command","type":"start","task":"mcp","mode":mode,
                "text":"Check title","ui":["confirm_picture"],"front_app":"Hidden","notes":{"Hidden":["local"]}});
            let selected = |s: &Settings, q: &Value, enabled, live| handoff(Path::new("absent"), s, q, enabled, live);
            let launch = selected(&local(), &request, true, false).unwrap();
            assert_eq!(launch.args, ["--native-agent", native_agent::TEXT_HANDOFF]);
            assert_eq!(launch.env, local().model.env());
            assert!(selected(&local(), &request, false, false).is_none());
            assert!(selected(&local(), &request, true, true).is_none());
            for profile in [
                Settings {
                    private_mode: true,
                    ..local()
                },
                Settings {
                    mcp_enabled: false,
                    ..local()
                },
                Settings {
                    pause_on_input: false,
                    ..local()
                },
                Settings {
                    voice_approvals: true,
                    ..local()
                },
                Settings {
                    voice_on: Some(true),
                    ..local()
                },
                Settings {
                    mic_on: true,
                    ..local()
                },
                Settings {
                    early_start: true,
                    ..local()
                },
                Settings {
                    background_input: true,
                    ..local()
                },
                Settings {
                    model: ModelRef::parse("openai/hosted").unwrap(),
                    ..local()
                },
                Settings {
                    model: ModelRef::parse("ollama/example-cloud").unwrap(),
                    ..local()
                },
            ] {
                assert!(selected(&profile, &request, true, false).is_none());
            }
            for (key, value) in [
                ("mode", json!("dry")),
                ("type", json!("follow_up")),
                ("background", json!(true)),
                ("steer", json!(true)),
            ] {
                let mut other = request.clone();
                other[key] = value;
                assert!(selected(&local(), &other, true, false).is_none());
            }
        }
    }
}
