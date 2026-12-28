//! The whole worker against an in-memory service and synthetic PCM: no network, device, model, key or real ledger.
use super::*;
use crate::native_voice::ear::{Found, Heard};
use crate::native_voice::realtime::connection::{Endpoint, Limits, Scribe, Transport};
use crate::native_voice::realtime::voice::{words, TurnId};
use crate::native_voice::FRAME;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::mpsc;
use std::time::Instant;
use vayun_voice_session::EarFault;

mod tasks;
mod whole;

const WAIT: Duration = Duration::from_secs(5);
// The first byte of a frame is what the detector makes of it, and which word the local recognizer hears.
const QUIET: u8 = 0;
const START: u8 = 1;
const SPEECH: u8 = 2;
const END: u8 = 3;
const BROKEN: u8 = 4;
/// Three more seconds of speech.
const LONG: u8 = 5;
/// It was no speech after all.
const NOISE: u8 = 6;
const STOP: u8 = 7;
const NOTES_WORDS: u8 = 8;
/// The recognizer fails.
const GARBLED: u8 = 9;
/// The conversation's thread hangs here while the stage says so.
const HANG: u8 = 10;
const PANIC: u8 = 11;

#[derive(Default)]
struct Server {
    incoming: VecDeque<Value>,
    sent: Vec<Value>,
    gone: bool,
    /// What is sent now waits, as on a network that takes nothing.
    jammed: bool,
    /// It waits now.
    stuck: bool,
}

struct Socket {
    endpoint: Endpoint,
    server: Arc<Mutex<Server>>,
}

impl Transport for Socket {
    fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    fn send(&mut self, text: &str, _: Instant) -> Result<(), TransportFault> {
        let mut server = self.server.lock().unwrap();
        while server.jammed {
            server.stuck = true;
            drop(server);
            thread::sleep(Duration::from_millis(1));
            server = self.server.lock().unwrap();
        }
        if server.gone {
            return Err(TransportFault::Closed);
        }
        let event: Value = serde_json::from_str(text).unwrap();
        if event["type"] == "session.update" {
            server.incoming.push_back(json!({"type": "session.updated"}));
        }
        if event.get("setup").is_some() {
            server.incoming.push_back(json!({"setupComplete": {}}));
        }
        server.sent.push(event);
        Ok(())
    }

    fn recv(&mut self, _: Instant) -> Result<Option<String>, TransportFault> {
        {
            let mut server = self.server.lock().unwrap();
            if let Some(event) = server.incoming.pop_front() {
                return Ok(Some(event.to_string()));
            }
            if server.gone {
                return Err(TransportFault::Closed);
            }
        }
        thread::sleep(Duration::from_millis(1));
        Ok(None)
    }

    fn close(&mut self) {}
}

/// What the transcription was asked, and the answers it still gives.
#[derive(Default)]
struct Script {
    bodies: Vec<Vec<u8>>,
    answers: VecDeque<Result<Vec<u8>, TransportFault>>,
    running: usize,
    cancelled: usize,
}

/// One connection's transcription. The next connection has one of its own, which this one's end does not touch.
struct Scripted {
    script: Arc<Mutex<Script>>,
    running: Option<TurnId>,
}

impl Scribe for Scripted {
    fn url(&self) -> &str {
        words::URL
    }

    fn start(&mut self, turn: TurnId, body: Vec<u8>, _: Duration) -> Result<(), TransportFault> {
        if self.running.is_some() {
            return Err(TransportFault::Failed);
        }
        self.running = Some(turn);
        let mut script = self.script.lock().unwrap();
        script.running += 1;
        script.bodies.push(body);
        Ok(())
    }

    fn poll(&mut self) -> Option<(TurnId, Result<Vec<u8>, TransportFault>)> {
        let turn = self.running?;
        let mut script = self.script.lock().unwrap();
        let answer = script.answers.pop_front()?;
        script.running -= 1;
        self.running = None;
        Some((turn, answer))
    }

    fn cancel(&mut self) {
        if self.running.take().is_some() {
            let mut script = self.script.lock().unwrap();
            script.running -= 1;
            script.cancelled += 1;
        }
    }
}

impl Drop for Scripted {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn wait_while(held: &AtomicBool) {
    while held.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(1));
    }
}

#[derive(Default)]
struct Marked {
    speaking: bool,
    speech_s: f64,
    broken: Arc<AtomicBool>,
    resets: Arc<AtomicUsize>,
    hangs: Arc<AtomicBool>,
    hung: Arc<AtomicBool>,
}

impl Listener for Marked {
    fn feed(&mut self, frame: &[u8; FRAME]) -> Option<Heard> {
        let found = match frame[0] {
            QUIET => None,
            START => {
                (self.speaking, self.speech_s) = (true, 0.02);
                Some(Found::Start(frame.to_vec()))
            }
            END | NOISE => {
                self.speaking = false;
                Some(if frame[0] == END { Found::End } else { Found::Cancel })
            }
            BROKEN => return None,
            PANIC => panic!("asked for"),
            HANG => {
                self.hung.store(true, Ordering::Release);
                wait_while(&self.hangs);
                None
            }
            LONG => {
                self.speech_s += 3.0;
                None
            }
            _ => {
                self.speech_s += 0.02;
                None
            }
        };
        Some(Heard {
            found,
            speaking: self.speaking,
            speech_s: self.speech_s,
        })
    }

    fn reset(&mut self) -> bool {
        self.speaking = false;
        self.resets.fetch_add(1, Ordering::AcqRel);
        !self.broken.load(Ordering::Acquire)
    }
}

