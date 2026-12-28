//! `test_early_speech.py`, and the session's half of `test_early_start.py`: a task that starts on the first words of a
//! sentence. Which of its steps wait, and what the task model is given meanwhile, are the task's part.

use super::*;
use crate::early::{More, SpokenSoFar, FINISHED, SPEAKING};
use crate::strings::{fill, SAY_AGAIN};
use crate::turn::NO_EPOCH;
use crate::words::enough_to_start;

const ADD: &str = "Open Calculator and add 5";
const MUM: &str = "Mum I will call you back";

/// The overlay submits each request that runs by itself, at once or when a test lets it.
struct Overlay {
    v: Voice,
    seen: usize,
    slow: bool,
    begun: Vec<AtStart>,
}

fn app() -> Overlay {
    let limits = Limits {
        early_start: true,
        ..Limits::default()
    };
    let mut v = Voice::with_limits(limits);
    v.app.listens = true;
    Overlay {
        v,
        seen: 0,
        slow: false,
        begun: Vec::new(),
    }
}

fn slow_app() -> Overlay {
    Overlay { slow: true, ..app() }
}

impl Overlay {
    /// The overlay submits what it was asked to.
    fn arrives(&mut self) {
        while self.seen < self.v.requests().len() {
            let (text, _, submit) = self.v.requests()[self.seen];
            let text = text.to_owned();
            self.seen += 1;
            if submit {
                let at_start = self.v.start(&text);
                self.begun.push(at_start);
            }
        }
    }

    fn overlay(&mut self) {
        if !self.slow {
            self.arrives();
        }
    }

    fn say(&mut self, partials: &[&str]) {
        self.v.ear.words = String::new();
        self.v.begin();
        self.say_more(partials);
    }

    fn say_more(&mut self, partials: &[&str]) {
        for words in partials {
            self.v.ear.words = (*words).into();
            self.v.now += BLOCK_S;
            self.v.block(&loud(), &[], true, 1.0);
            self.overlay();
        }
    }

    fn finish(&mut self, words: &str) {
        self.v.ear.last = Some(words.into());
        self.v.end();
        self.v.ear.words.clear();
        self.overlay();
    }

    fn says(&mut self, events: impl IntoIterator<Item = LiveEvent>) {
        self.v.says(events);
        self.overlay();
    }

    fn utter(&mut self, words: &str) {
        self.say(&[words]);
        self.finish(words);
    }

    fn early(&self) -> Vec<(&str, bool)> {
        let requests = self.v.events.iter().filter_map(|e| match e {
            Event::Request { text, early, .. } => Some((text.as_str(), *early)),
            _ => None,
        });
        requests.collect()
    }

    fn running(&self) -> bool {
        self.v.app.running
    }

    /// The connection is lost.
    fn lost(&mut self) {
        let id = self.v.conn();
        self.v.with(|s, w, _| s.link_lost(w, id));
        self.overlay();
    }
}

fn start(words: &str) -> LiveEvent {
    old_text("start_task", words)
}

// --- the rest of the sentence, for the task ---------------------------------------------------------------------------

fn told(more: More) -> String {
    match more {
        More::Told(text) => text,
        More::Wait => panic!("nothing was told"),
    }
}

fn waits(speech: &mut SpokenSoFar, now: f64) -> bool {
    speech.more(now) == More::Wait
}

#[test]
fn a_task_starts_early_only_on_words_that_are_no_command_and_no_filler() {
    for (text, enough) in [
        ("Open", false),
        ("Open Calculator", false),
        ("Open Calculator and", true),
        ("I need to", true),
        ("wait a moment", false),
        ("stop", false),
        ("", false),
        ("uh uh uh", false),
        ("打开", false),
        ("打开计算器", true),
        ("停一下", false),
        ("嗯嗯嗯嗯", false),
        ("wait wait wait", false),
        ("打开 Calculator", true),
        ("打 Calculator", false),
    ] {
        assert_eq!(enough_to_start(text), enough, "{text}");
    }
}

