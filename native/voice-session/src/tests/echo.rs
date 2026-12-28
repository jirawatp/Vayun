//! `test_voice_echo_by_content.py`, `test_voice_over_playback.py`, `test_voice_over_playback_requests.py`: what is heard
//! while the app plays its own voice, or just after, and says the app's own words is its echo. All else is the person's.

use super::*;
use crate::strings::CLARIFY_ZH;
use crate::words::echoes;

const QUESTION: &str = "好的，你指的是哪一个？说说它的颜色或位置。";

/// The app's voice says this in its reply to a sentence.
fn replied(v: &mut Voice, text: &str) {
    v.speak("你好");
    v.says([ear("chat", "你好"), said(text), done()]);
}

/// The app asks which one, and its question is being played.
fn asked_which(first: &str, question: &str) -> Voice {
    let mut v = Voice::on();
    v.speak(first);
    v.says([
        ear_with("request", first, json!({"needs_which": true})),
        done(),
        said(question),
        reply(1.0),
    ]);
    v
}

fn still_playing(v: &mut Voice) {
    v.s.overlap.until = v.now + 5.0;
}

#[test]
fn words_the_app_just_said_are_its_echo_also_misheard_by_a_character_or_two() {
    for (heard, app_said) in [
        ("位置", CLARIFY_ZH),
        ("颜色或位置。", CLARIFY_ZH),
        ("繼續", "好，我继续。"),
        ("OK", "ok, opening it."),
        (
            "請告訴我要點哪個按鈕,比如它的名字和位置。",
            "请告诉我要点哪个按钮，比如它的名字或位置。",
        ),
        ("在題目上點選", "你想点的是哪个按钮？请在屏幕上点选。"),
        ("您 想 点 哪 个 按 钮 ?", "请问您想点哪个按钮?"),
    ] {
        assert!(echoes(heard, "", &[app_said]), "{heard}");
    }
    for (heard, app_said) in [
        ("红色那个", CLARIFY_ZH),
        ("打开计算器", "好的，正在打开记事本。"),
        ("可以", "要我点发送吗？"),
        ("位置", ""),
        (
            "紅色那個,請直接說出名字或位置。",
            "你要点的是哪个按钮？请直接说出名字或位置。",
        ),
        ("那一个", "你要点哪一个？"),
    ] {
        assert!(!echoes(heard, "", &[app_said]), "{heard}");
    }
    assert!(echoes("体を", "位置", &[CLARIFY_ZH]) && !echoes("体を", "", &[CLARIFY_ZH]));
}

#[test]
fn speech_over_the_ears_question_is_no_answer_and_starts_nothing() {
    for echo in ["好。", "位置"] {
        let mut v = asked_which("press that button", QUESTION);
        v.speak("");
        v.says([done(), heard(echo), ear("request", echo), done()]);
        assert!(v.requests().is_empty(), "{echo}");
    }
}

#[test]
fn a_whole_answer_after_the_question_ended_goes_with_it() {
    let mut v = asked_which("press that button", QUESTION);
    v.says([done()]);
    v.wait(3.0);
    v.speak("the red one");
    v.says([ear("request", "the red one"), done()]);
    assert_eq!(v.request_texts(), ["press that button, the red one"]);
}

#[test]
fn a_one_syllable_answer_after_the_question_starts_nothing() {
    let mut v = asked_which("press that button", QUESTION);
    v.says([done()]);
    v.wait(3.0);
    v.speak("好");
    v.says([ear("request", "好"), done()]);
    assert!(v.requests().is_empty());
}

#[test]
fn the_apps_words_just_after_the_estimated_end_of_playback_are_still_its_echo() {
    for after in [0.01, 0.4] {
        let mut v = asked_which("press that button", QUESTION);
        v.says([done()]);
        v.s.overlap.until = v.now - after;
        v.speak("好的");
        v.says([ear("request", "好的"), done()]);
        assert!(v.requests().is_empty());
    }
}

#[test]
fn a_which_one_with_no_words_heard_asks_to_say_it_again_and_nothing_joins_it() {
    let mut v = Voice::on();
    v.speak("");
    v.says([ear_with("request", "click it", json!({"needs_which": true})), done()]);
    assert!(v.responses().is_empty() && v.s.turn.is_none());
    assert!(!v.alerts().is_empty());
    v.wait(3.0);
    v.speak("好的好的");
    v.says([ear("request", "好的好的"), done()]);
    assert!(v.request_texts().iter().all(|t| !t.starts_with('，')));
}

#[test]
fn a_yes_echoed_from_the_apps_own_reply_approves_nothing() {
    for (reply, said, taken) in [
        ("好的，请在屏幕上确认。", "好的", false),
        ("要我点发送吗？", "可以", true),
    ] {
        let mut v = Voice::answering();
        v.ask("c1");
        replied(&mut v, reply);
        still_playing(&mut v);
        v.speak(said);
        v.says([ear_with("answer", said, json!({"answer": "allow"})), done()]);
        assert_eq!(!v.answers().is_empty(), taken, "{said}");
    }
}

#[test]
fn a_quick_answer_to_which_one_that_is_not_the_apps_words_goes_with_it() {
    for after in [0.05, 0.3] {
        let mut v = asked_which("点那个按钮", CLARIFY_ZH);
        v.says([done()]);
        v.s.overlap.until = v.now - after;
        v.speak("红色那个");
        v.says([ear("request", "红色那个"), done()]);
        assert_eq!(v.request_texts(), ["点那个按钮，红色那个"]);
    }
}

#[test]
fn a_request_said_over_the_apps_voice_is_handled() {
    let mut v = Voice::on();
    replied(&mut v, "好的，正在打开记事本。");
    still_playing(&mut v);
    v.speak("打开计算器");
    v.says([ear("request", "打开计算器"), done()]);
    assert_eq!(v.request_texts(), ["打开计算器"]);
}

#[test]
fn the_apps_own_words_said_well_after_it_spoke_are_the_users() {
    let mut v = Voice::on();
    replied(&mut v, "好的，正在打开计算器。");
    v.s.overlap.until = v.now - 2.0;
    v.speak("打开计算器");
    v.says([ear("request", "打开计算器"), done()]);
    assert_eq!(v.request_texts(), ["打开计算器"]);
}

#[test]
fn the_apps_echo_of_a_request_starts_nothing_and_asks_to_say_it_again() {
    let mut v = Voice::on();
    replied(&mut v, "好的，打开计算器。");
    still_playing(&mut v);
    v.speak("打开计算器");
    v.says([ear("request", "打开计算器"), done()]);
    assert!(v.requests().is_empty() && !v.alerts().is_empty());
}

#[test]
fn the_apps_echo_of_a_change_changes_nothing_and_a_stop_word_still_pauses() {
    let mut v = Voice::running();
    replied(&mut v, "好的，改成发给李四。");
    still_playing(&mut v);
    v.speak("改成发给李四");
    v.says([ear("change", "改成发给李四"), done()]);
    assert!(v.steers().is_empty());
    v.speak("停");
    v.says([ear("pause", "停"), done()]);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn the_apps_echo_of_dropping_the_queued_request_keeps_it_and_asks_to_say_it_again() {
    let mut v = Voice::running();
    replied(&mut v, "好，那个不要了。");
    v.s.queued.push("打开备忘录".into());
    still_playing(&mut v);
    v.speak("那个不要了");
    v.says([ear("cancel_queued", "那个不要了"), done()]);
    assert_eq!(v.s.queued, ["打开备忘录"]);
    assert!(!v.alerts().is_empty());
}
