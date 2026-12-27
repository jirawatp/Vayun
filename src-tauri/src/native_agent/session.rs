//! One owner for the task, outstanding approval and last observation.
//! A refusal, cancellation or driver error never retries input.
use super::{
    desktop::Desktop,
    input_monitor,
    planner::{Planner, Turn},
};
use crate::backend::Invocation;
use crate::mcp_native::{action, scrub::Scrubber, DRY, GUIDE};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SCRIPT: [&str; 4] = [
    "Reading the window",
    "Opening the File menu",
    "Clicking Export",
    "Checking the saved file",
];
const READ: &str = "read";
const LIST: &str = "list_apps";
const LIMIT: usize = 4096;
const FRESH: Duration = Duration::from_secs(15);
const EXPIRED: &str = "The observation expired. Read the foreground window again.";
const INVALID: &str = "Unsupported native action. No input was sent.";
const RESTRICTED: &str = "This mode requires the standard agent. No action was sent.";
const INTERRUPTED: &str = "Interrupted. Check the window before continuing.";
const NO_KEY: &str = "The selected cloud model needs an API key.";

struct Operation {
    // Bound to this exact prompt. A later flag change cannot expand it.
    stream: Option<Arc<AtomicBool>>,
    id: Option<String>,
    data: Value,
    title: String,
    code: String,
}

enum Approval {
    Model,
    Operation(Operation),
}

struct Prompt {
    id: String,
    kind: Approval,
    issued: Instant,
}

enum Route {
    Drive,
    Script { next: usize, completed: usize },
    PlannerConsent(String),
    Model(Box<Planner>),
}

struct Task {
    id: String,
    route: Route,
    mode: String,
    steps: usize,
    guided: usize,
    seen: HashSet<String>,
    paused: bool,
    waiting: Option<Prompt>,
    observation: Option<(String, Instant)>,
}

impl Task {
    fn drive(&self) -> bool {
        matches!(self.route, Route::Drive)
    }

    fn planning(&self) -> bool {
        matches!(self.route, Route::PlannerConsent(_) | Route::Model(_))
    }
}

fn field<'a>(command: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    command[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control))
}

/// One literal emitted by run_plan, never a general list-windows capability.
fn plan_window(source: &str) -> Option<String> {
    let raw = source
        .strip_prefix("print(computer.list_windows(app_name=")?
        .strip_suffix("))")?;
    let app: String = serde_json::from_str(raw).ok()?;
    (!app.trim().is_empty()
        && app.encode_utf16().count() <= 256
        && !app.chars().any(char::is_control)
        && serde_json::to_string(&app).ok()? == raw)
        .then_some(app)
}

pub(super) fn interrupted(cancelled: &AtomicBool) -> bool {
    cancelled.load(Ordering::Acquire) || input_monitor::interrupted()
}

pub(super) struct Engine<F> {
    pub(super) captures: Option<super::CaptureSource>,
    invocation: Invocation,
    cloud: Option<&'static str>,
    pub(super) key_available: fn(&str) -> bool,
    fake: bool,
    private: bool,
    task: Option<Task>,
    desktop: Option<Desktop>,
    scrubber: std::sync::LazyLock<Scrubber>,
    emit: F,
    mode: String,
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn new(invocation: Invocation, emit: F) -> Self {
        let fake = invocation.args.iter().any(|v| v == "--fake");
        let private = invocation.args.iter().any(|v| v == "--private-app");
        Self {
            captures: None,
            cloud: super::planner::cloud_provider(&invocation),
            key_available: super::planner::cloud_ready,
            invocation,
            fake,
            private,
            desktop: None,
            task: None,
            scrubber: std::sync::LazyLock::new(Scrubber::new),
            emit,
            mode: "act".into(),
        }
    }

    pub(super) fn has_driver(&self) -> bool {
        self.desktop.as_ref().is_some_and(Desktop::connected)
    }
    pub(super) fn retire_driver(&mut self) {
        if let Some(desktop) = &mut self.desktop {
            desktop.retire();
        }
        if let Some(task) = &mut self.task {
            task.observation = None;
        }
    }

