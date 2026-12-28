//! Cloud voice beside the task worker, each with its own slot. A conversation
//! that ends never fails a task, and a task that ends never cuts a conversation.
//! No key is read and nothing connects before a person's own switch gets here.
use super::{Admission, Agent, Invocation, Ordering, Worker, VOICE_LOST};
use crate::backend::AgentBackend;
use crate::native_agent::holds::{TaskControl, TaskNote, VoiceFeed};
use crate::native_voice::bar::Provider;
use serde_json::Value;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, MutexGuard};

type Emit = Box<dyn Fn(String) + Send + Sync>;
type Exit = Box<dyn FnOnce() + Send>;
type Open = dyn Fn(Provider, &Invocation, Emit, Exit) -> io::Result<Opened> + Send + Sync;

const VOICE_ENDED: &str = r#"{"dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":"Voice ended because a task started. Turn Cloud voice on again to talk."}"#;
const VOICE_OFF: &str =
    r#"{"dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":""}"#;
const BUSY: &str = "Finish or stop the current task, then turn Cloud voice on.";
const ORIGIN: &str = "Turn Cloud voice on from the bar on this computer.";
const NOT_VOICE: &str =
    "Choose Gemini, OpenAI, OpenRouter or Qwen audio only outside Private mode, then turn Cloud voice on.";

/// What the voice worker is, as the one who starts it says. Never a command.
pub(super) struct Opened {
    pub(super) backend: Box<dyn AgentBackend>,
    /// Whether a person can pause and stop a task by talking to it. Without
    /// that, voice may not stay on while a task runs.
    pub(super) controls_tasks: bool,
    /// Where it hears of tasks. Only one that controls them gets a seat.
    pub(super) feed: Option<VoiceFeed>,
}

fn cloud(provider: Provider, config: &Invocation, emit: Emit, exit: Exit) -> io::Result<Opened> {
    let language = config.env.first().map(|(_, value)| value.clone());
    Ok(Opened {
        backend: crate::native_voice::cloud::start(provider, config.cwd.clone(), language, emit, exit)?,
        controls_tasks: provider.controls_tasks(),
        feed: None,
    })
}

struct Conversation {
    backend: Box<dyn AgentBackend>,
    alive: Arc<AtomicBool>,
    /// What its last `live_voice` event said.
    on: Arc<AtomicBool>,
}

impl Conversation {
    fn is_up(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
}

pub(super) struct Slot {
    running: Arc<Mutex<Option<Conversation>>>,
    /// Lines and exits from an earlier conversation are ignored.
    generation: Arc<AtomicU64>,
    pub(super) seat: Arc<Mutex<Seat>>,
    pub(super) open: Box<Open>,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            running: Arc::default(),
            generation: Arc::default(),
            seat: Arc::default(),
            open: Box::new(cloud),
        }
    }
}

impl Slot {
    /// Gives a line to the conversation that runs now. None if there is none.
    fn tell(&self, line: &str) -> Option<io::Result<()>> {
        let mut running = self.running.lock().unwrap();
        let active = running.as_mut().filter(|c| c.is_up())?;
        Some(active.backend.send(line))
    }

    pub(super) fn is_up(&self) -> bool {
        self.running.lock().unwrap().as_ref().is_some_and(Conversation::is_up)
    }

    fn talking(&self) -> bool {
        let running = self.running.lock().unwrap();
        running
            .as_ref()
            .is_some_and(|c| c.is_up() && c.on.load(Ordering::SeqCst))
    }

    /// Whether a conversation that controls tasks is on or connecting.
    pub(super) fn controls_tasks(&self) -> bool {
        self.seat.lock().unwrap().controls_tasks
    }

    /// Returns whether the overlay still believes that voice is on. No word or
    /// picture of a task reaches the conversation after this.
    fn retire(&self) -> bool {
        let mut running = self.running.lock().unwrap();
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.seat.lock().unwrap().leave(None);
        running.take().is_some_and(|c| c.on.load(Ordering::SeqCst))
    }