#[test]
fn the_listener_gets_five_new_words_at_once_and_then_the_whole_sentence() {
    let mut speech = SpokenSoFar::new("Open Calculator and", 0.0);
    speech.hear("Open Calculator and calculate", 0.02);
    speech.hear("Open Calculator and calculate one", 0.04);
    assert!(waits(&mut speech, 0.05));
    let more = "Open Calculator and calculate one hundred plus two";
    speech.hear(more, 0.06);
    assert_eq!(told(speech.more(0.06)), fill(SPEAKING, &[("words", more)]));
    assert!(waits(&mut speech, 0.07));
    let whole = "Open Calculator, and calculate 100.";
    speech.finish(whole);
    assert_eq!(told(speech.more(0.08)), fill(FINISHED, &[("words", whole)]));
    assert!(!speech.is_open());
}

#[test]
fn one_new_word_is_given_once_the_person_pauses() {
    let mut speech = SpokenSoFar::new("Open Calculator and", 0.0);
    speech.hear("Open Calculator and add", 1.0);
    assert!(waits(&mut speech, 1.3));
    assert!(told(speech.more(1.6)).contains("and add"));
}

#[test]
fn a_word_from_before_the_pause_is_given_at_once() {
    let mut speech = SpokenSoFar::new("Open Calculator and", 0.0);
    speech.hear("Open Calculator and add", 0.0);
    assert!(told(speech.more(0.65)).contains("and add"));
}

#[test]
fn chinese_is_counted_in_characters() {
    let mut speech = SpokenSoFar::new("打开计算器", 0.0);
    speech.hear("打开计算器然后计算一", 0.1);
    assert!(told(speech.more(0.1)).contains("然后计算"));
}

#[test]
fn the_same_words_again_do_not_wake_the_listener() {
    let mut speech = SpokenSoFar::new("Open Calculator and", 0.0);
    assert!(waits(&mut speech, 0.3));
    told(speech.more(0.6));
    speech.hear("Open Calculator and", 0.7);
    speech.hear("  open calculator AND ", 0.8);
    assert!(waits(&mut speech, 5.0));
}

#[test]
fn nothing_is_heard_after_the_end() {
    let mut speech = SpokenSoFar::new("a b c", 0.0);
    speech.finish("a b c d");
    speech.hear("something else entirely", 1.0);
    assert_eq!(speech.words(), "a b c d");
}

#[test]
fn a_pause_after_the_first_words_alone_is_worth_a_decision_once() {
    let mut speech = SpokenSoFar::new("OPEN CALCULATOR AND", 0.0);
    assert!(waits(&mut speech, 0.55));
    assert_eq!(
        told(speech.more(0.6)),
        fill(SPEAKING, &[("words", "OPEN CALCULATOR AND")])
    );
    assert!(waits(&mut speech, 9.0));
    speech.finish("OPEN CALCULATOR AND DICTIONARY");
    assert!(told(speech.more(9.0)).contains("AND DICTIONARY"));
}

