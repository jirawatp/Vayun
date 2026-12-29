//! Pause words without cloud voice, for one task on this computer: "stop" and "wait" pause it, and nothing else that is
//! said does anything. Nothing heard leaves this computer, and no word of it is kept or shown.
//!
//! The person agrees to it for one task (`agent/local_pause.rs`). So it ends with that task, with any pause and with the
//! switch. When the microphone or the recognizer fails, or sound was missed, the task is paused first: a "stop" may have
//! been in it.
use super::bar::Shares;
use super::desk::Desk;
use super::ear::{Found, Listener};
use super::text::Checks;
use super::{local_request, status, windows, Frame, FAILED, LOCAL, OFF, RESTRICTED, UNAVAILABLE};
use crate::backend::AgentBackend;
use crate::mcp_native::parse_json;
use crate::native_agent::holds::{Holder, TaskControl, TaskNote, VoiceFeed};
use serde_json::json;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use vayun_voice_session::{Block, Ear, Edge, Hands as _, Held, Ledger, LocalVoice, Output, World};

const HEARD: &str = "Local pause word heard.";
const MAX_COMMAND: usize = 256 * 1024;
/// Three seconds of the microphone.
const FRAMES: usize = 150;
/// A working microphone always sends sound.
const MIC_SILENT: Duration = Duration::from_secs(10);
/// More than both threads ever send together.
const NEWS: usize = 8;

/// The speech models, loaded on the thread that uses them.
type Ears = (Box<dyn Listener>, Box<dyn Ear>);
type Load = Box<dyn FnOnce() -> Option<Ears> + Send>;

enum News {
    /// The models are loaded: the microphone may open.
    Ready,
    Over,
}

#[derive(Default)]
struct State {
    worker: Option<TaskControl>,
    /// Sound counts from the moment the microphone may open.
    listens: bool,
    /// Why it ends, as said first. A pause and the end of the switch each stop the listening too.
    why: Option<&'static str>,
    over: bool,
}

/// What the threads and the task's worker share. Its lock is held for a moment only, and never while a `TaskControl` is
/// called: the worker calls the feed under its own lock.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<State>>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_over(&self) -> bool {
        self.lock().over
    }

    fn worker(&self) -> Option<TaskControl> {
        self.lock().worker.clone()
    }

    /// No task waits for these words before it starts (`ready` stays false), and none tells them a word of its own.
    fn feed(&self) -> VoiceFeed {
        let shared = self.clone();
        let send = move |note| {
            let mut state = shared.lock();
            if let TaskNote::Worker(control) = note {
                state.worker = (!state.over).then_some(control);
            }
            !state.over
        };
        VoiceFeed {
            send: Arc::new(send),
            ready: Arc::default(),
            answers: false,
            words: false,
        }
    }

    fn because(&self, reason: &'static str) {
        self.lock().why.get_or_insert(reason);
    }

    fn pause(&self) {
        if let Some(worker) = self.worker() {
            worker.pause(Holder::Voice);
        }
    }

    /// Nothing is heard any more. A pause stays as it is.
    fn finish(&self) -> &'static str {
        let (worker, why) = {
            let mut state = self.lock();
            (state.over, state.listens) = (true, false);
            (state.worker.take(), state.why)
        };
        if let Some(worker) = worker {
            worker.let_go(true);
        }
        why.unwrap_or(OFF)
    }
}

/// For the person's own click in the tray, never for a command of the page. The feed is for the worker that runs the task
/// and must be attached before the switch is sent. `emit` and `on_exit` are called from this worker's thread only.
/// It listens for `task` and for no other one, also when that one began before the switch arrived.
pub(crate) fn open(
    dir: PathBuf,
    task: String,
    emit: impl Fn(String) + Send + 'static,
    on_exit: impl FnOnce() + Send + 'static,
) -> io::Result<(Box<dyn AgentBackend>, VoiceFeed)> {
    let load = move || -> Option<Ears> {
        let library = windows::library(&dir)?;
        let listener = windows::silero(&dir, &library)?;
        Some((Box::new(listener), Box::new(windows::commands(&dir, &library)?)))
    };
    let (backend, feed) = launch(task, Box::new(load), MIC_SILENT, emit, on_exit)?;
    Ok((Box::new(backend), feed))
}

