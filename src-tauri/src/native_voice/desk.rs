//! The running task as a conversation may reach it: `Hands` on the task's own `TaskControl`. Every method runs on the
//! conversation's thread and takes one short lock at most. None answers a question, sends a change or starts a task:
//! the bar does that, after the event that the session core emits, exactly as its buttons would.
use super::bar::Shares;
use crate::native_agent::holds::{Holder, Shot, TaskControl};
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use vayun_voice_session::{AtStart, Hands, Held, Question};

/// How long a request that voice sent may take to begin, as in the session core.
pub(super) const START_WAIT: Duration = Duration::from_secs(10);
/// A change that the bar would not take as a typed one.
const LONGEST_CHANGE: usize = 4096;
/// Changes on their way to the task. The core sends one at a time.
const CHANGES: usize = 8;

/// The last task voice was told of.
struct Known {
    task: String,
    /// Empty for a task that an MCP client drives.
    request: String,
    /// What it says may be told. Once it may not, that stays.
    leaves: bool,
    /// Its end was told. The engine lets go of it a moment later.
    ended: bool,
}

/// What the end of a task means to the conversation.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Over {
    /// Nothing: voice had no part in it.
    Nobodys,
    /// A request that voice sent was refused before it began.
    NotBegun,
    /// The task that voice saw begin, with its request and whether its result may be told.
    Task { request: String, leaves: bool },
}

pub(super) struct Desk {
    control: Option<TaskControl>,
    /// Where the clock of the session core starts.
    base: Instant,
    shares: Shares,
    starts: bool,
    known: Option<Known>,
    /// The start of the hold that the core looked at last. Only that one may a sentence end.
    judged: Cell<Option<Instant>>,
    changes: VecDeque<(String, String)>,
    answer: Option<(String, bool)>,
    /// A request on its way to the task, with its words.
    asked_to_start: Option<(Instant, String)>,
    last_request: String,
    closed: bool,
}

impl Desk {
    /// `starts`: a spoken request may start a task.
    pub(super) fn new(base: Instant, shares: Shares, starts: bool) -> Self {
        Self {
            control: None,
            base,
            shares,
            starts,
            known: None,
            judged: Cell::new(None),
            changes: VecDeque::new(),
            answer: None,
            asked_to_start: None,
            last_request: String::new(),
            closed: false,
        }
    }

    /// No task, and none to come.
    #[cfg(test)]
    pub(super) fn empty() -> Self {
        Self::new(Instant::now(), Shares::default(), false)
    }

    /// Seconds on the core's clock. A moment before the conversation is below zero.
    pub(super) fn seconds(&self, at: Instant) -> f64 {
        match at.checked_duration_since(self.base) {
            Some(since) => since.as_secs_f64(),
            None => -self.base.duration_since(at).as_secs_f64(),
        }
    }

    // --- what the host tells it ---------------------------------------------------------------------------------------

    /// The worker that runs tasks from now on. The end of the last one's task may still be on its way.
    pub(super) fn take(&mut self, control: TaskControl) {
        self.control = Some(control);
    }

    /// Nothing more may be started or shown. Holding and stopping stay possible.
    pub(super) fn close(&mut self) {
        (self.shares, self.starts, self.closed) = (Shares::default(), false, true);
    }

    /// Returns the words it was asked for. A conversation that is ending is not told them, so there the ones it sent
    /// itself count: a "stop" said after them must still find its task.
    pub(super) fn begun(&mut self, task: String, mut request: String) -> String {
        if let Some((_, sent)) = self.asked_to_start.take().filter(|_| self.closed && request.is_empty()) {
            request = sent;
        }
        let leaves = self.is_at(&task).is_some_and(|control| control.may_leave());
        self.known = Some(Known {
            task,
            request: request.clone(),
            leaves,
            ended: false,
        });
        self.changes.clear();
        self.answer = None;
        self.last_request.clear();
        request
    }

    /// What the core decided about the task that waits to begin. Never about the one after it.
    pub(super) fn decided(&self, task: &str, start: AtStart) {
        let Some(control) = self.is_at(task) else { return };
        match start {
            AtStart::Run | AtStart::Paused => control.open_gate(),
            AtStart::Stopped => control.stop(),
            AtStart::Withdrawn => control.withdraw(),
        };
    }

