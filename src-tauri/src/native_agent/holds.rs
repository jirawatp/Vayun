//! Who holds the running task and who may let it go, whoever asks: the
//! buttons, the person's hands or a voice worker on another thread. The rules
//! are those of arbiter.py. The session thread alone changes the task. This
//! record tells it at once, also while it waits for a model or the desktop.
use super::Message;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

mod voice;
#[cfg(test)]
#[allow(unused_imports)] // For the tests of the voice side.
pub(crate) use voice::Fixture;
#[allow(unused_imports)] // For the voice side.
pub(crate) use voice::{Shot, TaskNote, VoiceFeed};

type Token = Arc<AtomicBool>;

/// An internal wake. It has no "dir", so no command from the page is one.
pub(super) const WAKE: &str = "task_control";
/// How long a spoken change waits for the overlay to send it on.
const STEER_WAIT: Duration = Duration::from_secs(3);
/// Controls that may wait for the session thread. More of them is a fault.
const QUEUE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    /// The person is speaking. No new step, but the one under way finishes.
    VoiceSoft,
    /// A pause asked for aloud.
    Voice,
    /// The pause button, or a question the person must look at again.
    Button,
    /// The person's mouse or keyboard.
    Hands,
}

impl Holder {
    fn voice(self) -> bool {
        matches!(self, Self::VoiceSoft | Self::Voice)
    }