    /// Tells the conversation how a task ended, from the line that says so.
    /// `own`: Agent wrote the line, so no worker told voice of the change.
    pub(super) fn tee(&self, own: bool) -> impl Fn(&str) + Send + Sync + 'static {
        let seat = self.seat.clone();
        move |line| {
            if let Some(note) = ending(line, own) {
                // Under the lock, so that nothing arrives after `retire`.
                seat.lock().unwrap().tell(note);
            }
        }
    }
}

/// Brings the conversation that may control tasks and the worker that runs
/// them together, whichever comes first.
#[derive(Default)]
pub(super) struct Seat {
    /// The generation of the conversation that sits here.
    number: u64,
    feed: Option<VoiceFeed>,
    task: Option<TaskControl>,
    controls_tasks: bool,
}

impl Seat {
    /// The worker of the next tasks, before any of them can begin.
    pub(super) fn worker(&mut self, control: TaskControl) {
        if let Some(feed) = &self.feed {
            control.attach(feed.clone());
        }
        self.task = Some(control);
    }

    pub(super) fn no_worker(&mut self) {
        self.task = None;
    }

    fn sit(&mut self, number: u64, feed: Option<VoiceFeed>) {
        if let (Some(task), Some(feed)) = (&self.task, &feed) {
            task.attach(feed.clone());
        }
        (self.number, self.feed, self.controls_tasks) = (number, feed, true);
    }

    /// Only the conversation with this number, or whoever sits here. It keeps
    /// its hold until it lets go, but learns nothing more.
    fn leave(&mut self, number: Option<u64>) {
        if number.is_some_and(|number| number != self.number) {
            return;
        }
        self.controls_tasks = false;
        if self.feed.take().is_some() {
            if let Some(task) = &self.task {
                task.mute();
            }
        }
    }

    /// The feed never waits and never calls back.
    fn tell(&self, mut note: TaskNote) {
        let Some(feed) = self.feed.as_ref().filter(|feed| feed.ready.load(Ordering::SeqCst)) else {
            return;
        };
        if let TaskNote::Ended { done: Some(summary), .. } = &mut note {
            if !self.task.as_ref().is_some_and(TaskControl::may_leave) {
                summary.clear();
            }
        }
        (feed.send)(note);
    }
}

/// The longest line whose summary is passed on.
const LONGEST: usize = 64 * 1024;

/// The end of a task, or a change that Agent refused. Every other line holds
/// words that voice gets from the task itself, or not at all.
fn ending(line: &str, own: bool) -> Option<TaskNote> {
    if !["done", "failed", "stopped", "not_taken"].iter().any(|word| line.contains(word)) {
        return None;
    }
    let event = serde_json::from_str::<Value>(line).ok()?;
    let task = event["task"].as_str()?.to_owned();
    match event["type"].as_str()? {
        "done" => {
            let summary = event["summary"].as_str().unwrap_or_default();
            let done = (line.len() <= LONGEST).then(|| summary.to_owned());
            Some(TaskNote::Ended { task, done })
        }
        "failed" | "stopped" => Some(TaskNote::Ended { task, done: None }),
        "steer" if own && event["state"] == "not_taken" => Some(TaskNote::NotTaken { task }),
        _ => None,
    }
}

/// Lets go of every task for a conversation whose thread is gone. One that said
/// goodbye itself has nothing left here.
#[derive(Clone, Default)]
struct Farewell(Arc<Mutex<Option<TaskControl>>>);

impl Farewell {
    fn watch(&self, feed: VoiceFeed) -> VoiceFeed {
        let (seen, send) = (self.0.clone(), feed.send);
        let send = Arc::new(move |note| {
            if let TaskNote::Worker(control) = &note {
                *seen.lock().unwrap() = Some(control.clone());
            }
            send(note)
        });
        VoiceFeed { send, ..feed }
    }

    fn say(&self) {
        let control = self.0.lock().unwrap().take();
        if let Some(control) = control {
            control.let_go(false);
        }
    }
}

