//! macOS and Linux: how the Python bridge is started, and when it starts before
//! the first command.
use super::{demo_from_env, key_lookup, Agent, Core};
use crate::agent::bridge_dir;
use crate::backend::Invocation;
use crate::keys::{self, key_variable, SystemVault};
use crate::login_env;
use crate::providers::required_variable;
use crate::settings::{Settings, SettingsStore};
use crate::voice_setup;
use std::path::Path;
use tauri::{AppHandle, Manager};

/// In MCP mode the Rust server can answer discovery and status on its own.
/// Speech and explicit preloading still need the bridge before the first task.
fn defer_bridge(settings: &Settings, env_fake: bool) -> bool {
    !settings.early_start
        && settings.mcp_enabled
        && !env_fake
        && !settings.model.is_demo()
        && settings.brain().is_none()
        && !settings.mic_on
        && settings.voice_on != Some(true)
}

/// How to start the bridge for `settings`, before any key is added. Choosing the Demo model
/// starts the scripted agent (`--fake`), as `scripts/start.sh --demo` does: no model, no
/// network and no clicks, so no key is looked up for it.
fn invocation_for(settings: &Settings, dir: &Path, env_fake: bool) -> Invocation {
    let fake = env_fake || settings.model.is_demo();
    let mut invocation = Invocation::bridge(dir, fake);
    invocation.env.extend(settings.model.env());
    if !settings.confirm_risky {
        invocation.args.push("--no-confirm".into());
    }
    if settings.confirm_all {
        invocation.args.push("--confirm-all".into());
    }
    if let Some(app) = settings.shared_app() {
        invocation.args.extend(["--private-app".into(), app.into()]);
    }
    let pause = if settings.pause_on_input { "1" } else { "0" };
    invocation.env.push(("VAYUN_PAUSE_ON_INPUT".into(), pause.into()));
    let early = if settings.early_start { "1" } else { "0" };
    invocation.env.push(("VAYUN_EARLY_START".into(), early.into()));
    invocation.env.push(crate::brain::choice_env(settings));
    // Drive has its own desktop connection. Load the built-in agent on demand for
    // MCP starts, except when a voice session needs its short first response.
    let defer = defer_bridge(settings, env_fake);
    invocation.env.push(("VAYUN_DEFER_AGENT".into(), if defer { "1" } else { "0" }.into()));
    invocation.env.push(("PYTHONUNBUFFERED".into(), "1".into()));
    invocation
}

/// How to start the bridge now, with the keys of the saved models.
pub(super) fn invocation(app: &AppHandle) -> Invocation {
    let settings = app.state::<Core>().store.load();
    let dir = bridge_dir(app.path().resource_dir().ok());
    if std::env::var("VAYUN_NATIVE_AGENT").as_deref() == Ok("1") {
        return crate::native_agent::invocation(
            &dir,
            &settings,
            demo_from_env(),
            std::env::var_os("VAYUN_TASK_POLICY").is_some(),
        );
    }
    let mut invocation = invocation_for(&settings, &dir, demo_from_env());
    invocation.env.push(("VAYUN_BAR".into(), "1".into()));
    if invocation.args.iter().any(|arg| arg == "--fake") || std::env::var_os("VAYUN_TASK_POLICY").is_some() {
        return invocation;
    }
    let task_key = key_variable(&settings.model.provider);
    // A separate voice provider only needs a Keychain lookup on an explicit preview launch.
    let preview = std::env::var("VAYUN_GPT_LIVE").as_deref() == Ok("1") && task_key != Some("OPENAI_API_KEY");
    for name in task_key.into_iter().chain(preview.then_some("OPENAI_API_KEY")) {
        if let Some(value) = keys::find_key(name, &login_env::lookup, &SystemVault) {
            invocation.env.push((name.into(), value));
        }
    }
    invocation.env.extend(settings.address_env(&login_env::lookup));
    invocation.env.extend(crate::brain::credentials(&settings, &key_lookup(&login_env::lookup, &SystemVault)));
    invocation.env.extend(voice_setup::credentials(&settings, &login_env::lookup, &SystemVault));
    invocation
}

