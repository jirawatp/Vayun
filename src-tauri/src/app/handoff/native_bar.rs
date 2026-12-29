//! Local text-only Act and Guide for the Windows bar.
//! The screen-aware worker remains a separate, explicit selection.
use super::*;
use crate::native_agent::{self, reply};
use crate::settings::OverlayMode;

// The caller checks the task policy, agent and preview switches. Match the
// saved profile before deferring startup, then recheck it at admission.
// select still validates the actual request, including notes and language.
pub(super) fn default_mode(settings: &Settings, mode: &str, fake: bool, live: bool, visual_configured: bool) -> bool {
    let flag = match (settings.mode, mode) {
        (OverlayMode::Act, "act") if !visual_configured => "--local-act",
        (OverlayMode::Guide, "guide") => "--local-preview",
        _ => return false,
    };
    if !cfg!(all(windows, feature = "native-drive"))
        || fake
        || live
        || !settings.pause_on_input
        || settings.voice_approvals
        || !local_profile(settings)
        || crate::providers::find(&settings.model.provider).is_none_or(|p| p.key_variable.is_some())
    {
        return false;
    }
    // Check the same model spelling and loopback endpoint as the worker.
    // No credentials, address overrides, provider probe or filesystem access.
    let mut launch = native_agent::invocation(Path::new(""), settings, false, false);
    launch.args.push(flag.into());
    native_agent::follow_up_model(&launch).is_some()
}

