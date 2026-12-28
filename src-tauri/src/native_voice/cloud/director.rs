//! The voice worker's own thread: the only one that emits, and the one that watches the conversations. It never waits
//! for one, so an end is told at once, and a conversation that hangs keeps no task held for nobody.
use super::hub::{Hub, Pulse};
use super::inbox::{Control as Order, Inbox, News};
use super::mailbox::{Control, Mailbox, Note, Out};
use super::talk::{converse, Asked, Line, Studio};
use super::wire::Cancels;
use super::{state, BUSY, CONVERSATIONS, CUT_OFF};
use crate::native_voice::desk::START_WAIT;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use vayun_voice_session::{strings, LiveEvent};

/// A conversation that is over lets go of the task well before this. So does one that lost something go on.
const GRACE: Duration = Duration::from_secs(2);
/// How often one is looked at meanwhile.
const LOOK: Duration = Duration::from_millis(100);

/// The conversations of this app, whichever worker they belong to. An old one can still be winding down while the
/// switch is turned off and on again.
#[derive(Default)]
pub(super) struct Rooms {
    running: AtomicUsize,
    newest: AtomicU64,
    /// Connections whose cost is not all booked yet. One can outlive its conversation while the system keeps it.
    unpaid: AtomicUsize,
}

impl Rooms {
    fn enter(self: &Arc<Self>) -> Option<Room> {
        let free = |n| (n < CONVERSATIONS).then_some(n + 1);
        self.running
            .try_update(Ordering::AcqRel, Ordering::Acquire, free)
            .ok()?;
        Some(Room(self.clone()))
    }

    pub(super) fn is_newest(&self, id: u64) -> bool {
        self.newest.load(Ordering::Acquire) == id
    }

    /// Held by a connection from before it opens until its last charge.
    pub(super) fn bill(self: &Arc<Self>) -> Bill {
        self.unpaid.fetch_add(1, Ordering::AcqRel);
        Bill(self.clone())
    }

    /// Nothing that was spent is still to be booked. A conversation's own connections are counted while it runs.
    pub(super) fn settled(&self) -> bool {
        self.running.load(Ordering::Acquire) == 0 && self.unpaid.load(Ordering::Acquire) == 0
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.running.load(Ordering::Acquire)
    }
}

pub(super) struct Bill(Arc<Rooms>);