/// Prepare a bridge off the main thread when the current mode needs a warm start.
/// If a task is active, Agent::restart postpones bridge replacement until the next task.
pub(super) fn start(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let core = app.state::<Core>();
        let settings = core.store.load();
        prepare(&core.agent, &settings, demo_from_env());
    });
}

fn prepare(agent: &Agent, settings: &Settings, env_fake: bool) {
    // Check before Agent::start constructs an invocation and looks up credentials.
    // Agent::send reads current settings and starts the bridge on first use.
    if !defer_bridge(settings, env_fake) {
        agent.start(|invocation| has_what_it_needs(settings, invocation));
    }
}

/// Whether the bridge gets the key, or the server's address, its agent needs. One started without it would keep
/// failing after the key can be read, such as once the keychain is unlocked.
fn has_what_it_needs(settings: &Settings, invocation: &Invocation) -> bool {
    let given = |needed: &str| invocation.env.iter().any(|(name, _)| name == needed);
    match settings.brain() {
        _ if settings.model.is_demo() => true,
        Some(brain) => brain.needs().iter().all(|needed| given(needed)),
        None => required_variable(&settings.model.provider).is_none_or(given),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn configured_model() -> Settings {
        Settings {
            model: crate::model_ref::ModelRef::parse("openrouter/example").unwrap(),
            ..Settings::default()
        }
    }

    #[test]
    fn first_launch_starts_the_bridge_with_fake_and_no_key_variable() {
        let settings = Settings::default();
        let invocation = invocation_for(&settings, Path::new("/bridge"), false);
        assert!(invocation.args.iter().any(|arg| arg == "--fake"), "{:?}", invocation.args);
        assert!(invocation
            .env
            .contains(&("VAYUN_PROVIDER".to_string(), "demo".to_string())));
        assert_eq!(key_variable(&settings.model.provider), None);
    }

    #[test]
    fn the_bridge_is_not_told_at_launch_whether_to_work_in_the_background() {
        // Each task says so with its mode (the overlay's Background mode), not the bridge's environment.
        let saved = Settings { background_input: true, ..configured_model() };
        for settings in [Settings::default(), saved] {
            let invocation = invocation_for(&settings, Path::new("/bridge"), false);
            for unset in ["VAYUN_WORK_IN_BACKGROUND", "VAYUN_BACKGROUND_INPUT"] {
                assert!(!invocation.env.iter().any(|(name, _)| name == unset));
            }
        }
    }

    #[test]
    fn a_spoken_task_starts_early_only_when_settings_turn_it_on() {
        let early = |settings: &Settings| {
            invocation_for(settings, Path::new("/bridge"), false)
                .env
                .into_iter()
                .filter(|(name, _)| name == "VAYUN_EARLY_START")
                .map(|(_, value)| value)
                .collect::<Vec<_>>()
        };
        // Always set, so a value the app was started with never overrides the switch.
        assert_eq!(early(&Settings::default()), ["0"]);
        let picked: Settings = serde_json::from_str(r#"{"earlyStart":true}"#).unwrap();
        assert_eq!(early(&picked), ["1"]);
    }

    #[test]
    fn a_bridge_is_started_early_only_with_the_key_its_agent_needs() {
        use crate::settings::TaskModel;
        let ready = |settings: &Settings, key: Option<&str>| {
            let mut invocation = invocation_for(settings, Path::new("/bridge"), false);
            invocation
                .env
                .extend(key.map(|name| (name.to_string(), "test-key".to_string())));
            has_what_it_needs(settings, &invocation)
        };
        let openrouter = configured_model();
        assert!(ready(&openrouter, Some("OPENROUTER_API_KEY")));
        assert!(!ready(&openrouter, None));
        assert!(!ready(&openrouter, Some("OPENAI_API_KEY")));
        let local: Settings = serde_json::from_str(r#"{"model":{"provider":"ollama","model":"qwen"}}"#).unwrap();
        assert!(ready(&local, None));
        // A server of the person's own needs its address; its key is optional.
        let custom: Settings = serde_json::from_str(r#"{"model":{"provider":"custom","model":"m"}}"#).unwrap();
        assert!(ready(&custom, Some("VAYUN_API_BASE")));
        assert!(!ready(&custom, Some("VAYUN_API_KEY")));
        // A brain replaces the configured provider: its own key counts, and the configured model's does not.
        let streaming = Settings { task_model: TaskModel::GeminiLive, ..configured_model() };
        assert!(ready(&streaming, Some("GEMINI_API_KEY")));
        assert!(!ready(&streaming, Some("OPENROUTER_API_KEY")));
        assert!(!ready(&Settings { task_model: TaskModel::QwenOmni, ..configured_model() }, Some("DASHSCOPE_API_KEY")));
        assert!(ready(&Settings { model: crate::model_ref::ModelRef::demo(), ..streaming }, None));
    }

    #[test]
    fn the_bridge_runs_the_brain_only_when_settings_pick_it_outside_private_mode() {
        use crate::settings::TaskModel;
        let brain = |settings: &Settings| {
            invocation_for(settings, Path::new("/bridge"), false)
                .env
                .into_iter()
                .filter(|(name, _)| name == "VAYUN_BRAIN")
                .map(|(_, value)| value)
                .collect::<Vec<_>>()
        };
        // Always set, so a value the app was started with never turns it on.
        assert_eq!(brain(&Settings::default()), [""]);
        let picked = Settings { task_model: TaskModel::QwenOmni, ..configured_model() };
        assert_eq!(brain(&picked), ["qwen-omni"]);
        assert_eq!(brain(&Settings { private_mode: true, ..picked }), [""]);
        let streaming = Settings { task_model: TaskModel::GeminiLive, ..configured_model() };
        assert_eq!(brain(&streaming), ["gemini-live"]);
        assert_eq!(brain(&Settings { private_mode: true, ..streaming }), [""]);
    }

    #[test]
    fn idle_mcp_skips_bridge_setup_until_the_first_real_command() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let home = tempfile::tempdir().unwrap();
        let agent = Agent::new(Arc::new(|_| {})).with_bridge(move || {
            count.fetch_add(1, Ordering::SeqCst);
            Invocation::bridge(home.path(), false)
        });
        let mcp = Settings { mcp_enabled: true, ..configured_model() };
        prepare(&agent, &mcp, false);
        agent.restart();
        prepare(&agent, &mcp, false);
        assert_eq!(calls.load(Ordering::SeqCst), 0, "idle startup or settings reload asked for an invocation");
        // A first task must still try to start the bridge. This directory has no interpreter.
        agent.send(r#"{"dir":"command","type":"drive","task":"first","text":"Dry run","mode":"act"}"#);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!agent.is_busy());
    }

    #[test]
    fn mcp_starts_without_the_builtin_agent_unless_voice_is_active() {
        let deferred = |settings: &Settings| {
            invocation_for(settings, Path::new("/bridge"), false)
                .env
                .iter()
                .any(|(name, value)| name == "VAYUN_DEFER_AGENT" && value == "1")
        };
        let mcp = Settings { mcp_enabled: true, ..configured_model() };
        assert!(deferred(&mcp));
        assert!(!defer_bridge(&mcp, true));
        assert!(!deferred(&configured_model()));
        assert!(!deferred(&Settings { mcp_enabled: true, ..Settings::default() }));
        assert!(!deferred(&Settings { mic_on: true, ..mcp.clone() }));
        assert!(!deferred(&Settings { early_start: true, ..mcp.clone() }));
        assert!(!deferred(&Settings { voice_on: Some(true), ..mcp.clone() }));
        assert!(!deferred(&Settings { task_model: crate::settings::TaskModel::GeminiLive, ..mcp }));
    }

    #[test]
    fn a_real_model_does_not_start_the_bridge_with_fake() {
        let invocation = invocation_for(&configured_model(), Path::new("/bridge"), false);
        assert!(invocation.args.iter().any(|arg| arg == "--confirm-all"));
        assert!(!invocation.args.iter().any(|arg| arg == "--fake"), "{:?}", invocation.args);
        let from_env = invocation_for(&configured_model(), Path::new("/bridge"), true);
        assert!(from_env.args.iter().any(|arg| arg == "--fake"));
    }
}
