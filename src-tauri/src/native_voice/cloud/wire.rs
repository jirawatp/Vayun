//! One connection to the voice service on a thread of its own, the only one that waits for the network. It does what the
//! conversation asks in that order, tells it all that comes back, and closes the books at its end: every dollar becomes
//! one `Usage` event, or one charge once the conversation no longer reads.
use super::director::Rooms;
use super::inbox::{Inbox, News};
use super::talk::{left, Studio};
use crate::native_voice::bar::Shares;
use crate::native_voice::realtime::{
    connection::{Cancel, ConnFault, Transport, VoiceConnection},
    port::{Progress, Usage},
    voice::Picture,
    wire::Budget,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use vayun_voice_session::{ConnId, LiveEvent, Opening, Send};

/// Things to do that may wait for the network. More of them is a connection that hangs.
const SENDS: usize = 256;
/// Done in a row before the service is listened to again.
const BURST: usize = 32;
/// How often a connection near its time limit says so.
const TOLD_AGAIN: Duration = Duration::from_secs(1);
/// A reply whose cost never came counts as this much (`live_voice.UNREPORTED_REPLY_USD`).
const UNREPORTED_USD: f64 = 0.05;

/// Every cancel flag of one conversation. Once it is over, a connection opened late is over from its start.
#[derive(Clone, Default)]
pub(super) struct Cancels(Arc<Mutex<(bool, Vec<Cancel>)>>);

impl Cancels {
    fn lock(&self) -> MutexGuard<'_, (bool, Vec<Cancel>)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn one(&self) -> Cancel {
        let mut all = self.lock();
        let cancel = Cancel::default();
        if all.0 {
            cancel.cancel();
        }
        all.1.retain(|other| !other.is_cancelled());
        all.1.push(cancel.clone());
        cancel
    }

    pub(super) fn cancel_all(&self) {
        let mut all = self.lock();
        all.0 = true;
        for cancel in all.1.drain(..) {
            cancel.cancel();
        }
    }

    pub(super) fn are_over(&self) -> bool {
        self.lock().0
    }
}

/// The conversation's end of it. Dropped, it gives the connection up.
pub(super) struct Wire {
    pub(super) id: ConnId,
    cancel: Cancel,
    sends: SyncSender<Send>,
    unsent: Arc<Unsent>,
    done: Arc<AtomicBool>,
}

/// What is not with the network yet.
#[derive(Default)]
struct Unsent {
    things: AtomicUsize,
    /// Bytes of speech.
    sound: AtomicUsize,
}

impl Unsent {
    fn add(&self, sound: usize) {
        self.sound.fetch_add(sound, Ordering::AcqRel);
        self.things.fetch_add(1, Ordering::AcqRel);
    }

