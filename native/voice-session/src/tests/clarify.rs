//! `test_live_voice_clarify.py`: a task or change that does not say what it acts on is asked about, never passed on.

use super::*;
use crate::strings::{CLARIFY_EN, CLARIFY_HELD, CLARIFY_ZH};

fn vague(kind: &str, words: &str) -> LiveEvent {
    ear_with(kind, words, json!({"needs_which": true}))
}

#[test]
fn a_vague_steer_is_not_given_to_the_task_and_the_model_is_asked_to_say_which() {
    let mut v = Voice::running();
    v.speak("点那个按钮");
    v.says([vague("change", "点那个按钮")]);
    assert!(v.steers().is_empty());
    assert_eq!(v.last_intent(), ("steer", "点那个按钮", false, CLARIFY_ZH));
    assert_eq!(v.responses().len(), 1);
    assert!(v.responses()[0].contains(CLARIFY_ZH) && v.results().is_empty());
    // The first reply ends: the sentence waits for the one that says the question, whose audio is let through.
    v.says([done()]);
    assert!(v.s.turn.is_some());
    v.says([reply(0.05)]);
    assert!(!v.audio().is_empty());
    // That reply can do nothing.
    v.says([old_text("steer", "点那个按钮"), done()]);
    assert!(v.app.steered.is_empty() && v.s.turn.is_none());
    assert_eq!(v.last_intent(), ("pause", "点那个按钮", true, CLARIFY_HELD));
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_vague_task_starts_nothing_and_with_the_sound_off_the_question_is_shown() {
    let mut v = Voice::on();
    v.with(|s, w, _| s.set_sound(w, false));
    v.speak("click it");
    v.says([vague("request", "click it"), done()]);
    assert!(v.requests().is_empty() && v.responses().is_empty());
    assert_eq!(v.last_intent().3, CLARIFY_EN);
    assert_eq!(v.alerts(), [CLARIFY_EN]);
    assert!(v.s.turn.is_none());
}

#[test]
fn a_steer_that_says_which_still_goes_to_the_task() {
    let mut v = Voice::running();
    v.speak("点屏幕上那个红色按钮");
    v.says([old_text("steer", "点屏幕上那个红色按钮"), done()]);
    assert_eq!(v.app.steered, ["点屏幕上那个红色按钮"]);
    assert!(v.responses().is_empty());
}

#[test]
fn a_vague_sentence_the_model_answers_without_a_call_keeps_the_task_paused_all_the_same() {
    let mut v = Voice::running();
    v.speak("点它");
    v.says([said("你指的是哪个？"), done()]);
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
}

/// The last thing the model was told of the task.
fn task_told(v: &Voice) -> vayun_realtime::rules::TaskView {
    let told = v.sent.iter().rev().find_map(|s| match s {
        Send::Task(view) => Some(view.clone()),
        _ => None,
    });
    told.expect("told of the task")
}

#[test]
fn the_backend_learns_whether_voice_paused_the_task() {
    let mut v = Voice::running();
    v.speak("wait a moment");
    v.says([old("pause"), done()]);
    v.speak("go on please");
    let view = task_told(&v);
    assert!(view.running && view.paused);
    v.says([ear("resume", "go on please"), done()]);
    v.speak("mm");
    assert!(!task_told(&v).paused);
}

#[test]
fn saying_which_after_the_question_changes_the_task_and_it_stays_paused_until_continue() {
    let mut v = Voice::running();
    v.speak("点它");
    v.says([done()]);
    assert_eq!(v.app.held, Held::Voice);
    v.speak("点屏幕上那个红色按钮");
    v.says([old_text("steer", "点屏幕上那个红色按钮"), done()]);
    assert_eq!((v.app.steered.len(), v.app.held), (1, Held::Voice));
    v.speak("好了，继续吧");
    v.says([ear("resume", "好了，继续吧"), done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn the_answer_to_the_question_goes_on_with_the_sentence_it_answers() {
    let mut v = Voice::running();
    v.speak("点那个按钮");
    v.says([vague("change", "点那个按钮"), done(), done()]);
    v.speak("红色那个");
    v.says([old_text("steer", "红色那个"), done()]);
    assert_eq!(v.app.steered, ["点那个按钮，红色那个"]);
    // Only the very next sentence: a later change goes alone.
    v.speak("然后把它保存一下");
    v.says([old_text("steer", "然后把它保存一下"), done()]);
    assert_eq!(v.app.steered[1], "然后把它保存一下");
}

#[test]
fn an_answer_after_another_sentence_goes_alone() {
    let mut v = Voice::on();
    v.speak("click it");
    v.says([vague("request", "click it"), done(), done()]);
    v.speak("what can you do");
    v.says([done()]);
    v.speak("open the settings please");
    v.says([old_text("start_task", "open the settings please"), done()]);
    assert_eq!(v.request_texts(), ["open the settings please"]);
}

#[test]
fn a_still_vague_answer_is_asked_again_and_a_clear_one_after_it_joins_only_the_last() {
    let mut v = Voice::on();
    v.speak("click it");
    v.says([vague("request", "click it"), done(), done()]);
    v.speak("that one");
    v.says([vague("request", "that one"), done(), done()]);
    assert!(v.requests().is_empty());
    assert_eq!(v.last_intent().3, CLARIFY_EN);
    v.speak("the blue save button");
    v.says([old_text("start_task", "the blue save button"), done()]);
    assert_eq!(v.request_texts(), ["that one, the blue save button"]);
}

#[test]
fn joined_keeps_both_sentences_in_the_users_words() {
    assert_eq!(crate::joined("点那个按钮。", "红色那个"), "点那个按钮，红色那个");
    assert_eq!(crate::joined("click it.", "the blue one"), "click it, the blue one");
}

#[test]
fn the_backend_learns_that_the_user_was_asked_which_until_the_next_sentence_ends() {
    let mut v = Voice::running();
    v.speak("点那个按钮");
    v.says([vague("change", "点那个按钮"), done(), done()]);
    v.speak("现在做到哪一步了");
    assert!(task_told(&v).asked);
    v.says([done()]);
    v.speak("嗯");
    assert!(!task_told(&v).asked);
}
