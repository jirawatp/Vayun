//! One checked batch on the owning Drive connection. Never evaluate caller code, retry an
//! input, or return an observation, label, typed value or driver diagnostic in the report.
mod advice;
mod choice;
mod local;
mod picture;
mod risk;
mod status;
#[cfg(test)]
mod tests;
mod tree;

use super::{action, scrub::Scrubber};
pub(super) use advice::Selection;
use choice::Item;
pub(crate) use local::{LocalProposal, VisualBatch};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tree::Observation;

const REVIEW: &str =
    "Check task_status and observe before replanning. An input may already have run. Never retry blindly.";
pub(crate) const DRY: &str = "Not run: this is a dry run. The step was added to the plan shown to the user.";
pub(crate) const GUIDE: &str = "Not run: the user is being guided. The step was shown to the user to do themselves.";

/// Stands in recognized text of a window that was first asked for its controls.
pub(crate) const RECOGNIZED: &str =
    "Source: text recognized in the window's picture (OCR). The app reports no complete list of its controls.";

/// The same with **Visible pixels only**: nobody asked the app, and a plan gets
/// the rules for a window that is known from its picture alone.
pub(crate) const PIXELS: &str = "Source: text recognized in the window's picture (OCR). \"Visible pixels only\" is on, so no app is asked for its controls.";
/// Why such a plan did not start, with what would.
const TEXT_NEEDED: &str = "Nothing ran. \"Visible pixels only\" is on, and a changed picture does not prove that a step which submits, sends, pays, deletes or confirms went through. Give such a step, and the keys Return and Space, an expect of kind tree_text with the text that must appear.";
const LABELS: &str = "Nothing ran. \"Visible pixels only\" is on, so there are no controls, roles or states. A label is exactly the recognized text of the last read, and a switch needs an expect of kind tree_text.";

/// Starts the line under the header when the numbers are real controls.
pub(crate) const CONTROLS: &str = "Source: the controls that the app reports to Windows (UI Automation).";

/// Follows `CONTROLS` when other windows can lie over this one.
pub(crate) const COVERED: &str = " This is a background window.";

// OCR has no trusted control roles. Only these exact, standalone messages
// can enter the status path. Keep this list independent of classifier training.
pub(crate) fn visual_status(label: &str) -> bool {
    const WORDS: &[&str] = &[
        "ready",
        "saved",
        "complete",
        "completed",
        "done",
        "success",
        "loading",
        "working",
        "processing",
        "saving",
        "submitting",
        "uploading",
        "downloading",
        "updating",
        "syncing",
        "connecting",
        "error",
        "failed",
        "พร้อม",
        "พร้อมใช้งาน",
        "สำเร็จ",
        "บันทึกสำเร็จ",
        "เสร็จสิ้น",
        "กำลังโหลด",
        "กำลังประมวลผล",
        "กำลังบันทึก",
        "กำลังอัปโหลด",
        "กำลังดาวน์โหลด",
        "กำลังเชื่อมต่อ",
        "ข้อผิดพลาด",
        "เกิดข้อผิดพลาด",
        "บันทึกไม่สำเร็จ",
        "ไม่พร้อม",
    ];
    WORDS.iter().any(|word| label.eq_ignore_ascii_case(word))
}

#[derive(Clone, Copy)]
pub(super) enum Query {
    Vision,
    Status,
}

pub(super) enum Next {
    Ask {
        query: Query,
        fields: Value,
        until: Instant,
    },
    Step {
        title: String,
        code: String,
        risky: bool,
    },
    Wait(Duration),
    Done(Value),
}

enum Stage {
    Start,
    Initial,
    Listing,
    Image,
    Selecting(picture::Fingerprint),
    Recapture(picture::Fingerprint),
    Recheck,
    Advice(Instant, Option<Instant>),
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
    steps: Vec<Item>,
    pub(super) selection: Selection,
    typed: Vec<String>,
    hints: advice::Hints,
    records: Vec<Value>,
    past: risk::Past,
    before: Option<Observation>,
    stage: Stage,
}

struct Step {
    kind: String,
    title: String,
    target: Option<(u64, String)>,
    code: String,
    risky: bool,
    /// Its author marked it, or its key presses a button. Its words are read only where they count.
    commits: bool,
    key: risk::Key,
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
        let title = text(&item["title"], 180)?;
        let commits = risk::commits(kind, item["text"].as_str().unwrap_or_default(), risky);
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
                    if !action::one_line(&item["text"]) {
                        return None;
                    }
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
            title: title.into(),
            target,
            code,
            risky,
            commits,
            key: risk::Key::of(kind, item["text"].as_str().unwrap_or_default()),
            delay,
            expected,
        })
    }
}

impl Plan {
    #[cfg(test)]
    fn new(args: &Value, task: &str, mode: &str) -> Option<Self> {
        Self::configured(args, task, mode, Selection::Off, &Scrubber::fixture())
    }

