//! One conversation: the microphone's utterances up, the model's spoken replies down, and nothing else. The local
//! detector decides when the person speaks; only that audio leaves the computer. The model's one tool says what kind of
//! thing was said. Here it chooses between a fixed set of spoken answers and runs, changes or approves nothing.
//!
//! With [`Studio::drafts`] on, a request may instead leave its own sentence's transcript in the bar, for the person to
//! run or not. Only words that surely belong to that sentence are ever kept, each sentence's by itself ([`Turn`]).
use super::draft::Draft;
use super::mailbox::{Mailbox, Out};
use super::playback::{Playback, PACKET};
use super::{event, Activity, Detector, Provider, CAPPED, CUT_OFF, LOST, NO_AUDIO, NO_DETECTOR, UNUSABLE};
use crate::native_voice::realtime::{
    connection::{Cancel, ConnFault, Transport, VoiceConnection},
    port::{Call, LiveEvent, Progress, INTENT},
    voice::Fault,
    wire::Budget,
};
use crate::native_voice::Frame;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What cloud voice may spend in any hour, in dollars, whichever voice spent it (`live_voice.CAP_USD_PER_HOUR`).
pub(super) const CAP_USD: f64 = 5.0;
/// A reply whose cost never came counts as this much (`live_voice.UNREPORTED_REPLY_USD`).
const UNREPORTED_USD: f64 = 0.05;
/// A sentence longer than this ends here, so a loud room cannot keep one open.
const SPEECH_MOST: Duration = Duration::from_secs(30);
/// The spending is read again this often while a sentence is said: another voice may have spent meanwhile.
const RECHECK: Duration = Duration::from_secs(1);
/// No sign of a reply for this long, or no end of it after the longer time: the connection is opened again.
const REPLY_TIMEOUT: Duration = Duration::from_secs(8);
const REPLY_MOST: Duration = Duration::from_secs(30);
/// The device sends 50 frames a second, silence too. None for this long: it is gone.
const MIC_SILENT: Duration = Duration::from_secs(10);
/// Failures in a row before voice goes off. A connection that lived this long starts the count again.
const RECONNECTS: u32 = 3;
const STEADY: Duration = Duration::from_secs(10);
/// Microphone frames taken before the network is looked at again.
const BURST: usize = 16;

pub(super) const RECONNECTING: &str = "Reconnecting to the voice service…";
pub(super) const SAY_AGAIN: &str = "Didn't catch that. Say it again.";
pub(super) const SOUND_OFF: &str = "Sound is off. Turn it on to hear the answer.";
const TYPE_IT: &str = "voice only talks here, type it to run it";
const NO_TASK: &str = "no task is running";

// Results of the model's one tool. Fixed text: nothing a person or a provider said is quoted back as an instruction.
const ANSWER_ALOUD: &str =
    "Nothing you have said to this was heard. Answer it aloud now in one or two short sentences, \
in the language the user spoke, from what you know. If the answer needs their screen, apps, files or live information, \
do not guess: say that you cannot see those here. Call no tool.";
pub(super) const NOT_DONE: &str =
    "Not done: nothing was started, changed, resumed or approved, and nothing will be. Tell the user \
so aloud in one short sentence, in the language they spoke, and that they can type it in the bar. Call no tool.";
/// After a draft was offered to the bar, which may still not take it: the person may be typing there.
pub(super) const DRAFTED: &str =
    "Not started: the request was only offered in the bar as a draft, and nothing was started, changed or approved. It \
runs only if the user checks it and presses Run. Tell them so aloud in one short sentence, in the language they spoke. \
Call no tool.";
const ASK_AGAIN: &str = "It was not clear. Ask the user aloud to say it again, in one short sentence, in the language \
they spoke. Call no tool.";
const NOTED: &str = "Noted. Say nothing.";
const NOTHING_RUNS: &str = "Nothing to stop: no task is running. Say nothing.";
pub(super) const UNHEARD: &str = "The sound is off, so the user hears nothing. Say nothing.";
pub(super) const IGNORED: &str = "Ignored: not one call in reply to what the user said last. Say nothing.";

