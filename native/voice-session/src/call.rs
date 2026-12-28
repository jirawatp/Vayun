//! What the model's one call for a sentence does. The person's transcript is what runs, never the model's text, and the
//! one table (`vayun_speech::policy::decide`) decides everything that has no words to run.

use serde_json::Value;
use vayun_realtime::port::{
    Call, Legacy, ANSWER, INTENT, LEGACY_INTENTS, PAUSE, RESUME, START_TASK, STEER, STOP, TAKES_TEXT,
};
use vayun_speech::policy::{Heard, State};

use crate::event::Event;
use crate::hands::{Held, World};
use crate::join::{follows, joined, whole};
use crate::model::{Done, Step};
use crate::output::{size, ConnId, Field, Send};
use crate::session::{Deferred, Flow, Session, Unchecked, Wait};
use crate::strings::{self, by_script, why_not};
use crate::turn::Turn;
use crate::words;

/// What the bar calls dropping a queued request.
const CANCEL_NEXT: &str = "cancel_next";
/// Requests that wait at most. Another one is refused aloud.
const MAX_QUEUED: usize = 20;

/// One call, as the tools before `intent` name it. No Debug: it quotes the person.
pub(crate) struct Asked {
    pub link: ConnId,
    pub id: String,
    pub name: &'static str,
    /// The model's quote or text. It decides nothing: it is only compared with the transcript.
    pub text: String,
    /// It came with the `intent` tool. A call of the tools before it quotes no words: it may hold, never go on.
    pub ear: bool,
    /// The whole sentence, when the call asks for exactly it as a new request. Only while nothing may start by itself.
    pub draft: Option<String>,
}

impl Asked {
    pub fn name_of(call: &Call) -> &'static str {
        if call.name != INTENT {
            return LEGACY_INTENTS
                .into_iter()
                .find(|known| *known == call.name)
                .unwrap_or("other");
        }
        match Legacy::parse(&call.args) {
            Some(legacy) => legacy.tool(),
            // Its fields are not what the tool's schema says: it runs nothing, and the person is told.
            None => match call.args.get("kind").and_then(Value::as_str) {
                Some("request") => START_TASK,
                Some("change") => STEER,
                Some("answer") => ANSWER,
                _ => INTENT,
            },
        }
    }

    pub fn read(link: ConnId, call: &Call, draft: Option<String>) -> Self {
        let name = Self::name_of(call);
        let field = if call.name == INTENT { "evidence" } else { "text" };
        let text = call.args.get(field).and_then(Value::as_str).unwrap_or_default();
        Self {
            link,
            id: call.call_id.clone(),
            name,
            text: if TAKES_TEXT.contains(&name) {
                text.trim().to_owned()
            } else {
                String::new()
            },
            ear: call.name == INTENT,
            draft,
        }
    }
}

/// A call that acts on its sentence. No Debug: it holds the person's words.
pub(crate) struct Acting {
    pub asked: Asked,
    pub n: u32,
    pub name: &'static str,
    /// The sentence's transcript.
    pub heard: String,
    /// What runs: the transcript, with what it answers, follows or belongs to.
    pub words: String,
    /// The person's own words of it.
    pub said: String,
    /// The task it was said in ended, and none has begun since.
    pub carried: bool,
    /// The rest of a request whose task just began.
    pub rest: bool,
    pub corrects: bool,
}

