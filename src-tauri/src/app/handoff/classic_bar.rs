//! A fresh, typed Classic task uses the same local launch checks as the
//! ordinary bar. Its last argument is an internal marker for the worker.
use super::*;
use crate::model_ref::ModelRef;
use crate::settings::OverlayMode;

pub(super) fn requested(agent: Option<&OsStr>) -> bool {
    agent
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.trim().eq_ignore_ascii_case("classic"))
}

// Doctor can check the selected model and launcher flags without opening
// a worker. Admission also checks the saved profile and the actual request.
pub(crate) fn available(model: &ModelRef, var: impl Fn(&str) -> Option<OsString>) -> bool {
    requested(var("VAYUN_AGENT").as_deref())
        && matches!(model.provider.as_str(), "ollama" | "lmstudio")
        && crate::decision::valid_model(&model.model)
        && !model.model.to_ascii_lowercase().contains("cloud")
        && !model.model.to_ascii_lowercase().starts_with("sk-")
        && super::super::native_drive_enabled(var("VAYUN_NATIVE_DRIVE").as_deref())
        && var("VAYUN_NATIVE_AGENT").is_none()
        && var("VAYUN_TASK_POLICY").is_none()
        && var("VAYUN_LOCAL_PREVIEW").is_none()
        && var("VAYUN_FAKE").is_none_or(|flag| flag != "1")
        && var("VAYUN_LOCAL_VISUAL_AGENT").is_none_or(|flag| flag == "0" || flag == "1")
}

pub(super) fn attach(agent: Agent, app: &AppHandle) -> Agent {
    let overlay = app.clone();
    agent.with_handoff(|_| None).with_overlay(move |command, pending| {
        let core = overlay.state::<Core>();
        let dir = bridge_dir(overlay.path().resource_dir().ok());
        select(
            &dir,
            core.store.load(),
            command,
            pending,
            core.agent.duplex.requested_or_active(),
            |key| std::env::var_os(key),
        )
    })
}

fn select(
    dir: &Path,
    settings: Settings,
    command: &Value,
    pending: Option<&str>,
    live: bool,
    var: impl Fn(&str) -> Option<OsString>,
) -> Option<Invocation> {
    if live
        || pending.is_some()
        || !available(&settings.model, &var)
        || !local_profile(&settings)
        || !settings.pause_on_input
        || settings.voice_approvals
        || command["type"] != "start"
        || command.get("notes").is_some()
        || !command["task"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && id.len() <= 256 && id.trim() == id && !id.chars().any(char::is_control))
        || !command["ui"]
            .as_array()
            .is_some_and(|ui| matches!(ui.as_slice(), [v] if v == "confirm_picture"))
    {
        return None;
    }
    let mode = command["mode"].as_str()?;
    let visual = var("VAYUN_LOCAL_VISUAL_AGENT").is_some_and(|flag| flag == "1");
    let mut launch = match (settings.mode, mode) {
        (OverlayMode::Act, "act") if !visual => native_bar::select(dir, settings, command, None, mode, false, live)?,
        (OverlayMode::Guide, "guide") => native_bar::select(dir, settings, command, None, mode, false, live)?,
        (OverlayMode::Act, "act") | (OverlayMode::Dry, "dry") => bar_selection(
            settings,
            command,
            None,
            BarOptions {
                dry: mode == "dry",
                preview: None,
                visual: (mode == "act").then_some(OsStr::new("1")),
                live,
                fake: false,
            },
            || Some(dir.to_owned()),
        )?,
        _ => return None,
    };
    // Check the *complete*, language-bound invocation, including Guide.
    // The marker must never make this eligible for a normal local recap.
    crate::native_agent::follow_up_model(&launch)?;
    launch.args.push("--classic-bar".into());
    Some(launch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::Language;
    use serde_json::json;

    fn local(mode: OverlayMode) -> Settings {
        Settings {
            model: ModelRef::parse("ollama/offline-check").unwrap(),
            mode,
            ..Settings::default()
        }
    }

    fn start(mode: &str) -> Value {
        json!({"dir":"command","type":"start","task":"t","text":"check","mode":mode,"ui":["confirm_picture"]})
    }

    fn classic(key: &str) -> Option<OsString> {
        (key == "VAYUN_AGENT").then(|| " CLASSIC ".into())
    }

    #[test]
    fn explicit_bar_only_marks_an_exact_local_worker_after_language_binding() {
        for (mode, name, image, worker) in [
            (OverlayMode::Act, "act", false, "--local-act"),
            (OverlayMode::Act, "act", true, "--local-visual"),
            (OverlayMode::Guide, "guide", true, "--local-preview"),
            (OverlayMode::Dry, "dry", true, "--local-dry"),
        ] {
            let mut profile = local(mode);
            profile.language = Language::Thai;
            let mut request = start(name);
            request["language"] = json!("th");
            let launch = select(Path::new(""), profile, &request, None, false, |key| {
                classic(key).or_else(|| (image && key == "VAYUN_LOCAL_VISUAL_AGENT").then(|| "1".into()))
            })
            .unwrap();
            assert_eq!(
                launch.args,
                ["--native-agent", worker, "--reply-language=th", "--classic-bar"]
            );
            assert!(launch.program.as_os_str().is_empty());
        }
    }

    #[test]
    fn no_recap_overrides_or_other_profiles_can_use_classic() {
        let profile = local(OverlayMode::Act);
        let request = start("act");
        let choose = |settings, request: &Value| select(Path::new(""), settings, request, None, false, classic);
        for field in [
            "notes",
            "steer",
            "previous_request",
            "early",
            "provider",
            "background",
            "language",
        ] {
            let mut changed = request.clone();
            changed[field] = json!(true);
            assert!(choose(profile.clone(), &changed).is_none());
        }
        for key in [
            "VAYUN_NATIVE_AGENT",
            "VAYUN_TASK_POLICY",
            "VAYUN_LOCAL_PREVIEW",
            "VAYUN_FAKE",
        ] {
            assert!(!available(&profile.model, |k| classic(k)
                .or_else(|| (key == k).then(|| "1".into()))));
        }
        assert!(!available(&profile.model, |_| None));
        assert!(select(Path::new(""), profile.clone(), &request, Some("act"), false, classic).is_none());
        assert!(select(Path::new(""), profile.clone(), &request, None, true, classic).is_none());
        for blocked in [
            Settings {
                private_mode: true,
                ..profile.clone()
            },
            Settings {
                pause_on_input: false,
                ..profile.clone()
            },
            Settings {
                mic_on: true,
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
            local(OverlayMode::Dry),
        ] {
            assert!(choose(blocked, &request).is_none());
        }
    }
}
