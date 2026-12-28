//! What this computer hears: the detector's edges, the recognizer's words so far, and what of a sentence goes to the
//! model. A short command and anything the recognizer could not read stay here.

use std::fmt;

use vayun_speech::overlap::{frame_level, keep_local};

use crate::event::Event;
use crate::hands::World;
use crate::model::Step;
use crate::output::{Field, Output, Send};
use crate::session::Session;
use crate::strings;
use crate::turn::{tenth, Turn};
use crate::words;

/// A sentence longer than this ends here, so a loud room cannot keep one open.
const MAX_SPEECH_S: f64 = 30.0;
/// The app's own voice may still come back this long after it stopped.
const ECHO_TAIL_S: f64 = 0.5;
/// A sentence begun this soon after the one before may be the rest of it.
pub(crate) const JOIN_GAP_S: f64 = 1.5;
/// Speech this far behind on its way to the model is said on the bar.
const SLOW_SEND_S: f64 = 2.0;
/// The spending is read again this often while a sentence is said: another voice may have spent meanwhile.
const RECHECK_S: f64 = 1.0;
/// Sentences that wait for a connection being opened. An older one is lost, and said so.
const MAX_WAITING_FOR_LINK: usize = 4;

/// The local recognizer could not do it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EarFault;

/// The local streaming recognizer. No method may take longer than a block lasts.
pub trait Ear {
    /// A new sentence. Whatever was not finished of the one before goes.
    fn begin(&mut self) -> Result<(), EarFault>;
    /// More of it, as 16 kHz PCM16. All of its words so far.
    fn accept(&mut self, pcm: &[u8]) -> Result<String, EarFault>;
    /// It ended. All of its words.
    fn finish(&mut self) -> Result<String, EarFault>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EarState {
    /// Its model is not on this computer, or failed to load.
    Missing,
    Loading,
    Ready,
}

/// What the local speech detector found in a block.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edge<'a> {
    /// Speech began: its audio from just before, this block included.
    Start(&'a [u8]),
    /// It was a click or a noise, not speech.
    Cancel,
    End,
}

/// 20 ms from the microphone, 16 kHz PCM16, with what the detector made of it.
pub struct Block<'a> {
    pub pcm: &'a [u8],
    pub edges: &'a [Edge<'a>],
    /// The detector hears speech now.
    pub speaking: bool,
    /// Seconds of speech so far in this sentence.
    pub speech_s: f64,
}

impl fmt::Debug for Block<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Block({} bytes, {} edges)", self.pcm.len(), self.edges.len())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Local,
    Transcript,
}

impl Session {
    /// One block from the microphone, speech or not. The task is held inside this call, before anything is sent.
    pub fn mic(&mut self, w: &mut World<'_>, ear: &mut dyn Ear, block: &Block<'_>) {
        self.at(w);
        if !self.on {
            return;
        }
        if !std::mem::replace(&mut self.listening, true) {
            self.emit(Event::Listening);
        }
        self.behind = false;
        if block.edges.is_empty() && block.speaking {
            self.audio(w, ear, block.pcm, block.speech_s);
            let open = self.turn.is_some_and(|n| !self.turns.get(n).spoken);
            if open && self.now - self.speech_started > MAX_SPEECH_S {
                self.push(Output::ResetDetector);
                self.speech_end(w, ear);
            }
        }
        for edge in block.edges {
            match edge {
                Edge::Start(preroll) => {
                    self.speech_start(w, ear);
                    self.audio(w, ear, preroll, block.speech_s);
                }
                Edge::Cancel => self.speech_cancel(w, ear),
                Edge::End => self.speech_end(w, ear),
            }
        }
        self.settle(w);
    }