fn launch(
    task: String,
    load: Load,
    silent: Duration,
    emit: impl Fn(String) + Send + 'static,
    on_exit: impl FnOnce() + Send + 'static,
) -> io::Result<(Backend, VoiceFeed)> {
    let shared = Shared::default();
    let (news, told) = sync_channel(NEWS);
    let mine = shared.clone();
    thread::Builder::new().name("vayun-local-voice".into()).spawn(move || {
        let _ = catch_unwind(AssertUnwindSafe(|| tell(&told, &mine, &emit)));
        mine.finish();
        drop(told);
        on_exit();
    })?;
    let feed = shared.feed();
    let backend = Backend {
        task,
        shared,
        news,
        load: Some(load),
        silent,
        frames: None,
    };
    Ok((backend, feed))
}

/// Until the first word that it is over. This thread never waits for the models, so an "off" is told at once.
fn tell(news: &Receiver<News>, shared: &Shared, emit: &impl Fn(String)) {
    loop {
        match news.recv() {
            Ok(News::Ready) => {
                status(emit, true, LOCAL);
                emit(json!({"dir": "event", "type": "voice_ready"}).to_string());
            }
            Ok(News::Over) => return status(emit, false, shared.finish()),
            Err(_) => return,
        }
    }
}

struct Backend {
    /// The one that the person agreed to.
    task: String,
    shared: Shared,
    news: SyncSender<News>,
    /// Until the switch.
    load: Option<Load>,
    silent: Duration,
    frames: Option<SyncSender<Frame>>,
}

impl Backend {
    fn over(&mut self, reason: &'static str) {
        self.shared.because(reason);
        (self.load, self.frames) = (None, None);
        let _ = self.news.try_send(News::Over);
    }

    /// Something may have been missed.
    fn failed(&mut self) {
        self.shared.because(FAILED);
        self.shared.pause();
        self.over(FAILED);
    }

    fn start(&mut self, load: Load) {
        // The next one may begin before the switch arrives, or while the models are loading.
        let now = self.shared.worker().and_then(|worker| worker.task());
        if now.as_ref() != Some(&self.task) {
            return self.over(OFF);
        }
        let task = self.task.clone();
        let (frames, sound) = sync_channel(FRAMES);
        let (shared, news, silent) = (self.shared.clone(), self.news.clone(), self.silent);
        let listen = move || {
            let mut ready = false;
            let words = AssertUnwindSafe(|| {
                listen(load, &shared, &task, &sound, silent, || {
                    ready = true;
                    let _ = news.try_send(News::Ready);
                })
            });
            let reason = catch_unwind(words).unwrap_or(if ready { FAILED } else { UNAVAILABLE });
            shared.because(reason);
            if reason == FAILED {
                shared.pause();
            }
            let _ = news.try_send(News::Over);
        };
        match thread::Builder::new().name("vayun-pause-words".into()).spawn(listen) {
            Ok(_) => self.frames = Some(frames),
            Err(_) => self.over(UNAVAILABLE),
        }
    }

    fn hear(&mut self, frame: Option<Frame>) {
        let Some(frames) = &self.frames else { return };
        if !self.shared.lock().listens {
            return;
        }
        let missed = match frame {
            Some(frame) => matches!(frames.try_send(frame), Err(TrySendError::Full(_))),
            None => true,
        };
        // One that ended has said why.
        if missed {
            self.failed();
        }
    }
}

impl AgentBackend for Backend {
    fn send(&mut self, line: &str) -> io::Result<()> {
        if self.shared.is_over() {
            return Ok(()); // the page was told, or is about to be
        }
        if let Some(frame) = Frame::of_line(line) {
            self.hear(Some(frame));
            return Ok(());
        }
        let command = (line.len() <= MAX_COMMAND)
            .then(|| parse_json(line.as_bytes()))
            .flatten()
            .filter(|msg| msg["dir"] == "command");
        let Some((msg, kind)) = command.as_ref().and_then(|msg| Some((msg, msg["type"].as_str()?))) else {
            self.failed();
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid voice command"));
        };
        match kind {
            "voice_pcm" => self.hear(Frame::parse(msg)),
            "set_live_voice" => match self.load.take() {
                Some(load) if local_request(msg) => self.start(load),
                Some(_) if msg["on"] == true => self.over(RESTRICTED),
                _ => self.over(OFF),
            },
            "voice_device_failed" => self.failed(),
            "private_mode" | "input_settings" | "set_mode" | "start" | "drive" | "follow_up" | "pause" | "stop" => {
                self.over(OFF);
            }
            _ => {}
        }
        Ok(())
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        // Core holds its lifecycle lock here: never join a thread.
        self.over(OFF);
    }
}

