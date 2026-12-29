//! The one task that `VAYUN_TASK_POLICY` allows, with its follow-ups. The model asks for a read of the one app, the
//! person answers in Vayun, and the model goes on with what the read showed. Every read has a question of its own in
//! the policy's words, also in Guide and Dry run. There is no input here, no other app and no other destination.
use super::super::planner::policy::{Reply, Talk};
use super::*;
use crate::native_agent::{desktop, policy, policy_worker};
use crate::task_policy::{ReadView, BLOCKED};

const FRONT: &str = "Bring the app to the front, then press Resume.";
const NO_CONTROLS: &str = "The window reports no controls, so there is no accessibility text. Nothing was shared.";
const PIXELS_ONLY: &str = "Visible pixels only is on, so no accessibility text can be read. Nothing was shared.";
const DECLINED: &str = "The person said no to this read. Do not ask for it again.";
/// How often the model may ask without getting a read, before one succeeds again.
const REFUSALS: u8 = 3;

/// What the open question is about, or the next one after a pause.
enum Step {
    /// The request goes to the model.
    Send,
    /// The call as the model wrote it, and what it reads.
    Read(String, ReadView),
}

/// It lasts as long as its worker, so a follow-up goes on in the same conversation.
pub(super) struct Reads {
    gate: policy::Session,
    talk: Option<Talk>,
    next: Step,
    refused: u8,
}

impl Reads {
    pub(super) fn new(gate: policy::Session) -> Box<Self> {
        Box::new(Self {
            gate,
            talk: None,
            next: Step::Send,
            refused: 0,
        })
    }

    /// No approval outlives the question it was for, and a person's time is not the task's.
    pub(super) fn rest(&mut self) {
        self.gate.revoke();
        if let Some(talk) = &mut self.talk {
            talk.hold();
        }
    }

    fn action(&self, view: ReadView) -> Value {
        json!({"version":1,"kind":"read","app":self.gate.app(),"view":view.name()})
    }