impl Session {
    /// The reply in progress is the oldest unanswered sentence's, and it may make one call: anything after that call's
    /// result is the model answering itself. One to a sentence the person has spoken over may still hold the task and
    /// ask for work in their words, never let it go on or answer a card.
    pub(crate) fn call_go(&mut self, w: &mut World<'_>, asked: Asked, flow: &mut Flow) -> Option<Wait> {
        if self.link != Some(asked.link) {
            self.drop_call(asked.name, "from_a_closed_connection");
            return None;
        }
        let Some(n) = self.pending.front().copied().filter(|_| self.on) else {
            self.refuse(&asked, asked.name, strings::DROPPED_NOT_SPOKEN, "not_spoken");
            return None;
        };
        let turn = self.turns.get(n);
        let mut name = asked.name;
        let over = self.turn != Some(n);
        let asks_nothing = name == INTENT
            && turn
                .intent
                .as_ref()
                .is_some_and(|i| ["ack", "question", "chat", "unclear"].contains(&i.kind));
        let mut why = if name == "other" {
            (strings::UNKNOWN_CALL, "unknown_call")
        } else if turn.task_epoch != self.epoch {
            (strings::OTHER_TASK, "other_task")
        } else if turn.playback_only {
            (strings::SPOKEN_OVER, "spoken_over")
        } else if turn.called {
            (strings::ONE_CALL, "one_call")
        } else if over && ![STOP, PAUSE, START_TASK, STEER].contains(&name) && !asks_nothing {
            (strings::SPOKEN_OVER, "spoken_over")
        } else if name == ANSWER && !self.answers {
            (strings::ANSWERS_OFF, "answers_off")
        } else {
            ("", "")
        };
        // Said while the task changed: a request is never dropped without a word.
        let (mut carried, mut rest) = (false, false);
        if why.0 == strings::OTHER_TASK && Self::takes_text(name) && !turn.playback_only && !turn.called {
            if self.rest_of_started(w, turn) {
                (why, name, rest) = (("", ""), STEER, true);
            } else if w.hands.running() {
                if name == START_TASK {
                    why = ("", ""); // another task runs: it is queued behind it
                }
            } else if self.epoch == turn.task_epoch + 1 && !words::blank(&w.hands.last_request()) {
                // After a stop there is no last request: what was said then starts nothing.
                (why, name, carried) = (("", ""), START_TASK, true);
            }
        }
        // A request whose first words began the task that runs is that task's: it gets the whole sentence.
        if turn.early && turn.task_epoch == self.epoch && w.hands.running() && name == START_TASK && why.0.is_empty() {
            name = STEER;
        }
        let heard = turn.heard();
        self.turns.at(n).called = true;
        if !why.0.is_empty() {
            if why.0 == strings::OTHER_TASK && Self::takes_text(name) {
                self.tell_other_task(name, heard);
            }
            self.refuse(&asked, name, why.0, why.1);
            return None;
        }
        let confirms = self.for_now(n, &heard) && self.confirms(n, &heard);
        let act = Acting {
            asked,
            n,
            name,
            words: heard.clone(),
            said: heard.clone(),
            heard: heard.clone(),
            carried,
            rest,
            corrects: false,
        };
        flow.steps.push(Step::CallChecked(Box::new(act)));
        if confirms {
            flow.steps.push(Step::Confirm { n, heard });
        }
        None
    }

    fn refuse(&mut self, asked: &Asked, name: &'static str, why: &str, code: &'static str) {
        self.drop_call(name, code);
        self.result(asked, format!("ignored: {why}"));
    }

    fn tell_other_task(&mut self, name: &'static str, heard: String) {
        if heard.is_empty() {
            return self.alert(strings::SAY_AGAIN);
        }
        let lost = by_script(&heard, strings::LOST_ZH, strings::LOST_EN);
        self.alert(format!("{lost}: \u{201c}{heard}\u{201d}"));
        self.tell_intent(name, heard.clone(), heard, false, lost);
    }

