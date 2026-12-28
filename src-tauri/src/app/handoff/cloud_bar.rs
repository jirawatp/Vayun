//! A new foreground Act task from the person's bar can use their saved
//! task model. This selector is never called by the MCP Handoff route.
use super::{supported_profile, Invocation, Path, Settings, Value};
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
        || settings.mode != OverlayMode::Act
        || !settings.pause_on_input
        || settings.voice_approvals
        || !supported_profile(settings)
        || !native_agent::visual_start(reply::request(settings.language, command)?.as_ref())
    {
        return None;
    }
    // Build only from the saved provider/model. The transport rejects all
    // other fields and addresses and never falls back to a different key.
    let mut launch = native_agent::invocation(dir, settings, false, false);
    launch.args.push("--cloud-bar".into());
    if !native_agent::supports_cloud(&launch) {
        return None;
    }
    reply::bind(launch, settings.language)
}

#[cfg(all(test, windows, feature = "native-runtime"))]
mod tests {
    use super::*;
    use crate::{language::Language, model_ref::ModelRef};
    use serde_json::json;

    fn settings(name: &str) -> Settings {
        Settings {
            model: ModelRef::parse(name).unwrap(),
            mode: OverlayMode::Act,
            mcp_enabled: false,
            ..Settings::default()
        }
    }

    fn start() -> Value {
        json!({"dir":"command","type":"start","task":"t","mode":"act","text":"inspect A","ui":["confirm_picture"]})
    }

    fn choose(profile: &Settings, request: &Value) -> Option<Invocation> {
        select(Path::new(""), profile, request, None, false, false)
    }

    #[test]
    fn cloud_bar_uses_the_task_model_and_does_not_enable_cloud_handoff() {
        let request = start();
        for provider in ["openai", "anthropic", "deepseek", "google", "openrouter"] {
            let mut profile = settings(&format!("{provider}/chosen-model"));
            let worker = choose(&profile, &request).unwrap();
            assert_eq!(worker.args, ["--native-agent", "--cloud-bar"]);
            assert_eq!(worker.env, profile.model.env());
            assert!(native_agent::follow_up_model(&worker).is_none());
            assert!(!native_agent::supports_local(&worker));
            profile.mcp_enabled = true;
            use super::super::{select as handoff, with_cloud, Routing};
            let dir = Path::new("");
            assert!(handoff(dir, &profile, false, Routing::Local, &request).is_none());
            let experimental = with_cloud(Routing::Local, Some("1".as_ref()));
            let remote = handoff(dir, &profile, false, experimental, &request).unwrap();
            assert_eq!(remote.args, ["--native-agent", "--cloud-handoff"]);
            assert!(reply::bind(remote, Language::Thai).is_none());
        }
    }

    #[test]
    fn cloud_bar_accepts_only_a_matching_language_and_a_fresh_foreground_request() {
        let mut profile = settings("openai/chosen-model");
        let request = start();
        let dir = Path::new("");
        for excluded in ["demo/scripted", "ollama/local", "lmstudio/local", "custom/test"] {
            assert!(choose(&settings(excluded), &request).is_none());
        }
        for altered in [
            Settings {
                private_mode: true,
                ..profile.clone()
            },
            Settings {
                background_input: true,
                ..profile.clone()
            },
            Settings {
                early_start: true,
                ..profile.clone()
            },
            Settings {
                mic_on: true,
                ..profile.clone()
            },
            Settings {
                voice_on: Some(true),
                ..profile.clone()
            },
            Settings {
                voice_approvals: true,
                ..profile.clone()
            },
            Settings {
                pause_on_input: false,
                ..profile.clone()
            },
            Settings {
                mode: OverlayMode::Guide,
                ..profile.clone()
            },
        ] {
            assert!(choose(&altered, &request).is_none());
        }
        for (pending, demo, live) in [(Some("act"), false, false), (None, true, false), (None, false, true)] {
            assert!(select(dir, &profile, &request, pending, demo, live).is_none());
        }
        for field in [
            "previous_request",
            "provider",
            "background",
            "notes",
            "front_app",
            "steer",
        ] {
            let mut altered = request.clone();
            altered[field] = json!(true);
            assert!(choose(&profile, &altered).is_none());
        }
        let mut tagged = request.clone();
        tagged["language"] = json!("th");
        assert!(choose(&profile, &tagged).is_none());
        profile.language = Language::Thai;
        assert!(choose(&profile, &request).is_none());
        let worker = choose(&profile, &tagged).unwrap();
        assert_eq!(worker.args, ["--native-agent", "--cloud-bar", "--reply-language=th"]);
        assert!(native_agent::follow_up_model(&worker).is_none());
    }
}
