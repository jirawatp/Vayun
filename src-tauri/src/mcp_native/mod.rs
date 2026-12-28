//! Native MCP server. One owner drives both readers, all replies and all deadlines.
//! No command is retried, queued behind a running task, or handed back to Python.
#[cfg(feature = "mcp-profiler")]
mod profile;

macro_rules! timed {
    ($phase:ident, $work:expr $(,)?) => {{
        #[cfg(feature = "mcp-profiler")]
        let _span = crate::mcp_native::profile::$phase.span();
        $work
    }};
}

pub(crate) mod action;
mod drive;
mod forms;
mod plan;
#[cfg(any(windows, test))]
pub(crate) use plan::{visual_status, COVERED};
pub(crate) use plan::{LocalProposal, VisualBatch, CONTROLS, PIXELS, RECOGNIZED};
pub(crate) use plan::{DRY, GUIDE};
mod rpc;
pub(crate) mod scrub;
mod state;
mod transport;
#[cfg(all(test, windows, feature = "native-runtime"))]
pub(crate) mod whole_client;

use forms::{Forms, Output};
use rpc::{error, fail, ok, result, Tool};
use serde_json::{json, Value};
use std::io::{self, Write};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use transport::{Input, Link, UNAVAILABLE};

/// Parse untrusted JSON with the same duplicate-key checks used by MCP.
pub(crate) fn parse_json(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice::<rpc::Frame>(bytes).ok().map(|frame| frame.0)
}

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

pub(super) fn entry(args: &[String]) -> i32 {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        return i32::from(
            writeln!(
                io::stdout().lock(),
                "Usage: vayun --mcp [--tools drive,handoff | --print-config]"
            )
            .is_err(),
        );
    }
    let Some(scope) = Scope::parse(args) else {
        diagnostic!("Vayun --mcp: expected --tools drive, handoff or drive,handoff");
        return 2;
    };
    i32::from(run(scope).is_err())
}

fn run(scope: Scope) -> io::Result<()> {
    #[cfg(feature = "mcp-profiler")]
    profile::enable();
    #[cfg(feature = "mcp-profiler")]
    let init = profile::INIT.span();
    let (open, requests) = mpsc::sync_channel(1);
    let mut server = Server::new(open, io::stdout(), scrub::Scrubber::new());
    server.scope = scope;
    let dispatcher = Arc::new(Dispatcher::new(server));
    transport::connector(transport::Sender::new(&dispatcher), scope.drive, requests)?;
    transport::stdin(transport::Sender::new(&dispatcher))?;
    #[cfg(feature = "mcp-profiler")]
    drop(init);
    let result = dispatcher.wait();
    #[cfg(feature = "mcp-profiler")]
    profile::report()?;
    result
}

// The two readers do their blocking reads and authentication outside the lock.
// Dispatch a complete frame on the thread that already has it. One lock keeps
// state transitions, socket writes and stdio replies in order, with backpressure
// at the reader instead of buffering additional screenshots in a channel.
struct Dispatcher<W> {
    state: Mutex<DispatchState<W>>,
    wake: Condvar,
}

struct DispatchState<W> {
    server: Server<W>,
    finished: Option<io::Result<()>>,
    alarm: Option<Instant>,
}

impl<W: Write> Dispatcher<W> {
    fn new(server: Server<W>) -> Self {
        Self {
            state: Mutex::new(DispatchState {
                server,
                finished: None,
                alarm: None,
            }),
            wake: Condvar::new(),
        }
    }

    fn send(&self, input: Input<'_>) -> Result<(), ()> {
        let mut state = self.state.lock().map_err(|_| ())?;
        if state.finished.is_some() {
            return Err(());
        }
        let done = match input {
            Input::Eof => Some(Ok(())),
            frame => state.server.dispatch(frame).err().map(Err),
        };
        if done.is_some() {
            state.finished = done;
            // A reader may still hold an Arc when stdin closes. Shut the link
            // down before the waiter exits, without waiting for any reader.
            state.server.link.take();
            drop(state);
            self.wake.notify_one();
            return Err(());
        }
        // A cancelled request need not disarm an earlier alarm. Reuse it for
        // subsequent requests and only wake the timer for a tighter deadline.
        if let Some(at) = state
            .server
            .deadline()
            .filter(|at| state.alarm.is_none_or(|old| *at < old))
        {
            // Record the pending wake under the same lock. A burst of replies
            // must not request the same alarm again before the waiter runs.
            state.alarm = Some(at);
            drop(state);
            self.wake.notify_one();
        }
        Ok(())
    }