    /// Microphone blocks were lost because this thread was late. A later piece is never joined to an earlier one: the
    /// sentence being said is withheld and its connection goes. The task is held, as a missed "stop" may be in what
    /// went.
    pub fn fell_behind(&mut self, w: &mut World<'_>) {
        self.at(w);
        if !self.on {
            return;
        }
        let open = self.turn.filter(|&n| !self.turns.get(n).spoken);
        if let Some(n) = open {
            self.turns.at(n).withheld = true;
        }
        w.hands.pause();
        if !std::mem::replace(&mut self.behind, true) {
            let fields = vec![
                ("turn", Field::Count(open.unwrap_or(0).into())),
                ("connected", Field::Flag(self.link.is_some())),
            ];
            self.mark("live_input_behind", fields);
            self.close(w);
            self.say_state(strings::SLOW_NETWORK);
        }
        self.settle(w);
    }

    /// The microphone or the speech detector failed. The task is held and voice goes off: it never runs on unheard.
    pub fn detector_failed(&mut self, w: &mut World<'_>) {
        self.at(w);
        if self.on {
            w.hands.pause();
            self.go_off(w, strings::INPUT_STOPPED, "input_failed");
        }
        self.settle(w);
    }

    fn speech_start(&mut self, w: &mut World<'_>, ear: &mut dyn Ear) {
        if !self.on {
            return;
        }
        (self.last_speech, self.speech_started, self.checked) = (self.now, self.now, self.now);
        self.last_n += 1;
        let n = self.last_n;
        // Still waiting for its reply: it decides again if this one is taken back.
        self.before = self.turn.replace(n);
        let mut turn = Turn::new(n, self.epoch, self.now);
        turn.near_playback = self.overlap.until > 0.0 && self.now < self.overlap.until + ECHO_TAIL_S;
        turn.after = self
            .last_end
            .filter(|&(last, ended)| last + 1 == n && self.now - ended <= JOIN_GAP_S);
        let running = w.hands.running();
        let by_hands = running && w.hands.paused_by_hands();
        turn.paused_at_start = running && (w.hands.paused() || by_hands || w.hands.paused_by_other());
        if w.hands.paused() || w.hands.soft_held() || by_hands {
            // Begun over a sentence of this task that is still undecided: this one alone cannot resume it.
            turn.unfinished_before = self.undecided(self.before);
        } else {
            self.retry_after = 0;
        }
        turn.held = w.hands.soft_hold(); // first, before anything is connected or sent
        let held = turn.held;
        if self.answers {
            turn.question = w.hands.question().map(|q| q.id).unwrap_or_default();
        }
        if self.ear == EarState::Ready {
            let reply = self.pending.front().copied();
            self.overlap.start(self.now, reply.map_or(-1, i64::from));
            turn.overlapped = self.overlap.checking != 0;
            if let Some(reply) = reply.filter(|_| turn.overlapped) {
                self.turns.at(reply).playback_only = true;
            }
        }
        self.turns.add(turn);
        if self.overlap.checking == 0 {
            self.cut_reply();
        }
        self.take_picture(w, n);
        if self.ear != EarState::Ready {
            if self.ear == EarState::Missing {
                return self.go_off(w, strings::NO_COMMAND_MODEL, "bridge");
            }
            // Still loading: this sentence stays here, unheard. It may have been "stop": the task stays paused.
            let turn = self.turns.at(n);
            (turn.local, turn.withheld, turn.keep_hold) = (true, true, true);
        } else if ear.begin().is_ok() {
            let turn = self.turns.at(n);
            (turn.local, turn.spotting) = (true, true);
        } else {
            self.spot_failed(n);
        }
        let withheld = self.turns.get(n).withheld;
        self.mark(
            "live_speech_start",
            vec![
                ("turn", Field::Count(n.into())),
                ("held", Field::Flag(held)),
                ("withheld", Field::Flag(withheld)),
            ],
        );
        if withheld || self.would_pass_cap(w) {
            return;
        }
        self.connect(w); // the sentence is heard and held here while it opens
    }

