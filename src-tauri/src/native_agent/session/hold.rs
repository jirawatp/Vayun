//! Follow whoever holds the task, and go on when they let go. A hold while the
//! person speaks only puts off the next step. A pause drops every question and
//! observation, so the task goes on with a fresh look or a new question.
use super::super::holds::{QuestionKind, Request, Standing, WAKE};
use super::super::planner::Resumed;
use super::*;
use crate::native_agent::desktop::WindowImage;

pub(super) const HOLDING: &str = "Holding…";
const UNANSWERED: &str = "Voice did not answer. Press Resume to start.";
const LEFT: &str = "Voice stopped. Press Resume to go on.";
const TOUCHED: &str = "Paused: you used the mouse or keyboard, or input could not be checked.";
const TOUCHED_IN_VOICE: &str =
    "Paused: you used the mouse or keyboard while voice held the task. Say 继续 or press Resume";

/// What waits for the end of the hold. Nothing in it is approved yet.
pub(super) enum Deferred {
    Plan {
        feedback: Option<String>,
        image: Option<WindowImage>,
    },
    Ask(Prompt),
    Step(Value),
    Script,
    /// The rest of the sentence that began the task.
    Sentence(Box<sentence::Sentence>),
}

// How often in a row a model may look again after a step that did not run.
const REFUSALS: u8 = 3;

fn reason(by: Holder) -> &'static str {
    match by {
        Holder::VoiceSoft => HOLDING,
        // The session made no such pause itself: voice went away during one.
        Holder::Button => LEFT,
        Holder::Voice => "Paused by voice",
        Holder::Hands => TOUCHED,
    }
}

impl Task {
    // The question alone may wait: nothing was captured, sent or approved for
    // it. A pinned window, an image or a verified target may be old by then.
    fn untouched(&self) -> bool {
        let deferred = match self.deferred.as_deref() {
            Some(Deferred::Ask(prompt)) => Some(prompt),
            _ => None,
        };
        match self.waiting.as_ref().or(deferred).map(|prompt| &prompt.kind) {
            #[cfg(all(windows, feature = "native-runtime"))]
            Some(Approval::Locator(stage)) => stage.untouched(),
            _ => false,
        }
    }

    fn take_question(&mut self) -> Option<Prompt> {
        self.waiting
            .take()
            .or_else(|| match self.deferred.take().map(|work| *work) {
                Some(Deferred::Ask(prompt)) => Some(prompt),
                _ => None,
            })
    }

    // A cut request leaves a planner with nothing to wait for. The control
    // that cut it is still in the mailbox and decides what follows.
    fn adrift(&self) -> bool {
        self.planning()
            && !self.paused
            && self.waiting.is_none()
            && self.deferred.is_none()
            && self.plan_delay().is_none()
            && !self.walking()
    }

    fn look_is_old(&self) -> bool {
        self.observation.as_ref().is_some_and(|(_, at)| at.elapsed() >= FRESH)
    }

    /// No model gets a picture that is this old. It leaves memory at once, however long the hold goes on.
    fn drop_old_picture(&mut self) {
        if self.look_is_old() {
            if let Some(Deferred::Plan { image, .. }) = self.deferred.as_deref_mut() {
                *image = None;
            }
        }
    }

    /// A question asked for an earlier approval ends with that approval.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn keep_deadline(&mut self, issued: Instant) {
        let deferred = self.deferred.as_deref_mut().and_then(|deferred| match deferred {
            Deferred::Ask(prompt) => Some(prompt),
            _ => None,
        });
        if let Some(prompt) = self.waiting.as_mut().or(deferred) {
            prompt.issued = issued;
        }
    }
}

impl Approval {
    pub(super) fn about(&self) -> QuestionKind {
        match self {
            #[cfg(all(windows, feature = "native-runtime"))]
            Self::Locator(stage) => stage.about(),
            #[cfg(all(windows, feature = "native-runtime"))]
            Self::Current(_) => QuestionKind::Read,
            #[cfg(all(windows, feature = "native-runtime"))]
            Self::Policy { read: true } => QuestionKind::Read,
            #[cfg(all(windows, feature = "native-runtime"))]
            Self::Policy { read: false } => QuestionKind::Share,
            Self::Model => QuestionKind::Share,
            Self::Operation(op) if matches!(op.data["kind"].as_str(), Some(READ | LIST)) => QuestionKind::Read,
            Self::Operation(_) => QuestionKind::Input,
        }
    }
}

