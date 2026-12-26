//! One owner for the task, outstanding approval and last observation.
//! A refusal, cancellation or driver error never retries input.
use super::{
    desktop::Desktop,
    planner::{Planner, Turn},
};
use crate::backend::Invocation;
use crate::mcp_native::{action, scrub::Scrubber};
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
const LIMIT: usize = 4096;
const FRESH: Duration = Duration::from_secs(15);
const EXPIRED: &str = "The observation expired. Read the foreground window again.";
const INVALID: &str = "Unsupported native action. No input was sent.";
const RESTRICTED: &str = "This mode requires the standard agent. No action was sent.";
const INTERRUPTED: &str = "Interrupted. Check the window before continuing.";

struct Operation {
    id: Option<String>,
    data: Value,
    title: String,
    code: String,
}

enum Approval {
    Model(String),
    Operation(Operation),
}

struct Prompt {
    id: String,
    kind: Approval,
    issued: Instant,
}

enum Route {
    Drive,
    Script(usize),
    Model(Option<Box<Planner>>),
}

struct Task {
    id: String,
    route: Route,
    mode: String,
    steps: usize,
    seen: HashSet<String>,
    paused: bool,
    waiting: Option<Prompt>,
    observation: Option<(String, Instant)>,
}

impl Task {
    fn drive(&self) -> bool {
        matches!(self.route, Route::Drive)
    }
}

fn field<'a>(command: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    command[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control))
}