    pub(crate) fn call_checked(&mut self, w: &mut World<'_>, mut act: Box<Acting>, flow: &mut Flow) -> Option<Wait> {
        let (n, name) = (act.n, act.name);
        if self.link != Some(act.asked.link) && !self.turns.get(n).confirmed {
            return None; // its sentence ended with the connection, and the person was told
        }
        if self.turns.get(n).confirmed {
            self.result(&act.asked, strings::ALREADY_DONE); // it was the yes to a number, whatever the model made of it
            return None;
        }
        if name == ANSWER {
            return self.model_answer(w, act, flow);
        }
        if !Self::takes_text(name) {
            if self.can_answer(n, &act.asked) {
                // Its first words may have begun a task that it does not ask for.
                flow.steps.push(Step::EarGo(act));
                flow.steps.push(Step::DropEarly(n));
                return None;
            }
            return self.ear_decides(w, act, flow);
        }
        let heard = act.heard.clone();
        let ear = self.turns.get(n).intent.as_ref().filter(|_| act.asked.ear);
        let which = ear.is_some_and(|i| i.needs_which);
        // A question back runs nothing, so it needs no words of the person's.
        if ear.is_some_and(|i| !i.needs_which && !words::grounded(&i.evidence, &heard)) {
            self.turns.at(n).note(name, false);
            self.mark_intent(n, name, false, &heard, vec![("why", Field::Code("not_grounded"))]);
            self.tell_intent(name, heard.clone(), heard.clone(), false, strings::NOT_CAUGHT);
            if heard.is_empty() && !w.hands.running() {
                self.alert(strings::SAY_AGAIN); // with a task, the end of the sentence says it
            }
            self.result(&act.asked, format!("not done: {}", strings::NOT_CAUGHT));
            return None;
        }
        let corrects = self.corrects(n, name, &heard);
        if !act.rest && !act.carried && corrects.is_none() && !heard.is_empty() {
            if let Some(target) = self.join_target(w, n) {
                flow.steps.push(Step::CallJoined(act));
                return self.join(w, n, target, &heard, flow);
            }
        }
        if act.asked.ear && name == STEER && !w.hands.running() && !act.carried {
            act.name = START_TASK; // a change with no task running is a new request
        }
        let mut question = which.then(|| by_script(&heard, strings::CLARIFY_ZH, strings::CLARIFY_EN).to_owned());
        if let Some(Unchecked { name, words, .. }) = corrects {
            // It goes with the request whose number it corrects.
            (act.name, act.words, act.corrects, question) = (name, joined(&words, &heard), true, None);
        }
        if question.is_some() && heard.is_empty() {
            // No words came for it: there is nothing for an answer to go on with, so nothing is asked.
            let quote = self.turns.get(n).intent.as_ref().map(|i| i.evidence.clone());
            let note = by_script(&quote.unwrap_or_default(), strings::SAY_AGAIN_ZH, strings::SAY_AGAIN);
            self.alert(note);
            let turn = self.turns.at(n);
            (turn.keep_hold, turn.loss_told) = (true, true);
            self.call_told(w, *act, Done::new(false, note, false), None);
            return None;
        }
        let (question, instruction) = self.asks_back(w, &act, question);
        if let Some(question) = question {
            // Nothing is passed on: the person is asked, and a running task stays held.
            let done = Done::new(false, question.clone(), false);
            self.call_told(w, *act, done, Some((question, instruction)));
            return None;
        }
        self.call_act(w, act, flow)
    }