/// What a conversation means for a task that is about to start.
pub(super) enum Floor {
    /// Nobody talks, or the conversation stays on during the task.
    Free,
    /// End the conversation, then run the task.
    End,
    Refuse(&'static str),
}

fn live_voice(line: &str) -> Option<bool> {
    if !line.contains("live_voice") {
        return None;
    }
    let event = serde_json::from_str::<Value>(line).ok()?;
    (event["type"] == "live_voice").then(|| event["on"] == true)
}

/// Audio a task worker may send only while its own pause words listen.
pub(super) fn is_audio(line: &str) -> bool {
    line.contains("voice_")
        && serde_json::from_str::<Value>(line).is_ok_and(|event| {
            matches!(
                event["type"].as_str(),
                Some("voice_ready" | "voice_audio" | "voice_cut")
            )
        })
}

impl Agent {
    /// The only place that decides between a conversation and a task. A voice
    /// that cannot hear "stop" never runs next to one.
    pub(super) fn floor(&self, worker: &Worker) -> Floor {
        if self.voice.controls_tasks() {
            // Also while it connects: a hold needs no answer from the cloud.
            Floor::Free
        } else if self.voice.talking() || self.duplex.requested_or_active() {
            // A pending switch or the pause words of an earlier task count too.
            // A task ends it, also one of an MCP client. Only a Handoff to a
            // local model waits for the person instead.
            super::silent_handoff(worker).map_or(Floor::End, Floor::Refuse)
        } else {
            Floor::Free
        }
    }

    /// Whether a request that comes now may have been said to a conversation.
    pub(crate) fn voiced(&self) -> bool {
        self.voice.controls_tasks()
    }

    pub(super) fn end_voice(&self, event: &str) {
        let told = self.voice.retire();
        self.pause_words.store(false, Ordering::SeqCst);
        if self.duplex.stop() || told {
            (self.sink)(event.to_owned());
        }
    }

    pub(super) fn end_voice_for_task(&self) {
        self.end_voice(VOICE_ENDED);
    }

    /// Every voice command. None of them starts, changes or answers a task.
    pub(super) fn voice_command(
        &self,
        admission: MutexGuard<'_, Admission>,
        command: &Value,
        line: &str,
        remote: bool,
        idle: bool,
    ) {
        if super::turns_voice_on(command) {
            return self.voice_on(admission, command, line, remote, idle);
        }
        let off = command["type"] == "set_live_voice";
        let sent = if remote && !off {
            return;
        } else if self.pause_words.load(Ordering::SeqCst) && !idle {
            let mut running = self.running.lock().unwrap();
            drop(admission);
            running.as_mut().filter(|r| r.is_up()).map(|r| r.backend.send(line))
        } else {
            drop(admission);
            self.voice.tell(line)
        };
        if off {
            self.duplex.stop();
            self.pause_words.store(false, Ordering::SeqCst);
        }
        match sent {
            Some(Ok(())) => {}
            // Closing the bar can say off before anything was on.
            _ if off => {
                self.voice.retire();
                (self.sink)(VOICE_OFF.to_owned());
            }
            Some(Err(_)) => self.end_voice(VOICE_LOST),
            None => {}
        }
    }

    fn voice_on(&self, admission: MutexGuard<'_, Admission>, command: &Value, line: &str, remote: bool, idle: bool) {
        if !idle && admission.local_overlay && self.reject_page_voice() {
            return; // That worker says for itself that nothing listens.
        }
        let picked = if !idle {
            Err(BUSY)
        } else if remote
            || !self.duplex.requested_or_active()
            || crate::mcp_native::parse_json(line.as_bytes()).is_none()
        {
            Err(ORIGIN)
        } else {
            self.overlay
                .as_ref()
                .map_or(Err(NOT_VOICE), |select| select(command, None))
                .and_then(|config| {
                    let provider = crate::native_voice::bar::provider(&config).ok_or(NOT_VOICE)?;
                    Ok((provider, config))
                })
        };
        let (provider, config) = match picked {
            Ok(picked) => picked,
            Err(reason) => {
                drop(admission);
                self.voice.retire();
                self.duplex.stop();
                let mut event: Value = serde_json::from_str(VOICE_OFF).unwrap_or_default();
                event["reason"] = reason.into();
                return (self.sink)(event.to_string());
            }
        };
        // Take the slot before giving up admission: a task that starts now
        // waits here, and then ends this conversation.
        let slot = self.voice.running.lock().unwrap();
        drop(admission);
        if self
            .converse(slot, provider, &config, command["voice_sound"] != false)
            .is_err()
        {
            self.end_voice(VOICE_LOST);
        }
    }

