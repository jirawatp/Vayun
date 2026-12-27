//! Select a worker only for an authenticated MCP run_task at admission.
//! The caller keeps its chosen model. Local and hosted text planning use
//! independent opt-ins until they reach feature parity with the full agent.
use super::{bridge_dir, demo_from_env, Agent, AppHandle, Core, Invocation, Manager, Settings};
use crate::remote::{self, RemoteAction};
use crate::settings::SettingsStore;
use serde_json::Value;
use std::{ffi::OsStr, path::Path};

/// Only one start can wait for the overlay. Retain the original request until
/// its one-time ID is claimed. Nothing supplied by the page can upgrade Dry.
#[derive(Debug)]
pub(super) struct Pending<R> {
    pub reply: R,
    pub generation: u64,
    pub request: RemoteAction,
}

fn matches_start(request: &RemoteAction, command: &Value) -> bool {
    let (kind, text, mode) = match request {
        RemoteAction::RunTask { text, mode } => ("start", text, mode),
        RemoteAction::Begin { text, mode } => ("drive", text, mode),
        _ => return false,
    };
    command["dir"] == "command"
        && command["type"] == kind
        && command["task"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 256)
        && command["mode"].as_str() == Some(mode.as_str())
        && command["text"].as_str() == Some(text.as_str())
        && !has_overrides(command)
}

fn has_overrides(command: &Value) -> bool {
    ["background", "early", "steer"]
        .iter()
        .any(|key| command.get(key).is_some_and(|v| v != false))
}

pub(super) fn claim<R>(
    line: &str,
    asked: Option<&str>,
    waiting: &remote::Waiting<Pending<R>>,
    now: std::time::Instant,
    reject: impl FnOnce(R),
) -> remote::Asker<Pending<R>> {
    let result = remote::asker(line, asked, waiting, now);
    let remote::Asker::Agent(pending) = result else {
        return result;
    };
    let command = serde_json::from_str::<Value>(line).unwrap_or_default();
    if matches_start(&pending.request, &command) {
        remote::Asker::Agent(pending)
    } else {
        reject(pending.reply);
        remote::Asker::Lapsed(stopped(&command))
    }
}

pub(super) fn stopped(command: &Value) -> String {
    serde_json::json!({"dir":"event","type":"stopped","task":command["task"]}).to_string()
}

