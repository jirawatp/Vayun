//! Which conversation the task's notes go to. The worker that runs tasks outlives a conversation, and so does the
//! switch: one hub stays with the voice worker, and each conversation sits down in turn.
//!
//! `tell` runs on the engine's thread under the lock of the task's record. Its own lock is therefore held for a moment
//! only, and never while anything of a `TaskControl` is called.
use super::inbox::Inbox;
use super::mailbox::{Control, Mailbox};
use crate::native_agent::holds::{Holder, TaskControl, TaskNote, VoiceFeed};
use crate::native_voice::bar::Shares;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Default)]
struct Seat {
    /// The newest conversation of this switch, also after it stood up.
    id: u64,
    inbox: Option<Inbox>,
    worker: Option<TaskControl>,
}

struct Inner {
    seat: Mutex<Seat>,
    ready: Arc<AtomicBool>,
    mailbox: Mailbox,
    shares: Shares,
}

#[derive(Clone)]
pub(super) struct Hub(Arc<Inner>);

impl Hub {
    pub(super) fn new(mailbox: Mailbox, shares: Shares) -> Self {
        Self(Arc::new(Inner {
            seat: Mutex::default(),
            ready: Arc::default(),
            mailbox,
            shares,
        }))
    }

    fn seat(&self) -> MutexGuard<'_, Seat> {
        self.0.seat.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// For the worker that runs tasks. It stays the same for every conversation of this switch.
    pub(super) fn feed(&self) -> VoiceFeed {
        let hub = self.clone();
        VoiceFeed {
            send: Arc::new(move |note| hub.tell(note)),
            ready: self.0.ready.clone(),
            answers: self.0.shares.answers,
            words: self.0.shares.task,
        }
    }

    fn tell(&self, note: TaskNote) -> bool {
        let mut seat = self.seat();
        if let TaskNote::Worker(control) = note {
            if let Some(inbox) = &seat.inbox {
                inbox.worker(control.clone());
            }
            seat.worker = Some(control);
            return true;
        }
        let Some(inbox) = &seat.inbox else { return false };
        let taken = inbox.note(note);
        if !taken {
            self.0.mailbox.control(Control::Watch(seat.id));
        }
        taken
    }

    /// The newest conversation. No task waits for it before it is ready.
    pub(super) fn sit(&self, id: u64, inbox: Inbox) {
        let mut seat = self.seat();
        self.0.ready.store(false, Ordering::Release);
        (seat.id, seat.inbox) = (id, Some(inbox));
    }

    /// Gives the worker to this conversation. An earlier one that has not let go of it yet can do nothing more to it.
    pub(super) fn attach(&self, id: u64) {
        if let Some(worker) = self.worker_of(id) {
            worker.attach(self.feed());
        }
    }

    pub(super) fn set_ready(&self, id: u64, on: bool) {
        let seat = self.seat();
        if seat.id == id {
            self.0.ready.store(on, Ordering::Release);
        }
    }

    pub(super) fn stand_up(&self, id: u64) {
        let worker = {
            let mut seat = self.seat();
            if seat.id != id {
                return;
            }
            self.0.ready.store(false, Ordering::Release);
            seat.inbox = None;
            seat.worker.clone()
        };
        // One that came as the conversation left: its task would wait for nobody.
        if let Some(worker) = worker {
            worker.let_go(true);
        }
    }

    /// No word, picture or answer of the task passes from now on.
    pub(super) fn mute(&self) {
        let worker = self.seat().worker.clone();
        if let Some(worker) = worker {
            worker.mute();
        }
    }

    /// For a conversation that cannot do it itself any more. It answers for no task from now on, also if it goes on
    /// again. `waits`: a request it sent may still begin, and a "stop" said to that is lost. So the hub stays with the
    /// worker, and whatever begins waits for the person.
    pub(super) fn let_go(&self, id: u64, waits: bool) {
        let worker = {
            let mut seat = self.seat();
            if seat.id != id {
                return;
            }
            seat.inbox = None;
            seat.worker.clone()
        };
        let Some(worker) = worker else { return };
        worker.let_go(false);
        if waits {
            worker.attach(self.feed());
        }
    }

    pub(super) fn pause(&self, id: u64) {
        if let Some(worker) = self.worker_of(id) {
            worker.pause(Holder::Voice);
        }
    }

    /// The switch itself is gone, and with it the feed: the two hold each other.
    pub(super) fn close(&self) {
        let worker = self.seat().worker.take();
        if let Some(worker) = worker {
            worker.let_go(true);
        }
    }

    fn worker_of(&self, id: u64) -> Option<TaskControl> {
        let seat = self.seat();
        seat.worker.clone().filter(|_| seat.id == id)
    }
}

/// What a conversation's thread shows of itself to the one that watches it.
#[derive(Default)]
pub(super) struct Pulse {
    beat: AtomicU64,
    /// A request it sent may still begin.
    waits: AtomicBool,
    left: AtomicBool,
}

