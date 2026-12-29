//! Cloud voice beside the task worker, each with its own slot. A conversation
//! that ends never fails a task, and a task that ends never cuts a conversation.
//! No key is read and nothing connects before a person's own switch gets here.
use super::{Admission, Agent, Invocation, Ordering, Sink, Worker, VOICE_LOST};
use crate::backend::AgentBackend;
use crate::native_agent::holds::{TaskControl, TaskNote, VoiceFeed};
use crate::native_voice::bar::{self, Provider};
use serde_json::Value;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

type Emit = Box<dyn Fn(String) + Send + Sync>;
type Exit = Box<dyn FnOnce() + Send>;
type Open = dyn Fn(Provider, &Invocation, Emit, Exit) -> io::Result<Opened> + Send + Sync;
/// Pause words for the one task that the person agreed to, with its id.
type Words = dyn Fn(PathBuf, String, Emit, Exit) -> io::Result<Opened> + Send + Sync;

const VOICE_ENDED: &str = r#"{"dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":"Voice ended because a task started. Turn Cloud voice on again to talk."}"#;
const VOICE_OFF: &str =
    r#"{"dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":""}"#;
const WORDS_LOST: &str = r#"{"dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":"Local pause listening ended."}"#;
const BUSY: &str = "Finish or stop the current task, then turn Cloud voice on.";
const ORIGIN: &str = "Turn Cloud voice on from the bar on this computer.";
const NOT_VOICE: &str = "Choose Gemini, OpenAI, OpenRouter or Qwen outside Private mode, then turn Cloud voice on.";

/// The longest that the end of the app waits for voice.
const EXIT_WAIT: Duration = Duration::from_secs(1);

/// The whole switch of the tray. It names no provider, so nothing of it can
/// open a connection.
const WORDS_ON: &str = r#"{"dir":"command","type":"set_live_voice","on":true}"#;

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
    let shares = bar::shares(config).ok_or(io::ErrorKind::PermissionDenied)?;
    let (backend, feed) = crate::native_voice::cloud::open(provider, config.cwd.clone(), language, shares, emit, exit)?;
    Ok(Opened {
        backend,
        controls_tasks: provider.controls_tasks(),
        feed: Some(feed),
    })
}

fn words(dir: PathBuf, task: String, emit: Emit, exit: Exit) -> io::Result<Opened> {
    let (backend, feed) = crate::native_voice::local::open(dir, task, emit, exit)?;
    Ok(Opened {
        backend,
        controls_tasks: true,
        feed: Some(feed),
    })
}

struct Conversation {
    backend: Box<dyn AgentBackend>,
    alive: Arc<AtomicBool>,
    /// What its last `live_voice` event said.
    on: Arc<AtomicBool>,
    /// It only listens for pause words, for the task that the person named.
    local: bool,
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
    /// Held until both the conversation and the page know that a task ended.
    ends: Arc<Mutex<()>>,
    pub(super) open: Box<Open>,
    pub(super) words: Box<Words>,
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            running: Arc::default(),
            generation: Arc::default(),
            seat: Arc::default(),
            ends: Arc::default(),
            open: Box::new(cloud),
            words: Box::new(words),
        }
    }
}

/// How a conversation is started, and the one line that turns it on.
struct Launch<'a> {
    local: bool,
    line: &'a str,
    open: &'a dyn Fn(Emit, Exit) -> io::Result<Opened>,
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

    /// Whether a conversation that controls tasks is on or connecting. One that
    /// is just being opened has its seat once the slot is free again.
    pub(super) fn controls_tasks(&self) -> bool {
        let _opened = self.running.lock().unwrap();
        self.seat.lock().unwrap().controls_tasks
    }

    /// Whether a conversation sits here that says how a sentence ends. Pause
    /// words hear none, and one that is ending may not live to its end.
    pub(super) fn hears_sentences(&self) -> bool {
        if self.is_local() {
            return false;
        }
        let seat = self.seat.lock().unwrap();
        seat.controls_tasks && !seat.parting && seat.hears_requests()
    }

    /// Whether pause words listen, or are about to.
    fn is_local(&self) -> bool {
        self.running
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.is_up() && c.local)
    }

    /// Returns whether the overlay still believes that voice is on. No word or
    /// picture of a task reaches the conversation after this.
    fn retire(&self) -> bool {
        let mut running = self.running.lock().unwrap();
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.seat.lock().unwrap().leave(None);
        running.take().is_some_and(|c| c.on.load(Ordering::SeqCst))
    }

    /// Gives a line to the page. One that says how a task ended goes to the conversation as well, and first: what the
    /// person says next is said after that end. What the conversation makes of it, such as the start of a request that
    /// waited, comes to the page after the line, because the page starts nothing while a task runs there.
    /// `own`: Agent wrote the line, so no worker told voice of the change.
    pub(super) fn tee(&self, own: bool, page: Sink) -> impl Fn(String) + Send + Sync + 'static {
        let (seat, ends) = (self.seat.clone(), self.ends.clone());
        move |line| {
            let Some(note) = ending(&line, own) else {
                return page(line);
            };
            let _both = ends.lock().unwrap();
            // Under the lock, so that nothing arrives after `retire`.
            seat.lock().unwrap().tell(note);
            page(line);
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
    /// It was told to end, and is there only for a "stop" said to a request
    /// that is on its way. It learns nothing more.
    parting: bool,
    task: Option<TaskControl>,
    controls_tasks: bool,
}

