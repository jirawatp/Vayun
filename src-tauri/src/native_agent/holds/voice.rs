//! What passes between the running task and one conversation that may control
//! it. The conversation gets short notes and holds a `TaskControl`. It never
//! sees the engine, and the task waits for it only once, before it starts.
use super::*;

/// How long a task that just began waits for voice. A "stop" may be on its way.
const GATE_WAIT: Duration = Duration::from_secs(2);
/// How long a task waits for the end of the sentence that began it: 30 s for
/// the longest sentence, 8 s for what the voice model makes of it, and
/// `HANDED_WAIT`. Voice itself takes the task back long before.
const SENTENCE_WAIT: Duration = Duration::from_secs(41);
/// How long the bar may take to pass the whole sentence on.
const HANDED_WAIT: Duration = Duration::from_secs(3);
/// The longest step title a conversation is told, in characters.
const TITLE: usize = 300;

/// What a task worker tells voice. It has no Debug, which would print words.
/// Notes come in order, so a conversation knows the task of a question from
/// `Begun`: only the tests read it there.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum TaskNote {
    /// The worker that runs tasks from now on.
    Worker(TaskControl),
    /// The task waits until `open_gate`, `stop` or `withdraw`. The request is
    /// empty for a task that an MCP client drives. Compare it with what was
    /// said. It goes no further unless `may_leave`.
    Begun { task: String, request: String },
    /// No words: they may not leave the task.
    Asked {
        task: String,
        id: String,
        words: Option<String>,
    },
    /// The answer as it counted. A void or late yes, and a question that went
    /// without an answer, is a no.
    Answered { task: String, id: String, allow: bool },
    /// For every change of the running task, typed or spoken.
    Steered { task: String, text: String, taken: bool },
    /// The Resume button ended a hold.
    Resumed { task: String },
    /// A summary only after `done`, and an empty one if it may not leave.
    Ended { task: String, done: Option<String> },
    /// Agent itself refused a change, before any worker saw it.
    NotTaken { task: String },
}

/// One conversation's end of it.
#[derive(Clone)]
pub(crate) struct VoiceFeed {
    /// Never waits and never calls the task back. False: the queue is full, or
    /// the conversation is gone.
    pub(crate) send: Arc<dyn Fn(TaskNote) -> bool + Send + Sync>,
    /// The conversation reads its notes. Before that no task waits for it, and
    /// it gets only `Worker`.
    pub(crate) ready: Arc<AtomicBool>,
    /// "Approve confirmations by voice"
    pub(crate) answers: bool,
    /// "Show the task's window"
    pub(crate) words: bool,
}

/// The newest approved window image that the task's own model was given.
pub(crate) struct Shot {
    #[cfg_attr(not(test), allow(dead_code))] // Only the tests ask which window it is.
    app: String,
    png: String,
}

impl Shot {
    pub(crate) fn new(app: String, png: String) -> Self {
        Self { app, png }
    }

    #[cfg(test)]
    pub(crate) fn app(&self) -> &str {
        &self.app
    }

    /// The PNG file in base64, as the task's model got it.
    pub(crate) fn png(&self) -> &str {
        &self.png
    }
}

/// The part of the shared record that belongs to voice.
#[derive(Default)]
pub(super) struct Line {
    feed: Option<VoiceFeed>,
    /// Counts conversations. The control of an earlier one does nothing.
    number: u64,
    /// The conversation is ending and may learn nothing more.
    muted: bool,
    /// The worker is gone.
    closed: bool,
    task: OfTask,
}

/// What voice may know of this task alone. The next one starts with nothing.
#[derive(Default)]
struct OfTask {
    /// When the task stops waiting for voice.
    gate: Option<Instant>,
    /// Only while the task waits for the end of the sentence that began it.
    sentence: Option<Sentence>,
    /// Its words and pictures may leave it: no Private mode and no single app.
    leaves: bool,
    steerable: bool,
    progress: Option<(usize, String)>,
    shot: Option<Arc<Shot>>,
}

/// The sentence is still being said, or voice said what the whole of it is and
/// the bar has yet to pass that on.
enum Sentence {
    Said,
    Whole(String),
}