    pub(super) fn watching_input(&self, answering: bool) -> bool {
        !self.fake
            && !self.private
            && self
                .task
                .as_ref()
                .is_some_and(|task| task.mode == "act" && !task.paused && (answering || task.waiting.is_none()))
    }

    pub(super) fn pause_for_input(&mut self) {
        if self.watching_input(true) {
            if let Some(mut task) = self.task.take() {
                if self.pause(
                    &mut task,
                    "Paused: you used the mouse or keyboard, or input could not be checked.",
                ) {
                    self.task = Some(task);
                }
            }
        }
    }

    fn pause(&mut self, task: &mut Task, reason: &str) -> bool {
        if task.paused && !task.drive() {
            return true;
        }
        // A pending question is the only safe checkpoint for model planning.
        // Otherwise a request or input may already have been sent.
        if task.planning() && task.waiting.is_none() {
            self.end(task, INTERRUPTED);
            return false;
        }
        if let Route::Script { next, .. } = &mut task.route {
            if task.waiting.is_some() {
                *next = next.saturating_sub(1);
            }
        }
        self.clear(task, "not_run", INTERRUPTED);
        task.paused = true;
        self.event(task, "paused", json!({"reason":reason,"resumable":true}));
        true
    }

    fn consent(&mut self, task: &mut Task) -> bool {
        let question = if let Some(provider) = self.cloud {
            let Some((_, model)) = self.invocation.env.iter().find(|(key, _)| key == "VAYUN_MODEL") else {
                self.end(task, RESTRICTED);
                return false;
            };
            format!(
                "Allow {provider}/{model} to plan this task? Up to 16 paid requests may send the task, \
                 the last four actions (including typed text) and short app captions. No screenshots or OCR. \
                 Each desktop action needs separate approval."
            )
        } else {
            "Send this task and short text results to the configured local model? Each desktop action will require approval.".into()
        };
        self.confirmation(task, Approval::Model, question)
    }

    fn pause_for_review(&mut self, task: &mut Task, reason: &str) -> bool {
        let revoking = task.waiting.is_some();
        let keep = self.pause(task, reason);
        // While paused the overlay uses thinking only to reset resumeTo.
        // Otherwise it briefly restores the revoked question on resume.
        if keep && revoking {
            self.simple(task, "thinking");
        }
        keep
    }

    fn invalidate(&mut self, task: &mut Task) {
        task.observation = None;
        if let Some(desktop) = &mut self.desktop {
            desktop.invalidate();
        }
    }

    fn event(&self, task: &Task, kind: &str, mut fields: Value) {
        fields["dir"] = json!("event");
        fields["type"] = json!(kind);
        fields["task"] = json!(task.id);
        (self.emit)(fields.to_string());
    }

    fn simple(&self, task: &Task, kind: &str) {
        self.event(task, kind, json!({}));
    }

    fn reply(&self, id: Option<&str>, outcome: &str, note: &str, content: Vec<Value>) {
        let Some(id) = id else { return };
        (self.emit)(
            json!({"dir":"reply","type":"step_result","id":id,"outcome":outcome,
          "content":content,"note":note,"is_error":outcome=="failed"})
            .to_string(),
        );
    }

    fn clear(&mut self, task: &mut Task, outcome: &str, note: &str) {
        if let Some(Prompt {
            kind: Approval::Operation(op),
            ..
        }) = task.waiting.take()
        {
            self.reply(op.id.as_deref(), outcome, note, vec![]);
        }
        self.invalidate(task);
    }

    fn end(&mut self, task: &mut Task, reason: &str) {
        self.clear(task, "stopped", reason);
        // The overlay requires both strings. A driver failure can occur
        // after input, so never infer that nothing changed.
        self.event(task, "failed", json!({"reason":reason, "detail":""}));
    }

    fn done(&mut self, task: &mut Task, summary: &str) {
        self.invalidate(task);
        let clean = self.scrubber.text(summary);
        self.event(task, "done", json!({"summary":clean,"steps":task.steps}));
    }