    fn wait(&self) -> io::Result<()> {
        let failed = |_| io::Error::other("MCP reader stopped");
        let mut state = self.state.lock().map_err(failed)?;
        loop {
            if let Some(done) = &mut state.finished {
                return std::mem::replace(done, Ok(()));
            }
            state.alarm = state.server.deadline();
            state = match state.alarm {
                None => self.wake.wait(state).map_err(failed)?,
                Some(at) => {
                    let now = Instant::now();
                    if now >= at {
                        if let Err(err) = state.server.expire(now) {
                            state.server.link.take();
                            state.finished = Some(Ok(()));
                            return Err(err);
                        }
                        continue;
                    }
                    self.wake
                        .wait_timeout(state, at - now)
                        .map_err(|_| io::Error::other("MCP reader stopped"))?
                        .0
                }
            };
        }
    }
}

impl<W: Write> Server<W> {
    fn expire_due(&mut self) -> io::Result<()> {
        if let Some(at) = self.deadline() {
            let now = Instant::now();
            if now >= at {
                return self.expire(now);
            }
        }
        Ok(())
    }

    fn dispatch(&mut self, input: Input<'_>) -> io::Result<()> {
        match input {
            Input::Client(bytes) => self.client(bytes),
            // Retire a lost connection before a due poll can advance the plan.
            Input::Closed(generation) if self.connected(generation) => self.disconnected(),
            Input::App(generation, bytes) if self.connected(generation) => {
                if let Some((task, kind)) = timed!(PROGRESS, rpc::progress(bytes)) {
                    if kind == "accepted" {
                        self.expire_due()?;
                        if self.connected(generation) {
                            self.accept_task(Some(task))?;
                            self.check_stop()?;
                        }
                        return Ok(());
                    }
                    self.state.progress(task, kind, &Value::Null, &self.scrub);
                    self.after_event()?;
                    return self.expire_due();
                }
                let Ok(rpc::Frame(value)) = timed!(APP_JSON, serde_json::from_slice(bytes)) else {
                    return self.disconnected();
                };
                // A pause or stop already in hand takes priority. Model and
                // approval replies must still be checked against the deadline.
                if value["dir"] == "event" || value["type"] == "cancel_form" {
                    self.app(value)?;
                    return self.expire_due();
                }
                self.expire_due()?;
                if self.connected(generation) {
                    self.app(value)?;
                }
                Ok(())
            }
            Input::Opened(result) => {
                self.expire_due()?;
                self.opened(result)
            }
            _ => self.expire_due(),
        }
    }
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

// Serialize directly to a single wire frame, without building maps and
// copying the full goal, mode and approval ID through serde_json::Value.
#[derive(serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Command<'a> {
    Begin {
        mode: &'a str,
        text: &'a str,
    },
    RunTask {
        mode: &'a str,
        text: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        form_call: Option<String>,
    },
    Stop,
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

    fn answer(&mut self, id: &Value, data: Value) -> io::Result<()> {
        rpc::write_ok(&mut self.writer, id, &data)
    }

    fn answer_status(&mut self, id: &Value) -> io::Result<()> {
        #[cfg(feature = "mcp-profiler")]
        let _span = profile::STATUS.span();
        if self.state.idle() {
            return rpc::write_idle(&mut self.writer, id);
        }
        rpc::write_ok(&mut self.writer, id, &self.state.status())
    }

    fn client(&mut self, frame: &[u8]) -> io::Result<()> {
        if let Some((method, id, params)) = timed!(CLIENT_JSON, rpc::envelope(frame)) {
            return self.request(method, &id, params);
        }
        let Ok(rpc::Frame(mut request)) = serde_json::from_slice(frame) else {
            return self.emit(error(&Value::Null, -32700, "Parse error"));
        };
        let id = &request["id"];
        let params = &request["params"];
        if request["jsonrpc"] != "2.0" || (request.get("id").is_some() && !rpc::valid_id(id)) {
            return self.emit(error(&Value::Null, -32600, "Invalid request"));
        }
        let Some(method) = request["method"].as_str() else {
            self.expire_due()?;
            let outputs = self.forms.reply(&request);
            return self.outputs(outputs);
        };
        if id.is_null() {
            if method != "notifications/cancelled" {
                self.expire_due()?;
            }
            match method {
                "notifications/initialized" if self.phase == Phase::Initializing => self.phase = Phase::Ready,
                "notifications/cancelled" => self.cancel(&params["requestId"])?,
                _ => {}
            }
            return Ok(());
        }
        let params = request.get_mut("params").map(Value::take).unwrap_or(Value::Null);
        self.request(request["method"].as_str().unwrap_or_default(), &request["id"], params)
    }

