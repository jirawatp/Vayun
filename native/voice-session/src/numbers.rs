//! Numbers must not be wrong: hearings of one sentence that differ run nothing, and a long number that was heard only
//! once waits for the person's yes.

use vayun_realtime::port::{START_TASK, STEER};

use crate::call::{Acting, Asked};
use crate::event::Event;
use crate::hands::World;
use crate::model::{Done, Step};
use crate::output::Field;
use crate::session::{Deferred, Flow, Session, Unchecked, Vague, Wait};
use crate::strings::{self, by_script};
use crate::words;

impl Session {
    /// This sentence is the first with words after a number was read back, in the same task.
    pub(crate) fn answers_check(&self, n: u32) -> bool {
        let epoch = self.turns.get(n).task_epoch;
        self.unchecked
            .as_ref()
            .is_some_and(|asked| n > asked.n && asked.epoch == epoch)
    }

    /// These words are the person's yes to a number read back, and not the app's own voice. Only a cloud transcript
    /// confirms it: one recognizer alone does not confirm what one recognizer heard.
    pub(crate) fn confirms(&self, n: u32, heard: &str) -> bool {
        self.answers_check(n) && words::is_yes(heard) && !self.echo(n)
    }

    /// The task was paused for a number, which is settled now. It goes on, unless the person said more meanwhile: that
    /// sentence decides, or they say continue.
    pub(crate) fn number_settled(&mut self, w: &mut World<'_>, n: u32) {
        if self.turn.is_none_or(|now| now == n) && !self.stop_after(n) {
            w.hands.resume();
        }
    }

    /// The request whose number was read back, when this sentence says it otherwise.
    pub(crate) fn corrects(&self, n: u32, name: &str, heard: &str) -> Option<Unchecked> {
        let corrects = Self::takes_text(name) && !heard.is_empty() && self.answers_check(n) && !self.echo(n);
        self.unchecked.clone().filter(|_| corrects)
    }

    /// The question the person is asked before anything goes on, and how the model is told to ask it.
    pub(crate) fn asks_back(
        &mut self,
        w: &mut World<'_>,
        act: &Acting,
        question: Option<String>,
    ) -> (Option<String>, &'static str) {
        let (n, heard) = (act.n, act.heard.as_str());
        let once = self.turns.get(n).one_hearing && words::needs_checking(heard);
        if once && !self.stop_after(n) && !self.echo(n) {
            match self.check_number(w, act) {
                Ok(Some(prompt)) => return (Some(prompt), strings::CHECK_NUMBERS),
                Ok(None) => {}
                Err(()) => {
                    // No number was shown, so the next sentence must not confirm this request.
                    self.unchecked = None;
                    let turn = self.turns.at(n);
                    (turn.keep_hold, turn.loss_told) = (true, true);
                    if w.hands.running() {
                        w.hands.pause();
                        self.block_continue(n);
                    }
                    let retry = by_script(heard, strings::SAY_AGAIN_ZH, strings::SAY_AGAIN);
                    self.alert(retry);
                    return (Some(retry.to_owned()), strings::NUMBER_UNSHOWN);
                }
            }
        }
        if let Some(question) = &question {
            self.ask_which(n, heard, question);
        }
        (question, strings::CLARIFY)
    }

    /// Shows the number once. Only a question that is on screen may wait for an answer.
    fn check_number(&mut self, w: &mut World<'_>, act: &Acting) -> Result<Option<String>, ()> {
        self.unchecked = None;
        if !self.sound {
            let shown = words::heard_once(&act.heard).ok_or(())?;
            self.alert(shown);
            return Ok(None);
        }
        let prompt = words::read_back(&act.heard).ok_or(())?;
        if w.hands.running() {
            w.hands.pause(); // a sentence that began its task holds nothing by itself
            self.block_continue(act.n); // "continue" is no yes
        }
        self.alert(prompt.clone());
        let turn = self.turns.at(act.n);
        (turn.asking, turn.asked, turn.keep_hold, turn.checking) = (true, true, true, true);
        self.unchecked = Some(Unchecked {
            n: act.n,
            epoch: turn.task_epoch,
            name: act.name,
            words: act.words.clone(),
        });
        Ok(Some(prompt))
    }