    /// It may have been "stop", so none of it goes to the cloud, and its end keeps the task paused.
    fn spot_failed(&mut self, n: u32) {
        if self.overlap.checking != 0 {
            self.cut_reply();
        }
        self.mark("live_spotter_failed", vec![("turn", Field::Count(n.into()))]);
        let turn = self.turns.at(n);
        turn.spotting = false;
        (turn.local, turn.withheld, turn.keep_hold) = (true, true, true);
        turn.buffer = Vec::new();
    }

    fn audio(&mut self, w: &mut World<'_>, ear: &mut dyn Ear, pcm: &[u8], speech_s: f64) {
        let Some(n) = self.turn.filter(|_| self.on) else {
            return;
        };
        let turn = self.turns.at(n);
        if turn.spoken || turn.withheld {
            return;
        }
        // A guard against faint speech, not a check of who speaks. One loud frame alone cannot allow anything.
        let (level, audible, clear) = frame_level(pcm);
        if turn.clear_frames.is_none() {
            turn.faint = true;
        }
        turn.clear_frames = Some(turn.clear_frames.unwrap_or(0) + u32::from(clear));
        turn.loudest = turn.loudest.max(level);
        turn.faint &= !audible;
        let was_local = turn.local;
        let (mut text, mut holding) = (String::new(), false);
        if turn.spotting {
            match ear.accept(pcm) {
                Ok(heard) => text = heard,
                Err(EarFault) => {
                    self.spot_failed(n);
                    if !was_local {
                        self.close(w);
                        self.say_state("");
                    }
                    return;
                }
            }
            self.turns.at(n).partial.clone_from(&text);
            self.early(w, n, &text);
            holding = words::hold(&text);
            // A holding word makes the speaking hold a pause as it is heard. The end of the sentence and the model
            // decide what more it was.
            let turn = self.turns.get(n);
            if holding && !turn.cut && turn.task_epoch == self.epoch && w.hands.pause() {
                self.turns.at(n).cut = true;
                self.mark("live_cut_at_once", vec![("turn", Field::Count(n.into()))]);
            }
        }
        let turn = self.turns.at(n);
        if turn.local {
            turn.buffer.extend_from_slice(pcm);
            // Silence around it cannot make a short command a long sentence.
            turn.audio_s = speech_s;
            if self.overlap.checking != 0 && !words::possible_ack(&text, speech_s, false) {
                self.cut_reply();
            }
            if keep_local(&text, holding, speech_s) || self.connecting.is_some() {
                return;
            }
            self.hand_over(w, n);
            return;
        }
        if self.link.is_none() || turn.link != self.link {
            return;
        }
        if self.now - self.checked >= RECHECK_S {
            self.checked = self.now;
            if self.would_pass_cap(w) {
                return;
            }
        }
        self.send(Send::Audio(pcm.to_vec()));
        self.offer_picture(w, n);
        self.watch_send(n, self.backlog_s);
    }

    /// The sentence is no short command: the model gets it, from its first syllable.
    fn hand_over(&mut self, w: &mut World<'_>, n: u32) {
        let link = self.link;
        let turn = self.turns.at(n);
        (turn.local, turn.link) = (false, link);
        let buffer = std::mem::take(&mut turn.buffer);
        self.mark("live_handed_over", vec![("turn", Field::Count(n.into()))]);
        if link.is_none() {
            return;
        }
        self.tell_task(w);
        self.send(Send::SpeechStart);
        for piece in buffer.chunks(self.profile.buffered_audio.max(640) & !1) {
            self.send(Send::Audio(piece.to_vec()));
        }
        self.offer_picture(w, n);
    }