pub(super) fn current(core: &Core, generation: u64) -> bool {
    let server = core.remote.lock().unwrap();
    server.is_some() && core.bar_inbox.lock().unwrap().generation() == generation
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Routing {
    Legacy,
    Demo,
    Local,
    Cloud,
    LocalAndCloud,
}

fn routing(value: Option<&OsStr>) -> Routing {
    match value {
        None => Routing::Demo,
        Some(v) if v == "1" => Routing::Local,
        _ => Routing::Legacy,
    }
}

fn with_cloud(route: Routing, flag: Option<&OsStr>) -> Routing {
    if flag != Some(OsStr::new("1")) {
        return route;
    }
    match route {
        Routing::Demo => Routing::Cloud,
        Routing::Local => Routing::LocalAndCloud,
        other => other,
    }
}

fn configured() -> Routing {
    if !cfg!(all(windows, feature = "native-drive"))
        || std::env::var_os("VAYUN_NATIVE_AGENT").is_some()
        || std::env::var_os("VAYUN_TASK_POLICY").is_some()
    {
        return Routing::Legacy;
    }
    with_cloud(
        routing(std::env::var_os("VAYUN_NATIVE_HANDOFF").as_deref()),
        std::env::var_os("VAYUN_NATIVE_CLOUD_HANDOFF").as_deref(),
    )
}

fn eligible(settings: &Settings) -> bool {
    settings.mcp_enabled
        && !settings.private_mode
        && !settings.background_input
        && settings.brain().is_none()
        && !settings.early_start
        && !settings.mic_on
        && settings.voice_on != Some(true)
}

pub(super) fn defer_demo(settings: &Settings, fake: bool) -> bool {
    (fake || settings.model.is_demo()) && configured() != Routing::Legacy && eligible(settings)
}

fn select(dir: &Path, settings: &Settings, fake: bool, route: Routing, command: &Value) -> Option<Invocation> {
    if route == Routing::Legacy
        || !eligible(settings)
        || command["type"] != "start"
        || !matches!(command["mode"].as_str(), Some("act" | "dry" | "guide"))
        || has_overrides(command)
    {
        return None;
    }
    let demo = fake || settings.model.is_demo();
    if !demo && (route == Routing::Demo || command["mode"] != "act") {
        return None;
    }
    let mut launch = crate::native_agent::invocation(dir, settings, demo, false);
    if demo {
        // A scripted task never needs the selected provider, address or credentials.
        launch.env.clear();
        return Some(launch);
    }
    if matches!(route, Routing::Local | Routing::LocalAndCloud) && crate::native_agent::supports_local(&launch) {
        return Some(launch);
    }
    if matches!(route, Routing::Cloud | Routing::LocalAndCloud) {
        launch.args.push("--cloud-handoff".into());
        return crate::native_agent::supports_cloud(&launch).then_some(launch);
    }
    None
}

pub(super) fn attach(agent: Agent, app: &AppHandle) -> Agent {
    let route = configured();
    if route == Routing::Legacy {
        return agent;
    }
    let handle = app.clone();
    agent.with_handoff(move |command| {
        let settings = handle.state::<Core>().store.load();
        let dir = bridge_dir(handle.path().resource_dir().ok());
        select(&dir, &settings, demo_from_env(), route, command)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_ref::ModelRef;
    use serde_json::json;

    fn example(model: &str) -> Settings {
        Settings {
            model: ModelRef::parse(model).unwrap(),
            mcp_enabled: true,
            ..Settings::default()
        }
    }

    fn start(mode: &str) -> Value {
        json!({"type":"start", "mode":mode, "task":"sample", "text":"sample"})
    }

    #[test]
    fn local_handoff_cannot_change_the_request_during_overlay_delivery() {
        use crate::remote::{Asker, Waiting};
        use std::time::Instant;
        for drive in [false, true] {
            let text = "sample".to_owned();
            let mode = "dry".to_owned();
            let action = if drive {
                RemoteAction::Begin { text, mode }
            } else {
                RemoteAction::RunTask { text, mode }
            };
            let kind = if drive { "drive" } else { "start" };
            for (key, value) in [
                ("type", json!(if drive { "start" } else { "drive" })),
                ("mode", json!("act")),
                ("text", json!("substitution")),
                ("background", json!(true)),
                ("early", json!(true)),
                ("steer", json!(true)),
                ("mode", json!("dry")),
            ] {
                let held = Waiting::default();
                let now = Instant::now();
                let id = held
                    .hold(
                        Pending {
                            request: action.clone(),
                            reply: (),
                            generation: 7,
                        },
                        now,
                    )
                    .unwrap();
                let mut message = start("dry");
                message["dir"] = json!("command");
                message["type"] = json!(kind);
                message[key] = value;
                let line = message.to_string();
                let mut declined = false;
                let result = claim(&line, Some(&id), &held, now, |()| declined = true);
                assert_eq!(declined, matches!(result, Asker::Lapsed(_)));
                assert_eq!(
                    matches!(result, Asker::Agent(_)),
                    message["mode"] == "dry" && key == "mode",
                    "{key}"
                );
                assert!(!held.current(&id, now));
            }
        }
    }

    #[test]
    fn handoff_demo_is_keyless_and_has_an_independent_rollback() {
        let settings = example("demo/scripted");
        let dir = Path::new("bridge");
        for mode in ["act", "guide", "dry"] {
            let launch = select(dir, &settings, false, routing(None), &start(mode)).unwrap();
            assert!(crate::native_agent::selected(&launch));
            assert!(launch.args.iter().any(|a| a == "--fake"));
            assert!(launch.env.is_empty());
        }
        for value in ["0", "", "unknown"] {
            assert!(select(dir, &settings, false, routing(Some(value.as_ref())), &start("dry")).is_none());
        }
        let launch = select(dir, &example("openrouter/example"), true, Routing::Demo, &start("dry")).unwrap();
        assert!(launch.env.is_empty());
        assert!(launch.args.iter().any(|a| a == "--fake"));
    }

    #[test]
    fn handoff_local_requires_act_opt_in_and_a_supported_loopback_model() {
        let dir = Path::new("bridge");
        let on = routing(Some("1".as_ref()));
        for model in ["ollama/example", "lmstudio/example"] {
            let s = example(model);
            assert!(select(dir, &s, false, Routing::Demo, &start("act")).is_none());
            assert!(select(dir, &s, false, on, &start("dry")).is_none());
            assert!(select(dir, &s, false, on, &start("guide")).is_none());
            let launch = select(dir, &s, false, on, &start("act")).unwrap();
            assert!(launch.env.iter().any(|(k, v)| k == "VAYUN_MODEL" && v == "example"));
            assert!(launch
                .env
                .iter()
                .all(|(k, _)| matches!(k.as_str(), "VAYUN_MODEL" | "VAYUN_PROVIDER")));
        }
        assert!(select(dir, &example("openai/example"), false, on, &start("act")).is_none());
        let mut custom = example("custom/example");
        for base in [
            "https://external.invalid/v1",
            "http://192.0.2.1/v1",
            "http://user@localhost/v1",
        ] {
            custom.custom_address = Some(base.into());
            assert!(select(dir, &custom, false, on, &start("act")).is_none());
        }
        custom.custom_address = Some("http://127.0.0.1:8123/v1".into());
        assert!(select(dir, &custom, false, on, &start("act")).is_some());
    }

    #[test]
    fn cloud_handoff_requires_separate_consent_and_preserves_the_selected_model() {
        let dir = Path::new("bridge");
        let enabled = Some(OsStr::new("1"));
        let cloud = with_cloud(routing(None), enabled);
        let both = with_cloud(Routing::Local, enabled);
        assert!(with_cloud(Routing::Legacy, enabled) == Routing::Legacy);
        assert!(with_cloud(Routing::Demo, Some(OsStr::new("true"))) == Routing::Demo);
        let local = example("ollama/offline-check");
        assert!(select(dir, &local, false, cloud, &start("act")).is_none());
        assert!(select(dir, &local, false, both, &start("act")).is_some());
        for provider in ["openai", "anthropic", "google", "deepseek", "openrouter"] {
            let s = example(&format!("{provider}/offline-check"));
            for route in [Routing::Legacy, Routing::Demo, Routing::Local] {
                assert!(select(dir, &s, false, route, &start("act")).is_none());
            }
            for route in [cloud, both] {
                let launch = select(dir, &s, false, route, &start("act")).unwrap();
                assert_eq!(launch.env, s.model.env());
                assert!(crate::native_agent::supports_cloud(&launch));
                assert!(!crate::native_agent::supports_local(&launch));
                for mode in ["guide", "dry"] {
                    assert!(select(dir, &s, false, route, &start(mode)).is_none());
                }
                let mut private = s.clone();
                private.private_mode = true;
                assert!(select(dir, &private, false, route, &start("act")).is_none());
                let fake = select(dir, &s, true, route, &start("act")).unwrap();
                assert!(!crate::native_agent::supports_cloud(&fake) && fake.env.is_empty());
            }
        }
        let mut custom = example("custom/offline-check");
        custom.custom_address = Some("https://api.openai.com/v1".into());
        assert!(select(dir, &custom, false, both, &start("act")).is_none());
    }

    #[test]
    fn handoff_incompatible_settings_and_commands_stay_on_the_existing_backend() {
        let base = example("demo/scripted");
        let dir = Path::new("bridge");
        for s in [
            Settings {
                mcp_enabled: false,
                ..base.clone()
            },
            Settings {
                private_mode: true,
                ..base.clone()
            },
            Settings {
                background_input: true,
                ..base.clone()
            },
            Settings {
                mic_on: true,
                ..base.clone()
            },
            Settings {
                early_start: true,
                ..base.clone()
            },
            Settings {
                voice_on: Some(true),
                ..base.clone()
            },
            Settings {
                task_model: crate::settings::TaskModel::GeminiLive,
                ..base.clone()
            },
        ] {
            assert!(select(dir, &s, false, Routing::Local, &start("act")).is_none());
        }
        for key in ["background", "early", "steer"] {
            let mut message = start("act");
            message[key] = Value::Bool(true);
            assert!(select(dir, &base, false, Routing::Local, &message).is_none());
        }
        for kind in ["drive", "follow_up", "step", "answer", "set_mode"] {
            let mut message = start("act");
            message["type"] = json!(kind);
            assert!(select(dir, &base, false, Routing::Local, &message).is_none());
        }
    }
}
