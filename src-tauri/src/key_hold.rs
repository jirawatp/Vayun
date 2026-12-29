//! While a task runs, Esc is held as a global shortcut so that Esc Esc can stop it.
//! A held shortcut never reaches other apps, so the worker asks for Esc to be let go
//! while a step presses keys, and says when the step is over.

use serde_json::{json, Value};

/// What a line from the worker means for the Esc shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyLine {
    /// A step of this task is about to press keys: let go of Esc, then say so.
    Hold(String),
    /// The step is over.
    Free,
    /// A task ended. Whatever it held is over too; the line still goes to the overlay.
    Ended,
    Other,
}

const ENDINGS: [&str; 3] = ["done", "failed", "stopped"];

pub fn read(line: &str) -> KeyLine {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return KeyLine::Other;
    };
    if value.get("dir").and_then(Value::as_str) != Some("event") {
        return KeyLine::Other;
    }
    match value.get("type").and_then(Value::as_str) {
        Some("keys") => match (
            value.get("active").and_then(Value::as_bool),
            value.get("task").and_then(Value::as_str),
        ) {
            (Some(true), Some(task)) => KeyLine::Hold(task.to_string()),
            (Some(false), _) => KeyLine::Free,
            _ => KeyLine::Other,
        },
        Some(kind) if ENDINGS.contains(&kind) => KeyLine::Ended,
        _ => KeyLine::Other,
    }
}

/// The command that tells the worker Esc has been let go.
pub fn ready_command(task: &str) -> String {
    json!({ "dir": "command", "type": "keys_ready", "task": task }).to_string()
}

/// Whether Esc should be held: while an area agreement holds, whatever a step asks, since Esc is then the only
/// stop key; while a task runs, except while one of its steps presses keys.
pub fn esc_wanted(task_running: bool, agreement: bool, agent_pressing_keys: bool) -> bool {
    agreement || (task_running && !agent_pressing_keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_about_to_press_keys_asks_for_esc() {
        assert_eq!(
            read(r#"{"dir":"event","type":"keys","task":"t1","active":true}"#),
            KeyLine::Hold("t1".into())
        );
    }

    #[test]
    fn the_end_of_the_step_frees_esc() {
        assert_eq!(
            read(r#"{"dir":"event","type":"keys","task":"t1","active":false}"#),
            KeyLine::Free
        );
    }

    #[test]
    fn the_end_of_a_task_is_noticed() {
        for ending in ["done", "failed", "stopped"] {
            assert_eq!(
                read(&format!(r#"{{"dir":"event","type":"{ending}","task":"t1"}}"#)),
                KeyLine::Ended
            );
        }
    }

    #[test]
    fn other_lines_mean_nothing_here() {
        for line in [
            "Traceback",
            r#"{"dir":"event","type":"step","task":"t1","n":1,"title":"x","dry":false}"#,
            r#"{"dir":"command","type":"keys","task":"t1","active":true}"#,
            r#"{"dir":"event","type":"keys","active":true}"#,
        ] {
            assert_eq!(read(line), KeyLine::Other, "{line}");
        }
    }

    #[test]
    fn the_ready_command_matches_the_protocol() {
        let value: Value = serde_json::from_str(&ready_command("t1")).unwrap();
        assert_eq!(value, json!({ "dir": "command", "type": "keys_ready", "task": "t1" }));
    }

    #[test]
    fn esc_is_held_for_an_area_agreement_or_while_a_task_runs_and_no_step_presses_keys() {
        assert!(esc_wanted(true, false, false));
        assert!(!esc_wanted(true, false, true));
        assert!(!esc_wanted(false, false, false));
        assert!(!esc_wanted(false, false, true));
        // An area agreement keeps Esc held even while a step presses keys.
        assert!(esc_wanted(false, true, true));
        assert!(esc_wanted(true, true, true));
        assert!(esc_wanted(false, true, false));
    }
}