pub(super) struct Engine<F> {
    invocation: Invocation,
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
        self.desktop.is_some()
    }
    pub(super) fn retire_driver(&mut self) {
        self.desktop = None;
        if let Some(task) = &mut self.task {
            task.observation = None;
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

    fn clear(&self, task: &mut Task, outcome: &str, note: &str) {
        if let Some(Prompt {
            kind: Approval::Operation(op),
            ..
        }) = task.waiting.take()
        {
            self.reply(op.id.as_deref(), outcome, note, vec![]);
        }
        task.observation = None;
    }

    fn end(&self, task: &mut Task, reason: &str) {
        self.clear(task, "stopped", reason);
        self.event(task, "failed", json!({"reason":reason}));
    }

    fn done(&self, task: &Task, summary: &str) {
        let clean = self.scrubber.text(summary);
        self.event(task, "done", json!({"summary":clean,"steps":task.steps}));
    }

    fn confirmation(&self, task: &mut Task, kind: Approval, question: String) -> bool {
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
            "pause" => {
                self.clear(&mut task, "not_run", INTERRUPTED);
                task.paused = true;
                self.event(&task, "paused", json!({"reason":"Holding…","resumable":true}));
                true
            }
            "resume" if task.paused => {
                task.paused = false;
                self.simple(&task, "resumed");
                if task.drive() {
                    self.simple(&task, "thinking");
                    true
                } else if self.fake {
                    self.script(&mut task, cancelled)
                } else {
                    self.end(&mut task, INTERRUPTED);
                    false
                }
            }
            "set_mode" | "private_mode" | "input_settings" => {
                self.clear(&mut task, "not_run", INTERRUPTED);
                if kind == "set_mode" {
                    task.mode = self.mode.clone();
                }
                if self.private || !task.drive() || !supported_mode(&task.mode) || msg["background"] == true {
                    self.end(&mut task, RESTRICTED);
                    false
                } else {
                    self.simple(&task, "thinking");
                    true
                }
            }
            "answer" if !task.paused && task.waiting.as_ref().is_some_and(|p| msg["id"] == p.id) => {
                let prompt = task.waiting.take().unwrap();
                let allow = msg["allow"] == true
                    && prompt.issued.elapsed() < Duration::from_secs(600)
                    && !cancelled.load(Ordering::Acquire);
                match prompt.kind {
                    Approval::Model(goal) if allow => match Planner::new(&self.invocation, &goal) {
                        Ok(planner) => {
                            task.route = Route::Model(Some(Box::new(planner)));
                            self.plan(&mut task, None, cancelled)
                        }
                        Err(reason) => {
                            self.end(&mut task, reason);
                            false
                        }
                    },
                    Approval::Operation(op) if allow => self.execute(&mut task, op, cancelled),
                    Approval::Operation(op) if task.drive() => {
                        task.observation = None;
                        self.simple(&task, "thinking");
                        self.reply(op.id.as_deref(), "not_run", "Approval was skipped or expired.", vec![]);
                        true
                    }
                    Approval::Operation(_) if self.fake => self.script(&mut task, cancelled),
                    _ => {
                        self.simple(&task, "stopped");
                        false
                    }
                }
            }
            "step" => self.step(&mut task, &msg, cancelled),
            "finish" if task.drive() && task.waiting.is_none() && !task.paused => {
                self.done(&task, msg["summary"].as_str().unwrap_or(""));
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
                Route::Script(0)
            } else {
                Route::Model(None)
            },
            steps: 0,
            seen: HashSet::new(),
            paused: false,
            waiting: None,
            observation: None,
        };
        if self.private
            || !supported_mode(mode)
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
            } else {
                self.confirmation(&mut task, Approval::Model(clean),
                "Send this task and short text results to the configured local model? Each desktop action will require approval.".into())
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
        let Route::Script(index) = &mut task.route else {
            return false;
        };
        let n = *index;
        if n == SCRIPT.len() {
            self.done(
                task,
                &format!(
                    "Finished {}4 steps",
                    if task.steps == 4 {
                        "all ".to_owned()
                    } else {
                        format!("{} of ", task.steps)
                    }
                ),
            );
            return false;
        }
        *index += 1;
        let reads = matches!(n, 0 | 3);
        let op = Operation {
            id: None,
            data: if reads {
                json!({"version":1,"kind":"read"})
            } else {
                json!({"version":1,"kind":"click","app":"Demo","element":if n==1{2}else{7}})
            },
            title: SCRIPT[n].into(),
            code: String::new(),
        };
        if reads || task.mode != "act" {
            self.execute(task, op, cancelled)
        } else {
            self.confirmation(task, Approval::Operation(op), format!("Demo: {}?", SCRIPT[n]))
        }
    }

    fn plan(&mut self, task: &mut Task, feedback: Option<&str>, cancelled: &Arc<AtomicBool>) -> bool {
        let Route::Model(Some(planner)) = &mut task.route else {
            return false;
        };
        let next = planner.next(feedback, cancelled);
        if cancelled.load(Ordering::Acquire) {
            return true;
        }
        match next {
            Ok(Turn::Done(summary)) => {
                self.done(task, &summary);
                false
            }
            Ok(Turn::Action(data)) => self.offer(task, None, data, cancelled),
            Err(note) => {
                self.end(task, note);
                false
            }
        }
    }

    fn step(&mut self, task: &mut Task, msg: &Value, cancelled: &Arc<AtomicBool>) -> bool {
        let Some(id) = field(msg, "id", 256) else { return true };
        if !task.drive() || task.paused || task.waiting.is_some() || cancelled.load(Ordering::Acquire) {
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
        let Some(data) = msg["code"].as_str().and_then(action::decode) else {
            self.reply(Some(id), "not_run", INVALID, vec![]);
            return true;
        };
        if self.fake {
            let Some(code) = action::render(&data) else { return true };
            let title = self.scrubber.text(field(msg, "title", 256).unwrap_or("Demo step"));
            let op = Operation {
                id: Some(id.into()),
                data,
                title,
                code,
            };
            if op.data["kind"] == "read" || task.mode != "act" {
                return self.execute(task, op, cancelled);
            }
            return self.confirmation(task, Approval::Operation(op), "Allow this simulated action?".into());
        }
        self.offer(task, Some(id.into()), data, cancelled)
    }

    fn refuse(&self, task: &mut Task, id: Option<&str>, note: &str) -> bool {
        task.observation = None;
        if task.drive() {
            self.reply(id, "not_run", note, vec![]);
            true
        } else {
            self.end(task, note);
            false
        }
    }

    fn fresh(task: &Task, data: &Value) -> bool {
        task.observation
            .as_ref()
            .is_some_and(|(app, at)| at.elapsed() < FRESH && data["app"].as_str().unwrap_or("") == app)
    }

    fn offer(&mut self, task: &mut Task, id: Option<String>, data: Value, cancelled: &Arc<AtomicBool>) -> bool {
        let Some(code) = action::render(&data) else {
            return self.refuse(task, id.as_deref(), INVALID);
        };
        let kind = data["kind"].as_str().unwrap_or("");
        if !Desktop::supports(&data)
            || data.get("element").is_some()
            || !matches!(
                kind,
                "read" | "point" | "click" | "right_click" | "double_click" | "key" | "type"
            )
            || data.get("view").is_some_and(|v| v != "image")
            || code.len() > 512
            || code
                .chars()
                .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            || self.scrubber.text(&code) != code
        {
            return self.refuse(task, id.as_deref(), INVALID);
        }
        let read = kind == READ;
        if !read && task.mode != "act" {
            return self.refuse(task, id.as_deref(), "Input is disabled in Dry run and Guide.");
        }
        if !read && !Self::fresh(task, &data) {
            return self.refuse(task, id.as_deref(), EXPIRED);
        }
        if cancelled.load(Ordering::Acquire) {
            return self.refuse(task, id.as_deref(), INTERRUPTED);
        }
        let target = data["app"].as_str().unwrap_or("foreground window");
        let title = format!("Foreground window · {kind}");
        let question = if read && task.drive() {
            format!("Capture {target} and share the window image with the MCP client?")
        } else if read {
            format!("Capture {target} for this step? Only a short text result goes to the local model.")
        } else {
            format!("Allow this one action on the observed window? {code}")
        };
        self.confirmation(task, Approval::Operation(Operation { id, data, title, code }), question)
    }

    fn execute(&mut self, task: &mut Task, op: Operation, cancelled: &Arc<AtomicBool>) -> bool {
        let id = op.id.as_deref();
        let read = op.data["kind"] == READ;
        if cancelled.load(Ordering::Acquire) || self.private {
            return self.refuse(task, id, INTERRUPTED);
        }
        if !self.fake && !read && (task.mode != "act" || !Self::fresh(task, &op.data)) {
            return self.refuse(task, id, EXPIRED);
        }
        task.observation = None;
        task.steps += 1;
        self.event(
            task,
            "step",
            json!({"title":op.title,"n":task.steps,"dry":!read && task.mode!="act"}),
        );
        let mut content = if self.fake {
            vec![json!({"type":"text","text":format!("Demo: nothing was clicked. Would have run:\n{}",op.code)})]
        } else {
            let driver = self.desktop.get_or_insert_with(|| Desktop::new(&self.invocation.cwd));
            match driver.perform(&op.data, cancelled) {
                Ok(content) => content,
                Err(reason) => {
                    self.reply(id, "failed", reason, vec![]);
                    self.end(task, reason);
                    return false;
                }
            }
        };
        if cancelled.load(Ordering::Acquire) {
            self.reply(id, "failed", INTERRUPTED, vec![]);
            self.end(task, INTERRUPTED);
            return false;
        }
        let mut feedback = String::new();
        for block in &mut content {
            if let Some(text) = block["text"].as_str() {
                let clean = self.scrubber.text(text);
                if feedback.is_empty() {
                    feedback = clean.chars().take(512).collect();
                }
                block["text"] = json!(clean);
            }
        }
        if read && !self.fake {
            task.observation = Some((op.data["app"].as_str().unwrap_or("").into(), Instant::now()));
        }
        self.simple(task, "thinking");
        if task.drive() {
            self.reply(id, "ran", "", content);
            true
        } else if self.fake {
            self.script(task, cancelled)
        } else {
            if feedback.is_empty() {
                feedback.push_str("Command completed. No window text returned.");
            }
            self.plan(task, Some(&feedback), cancelled)
        }
    }
}

fn supported_mode(mode: &str) -> bool {
    matches!(mode, "act" | "dry" | "guide")
}
