// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Runtime/Driver.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The frame loop. One thread reads the pipe, so a cancel arrives while a
//! request runs. The calling thread does all the work, one request at a time.
use super::{
    request::{Cancel, Clock, Request},
    wire::{self, Call, Code, Effect, Failure, Frame, Method, Permits, Refused, Result},
};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Write},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::Instant,
};

/// Everything a session does. It lives on the calling thread only.
pub(super) trait Runtime {
    fn perform(&mut self, method: Method, params: &Value, request: &Request) -> Result<Value>;
    /// When the open operation ends by itself, if there is one.
    fn expires(&self) -> Option<Instant>;
    fn expire(&mut self);
    /// A call panicked, so nothing is certain any more. Release what is held
    /// and refuse everything but `finish` from now on.
    fn abandon(&mut self);
}

/// Starts the session once `hello` says what it may do. The first argument is
/// the session token.
type Start<R> = Box<dyn FnOnce(String, Permits) -> Result<R>>;

const REMEMBERED: usize = 64;
/// Larger replies hold pixels. They are not kept: a repeated request for one
/// gets `request_expired`.
const REMEMBERED_BYTES: usize = 64 * 1024;

struct Known {
    id: u64,
    digest: [u8; 32],
    reply: Reply,
}

enum Reply {
    Running,
    Kept(Arc<[u8]>),
    Dropped,
}

#[derive(PartialEq, Eq)]
enum Hello {
    Waiting,
    Starting,
    Done,
}

struct Gate {
    hello: Hello,
    stopping: bool,
    /// The highest id accepted so far.
    high: u64,
    active: Option<(u64, Cancel)>,
    known: VecDeque<Known>,
    jobs: Option<Sender<Job>>,
}

enum Job {
    Hello(Permits),
    Call(Call, Request),
}

