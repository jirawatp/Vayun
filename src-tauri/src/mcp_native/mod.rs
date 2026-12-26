//! Opt-in MCP server. One owner drives both readers, all replies and all deadlines.
//! No command is retried, queued behind a running task, or handed back to Python.
mod action;
mod drive;
mod forms;
mod plan;
mod rpc;
mod scrub;
mod state;
mod transport;

use forms::{Forms, Output};
use rpc::{error, fail, ok, result, Tool};
use serde_json::{json, Value};
use std::io::{self, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use transport::{Input, Link, UNAVAILABLE};

const ACCEPT: Duration = Duration::from_secs(5);
const WAIT: Duration = Duration::from_secs(600);
const BUSY: &str = "Vayun is busy with another task";
const TIMEOUT: &str = "Vayun did not answer in time. Check the app before continuing.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Scope {
    drive: bool,
    handoff: bool,
}

impl Scope {
    const HANDOFF: Self = Self {
        drive: false,
        handoff: true,
    };
    fn parse(args: &[String]) -> Option<Self> {
        let names = match args {
            [] => "drive,handoff",
            [flag, value] if flag == "--tools" => value.as_str(),
            [arg] => arg.strip_prefix("--tools=")?,
            _ => return None,
        };
        let mut scope = Self {
            drive: false,
            handoff: false,
        };
        for name in names.split(',').map(str::trim) {
            match name {
                "" => continue,
                "drive" => scope.drive = true,
                "handoff" => scope.handoff = true,
                _ => return None,
            }
        }
        (scope.drive || scope.handoff).then_some(scope)
    }
}

/// The smaller handoff experiment still delegates the other filters to the installed server.
/// A Drive build handles every server filter itself and never retries failures in Python.
pub(super) fn entry(args: &[String]) -> Option<i32> {
    let scope = Scope::parse(args);
    if crate::mcp_mode::print_config_asked(args)
        || crate::mcp_mode::print_config_with_other_arguments(args)
        || (!cfg!(feature = "native-mcp-drive") && scope != Some(Scope::HANDOFF))
    {
        return None;
    }
    Some(scope.map_or(2, |scope| i32::from(run(scope).is_err())))
}

fn run(scope: Scope) -> io::Result<()> {
    let (tx, rx) = mpsc::sync_channel(4);
    transport::stdin(tx.clone())?;
    let mut server = Server::new(
        transport::connector(tx, scope.drive)?,
        io::stdout().lock(),
        scrub::Scrubber::new(),
    );
    server.scope = scope;
    loop {
        server.expire(Instant::now())?;
        let input = if let Some(at) = server.deadline() {
            match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(input) => input,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(input) => input,
                Err(_) => break,
            }
        };
        match input {
            Input::Client(bytes) => server.client(&bytes)?,
            Input::Eof => break,
            Input::Opened(result) => server.opened(result)?,
            Input::App(generation, bytes) if server.connected(generation) => match serde_json::from_slice(&bytes) {
                Ok(rpc::Frame(value)) => server.app(value)?,
                Err(_) => server.disconnected()?,
            },
            Input::Closed(generation) if server.connected(generation) => server.disconnected()?,
            _ => {} // Stale socket.
        }
    }
    Ok(())
}

// Start replies have no request ID. Keep the slot until we get a reply or close the link,
// even if the caller has cancelled. An accepted task has a distinct, longer deadline.
struct Run {
    id: Value,
    task: Option<String>,
    wait: bool,
    begin_mode: Option<String>,
    deadline: Instant,
}

#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    New,
    Initializing,
    Ready,
}

struct Server<W> {
    scope: Scope,
    drive: drive::Drive,
    connect: mpsc::SyncSender<u64>,
    writer: W,
    phase: Phase,
    can_ask: bool,
    link: Option<Link>,
    opening: bool,
    first: Option<(Value, Tool)>,
    generation: u64,
    state: state::State,
    scrub: scrub::Scrubber,
    forms: Forms,
    run: Option<Run>,
    stop: Option<(Value, Instant)>,
}