#[test]
fn the_rest_of_a_sentence_only_adds_unless_it_takes_something_back() {
    for (told, whole, adds) in [
        (
            "IN THE MAIL WINDOW",
            "In the mail window, open the Newsletters label, then archive all the newsletters.",
            true,
        ),
        (
            "OPEN CALCULATOR AND CALCULATE",
            "Open Calculator, and calculate 129312 plus 1231, no, 1232.",
            false,
        ),
        ("OPEN CALCULATOR", "Open Calculator, no, Dictionary.", false),
        ("DON'T OPEN", "Don't open Calculator.", true),
        (
            "ARCHIVE THE NEWSLETTERS",
            "Archive the newsletters except Garden Notes",
            false,
        ),
        ("打开计算器", "打开计算器，不，打开词典", false),
        ("打开计算器", "打开计算器，算了", false),
        ("打开计算器", "打开计算器，算一加一", true),
        ("OPEN CALC", "Open Calculator and Notes.", true),
        ("OPEN NEWSLETTERS", "Open Newsletters, don\u{2019}t.", false),
        ("OPEN MAIL", "Open Mail, hold on, the inbox.", false),
        ("OPEN MAIL", "Open Mail, I meant Notes.", false),
        ("OPEN MAIL", "Open Mail, make that Notes.", false),
        ("OPEN MAIL", "Open Mail, oh forget it.", false),
        ("OPEN MAIL BUT", "Open Mail, no, Notes.", false),
        ("OFF NADIR MAIL", "Öffne die Mail, nein, den Kalender.", false),
        ("OPEN THE MALE", "Open the mail and read it.", false),
        ("", "Open Mail.", false),
        ("OPEN MAIL AND NOTES", "Open Mail", false),
        ("OPEN MAIL AND DO", "Open Mail and don't send it", false),
        ("I CAN", "I can't", false),
        ("OPEN MAIL", "Open Mail, oops.", false),
        ("OPEN MAIL", "Open Mail, ignore that.", false),
        ("OPEN MAIL", "Open Mail or Calendar.", false),
        ("ÖFFNE DIE MAIL", "Öffne die Mail, nein, den Kalender.", false),
        ("打开邮件", "打开邮件，没有", false),
        ("OPEN MAIL", "Open Mail and print the recent document I want.", true),
        ("OPEN MAIL", "Open Mail, it isn't that.", false),
        ("OPEN MAIL", "Open Mail, dont.", false),
    ] {
        assert_eq!(SpokenSoFar::new(told, 0.0).only_adds(whole), adds, "{told} | {whole}");
    }
}

// --- the session ------------------------------------------------------------------------------------------------------

#[test]
fn the_task_starts_on_the_first_words_and_the_agent_hears_the_rest() {
    let mut a = app();
    a.say(&["Open", "Open Calculator", "Open Calculator and", ADD]);
    assert_eq!(a.early(), [("Open Calculator and", true)]);
    assert!(
        a.running() && a.v.app.held == Held::No,
        "its own sentence does not hold it"
    );
    assert_eq!(a.v.app.heard, [ADD]);
    a.finish("Open Calculator and add 5 and 6");
    let whole = "Open Calculator and add 5 and 6.";
    a.says([heard(whole), start(whole), done()]);
    assert_eq!(a.early().len(), 1, "the same task, not a second one");
    assert!(a.v.queue().is_none_or(|q| q.1 == 0));
    assert_eq!(a.v.app.steered, [whole]);
    assert!(a.running());
}

const SUM: &str = "Open Calculator, and add 129312 plus 1231, no, 1232.";

#[test]
fn a_request_quoted_in_part_goes_on_whichever_of_its_numbers_the_quote_has() {
    for evidence in [SUM, "add 129312 plus 1231", "1231, no, 1232"] {
        let mut a = app();
        a.say(&["Open Calculator and", "Open Calculator and add"]);
        a.finish("Open Calculator and add 129312 plus 1231 no 1232");
        a.says([heard(SUM), ear("request", evidence), done()]);
        assert_eq!(a.v.app.steered, [SUM], "{evidence}");
        assert!(a.running());
    }
}

#[test]
fn two_hearings_with_different_numbers_still_refuse_a_quoted_request() {
    let mut a = app();
    a.say(&["Open Calculator and", "Open Calculator and add"]);
    a.finish("Open Calculator and add 129312 plus 1231");
    a.says([
        heard("Open Calculator, and add 129321 plus 1231."),
        ear("request", "add 129321 plus 1231"),
        done(),
    ]);
    assert!(a.v.app.steered.is_empty() && !a.running());
}

