//! `test_voice_windows_report.py`, and the short commands of `test_local_words.py` that are decided on this computer.

use super::*;
use crate::strings::HELD_NOT_CAUGHT;

#[test]
fn a_stop_said_while_paused_ends_the_task() {
    for words in ["stop", "stop the task", "停"] {
        for local in ["wait", ""] {
            let mut v = Voice::running();
            v.utter_for(local, 0.4);
            if local.is_empty() {
                v.says([heard("wait"), ear("pause", "wait"), done()]);
            }
            assert_eq!(v.app.held, Held::Voice);
            v.utter_for(if local.is_empty() { "" } else { words }, 0.4);
            v.says([heard(words), ear("stop", words), done()]);
            assert_eq!(v.app.ended, [End::Stop], "{words} {local}");
        }
    }
}

#[test]
fn a_holding_word_said_while_paused_ends_nothing_unless_the_ear_says_stop() {
    for kind in ["pause", "unclear"] {
        let mut v = Voice::running();
        v.utter_for("wait", 0.4);
        v.utter_for("stop", 0.4);
        v.says([heard("Stop."), ear(kind, "Stop"), done()]);
        assert!(v.app.running && v.app.held == Held::Voice);
    }
}

#[test]
fn a_short_stop_is_done_here_and_no_model_hears_it() {
    for words in ["停一下", "stop", "停"] {
        let mut v = Voice::running();
        v.utter_for(words, 0.4);
        assert_eq!(v.app.held, Held::Voice);
        assert!(!v
            .sent
            .iter()
            .any(|s| matches!(s, Send::SpeechStart | Send::Audio(_) | Send::SpeechEnd)));
        assert_eq!(v.last_intent(), ("pause", words, true, ""));
        assert!(
            !v.s.lines.iter().any(|line| line.contains(words)),
            "nor is a later connection told"
        );
    }
}

#[test]
fn a_holding_word_pauses_as_it_is_heard_before_the_sentence_ends() {
    let mut v = Voice::running();
    v.ear.words = "停".into();
    v.begin();
    assert_eq!(v.app.held, Held::Voice);
    assert_eq!(v.marked("live_cut_at_once").len(), 1);
    assert!(v.intents().is_empty(), "told at its end");
}

#[test]
fn a_short_go_on_after_a_voice_pause_is_the_ears() {
    let mut v = Voice::running();
    v.utter_for("停一下", 0.4);
    v.utter_for("好的继续吧", 0.4);
    assert_eq!((v.app.held, v.count(&Send::SpeechEnd)), (Held::Voice, 1));
}

#[test]
fn a_backchannel_or_a_go_on_under_the_speaking_hold_is_the_ears() {
    for said in ["嗯", "嗯嗯", "好的", "继续"] {
        let mut v = Voice::running();
        v.utter_for(said, 0.4);
        assert_eq!(v.count(&Send::SpeechEnd), 1);
        let kind = if said == "继续" { "resume" } else { "ack" };
        v.says([heard(said), ear(kind, said), done()]);
        assert_eq!(v.app.held, Held::No, "{said}");
    }
}

#[test]
fn a_cancel_is_the_ears_and_a_pause() {
    let mut v = Voice::running();
    v.utter_for("取消", 0.4);
    assert_eq!(v.count(&Send::SpeechEnd), 1);
    v.says([heard("取消"), ear("stop", "取消"), done()]);
    assert!(v.app.running && v.app.held == Held::Voice);
}

#[test]
fn a_local_cancel_or_a_missed_stop_leaves_the_task_held_whatever_the_model_heard() {
    for (local, events) in [
        ("取消", vec![heard("轻一点"), done()]),
        ("取消", vec![done()]),
        ("轻一点", vec![heard("轻一点"), ear("unclear", "轻一点"), done()]),
        ("挺一点", vec![heard("停一下"), old("pause"), done()]),
        ("等吗", vec![heard("等吗？"), said("好的。"), done()]),
        ("嗯哼", vec![]),
    ] {
        let mut v = Voice::running();
        v.utter_for(local, 0.4);
        v.says(events);
        v.wait(9.0);
        assert!(v.app.running && v.app.held == Held::Voice, "{local}");
    }
}

#[test]
fn a_backchannel_with_a_holding_sound_still_holds() {
    let mut v = Voice::running();
    v.utter_for("好的停", 0.4);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_sentence_that_is_no_command_goes_to_the_model_from_its_first_piece() {
    let mut v = Voice::running();
    v.ear.words = "打开".into();
    v.ear.last = Some("打开设置把亮度调低一点".into());
    v.begin();
    v.go_on(0.1);
    assert_eq!(v.audio_sent(), 0, "it may still be a command");
    v.end();
    let first = v.sent.iter().position(|s| *s == Send::SpeechStart).unwrap();
    assert!(v.sent[first + 1..].iter().any(|s| matches!(s, Send::Audio(_))));
    assert_eq!(v.audio_sent() % 640, 0);
    assert!(v.audio_sent() >= 5 * 640);
    assert_eq!(v.sent.last(), Some(&Send::SpeechEnd));
}

#[test]
fn a_long_sentence_is_handed_over_while_it_is_spoken() {
    let mut v = Voice::running();
    v.ear.words = "open the settings and turn".into();
    v.begin();
    assert_eq!((v.count(&Send::SpeechStart), v.audio_sent()), (1, 640));
    v.go_on(0.04);
    assert_eq!(v.audio_sent(), 1280);
}

#[test]
fn a_short_status_question_answered_aloud_keeps_the_task_paused_as_not_delivered() {
    let mut v = Voice::running();
    v.utter_for("做到哪了", 0.4);
    v.says([heard("做到哪了？"), said("正在画矩形。"), done()]);
    assert_eq!(v.app.held, Held::Voice);
    assert!(!v.intents().iter().any(|i| i.3 == HELD_NOT_CAUGHT));
}
