//! What waits for the worker's one emitting thread. The person's own controls are taken before anything a conversation
//! says, so that nothing of a revoked conversation follows its end. Everybody only adds to it, and never waits.
use super::Opening;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const CONTROLS: usize = 32;
/// Some seconds of a reply next to all it is told of. A page that is this far behind is gone.
const EVENTS: usize = 256;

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
    /// This conversation missed something. It may hang.
    Watch(u64),
}

/// What a conversation reports, each a whole line for the page.
#[derive(Debug, PartialEq)]
pub(super) enum Out {
    /// `live_voice`. After one with `on` false nothing of the conversation counts any more.
    State {
        on: bool,
        spent: f64,
        line: String,
    },
    /// Sound to play. A cut takes back what still waits here.
    Audio(String),
    Cut(String),
    Say(String),
    /// It ended without a word of its own.
    Ended(&'static str),
}

pub(super) enum Note {
    Control(Control),
    Event(u64, Out),
    /// Nothing came in time.
    Nothing,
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

    /// False when the worker is gone or does not keep up.
    pub(super) fn control(&self, control: Control) -> bool {
        let mut mail = self.lock();
        if mail.closed || mail.controls.len() >= CONTROLS {
            return false;
        }
        mail.controls.push_back(control);
        self.0 .1.notify_all();
        true
    }

    /// False when it was not taken: the page does not keep up, or the worker is gone.
    pub(super) fn post(&self, id: u64, out: Out) -> bool {
        let mut mail = self.lock();
        if matches!(out, Out::Cut(_)) {
            mail.events
                .retain(|(owner, out)| *owner != id || !matches!(out, Out::Audio(_)));
        }
        if mail.closed || mail.events.len() >= EVENTS {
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

    /// The next thing to do, waiting at most this long if a time is given, or None once the worker is to end.
    pub(super) fn next(&self, wait: Option<Duration>) -> Option<Note> {
        let until = wait.map(|wait| Instant::now() + wait);
        let mut mail = self.lock();
        loop {
            if mail.closed {
                return None;
            }
            if let Some(control) = mail.controls.pop_front() {
                return Some(Note::Control(control));
            }
            if let Some((id, out)) = mail.events.pop_front() {
                return Some(Note::Event(id, out));
            }
            let Some(until) = until else {
                mail = self.0 .1.wait(mail).unwrap_or_else(|e| e.into_inner());
                continue;
            };
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Some(Note::Nothing);
            }
            mail = self.0 .1.wait_timeout(mail, left).unwrap_or_else(|e| e.into_inner()).0;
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

    fn say(text: &str) -> Out {
        Out::Say(text.into())
    }

    #[test]
    fn controls_come_first_and_neither_queue_grows_without_bound() {
        let mailbox = Mailbox::default();
        assert!(mailbox.post(1, say("late")));
        assert!(mailbox.control(Control::Off));
        assert!(matches!(mailbox.next(None), Some(Note::Control(Control::Off))));
        assert!(matches!(mailbox.next(None), Some(Note::Event(1, Out::Say(_)))));
        assert!(matches!(mailbox.next(Some(Duration::ZERO)), Some(Note::Nothing)));
        for _ in 0..CONTROLS {
            assert!(mailbox.control(Control::Off));
        }
        assert!(!mailbox.control(Control::Off));
        for _ in 0..EVENTS {
            assert!(mailbox.post(1, say("")));
        }
        assert!(!mailbox.post(1, say("")), "it never waits for the page");
        for id in 2..=256 {
            mailbox.end(id, "closed");
        }
        assert_eq!(mailbox.lock().events.len(), EVENTS);
        mailbox.close();
        assert!(mailbox.next(None).is_none() && !mailbox.control(Control::Off) && !mailbox.post(1, say("")));
    }

    #[test]
    fn a_cut_takes_back_the_sound_of_its_own_conversation_that_still_waits() {
        let mailbox = Mailbox::default();
        let audio = |text: &str| Out::Audio(text.into());
        for (id, out) in [
            (1, audio("old")),
            (1, say("note")),
            (2, audio("other")),
            (1, audio("old")),
        ] {
            assert!(mailbox.post(id, out));
        }
        assert!(mailbox.post(1, Out::Cut("cut".into())) && mailbox.post(1, audio("new")));
        let mut left = Vec::new();
        while let Some(Note::Event(id, out)) = mailbox.next(Some(Duration::ZERO)) {
            left.push((id, out));
        }
        assert_eq!(
            left,
            [
                (1, say("note")),
                (2, audio("other")),
                (1, Out::Cut("cut".into())),
                (1, audio("new"))
            ]
        );
    }

    #[test]
    fn a_cut_finds_room_among_the_sound_it_takes_back() {
        let mailbox = Mailbox::default();
        for _ in 0..EVENTS {
            assert!(mailbox.post(1, Out::Audio(String::new())));
        }
        assert!(mailbox.post(1, Out::Cut(String::new())));
        assert_eq!(mailbox.lock().events.len(), 1);
    }
}
