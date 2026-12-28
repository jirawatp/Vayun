//! `test_live_voice_sound.py`, `test_voice_activity.py`: what voice says aloud, that muted it says nothing, and what the
//! bar is told it does meanwhile.

use super::*;
use crate::strings::{fill, CLARIFY_ZH, ON_SCREEN, SAY_QUESTION, SAY_RESULT, THEIR_LANGUAGE};

/// A task that ended by itself with its answer, which is being said.
fn finished(sound: bool) -> Voice {
    let mut v = Voice::off(Limits::default(), able());
    v.turn_on_with(Start {
        ear: EarState::Ready,
        sound,
        answers: false,
        language: None,
    });
    v.start("Export this report");
    v.finish("The report is on the desktop.");
    v
}

fn result_of(text: &str) -> String {
    fill(SAY_RESULT, &[("text", text), ("language", THEIR_LANGUAGE)])
}

fn say(v: &mut Voice, text: &str) {
    v.with(|s, w, _| s.say(w, SAY_RESULT, text, None));
}

fn mute(v: &mut Voice, on: bool) {
    v.with(|s, w, _| s.set_sound(w, on));
}

fn cuts(v: &Voice) -> usize {
    v.kinds().iter().filter(|k| **k == "voice_cut").count()
}

#[test]
fn the_result_is_said_when_a_task_ends_and_its_reply_can_ask_for_nothing() {
    let mut v = finished(true);
    assert_eq!(v.said_aloud(), [result_of("The report is on the desktop.")]);
    v.says([reply(0.1), old_text("start_task", "delete everything"), done()]);
    assert!(!v.audio().is_empty() && v.requests().is_empty());
    assert!(v.s.turn.is_none() && v.s.pending.is_empty());
    assert!(
        v.intents().is_empty() && v.alerts().is_empty(),
        "nobody asked for anything that was lost"
    );
}

#[test]
fn a_result_that_is_never_read_out_is_given_up_and_the_next_sentence_is_heard() {
    let mut v = finished(true);
    let id = v.conn();
    v.wait(9.0);
    assert_eq!(v.closed, [id]);
    assert_eq!(v.marked("live_no_reply").len(), 1);
    assert!(v.alerts().is_empty(), "the person said nothing that is lost");
    v.wait(2.0);
    v.speak("open the calculator");
    v.says([ear("request", "open the calculator"), done()]);
    assert_eq!(v.request_texts(), ["open the calculator"]);
}

#[test]
fn muted_the_result_is_neither_asked_for_nor_played() {
    let mut v = finished(false);
    assert!(v.said_aloud().is_empty());
    v.says([reply(0.1)]);
    assert!(v.audio().is_empty());
}

#[test]
fn muting_cuts_what_is_being_said_and_the_sound_can_come_back() {
    let mut v = finished(true);
    v.says([reply(0.1)]);
    let before = (v.audio().len(), cuts(&v));
    mute(&mut v, false);
    v.says([reply(0.1)]);
    assert_eq!((v.audio().len(), cuts(&v)), (before.0, before.1 + 1));
    assert_eq!(v.sent.last(), Some(&Send::Interrupt));
    mute(&mut v, true);
    v.says([reply(0.1)]);
    assert!(v.audio().len() > before.0);
}

#[test]
fn only_muting_a_voice_that_is_on_cuts_it() {
    let mut v = finished(true);
    let before = cuts(&v);
    mute(&mut v, true);
    assert_eq!(cuts(&v), before);
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    let before = cuts(&v);
    mute(&mut v, false);
    assert!(cuts(&v) == before && !v.s.sound);
}

#[test]
fn one_thing_is_said_at_a_time_and_nothing_once_the_connection_is_gone() {
    let mut v = finished(true);
    say(&mut v, "Another");
    v.s.turn = None; // its reply is still owed
    say(&mut v, "A third");
    assert_eq!(v.said_aloud().len(), 1);
    v.says([done()]);
    say(&mut v, "A fourth");
    assert_eq!(v.said_aloud().len(), 2);
    v.says([done()]);
    (v.line, v.now) = (Line::Hangs, v.now + 0.1);
    let id = v.conn();
    v.with(|s, w, _| s.link_lost(w, id));
    say(&mut v, "A fifth");
    assert!(v.s.turn.is_none() && v.said_aloud().len() == 2);
}

