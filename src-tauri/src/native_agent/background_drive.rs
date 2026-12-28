//! Explicit Windows MCP profiles. A capture on the read-only route never grants input.
//! Drive, local bar and authenticated Handoff have disjoint capture and input profiles.
use super::{private_drive, Invocation};
use serde_json::Value;
use std::path::Path;

const FLAG: &str = "--background-read";
const DIRECTED: &str = "--background-directed";
const EDITOR: &str = "--background-directed-editor";
pub(super) const DIRECTED_REFUSAL: &str =
    "With Background input on, read the image of one named window first. Then send a left, right or double click, scroll or drag in that image, or type one line or press one editing key in its focused text box. No other key, chord or step works here. No input was sent.";
pub(super) const REFUSAL: &str = "Windows background reads require one named app. This route cannot send input.";

pub(crate) fn launch(dir: &Path) -> Invocation {
    Invocation {
        program: Default::default(),
        cwd: dir.to_owned(),
        args: vec!["--native-agent".into(), FLAG.into()],
        env: Vec::new(),
    }
}

#[cfg(any(test, all(windows, feature = "native-runtime")))]
pub(crate) fn directed_launch(dir: &Path) -> Invocation {
    let mut config = launch(dir);
    config.args[1] = DIRECTED.into();
    config
}

// The desktop selector checks the saved background settings
// and explicit launcher opt-ins before choosing this distinct profile.
#[cfg(any(test, all(windows, feature = "native-runtime")))]
pub(crate) fn editor_launch(dir: &Path) -> Invocation {
    let mut config = launch(dir);
    config.args[1] = EDITOR.into();
    config
}

pub(super) fn editor(config: &Invocation) -> bool {
    directed(config) && config.args[1] == EDITOR
}

pub(in crate::native_agent) fn editor_input(kind: &str, text: &str) -> bool {
    match kind {
        "key" => matches!(
            text,
            "Left"
                | "Right"
                | "Up"
                | "Down"
                | "Home"
                | "End"
                | "Page_Up"
                | "Page_Down"
                | "Delete"
                | "BackSpace"
                | "space"
        ),
        // No control messages, line breaks, direction overrides, isolated
        // halves of a surrogate pair or invisible formatting instructions.
        "type" => {
            !text.is_empty()
                && text.chars().count() <= 200
                && text.chars().all(|ch| {
                    ch <= '\u{ffff}'
                        && !ch.is_control()
                        && !matches!(ch,
                            '\u{ad}' | '\u{34f}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}'
                            | '\u{890}' | '\u{891}' | '\u{8e2}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
                            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
                            | '\u{ffa0}' | '\u{fff0}'..='\u{ffff}')
                })
        }
        _ => false,
    }
}

pub(super) fn directed(config: &Invocation) -> bool {
    cfg!(all(windows, feature = "native-runtime"))
        && config.program.as_os_str().is_empty()
        && config.env.is_empty()
        && (config.args == ["--native-agent", DIRECTED] || config.args == ["--native-agent", EDITOR])
}

pub(super) fn permits(config: &Invocation, action: &Value) -> bool {
    if !valid(config) {
        return false;
    }
    // Names only, with their own question. No window is captured.
    *action == serde_json::json!({"version":1,"kind":"list_apps"})
        || allows(action)
        || (editor(config)
            && action["app"].as_str().is_some_and(private_drive::valid_name)
            && super::desktop::Desktop::supports_editor(action))
        || (directed(config)
            && matches!(
                action["kind"].as_str(),
                Some("click" | "right_click" | "double_click" | "scroll" | "drag")
            )
            && action["app"].as_str().is_some_and(private_drive::valid_name)
            && super::desktop::Desktop::supports(action))
}

pub(crate) const BAR: &str = "--background-visual";
pub(crate) const GESTURE_BAR: &str = "--background-visual-gestures";
pub(crate) const EDITOR_BAR: &str = "--background-visual-editor";
pub(crate) const MULTI_EDITOR_BAR: &str = "--background-visual-multi-editor";

pub(crate) const HANDOFF: &str = "--handoff-background";
pub(crate) const HANDOFF_EDITOR: &str = "--handoff-background-editor";
pub(crate) const HANDOFF_MULTI_EDITOR: &str = "--handoff-background-multi-editor";

// Mark malformed requests for rejection before dispatch. Only an exact
// two-argument profile is accepted by the model and worker validators.
pub(crate) fn handoff(config: &Invocation) -> bool {
    config.args.iter().any(|arg| arg.starts_with(HANDOFF))
}

pub(crate) fn valid_handoff(config: &Invocation) -> bool {
    matches!(config.args.as_slice(), [base, flag] if base == "--native-agent"
        && matches!(flag.as_str(), HANDOFF | HANDOFF_EDITOR | HANDOFF_MULTI_EDITOR))
        && super::visual_model(config).is_some()
}

pub(super) fn planner(config: &Invocation) -> bool {
    bar(config) || handoff(config)
}

pub(crate) fn bar(config: &Invocation) -> bool {
    // Malformed assignments must still reach the scoped profile checks.
    config.args.iter().any(|arg| {
        matches!(
            arg.split_once('=').map_or(arg.as_str(), |(name, _)| name),
            BAR | GESTURE_BAR | EDITOR_BAR | MULTI_EDITOR_BAR
        )
    })
}

/// The model that may get the person's previous turn again, after a question.
/// Only the bar has such a turn. A task of an MCP client is never continued.
pub(super) fn recap_model(config: &Invocation) -> Option<(&str, &str)> {
    use super::desktop::DirectedProfile::{Bar, BarEditor};
    (cfg!(all(windows, feature = "native-runtime")) && !handoff(config) && matches!(profile(config)?, Bar | BarEditor))
        .then(|| super::visual_model(config))?
}