/// Hears one word in each marked frame.
#[derive(Default)]
struct Words(Vec<&'static str>);

impl Ear for Words {
    fn begin(&mut self) -> Result<(), EarFault> {
        self.0.clear();
        Ok(())
    }

    fn accept(&mut self, pcm: &[u8]) -> Result<String, EarFault> {
        for frame in pcm.chunks(FRAME) {
            match frame[0] {
                STOP => self.0.push("stop"),
                NOTES_WORDS => self.0.push("open the notes"),
                GARBLED => return Err(EarFault),
                _ => {}
            }
        }
        self.finish()
    }

    fn finish(&mut self) -> Result<String, EarFault> {
        Ok(self.0.join(" "))
    }
}

#[derive(Clone, Default)]
struct Stage {
    server: Arc<Mutex<Server>>,
    charges: Arc<Mutex<Vec<f64>>>,
    connects: Arc<AtomicUsize>,
    skew_ms: Arc<AtomicU64>,
    /// `connect` waits like a system call that a cancellation cannot interrupt.
    held: Arc<AtomicBool>,
    /// So does the loading of the speech models, the conversation at a marked frame, and a read of the display.
    loading: Arc<AtomicBool>,
    hangs: Arc<AtomicBool>,
    reading: Arc<AtomicBool>,
    /// The conversation reached that frame.
    hung: Arc<AtomicBool>,
    /// The service refuses the settings, this many times.
    refusals: Arc<AtomicUsize>,
    /// What each connection was opened with.
    openings: Arc<Mutex<Vec<(session::Opening, Shares)>>>,
    screens: Arc<Mutex<VecDeque<Option<Vec<u8>>>>>,
    broken: Arc<AtomicBool>,
    resets: Arc<AtomicUsize>,
    controls: bool,
    missing: Option<&'static str>,
    no_detector: bool,
    qwen: bool,
    gemini: bool,
    openrouter: bool,
    drafts: bool,
    script: Arc<Mutex<Script>>,
}

impl Stage {
    fn serve(&self, events: impl IntoIterator<Item = Value>) {
        self.server.lock().unwrap().incoming.extend(events);
    }

    /// Waits until the service was sent this many events of a kind.
    fn sent(&self, kind: &str, times: usize) {
        let deadline = Instant::now() + WAIT;
        loop {
            let kinds: Vec<Value> = {
                let server = self.server.lock().unwrap();
                server.sent.iter().map(|e| e["type"].clone()).collect()
            };
            if kinds.iter().filter(|k| *k == kind).count() >= times {
                return;
            }
            assert!(Instant::now() < deadline, "{kind} x{times} was not sent: {kinds:?}");
            thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Studio for Stage {
    type Socket = Socket;

    fn provider(&self) -> Provider {
        if self.qwen {
            Provider::Qwen
        } else if self.gemini {
            Provider::Gemini
        } else if self.openrouter {
            Provider::OpenRouter
        } else {
            Provider::OpenAi
        }
    }

    fn drafts(&self) -> bool {
        self.drafts
    }

    fn controls(&self) -> bool {
        self.controls
    }

    fn ready(&self) -> Result<(), &'static str> {
        wait_while(&self.loading);
        self.missing.map_or(Ok(()), Err)
    }

    fn listener(&self) -> Option<Box<dyn Listener>> {
        let marked = Marked {
            broken: self.broken.clone(),
            resets: self.resets.clone(),
            hangs: self.hangs.clone(),
            hung: self.hung.clone(),
            ..Marked::default()
        };
        (!self.no_detector).then(|| Box::new(marked) as Box<dyn Listener>)
    }

    fn ear(&self) -> Option<Box<dyn Ear>> {
        assert!(self.controls, "a voice that only talks needs no recognizer");
        Some(Box::new(Words::default()))
    }

    fn screen(&self, stop: &dyn Fn() -> bool) -> Option<Vec<u8>> {
        wait_while(&self.reading);
        let read = self.screens.lock().unwrap().pop_front().flatten();
        read.filter(|_| !stop())
    }

    fn spent(&self) -> Option<(f64, f64)> {
        let charges = self.charges.lock().unwrap();
        Some((charges.iter().sum(), charges.last().copied().unwrap_or(0.0)))
    }

    fn charge(&self, usd: f64) {
        self.charges.lock().unwrap().push(usd);
    }

    fn connect(
        &self,
        opening: &session::Opening,
        shares: Shares,
        budget: Budget,
        cancel: &Cancel,
    ) -> Result<VoiceConnection<Socket>, (Unreached, &'static str)> {
        self.openings.lock().unwrap().push((opening.clone(), shares));
        self.connects.fetch_add(1, Ordering::AcqRel);
        wait_while(&self.held);
        let refused = |n: usize| n.checked_sub(1);
        if self
            .refusals
            .try_update(Ordering::AcqRel, Ordering::Acquire, refused)
            .is_ok()
        {
            return Err(unreached(ConnFault::Setup(SetupFault::Refused)));
        }
        let clock = self.clone();
        let options = Options {
            limits: Limits {
                poll: Duration::from_millis(2),
                ..Limits::default()
            },
            cancel: cancel.clone(),
            clock: Box::new(move || clock.now()),
        };
        let consent = Consent {
            cloud_voice: true,
            screen: shares.task,
        };
        let setup = setup(opening, self.controls, self.drafts);
        let endpoint = match self.provider() {
            Provider::OpenAi => Endpoint::openai(),
            Provider::Qwen => Endpoint::qwen(Region::ApSoutheast1, "example").unwrap(),
            Provider::Gemini => Endpoint::gemini(),
            Provider::OpenRouter => Endpoint::openrouter(),
        };
        let socket = Socket {
            endpoint: endpoint.clone(),
            server: self.server.clone(),
        };
        let opened = match self.provider() {
            Provider::OpenAi => VoiceConnection::open(socket, consent, setup, budget, options),
            Provider::Qwen => VoiceConnection::open_qwen(socket, &endpoint, consent, setup, budget, options),
            Provider::Gemini => VoiceConnection::open_gemini(socket, consent, setup, budget, options),
            Provider::OpenRouter => {
                let scribe = Box::new(Scripted {
                    script: self.script.clone(),
                    running: None,
                });
                VoiceConnection::open_openrouter(socket, scribe, consent, setup, budget, options)
            }
        };
        let mut connection = opened.map_err(unreached)?;
        connection.share_idle_screen(shares.idle);
        Ok(connection)
    }

    fn now(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.skew_ms.load(Ordering::Acquire))
    }
}

struct Rig {
    stage: Stage,
    backend: Backend,
    events: mpsc::Receiver<Value>,
    seen: Vec<Value>,
    exits: Arc<AtomicUsize>,
}

fn on() -> Value {
    json!({"dir": "command", "type": "set_live_voice", "on": true, "voice_provider": "openai"})
}

/// What these frames are on the wire, in one piece.
fn sound(markers: &[u8]) -> String {
    let frames = markers
        .iter()
        .map(|&marker| pcm(marker)["pcm"].as_str().unwrap().to_owned());
    let bytes: Vec<u8> = frames.flat_map(|text| STANDARD.decode(text).unwrap()).collect();
    STANDARD.encode(bytes)
}

fn command(kind: &str) -> Value {
    json!({"dir": "command", "type": kind})
}

fn pcm(marker: u8) -> Value {
    // Loud enough to count as clear speech.
    let mut frame = [if marker == QUIET { 0 } else { 0x20 }; FRAME];
    frame[0] = marker;
    json!({"dir": "command", "type": "voice_pcm", "pcm": STANDARD.encode(frame)})
}

impl Rig {
    fn new(stage: Stage) -> Self {
        Self::sharing(stage, Shares::default())
    }

    /// What the saved settings let this voice share.
    fn sharing(stage: Stage, shares: Shares) -> Self {
        let (tx, events) = mpsc::channel();
        let exits = Arc::new(AtomicUsize::new(0));
        let exited = exits.clone();
        let emit = move |line: String| {
            let _ = tx.send(serde_json::from_str(&line).unwrap());
        };
        let on_exit = move || {
            exited.fetch_add(1, Ordering::AcqRel);
        };
        let backend = launch(stage.clone(), None, shares, emit, on_exit, Arc::default()).unwrap();
        Self {
            stage,
            backend,
            events,
            seen: Vec::new(),
            exits,
        }
    }

    /// Voice on, with its microphone and its first connection.
    fn talking() -> Self {
        let mut rig = Self::new(Stage::default());
        rig.send(on());
        rig.connected();
        rig
    }

    fn connected(&mut self) {
        self.until(|e| e["type"] == "live_voice" && e["connected"] == true);
    }

    fn quiet(&mut self, time: Duration) {
        thread::sleep(time);
        self.seen.extend(self.events.try_iter());
    }

    fn kinds(&self, kind: &str) -> usize {
        self.seen.iter().filter(|e| e["type"] == kind).count()
    }

    fn send(&mut self, msg: Value) {
        self.backend.send(&msg.to_string()).unwrap();
    }

    fn say(&mut self) {
        for marker in [START, SPEECH, END] {
            self.send(pcm(marker));
        }
    }

    fn until(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(event) = self.events.recv_timeout(left) else {
                panic!("the event did not come after {:?}", self.seen);
            };
            self.seen.push(event.clone());
            if wanted(&event) {
                return event;
            }
        }
    }

    fn off(&mut self) -> Value {
        self.until(|e| e["type"] == "live_voice" && e["on"] == false)
    }

    fn serve(&self, events: impl IntoIterator<Item = Value>) {
        self.stage.serve(events);
    }

    fn sent(&self, kind: &str, times: usize) {
        self.stage.sent(kind, times);
    }

    fn connects(&self) -> usize {
        self.stage.connects.load(Ordering::Acquire)
    }
}

/// The service's side of one sentence the model calls its tool for.
fn sentence(n: usize, kind: &str, usage: Value) -> Vec<Value> {
    let (item, response, call) = (format!("i{n}"), format!("r{n}"), format!("c{n}"));
    let arguments = json!({"kind": kind, "evidence": "private words"}).to_string();
    vec![
        json!({"type": "input_audio_buffer.committed", "item_id": item}),
        json!({"type": "response.created", "response": {"id": response}}),
        json!({"type": "response.function_call_arguments.done", "response_id": response, "call_id": call,
               "name": "intent", "arguments": arguments}),
        json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": item,
               "transcript": "private words"}),
        json!({"type": "response.done", "response": {"id": response, "usage": usage}}),
    ]
}