    fn request(&mut self, method: &str, id: &Value, mut params: Value) -> io::Result<()> {
        // A stop in hand has priority over a due poll.
        if method != "tools/call" || params["name"] != "stop" {
            self.expire_due()?;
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
                let Some(reply) = rpc::initialize(id, &params, self.scope) else {
                    return self.emit(error(id, -32602, "Invalid initialize parameters"));
                };
                self.can_ask = forms::supports(&params["capabilities"]);
                self.phase = Phase::Initializing;
                self.emit(reply)
            }
            _ if self.phase != Phase::Ready => self.emit(error(id, -32600, "Initialize first")),
            "tools/list" => rpc::list(&mut self.writer, id, self.scope),
            "tools/call" => match rpc::tool(&mut params, self.scope) {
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
        timed!(READY, self.call(&id, tool))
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
                #[cfg(feature = "mcp-profiler")]
                profile::OPEN.mark();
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
            Tool::Status => self.answer_status(id),
            Tool::Mode(mode) => {
                if self.send(&json!({"type":"set_mode","mode":mode}))? {
                    return self.answer(id, json!({"mode":mode}));
                }
                self.emit(fail(id, UNAVAILABLE))
            }
            Tool::Run(task) => {
                if self.run.is_some() || self.stop.is_some() || self.drive.active() {
                    return self.emit(fail(id, BUSY));
                }
                let message = Command::RunTask {
                    mode: &task.mode,
                    text: task.text.trim(),
                    form_call: if task.wait && self.can_ask {
                        self.forms.offer(id)
                    } else {
                        None
                    },
                };
                self.run = Some(Run {
                    id: id.clone(),
                    task: None,
                    wait: task.wait,
                    begin_mode: None,
                    deadline: Instant::now() + ACCEPT,
                });
                if timed!(SEND_TASK, self.send(&message))? {
                    #[cfg(feature = "mcp-profiler")]
                    profile::RUN.mark();
                }
                Ok(())
            }
            Tool::Stop => {
                if self.stop.is_some() {
                    return self.emit(fail(id, "Stop already pending"));
                }
                self.interrupt_plan()?;
                let outputs = self.forms.clear();
                self.outputs(outputs)?;
                if !self.send(&Command::Stop)? {
                    return self.emit(fail(id, UNAVAILABLE));
                }
                if self.state.busy() || self.run.is_some() {
                    self.stop = Some((id.clone(), Instant::now() + ACCEPT));
                    Ok(())
                } else {
                    self.answer_status(id)
                }
            }
        }
    }

    fn send(&mut self, data: &impl serde::Serialize) -> io::Result<bool> {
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

    fn after_event(&mut self) -> io::Result<()> {
        self.drive_event()?;
        if let Some(task) = self.run.as_ref().and_then(|r| r.task.as_deref()) {
            if self.state.finished(task) {
                self.complete(None)?;
            } else if !self.state.eligible(task) {
                let outputs = self.forms.revoke();
                self.outputs(outputs)?;
            }
        }
        self.check_stop()
    }

    fn app(&mut self, message: Value) -> io::Result<()> {
        if message["dir"] == "event" {
            self.state.apply(&message, &self.scrub);
            return self.after_event();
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
                Some("accepted") => self.accept_task(message["task"].as_str())?,
                Some("rejected") if self.run.as_ref().is_some_and(|r| r.task.is_none()) => {
                    self.complete(Some(if message["reason"] == "busy" {
                        BUSY
                    } else {
                        "Vayun declined this task"
                    }))?;
                }
                _ => {}
            }
        }
        self.check_stop()
    }

    fn accept_task(&mut self, task: Option<&str>) -> io::Result<()> {
        let Some(pending) = self.run.as_mut().filter(|r| r.task.is_none()) else {
            return Ok(());
        };
        let Some(task) = task.filter(|s| state::valid_id(s)) else {
            return self.disconnected();
        };
        #[cfg(feature = "mcp-profiler")]
        if pending.begin_mode.is_none() {
            profile::RUN.finish(&profile::WAIT_ACCEPT);
        }
        self.state.accepted(task);
        // Detached Handoff needs just the current status. Drive still needs
        // the task ID, even though it also returns immediately.
        if !pending.wait && pending.begin_mode.is_none() {
            let run = self.take_run()?.unwrap();
            return if run.id.is_null() {
                Ok(())
            } else {
                self.answer_status(&run.id)
            };
        }
        pending.task = Some(task.to_owned());
        if pending.id.is_null() || !pending.wait || self.state.finished(task) {
            return self.complete(None);
        }
        pending.deadline = Instant::now() + WAIT;
        let outputs = self.forms.accepted(self.state.eligible(task).then_some(task));
        self.outputs(outputs)
    }

    fn check_stop(&mut self) -> io::Result<()> {
        if !self.state.busy() && self.run.is_none() {
            self.report_stop()?;
        }
        Ok(())
    }

    fn take_run(&mut self) -> io::Result<Option<Run>> {
        let run = self.run.take();
        if run.is_some() {
            let outputs = self.forms.clear();
            self.outputs(outputs)?;
        }
        Ok(run)
    }

    fn complete(&mut self, problem: Option<&'static str>) -> io::Result<()> {
        let Some(run) = self.take_run()? else { return Ok(()) };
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
            return self.answer(&run.id, json!({"task":task,"mode":mode,"phase":phase}));
        }
        self.answer(&run.id, self.state.outcome(&task))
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
            self.answer_status(&id)?;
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

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests;
