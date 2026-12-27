//! Demo simulator. Keep this path independent of Desktop, OCR, planner
//! credentials, frame leases, focus changes and OS input acknowledgements.
use super::*;
use std::collections::{hash_map::RandomState, HashMap};
use std::hash::BuildHasher;

const MOVED: &str = "Not run: the pointer or screen moved. Use observe to check the target before pressing.";
const FOCUS: &str = "Not run: focus may have changed. Use observe to check where the keys will go.";
const UNTARGETED: &str = "No verified foreground target. Use a named app for this simulated key or text step.";
const UNKNOWN: &str = "Not run: the previous result is uncertain. Use observe to check what happened before acting.";

fn observation(action: &Value) -> bool {
    action["kind"] == READ
        && action.get("element").is_none()
        && ((action.get("view").is_none() && action["full"] != false)
            || (action["view"] == "tree" && action["full"] == true && action.get("app").is_some()))
}

#[derive(Default)]
struct Changes {
    moved: bool,
    focus: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Target {
    Desktop,
    App(u64),
}

enum Effect {
    Observation(Target),
    Input(Target),
    Other,
}

struct Pending {
    effect: Effect,
    id: String,
    text: String,
    due: Instant,
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct Demo {
    pending: Option<Pending>,
    // Only retain task-local hashes for targets whose focus or position
    // changed. Each repeat still requires a distinct confirmation.
    salt: RandomState,
    targets: HashMap<Target, Changes>,
    uncertain: Option<Target>,
}

impl Demo {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn timeout(&self) -> Option<Duration> {
        let pending = self.pending.as_ref()?;
        if pending.cancelled.load(Ordering::Acquire) {
            return None;
        }
        Some(pending.due.saturating_duration_since(Instant::now()))
    }

    pub(super) fn rebind(&mut self, token: &Arc<AtomicBool>) {
        if let Some(pending) = self.pending.as_mut() {
            pending.cancelled = token.clone();
        }
    }

    pub(super) fn abort(&mut self) -> Option<String> {
        let pending = self.pending.take()?;
        // A cancelled prompt never dispatched. A simulated input already
        // shown as a step needs an observation before another input.
        if let Effect::Input(target) = pending.effect {
            self.uncertain = Some(target);
        }
        Some(pending.id)
    }

    pub(super) fn result(&mut self, now: Instant) -> Option<(String, String)> {
        let pending = self.pending.as_ref()?;
        if now < pending.due || pending.cancelled.load(Ordering::Acquire) {
            return None;
        }
        let pending = self.pending.take()?;
        // A read interrupted before its reply cannot verify a target.
        if let Effect::Observation(target) = pending.effect {
            if target == Target::Desktop {
                self.targets.clear();
                self.uncertain = None;
            } else {
                self.targets.remove(&Target::Desktop);
                self.targets.remove(&target);
                if self.uncertain == Some(Target::Desktop) || self.uncertain == Some(target) {
                    self.uncertain = None;
                }
            }
        }
        Some((pending.id, pending.text))
    }

    fn refusal(&self, action: &Value) -> Option<&'static str> {
        match action["kind"].as_str()? {
            "type" | "key" if action.get("app").is_none() => Some(UNTARGETED),
            "type" | "key" if action.get("element").is_none() && self.targets.values().any(|x| x.focus) => Some(FOCUS),
            "click" | "double_click" | "right_click" | "drag" if self.targets.values().any(|x| x.moved) => Some(MOVED),
            _ => None,
        }
    }

    fn record(&mut self, action: &Value) -> Effect {
        let target = action["app"]
            .as_str()
            .map_or(Target::Desktop, |s| Target::App(self.salt.hash_one(s.to_lowercase())));
        match action["kind"].as_str().unwrap_or_default() {
            READ if observation(action) => return Effect::Observation(target),
            READ | LIST => return Effect::Other,
            "point" | "scroll" => self.targets.entry(target).or_default().moved = true,
            "click" | "double_click" | "right_click" | "key" => self.targets.entry(target).or_default().focus = true,
            "drag" => {
                let entry = self.targets.entry(target).or_default();
                entry.focus = true;
                entry.moved = true;
            }
            _ => {}
        }
        Effect::Input(target)
    }
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn simulated_step(
        &mut self,
        task: &mut Task,
        msg: &Value,
        id: &str,
        source: &str,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        let Route::DemoDrive(demo) = &task.route else {
            return self.refuse(task, Some(id), INVALID);
        };
        // run_plan's window guard is a literal read. Echo the simulation,
        // never invent a foreground title that might satisfy a real check.
        let listing = msg["risky"] == false && plan_window(source).is_some();
        let mut data = if listing {
            json!({"version":1,"kind":"list_apps"})
        } else if let Some(data) = action::decode(source) {
            data
        } else {
            return self.refuse(task, Some(id), INVALID);
        };
        if demo.uncertain.is_some() {
            if !observation(&data) {
                return self.refuse(task, Some(id), UNKNOWN);
            }
            data["full"] = json!(true);
        }
        let code = if listing {
            source.to_owned()
        } else if let Some(code) = action::render(&data) {
            code
        } else {
            return self.refuse(task, Some(id), INVALID);
        };
        let title = self.scrubber.text(field(msg, "title", 256).unwrap_or("Demo step"));
        let read = matches!(data["kind"].as_str(), Some(READ | LIST));
        if !read && task.mode != "act" {
            self.preview(task, Some(id), &title);
            return true;
        }
        if let Some(note) = demo.refusal(&data) {
            return self.refuse(task, Some(id), note);
        }
        let op = Operation {
            stream: None,
            id: Some(id.into()),
            data,
            title,
            code,
        };
        if read {
            return self.execute(task, op, cancelled);
        }
        // Even a negative match still asks before every simulated input.
        let warning = caution(Some(msg), &op.code, false);
        let question = format!("{warning}Allow this simulated action? {}", op.title);
        self.confirmation(task, Approval::Operation(op), question)
    }

    pub(super) fn simulate(&mut self, task: &mut Task, op: Operation, cancelled: &Arc<AtomicBool>) -> bool {
        let Some(id) = op.id else {
            self.end(task, INVALID);
            return false;
        };
        let Route::DemoDrive(demo) = &mut task.route else {
            return self.refuse(task, Some(&id), INVALID);
        };
        if !self.fake || op.stream.is_some() || demo.busy() || interrupted(cancelled) {
            return self.refuse(task, Some(&id), INTERRUPTED);
        }
        let text = self
            .scrubber
            .text(&format!("Demo: nothing was clicked. Would have run:\n{}", op.code));
        let effect = demo.record(&op.data);
        demo.pending = Some(Pending {
            effect,
            id,
            text,
            due: Instant::now() + Duration::from_secs(1),
            cancelled: cancelled.clone(),
        });
        true
    }
}