impl Line {
    fn listening(&self) -> Option<&VoiceFeed> {
        self.feed.as_ref().filter(|feed| feed.ready.load(Ordering::Acquire))
    }

    // Under the lock of the record, so notes arrive in the order of events.
    fn tell(&self, note: impl FnOnce() -> TaskNote) -> bool {
        self.listening().is_some_and(|feed| (feed.send)(note()))
    }

    pub(super) fn next_task(&mut self) {
        self.task = OfTask::default();
    }

    /// A worker that ends keeps no conversation alive.
    pub(super) fn close(&mut self) -> Option<VoiceFeed> {
        self.closed = true;
        self.next_task();
        self.feed.take()
    }
}

impl State {
    fn mute(&mut self) {
        (self.answers, self.words, self.line.muted) = (false, false, true);
        self.line.task.shot = None;
    }

    /// The open question is over, and nobody said yes to it.
    pub(super) fn drop_question(&mut self) {
        if let (Some(asked), Some(task)) = (self.asked.take(), self.task.clone()) {
            self.line.tell(|| TaskNote::Answered {
                task,
                id: asked.id,
                allow: false,
            });
        }
    }

    pub(super) fn tell_asked(&self, id: &str, words: Option<&str>) {
        let Some(task) = self.task.clone() else { return };
        self.line.tell(|| TaskNote::Asked {
            task,
            id: id.to_owned(),
            words: words.filter(|_| !self.line.muted).map(str::to_owned),
        });
    }

    pub(super) fn tell_answered(&self, id: &str, allow: bool) {
        let Some(task) = self.task.clone() else { return };
        self.line.tell(|| TaskNote::Answered {
            task,
            id: id.to_owned(),
            allow,
        });
    }

    pub(super) fn tell_resumed(&self) {
        let Some(task) = self.task.clone() else { return };
        self.line.tell(|| TaskNote::Resumed { task });
    }

    fn open_gate(&mut self) -> bool {
        self.line.task.gate = None;
        std::mem::take(&mut self.arbiter.gated)
    }

    // Half a sentence starts nothing. The task ends as if it never began.
    fn take_back(&mut self) {
        self.arbiter.stop();
        self.withdrawn = true;
        self.line.task.gate = None;
    }
}

/// The engine's side.
impl Controls {
    /// A task begins. If a conversation listens, nothing is asked, read or
    /// done before it answered: the person may just have said "stop".
    pub(in crate::native_agent) fn begin(&self, task: &str, request: &str, leaves: bool, steerable: bool) {
        let mut state = self.state();
        state.turn_to(Some(task));
        (state.line.task.leaves, state.line.task.steerable) = (leaves, steerable);
        if state.line.listening().is_none() {
            return;
        }
        state.arbiter.gated = true;
        let (task, muted) = (task.to_owned(), state.line.muted);
        let request = if muted { String::new() } else { request.to_owned() };
        let told = state.line.tell(|| TaskNote::Begun { task, request });
        // A conversation that missed this will not answer. Do not wait for it.
        let wait = if told { GATE_WAIT } else { Duration::ZERO };
        state.line.task.gate = Some(Instant::now() + wait);
    }

    /// A task begins on the first words of a sentence. It stays at its gate
    /// until the bar passes on the whole of it, whatever else voice says.
    /// False: nobody listens, so nobody would tell it how the sentence ends.
    pub(in crate::native_agent) fn begin_sentence(&self, task: &str, words: &str) -> bool {
        let mut state = self.state();
        if state.line.muted || state.line.listening().is_none() {
            return false;
        }
        state.turn_to(Some(task));
        let (task, request) = (task.to_owned(), words.to_owned());
        if !state.line.tell(|| TaskNote::Begun { task, request }) {
            return false;
        }
        state.arbiter.gated = true;
        state.line.task.leaves = true;
        state.line.task.steerable = true;
        state.line.task.sentence = Some(Sentence::Said);
        state.line.task.gate = Some(Instant::now() + SENTENCE_WAIT);
        true
    }

    /// Whether this text of the bar is the sentence that voice handed over.
    pub(in crate::native_agent) fn is_whole(&self, text: &str) -> bool {
        matches!(&self.state().line.task.sentence, Some(Sentence::Whole(words)) if words == text.trim())
    }