    fn ask_which(&mut self, n: u32, heard: &str, question: &str) {
        let sound = self.sound;
        let turn = self.turns.at(n);
        (turn.asked, turn.keep_hold, turn.asking) = (true, true, sound);
        self.vague = Some(Vague {
            n,
            epoch: turn.task_epoch,
            words: heard.to_owned(),
        });
        if !sound {
            self.alert(question);
        }
    }

    /// Only the sentence right after "which one?" answers it, and only the first with words a number read back.
    pub(crate) fn drop_questions_before(&mut self, n: u32) {
        if self.vague.as_ref().is_some_and(|vague| n > vague.n) {
            self.vague = None;
        }
        let said = !self.turns.get(n).heard.is_empty() && !self.echo(n);
        if said && self.unchecked.as_ref().is_some_and(|asked| n > asked.n) {
            self.unchecked = None;
        }
    }

    /// The hearings of a request differ in a number. The model's quote may leave out some of them: it is a part of the
    /// transcript.
    pub(crate) fn numbers_differ(&self, n: u32, heard: &str, asked: &Asked) -> bool {
        let local = self.turns.get(n).local_words.as_str();
        if asked.ear {
            words::quote_differs(&asked.text, heard) || words::numbers_conflict(&[local, heard])
        } else {
            words::numbers_conflict(&[local, heard, &asked.text])
        }
    }

    pub(crate) fn too_quiet(&mut self, w: &World<'_>, n: u32, heard: &str) -> &'static str {
        let note = by_script(heard, strings::TOO_QUIET_ZH, strings::TOO_QUIET_EN);
        if !(w.hands.soft_held() || w.hands.paused()) {
            self.alert(note); // else the end of the sentence says it
            self.turns.at(n).loss_told = true;
        }
        note
    }

    /// The yes to a number read back: what was asked goes on, in the words that were read back.
    pub(crate) fn confirm(&mut self, w: &mut World<'_>, n: u32, heard: String, flow: &mut Flow) -> Option<Wait> {
        let Unchecked { name, words, .. } = self.unchecked.take()?;
        self.turns.at(n).confirmed = true;
        let (done, wait) = if self.stop_after(n) {
            self.alert(format!("{}: \u{201c}{words}\u{201d}", strings::STOPPED_AFTER));
            (Some(Done::new(false, strings::STOPPED_AFTER, false)), None)
        } else {
            self.apply(w, name, &words, &words)
        };
        flow.steps.push(Step::Confirmed {
            n,
            heard,
            name,
            words,
            done,
        });
        wait
    }

    pub(crate) fn confirmed(
        &mut self,
        w: &mut World<'_>,
        n: u32,
        heard: String,
        name: &'static str,
        words: String,
        done: Done,
    ) {
        let Done { done, mut note, submit } = done;
        if name == START_TASK && done && note != strings::QUEUED && self.turn.is_some_and(|now| now != n) {
            note = strings::WAITS_FOR_NEXT.to_owned(); // they are saying more, and it may be "stop"
        }
        self.turns.at(n).note(name, done);
        let fields = vec![
            ("turn", Field::Count(n.into())),
            ("intent", Field::Code(name)),
            ("done", Field::Flag(done)),
        ];
        self.mark("live_number_confirmed", fields);
        self.emit(Event::Intent {
            intent: name,
            text: words.clone(),
            heard: heard.clone(),
            done,
            note: note.clone(),
        });
        if name == STEER && done {
            self.retry_after = 0;
            self.number_settled(w, n);
        } else if name == START_TASK && done {
            if note == strings::WAITS_FOR_NEXT {
                let epoch = self.epoch;
                self.deferred.push(Deferred { n, epoch, words, heard });
            } else if note == strings::QUEUED {
                self.queued.push(words);
                self.behind_start |= !w.hands.running();
                self.say_queue();
            } else {
                self.request(w, words, heard, submit, None, false);
            }
        }
    }
}
