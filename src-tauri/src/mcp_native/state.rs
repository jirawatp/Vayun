//! Views of the progress events allowed through by RemoteHub. Receiving a broadcast
//! never grants permission to answer a form on behalf of the initiating client.

use super::scrub::Scrubber;
use serde_json::{json, Value};

const HISTORY: usize = 20;
const MAX_STEPS: usize = 1024;
const MAX_TITLE_BYTES: usize = 1024;
const MAX_TEXT_BYTES: usize = 64 * 1024;
const LOST: &str = "The connection to Vayun was lost";
const RUNNING: &str = "Still running. Call task_status to check on it, or stop to end it.";

pub(super) fn valid_id(task: &str) -> bool {
    task.len() <= 256 && !task.trim().is_empty()
}

struct View {
    task: String,
    owned: bool,
    phase: &'static str,
    steps: Vec<String>,
    detail: Option<String>,
}

impl View {
    fn new(task: &str) -> Self {
        Self {
            task: task.to_owned(),
            owned: false,
            phase: "working",
            steps: Vec::new(),
            detail: None,
        }
    }

    fn finished(&self) -> bool {
        matches!(self.phase, "done" | "failed" | "stopped" | "lost")
    }

    fn report(&self, outcome: bool) -> Value {
        let mut result = json!({"task": self.task, "steps": self.steps});
        if outcome && self.finished() {
            result["outcome"] = self.phase.into();
        } else {
            result["phase"] = self.phase.into();
            if outcome {
                result["outcome"] = "still_running".into();
                result["note"] = RUNNING.into();
            }
        }
        if let Some(text) = &self.detail {
            let key = match self.phase {
                "done" => "summary",
                "failed" | "lost" => "failure",
                _ => "waiting_for",
            };
            result[key] = Value::String(text.clone());
        }
        result
    }
}

#[derive(Default)]
pub(super) struct State {
    // Preserve creation order even if a previous task reports late.
    views: Vec<View>,
    current: usize,
}

impl State {
    fn select(&mut self, task: &str) -> &mut View {
        self.current = if let Some(index) = self.views.iter().position(|v| v.task == task) {
            index
        } else {
            if self.views.len() == HISTORY {
                self.views.remove(0);
            }
            self.views.push(View::new(task));
            self.views.len() - 1
        };
        &mut self.views[self.current]
    }

    pub(super) fn accepted(&mut self, task: &str) {
        // Events can precede the acceptance, including the final event.
        if valid_id(task) {
            self.select(task).owned = true;
        }
    }

    pub(super) fn apply(&mut self, event: &Value, scrub: &Scrubber) {
        let (Some(task), Some(kind)) = (event["task"].as_str(), event["type"].as_str()) else {
            return;
        };
        if event["dir"] != "event" || !valid_id(task) {
            return;
        }
        let phase = match kind {
            "thinking" | "step" | "guide" | "resumed" => "working",
            "confirm" => "waiting_for_user",
            "paused" => "paused",
            "done" => "done",
            "failed" => "failed",
            "stopped" => "stopped",
            _ => return,
        };
        let view = self.select(task);
        if view.finished() {
            if kind != "thinking" {
                return;
            }
            // A follow-up from the overlay can reuse an id. Drop the previous run's
            // details and ownership even if the new events contain no text.
            *view = View::new(task);
        }
        // A step already in flight can arrive after the person pauses the task.
        if matches!(kind, "step" | "guide") {
            if view.steps.len() < MAX_STEPS {
                view.steps
                    .push(clean(&event["title"], scrub, MAX_TITLE_BYTES).unwrap_or_default());
            } else if view.steps.len() == MAX_STEPS {
                view.steps.push("[additional steps omitted]".into());
            }
        }
        if view.phase == "paused" && !matches!(kind, "paused" | "resumed" | "done" | "failed" | "stopped") {
            return;
        }
        // Local tasks arrive without text. Do not infer any fields from the
        // original request, a preview, a screen label or a non-string value.
        let text = |key: &str| clean(&event[key], scrub, MAX_TEXT_BYTES);
        view.phase = phase;
        view.detail = match kind {
            "confirm" => text("question"),
            "paused" => text("reason"),
            "done" => text("summary"),
            "failed" => match text("detail").filter(|detail| !detail.is_empty()) {
                Some(detail) => Some(format!("{} ({detail})", text("reason").unwrap_or_default())),
                None => text("reason"),
            },
            _ => None,
        };
    }

    pub(super) fn lost(&mut self) {
        for view in &mut self.views {
            if !view.finished() {
                view.phase = "lost";
                view.detail = Some(LOST.into());
            }
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.views.get(self.current).is_some_and(|v| !v.finished())
    }

    pub(super) fn eligible(&self, task: &str) -> bool {
        self.views
            .get(self.current)
            .is_some_and(|v| v.task == task && v.owned && matches!(v.phase, "working" | "waiting_for_user"))
    }

    // A skipped input can end at step_result without a subsequent thinking event.
    // Only the matched step can clear its own confirmation. Never resume a pause.
    pub(super) fn answered(&mut self, task: &str) {
        if let Some(v) = self
            .views
            .get_mut(self.current)
            .filter(|v| v.task == task && v.owned && v.phase == "waiting_for_user")
        {
            v.phase = "working";
            v.detail = None;
        }
    }

    pub(super) fn phase(&self, task: &str) -> &'static str {
        self.views.iter().find(|v| v.task == task).map_or("lost", |v| v.phase)
    }

    pub(super) fn status(&self) -> Value {
        self.views
            .get(self.current)
            .map_or_else(|| json!({"phase":"idle"}), |v| v.report(false))
    }

