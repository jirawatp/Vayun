//! `test_voice_quiet_and_late.py`: speech too faint to count allows, starts, changes and resumes nothing.

use super::*;
use crate::strings::{QUIET_PAUSED_EN, QUIET_PAUSED_ZH, TOO_QUIET_EN, TOO_QUIET_ZH};

/// One sentence with every block at this level.
fn at_level(v: &mut Voice, words: &str, loudness: i16, spike: bool) {
    v.now += BLOCK_S;
    let faint = level(loudness);
    v.block(&faint, &[Edge::Start(&faint)], true, BLOCK_S);
    for i in 0..20 {
        v.now += BLOCK_S;
        let block = if spike && i == 5 { loud() } else { faint.clone() };
        v.block(&block, &[], true, BLOCK_S * f64::from(i + 2));
    }
    v.end();
    v.says([heard(words)]);
}

const FAINT: i16 = 200;
const NEARLY: i16 = 1100; // heard, but not clear enough to allow anything
const CLEAR: i16 = 8000;

fn yes(said: &str) -> LiveEvent {
    ear_with("answer", said, json!({"answer": "allow"}))
}

fn card() -> Voice {
    let mut v = Voice::answering();
    v.ask("c1");
    v
}

#[test]
fn faint_approval_keeps_the_card_open_for_an_audible_retry() {
    for (loudness, spike) in [(FAINT, false), (FAINT, true), (NEARLY, false)] {
        let mut v = card();
        at_level(&mut v, "确认", loudness, spike);
        v.says([yes("确认"), done()]);
        assert!(v.answers().is_empty() && v.app.question.is_some(), "{loudness} {spike}");
        at_level(&mut v, "确认", CLEAR, false);
        v.says([yes("确认"), done()]);
        assert_eq!(v.answers(), [("c1", true)]);
    }
}

#[test]
fn faint_denial_still_blocks_the_step() {
    let mut v = card();
    at_level(&mut v, "不要", FAINT, false);
    v.says([ear_with("answer", "不要", json!({"answer": "deny"})), done()]);
    assert_eq!(v.answers(), [("c1", false)]);
}

#[test]
fn faint_speech_cannot_resume_a_paused_task_or_start_a_task() {
    let mut v = Voice::on();
    at_level(&mut v, "打开计算器", FAINT, false);
    v.says([ear("request", "打开计算器"), done()]);
    assert!(v.requests().is_empty());
    v.start("Export this report");
    v.speak("wait");
    v.says([ear("pause", "wait"), done()]);
    at_level(&mut v, "继续", NEARLY, false);
    v.says([ear("resume", "继续"), done()]);
    assert_eq!(v.app.held, Held::Voice);
    at_level(&mut v, "继续", CLEAR, false);
    v.says([ear("resume", "继续"), done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_cloud_yes_cannot_override_a_conflicting_local_transcript() {
    for local in ["好的", "不要", "不要提交", "还要确认吗", "改成五十"] {
        let mut v = card();
        v.utter(local);
        v.says([heard("确认"), yes("确认"), done()]);
        assert!(v.answers().is_empty() && v.app.question.is_some(), "{local}");
    }
}

#[test]
fn a_late_control_call_cannot_approve_after_user_speaks_again() {
    for late in ["pause", "stop", "answer"] {
        let mut v = card();
        v.speak("确认");
        v.begin();
        v.says([ear_with(late, "确认", json!({"answer": "allow"}))]);
        assert!(v.answers().is_empty() && v.app.question.is_some(), "{late}");
    }
}

#[test]
fn a_whole_yes_the_ear_calls_an_allow_answers_the_card() {
    for said in [
        "确认", "確認", "可以", "确定", "同意", "允许", "yes", "go ahead", "好", "好的", "行", "OK", "ok",
    ] {
        let mut v = card();
        v.speak(said);
        v.says([yes(said), done()]);
        assert_eq!(v.answers(), [("c1", true)], "{said}");
    }
}

#[test]
fn a_bare_backchannel_or_a_question_answers_no_card() {
    for said in ["嗯", "可以吗？", "好吗?", "OK?"] {
        let mut v = card();
        v.speak(said);
        let kind = if said == "嗯" { "ack" } else { "answer" };
        v.says([ear_with(kind, said, json!({"answer": "allow"})), done()]);
        assert!(v.answers().is_empty() && v.app.question.is_some());
    }
}

#[test]
fn a_request_too_quiet_to_start_says_so_on_the_bar() {
    for (words, note) in [("open the notepad now", TOO_QUIET_EN), ("打开计算器", TOO_QUIET_ZH)] {
        let mut v = Voice::on();
        at_level(&mut v, words, FAINT, false);
        v.says([ear("request", words), done()]);
        assert!(v.requests().is_empty());
        assert_eq!(v.alerts(), [note]);
        assert_eq!(v.last_intent().3, note);
        assert_eq!(v.code("live_intent", "why"), "too_quiet");
        assert!(!format!("{:?}", v.marks).contains(words));
    }
}

#[test]
fn a_change_too_quiet_to_take_pauses_and_says_why() {
    for (words, note) in [
        ("open the calculator", QUIET_PAUSED_EN),
        ("打开计算器", QUIET_PAUSED_ZH),
    ] {
        let mut v = Voice::running();
        at_level(&mut v, words, FAINT, false);
        v.says([ear("change", words), done()]);
        assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
        assert_eq!(v.alerts(), [format!("{note}: \u{201c}{words}\u{201d}")]);
    }
}

#[test]
fn a_change_too_quiet_to_take_says_so_beside_a_question_and_over_a_voice_pause() {
    let mut v = card();
    at_level(&mut v, "open the calculator", FAINT, false);
    v.says([ear("change", "open the calculator"), done()]);
    assert_eq!(v.alerts(), [TOO_QUIET_EN]);
    let mut v = Voice::running();
    v.speak("wait");
    v.says([ear("pause", "wait"), done()]);
    at_level(&mut v, "open the calculator", FAINT, false);
    v.says([ear("change", "open the calculator"), done()]);
    assert_eq!(
        v.alerts(),
        [format!("{QUIET_PAUSED_EN}: \u{201c}open the calculator\u{201d}")]
    );
    assert!(v.app.steered.is_empty());
}

#[test]
fn the_run_log_says_how_loud_a_sentence_was() {
    for (loudness, level) in [(FAINT, true), (0, false)] {
        let mut v = Voice::on();
        at_level(&mut v, "open the notepad now", loudness, false);
        v.says([ear("request", "open the notepad now"), done()]);
        let fields = &v.marked("live_turn_done")[0].fields;
        assert_eq!(fields.iter().any(|(name, _)| *name == "level_db"), level);
        assert!(v.requests().is_empty());
    }
}

#[test]
fn a_quiet_change_says_so_when_the_user_pauses_by_hand_while_saying_it() {
    for by_button in [true, false] {
        let mut v = Voice::running();
        at_level(&mut v, "open the calculator", FAINT, false);
        if by_button {
            v.app.held = Held::Other;
        } else {
            v.touch();
        }
        v.says([ear("change", "open the calculator"), done()]);
        assert_eq!(v.alerts(), [TOO_QUIET_EN]);
    }
}
