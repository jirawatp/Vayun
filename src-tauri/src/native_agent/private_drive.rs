//! One-app Drive. The user picks a Windows display name in Settings. A
//! request cannot name a process alias or set the scope of the next request.
use super::Invocation;
use serde_json::Value;
#[cfg(any(test, windows))]
use std::path::Path;

const FLAG: &str = "--private-drive";
pub(super) const REFUSAL: &str = "Private mode requires the selected app. No action was sent.";

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && !name.starts_with('-')
        && name.encode_utf16().count() <= 256
        && !name.chars().any(|c| {
            c.is_control()
                || matches!(c,
            '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}')
        })
}

#[cfg(any(test, windows))]
pub(crate) fn launch(dir: &Path, name: &str) -> Invocation {
    // Even a corrupt selection must not turn into a flag, an unscoped
    // worker or an interpreter launch. An empty selection fails admission.
    let name = if valid_name(name) { name } else { "" };
    Invocation {
        program: Default::default(),
        cwd: dir.to_owned(),
        args: vec!["--native-agent".into(), FLAG.into(), name.into()],
        env: Vec::new(),
    }
}

pub(crate) fn requested(launch: &Invocation) -> bool {
    launch
        .args
        .iter()
        .any(|arg| arg == FLAG || arg.starts_with("--private-drive="))
}

pub(super) fn scope(launch: &Invocation) -> Option<&str> {
    let [native, flag, app] = launch.args.as_slice() else {
        return None;
    };
    (native == "--native-agent"
        && flag == FLAG
        && launch.env.is_empty()
        && launch.program.as_os_str().is_empty()
        && valid_name(app))
    .then_some(app)
}

pub(super) fn allowed(app: &str, data: &Value) -> bool {
    // Validate the typed operation independently in Desktop::supports
    // and the driver. Never interpret user-supplied source as Python.
    data["app"].as_str() == Some(app)
        && matches!(
            data["kind"].as_str(),
            Some(
                "read"
                    | "click"
                    | "double_click"
                    | "right_click"
                    | "scroll"
                    | "type"
                    | "key"
                    | "drag"
                    // Not on the wire. A planner or the session proposes these
                    // for the selected app only.
                    | "paste"
                    | "open"
                    | "activate"
                    | "wait"
            )
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_names_are_data_and_never_enable_other_workers_or_endpoint_settings() {
        for name in [
            "",
            " Notes",
            "Notes ",
            "Notes\nMail",
            "--fake",
            "--no-pause-on-input",
            "--cloud-handoff",
            "--local-visual",
            "Notes\u{202e}txt",
            &"x".repeat(257),
        ] {
            let launch = launch(Path::new("absent"), name);
            assert!(requested(&launch));
            assert_eq!(launch.args[2], "");
            assert!(scope(&launch).is_none());
            assert!(super::super::Backend::start(&launch, |_| panic!(), || {}).is_err());
        }
        for name in ["Notes", "สมุดจด", "A \"B\"", "A.exe"] {
            let mut launch = launch(Path::new("absent"), name);
            assert_eq!(scope(&launch), Some(name));
            assert!(!super::super::supports_local(&launch));
            assert!(!super::super::supports_cloud(&launch));
            launch.env.push(("UNRELATED".into(), "value".into()));
            assert!(scope(&launch).is_none());
            assert!(super::super::Backend::start(&launch, |_| panic!(), || {}).is_err());
        }
    }
}
