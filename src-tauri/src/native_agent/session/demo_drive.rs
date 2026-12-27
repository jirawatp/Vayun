//! Demo simulator. Keep this path independent of Desktop, OCR, planner
//! credentials, frame leases, focus changes and OS input acknowledgements.
use super::*;
use std::collections::{hash_map::RandomState, HashMap};
use std::hash::BuildHasher;

const MOVED: &str = "Not run: the pointer or screen moved. Use observe to check the target before pressing.";
const FOCUS: &str = "Not run: focus may have changed. Use observe to check where the keys will go.";
const UNTARGETED: &str = "No verified foreground target. Use a named app for this simulated key or text step.";
const UNKNOWN: &str = "Not run: the previous result is uncertain. Use observe to check what happened before acting.";

const REPEATED: &str = "Not run: this input was already sent. Use observe to check its effect before repeating it.";

// Only a keyless, in-process Demo Drive admitted by Core can follow the
// simulator settings. No task, step or answer can opt a worker into it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Policy {
    Fixed,
    All,
    Risky,
    Off,
}

impl Policy {
    pub(super) fn new(launch: &Invocation) -> Self {
        if !launch.program.as_os_str().is_empty()
            || !launch.cwd.as_os_str().is_empty()
            || !launch.env.is_empty()
            || launch.args.len() != 4
            || launch.args[..3] != ["--native-agent", "--fake", "--demo-drive"]
        {
            return Self::Fixed;
        }
        match launch.args[3].as_str() {
            "--demo-policy=all" => Self::All,
            "--demo-policy=risky" => Self::Risky,
            "--demo-policy=off" => Self::Off,
            _ => Self::Fixed,
        }
    }

    pub(super) fn update(&mut self, msg: &Value) {
        if *self == Self::Fixed {
            return;
        }
        *self = match (msg["confirm_all"].as_bool(), msg["confirm_risky"].as_bool()) {
            (Some(false), Some(risky)) if msg["dir"] == "command" && msg["pause_on_input"].is_boolean() => {
                if risky {
                    Self::Risky
                } else {
                    Self::Off
                }
            }
            _ => Self::All,
        };
    }

    // Individual confirmation is determined independently of the
    // per-step hint, just like Authorizer.asks in the reference worker.
    fn individual(self, msg: &Value, source: &str, op: &Operation) -> bool {
        use super::super::commitment::risky_words;
        match self {
            Self::Fixed | Self::All => true,
            Self::Off => false,
            Self::Risky => {
                op.data.get("app").is_none()
                    || msg["title"].as_str().is_none_or(risky_words)
                    || risky_words(&op.code)
                    || (source != op.code && risky_words(source))
            }
        }
    }
}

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
    // Bound by the task's step limit. Never retain typed text to detect
    // retries. Remember dispatches even before the policy changes.
    salt: RandomState,
    targets: HashMap<Target, Changes>,
    sent: HashMap<u64, Target>,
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
                self.sent.clear();
                self.targets.clear();
                self.uncertain = None;
            } else {
                self.sent.retain(|_, app| *app != Target::Desktop && *app != target);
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

    fn record(&mut self, action: &Value, code: &str) -> Effect {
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
        self.sent.insert(self.salt.hash_one(code), target);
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
        let title = self.scrubber.text(field(msg, "title", 180 * 4).unwrap_or("Demo step"));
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
        let individual = self.demo_policy.individual(msg, source, &op);
        if !individual && demo.sent.contains_key(&demo.salt.hash_one(&op.code)) {
            return self.refuse(task, Some(id), REPEATED);
        }
        let marked = self.demo_policy == Policy::Risky && msg.get("risky").is_some_and(|v| v != false);
        if self.fake && !individual && !marked {
            return self.execute(task, op, cancelled);
        }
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
        let effect = demo.record(&op.data, &op.code);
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