    /// The whole sentence is here. The task may begin with it.
    pub(in crate::native_agent) fn sentence_over(&self) {
        let mut state = self.state();
        state.line.task.sentence = None;
        state.open_gate();
    }

    /// The task began, and voice has not said yet whether it may go on.
    pub(in crate::native_agent) fn gated(&self) -> bool {
        self.state().arbiter.gated
    }

    /// When the task stops waiting for voice.
    pub(in crate::native_agent) fn gate(&self) -> Option<Instant> {
        self.state().line.task.gate
    }

    /// Voice did not answer in time. What it did not say may have been "stop",
    /// so the task is paused for the person and never starts by itself. False
    /// also when the person paused or stopped it meanwhile, and for half a
    /// sentence, which is no task to go on with.
    pub(in crate::native_agent) fn gate_over(&self, now: Instant) -> bool {
        let mut state = self.state();
        if state.line.task.gate.is_none_or(|end| now < end) {
            return false;
        }
        if state.line.task.sentence.is_some() {
            state.take_back();
            return false;
        }
        if !state.open_gate() {
            return false;
        }
        state.arbiter.pause(Holder::Button, false, now)
    }

    pub(in crate::native_agent) fn profile(&self, leaves: bool, steerable: bool) {
        let mut state = self.state();
        (state.line.task.leaves, state.line.task.steerable) = (leaves, steerable);
        if !leaves {
            state.line.task.shot = None;
        }
    }

    pub(in crate::native_agent) fn step(&self, count: usize, title: &str) {
        let title = title.chars().take(TITLE).collect();
        self.state().line.task.progress = Some((count, title));
    }

    /// Whether anyone may want the picture that goes to the model now.
    pub(in crate::native_agent) fn wants_shot(&self) -> bool {
        let state = self.state();
        state.words && !state.line.muted && state.line.task.leaves && state.line.feed.is_some()
    }

    pub(in crate::native_agent) fn show(&self, shot: Shot) {
        let mut state = self.state();
        if state.words && !state.line.muted && state.line.task.leaves && state.line.feed.is_some() {
            state.line.task.shot = Some(Arc::new(shot));
        }
    }

    /// The fate of a change, however it was said.
    pub(in crate::native_agent) fn steered(&self, text: &str, taken: bool) {
        let state = self.state();
        let Some(task) = state.task.clone() else { return };
        // Words typed after voice was told to end are not for it.
        let text = if state.line.muted { "" } else { text };
        state.line.tell(|| TaskNote::Steered {
            task,
            text: text.to_owned(),
            taken,
        });
    }
}

impl TaskControl {
    // Changes the record only for the conversation that is attached now.
    pub(super) fn apply(&self, cut: bool, change: impl FnOnce(&mut State, String) -> Option<Request>) -> bool {
        self.controls.apply(cut, |state, task| {
            self.current(state).then(|| change(state, task)).flatten()
        })
    }

    pub(super) fn current(&self, state: &State) -> bool {
        !state.line.closed
            && self.task.as_ref().is_none_or(|task| state.task.as_ref() == Some(task))
            && self
                .number
                .is_none_or(|number| state.line.feed.is_some() && state.line.number == number)
    }

    // The task as this conversation may see it.
    pub(super) fn view<T>(&self, look: impl FnOnce(&State) -> Option<T>) -> Option<T> {
        let state = self.controls.state();
        self.current(&state).then(|| look(&state)).flatten()
    }

    /// Give this worker to a conversation. An earlier one that never let go is
    /// treated as one that died.
    pub(crate) fn attach(&self, feed: VoiceFeed) {
        let host = Self::new(self.controls.clone());
        host.let_go(false);
        let mut state = self.controls.state();
        if state.line.closed {
            return;
        }
        state.line.number += 1;
        state.line.muted = false;
        (state.answers, state.words) = (feed.answers, feed.words);
        let control = Self {
            controls: self.controls.clone(),
            number: Some(state.line.number),
            task: None,
        };
        if (feed.send)(TaskNote::Worker(control)) {
            state.line.feed = Some(feed);
        } else {
            state.mute();
        }
    }