    /// The request or change goes on, unless something said or heard since is against it.
    fn call_act(&mut self, w: &mut World<'_>, mut act: Box<Acting>, flow: &mut Flow) -> Option<Wait> {
        let (n, name, heard) = (act.n, act.name, act.heard.clone());
        let vague = self.vague.take();
        let answered = vague.filter(|v| v.n + 1 == n && v.epoch == self.turns.get(n).task_epoch && !heard.is_empty());
        let echo = self.echo(n);
        if echo || (answered.is_some() && words::syllables(&heard) < 2) {
            // The app's own words, or too short to answer "which one?". The question waits for a whole sentence.
            if let Some(mut vague) = answered {
                vague.n = n;
                self.vague = Some(vague);
            }
            let note = by_script(&heard, strings::SAY_AGAIN_ZH, strings::SAY_AGAIN);
            self.alert(note);
            let turn = self.turns.at(n);
            turn.keep_hold = true;
            turn.note(name, false);
            let why = if echo { "echo" } else { "too_short" };
            self.mark_intent(n, name, false, &heard, vec![("why", Field::Code(why))]);
            self.tell_intent(name, String::new(), heard, false, note);
            self.result(&act.asked, format!("not done: {note}"));
            return None;
        }
        if let Some(vague) = answered {
            act.words = joined(&vague.words, &heard);
        }
        act.said.clone_from(&act.words); // judged before the line that names the task it follows
        if act.carried {
            act.words = follows(&w.text.scrub(&w.hands.last_request()), &act.words);
        }
        if let Some(by) = self.started_by.as_ref().filter(|_| act.rest) {
            act.words = whole(&by.words, &heard);
        }
        let done = if self.stop_after(n) {
            // A pause or stop said after it, in any sentence: nothing it asked for starts, changes a task or waits.
            self.alert(format!("{}: \u{201c}{heard}\u{201d}", strings::STOPPED_AFTER));
            self.turns.at(n).loss_told = true;
            Done::new(false, strings::STOPPED_AFTER, false)
        } else if self.turns.get(n).faint {
            Done::new(false, self.too_quiet(w, n, &heard), false)
        } else if !heard.is_empty() && self.numbers_differ(n, &heard, &act.asked) {
            let note = by_script(&heard, strings::NUMBERS_ZH, strings::NUMBERS_EN);
            self.alert(note);
            self.turns.at(n).loss_told = true;
            if w.hands.running() {
                w.hands.pause();
                self.block_continue(n);
            }
            Done::new(false, note, false)
        } else if name == START_TASK && !w.hands.may_start() {
            return self.only_drafted(*act);
        } else {
            self.turns.at(n).handed = name == STEER;
            let (done, wait) = self.apply(w, name, &heard, &act.words);
            flow.steps.push(Step::CallDone(act, done));
            return wait;
        };
        self.call_done(w, *act, done);
        None
    }

    /// Nothing may start by itself: the sentence is offered as a draft, under that module's rules, or refused aloud.
    fn only_drafted(&mut self, act: Acting) -> Option<Wait> {
        let turn = self.turns.at(act.n);
        turn.note(START_TASK, false);
        (turn.keep_hold, turn.loss_told) = (true, true);
        let drafted = act.asked.draft.clone().filter(|draft| *draft == act.words);
        let why = if drafted.is_some() { "drafted" } else { "type_it" };
        self.mark_intent(act.n, START_TASK, false, &act.heard, vec![("why", Field::Code(why))]);
        let result = if let Some(text) = drafted {
            self.emit(Event::Request {
                text,
                heard: String::new(),
                submit: false,
                early: false,
            });
            strings::DRAFTED
        } else {
            self.alert(strings::TYPE_IT);
            self.tell_intent(START_TASK, String::new(), act.heard.clone(), false, strings::TYPE_IT);
            strings::NOT_DONE
        };
        self.turns.at(act.n).asking = self.sound;
        self.answer_aloud(&act.asked, result.to_owned());
        None
    }

    /// What voice did with it: the instruction waits for the task to take it, a request starts or waits its turn.
    pub(crate) fn apply(
        &mut self,
        w: &mut World<'_>,
        name: &'static str,
        heard: &str,
        words: &str,
    ) -> (Option<Done>, Option<Wait>) {
        if words::blank(heard) {
            return (Some(Done::new(false, strings::NOT_CAUGHT, false)), None);
        }
        if name == STEER {
            if !w.hands.running() {
                return (Some(Done::new(false, strings::NO_TASK_TO_CHANGE, false)), None);
            }
            if !w.hands.steer(words) {
                return (Some(Done::steered(false)), None);
            }
            let (task, text) = (w.hands.task(), words.to_owned());
            self.emit(Event::Steer {
                task: task.clone(),
                text: text.clone(),
            });
            return (None, Some(Wait::Steer { task, text }));
        }
        self.start_queue_head(w); // one queued before it goes first, if nothing runs or starts now
        let done = if !w.hands.running() && !self.starting(w) {
            Done::new(true, "", true)
        } else if self.queued.len() >= MAX_QUEUED {
            Done::new(false, strings::QUEUE_FULL, false)
        } else {
            Done::new(true, strings::QUEUED, false)
        };
        (Some(done), None)
    }