fn spoken(response: &str, bytes: usize) -> Vec<Value> {
    vec![
        json!({"type": "response.created", "response": {"id": response}}),
        json!({"type": "response.output_audio.delta", "response_id": response, "delta": STANDARD.encode(vec![1; bytes])}),
        json!({"type": "response.output_audio_transcript.delta", "response_id": response, "delta": "private answer"}),
    ]
}

fn small_cost() -> Value {
    json!({"input_tokens": 100, "output_tokens": 10})
}

#[test]
fn a_question_is_answered_aloud_and_speech_cuts_the_answer() {
    let mut rig = Rig::talking();
    let states: Vec<_> = rig
        .seen
        .iter()
        .map(|e| (e["type"].clone(), e["connected"].clone()))
        .collect();
    assert_eq!(
        states,
        [
            (json!("live_voice"), json!(false)),
            (json!("live_voice"), json!(false)),
            (json!("voice_ready"), Value::Null),
            (json!("voice_activity"), Value::Null),
            (json!("live_voice"), json!(true)),
        ],
        "what is heard before the session was accepted stays here"
    );
    assert_eq!(rig.seen[0]["reason"], CONNECTING);
    rig.send(pcm(QUIET));
    rig.until(|e| e["type"] == "voice_listening");
    rig.say();
    rig.sent("response.create", 1);
    rig.serve(sentence(1, "question", small_cost()));
    rig.sent("response.create", 2);
    rig.serve(spoken("a1", 3 * 9_600));
    for _ in 0..3 {
        let audio = rig.until(|e| e["type"] == "voice_audio");
        assert_eq!(STANDARD.decode(audio["pcm"].as_str().unwrap()).unwrap().len(), 9_600);
    }
    rig.send(pcm(START));
    rig.send(pcm(LONG)); // a cough alone cuts nothing
    rig.until(|e| e["type"] == "voice_cut");
    let played = rig.kinds("voice_audio");
    rig.serve(spoken("a1", 9_600));
    rig.quiet(Duration::from_millis(300));
    assert_eq!(
        rig.kinds("voice_audio"),
        played,
        "the rest of a cut reply is never heard"
    );
    rig.sent("response.cancel", 1);
    let kinds: Vec<_> = {
        let server = rig.stage.server.lock().unwrap();
        server
            .sent
            .iter()
            .map(|e| e["type"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        kinds[..4],
        [
            "session.update",
            "input_audio_buffer.append",
            "input_audio_buffer.commit",
            "response.create"
        ],
        "a quiet frame is never sent"
    );
    assert!(
        !format!("{:?}", rig.seen).contains("private"),
        "no transcript or model text"
    );
    assert!(!rig.stage.charges.lock().unwrap().is_empty());
}

#[test]
fn a_request_for_the_computer_is_said_to_be_not_done_and_no_task_event_is_emitted() {
    let mut rig = Rig::talking();
    rig.say();
    rig.sent("response.create", 1);
    rig.serve(sentence(1, "request", small_cost()));
    let shown = rig.until(|e| e["type"] == "voice_intent");
    assert_eq!(shown["done"], false);
    assert_eq!((&shown["text"], &shown["heard"]), (&json!(""), &json!("")));
    rig.sent("response.create", 2);
    for kind in ["voice_request", "voice_steer", "voice_answer", "voice_queue"] {
        assert!(!rig.seen.iter().any(|e| e["type"] == kind));
    }
}

#[test]
fn only_a_strict_local_opt_in_loads_or_connects_anything() {
    let mut rig = Rig::new(Stage::default());
    for (field, value, reason) in [
        ("voice_screen", json!(true), TALK_ONLY),
        ("voice_screen_idle", json!(true), TALK_ONLY),
        ("voice_answers", json!(true), TALK_ONLY),
        ("voice_continuous", json!(true), TALK_ONLY),
        ("voice_screen", json!("no"), UNSUPPORTED),
        ("voice_provider", json!("gemini"), UNSUPPORTED),
        ("voice_provider", Value::Null, UNSUPPORTED),
        ("voice_sound", json!(1), UNSUPPORTED),
        ("language", json!("say hello"), UNSUPPORTED),
        ("address", json!("https://example.invalid"), UNSUPPORTED),
        ("key", json!("synthetic"), UNSUPPORTED),
    ] {
        let mut msg = on();
        msg[field] = value;
        rig.send(msg);
        assert_eq!(rig.off()["reason"], reason, "{field}");
    }
    assert_eq!(rig.connects(), 0);
    let mut msg = on();
    msg["voice_answers"] = json!(false);
    msg["voice_sound"] = json!(false);
    msg["language"] = json!("th");
    let Ok(asked) = request(Provider::OpenAi, false, Shares::default(), &msg) else {
        panic!("refused")
    };
    assert_eq!((asked.sound, asked.shares), (false, Shares::default()));
    assert_eq!(asked.language.as_deref(), Some("th"));
}

#[test]
fn qwen_rejects_a_different_workspace_on_reconnect_before_looking_up_the_key() {
    let local = Local {
        bridge: PathBuf::new(),
        provider: Provider::Qwen,
        workspace: OnceLock::new(),
        drafts: false,
    };
    let [_, region, workspace] = crate::brain::NEEDS;
    local
        .workspace
        .set(Endpoint::qwen(Region::ApSoutheast1, "first").unwrap())
        .unwrap();
    for (area, name) in [
        ("cn-beijing", "first"),
        ("ap-southeast-1", "second"),
        ("other", "first"),
        ("cn-beijing", "invalid.example"),
    ] {
        assert!(local
            .qwen(|var| {
                if var == region {
                    return Some(area.into());
                }
                if var == workspace {
                    return Some(name.into());
                }
                panic!("workspace changed")
            })
            .is_none());
    }
}

#[test]
fn qwen_only_accepts_the_saved_provider_and_streams_speech_at_device_rate() {
    let mut rig = Rig::new(Stage {
        qwen: true,
        ..Default::default()
    });
    rig.send(on());
    assert_eq!(rig.off()["reason"], UNSUPPORTED);
    assert_eq!(rig.connects(), 0);
    let switch = serde_json::from_str(Provider::Qwen.opening(true)).unwrap();
    rig.send(switch);
    rig.connected();
    assert!(rig
        .seen
        .iter()
        .filter(|e| e["type"] == "live_voice")
        .all(|e| e["voice_provider"] == "qwen"));
    rig.send(pcm(QUIET));
    rig.until(|e| e["type"] == "voice_listening");
    rig.say();
    rig.sent("response.create", 1);
    {
        let server = rig.stage.server.lock().unwrap();
        let audio: Vec<_> = server
            .sent
            .iter()
            .filter(|e| e["type"] == "input_audio_buffer.append")
            .collect();
        // Every byte of the original device frames, and none of the quiet one.
        assert_eq!(audio.len(), 1);
        assert_eq!(audio[0]["audio"], sound(&[START, SPEECH]));
    }
    rig.serve(sentence(1, "question", small_cost()));
    rig.sent("response.create", 2);
    rig.serve([
        json!({"type":"response.created","response":{"id":"reply"}}),
        json!({"type":"response.audio.delta","response_id":"reply","delta":STANDARD.encode(vec![1;9600])}),
    ]);
    rig.until(|e| e["type"] == "voice_audio");
    rig.send(json!({"dir":"command","type":"set_live_voice","on":false}));
    assert_eq!(rig.off()["voice_provider"], "qwen");
    assert_eq!(rig.connects(), 1);
    assert!(!rig.seen.iter().any(|e| e.to_string().contains("private words")));
}

/// Waits until Gemini was sent this many messages with something at this place.
fn told_gemini(rig: &Rig, place: &str, times: usize) {
    let deadline = Instant::now() + WAIT;
    loop {
        let server = rig.stage.server.lock().unwrap();
        if server.sent.iter().filter(|m| m.pointer(place).is_some()).count() >= times {
            return;
        }
        drop(server);
        assert!(Instant::now() < deadline, "{place} x{times} was not sent");
        thread::sleep(Duration::from_millis(2));
    }
}

fn gemini_talking() -> Rig {
    let mut rig = Rig::new(Stage {
        gemini: true,
        ..Default::default()
    });
    rig.send(serde_json::from_str(Provider::Gemini.opening(true)).unwrap());
    rig.connected();
    rig
}

#[test]
fn gemini_streams_only_the_sentence_and_plays_only_the_answer_it_owes() {
    let mut rig = gemini_talking();
    rig.send(pcm(QUIET));
    rig.until(|e| e["type"] == "voice_listening");
    rig.say();
    told_gemini(&rig, "/realtimeInput/activityEnd", 1);
    {
        let server = rig.stage.server.lock().unwrap();
        let audio: Vec<_> = server
            .sent
            .iter()
            .filter_map(|m| m.pointer("/realtimeInput/audio"))
            .collect();
        assert_eq!(audio.len(), 1, "a quiet frame is never sent");
        assert_eq!(
            audio[0]["data"],
            sound(&[START, SPEECH]),
            "the device's own 16 kHz samples"
        );
        assert_eq!(audio[0]["mimeType"], "audio/pcm;rate=16000");
        assert!(server.sent.iter().all(|m| m.get("clientContent").is_none()));
    }
    let part = |byte: u8| {
        json!({"serverContent": {"modelTurn": {"parts": [{"inlineData": {
            "mimeType": "audio/pcm;rate=24000", "data": STANDARD.encode(vec![byte; 9_600])}}]}}})
    };
    let done = json!({"serverContent": {"turnComplete": true},
                      "usageMetadata": {"promptTokenCount": 100, "responseTokenCount": 10}});
    rig.serve([
        json!({"voiceActivity": {"type": "ACTIVITY_START"}}),
        json!({"toolCall": {"functionCalls": [{"id": "c1", "name": "intent",
               "args": {"kind": "question", "evidence": "private words"}}]}}),
        json!({"serverContent": {"inputTranscription": {"text": "private words"}}}),
        part(7),
    ]);
    told_gemini(&rig, "/toolResponse/functionResponses/0/scheduling", 1);
    rig.serve([done.clone(), part(1), done]);
    let audio = rig.until(|e| e["type"] == "voice_audio");
    let audio = STANDARD.decode(audio["pcm"].as_str().unwrap()).unwrap();
    assert_eq!(audio, vec![1; 9_600], "never the speech next to the call");
    rig.send(json!({"dir": "command", "type": "set_live_voice", "on": false}));
    assert_eq!(rig.off()["voice_provider"], "gemini");
    assert_eq!(rig.connects(), 1);
    let seen = format!("{:?}", rig.seen);
    assert!(!seen.contains("private words") && !seen.contains("openai"));
    assert!(!rig.stage.charges.lock().unwrap().is_empty());
}

#[test]
fn gemini_takes_no_other_providers_switch_and_no_extra_field() {
    let mut rig = Rig::new(Stage {
        gemini: true,
        ..Default::default()
    });
    rig.send(on());
    assert_eq!(rig.off()["reason"], UNSUPPORTED);
    for (field, value, reason) in [
        ("voice_screen", json!(true), TALK_ONLY),
        ("voice_answers", json!(true), TALK_ONLY),
        ("model", json!("another-model"), UNSUPPORTED),
        ("address", json!("https://example.invalid"), UNSUPPORTED),
    ] {
        let mut msg: Value = serde_json::from_str(Provider::Gemini.opening(true)).unwrap();
        msg[field] = value;
        rig.send(msg);
        assert_eq!(rig.off()["reason"], reason, "{field}");
    }
    assert_eq!(rig.connects(), 0);
    assert_eq!(refusal(ConnFault::Voice(Fault::UnpricedModel)), UNPRICED);
}

#[test]
fn gemini_going_away_is_renewed_between_sentences_on_the_same_provider() {
    let mut rig = gemini_talking();
    rig.serve([json!({"goAway": {"timeLeft": "50s"}})]);
    told_gemini(&rig, "/setup", 2);
    rig.until(|e| e["type"] == "live_voice" && e["connected"] == true);
    assert!(rig
        .seen
        .iter()
        .filter(|e| e["type"] == "live_voice")
        .all(|e| e["voice_provider"] == "gemini" && e["on"] == true));
    assert_eq!(rig.seen.iter().filter(|e| e["type"] == "voice_ready").count(), 1);
}

fn openrouter_talking() -> Rig {
    let mut rig = Rig::new(Stage {
        openrouter: true,
        ..Default::default()
    });
    rig.send(serde_json::from_str(Provider::OpenRouter.opening(true)).unwrap());
    rig.connected();
    rig
}

fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// Says one sentence, and waits until its transcription runs and the service's whole reply was read.
fn asked_openrouter(rig: &mut Rig, kind: &str) {
    rig.say();
    rig.sent("response.create", 1);
    rig.serve(sentence(1, kind, small_cost()));
    let stage = rig.stage.clone();
    eventually("the transcription did not start", || {
        stage.script.lock().unwrap().running == 1
    });
    eventually("the reply was not read", || {
        stage.server.lock().unwrap().incoming.is_empty()
    });
    thread::sleep(Duration::from_millis(50));
}

fn replies_asked(rig: &Rig) -> usize {
    let server = rig.stage.server.lock().unwrap();
    server.sent.iter().filter(|e| e["type"] == "response.create").count()
}

#[test]
fn openrouter_answers_a_question_only_after_the_words_of_its_own_sentence() {
    let mut rig = openrouter_talking();
    asked_openrouter(&mut rig, "question");
    assert_eq!(replies_asked(&rig), 1, "the in-band transcript releases nothing");
    {
        let mut script = rig.stage.script.lock().unwrap();
        assert_eq!(script.bodies.len(), 1);
        let body: Value = serde_json::from_slice(&script.bodies[0]).unwrap();
        assert_eq!(body["model"], words::MODEL);
        assert_eq!(body["input_audio"]["format"], "wav");
        let answer = json!({"text": "private words", "usage": {"cost": 0.000_002}});
        script.answers.push_back(Ok(answer.to_string().into_bytes()));
    }
    rig.sent("response.create", 2);
    rig.serve(spoken("a1", 9_600));
    rig.until(|e| e["type"] == "voice_audio");
    rig.send(json!({"dir": "command", "type": "set_live_voice", "on": false}));
    rig.off();
    assert!(rig
        .seen
        .iter()
        .filter(|e| e["type"] == "live_voice")
        .all(|e| e["voice_provider"] == "openrouter"));
    let seen = format!("{:?}", rig.seen);
    for text in ["private", "openrouter.ai", "openai", "Bearer"] {
        assert!(!seen.contains(text), "{text}");
    }
    assert_eq!(rig.connects(), 1);
    assert_eq!(rig.stage.script.lock().unwrap().bodies.len(), 1);
}

#[test]
fn openrouter_asks_to_say_it_again_when_the_transcription_failed() {
    let mut rig = openrouter_talking();
    asked_openrouter(&mut rig, "request");
    let failed = Err(TransportFault::Failed);
    rig.stage.script.lock().unwrap().answers.push_back(failed);
    let alert = rig.until(|e| e["type"] == "voice_alert");
    assert_eq!(alert["text"], strings::SAY_AGAIN);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(replies_asked(&rig), 1, "the held call was not acted on");
    assert!(!rig.seen.iter().any(|e| e["type"] == "voice_intent"));
}

#[test]
fn openrouter_off_is_answered_while_a_transcription_runs_and_it_is_charged_once() {
    let mut rig = openrouter_talking();
    rig.say();
    let stage = rig.stage.clone();
    eventually("the transcription did not start", || {
        stage.script.lock().unwrap().running == 1
    });
    rig.send(json!({"dir": "command", "type": "set_live_voice", "on": false}));
    assert_eq!(rig.off()["reason"], "");
    eventually("the transcription was not cancelled", || {
        stage.script.lock().unwrap().cancelled == 1
    });
    // 40 ms of sound at $0.003 a minute. A reply whose cost never came counts in whole steps of $0.05 next to it.
    let estimate = 0.04 * 0.003 / 60.0;
    let charged_once = || {
        let total: f64 = stage.charges.lock().unwrap().iter().sum();
        (total % 0.05 - estimate).abs() < 1e-9
    };
    eventually("the started request was not charged once", charged_once);
    thread::sleep(Duration::from_millis(50));
    assert!(charged_once(), "nothing is charged for it later");
    assert_eq!(stage.script.lock().unwrap().bodies.len(), 1);
    assert!(rig.events.try_recv().is_err(), "nothing follows a revoked conversation");
}

#[test]
fn openrouter_takes_no_other_providers_switch_and_no_extra_field() {
    let mut rig = Rig::new(Stage {
        openrouter: true,
        ..Default::default()
    });
    rig.send(on());
    let refused = rig.off();
    assert_eq!(
        (&refused["reason"], &refused["voice_provider"]),
        (&json!(UNSUPPORTED), &json!("openrouter"))
    );
    for (field, value, reason) in [
        ("voice_screen", json!(true), TALK_ONLY),
        ("voice_answers", json!(true), TALK_ONLY),
        ("model", json!("another-model"), UNSUPPORTED),
        ("address", json!("https://example.invalid"), UNSUPPORTED),
    ] {
        let mut msg: Value = serde_json::from_str(Provider::OpenRouter.opening(true)).unwrap();
        msg[field] = value;
        rig.send(msg);
        assert_eq!(rig.off()["reason"], reason, "{field}");
    }
    assert_eq!(rig.connects(), 0);
}

#[test]
fn a_second_open_retires_the_old_device_before_connecting() {
    let mut rig = Rig::talking();
    rig.stage.held.store(true, Ordering::Release);
    rig.send(on());
    let off = rig.until(|e| e["type"] == "live_voice");
    assert_eq!(off["on"], false);
    let connecting = rig.until(|e| e["type"] == "live_voice");
    rig.stage.held.store(false, Ordering::Release);
    assert_eq!(connecting["on"], true);
    assert_eq!(connecting["connected"], false);
}

#[test]
fn off_is_answered_at_once_while_a_connection_is_still_opening() {
    let mut rig = Rig::new(Stage::default());
    rig.stage.held.store(true, Ordering::Release);
    rig.send(on());
    while rig.connects() == 0 {
        thread::sleep(Duration::from_millis(1));
    }
    rig.send(json!({"dir": "command", "type": "set_live_voice", "on": false, "why": "switch"}));
    assert_eq!(rig.off()["reason"], "");
    rig.stage.held.store(false, Ordering::Release);
    thread::sleep(Duration::from_millis(100));
    assert!(rig.events.try_recv().is_err(), "nothing follows a revoked conversation");
    assert!(rig.stage.server.lock().unwrap().sent.is_empty());
}

#[test]
fn a_spent_hour_ends_voice_and_turning_it_off_and_on_does_not_renew_it() {
    let mut rig = Rig::talking();
    rig.say();
    rig.sent("response.create", 1);
    rig.serve(sentence(1, "question", json!({"output_tokens": 300_000})));
    assert_eq!(rig.off()["reason"], CAPPED);
    for _ in 0..2 {
        rig.send(on());
        assert_eq!(rig.off()["reason"], CAPPED);
    }
    assert_eq!(rig.connects(), 1);
    assert_eq!(allowance_of(&[2.0, 1.5]), None, "twice the last reply must still fit");
    assert_eq!(allowance_of(&[2.0, 0.5]), Some(CUT_OFF));
}

/// A conversation with nobody around it.
fn alone(stage: &Stage) -> Opening {
    let mailbox = Mailbox::default();
    let hub = Hub::new(mailbox.clone(), Shares::default());
    let msg = serde_json::from_str(stage.provider().opening(true)).unwrap();
    let Ok(asked) = request(stage.provider(), stage.controls, Shares::default(), &msg) else {
        panic!("refused")
    };
    Opening::new(&mailbox, &hub, &Arc::default(), asked)
}

fn allowance_of(charges: &[f64]) -> Option<&'static str> {
    let stage = Stage::default();
    stage.charges.lock().unwrap().extend(charges);
    let Opening { line, asked } = alone(&stage);
    line.inbox.control(Order::Off("test"));
    let reason = talk::converse(&Arc::new(stage), &line, &asked);
    (reason != CAPPED).then_some(reason)
}

#[test]
fn every_other_control_revokes_the_conversation_and_says_nothing_of_the_device() {
    for (msg, reason) in [
        (
            json!({"dir": "command", "type": "voice_device_failed", "reason": "secret device text"}),
            DEVICE,
        ),
        (
            json!({"dir": "command", "type": "voice_device_failed", "reason": "secret", "denied": true}),
            voice::DENIED_MIC,
        ),
        (command("private_mode"), strings::PRIVATE_REFUSAL),
        (command("input_settings"), CHANGED),
        (command("set_mode"), CHANGED),
        (command("pause"), CHANGED),
        (command("stop"), CHANGED),
        (
            json!({"dir": "command", "type": "start", "task": "t1", "text": "x"}),
            CHANGED,
        ),
    ] {
        let mut rig = Rig::talking();
        rig.send(msg.clone());
        let device = msg["type"] == "voice_device_failed";
        assert_eq!(rig.backend.live.is_some(), device, "revoked before send returned");
        assert_eq!(rig.off()["reason"], reason, "{msg}");
        rig.send(pcm(START));
        if msg["type"] == "start" {
            let failed = rig.until(|e| e["type"] == "failed");
            assert_eq!(failed["task"], "t1");
        }
        assert!(!format!("{:?}", rig.seen).contains("secret"));
        if msg["type"] == "private_mode" {
            rig.send(on());
            assert_eq!(rig.off()["reason"], strings::PRIVATE_REFUSAL);
            assert_eq!(rig.connects(), 1);
        }
    }
}

#[test]
fn a_reply_that_never_comes_opens_a_new_connection_without_a_new_microphone() {
    let mut rig = Rig::talking();
    rig.say();
    rig.sent("response.create", 1);
    rig.stage.skew_ms.store(9_000, Ordering::Release);
    let waiting = rig.until(|e| e["type"] == "live_voice" && e["connected"] == false);
    assert_eq!(waiting["on"], true);
    // The next sentence opens it, and is kept until it is up.
    rig.say();
    rig.connected();
    assert_eq!(rig.connects(), 2);
    rig.sent("response.create", 2);
    assert_eq!(rig.seen.iter().filter(|e| e["type"] == "voice_ready").count(), 1);
}

#[test]
fn a_silent_microphone_or_a_failed_detector_turns_voice_off() {
    let mut rig = Rig::talking();
    rig.stage.skew_ms.store(11_000, Ordering::Release);
    assert_eq!(rig.off()["reason"], NO_AUDIO);
    let mut rig = Rig::talking();
    rig.send(pcm(BROKEN));
    assert_eq!(rig.off()["reason"], strings::INPUT_STOPPED);
    let mut rig = Rig::new(Stage {
        no_detector: true,
        ..Stage::default()
    });
    rig.send(on());
    assert_eq!(rig.off()["reason"], strings::NO_VAD_MODEL);
    assert_eq!(rig.connects(), 0);
}

#[test]
fn unreadable_microphone_audio_ends_voice() {
    let mut rig = Rig::talking();
    rig.send(json!({"dir": "command", "type": "voice_pcm", "pcm": "AA=="}));
    assert_eq!(rig.off()["reason"], BAD_AUDIO);
}

#[test]
fn the_worker_exits_once_when_dropped_or_given_an_unreadable_command() {
    for malformed in [false, true] {
        let Rig { mut backend, exits, .. } = Rig::talking();
        if malformed {
            assert!(backend.send("not json").is_err());
            assert!(backend.send(&on().to_string()).is_err());
        }
        drop(backend);
        let deadline = Instant::now() + WAIT;
        while exits.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        thread::sleep(Duration::from_millis(20));
        assert_eq!(exits.load(Ordering::Acquire), 1);
    }
}

#[test]
fn every_explicit_language_has_exactly_one_voice_prompt() {
    use crate::language::Language::*;
    let choices = [
        English,
        Thai,
        SimplifiedChinese,
        Japanese,
        Korean,
        Spanish,
        French,
        German,
    ];
    assert_eq!(LANGUAGES.len(), choices.len());
    for choice in choices {
        let tag = choice.tag().unwrap();
        let prompt = language_prompt(tag).unwrap();
        assert!(!prompt.trim().is_empty());
        assert_eq!(LANGUAGES.iter().filter(|(id, _)| *id == tag).count(), 1);
    }
    assert!(language_prompt("auto").is_none());
}

// --- drafts --------------------------------------------------------------------------------------------------------

const PROVIDERS: [Provider; 4] = [Provider::OpenAi, Provider::Qwen, Provider::Gemini, Provider::OpenRouter];
const CALCULATOR: &str = "Open Calculator";
const NOTES: &str = "Open Notes";
const THAI: &str = "เปิดเครื่องคิดเลข";

/// Voice on with this provider, up to the event that opens the microphone.
fn talking_on(provider: Provider, drafts: bool) -> Rig {
    let mut rig = Rig::new(Stage {
        qwen: provider == Provider::Qwen,
        gemini: provider == Provider::Gemini,
        openrouter: provider == Provider::OpenRouter,
        drafts,
        ..Default::default()
    });
    rig.send(serde_json::from_str(provider.opening(true)).unwrap());
    rig.connected();
    rig
}

/// Says one sentence, the nth, and waits until the provider was told that it ended.
fn say_to(rig: &mut Rig, provider: Provider, n: usize) {
    rig.say();
    ended(rig, provider, n);
}

/// The nth sentence is over. The service says so at once, before any reply to it or words of it.
fn ended(rig: &Rig, provider: Provider, n: usize) {
    if provider == Provider::Gemini {
        told_gemini(rig, "/realtimeInput/activityEnd", n);
    } else {
        rig.sent("input_audio_buffer.commit", n);
        rig.serve([json!({"type": "input_audio_buffer.committed", "item_id": format!("i{n}")})]);
    }
}

/// What the provider wrote down for the nth sentence, or None where that failed.
fn written(rig: &Rig, provider: Provider, n: usize, words: Option<&str>) {
    let item = format!("i{n}");
    match (provider, words) {
        (Provider::Gemini, words) => {
            let text = words.map(|text| json!({"serverContent": {"inputTranscription": {"text": text}}}));
            let found = json!({"voiceActivity": {"type": "ACTIVITY_START"}});
            rig.serve([found].into_iter().chain(text));
        }
        (Provider::OpenRouter, words) => {
            let answer = words.map(|text| json!({"text": text, "usage": {"cost": 0.000_002}}));
            let answer = answer.map(|answer| answer.to_string().into_bytes());
            let mut script = rig.stage.script.lock().unwrap();
            script.answers.push_back(answer.ok_or(TransportFault::Failed));
        }
        (_, Some(text)) => rig.serve([
            json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": item,
                   "transcript": text}),
        ]),
        (_, None) => {
            rig.serve([json!({"type": "conversation.item.input_audio_transcription.failed", "item_id": item})])
        }
    }
}