#[test]
fn a_quote_with_another_number_refuses_the_request() {
    for (local, cloud, evidence) in [
        (
            "SET THE PRICE TO TWELVE FIFTY",
            "Set the price to 1250.",
            "set the price to 12.50",
        ),
        (
            "SET THE PRICE TO TWELVE FIFTY",
            "Set the price to 12.50.",
            "set the price to 1250",
        ),
        ("SET IT TO FIVE HUNDRED", "Set it to 500.", "set it to -500"),
    ] {
        let mut a = app();
        a.say(&["Set the price", "Set the price to"]);
        a.finish(local);
        a.says([heard(cloud), ear("request", evidence), done()]);
        assert!(a.v.app.steered.is_empty() && !a.running(), "{cloud}");
    }
}

#[test]
fn a_sentence_the_voice_model_takes_for_no_task_ends_what_began() {
    let mut a = app();
    a.say(&["Mum I will", "Mum I will call you"]);
    assert!(a.running());
    a.finish(MUM);
    a.says([heard("Mum, I will call you back."), done()]);
    assert!(!a.running() && a.v.app.steered.is_empty());
    assert_eq!(a.v.app.ended, [End::Withdraw], "never said to be stopped by the person");
    assert!(a.v.s.is_on());
}

#[test]
fn a_stop_word_or_a_short_sentence_starts_nothing_early() {
    for words in ["wait a moment", "Open Calculator", "uh uh uh"] {
        let mut a = app();
        a.say(&[words]);
        assert!(a.early().is_empty(), "{words}");
    }
}

#[test]
fn a_sentence_said_while_a_task_runs_holds_it_as_before() {
    let mut a = app();
    a.v.start("Export this report");
    a.say(&["Open Calculator and add"]);
    assert!(a.early().is_empty() && a.v.app.held == Held::Speaking);
}

#[test]
fn the_next_sentence_after_an_early_one_is_a_change_and_holds_the_hands() {
    let mut a = app();
    a.utter(ADD);
    a.says([heard("Open Calculator and add 5."), start("x"), done()]);
    a.say(&["no use six"]);
    assert!(a.running() && a.v.app.held == Held::Speaking);
}

#[test]
fn an_agent_that_cannot_listen_starts_after_the_sentence_as_before() {
    let mut a = app();
    a.v.app.listens = false;
    a.say(&[ADD]);
    assert!(a.early().is_empty());
}

#[test]
fn early_start_is_off_unless_it_is_turned_on() {
    let mut a = Overlay {
        v: Voice::on(),
        ..app()
    };
    a.v.app.listens = true;
    a.say(&["Open Calculator and add"]);
    assert!(a.early().is_empty());
    assert!(!Limits::default().early_start);
}

#[test]
fn nothing_starts_early_when_only_a_person_may_start_a_task() {
    let mut a = app();
    a.v.app.may_start = false;
    a.say(&[ADD]);
    assert!(a.early().is_empty());
}

#[test]
fn a_request_said_whole_has_no_early_mark() {
    let mut a = app();
    a.utter("Open Mail");
    a.says([heard("Open Mail."), start("Open Mail."), done()]);
    assert_eq!(a.early(), [("Open Mail.", false)]);
}

#[test]
fn a_second_request_in_a_later_sentence_is_not_taken_for_the_first() {
    // Said over a task that started some other way, nothing starts early, so its request waits behind the task.
    let mut a = app();
    a.v.start("Export this report");
    a.say(&["Open Calculator and add"]);
    a.finish("Open Calculator and add");
    let n = a.v.s.pending[0];
    a.v.s.turns.at(n).task_epoch -= 1;
    a.v.s.turns.at(n).early = true; // its own task is over already
    a.says([heard("Open Calculator and add."), start("x"), done()]);
    assert!(a.v.app.steered.is_empty(), "never handed to the task that runs now");
}