impl<F: Fn(String)> Engine<F> {
    /// The words of a question name what is on screen. In Private mode and for
    /// a task bound to one app they stay out of the shared record.
    pub(super) fn words_may_leave(&self) -> bool {
        !self.private && !self.scoped_drive && self.one_app.is_none() && !self.private_bar() && !self.by_policy()
    }

    /// The task has said "thinking" and nothing else. A conversation that
    /// listens hears of it now. Until it answers `Controls::free` says no, so
    /// the first question, step or request is put off like in a hold.
    pub(super) fn tell_voice(&self, task: &Task, request: &Value) {
        // The words of an MCP client that drives are not the person's.
        let request = request.as_str().filter(|_| !task.drive()).unwrap_or_default();
        self.controls
            .begin(&task.id, request.trim(), self.words_may_leave(), self.steerable(task));
    }

    /// Voice cut this task as it began, or has yet to let it go on. `settle`
    /// follows that, so the cut is no plain end of the task.
    pub(super) fn voice_decides(&self, task: &Task) -> bool {
        !self.controls.free() || self.controls.standing(&task.id).epoch != task.epoch
    }

    /// Say what became of a change, to the overlay and to voice.
    pub(super) fn steered(&self, task: &Task, words: &Value, taken: bool) {
        self.controls.steered(words.as_str().unwrap_or_default(), taken);
        if taken {
            task.log.steered(words.as_str().unwrap_or_default());
        }
        let state = if taken { "taken" } else { "not_taken" };
        self.event(task, "steer", json!({ "state": state }));
    }

    pub(super) fn follow_step(&self, task: &Task, title: &str) {
        if self.words_may_leave() {
            self.controls.step(task.steps, &self.scrubber.text(title));
        }
    }

    pub(in crate::native_agent) fn gate_timeout(&self) -> Option<Duration> {
        let until = self.controls.gate()?;
        Some(until.saturating_duration_since(Instant::now()))
    }

    /// Voice did not say whether the task may start. The person does then.
    pub(in crate::native_agent) fn advance_gate(&mut self, now: Instant) {
        if !self.controls.gate_over(now) {
            return;
        }
        if let Some(mut task) = self.task.take() {
            task.epoch = self.controls.standing(&task.id).epoch;
            if self.halt(&mut task, Holder::Button, UNANSWERED) {
                self.task = Some(task);
            }
        }
    }

    pub(in crate::native_agent) fn pause_for_input(&mut self) {
        if !self.watching_input(true) {
            return;
        }
        if let Some(mut task) = self.task.take() {
            let voice = task.held.is_some_and(|by| by != Holder::Button);
            if self.pause_by(&mut task, Holder::Hands, if voice { TOUCHED_IN_VOICE } else { TOUCHED }) {
                self.task = Some(task);
            }
        }
    }

    pub(super) fn pause(&mut self, task: &mut Task, reason: &str) -> bool {
        self.pause_by(task, Holder::Button, reason)
    }

    pub(super) fn pause_by(&mut self, task: &mut Task, by: Holder, reason: &str) -> bool {
        // Hands take over a spoken pause, also one that voice just ended, and
        // only then is a paused task told again.
        if task.paused && !self.controls.may_take_over(by) {
            return true;
        }
        task.epoch = self.controls.hold(by);
        self.halt(task, by, reason)
    }