    fn confirmation(&mut self, task: &mut Task, kind: Approval, question: String) -> bool {
        let mut random = [0u8; 16];
        if getrandom::fill(&mut random).is_err() {
            if let Approval::Operation(op) = kind {
                self.reply(op.id.as_deref(), "not_run", INTERRUPTED, vec![]);
            }
            self.end(task, "Could not request approval.");
            return false;
        }
        let id = format!("native-{:032x}", u128::from_le_bytes(random));
        let mut fields = json!({"id":id,"question":question,"allow":"Allow"});
        if let Approval::Operation(op) = &kind {
            if let Some(step) = &op.id {
                fields["step_id"] = json!(step);
            }
        }
        task.waiting = Some(Prompt {
            id,
            kind,
            issued: Instant::now(),
        });
        self.event(task, "confirm", fields);
        true
    }

    pub(super) fn accept(&mut self, msg: Value, cancelled: &Arc<AtomicBool>) {
        let kind = msg["type"].as_str().unwrap_or("");
        if kind == "set_live_voice" {
            (self.emit)(
                json!({"dir":"event","type":"live_voice","on":false,"connected":false,
                "spent_usd":0.0,"reason":if msg["on"]==true {RESTRICTED} else {""}})
                .to_string(),
            );
            return;
        }
        if kind == "private_mode" {
            self.private = msg["on"] != false;
        }
        if kind == "set_mode" {
            self.mode = msg["mode"].as_str().unwrap_or("").into();
        }
        let Some(mut task) = self.task.take() else {
            if matches!(kind, "start" | "drive" | "follow_up") {
                self.begin(&msg, cancelled);
            } else if kind == "step" {
                self.reply(field(&msg, "id", 256), "no_task", "No active Drive task.", vec![]);
            }
            return;
        };
        let global = matches!(kind, "private_mode" | "input_settings" | "set_mode");
        if !global && msg["task"] != task.id {
            if kind == "step" {
                self.reply(
                    field(&msg, "id", 256),
                    "no_task",
                    "The task does not own this step.",
                    vec![],
                );
            }
            self.task = Some(task);
            return;
        }
        let keep = match kind {
            "stop" => {
                self.clear(&mut task, "stopped", "Stopped.");
                self.simple(&task, "stopped");
                false
            }
            "pause" => self.pause(&mut task, "Holding…"),
            "follow_up" if !task.drive() && msg["steer"] == true => {
                self.event(&task, "steer", json!({"state":"not_taken"}));
                self.pause_for_review(
                    &mut task,
                    "Change not applied. Resume the original task or stop to start again.",
                )
            }
            "resume" if task.paused => {
                // A fresh read is the only proposal allowed after a pause.
                // Never retain an approval or repeat the proposed input.
                let read = match &mut task.route {
                    Route::Model(planner) => match planner.reobserve() {
                        Ok(data) => Some(data),
                        Err(reason) => {
                            self.end(&mut task, reason);
                            return;
                        }
                    },
                    _ => None,
                };
                task.paused = false;
                self.simple(&task, "resumed");
                if task.drive() {
                    self.simple(&task, "thinking");
                    true
                } else if self.fake {
                    self.script(&mut task, cancelled)
                } else if let Some(data) = read {
                    self.offer(&mut task, None, None, data, cancelled)
                } else {
                    self.consent(&mut task)
                }
            }
            "input_settings" | "private_mode" | "set_mode"
                if (task.planning() || (kind == "input_settings" && !task.drive()))
                    && !self.private
                    && msg["background"] != true
                    && (kind != "set_mode" || self.mode == "act") =>
            {
                self.pause_for_review(&mut task, "Settings changed. Resume to review the next step.")
            }
            "set_mode" | "private_mode" | "input_settings" => {
                self.clear(&mut task, "not_run", INTERRUPTED);
                if kind == "set_mode" {
                    task.mode = self.mode.clone();
                }
                if self.private || !task.drive() || !supported_mode(&task.mode) || msg["background"] == true {
                    self.end(&mut task, RESTRICTED);
                    false
                } else if task.paused {
                    true
                } else {
                    self.simple(&task, "thinking");
                    true
                }
            }
            // The pending control owns this transition; keep the unexecuted
            // proposal until it can be revoked by pause/stop/settings.
            "answer" if !task.drive() && cancelled.load(Ordering::Acquire) => true,
            "answer" if !task.paused && task.waiting.as_ref().is_some_and(|p| msg["id"] == p.id) => {
                let prompt = task.waiting.take().unwrap();
                let allow = msg["allow"] == true
                    && prompt.issued.elapsed() < Duration::from_secs(600)
                    && !cancelled.load(Ordering::Acquire);
                match prompt.kind {
                    Approval::Model if allow => {
                        let Route::PlannerConsent(goal) = &task.route else {
                            self.end(&mut task, INTERRUPTED);
                            return;
                        };
                        match Planner::new(&self.invocation, goal) {
                            Ok(planner) => {
                                task.route = Route::Model(Box::new(planner));
                                self.plan(&mut task, None, cancelled)
                            }
                            Err(reason) => {
                                self.end(&mut task, reason);
                                false
                            }
                        }
                    }
                    Approval::Operation(op) if allow => self.execute(&mut task, op, cancelled),
                    Approval::Operation(op) if task.drive() => {
                        self.invalidate(&mut task);
                        self.simple(&task, "thinking");
                        self.reply(op.id.as_deref(), "not_run", "Approval was skipped or expired.", vec![]);
                        true
                    }
                    Approval::Operation(_) if self.fake => self.script(&mut task, cancelled),
                    _ => {
                        self.invalidate(&mut task);
                        self.simple(&task, "stopped");
                        false
                    }
                }
            }
            "step" => self.step(&mut task, &msg, cancelled),
            "finish" if task.drive() && task.waiting.is_none() && !task.paused => {
                self.done(&mut task, msg["summary"].as_str().unwrap_or(""));
                false
            }
            "follow_up" | "start" | "drive" => {
                self.end(&mut task, "Please start a new task.");
                false
            }
            _ => true,
        };
        if keep {
            self.task = Some(task);
        }
    }