    pub(super) fn configured(
        args: &Value,
        task: &str,
        mode: &str,
        selection: Selection,
        scrub: &Scrubber,
    ) -> Option<Self> {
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
        let (steps, typed) = if let Selection::External {
            provider,
            model,
            address,
            vision,
        } = &selection
        {
            // Validate once, then require exact saved settings at every transition.
            crate::decision::validate(provider, address, model).ok()?;
            choice::parse(app, raw, preview.is_none() && *vision, scrub)?
        } else {
            // No external sharing. Avoid retaining extra copies of typed input.
            let steps = raw
                .iter()
                .map(|v| Step::parse(app, v).map(Item::Action))
                .collect::<Option<Vec<_>>>()?;
            (steps, Vec::new())
        };
        Some(Self {
            app: app.into(),
            task: task.into(),
            preview,
            steps,
            typed,
            selection,
            hints: advice::Hints::default(),
            records: Vec::new(),
            past: risk::Past::default(),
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
            let pixels = self.before.as_ref().is_some_and(|seen| seen.pixels) && self.records.is_empty();
            result["note"] = json!(match reason {
                Some("needs_tree_text") => TEXT_NEEDED,
                Some("element_label") if pixels => LABELS,
                _ => REVIEW,
            });
        }
        result
    }

    pub(super) fn interrupted(&self) -> Value {
        let mut result = self.report(Some("interrupted"));
        // An interrupted first input may have run even though no step is verified.
        if matches!(
            self.stage,
            Stage::Input | Stage::Check(_) | Stage::Poll(_) | Stage::Advice(..)
        ) {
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
        let kind = match &self.steps[self.records.len()] {
            Item::Action(step) => step.kind.as_str(),
            Item::Visual(_) => "choose",
        };
        let mut record = json!({"kind":kind,"result":result});
        self.hints.finish(&mut record);
        self.records.push(record);
    }

    fn send(&mut self) -> Next {
        while let Some(item) = self.steps.get_mut(self.records.len()) {
            let Item::Action(step) = item else {
                return self.capture(Stage::Image);
            };
            if let Some(delay) = step.delay {
                if self.preview.is_some() {
                    self.record("shown");
                    continue;
                }
                self.stage = Stage::Delay;
                return Next::Wait(delay);
            }
            let Some(seen) = self.before.as_ref().filter(|obs| obs.current(step)) else {
                self.record("target changed");
                return Next::Done(self.report(Some("check_not_met")));
            };
            step.risky |= risk::of(step, &self.past, seen).is_some();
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
        let Item::Action(step) = &self.steps[self.records.len()] else {
            return Next::Done(self.interrupted());
        };
        let ms = if step.expected.is_some() { 2500 } else { 2000 };
        self.read(Stage::Check(Instant::now() + Duration::from_millis(ms)))
    }

    // Only time spent awaiting the person's approval for an in-progress
    // native verification read is excluded. Never revive an expired check.
    pub(super) fn credit_approval(&mut self, delay: Duration) {
        let Stage::Check(deadline) = &mut self.stage else {
            return;
        };
        if self.before.as_ref().is_some_and(Observation::approved)
            && Instant::now().checked_sub(delay).is_some_and(|start| start < *deadline)
        {
            if let Some(extended) = deadline.checked_add(delay) {
                *deadline = extended;
            }
        }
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
                let Some(obs) = Observation::read(reply, &self.app, self.selection != Selection::Off) else {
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
                    if let Item::Action(step) = step {
                        if !obs.bind(step) {
                            return Next::Done(self.report(Some("element_label")));
                        }
                        // The options of a visual choice always expect text.
                        if self.preview.is_none() && risk::unproven(step, obs) {
                            return Next::Done(self.report(Some("needs_tree_text")));
                        }
                    }
                }
                self.send()
            }
            (Stage::Image, Some(reply)) => self.choose(reply),
            (Stage::Selecting(frame), Some(reply)) => self.selected(reply, frame),
            (Stage::Recapture(frame), Some(reply)) => {
                if self.fingerprint(reply).as_ref() != Some(&frame) {
                    return Next::Done(self.report(Some("vision_window_changed")));
                }
                self.read(Stage::Recheck)
            }
            (Stage::Recheck, Some(reply)) => {
                if self.before.as_ref().is_some_and(|old| old.identical_read(reply)) {
                    // send still checks the selected target and risk before issuing input.
                    return self.send();
                }
                let Some(fresh) = Observation::read(reply, &self.app, self.selection != Selection::Off) else {
                    return Next::Done(self.report(Some("vision_window_changed")));
                };
                if !self.before.as_ref().is_some_and(|old| old.same_document(&fresh)) {
                    return Next::Done(self.report(Some("vision_window_changed")));
                }
                self.before = Some(fresh);
                self.send()
            }
            (Stage::Advice(deadline, started), Some(reply)) => {
                // The request deadline is enforced by the MCP transport. Only
                // credit time actually spent waiting, never the whole allowance.
                let deadline = started.map_or(deadline, |at| deadline + at.elapsed());
                self.advised(reply, deadline)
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
                let Some(after) = Observation::read(reply, &self.app, self.selection != Selection::Off) else {
                    self.record("ran, check unread");
                    return Next::Done(self.report(Some("incomplete_observation")));
                };
                let Some(before) = &self.before else {
                    return Next::Done(self.interrupted());
                };
                if before.same_window(&after) && Instant::now() < deadline {
                    let Item::Action(step) = &self.steps[self.records.len()] else {
                        return Next::Done(self.interrupted());
                    };
                    let changed = before.changed(&after, step.expected.as_deref());
                    if let Some(next) = self.advise(&after, deadline) {
                        return next;
                    }
                    if changed {
                        if let Item::Action(step) = &self.steps[self.records.len()] {
                            self.past.passed(step, &after);
                        }
                        self.before = Some(after);
                        self.record("ok");
                        return self.send();
                    }
                    return self.poll(deadline);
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