    /// The detector takes a start back. A sentence still on this computer is dropped and its hold let go. One that the
    /// model already hears ends as any other.
    fn speech_cancel(&mut self, w: &mut World<'_>, ear: &mut dyn Ear) {
        let Some(n) = self.turn.filter(|&n| self.on && !self.turns.get(n).spoken) else {
            return;
        };
        if !self.turns.get(n).local {
            return self.speech_end(w, ear);
        }
        if std::mem::take(&mut self.turns.at(n).spotting) && ear.finish().is_err() {
            self.spot_failed(n);
        }
        // The one before it is in progress again, if its reply has not come: its end decides the hold.
        self.turn = self
            .before
            .take()
            .filter(|b| (self.pending.contains(b) || self.after_open.contains(b)) && self.turns.get(*b).spoken);
        self.overlap.checking = 0;
        self.turns.at(n).forget_sound();
        self.mark("live_speech_cancel", vec![("turn", Field::Count(n.into()))]);
        let owed = self.owed_pause.take();
        let waits = |&t: &u32| self.turns.get(t).task_epoch == self.epoch && !self.handled(t);
        let waiting = self.pending.iter().chain(&self.after_open).any(waits);
        let paid = owed.is_some_and(|owed| self.pay_owed(w, owed, n));
        let held_by_before = self.turn.is_some_and(|b| self.turns.get(b).held);
        if !paid && self.turns.get(n).held && !held_by_before && !waiting {
            w.hands.release_soft_hold();
        }
    }

    fn speech_end(&mut self, w: &mut World<'_>, ear: &mut dyn Ear) {
        let Some(n) = self.turn.filter(|&n| self.on && !self.turns.get(n).spoken) else {
            return;
        };
        self.last_speech = self.now;
        self.last_end = Some((n, self.now));
        self.mark("live_speech_end", vec![("turn", Field::Count(n.into()))]);
        let turn = self.turns.at(n);
        turn.ended = self.now;
        if turn.withheld {
            turn.spoken = true;
            return self.end_turn(w, strings::HELD_NOT_CAUGHT, None);
        }
        let handed = !turn.local; // the model has this sentence's audio already
        if std::mem::take(&mut turn.spotting) {
            match ear.finish() {
                Ok(said) => {
                    if self.decided_here(w, n, said) {
                        return;
                    }
                }
                Err(EarFault) => {
                    self.spot_failed(n);
                    if handed {
                        // The model heard its start: it is not left open for the next one to join.
                        self.close(w);
                        self.say_state("");
                    }
                    self.turns.at(n).spoken = true;
                    return self.end_turn(w, strings::HELD_NOT_CAUGHT, None);
                }
            }
        }
        if self.turns.get(n).local && self.connecting.is_some() {
            self.turns.at(n).spoken = true;
            self.after_open.push(n);
            if self.after_open.len() > MAX_WAITING_FOR_LINK {
                let lost = self.after_open.remove(0);
                self.lost_before_link(w, lost);
            }
            return;
        }
        self.finish_speech(w, n);
    }

    /// Whether this computer's own words settle the sentence: an acknowledgement over a reply, or a holding word.
    /// Nothing of it is sent then, and its words are not told to a later connection.
    fn decided_here(&mut self, w: &mut World<'_>, n: u32, said: String) -> bool {
        let turn = self.turns.at(n);
        turn.local_words = said;
        let turn = self.turns.get(n);
        let (local, said) = (turn.local, turn.local_words.clone());
        let ack = turn.overlapped && local && words::possible_ack(&said, turn.audio_s, true);
        if ack && !self.answers_check(n) {
            // It never cuts the reply, lets the task go on or calls anything: the task is left as it was.
            self.overlap.checking = 0;
            let undecided = self.before.filter(|&b| {
                let before = self.turns.get(b);
                before.held
                    && before.task_epoch == self.epoch
                    && self.pending.contains(&b)
                    && before.reply_bytes == 0
                    && !self.handled(b)
            });
            self.owed_pause = undecided.or(self.owed_pause);
            let turn = self.turns.at(n);
            (turn.spoken, turn.handled) = (true, true);
            self.end_turn(w, strings::HELD_LOCALLY, None);
            return true;
        }
        if self.overlap.checking != 0 {
            self.cut_reply();
        }
        if !local || !self.for_now(n, &said) || self.confirms(n, &said) {
            return false;
        }
        if !self.hold_by_words(w, n, &said, Source::Local) {
            return false;
        }
        let turn = self.turns.at(n);
        (turn.spoken, turn.handled) = (true, true);
        self.end_turn(w, strings::HELD_NOT_CAUGHT, None);
        true
    }

