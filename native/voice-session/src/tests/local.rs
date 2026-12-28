//! `test_local_words.py`'s word table, and voice with no cloud model ([`LocalVoice`]): it pauses and drafts, no more.

use super::*;
use crate::local::LocalVoice;
use crate::strings::{HELD_NOT_CAUGHT, INPUT_STOPPED, NOT_OFFERED, SAY_AGAIN};
use crate::words::hold;

#[test]
fn hold_is_the_one_word_table() {
    for (heard, held) in [
        ("停", true),
        ("停一下", true),
        ("请停一下", true),
        ("先停一下吧", false),
        ("暂停", true),
        ("等一下", true),
        ("stop", true),
        ("STOP", true),
        ("Stop for a moment.", true),
        ("wait", true),
        ("hold on", true),
        ("okay, pause", true),
        // longer than a command: a sentence, the ear's
        ("停车场在哪里", false),
        ("等一下换成第二个", false),
        ("暂停按钮在哪里", false),
        ("Stop by the store and buy milk", false),
        // no holding word: the ear's
        ("听一下", false),
        ("轻一点", false),
        ("继续", false),
        ("取消", false),
        ("不做了", false),
        ("go on", false),
        ("cancel", false),
        ("嗯", false),
        ("", false),
        ("OK", false),
        ("waiting", false),
    ] {
        assert_eq!(hold(heard), held, "{heard}");
    }
}

struct Local {
    voice: LocalVoice,
    app: App,
    ear: Recognizer,
    now: f64,
    out: Vec<Output>,
}

impl Local {
    fn on(running: bool) -> Self {
        let mut voice = LocalVoice::default();
        voice.turn_on(true);
        let app = App {
            running,
            ..App::default()
        };
        Self {
            voice,
            app,
            ear: Recognizer::default(),
            now: 100.0,
            out: Vec::new(),
        }
    }

