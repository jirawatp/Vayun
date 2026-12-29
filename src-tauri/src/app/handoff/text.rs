//! Another agent's Act or Guide for a local model that works from text.
use super::*;
use crate::native_agent;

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
pub(super) fn confine(mut launch: Invocation, app: &str) -> Option<Invocation> {
    launch.args.push(app.to_owned());
    native_agent::text_handoff_profile(&launch).then_some(launch)
}

#[cfg(test)]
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
    fn text_handoff_never_enables_hosted_or_image_routes() {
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