    /// Drop what a hold ends. The record already says who holds the task.
    fn halt(&mut self, task: &mut Task, by: Holder, reason: &str) -> bool {
        let once = task.locating();
        if once && !task.paused && !task.untouched() {
            // One permission covers one look at one window, or the clicks on
            // what it showed. A look or click cut off is never made again.
            self.end(task, INTERRUPTED);
            return false;
        }
        if matches!(task.route, Route::PlannerConsent(..)) && task.adrift() {
            self.end(task, INTERRUPTED);
            return false;
        }
        // One that already waits for Resume stays where it is.
        let waits = once && task.paused;
        let question = if once && !waits { task.take_question() } else { None };
        if let Route::Script { next, delay, .. } = &mut task.route {
            *delay = None;
            if task.waiting.is_some() || matches!(task.deferred.as_deref(), Some(Deferred::Ask(_))) {
                *next = next.saturating_sub(1);
            }
        }
        // Discard the question, a delayed read and its timer. Resume needs a
        // fresh read. A request under way was cut and counted before this.
        self.rest_walk(task);
        if !waits {
            let sentence = task.keep_sentence();
            self.clear(task, "not_run", INTERRUPTED);
            task.deferred = sentence.or_else(|| question.map(|prompt| Box::new(Deferred::Ask(prompt))));
        }
        // Hands that pause are in the window they want. A pause that is over
        // already needs no other window either.
        if matches!(by, Holder::Button | Holder::Voice) && self.controls.standing(&task.id).holder.is_some() {
            self.return_at_pause(task);
        }
        task.paused = true;
        task.hold();
        task.held = Some(by);
        self.event(task, "paused", json!({"reason":reason,"resumable":true}));
        true
    }

    // The service named a time to wait. Nobody ends the pause before that.
    fn must_wait(&self, task: &Task) -> bool {
        let wait = task.review.as_ref().and_then(|review| review.blocked(Instant::now()));
        let Some(reason) = wait.filter(|_| task.paused) else {
            return false;
        };
        self.event(task, "paused", json!({"reason":reason,"resumable":true}));
        true
    }

    /// The person pressed Resume.
    pub(super) fn resume(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        if self.must_wait(task) {
            return true;
        }
        let epoch = self.controls.resume();
        task.log.pressed_resume();
        self.go_on(task, epoch, cancelled)
    }

    /// The hold with this number is over, whoever ended it. The record has
    /// that already, and perhaps a newer hold.
    fn go_on(&mut self, task: &mut Task, epoch: u64, cancelled: &Arc<AtomicBool>) -> bool {
        if !task.paused {
            // Only the hold of speaking ended. `settle` then goes on.
            if task.epoch == epoch {
                return true;
            }
            // A pause came and went before the session looked. It cut a
            // request or a look, and an open question belongs to before it.
            if !self.halt(task, Holder::Voice, reason(Holder::Voice)) {
                return false;
            }
        }
        if self.must_wait(task) {
            return true;
        }
        task.epoch = epoch;
        let asks = task.changes.needs_consent() || self.dry_plan() || task.deferred.is_some();
        if task.step_waits() && !task.changes.needs_consent() && task.deferred.is_none() {
            // Nothing was under way but the person's own step. The next look asks.
            (task.paused, task.held) = (false, None);
            task.step_again(cancelled);
            self.simple(task, "resumed");
            return true;
        }
        // A fresh read is the only proposal allowed after a pause.
        // Never retain an approval or repeat the proposed input.
        let next = match &mut task.route {
            Route::Model(planner) if !asks => match planner.resume() {
                Ok(next) => Some(next),
                Err(reason) => {
                    self.end(task, reason);
                    return false;
                }
            },
            _ => None,
        };
        (task.paused, task.held) = (false, None);
        self.simple(task, "resumed");
        if task.deferred.is_some() {
            self.release(task, cancelled)
        } else if task.drive() {
            self.simple(task, "thinking");
            true
        } else if self.fake {
            self.script(task, cancelled)
        } else if let Some(next) = next {
            self.look_again(task, next, cancelled)
        } else {
            self.consent(task)
        }
    }

    pub(super) fn look_again(&mut self, task: &mut Task, next: Resumed, cancelled: &Arc<AtomicBool>) -> bool {
        match next {
            Resumed::Read(read) => self.offer(task, None, None, read, cancelled),
            Resumed::Ask => self.ask_again(task),
        }
    }