    pub(crate) fn call_done(&mut self, w: &mut World<'_>, act: Acting, mut done: Done) {
        let (n, name) = (act.n, act.name);
        self.turns.at(n).handed = done.done;
        if name == STEER && done.done && n > self.retry_after {
            self.retry_after = 0;
            if act.corrects {
                w.hands.resume(); // the task was paused for the number
            }
        }
        if name == START_TASK && done.done && done.note.is_empty() && self.deferred.iter().any(|d| d.n < n) {
            done = Done::new(true, strings::QUEUED, false); // an earlier sentence's request waits: in the order said
        }
        if name == START_TASK && done.done && done.note != strings::QUEUED && self.turn != Some(n) {
            // No task runs, and the person said more after it: a stop said since keeps it from starting, and a sentence
            // still being said is waited for.
            if self.stop_said > n {
                done = Done::new(false, strings::STOPPED_AFTER, done.submit);
            } else if self.starting(w) {
                done = Done::new(true, strings::QUEUED, false);
            } else if self.turn.is_some() {
                self.deferred.push(Deferred {
                    n,
                    epoch: self.epoch,
                    words: act.words.clone(),
                    heard: act.heard.clone(),
                });
                done = Done::new(true, strings::WAITS_FOR_NEXT, false);
            }
        }
        self.call_told(w, act, done, None);
    }

    /// Tells the bar and the model what came of it, and sends what starts or waits.
    fn call_told(&mut self, w: &mut World<'_>, act: Acting, done: Done, question: Option<(String, &str)>) {
        let Acting {
            asked,
            n,
            name,
            heard,
            words,
            said,
            carried,
            ..
        } = act;
        let Done { done, note, submit } = done;
        self.turns.at(n).note(name, done);
        let mut more = vec![
            ("text_len", size(asked.text.chars().count())),
            ("clarify", Field::Flag(question.is_some())),
            ("joined", Field::Flag(words != heard)),
            ("carried", Field::Flag(carried)),
        ];
        if !(done && ["", strings::QUEUED, strings::WAITS_FOR_NEXT].contains(&note.as_str())) {
            let said = if question.is_none() { &said } else { &heard };
            let why = if self.turns.get(n).checking {
                "read_back"
            } else {
                why_not(&note, said)
            };
            more.push(("why", Field::Code(why)));
        }
        self.mark_intent(n, name, done, &heard, more);
        self.tell_intent(name, words.clone(), heard.clone(), done, &note);
        // A local "continue" must not release the hold while the failed reply is still ending.
        if note == strings::STEER_NOT_TAKEN
            && self.turns.get(n).task_epoch == self.epoch
            && (w.hands.pause() || w.hands.paused())
        {
            self.undelivered(n, n);
        }
        if name == START_TASK && done {
            if note == strings::QUEUED {
                self.queued.push(words);
                self.behind_start |= !w.hands.running();
                self.say_queue();
            } else if note != strings::WAITS_FOR_NEXT {
                self.request(w, words, heard.clone(), submit, Some((n, said)), false);
            }
        }
        if let Some((question, instruction)) = question {
            let text = strings::fill(instruction, &[("question", &question), ("name", name)]);
            if self.sound {
                self.answer_aloud(&asked, text);
            } else {
                self.result(&asked, text);
            }
            return;
        }
        if !done && note == strings::NOT_CAUGHT && heard.is_empty() {
            self.alert(strings::SAY_AGAIN); // a request with no words heard: never only a note in the panel
        }
        let result = if note == strings::QUEUED {
            strings::QUEUED.to_owned()
        } else if !done {
            format!("not done: {note}")
        } else if submit {
            strings::STARTED.to_owned()
        } else {
            strings::SHOWN.to_owned()
        };
        self.result(&asked, result);
    }

    // --- calls with no words to run -------------------------------------------------------------------------------