    /// `finished`: with its answer, not stopped or failed.
    pub(super) fn ended(&mut self, task: &str, finished: bool) -> Over {
        self.look();
        let Some(known) = self.known.as_mut().filter(|known| known.task == task && !known.ended) else {
            let refused = self.known.as_ref().is_none_or(|known| known.task != task) && self.asked_to_start.is_some();
            return if refused {
                self.asked_to_start = None;
                Over::NotBegun
            } else {
                Over::Nobodys
            };
        };
        known.ended = true;
        if finished {
            self.last_request.clone_from(&known.request);
        }
        Over::Task {
            request: known.request.clone(),
            leaves: known.leaves,
        }
    }

    /// Keeps in mind whether the task's words may leave it, and one that ran before the conversation began: what was
    /// said to wait for its end must hear of it. Asked again and again, because the task is gone when its end is told.
    /// The next one can run by then: it is taken up only after that end.
    pub(super) fn look(&mut self) {
        let unknown = |task: &String| {
            self.known
                .as_ref()
                .is_none_or(|known| known.ended && known.task != *task)
        };
        if let Some((control, task)) = self.at_work().filter(|(_, task)| unknown(task)) {
            self.known = Some(Known {
                leaves: control.may_leave(),
                task,
                request: String::new(),
                ended: false,
            });
        }
        let leaves = self
            .known
            .as_ref()
            .and_then(|known| self.is_at(&known.task))
            .map(|control| control.may_leave());
        if let (Some(known), Some(false)) = (&mut self.known, leaves) {
            known.leaves = false;
        }
    }

    /// The bar was given a request to start.
    pub(super) fn request_sent(&mut self, now: Instant, words: &str) {
        self.asked_to_start = Some((now, words.trim().to_owned()));
    }

    /// A request is still on its way to the task. A "stop" said to it must count when it begins.
    pub(super) fn waits(&self, now: Instant) -> bool {
        self.asked_to_start
            .as_ref()
            .is_some_and(|(sent, _)| now.saturating_duration_since(*sent) < START_WAIT)
    }

    /// The oldest change of this task that is on its way, which the task or the bar did not take.
    pub(super) fn change_refused(&mut self, task: &str) -> Option<String> {
        let at = self.changes.iter().position(|(of, _)| of == task)?;
        self.changes.remove(at).map(|(_, words)| words)
    }

    /// The core matched this change to one it sent.
    pub(super) fn change_over(&mut self, task: &str, words: &str) {
        let same = |(of, said): &(String, String)| of == task && said == words.trim();
        if let Some(at) = self.changes.iter().position(same) {
            self.changes.remove(at);
        }
    }

    /// The answer to this question that is on its way and was not passed on.
    pub(super) fn answer_refused(&mut self, id: &str) -> Option<bool> {
        self.answer.take_if(|(of, _)| of == id).map(|(_, allow)| allow)
    }

    pub(super) fn is_open(&self, question: &str) -> bool {
        self.control
            .as_ref()
            .and_then(TaskControl::open_question)
            .is_some_and(|open| open.id == question)
    }

    /// What the running task was asked for.
    pub(super) fn request(&self) -> &str {
        self.known.as_ref().map_or("", |known| &known.request)
    }

    /// The last picture of the task's window that its own model was given.
    pub(super) fn shot(&self) -> Option<Arc<Shot>> {
        self.control.as_ref().filter(|_| self.may_show())?.shot()
    }

    /// The conversation is over. `clean`: it said all it had to say about the task.
    pub(super) fn let_go(&mut self, clean: bool) {
        if let Some(control) = self.control.take() {
            control.let_go(clean);
        }
    }

    /// The worker for this task alone, while it runs.
    fn is_at(&self, task: &str) -> Option<TaskControl> {
        self.control.as_ref()?.at(task)
    }

    /// The worker and its task, from the moment that begins until its end was told.
    fn there(&self) -> Option<(&TaskControl, String)> {
        let control = self.control.as_ref()?;
        let task = control.task()?;
        let over = self
            .known
            .as_ref()
            .is_some_and(|known| known.ended && known.task == task);
        (!over).then_some((control, task))
    }