impl Pulse {
    pub(super) fn go_on(&self) {
        self.beat.fetch_add(1, Ordering::AcqRel);
    }

    pub(super) fn beat(&self) -> u64 {
        self.beat.load(Ordering::Acquire)
    }

    pub(super) fn set_waits(&self, on: bool) {
        self.waits.store(on, Ordering::Release);
    }

    pub(super) fn waits(&self) -> bool {
        self.waits.load(Ordering::Acquire)
    }

    /// It let go of the task, whatever became of its thread.
    pub(super) fn leave(&self) {
        self.left.store(true, Ordering::Release);
    }

    pub(super) fn has_left(&self) -> bool {
        self.left.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::super::inbox::Input;
    use super::super::mailbox::Note;
    use super::*;
    use crate::native_agent::holds::Fixture;
    use std::time::Duration;

    const ALL: Shares = Shares {
        answers: true,
        task: true,
        idle: true,
        early: false,
    };

    fn next(inbox: &Inbox) -> Input {
        inbox.next(Duration::ZERO)
    }

    fn worker(inbox: &Inbox) -> TaskControl {
        let Input::Worker(control) = next(inbox) else {
            panic!("no worker")
        };
        control
    }

    #[test]
    fn each_conversation_gets_the_worker_and_no_older_one_keeps_it() {
        let (hub, (control, task)) = (Hub::new(Mailbox::default(), ALL), Fixture::new());
        control.attach(hub.feed());
        task.begin("t1", "open the notes", true, true);
        assert!(task.free(), "nobody listens yet");

        let first = Inbox::default();
        hub.sit(1, first.clone());
        hub.attach(1);
        let old = worker(&first);
        hub.set_ready(1, true);
        assert!(old.soft_hold());

        let second = Inbox::default();
        hub.sit(2, second.clone());
        hub.set_ready(1, true);
        task.end();
        task.begin("t2", "close them", true, true);
        assert!(task.free(), "the older one may not say that the newer one is ready");
        assert!(old.soft_hold());
        hub.attach(1);
        assert!(matches!(next(&second), Input::Nothing), "only for the one that sits");
        hub.attach(2);
        let new = worker(&second);
        assert!(!old.release_soft_hold(), "the hold is for the person's button now");
        assert!(new.running() && !task.free());
        task.resume();
        assert!(task.free());
    }

    #[test]
    fn a_note_that_does_not_fit_has_the_conversation_watched() {
        let mailbox = Mailbox::default();
        let (hub, inbox) = (Hub::new(mailbox.clone(), ALL), Inbox::default());
        let resumed = || TaskNote::Resumed { task: "t".into() };
        assert!(!hub.tell(resumed()), "nobody sits");
        assert!(matches!(mailbox.next(Some(Duration::ZERO)), Some(Note::Nothing)));
        hub.sit(7, inbox.clone());
        while hub.tell(resumed()) {}
        assert!(matches!(mailbox.next(None), Some(Note::Control(Control::Watch(7)))));
        assert!(matches!(next(&inbox), Input::LostNote));
        hub.stand_up(7);
        assert!(!hub.tell(resumed()));
    }

    #[test]
    fn a_worker_that_came_as_the_conversation_left_waits_for_nobody() {
        let (hub, (control, task)) = (Hub::new(Mailbox::default(), ALL), Fixture::new());
        hub.sit(1, Inbox::default());
        hub.set_ready(1, true);
        control.attach(hub.feed());
        task.begin("t1", "", true, true);
        hub.stand_up(2);
        assert!(!task.free(), "said by another one");
        hub.stand_up(1);
        assert!(task.free());
    }

    #[test]
    fn a_request_of_a_conversation_that_broke_waits_until_its_time_is_over() {
        for waits in [true, false] {
            let (hub, (control, task)) = (Hub::new(Mailbox::default(), ALL), Fixture::new());
            let inbox = Inbox::default();
            hub.sit(1, inbox.clone());
            hub.set_ready(1, true);
            control.attach(hub.feed());
            let own = worker(&inbox);
            hub.let_go(2, waits);
            hub.let_go(1, waits);
            task.begin("t1", "", true, true);
            assert_eq!(!task.free(), waits);
            assert!(!own.open_gate());
            assert!(matches!(next(&inbox), Input::Nothing), "it is asked nothing");
            assert_eq!(task.gate_over(), waits);
            task.end();
            hub.stand_up(1);
            task.begin("t2", "", true, true);
            assert!(task.free(), "nobody is waited for any more");
        }
    }

    #[test]
    fn a_closed_hub_leaves_no_hold_and_no_feed() {
        let (hub, (control, task)) = (Hub::new(Mailbox::default(), ALL), Fixture::new());
        control.attach(hub.feed());
        let inner = Arc::downgrade(&hub.0);
        hub.close();
        drop(hub);
        assert!(inner.upgrade().is_none(), "the task kept it alive");
        task.begin("t1", "", true, true);
        assert!(task.free());
    }
}
