//! In-process visual Act for one saved Private app. The app is data, never a
//! command-line option, a model instruction or a scope chosen by the caller.
use super::{background_drive, desktop::Desktop, private_drive, Invocation};
use crate::providers;
use serde_json::Value;

const FLAG: &str = "--private-visual";
/// The caption-only workers, by the flag each has outside Private mode.
const PLAIN: [(&str, &str); 2] = [
    ("--local-preview", "--private-guide"),
    ("--local-act", "--private-text"),
];

/// The app picked in Private mode, as two arguments right after the kind of worker: this flag, then the name. For a
/// hosted worker, a planner in a background window and a dry run, which have no Private kind of their own.
pub(crate) const APP: &str = "--private-app";

pub(super) fn usable(app: &str) -> bool {
    private_drive::valid_name(app) && !app.contains(['/', '\\'])
}

/// Keep a worker that Core picked to one app. None if it is of no kind that can be kept to it.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn confine(mut launch: Invocation, app: &str) -> Option<Invocation> {
    if !usable(app) {
        return None;
    }
    for (plain, confined) in PLAIN {
        if let Some(at) = launch.args.iter().position(|arg| arg == plain) {
            launch.args.splice(at..=at, [confined.to_owned(), app.to_owned()]);
            return Some(launch);
        }
    }
    let kind = super::kind_at(&launch);
    if launch.args.len() <= kind {
        return None;
    }
    launch.args.splice(kind + 1..kind + 1, [APP.to_owned(), app.to_owned()]);
    picked(&super::profile(&launch))?;
    Some(launch)
}

pub(super) fn app_requested(launch: &Invocation) -> bool {
    launch.args.iter().any(|arg| arg.starts_with(APP))
}

/// The worker as outside Private mode, and the one app it may use. None unless Core put exactly one usable name in its
/// place, behind a kind of worker that takes it. Whoever starts the worker must hold the name apart.
pub(super) fn picked(launch: &Invocation) -> Option<(Invocation, String)> {
    let [_, _, flag, app, ..] = launch.args.as_slice() else {
        return None;
    };
    if !cfg!(all(windows, feature = "native-runtime")) || flag != APP || !usable(app) {
        return None;
    }
    let mut plain = launch.clone();
    plain.args.drain(2..4);
    let kept = super::supports_cloud(&plain)
        || background_drive::valid_bar(&plain)
        || background_drive::valid_handoff(&plain)
        || background_drive::valid(&plain)
        || super::planner::overlay_model(&plain, "--local-dry").is_some();
    (kept && !app_requested(&plain)).then(|| (plain, app.clone()))
}

fn plain_requested(launch: &Invocation) -> bool {
    launch
        .args
        .iter()
        .any(|arg| PLAIN.iter().any(|(_, flag)| arg.starts_with(flag)))
}

/// The caption-only worker and the one app it may use. The session holds the
/// name apart from the arguments, and only a new worker changes it.
pub(super) fn plain(launch: &Invocation) -> Option<(Invocation, String)> {
    let [_, confined, app, _tail @ ..] = launch.args.as_slice() else {
        return None;
    };
    let (flag, _) = PLAIN.iter().find(|(_, name)| confined == name)?;
    if !cfg!(all(windows, feature = "native-runtime")) || !usable(app) {
        return None;
    }
    let mut local = launch.clone();
    local.args.splice(1..=2, [(*flag).to_owned()]);
    // Checks the rest: the language, the two variables and the address.
    super::follow_up_model(&local)?;
    Some((local, app.clone()))
}

/// The model that may get the person's previous turn again, after a question.
/// A Private worker takes no other privilege of a local bar worker with it.
pub(super) fn recap_model(launch: &Invocation) -> Option<(&str, &str)> {
    scope(launch)?;
    super::visual_model(launch)
}

#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn launch(dir: &std::path::Path, settings: &crate::settings::Settings) -> Option<Invocation> {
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
    (!requested(launch) && !plain_requested(launch))
        || (local_bar && !dry_handoff && !captures && (scope(launch).is_some() || plain(launch).is_some()))
}

