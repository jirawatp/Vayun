//! A request typed in the person's bar can use their saved hosted model, in
//! Act, Guide and Dry. The MCP Handoff route never calls this selector.
use super::{hosted, supported_profile, Invocation, Path, Settings, Value};
use crate::native_agent::reply;

pub(super) fn select(
    dir: &Path,
    settings: &Settings,
    command: &Value,
    pending: Option<&str>,
    fake: bool,
    live: bool,
) -> Option<Invocation> {
    // Words dictated in the WebView are in the bar as text, and the person submits them there. The worker gets no
    // microphone, and its own question comes before they go anywhere.
    let settings = &super::super::foreground_profile(settings.clone(), || live);
    if fake
        || live
        || !settings.pause_on_input
        || settings.voice_approvals
        || !supported_profile(settings)
        || !hosted::chosen(settings)
    {
        return None;
    }
    let mode = hosted::bar_mode(settings, command, pending)?;
    let launch = hosted::worker(dir, settings, "--cloud-bar", mode)?;
    if crate::native_agent::hosted::refused(&launch).is_some() {
        return Some(launch);
    }
    reply::bind(launch, settings.language)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        language::Language,
        model_ref::ModelRef,
        native_agent::{self, hosted::Mode},
        settings::OverlayMode,
    };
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

    const MODES: [(OverlayMode, Mode); 3] = [
        (OverlayMode::Act, Mode::Act),
        (OverlayMode::Guide, Mode::Guide),
        (OverlayMode::Dry, Mode::Dry),
    ];

    #[test]
    fn each_mode_gets_a_worker_that_is_fixed_to_it_and_must_match_the_saved_mode() {
        for (saved, mode) in MODES {
            let mut profile = settings("anthropic/chosen-model");
            profile.mode = saved;
            for (_, asked) in MODES {
                let mut request = start();
                request["mode"] = json!(asked.name());
                let worker = choose(&profile, &request);
                assert_eq!(worker.is_some(), asked == mode);
                if let Some(worker) = worker {
                    assert_eq!(native_agent::hosted::worker(&worker).unwrap().mode, mode);
                    assert_eq!(worker.args.len(), 2 + usize::from(mode != Mode::Act));
                }
            }
            profile.mode = OverlayMode::Background;
            let mut request = start();
            request["mode"] = json!(mode.name());
            assert!(choose(&profile, &request).is_none());
        }
    }

    #[test]
    fn dictated_text_is_a_typed_request_but_no_other_microphone_setting_is() {
        use crate::settings::VoiceSource;
        for (saved, mode) in MODES {
            let typed = Settings {
                mode: saved,
                ..settings("openai/chosen-model")
            };
            let dictated = Settings {
                mic_on: true,
                voice_source: Some(VoiceSource::Dictation),
                ..typed.clone()
            };
            let mut request = start();
            request["mode"] = json!(mode.name());
            let worker = choose(&dictated, &request).unwrap();
            assert_eq!(Some(&worker), choose(&typed, &request).as_ref());
            assert!(!worker.args.iter().any(|arg| arg == "--restricted"));
            // A live voice session has its own route to a task.
            assert!(select(Path::new(""), &dictated, &request, None, false, true).is_none());
            for altered in [
                Settings {
                    voice_source: None,
                    ..dictated.clone()
                },
                Settings {
                    voice_source: Some(VoiceSource::OpenAi),
                    ..dictated.clone()
                },
                Settings {
                    voice_on: Some(true),
                    ..dictated.clone()
                },
                Settings {
                    voice_approvals: true,
                    ..dictated.clone()
                },
                Settings {
                    early_start: true,
                    ..dictated.clone()
                },
                Settings {
                    private_mode: true,
                    ..dictated.clone()
                },
                Settings {
                    background_input: true,
                    ..dictated.clone()
                },
                Settings {
                    pause_on_input: false,
                    ..dictated.clone()
                },
            ] {
                assert!(choose(&altered, &request).is_none());
            }
        }
    }

    #[test]
    fn a_server_of_the_persons_own_is_bound_to_its_saved_address_and_a_bad_one_is_named() {
        let mut profile = settings("custom/test-model");
        for address in [
            "http://127.0.0.1:8123/v1",
            "https://models.example.test/v1",
            "http://models.example.test:8000/v1",
        ] {
            profile.custom_address = Some(address.into());
            let worker = choose(&profile, &start()).unwrap();
            assert_eq!(worker.args, ["--native-agent", "--cloud-bar"]);
            assert_eq!(worker.env.len(), 3);
            assert_eq!(worker.env[2], ("VAYUN_API_BASE".into(), address.into()));
            assert!(native_agent::supports_cloud(&worker) && !native_agent::supports_local(&worker));
            // A page or a client cannot name another address.
            let mut request = start();
            request["VAYUN_API_BASE"] = json!("https://other.example.test/v1");
            assert!(choose(&profile, &request).is_none());
        }
        for address in [
            "http://user@localhost/v1",
            "https://models.example.test/v1?key=a",
            "ftp://models.example.test",
            "http://127.1/v1",
        ] {
            profile.custom_address = Some(address.into());
            let worker = choose(&profile, &start()).unwrap();
            assert!(!native_agent::supports_cloud(&worker) && worker.env.is_empty());
            assert!(native_agent::hosted::refused(&worker).unwrap().contains("address"));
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
                r#"{"dir":"command","type":"set_mode","mode":"background"}"#,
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
        for excluded in ["demo/scripted", "ollama/local", "lmstudio/local"] {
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
        // Notes from Core are checked and stay out of the arguments. A front app without them is unknown.
        let mut noted = request.clone();
        noted["notes"] = json!({"Notes":["private"]});
        noted["front_app"] = json!("Notes");
        assert_eq!(choose(&profile, &noted), choose(&profile, &request));
        noted["notes"] = json!({"Notes":["two\nlines"]});
        assert!(choose(&profile, &noted).is_none());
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
