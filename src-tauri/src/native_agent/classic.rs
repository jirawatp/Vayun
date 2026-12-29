//! The Classic bar has one proposal per model turn. Its marker is internal,
//! consumed before building a planner and never interpreted as user input.
use super::{follow_up_model, Invocation};
use serde_json::Value;
use std::io;

const FLAG: &str = "--classic-bar";

// A misspelling must never select a different agent, even with a preview flag.
#[cfg(any(test, windows))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    Standard,
    Classic,
    Invalid,
}

#[cfg(any(test, windows))]
pub(crate) fn choice(name: Option<&std::ffi::OsStr>) -> Choice {
    let Some(name) = name else { return Choice::Standard };
    let Some(value) = name.to_str().map(str::trim) else {
        return Choice::Invalid;
    };
    if value.is_empty() || value.eq_ignore_ascii_case("default") || value.eq_ignore_ascii_case("jiuwen") {
        Choice::Standard
    } else if value.eq_ignore_ascii_case("classic") {
        Choice::Classic
    } else {
        Choice::Invalid
    }
}

pub(crate) fn requested(launch: &Invocation) -> bool {
    launch.args.iter().any(|s| s == FLAG || s.starts_with("--classic-bar="))
}

// Preserve the separate profiles for typed visual Act, caption-only Act,
// Guide and Dry. Extra flags, remote senders and model overrides fail here.
pub(super) fn unpack(
    launch: &Invocation,
    bar: bool,
    remote_dry: bool,
    captures: bool,
) -> io::Result<Option<Invocation>> {
    if !requested(launch) {
        return Ok(None);
    }
    if cfg!(windows) && bar && !remote_dry && !captures && launch.args.last().is_some_and(|v| v == FLAG) {
        let mut local = launch.clone();
        local.args.pop();
        if follow_up_model(&local).is_some() {
            return Ok(Some(local));
        }
    }
    Err(io::ErrorKind::PermissionDenied.into())
}

pub(super) fn start(launch: &Invocation, msg: &Value) -> bool {
    let mode = match launch.args.get(1).map(String::as_str) {
        Some("--local-visual" | "--local-act") => "act",
        Some("--local-preview") => "guide",
        Some("--local-dry") => "dry",
        _ => return false,
    };
    follow_up_model(launch).is_some() && super::overlay_start(msg, mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_name_that_is_not_an_agent_selects_none() {
        let named = |name: &str| choice(Some(name.as_ref()));
        assert!(choice(None) == Choice::Standard);
        for name in ["", "  ", " Default ", "jiuWen"] {
            assert!(named(name) == Choice::Standard, "{name}");
        }
        assert!(named(" classic ") == Choice::Classic);
        for name in ["clas sic", "classic2", "other"] {
            assert!(named(name) == Choice::Invalid, "{name}");
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            let broken = std::ffi::OsString::from_wide(&[0xd800]);
            assert!(choice(Some(&broken)) == Choice::Invalid);
        }
    }

    #[test]
    fn classic_rejects_other_owners_and_extra_launch_options() {
        let mut launch = Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec![
                "--native-agent".into(),
                "--local-visual".into(),
                "--reply-language=th".into(),
                FLAG.into(),
            ],
            env: crate::model_ref::ModelRef::parse("ollama/offline-check")
                .unwrap()
                .env()
                .into(),
        };
        assert_eq!(unpack(&launch, true, false, false).is_ok(), cfg!(windows));
        assert!(unpack(&launch, false, false, false).is_err());
        assert!(unpack(&launch, true, true, false).is_err());
        assert!(unpack(&launch, true, false, true).is_err());
        let mut bad = launch.clone();
        bad.env.push(("UNRELATED".into(), "value".into()));
        assert!(unpack(&bad, true, false, false).is_err());
        for extra in [
            FLAG,
            "--fake",
            "--private-drive",
            "--no-pause-on-input",
            "--cloud-handoff",
            "--background-visual",
        ] {
            let mut bad = launch.clone();
            bad.args.insert(2, extra.into());
            assert!(unpack(&bad, true, false, false).is_err());
        }
        launch.args.pop();
        assert!(unpack(&launch, true, false, false).unwrap().is_none());
        let cmd = json!({"dir":"command","type":"start","task":"t","mode":"act","text":"inspect Notes","ui":["confirm_picture"]});
        assert!(start(&launch, &cmd));
        for (key, value) in [
            ("type", json!("drive")),
            ("mode", json!("dry")),
            ("notes", json!({})),
            ("steer", json!(true)),
            ("previous_request", json!("hidden")),
        ] {
            let mut invalid = cmd.clone();
            invalid[key] = value;
            assert!(!start(&launch, &invalid));
        }
    }
}