    /// The model has the whole sentence, or will never have it: its reply is waited for.
    pub(crate) fn finish_speech(&mut self, w: &mut World<'_>, n: u32) {
        if self.turns.get(n).local {
            self.hand_over(w, n);
        }
        self.offer_picture(w, n); // taken by now, or this sentence goes without one
        let link = self.link;
        let turn = self.turns.at(n);
        turn.spoken = true;
        turn.forget_sound();
        if link.is_some() && turn.link == link {
            self.pending.push_back(n);
            self.tell_task(w);
            self.send(Send::SpeechEnd);
        }
        self.wait_for_reply(n);
    }

    /// It was said while a connection was opening, and that one will not get it. Nothing runs or waits for it, so the
    /// person is told, and a running task is owed a pause.
    pub(crate) fn lost_before_link(&mut self, w: &mut World<'_>, n: u32) {
        self.mark("live_lost_before_link", vec![("turn", Field::Count(n.into()))]);
        self.turns.at(n).forget_sound();
        self.begin(w, vec![Step::DropEarly(n)]);
        if self.turns.get(n).task_epoch == self.epoch && w.hands.running() {
            self.keep_spoken_over(w, n);
        } else if !self.turns.get(n).loss_told {
            self.turns.at(n).loss_told = true;
            self.alert(strings::SAY_AGAIN);
        }
    }

    /// Speech this far behind on its way to the model is said once a sentence.
    pub(crate) fn watch_send(&mut self, n: u32, behind_s: f64) {
        if self.turns.get(n).slow || behind_s <= SLOW_SEND_S || !self.on {
            return;
        }
        self.turns.at(n).slow = true;
        let behind = Field::Number(tenth(behind_s));
        self.mark(
            "live_slow_send",
            vec![("turn", Field::Count(n.into())), ("behind_s", behind)],
        );
        self.say_state(strings::SLOW_NETWORK);
    }

    /// Whether these words of the sentence may decide anything: they are words, for the task that runs now.
    pub(crate) fn for_now(&self, n: u32, words: &str) -> bool {
        let turn = self.turns.get(n);
        !words::blank(words) && turn.task_epoch == self.epoch && !turn.withheld
    }

    /// By words alone voice only holds, once a sentence. Ending, going on, answering and dropping a queued request need
    /// the model's kind with the person's words quoted. In a task paused before it began there is nothing to hold, and
    /// "stop" may be its end.
    pub(crate) fn hold_by_words(&mut self, w: &mut World<'_>, n: u32, said: &str, source: Source) -> bool {
        use vayun_realtime::port::PAUSE;
        let turn = self.turns.get(n);
        let already = turn.intents.contains(&PAUSE);
        if already || !words::hold(said) || (turn.paused_at_start && w.hands.paused_by_user()) {
            return false;
        }
        if !w.hands.running() {
            self.drop_waiting(w, PAUSE); // said before a request's task began: what waits behind it never starts
        }
        // Already done if the word was heard as it was said.
        let done = w.hands.pause() || w.hands.paused();
        let note = if done { "" } else { strings::NOTHING_TO_PAUSE };
        self.turns.at(n).note(PAUSE, done);
        let source = match source {
            Source::Local => "local",
            Source::Transcript => "transcript",
        };
        self.mark(
            "live_intent",
            vec![
                ("turn", Field::Count(n.into())),
                ("intent", Field::Code(PAUSE)),
                ("done", Field::Flag(done)),
                ("words", Field::Code(source)),
            ],
        );
        self.emit(Event::Intent {
            intent: PAUSE,
            text: String::new(),
            heard: said.trim().to_owned(),
            done,
            note: note.to_owned(),
        });
        true
    }
}