    /// A whole question, said clearly and not spoken over, with a voice that speaks only when asked to.
    fn can_answer(&self, n: u32, asked: &Asked) -> bool {
        let turn = self.turns.get(n);
        let question = turn
            .intent
            .as_ref()
            .is_some_and(|i| asked.ear && i.kind == "question" && i.complete);
        let clear = !turn.heard.is_empty() && !turn.faint && !self.echo(n);
        let speaks = self.sound && self.profile.respond && !self.profile.plays_direct_replies;
        question && clear && speaks && self.turn == Some(n)
    }

    /// A question is answered aloud when nothing runs. The table decides the rest.
    pub(crate) fn ear_go(&mut self, w: &mut World<'_>, act: Box<Acting>, flow: &mut Flow) -> Option<Wait> {
        let n = act.n;
        if self.link != Some(act.asked.link) {
            return None;
        }
        if self.turn == Some(n) && !w.hands.running() && !self.starting(w) {
            let turn = self.turns.at(n);
            (turn.handled, turn.asking) = (true, true);
            self.mark("live_question_answered", vec![("turn", Field::Count(n.into()))]);
            self.answer_aloud(&act.asked, strings::ANSWER_ALOUD.to_owned());
            return None;
        }
        self.ear_decides(w, act, flow)
    }

    pub(crate) fn state(&self, w: &World<'_>, n: u32) -> State {
        let turn = self.turns.get(n);
        // A pause by the person's hands that came after the sentence began is theirs, as the button's.
        let (voice, hands, other) = match w.hands.held() {
            Held::No | Held::Speaking => (false, false, false),
            Held::Voice => (true, false, false),
            Held::Hands { since } if since <= turn.began => (false, true, false),
            Held::Hands { .. } | Held::Other => (false, false, true),
        };
        let card = w
            .hands
            .question()
            .is_some_and(|q| !turn.question.is_empty() && q.id == turn.question);
        State {
            running: w.hands.running(),
            voice_paused: voice,
            hands_paused: hands,
            other_paused: other,
            card,
            queued: !self.queued.is_empty(),
            echo: self.echo(n),
            overtaken: self.turn != Some(n),
            quiet: turn.clear_frames.is_some_and(|frames| frames < 2),
            paused_at_start: Some(turn.paused_at_start),
        }
    }

