//! `test_voice_join.py`: a sentence begun within 1.5 s of one whose request is still in flight is the rest of it.

use super::*;

const FIRST: &str = "打开计算器帮我算一下";
const REST: &str = "三加五加七等于多少";

/// The ear heard the request cut off in the middle.
fn cut() -> LiveEvent {
    ear_with("request", FIRST, json!({"complete": false}))
}

fn spoken(v: &mut Voice, from: f64, to: f64) {
    v.now = from - BLOCK_S;
    v.begin();
    v.go_on(1.2);
    v.now = to - BLOCK_S;
    v.end();
}

/// The first half, spoken over by the second before its reply came.
fn v82(first: LiveEvent, gap_to: f64, rest: &str, second: Vec<LiveEvent>) -> Voice {
    let mut v = Voice::on();
    spoken(&mut v, 166.99, 169.89);
    v.now = gap_to - BLOCK_S;
    v.begin();
    v.says([heard(FIRST), first, done()]);
    v.go_on(1.2);
    v.end();
    v.says([heard(rest)]);
    v.says(second);
    v.says([done()]);
    v
}

#[test]
fn v82_turns_4_and_5_start_one_task_with_the_whole_request() {
    for second in [
        vec![],
        vec![ear("unclear", REST)],
        vec![ear("chat", REST)],
        vec![ear("request", REST)],
        vec![ear("change", REST)],
        vec![old_text("start_task", "算 3+5+7")],
    ] {
        let v = v82(cut(), 170.58, REST, second);
        assert_eq!(v.request_texts(), [format!("{FIRST}{REST}")]);
        assert!(v.s.queued.is_empty() && v.s.deferred.is_empty());
    }
}

#[test]
fn a_whole_request_right_after_a_whole_request_is_its_own() {
    let v = v82(ear("request", FIRST), 170.58, REST, vec![ear("request", REST)]);
    assert_eq!(v.request_texts(), [FIRST]);
    assert_eq!(v.queue(), Some((REST, 1)));
}

#[test]
fn the_call_of_a_rest_that_was_joined_gets_its_result() {
    let v = v82(cut(), 170.58, REST, vec![ear("request", REST)]);
    assert_eq!(v.results().last(), Some(&crate::strings::JOINED));
}

#[test]
fn a_sentence_begun_after_the_gap_is_its_own_request() {
    let v = v82(cut(), 169.89 + 1.5 + 0.2, REST, vec![ear("request", REST)]);
    assert_eq!(v.request_texts(), [FIRST]);
}

#[test]
fn an_ack_right_after_a_request_joins_nothing() {
    let v = v82(cut(), 170.58, REST, vec![ear("ack", REST)]);
    assert_eq!(v.request_texts(), [FIRST]);
}

#[test]
fn a_hold_word_after_a_cut_off_request_is_not_joined_to_it() {
    let v = v82(cut(), 170.58, "等一下", vec![ear("unclear", "等一下")]);
    assert!(v.request_texts().iter().all(|t| !t.contains("等一下")));
}

/// The first half was sent to the app at 112.0.
fn on_its_way() -> Voice {
    let mut v = Voice::on();
    spoken(&mut v, 110.0, 112.0);
    v.says([heard(FIRST), cut(), done()]);
    assert_eq!(v.request_texts(), [FIRST]);
    v
}

#[test]
fn a_rest_that_went_with_its_request_is_not_asked_for_again() {
    // Over the first half, so that it still waits, and while that request is on its way to the app.
    let waits = v82(cut(), 170.58, REST, vec![]);
    let mut sent = on_its_way();
    spoken(&mut sent, 112.7, 114.0);
    sent.says([heard(REST), done()]);
    for (v, target) in [(waits, "deferred"), (sent, "starting")] {
        assert_eq!(v.alerts(), Vec::<&str>::new());
        assert_eq!(v.code("live_joined", "target"), target);
    }
}

#[test]
fn the_rest_said_right_after_a_request_began_goes_to_that_task_whole() {
    let mut v = on_its_way();
    v.start(FIRST);
    spoken(&mut v, 112.7, 114.0);
    v.says([heard(REST), ear("unclear", REST), done()]);
    assert_eq!(v.steers(), [format!("{FIRST}{REST}")]);
    assert!(v.s.queued.is_empty() && v.app.held == Held::No);
}

#[test]
fn the_rest_said_while_a_request_is_on_its_way_goes_to_it_when_it_begins() {
    let mut v = on_its_way();
    spoken(&mut v, 112.7, 114.0);
    v.says([heard(REST), ear("request", REST), done()]);
    assert!(v.s.queued.is_empty() && v.steers().is_empty());
    v.start(FIRST);
    assert_eq!(v.steers(), [format!("{FIRST}{REST}")]);
}

#[test]
fn a_rest_the_running_task_did_not_take_leaves_it_paused() {
    let mut v = on_its_way();
    v.app.takes = None;
    v.start(FIRST);
    spoken(&mut v, 112.7, 114.0);
    v.says([heard(REST), ear("change", REST), done()]);
    v.wait(3.1);
    assert_eq!(v.app.held, Held::Voice, "never on with half the request");
}

#[test]
fn a_rest_waiting_for_a_start_that_never_comes_is_forgotten() {
    let mut v = on_its_way();
    spoken(&mut v, 112.7, 114.0);
    v.says([heard(REST), ear("request", REST), done()]);
    assert!(v.s.rest_on_start.is_some());
    v.wait(60.0);
    v.start(FIRST);
    assert!(!v.intent_names().contains(&"steer") && v.steers().is_empty());
}

#[test]
fn speech_begun_over_the_apps_own_audio_joins_no_request() {
    let echo = "好的正在打开";
    for second in [
        vec![],
        vec![ear("unclear", echo)],
        vec![ear("request", echo)],
        vec![ear("change", echo)],
    ] {
        let mut v = Voice::on();
        spoken(&mut v, 166.99, 169.89);
        v.says([heard(FIRST), said("好的，正在打开计算器。")]);
        v.s.overlap.until = 170.4; // the reply played until just before the next sentence began
        v.now = 170.56;
        v.begin();
        v.says([cut(), done()]);
        v.go_on(0.8);
        v.end();
        v.says([heard(echo)]);
        v.says(second);
        v.says([done()]);
        assert!(
            v.request_texts().iter().all(|t| !t.contains(echo)),
            "{:?}",
            v.request_texts()
        );
    }
}