#[test]
fn words_said_after_the_early_task_ended_go_to_no_later_task() {
    let mut a = app();
    a.say(&["Open Calculator and"]);
    a.v.stop();
    a.v.start("Export this report");
    a.say_more(&[ADD]);
    assert!(a.v.app.heard.is_empty());
}

#[test]
fn a_sentence_that_was_no_request_ends_its_task_also_when_spoken_over() {
    for (breath, reply) in [(true, None), (true, Some("pause")), (false, Some("pause"))] {
        let mut a = app();
        a.utter(MUM);
        if breath {
            a.say(&["after lunch okay then"]);
        }
        a.says([heard("Mum, I will call you back.")]);
        a.says(reply.map(old));
        a.says([done()]);
        assert!(!a.running(), "{breath} {reply:?}");
    }
}

#[test]
fn a_sentence_lost_with_its_connection_ends_its_task_and_the_person_is_told() {
    let mut a = app();
    a.utter("Open Calculator and add");
    a.say(&["five and six please"]);
    a.lost();
    assert!(!a.running());
    assert!(a.v.alerts().contains(&SAY_AGAIN));
}

#[test]
fn voice_turned_off_during_the_sentence_ends_its_task() {
    let mut a = app();
    a.say(&["Open Calculator and add"]);
    a.v.with(|s, w, _| s.turn_off(w, "The hourly limit is reached.", "overlay"));
    assert!(!a.running());
}

#[test]
fn voice_turned_off_after_the_sentence_leaves_its_task_going() {
    let mut a = app();
    a.utter(ADD);
    a.says([heard("Open Calculator and add 5."), start("x"), done()]);
    a.v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    assert!(a.running());
}

#[test]
fn faint_speech_starts_nothing_early() {
    let mut a = app();
    a.v.ear.words = "and now the news".into();
    a.v.now += BLOCK_S;
    a.v.block(&level(1), &[Edge::Start(&level(1))], true, 0.5);
    a.v.now += BLOCK_S;
    a.v.block(&level(1), &[], true, 0.5);
    assert!(a.early().is_empty());
    a.v.now += BLOCK_S;
    a.v.block(&loud(), &[], true, 0.5); // the same voice, loud enough
    assert_eq!(a.early().len(), 1);
}

#[test]
fn nothing_starts_early_while_a_request_runs_starts_or_waits() {
    let begins = |prepare: fn(&mut Overlay)| {
        let mut a = slow_app();
        prepare(&mut a);
        let before = a.early().len();
        a.say(&[ADD]);
        a.early().len() - before
    };
    assert_eq!(begins(|_| {}), 1);
    assert_eq!(begins(|a| a.v.s.queued.push("open mail".into())), 0);
    let asked = |a: &mut Overlay| {
        a.utter("Open Mail");
        a.says([heard("Open Mail."), start("x"), done()]);
    };
    assert_eq!(begins(asked), 0);
}

#[test]
fn a_request_said_right_after_words_for_somebody_else_starts() {
    for slow in [false, true] {
        let mut a = Overlay { slow, ..app() };
        a.utter(MUM);
        a.utter("Open Mail");
        a.says([heard("Mum, I will call you back."), done()]);
        a.arrives();
        a.says([heard("Open Mail."), start("Open Mail."), done()]);
        a.arrives();
        assert_eq!(a.early().last(), Some(&("Open Mail.", false)), "{slow}");
        assert!(a.running() && a.v.s.queued.is_empty());
    }
}

#[test]
fn the_answer_to_which_one_goes_on_with_the_request_that_was_asked_about() {
    // Also after other sentences, when sentence and task numbers part ways.
    for others in [vec![], vec!["Mum I will call you", "after lunch okay then"]] {
        let mut a = app();
        for words in others {
            a.utter(words);
            a.says([heard(words), done()]);
        }
        a.say(&["嗯"]);
        a.v.knock_taken_back();
        a.utter("点那个按钮");
        let which = ear_with("request", "点那个按钮", json!({"needs_which": true}));
        a.says([heard("点那个按钮"), which, done(), done()]);
        assert!(!a.running());
        a.say(&["红色"]);
        a.finish("红色的保存");
        a.says([heard("红色的保存"), start("红色的保存"), done()]);
        assert_eq!(a.early().last(), Some(&("点那个按钮，红色的保存", false)));
    }
}

