//! One checked batch on the owning Drive connection. Never evaluate caller code, retry an
//! input, or return an observation, label, typed value or driver diagnostic in the report.
#[cfg(test)]
mod tests;
mod tree;

use super::action;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tree::Observation;

const REVIEW: &str =
    "Check task_status and observe before replanning. An input may already have run. Never retry blindly.";
const DRY: &str = "Not run: this is a dry run. The step was added to the plan shown to the user.";
const GUIDE: &str = "Not run: the user is being guided. The step was shown to the user to do themselves.";

pub(super) enum Next {
    Step { title: String, code: String, risky: bool },
    Wait(Duration),
    Done(Value),
}

enum Stage {
    Start,
    Initial,
    Listing,
    Input,
    Delay,
    Check(Instant),
    Poll(Instant),
    End,
}

pub(super) struct Plan {
    app: String,
    task: String,
    preview: Option<&'static str>,
    steps: Vec<Step>,
    records: Vec<Value>,
    before: Option<Observation>,
    stage: Stage,
}

struct Step {
    kind: String,
    title: String,
    target: Option<(u64, String)>,
    code: String,
    risky: bool,
    delay: Option<Duration>,
    // None means screen_change. An unchecked step is never allowed.
    expected: Option<String>,
}

fn only(value: &Value, fields: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|obj| obj.keys().all(|k| fields.contains(&k.as_str())))
}