impl<W: Write> Server<W> {
    fn new(connect: mpsc::SyncSender<u64>, writer: W, scrub: scrub::Scrubber) -> Self {
        Self {
            scope: Scope::HANDOFF,
            drive: drive::Drive::default(),
            connect,
            writer,
            phase: Phase::New,
            can_ask: false,
            link: None,
            opening: false,
            first: None,
            generation: 0,
            state: state::State::default(),
            scrub,
            forms: Forms::default(),
            run: None,
            stop: None,
        }
    }

    fn connected(&self, generation: u64) -> bool {
        self.link.as_ref().is_some_and(|link| link.generation == generation)
    }

    fn emit(&mut self, data: Value) -> io::Result<()> {
        transport::write(&mut self.writer, &data)
    }

    fn client(&mut self, frame: &[u8]) -> io::Result<()> {
        let Ok(rpc::Frame(request)) = serde_json::from_slice(frame) else {
            return self.emit(error(&Value::Null, -32700, "Parse error"));
        };
        let id = &request["id"];
        let params = &request["params"];
        if request["jsonrpc"] != "2.0"
            || (request.get("id").is_some()
                && !(id.is_i64() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 256)))
        {
            return self.emit(error(&Value::Null, -32600, "Invalid request"));
        }
        let Some(method) = request["method"].as_str() else {
            let outputs = self.forms.reply(&request);
            return self.outputs(outputs);
        };
        if id.is_null() {
            match method {
                "notifications/initialized" if self.phase == Phase::Initializing => self.phase = Phase::Ready,
                "notifications/cancelled" => self.cancel(&params["requestId"])?,
                _ => {}
            }
            return Ok(());
        }
        if self.drive.pending(id)
            || self.run.as_ref().is_some_and(|r| r.id == *id)
            || self.stop.as_ref().is_some_and(|s| s.0 == *id)
            || self.first.as_ref().is_some_and(|(pending, _)| pending == id)
        {
            return self.emit(error(id, -32600, "Duplicate pending id"));
        }
        match method {
            "ping" => self.emit(result(id, json!({}))),
            "initialize" if self.phase == Phase::New => {
                let Some(reply) = rpc::initialize(id, params, self.scope) else {
                    return self.emit(error(id, -32602, "Invalid initialize parameters"));
                };
                self.can_ask = forms::supports(&params["capabilities"]);
                self.phase = Phase::Initializing;
                self.emit(reply)
            }
            _ if self.phase != Phase::Ready => self.emit(error(id, -32600, "Initialize first")),
            "tools/list" => rpc::list(&mut self.writer, id, self.scope),
            "tools/call" => match rpc::tool(params, self.scope) {
                Some(tool) => self.call(id, tool),
                None => self.emit(fail(
                    id,
                    "Invalid tool or arguments. For act, use one supported literal call or action version 1.",
                )),
            },
            _ => self.emit(error(id, -32601, "Method not found")),
        }
    }

    fn opened(&mut self, link: Result<Link, &'static str>) -> io::Result<()> {
        self.opening = false;
        let Some((id, tool)) = self.first.take() else {
            return Ok(());
        };
        match link {
            Ok(link) => self.link = Some(link),
            Err(message) => return self.emit(fail(&id, message)),
        }
        self.call(&id, tool)
    }

    fn call(&mut self, id: &Value, tool: Tool) -> io::Result<()> {
        if self.link.is_none() {
            if self.opening {
                if !matches!(tool, Tool::Stop) {
                    return self.emit(fail(id, "Vayun connection pending"));
                }
                if let Some((previous, _)) = self.first.take() {
                    self.emit(fail(&previous, "Cancelled by stop"))?;
                }
            } else {
                self.generation += 1;
                if self.connect.try_send(self.generation).is_err() {
                    return self.emit(fail(id, UNAVAILABLE));
                }
                self.opening = true;
            }
            self.first = Some((id.clone(), tool));
            return Ok(());
        }
        match tool {
            Tool::Drive(request) => self.drive_call(id, request),
            Tool::Status => self.emit(ok(id, self.state.status())),
            Tool::Mode(mode) => {
                if self.send(&json!({"type":"set_mode","mode":mode}))? {
                    return self.emit(ok(id, json!({"mode":mode})));
                }
                self.emit(fail(id, UNAVAILABLE))
            }
            Tool::Run(task) => {
                if self.run.is_some() || self.stop.is_some() || self.drive.active() {
                    return self.emit(fail(id, BUSY));
                }
                let mut message = json!({"type":"run_task","mode":task.mode,"text":task.text.trim()});
                if task.wait && self.can_ask {
                    if let Some(call) = self.forms.offer(id) {
                        message["form_call"] = call.into();
                    }
                }
                self.run = Some(Run {
                    id: id.clone(),
                    task: None,
                    wait: task.wait,
                    begin_mode: None,
                    deadline: Instant::now() + ACCEPT,
                });
                self.send(&message)?;
                Ok(())
            }
            Tool::Stop => {
                if self.stop.is_some() {
                    return self.emit(fail(id, "Stop already pending"));
                }
                self.interrupt_plan()?;
                let outputs = self.forms.clear();
                self.outputs(outputs)?;
                if !self.send(&json!({"type":"stop"}))? {
                    return self.emit(fail(id, UNAVAILABLE));
                }
                if self.state.busy() || self.run.is_some() {
                    self.stop = Some((id.clone(), Instant::now() + ACCEPT));
                    Ok(())
                } else {
                    self.emit(ok(id, self.state.status()))
                }
            }
        }
    }

    fn send(&mut self, data: &Value) -> io::Result<bool> {
        if let Some(link) = &self.link {
            if link.send(data).is_ok() {
                return Ok(true);
            }
            self.disconnected()?;
        }
        Ok(false)
    }

    fn outputs(&mut self, outputs: Vec<Output>) -> io::Result<()> {
        for output in outputs {
            match output {
                Output::Client(value) => self.emit(value)?,
                Output::App(value) => {
                    self.send(&value)?;
                }
            }
        }
        Ok(())
    }

    fn app(&mut self, message: Value) -> io::Result<()> {
        if message["dir"] == "event" {
            self.state.apply(&message, &self.scrub);
            self.drive_event()?;
            if let Some(task) = self.run.as_ref().and_then(|r| r.task.as_deref()) {
                if self.state.finished(task) {
                    self.complete(None)?;
                } else if !self.state.eligible(task) {
                    let outputs = self.forms.revoke();
                    self.outputs(outputs)?;
                }
            }
        } else if message["dir"] == "reply" && message["type"] == "step_result" {
            self.drive_reply(message)?;
        } else if message.get("dir").is_none() {
            match message["type"].as_str() {
                Some("vision_result" | "decision_result") => self.model_reply(&message)?,
                Some("ask_form" | "cancel_form") => {
                    let task = self
                        .run
                        .as_ref()
                        .and_then(|r| r.task.as_deref())
                        .or_else(|| self.drive.form_task())
                        .filter(|t| self.state.eligible(t));
                    let outputs = self.forms.app(&message, task, &self.scrub);
                    self.outputs(outputs)?;
                }
                Some("accepted" | "rejected") if self.run.as_ref().is_some_and(|r| r.task.is_none()) => {
                    if message["type"] == "rejected" {
                        self.complete(Some(if message["reason"] == "busy" {
                            BUSY
                        } else {
                            "Vayun declined this task"
                        }))?;
                    } else if let Some(task) = message["task"].as_str().filter(|s| state::valid_id(s)) {
                        self.state.accepted(task);
                        let pending = self.run.as_mut().unwrap();
                        pending.task = Some(task.to_owned());
                        pending.deadline = Instant::now() + WAIT;
                        if pending.id.is_null() || !pending.wait || self.state.finished(task) {
                            self.complete(None)?;
                        } else {
                            let outputs = self.forms.accepted(self.state.eligible(task).then_some(task));
                            self.outputs(outputs)?;
                        }
                    } else {
                        self.disconnected()?;
                    }
                }
                _ => {}
            }
        }
        if !self.state.busy() && self.run.is_none() {
            self.report_stop()?;
        }
        Ok(())
    }

    fn complete(&mut self, problem: Option<&'static str>) -> io::Result<()> {
        let Some(run) = self.run.take() else { return Ok(()) };
        let outputs = self.forms.clear();
        self.outputs(outputs)?;
        if run.id.is_null() {
            return Ok(());
        }
        if let Some(problem) = problem {
            return self.emit(fail(&run.id, problem));
        }
        let Some(task) = run.task else {
            return self.emit(fail(&run.id, UNAVAILABLE));
        };
        if let Some(mode) = run.begin_mode {
            let phase = self.state.phase(&task);
            if !self.state.finished(&task) && self.stop.is_none() {
                self.drive.accept(&task, &mode);
            }
            return self.emit(ok(&run.id, json!({"task":task,"mode":mode,"phase":phase})));
        }
        let answer = if run.wait {
            self.state.outcome(&task)
        } else {
            self.state.status()
        };
        self.emit(ok(&run.id, answer))
    }

    fn cancel(&mut self, id: &Value) -> io::Result<()> {
        if id.is_null() {
            return Ok(());
        }
        if self.drive.pending(id) {
            self.cancel_drive()?;
            return self.emit(error(id, 0, "Request cancelled"));
        }
        if self.first.as_ref().is_some_and(|(pending, _)| pending == id) {
            self.first = None;
            return self.emit(error(id, 0, "Request cancelled"));
        }
        if self.stop.as_ref().is_some_and(|s| s.0 == *id) {
            self.stop = None;
            return self.emit(error(id, 0, "Request cancelled"));
        }
        if let Some(run) = self.run.as_mut().filter(|r| r.id == *id) {
            run.id = Value::Null;
            if run.task.is_some() {
                self.run = None;
            }
            let outputs = self.forms.clear();
            self.outputs(outputs)?;
            return self.emit(error(id, 0, "Request cancelled"));
        }
        Ok(())
    }

    fn report_stop(&mut self) -> io::Result<()> {
        if let Some((id, _)) = self.stop.take() {
            self.emit(ok(&id, self.state.status()))?;
        }
        Ok(())
    }

    fn disconnected(&mut self) -> io::Result<()> {
        self.link = None;
        self.state.lost();
        self.drive_event()?;
        self.complete(None)?;
        self.report_stop()
    }

    fn deadline(&self) -> Option<Instant> {
        [
            self.run.as_ref().map(|r| r.deadline),
            self.stop.as_ref().map(|s| s.1),
            self.forms.deadline(),
            self.drive.deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn expire(&mut self, now: Instant) -> io::Result<()> {
        self.expire_drive(now)?;
        if self.run.as_ref().is_some_and(|r| now >= r.deadline) {
            if self.run.as_ref().is_some_and(|r| r.task.is_none()) {
                // A late acceptance has no wire ID. Retire the entire link, not just the slot.
                self.link = None;
                self.state.lost();
                self.drive_event()?;
                self.complete(Some(TIMEOUT))?;
                self.report_stop()?;
            } else {
                self.complete(None)?;
            }
        }
        if self.stop.as_ref().is_some_and(|s| now >= s.1) {
            self.report_stop()?;
        }
        let outputs = self.forms.expire();
        self.outputs(outputs)
    }
}

#[cfg(test)]
mod tests;