    fn take(&self, sound: usize) {
        self.sound.fetch_sub(sound, Ordering::AcqRel);
        self.things.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Wire {
    /// None when no thread is to be had.
    pub(super) fn open<S: Studio>(
        studio: &Arc<S>,
        inbox: &Inbox,
        cancels: &Cancels,
        rooms: &Arc<Rooms>,
        opening: Opening,
        shares: Shares,
    ) -> Option<Self> {
        let (sends, work) = sync_channel(SENDS);
        let wire = Self {
            id: opening.id,
            cancel: cancels.one(),
            sends,
            unsent: Arc::default(),
            done: Arc::default(),
        };
        let line = Line {
            id: wire.id,
            studio: studio.clone(),
            inbox: inbox.clone(),
            cancel: wire.cancel.clone(),
            unsent: wire.unsent.clone(),
        };
        let done = (rooms.bill(), Done(wire.done.clone()));
        let run = move || {
            let _done = done;
            line.run(&opening, shares, &work);
        };
        std::thread::Builder::new()
            .name("vayun-voice-wire".into())
            .spawn(run)
            .ok()?;
        Some(wire)
    }

    /// False: it hangs or is gone. Nothing of it was sent.
    pub(super) fn send(&self, what: Send) -> bool {
        let sound = size(&what);
        self.unsent.add(sound);
        let taken = self.sends.try_send(what).is_ok();
        if taken {
            self.cancel.bell().ring();
        } else {
            self.unsent.take(sound);
        }
        taken
    }

    pub(super) fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Bytes of speech that wait for the network.
    pub(super) fn behind(&self) -> usize {
        self.unsent.sound.load(Ordering::Acquire)
    }

    pub(super) fn is_busy(&self) -> bool {
        self.unsent.things.load(Ordering::Acquire) != 0
    }

    /// It has said all it had to say, its cost included.
    pub(super) fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// However the thread ends.
struct Done(Arc<AtomicBool>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn size(what: &Send) -> usize {
    match what {
        Send::Audio(pcm) => pcm.len(),
        _ => 0,
    }
}

/// The replies the model still owes, as the sessions of `vayun-realtime` count them.
#[derive(Default)]
pub(super) struct Tally {
    owed: VecDeque<Reply>,
    speaking: bool,
    /// The cost of the reply that is ending has come.
    priced: bool,
}

#[derive(Default)]
struct Reply {
    /// To a sentence of the person's.
    person: bool,
    /// The sentence's words, a call for it, or the word that it was silence.
    known: bool,
    /// A spoken one follows it.
    again: bool,
    heard: bool,
    cut: bool,
}

/// How a reply ended.
pub(super) struct Ended {
    /// Its cost was told.
    priced: bool,
    /// A sentence of which nothing at all came back.
    pub(super) unknown: bool,
}

impl Tally {
    /// A sentence still waits for its reply.
    #[cfg(test)]
    fn waits(&self) -> bool {
        self.owed.iter().any(|reply| reply.person)
    }

    /// It was sent.
    pub(super) fn sent(&mut self, what: &Send) {
        match what {
            Send::SpeechStart => {
                self.speaking = true;
                if let Some(last) = self.owed.back_mut() {
                    last.cut = true;
                }
            }
            Send::SpeechEnd => {
                self.speaking = false;
                self.owed.push_back(Reply {
                    person: true,
                    ..Reply::default()
                });
            }
            Send::Respond { .. } => {
                if let Some(first) = self.owed.front_mut() {
                    first.again = true;
                } else if !self.speaking {
                    self.owed.push_back(Reply::default());
                }
            }
            Send::Say(_) if !self.speaking && self.owed.is_empty() => self.owed.push_back(Reply::default()),
            Send::Interrupt => {
                if let Some(last) = self.owed.back_mut().filter(|last| last.heard) {
                    last.cut = true;
                }
            }
            _ => {}
        }
    }

    pub(super) fn told(&mut self, event: &LiveEvent) -> Option<Ended> {
        match event {
            LiveEvent::Audio(_) => {
                if let Some(first) = self.owed.front_mut() {
                    first.heard = true;
                }
            }
            LiveEvent::Heard { .. } | LiveEvent::Call(_) | LiveEvent::Progress(Progress::NoSpeech) => {
                if let Some(first) = self.owed.front_mut() {
                    first.known = true;
                }
            }
            LiveEvent::Usage(usage) => self.priced |= !usage.transcription,
            LiveEvent::TurnDone => {
                let ended = self.owed.pop_front().unwrap_or_default();
                if ended.again && !ended.cut && !self.speaking && self.owed.is_empty() {
                    self.owed.push_back(Reply::default());
                }
                return Some(Ended {
                    priced: std::mem::take(&mut self.priced),
                    unknown: ended.person && !ended.known,
                });
            }
            _ => {}
        }
        None
    }
}

fn unreported(usd: f64) -> LiveEvent {
    LiveEvent::Usage(Usage {
        usd,
        input_tokens: None,
        output_tokens: None,
        transcription: false,
    })
}

struct Line<S> {
    id: ConnId,
    studio: Arc<S>,
    inbox: Inbox,
    cancel: Cancel,
    unsent: Arc<Unsent>,
}

impl<S: Studio> Line<S> {
    fn run(&self, opening: &Opening, shares: Shares, work: &Receiver<Send>) {
        let budget = Budget::new(left(&*self.studio).unwrap_or(0.0));
        let mut connection = match self.studio.connect(opening, shares, budget, &self.cancel) {
            Ok(connection) => connection,
            Err((why, text)) => return self.tell(News::Unreached(why, text)),
        };
        self.tell(News::Up);
        let mut books = Books::default();
        let held = self.hold(&mut connection, work, &mut books);
        if held.is_err() && !self.cancel.is_cancelled() {
            self.tell(News::Lost); // first, so that what follows is only its cost
        }
        self.settle(connection.stop(), connection.budget(), books);
    }

    /// Until it is given up, or something could not be sent or read.
    fn hold(
        &self,
        connection: &mut VoiceConnection<S::Socket>,
        work: &Receiver<Send>,
        books: &mut Books,
    ) -> Result<(), ConnFault> {
        let mut leaving: Option<Instant> = None;
        loop {
            let mut more = true;
            for _ in 0..BURST {
                if self.cancel.is_cancelled() {
                    return Ok(());
                }
                let what = match work.try_recv() {
                    Ok(what) => what,
                    Err(TryRecvError::Empty) => {
                        more = false;
                        break;
                    }
                    Err(TryRecvError::Disconnected) => return Ok(()),
                };
                let events = send(connection, &what);
                self.unsent.take(size(&what));
                // One that broke on its way may have asked for a reply all the same.
                if matches!(events, Ok(_) | Err(ConnFault::Transport(_))) {
                    books.tally.sent(&what);
                }
                self.pass_on(events?, books);
            }
            // Sleeps until the service, the conversation or a time limit has something for this thread.
            let rest = if more {
                Duration::ZERO
            } else {
                leaves_in(connection, &books.tally, leaving).unwrap_or(Duration::MAX)
            };
            let events = connection.pump_for(rest)?;
            self.pass_on(events, books);
            if leaves_in(connection, &books.tally, leaving).is_some_and(|left| left.is_zero()) {
                leaving = Some(Instant::now());
                self.tell(News::Event(LiveEvent::GoingAway));
            }
        }
    }

    fn pass_on(&self, events: Vec<LiveEvent>, books: &mut Books) {
        for event in events {
            // Gemini says it mid-sentence too. `renew_due` says it when it costs no words.
            if matches!(event, LiveEvent::GoingAway) {
                continue;
            }
            if let LiveEvent::Usage(usage) = &event {
                books.count(usage);
            }
            if books.tally.told(&event).is_some_and(|end| !end.priced) {
                self.tell(News::Event(unreported(UNREPORTED_USD)));
            }
            self.tell(News::Event(event));
        }
    }

    fn tell(&self, news: News) {
        if let Err(News::Event(LiveEvent::Usage(usage))) = self.inbox.wire(self.id, news, &self.cancel) {
            self.studio.charge(usage.usd);
        }
    }

    /// The connection counts every priced event, also those it dropped as it failed. A reply it never finished has an
    /// unknown cost.
    fn settle(&self, last: Vec<LiveEvent>, budget: &Budget, mut books: Books) {
        for event in last {
            if let LiveEvent::Usage(usage) = &event {
                books.count(usage);
                if !usage.transcription {
                    books.tally.owed.pop_front();
                }
                self.tell(News::Event(event));
            }
        }
        let rest = budget.spent() - books.told;
        if rest > 0.0 {
            self.tell(News::Event(unreported(rest)));
        }
        for _ in books.tally.owed {
            self.tell(News::Event(unreported(UNREPORTED_USD)));
        }
    }
}

#[derive(Default)]
struct Books {
    tally: Tally,
    /// The part of the connection's budget that was passed on.
    told: f64,
}

impl Books {
    // As `Budget::charge` counts.
    fn count(&mut self, usage: &Usage) {
        if usage.usd.is_finite() && usage.usd > 0.0 {
            self.told += usage.usd;
        }
    }
}

/// How long until the conversation has to hear, or hear again, that this connection ends soon. None unless it is between
/// sentences: the conversation passes it over while one is being said.
fn leaves_in<T: Transport>(connection: &VoiceConnection<T>, tally: &Tally, told: Option<Instant>) -> Option<Duration> {
    let again = told.map_or(Duration::ZERO, |told| TOLD_AGAIN.saturating_sub(told.elapsed()));
    (!tally.speaking && tally.owed.is_empty()).then(|| connection.renew_in().max(again))
}

fn send<T: Transport>(connection: &mut VoiceConnection<T>, what: &Send) -> Result<Vec<LiveEvent>, ConnFault> {
    match what {
        Send::SpeechStart => connection.speech_start(),
        Send::Audio(pcm) => connection.audio(pcm),
        Send::SpeechEnd => connection.speech_end(),
        Send::Task(task) => {
            connection.set_task(Some(task.clone()));
            Ok(Vec::new())
        }
        // A sentence goes on without these. Without any part of itself it does not.
        Send::Frame { task, jpeg } => {
            let picture = if *task { Picture::Task } else { Picture::Idle };
            fits(connection.picture(picture, jpeg))
        }
        Send::Context(text) => fits(connection.context(text)),
        Send::ToolResult { call_id, result } => connection.tool_result(call_id, result),
        Send::Respond { call_id, result } => connection.respond(call_id, result),
        Send::Say(text) => connection.say(text),
        Send::Interrupt => connection.interrupt_playback(),
        Send::KeepAlive => connection.keep_alive(),
    }
}

fn fits(events: Result<Vec<LiveEvent>, ConnFault>) -> Result<Vec<LiveEvent>, ConnFault> {
    match events {
        Err(ConnFault::TooLarge) => Ok(Vec::new()),
        events => events,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LiveEvent::TurnDone;

    fn respond() -> Send {
        Send::Respond {
            call_id: "c".into(),
            result: "r".into(),
        }
    }

    fn owed(steps: &[Result<Send, LiveEvent>]) -> usize {
        let mut tally = Tally::default();
        for step in steps {
            match step {
                Ok(what) => tally.sent(what),
                Err(event) => {
                    tally.told(event);
                }
            }
        }
        tally.owed.len()
    }

    #[test]
    fn every_reply_asked_for_is_owed_until_it_ends() {
        let sentence = || [Ok(Send::SpeechStart), Ok(Send::SpeechEnd)];
        let with = |rest: Vec<Result<Send, LiveEvent>>| owed(&sentence().into_iter().chain(rest).collect::<Vec<_>>());
        let sound = || Err(LiveEvent::Audio(vec![0; 2]));
        assert_eq!(
            owed(&[Ok(Send::SpeechStart)]),
            0,
            "a sentence being said asked for none yet"
        );
        assert_eq!(with(vec![]), 1);
        assert_eq!(with(vec![Err(TurnDone)]), 0);
        assert_eq!(
            with(vec![Ok(respond())]),
            1,
            "the spoken one is asked for as the first ends"
        );
        assert_eq!(with(vec![Ok(respond()), Err(TurnDone)]), 1);
        assert_eq!(with(vec![Ok(respond()), Err(TurnDone), Err(TurnDone)]), 0);
        assert_eq!(with(vec![Err(TurnDone), Ok(respond())]), 1);
        assert_eq!(
            with(vec![Ok(Send::Say("s".into()))]),
            1,
            "nothing is read out over a reply"
        );
        assert_eq!(owed(&[Ok(Send::Say("s".into()))]), 1);
        // Spoken over: no spoken reply follows.
        assert_eq!(with(vec![Ok(respond()), Ok(Send::SpeechStart), Err(TurnDone)]), 0);
        assert_eq!(
            with(vec![sound(), Ok(Send::Interrupt), Ok(respond()), Err(TurnDone)]),
            0
        );
        assert_eq!(
            with(vec![Ok(Send::Interrupt), Ok(respond()), Err(TurnDone)]),
            1,
            "nothing was heard of it"
        );
    }

    #[test]
    fn a_reply_without_its_cost_is_told_apart() {
        let usage = |transcription| {
            LiveEvent::Usage(Usage {
                usd: 0.01,
                input_tokens: None,
                output_tokens: None,
                transcription,
            })
        };
        let mut tally = Tally::default();
        let mut priced = |event: LiveEvent| tally.told(&event).map(|end| end.priced);
        assert_eq!(priced(TurnDone), Some(false));
        assert_eq!((priced(usage(false)), priced(TurnDone)), (None, Some(true)));
        assert_eq!(
            (priced(usage(true)), priced(TurnDone)),
            (None, Some(false)),
            "only its words were paid"
        );
    }

    #[test]
    fn a_sentence_of_which_nothing_came_back_is_told_apart() {
        let heard = || LiveEvent::Heard {
            text: "w".into(),
            one_hearing: false,
        };
        for (event, unknown) in [
            (None, true),
            (Some(LiveEvent::Said("s".into())), true),
            (Some(heard()), false),
            (Some(LiveEvent::Progress(Progress::NoSpeech)), false),
        ] {
            let mut tally = Tally::default();
            assert!(!tally.waits());
            tally.sent(&Send::SpeechEnd);
            tally.sent(&respond());
            assert!(tally.waits());
            assert!(event.is_none_or(|event| tally.told(&event).is_none()));
            assert_eq!(tally.told(&TurnDone).map(|end| end.unknown), Some(unknown));
            assert!(!tally.waits(), "only the spoken one is due");
            assert_eq!(tally.told(&TurnDone).map(|end| end.unknown), Some(false));
        }
    }

    #[test]
    fn a_connection_opened_after_the_end_is_cancelled_from_its_start() {
        let cancels = Cancels::default();
        let before = cancels.one();
        assert!(!before.is_cancelled() && !cancels.are_over());
        cancels.cancel_all();
        assert!(before.is_cancelled() && cancels.one().is_cancelled() && cancels.are_over());
    }
}