    /// Stop, pause, resume, cancel_queued, ack, question, chat, unclear: decided by the one table, and carried out.
    fn ear_decides(&mut self, w: &mut World<'_>, act: Box<Acting>, flow: &mut Flow) -> Option<Wait> {
        let Acting { n, ref heard, .. } = *act;
        let turn = self.turns.get(n);
        let ear = turn.intent.as_ref().filter(|_| act.asked.ear);
        let kind = ear.map_or(act.asked.name, |i| i.kind);
        // Cut off, or not saying which: it may hold, never go on or end the task.
        let evidence = ear
            .filter(|i| i.clear() || ![RESUME, STOP].contains(&i.kind))
            .map(|i| i.evidence.clone())
            .unwrap_or_default();
        let (action, reason) = words::decide(
            Heard {
                kind: Some(kind),
                evidence: &evidence,
                transcript: heard,
                local: &turn.local_words,
                ..Heard::default()
            },
            self.state(w, n),
        );
        let unfinished = turn.unfinished_before;
        let running = w.hands.running();
        let asked = &act.asked;
        if action == "nothing" && [PAUSE, STOP].contains(&kind) && !running {
            // Said before a request's task began: it begins held, and what waits behind it goes.
            self.drop_waiting(w, PAUSE);
        }
        match action {
            "pause" => {
                let told = self.turns.get(n).did(PAUSE); // by the words alone, before this call came
                let done = told || w.hands.pause() || w.hands.paused();
                let note = if kind == STOP { strings::STOP_IS_PAUSE } else { "" };
                if !told || !note.is_empty() {
                    self.did(n, PAUSE, done, heard, note);
                }
                self.result(asked, if done { strings::PAUSED } else { strings::NOT_PAUSED });
            }
            "exit" => {
                let epoch = self.epoch;
                w.hands.stop();
                flow.steps.push(Step::Exited(act));
                return Some(Wait::Over(epoch));
            }
            "resume" if self.retry_after != 0 || unfinished => {
                // A change that did not get through, or an earlier sentence still undecided: "continue" alone does not
                // go on with the old plan.
                let note = by_script(heard, strings::UNDELIVERED_ZH, strings::UNDELIVERED_EN);
                self.alert(note);
                self.did(n, RESUME, false, heard, note);
                self.result(asked, format!("not done: {note}"));
            }
            _ if kind == RESUME && reason == "local_differs" => {
                // This computer heard more, or a question: the cloud's transcript does not cover it.
                self.alert(strings::HELD_NOT_CAUGHT);
                self.did(n, RESUME, false, heard, strings::HELD_NOT_CAUGHT);
                self.result(asked, format!("not done: {}", strings::HELD_NOT_CAUGHT));
            }
            "resume" => {
                let done = w.hands.resume();
                let note = if done { "" } else { strings::VOICE_CANNOT_RESUME };
                self.did(n, RESUME, done, heard, note);
                self.not_done_or(asked, done, strings::DONE, note);
            }
            "cancel_queued" => {
                self.queued.clear();
                self.say_queue();
                self.did(n, CANCEL_NEXT, true, heard, "");
                self.result(asked, strings::DONE);
            }
            "nothing" if kind == "unclear" && !heard.is_empty() && !running => {
                // Words the model could not place, with no task: never silence.
                let note = by_script(heard, strings::SAY_AGAIN_ZH, strings::SAY_AGAIN);
                self.did(n, START_TASK, false, heard, note);
                self.alert(note);
                self.result(asked, format!("not done: {note}"));
            }
            "release" | "nothing" => {
                self.turns.at(n).handled = true;
                let fields = vec![
                    ("turn", Field::Count(n.into())),
                    ("kind", Field::Code(kind)),
                    ("action", Field::Code(action)),
                    ("why", Field::Code(reason)),
                ];
                self.mark("live_intent_kind", fields);
                self.result(asked, strings::NOTED);
            }
            _ => {
                // The default: a running task stays paused at the end of the sentence, and the bar says why.
                self.turns.at(n).note(kind, false);
                let note = match reason {
                    "not_voice_paused" => strings::VOICE_CANNOT_RESUME,
                    "echo" => by_script(heard, strings::SAY_AGAIN_ZH, strings::SAY_AGAIN),
                    _ if kind == RESUME => strings::NOT_CAUGHT,
                    _ => "",
                };
                if reason == "echo" {
                    self.alert(note); // it only cut the app's audio
                }
                self.mark_intent(n, kind, false, heard, vec![("why", Field::Code(reason))]);
                if !note.is_empty() {
                    self.tell_intent(kind, String::new(), heard.clone(), false, note);
                }
                let why = if note.is_empty() { reason } else { note };
                self.result(asked, format!("not done: {why}"));
            }
        }
        None
    }

    pub(crate) fn exited(&mut self, act: &Acting) {
        self.did(act.n, STOP, true, &act.heard, "");
        self.result(&act.asked, strings::DONE);
    }

    fn did(&mut self, n: u32, intent: &'static str, done: bool, heard: &str, note: &str) {
        self.turns.at(n).note(intent, done);
        let why = if done { "" } else { why_not(note, heard) };
        self.mark_intent(n, intent, done, heard, vec![("why", Field::Code(why))]);
        self.tell_intent(intent, String::new(), heard.to_owned(), done, note);
    }

    // --- the card on screen ---------------------------------------------------------------------------------------