#[test]
fn a_long_answer_to_which_one_goes_on_with_the_request_too() {
    let mut a = app();
    a.utter("点那个按钮");
    let which = ear_with("request", "点那个按钮", json!({"needs_which": true}));
    a.says([heard("点那个按钮"), which, done(), done()]);
    a.utter("红色的保存按钮"); // enough to start early itself
    a.says([heard("红色的保存按钮"), start("红色的保存按钮"), done()]);
    assert_eq!(a.v.app.steered.last().unwrap(), "点那个按钮，红色的保存按钮");
}

#[test]
fn a_sentence_answered_before_its_task_began_still_reaches_it() {
    let mut a = slow_app();
    a.say(&["Open Calculator and add"]);
    a.finish(ADD);
    a.says([heard("Open Calculator and add 5."), start("x"), done()]);
    assert!(a.v.app.steered.is_empty());
    a.v.wait(0.5);
    a.arrives();
    assert_eq!(a.v.app.steered, ["Open Calculator and add 5."]);
    assert!(a.v.s.queued.is_empty() && a.running());
}

#[test]
fn a_task_whose_sentence_is_over_before_it_began_ends_as_it_begins() {
    for off in [false, true] {
        let mut a = slow_app();
        a.say(&["Mum I will call"]);
        if off {
            a.v.with(|s, w, _| s.turn_off(w, "The hourly limit is reached.", "overlay"));
        } else {
            a.finish("Mum I will call you");
            a.says([heard("Mum, I will call you."), done()]);
        }
        a.v.wait(0.5);
        a.arrives();
        assert!(a.begun.len() == 1 && !a.running(), "{off}");
    }
}

#[test]
fn a_connection_lost_while_a_request_is_handed_over_leaves_its_task_going() {
    let mut a = app();
    a.utter(ADD);
    a.v.app.takes = None;
    a.says([heard("Open Calculator and add 5."), start("x")]);
    assert_eq!(a.v.steers(), ["Open Calculator and add 5."]);
    a.say(&["and then"]);
    a.lost();
    assert!(a.running());
    let task = a.v.app.task.clone();
    a.v.with(|s, w, _| s.steered(w, &task, "Open Calculator and add 5.", true));
    assert!(a.running());
}

#[test]
fn a_task_that_starts_too_late_ends_as_it_begins_and_the_person_is_asked_again() {
    // The overlay takes no second request while the first is on its way: one sent then would be lost without a word.
    let mut a = slow_app();
    a.say(&["Open Calculator and add"]);
    a.finish(ADD);
    a.says([heard("Open Calculator and add 5."), start("x"), done()]);
    a.v.wait(2.1);
    assert_eq!(a.early().len(), 1);
    let (_, _, taken, note) = a.v.last_intent();
    assert!(!taken && note.contains("Say it again"), "{note}");
    a.arrives();
    assert_eq!(a.begun, [AtStart::Withdrawn]);
    assert!(!a.running());
}

