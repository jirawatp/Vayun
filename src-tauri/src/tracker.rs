//! Knows which task is live by watching the lines that pass, so that a worker
//! that dies mid-task is reported as a failure instead of a pill stuck on Working.

use serde_json::{json, Value};

#[derive(Debug, Default)]
pub struct TaskTracker {
    live: Option<String>,
}

const STARTS: [&str; 3] = ["start", "follow_up", "drive"];
const ENDINGS: [&str; 3] = ["done", "failed", "stopped"];

fn kind_and_task(line: &str) -> Option<(String, String)> {
    let value: Value = serde_json::from_str(line).ok()?;
    Some((
        value.get("type")?.as_str()?.to_string(),
        value.get("task")?.as_str()?.to_string(),
    ))
}

/// A `follow_up` typed while the task ran: an instruction for that run, which the worker never starts a run for.
fn steers(line: &str) -> bool {
    serde_json::from_str::<Value>(line).is_ok_and(|value| value.get("steer").and_then(Value::as_bool) == Some(true))
}

impl TaskTracker {
    /// Call with every command line handed to the worker.
    pub fn sent(&mut self, line: &str) {
        if let Some((kind, task)) = kind_and_task(line) {
            if STARTS.contains(&kind.as_str()) && !steers(line) {
                self.live = Some(task);
            }
        }
    }

    /// Call with every line the worker writes.
    pub fn received(&mut self, line: &str) {
        if let Some((kind, task)) = kind_and_task(line) {
            if ENDINGS.contains(&kind.as_str()) && self.live.as_deref() == Some(task.as_str()) {
                self.live = None;
            }
        }
    }

    pub fn is_busy(&self) -> bool {
        self.live.is_some()
    }

    /// The `failed` event for the live task, if there is one. The task is then over.
    pub fn failure(&mut self, reason: &str) -> Option<String> {
        let task = self.live.take()?;
        let event = json!({
            "dir": "event",
            "type": "failed",
            "task": task,
            "reason": reason,
            "detail": "something may have changed; check the app",
        });
        Some(event.to_string())
    }

    /// The `stopped` event for a live task that nobody asked for in full, if there is one. The task is then over.
    pub fn withdrawal(&mut self) -> Option<String> {
        let task = self.live.take()?;
        Some(json!({"dir": "event", "type": "stopped", "task": task, "withdrawn": true}).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = r#"{"dir":"command","type":"start","task":"t1","text":"x","mode":"act"}"#;

    fn failure(line: &str) -> Value {
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn nothing_to_report_when_no_task_was_started() {
        assert_eq!(TaskTracker::default().failure("Agent stopped unexpectedly"), None);
    }

    #[test]
    fn reports_the_live_task_as_failed() {
        let mut tracker = TaskTracker::default();
        tracker.sent(START);
        let event = failure(&tracker.failure("Agent stopped unexpectedly").unwrap());
        assert_eq!(event["dir"], "event");
        assert_eq!(event["type"], "failed");
        assert_eq!(event["task"], "t1");
        assert_eq!(event["reason"], "Agent stopped unexpectedly");
        assert_eq!(event["detail"], "something may have changed; check the app");
    }

    #[test]
    fn reports_a_failure_only_once() {
        let mut tracker = TaskTracker::default();
        tracker.sent(START);
        tracker.failure("gone");
        assert_eq!(tracker.failure("gone"), None);
    }

    #[test]
    fn a_follow_up_makes_the_task_live_again() {
        let mut tracker = TaskTracker::default();
        tracker.sent(START);
        tracker.received(r#"{"dir":"event","type":"done","task":"t1","summary":"ok","steps":1}"#);
        tracker.sent(r#"{"dir":"command","type":"follow_up","task":"t1","text":"more"}"#);
        assert!(tracker.failure("gone").is_some());
    }

    #[test]
    fn words_typed_while_the_task_ran_do_not_make_it_live_again() {
        let mut tracker = TaskTracker::default();
        tracker.sent(START);
        tracker.received(r#"{"dir":"event","type":"done","task":"t1","summary":"ok","steps":1}"#);
        tracker.sent(r#"{"dir":"command","type":"follow_up","task":"t1","text":"more","steer":true}"#);
        assert!(!tracker.is_busy());
    }

    #[test]
    fn a_driven_task_is_live_until_it_ends() {
        let mut tracker = TaskTracker::default();
        tracker.sent(r#"{"dir":"command","type":"drive","task":"t1","text":"x","mode":"act"}"#);
        assert!(tracker.is_busy());
        tracker.received(r#"{"dir":"event","type":"done","task":"t1","summary":"ok","steps":1}"#);
        assert!(!tracker.is_busy());
    }

    #[test]
    fn a_finished_task_is_no_longer_live() {
        for ending in ["done", "failed", "stopped"] {
            let mut tracker = TaskTracker::default();
            tracker.sent(START);
            tracker.received(&format!(r#"{{"dir":"event","type":"{ending}","task":"t1"}}"#));
            assert_eq!(tracker.failure("gone"), None, "{ending}");
        }
    }

    #[test]
    fn a_step_keeps_the_task_live() {
        let mut tracker = TaskTracker::default();
        tracker.sent(START);
        tracker.received(r#"{"dir":"event","type":"step","task":"t1","n":1,"title":"x","dry":false}"#);
        assert!(tracker.failure("gone").is_some());
    }

    #[test]
    fn an_ending_for_another_task_is_ignored() {
        let mut tracker = TaskTracker::default();
        tracker.sent(START);
        tracker.received(r#"{"dir":"event","type":"done","task":"old","summary":"","steps":0}"#);
        assert!(tracker.failure("gone").is_some());
    }

    #[test]
    fn is_busy_while_a_task_is_live() {
        let mut tracker = TaskTracker::default();
        assert!(!tracker.is_busy());
        tracker.sent(START);
        assert!(tracker.is_busy());
        tracker.received(r#"{"dir":"event","type":"stopped","task":"t1"}"#);
        assert!(!tracker.is_busy());
    }

    #[test]
    fn lines_that_are_not_json_are_ignored() {
        let mut tracker = TaskTracker::default();
        tracker.sent("not json");
        tracker.received("Traceback");
        assert_eq!(tracker.failure("gone"), None);
    }
}