/// Nothing is spent here.
struct NoMoney;

impl Ledger for NoMoney {
    fn snapshot(&mut self) -> Option<(f64, f64)> {
        None
    }

    fn add(&mut self, _: f64) {}
}

/// Returns why it ended. The caller pauses the task on `FAILED`.
fn listen(
    load: Load,
    shared: &Shared,
    task: &str,
    sound: &Receiver<Frame>,
    silent: Duration,
    ready: impl FnOnce(),
) -> &'static str {
    let Some((mut listener, mut ear)) = load() else {
        return UNAVAILABLE;
    };
    let began = Instant::now();
    let mut desk = Desk::new(began, Shares::default(), false);
    if let Some(worker) = shared.worker() {
        desk.take(worker);
    }
    let goes_on = |desk: &Desk| !shared.is_over() && desk.task() == task && desk.held() == Held::No;
    if !goes_on(&desk) {
        return OFF;
    }
    let mut voice = LocalVoice::default();
    voice.turn_on(false);
    shared.lock().listens = true;
    ready();
    loop {
        let frame = match sound.recv_timeout(silent) {
            Ok(frame) => frame,
            Err(RecvTimeoutError::Timeout) => return FAILED,
            Err(RecvTimeoutError::Disconnected) => return OFF, // the switch, and whoever used it has said why
        };
        if !goes_on(&desk) {
            return OFF;
        }
        let Some(heard) = listener.feed(&frame.0) else {
            return FAILED;
        };
        let edge = match &heard.found {
            None => None,
            Some(Found::Start(preroll)) => Some(Edge::Start(preroll)),
            Some(Found::Cancel) => Some(Edge::Cancel),
            Some(Found::End) => Some(Edge::End),
        };
        let block = Block {
            pcm: &frame.0,
            edges: edge.as_slice(),
            speaking: heard.speaking,
            speech_s: heard.speech_s,
        };
        let mut world = World {
            now: began.elapsed().as_secs_f64(),
            hands: &mut desk,
            ledger: &mut NoMoney,
            text: &Checks,
        };
        voice.mic(&mut world, &mut *ear, &block);
        if let Some(Found::Start(mut preroll)) = heard.found {
            preroll.fill(0);
        }
        // What it says to the page is in the reason that voice ends with.
        let resets = voice
            .drain()
            .iter()
            .any(|output| matches!(output, Output::ResetDetector));
        if !voice.is_on() || (resets && !listener.reset()) {
            return FAILED;
        }
        if desk.held() == Held::Voice {
            return HEARD;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::ear::Heard;
    use super::super::FRAME;
    use super::*;
    use crate::native_agent::holds::Fixture;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use serde_json::Value;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use vayun_voice_session::EarFault;

    const WAIT: Duration = Duration::from_secs(5);
    const SWITCH: &str = r#"{"dir":"command","type":"set_live_voice","on":true}"#;

    // The first byte of a frame says what this computer makes of it.
    const QUIET: u8 = 0;
    const START: u8 = 1;
    const STOP: u8 = 2;
    const OTHER: u8 = 3;
    const END: u8 = 4;
    const DEAF: u8 = 5;
    const GARBLED: u8 = 6;
    const PANIC: u8 = 7;
    const HANG: u8 = 8;

    #[derive(Clone, Default)]
    struct Stage {
        loads: Arc<AtomicUsize>,
        loading: Arc<AtomicBool>,
        hangs: Arc<AtomicBool>,
        hung: Arc<AtomicBool>,
        missing: bool,
        silent: Option<Duration>,
    }

    struct Marked(Stage, bool);

    impl Listener for Marked {
        fn feed(&mut self, frame: &[u8; FRAME]) -> Option<Heard> {
            let found = match frame[0] {
                START => {
                    self.1 = true;
                    Some(Found::Start(frame.to_vec()))
                }
                END => {
                    self.1 = false;
                    Some(Found::End)
                }
                DEAF => return None,
                PANIC => panic!("asked for"),
                HANG => {
                    self.0.hung.store(true, Ordering::Release);
                    wait_while(&self.0.hangs);
                    None
                }
                _ => None,
            };
            Some(Heard {
                found,
                speaking: self.1,
                speech_s: 0.1,
            })
        }

        fn reset(&mut self) -> bool {
            true
        }
    }

    struct Words(&'static str);

    impl Ear for Words {
        fn begin(&mut self) -> Result<(), EarFault> {
            self.0 = "";
            Ok(())
        }

        fn accept(&mut self, pcm: &[u8]) -> Result<String, EarFault> {
            match pcm[0] {
                STOP => self.0 = "stop",
                OTHER => self.0 = "send it to the printer",
                GARBLED => return Err(EarFault),
                _ => {}
            }
            self.finish()
        }

        fn finish(&mut self) -> Result<String, EarFault> {
            Ok(self.0.to_owned())
        }
    }

    fn wait_while(held: &AtomicBool) {
        while held.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(1));
        }
    }

    struct Rig {
        backend: Option<Backend>,
        view: TaskControl,
        task: Fixture,
        events: mpsc::Receiver<Value>,
        exits: Arc<AtomicUsize>,
    }

    impl Rig {
        /// A task runs, and nothing listens yet.
        fn new(stage: &Stage) -> Self {
            let (view, task) = Fixture::new();
            task.begin("t1", "open the notes", true, true);
            let (tx, events) = mpsc::channel();
            let exits = Arc::new(AtomicUsize::new(0));
            let (stage, exited) = (stage.clone(), exits.clone());
            let silent = stage.silent.unwrap_or(MIC_SILENT);
            let load = move || -> Option<Ears> {
                stage.loads.fetch_add(1, Ordering::AcqRel);
                wait_while(&stage.loading);
                let ears = (!stage.missing).then(|| (Marked(stage.clone(), false), Words("")));
                ears.map(|(listener, ear)| (Box::new(listener) as Box<dyn Listener>, Box::new(ear) as Box<dyn Ear>))
            };
            let emit = move |line: String| {
                let _ = tx.send(serde_json::from_str(&line).unwrap());
            };
            let on_exit = move || {
                exited.fetch_add(1, Ordering::AcqRel);
            };
            let (backend, feed) = launch("t1".into(), Box::new(load), silent, emit, on_exit).unwrap();
            view.attach(feed);
            Self {
                backend: Some(backend),
                view,
                task,
                events,
                exits,
            }
        }

        fn listening(stage: &Stage) -> Self {
            let mut rig = Self::new(stage);
            rig.send(SWITCH);
            let on = rig.event();
            assert_eq!((&on["on"], &on["reason"]), (&json!(true), &json!(LOCAL)));
            assert_eq!(rig.event()["type"], "voice_ready");
            rig
        }

        fn send(&mut self, line: &str) {
            self.backend.as_mut().unwrap().send(line).unwrap();
        }

        fn hears(&mut self, markers: &[u8]) {
            for marker in markers {
                self.send(&pcm(*marker));
            }
        }

        fn event(&self) -> Value {
            self.events.recv_timeout(WAIT).expect("an event")
        }

        /// The last event of all, and how the task is held then and later.
        fn ends(&mut self, reason: &str, holder: Option<Holder>) {
            let off = self.event();
            assert_eq!((&off["on"], &off["reason"]), (&json!(false), &json!(reason)));
            assert_eq!(self.view.holder(), holder, "{reason}");
            let started = Instant::now();
            while self.exits.load(Ordering::Acquire) == 0 && started.elapsed() < WAIT {
                thread::sleep(Duration::from_millis(1));
            }
            self.send(&pcm(STOP));
            self.send(SWITCH);
            thread::sleep(Duration::from_millis(30));
            assert_eq!(self.exits.load(Ordering::Acquire), 1);
            assert!(self.events.try_recv().is_err(), "nothing follows the end");
            assert_eq!(self.view.holder(), holder, "{reason}");
        }
    }

    fn pcm(marker: u8) -> String {
        let mut frame = [0x20; FRAME];
        frame[0] = marker;
        json!({"dir": "command", "type": "voice_pcm", "pcm": STANDARD.encode(frame)}).to_string()
    }

    fn command(kind: &str) -> String {
        json!({"dir": "command", "type": kind}).to_string()
    }

    /// The tray's switch, the word and the button, with the real worker of a local task beside it.
    #[cfg(any(feature = "qa-agent", not(feature = "qa-shell")))]
    #[test]
    fn a_pause_word_pauses_a_real_task_until_the_person_resumes_it() {
        use crate::{agent::Agent, backend::Invocation};
        let (tx, events) = mpsc::channel();
        let sink = move |line: String| {
            let _ = tx.send(serde_json::from_str::<Value>(&line).unwrap());
        };
        let agent = Agent::new(Arc::new(sink))
            .with_overlay_route(|_, _| {
                Ok(Invocation {
                    program: Default::default(),
                    cwd: "absent-test-runtime".into(),
                    args: vec!["--native-agent".into(), "--local-visual".into()],
                    env: vec![
                        ("VAYUN_PROVIDER".into(), "ollama".into()),
                        ("VAYUN_MODEL".into(), "offline-check".into()),
                    ],
                })
            })
            .with_pause_words(|task, emit, exit| {
                assert_eq!(task, "t1");
                let load =
                    || -> Option<Ears> { Some((Box::new(Marked(Stage::default(), false)), Box::new(Words("")))) };
                let (backend, feed) = launch(task, Box::new(load), MIC_SILENT, emit, exit)?;
                Ok((Box::new(backend) as Box<dyn AgentBackend>, feed))
            });
        let until = |kind: &str| loop {
            let event = events.recv_timeout(WAIT).unwrap();
            if event["type"] == kind {
                break event;
            }
        };
        let tell = |kind: &str| agent.send(&json!({"dir":"command","type":kind,"task":"t1"}).to_string());
        agent.send(
            r#"{"dir":"command","type":"start","task":"t1","mode":"act","text":"Read Notes","ui":["confirm_picture"]}"#,
        );
        let first = until("confirm")["id"].clone();
        agent.toggle_local_pause(|| true).unwrap();
        assert_eq!(until("live_voice")["reason"], LOCAL);
        assert!(!agent.voiced(), "it says no request");
        for marker in [START, STOP, END] {
            agent.send(&pcm(marker));
        }
        // Two threads tell it, in any order.
        let (mut paused, mut off) = (Value::Null, Value::Null);
        while paused.is_null() || off.is_null() {
            let event = events.recv_timeout(WAIT).unwrap();
            match event["type"].as_str() {
                Some("paused") => paused = event,
                Some("live_voice") => off = event,
                _ => {}
            }
        }
        assert_eq!(
            (&paused["reason"], &off["on"]),
            (&json!("Paused by voice"), &json!(false))
        );
        assert!(agent.is_busy());
        let answer = json!({"dir":"command","type":"answer","task":"t1","id":first,"allow":true});
        agent.send(&answer.to_string());
        thread::sleep(Duration::from_millis(100));
        assert!(events.try_recv().is_err(), "an old yes is worth nothing");
        tell("resume");
        assert_ne!(until("confirm")["id"], first, "it asks anew");
        tell("stop");
        until("stopped");
    }

    #[test]
    fn a_pause_word_pauses_the_task_and_ends_the_listening() {
        let mut rig = Rig::listening(&Stage::default());
        rig.hears(&[QUIET, START, STOP]);
        rig.ends(HEARD, Some(Holder::Voice));
        rig.task.resume();
        assert!(rig.task.free(), "the button ends it");
    }

    #[test]
    fn no_other_speech_touches_the_task_or_reaches_the_page() {
        let mut rig = Rig::listening(&Stage::default());
        rig.hears(&[START, OTHER, OTHER, END, QUIET, START, OTHER]);
        thread::sleep(Duration::from_millis(50));
        assert!(rig.view.holder().is_none() && rig.task.free());
        assert!(rig.events.try_recv().is_err());
        rig.hears(&[STOP]);
        rig.ends(HEARD, Some(Holder::Voice));
    }

    #[test]
    fn it_ends_with_its_task_with_any_pause_and_with_the_switch() {
        for kind in [
            "private_mode",
            "input_settings",
            "start",
            "follow_up",
            "pause",
            "stop",
            "set_live_voice",
        ] {
            let mut rig = Rig::listening(&Stage::default());
            rig.send(&command(kind));
            rig.ends(OFF, None);
        }
        for by in [Holder::Button, Holder::Hands] {
            let mut rig = Rig::listening(&Stage::default());
            rig.task.hold(by);
            rig.hears(&[QUIET]);
            rig.ends(OFF, Some(by));
        }
        let mut rig = Rig::listening(&Stage::default());
        rig.task.end();
        rig.task.begin("t2", "another", true, true);
        rig.hears(&[START, STOP]);
        rig.ends(OFF, None);
        let mut rig = Rig::listening(&Stage::default());
        rig.backend = None;
        assert_eq!(rig.event()["reason"], OFF);
    }

    #[test]
    fn whatever_may_have_missed_a_stop_pauses_the_task_first() {
        let device = json!({"dir": "command", "type": "voice_device_failed", "reason": "gone"}).to_string();
        let half = json!({"dir": "command", "type": "voice_pcm", "pcm": "AA=="}).to_string();
        for line in [device, half, pcm(DEAF), pcm(PANIC)] {
            let mut rig = Rig::listening(&Stage::default());
            rig.send(&line);
            rig.ends(FAILED, Some(Holder::Voice));
        }
        let mut rig = Rig::listening(&Stage::default());
        rig.hears(&[START, GARBLED]);
        rig.ends(FAILED, Some(Holder::Voice));
        let mut rig = Rig::listening(&Stage {
            silent: Some(Duration::from_millis(20)),
            ..Stage::default()
        });
        rig.ends(FAILED, Some(Holder::Voice));
    }

    #[test]
    fn a_recognizer_that_hangs_pauses_the_task_without_it() {
        let stage = Stage::default();
        stage.hangs.store(true, Ordering::Release);
        let mut rig = Rig::listening(&stage);
        rig.hears(&[HANG]);
        let started = Instant::now();
        while !stage.hung.load(Ordering::Acquire) {
            assert!(started.elapsed() < WAIT);
            thread::sleep(Duration::from_millis(1));
        }
        rig.hears(&[QUIET; FRAMES + 1]);
        rig.ends(FAILED, Some(Holder::Voice));
        // The button has it now, whatever the late thread does.
        rig.task.resume();
        stage.hangs.store(false, Ordering::Release);
        thread::sleep(Duration::from_millis(50));
        assert!(rig.view.holder().is_none());
    }

    #[test]
    fn without_the_models_no_microphone_opens_and_the_task_goes_on() {
        let mut rig = Rig::new(&Stage {
            missing: true,
            ..Stage::default()
        });
        rig.send(SWITCH);
        rig.ends(UNAVAILABLE, None);
    }

    #[test]
    fn an_off_while_the_models_load_is_told_at_once() {
        let stage = Stage::default();
        stage.loading.store(true, Ordering::Release);
        let mut rig = Rig::new(&stage);
        rig.send(SWITCH);
        rig.send(r#"{"dir":"command","type":"set_live_voice","on":false}"#);
        rig.ends(OFF, None);
        stage.loading.store(false, Ordering::Release);
        thread::sleep(Duration::from_millis(50));
        assert!(rig.events.try_recv().is_err(), "no microphone opens");
    }

    #[test]
    fn the_task_that_began_while_the_models_loaded_is_not_listened_to() {
        let stage = Stage::default();
        stage.loading.store(true, Ordering::Release);
        let mut rig = Rig::new(&stage);
        rig.send(SWITCH);
        rig.task.end();
        rig.task.begin("t2", "another", true, true);
        assert!(rig.task.free(), "no task waits for these words");
        stage.loading.store(false, Ordering::Release);
        rig.ends(OFF, None);
    }

    #[test]
    fn only_the_plain_switch_loads_anything_and_only_for_a_task() {
        for (line, reason) in [
            (
                r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"openai"}"#,
                RESTRICTED,
            ),
            (
                r#"{"dir":"command","type":"set_live_voice","on":true,"voice_answers":true}"#,
                RESTRICTED,
            ),
            (r#"{"dir":"command","type":"set_live_voice","on":false}"#, OFF),
        ] {
            let stage = Stage::default();
            let mut rig = Rig::new(&stage);
            rig.send(line);
            rig.ends(reason, None);
            assert_eq!(stage.loads.load(Ordering::Acquire), 0);
        }
        for next in [false, true] {
            let stage = Stage::default();
            let mut rig = Rig::new(&stage);
            rig.task.end();
            if next {
                rig.task.begin("t2", "another", true, true);
            }
            rig.send(SWITCH);
            rig.ends(OFF, None);
            assert_eq!(stage.loads.load(Ordering::Acquire), 0);
        }
    }

    #[test]
    fn a_line_that_is_no_command_ends_it_with_a_pause() {
        let mut rig = Rig::listening(&Stage::default());
        assert!(rig.backend.as_mut().unwrap().send("{").is_err());
        rig.ends(FAILED, Some(Holder::Voice));
    }
}