pub(super) fn gestures(config: &Invocation) -> bool {
    cfg!(all(windows, feature = "native-runtime"))
        && matches!(
            config.args.get(1).map(String::as_str),
            Some(GESTURE_BAR | EDITOR_BAR | MULTI_EDITOR_BAR | HANDOFF | HANDOFF_EDITOR | HANDOFF_MULTI_EDITOR)
        )
}

pub(super) fn planner_editor(config: &Invocation) -> bool {
    cfg!(all(windows, feature = "native-runtime"))
        && matches!(
            config.args.get(1).map(String::as_str),
            Some(EDITOR_BAR | MULTI_EDITOR_BAR | HANDOFF_EDITOR | HANDOFF_MULTI_EDITOR)
        )
        && super::visual_model(config).is_some()
}

pub(super) fn multi_editor(config: &Invocation) -> bool {
    matches!(
        config.args.get(1).map(String::as_str),
        Some(MULTI_EDITOR_BAR | HANDOFF_MULTI_EDITOR)
    ) && planner_editor(config)
}

// The desktop also recognizes aliases for some keys. Keep a single
// spelling for every repeat-protected operation, including the space key.
pub(super) fn canonical_edit(action: &Value) -> bool {
    match (action["kind"].as_str(), action["text"].as_str()) {
        (Some(kind), Some(text)) => editor_input(kind, text) && !text.trim().is_empty(),
        _ => false,
    }
}

pub(super) fn profile(config: &Invocation) -> Option<super::desktop::DirectedProfile> {
    use super::desktop::DirectedProfile::*;
    if directed(config) {
        return Some(if editor(config) { McpEditor } else { Mcp });
    }
    if valid_handoff(config) {
        return Some(if planner_editor(config) { HandoffEditor } else { Handoff });
    }
    if bar(config) && super::visual_model(config).is_some() {
        return Some(if planner_editor(config) { BarEditor } else { Bar });
    }
    None
}

// Independent validation at offer and dispatch. The planner checks image
// bounds, then the driver verifies the observation and receiver again.
pub(super) fn planner_input(config: &Invocation, action: &Value) -> bool {
    planner(config)
        && super::visual_model(config).is_some()
        && action["version"].as_u64() == Some(1)
        && action["app"].as_str().is_some_and(private_drive::valid_name)
        && action.get("element").is_none()
        && (action["kind"] == "click"
            || (planner_editor(config)
                && super::desktop::Desktop::supports_editor(action)
                && (!multi_editor(config) || canonical_edit(action)))
            || (gestures(config)
                && matches!(
                    action["kind"].as_str(),
                    Some("right_click" | "double_click" | "scroll" | "drag")
                )))
        && super::desktop::Desktop::supports(action)
}

pub(crate) fn requested(config: &Invocation) -> bool {
    config.args.iter().any(|arg| {
        matches!(
            arg.split_once('=').map_or(arg.as_str(), |(k, _)| k),
            FLAG | DIRECTED | EDITOR
        )
    })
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

    #[cfg(all(windows, feature = "native-runtime"))]
    #[test]
    fn origin_and_permission_are_derived_only_from_the_validated_launch() {
        use super::super::desktop::DirectedProfile;
        let dir = Path::new("absent");
        assert!(profile(&launch(dir)).is_none());
        assert!(profile(&directed_launch(dir)) == Some(DirectedProfile::Mcp));
        assert!(profile(&editor_launch(dir)) == Some(DirectedProfile::McpEditor));
        let mut config = launch(dir);
        config.env = crate::model_ref::ModelRef::parse("ollama/example")
            .unwrap()
            .env()
            .into();
        for (flag, expected) in [
            (BAR, DirectedProfile::Bar),
            (GESTURE_BAR, DirectedProfile::Bar),
            (EDITOR_BAR, DirectedProfile::BarEditor),
            (MULTI_EDITOR_BAR, DirectedProfile::BarEditor),
            (HANDOFF, DirectedProfile::Handoff),
            (HANDOFF_EDITOR, DirectedProfile::HandoffEditor),
            (HANDOFF_MULTI_EDITOR, DirectedProfile::HandoffEditor),
        ] {
            config.args[1] = flag.into();
            let multi = matches!(flag, MULTI_EDITOR_BAR | HANDOFF_MULTI_EDITOR);
            assert_eq!(multi_editor(&config), multi);
            assert_eq!(
                planner_editor(&config),
                multi || matches!(flag, EDITOR_BAR | HANDOFF_EDITOR)
            );
            assert!(profile(&config) == Some(expected));
            assert!(!editor(&config));
            assert!(!directed(&config));
            assert!(super::super::follow_up_model(&config).is_none());
            for forbidden in [
                EDITOR_BAR,
                MULTI_EDITOR_BAR,
                HANDOFF_MULTI_EDITOR,
                "--background-directed-editor",
                "--no-pause-on-input",
                "--local-visual",
            ] {
                let mut malformed = config.clone();
                malformed.args.push(forbidden.into());
                assert!(profile(&malformed).is_none());
                assert!(!planner_editor(&malformed));
                assert!(!multi_editor(&malformed));
            }
        }
    }

    #[test]
    fn invisible_formatting_cannot_hide_part_of_the_proposed_edit() {
        assert!(editor_input("type", "ทดสอบภาษาไทย"));
        for ch in [
            '\u{ad}', '\u{34f}', '\u{61c}', '\u{180e}', '\u{202e}', '\u{fe0f}', '\u{fff9}',
        ] {
            assert!(!editor_input("type", &format!("a{ch}b")));
        }
    }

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