    /// The same as the core may count it. A task can begin on its own thread while the core is in the middle of a
    /// sentence. Until the core was told, it still waits for its request to begin, or the rest of a request that a breath
    /// split would be a change without its first half.
    fn at_work(&self) -> Option<(&TaskControl, String)> {
        let told = |task: &String| self.known.as_ref().is_some_and(|known| known.task == *task);
        self.there().filter(|(control, task)| told(task) || !control.gated())
    }
}

impl Hands for Desk {
    // Also between a stop and the end. A request said then has to wait, as the bar still counts the task as running.
    fn running(&self) -> bool {
        self.at_work().is_some()
    }

    fn task(&self) -> String {
        self.at_work().map(|(_, task)| task).unwrap_or_default()
    }

    fn held(&self) -> Held {
        self.judged.set(None);
        let Some((control, _)) = self.at_work() else {
            return Held::No;
        };
        if !control.running() {
            return Held::Other; // stopped: nothing said ends that
        }
        let Some((by, since)) = control.held() else {
            return Held::No;
        };
        self.judged.set(Some(since));
        match by {
            Holder::VoiceSoft => Held::Speaking,
            Holder::Voice => Held::Voice,
            Holder::Hands => Held::Hands {
                since: self.seconds(since),
            },
            Holder::Button => Held::Other,
        }
    }

    fn soft_hold(&mut self) -> bool {
        // The task waits at the question, and a hold would void the answer to it.
        self.question().is_none() && self.at_work().is_some_and(|(control, _)| control.soft_hold())
    }

    fn release_soft_hold(&mut self) -> bool {
        self.control.as_ref().is_some_and(TaskControl::release_soft_hold)
    }

    fn pause(&mut self) -> bool {
        self.there().is_some_and(|(control, _)| control.pause(Holder::Voice))
    }

    fn resume(&mut self) -> bool {
        // A touch made after the core looked began later, so it is not undone.
        let Some(until) = self
            .judged
            .get()
            .and_then(|since| since.checked_add(Duration::from_nanos(1)))
        else {
            return false;
        };
        self.at_work()
            .is_some_and(|(control, _)| control.resume(Holder::Voice, until))
    }

    fn stop(&mut self) {
        if let Some((control, _)) = self.there() {
            control.stop();
        }
    }

    fn withdraw(&mut self) {
        if let Some((control, _)) = self.there() {
            control.withdraw();
        }
    }

    fn steer(&mut self, text: &str) -> bool {
        let words = text.trim();
        if words.is_empty() || words.len() > LONGEST_CHANGE || self.changes.len() >= CHANGES {
            return false;
        }
        let Some((control, task)) = self.at_work().filter(|(control, _)| control.steerable()) else {
            return false;
        };
        // The end of the sentence that began the task. It is the request, not a change of it.
        if control.hears() {
            if !control.whole(words) {
                return false;
            }
            if let Some(known) = self.known.as_mut() {
                words.clone_into(&mut known.request);
            }
        }
        self.changes.push_back((task, words.to_owned()));
        true
    }

    fn answer(&mut self, id: &str, allow: bool) -> bool {
        let open = self.question().is_some_and(|question| question.id == id);
        if open {
            self.answer = Some((id.to_owned(), allow));
        }
        open
    }

    fn question(&self) -> Option<Question> {
        let (control, _) = self.at_work().filter(|_| self.shares.answers)?;
        let open = control.open_question()?;
        let words = open.text.filter(|_| self.shares.task && control.may_leave());
        Some(Question {
            id: open.id,
            words: words.unwrap_or_default(),
        })
    }

    fn asking(&self) -> bool {
        self.at_work()
            .is_some_and(|(control, _)| control.open_question().is_some())
    }

    fn progress(&self) -> String {
        let told = self
            .at_work()
            .filter(|_| self.shares.task)
            .and_then(|(control, _)| control.progress());
        match told {
            None => String::new(),
            Some(None) => "no step yet".into(),
            Some(Some((n, title))) => {
                format!(
                    "{n} step{} so far; the last one: {title}",
                    if n == 1 { "" } else { "s" }
                )
            }
        }
    }

    fn last_request(&self) -> String {
        self.last_request.clone()
    }

    fn may_show(&self) -> bool {
        let free = |control: &TaskControl| control.held().is_none_or(|(by, _)| by == Holder::VoiceSoft);
        self.shares.task
            && self
                .at_work()
                .is_some_and(|(control, _)| control.running() && free(control) && control.may_leave())
    }