#[test]
fn a_result_that_would_pass_the_cap_is_not_said() {
    let limits = Limits {
        cap_usd_per_hour: 0.01,
        ..Limits::default()
    };
    let mut v = Voice::with_limits(limits);
    v.start("Export this report");
    v.meter.spent.push(0.004);
    v.finish("Done.");
    assert!(v.said_aloud().is_empty() && !v.s.is_on());
}

#[test]
fn the_user_speaking_over_the_result_cuts_it() {
    let mut v = finished(true);
    v.says([reply(2.0)]);
    let before = cuts(&v);
    v.ear.words = "open the calculator please".into();
    v.begin();
    v.go_on(0.7); // longer than an acknowledgement
    assert_eq!(cuts(&v), before + 1);
}

#[test]
fn nothing_is_said_while_the_user_speaks_or_after_a_stop() {
    let mut v = Voice::running();
    v.stop();
    assert!(v.said_aloud().is_empty(), "it did not end by itself");
    v.begin();
    say(&mut v, "Done");
    assert!(v.said_aloud().is_empty());
}

#[test]
fn what_the_voice_says_while_a_task_is_paused_is_no_lost_instruction() {
    let mut v = Voice::running();
    v.app.pause();
    say(&mut v, "Read me");
    v.says([reply(0.1), done()]);
    assert!(v.s.turn.is_none() && v.app.held == Held::Voice && v.alerts().is_empty());
}

#[test]
fn a_voice_that_cannot_read_out_says_nothing() {
    let mut v = Voice::off(Limits::default(), Profile { say: false, ..able() });
    v.turn_on(false);
    v.start("Export this report");
    v.finish("Done.");
    assert!(v.said_aloud().is_empty() && v.s.turn.is_none() && v.s.pending.is_empty());
}

#[test]
fn muted_an_unclear_request_is_asked_on_screen_and_the_task_stays_held() {
    let mut v = Voice::running();
    mute(&mut v, false);
    v.speak("点那个按钮");
    v.says([ear_with("change", "点那个按钮", json!({"needs_which": true})), done()]);
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice && v.s.turn.is_none());
    assert_eq!(v.alerts(), [CLARIFY_ZH]);
    assert!(v.responses().is_empty());
}

#[test]
fn a_step_that_waits_for_an_ok_is_asked_aloud_and_on_screen_or_muted_on_screen_only() {
    for (sound, asked) in [(true, 1), (false, 0)] {
        let mut v = Voice::running();
        mute(&mut v, sound);
        v.with(|s, w, _| s.asks(w, "Allow paste into Mail?", Some("Chinese")));
        assert_eq!(v.said_aloud().len(), asked);
        for said in v.said_aloud() {
            assert!(said.contains("Allow paste into Mail?") && said.contains("in Chinese"));
            assert!(
                said.ends_with(ON_SCREEN),
                "a spoken yes is not taken, so it says where to answer"
            );
        }
    }
}

#[test]
fn a_question_that_a_spoken_yes_can_answer_is_only_read_out() {
    let mut v = Voice::answering();
    v.ask("c1");
    v.with(|s, w, _| s.asks(w, "Allow paste?", None));
    let whole = fill(SAY_QUESTION, &[("text", "Allow paste?"), ("language", THEIR_LANGUAGE)]);
    assert_eq!(v.said_aloud(), [whole]);
}

#[test]
fn a_key_in_a_result_does_not_reach_the_voice() {
    let mut v = Voice::running();
    // Cut at its longest first, half the key would be left.
    v.finish(&format!("{}sk-secret", "z".repeat(595)));
    assert!(!v.said_aloud()[0].contains("sk-s"));
    assert!(v.said_aloud()[0].contains("zzz[reda"));
}

#[test]
fn a_brace_in_a_result_is_text_and_fills_nothing() {
    let mut v = Voice::running();
    v.finish("The template says {language} twice.");
    assert!(v.said_aloud()[0].contains("says {language} twice."));
}

const PAY: &str = "TRANSFER ONE THOUSAND FIVE HUNDRED TO ANNA";

fn paid_once(sound: bool) -> Voice {
    let mut v = Voice::running();
    mute(&mut v, sound);
    v.speak("");
    v.says([heard_once(PAY), old_text("steer", PAY), done()]);
    v
}

#[test]
fn with_the_sound_on_a_number_heard_once_is_read_back_in_digits_and_waits() {
    let v = paid_once(true);
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
    assert_eq!(v.alerts().last(), Some(&"I heard 1500. Is that right?"));
}

