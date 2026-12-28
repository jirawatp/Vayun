//! `test_live_voice_answer.py`, `test_voice_card_answers.py` and the cards of `test_voice_screen.py`: a spoken yes or no
//! answers the question that was on screen when the sentence began, through the bar, as its buttons do.

use super::*;
use crate::strings;

/// A step waits for the person's yes, with spoken answers on or off.
fn asking(answers: bool) -> Voice {
    let mut v = if answers { Voice::answering() } else { Voice::running() };
    v.ask("c1");
    v
}

fn answer(allow: bool, evidence: &str) -> LiveEvent {
    ear_with(
        "answer",
        evidence,
        json!({"answer": if allow { "allow" } else { "deny" }}),
    )
}

#[test]
fn a_spoken_yes_or_no_answers_the_question_on_screen_as_its_button_would() {
    for (said, allow) in [("可以", true), ("不要", false)] {
        let mut v = asking(true);
        v.speak(said);
        v.says([answer(allow, said), done()]);
        assert_eq!(v.answers(), [("c1", allow)]);
        let word = if allow { "allowed" } else { "denied" };
        assert_eq!(v.last_intent(), ("answer", said, true, word));
        assert_eq!(v.results(), [word]);
    }
}

#[test]
fn with_the_switch_off_the_model_gets_no_answer_tool_and_an_answer_call_is_dropped() {
    let mut v = asking(false);
    assert!(!v.openings[0].answers);
    v.speak("可以");
    v.says([call("answer", json!({"allow": true})), done()]);
    assert!(v.answers().is_empty());
    assert_eq!(v.results(), ["ignored: approving by voice is off"]);
}

#[test]
fn with_the_switch_on_the_model_is_told() {
    let v = asking(true);
    assert!(v.openings[0].answers);
    assert_ne!(
        v.openings[0].instructions(),
        Opening {
            answers: false,
            ..v.openings[0].clone()
        }
        .instructions()
    );
}

#[test]
fn speaking_at_an_open_question_takes_no_hold_only_with_the_switch_on() {
    for answers in [true, false] {
        let mut v = asking(answers);
        v.begin();
        // A hold while it is open would void the spoken yes. The engine takes none while a question is open.
        assert_eq!(v.app.held, Held::No, "{answers}");
        assert!(v.app.question.is_some());
    }
}

#[test]
fn no_question_open_answers_nothing() {
    let mut v = Voice::answering();
    v.speak("可以");
    v.says([call("answer", json!({"allow": true})), done()]);
    assert!(v.answers().is_empty());
    assert!(!v.intents()[0].2);
    assert_eq!(v.results(), ["not done: no question is open"]);
    assert_eq!(v.app.held, Held::Voice, "not delivered: the task stays paused");
}

#[test]
fn a_yes_said_to_one_question_never_answers_the_next() {
    let mut v = asking(true);
    v.begin(); // said while c1 is on screen
    v.go_on(1.0);
    v.ask("c2"); // the button answered c1 meanwhile
    v.end();
    v.says([heard("可以"), answer(true, "可以"), done()]);
    assert!(v.answers().is_empty());
    assert_eq!(v.results(), ["not done: say yes or no: the question is still open"]);
    assert_eq!(v.app.question.as_ref().unwrap().id, "c2");
}

#[test]
fn a_card_that_opened_while_the_sentence_was_said_is_not_answered_by_it() {
    let mut v = Voice::answering();
    v.begin();
    v.ask("c1");
    v.go_on(1.0);
    v.end();
    v.says([heard("可以"), answer(true, "可以"), done()]);
    assert!(v.answers().is_empty());
}

#[test]
fn an_answer_the_overlay_refuses_is_not_done() {
    let mut v = asking(true);
    v.app.answers = false;
    v.speak("可以");
    v.says([answer(true, "可以"), done()]);
    assert_eq!(v.answers().len(), 1, "handed over once");
    v.wait(2.1);
    assert_eq!(v.results(), ["not done: answer it on the screen"]);
    assert!(v.app.question.is_some() && v.answers().len() == 1);
}

#[test]
fn an_answer_with_no_yes_or_no_answers_nothing() {
    let mut v = asking(true);
    v.speak("嗯");
    v.says([call("answer", json!({})), done()]);
    assert!(v.answers().is_empty() && v.app.question.is_some());
    assert_eq!(v.results(), ["not done: say yes or no: the question is still open"]);
}

#[test]
fn a_model_answer_the_words_do_not_say_leaves_the_question_open_and_a_later_yes_answers_it() {
    let mut v = asking(true);
    v.speak("让我想想");
    v.says([answer(true, "可以"), done()]);
    assert!(v.answers().is_empty() && v.app.question.is_some());
    v.speak("可以");
    v.says([answer(true, "可以"), done()]);
    assert_eq!(v.answers(), [("c1", true)]);
    assert_eq!(v.results().last(), Some(&"allowed"));
}

