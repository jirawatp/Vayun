//! In-process visual Act for one saved Private app. The app is data, never a
//! command-line option, a model instruction or a scope chosen by the caller.
use super::{desktop::Desktop, private_drive, Invocation};
use crate::{providers, settings::Settings};
use serde_json::Value;
use std::path::Path;

const FLAG: &str = "--private-visual";

pub(crate) fn launch(dir: &Path, settings: &Settings) -> Option<Invocation> {
    let app = settings.shared_app()?;
    if !private_drive::valid_name(app) {
        return None;
    }
    let launch = Invocation {
        program: Default::default(),
        cwd: dir.to_owned(),
        args: vec!["--native-agent".into(), FLAG.into(), app.into()],
        env: settings.model.env().into_iter().collect(),
    };
    scope(&launch)?;
    Some(launch)
}

pub(crate) fn requested(launch: &Invocation) -> bool {
    launch
        .args
        .iter()
        .any(|arg| arg == FLAG || arg.starts_with("--private-visual="))
}

pub(crate) fn scope(launch: &Invocation) -> Option<&str> {
    let [native, flag, app, tail @ ..] = launch.args.as_slice() else {
        return None;
    };
    if !cfg!(all(windows, feature = "native-runtime"))
        || native != "--native-agent"
        || flag != FLAG
        || !private_drive::valid_name(app)
        || app.contains(['/', '\\'])
        || !(tail.is_empty() || matches!(tail, [marker] if marker.starts_with("--reply-language=")))
    {
        return None;
    }
    // The visual model validator checks both environment entries, the exact
    // reply language, the loopback endpoint and the absence of a program.
    let (provider, _) = super::visual_model(launch)?;
    providers::find(provider)?.key_variable.is_none().then_some(app)
}

pub(super) fn admitted(launch: &Invocation, local_bar: bool, dry_handoff: bool, captures: bool) -> bool {
    !requested(launch) || (local_bar && !dry_handoff && !captures && scope(launch).is_some())
}

pub(super) fn allowed(launch: &Invocation, action: &Value) -> bool {
    scope(launch).is_some_and(|app| private_drive::allowed(app, action))
        && action["version"] == 1
        && action.get("element").is_none()
        && action.get("full").is_none()
        && (action["kind"] != "read" || action["view"] == "image")
        && Desktop::supports(action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn profile() -> Invocation {
        Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec!["--native-agent".into(), FLAG.into(), "Notes".into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        }
    }

    #[test]
    fn only_the_bar_with_a_single_valid_private_selection_is_admitted() {
        let mut config = profile();
        assert_eq!(
            admitted(&config, true, false, false),
            cfg!(all(windows, feature = "native-runtime"))
        );
        assert!(!admitted(&config, false, false, false));
        assert!(!admitted(&config, true, true, false));
        assert!(!admitted(&config, true, false, true));
        assert!(super::super::follow_up_model(&config).is_none());
        for name in [
            "",
            " Notes",
            "Notes\nMail",
            "--local-visual",
            "--reply-language=th",
            "A\u{202e}B",
        ] {
            config.args[2] = name.into();
            assert!(requested(&config));
            assert!(scope(&config).is_none());
        }
        config.args[2] = r"C:\Users\Example\Notes".into();
        assert!(!admitted(&config, true, false, false));
        config = profile();
        config.args.push("--reply-language=invalid".into());
        assert!(scope(&config).is_none());
        config = profile();
        config.args[1] = "--private-visual=Notes".into();
        assert!(requested(&config) && !admitted(&config, true, false, false));
        config = profile();
        config.env.push(("UNRELATED".into(), "value".into()));
        assert!(scope(&config).is_none());
    }

    #[test]
    fn private_bar_rechecks_the_exact_app_and_action_on_every_turn() {
        let config = profile();
        for action in [
            json!({"version":1,"kind":"read","app":"Notes","view":"image"}),
            json!({"version":1,"kind":"click","app":"Notes","x":1,"y":2}),
            json!({"version":1,"kind":"type","app":"Notes","text":"check"}),
        ] {
            assert_eq!(
                allowed(&config, &action),
                cfg!(all(windows, feature = "native-runtime"))
            );
            for other in ["Mail", "notes", "Notes.exe", ""] {
                let mut changed = action.clone();
                changed["app"] = json!(other);
                assert!(!allowed(&config, &changed));
            }
        }
        for forbidden in [
            json!({"kind":"read","app":"Notes","view":"image"}),
            json!({"version":1,"kind":"read","app":"Notes","view":"both"}),
            json!({"version":1,"kind":"read","app":"Notes","view":"image","full":true}),
            json!({"version":1,"kind":"click","app":"Notes","element":1}),
            json!({"version":1,"kind":"list_apps"}),
            json!({"version":1,"kind":"run_plan","app":"Notes"}),
        ] {
            assert!(!allowed(&config, &forbidden));
        }
    }
}