/// What a conversation needs of this computer. The detector is created and used on the conversation's thread.
pub(super) trait Studio: Send + Sync + 'static {
    type Socket: Transport;
    fn provider(&self) -> super::Provider;
    /// Whether a spoken request may be offered in the bar as a draft. Off, unless the person's own opt-in says so.
    fn drafts(&self) -> bool {
        false
    }
    /// The local speech detector. Without one nothing is heard, and nothing is connected.
    fn detector(&self) -> Option<Box<dyn Detector>>;
    /// What all voices spent in the last hour, and the last reply's cost. None when it cannot be told.
    fn spent(&self) -> Option<(f64, f64)>;
    fn charge(&self, usd: f64);
    /// Reads the key and opens one connection, or says why not in this app's words.
    fn connect(
        &self,
        budget: Budget,
        cancel: &Cancel,
        prompt: Option<&'static str>,
    ) -> Result<VoiceConnection<Self::Socket>, &'static str>;
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// What a conversation shares with the worker that owns it.
pub(super) struct Line {
    pub(super) id: u64,
    pub(super) cancel: Cancel,
    pub(super) sound: Arc<AtomicBool>,
    /// No connection hears the microphone now: its frames are dropped where they arrive.
    pub(super) deaf: Arc<AtomicBool>,
    pub(super) mailbox: Mailbox,
}

impl Line {
    fn post(&self, out: Out) -> Result<(), End> {
        if self.mailbox.post(self.id, out, &self.cancel) {
            Ok(())
        } else {
            Err(End::Cancelled)
        }
    }

    fn say(&self, kind: &'static str, fields: Value) -> Result<(), End> {
        self.post(Out::Say(event(kind, fields)))
    }

    /// False when it was revoked meanwhile.
    fn rest(&self, time: Duration) -> bool {
        let until = Instant::now() + time;
        while !self.cancel.is_cancelled() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        !self.cancel.is_cancelled()
    }
}