    fn mic(&mut self, edges: &[Edge<'_>], speaking: bool) {
        self.now += BLOCK_S;
        let block = Block {
            pcm: &loud(),
            edges,
            speaking,
            speech_s: 0.1,
        };
        let mut meter = Meter::default();
        let mut w = World {
            now: self.now,
            hands: &mut self.app,
            ledger: &mut meter,
            text: &Checks,
        };
        self.voice.mic(&mut w, &mut self.ear, &block);
        self.out.extend(self.voice.drain());
    }

    fn fell_behind(&mut self) {
        let mut meter = Meter::default();
        let mut w = World {
            now: self.now,
            hands: &mut self.app,
            ledger: &mut meter,
            text: &Checks,
        };
        self.voice.fell_behind(&mut w);
        self.out.extend(self.voice.drain());
    }

    fn begin(&mut self, words: &str) {
        self.ear.words = words.into();
        self.mic(&[Edge::Start(&loud())], true);
    }

    fn utter(&mut self, words: &str) {
        self.begin(words);
        self.mic(&[], true);
        self.mic(&[Edge::End], false);
    }

    fn events(&self) -> Vec<&Event> {
        self.out
            .iter()
            .filter_map(|o| if let Output::Event(e) = o { Some(e) } else { None })
            .collect()
    }
}

#[test]
fn a_holding_word_pauses_the_running_task_as_it_is_heard() {
    let mut l = Local::on(true);
    l.begin("停一下");
    assert_eq!(l.app.held, Held::Voice);
    assert!(l.events().is_empty());
}

#[test]
fn no_other_word_touches_the_running_task_and_none_goes_on_ends_or_answers() {
    for words in [
        "continue",
        "继续",
        "yes",
        "可以",
        "cancel",
        "改成发给李四",
        "open the calculator",
    ] {
        let mut l = Local::on(true);
        l.app.held = Held::Voice;
        l.app.question = Some(Question {
            id: "c1".into(),
            words: "Allow paste?".into(),
        });
        l.utter(words);
        assert!(l.app.held == Held::Voice && l.app.running && l.app.ending.is_none());
        assert!(l.out.is_empty() && l.app.question.is_some(), "{words}");
        let mut l = Local::on(true);
        l.utter(words);
        assert!(
            l.app.held == Held::No && l.out.is_empty(),
            "talk in the room holds nothing"
        );
    }
}

#[test]
fn a_sentence_said_while_no_task_runs_is_only_offered() {
    let mut l = Local::on(false);
    l.utter("Open Calculator");
    let draft = Event::Request {
        text: "Open Calculator".into(),
        heard: String::new(),
        submit: false,
        early: false,
    };
    assert_eq!(l.events(), [&draft]);
}

#[test]
fn a_command_a_path_or_a_task_since_the_first_word_offers_nothing() {
    for words in ["stop", "", "  "] {
        let mut l = Local::on(false);
        l.utter(words);
        assert!(l.out.is_empty(), "{words}");
    }
    for words in ["/handoff", "open http://example"] {
        let mut l = Local::on(false);
        l.utter(words);
        assert_eq!(
            l.events(),
            [&Event::Alert(NOT_OFFERED.into())],
            "{words}: said, never offered"
        );
    }
    let mut l = Local::on(false);
    l.begin("Open Calculator");
    l.app.running = true;
    l.mic(&[Edge::End], false);
    assert!(l.out.is_empty());
    let mut l = Local::on(true);
    l.begin("Open Calculator");
    l.app.running = false;
    l.mic(&[Edge::End], false);
    assert!(l.out.is_empty());
    let mut l = Local::on(false);
    l.voice.turn_on(false);
    l.utter("Open Calculator");
    assert!(l.out.is_empty(), "commands only");
}

#[test]
fn a_noise_taken_back_offers_nothing() {
    let mut l = Local::on(false);
    l.begin("Open Calculator");
    l.mic(&[Edge::Cancel], false);
    l.mic(&[Edge::End], false);
    assert!(l.out.is_empty());
}

#[test]
fn a_failure_holds_the_task_and_turns_voice_off() {
    for at in 0..3 {
        let mut l = Local::on(true);
        (l.ear.fails_at_start, l.ear.fails, l.ear.fails_at_end) = (at == 0, at == 1, at == 2);
        l.utter("open the calculator");
        assert!(l.app.held == Held::Voice && !l.voice.is_on());
        assert_eq!(l.events(), [&Event::Alert(INPUT_STOPPED.into())]);
        l.ear = Recognizer::default();
        l.utter("Open Calculator");
        assert_eq!(l.out.len(), 1, "off is off");
    }
}

#[test]
fn lost_microphone_blocks_pause_the_task_and_offer_none_of_the_sentence() {
    for running in [true, false] {
        let mut l = Local::on(running);
        l.begin("Open Calculator");
        l.fell_behind();
        l.mic(&[], true);
        l.mic(&[Edge::End], false);
        let told = if running { HELD_NOT_CAUGHT } else { SAY_AGAIN };
        assert_eq!(l.events(), [&Event::Alert(told.into())]);
        assert_eq!(l.app.held, if running { Held::Voice } else { Held::No });
        assert!(l.voice.is_on());
    }
}

#[test]
fn lost_blocks_outside_a_sentence_or_with_commands_only_are_told_to_nobody() {
    for (dictates, speaking) in [(false, true), (true, false)] {
        let mut l = Local::on(false);
        l.voice.turn_on(dictates);
        if speaking {
            l.begin("Open Calculator");
        }
        l.fell_behind();
        assert!(l.out.is_empty());
    }
}

#[test]
fn a_holding_word_that_only_the_whole_sentence_shows_still_pauses() {
    let mut l = Local::on(true);
    l.ear.last = Some("停一下".into());
    l.utter("");
    assert_eq!(l.app.held, Held::Voice);
}

#[test]
fn a_sentence_without_end_is_cut_and_the_detector_starts_afresh() {
    let mut l = Local::on(false);
    l.begin("and now the news");
    for _ in 0..1600 {
        l.mic(&[], true);
    }
    assert_eq!(l.out.iter().filter(|o| **o == Output::ResetDetector).count(), 1);
}

#[test]
fn off_it_hears_nothing() {
    let mut l = Local::on(true);
    l.voice.turn_off();
    l.utter("停一下");
    assert!(l.ear.begun == 0 && l.app.held == Held::No);
}