impl Seat {
    /// The worker of the next tasks, before any of them can begin.
    pub(super) fn worker(&mut self, control: TaskControl) {
        if let Some(feed) = &self.feed {
            control.attach(feed.clone());
            if self.parting {
                control.mute();
            }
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
        (self.number, self.feed) = (number, feed);
        (self.parting, self.controls_tasks) = (false, true);
    }

    /// It says itself how long a request of its own can still arrive.
    fn hears_requests(&self) -> bool {
        self.feed.as_ref().is_some_and(|feed| feed.ready.load(Ordering::SeqCst))
    }

    /// The conversation with this number is gone. None: whoever sits here has
    /// to go. It keeps its hold until it lets go, but learns nothing more.
    fn leave(&mut self, number: Option<u64>) {
        if number.is_some_and(|number| number != self.number) {
            return;
        }
        (self.parting, self.controls_tasks) = (true, false);
        if let Some(task) = self.task.as_ref().filter(|_| self.feed.is_some()) {
            task.mute();
        }
        if number.is_some() {
            self.feed = None;
        }
    }

    /// The feed never waits and never calls back.
    fn tell(&self, mut note: TaskNote) {
        let hears = !self.parting && self.hears_requests();
        let Some(feed) = self.feed.as_ref().filter(|_| hears) else {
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

/// The voice slot, taken for a conversation that is about to start.
pub(super) struct VoiceSlot<'a>(MutexGuard<'a, Option<Conversation>>);

/// Every voice here controls tasks once it is there. So what is in the way of
/// another program's task is only the switch itself.
const SWITCHING: &str = "Cloud voice is being switched on or off. Ask again in a few seconds.";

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
    pub(super) fn floor(&self, worker: Option<&Worker>) -> Floor {
        if self.voice.controls_tasks() {
            // Also while it connects: a hold needs no answer from the cloud.
            Floor::Free
        } else if self.voice.talking() || self.duplex.requested_or_active() {
            // A pending switch counts too.
            // A task ends it, also one of an MCP client. Only a Handoff to a
            // local model waits for the person instead.
            worker
                .and_then(super::silent_handoff)
                .map_or(Floor::End, |_| Floor::Refuse(SWITCHING))
        } else {
            Floor::Free
        }
    }

    /// Whether a request that comes now may have been said to a conversation:
    /// while it is on or connects, and as long after it as a request of its
    /// own can still arrive. Pause words alone say no request.
    pub(crate) fn voiced(&self) -> bool {
        let (controls, hears) = {
            let seat = self.voice.seat.lock().unwrap();
            (seat.controls_tasks, seat.hears_requests())
        };
        hears || (controls && !self.voice.is_local() && self.duplex.requested_or_active())
    }

    pub(super) fn end_voice(&self, event: &str) {
        let told = self.voice.retire();
        if self.duplex.stop() || told {
            (self.sink)(event.to_owned());
        }
    }

    /// Ends what runs now for a reason that is not the person's switch.
    fn lose_voice(&self) {
        let event = if self.voice.is_local() { WORDS_LOST } else { VOICE_LOST };
        self.end_voice(event);
    }

    pub(super) fn end_voice_for_task(&self) {
        let event = if self.voice.is_local() { WORDS_LOST } else { VOICE_ENDED };
        self.end_voice(event);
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
        if remote && !off {
            return;
        }
        drop(admission);
        let sent = self.voice.tell(line);
        if off {
            self.duplex.stop();
        }
        match sent {
            Some(Ok(())) => {}
            // Closing the bar can say off before anything was on.
            _ if off => {
                self.voice.retire();
                (self.sink)(VOICE_OFF.to_owned());
            }
            Some(Err(_)) => self.lose_voice(),
            None => {}
        }
    }

    fn voice_on(&self, admission: MutexGuard<'_, Admission>, command: &Value, line: &str, remote: bool, idle: bool) {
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
                    let provider = bar::provider(&config).ok_or(NOT_VOICE)?;
                    // Rebuilt from what was selected: no field of the page's.
                    let line = bar::opening(&config, command["voice_sound"] != false).ok_or(NOT_VOICE)?;
                    Ok((provider, config, line))
                })
        };
        let (provider, config, line) = match picked {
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
        // waits here, and then for the word of this conversation.
        let slot = self.voice.running.lock().unwrap();
        drop(admission);
        let open = |emit, exit| (self.voice.open)(provider, &config, emit, exit);
        let launch = Launch {
            local: false,
            line: &line,
            open: &open,
        };
        if self.converse(slot, launch).is_err() {
            self.end_voice(VOICE_LOST);
        }
    }