fn text(value: &Value, limit: usize) -> Option<&str> {
    let raw = value.as_str()?;
    (!raw.trim().is_empty()
        && raw.chars().count() <= limit
        && !raw
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')))
    .then_some(raw.trim())
}

impl Step {
    fn parse(app: &str, item: &Value) -> Option<Self> {
        // The MCP schema permits null on optional input fields. Treat only those
        // nulls as absent, preserving rejection of every unknown key.
        let mut item = item.clone();
        item.as_object_mut()?.retain(|key, value| {
            !value.is_null()
                || !matches!(
                    key.as_str(),
                    "element" | "label" | "text" | "direction" | "pages" | "seconds"
                )
        });
        let fields = item.get_mut("expect")?.as_object_mut()?;
        if fields.get("text").is_some_and(Value::is_null) {
            fields.remove("text");
        }
        let kind = item["kind"].as_str()?;
        let check = &item["expect"];
        let expected = match check["kind"].as_str()? {
            "tree_text" if only(check, &["kind", "text"]) => Some(text(&check["text"], 500)?.to_owned()),
            "screen_change" if only(check, &["kind"]) => None,
            _ => return None,
        };
        let mut fields = vec!["kind", "title", "risky", "expect"];
        let mut risky = item.get("risky").map_or(Some(false), Value::as_bool)?;
        let mut target = None;
        let mut delay = None;
        let code = if kind == "wait" {
            fields.push("seconds");
            let seconds = item["seconds"].as_f64().filter(|n| *n > 0.0 && *n <= 10.0)?;
            delay = Some(Duration::from_secs_f64(seconds).max(Duration::from_nanos(1)));
            String::new()
        } else {
            fields.extend(["element", "label"]);
            let number = item["element"].as_u64()?;
            target = Some((number, text(&item["label"], 500)?.to_owned()));
            // Only SDK operations already accepted for act. No free-form code,
            // coordinates, alternate app selectors or unbound keyboard input.
            let mut action = json!({"version": 1, "app": app, "element": number, "kind": kind});
            match kind {
                "click" | "double_click" => {}
                "key" | "type" => {
                    fields.push("text");
                    // Ask on every accepted shortcut, even when a caller omits risky.
                    risky |= kind == "key" && item["text"].as_str()?.contains('+');
                    action["text"] = item["text"].clone();
                }
                "scroll" => {
                    fields.extend(["direction", "pages"]);
                    action["direction"] = item["direction"].clone();
                    if let Some(pages) = item.get("pages") {
                        action["pages"] = pages.clone();
                    }
                }
                _ => return None,
            }
            action::code(&json!({"action": action}))?
        };
        if !only(&item, &fields) {
            return None;
        }
        Some(Self {
            kind: kind.into(),
            title: text(&item["title"], 180)?.into(),
            target,
            code,
            risky,
            delay,
            expected,
        })
    }
}

impl Plan {
    pub(super) fn new(args: &Value, task: &str, mode: &str) -> Option<Self> {
        let app = text(&args["app"], 180)?;
        let raw = args["steps"].as_array()?;
        if !only(args, &["app", "steps", "request_id"]) || !tree::app_name(app) || !(1..=12).contains(&raw.len()) {
            return None;
        }
        let preview = match mode {
            "act" => None,
            "guide" => Some(GUIDE),
            "dry" => Some(DRY),
            _ => return None,
        };
        // Even an invalid final step (including an unsupported choice) rejects the whole batch.
        let steps = raw.iter().map(|v| Step::parse(app, v)).collect::<Option<Vec<_>>>()?;
        Some(Self {
            app: app.into(),
            task: task.into(),
            preview,
            steps,
            records: Vec::new(),
            before: None,
            stage: Stage::Start,
        })
    }

    fn report(&self, reason: Option<&str>) -> Value {
        let verified = self.records.iter().filter(|r| r["result"] == "ok").count();
        let complete = reason.is_none() && verified == self.steps.len() && self.preview.is_none();
        let mut result = json!({
            "task": self.task, "phase": "working", "steps": self.records, "verified": verified,
            "total": self.steps.len(), "complete": complete,
        });
        if complete {
            result["outcome"] = json!("verified");
        } else if reason.is_none() && self.preview.is_some() {
            result["outcome"] = json!("shown");
            result["note"] = json!("Shown only. Nothing ran.");
        } else {
            result["outcome"] = json!(if self.records.is_empty() {
                "not_run"
            } else {
                "incomplete"
            });
            result["reason"] = json!(reason.unwrap_or("check_not_met"));
            result["note"] = json!(REVIEW);
        }
        result
    }

    pub(super) fn interrupted(&self) -> Value {
        let mut result = self.report(Some("interrupted"));
        // An interrupted first input may have run even though no step is verified.
        if matches!(self.stage, Stage::Input | Stage::Check(_) | Stage::Poll(_)) {
            result["outcome"] = json!("incomplete");
        }
        result
    }

    fn read(&mut self, stage: Stage) -> Next {
        self.stage = stage;
        Next::Step {
            title: "Check the app window".into(),
            code: format!("computer.app({}).read(view=\"tree\", full=True)", json!(self.app)),
            risky: false,
        }
    }

    fn record(&mut self, result: &str) {
        self.records
            .push(json!({"kind": self.steps[self.records.len()].kind, "result": result}));
    }

    fn send(&mut self) -> Next {
        while let Some(step) = self.steps.get_mut(self.records.len()) {
            if let Some(delay) = step.delay {
                if self.preview.is_some() {
                    self.record("shown");
                    continue;
                }
                self.stage = Stage::Delay;
                return Next::Wait(delay);
            }
            if !self.before.as_ref().is_some_and(|obs| obs.current(step)) {
                self.record("target changed");
                return Next::Done(self.report(Some("check_not_met")));
            }
            self.stage = Stage::Input;
            return Next::Step {
                title: step.title.clone(),
                code: step.code.clone(),
                risky: step.risky,
            };
        }
        Next::Done(self.report(None))
    }

    fn check(&mut self) -> Next {
        let ms = if self.steps[self.records.len()].expected.is_some() {
            2500
        } else {
            2000
        };
        self.read(Stage::Check(Instant::now() + Duration::from_millis(ms)))
    }

    pub(super) fn advance(&mut self, reply: Option<&Value>) -> Next {
        // Consume the continuation first. Neither a failed read nor a second call can resend input.
        let stage = std::mem::replace(&mut self.stage, Stage::End);
        match (stage, reply) {
            (Stage::Start, None) => self.read(Stage::Initial),
            (Stage::Delay, None) => self.check(),
            (Stage::Poll(deadline), None) if Instant::now() < deadline => self.read(Stage::Check(deadline)),
            (Stage::Poll(_), None) => {
                self.record("check failed");
                Next::Done(self.report(Some("check_not_met")))
            }
            (Stage::Initial, Some(reply)) => {
                let Some(obs) = Observation::read(reply, &self.app) else {
                    return Next::Done(self.report(Some("incomplete_observation")));
                };
                self.before = Some(obs);
                self.stage = Stage::Listing;
                Next::Step {
                    title: "Check the app window".into(),
                    code: format!("print(computer.list_windows(app_name={}))", json!(self.app)),
                    risky: false,
                }
            }
            (Stage::Listing, Some(reply)) => {
                let Some(obs) = &self.before else {
                    return Next::Done(self.interrupted());
                };
                if !obs.visible(reply) {
                    return Next::Done(self.report(Some("not_on_screen")));
                }
                for step in &mut self.steps {
                    if !obs.bind(step) {
                        return Next::Done(self.report(Some("element_label")));
                    }
                }
                self.send()
            }
            (Stage::Input, Some(reply)) => {
                if let Some(note) = self.preview {
                    if reply["outcome"] == "not_run" && reply["note"] == note && reply["is_error"] == false {
                        self.record("shown");
                        return self.send();
                    }
                } else if ran(reply) {
                    return self.check();
                }
                self.record(if reply["outcome"] == "not_run" {
                    "refused"
                } else {
                    "failed"
                });
                Next::Done(self.report(Some("review")))
            }
            (Stage::Check(deadline), Some(reply)) => {
                let Some(after) = Observation::read(reply, &self.app) else {
                    self.record("ran, check unread");
                    return Next::Done(self.report(Some("incomplete_observation")));
                };
                let Some(before) = &self.before else {
                    return Next::Done(self.interrupted());
                };
                let expected = self.steps[self.records.len()].expected.as_deref();
                if before.window == after.window && Instant::now() < deadline {
                    if before.changed(&after, expected) {
                        self.before = Some(after);
                        self.record("ok");
                        return self.send();
                    }
                    self.stage = Stage::Poll(deadline);
                    return Next::Wait(
                        Duration::from_millis(150).min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
                self.record("check failed");
                Next::Done(self.report(Some("check_not_met")))
            }
            _ => Next::Done(self.interrupted()),
        }
    }
}

fn ran(reply: &Value) -> bool {
    reply["outcome"] == "ran" && reply["is_error"] == false && reply["note"] == ""
}