fn gemini_done() -> Value {
    json!({"serverContent": {"turnComplete": true},
           "usageMetadata": {"promptTokenCount": 100, "responseTokenCount": 10}})
}

/// The model's whole reply to the nth sentence: these calls of its tool.
fn called(rig: &Rig, provider: Provider, n: usize, calls: &[Value]) {
    let calls = calls.iter().enumerate().map(|(i, args)| (format!("c{n}-{i}"), args));
    if provider == Provider::Gemini {
        let calls: Vec<Value> = calls
            .map(|(id, args)| json!({"id": id, "name": "intent", "args": args}))
            .collect();
        rig.serve([json!({"toolCall": {"functionCalls": calls}}), gemini_done()]);
        return;
    }
    let response = format!("r{n}");
    rig.serve([json!({"type": "response.created", "response": {"id": response}})]);
    rig.serve(calls.map(|(id, args)| {
        json!({"type": "response.function_call_arguments.done", "response_id": response, "call_id": id,
               "name": "intent", "arguments": args.to_string()})
    }));
    rig.serve([json!({"type": "response.done", "response": {"id": response, "usage": small_cost()}})]);
}

/// The end of a sentence's reply, or of the spoken one that follows: its cost is told then.
fn turn_over(rig: &mut Rig) {
    rig.until(|e| e["type"] == "live_voice" && e["connected"] == true);
}