    /// Each switch gets a new worker, so that a late line, exit or microphone
    /// frame of the last one belongs to nobody.
    fn converse(
        &self,
        mut slot: MutexGuard<'_, Option<Conversation>>,
        provider: Provider,
        config: &Invocation,
        sound: bool,
    ) -> io::Result<()> {
        let mine = self.voice.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.voice.seat.lock().unwrap().leave(None);
        *slot = None;
        self.pause_words.store(false, Ordering::SeqCst);
        // Keep the click that asked for this one, not the old microphone.
        if self.duplex.stop_device() {
            (self.sink)(VOICE_LOST.to_owned());
        }
        let generation = self.voice.generation.clone();
        let current = move || generation.load(Ordering::SeqCst) == mine;
        let (alive, on) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let write = self.voice_microphone(current.clone());
        let (sink, duplex, said, mic) = (self.sink.clone(), self.duplex.clone(), on.clone(), current.clone());
        let emit = Box::new(move |line: String| {
            if !mic() || duplex.receive_current(&line, write.clone(), &mic) {
                return;
            }
            let state = live_voice(&line);
            if let Some(state) = state {
                said.store(state, Ordering::SeqCst);
            }
            if mic() {
                sink(line);
                // It ended while this line was on its way: the last word is off.
                if state == Some(true) && !mic() {
                    sink(VOICE_LOST.to_owned());
                }
            }
        });
        let (sink, duplex, flag, said) = (self.sink.clone(), self.duplex.clone(), alive.clone(), on.clone());
        let (farewell, seat) = (Farewell::default(), self.voice.seat.clone());
        let last = farewell.clone();
        let exit = Box::new(move || {
            flag.store(false, Ordering::SeqCst);
            seat.lock().unwrap().leave(Some(mine));
            // Nobody is left to end its hold or to let a task begin.
            last.say();
            if !current() {
                return;
            }
            if duplex.stop() || said.swap(false, Ordering::SeqCst) {
                sink(VOICE_LOST.to_owned());
            }
        });
        let opened = (self.voice.open)(provider, config, emit, exit)?;
        if opened.controls_tasks {
            let feed = opened.feed.map(|feed| farewell.watch(feed));
            self.voice.seat.lock().unwrap().sit(mine, feed);
            if !alive.load(Ordering::SeqCst) {
                // It ended before it sat down.
                self.voice.seat.lock().unwrap().leave(Some(mine));
                farewell.say();
            }
        }
        let started = slot.insert(Conversation {
            backend: opened.backend,
            alive,
            on,
        });
        // The switch is rebuilt from its provider: no field of the page's.
        started.backend.send(provider.opening(sound))
    }

    /// The microphone writes to this conversation only, never to a task.
    fn voice_microphone(&self, current: impl Fn() -> bool + Send + Sync + 'static) -> crate::voice::duplex::SendLine {
        let running = Arc::downgrade(&self.voice.running);
        Arc::new(move |line| {
            if let Some(running) = running.upgrade() {
                let mut slot = running.lock().unwrap();
                if let Some(active) = slot.as_mut().filter(|c| current() && c.is_up()) {
                    let _ = active.backend.send(line);
                }
            }
        })
    }

    /// News for both workers. A conversation that cannot hear it ends.
    pub(super) fn tell_voice(&self, line: &str) {
        if self.voice.tell(line).is_some_and(|sent| sent.is_err()) {
            self.end_voice(VOICE_LOST);
        }
    }

    /// The person changed something voice depends on: it does not come back
    /// by itself.
    pub(crate) fn cancel_realtime_voice(&self) {
        let _admission = self.admission.lock().unwrap();
        if self.voice.is_up() {
            self.end_voice(VOICE_LOST);
        }
    }
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests;