    /// Off for pause words, whoever asks and whatever became of their task.
    /// False when none listen.
    pub(super) fn end_words(&self) -> bool {
        if !self.voice.is_local() {
            return false;
        }
        self.end_voice(WORDS_LOST);
        true
    }

    /// After the person's own F8 for this task. `slot` was taken while the
    /// task was looked at, so no other one can have begun since.
    pub(super) fn begin_words(&self, slot: VoiceSlot<'_>, dir: PathBuf, task: String) -> io::Result<()> {
        let open = |emit, exit| (self.voice.words)(dir.clone(), task.clone(), emit, exit);
        let launch = Launch {
            local: true,
            line: WORDS_ON,
            open: &open,
        };
        let begun = self.converse(slot.0, launch);
        if begun.is_err() {
            self.end_voice(WORDS_LOST);
        }
        begun
    }

    /// Taken under the locks of the Agent, and held while they are let go.
    pub(super) fn voice_slot(&self) -> VoiceSlot<'_> {
        VoiceSlot(self.voice.running.lock().unwrap())
    }

    /// Each switch gets a new worker, so that a late line, exit or microphone
    /// frame of the last one belongs to nobody.
    fn converse(&self, mut slot: MutexGuard<'_, Option<Conversation>>, launch: Launch<'_>) -> io::Result<()> {
        let lost = if launch.local { WORDS_LOST } else { VOICE_LOST };
        let mine = self.voice.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.voice.seat.lock().unwrap().leave(None);
        *slot = None;
        // Keep the click that asked for this one, not the old microphone.
        if self.duplex.stop_device() {
            (self.sink)(VOICE_LOST.to_owned());
        }
        let generation = self.voice.generation.clone();
        let current = move || generation.load(Ordering::SeqCst) == mine;
        let (alive, on) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
        let write = self.voice_microphone(current.clone());
        let (sink, duplex, said, mic) = (self.sink.clone(), self.duplex.clone(), on.clone(), current.clone());
        let ends = self.voice.ends.clone();
        let emit = Box::new(move |line: String| {
            if !mic() || duplex.receive_current(&line, write.clone(), &mic) {
                return;
            }
            // The line can come from a task's end that the page is about to hear of, see `tee`. The conversation's
            // thread holds nothing here that the page or the task could wait for.
            drop(ends.lock().unwrap());
            let state = live_voice(&line);
            if let Some(state) = state {
                said.store(state, Ordering::SeqCst);
            }
            if mic() {
                sink(line);
                // It ended while this line was on its way: the last word is off.
                if state == Some(true) && !mic() {
                    sink(lost.to_owned());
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
                sink(lost.to_owned());
            }
        });
        let opened = (launch.open)(emit, exit)?;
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
            local: launch.local,
        });
        started.backend.send(launch.line)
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
            self.lose_voice();
        }
    }

    /// The app is about to exit. The task ends first, so that it does nothing
    /// more while what the conversation cost is booked.
    pub(crate) fn end_voice_at_exit(&self) {
        let _none_starts = self.admission.lock().unwrap();
        self.replace(false);
        self.voice.retire();
        self.duplex.stop();
        crate::native_voice::cloud::settle(EXIT_WAIT);
    }

    /// The person changed something voice depends on: it does not come back
    /// by itself.
    pub(crate) fn cancel_realtime_voice(&self) {
        let _admission = self.admission.lock().unwrap();
        if self.voice.is_up() {
            self.lose_voice();
        }
    }
}

/// For the tests of the voice workers that run a whole task beside them.
#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
type Worked = io::Result<(Box<dyn AgentBackend>, VoiceFeed)>;

#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
impl Agent {
    /// The conversation comes from here and not from a provider.
    pub(crate) fn with_conversation(
        mut self,
        open: impl Fn(Provider, &Invocation, Emit, Exit) -> Worked + Send + Sync + 'static,
    ) -> Self {
        self.duplex.be_silent();
        self.voice.open = Box::new(move |provider, config, emit, exit| seated(open(provider, config, emit, exit)));
        self
    }

    /// So do the pause words of the tray.
    pub(crate) fn with_pause_words(mut self, open: impl Fn(String, Emit, Exit) -> Worked + Send + Sync + 'static) -> Self {
        self.duplex.be_silent();
        self.voice.words = Box::new(move |_, task, emit, exit| seated(open(task, emit, exit)));
        self
    }

    pub(crate) fn ask_for_microphone(&self) {
        self.duplex.request();
    }
}

#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
fn seated(worked: Worked) -> io::Result<Opened> {
    let (backend, feed) = worked?;
    Ok(Opened {
        backend,
        controls_tasks: true,
        feed: Some(feed),
    })
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests;