    // Only voice's holds give way. The hold while the person speaks yields to
    // any other pause, a spoken pause to the hands and the button.
    fn yields_to(self, next: Self) -> bool {
        match self {
            Self::VoiceSoft => next != Self::VoiceSoft,
            Self::Voice => !next.voice(),
            Self::Button | Self::Hands => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Release {
    /// The Resume button is how the person hands the desktop back.
    Button,
    /// "Continue" from a sentence begun at this moment. It clears what voice
    /// holds and a touch that paused the task earlier, never one made since.
    Sentence(Instant),
}

/// What the open question is about, never its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuestionKind {
    /// Send the task, text or an earlier turn to a model.
    Share,
    /// Read a window.
    Read,
    /// Send a click or keys.
    Input,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Question {
    pub(crate) id: String,
    pub(crate) kind: QuestionKind,
    /// Only when the person lets voice see the screen, and every app is shared.
    pub(crate) text: Option<String>,
}

#[derive(Clone, Copy)]
struct Hold {
    by: Holder,
    since: Instant,
}

#[derive(Default)]
struct Arbiter {
    running: bool,
    stopped: bool,
    /// Voice has not said yet whether the task that just began may go on.
    gated: bool,
    hold: Option<Hold>,
    /// Counts full holds and stops, as arbiter.py does. A hold that ended
    /// before the session looked has still cut the work begun before it.
    epoch: u64,
}

impl Arbiter {
    fn begin(&mut self) {
        (self.running, self.stopped, self.gated, self.hold) = (true, false, false, None);
    }

    fn free(&self) -> bool {
        self.hold.is_none() && !self.stopped && !self.gated
    }

    fn stop(&mut self) -> bool {
        self.stopped = true;
        self.epoch += 1;
        true
    }

    fn pause(&mut self, by: Holder, asking: bool, now: Instant) -> bool {
        // The person's input while a question is open answers it.
        if !self.running || self.stopped || (by == Holder::Hands && asking) {
            return false;
        }
        if self.hold.is_some_and(|hold| !hold.by.yields_to(by)) {
            return false;
        }
        self.hold = Some(Hold { by, since: now });
        if by != Holder::VoiceSoft {
            self.epoch += 1;
        }
        true
    }

    fn resume(&mut self, by: Release) -> bool {
        let Some(hold) = self.hold.filter(|_| self.running && !self.stopped) else {
            return false;
        };
        let allowed = match by {
            Release::Button => true,
            Release::Sentence(began) => hold.by.voice() || (hold.by == Holder::Hands && hold.since < began),
        };
        if allowed {
            self.hold = None;
        }
        allowed
    }

    fn let_go_of_speaking(&mut self) -> bool {
        let speaking = !self.stopped && self.hold.is_some_and(|hold| hold.by == Holder::VoiceSoft);
        if speaking {
            self.hold = None;
        }
        speaking
    }
}

struct Asked {
    id: String,
    kind: QuestionKind,
    // None in Private mode and for a task bound to one app.
    text: Option<String>,
}

#[derive(Default)]
struct State {
    arbiter: Arbiter,
    task: Option<String>,
    asked: Option<Asked>,
    /// Voice may answer the question on screen (the person's switch).
    answers: bool,
    /// Voice may be told the words of a question (the person's switch).
    words: bool,
    /// A notice must be read before anything resumes. Voice cannot read it.
    review: bool,
    /// The stop takes the task back: voice began it on half a sentence.
    withdrawn: bool,
    requests: VecDeque<Request>,
    line: voice::Line,
}

impl State {
    // Nothing of the task before stays, only the conversation.
    fn turn_to(&mut self, task: Option<&str>) {
        self.drop_question();
        self.arbiter = Arbiter::default();
        self.task = task.map(str::to_owned);
        self.withdrawn = false;
        self.line.next_task();
        if task.is_some() {
            self.arbiter.begin();
        }
    }
}

/// What the session thread follows after every command.
pub(super) struct Standing {
    pub(super) holder: Option<Holder>,
    pub(super) epoch: u64,
    /// A control the session has not seen yet decides what comes next.
    pub(super) pending: bool,
}

/// One control for the session thread, sent with its own wake.
pub(super) enum Request {
    /// The task is held or stopped, or the hold of speaking is over.
    Follow { task: String },
    /// The hold counted by this number is over.
    Resume { task: String, epoch: u64 },
    /// The overlay sends it back as its own command, so its state has it.
    Steer {
        task: String,
        text: String,
        taken: mpsc::SyncSender<bool>,
    },
}

impl Request {
    /// A control never reaches the task that came after the one it was for.
    pub(super) fn task(&self) -> &str {
        match self {
            Self::Follow { task } | Self::Resume { task, .. } | Self::Steer { task, .. } => task,
        }
    }
}

/// Shared by the backend, its session and a voice worker.
#[derive(Default)]
pub(super) struct Controls {
    state: Mutex<State>,
    // The flag of the work under way. A control sets it once and issues a new
    // one. Nobody clears a flag that an earlier operation still holds.
    token: Mutex<Token>,
    mailbox: Mutex<Option<mpsc::SyncSender<Message>>>,
}

impl Controls {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn token(&self) -> MutexGuard<'_, Token> {
        self.token.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn mailbox(&self) -> MutexGuard<'_, Option<mpsc::SyncSender<Message>>> {
        self.mailbox.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn connect(&self, mailbox: mpsc::SyncSender<Message>) {
        *self.mailbox() = Some(mailbox);
    }

    /// End every wait for this worker. A voice worker that still holds a
    /// control must not keep the mailbox or the session thread alive.
    pub(super) fn close(&self) {
        self.revoke();
        self.mailbox().take();
        let mut state = self.state();
        state.arbiter.stop();
        state.requests.clear();
        let feed = state.line.close();
        drop(state);
        drop(feed);
    }

    /// Cut the work under way. Everything sent later gets a new flag.
    pub(super) fn revoke(&self) -> Token {
        let mut token = self.token();
        token.store(true, Ordering::Release);
        *token = Token::default();
        token.clone()
    }

    /// Follow the session after each command. It alone decides whether the
    /// task is paused. A finished task never answers for the next.
    pub(super) fn sync(&self, task: Option<&str>, question: Option<&str>, paused: bool, review: bool) {
        let mut state = self.state();
        if state.task.as_deref() != task {
            // Read before the old state goes: the first question is already open.
            let asked = state.asked.take_if(|asked| question == Some(asked.id.as_str()));
            state.turn_to(task);
            state.asked = asked;
        }
        if state.asked.as_ref().map(|asked| asked.id.as_str()) != question {
            state.drop_question();
        }
        // A resume the session has not seen yet is still in the queue.
        if paused && state.arbiter.hold.is_none() && state.requests.is_empty() {
            state.arbiter.pause(Holder::Button, false, Instant::now());
        }
        state.review = review;
    }

    pub(super) fn free(&self) -> bool {
        self.state().arbiter.free()
    }

    /// Whether the task was stopped here, and if so whether it was taken back.
    pub(super) fn stopped(&self, task: &str) -> Option<bool> {
        let state = self.state();
        (state.arbiter.stopped && state.task.as_deref() == Some(task)).then_some(state.withdrawn)
    }

    pub(super) fn standing(&self, task: &str) -> Standing {
        let state = self.state();
        let hold = state.arbiter.hold.filter(|_| state.task.as_deref() == Some(task));
        Standing {
            holder: hold.map(|hold| hold.by),
            epoch: state.arbiter.epoch,
            pending: !state.requests.is_empty(),
        }
    }

    /// Also when nothing holds a paused task: voice just let it go, and the
    /// session has yet to hear of it.
    pub(super) fn may_take_over(&self, by: Holder) -> bool {
        self.state().arbiter.hold.is_none_or(|hold| hold.by.yields_to(by))
    }

    /// The session pauses the task, for the person or for a notice.
    pub(super) fn hold(&self, by: Holder) -> u64 {
        let mut state = self.state();
        state.drop_question();
        state.arbiter.pause(by, false, Instant::now());
        state.arbiter.epoch
    }

    /// The person's own Resume lets go of every hold up to this one.
    pub(super) fn resume(&self) -> u64 {
        let mut state = self.state();
        if state.arbiter.resume(Release::Button) {
            state.tell_resumed();
        }
        state.arbiter.epoch
    }

    /// Open a question, unless something holds the task. In that case the
    /// session keeps the question and asks when the hold ends. One lock for
    /// both: a sentence and a question can never both start first.
    pub(super) fn ask(&self, id: &str, kind: QuestionKind, text: Option<&str>) -> bool {
        let mut state = self.state();
        if !state.arbiter.free() {
            return false;
        }
        state.drop_question();
        state.tell_asked(id, text);
        state.asked = Some(Asked {
            id: id.to_owned(),
            kind,
            text: text.map(str::to_owned),
        });
        true
    }

    /// An answer was taken. False voids a yes that fell into a hold: the
    /// person is asked again once the hold ends.
    pub(super) fn answered(&self, id: &str, allow: bool) -> bool {
        let mut state = self.state();
        let free = state.arbiter.free();
        state.asked = None;
        state.tell_answered(id, allow && free);
        free
    }

    pub(super) fn next_request(&self) -> Option<Request> {
        self.state().requests.pop_front()
    }

    // Change the record and wake the session in one order. A lost wake loses
    // no hold and no stop: the session follows this record after every command.
    fn apply(&self, cut: bool, change: impl FnOnce(&mut State, String) -> Option<Request>) -> bool {
        let mailbox = self.mailbox();
        let Some(tx) = mailbox.as_ref() else { return false };
        let mut state = self.state();
        let Some(task) = state.task.clone() else { return false };
        let Some(request) = change(&mut state, task) else {
            return false;
        };
        let cancelled = if cut { self.revoke() } else { self.token().clone() };
        // The session takes the request under the same lock, so a wake never
        // arrives before what it announces.
        if state.requests.len() < QUEUE
            && tx
                .try_send(Message {
                    command: serde_json::json!({ "type": WAKE }),
                    cancelled,
                })
                .is_ok()
        {
            state.requests.push_back(request);
        }
        true
    }
}

/// What a voice worker may do with the running task. It cannot answer a
/// question, send input or see a word of the task. Keep it for one worker.
/// No voice route holds one yet, so only the tests call it.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone)]
pub(crate) struct TaskControl {
    controls: Arc<Controls>,
    /// The conversation it was given to. None for this process itself.
    number: Option<u64>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl TaskControl {
    pub(super) fn new(controls: Arc<Controls>) -> Self {
        Self { controls, number: None }
    }

    /// The person began to speak: admit no new step, cut nothing under way.
    /// False when there is nothing to hold, or while voice may answer the
    /// question on screen, where the task already waits.
    pub(crate) fn soft_hold(&self) -> bool {
        self.apply(false, |state, task| {
            let asking = state.asked.is_some();
            let held = !(asking && state.answers) && state.arbiter.pause(Holder::VoiceSoft, asking, Instant::now());
            held.then_some(Request::Follow { task })
        }) || self.holder() == Some(Holder::VoiceSoft)
    }

    /// The sentence asked for no pause. Ends only the hold of speaking.
    pub(crate) fn release_soft_hold(&self) -> bool {
        self.apply(false, |state, task| {
            state.arbiter.let_go_of_speaking().then_some(Request::Follow { task })
        })
    }

    /// A full pause. It cuts the model request or read under way.
    pub(crate) fn pause(&self, by: Holder) -> bool {
        if by == Holder::VoiceSoft {
            return self.soft_hold();
        }
        self.apply(true, |state, task| {
            let asking = state.asked.is_some();
            let held = state.arbiter.pause(by, asking, Instant::now());
            held.then_some(Request::Follow { task })
        })
    }

    /// `sentence_started` is when the person began the words that ask for it.
    /// Voice never clears the button's pause, a stop or a notice to read. True
    /// means the hold is gone. The task goes on with a new question.
    pub(crate) fn resume(&self, by: Holder, sentence_started: Instant) -> bool {
        // Only the person's own Resume, through the backend, is the button.
        by.voice()
            && self.apply(false, |state, task| {
                let gone = !state.review && state.arbiter.resume(Release::Sentence(sentence_started));
                let epoch = state.arbiter.epoch;
                gone.then_some(Request::Resume { task, epoch })
            })
    }

    // Nothing new is admitted from here on, also when the wake is late.
    fn end(&self, withdrawn: bool) -> bool {
        self.apply(true, |state, task| {
            let ends = state.arbiter.running && !state.arbiter.stopped && state.arbiter.stop();
            state.withdrawn |= ends && withdrawn;
            ends.then_some(Request::Follow { task })
        })
    }

    pub(crate) fn stop(&self) -> bool {
        self.end(false)
    }

    /// Take back a task that voice began on the first words of a sentence.
    pub(crate) fn withdraw(&self) -> bool {
        self.end(true)
    }

    /// Hand the task a change. The answer comes on the channel once the
    /// overlay sent it and the session took it, or not at all.
    pub(crate) fn send_change(&self, text: &str) -> Option<mpsc::Receiver<bool>> {
        if text.trim().is_empty() || text.len() > 4096 || !self.running() {
            return None;
        }
        let (taken, answer) = mpsc::sync_channel(1);
        let text = text.trim().to_owned();
        self.apply(false, |_, task| Some(Request::Steer { task, text, taken }))
            .then_some(answer)
    }

    /// `send_change`, waiting at most as long as cloud voice does.
    pub(crate) fn steer(&self, text: &str) -> bool {
        self.send_change(text)
            .is_some_and(|answer| answer.recv_timeout(STEER_WAIT).unwrap_or(false))
    }

    pub(crate) fn running(&self) -> bool {
        self.view(|state| (state.arbiter.running && !state.arbiter.stopped).then_some(()))
            .is_some()
    }

    pub(crate) fn holder(&self) -> Option<Holder> {
        self.view(|state| state.arbiter.hold.map(|hold| hold.by))
    }

    /// The hold while the person speaks is no pause.
    pub(crate) fn paused(&self) -> bool {
        self.holder().is_some_and(|by| by != Holder::VoiceSoft)
    }

    pub(crate) fn may_answer(&self, on: bool) {
        self.controls.state().answers = on;
    }

    pub(crate) fn may_hear_questions(&self, on: bool) {
        self.controls.state().words = on;
    }

    pub(crate) fn open_question(&self) -> Option<Question> {
        self.view(|state| {
            if !state.arbiter.running || state.arbiter.stopped {
                return None;
            }
            state.asked.as_ref().map(|asked| Question {
                id: asked.id.clone(),
                kind: asked.kind,
                text: asked.text.clone().filter(|_| state.words),
            })
        })
    }
}

#[cfg(test)]
mod tests;