    fn begin(&mut self, msg: &Value, cancelled: &Arc<AtomicBool>) {
        let Some(id) = field(msg, "task", 256) else { return };
        let drive = msg["type"] == "drive";
        let mode = if msg["type"] == "follow_up" {
            self.mode.as_str()
        } else {
            msg["mode"].as_str().unwrap_or("")
        };
        let mut task = Task {
            id: id.into(),
            mode: mode.into(),
            route: if drive {
                Route::Drive
            } else if self.fake {
                Route::Script { next: 0, completed: 0 }
            } else {
                Route::PlannerConsent(String::new())
            },
            steps: 0,
            guided: 0,
            seen: HashSet::new(),
            paused: false,
            waiting: None,
            observation: None,
        };
        if self.private
            || !supported_mode(mode)
            || (self.invocation.args.iter().any(|a| a == "--cloud-handoff")
                && (self.cloud.is_none() || msg["type"] != "start" || mode != "act"))
            || msg["background"] == true
            || msg["early"] == true
            || msg["steer"] == true
            || self.invocation.args.iter().any(|v| v == "--restricted")
        {
            self.end(&mut task, RESTRICTED);
            return;
        }
        self.mode = task.mode.clone();
        self.simple(&task, "thinking");
        let keep = if drive {
            true
        } else if self.fake {
            self.script(&mut task, cancelled)
        } else if task.mode != "act" {
            self.end(&mut task, RESTRICTED);
            false
        } else if let Some(goal) = msg["text"].as_str().filter(|s| !s.trim().is_empty() && s.len() <= 8192) {
            let clean = self.scrubber.text(goal);
            if clean != goal {
                self.end(&mut task, "Remove sensitive data from the task before planning.");
                false
            } else if self.cloud.is_some_and(|provider| !(self.key_available)(provider)) {
                self.end(&mut task, NO_KEY);
                false
            } else if interrupted(cancelled) {
                self.simple(&task, "stopped");
                false
            } else {
                task.route = Route::PlannerConsent(clean);
                self.consent(&mut task)
            }
        } else {
            self.end(&mut task, "Invalid task.");
            false
        };
        if keep {
            self.task = Some(task);
        }
    }

