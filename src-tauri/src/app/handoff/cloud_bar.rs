//! Foreground Act from the person's bar can use their saved task model.
//! This selector is never called by the MCP Handoff route.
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
        || settings.mode != OverlayMode::Act
        || !settings.pause_on_input
        || settings.voice_approvals
        || !supported_profile(settings)
        || !super::cloud_bar_request(settings, command, pending)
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
    fn cloud_and_realtime_recap_reselect_only_the_saved_typed_foreground_profile() {
        use crate::settings::TaskModel;
        let dir = Path::new("");
        let act = r#"{"dir":"command","type":"set_mode","mode":"act","background":false}"#;
        for realtime in [false, true] {
            let mut profile = settings(if realtime {
                "ollama/local"
            } else {
                "openai/chosen-model"
            });
            if realtime {
                profile.task_model = TaskModel::QwenOmni;
            }
            profile.language = Language::Thai;
            let choose = |profile: &Settings, request: &Value, pending: Option<&str>, live| {
                if realtime {
                    super::super::realtime_bar::select(dir, profile, request, pending, false, live)
                } else {
                    select(dir, profile, request, pending, false, live)
                }
            };
            let mut first = start();
            first["language"] = json!("th");
            let prior = choose(&profile, &first, None, false).unwrap();
            let recap = json!({"dir":"command","type":"follow_up","task":"t","text":"แล้วต่อไปล่ะ",
                "previous_request":"inspect A","previous_summary":"Ready","ui":["confirm_picture"],"language":"th"});
            let valid = |s: &Settings, m: &Value| choose(s, m, Some(act), false);
            assert!(valid(&profile, &recap).is_some_and(|next| next == prior));
            assert!(valid(&profile, &first).is_none());
            assert!(choose(&profile, &recap, None, false).is_none());
            assert!(choose(&profile, &recap, Some(act), true).is_none());
            for pending in [
                "act",
                r#"{"dir":"command","type":"set_mode","mode":"guide"}"#,
                r#"{"dir":"command","type":"set_mode","mode":"act","background":true}"#,
                r#"{"dir":"command","type":"set_mode","mode":"act","steer":false}"#,
            ] {
                assert!(choose(&profile, &recap, Some(pending), false).is_none());
            }
            for (field, value) in [
                ("previous_summary", json!("")),
                ("previous_request", Value::Null),
                ("language", json!("en")),
                ("steer", json!(true)),
                ("background", json!(false)),
                ("notes", json!({})),
                ("mode", json!("act")),
            ] {
                let mut invalid = recap.clone();
                invalid[field] = value;
                assert!(valid(&profile, &invalid).is_none());
            }
            for restricted in [
                Settings {
                    private_mode: true,
                    ..profile.clone()
                },
                Settings {
                    background_input: true,
                    ..profile.clone()
                },
                Settings {
                    voice_approvals: true,
                    ..profile.clone()
                },
                Settings {
                    mic_on: true,
                    ..profile.clone()
                },
            ] {
                assert!(valid(&restricted, &recap).is_none());
            }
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