    // The model was asked before any window was read, and the answer was cut
    // off. Whether it got the task is unknown, so the person decides again.
    fn ask_again(&mut self, task: &mut Task) -> bool {
        let Route::Model(planner) = &mut task.route else {
            return self.consent(task);
        };
        task.notes = planner.take_notes();
        planner.forget_steps();
        let (goal, recap) = planner.request_again();
        // The first question names exactly what is sent. Ask it again for the
        // same request, and keep the conversation and its budget meanwhile.
        let route = std::mem::replace(&mut task.route, Route::PlannerConsent(goal, recap));
        // Not the first look at an unnamed window, which has its own question.
        task.steps = usize::MAX;
        let keep = self.consent(task);
        (task.steps, task.guided, task.route) = (0, 0, route);
        keep
    }

    /// The person agreed to ask the model again.
    pub(super) fn asked_again(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        if let Route::Model(planner) = &mut task.route {
            planner.set_notes(task.notes.take());
        }
        self.plan(task, None, None, cancelled)
    }

    /// A search or a single look that asked nothing but its first questions can
    /// wait like any other task. `None` leaves the command to its own rules.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn once_waits(&mut self, task: &mut Task, msg: &Value, cancelled: &Arc<AtomicBool>) -> Option<bool> {
        let kind = msg["type"].as_str()?;
        if kind != "input_settings" && msg["task"] != task.id {
            return None;
        }
        match kind {
            // Like for any task, the background mode is no switch to wait for.
            "input_settings" if msg["background"] == true => None,
            "resume" if task.paused || task.held.is_some() => Some(self.resume(task, cancelled)),
            // The question it belongs to was taken back.
            "answer" if task.paused => Some(true),
            "pause" if task.paused || task.untouched() => Some(self.pause(task, HOLDING)),
            "input_settings" if task.paused => Some(true),
            "input_settings" if task.untouched() => {
                Some(self.pause_for_review(task, "Settings changed. Resume to review the next step."))
            }
            _ => None,
        }
    }

    /// A model request ended without an answer that may be used. Count it.
    /// The control that cut it is next in the mailbox.
    pub(super) fn cut_off(&mut self, task: &mut Task) -> bool {
        if let Route::Model(planner) = &mut task.route {
            planner.cut_off();
            task.cut_note = planner.cut_note();
        }
        task.observation = None;
        true
    }

    /// The model could not go on. If its answer only proposed nothing, it may answer again, a few times in a row. The
    /// person sees why, and nothing is read or sent without the usual question.
    pub(super) fn unused_answer(&mut self, task: &mut Task, reason: &'static str, cancelled: &Arc<AtomicBool>) -> bool {
        let next = match &mut task.route {
            Route::Model(planner) if task.refusals < REFUSALS => {
                planner.answer_again().map(|next| (next, planner.unused_note()))
            }
            _ => None,
        };
        let Some((next, note)) = next else {
            self.end(task, reason);
            return false;
        };
        self.invalidate(task);
        task.refusals += 1;
        match next {
            Resumed::Read(_) => task.refused = Some(reason),
            Resumed::Ask => task.cut_note = Some(note),
        }
        let keep = self.look_again(task, next, cancelled);
        // A look that a guide may take without a question has nobody to tell.
        task.refused = None;
        keep
    }

    /// A step was cut before the desktop got it. Only a model may choose again.
    pub(super) fn cut_short(
        &mut self,
        task: &mut Task,
        id: Option<&str>,
        cancelled: &AtomicBool,
        reason: &str,
    ) -> bool {
        if matches!(task.route, Route::Model(_)) && interrupted(cancelled) {
            self.invalidate(task);
            return true;
        }
        self.refuse(task, id, reason)
    }

    /// While it lives, a step goes no further once the person speaks.
    pub(super) fn ears(&self) -> input_monitor::Listening {
        let controls = self.controls.clone();
        input_monitor::listen(move || !controls.free())
    }

    /// The step certainly sent no input: it was refused before the driver could
    /// act, or it was a read. Drop the observation and keep the task. A model
    /// is told and may look again a few times, each with its own question.
    pub(super) fn not_sent(
        &mut self,
        task: &mut Task,
        id: Option<&str>,
        reason: &'static str,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        if interrupted(cancelled) || self.fake || !matches!(task.route, Route::Model(_)) {
            return self.cut_short(task, id, cancelled, reason);
        }
        self.invalidate(task);
        if task.look_later() {
            return true;
        }
        task.end_leave();
        // The person spoke first. The step is no mistake of the model, and certainly did not begin.
        let spoken = reason == input_monitor::SPOKEN;
        task.refusals += u8::from(!spoken);
        let Route::Model(planner) = &mut task.route else {
            return false;
        };
        let editing = planner.editing();
        let whole = task.apart || spoken;
        if editing && whole {
            // The person got in the way of it. It never began, so it is no
            // part of the edits that the question named.
            task.background_edits = task.background_edits.saturating_sub(1);
        }
        let next = if task.refusals > REFUSALS || (editing && !whole) {
            Err(reason)
        } else {
            planner.step_not_sent(reason).map_err(|_| reason)
        };
        match next {
            Ok(next) => {
                task.refused = Some(reason);
                self.look_again(task, next, cancelled)
            }
            Err(reason) => {
                self.end(task, reason);
                false
            }
        }
    }

    // One command from the voice worker of this process. Nobody else can put
    // one in the queue, and the page cannot forge the wake.
    pub(super) fn control(&mut self, cancelled: &Arc<AtomicBool>) {
        let Some(request) = self.controls.next_request() else {
            return;
        };
        let Some(mut task) = self.task.take_if(|task| task.id == request.task()) else {
            return;
        };
        let keep = match request {
            Request::Follow { .. } => true,
            // Whoever paused the task since then decides when it goes on.
            Request::Resume { epoch, .. } => {
                let holder = self.controls.standing(&task.id).holder;
                !matches!(holder, None | Some(Holder::VoiceSoft)) || self.go_on(&mut task, epoch, cancelled)
            }
        };
        if keep {
            self.task = Some(task);
        }
    }

    fn withdraw_or_stop(&mut self, task: &mut Task, withdrawn: bool) {
        if !withdrawn {
            self.keep_words(task);
        }
        self.clear(task, "stopped", "Stopped.");
        if withdrawn {
            self.seat.forget();
            self.event(task, "stopped", json!({"withdrawn":true}));
        } else {
            self.stopped(task);
        }
    }

    /// Run after every command and poll: a lost wake loses no hold or stop.
    pub(super) fn settle(&mut self, adrift: bool, cancelled: &Arc<AtomicBool>) {
        if let Some(mut task) = self.task.take() {
            if self.settled(&mut task, adrift, cancelled) {
                self.task = Some(task);
            }
        }
        if self.task.is_none() {
            self.return_at_end();
        }
        self.publish();
    }

    fn settled(&mut self, task: &mut Task, adrift: bool, cancelled: &Arc<AtomicBool>) -> bool {
        task.drop_old_picture();
        if let Some(withdrawn) = self.controls.stopped(&task.id) {
            self.withdraw_or_stop(task, withdrawn);
            return false;
        }
        let Standing { holder, epoch, pending } = self.controls.standing(&task.id);
        match holder {
            Some(Holder::VoiceSoft) if !task.paused && task.held.is_none() => {
                task.held = Some(Holder::VoiceSoft);
                self.event(task, "paused", json!({"reason":HOLDING,"resumable":true}));
                true
            }
            Some(by) if by != Holder::VoiceSoft && task.held != Some(by) => {
                task.epoch = epoch;
                self.halt(task, by, reason(by))
            }
            // A pause came and went. What ends it is next in the mailbox, or
            // was lost, and then only the person goes on.
            None if !task.paused && task.epoch != epoch => pending || self.pause(task, INTERRUPTED),
            None if !task.paused && task.held.take().is_some() => {
                self.simple(task, "resumed");
                self.release(task, cancelled)
            }
            // Voice let the task begin, or a hold ended before the session saw
            // it. What was put off for it has nobody else to bring it back.
            None if !task.paused && task.deferred.is_some() && self.controls.free() => self.release(task, cancelled),
            // Whoever cut the request did not take the task over.
            None if adrift && task.adrift() => self.pause(task, INTERRUPTED),
            _ => true,
        }
    }

    pub(in crate::native_agent) fn settle_after_poll(&mut self, adrift: bool) {
        let token = self.controls.token().clone();
        self.settle(adrift, &token);
    }

    /// Whether the overlay shows this task as paused.
    pub(in crate::native_agent) fn holds(&self, id: &Value) -> bool {
        self.task
            .as_ref()
            .is_some_and(|task| task.held.is_some() && id == task.id.as_str())
    }

    pub(in crate::native_agent) fn runs(&self, id: &Value) -> bool {
        self.task.as_ref().is_some_and(|task| id == task.id.as_str())
    }

    /// A press starts a task, answers its question or lets it go on. What the
    /// hand does right after it is part of the press.
    pub(in crate::native_agent) fn let_go_by(&self, command: &Value) -> bool {
        match (command["type"].as_str(), &self.task) {
            (Some("start" | "drive"), None) => true,
            (Some("follow_up"), None) => command["steer"] != true,
            (Some("resume"), Some(_)) => self.holds(&command["task"]),
            (Some("answer"), Some(task)) => {
                command["task"] == task.id && task.waiting.as_ref().is_some_and(|prompt| command["id"] == prompt.id)
            }
            _ => false,
        }
    }

    pub(in crate::native_agent) fn adrift(&self) -> bool {
        self.task.as_ref().is_some_and(Task::adrift)
    }

    fn publish(&self) {
        let task = self.task.as_ref();
        self.controls.sync(
            task.map(|task| task.id.as_str()),
            task.and_then(|task| task.waiting.as_ref()).map(|p| p.id.as_str()),
            task.is_some_and(|task| task.paused),
            task.is_some_and(|task| task.review.is_some()),
        );
        if let Some(task) = task {
            self.controls.profile(self.words_may_leave(), self.steerable(task));
        }
    }

    /// Admit nothing while someone holds the task. The work waits instead.
    pub(super) fn held_back(&mut self, task: &mut Task, work: Deferred) -> bool {
        task.deferred = Some(Box::new(work));
        task.hold();
        true
    }

    fn release(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        // The window may have changed during a long sentence. A model then
        // gets a new look, which is asked for, and never an old image.
        let old = task.look_is_old();
        task.walk_on(cancelled);
        match task.deferred.take().map(|work| *work) {
            None => true,
            Some(Deferred::Plan { .. } | Deferred::Ask(_)) if old && matches!(task.route, Route::Model(_)) => {
                self.invalidate(task);
                let Route::Model(planner) = &mut task.route else {
                    return false;
                };
                match planner.resume() {
                    Ok(next) => self.look_again(task, next, cancelled),
                    Err(reason) => {
                        self.end(task, reason);
                        false
                    }
                }
            }
            Some(Deferred::Plan { feedback, image }) => self.plan(task, feedback.as_deref(), image, cancelled),
            Some(Deferred::Ask(prompt)) => {
                let issued = prompt.issued;
                let keep = self.ask(task, prompt.kind, prompt.question);
                #[cfg(all(windows, feature = "native-runtime"))]
                if keep && task.locating() {
                    task.keep_deadline(issued);
                }
                let _ = issued;
                keep
            }
            Some(Deferred::Step(msg)) => self.step(task, &msg, cancelled),
            Some(Deferred::Script) => self.script(task, cancelled),
            Some(Deferred::Sentence(sentence)) => self.sentence_ends(task, sentence, cancelled),
        }
    }

    /// A yes that falls into a hold opens nothing. The same question comes
    /// again, with a new id, once the hold ends. A no is always a no. `counts`
    /// is what else a yes needs, and only a yes that counts is told to voice.
    pub(super) fn yes_is_void(&mut self, id: &str, allow: bool, counts: bool) -> bool {
        !self.controls.answered(id, allow && counts) && allow
    }
}

pub(super) fn wake(msg: &Value) -> bool {
    msg["type"] == WAKE && msg.get("dir").is_none()
}

#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod tests;