#[test]
fn a_request_runs_first_when_the_person_goes_on_before_its_reply() {
    for next in ["Mum I will call you", "and add five and six"] {
        for while_they_speak in [true, false] {
            let mut a = app();
            a.utter("Open Mail");
            a.v.ear.words.clear();
            a.v.begin();
            a.says([heard("Open Mail please.")]);
            if while_they_speak {
                a.says([start("x"), done()]);
            }
            a.say_more(&[next]);
            assert!(!a.early().contains(&(next, true)));
            a.finish(next);
            if !while_they_speak {
                a.says([start("x"), done()]);
            }
            a.says([heard(next)]);
            if !next.starts_with("Mum") {
                a.says([start("x")]);
            }
            a.says([done()]);
            let mut asked: Vec<&str> = a.early().iter().filter(|r| !r.1).map(|r| r.0).collect();
            asked.extend(a.v.steers());
            assert_eq!(asked.first(), Some(&"Open Mail please."), "{next} {while_they_speak}");
            assert!(a.running());
            let waits: &[&str] = if next.starts_with("Mum") { &[] } else { &[next] };
            assert_eq!(a.v.s.queued, waits, "{next} {while_they_speak}");
        }
    }
}

#[test]
fn an_older_sentence_does_not_move_to_the_task_that_begins() {
    let mut a = app();
    a.utter("Open Mail");
    let older = a.v.s.pending[0];
    a.v.begin();
    let newest = a.v.s.turn.unwrap();
    let before = a.v.s.epoch;
    a.v.s.epoch += 1;
    a.v.s.keep_said(newest, before);
    assert_eq!(a.v.s.turns.get(older).task_epoch, before);
    assert_eq!(a.v.s.turns.get(newest).task_epoch, before + 1);
}

#[test]
fn nothing_starts_early_while_a_start_that_was_given_up_may_still_come() {
    let mut a = slow_app();
    for _ in 0..2 {
        a.say(&["Open Calculator and add"]);
        a.finish(ADD);
        a.says([heard("Open Calculator and add 5."), done()]);
        a.v.wait(2.1);
    }
    assert_eq!(a.early().len(), 1);
    a.arrives();
    assert_eq!((a.begun.as_slice(), a.running()), (&[AtStart::Withdrawn][..], false));
    a.say(&["Open Calculator and add"]);
    assert_eq!(
        a.early().len(),
        2,
        "it came and is over: the next may start early again"
    );
}

#[test]
fn a_sentence_given_up_with_no_words_heard_is_asked_for_again() {
    let mut a = slow_app();
    a.say(&["Open Calculator and add"]);
    a.finish(ADD);
    a.says([done()]);
    a.v.wait(2.1);
    assert!(a.v.alerts().contains(&SAY_AGAIN));
}

#[test]
fn a_sentence_that_the_task_did_not_take_is_said_to_be_over_and_not_paused() {
    let mut a = app();
    a.v.app.takes = Some(false);
    a.utter(ADD);
    a.says([heard("Open Calculator and add 5."), start("x"), done()]);
    let said = a.v.alerts().join("\n");
    assert!(
        !a.running() && said.contains(SAY_AGAIN) && !said.contains("Resume"),
        "{said}"
    );
}

#[test]
fn a_task_is_dropped_once_and_voice_that_is_off_asks_for_nothing() {
    let mut a = app();
    a.say(&["Open Calculator and add"]);
    let n = a.v.s.turn.unwrap();
    for _ in 0..2 {
        a.v.with(|s, w, _| s.begin(w, vec![crate::model::Step::DropEarly(n)]));
    }
    assert!(a.v.alerts().len() == 1 && !a.running());
    a.v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    a.v.s.turns.at(n).early = true;
    a.v.with(|s, w, _| s.begin(w, vec![crate::model::Step::DropEarly(n)]));
    assert_eq!(a.v.alerts().len(), 1);
    assert_ne!(a.v.s.turns.get(n).task_epoch, NO_EPOCH);
}

#[test]
fn a_pause_said_in_the_sentence_that_started_the_task_holds_it() {
    let mut a = app();
    a.say(&["Open Calculator and", "Open Calculator and wait"]);
    assert!(a.running());
    a.finish("Open Calculator and wait stop");
    assert!(
        !a.running() || a.v.app.held == Held::Voice,
        "never on past a holding word"
    );
}

