//! After a stop the page gives the next request an id of its own, so nothing
//! the stopped task still says can reach it, and names that task beside it.
//! From here on the conversation has the new id, for the Agent and for what
//! was kept of it. The name itself goes to no selector and no worker, so each
//! of them checks the request like any other follow-up.
#[cfg(all(windows, feature = "native-runtime"))]
use super::Admission;
use serde_json::Value;

/// The task a new request goes on from, and the line without its name.
pub(super) fn named(line: &str) -> Option<(String, String)> {
    if !line.contains("previous_task") {
        return None;
    }
    let mut command = crate::mcp_native::parse_json(line.as_bytes())?;
    if command["dir"] != "command" || command["type"] != "follow_up" || command.get("steer").is_some() {
        return None;
    }
    let Value::String(before) = command.as_object_mut()?.remove("previous_task")? else {
        return None;
    };
    let id = !before.is_empty() && before.len() <= 256 && !before.chars().any(char::is_control);
    id.then(|| (before, command.to_string()))
}

/// Only while no task runs, and only for the person's own request.
#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn rename(admission: &mut Admission, before: &str, command: &Value) {
    let Some(task) = command["task"].as_str().filter(|task| *task != before) else {
        return;
    };
    if admission.task.as_deref() == Some(before) {
        admission.task = Some(task.to_owned());
    }
    crate::native_agent::conversation::renamed(before, task);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_new_request_can_name_the_task_it_goes_on_from() {
        let fixture = include_str!("../../../protocol/fixtures.jsonl")
            .lines()
            .find(|line| line.contains("previous_task"))
            .unwrap();
        let (before, plain) = named(fixture).unwrap();
        assert_eq!(before, "t1");
        let mut expected: Value = serde_json::from_str(fixture).unwrap();
        expected.as_object_mut().unwrap().remove("previous_task");
        assert_eq!(serde_json::from_str::<Value>(&plain).unwrap(), expected);
        assert!(named(&plain).is_none());
        for (key, value) in [
            ("type", json!("start")),
            ("dir", json!("event")),
            ("steer", json!(true)),
            ("previous_task", json!("")),
            ("previous_task", json!(1)),
            ("previous_task", json!("a\nb")),
            ("previous_task", json!("x".repeat(257))),
        ] {
            let mut other: Value = serde_json::from_str(fixture).unwrap();
            other[key] = value;
            assert!(named(&other.to_string()).is_none(), "{key}");
        }
    }
}