    fn script(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        if cancelled.load(Ordering::Acquire) {
            return true;
        }
        let Route::Script { next, completed } = &mut task.route else {
            return false;
        };
        let n = *next;
        if n == SCRIPT.len() {
            let count = if *completed == SCRIPT.len() {
                "all ".to_owned()
            } else {
                format!("{completed} of ")
            };
            self.done(task, &format!("Finished {count}{} steps", SCRIPT.len()));
            return false;
        }
        *next += 1;
        let reads = matches!(n, 0 | 3);
        let op = Operation {
            stream: None,
            id: None,
            data: if reads {
                json!({"version":1,"kind":"read"})
            } else {
                json!({"version":1,"kind":"click","app":"Demo","element":if n==1{2}else{7}})
            },
            title: SCRIPT[n].into(),
            code: String::new(),
        };
        if reads {
            self.execute(task, op, cancelled)
        } else if task.mode != "act" {
            self.preview(task, None, SCRIPT[n]);
            self.script(task, cancelled)
        } else {
            self.confirmation(task, Approval::Operation(op), format!("Demo: {}?", SCRIPT[n]))
        }
    }

    fn plan(&mut self, task: &mut Task, feedback: Option<&str>, cancelled: &Arc<AtomicBool>) -> bool {
        let Route::Model(planner) = &mut task.route else {
            return false;
        };
        let next = planner.next(feedback, cancelled);
        if interrupted(cancelled) {
            return true;
        }
        match next {
            Ok(Turn::Done(summary)) => {
                self.done(task, &summary);
                false
            }
            Ok(Turn::Action(mut data)) => {
                // A named Drive read can include OCR. Text planning only
                // has consent for a caption, never text extracted from pixels.
                if data["kind"] == READ {
                    data["view"] = json!("image");
                }
                self.offer(task, None, None, data, cancelled)
            }
            Err(note) => {
                self.end(task, note);
                false
            }
        }
    }