/// `numbers`: the last picture came with numbered controls.
pub(super) fn allowed(launch: &Invocation, action: &Value, numbers: bool) -> bool {
    scope(launch).is_some_and(|app| private_drive::allowed(app, action))
        && action["version"] == 1
        && (action.get("element").is_none() || (numbers && action["kind"] != "read"))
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

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn only_core_can_hold_a_worker_to_an_app_and_only_the_exact_name_in_its_place_counts() {
        use super::super::{hosted::PICTURES, kind_of, KEEP_ON, LISTS};
        let launch = |args: &[&str], provider: &str| {
            let mut launch = profile();
            launch.args = args.iter().map(|arg| (*arg).to_owned()).collect();
            launch.env[0].1 = provider.into();
            if args[1].starts_with("--background-directed") || args[1] == "--background-read" {
                launch.env.clear();
            }
            launch
        };
        let base = "--native-agent";
        for (args, provider) in [
            (&[base, "--cloud-bar", PICTURES][..], "openai"),
            (
                &[base, "--cloud-handoff", PICTURES, background_drive::HANDOFF],
                "openai",
            ),
            (&[base, background_drive::BAR], "ollama"),
            (&[base, background_drive::HANDOFF_EDITOR], "ollama"),
            (&[base, "--background-read"], ""),
            (&[base, "--background-directed-editor"], ""),
            (&[base, "--local-dry"], "ollama"),
        ] {
            let plain = launch(args, provider);
            assert!(picked(&plain).is_none() && kind_of(&plain).as_ref() == &plain);
            let kept = confine(plain.clone(), "Notes").unwrap();
            assert_eq!(kept.args[..4], [args[0], args[1], APP, "Notes"]);
            assert_eq!(kept.args[4..], args[2..]);
            assert_eq!(picked(&kept), Some((plain.clone(), "Notes".to_owned())));
            assert_eq!(kind_of(&kept).as_ref(), &plain);
            // A second app is not a change of the first one.
            assert!(confine(kept.clone(), "Mail").is_none());
            for at in [1, 3, kept.args.len()] {
                let mut other = plain.clone();
                let at = at.min(other.args.len());
                if at != 2 {
                    other.args.splice(at..at, [APP.to_owned(), "Notes".to_owned()]);
                    assert!(app_requested(&other) && picked(&other).is_none(), "{:?}", other.args);
                }
            }
            let mut joined = plain.clone();
            joined.args.insert(2, format!("{APP}=Notes"));
            assert!(app_requested(&joined) && picked(&joined).is_none());
            for name in ["", " Notes", "--cloud-bar", "A\u{202e}B", r"C:\Notes", "a/b"] {
                assert!(confine(plain.clone(), name).is_none());
                let mut named = kept.clone();
                named.args[3] = name.into();
                assert!(picked(&named).is_none(), "{name}");
            }
        }
        // The person's switch stays in front, and the name comes right behind the kind of worker.
        let free = launch(&[base, KEEP_ON, "--cloud-bar", PICTURES], "openai");
        let kept = confine(free, "Notes").unwrap();
        assert_eq!(kept.args, [base, KEEP_ON, "--cloud-bar", APP, "Notes", PICTURES]);
        assert_eq!(kind_of(&kept).args, [base, "--cloud-bar", PICTURES]);
        // So does what a local model reads, whatever the kind of worker.
        for (kind, own) in [
            (
                background_drive::EDITOR_BAR,
                &[background_drive::EDITOR_BAR, APP, "Notes"][..],
            ),
            ("--local-act", &["--private-text", "Notes"]),
        ] {
            let kept = confine(launch(&[base, KEEP_ON, LISTS, kind], "ollama"), "Notes").unwrap();
            assert_eq!(kept.args[..3], [base, KEEP_ON, LISTS]);
            assert_eq!(kept.args[3..], *own);
            assert_eq!(kind_of(&kept).args[1], if own.len() == 3 { kind } else { own[0] });
        }
        // Any other kind keeps none, and says so.
        for args in [
            &[base, "--restricted"][..],
            &[base, "--fake"],
            &[base, "--local-visual"],
            &[base, "--private-drive", "Notes"],
            &[base],
        ] {
            let mut other = profile();
            other.args = args.iter().map(|arg| (*arg).to_owned()).collect();
            assert!(confine(other, "Notes").is_none(), "{args:?}");
        }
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
                allowed(&config, &action, false),
                cfg!(all(windows, feature = "native-runtime"))
            );
            for other in ["Mail", "notes", "Notes.exe", ""] {
                let mut changed = action.clone();
                changed["app"] = json!(other);
                assert!(!allowed(&config, &changed, true));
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
            // A number means a control of the last picture, if that came with any.
            assert_eq!(
                allowed(&config, &forbidden, true),
                forbidden["element"] == 1 && cfg!(all(windows, feature = "native-runtime"))
            );
            assert!(!allowed(&config, &forbidden, false));
        }
    }
}