pub(super) fn select(
    dir: &Path,
    mut settings: Settings,
    command: &Value,
    pending: Option<&str>,
    mode: &str,
    fake: bool,
    live: bool,
) -> Option<Invocation> {
    if fake
        || live
        || !settings.pause_on_input
        || settings.voice_approvals
        || !matches!(mode, "act" | "guide")
        || requested_mode(command, pending).as_deref() != Some(mode)
    {
        return None;
    }
    if settings.mic_on {
        settings = if mode == "act" {
            dictated_act_profile(settings, live)?
        } else {
            if settings.mode != OverlayMode::Guide || !super::super::local_dictation(&settings) {
                return None;
            }
            super::super::foreground_profile(settings, || false)
        };
    }
    if !local_profile(&settings) {
        return None;
    }
    if mode == "guide" {
        return bar_selection(
            settings,
            command,
            pending,
            BarOptions {
                dry: false,
                preview: Some(OsStr::new("1")),
                visual: None,
                live,
                fake,
            },
            || Some(dir.to_owned()),
        );
    }
    let selected = std::mem::take(&mut settings.language);
    let stripped;
    let command = if command.get("notes").is_some() {
        if !cfg!(windows) {
            return None;
        }
        native_agent::app_notes::select_local(command).ok()?;
        stripped = native_agent::app_notes::without_notes(command)?;
        &stripped
    } else {
        command
    };
    let plain = reply::request(selected, command)?;
    if !(if pending.is_some() {
        plain_recap(&plain)
    } else {
        native_agent::visual_start(&plain)
    }) {
        return None;
    }
    let mut launch = native_agent::invocation(dir, &settings, false, false);
    if !native_agent::supports_local(&launch) {
        return None;
    }
    launch.args.push("--local-act".into());
    native_agent::follow_up_model(&launch)?;
    reply::bind(launch, selected)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    fn local() -> Settings {
        Settings {
            model: crate::model_ref::ModelRef::parse("ollama/offline-check").unwrap(),
            mode: OverlayMode::Act,
            ..Settings::default()
        }
    }

    fn start(mode: &str) -> Value {
        json!({"dir":"command","type":"start","mode":mode,"task":"bar-check","text":"sample","ui":["confirm_picture"]})
    }

    fn choose(settings: Settings, request: &Value) -> Option<Invocation> {
        select(
            Path::new(""),
            settings,
            request,
            None,
            request["mode"].as_str()?,
            false,
            false,
        )
    }

    #[cfg(feature = "native-drive")]
    #[test]
    fn defaults_require_exact_saved_foreground_mode_and_a_quiet_loopback_model() {
        use crate::settings::TaskModel;
        for (saved, mode, flag) in [
            (OverlayMode::Act, "act", "--local-act"),
            (OverlayMode::Guide, "guide", "--local-preview"),
        ] {
            let profile = Settings { mode: saved, ..local() };
            let eligible = |s: &Settings| default_mode(s, mode, false, false, false);
            for name in ["ollama/offline-check", "lmstudio/offline-check"] {
                let settings = Settings {
                    model: crate::model_ref::ModelRef::parse(name).unwrap(),
                    ..profile.clone()
                };
                assert!(eligible(&settings));
                let env = settings.model.env();
                let launch = choose(settings, &start(mode)).unwrap();
                assert!(launch.program.as_os_str().is_empty());
                assert_eq!(launch.env, env);
                assert_eq!(launch.args, ["--native-agent", flag]);
            }
            assert_eq!(
                default_mode(&profile, mode, false, false, true),
                saved == OverlayMode::Guide
            );
            assert!(!default_mode(&profile, mode, true, false, false));
            assert!(!default_mode(&profile, mode, false, true, false));
            for requested in ["act", "guide", "dry", "background", "", "ACT"] {
                assert_eq!(
                    default_mode(&profile, requested, false, false, false),
                    requested == mode
                );
            }
            let changes: [fn(&mut Settings); 11] = [
                |s| s.mode = OverlayMode::Dry,
                |s| s.mode = OverlayMode::Background,
                |s| s.mic_on = true,
                |s| s.voice_on = Some(true),
                |s| s.voice_approvals = true,
                |s| s.early_start = true,
                |s| s.private_mode = true,
                |s| s.background_input = true,
                |s| s.pause_on_input = false,
                |s| s.task_model = TaskModel::QwenOmni,
                |s| s.task_model = TaskModel::GeminiLive,
            ];
            for change in changes {
                let mut excluded = profile.clone();
                change(&mut excluded);
                assert!(!eligible(&excluded));
            }
            for name in [
                "openai/example",
                "custom/example",
                "ollama/example:ClOuD",
                "lmstudio/bad model",
            ] {
                let settings = Settings {
                    model: crate::model_ref::ModelRef::parse(name).unwrap(),
                    custom_address: Some("http://127.0.0.1:8123/v1".into()),
                    ..profile.clone()
                };
                assert!(!eligible(&settings));
            }
        }
    }

    #[cfg(feature = "native-drive")]
    #[test]
    fn local_defaults_validate_language_and_notes_separately_without_passing_them_as_model_settings() {
        for (saved, mode, flag) in [
            (OverlayMode::Act, "act", "--local-act"),
            (OverlayMode::Guide, "guide", "--local-preview"),
        ] {
            let profile = Settings {
                mode: saved,
                language: crate::language::Language::Thai,
                ..local()
            };
            assert!(default_mode(&profile, mode, false, false, false));
            let mut request = start(mode);
            request["text"] = json!("Inspect Notes");
            assert!(choose(profile.clone(), &request).is_none());
            request["language"] = json!("th");
            let launch = choose(profile.clone(), &request).unwrap();
            assert_eq!(launch.args, ["--native-agent", flag, "--reply-language=th"]);
            assert_eq!(launch.env, profile.model.env());
            request["notes"] = json!({"Notes":["Use the outline view"]});
            assert!(choose(profile.clone(), &request).as_ref() == Some(&launch));
            request["language"] = json!("en");
            assert!(choose(profile.clone(), &request).is_none());
            request["language"] = json!("th");
            request["notes"] = json!({"Notes":"unexpected"});
            assert!(choose(profile, &request).is_none());
        }
    }

    #[test]
    fn text_act_admits_only_the_local_bar_and_guide_stays_a_preview() {
        let request = start("act");
        let launch = choose(local(), &request).unwrap();
        assert_eq!(launch.args, ["--native-agent", "--local-act"]);
        assert_eq!(
            choose(local(), &start("guide")).unwrap().args,
            ["--native-agent", "--local-preview"]
        );
        for settings in [
            Settings {
                private_mode: true,
                ..local()
            },
            Settings {
                background_input: true,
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
                model: crate::model_ref::ModelRef::parse("openai/example").unwrap(),
                ..local()
            },
        ] {
            assert!(choose(settings, &request).is_none());
        }
        for key in ["background", "private", "provider", "previous_request", "language"] {
            let mut altered = request.clone();
            altered[key] = json!(true);
            assert!(choose(local(), &altered).is_none());
        }
        assert!(select(Path::new(""), local(), &request, None, "act", false, true).is_none());
        let pending = r#"{"dir":"command","type":"set_mode","mode":"act"}"#;
        let follow = json!({"dir":"command","type":"follow_up","task":"bar-check","text":"continue",
            "ui":["confirm_picture"],"previous_request":"sample","previous_summary":"reviewed"});
        assert!(choose(local(), &follow).is_none());
        assert!(select(Path::new(""), local(), &follow, Some(pending), "act", false, false).is_some());
    }

    #[test]
    fn text_act_requires_fresh_consent_before_any_access() {
        let (tx, rx) = std::sync::mpsc::channel::<Value>();
        let agent = Agent::new(
            || panic!("unexpected process"),
            std::sync::Arc::new(move |line| tx.send(serde_json::from_str(&line).unwrap()).unwrap()),
        )
        .with_capture_source(std::sync::Arc::new(|_, _| panic!("unexpected capture")))
        .with_overlay(|request, _| choose(local(), request));
        let next = || rx.recv_timeout(Duration::from_secs(3)).unwrap();
        agent.send(&start("act").to_string());
        assert_eq!(next()["type"], "thinking");
        assert_eq!(next()["type"], "task_model");
        let event = next();
        assert_eq!(event["type"], "confirm");
        assert!(event.to_string().contains("short window captions"));
        agent.send(r#"{"dir":"command","type":"stop","task":"bar-check"}"#);
        assert_eq!(next()["type"], "stopped");
        assert!(!agent.is_busy());
    }
}