    fn step(&mut self, task: &mut Task, msg: &Value, cancelled: &Arc<AtomicBool>) -> bool {
        let Some(id) = field(msg, "id", 256) else { return true };
        if !task.drive() || task.paused || task.waiting.is_some() || interrupted(cancelled) {
            self.reply(
                Some(id),
                "not_run",
                "Paused, interrupted or awaiting an answer.",
                vec![],
            );
            return true;
        }
        if task.seen.len() >= LIMIT || !task.seen.insert(id.to_string()) {
            self.reply(Some(id), "not_run", "Duplicate step or task limit reached.", vec![]);
            return true;
        }
        let source = msg["code"].as_str().unwrap_or("");
        if !self.fake && msg["risky"] == false {
            if let Some(app) = plan_window(source) {
                if !Self::fresh(task, &app) {
                    return self.refuse(task, Some(id), EXPIRED);
                }
                let label = match self.desktop.as_ref().ok_or(EXPIRED).and_then(|d| d.foreground(&app)) {
                    Ok(label) => label,
                    Err(reason) => return self.refuse(task, Some(id), reason),
                };
                if interrupted(cancelled) {
                    return self.refuse(task, Some(id), INTERRUPTED);
                }
                // This verifies the single approved window without consuming its
                // observation, renewing it or enumerating any other windows.
                self.reply(
                    Some(id),
                    "ran",
                    "",
                    vec![json!({"type":"text","text":self.scrubber.text(&label)})],
                );
                return true;
            }
        }
        let Some(data) = action::decode(source) else {
            return self.refuse(task, Some(id), INVALID);
        };
        if self.fake {
            let Some(code) = action::render(&data) else { return true };
            let title = self.scrubber.text(field(msg, "title", 256).unwrap_or("Demo step"));
            let read = matches!(data["kind"].as_str(), Some(READ | LIST));
            if !read && task.mode != "act" {
                self.preview(task, Some(id), &title);
                return true;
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
            return self.confirmation(task, Approval::Operation(op), "Allow this simulated action?".into());
        }
        self.offer(task, Some(id.into()), field(msg, "title", 256), data, cancelled)
    }

    fn refuse(&mut self, task: &mut Task, id: Option<&str>, note: &str) -> bool {
        self.invalidate(task);
        if task.drive() {
            self.reply(id, "not_run", note, vec![]);
            true
        } else {
            self.end(task, note);
            false
        }
    }

    fn fresh(task: &Task, target: &str) -> bool {
        task.observation
            .as_ref()
            .is_some_and(|(app, at)| at.elapsed() < FRESH && target == app)
    }

    fn preview(&self, task: &mut Task, id: Option<&str>, title: &str) {
        if task.mode == "guide" {
            task.guided += 1;
            // OCR coordinates are image-relative. Never draw them as desktop coordinates.
            self.event(
                task,
                "guide",
                json!({"n":task.guided,"total":0,"title":title,"label":title,
                "shape":"none","x":0,"y":0,"w":0,"h":0}),
            );
        } else {
            task.steps += 1;
            self.event(task, "step", json!({"title":title,"n":task.steps,"dry":true}));
        }
        if task.drive() {
            self.simple(task, "thinking");
            self.reply(id, "not_run", if task.mode == "dry" { DRY } else { GUIDE }, vec![]);
        }
    }

    fn offer(
        &mut self,
        task: &mut Task,
        id: Option<String>,
        preview_title: Option<&str>,
        data: Value,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        let Some(code) = action::render(&data) else {
            return self.refuse(task, id.as_deref(), INVALID);
        };
        let kind = data["kind"].as_str().unwrap_or("");
        if !Desktop::supports(&data)
            || code.len() > 4096
            || code
                .chars()
                .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            || self.scrubber.text(&code) != code
        {
            return self.refuse(task, id.as_deref(), INVALID);
        }
        let read = matches!(kind, READ | LIST);
        if !read && task.mode == "act" && !Self::fresh(task, data["app"].as_str().unwrap_or("")) {
            return self.refuse(task, id.as_deref(), EXPIRED);
        }
        let location = if data.get("element").is_some() {
            match self.desktop.as_ref().ok_or(EXPIRED).and_then(|d| d.target(&data)) {
                Ok(location) => format!(" · {location}"),
                Err(reason) => return self.refuse(task, id.as_deref(), reason),
            }
        } else {
            String::new()
        };
        if interrupted(cancelled) {
            return self.refuse(task, id.as_deref(), INTERRUPTED);
        }
        let target = data["app"].as_str().unwrap_or("foreground window");
        if !read && task.mode != "act" {
            let title = self.scrubber.text(preview_title.unwrap_or(kind));
            self.preview(task, id.as_deref(), &format!("{title}{location}"));
            return true;
        }
        let title = format!("Foreground window · {kind}");
        let stream = if kind == READ
            && task.drive()
            && task.mode == "act"
            && !self.fake
            && !self.private
            && input_monitor::armed()
            && data["app"].as_str().is_some_and(|name| !name.trim().is_empty())
        {
            self.captures
                .as_ref()
                .and_then(|source| source(&task.id, id.as_deref()?))
        } else {
            None
        };
        if stream.as_ref().is_some_and(|revoked| revoked.load(Ordering::Acquire)) {
            return self.refuse(task, id.as_deref(), INTERRUPTED);
        }
        let question = if kind == LIST {
            "Share the foreground app name with the MCP client?".into()
        } else if read && task.drive() {
            let share = match data["view"].as_str() {
                Some("tree") => "text recognized locally from the window image",
                Some("both") | None if data.get("app").is_some() => {
                    "the window image and text recognized locally from it"
                }
                _ => "the window image",
            };
            if stream.is_some() {
                format!("Capture up to 3 local frames of {target} within 3 seconds? Share only {share} from the last frame with the MCP client.")
            } else {
                format!("Capture {target} and share {share} with the MCP client?")
            }
        } else if read {
            let model = self.cloud.unwrap_or("the local model");
            format!("Capture {target} for this step? Only a short text result goes to {model}.")
        } else {
            format!("Allow this one action on the observed window? {code}{location}")
        };
        // Match the private form's byte limit after adding the prompt. The
        // action parser separately limits the input in UTF-16 code units.
        if question.len() > 4096 {
            return self.refuse(task, id.as_deref(), INVALID);
        }
        self.confirmation(
            task,
            Approval::Operation(Operation {
                stream,
                id,
                data,
                title,
                code,
            }),
            question,
        )
    }

    fn execute(&mut self, task: &mut Task, op: Operation, cancelled: &Arc<AtomicBool>) -> bool {
        let id = op.id.as_deref();
        let read = matches!(op.data["kind"].as_str(), Some(READ | LIST));
        let target = op.data["app"].as_str().unwrap_or("");
        let approved = Instant::now();
        if interrupted(cancelled)
            || self.private
            || op
                .stream
                .as_ref()
                .is_some_and(|flag| !input_monitor::armed() || flag.load(Ordering::Acquire))
        {
            return self.refuse(task, id, INTERRUPTED);
        }
        if let Route::Model(planner) = &task.route {
            if let Err(reason) = planner.check_budget() {
                return self.refuse(task, id, reason);
            }
        }
        if !self.fake && !read && (task.mode != "act" || !Self::fresh(task, target)) {
            return self.refuse(task, id, EXPIRED);
        }
        task.observation = None;
        task.steps += 1;
        self.event(
            task,
            "step",
            json!({"title":op.title,"n":task.steps,"dry":!read && task.mode!="act"}),
        );
        if interrupted(cancelled) {
            return self.refuse(task, id, INTERRUPTED);
        }
        let result = if self.fake {
            Ok(vec![
                json!({"type":"text","text":format!("Demo: nothing was clicked. Would have run:\n{}",op.code)}),
            ])
        } else {
            let driver = self.desktop.get_or_insert_with(|| Desktop::new(&self.invocation.cwd));
            driver.perform(
                &op.data,
                op.stream.as_ref().map(|flag| (approved, flag.clone())),
                cancelled,
            )
        };
        if interrupted(cancelled) {
            return self.interrupted_result(task, id);
        }
        if op.stream.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return self.refuse(task, id, INTERRUPTED);
        }
        let mut content = match result {
            Ok(content) => content,
            Err(reason) => {
                self.reply(id, "failed", reason, vec![]);
                self.end(task, reason);
                return false;
            }
        };
        let mut feedback = String::new();
        for block in &mut content {
            if let Some(text) = block["text"].as_str() {
                let clean = self.scrubber.text(text);
                if !task.drive() && feedback.is_empty() {
                    feedback = clean.chars().take(512).collect();
                }
                block["text"] = json!(clean);
            }
        }
        if interrupted(cancelled) {
            return self.interrupted_result(task, id);
        }
        if op.data["kind"] == READ && !self.fake {
            task.observation = Some((target.into(), Instant::now()));
        }
        self.simple(task, "thinking");
        if task.drive() {
            self.reply(id, "ran", "", content);
            true
        } else if let Route::Script { completed, .. } = &mut task.route {
            *completed += 1;
            self.script(task, cancelled)
        } else {
            if feedback.is_empty() {
                feedback.push_str("Command completed. No window text returned.");
            }
            self.plan(task, Some(&feedback), cancelled)
        }
    }

    fn interrupted_result(&mut self, task: &mut Task, id: Option<&str>) -> bool {
        // Dispatch may already have happened. Never report success or replay it.
        self.reply(id, "failed", INTERRUPTED, vec![]);
        if task.drive() {
            self.invalidate(task);
            // The monitor or queued control command owns the next transition.
            true
        } else {
            self.end(task, INTERRUPTED);
            false
        }
    }
}

fn supported_mode(mode: &str) -> bool {
    matches!(mode, "act" | "dry" | "guide")
}