    pub(super) fn finished(&self, task: &str) -> bool {
        // Eviction also ends a wait. Never substitute a different task's result.
        self.views.iter().find(|v| v.task == task).is_none_or(View::finished)
    }

    pub(super) fn outcome(&self, task: &str) -> Value {
        match self.views.iter().find(|v| v.task == task) {
            Some(view) => view.report(true),
            None => json!({"task":task,"outcome":"lost","steps":[],"failure":LOST}),
        }
    }
}

fn clean(value: &Value, scrub: &Scrubber, limit: usize) -> Option<String> {
    let raw = value.as_str()?;
    if raw.len() <= limit {
        let text = scrub.text(raw);
        if text.len() <= limit {
            return Some(text);
        }
    }
    // Never slice a secret into an unrecognizable fragment before scrubbing.
    Some("[text omitted]".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(kind: &str) -> Value {
        json!({"dir":"event", "type":kind, "task":"a"})
    }

    #[test]
    fn local_progress_exposes_only_the_fields_the_hub_shared() {
        let mut state = State::default();
        let scrub = Scrubber::fixture();
        for event in [
            json!({"dir":"reply","type":"done","task":"a"}),
            json!({"dir":"event","type":"confirm","task":2}),
            json!({"dir":"event","type":"thinking","task":" "}),
            progress("heard"),
        ] {
            state.apply(&event, &scrub);
        }
        assert_eq!(state.status(), json!({"phase":"idle"}));
        for (kind, phase) in [
            ("confirm", "waiting_for_user"),
            ("paused", "paused"),
            ("failed", "failed"),
        ] {
            state.apply(&progress(kind), &scrub);
            assert_eq!(state.status(), json!({"task":"a","phase":phase,"steps":[]}));
            assert!(!state.eligible("a"));
        }
    }

    #[test]
    fn early_progress_is_retained_but_ownership_requires_acceptance() {
        let mut state = State::default();
        let scrub = Scrubber::fixture();
        let mut event = progress("guide");
        event["title"] = "Read /Users/Example/notes.txt".into();
        state.apply(&event, &scrub);
        assert!(!state.eligible("a"));
        state.accepted("a");
        let mut question = progress("confirm");
        question["question"] = "Save?".into();
        question["preview"] = "never shared".into();
        state.apply(&question, &scrub);
        assert!(state.busy() && state.eligible("a"));
        assert_eq!(
            state.outcome("a"),
            json!({"task":"a","steps":["Read ~/notes.txt"],"outcome":"still_running","phase":"waiting_for_user",
                   "waiting_for":"Save?", "note":RUNNING})
        );
        state.apply(&progress("paused"), &scrub);
        state.apply(&progress("thinking"), &scrub);
        state.apply(&question, &scrub);
        assert!(!state.eligible("a"));
        assert_eq!(state.status()["phase"], "paused");
        state.apply(&progress("resumed"), &scrub);
        assert!(state.eligible("a"));
        assert!(state.status().get("waiting_for").is_none());
    }

    #[test]
    fn outcomes_are_bound_to_the_accepted_task_even_across_disconnects() {
        let mut state = State::default();
        let scrub = Scrubber::fixture();
        state.accepted("a");
        let mut step = progress("step");
        step["title"] = "Open".into();
        state.apply(&step, &scrub);
        state.apply(
            &json!({"dir":"event","type":"done","task":"b","summary":"Saved"}),
            &scrub,
        );
        assert!(!state.eligible("a") && !state.finished("a"));
        state.lost();
        assert!(state.finished("a") && !state.busy());
        assert_eq!(
            state.outcome("a"),
            json!({"task":"a","steps":["Open"],"outcome":"lost","failure":LOST})
        );
        assert_eq!(
            state.status(),
            json!({"task":"b","steps":[],"phase":"done","summary":"Saved"})
        );
    }

    #[test]
    fn terminal_events_end_forms_and_follow_ups_clear_old_details() {
        let mut state = State::default();
        let scrub = Scrubber::fixture();
        state.accepted("a");
        let mut failed = progress("failed");
        failed["reason"] = "Missing".into();
        failed["detail"] = "/home/Example/input.pdf".into();
        state.apply(&failed, &scrub);
        state.apply(&progress("resumed"), &scrub);
        assert_eq!(
            state.outcome("a"),
            json!({"task":"a","outcome":"failed","steps":[],"failure":"Missing (~/input.pdf)"})
        );
        state.apply(&progress("thinking"), &scrub);
        assert_eq!(state.status(), json!({"task":"a","phase":"working","steps":[]}));
        assert!(!state.eligible("a"));
        state.apply(&progress("stopped"), &scrub);
        assert_eq!(state.outcome("a"), json!({"task":"a","steps":[],"outcome":"stopped"}));
    }

    #[test]
    fn oversized_text_and_old_views_do_not_build_up() {
        let mut state = State::default();
        let scrub = Scrubber::fixture();
        let mut step = progress("step");
        step["title"] = "x".repeat(MAX_TITLE_BYTES + 1).into();
        for _ in 0..MAX_STEPS + 5 {
            state.apply(&step, &scrub);
        }
        assert_eq!(state.views[0].steps.len(), MAX_STEPS + 1);
        assert_eq!(state.views[0].steps[0], "[text omitted]");
        for index in 0..HISTORY {
            state.accepted(&index.to_string());
        }
        assert_eq!(state.views.len(), HISTORY);
        assert!(state.finished("a"));
        assert_eq!(state.outcome("a")["outcome"], "lost");
    }
}