    /// The task may go on from "thinking". False: it did not wait for voice,
    /// or it waits for the end of a sentence.
    pub(crate) fn open_gate(&self) -> bool {
        self.apply(false, |state, task| {
            let opens = state.line.task.sentence.is_none() && state.open_gate();
            opens.then_some(Request::Follow { task })
        })
    }

    /// The task waits for the end of the sentence that began it.
    pub(crate) fn hears(&self) -> bool {
        self.view(|state| Some(matches!(state.line.task.sentence, Some(Sentence::Said)))) == Some(true)
    }

    /// The sentence is over, and this is the whole of it. The bar passes it on
    /// at once. False: no sentence is waited for.
    pub(crate) fn whole(&self, words: &str) -> bool {
        self.apply(false, |state, task| {
            let waits = !state.arbiter.stopped && matches!(state.line.task.sentence, Some(Sentence::Said));
            let words = words.trim();
            if !waits || words.is_empty() {
                return None;
            }
            state.line.task.sentence = Some(Sentence::Whole(words.to_owned()));
            state.line.task.gate = Some(Instant::now() + HANDED_WAIT);
            Some(Request::Follow { task })
        })
    }

    /// The task waits at its gate. Then its `Begun` was told.
    pub(crate) fn gated(&self) -> bool {
        self.view(|state| Some(state.arbiter.gated)) == Some(true)
    }

    /// No word, picture or answer passes from now on. It wakes nobody.
    pub(crate) fn mute(&self) {
        let mut state = self.controls.state();
        if self.current(&state) {
            state.mute();
        }
    }

    /// The conversation is over. `clean`: it said all it had to say, so a task
    /// that waits for it goes on, and a pause stays as it is. Otherwise the
    /// person decides with the button. So they do for a hold of speaking, which
    /// nobody is left to end. A task that began on a sentence ends with it. If
    /// voice handed over the whole of it, the task is the bar's.
    pub(crate) fn let_go(&self, clean: bool) {
        let mut feed = None;
        // One step: the next conversation, and its task, may come right after.
        self.controls.change(|state, task| {
            feed = self.leave(state);
            feed.as_ref()?;
            let sentence = state.line.task.sentence.as_ref();
            if matches!(sentence, Some(Sentence::Said)) && !state.arbiter.stopped {
                state.take_back();
                return Some((true, Request::Follow { task }));
            }
            let gated = sentence.is_none() && state.open_gate();
            let speaking = state.arbiter.hold.is_some_and(|hold| hold.by == Holder::VoiceSoft);
            let taken = (speaking || (!clean && gated && state.arbiter.hold.is_none()))
                && state.arbiter.pause(Holder::Button, false, Instant::now());
            (taken || gated).then_some((taken, Request::Follow { task }))
        });
        if feed.is_none() {
            // No task runs.
            feed = self.leave(&mut self.controls.state());
        }
        drop(feed); // under no lock: it may be the last of its conversation
    }

    fn leave(&self, state: &mut State) -> Option<VoiceFeed> {
        let feed = self.current(state).then(|| state.line.feed.take()).flatten()?;
        state.mute();
        Some(feed)
    }

    /// The task of this worker. Also after `stop`, until the session let go.
    pub(crate) fn task(&self) -> Option<String> {
        self.view(|state| state.task.clone())
    }

    /// The same control for this task alone, if it is the one that runs. It
    /// does nothing to the one that comes after it.
    pub(crate) fn at(&self, task: &str) -> Option<Self> {
        let only = Self {
            task: Some(task.to_owned()),
            ..self.clone()
        };
        only.task().is_some().then_some(only)
    }

    /// Who holds the task, and since when. A notice that must be read counts
    /// as the button.
    pub(crate) fn held(&self) -> Option<(Holder, Instant)> {
        self.view(|state| {
            let hold = state.arbiter.hold?;
            Some((if state.review { Holder::Button } else { hold.by }, hold.since))
        })
    }

    /// Whether the task takes a change. A driven task and a script do not.
    pub(crate) fn steerable(&self) -> bool {
        self.view(|state| {
            let runs = state.arbiter.running && !state.arbiter.stopped;
            Some(runs && state.line.task.steerable)
        }) == Some(true)
    }