struct Host<W> {
    session: String,
    clock: Arc<dyn Clock>,
    gate: Mutex<Gate>,
    output: Mutex<W>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic in between leaves plain data. The loop still has to release and stop.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<W: Write> Host<W> {
    fn stop(&self) {
        let mut gate = lock(&self.gate);
        gate.stopping = true;
        gate.jobs = None;
        if let Some((_, cancel)) = &gate.active {
            cancel.set();
        }
    }

    fn stopping(&self) -> bool {
        lock(&self.gate).stopping
    }

    fn write(&self, line: &[u8]) {
        if self.stopping() {
            return;
        }
        let mut output = lock(&self.output);
        let sent = output.write_all(line).and_then(|()| output.flush());
        drop(output);
        // A client that no longer reads cannot be served or cancel anything.
        if sent.is_err() {
            self.stop();
        }
    }

    fn refuse(&self, id: u64, failure: Failure) {
        self.write(&wire::reply(&self.session, id, Err(failure)));
    }

    /// `false` ends the stream.
    fn receive(&self, line: &[u8]) -> bool {
        match wire::parse(line) {
            Err(Refused::Stream) => return false,
            Err(Refused::Reply(id, failure)) => self.refuse(id, failure),
            Ok(Frame::Hello(permits)) => self.hello(permits),
            Ok(Frame::Cancel { session, id }) => {
                let gate = lock(&self.gate);
                if gate.hello != Hello::Done || session != self.session {
                    return false;
                }
                // Only the running request. There is no reply to the frame itself.
                if let Some((active, cancel)) = &gate.active {
                    if *active == id {
                        cancel.set();
                    }
                }
            }
            Ok(Frame::Call(call)) => self.call(call),
        }
        true
    }

    fn hello(&self, permits: Permits) {
        let mut gate = lock(&self.gate);
        if gate.hello != Hello::Waiting {
            drop(gate);
            return self.refuse(
                0,
                Failure::invalid("this session is already initializing or initialized"),
            );
        }
        gate.hello = Hello::Starting;
        if let Some(jobs) = &gate.jobs {
            let _ = jobs.send(Job::Hello(permits));
        }
    }

    fn call(&self, call: Call) {
        let mut gate = lock(&self.gate);
        let id = call.id;
        if gate.hello != Hello::Done || call.session != self.session {
            drop(gate);
            return self.refuse(
                id,
                Failure::new(Code::SessionMismatch, "request does not belong to this live session"),
            );
        }
        let refusal = if let Some(known) = gate.known.iter().find(|known| known.id == id) {
            if known.digest != call.digest {
                Failure::new(Code::RequestConflict, "request id used with different content")
            } else {
                match &known.reply {
                    Reply::Kept(line) => {
                        let line = line.clone();
                        drop(gate);
                        return self.write(&line);
                    }
                    Reply::Running => {
                        Failure::new(Code::InProgress, "request already executing; no duplicate dispatched")
                            .with_effect(Effect::Possible)
                    }
                    Reply::Dropped => EXPIRED,
                }
            }
        } else if id <= gate.high {
            EXPIRED
        } else if gate.active.is_some() {
            gate.high = id;
            let busy = Failure::new(Code::Busy, "another request is executing");
            let line: Arc<[u8]> = wire::reply(&self.session, id, Err(busy)).into();
            gate.remember(id, call.digest, Reply::Kept(line.clone()));
            drop(gate);
            return self.write(&line);
        } else {
            gate.high = id;
            gate.remember(id, call.digest, Reply::Running);
            let cancel = Cancel::default();
            let request = Request::new(self.clock.clone(), cancel.clone(), call.timeout);
            gate.active = Some((id, cancel));
            if let Some(jobs) = &gate.jobs {
                let _ = jobs.send(Job::Call(call, request));
            }
            return;
        };
        drop(gate);
        self.refuse(id, refusal);
    }

    /// Everything the request held is released by now. The client may send
    /// its next request as soon as it sees the line, so the slot is freed first.
    fn publish(&self, id: u64, outcome: Result<Value>) {
        let line: Arc<[u8]> = wire::reply(&self.session, id, outcome).into();
        let mut gate = lock(&self.gate);
        gate.active = None;
        if let Some(known) = gate.known.iter_mut().find(|known| known.id == id) {
            known.reply = if line.len() <= REMEMBERED_BYTES {
                Reply::Kept(line.clone())
            } else {
                Reply::Dropped
            };
        }
        drop(gate);
        self.write(&line);
    }
}

const EXPIRED: Failure = Failure {
    code: Code::RequestExpired,
    detail: "request result no longer retained; no duplicate dispatched",
    effect: Effect::Possible,
};

impl Gate {
    fn remember(&mut self, id: u64, digest: [u8; 32], reply: Reply) {
        if self.known.len() == REMEMBERED {
            self.known.pop_front();
        }
        self.known.push_back(Known { id, digest, reply });
    }
}

fn read<W: Write>(input: impl Read, host: &Host<W>) {
    let mut stream = BufReader::new(input);
    while !host.stopping() {
        let mut line = Vec::new();
        let limit = wire::MAX_REQUEST as u64 + 1;
        // An unfinished last line and an oversized one both end the stream.
        let complete = stream
            .by_ref()
            .take(limit)
            .read_until(b'\n', &mut line)
            .is_ok_and(|_| line.pop() == Some(b'\n'));
        if !complete || !host.receive(&line) {
            break;
        }
    }
}

/// Ends the loop from another thread, as if the client had closed the pipe.
pub(super) type Stop = Box<dyn Fn() + Send>;

/// Runs until the client closes the pipe, breaks the protocol or stops
/// reading. `opened` gets the means to end it for another reason. `closed`
/// runs on the reading thread as soon as the pipe is known to be closed, while
/// a request may still be busy releasing its input.
pub(super) fn run<R: Runtime>(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    clock: Arc<dyn Clock>,
    capabilities: impl Fn(Permits) -> Vec<&'static str>,
    start: Start<R>,
    opened: impl FnOnce(Stop),
    closed: impl FnOnce() + Send + 'static,
) -> Result<()> {
    let session = wire::token("session")?;
    let (jobs, queue) = mpsc::channel();
    let host = Arc::new(Host {
        session,
        clock,
        gate: Mutex::new(Gate {
            hello: Hello::Waiting,
            stopping: false,
            high: 0,
            active: None,
            known: VecDeque::new(),
            jobs: Some(jobs),
        }),
        output: Mutex::new(output),
    });
    let reader = host.clone();
    std::thread::Builder::new()
        .name("driver-in".into())
        .spawn(move || {
            read(input, &reader);
            reader.stop();
            closed();
        })
        .map_err(|_| Failure::new(Code::ExecutionFailed, "no thread for the request pipe"))?;
    let ending = host.clone();
    opened(Box::new(move || ending.stop()));
    work(&host, &queue, &capabilities, start);
    Ok(())
}

fn work<W: Write, R: Runtime>(
    host: &Host<W>,
    queue: &Receiver<Job>,
    capabilities: &dyn Fn(Permits) -> Vec<&'static str>,
    start: Start<R>,
) {
    let mut start = Some(start);
    let mut runtime: Option<R> = None;
    loop {
        let wake = runtime.as_ref().and_then(Runtime::expires);
        let next = match wake {
            Some(at) => queue.recv_timeout(at.saturating_duration_since(host.clock.now())),
            None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next {
            Ok(Job::Hello(permits)) => {
                let Some(start) = start.take() else { continue };
                let session = host.session.clone();
                let started = catch_unwind(AssertUnwindSafe(|| start(session, permits))).unwrap_or(Err(BROKEN));
                match started {
                    Ok(started) => {
                        runtime = Some(started);
                        lock(&host.gate).hello = Hello::Done;
                        let mut hello = json!({"platform": "windows", "globalInputAllowed": permits.global_input,
                            "maxTimeoutMs": wire::MAX_TIMEOUT_MS, "capabilities": capabilities(permits)});
                        // Only a client that asked for it knows this field.
                        if permits.pixels_only {
                            hello["pixelsOnly"] = true.into();
                        }
                        host.write(&wire::reply(&host.session, 0, Ok(hello)));
                    }
                    Err(failure) => host.refuse(0, failure),
                }
            }
            Ok(Job::Call(call, request)) => {
                let outcome = match runtime.as_mut() {
                    Some(runtime) => perform(runtime, &call, &request),
                    None => Err(BROKEN),
                };
                host.publish(call.id, outcome);
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Some(runtime) = &mut runtime {
                    if catch_unwind(AssertUnwindSafe(|| runtime.expire())).is_err() {
                        abandon(runtime);
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    // The stream is gone. Release what is still held before the process ends.
    if let Some(mut runtime) = runtime {
        abandon(&mut runtime);
    }
}

const BROKEN: Failure = Failure::new(
    Code::ExecutionUnknown,
    "the native driver failed unexpectedly and accepts no further work",
);

fn abandon(runtime: &mut impl Runtime) {
    let _ = catch_unwind(AssertUnwindSafe(|| runtime.abandon()));
}

fn perform(runtime: &mut impl Runtime, call: &Call, request: &Request) -> Result<Value> {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // A late `finish` still has to release what is held.
        if call.method != Method::Finish {
            request.check()?;
        }
        runtime.perform(call.method, &call.params, request)
    }));
    outcome
        .unwrap_or_else(|_| {
            abandon(runtime);
            Err(BROKEN)
        })
        .map_err(|failure| failure.with_effect(request.effect()))
}

#[cfg(test)]
mod tests {
    use super::{super::request::System, *};
    use std::{sync::mpsc::SyncSender, time::Duration};

    const LONG: Duration = Duration::from_secs(20);

    /// A pipe end that blocks like the real one, and says so before it does.
    struct Input(Receiver<Vec<u8>>, Vec<u8>, Sender<()>);

    impl Read for Input {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.1.is_empty() {
                let _ = self.2.send(());
                self.1 = self.0.recv().unwrap_or_default();
            }
            let count = self.1.len().min(buffer.len());
            buffer[..count].copy_from_slice(&self.1[..count]);
            self.1.drain(..count);
            Ok(count)
        }
    }

    struct Output(Sender<Vec<u8>>, Vec<u8>);

    impl Write for Output {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.1.extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.0
                .send(std::mem::take(&mut self.1))
                .map_err(|_| std::io::ErrorKind::BrokenPipe.into())
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Seen {
        Started(bool),
        Performed(Method, Value),
        Expired,
        Abandoned,
    }

    struct Fake {
        seen: Sender<Seen>,
        expires: Option<Instant>,
    }

    impl Runtime for Fake {
        fn perform(&mut self, method: Method, params: &Value, request: &Request) -> Result<Value> {
            let _ = self.seen.send(Seen::Performed(method, params.clone()));
            match params["do"].as_str() {
                Some("wait") => {
                    if params["send"] == true {
                        request.sending()?;
                    }
                    request.wait(LONG)?;
                    Ok(json!({}))
                }
                Some("panic") => {
                    request.sending()?;
                    panic!("broken part")
                }
                Some("expire") => {
                    self.expires = Some(request.now() + Duration::from_millis(30));
                    Ok(json!({}))
                }
                Some("big") => Ok(json!("p".repeat(REMEMBERED_BYTES))),
                Some("fail") => Err(Failure::stale("gone")),
                _ => Ok(json!({"done": params["n"]})),
            }
        }

        fn expires(&self) -> Option<Instant> {
            self.expires
        }

        fn expire(&mut self) {
            self.expires = None;
            let _ = self.seen.send(Seen::Expired);
        }

        fn abandon(&mut self) {
            let _ = self.seen.send(Seen::Abandoned);
        }
    }

    struct Client {
        input: Option<Sender<Vec<u8>>>,
        output: Receiver<Vec<u8>>,
        seen: Receiver<Seen>,
        /// Once for every time the reader starts to wait for a line.
        waits: Receiver<()>,
        closed: Receiver<()>,
        ended: Receiver<Result<()>>,
        stop: Receiver<Stop>,
        session: String,
    }

    impl Client {
        fn start() -> Self {
            Self::with(None)
        }

        fn with(refused: Option<Failure>) -> Self {
            let (input, lines) = mpsc::channel();
            let (tx, output) = mpsc::channel();
            let (events, seen) = mpsc::channel();
            let (wait, waits) = mpsc::channel();
            let (close, closed) = mpsc::channel();
            let (end, ended) = mpsc::channel();
            let (handle, stop) = mpsc::channel();
            std::thread::spawn(move || {
                let result = run(
                    Input(lines, Vec::new(), wait),
                    Output(tx, Vec::new()),
                    Arc::new(System),
                    |permits| match permits.pixels_only {
                        true => vec!["cancel"],
                        false => vec!["cancel", "elements"],
                    },
                    Box::new(move |_, permits| {
                        let _ = events.send(Seen::Started(permits.global_input));
                        refused.map_or(
                            Ok(Fake {
                                seen: events,
                                expires: None,
                            }),
                            Err,
                        )
                    }),
                    |stop| drop(handle.send(stop)),
                    move || {
                        let _ = close.send(());
                    },
                );
                let _ = end.send(result);
            });
            Self {
                input: Some(input),
                output,
                seen,
                waits,
                closed,
                ended,
                stop,
                session: String::new(),
            }
        }

        fn ready() -> Self {
            let mut client = Self::start();
            client.raw(br#"{"version":6,"id":0,"method":"hello","params":{"globalInputAllowed":true}}"#);
            let hello = client.reply();
            client.session = hello["session"].as_str().unwrap().to_owned();
            assert_eq!(client.seen(), Seen::Started(true));
            client
        }

        fn raw(&self, line: &[u8]) {
            let mut line = line.to_vec();
            line.push(b'\n');
            self.input.as_ref().unwrap().send(line).unwrap();
        }

        fn send(&self, id: u64, params: Value) {
            let frame = json!({"version":6,"session":self.session,"id":id,"method":"inspect","params":params,"timeoutMs":60000});
            self.raw(frame.to_string().as_bytes());
        }

        fn cancel(&self, id: u64) {
            self.raw(
                json!({"version":6,"session":self.session,"cancel":id})
                    .to_string()
                    .as_bytes(),
            );
        }

        fn reply(&self) -> Value {
            let line = self.output.recv_timeout(LONG).expect("a reply");
            serde_json::from_slice(&line).unwrap()
        }

        fn code(&self, id: u64) -> String {
            let reply = self.reply();
            assert_eq!(reply["id"], id);
            assert!(reply.get("result").is_none());
            reply["error"]["code"].as_str().unwrap().to_owned()
        }

        fn seen(&self) -> Seen {
            self.seen.recv_timeout(LONG).expect("an event")
        }

        fn ended(&self) {
            self.closed.recv_timeout(LONG).expect("the stream to close");
            self.ended.recv_timeout(LONG).expect("the loop to end").unwrap();
        }
    }

    #[test]
    fn hello_starts_one_session_with_the_requested_permission() {
        let client = Client::start();
        client.raw(br#"{"version":6,"session":"s","id":1,"method":"finish","params":{},"timeoutMs":10}"#);
        assert_eq!(client.code(1), "session_mismatch", "nothing runs before hello");
        client.raw(br#"{"version":6,"id":0,"method":"hello","params":{"globalInputAllowed":false}}"#);
        let hello = client.reply();
        assert_eq!(
            hello["result"],
            json!({"platform":"windows","globalInputAllowed":false,"maxTimeoutMs":120000,
                "capabilities":["cancel","elements"]})
        );
        assert_eq!(client.seen(), Seen::Started(false));
        client.raw(br#"{"version":6,"id":0,"method":"hello","params":{"globalInputAllowed":true}}"#);
        assert_eq!(
            client.code(0),
            "invalid_request",
            "the permission cannot be raised later"
        );
        assert_ne!(
            hello["session"],
            Client::ready().session,
            "each process has its own token"
        );
    }

    #[test]
    fn a_session_for_pixels_only_is_offered_less_and_says_so() {
        let client = Client::start();
        client.raw(br#"{"version":6,"id":0,"method":"hello","params":{"globalInputAllowed":true,"pixelsOnly":true}}"#);
        assert_eq!(
            client.reply()["result"],
            json!({"platform":"windows","globalInputAllowed":true,"maxTimeoutMs":120000,
                "capabilities":["cancel"],"pixelsOnly":true})
        );
        client.raw(br#"{"version":6,"id":0,"method":"hello","params":{"globalInputAllowed":true}}"#);
        assert_eq!(client.code(0), "invalid_request", "it cannot be undone later");
    }

    #[test]
    fn a_failed_start_leaves_no_session() {
        let client = Client::with(Some(Failure::new(Code::DesktopUnavailable, "no")));
        client.raw(br#"{"version":6,"id":0,"method":"hello","params":{"globalInputAllowed":false}}"#);
        let reply = client.reply();
        assert_eq!(reply["error"]["code"], "desktop_unavailable");
        let frame = json!({"version":6,"session":reply["session"],"id":1,"method":"finish","params":{},"timeoutMs":10});
        client.raw(frame.to_string().as_bytes());
        assert_eq!(client.code(1), "session_mismatch");
    }

    #[test]
    fn a_request_runs_once_and_a_repeat_gets_the_first_answer() {
        let client = Client::ready();
        client.send(1, json!({"n":1}));
        let first = client.reply();
        assert_eq!(first["result"], json!({"done":1}));
        client.send(1, json!({"n":1}));
        assert_eq!(client.reply(), first);
        client.send(1, json!({"n":2}));
        assert_eq!(client.code(1), "request_conflict");
        client.send(3, json!({"n":3}));
        client.reply();
        client.send(2, json!({"n":2}));
        assert_eq!(client.code(2), "request_expired");
        client.send(4, json!({"do":"fail"}));
        assert_eq!(client.code(4), "stale_target");
        let ran: Vec<_> = client.seen.try_iter().collect();
        assert_eq!(ran.len(), 3, "{ran:?}");
    }

    #[test]
    fn a_picture_is_not_kept_and_not_taken_again() {
        let client = Client::ready();
        client.send(1, json!({"do":"big"}));
        assert!(client.reply()["result"].is_string());
        client.send(1, json!({"do":"big"}));
        assert_eq!(client.code(1), "request_expired");
        assert_eq!(client.seen.try_iter().count(), 1);
    }

    #[test]
    fn an_old_id_expires_after_sixty_four_newer_ones() {
        let client = Client::ready();
        for id in 1..=65 {
            client.send(id, json!({"n":id}));
            client.reply();
        }
        client.send(2, json!({"n":2}));
        assert_eq!(client.reply()["result"], json!({"done":2}));
        client.send(1, json!({"n":1}));
        assert_eq!(client.code(1), "request_expired");
    }

    #[test]
    fn a_running_request_blocks_others_and_only_its_own_id_cancels_it() {
        let client = Client::ready();
        client.send(1, json!({"do":"wait","send":true}));
        client.seen();
        client.send(1, json!({"do":"wait","send":true}));
        let repeated = client.reply();
        assert_eq!(repeated["error"]["code"], "in_progress");
        assert_eq!(repeated["error"]["effect"], "possible");
        client.send(2, json!({"n":2}));
        assert_eq!(client.code(2), "busy");
        client.cancel(2);
        client.cancel(9);
        assert!(client.output.recv_timeout(Duration::from_millis(60)).is_err());
        client.cancel(1);
        let stopped = client.reply();
        assert_eq!(stopped["id"], 1);
        assert_eq!(stopped["error"]["code"], "cancelled");
        assert_eq!(stopped["error"]["effect"], "possible");
        client.send(2, json!({"n":2}));
        assert_eq!(client.code(2), "busy", "a refused request is not run later");
        client.send(3, json!({"n":3}));
        assert_eq!(client.reply()["result"], json!({"done":3}));
    }

    #[test]
    fn a_late_cancel_does_not_reach_the_next_request() {
        let client = Client::ready();
        client.send(1, json!({"n":1}));
        client.reply();
        client.cancel(1);
        client.send(2, json!({"n":2}));
        assert_eq!(client.reply()["result"], json!({"done":2}));
    }

    #[test]
    fn a_foreign_cancel_or_a_broken_line_ends_the_stream_and_releases() {
        for line in [
            json!({"version":6,"session":"other","cancel":1}).to_string(),
            "{".to_owned(),
            "x".repeat(wire::MAX_REQUEST + 1),
        ] {
            let client = Client::ready();
            client.send(1, json!({"do":"wait"}));
            client.seen();
            client.raw(line.as_bytes());
            client.ended();
            assert_eq!(client.seen(), Seen::Abandoned);
            assert!(client.output.try_recv().is_err(), "no reply after the stream ended");
        }
    }

    #[test]
    fn closing_the_pipe_stops_the_running_request() {
        let mut client = Client::ready();
        client.send(1, json!({"do":"wait"}));
        client.seen();
        let input = client.input.take().unwrap();
        input.send(b"{\"version\":6".to_vec()).unwrap();
        drop(input);
        client.ended();
        assert_eq!(client.seen(), Seen::Abandoned);
    }

    #[test]
    fn a_client_that_stops_reading_ends_the_loop() {
        let Client {
            input,
            output,
            seen,
            ended,
            session,
            ..
        } = Client::ready();
        drop(output);
        let frame = json!({"version":6,"session":session,"id":1,"method":"finish","params":{},"timeoutMs":10});
        input.as_ref().unwrap().send(format!("{frame}\n").into_bytes()).unwrap();
        ended.recv_timeout(LONG).expect("the loop to end").unwrap();
        assert!(matches!(seen.recv_timeout(LONG), Ok(Seen::Performed(..))));
        assert_eq!(seen.recv_timeout(LONG), Ok(Seen::Abandoned));
    }

    #[test]
    fn an_open_operation_expires_without_another_request() {
        let client = Client::ready();
        client.send(1, json!({"do":"expire"}));
        client.reply();
        client.seen();
        assert_eq!(client.seen(), Seen::Expired);
    }

    #[test]
    fn a_panic_releases_and_answers_that_input_is_possible() {
        let client = Client::ready();
        client.send(1, json!({"do":"panic"}));
        let reply = client.reply();
        assert_eq!(reply["error"]["code"], "execution_unknown");
        assert_eq!(reply["error"]["effect"], "possible");
        client.seen();
        assert_eq!(client.seen(), Seen::Abandoned);
    }

    #[test]
    fn a_blocked_reply_does_not_hold_back_the_end_of_the_stream() {
        struct Stuck(SyncSender<()>, Receiver<()>);
        impl Write for Stuck {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.send(());
                let _ = self.1.recv();
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (tx, writing) = mpsc::sync_channel(8);
        let (_resume, blocked) = mpsc::channel();
        let (close, closed) = mpsc::channel();
        let (input, lines) = mpsc::channel();
        std::thread::spawn(move || {
            run::<Fake>(
                Input(lines, Vec::new(), mpsc::channel().0),
                Stuck(tx, blocked),
                Arc::new(System),
                |_| Vec::new(),
                Box::new(|_, _| Err(Failure::stale("no"))),
                |_| {},
                move || {
                    let _ = close.send(());
                },
            )
        });
        input
            .send(b"{\"version\":6,\"id\":0,\"method\":\"hello\",\"params\":{\"globalInputAllowed\":true}}\n".to_vec())
            .unwrap();
        writing.recv_timeout(LONG).unwrap();
        drop(input);
        closed
            .recv_timeout(LONG)
            .expect("the watchdog must hear about it while the write still blocks");
    }

    /// The app was killed, but the pipe stays open in another process.
    #[test]
    fn a_stop_from_outside_cancels_releases_and_ends() {
        let client = Client::ready();
        client.send(1, json!({"do":"wait"}));
        assert!(matches!(client.seen(), Seen::Performed(..)));
        // The hello, the call, and now nothing more. A reader that was not
        // back at the pipe yet would see the stop and end by itself.
        for _ in 0..3 {
            client.waits.recv_timeout(LONG).unwrap();
        }
        client.stop.recv_timeout(LONG).unwrap()();
        assert_eq!(client.seen(), Seen::Abandoned);
        assert_eq!(client.ended.recv_timeout(LONG), Ok(Ok(())));
        assert!(client.closed.try_recv().is_err(), "the reader still waits for the pipe");
    }
}
