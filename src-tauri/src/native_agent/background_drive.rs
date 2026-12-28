//! Explicit Windows MCP opt-in for a single approved application capture.
//! This profile has no global input, planner, stream or scope-changing flag.
use super::{private_drive, Invocation};
use serde_json::Value;
use std::path::Path;

const FLAG: &str = "--background-read";
pub(super) const REFUSAL: &str = "Windows background reads require one named app. This route cannot send input.";

pub(crate) fn launch(dir: &Path) -> Invocation {
    Invocation {
        program: Default::default(),
        cwd: dir.to_owned(),
        args: vec!["--native-agent".into(), FLAG.into()],
        env: Vec::new(),
    }
}

pub(crate) fn requested(config: &Invocation) -> bool {
    config
        .args
        .iter()
        .any(|arg| arg == FLAG || arg.starts_with("--background-read="))
}

pub(super) fn valid(config: &Invocation) -> bool {
    config.program.as_os_str().is_empty() && config.env.is_empty() && config.args == ["--native-agent", FLAG]
}

pub(super) fn allows(action: &Value) -> bool {
    action["kind"] == "read"
        && action["app"].as_str().is_some_and(private_drive::valid_name)
        && action.get("element").is_none()
        && action.get("full").is_none_or(|full| full == true)
        && action
            .get("view")
            .is_none_or(|v| v == "image" || v == "tree" || v == "both")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_profile_cannot_be_merged_with_any_other_session() {
        let base = launch(Path::new("absent"));
        assert!(valid(&base) && requested(&base));
        assert!(!super::super::supports_local(&base));
        assert!(!super::super::supports_cloud(&base));
        for flag in [
            "--no-pause-on-input",
            "--cloud-handoff",
            "--fake",
            "--private-drive",
            "--local-visual",
            "--background-read=unsafe",
        ] {
            let mut cfg = base.clone();
            cfg.args.push(flag.into());
            assert!(!valid(&cfg));
            assert!(super::super::Backend::start(&cfg, |_| panic!(), || {}).is_err());
        }
        let mut cfg = base;
        cfg.env.push(("UNRELATED".into(), "data".into()));
        assert!(super::super::Backend::start(&cfg, |_| panic!(), || {}).is_err());
    }
}