    /// None: it may not leave the task. Some(None): no step yet.
    pub(crate) fn progress(&self) -> Option<Option<(usize, String)>> {
        self.view(|state| {
            let leaves = state.task.is_some() && state.line.task.leaves && !state.line.muted;
            leaves.then(|| state.line.task.progress.clone())
        })
    }

    /// Whether words of the running task may leave it.
    pub(crate) fn may_leave(&self) -> bool {
        self.view(|state| Some(state.task.is_some() && state.line.task.leaves && !state.line.muted)) == Some(true)
    }

    pub(crate) fn shot(&self) -> Option<Arc<Shot>> {
        self.view(|state| state.line.task.shot.clone())
    }
}

/// A task for tests outside this module, without an engine. It changes the
/// same record in the same way.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) struct Fixture {
    controls: Arc<Controls>,
    mailbox: mpsc::Receiver<Message>,
}

#[cfg(test)]
#[allow(dead_code)]
impl Fixture {
    pub(crate) fn new() -> (TaskControl, Self) {
        let controls = Arc::new(Controls::default());
        let (tx, mailbox) = mpsc::sync_channel(16);
        controls.connect(tx);
        (TaskControl::new(controls.clone()), Self { controls, mailbox })
    }

    // What the session does after every command.
    fn follow(&self, task: Option<&str>, question: Option<&str>, paused: bool, review: bool) {
        while self.controls.next_request().is_some() {}
        while self.mailbox.try_recv().is_ok() {}
        self.controls.sync(task, question, paused, review);
    }

    /// `leaves`: not Private and not bound to one app.
    pub(crate) fn begin(&self, task: &str, request: &str, leaves: bool, steerable: bool) {
        self.controls.begin(task, request, leaves, steerable);
        self.follow(Some(task), None, false, false);
    }

    /// It begins on the first words of a sentence.
    pub(crate) fn begin_sentence(&self, task: &str, words: &str) -> bool {
        let begun = self.controls.begin_sentence(task, words);
        self.follow(begun.then_some(task), None, false, false);
        begun
    }

    /// The bar passes the whole sentence on. False: these are other words.
    pub(crate) fn passed_on(&self, words: &str) -> bool {
        let whole = self.controls.is_whole(words);
        if whole {
            self.controls.sentence_over();
        }
        whole
    }

    /// False while something holds the task or it still waits for voice.
    pub(crate) fn ask(&self, id: &str, kind: QuestionKind, words: Option<&str>) -> bool {
        self.controls.ask(id, kind, words)
    }

    /// Whether the answer counted, so not a yes that fell into a hold.
    pub(crate) fn answer(&self, id: &str, allow: bool) -> bool {
        self.controls.answered(id, allow)
    }

    /// The button or the hands of the person.
    pub(crate) fn hold(&self, by: Holder) {
        self.controls.hold(by);
    }

    /// A notice the person must read before anything goes on.
    pub(crate) fn review(&self, task: &str) {
        self.follow(Some(task), None, true, true);
    }

    /// The Resume button.
    pub(crate) fn resume(&self) {
        self.controls.resume();
    }

    pub(crate) fn steered(&self, text: &str, taken: bool) {
        self.controls.steered(text, taken);
    }

    pub(crate) fn step(&self, count: usize, title: &str) {
        self.controls.step(count, title);
    }

    /// Its words may no longer leave it, as when Private mode starts.
    pub(crate) fn close_words(&self) {
        self.controls.profile(false, true);
    }

    pub(crate) fn show(&self, app: &str, png: &str) {
        self.controls.show(Shot::new(app.into(), png.into()));
    }

    /// Whether nothing holds the task and it does not wait for voice.
    pub(crate) fn free(&self) -> bool {
        self.controls.free()
    }

    /// The time for an answer is over, whatever the clock says.
    pub(crate) fn gate_over(&self) -> bool {
        self.controls.gate_over(Instant::now() + GATE_WAIT)
    }

    /// Whether the task was stopped by voice, and if so whether taken back.
    pub(crate) fn stopped(&self, task: &str) -> Option<bool> {
        self.controls.stopped(task)
    }

    /// The session let go of its task.
    pub(crate) fn end(&self) {
        self.follow(None, None, false, false);
    }

    /// The worker is replaced or gone.
    pub(crate) fn close(&self) {
        self.controls.close();
    }
}

#[cfg(test)]
mod tests;
