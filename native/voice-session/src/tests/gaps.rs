//! Cases with no Python test of their own: a new sentence while something said before is still being done, a switch or a
//! connection that changes in between, and what is kept of a sentence once it is over.

use vayun_realtime::port::Progress;
use vayun_realtime::rules::TaskState;

use super::*;
use crate::strings;
use crate::turn::Picture;

const FIRST: &str = "打开计算器帮我算一下";
const REST: &str = "三加五加七等于多少";
const PAY: &str = "transfer 1500 to Anna";

/// A running task whose request was cut off, and the rest of it said right after, on its way to the task.
fn rest_on_its_way() -> Voice {
    let mut v = Voice::on();
    v.speak(FIRST);
    v.says([ear_with("request", FIRST, json!({"complete": false})), done()]);
    v.start(FIRST);
    v.app.takes = None;
    v.utter("");
    v.says([heard(REST), ear("unclear", REST), done()]);
    assert_eq!((v.steers().len(), v.app.held), (1, Held::Speaking));
    v
}

fn takes_it(v: &mut Voice, taken: bool) {
    let (task, text) = (v.app.task.clone(), (*v.steers().last().unwrap()).to_owned());
    assert!(v.with(|s, w, _| s.steered(w, &task, &text, taken)));
}

/// A number heard once was read back, and the task waits for a yes.
fn asked() -> Voice {
    let mut v = Voice::running();
    v.speak("");
    v.says([heard_once(PAY), old_text("steer", PAY), done(), done()]);
    assert_eq!(v.app.held, Held::Voice);
    v
}

// --- the person speaks again while something is still being done ----------------------------------------------------

