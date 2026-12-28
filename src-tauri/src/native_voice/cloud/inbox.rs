//! What waits for a conversation's one thread. Everybody else only adds to it, and nobody but a connection's own thread
//! ever waits for room. The person's controls come first, then the task's news, then what the microphone heard.
//!
//! What does not fit is never dropped in silence: the conversation learns that it missed something, and holds the task.
use crate::native_agent::holds::{TaskControl, TaskNote};
use crate::native_voice::realtime::connection::Cancel;
use crate::native_voice::Frame;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use vayun_voice_session::{ConnId, LiveEvent, Unreached};

const CONTROLS: usize = 32;
const NOTES: usize = 64;
/// Three seconds of the microphone.
const FRAMES: usize = 150;
const EVENTS: usize = 256;
/// Frames taken in a row while a connection waits, so that a loud room cannot starve the replies.
const FRAMES_FIRST: u32 = 8;
/// How long a connection's thread sleeps before it asks again whether it was given up.
const SLICE: Duration = Duration::from_millis(10);

impl Control {
    /// The conversation is over with it. It is never refused.
    fn ends(&self) -> bool {
        matches!(self, Self::Off(_) | Self::Closed(_))
    }
}

/// What the page did not pass on to the task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// A spoken yes or no to the question of this id.
    Answer(String),
    /// The oldest spoken change of this task.
    Steer(String),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Control {
    /// The person's switch. The code is for the log.
    Off(&'static str),
    /// Something else ended the conversation. The text is for the person.
    Closed(&'static str),
    /// The microphone or speaker failed. The text is for the person.
    Device(String),
    Sound(bool),
    CancelQueue,
    Refused(Refused),
}

/// What one connection tells.
#[derive(Debug, PartialEq)]
pub(super) enum News {
    Up,
    /// It did not open. The text is for the person.
    Unreached(Unreached, &'static str),
    Event(LiveEvent),
    /// It broke, or could not send something.
    Lost,
}

/// No Debug: it holds what a person said. One is on the stack at a time, so a frame needs no box of its own.
#[allow(clippy::large_enum_variant)]
pub(super) enum Input {
    Control(Control),
    /// The worker that runs tasks from now on.
    Worker(TaskControl),
    /// News of the task did not fit, so voice no longer knows the task.
    LostNote,
    Note(TaskNote),
    /// Three seconds of sound waited: it is gone, and what follows is a new beginning.
    LostSound,
    Frame(Frame),
    Wire(ConnId, News),
    Picture(u32, Option<Vec<u8>>),
    /// Nothing came in time.
    Nothing,
    /// The conversation was given up.
    Gone,
}

#[derive(Default)]
struct Mail {
    controls: VecDeque<Control>,
    worker: Option<TaskControl>,
    notes: VecDeque<TaskNote>,
    lost_note: bool,
    frames: VecDeque<Frame>,
    /// The microphone is heard now. Before that and after it, its frames are nobody's.
    listening: bool,
    lost_sound: bool,
    in_a_row: u32,
    wires: VecDeque<(ConnId, News)>,
    picture: Option<(u32, Option<Vec<u8>>)>,
    closed: bool,
}

#[derive(Clone, Default)]
pub(super) struct Inbox(Arc<(Mutex<Mail>, Condvar)>);

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Mail> {
        self.0 .0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wake(&self) {
        self.0 .1.notify_all();
    }

    /// False: the conversation is gone, or takes no more.
    pub(super) fn control(&self, control: Control) -> bool {
        let mut mail = self.lock();
        let room = !mail.closed && (control.ends() || mail.controls.len() < CONTROLS);
        if room {
            mail.controls.push_back(control);
            self.wake();
        }
        room
    }

    /// It was given up, or will be with the next control.
    pub(super) fn is_over(&self) -> bool {
        let mail = self.lock();
        mail.closed || mail.controls.iter().any(Control::ends)
    }

    /// The microphone counts now.
    pub(super) fn listens(&self) -> bool {
        self.lock().listening
    }

    /// The newest worker counts. It always fits.
    pub(super) fn worker(&self, control: TaskControl) {
        self.lock().worker = Some(control);
        self.wake();
    }

    /// False: it is full or gone. A full one says so to the conversation too.
    pub(super) fn note(&self, note: TaskNote) -> bool {
        let mut mail = self.lock();
        if mail.closed || mail.lost_note {
            return false;
        }
        let room = mail.notes.len() < NOTES;
        if room {
            mail.notes.push_back(note);
        } else {
            mail.lost_note = true;
        }
        self.wake();
        room
    }

    /// From now on the microphone counts, or no longer.
    pub(super) fn listen(&self, on: bool) {
        let mut mail = self.lock();
        mail.listening = on;
        mail.frames.clear();
        mail.lost_sound = false;
    }

    /// False: this frame did not fit, and what waited is gone with it.
    pub(super) fn frame(&self, frame: Frame) -> bool {
        let mut mail = self.lock();
        if mail.closed || !mail.listening || mail.lost_sound {
            return true;
        }
        let room = mail.frames.len() < FRAMES;
        if room {
            mail.frames.push_back(frame);
        } else {
            mail.frames.clear();
            mail.lost_sound = true;
        }
        self.wake();
        room
    }

    /// Waits for room, but not once the connection was given up. What was not taken comes back.
    pub(super) fn wire(&self, id: ConnId, news: News, cancel: &Cancel) -> Result<(), News> {
        let mut mail = self.lock();
        while mail.wires.len() >= EVENTS && !mail.closed && !cancel.is_cancelled() {
            mail = self.0 .1.wait_timeout(mail, SLICE).unwrap_or_else(|e| e.into_inner()).0;
        }
        if mail.closed || mail.wires.len() >= EVENTS {
            return Err(news);
        }
        mail.wires.push_back((id, news));
        self.wake();
        Ok(())
    }

    /// The one picture under way. A later one takes its place.
    pub(super) fn picture(&self, sentence: u32, jpeg: Option<Vec<u8>>) {
        let mut mail = self.lock();
        if !mail.closed {
            mail.picture = Some((sentence, jpeg));
            self.wake();
        }
    }

    /// The next thing to do, waiting at most this long for it.
    pub(super) fn next(&self, wait: Duration) -> Input {
        let until = Instant::now() + wait;
        let mut mail = self.lock();
        loop {
            if let Some(input) = mail.take() {
                self.wake(); // a connection may wait for this room
                return input;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Input::Nothing;
            }
            mail = self.0 .1.wait_timeout(mail, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    /// Takes nothing more. What connections said and nobody read comes back, as it may have cost something.
    pub(super) fn close(&self) -> Vec<News> {
        let mut mail = self.lock();
        let unread = std::mem::take(&mut mail.wires);
        *mail = Mail {
            closed: true,
            ..Mail::default()
        };
        self.wake();
        drop(mail);
        unread.into_iter().map(|(_, news)| news).collect()
    }
}

impl Mail {
    fn take(&mut self) -> Option<Input> {
        if self.closed {
            return Some(Input::Gone);
        }
        // Also before an end: what the conversation holds it must let go of.
        if let Some(worker) = self.worker.take() {
            return Some(Input::Worker(worker));
        }
        if let Some(control) = self.controls.pop_front() {
            return Some(Input::Control(control));
        }
        if std::mem::take(&mut self.lost_note) {
            self.notes.clear();
            return Some(Input::LostNote);
        }
        if let Some(note) = self.notes.pop_front() {
            return Some(Input::Note(note));
        }
        if std::mem::take(&mut self.lost_sound) {
            return Some(Input::LostSound);
        }
        let wire_first = self.in_a_row >= FRAMES_FIRST && !self.wires.is_empty();
        if let Some(frame) = (!wire_first).then(|| self.frames.pop_front()).flatten() {
            self.in_a_row += 1;
            return Some(Input::Frame(frame));
        }
        self.in_a_row = 0;
        if let Some((id, news)) = self.wires.pop_front() {
            return Some(Input::Wire(id, news));
        }
        self.picture
            .take()
            .map(|(sentence, jpeg)| Input::Picture(sentence, jpeg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_agent::holds::Fixture;
    use crate::native_voice::FRAME;
    use vayun_voice_session::{Limits, Output, Profile, Provider, Session};

    const NOW: Duration = Duration::ZERO;

    fn frame(n: u8) -> Frame {
        Frame([n; FRAME])
    }

    fn resumed(task: &str) -> TaskNote {
        TaskNote::Resumed { task: task.into() }
    }

    /// Only the session core makes these numbers.
    fn conn() -> ConnId {
        struct Free;
        impl vayun_voice_session::Ledger for Free {
            fn snapshot(&mut self) -> Option<(f64, f64)> {
                Some((0.0, 0.0))
            }
            fn add(&mut self, _: f64) {}
        }
        let mut session = Session::new(Limits::default(), Profile::of(Provider::OpenAi));
        let mut world = vayun_voice_session::World {
            now: 0.0,
            hands: &mut crate::native_voice::desk::Desk::empty(),
            ledger: &mut Free,
            text: &crate::native_voice::text::Checks { drafts: false },
        };
        let start = vayun_voice_session::Start {
            ear: vayun_voice_session::EarState::Ready,
            sound: true,
            answers: false,
            language: None,
        };
        session.turn_on(&mut world, start);
        let opened = session.drain().into_iter().find_map(|output| match output {
            Output::Connect(opening) => Some(opening.id),
            _ => None,
        });
        opened.unwrap()
    }

    fn kind(input: Input) -> &'static str {
        match input {
            Input::Control(_) => "control",
            Input::Worker(_) => "worker",
            Input::LostNote => "lost note",
            Input::Note(_) => "note",
            Input::LostSound => "lost sound",
            Input::Frame(_) => "frame",
            Input::Wire(..) => "wire",
            Input::Picture(..) => "picture",
            Input::Nothing => "nothing",
            Input::Gone => "gone",
        }
    }

    fn all(inbox: &Inbox) -> Vec<&'static str> {
        std::iter::from_fn(|| Some(kind(inbox.next(NOW))).filter(|kind| *kind != "nothing" && *kind != "gone"))
            .collect()
    }

    #[test]
    fn a_person_comes_before_the_task_the_microphone_and_the_model() {
        let (inbox, id, cancel) = (Inbox::default(), conn(), Cancel::default());
        inbox.listen(true);
        inbox.picture(1, None);
        inbox.wire(id, News::Up, &cancel).unwrap();
        assert!(inbox.frame(frame(1)) && inbox.note(resumed("t")));
        inbox.worker(Fixture::new().0);
        assert!(inbox.control(Control::Off("switch")));
        assert_eq!(all(&inbox), ["worker", "control", "note", "frame", "wire", "picture"]);
    }

    #[test]
    fn a_loud_room_does_not_starve_the_replies() {
        let (inbox, id, cancel) = (Inbox::default(), conn(), Cancel::default());
        inbox.listen(true);
        for _ in 0..20 {
            assert!(inbox.frame(frame(1)));
        }
        for _ in 0..2 {
            inbox.wire(id, News::Event(LiveEvent::TurnDone), &cancel).unwrap();
        }
        let order = all(&inbox);
        let wires: Vec<usize> = (0..order.len()).filter(|&i| order[i] == "wire").collect();
        assert_eq!(wires, [8, 17]);
    }

    #[test]
    fn three_seconds_unread_lose_the_sound_but_never_in_silence() {
        let inbox = Inbox::default();
        assert!(inbox.frame(frame(1)), "nobody listens yet, so nothing is missed");
        inbox.listen(true);
        for _ in 0..FRAMES {
            assert!(inbox.frame(frame(2)));
        }
        assert!(!inbox.frame(frame(3)), "one too many");
        assert!(inbox.frame(frame(4)), "told once");
        assert_eq!(all(&inbox), ["lost sound"], "no piece of the old or the new sound");
        assert!(inbox.frame(frame(5)));
        assert_eq!(all(&inbox), ["frame"]);
    }

    #[test]
    fn a_missed_note_is_told_before_any_later_news() {
        let inbox = Inbox::default();
        for _ in 0..NOTES {
            assert!(inbox.note(resumed("t")));
        }
        assert!(!inbox.note(resumed("t")) && !inbox.note(resumed("t")));
        inbox.worker(Fixture::new().0);
        assert_eq!(all(&inbox), ["worker", "lost note"], "a worker always fits");
    }

    #[test]
    fn a_connection_waits_for_room_until_it_is_given_up() {
        let (inbox, id, cancel) = (Inbox::default(), conn(), Cancel::default());
        for _ in 0..EVENTS {
            inbox.wire(id, News::Up, &cancel).unwrap();
        }
        let waits = std::thread::spawn({
            let (inbox, cancel) = (inbox.clone(), cancel.clone());
            move || inbox.wire(id, News::Lost, &cancel)
        });
        std::thread::sleep(Duration::from_millis(50));
        assert!(!waits.is_finished());
        assert_eq!(kind(inbox.next(NOW)), "wire");
        assert_eq!(waits.join().unwrap(), Ok(()));
        cancel.cancel();
        assert_eq!(
            inbox.wire(id, News::Lost, &cancel),
            Err(News::Lost),
            "not lost, it comes back"
        );
    }

    #[test]
    fn an_end_always_fits() {
        let inbox = Inbox::default();
        for _ in 0..CONTROLS {
            assert!(inbox.control(Control::CancelQueue));
        }
        assert!(!inbox.control(Control::CancelQueue) && !inbox.is_over());
        assert!(inbox.control(Control::Closed("private")) && inbox.is_over());
    }

    #[test]
    fn a_closed_inbox_gives_back_what_nobody_read() {
        let (inbox, id, cancel) = (Inbox::default(), conn(), Cancel::default());
        inbox.wire(id, News::Event(LiveEvent::TurnDone), &cancel).unwrap();
        assert!(inbox.control(Control::Sound(false)));
        assert_eq!(inbox.close(), [News::Event(LiveEvent::TurnDone)]);
        assert_eq!(kind(inbox.next(Duration::from_secs(60))), "gone");
        assert!(!inbox.control(Control::Off("switch")) && !inbox.note(resumed("t")));
        assert_eq!(inbox.wire(id, News::Up, &cancel), Err(News::Up));
        assert!(inbox.close().is_empty());
    }
}
