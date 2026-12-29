//! Per-connection Drive ownership. Never queue input, transfer a task to a new
//! connection, reuse a client label as a wire ID or retain a previous screenshot.
use super::{
    action, fail, forms, json, ok,
    plan::{Next, Plan, Query, Selection},
    result, rpc, Run, Server, Value, ACCEPT, BUSY, WAIT,
};
use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

const RECHECK: &str = "An action may have run. Check task_status and observe before continuing.";
const LABEL: &str = "Invalid, duplicate or exhausted request_id. Check task_status and observe before continuing.";
const UNSUPPORTED: &str =
    "Plan refused. Check the steps and saved decision settings. Visual choices require Act mode and window sharing.";

pub(super) enum Request {
    Begin(String, String),
    Observe(String),
    Act {
        title: String,
        code: String,
        label: Option<String>,
    },
    Plan(Value),
    Finish(String),
}

fn line(value: &Value, max: usize) -> Option<String> {
    let s = value.as_str()?;
    (!s.trim().is_empty()
        && s.chars().count() <= max
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')))
    .then(|| s.to_owned())
}

pub(super) fn parse(name: &str, args: Value) -> Option<Request> {
    let fields = args.as_object()?;
    let only = |allowed: &[&str]| fields.keys().all(|k| allowed.contains(&k.as_str()));
    match name {
        "begin" if only(&["goal", "mode"]) => {
            let mode = fields.get("mode").map_or(Some("act"), Value::as_str)?;
            let goal = args["goal"].as_str()?.trim();
            (rpc::mode(mode) && !goal.is_empty()).then(|| Request::Begin(goal.into(), mode.into()))
        }
        "observe" if only(&["app"]) => {
            let app = match fields.get("app") {
                None => String::new(),
                Some(s) if s == "" => String::new(),
                Some(s) => line(s, 256)?,
            };
            Some(Request::Observe(app))
        }
        "act" if only(&["title", "code", "action", "request_id"]) => {
            let label = match fields.get("request_id") {
                None => None,
                Some(s) => Some(s.as_str()?.to_owned()),
            };
            Some(Request::Act {
                title: line(&args["title"], 180)?,
                code: action::code(&args)?,
                label,
            })
        }
        "run_plan" if only(&["app", "steps", "request_id"]) && args["request_id"].is_string() => {
            Some(Request::Plan(args))
        }
        "finish" if only(&["summary"]) => Some(Request::Finish(line(&args["summary"], 4096)?)),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Drive {
    owner: Option<String>,
    mode: String,
    seen: HashSet<String>,
    // A hidden read may change the driver's diff base. Until the task ends use
    // full app observations so that a diff never refers to a hidden baseline.
    full: bool,
    uncertain: bool,
    pending: Option<Pending>,
}

struct Advice {
    id: String,
    query: Query,
    until: Instant,
}

// The optional risk field is specific to plan_step. Unplanned input must
// still enter the app's ordinary step gate even when the caller can ask.
#[derive(serde::Serialize)]
struct StepCommand<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    task: Option<String>,
    id: &'a str,
    title: &'a str,
    code: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    risky: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    form_call: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cancel_capture: Option<bool>,
}

struct Pending {
    advice: Option<Advice>,
    call: Value,
    deadline: Instant,
    step: Option<String>,
    approval_started: Option<Instant>,
    wake: Option<Instant>,
    observe: bool,
    plan: Option<Plan>,
    saved: Option<[u8; 32]>,
}

impl Pending {
    fn approval(&mut self, waiting: bool) {
        if self.step.is_none() {
            return;
        }
        if let Some(plan) = &mut self.plan {
            if waiting {
                self.approval_started.get_or_insert_with(Instant::now);
            } else if let Some(start) = self.approval_started.take() {
                // Only charge actual work against the visual verification clock.
                // No extension of the enclosing plan, provider, or input TTL.
                plan.credit_approval(start.elapsed());
            }
        }
    }
}

impl Drive {
    pub(super) fn active(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn pending(&self, id: &Value) -> bool {
        self.pending.as_ref().is_some_and(|p| p.call == *id)
    }
    pub(super) fn form_task(&self) -> Option<&str> {
        self.pending.as_ref()?.step.as_ref()?;
        self.owner.as_deref()
    }
    pub(super) fn accept(&mut self, task: &str, mode: &str) {
        *self = Self {
            owner: Some(task.into()),
            mode: mode.into(),
            ..Self::default()
        };
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        let p = self.pending.as_ref()?;
        let wake = p.wake.or_else(|| p.advice.as_ref().map(|a| a.until));
        Some(wake.map_or(p.deadline, |wake| wake.min(p.deadline)))
    }
    fn reserve(&mut self, label: &str) -> bool {
        (1..=64).contains(&label.len())
            && label.as_bytes()[0].is_ascii_alphanumeric()
            && label.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            && self.seen.len() < 4096
            && self.seen.insert(label.to_owned())
    }
    fn start(&mut self, id: &Value, observe: bool, plan: Option<Plan>) {
        let timeout = if plan.is_some() { Duration::from_secs(540) } else { WAIT };
        self.pending = Some(Pending {
            call: id.clone(),
            deadline: Instant::now() + timeout,
            step: None,
            approval_started: None,
            advice: None,
            wake: None,
            observe,
            plan,
            saved: None,
        });
    }
}

// Never silently bypass the user's selected adviser. Recheck before each plan
// transition. A missing settings file means the default (inference disabled).
fn settings_path() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    // The environment is fixed at process start.
    static CUSTOM: std::sync::LazyLock<Option<PathBuf>> = std::sync::LazyLock::new(|| {
        let custom = |key: &str| std::env::var_os(key).filter(|s| !s.is_empty()).map(PathBuf::from);
        custom("VAYUN_HOME")
            .map(|p| p.join("settings.json"))
            .or_else(|| custom("VAYUN_MCP_FILE").map(|p| p.with_file_name("settings.json")))
    });
    if let Some(path) = CUSTOM.as_ref() {
        return Some(path.clone());
    }
    // Windows has them beside the file that led to the app.
    #[cfg(windows)]
    if let Some(folder) = super::transport::app_folder() {
        return Some(folder.join("settings.json"));
    }
    dirs::config_dir().map(|dir| dir.join(super::transport::APP).join("settings.json"))
}

fn settings_bytes() -> Option<Vec<u8>> {
    #[cfg(all(test, windows))]
    if let Some(saved) = super::whole_client::saved() {
        return Some(saved);
    }
    // Never cache the file or its contents.
    let file = match std::fs::File::open(settings_path()?) {
        Ok(file) => file,
        Err(e) => return (e.kind() == io::ErrorKind::NotFound).then(|| b"{}".to_vec()),
    };
    // The common case fits in one read. Still read through EOF and reject
    // oversized files rather than trusting a potentially stale length.
    let mut data = Vec::with_capacity(4096);
    if file.take(262145).read_to_end(&mut data).is_err() || data.len() > 262144 {
        return None;
    }
    Some(data)
}

fn selection_from(data: &[u8]) -> Option<Selection> {
    let rpc::Frame(s) = serde_json::from_slice(data).ok()?;
    Selection::parse(&s)
}

// Scoped to the current plan. A fresh file read is mandatory even after a
// same-length edit or an atomic replacement. Keep no copy of the settings.
fn still_selected(data: &[u8], expected: &Selection, saved: &mut Option<[u8; 32]>) -> bool {
    let sum = ring::digest::digest(&ring::digest::SHA256, data);
    if saved.as_ref().is_some_and(|old| old.as_slice() == sum.as_ref()) {
        return true;
    }
    if selection_from(data).as_ref() != Some(expected) {
        return false;
    }
    *saved = sum.as_ref().try_into().ok();
    true
}

fn content(id: &Value, status: Value, blocks: Vec<Value>) -> Value {
    let mut items = Vec::with_capacity(blocks.len() + 1);
    items.push(json!({"type":"text","text":status.to_string()}));
    items.extend(blocks);
    let mut data = json!({"isError":false});
    data["content"] = Value::Array(items);
    result(id, data)
}

fn refused(id: &Value, plan: bool, note: &str) -> Value {
    if plan {
        ok(
            id,
            json!({"complete":false,"verified":0,"outcome":"not_run","note":note}),
        )
    } else {
        content(id, json!({"outcome":"not_run","note":note}), vec![])
    }
}

impl<W: Write> Server<W> {
    fn ready_to_act(&self, task: &str) -> bool {
        self.state.eligible(task) && self.state.phase(task) == "working" && self.stop.is_none()
    }

    pub(super) fn drive_call(&mut self, id: &Value, req: Request) -> io::Result<()> {
        let plan = matches!(req, Request::Plan(_));
        if self.drive.active() || self.run.is_some() || self.stop.is_some() {
            return self.emit(if plan || matches!(req, Request::Act { .. }) {
                refused(id, plan, BUSY)
            } else {
                fail(id, BUSY)
            });
        }
        if let Request::Begin(goal, mode) = req {
            let message = super::Command::Begin {
                mode: &mode,
                text: &goal,
            };
            self.run = Some(Run {
                id: id.clone(),
                task: None,
                wait: false,
                begin_mode: Some(mode.clone()),
                deadline: Instant::now() + ACCEPT,
            });
            self.send(&message)?;
            return Ok(());
        }
        let recovery = matches!(req, Request::Observe(_) | Request::Finish(_)) && self.drive.uncertain;
        let Some(task) = self
            .drive
            .owner
            .clone()
            .filter(|task| self.ready_to_act(task) || (recovery && self.state.eligible(task)))
        else {
            return self.emit(fail(
                id,
                "Begin a Drive task first. Check task_status if paused or interrupted.",
            ));
        };
        match req {
            Request::Begin(..) => unreachable!(),
            Request::Finish(summary) => {
                self.drive = Drive::default();
                self.run = Some(Run {
                    id: id.clone(),
                    task: Some(task.clone()),
                    wait: true,
                    begin_mode: None,
                    deadline: Instant::now() + WAIT,
                });
                self.send(&json!({"type":"finish","task":task,"summary":summary}))?;
                Ok(())
            }
            Request::Observe(app) => {
                let (title, code) = if app.is_empty() {
                    ("Looking at the screen".to_owned(), "computer.read()".to_owned())
                } else {
                    let args = if self.drive.full || self.drive.uncertain {
                        "full=True"
                    } else {
                        ""
                    };
                    (
                        format!("Looking at {app}"),
                        format!("computer.app({}).read({args})", Value::String(app)),
                    )
                };
                self.drive.start(id, true, None);
                self.send_step(title, code, None)
            }
            Request::Act { title, code, label } => {
                if label.is_some_and(|label| !self.drive.reserve(&label)) {
                    return self.emit(refused(id, false, LABEL));
                }
                if self.drive.uncertain {
                    return self.emit(refused(id, false, RECHECK));
                }
                self.drive.start(id, false, None);
                self.send_step(title, code, None)
            }
            Request::Plan(args) => {
                if !self.drive.reserve(args["request_id"].as_str().unwrap_or_default()) {
                    return self.emit(refused(id, true, LABEL));
                }
                if self.drive.uncertain {
                    return self.emit(refused(id, true, RECHECK));
                }
                let selection = settings_bytes().as_deref().and_then(selection_from);
                let can_choose =
                    self.drive.mode == "act" && matches!(selection, Some(Selection::External { vision: true, .. }));
                let Some(plan) = selection
                    .and_then(|selection| Plan::configured(&args, &task, &self.drive.mode, selection, &self.scrub))
                else {
                    if let Some(steps) = args["steps"]
                        .as_array()
                        .filter(|items| items.iter().any(|item| item["kind"] == "choose"))
                    {
                        let (reason, note) = if can_choose {
                            (
                                "vision_description",
                                "Check all options and conditions. Leave out typed input and sensitive details.",
                            )
                        } else {
                            (
                                "vision_disabled",
                                "Visual choices require Act mode and an enabled vision model outside Private mode.",
                            )
                        };
                        return self.emit(ok(
                            id,
                            json!({"task":task, "outcome":"not_run", "complete":false,
                            "verified":0, "total":steps.len(),"reason":reason,"note":note}),
                        ));
                    }
                    return self.emit(refused(id, true, UNSUPPORTED));
                };
                self.drive.full = true;
                self.drive.start(id, false, Some(plan));
                self.next_step(None)
            }
        }
    }

    fn send_step(&mut self, title: String, code: String, risk: Option<bool>) -> io::Result<()> {
        let Some(step) = forms::nonce() else {
            return self.end_drive("failed");
        };
        let Some(pending) = self.drive.pending.as_mut() else {
            return Ok(());
        };
        let task = self.drive.owner.clone();
        pending.step = Some(step.clone());
        let form_call = if self.can_ask {
            self.forms.offer(&pending.call)
        } else {
            None
        };
        if form_call.is_some() {
            let outputs = self.forms.accepted(task.as_deref());
            self.outputs(outputs)?;
        }
        self.send(&StepCommand {
            kind: if risk.is_some() { "plan_step" } else { "step" },
            task,
            id: &step,
            title: &title,
            code: &code,
            risky: risk,
            form_call,
            cancel_capture: self.link.as_ref().filter(|link| link.cancel_capture).map(|_| true),
        })?;
        Ok(())
    }

    fn next_step(&mut self, reply: Option<&Value>) -> io::Result<()> {
        if !self.drive.owner.as_deref().is_some_and(|task| self.ready_to_act(task)) {
            return self.interrupt_plan();
        }
        let Some(p) = self.drive.pending.as_mut() else {
            return Ok(());
        };
        let Some(plan) = p.plan.as_mut() else { return Ok(()) };
        p.wake = None;
        if Instant::now() >= p.deadline {
            return self.interrupt_plan();
        }
        if !settings_bytes().is_some_and(|data| still_selected(&data, &plan.selection, &mut p.saved)) {
            return self.end_drive("decision_changed");
        }
        match plan.advance(reply) {
            Next::Step { title, code, risky } => self.send_step(title, code, Some(risky)),
            Next::Ask {
                query,
                mut fields,
                until,
            } => {
                let Some(step) = reply.and_then(|msg| msg["id"].as_str()) else {
                    return self.interrupt_plan();
                };
                if until <= Instant::now()
                    || fields["labels"].as_array().is_some_and(|labels| {
                        labels
                            .iter()
                            .any(|label| !label.as_str().is_some_and(|s| self.scrub.text(s) == s))
                    })
                {
                    return self.interrupt_plan();
                }
                let Some(id) = forms::nonce() else {
                    return self.interrupt_plan();
                };
                fields["type"] = match query {
                    Query::Vision => "vision_check",
                    Query::Status => "decision_check",
                }
                .into();
                fields["step"] = step.into();
                fields["id"] = json!(id);
                fields["task"] = json!(self.drive.owner);
                p.advice = Some(Advice { id, query, until });
                self.send(&fields)?;
                Ok(())
            }
            Next::Wait(duration) => {
                p.wake = Some(Instant::now() + duration);
                Ok(())
            }
            Next::Done(report) => {
                let call = p.call.clone();
                self.drive.pending = None;
                self.drive.uncertain = report["complete"] != true;
                self.answer(&call, report)
            }
        }
    }

    // Only a reply for this task, connection, check kind and fresh nonce can consume
    // the pending request. A malformed matching reply fails closed. Never retry.
    pub(super) fn model_reply(&mut self, msg: &Value) -> io::Result<()> {
        let Some(p) = self.drive.pending.as_mut() else {
            return Ok(());
        };
        let Some(advice) = &p.advice else { return Ok(()) };
        let (kind, field) = match advice.query {
            Query::Vision => ("vision_result", "choice"),
            Query::Status => ("decision_result", "state"),
        };
        if msg["type"] != kind || msg["id"] != advice.id || msg["task"].as_str() != self.drive.owner.as_deref() {
            return Ok(());
        }
        let valid =
            Instant::now() < advice.until && msg.as_object().is_some_and(|o| o.len() == 4 && o.contains_key(field));
        p.advice = None;
        self.next_step(Some(if valid { msg } else { &Value::Null }))
    }

    pub(super) fn drive_reply(&mut self, mut msg: Value) -> io::Result<()> {
        let Some(p) = self.drive.pending.as_mut() else {
            return Ok(());
        };
        if p.step.is_none()
            || msg["id"].as_str() != p.step.as_deref()
            || msg
                .get("task")
                .is_some_and(|v| v.as_str() != self.drive.owner.as_deref())
        {
            return Ok(());
        }
        p.approval(false);
        p.step = None;
        if let Some(task) = self.drive.owner.as_deref() {
            self.state.answered(task);
        }
        let outputs = self.forms.clear();
        self.outputs(outputs)?;
        if self.drive.pending.as_ref().is_some_and(|p| p.plan.is_some()) {
            return self.next_step(Some(&msg));
        }
        let Some(p) = self.drive.pending.take() else {
            return Ok(());
        };
        let task = self.drive.owner.as_deref().unwrap_or_default();
        let outcome = match msg["outcome"].as_str() {
            Some(v @ ("ran" | "not_run" | "no_task")) => v,
            Some("stopped") => "stopped_by_user",
            _ => "failed",
        };
        let mut status = json!({"task":task,"phase":self.state.phase(task),"outcome":outcome});
        let mut success = outcome == "ran" && msg["is_error"] == false && msg["note"] == "";
        if msg["is_error"] != false {
            status["is_error"] = true.into();
        }
        if let Some(note) = msg["note"].as_str().filter(|s| !s.is_empty()) {
            status["note"] = self.scrub.text(note).into();
        }
        let mut blocks = Vec::new();
        if let Value::Array(items) = msg["content"].take() {
            for mut block in items {
                match block["type"].as_str() {
                    Some("text") => {
                        if let Some(text) = block["text"].as_str().filter(|s| !s.trim().is_empty()) {
                            blocks.push(json!({"type":"text","text":self.scrub.text(text)}));
                        }
                    }
                    Some("image")
                        if matches!(
                            block["mimeType"].as_str(),
                            Some("image/png" | "image/jpeg" | "image/webp")
                        ) && block["data"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 8 * 1024 * 1024) =>
                    {
                        let mut image = json!({"type":"image","mimeType":block["mimeType"]});
                        image["data"] = block["data"].take();
                        blocks.push(image);
                    }
                    _ => {
                        success = false;
                        status["is_error"] = true.into();
                        status["note"] = "Unsupported or oversized step content. Observe again.".into();
                    }
                }
            }
        }
        if p.observe && success && !blocks.is_empty() && self.ready_to_act(task) {
            self.drive.uncertain = false;
        } else if !success || p.observe || self.stop.is_some() {
            self.drive.uncertain = true;
        }
        self.emit(content(&p.call, status, blocks))
    }

    // Remove the pending call first. A failed write disconnects the link and
    // may complete a pending call recursively. Never stop or resend a task.
    fn revoke_capture(&mut self, step: Option<&str>) -> io::Result<()> {
        if let (Some(task), Some(id)) = (self.drive.owner.as_deref(), step) {
            if self.link.as_ref().is_some_and(|link| link.cancel_capture) {
                self.send(&json!({"type":"cancel_capture","task":task,"id":id}))?;
            }
        }
        Ok(())
    }

    pub(super) fn cancel_drive(&mut self) -> io::Result<()> {
        let step = self.drive.pending.take().and_then(|p| p.step);
        self.revoke_capture(step.as_deref())?;
        self.drive.uncertain = true;
        let outputs = self.forms.clear();
        self.outputs(outputs)
    }

    fn end_drive(&mut self, outcome: &str) -> io::Result<()> {
        let Some(p) = self.drive.pending.take() else {
            return Ok(());
        };
        let task = self.drive.owner.as_deref().unwrap_or_default();
        let phase = self.state.phase(task);
        let answer = if let Some(plan) = p.plan {
            let mut report = plan.interrupted();
            report["phase"] = phase.into();
            if outcome == "decision_changed" {
                report["reason"] = outcome.into();
            }
            if phase == "stopped" {
                report["outcome"] = "stopped_by_user".into();
            }
            ok(&p.call, report)
        } else {
            let mut status = json!({"task":task,"phase":phase,"outcome":outcome});
            if outcome == "no_answer" {
                status["note"] = RECHECK.into();
            }
            content(&p.call, status, vec![])
        };
        if outcome == "no_answer" {
            self.revoke_capture(p.step.as_deref())?;
        }
        self.cancel_drive()?;
        self.emit(answer)
    }

    pub(super) fn interrupt_plan(&mut self) -> io::Result<()> {
        if self.drive.pending.as_ref().is_some_and(|p| p.plan.is_some()) {
            self.end_drive("failed")?;
        }
        Ok(())
    }

    pub(super) fn drive_event(&mut self) -> io::Result<()> {
        let Some(task) = self.drive.owner.as_deref() else {
            return Ok(());
        };
        let phase = self.state.phase(task);
        if let Some(p) = self.drive.pending.as_mut() {
            p.approval(phase == "waiting_for_user");
        }
        if self.state.finished(task) || (!self.state.eligible(task) && phase != "paused") {
            let outcome = match phase {
                "stopped" => "stopped_by_user",
                "done" => "no_task",
                _ => "failed",
            };
            self.end_drive(outcome)?;
            self.drive = Drive::default();
        } else if phase == "paused" {
            self.interrupt_plan()?;
            let outputs = self.forms.revoke();
            self.outputs(outputs)?;
        }
        Ok(())
    }

    pub(super) fn expire_drive(&mut self, now: Instant) -> io::Result<()> {
        let Some(p) = self.drive.pending.as_ref() else {
            return Ok(());
        };
        if now >= p.deadline {
            return self.end_drive("no_answer");
        }
        if p.advice.as_ref().is_some_and(|a| now >= a.until) {
            self.drive.pending.as_mut().unwrap().advice = None;
            return self.next_step(Some(&Value::Null));
        }
        if p.wake.is_some_and(|wake| now >= wake) {
            self.next_step(None)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_settings_match_only_after_a_successful_strict_parse() {
        let mut saved = None;
        let data = br#"{"localDecisionModel":false}"#;
        assert!(still_selected(data, &Selection::Off, &mut saved));
        assert!(saved.is_some());
        assert!(still_selected(data, &Selection::Off, &mut saved));
        assert!(!still_selected(
            br#"{"localDecisionModel":true }"#,
            &Selection::Off,
            &mut saved
        ));
        assert!(!still_selected(br#"{"a":1,"a":2}"#, &Selection::Off, &mut saved));
        assert!(still_selected(br#"{"other":1}"#, &Selection::Off, &mut saved));
        let a=br#"{"mcpEnabled":true,"localDecisionModel":true,"privateMode":false,"decisionProvider":"ollama","decisionModel":"a"}"#;
        let mut b = a.to_vec();
        b[a.len() - 3] = b'b';
        let selected = selection_from(a).unwrap();
        let mut plan = None;
        assert!(still_selected(a, &selected, &mut plan));
        assert!(!still_selected(&b, &selected, &mut plan));
        assert!(!still_selected(&b, &selected, &mut plan));
    }

    #[test]
    fn reservations_are_bounded_and_only_reset_on_acceptance() {
        let mut d = Drive::default();
        d.accept("a", "dry");
        for invalid in ["", "bad label", "-start", "é", &"z".repeat(65)] {
            assert!(!d.reserve(invalid));
        }
        for n in 0..4096 {
            assert!(d.reserve(&format!("test-{n}")));
        }
        assert!(!d.reserve("test-0") && !d.reserve("other"));
        d.accept("b", "dry");
        assert!(d.reserve("test-0"));
    }
    #[test]
    fn invalid_target_or_override_is_rejected_before_app_contact() {
        for (name, args) in [
            ("observe", json!({"app":false})),
            ("observe", json!({"app":"\n"})),
            ("act", json!({"code":"computer.read()","title":"look","allow":true})),
            ("begin", json!({"goal":"test","mode":"other"})),
            ("finish", json!({"summary":"ok","task":"another"})),
            (
                "run_plan",
                json!({"app":"Notes","steps":[],"request_id":"r","decision":true}),
            ),
        ] {
            assert!(parse(name, args).is_none())
        }
    }
}