    fn may_show_idle(&self) -> bool {
        self.shares.idle && self.there().is_none()
    }

    // The task gets ready, and no word goes to its model before `steer` brings the whole sentence. So there is nothing
    // for `hear` to do: Python hands its model the words as they are said.
    fn listens(&self) -> bool {
        self.shares.early
    }

    fn may_start(&self) -> bool {
        self.starts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_agent::holds::{Fixture, QuestionKind, TaskNote, VoiceFeed};
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    const ALL: Shares = Shares {
        answers: true,
        task: true,
        idle: true,
        early: false,
    };

    /// A desk attached to a real record of a task, as the Agent attaches it.
    fn desk(shares: Shares) -> (Desk, Fixture, Arc<Mutex<Vec<TaskNote>>>) {
        let (control, task) = Fixture::new();
        let notes = Arc::new(Mutex::new(Vec::new()));
        let kept = notes.clone();
        control.attach(VoiceFeed {
            send: Arc::new(move |note| {
                kept.lock().unwrap().push(note);
                true
            }),
            ready: Arc::new(AtomicBool::new(true)),
            answers: shares.answers,
            words: shares.task,
        });
        let mut desk = Desk::new(Instant::now(), shares, true);
        let TaskNote::Worker(mine) = notes.lock().unwrap().remove(0) else {
            panic!("the worker comes first")
        };
        desk.take(mine);
        (desk, task, notes)
    }

    /// A task that voice let go on.
    fn at_work(shares: Shares) -> (Desk, Fixture) {
        let (mut desk, task, _) = desk(shares);
        task.begin("t1", "open the notes", true, true);
        desk.begun("t1".into(), "open the notes".into());
        desk.decided("t1", AtStart::Run);
        (desk, task)
    }

    #[test]
    fn a_task_runs_from_its_gate_until_its_end_was_told() {
        let (mut desk, task, _) = desk(ALL);
        assert!(!desk.running() && desk.task().is_empty() && desk.held() == Held::No);
        assert!(!desk.soft_hold() && !desk.pause() && !desk.resume() && !desk.steer("faster"));
        task.begin("t1", "open the notes", true, true);
        assert!(
            !desk.running() && !task.free(),
            "it waits for voice, which was not told yet"
        );
        assert!(!desk.may_show_idle() && !desk.steer("faster") && !desk.soft_hold());
        desk.look();
        assert!(!desk.running());
        desk.begun("t1".into(), "open the notes".into());
        assert!(desk.running() && !task.free());
        desk.decided("another", AtStart::Run);
        assert!(!task.free(), "said about another task");
        desk.decided("t1", AtStart::Run);
        assert!(task.free());

        desk.stop();
        assert!(desk.running(), "the bar still counts it as running");
        assert_eq!(desk.held(), Held::Other);
        assert!(!desk.resume() && !desk.steer("faster"));
        assert!(matches!(desk.ended("t1", false), Over::Task { .. }));
        assert!(!desk.running(), "before the engine let go of it");
        assert_eq!(desk.ended("t1", false), Over::Nobodys, "it ends once");
        task.end();
        assert!(!desk.running());
    }

    #[test]
    fn a_task_that_voice_was_not_told_of_can_still_be_paused_and_stopped() {
        for stops in [false, true] {
            let (mut desk, task, _) = desk(ALL);
            task.begin("t1", "open the notes", true, true);
            if stops {
                desk.stop();
            } else {
                assert!(desk.pause());
            }
            desk.begun("t1".into(), "open the notes".into());
            desk.decided("t1", AtStart::Run);
            assert!(!task.free());
            assert_eq!(task.stopped("t1"), stops.then_some(false));
        }
    }

    #[test]
    fn what_the_core_decided_at_a_start_reaches_that_task() {
        for (start, stopped) in [
            (AtStart::Run, None),
            (AtStart::Stopped, Some(false)),
            (AtStart::Withdrawn, Some(true)),
        ] {
            let (mut desk, task, _) = desk(ALL);
            task.begin("t1", "open the notes", true, true);
            desk.begun("t1".into(), "open the notes".into());
            desk.decided("t1", start);
            assert_eq!(task.stopped("t1"), stopped, "{start:?}");
            assert_eq!(task.free(), stopped.is_none());
        }
        let (mut desk, task, _) = desk(ALL);
        task.begin("t1", "open the notes", true, true);
        desk.begun("t1".into(), "open the notes".into());
        assert!(desk.pause(), "the core pauses it before it answers");
        desk.decided("t1", AtStart::Paused);
        assert_eq!(desk.held(), Held::Voice);
        assert!(!task.free());
    }

    #[test]
    fn every_holder_is_told_apart_and_only_voices_own_give_way() {
        let (mut desk, task) = at_work(ALL);
        assert!(desk.soft_hold() && desk.held() == Held::Speaking);
        assert!(desk.soft_hold(), "it is there already");
        assert!(desk.release_soft_hold() && desk.held() == Held::No);
        assert!(!desk.release_soft_hold());
        assert!(desk.pause() && desk.held() == Held::Voice && !desk.soft_hold());
        assert!(!desk.release_soft_hold(), "a pause is no speaking hold");
        assert!(desk.resume() && desk.held() == Held::No);

        task.hold(Holder::Button);
        assert_eq!(desk.held(), Held::Other);
        assert!(!desk.resume() && !desk.pause() && !desk.soft_hold());
        assert_eq!(desk.held(), Held::Other);
    }

    #[test]
    fn a_notice_to_read_is_no_pause_that_a_word_can_end() {
        let (mut desk, task) = at_work(ALL);
        assert!(desk.pause() && desk.held() == Held::Voice);
        task.review("t1");
        assert_eq!(desk.held(), Held::Other);
        assert!(!desk.resume());
    }

    #[test]
    fn a_touch_is_forgiven_only_when_the_core_saw_it() {
        let (mut desk, task) = at_work(ALL);
        task.hold(Holder::Hands);
        let Held::Hands { since } = desk.held() else {
            panic!("not the hands")
        };
        assert!(since >= 0.0 && since <= desk.seconds(Instant::now()));
        assert!(desk.resume(), "the very hold that was looked at");

        assert!(desk.pause() && desk.held() == Held::Voice);
        std::thread::sleep(Duration::from_millis(2));
        task.hold(Holder::Hands);
        assert!(!desk.resume(), "made since");
        assert!(matches!(desk.held(), Held::Hands { .. }));

        let (mut desk, task) = at_work(ALL);
        task.hold(Holder::Hands);
        assert!(!desk.resume(), "nobody looked at it");
    }

    #[test]
    fn a_hold_older_than_the_conversation_is_before_its_clock() {
        let (mut desk, task) = at_work(ALL);
        task.hold(Holder::Hands);
        desk.base = Instant::now() + Duration::from_secs(5);
        let Held::Hands { since } = desk.held() else {
            panic!("not the hands")
        };
        assert!(since < -4.0);
    }

    #[test]
    fn a_question_is_answered_aloud_only_with_the_switch_and_its_words_need_the_other_one() {
        for (shares, answers, words) in [
            (ALL, true, "Read Notepad?"),
            (Shares { task: false, ..ALL }, true, ""),
            (Shares { answers: false, ..ALL }, false, ""),
        ] {
            let (mut desk, task) = at_work(shares);
            assert!(!desk.asking() && desk.question().is_none());
            assert!(task.ask("c1", QuestionKind::Read, Some("Read Notepad?")));
            assert!(desk.asking() && desk.is_open("c1") && !desk.is_open("c2"));
            let question = desk.question();
            assert_eq!(question.is_some(), answers);
            assert_eq!(question.map_or(String::new(), |q| q.words), words);
            assert!(!desk.answer("c2", true), "another question");
            assert_eq!(desk.answer("c1", true), answers);
            assert_eq!(desk.soft_hold(), !answers, "a hold voids an answer");
            assert_eq!(desk.answer_refused("c2"), None);
            assert_eq!(desk.answer_refused("c1"), answers.then_some(true));
            assert_eq!(desk.answer_refused("c1"), None);
        }
        let (desk, task) = at_work(ALL);
        assert!(task.ask("c1", QuestionKind::Read, None));
        assert_eq!(desk.question().unwrap().words, "", "a task whose words stay with it");
    }

    #[test]
    fn a_change_is_remembered_until_somebody_says_what_came_of_it() {
        let (mut desk, _task) = at_work(ALL);
        assert!(desk.steer("  use my work email ") && desk.steer("and hurry"));
        assert!(!desk.steer("  ") && !desk.steer(&"x".repeat(LONGEST_CHANGE + 1)));
        assert_eq!(desk.change_refused("t2"), None);
        desk.change_over("t1", "and hurry ");
        assert_eq!(desk.change_refused("t1").as_deref(), Some("use my work email"));
        assert_eq!(desk.change_refused("t1"), None);
        for _ in 0..CHANGES {
            assert!(desk.steer("again"));
        }
        assert!(!desk.steer("again"), "a bar that answers none of them");

        let (mut desk, task, _) = desk_of_a_driven_task();
        assert!(!desk.steer("faster"));
        task.end();
    }

    #[test]
    fn only_a_conversation_with_the_setting_lets_a_task_begin_early() {
        let early = Shares { early: true, ..ALL };
        for (shares, starts, listens) in [(ALL, true, false), (early, true, true), (early, false, true)] {
            let desk = Desk::new(Instant::now(), shares, starts);
            assert_eq!((desk.listens(), desk.may_start()), (listens, starts));
        }
    }

    #[test]
    fn the_end_of_a_sentence_becomes_the_request_and_what_follows_is_a_change() {
        let (mut desk, task, _) = desk(Shares { early: true, ..ALL });
        assert!(task.begin_sentence("t1", "open the"));
        desk.begun("t1".into(), "open the".into());
        desk.decided("t1", AtStart::Run);
        assert!(!task.free(), "it waits for the sentence");
        desk.hear("open the notes and");
        assert!(
            !task.passed_on("open the notes and"),
            "no part of a sentence is passed on"
        );
        assert!(desk.steer("open the notes and hurry"));
        assert!(task.passed_on("open the notes and hurry"));
        // Its result names the whole request, and the page still says that it took it.
        assert_eq!(desk.change_refused("t1").as_deref(), Some("open the notes and hurry"));
        let ended = Over::Task {
            request: "open the notes and hurry".into(),
            leaves: true,
        };
        assert_eq!(desk.ended("t1", true), ended);

        // Nothing that is no sentence begins it.
        let (mut desk, task, _) = self::desk(Shares { early: true, ..ALL });
        assert!(task.begin_sentence("t1", "open the"));
        desk.begun("t1".into(), "open the".into());
        desk.decided("t1", AtStart::Run);
        assert!(!desk.steer("  "));
        desk.withdraw();
        assert_eq!(task.stopped("t1"), Some(true));
        assert!(!desk.steer("open the notes"), "it is over");
    }

    fn desk_of_a_driven_task() -> (Desk, Fixture, ()) {
        let (mut desk, task, _) = desk(ALL);
        task.begin("t1", "", true, false);
        desk.begun("t1".into(), String::new());
        desk.decided("t1", AtStart::Run);
        (desk, task, ())
    }

    #[test]
    fn progress_is_told_only_when_shared_and_when_it_may_leave_the_task() {
        let (mut desk, task) = at_work(ALL);
        assert_eq!(desk.progress(), "no step yet");
        task.step(1, "Click Save");
        assert_eq!(desk.progress(), "1 step so far; the last one: Click Save");
        task.step(2, "Type text");
        assert_eq!(desk.progress(), "2 steps so far; the last one: Type text");
        task.close_words();
        assert_eq!(desk.progress(), "");
        desk.look();
        assert_eq!(
            desk.ended("t1", true),
            Over::Task {
                request: "open the notes".into(),
                leaves: false
            },
            "nor its result"
        );
        let (desk, _task) = at_work(Shares { task: false, ..ALL });
        assert_eq!(desk.progress(), "");
    }

    #[test]
    fn a_picture_needs_its_own_switch_and_a_task_that_goes_on() {
        let (mut desk, task) = at_work(ALL);
        task.show("Notepad", "cG5n");
        assert!(desk.may_show() && !desk.may_show_idle());
        assert_eq!(desk.shot().unwrap().png(), "cG5n");
        assert!(desk.soft_hold() && desk.may_show(), "while the person speaks");
        assert!(desk.pause());
        assert!(!desk.may_show() && desk.shot().is_none() && !desk.may_show_idle());
        desk.stop();
        assert!(!desk.may_show() && !desk.may_show_idle());
        desk.ended("t1", false);
        assert!(!desk.may_show() && desk.may_show_idle() && desk.shot().is_none());
        desk.close();
        assert!(!desk.may_show_idle() && !desk.may_start());

        for shares in [Shares { task: false, ..ALL }, Shares { idle: false, ..ALL }] {
            let (mut desk, task) = at_work(shares);
            task.show("Notepad", "cG5n");
            assert_eq!((desk.may_show(), desk.shot().is_some()), (shares.task, shares.task));
            desk.ended("t1", false);
            assert_eq!(desk.may_show_idle(), shares.idle);
        }
        let (desk, task) = at_work(ALL);
        task.show("Notepad", "cG5n");
        task.close_words();
        assert!(!desk.may_show() && desk.shot().is_none());
    }

    #[test]
    fn only_a_request_that_ended_with_its_answer_is_gone_on_from() {
        let (mut desk, task) = at_work(ALL);
        desk.ended("t1", true);
        assert_eq!(desk.last_request(), "open the notes");
        task.end();
        task.begin("t2", "close them", true, true);
        desk.begun("t2".into(), "close them".into());
        assert_eq!(desk.last_request(), "", "another one runs");
        desk.ended("t2", false);
        assert_eq!(desk.last_request(), "");
    }

    #[test]
    fn a_refused_request_ends_only_when_voice_asked_for_it() {
        let (mut desk, _task, _) = desk(ALL);
        let now = Instant::now();
        assert_eq!(desk.ended("t1", false), Over::Nobodys, "typed");
        assert!(!desk.waits(now));
        desk.request_sent(now, "open the notes");
        assert!(desk.waits(now + START_WAIT - Duration::from_millis(1)) && !desk.waits(now + START_WAIT));
        assert_eq!(desk.ended("t1", false), Over::NotBegun);
        assert!(!desk.waits(now));
        assert_eq!(desk.ended("t2", false), Over::Nobodys);
    }

    #[test]
    fn a_task_that_ran_before_the_conversation_ends_for_it_too() {
        let (mut desk, task, _) = desk(ALL);
        desk.look();
        assert_eq!(desk.ended("t1", false), Over::Nobodys);
        task.begin("t1", "open the notes", true, true);
        task.gate_over();
        desk.look();
        let over = Over::Task {
            request: String::new(),
            leaves: true,
        };
        assert_eq!(desk.ended("t1", true), over);
        desk.look();
        assert_eq!(desk.ended("t1", true), Over::Nobodys, "it is not taken up again");
    }

    #[test]
    fn the_end_of_a_task_is_heard_also_when_the_next_one_runs_already() {
        let (mut desk, task) = at_work(ALL);
        task.end();
        task.begin("t2", "close them", true, true);
        task.gate_over();
        desk.look();
        let over = Over::Task {
            request: "open the notes".into(),
            leaves: true,
        };
        assert_eq!(desk.ended("t1", true), over);
        desk.look();
        assert!(
            matches!(desk.ended("t2", true), Over::Task { .. }),
            "nor is the next one lost"
        );
    }

    #[test]
    fn words_that_a_leaving_conversation_is_not_told_are_the_ones_it_sent() {
        let now = Instant::now();
        let (mut desk, _task, _) = desk(ALL);
        desk.request_sent(now, " open the notes ");
        assert_eq!(desk.begun("t1".into(), String::new()), "", "the task of an MCP client");
        desk.request_sent(now, " open the notes ");
        desk.close();
        assert_eq!(desk.begun("t2".into(), String::new()), "open the notes");
        assert!(!desk.waits(now));
        assert_eq!(desk.begun("t3".into(), String::new()), "");
    }

    #[test]
    fn a_conversation_that_let_go_or_a_worker_that_was_replaced_does_nothing_more() {
        let (mut desk, task) = at_work(ALL);
        assert!(desk.soft_hold());
        desk.let_go(false);
        assert!(!desk.running() && !desk.pause());
        assert!(!task.free(), "nobody is left to end the hold: the button does");
        task.resume();
        assert!(task.free());

        let (mut desk, task) = at_work(ALL);
        task.close();
        assert!(!desk.running() && !desk.pause() && !desk.resume() && desk.question().is_none());
        assert!(
            matches!(desk.ended("t1", false), Over::Task { .. }),
            "its end is still told"
        );
    }
}