    /// The answer to the card that was open when the sentence began, with the person's words it rests on. Not answered,
    /// the card stays open for the next sentence or its buttons, and the task stays held.
    fn model_answer(&mut self, w: &mut World<'_>, act: Box<Acting>, flow: &mut Flow) -> Option<Wait> {
        let turn = self.turns.get(act.n);
        if turn.intents.contains(&ANSWER) {
            let (done, note) = (turn.did(ANSWER), turn.answer_note);
            self.not_done_or(&act.asked, done, strings::ALREADY_DONE, note);
            return None;
        }
        let ear = turn.intent.as_ref().filter(|_| act.asked.ear);
        // A yes that was cut off, or that does not say to what, allows nothing.
        let allow = ear.and_then(|i| i.allow.filter(|&allow| !allow || i.clear()));
        let evidence = ear.map(|i| i.evidence.clone()).unwrap_or_default();
        let (action, reason) = words::decide(
            Heard {
                kind: Some(ANSWER),
                evidence: &evidence,
                transcript: &act.heard,
                answer: allow.map(|allow| if allow { "allow" } else { "deny" }),
                local: &turn.local_words,
                ..Heard::default()
            },
            self.state(w, act.n),
        );
        let open = w.hands.question();
        let begun_with = turn.question.clone();
        let (note, why) = match (action, allow, open) {
            ("answer", Some(allow), Some(open)) if !begun_with.is_empty() && open.id == begun_with => {
                if w.hands.answer(&open.id, allow) {
                    let task = w.hands.task();
                    self.emit(Event::Answer {
                        task,
                        id: open.id.clone(),
                        allow,
                    });
                    flow.steps.push(Step::Answered { act, allow });
                    return Some(Wait::Answer { id: open.id, allow });
                }
                (strings::ON_THE_SCREEN, "app_refused")
            }
            ("answer", None, _) => (strings::YES_NO_OR_CLICK, "not_bool"),
            ("answer", _, Some(_)) if !begun_with.is_empty() => (strings::QUESTION_CHANGED, "question_changed"),
            (_, _, Some(_)) if !begun_with.is_empty() => (strings::ANSWER_AGAIN, reason),
            _ => (strings::NO_QUESTION, reason),
        };
        self.answer_told(&act, false, note, why);
        None
    }

    /// The card took the answer, or did not: only then is it said.
    pub(crate) fn answered_question(&mut self, act: &Acting, allow: bool, taken: bool) {
        let note = match (taken, allow) {
            (false, _) => strings::ON_THE_SCREEN,
            (true, true) => strings::ALLOWED,
            (true, false) => strings::DENIED,
        };
        self.answer_told(act, taken, note, if taken { "" } else { "app_refused" });
    }

    fn answer_told(&mut self, act: &Acting, done: bool, note: &'static str, why: &'static str) {
        let turn: &mut Turn = self.turns.at(act.n);
        turn.note(ANSWER, done);
        turn.answer_note = note;
        self.mark_intent(act.n, ANSWER, done, &act.heard, vec![("why", Field::Code(why))]);
        self.tell_intent(ANSWER, String::new(), act.heard.clone(), done, note);
        self.not_done_or(&act.asked, done, note, note);
    }

    // --- results --------------------------------------------------------------------------------------------------

    pub(crate) fn tell_intent(&mut self, intent: &'static str, text: String, heard: String, done: bool, note: &str) {
        self.emit(Event::Intent {
            intent,
            text,
            heard,
            done,
            note: note.to_owned(),
        });
    }

    fn not_done_or(&mut self, asked: &Asked, done: bool, result: &str, note: &str) {
        if done {
            self.result(asked, result);
        } else {
            self.result(asked, format!("not done: {note}"));
        }
    }

    /// The tool's result: nothing is said after it. Never to another connection than the call's.
    pub(crate) fn result(&mut self, asked: &Asked, result: impl Into<String>) {
        if self.link == Some(asked.link) {
            self.send(Send::ToolResult {
                call_id: asked.id.clone(),
                result: result.into(),
            });
        }
    }

    /// The model says something after it, in a reply of its own that belongs to the same sentence and can call nothing.
    fn answer_aloud(&mut self, asked: &Asked, result: String) {
        if !self.sound || !self.profile.respond {
            return self.result(asked, result);
        }
        if self.link == Some(asked.link) {
            self.send(Send::Respond {
                call_id: asked.id.clone(),
                result,
            });
        }
    }
}
