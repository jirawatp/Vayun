//! What waits for the worker's one emitting thread. The person's own controls are taken before anything a conversation
//! says, so that nothing of a revoked conversation follows its end. Core only ever adds to it, and never waits.
use super::Opening;
use crate::native_voice::realtime::connection::Cancel;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const CONTROLS: usize = 32;
const EVENTS: usize = 64;
/// How long a conversation waits for room before it counts as cut off from the app.
const ROOM: Duration = Duration::from_secs(2);

pub(super) enum Control {
    On(Opening),
    /// The person's switch: always answered, also when nothing runs.
    Off,
    /// Something else ended the conversation: said only if one runs.
    Revoke(&'static str),
    /// A request that is not taken: it always gets its reason.
    Refuse(&'static str),
    /// One complete event of this worker's own.
    Say(String),
}

/// What a conversation reports. Its text is this app's own, never the provider's, but for a draft: the person's sentence
/// as it was written down (`draft.rs`).
pub(super) enum Out {
    State {
        connected: bool,
        spent: f64,
        reason: &'static str,
    },
    Say(String),
    Ended(&'static str),
}

pub(super) enum Note {
    Control(Control),
    Event(u64, Out),
}

#[derive(Default)]
struct Mail {
    controls: VecDeque<Control>,
    events: VecDeque<(u64, Out)>,
    closed: bool,
}

#[derive(Clone, Default)]
pub(super) struct Mailbox(Arc<(Mutex<Mail>, Condvar)>);

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, Mail> {
        self.0 .0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Never waits: false when the worker is gone or does not keep up.
    pub(super) fn control(&self, control: Control) -> bool {
        let mut mail = self.lock();
        if mail.closed || mail.controls.len() >= CONTROLS {
            return false;
        }
        mail.controls.push_back(control);
        self.0 .1.notify_all();
        true
    }

    /// Waits for room, but not past a cancellation: false when the event was not taken.
    pub(super) fn post(&self, id: u64, out: Out, cancel: &Cancel) -> bool {
        let deadline = Instant::now() + ROOM;
        let mut mail = self.lock();
        while mail.events.len() >= EVENTS && !mail.closed && !cancel.is_cancelled() && Instant::now() < deadline {
            let slice = Duration::from_millis(20);
            mail = self.0 .1.wait_timeout(mail, slice).unwrap_or_else(|e| e.into_inner()).0;
        }
        if mail.events.len() >= EVENTS || mail.closed || cancel.is_cancelled() {
            return false;
        }
        mail.events.push_back((id, out));
        self.0 .1.notify_all();
        true
    }

    /// A full queue cannot delay shutdown. Retire any buffered audio from
    /// this conversation before its terminal event. Keep a bounded queue
    /// even if controls repeatedly overtake notifications.
    pub(super) fn end(&self, id: u64, reason: &'static str) {
        let mut mail = self.lock();
        if !mail.closed {
            if mail.events.len() >= EVENTS {
                mail.events.retain(|(owner, _)| *owner != id);
                if mail.events.len() >= EVENTS {
                    mail.events.pop_front();
                }
            }
            mail.events.push_back((id, Out::Ended(reason)));
            self.0 .1.notify_all();
        }
    }

    /// The next thing to do, or None once the worker is to end.
    pub(super) fn next(&self) -> Option<Note> {
        let mut mail = self.lock();
        loop {
            if mail.closed {
                return None;
            }
            if let Some(control) = mail.controls.pop_front() {
                return Some(Note::Control(control));
            }
            if let Some((id, out)) = mail.events.pop_front() {
                self.0 .1.notify_all();
                return Some(Note::Event(id, out));
            }
            mail = self.0 .1.wait(mail).unwrap_or_else(|e| e.into_inner());
        }
    }

    pub(super) fn close(&self) {
        let mut mail = self.lock();
        mail.closed = true;
        mail.controls.clear();
        mail.events.clear();
        self.0 .1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_come_first_and_neither_queue_grows_without_bound() {
        let mailbox = Mailbox::default();
        let cancel = Cancel::default();
        assert!(mailbox.post(1, Out::Say("late".into()), &cancel));
        assert!(mailbox.control(Control::Off));
        assert!(matches!(mailbox.next(), Some(Note::Control(Control::Off))));
        assert!(matches!(mailbox.next(), Some(Note::Event(1, Out::Say(_)))));
        for _ in 0..CONTROLS {
            assert!(mailbox.control(Control::Off));
        }
        assert!(!mailbox.control(Control::Off));
        for _ in 0..EVENTS {
            assert!(mailbox.post(1, Out::Ended(""), &cancel));
        }
        for id in 2..=256 {
            mailbox.end(id, "closed");
        }
        assert_eq!(mailbox.lock().events.len(), EVENTS);
        cancel.cancel();
        assert!(
            !mailbox.post(1, Out::Ended(""), &cancel),
            "a revoked conversation does not wait"
        );
        mailbox.close();
        assert!(mailbox.next().is_none() && !mailbox.control(Control::Off));
    }
}