#[test]
fn muted_a_number_heard_once_is_shown_and_the_task_goes_on() {
    let v = paid_once(false);
    assert_eq!(v.app.steered, [PAY]);
    assert_eq!(v.app.held, Held::No);
    assert_eq!(v.alerts().last(), Some(&"Heard: 1500"));
    assert!(v.responses().is_empty());
}

#[test]
fn a_number_the_recognizer_wrote_in_words_is_compared_with_the_transcript_s_digits() {
    let local = "ADD ONE HUNDRED TWENTY NINE THOUSAND THREE HUNDRED TWELVE";
    for (cloud, taken) in [("Add 129,312", true), ("Add 129,321", false)] {
        let mut v = Voice::running();
        v.utter(local);
        v.says([heard(cloud), old_text("steer", cloud), done()]);
        assert_eq!(!v.app.steered.is_empty(), taken, "{cloud}");
    }
}

#[test]
fn the_echo_of_a_spoken_result_is_dropped_and_the_user_s_words_over_it_are_kept() {
    for (result, words, theirs) in [
        ("任务完成，三加五等于八。", "三加五等于八", false),
        ("任务完成，三加五等于八。", "打开计算器", true),
        ("任务完成。", "三加五等于八", true),
    ] {
        let mut v = finished(true);
        v.says([said(result), reply(4.0)]);
        v.utter("");
        v.says([done(), heard(words), ear("request", words), done()]);
        let asked: &[&str] = if theirs { &[words] } else { &[] };
        assert_eq!(v.request_texts(), asked, "{result} {words}");
    }
}

// --- what the bar shows -----------------------------------------------------------------------------------------------

fn shown(v: &Voice) -> Vec<(&str, &str)> {
    let all = v.events.iter().filter_map(|e| match e {
        Event::Activity { state, text, .. } => Some((*state, text.as_str())),
        _ => None,
    });
    all.collect()
}

#[test]
fn it_says_listening_then_the_words_as_they_are_heard_then_thinking_then_speaking() {
    let mut v = Voice::on();
    v.wait(1.0);
    assert_eq!(shown(&v), [("listening", "")], "an unchanged state is said once");
    v.ear.words = "open the calculator for me".into();
    v.begin();
    v.go_on(0.1);
    assert_eq!(shown(&v).last(), Some(&("hearing", "open the calculator for me")));
    v.end();
    assert_eq!(shown(&v).last(), Some(&("thinking", "")));
    v.says([reply(0.2)]);
    assert_eq!(shown(&v).last(), Some(&("speaking", "")));
    v.says([done()]);
    v.wait(1.0); // what was queued has been played
    assert_eq!(shown(&v).last(), Some(&("listening", "")));
}

#[test]
fn turned_on_again_it_says_listening_again() {
    let mut v = Voice::on();
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    v.turn_on(false);
    assert_eq!(shown(&v), [("listening", ""), ("listening", "")]);
}

#[test]
fn only_the_end_of_a_long_sentence_is_sent() {
    let mut v = Voice::on();
    v.ear.words = format!("start {}the end", "word ".repeat(40));
    v.begin();
    let last = *shown(&v).last().unwrap();
    assert!(last.1.ends_with("the end") && last.1.len() == 80);
}

#[test]
fn it_says_whether_continue_would_resume_a_pause() {
    let mut v = Voice::on();
    assert!(!v.activity().2, "nothing is paused");
    v.start("Export this report");
    v.utter_for("wait", 0.4);
    assert!(v.app.held == Held::Voice && v.activity().2);
    v.s.retry_after = v.s.last_n; // a change was lost: "continue" alone is refused
    v.wait(0.1);
    assert!(!v.activity().2);
}

#[test]
fn it_does_not_offer_continue_while_an_earlier_sentence_is_undecided() {
    let mut v = Voice::running();
    v.utter_for("wait", 0.4);
    v.utter("wait let me think about that other table for now");
    assert_eq!(
        (v.app.held, v.activity().0, v.activity().2),
        (Held::Voice, "thinking", false)
    );
    v.ear.words = "continue".into();
    v.begin();
    v.go_on(0.1);
    assert_eq!((v.activity().0, v.activity().2), ("hearing", false));
}

#[test]
fn a_sentence_that_goes_nowhere_is_not_shown_as_heard() {
    let mut v = Voice::on();
    v.ear.words = "open the calculator".into();
    v.begin();
    assert_eq!(v.activity().1, "open the calculator");
    v.ear.fails = true;
    v.go_on(0.06);
    assert_eq!((v.activity().0, v.activity().1), ("listening", ""));
}