/// The spoken reply that was asked for after the nth sentence's call, with nothing in it.
fn replied(rig: &mut Rig, provider: Provider, n: usize) {
    if provider == Provider::Gemini {
        rig.serve([gemini_done()]);
    } else {
        let response = format!("a{n}");
        rig.serve([
            json!({"type": "response.created", "response": {"id": response}}),
            json!({"type": "response.done", "response": {"id": response, "usage": small_cost()}}),
        ]);
    }
    turn_over(rig);
}

/// Waits until the worker took in all that the provider sent, an OpenRouter transcript too.
fn read(rig: &Rig) {
    eventually("the provider was not read", || {
        rig.stage.server.lock().unwrap().incoming.is_empty() && rig.stage.script.lock().unwrap().answers.is_empty()
    });
    thread::sleep(Duration::from_millis(50));
}

/// The tool results the model was given so far.
fn results(rig: &Rig) -> Vec<String> {
    let server = rig.stage.server.lock().unwrap();
    let found = server.sent.iter().filter_map(|m| {
        m.pointer("/item/output")
            .or_else(|| m.pointer("/toolResponse/functionResponses/0/response/result"))
    });
    found.map(|text| text.as_str().unwrap().to_owned()).collect()
}

/// The model is given exactly these results. They are sent on a thread of their own.
fn results_are(rig: &Rig, wanted: &[&str], why: &str) {
    let deadline = Instant::now() + WAIT;
    while results(rig).len() < wanted.len() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(results(rig), wanted, "{why}");
}