#[test]
fn a_change_taken_while_the_person_speaks_again_keeps_the_task_held_for_what_they_say() {
    let mut v = rest_on_its_way();
    v.begin();
    v.go_on(0.6);
    takes_it(&mut v, true);
    assert_eq!(v.app.held, Held::Speaking, "never on while they speak");
    assert_eq!(
        v.last_intent(),
        ("steer", v.steers()[0], true, ""),
        "the bar shows what it became"
    );
    v.end();
    v.says([heard("嗯"), ear("ack", "嗯"), done()]);
    assert_eq!(v.app.held, Held::No, "the newer sentence lets it go on");
    // Taken back as a noise: nothing holds it any more.
    let mut v = rest_on_its_way();
    v.begin();
    takes_it(&mut v, true);
    v.knock_taken_back();
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_yes_that_is_on_its_way_lets_nothing_go_on_over_a_newer_stop_or_sentence() {
    for newer in ["停", ""] {
        let mut v = asked();
        v.app.takes = None;
        v.speak("yes");
        assert_eq!(v.steers(), [PAY]);
        if newer.is_empty() {
            v.begin();
        } else {
            v.utter_for(newer, 0.4);
        }
        takes_it(&mut v, true);
        assert_eq!(v.app.held, Held::Voice, "{newer:?}");
    }
    let mut v = asked(); // the same for words that correct the number
    v.app.takes = None;
    v.speak("no, 1900");
    v.says([ear("change", "no, 1900")]);
    v.utter_for("停", 0.4);
    takes_it(&mut v, true);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_yes_spoken_over_starts_its_request_only_after_the_newer_sentence() {
    let new_task = || {
        let mut v = Voice::on();
        v.speak("");
        v.says([heard_once(PAY), old_text("start_task", PAY), done(), done()]);
        v.utter("yes");
        v.begin(); // the person goes on
        v.says([heard("yes"), ear("ack", "yes"), done()]);
        assert!(v.requests().is_empty(), "not while they speak");
        v
    };
    let mut v = new_task();
    v.go_on(0.8);
    v.end();
    v.says([heard("thank you"), ear("chat", "thank you"), done()]);
    assert_eq!(v.request_texts(), [PAY]);
    let mut v = new_task();
    v.ear.words = "stop".into();
    v.go_on(0.4);
    v.end();
    v.wait(1.0);
    assert!(v.requests().is_empty(), "they said stop after the yes");
}

#[test]
fn a_yes_with_a_stop_after_it_starts_nothing_and_says_so() {
    for running in [false, true] {
        let mut v = if running { Voice::running() } else { Voice::on() };
        v.speak("");
        v.says([heard_once(PAY), old_text("start_task", PAY), done(), done()]);
        if running {
            v.with(|s, w, _| {
                w.hands.resume(); // the button
                s.resumed_by_button(w);
            });
        }
        v.utter("");
        v.utter_for("停", 0.4);
        v.says([heard("yes"), ear("ack", "yes"), done()]); // the reply to the yes came late
        assert!(v.requests().is_empty() && v.queue().is_none(), "{running}");
        let refused = v.events.iter().any(|e| match e {
            Event::Intent { text, done, note, .. } => text == PAY && !done && note == strings::STOPPED_AFTER,
            _ => false,
        });
        assert!(refused, "{running}");
        assert_eq!(v.app.held == Held::Voice, running);
    }
}

#[test]
fn a_yes_that_the_app_said_itself_confirms_no_number() {
    let mut v = asked();
    v.says([]);
    v.s.app_said
        .push((None, "I heard 1500. Say yes if that is right.".into()));
    v.s.overlap.until = v.now + 5.0;
    v.speak("yes");
    v.says([ear("ack", "yes"), done()]);
    assert!(v.steers().is_empty() && v.app.held == Held::Voice);
    v.s.overlap.until = 0.0;
    v.wait(1.0);
    v.speak("yes"); // the person's own still counts
    v.says([done()]);
    assert_eq!(v.steers(), [PAY]);
}

#[test]
fn a_change_with_no_words_heard_neither_corrects_nor_drops_the_number_asked_about() {
    let mut v = asked();
    v.speak("");
    v.says([old_text("steer", "transfer 1900 to Anna"), done()]);
    assert!(v.steers().is_empty() && v.app.held == Held::Voice);
    v.speak("yes");
    v.says([done()]);
    assert_eq!(v.steers(), [PAY]);
}

#[test]
fn a_yes_to_a_new_request_lets_it_wait_behind_the_task_that_runs() {
    let mut v = Voice::running();
    v.speak("");
    v.says([heard_once(PAY), old_text("start_task", PAY), done(), done()]);
    v.speak("yes");
    v.says([done()]);
    assert!(v.requests().is_empty() && v.steers().is_empty());
    assert_eq!(v.queue(), Some((PAY, 1)));
    v.finish("Done.");
    assert_eq!(v.request_texts(), [PAY]);
}

#[test]
fn after_a_yes_a_later_pause_ends_with_continue() {
    let mut v = asked();
    v.speak("yes");
    v.says([done()]);
    assert_eq!((v.steers(), v.app.held), (vec![PAY], Held::No));
    v.utter_for("停", 0.4);
    v.speak("continue");
    v.says([ear("resume", "continue"), done()]);
    assert_eq!(v.app.held, Held::No, "the number was settled");
}

#[test]
fn two_requests_spoken_over_start_one_after_the_other_in_the_order_said() {
    let mut v = Voice::on();
    v.utter("");
    v.utter("");
    v.begin();
    for words in ["open the calculator", "write a short poem"] {
        v.says([heard(words), ear("request", words), done()]);
    }
    assert!(v.requests().is_empty());
    v.go_on(0.8);
    v.end();
    v.says([heard("thank you"), ear("chat", "thank you"), done()]);
    assert_eq!(v.request_texts(), ["open the calculator"]);
    assert_eq!(v.queue(), Some(("write a short poem", 1)));
    v.start("open the calculator");
    v.finish("Done.");
    assert_eq!(v.request_texts(), ["open the calculator", "write a short poem"]);
}

#[test]
fn a_noise_over_the_next_task_holds_it_only_until_the_old_sentence_ends() {
    let mut v = Voice::running();
    v.utter("");
    v.stop();
    v.start("Write the summary");
    v.begin();
    v.knock_taken_back();
    v.says([heard("嗯"), done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_word_too_short_to_answer_which_one_leaves_the_question_open() {
    let mut v = Voice::running();
    v.speak("把那个文件删掉");
    v.says([
        ear_with("change", "把那个文件删掉", json!({"needs_which": true})),
        done(),
        done(),
    ]);
    v.speak("好");
    v.says([ear("change", "好"), done()]);
    assert!(v.steers().is_empty() && v.app.held == Held::Voice);
    v.speak("桌面上的第二个");
    v.says([ear("change", "桌面上的第二个"), done()]);
    assert_eq!(v.steers(), ["把那个文件删掉，桌面上的第二个"]);
}

#[test]
fn a_task_that_begins_while_the_person_speaks_is_told_before_their_sentence_ends() {
    let mut v = Voice::on();
    v.begin();
    v.go_on(1.0);
    let before = v.sent.len();
    v.start("Export this report");
    v.go_on(0.2);
    v.end();
    let sent = &v.sent[before..];
    let at = |wanted: fn(&Send) -> bool| sent.iter().position(wanted).unwrap();
    assert!(at(|s| matches!(s, Send::Task(task) if task.running)) < at(|s| *s == Send::SpeechEnd));
}

#[test]
fn a_holding_word_in_the_transcript_pauses_before_the_model_has_replied() {
    let mut v = Voice::running();
    v.utter("");
    assert_eq!(v.app.held, Held::Speaking);
    v.says([heard("等一下")]);
    assert_eq!(v.app.held, Held::Voice);
}

// --- a connection that never opens, and a reply that never comes -----------------------------------------------------

#[test]
fn a_connection_nobody_reports_on_is_given_up_and_the_sentence_that_waits_for_it_keeps_the_task_paused() {
    let mut v = Voice::off(Limits::default(), able());
    v.line = Line::Hangs;
    v.turn_on(false);
    v.start("Export this report");
    let first = v.conn();
    v.utter("");
    v.wait(35.0);
    assert!(v.closed.is_empty(), "a slow one still has its time");
    v.wait(10.0);
    assert_eq!(v.closed, [first]);
    assert_eq!(v.app.held, Held::Voice);
    assert!(v.s.after_open.is_empty() && v.s.turn.is_none());
    v.wait(2.0);
    assert_eq!(v.openings.len(), 2, "another one is tried");
    v.with(|s, w, _| s.connected(w, first, Ok(())));
    assert_eq!(v.closed, [first, first], "the late one is not taken");
}

#[test]
fn a_connection_that_breaks_while_it_opens_gives_up_what_waits_for_it() {
    let mut v = Voice::off(Limits::default(), able());
    v.line = Line::Hangs;
    v.turn_on(false);
    v.start("Export this report");
    let first = v.conn();
    v.utter("");
    v.with(|s, w, _| s.link_lost(w, first));
    assert_eq!(v.app.held, Held::Voice);
    assert!(v.s.after_open.is_empty() && v.reasons().contains(&strings::UNREACHABLE));
    v.wait(2.5);
    assert_eq!(v.openings.len(), 2, "another one is tried");
}

#[test]
fn a_command_kept_here_does_not_end_the_wait_for_the_request_before_it() {
    let mut v = Voice::on();
    v.utter("open the calculator and add three and five");
    let first = v.conn();
    v.utter_for("停", 0.4);
    assert!(v.closed.is_empty());
    v.wait(10.0);
    assert_eq!(v.closed, [first], "the reply that never came is given up");
    assert!(v.s.pending.is_empty());
    assert_eq!(
        v.alerts(),
        [strings::SAY_AGAIN],
        "never silence for words the person said"
    );
}

#[test]
fn after_a_change_with_no_reply_and_a_stop_continue_is_refused_and_says_why() {
    let mut v = Voice::running();
    v.utter("改成发给李四然后保存");
    v.utter_for("停", 0.4);
    v.wait(10.0);
    assert_eq!(v.app.held, Held::Voice);
    v.speak("继续");
    v.says([ear("resume", "继续"), done()]);
    assert_eq!(v.app.held, Held::Voice, "not on with the old plan");
    assert_eq!(v.last_intent().3, strings::UNDELIVERED_ZH);
}

#[test]
fn blocks_lost_before_a_sentence_is_handed_over_keep_all_of_it_here() {
    for connected in [true, false] {
        let mut v = Voice::off(Limits::default(), able());
        if !connected {
            v.line = Line::Hangs;
        }
        v.turn_on(false);
        v.start("Export this report");
        v.begin();
        v.with(|s, w, _| s.fell_behind(w));
        assert_eq!(
            (v.app.held, v.reasons().last()),
            (Held::Voice, Some(&strings::SLOW_NETWORK))
        );
        v.go_on(8.0);
        v.end();
        if !connected {
            let id = v.conn();
            v.with(|s, w, _| s.connected(w, id, Ok(()))); // what waited for it would go now
        }
        assert_eq!(v.audio_sent(), 0, "its pieces are never joined");
        assert_eq!(v.app.held, Held::Voice);
        // It is said again when it happens again.
        v.with(|s, w, _| s.fell_behind(w));
        assert_eq!(v.marked("live_input_behind").len(), 2);
    }
}

// --- voice goes off --------------------------------------------------------------------------------------------------

#[test]
fn voice_off_ends_a_task_begun_on_a_sentence_that_waited_for_its_connection() {
    for another in [true, false] {
        let mut v = Voice::off(
            Limits {
                early_start: true,
                ..Limits::default()
            },
            able(),
        );
        v.app.listens = true;
        v.line = Line::Hangs;
        v.turn_on(false);
        v.utter("open the calculator and add three and five");
        assert_eq!(v.requests().len(), 1, "it began on the first words");
        let words = v.request_texts()[0].to_owned();
        v.start(&words);
        if another {
            v.begin(); // another sentence is the open one now
        }
        v.with(|s, w, _| s.turn_off(w, "", "overlay"));
        assert_eq!(
            v.app.ended,
            [End::Withdraw],
            "nobody would tell it that the sentence is over"
        );
    }
}

#[test]
fn nothing_said_before_voice_went_off_is_answered_after_it_is_on_again() {
    let mut v = asked();
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    v.turn_on(false);
    v.speak("yes");
    v.says([done()]);
    assert!(v.steers().is_empty() && v.app.held != Held::No);

    let mut v = Voice::on();
    v.speak("press that button");
    v.says([
        ear_with("request", "press that button", json!({"needs_which": true})),
        done(),
        done(),
    ]);
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    v.turn_on(false);
    v.speak("the red one");
    v.says([ear("request", "the red one"), done()]);
    assert_eq!(v.request_texts(), ["the red one"]);
}

#[test]
fn a_stop_said_before_the_task_began_counts_after_voice_went_off() {
    let mut v = Voice::on();
    v.speak("open the calculator");
    v.says([ear("request", "open the calculator"), done()]);
    v.utter_for("停", 0.4);
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    assert_eq!(v.start("open the calculator"), AtStart::Paused);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_recognizer_that_fails_to_load_pauses_the_task_over_what_was_said_meanwhile() {
    for speaking in [true, false] {
        let mut v = Voice::off(Limits::default(), able());
        v.turn_on_with(Start {
            ear: EarState::Loading,
            sound: true,
            answers: false,
            language: None,
        });
        v.start("Export this report");
        if speaking {
            v.begin(); // it may be "stop", and nothing here can hear it
        }
        v.with(|s, w, _| s.ear_loaded(w, false));
        assert!(!v.s.is_on());
        assert_eq!(v.app.held, if speaking { Held::Voice } else { Held::No });
    }
}

// --- what is kept, and how much --------------------------------------------------------------------------------------

#[test]
fn a_transcript_that_does_not_fit_runs_nothing_and_keeps_the_task_paused() {
    let mut v = Voice::running();
    v.utter("");
    v.says([heard("改成发给李四")]);
    v.says((0..200).map(|_| heard(&"字".repeat(1000))));
    v.says([ear("change", "改成发给李四"), done()]);
    assert!(v.steers().is_empty(), "the rest of it may take it back");
    assert_eq!(v.app.held, Held::Voice);
    assert!(v.s.lines.is_empty());
}

#[test]
fn what_a_new_connection_is_told_stays_small_and_keeps_the_newest_words() {
    let mut v = Voice::on();
    for i in 0..8 {
        v.speak(&format!("{i} {}", "字".repeat(4000)));
        v.says([ear("chat", "字"), done()]);
    }
    let id = v.conn();
    v.with(|s, w, _| s.link_lost(w, id));
    v.wait(1.0);
    let told = v.sent.iter().rev().find_map(|s| match s {
        Send::Context(text) => Some(text.clone()),
        _ => None,
    });
    let told = told.expect("a context");
    assert!(told.len() <= 32 * 1024, "{}", told.len());
    assert!(told.contains("\n7 ") && !told.contains("\n0 "));
}

#[test]
fn replies_that_wait_behind_a_change_are_bounded_by_their_size_too() {
    let mut v = Voice::running();
    v.app.takes = None;
    v.speak("改成发给李四");
    v.says([ear("change", "改成发给李四")]);
    let id = v.conn();
    v.says((0..200).map(|_| reply(4.0))); // 192 000 bytes each
    assert_eq!(v.closed, [id]);
}

#[test]
fn a_sentence_that_is_over_keeps_no_sound_and_no_picture() {
    let mut v = Voice::running();
    v.app.screen = true;
    let kept = |v: &Voice, n: u32| {
        let turn = v.s.turns.get(n);
        (turn.buffer.len(), matches!(turn.picture, Picture::None))
    };
    v.utter_for("停一下", 0.4);
    assert_eq!(kept(&v, 1), (0, true));
    let (n, _) = v.pictures[0];
    v.with(|s, w, _| s.picture(w, n, Some(vec![1, 2, 3])));
    assert_eq!(kept(&v, 1), (0, true), "it came too late");
    v.stop();
    v.start("Export this report");
    v.utter("");
    let (n, _) = *v.pictures.last().unwrap();
    v.with(|s, w, _| s.picture(w, n, Some(vec![1, 2, 3])));
    assert_eq!(kept(&v, n), (0, true));
    v.says([LiveEvent::Progress(Progress::NoSpeech), done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_picture_of_the_last_tasks_window_never_goes_as_the_next_tasks() {
    let mut v = Voice::running();
    v.app.screen = true;
    v.begin();
    v.stop();
    v.start("Write the summary");
    v.go_on(0.8);
    let (n, task) = v.pictures[0];
    assert!(task);
    v.with(|s, w, _| s.picture(w, n, Some(vec![1, 2, 3])));
    v.end();
    assert!(!v.sent.iter().any(|s| matches!(s, Send::Frame { .. })));
}

// --- the question on screen ------------------------------------------------------------------------------------------

#[test]
fn a_question_whose_words_are_not_shared_can_still_be_answered_by_voice() {
    let mut v = Voice::answering();
    v.app.question = Some(Question {
        id: "c1".into(),
        words: String::new(),
    });
    v.app.asking = true;
    v.utter("");
    let told = v.sent.iter().rev().find_map(|s| match s {
        Send::Task(view) => Some(view.clone()),
        _ => None,
    });
    let told = told.expect("the model is told");
    assert!(TaskState::of(&told).confirm, "or a yes is taken for something else");
    assert_eq!(told.question.as_deref(), Some(strings::QUESTION_UNSHOWN));
    v.says([
        heard("可以"),
        ear_with("answer", "可以", json!({"answer": "allow"})),
        done(),
    ]);
    assert_eq!(v.answers(), [("c1", true)]);
}