    fn question(&mut self, words: Option<String>) -> Result<String, &'static str> {
        let origin = self.gate.origin().to_owned();
        let app = self.gate.app().to_owned();
        let talk = self.talk.as_mut().ok_or(BLOCKED)?;
        talk.hold();
        let model = talk.model().to_owned();
        let Step::Read(raw, view) = &self.next else {
            let mut also = Vec::new();
            if talk.continues() {
                also.push("the earlier requests and answers of this task".to_owned());
            }
            match talk.holds() {
                [true, true] => also.push("the last approved text and picture".into()),
                [true, false] => also.push("the last approved text".into()),
                [false, true] => also.push("the last approved picture".into()),
                [false, false] => {}
            }
            if let Some(notes) = talk.notes() {
                also.push(format!("{} saved note(s) for {app}", hosted::note_count(notes)));
            }
            let also = match also.as_slice() {
                [] => String::new(),
                _ => format!(" with {}", also.join(", ")),
            };
            let changed = words.map(|words| format!("{words} ")).unwrap_or_default();
            return Ok(format!(
                "{changed}Send this request{also} to {model} at {origin}? Up to {MAX_TURNS} requests can follow for it. \
                 The server may retain or forward them. The model can only ask to read {app}, and each read has its own \
                 question. No input."
            ));
        };
        let title = self.gate.ask(raw)?;
        let what = match view {
            ReadView::Tree => {
                "the names, values and places of the controls in its front window. Password fields give no value"
            }
            ReadView::Image => "one picture of its front window",
        };
        Ok(format!(
            "{title}? This is {what}. {model} gets it with the next request, and it stays in this conversation until a \
             newer one takes its place. The server may retain or forward it. Read only. No input."
        ))
    }
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn by_policy(&self) -> bool {
        self.invocation.args.iter().any(|flag| flag == policy_worker::FLAG)
    }

    pub(super) fn policy_start(
        &mut self,
        task: &mut Task,
        msg: &Value,
        refused: Option<&'static str>,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        match self.policy_begin(task, msg, refused, cancelled) {
            Ok(()) => {
                self.mode = task.mode.clone();
                self.simple(task, "thinking");
                self.tell_voice(task, &msg["text"]);
                self.policy_question(task)
            }
            Err(reason) => {
                self.end(task, reason);
                false
            }
        }
    }

    fn policy_begin(
        &mut self,
        task: &mut Task,
        msg: &Value,
        refused: Option<&'static str>,
        cancelled: &AtomicBool,
    ) -> Result<(), &'static str> {
        if let Some(reason) = refused {
            return Err(reason);
        }
        if self.private
            || self.local_bar.is_none()
            || self.fake
            || self.cloud.is_some()
            || self.dry_handoff
            || self.captures.is_some()
            || !policy_worker::admitted(msg, &task.mode)
            || interrupted(cancelled)
        {
            return Err(BLOCKED);
        }
        let goal = msg["text"].as_str().ok_or(BLOCKED)?;
        let (model, _) = policy_worker::model(&self.invocation).ok_or(BLOCKED)?;
        let reads = self.policy.as_mut().ok_or(BLOCKED)?;
        if [goal, model, reads.gate.app()]
            .iter()
            .any(|text| self.scrubber.text(text) != **text)
        {
            return Err("Remove sensitive data from the task before planning.");
        }
        // Core sends the notes of the shared app and of no other.
        let app = reads.gate.app().to_lowercase();
        let notes = task.notes.take();
        let others = |notes: &Value| {
            notes
                .as_object()
                .is_none_or(|n| n.keys().any(|name| name.to_lowercase() != app))
        };
        if notes.as_deref().is_some_and(others) {
            return Err(BLOCKED);
        }
        if msg["type"] == "follow_up" {
            reads.gate.follow(&task.id)?;
        } else {
            reads.gate.start(&task.id)?;
        }
        if reads.talk.is_none() {
            reads.talk = Some(Talk::new(&self.invocation, &reads.gate)?);
        }
        let talk = reads.talk.as_mut().ok_or(BLOCKED)?;
        talk.ask(goal, &task.mode, notes);
        (reads.next, reads.refused) = (Step::Send, 0);
        Ok(())
    }

    /// The question of the next step, also after a pause. Nothing that was allowed before counts for it.
    pub(super) fn policy_question(&mut self, task: &mut Task) -> bool {
        let words = task.changes.notice();
        let next = self.policy.as_mut().ok_or(BLOCKED).and_then(|reads| {
            let question = reads.question(words)?;
            Ok((matches!(reads.next, Step::Read(..)), question))
        });
        match next {
            Ok((read, question)) => self.confirmation(task, Approval::Policy { read }, question),
            Err(reason) => {
                self.end(task, reason);
                false
            }
        }
    }

    pub(super) fn policy_command(&mut self, task: &mut Task, msg: &Value, cancelled: &Arc<AtomicBool>) -> bool {
        let kind = if msg["dir"] == "command" {
            msg["type"].as_str().unwrap_or_default()
        } else {
            ""
        };
        match kind {
            "answer" => self.policy_answer(task, msg, cancelled),
            "pause" => self.pause(task, hold::HOLDING),
            "resume" => self.resume(task, cancelled),
            "stop" => {
                self.clear(task, "stopped", "Stopped.");
                self.simple(task, "stopped");
                false
            }
            "follow_up" if msg["steer"] == true => self.policy_change(task, msg.clone(), cancelled),
            // The mode is only wording here: the policy reads and nothing else. The next request takes it.
            "input_settings" | "set_mode" if msg["background"] != true => {
                self.pause_for_review(task, "Settings changed. Resume to review the next step.")
            }
            _ => {
                self.end(task, BLOCKED);
                false
            }
        }
    }

    fn policy_answer(&mut self, task: &mut Task, msg: &Value, cancelled: &Arc<AtomicBool>) -> bool {
        // An answer to another question, or to one that a pause took back, says nothing.
        let Some(prompt) = task.waiting.take_if(|prompt| msg["id"] == prompt.id && !task.paused) else {
            return true;
        };
        // The control that cut this comes next.
        if cancelled.load(Ordering::Acquire) {
            task.waiting = Some(prompt);
            return true;
        }
        let said = msg["allow"] == true;
        let allow = said
            && !self.private
            && input_monitor::armed()
            && !interrupted(cancelled)
            && prompt.issued.elapsed() < expiry::LIFETIME;
        if self.yes_is_void(&prompt.id, said, allow) {
            return self.held_back(task, hold::Deferred::Ask(prompt));
        }
        let Some(reads) = &mut self.policy else { return false };
        match &reads.next {
            Step::Send if allow => {
                task.changes.consented();
                self.policy_turn(task, cancelled)
            }
            Step::Read(_, view) if allow => {
                let view = *view;
                match reads.gate.answer(true) {
                    Ok(_) => self.policy_look(task, view, cancelled),
                    Err(reason) => {
                        self.end(task, reason);
                        false
                    }
                }
            }
            // As in the bridge the model hears of a no to one read, and answers from what it has.
            Step::Read(..) if !said && !interrupted(cancelled) => {
                let _ = reads.gate.answer(false);
                reads.next = Step::Send;
                match self.policy_refuses(DECLINED) {
                    Ok(()) => self.policy_turn(task, cancelled),
                    Err(reason) => {
                        self.end(task, reason);
                        false
                    }
                }
            }
            _ => {
                self.clear(task, "stopped", "Stopped.");
                self.simple(task, "stopped");
                false
            }
        }
    }

    /// The approved read. Its approval is used up, whatever comes of it.
    fn policy_look(&mut self, task: &mut Task, view: ReadView, cancelled: &Arc<AtomicBool>) -> bool {
        let Some(reads) = &self.policy else {
            self.end(task, BLOCKED);
            return false;
        };
        let action = reads.action(view);
        let title = format!("Read {} ({})", reads.gate.app(), view.name());
        task.steps += 1;
        self.event(task, "step", json!({"title":title, "n":task.steps, "dry":false}));
        let seen = self.policy_seen(view, &action, cancelled);
        if interrupted(cancelled) {
            return true;
        }
        let Some(reads) = &mut self.policy else { return false };
        match seen {
            // Now it is with the conversation, so a cut request asks to send that again.
            Ok(()) => (reads.next, reads.refused) = (Step::Send, 0),
            Err(NO_CONTROLS) => {
                reads.next = Step::Send;
                if let Err(reason) = self.policy_refuses(NO_CONTROLS) {
                    self.end(task, reason);
                    return false;
                }
            }
            Err(reason) if desktop::behind(reason) => return self.pause(task, FRONT),
            Err(reason) => {
                self.end(task, reason);
                return false;
            }
        }
        self.policy_turn(task, cancelled)
    }

    fn policy_seen(&mut self, view: ReadView, action: &Value, cancelled: &Arc<AtomicBool>) -> Result<(), &'static str> {
        let reads = self.policy.as_mut().ok_or(BLOCKED)?;
        let talk = reads.talk.as_mut().ok_or(BLOCKED)?;
        let app = reads.gate.app();
        Desktop::wait_for_bar(cancelled)?;
        // A picture never needs a control.
        let door = if view == ReadView::Image {
            Door::Closed
        } else {
            self.door
        };
        // A fresh one for each read. It keeps no window that an input could be for.
        let mut fresh = Desktop::with_door(&self.invocation.cwd, door);
        #[cfg(test)]
        let desktop = self.desktop.as_mut().unwrap_or(&mut fresh);
        #[cfg(not(test))]
        let desktop = &mut fresh;
        match view {
            ReadView::Image => {
                let (_, image) = desktop.private_image(app, action, cancelled)?;
                talk.see_picture(image)
            }
            ReadView::Tree => {
                // Recognized text is no accessibility text, and the policy names only that.
                let list = desktop.controls_only(app, action, cancelled)?.ok_or(NO_CONTROLS)?;
                talk.see_text(list.scrubbed(|text| self.scrubber.text(text)))
            }
        }
    }

    /// One approved request to the model, and more while it asks for what the policy does not have.
    pub(super) fn policy_turn(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        loop {
            if interrupted(cancelled) {
                // Not sent. The control that cut it comes next.
                return true;
            }
            if !self.controls.free() {
                if let Some(reads) = &mut self.policy {
                    reads.rest();
                }
                let (feedback, image) = (None, None);
                return self.held_back(task, hold::Deferred::Plan { feedback, image });
            }
            self.simple(task, "thinking");
            let reply = self.policy_reply(cancelled);
            if interrupted(cancelled) {
                // Whether the model got it is unknown, so the same request is asked for again.
                return true;
            }
            match reply {
                Ok(Reply::Done(answer)) => {
                    if let Some(talk) = self.policy.as_mut().and_then(|reads| reads.talk.as_mut()) {
                        talk.close(Some(&answer));
                    }
                    let said = match task.mode.as_str() {
                        "dry" => format!("Dry run only. No input was sent.\n{answer}"),
                        _ => answer,
                    };
                    self.done(task, &said);
                    return false;
                }
                Ok(Reply::Read(call)) => match self.policy_read(call.to_string()) {
                    Ok(true) => return self.policy_question(task),
                    Ok(false) => {}
                    Err(reason) => {
                        self.end(task, reason);
                        return false;
                    }
                },
                Err(reason) => {
                    self.end(task, reason);
                    return false;
                }
            }
        }
    }

    /// Whether the proposed call may be asked. The model hears of one that may not, a few times in a row.
    fn policy_read(&mut self, raw: String) -> Result<bool, &'static str> {
        let closed = self.door.closed();
        let reads = self.policy.as_mut().ok_or(BLOCKED)?;
        let why = match reads.gate.checked(&raw) {
            Ok(ReadView::Tree) if closed => PIXELS_ONLY,
            Ok(view) => {
                reads.next = Step::Read(raw, view);
                return Ok(true);
            }
            Err(reason) => reason,
        };
        self.policy_refuses(why)?;
        Ok(false)
    }

    /// The model hears why it got nothing, a few times and no more.
    fn policy_refuses(&mut self, why: &'static str) -> Result<(), &'static str> {
        let reads = self.policy.as_mut().ok_or(BLOCKED)?;
        reads.refused += 1;
        if reads.refused > REFUSALS {
            return Err(why);
        }
        reads.talk.as_mut().ok_or(BLOCKED)?.refused(why);
        Ok(())
    }

    fn policy_reply(&mut self, cancelled: &AtomicBool) -> Result<Reply, &'static str> {
        let allowed = self.local_bar.clone();
        let talk = self
            .policy
            .as_mut()
            .and_then(|reads| reads.talk.as_mut())
            .ok_or(BLOCKED)?;
        // Notes that were changed or turned off since then stay here.
        let current = |notes: &Value| allowed.as_ref().is_some_and(|allowed| allowed(notes));
        if talk.notes().is_some_and(|notes| !current(notes)) {
            talk.drop_notes();
        }
        #[cfg(test)]
        if let Some(model) = &mut self.scripted {
            return talk.next_scripted(model, cancelled);
        }
        talk.next(cancelled)
    }

    /// The person's change of the running request. It is asked again before the model gets it.
    fn policy_change(&mut self, task: &mut Task, mut msg: Value, cancelled: &AtomicBool) -> bool {
        let words = msg["text"].clone();
        if interrupted(cancelled) || self.policy_amend(task, &mut msg).is_none() {
            self.steered(task, &words, false);
            return self.pause_for_review(
                task,
                "Change not applied. Resume the original task or stop to start again.",
            );
        }
        self.clear(task, "not_run", INTERRUPTED);
        self.steered(task, &words, true);
        task.paused || self.policy_question(task)
    }

    fn policy_amend(&mut self, task: &mut Task, msg: &mut Value) -> Option<()> {
        // Its notes add nothing: this task has those of its one app.
        self.consume_notes(msg).ok()?;
        let text = steering::instruction(crate::native_agent::reply::language(&self.invocation)?.tag(), msg)?;
        if self.scrubber.text(text) != text {
            return None;
        }
        let reads = self.policy.as_mut()?;
        reads.talk.as_mut()?.change(text).then_some(())?;
        (reads.next, reads.refused) = (Step::Send, 0);
        task.changes.add(text);
        Some(())
    }
}