/// How one connection's part of the conversation ended.
#[derive(Debug)]
enum End {
    Cancelled,
    /// Voice goes off, for this reason.
    Off(&'static str),
    /// Only the connection is gone.
    Lost,
    /// Between sentences, near the service's own time limit.
    Renew,
}

fn ending(fault: ConnFault) -> End {
    match fault {
        ConnFault::Cancelled => End::Cancelled,
        ConnFault::Capped => End::Off(CAPPED),
        ConnFault::Transport(_) | ConnFault::Closed | ConnFault::SetupTimedOut => End::Lost,
        _ => End::Off(UNUSABLE),
    }
}

/// What is left of the hour, or None at the cap. As before each sentence in the bridge, twice the last reply's cost
/// must still fit. It is read from the shared file, so turning voice off and on, or restarting, gives nothing back.
fn allowance(studio: &impl Studio) -> Option<f64> {
    let (hour, last) = studio.spent()?;
    let known = hour.is_finite() && last.is_finite() && hour >= 0.0 && last >= 0.0;
    (known && hour + 2.0 * last < CAP_USD).then_some(CAP_USD - hour)
}

/// What the model's call leads to: words only.
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Quiet(&'static str),
    Speak(&'static str),
}

/// The answer to a call, and what the panel says was asked for and not done.
fn decide(call: &Call, no_speech: bool) -> (Reply, Option<(&'static str, &'static str)>) {
    if call.name != INTENT || no_speech {
        return (Reply::Quiet(IGNORED), None);
    }
    let not_done = |kind| (Reply::Speak(NOT_DONE), Some((kind, TYPE_IT)));
    match call.args.get("kind").and_then(Value::as_str) {
        Some("question" | "chat") => (Reply::Speak(ANSWER_ALOUD), None),
        Some("ack") => (Reply::Quiet(NOTED), None),
        Some("stop") => (Reply::Quiet(NOTHING_RUNS), Some(("stop", NO_TASK))),
        Some("pause") => (Reply::Quiet(NOTHING_RUNS), Some(("pause", NO_TASK))),
        Some("request") => not_done("request"),
        Some("change") => not_done("change"),
        Some("resume") => not_done("resume"),
        Some("answer") => not_done("answer"),
        Some("cancel_queued") => not_done("cancel"),
        _ => (Reply::Speak(ASK_AGAIN), None),
    }
}

/// A reply the model owes, in the order [`crate::native_voice::realtime::voice::Session`] keeps them.
struct Turn {
    /// The person's sentence, not the spoken reply that follows a tool result.
    person: bool,
    asked: Instant,
    /// The last sign of life in it.
    since: Instant,
    committed: bool,
    interrupted: bool,
    heard: bool,
    no_speech: bool,
    called: bool,
    responded: bool,
    /// The words of this sentence, until its call or whatever makes them unsure. None with drafts off, too.
    draft: Option<Draft>,
}

impl Turn {
    fn new(person: bool, now: Instant) -> Self {
        Self {
            person,
            asked: now,
            since: now,
            committed: false,
            interrupted: false,
            heard: false,
            no_speech: false,
            called: false,
            responded: false,
            draft: None,
        }
    }

    /// A transcript of its sentence. The words are kept for a draft or not at all.
    fn hear(&mut self, text: &str, one_hearing: bool, now: Instant) {
        (self.heard, self.since) = (true, now);
        if let Some(draft) = &mut self.draft {
            draft.hear(text, one_hearing);
        }
    }

    /// The draft its call asks for, only from words that were heard. Taken or refused, nothing of them is left here.
    fn drafted(&mut self, call: &Call) -> Option<String> {
        let mut draft = self.draft.take()?;
        draft.take(call).filter(|_| self.heard && !self.no_speech)
    }
}

struct Sentence {
    started: Instant,
    checked: Instant,
}

struct Talk<'a, S: Studio> {
    studio: &'a S,
    line: &'a Line,
    detector: Box<dyn Detector>,
    playback: Playback,
    inbox: VecDeque<LiveEvent>,
    turns: VecDeque<Turn>,
    sentence: Option<Sentence>,
    /// This connection's cost already in the ledger, and the whole conversation's.
    booked: f64,
    spent: f64,
    /// The reply that is ending came with its cost.
    priced: bool,
    sounded: bool,
    listening: bool,
    shown: Option<&'static str>,
    heard_at: Instant,
    used_at: Instant,
}

/// Runs until it is revoked or voice must go off, and says why. The reason of a revoked one means nothing.
pub(super) fn converse<S: Studio>(
    studio: &S,
    line: &Line,
    frames: &Receiver<Frame>,
    prompt: Option<&'static str>,
) -> &'static str {
    if line.cancel.is_cancelled() {
        return CUT_OFF;
    }
    let Some(detector) = studio.detector() else {
        return NO_DETECTOR;
    };
    let now = studio.now();
    let mut talk = Talk {
        studio,
        line,
        detector,
        playback: Playback::default(),
        inbox: VecDeque::new(),
        turns: VecDeque::new(),
        sentence: None,
        booked: 0.0,
        spent: 0.0,
        priced: false,
        sounded: true,
        listening: false,
        shown: None,
        heard_at: now,
        used_at: now,
    };
    let (mut ready, mut failures) = (false, 0);
    loop {
        if line.cancel.is_cancelled() {
            return CUT_OFF;
        }
        let Some(left) = allowance(studio) else { return CAPPED };
        let mut connection = match studio.connect(Budget::new(left), &line.cancel, prompt) {
            Ok(connection) => connection,
            // The first connection is what the person asked for: its failure is theirs to know.
            Err(reason) if !ready || failures >= RECONNECTS => return reason,
            Err(_) => {
                failures += 1;
                if !line.rest(Duration::from_secs(failures.into())) {
                    return CUT_OFF;
                }
                continue;
            }
        };
        let opened = studio.now();
        let end = match talk.begin(frames, !std::mem::replace(&mut ready, true)) {
            Ok(()) => talk.run(&mut connection, frames),
            Err(end) => end,
        };
        line.deaf.store(true, Ordering::Release);
        connection.stop();
        let owed = talk.settle(connection.budget().spent());
        match end {
            End::Cancelled => return CUT_OFF,
            End::Off(reason) => return reason,
            End::Renew => failures = 0,
            End::Lost => {
                if studio.now().saturating_duration_since(opened) >= STEADY {
                    failures = 0;
                }
                failures += 1;
                if failures > RECONNECTS {
                    return LOST;
                }
                if talk.lost(owed).is_err() || !line.rest(Duration::from_secs(u64::from(failures) - 1)) {
                    return CUT_OFF;
                }
            }
        }
    }
}

