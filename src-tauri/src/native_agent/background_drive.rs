//! Explicit Windows MCP profiles. A capture on the read-only route never grants input.
//! This profile has no global input, planner, stream or scope-changing flag.
use super::{private_drive, Invocation};
use serde_json::Value;
use std::path::Path;

const FLAG: &str = "--background-read";
const DIRECTED: &str = "--background-directed";
pub(super) const DIRECTED_REFUSAL: &str =
    "Read one named background window first. Approve each click, scroll or drag in that image separately.";
pub(super) const REFUSAL: &str = "Windows background reads require one named app. This route cannot send input.";

pub(crate) fn launch(dir: &Path) -> Invocation {
    Invocation {
        program: Default::default(),
        cwd: dir.to_owned(),
        args: vec!["--native-agent".into(), FLAG.into()],
        env: Vec::new(),
    }
}

pub(crate) fn directed_launch(dir: &Path) -> Invocation {
    let mut config = launch(dir);
    config.args[1] = DIRECTED.into();
    config
}

pub(super) fn directed(config: &Invocation) -> bool {
    cfg!(all(windows, feature = "native-runtime"))
        && config.program.as_os_str().is_empty()
        && config.env.is_empty()
        && config.args == ["--native-agent", DIRECTED]
}

pub(super) fn permits(config: &Invocation, action: &Value) -> bool {
    if !valid(config) {
        return false;
    }
    allows(action)
        || (directed(config)
            && matches!(
                action["kind"].as_str(),
                Some("click" | "right_click" | "double_click" | "scroll" | "drag")
            )
            && action["app"].as_str().is_some_and(private_drive::valid_name)
            && super::desktop::Desktop::supports(action))
}

pub(crate) fn bar(config: &Invocation) -> bool {
    config.args.iter().any(|a| a == "--background-visual")
}

pub(crate) fn requested(config: &Invocation) -> bool {
    config
        .args
        .iter()
        .any(|arg| matches!(arg.split_once('=').map_or(arg.as_str(), |(k, _)| k), FLAG | DIRECTED))
}

pub(super) fn valid(config: &Invocation) -> bool {
    directed(config)
        || (config.program.as_os_str().is_empty() && config.env.is_empty() && config.args == ["--native-agent", FLAG])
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