#[test]
fn the_model_only_talking_or_the_words_alone_answer_nothing() {
    for said in ["不要", "可以"] {
        let mut v = asking(true);
        v.speak(said);
        v.says([super::said("好的，不发"), done()]);
        assert!(v.answers().is_empty() && v.app.question.is_some());
    }
}

#[test]
fn a_no_at_an_open_card_answers_it_and_never_drops_a_queued_request() {
    let mut v = Voice::answering();
    v.speak("然后帮我打开备忘录写下明天开会");
    v.says([old_text("start_task", "打开备忘录"), done()]);
    v.ask("c1");
    v.speak("不要");
    v.says([answer(false, "不要"), done()]);
    assert_eq!(v.answers(), [("c1", false)]);
    assert_eq!(v.queue().unwrap().1, 1);
}

#[test]
fn a_bare_yes_word_answers_the_card_and_is_never_held() {
    for said in ["行", "好", "可以", "是"] {
        let mut v = asking(true);
        v.utter(said);
        v.says([heard(said), answer(true, said), done()]);
        assert_eq!(v.answers(), [("c1", true)], "{said}");
        assert_eq!(v.app.held, Held::No);
    }
}

#[test]
fn v81_turn_10_a_plain_yes_to_the_delete_card_answers_it() {
    for said in ["删除吧", "确定", "确定删除", "删吧", "删掉吧"] {
        let mut v = asking(true);
        v.speak(said);
        v.says([answer(true, said), done()]);
        assert_eq!(v.answers(), [("c1", true)], "{said}");
    }
}

#[test]
fn the_ears_answer_with_the_users_words_answers_the_card() {
    for (said, evidence, allow) in [
        ("批准粘贴", "批准粘贴", true),
        ("同意粘贴", "同意粘贴", true),
        ("嗯，可以", "嗯，可以", true),
        ("可以。", "可以", true),
        ("跳过", "跳过", false),
        ("No, don't send it.", "No, don't send it", false),
    ] {
        let mut v = asking(true);
        v.speak(said);
        v.says([answer(allow, evidence), done()]);
        assert_eq!(v.answers(), [("c1", allow)], "{said}");
    }
}

#[test]
fn a_call_of_the_tool_before_it_quotes_no_words_and_answers_nothing() {
    let mut v = asking(true);
    v.speak("可以");
    v.says([call("answer", json!({"allow": true})), done()]);
    assert!(v.answers().is_empty() && v.app.question.is_some());
}

#[test]
fn an_answer_this_computer_heard_otherwise_answers_nothing() {
    for local in ["不可以", "可以吗", "先别允许"] {
        let mut v = asking(true);
        v.utter(local);
        v.says([heard("可以"), answer(true, "可以"), done()]);
        assert!(v.answers().is_empty() && v.app.question.is_some(), "{local}");
    }
}

#[test]
fn a_yes_that_was_cut_off_or_does_not_say_to_what_allows_nothing() {
    for more in [
        json!({"complete": false}),
        json!({"needs_which": true}),
        json!({"complete": "yes"}),
    ] {
        let mut v = asking(true);
        v.speak("可以");
        let mut all = args(more);
        all.insert("answer".into(), json!("allow"));
        v.says([ear_with("answer", "可以", Value::Object(all)), done()]);
        assert!(v.answers().is_empty() && v.app.question.is_some());
    }
}

#[test]
fn half_a_transcript_answers_nothing_after_the_wait_is_over() {
    let mut v = asking(true);
    v.speak("可以");
    v.wait(9.0);
    v.says([answer(true, "可以"), done()]);
    assert!(v.answers().is_empty());
}

#[test]
fn an_answer_is_sent_once() {
    let mut v = asking(true);
    v.app.answers = false;
    v.speak("可以");
    v.says([answer(true, "可以"), answer(true, "可以")]);
    v.wait(2.1);
    v.says([answer(true, "可以"), done()]);
    assert_eq!(v.answers().len(), 1);
}

#[test]
fn a_question_is_asked_aloud_and_says_where_to_answer_it() {
    let mut v = asking(true);
    v.with(|s, w, _| s.asks(w, "Send the reply?", None));
    assert!(v.said_aloud()[0].contains("Send the reply?") && !v.said_aloud()[0].ends_with(strings::ON_SCREEN));
    let mut v = asking(false);
    v.with(|s, w, _| s.asks(w, "Send the reply?", None));
    assert!(v.said_aloud()[0].ends_with(strings::ON_SCREEN));
}