/// Every event up to voice off, which was asked for already, and what still came after it.
fn to_the_end(mut rig: Rig) -> Vec<Value> {
    rig.off();
    thread::sleep(Duration::from_millis(30));
    rig.seen.extend(rig.events.try_iter());
    rig.seen
}

fn switched_off(mut rig: Rig) -> Vec<Value> {
    rig.send(json!({"dir": "command", "type": "set_live_voice", "on": false}));
    to_the_end(rig)
}

fn request_for(words: &str) -> Value {
    json!({"kind": "request", "evidence": words, "complete": true, "needs_which": false})
}

fn draft_of(words: &str) -> Value {
    json!({"dir": "event", "type": "voice_request", "text": words, "heard": "", "submit": false})
}

/// These events offer exactly these drafts, no other event has a word of what was said, and none acts for the person.
fn only_drafts(seen: &[Value], drafts: &[&str], why: &str) {
    let offered: Vec<_> = seen.iter().filter(|e| e["type"] == "voice_request").cloned().collect();
    let expected: Vec<_> = drafts.iter().map(|words| draft_of(words)).collect();
    assert_eq!(offered, expected, "{why}");
    for event in seen.iter().filter(|e| e["type"] != "voice_request") {
        let line = event.to_string();
        for word in ["Calculator", "Notes", THAI] {
            assert!(!line.contains(word), "{why}: {line}");
        }
        for kind in ["voice_steer", "voice_answer", "voice_queue", "start", "resumed"] {
            assert_ne!(event["type"], kind, "{why}");
        }
    }
}