#[test]
fn a_number_that_cannot_be_shown_pauses_the_task_its_sentence_began() {
    let mut a = app();
    let words = "Open Calculator and add 1500\0"; // no question can be made of it
    a.say(&["Open Calculator and add"]);
    a.finish("Open Calculator and add 1500");
    assert!(a.running() && a.v.app.held == Held::No);
    a.says([heard_once(words), start(words)]);
    assert_eq!(a.v.alerts(), [SAY_AGAIN]);
    assert_eq!(a.v.app.held, Held::Voice, "before the reply is over");
    a.says([done()]);
    assert!(a.v.steers().is_empty());
    assert_eq!(a.v.app.ended, [End::Withdraw], "half a request does not go on");
}

/// A request with a number heard once: it was read back, and nothing began.
fn number_read_back() -> Overlay {
    let mut a = app();
    a.utter("pay 1500");
    a.says([heard_once("pay 1500"), start("pay 1500"), done(), done()]);
    assert!(a.early().is_empty() && a.v.s.unchecked.is_some());
    a
}

#[test]
fn the_answer_to_a_number_read_back_starts_no_task_of_its_own() {
    for (answer, call) in [
        ("yes go ahead please", None),
        ("no 1900 to anna", Some(start("no 1900 to anna"))),
    ] {
        let mut a = number_read_back();
        a.say(&["no", answer]);
        assert!(a.early().is_empty(), "a request waits for this answer");
        a.finish(answer);
        a.says([heard(answer)]);
        a.says(call);
        a.says([done()]);
        assert!(a.early().last().unwrap().0.contains("pay 1500"), "{answer}");
        assert!(a.running());
    }
}

#[test]
fn a_number_question_of_an_earlier_task_does_not_hold_back_an_early_start() {
    let mut a = number_read_back();
    a.v.start("Open Notes"); // typed instead of an answer
    a.v.stop();
    a.say(&[ADD]);
    assert_eq!(a.early(), [(ADD, true)]);
}

#[test]
fn a_question_whose_first_words_began_a_task_takes_it_back_and_is_answered() {
    let paris = "What is the capital of France";
    let mut a = app();
    a.say(&[paris]);
    assert!(a.running());
    a.finish(paris);
    a.says([heard(paris), ear("question", paris), done(), reply(0.1)]);
    assert_eq!(a.v.app.ended, [End::Withdraw]);
    assert_eq!(a.v.responses(), [crate::strings::ANSWER_ALOUD]);
    assert!(!a.v.audio().is_empty() && a.v.alerts().is_empty());
    a.says([done()]);
    assert!(a.v.s.is_on() && a.v.s.turn.is_none() && !a.running());
}

#[test]
fn the_echo_of_an_answer_starts_no_task_and_the_users_own_words_after_it_do() {
    let paris = "What is the capital of France";
    let mut a = app();
    a.v.app.listens = false;
    a.utter(paris);
    a.v.app.listens = true;
    let answer = said("The capital of France is Paris.");
    a.says([heard(paris), ear("question", paris), done(), answer, reply(2.0), done()]);
    a.say(&["The capital of France is"]);
    assert!(a.early().is_empty() && !a.running());
    a.finish("The capital of France is");
    a.says([heard("The capital of France is"), done()]);
    a.say(&["The capital of France is wrong so open the browser"]);
    assert!(a.running());
}

#[test]
fn a_call_that_waited_for_its_task_is_not_taken_for_a_sentence_on_a_newer_connection() {
    let mut a = slow_app();
    a.say(&["Open Calculator and add"]);
    a.finish(ADD);
    a.says([heard("Open Calculator and add 5."), start("x")]); // waits for the task to begin
    a.lost();
    a.v.utter_for("", 0.6);
    assert!(a.v.s.is_connected());
    let newer = a.v.s.pending[0];
    a.arrives();
    a.v.wait(0.1);
    assert!(!a.v.s.turns.get(newer).called && a.v.app.steered.is_empty());
}