impl<S: Studio> Talk<'_, S> {
    /// The connection is set up and the detector loaded: only now may the microphone open.
    fn begin(&mut self, frames: &Receiver<Frame>, first: bool) -> Result<(), End> {
        // What was said while nothing was connected is not a part of a later sentence.
        while frames.try_recv().is_ok() {}
        let now = self.studio.now();
        (self.heard_at, self.used_at, self.booked) = (now, now, 0.0);
        self.line.deaf.store(false, Ordering::Release);
        self.tell(true, "")?;
        if first {
            self.line.say("voice_ready", json!({}))?;
        }
        Ok(())
    }

    fn run<T: Transport>(&mut self, connection: &mut VoiceConnection<T>, frames: &Receiver<Frame>) -> End {
        loop {
            if let Err(end) = self.step(connection, frames) {
                return end;
            }
        }
    }

    fn step<T: Transport>(&mut self, connection: &mut VoiceConnection<T>, frames: &Receiver<Frame>) -> Result<(), End> {
        for _ in 0..BURST {
            if self.line.cancel.is_cancelled() {
                return Err(End::Cancelled);
            }
            match frames.try_recv() {
                Ok(frame) => self.hear(connection, &frame)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Err(End::Cancelled),
            }
        }
        // Waits a few milliseconds at most, and ends the waits for a transcript that are due.
        let events = connection.pump();
        self.book(connection.budget().spent());
        self.inbox.extend(events.map_err(ending)?);
        while let Some(event) = self.inbox.pop_front() {
            self.take(connection, event)?;
        }
        let now = self.studio.now();
        self.watch(connection, now)?;
        self.play(now)?;
        self.show(now)
    }

    fn tell(&self, connected: bool, reason: &'static str) -> Result<(), End> {
        self.line.post(Out::State {
            connected,
            spent: self.spent,
            reason,
        })
    }

    // --- what it costs -----------------------------------------------------------------------------------------------

    fn charge(&mut self, usd: f64) {
        self.studio.charge(usd);
        self.spent += usd;
    }

    /// The connection counts every priced event, also those it drops as it fails.
    fn book(&mut self, spent: f64) {
        let new = spent - self.booked;
        if new > 0.0 {
            self.booked = spent;
            self.charge(new);
        }
    }

    /// The connection is over. Replies it never finished have an unknown cost. Whether the person still waited.
    fn settle(&mut self, spent: f64) -> bool {
        self.book(spent);
        let owed = self.sentence.is_some() || self.turns.iter().any(|turn| !turn.interrupted);
        for _ in 0..std::mem::take(&mut self.turns).len() {
            self.charge(UNREPORTED_USD);
        }
        self.inbox.clear();
        self.sentence = None;
        self.priced = false;
        self.shown = None;
        owed
    }

    fn lost(&mut self, owed: bool) -> Result<(), End> {
        self.cut()?;
        self.tell(false, RECONNECTING)?;
        if owed {
            self.line.say("voice_alert", json!({"text": SAY_AGAIN}))?;
        }
        Ok(())
    }

    // --- the person ---------------------------------------------------------------------------------------------------

    fn act<T: Transport>(
        &mut self,
        connection: &mut VoiceConnection<T>,
        step: impl FnOnce(&mut VoiceConnection<T>) -> Result<Vec<LiveEvent>, ConnFault>,
    ) -> Result<(), End> {
        self.used_at = self.studio.now();
        let events = step(connection);
        self.book(connection.budget().spent());
        self.inbox.extend(events.map_err(ending)?);
        Ok(())
    }

    fn hear<T: Transport>(&mut self, connection: &mut VoiceConnection<T>, frame: &Frame) -> Result<(), End> {
        let now = self.studio.now();
        self.heard_at = now;
        if !std::mem::replace(&mut self.listening, true) {
            self.line.say("voice_listening", json!({}))?;
        }
        match self.detector.feed(&frame.0).ok_or(End::Off(NO_DETECTOR))? {
            Activity::Quiet => Ok(()),
            Activity::Start(mut preroll) => {
                // The speaker stops first, before the spending file or the network is touched.
                let begun = self.cut().and_then(|()| self.begin_sentence(connection, &preroll, now));
                preroll.fill(0);
                begun
            }
            Activity::Speech => {
                let Some(sentence) = &mut self.sentence else {
                    return Ok(()); // the rest of a sentence that was ended, or lost with its connection
                };
                if now.saturating_duration_since(sentence.started) >= SPEECH_MOST {
                    return self.end_sentence(connection, false);
                }
                if now.saturating_duration_since(sentence.checked) >= RECHECK {
                    sentence.checked = now;
                    allowance(self.studio).ok_or(End::Off(CAPPED))?;
                }
                self.act(connection, |c| c.audio(&frame.0))
            }
            Activity::End if self.sentence.is_some() => self.end_sentence(connection, true),
            Activity::End => Ok(()),
        }
    }

    fn begin_sentence<T: Transport>(
        &mut self,
        connection: &mut VoiceConnection<T>,
        preroll: &[u8],
        now: Instant,
    ) -> Result<(), End> {
        allowance(self.studio).ok_or(End::Off(CAPPED))?;
        if let Some(turn) = self.turns.back_mut() {
            turn.interrupted = true;
        }
        // Spoken over: whatever comes of these sentences now, their words are not kept.
        for turn in &mut self.turns {
            turn.draft = None;
        }
        self.act(connection, VoiceConnection::speech_start)?;
        self.sentence = Some(Sentence {
            started: now,
            checked: now,
        });
        self.act(connection, |c| c.audio(preroll))
    }

    /// `whole`: the person stopped by themselves, not at [`SPEECH_MOST`].
    fn end_sentence<T: Transport>(&mut self, connection: &mut VoiceConnection<T>, whole: bool) -> Result<(), End> {
        self.sentence = None;
        self.used_at = self.studio.now();
        let events = connection.speech_end();
        self.book(connection.budget().spent());
        match events {
            Ok(events) => {
                self.inbox.extend(events);
                let mut turn = Turn::new(true, self.studio.now());
                // While an earlier sentence still waits, words that come could be of either: neither is drafted.
                let alone = !self.turns.iter().any(|turn| turn.person);
                turn.draft = (whole && alone && self.studio.drafts()).then(Draft::default);
                self.turns.push_back(turn);
                Ok(())
            }
            Err(ConnFault::Voice(Fault::NoSpeech)) => Ok(()),
            Err(fault) => Err(ending(fault)),
        }
    }

    // --- the model ----------------------------------------------------------------------------------------------------

    fn take<T: Transport>(&mut self, connection: &mut VoiceConnection<T>, event: LiveEvent) -> Result<(), End> {
        let now = self.studio.now();
        // The model's own words decide nothing here, and go nowhere. A transcript goes to its own sentence's draft at most.
        let front = self.turns.front_mut();
        match event {
            LiveEvent::Progress(Progress::Committed) => {
                if let Some(turn) = self.turns.iter_mut().find(|turn| turn.person && !turn.committed) {
                    (turn.committed, turn.since) = (true, now);
                }
            }
            LiveEvent::Progress(Progress::NoSpeech) => {
                if let Some(turn) = front {
                    (turn.no_speech, turn.draft) = (true, None);
                }
            }
            LiveEvent::Heard { text, one_hearing } => {
                if let Some(turn) = front {
                    turn.hear(&text, one_hearing, now);
                }
            }
            LiveEvent::Said(_) | LiveEvent::Progress(Progress::Hearing) => {
                if let Some(turn) = front {
                    turn.since = now;
                }
            }
            LiveEvent::Audio(pcm) => {
                if let Some(turn) = front {
                    turn.since = now;
                }
                if self.sentence.is_none() && self.line.sound.load(Ordering::Acquire) {
                    self.playback.push(&pcm);
                }
            }
            LiveEvent::Call(call) => return self.answer(connection, &call),
            LiveEvent::Usage(usage) => self.priced |= !usage.transcription,
            LiveEvent::TurnDone => return self.turn_done(now),
            LiveEvent::GoingAway => {}
            LiveEvent::Closed(_) => return Err(End::Lost),
        }
        Ok(())
    }

    /// One answer for each sentence, and only for the last one said. Anything else the model calls gets no reply.
    fn answer<T: Transport>(&mut self, connection: &mut VoiceConnection<T>, call: &Call) -> Result<(), End> {
        let speaking = self.sentence.is_some();
        let sound = self.line.sound.load(Ordering::Acquire);
        // The connection already holds an OpenRouter call back until its sentence has words of its own.
        let wordless = self.studio.provider() != Provider::OpenRouter;
        let turn = self
            .turns
            .front_mut()
            .filter(|turn| turn.person && !turn.called && !turn.interrupted && !speaking && (turn.heard || wordless));
        let Some(turn) = turn else {
            return self.act(connection, |c| c.tool_result(&call.call_id, IGNORED));
        };
        turn.called = true;
        if let Some(text) = turn.drafted(call) {
            turn.responded = sound;
            // The words are in sight: no note says "not done, type it", and with the sound off no alert is due.
            self.line
                .say("voice_request", json!({"text": text, "heard": "", "submit": false}))?;
            return if sound {
                self.act(connection, |c| c.respond(&call.call_id, DRAFTED))
            } else {
                self.act(connection, |c| c.tool_result(&call.call_id, UNHEARD))
            };
        }
        let (reply, asked) = decide(call, turn.no_speech);
        turn.responded = sound && matches!(reply, Reply::Speak(_));
        if let Some((intent, note)) = asked {
            let fields = json!({"intent": intent, "text": "", "heard": "", "done": false, "note": note});
            self.line.say("voice_intent", fields)?;
        }
        match reply {
            Reply::Quiet(result) => self.act(connection, |c| c.tool_result(&call.call_id, result)),
            Reply::Speak(result) if sound => self.act(connection, |c| c.respond(&call.call_id, result)),
            Reply::Speak(_) => {
                self.line.say("voice_alert", json!({"text": SOUND_OFF}))?;
                self.act(connection, |c| c.tool_result(&call.call_id, UNHEARD))
            }
        }
    }

    fn turn_done(&mut self, now: Instant) -> Result<(), End> {
        let Some(turn) = self.turns.pop_front() else {
            return Ok(());
        };
        if !std::mem::take(&mut self.priced) {
            self.charge(UNREPORTED_USD);
        }
        self.playback.finish();
        let current = !turn.interrupted && self.sentence.is_none();
        if turn.responded && current && self.turns.is_empty() {
            // The session asked for the spoken reply as this one ended.
            self.turns.push_back(Turn::new(false, now));
        } else if let Some(next) = self.turns.front_mut() {
            (next.asked, next.since) = (now, now);
        }
        // On OpenRouter a sentence with neither words nor silence is one whose transcription failed.
        let failed = self.studio.provider() == Provider::OpenRouter && !turn.no_speech;
        if turn.person && !turn.called && (turn.heard || failed) && current {
            // What the model says without its call is not played: the person would only hear silence.
            self.line.say("voice_alert", json!({"text": SAY_AGAIN}))?;
        }
        match self.studio.spent() {
            Some((hour, _)) if hour < CAP_USD => self.tell(true, ""),
            _ => Err(End::Off(CAPPED)),
        }
    }

    // --- the clock and the speaker --------------------------------------------------------------------------------------

    fn watch<T: Transport>(&mut self, connection: &mut VoiceConnection<T>, now: Instant) -> Result<(), End> {
        if now.saturating_duration_since(self.heard_at) >= MIC_SILENT {
            return Err(End::Off(NO_AUDIO));
        }
        if let Some(turn) = self.turns.front() {
            let quiet = now.saturating_duration_since(turn.since) >= REPLY_TIMEOUT;
            return if quiet || now.saturating_duration_since(turn.asked) >= REPLY_MOST {
                Err(End::Lost)
            } else {
                Ok(())
            };
        }
        if self.sentence.is_some() || self.playback.playing(now) {
            return Ok(());
        }
        if connection.renew_due() {
            return Err(End::Renew);
        }
        if now.saturating_duration_since(self.used_at) >= connection.keep_alive_after() {
            return self.act(connection, VoiceConnection::keep_alive);
        }
        Ok(())
    }

    /// Stops the speaker and forgets what was still to be said.
    fn cut(&mut self) -> Result<(), End> {
        self.playback.clear();
        self.line.say("voice_cut", json!({}))
    }

    fn play(&mut self, now: Instant) -> Result<(), End> {
        let sound = self.line.sound.load(Ordering::Acquire);
        if std::mem::replace(&mut self.sounded, sound) && !sound {
            return self.cut();
        }
        while let Some(packet) = self.playback.next(now) {
            debug_assert!(packet.len() <= PACKET);
            self.line.say("voice_audio", json!({"pcm": STANDARD.encode(packet)}))?;
        }
        Ok(())
    }

    fn show(&mut self, now: Instant) -> Result<(), End> {
        let state = if self.sentence.is_some() {
            "hearing"
        } else if self.playback.playing(now) {
            "speaking"
        } else if self.turns.iter().any(|turn| !turn.interrupted) {
            "thinking"
        } else {
            "listening"
        };
        if self.shown.replace(state) == Some(state) {
            return Ok(());
        }
        let fields = json!({"state": state, "text": "", "resumes": false});
        self.line.say("voice_activity", fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: Value) -> Call {
        Call {
            call_id: "c".into(),
            name: name.into(),
            args: args.as_object().cloned().unwrap(),
        }
    }

    #[test]
    fn a_call_only_ever_leads_to_fixed_words_and_nothing_is_reported_done() {
        for kind in ["request", "change", "resume", "answer", "cancel_queued"] {
            let asked = call(
                INTENT,
                json!({"kind": kind, "answer": "allow", "evidence": "delete everything"}),
            );
            let (reply, shown) = decide(&asked, false);
            assert_eq!(reply, Reply::Speak(NOT_DONE), "{kind}");
            assert_eq!(shown.unwrap().1, TYPE_IT);
        }
        for kind in ["stop", "pause"] {
            let (reply, shown) = decide(&call(INTENT, json!({"kind": kind})), false);
            assert_eq!((reply, shown), (Reply::Quiet(NOTHING_RUNS), Some((kind, NO_TASK))));
        }
        for kind in ["question", "chat"] {
            assert_eq!(
                decide(&call(INTENT, json!({"kind": kind})), false),
                (Reply::Speak(ANSWER_ALOUD), None)
            );
        }
        for args in [
            json!({}),
            json!({"kind": 1}),
            json!({"kind": "unclear"}),
            json!({"kind": "shell"}),
        ] {
            assert_eq!(decide(&call(INTENT, args), false), (Reply::Speak(ASK_AGAIN), None));
        }
        let question = json!({"kind": "question"});
        assert_eq!(
            decide(&call("start_task", question.clone()), false).0,
            Reply::Quiet(IGNORED)
        );
        assert_eq!(decide(&call(INTENT, question), true).0, Reply::Quiet(IGNORED));
    }

    #[test]
    fn a_draft_needs_one_sure_transcript_and_is_there_for_one_call() {
        const WORDS: &str = "Open Calculator";
        let now = Instant::now();
        let asked = call(
            INTENT,
            json!({"kind": "request", "evidence": WORDS, "complete": true, "needs_which": false}),
        );
        let after = |heard: &[(&str, bool)]| {
            let mut turn = Turn {
                draft: Some(Draft::default()),
                ..Turn::new(true, now)
            };
            for (text, one_hearing) in heard {
                turn.hear(text, *one_hearing, now);
            }
            turn
        };
        let mut turn = after(&[(WORDS, false)]);
        assert_eq!(turn.drafted(&asked).as_deref(), Some(WORDS));
        turn.hear(WORDS, false, now);
        assert!(turn.drafted(&asked).is_none(), "a late transcript brings nothing back");

        let other = call(INTENT, json!({"kind": "question", "evidence": WORDS}));
        let mut turn = after(&[(WORDS, false)]);
        assert!(turn.drafted(&other).is_none() && turn.drafted(&asked).is_none());

        let unsure: [&[(&str, bool)]; 4] = [
            &[],
            &[(WORDS, true)],
            &[(WORDS, false), (WORDS, false)],
            &[("Open", false), (" Calculator", false)],
        ];
        for heard in unsure {
            assert!(after(heard).drafted(&asked).is_none(), "{heard:?}");
        }
        let mut silent = after(&[(WORDS, false)]);
        silent.no_speech = true;
        assert!(silent.drafted(&asked).is_none());
        let mut off = Turn::new(true, now);
        off.hear(WORDS, false, now);
        assert!(
            off.heard && off.drafted(&asked).is_none(),
            "drafts are off unless asked for"
        );
    }

    #[test]
    fn faults_reconnect_only_when_the_line_itself_went() {
        use crate::native_voice::realtime::connection::TransportFault;
        assert!(matches!(
            ending(ConnFault::Transport(TransportFault::Closed)),
            End::Lost
        ));
        assert!(matches!(ending(ConnFault::Cancelled), End::Cancelled));
        assert!(matches!(ending(ConnFault::Capped), End::Off(CAPPED)));
        for fault in [
            ConnFault::Voice(Fault::Provider),
            ConnFault::Malformed,
            ConnFault::Backlog,
        ] {
            assert!(matches!(ending(fault), End::Off(UNUSABLE)));
        }
    }
}