#[test]
fn a_request_is_offered_once_as_a_draft_on_every_provider() {
    for provider in PROVIDERS {
        for (words, call_first) in [(CALCULATOR, false), (CALCULATOR, true), (THAI, false), (THAI, true)] {
            let why = format!("{provider:?} {words} {call_first}");
            let mut rig = talking_on(provider, true);
            say_to(&mut rig, provider, 1);
            if call_first {
                called(&rig, provider, 1, &[request_for(words)]);
            }
            written(&rig, provider, 1, Some(words));
            if !call_first {
                called(&rig, provider, 1, &[request_for(words)]);
            }
            assert_eq!(rig.until(|e| e["type"] == "voice_request"), draft_of(words), "{why}");
            turn_over(&mut rig);
            results_are(&rig, &[strings::DRAFTED], &why);
            replied(&mut rig, provider, 1);
            let seen = switched_off(rig);
            only_drafts(&seen, &[words], &why);
            for kind in ["voice_intent", "voice_alert"] {
                assert!(!seen.iter().any(|e| e["type"] == kind), "{why}: {kind}");
            }
        }
    }
}

#[test]
fn without_the_opt_in_the_same_request_leads_to_the_same_events_as_before() {
    for provider in PROVIDERS {
        let why = format!("{provider:?}");
        let mut rig = talking_on(provider, Stage::default().drafts);
        say_to(&mut rig, provider, 1);
        written(&rig, provider, 1, Some(CALCULATOR));
        called(&rig, provider, 1, &[request_for(CALCULATOR)]);
        turn_over(&mut rig);
        results_are(&rig, &[strings::NOT_DONE], &why);
        {
            let server = rig.stage.server.lock().unwrap();
            let first = server.sent[0].to_string();
            assert!(
                first.contains(INSTRUCTIONS) && !first.contains(DRAFT_INSTRUCTIONS),
                "{why}"
            );
        }
        let told: Vec<Value> = rig
            .seen
            .iter()
            .skip_while(|e| e["type"] != "voice_listening")
            // How often the state changes hangs on the clock.
            .filter(|e| e["type"] != "voice_activity")
            .cloned()
            .collect();
        assert_eq!(
            told[..3],
            [
                json!({"dir": "event", "type": "voice_listening"}),
                json!({"dir": "event", "type": "voice_cut"}),
                json!({"dir": "event", "type": "voice_intent", "intent": "start_task", "text": "", "heard": "",
                       "done": false, "note": "voice only talks here, type it to run it"}),
            ],
            "{why}"
        );
        assert_eq!((told.len(), &told[3]["type"]), (4, &json!("live_voice")), "{why}");
        only_drafts(&switched_off(rig), &[], &why);
    }
}

#[test]
fn only_the_exact_opt_in_turns_drafts_on_and_no_command_does() {
    for value in ["", "0", "01", "true", " 1", "1 "] {
        assert!(!opted_in(Some(OsStr::new(value))), "{value:?}");
    }
    assert!(!opted_in(None) && opted_in(Some(OsStr::new("1"))));
    let stage = Stage::default();
    let mut rig = Rig::new(stage.clone());
    rig.send(on());
    rig.connected();
    let opening = stage.openings.lock().unwrap()[0].0.clone();
    assert_eq!(setup(&opening, false, false).instructions, INSTRUCTIONS);
    let drafting = setup(&opening, false, true);
    assert_eq!(drafting.instructions, DRAFT_INSTRUCTIONS);
    for field in ["kind", "evidence", "complete", "needs_which"] {
        assert!(drafting.instructions.contains(field), "{field}");
        assert!(
            drafting.tools[0].parameters["properties"][field].is_object(),
            "the tool takes {field}"
        );
    }
    let mut rig = Rig::new(Stage::default());
    for field in ["drafts", "voice_draft", DRAFT_VARIABLE] {
        for value in [json!(true), json!("1")] {
            let mut msg = on();
            msg[field] = value;
            rig.send(msg);
            assert_eq!(rig.off()["reason"], UNSUPPORTED, "{field}");
        }
    }
    assert_eq!(rig.connects(), 0);
}

#[test]
fn a_call_that_is_not_the_whole_request_as_heard_is_no_draft() {
    let with = |field: &str, value: Value| {
        let mut args = request_for(CALCULATOR);
        args[field] = value;
        args
    };
    let without = |field: &str| {
        let mut args = request_for(CALCULATOR);
        args.as_object_mut().unwrap().remove(field);
        args
    };
    for args in [
        request_for(NOTES),
        request_for("Open"),
        request_for("Open Calculator and Notes"),
        with("complete", json!(false)),
        with("complete", json!("true")),
        with("needs_which", json!(true)),
        with("answer", json!("allow")),
        with("kind", json!("change")),
        without("complete"),
        without("needs_which"),
        without("evidence"),
    ] {
        for provider in PROVIDERS {
            let why = format!("{provider:?} {args}");
            let mut rig = talking_on(provider, true);
            say_to(&mut rig, provider, 1);
            written(&rig, provider, 1, Some(CALCULATOR));
            called(&rig, provider, 1, std::slice::from_ref(&args));
            assert_eq!(rig.until(|e| e["type"] == "voice_intent")["done"], false, "{why}");
            turn_over(&mut rig);
            eventually("the call was not answered", || !results(&rig).is_empty());
            let told = results(&rig);
            assert!(told.len() == 1 && told[0] != strings::DRAFTED, "{why} {told:?}");
            only_drafts(&switched_off(rig), &[], &why);
        }
    }
}

#[test]
fn silence_or_a_missing_transcript_leaves_nothing_to_draft() {
    for provider in PROVIDERS {
        for words in [None, Some("")] {
            let why = format!("{provider:?} {words:?}");
            let mut rig = talking_on(provider, true);
            say_to(&mut rig, provider, 1);
            written(&rig, provider, 1, words);
            called(&rig, provider, 1, &[request_for(CALCULATOR)]);
            if provider == Provider::Gemini {
                // Only the wait for its words says that none come.
                read(&rig);
                rig.stage.skew_ms.store(2_000, Ordering::Release);
            }
            turn_over(&mut rig);
            assert!(!results(&rig).iter().any(|r| r == strings::DRAFTED), "{why}");
            only_drafts(&switched_off(rig), &[], &why);
        }
    }
}

#[test]
fn a_repeated_call_offers_nothing_more() {
    for provider in PROVIDERS {
        let why = format!("{provider:?}");
        let mut rig = talking_on(provider, true);
        say_to(&mut rig, provider, 1);
        written(&rig, provider, 1, Some(CALCULATOR));
        called(&rig, provider, 1, &[request_for(CALCULATOR), request_for(CALCULATOR)]);
        turn_over(&mut rig);
        eventually("two calls are answered", || results(&rig).len() == 2);
        let drafted = results(&rig).iter().filter(|r| *r == strings::DRAFTED).count();
        assert_eq!((drafted, results(&rig).len()), (1, 2), "{why}");
        replied(&mut rig, provider, 1);
        only_drafts(&switched_off(rig), &[CALCULATOR], &why);
    }
}