impl Drop for Bill {
    fn drop(&mut self) {
        self.0.unpaid.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Room(Arc<Rooms>);

impl Drop for Room {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What a conversation is started with.
pub(super) struct Opening {
    pub(super) line: Line,
    pub(super) asked: Asked,
}

impl Opening {
    /// The newest conversation from now on. An older one stops waiting for anything.
    pub(super) fn new(mailbox: &Mailbox, hub: &Hub, rooms: &Arc<Rooms>, asked: Asked) -> Self {
        let line = Line {
            id: rooms.newest.fetch_add(1, Ordering::AcqRel) + 1,
            inbox: Inbox::default(),
            cancels: Cancels::default(),
            mailbox: mailbox.clone(),
            hub: hub.clone(),
            pulse: Arc::<Pulse>::default(),
            rooms: rooms.clone(),
        };
        hub.sit(line.id, line.inbox.clone());
        Self { line, asked }
    }
}

/// Nothing of a conversation is left.
fn finish(studio: &impl Studio, line: &Line) {
    pay(studio, line);
    line.hub.stand_up(line.id);
    line.pulse.leave();
}

/// Nobody reads any more what its connections say. What they said last is paid for here.
fn pay(studio: &impl Studio, line: &Line) {
    line.cancels.cancel_all();
    for news in line.inbox.close() {
        if let News::Event(LiveEvent::Usage(usage)) = news {
            studio.charge(usage.usd);
        }
    }
}

/// The conversation the page was told of.
struct Current {
    line: Line,
    spent: f64,
    /// It missed something: how far it was then, and when it must have gone on.
    watched: Option<(u64, Instant)>,
}

pub(super) struct Director<S, E> {
    studio: Arc<S>,
    mailbox: Mailbox,
    hub: Hub,
    emit: E,
    current: Option<Current>,
    /// Off for the page, but not done yet, each since its end.
    leaving: Vec<(Line, Instant)>,
}

impl<S: Studio, E: Fn(String)> Director<S, E> {
    pub(super) fn new(studio: Arc<S>, mailbox: Mailbox, hub: Hub, emit: E) -> Self {
        Self {
            studio,
            mailbox,
            hub,
            emit,
            current: None,
            leaving: Vec::new(),
        }
    }

    /// Until the worker is dropped.
    pub(super) fn run(&mut self) {
        loop {
            let watches = !self.leaving.is_empty() || self.current.as_ref().is_some_and(|c| c.watched.is_some());
            let Some(note) = self.mailbox.next(watches.then_some(LOOK)) else {
                return;
            };
            self.take(note);
            self.look();
        }
    }

    /// The worker is gone. Its conversations still have to let go of the task and to pay. `tells`: the page hears of it
    /// from here, and not from the exit.
    pub(super) fn linger(&mut self, tells: bool) {
        if let Some(current) = &self.current {
            current.line.inbox.control(Order::Closed(CUT_OFF));
            let spent = self.part();
            if tells {
                self.tell(false, spent, CUT_OFF);
            }
        }
        while !self.leaving.is_empty() {
            thread::sleep(LOOK);
            self.look();
        }
    }

    /// Whatever became of them, no task is held for this worker any more.
    pub(super) fn close(&self) {
        self.hub.close();
    }

    fn tell(&self, on: bool, spent: f64, reason: &str) {
        (self.emit)(state(self.studio.provider(), on, false, spent, reason));
    }

    /// Nothing the conversation says reaches the page from now on. Returns what it spent.
    fn part(&mut self) -> f64 {
        let Some(Current { line, spent, .. }) = self.current.take() else {
            return 0.0;
        };
        line.cancels.cancel_all();
        self.leaving.push((line, Instant::now()));
        spent
    }

    fn take(&mut self, note: Note) {
        match note {
            Note::Control(Control::On(opening)) => self.open(opening),
            Note::Control(Control::Off) => {
                let spent = self.part();
                self.tell(false, spent, "");
            }
            Note::Control(Control::Revoke(reason)) => {
                if self.current.is_some() {
                    let spent = self.part();
                    self.tell(false, spent, reason);
                }
            }
            Note::Control(Control::Refuse(reason)) => {
                self.part();
                self.tell(false, 0.0, reason);
            }
            Note::Control(Control::Watch(id)) => {
                if let Some(current) = self.current.as_mut().filter(|c| c.line.id == id && c.watched.is_none()) {
                    current.watched = Some((current.line.pulse.beat(), Instant::now() + GRACE));
                }
            }
            Note::Event(id, out) => self.pass_on(id, out),
            Note::Nothing => {}
        }
    }

    fn pass_on(&mut self, id: u64, out: Out) {
        let Some(current) = self.current.as_mut().filter(|current| current.line.id == id) else {
            return; // of a conversation that is over
        };
        match out {
            Out::State { on, spent, line } => {
                current.spent = spent;
                if !on {
                    self.part();
                }
                (self.emit)(line);
            }
            Out::Audio(line) | Out::Cut(line) | Out::Say(line) => (self.emit)(line),
            Out::Ended(reason) => {
                let spent = self.part();
                self.tell(false, spent, reason);
            }
        }
    }

    fn open(&mut self, Opening { line, asked }: Opening) {
        if self.current.is_some() {
            let spent = self.part();
            self.tell(false, spent, "");
        }
        self.current = Some(Current {
            line: line.clone(),
            spent: 0.0,
            watched: None,
        });
        if line.inbox.is_over() {
            // Its queued Off or Revoke has the last word. A revoked request never starts anything.
            return finish(&*self.studio, &line);
        }
        self.tell(true, 0.0, strings::LOADING_SPEECH);
        if !self.begin(&line, asked) {
            finish(&*self.studio, &line);
            self.current = None;
            self.tell(false, 0.0, BUSY);
        }
    }

    /// Starts the conversation on a thread of its own, or false when it cannot.
    fn begin(&self, line: &Line, asked: Asked) -> bool {
        let Some(room) = line.rooms.enter() else { return false };
        let (studio, line) = (self.studio.clone(), line.clone());
        let conversation = move || {
            let _room = room;
            let talk = std::panic::AssertUnwindSafe(|| converse(&studio, &line, &asked));
            let talked = std::panic::catch_unwind(talk);
            // It may have held the task for a sentence. Nobody is left to end that but the person.
            let waits = talked.is_err() && line.pulse.waits();
            if talked.is_err() {
                line.hub.let_go(line.id, waits);
            }
            if waits {
                pay(&*studio, &line); // the rest once the time for its request is over
            } else {
                finish(&*studio, &line);
            }
            line.mailbox.end(line.id, talked.unwrap_or(CUT_OFF));
        };
        thread::Builder::new()
            .name("vayun-cloud-talk".into())
            .spawn(conversation)
            .is_ok()
    }

    /// Ends what does not end by itself.
    fn look(&mut self) {
        let now = Instant::now();
        if let Some(current) = &mut self.current {
            if let Some((beat, _)) = current.watched.take_if(|(_, until)| now >= *until) {
                if current.line.pulse.beat() == beat {
                    // The task it no longer hears for waits for the person.
                    self.hub.pause(current.line.id);
                    self.hub.let_go(current.line.id, current.line.pulse.waits());
                    let spent = self.part();
                    self.tell(false, spent, CUT_OFF);
                }
            }
        }
        let studio = &*self.studio;
        self.leaving.retain(|(line, since)| {
            if line.pulse.has_left() {
                return false;
            }
            let most = if line.pulse.waits() { START_WAIT + GRACE } else { GRACE };
            let goes_on = now.saturating_duration_since(*since) < most;
            if !goes_on {
                line.hub.let_go(line.id, false);
                finish(studio, line);
            }
            goes_on
        });
    }
}