#[test]
fn words_spoken_over_are_dropped_and_the_next_sentence_has_only_its_own() {
    for provider in PROVIDERS {
        let why = format!("{provider:?}");
        let mut rig = talking_on(provider, true);
        say_to(&mut rig, provider, 1);
        written(&rig, provider, 1, Some(CALCULATOR));
        read(&rig);
        rig.send(pcm(START));
        rig.send(pcm(LONG));
        if provider == Provider::Gemini {
            told_gemini(&rig, "/realtimeInput/audio", 2);
        } else {
            rig.sent("input_audio_buffer.append", 2);
        }
        called(&rig, provider, 1, &[request_for(CALCULATOR)]);
        turn_over(&mut rig);
        results_are(&rig, &[strings::NOT_DONE], &why);
        rig.send(pcm(END));
        ended(&rig, provider, 2);
        written(&rig, provider, 2, Some(NOTES));
        called(&rig, provider, 2, &[request_for(NOTES)]);
        turn_over(&mut rig);
        results_are(&rig, &[strings::NOT_DONE, strings::DRAFTED], &why);
        only_drafts(&switched_off(rig), &[NOTES], &why);
    }
}

#[test]
fn of_two_sentences_that_wait_together_neither_is_drafted() {
    for provider in PROVIDERS {
        let why = format!("{provider:?}");
        let mut rig = talking_on(provider, true);
        say_to(&mut rig, provider, 1);
        say_to(&mut rig, provider, 2);
        for (n, words) in [(1, CALCULATOR), (2, NOTES)] {
            written(&rig, provider, n, Some(words));
            called(&rig, provider, n, &[request_for(words)]);
        }
        turn_over(&mut rig);
        turn_over(&mut rig);
        eventually("two calls are answered", || results(&rig).len() == 2);
        assert!(!results(&rig).iter().any(|r| r == strings::DRAFTED), "{why}");
        only_drafts(&switched_off(rig), &[], &why);
    }
}

#[test]
fn a_new_connection_starts_without_the_words_of_the_last_one() {
    for provider in PROVIDERS {
        let why = format!("{provider:?}");
        let mut rig = talking_on(provider, true);
        say_to(&mut rig, provider, 1);
        written(&rig, provider, 1, Some(CALCULATOR));
        read(&rig);
        rig.stage.skew_ms.store(9_000, Ordering::Release);
        let lost = rig.until(|e| e["type"] == "live_voice" && e["connected"] == false);
        assert_eq!(lost["reason"], "", "{why}");
        // The next sentence opens it, and is kept until it is up.
        rig.say();
        rig.connected();
        assert_eq!(rig.connects(), 2, "{why}");
        ended(&rig, provider, 2);
        let sent = Value::from(rig.stage.server.lock().unwrap().sent.clone()).to_string();
        assert!(!sent.contains(CALCULATOR), "{why}: {sent}");
        written(&rig, provider, 2, Some(NOTES));
        called(&rig, provider, 2, &[request_for(CALCULATOR)]);
        turn_over(&mut rig);
        results_are(&rig, &["not done: Didn't catch that"], &why);
        only_drafts(&switched_off(rig), &[], &why);
    }
}

#[test]
fn every_way_out_of_the_conversation_takes_the_words_with_it() {
    let task = |kind: &str| json!({"dir": "command", "type": kind, "task": "t1", "text": "x"});
    for (msg, reason) in [
        (json!({"dir": "command", "type": "set_live_voice", "on": false}), ""),
        (command("private_mode"), strings::PRIVATE_REFUSAL),
        (task("start"), CHANGED),
        (task("follow_up"), CHANGED),
        (command("stop"), CHANGED),
    ] {
        for provider in PROVIDERS {
            let why = format!("{provider:?} {msg}");
            let mut rig = talking_on(provider, true);
            say_to(&mut rig, provider, 1);
            written(&rig, provider, 1, Some(CALCULATOR));
            read(&rig);
            rig.send(msg.clone());
            called(&rig, provider, 1, &[request_for(CALCULATOR)]);
            let seen = to_the_end(rig);
            let off = seen.iter().rfind(|e| e["type"] == "live_voice").unwrap();
            assert_eq!((&off["on"], &off["reason"]), (&json!(false), &json!(reason)), "{why}");
            only_drafts(&seen, &[], &why);
        }
    }
}

#[test]
fn a_draft_with_the_sound_off_asks_for_no_reply_and_raises_no_alert() {
    let mut rig = Rig::new(Stage {
        drafts: true,
        ..Default::default()
    });
    rig.send(serde_json::from_str(Provider::OpenAi.opening(false)).unwrap());
    rig.connected();
    say_to(&mut rig, Provider::OpenAi, 1);
    written(&rig, Provider::OpenAi, 1, Some(CALCULATOR));
    called(&rig, Provider::OpenAi, 1, &[request_for(CALCULATOR)]);
    turn_over(&mut rig);
    results_are(&rig, &[strings::DRAFTED], "the bar");
    assert_eq!(replies_asked(&rig), 1, "only the sentence's own");
    let seen = switched_off(rig);
    assert!(!seen.iter().any(|e| e["type"] == "voice_alert"));
    only_drafts(&seen, &[CALCULATOR], "the sound is off");
}

/// Nothing marks the last piece of a Gemini transcript, so one in pieces is never known to be whole.
#[test]
fn gemini_words_in_pieces_are_not_drafted() {
    let provider = Provider::Gemini;
    let mut rig = talking_on(provider, true);
    say_to(&mut rig, provider, 1);
    written(&rig, provider, 1, Some("Open "));
    written(&rig, provider, 1, Some("Calculator"));
    called(&rig, provider, 1, &[request_for(CALCULATOR)]);
    turn_over(&mut rig);
    results_are(&rig, &[strings::NOT_DONE], "");
    only_drafts(&switched_off(rig), &[], "in pieces");
}

#[test]
fn a_sentence_cut_off_at_its_longest_is_not_drafted() {
    let provider = Provider::OpenAi;
    let mut rig = talking_on(provider, true);
    rig.send(pcm(START));
    rig.until(|e| e["state"] == "hearing");
    // Eight seconds at a time: a microphone silent for ten is gone. After two seconds the sentence goes up as it is said.
    for (skew, sent) in [(8_000, 1), (16_000, 2), (24_000, 3)] {
        rig.stage.skew_ms.store(skew, Ordering::Release);
        rig.send(pcm(LONG));
        rig.sent("input_audio_buffer.append", sent);
    }
    rig.stage.skew_ms.store(32_000, Ordering::Release);
    rig.send(pcm(SPEECH));
    ended(&rig, provider, 1);
    written(&rig, provider, 1, Some(CALCULATOR));
    called(&rig, provider, 1, &[request_for(CALCULATOR)]);
    turn_over(&mut rig);
    results_are(&rig, &[strings::NOT_DONE], "");
    only_drafts(&switched_off(rig), &[], "cut off");
}

#[test]
fn an_event_hides_a_key_and_keeps_the_words_the_person_said() {
    crate::mcp_native::scrub::remember("made up phrase");
    let said = r"open C:\Users\ExampleName\notes.txt with made up phrase";
    let sent: Value = serde_json::from_str(&event("voice_alert", json!({"text": said}))).unwrap();
    assert_eq!(
        sent,
        json!({"dir": "event", "type": "voice_alert", "text": r"open C:\Users\ExampleName\notes.txt with [redacted]"})
    );
}
