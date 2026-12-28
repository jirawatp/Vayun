//! `test_voice_undelivered.py`, `test_voice_spoken_answers.py`: a sentence said while a task runs lets it go on only
//! when what it said was handled, and a question is answered aloud only when nothing runs.

use vayun_realtime::port::Progress;

use super::*;
use crate::strings::ANSWER_ALOUD;
use crate::turn::Turn;

const UNDELIVERED: &str = "没听清，任务已暂停，请再说一遍";

fn said_while_running(takes: bool, words: &str, calls: impl IntoIterator<Item = LiveEvent>) -> Voice {
    let mut v = Voice::running();
    v.app.takes = Some(takes);
    v.speak(words);
    assert_eq!(v.app.held, Held::Speaking);
    v.says(calls);
    v.says([done()]);
    v
}

fn paused_and_told(v: &Voice) {
    assert_eq!(v.app.held, Held::Voice);
    let last = *v.alerts().last().expect("an alert");
    assert!(
        last.contains(UNDELIVERED) || last.starts_with("Didn't catch that: paused"),
        "{last}"
    );
}

#[test]
fn a_change_the_task_did_not_take_leaves_it_paused() {
    let call = old_text("steer", "改成发给李四");
    paused_and_told(&said_while_running(false, "改成发给李四", [call]));
}

#[test]
fn a_change_with_no_words_caught_leaves_the_task_paused() {
    for heard in ["", "发", "听一下"] {
        for kind in ["change", "request"] {
            paused_and_told(&said_while_running(true, heard, [ear(kind, "改成发给李四")]));
        }
    }
}

#[test]
fn a_backchannel_a_taken_change_and_a_queued_request_let_the_task_go_on() {
    for (words, call) in [
        ("嗯", ear("ack", "嗯")),
        ("改成发给李四", old_text("steer", "改成发给李四")),
        ("然后打开备忘录新建一个笔记", old_text("start_task", "新建笔记")),
    ] {
        let v = said_while_running(true, words, [call]);
        assert_eq!(v.app.held, Held::No, "{words}");
        assert!(v.alerts().is_empty());
    }
}

#[test]
fn a_sentence_the_ear_made_no_call_for_leaves_the_task_paused() {
    for heard in [
        "改成发给李四",
        "能帮我打开微信吗？",
        "把它删掉吧",
        "那个红色的",
        "send it to Bob instead",
        "现在做到哪了？",
        "how far along are you?",
        "no",
        "nope",
        "No!",
    ] {
        paused_and_told(&said_while_running(true, heard, []));
    }
}

#[test]
fn a_sentence_with_no_words_heard_leaves_the_task_paused() {
    // 1.5 s of speech and no transcript is a lost command, not a cough; so is 0.7 s that the model has.
    for seconds in [1.5, 0.7] {
        let mut v = Voice::running();
        v.utter_for("", seconds);
        v.says([done()]);
        paused_and_told(&v);
    }
}

#[test]
fn an_undelivered_change_spoken_over_by_a_backchannel_still_leaves_the_task_paused() {
    let mut v = Voice::running();
    v.app.takes = Some(false);
    v.speak("改成搜百度");
    v.says([old_text("steer", "改成搜百度")]);
    v.speak("嗯");
    v.says([done(), done()]);
    paused_and_told(&v);
}

#[test]
fn one_thing_done_does_not_deliver_another() {
    let mut v = Voice::running();
    let mut turn = Turn::new(1, 0, 0.0);
    turn.note("cancel_next", true);
    turn.note("steer", false);
    v.s.turns.add(turn);
    assert!(!v.s.handled(1));
    v.s.turns.at(1).done.push("steer");
    assert!(v.s.handled(1));
}

#[test]
fn an_undelivered_change_said_with_a_card_open_keeps_the_task_paused_after_the_card() {
    // No hold is taken while a card is open, so the change itself has to outlast it.
    let mut v = Voice::running();
    v.ask("c1");
    v.speak("别发，改成存草稿");
    v.app.takes = Some(false);
    v.says([old_text("steer", "改成存草稿"), done()]);
    assert_eq!(v.app.held, Held::Voice, "the old plan does not go on after Allow");
}

#[test]
fn only_a_short_noise_that_never_left_this_machine_lets_the_task_go_on() {
    let mut v = Voice::running();
    for (local, ended, released) in [(true, 10.7, true), (false, 10.7, false), (true, 11.5, false)] {
        let mut turn = Turn::new(1, 0, 10.0);
        (turn.local, turn.ended) = (local, ended);
        v.s.turns = Default::default();
        v.s.turns.add(turn);
        assert_eq!(v.s.handled(1), released);
    }
}

#[test]
fn a_sentence_the_ear_found_no_speech_in_lets_the_task_go_on_unless_it_has_words() {
    let v = said_while_running(true, "", [LiveEvent::Progress(Progress::NoSpeech)]);
    assert!(v.app.held == Held::No && v.alerts().is_empty());
    paused_and_told(&said_while_running(true, "", []));
    let v = said_while_running(true, "改成发给李四", [LiveEvent::Progress(Progress::NoSpeech)]);
    paused_and_told(&v);
}

#[test]
fn a_failed_spoken_change_blocks_the_next_old_step_until_resume() {
    for takes in [Some(false), None] {
        let mut v = Voice::running();
        v.app.takes = takes;
        v.speak("改成读取最后两行");
        v.says([ear("change", "改成读取最后两行"), done()]);
        assert_ne!(v.app.held, Held::No);
        v.wait(3.2);
        assert_eq!(v.app.held, Held::Voice);
        v.speak("继续");
        v.says([ear("resume", "继续"), done()]);
        assert_eq!(
            v.app.held,
            Held::Voice,
            "after a lost change the word alone is not enough"
        );
    }
}

#[test]
fn a_rejected_change_blocks_cloud_resume_even_if_already_paused() {
    let mut v = Voice::running();
    v.app.takes = Some(false);
    v.speak("等一下");
    v.says([ear("pause", "等一下"), done()]);
    v.speak("把金额改成两千元");
    v.says([ear("change", "把金额改成两千元"), done()]);
    v.speak("继续");
    v.says([ear("resume", "继续"), done()]);
    assert_eq!(v.app.held, Held::Voice);
}

/// A change was handed to the app, which has not answered.
fn change_on_its_way() -> Voice {
    let mut v = Voice::running();
    v.app.takes = None;
    v.speak("改成读取最后两行");
    v.says([ear("change", "改成读取最后两行")]);
    assert_eq!(v.steers(), ["改成读取最后两行"]);
    v
}

#[test]
fn losing_voice_during_a_change_does_not_release_the_old_plan() {
    let mut v = change_on_its_way();
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn an_unacknowledged_change_survives_a_second_sentence() {
    let mut v = change_on_its_way();
    v.speak("现在进度怎么样");
    v.wait(3.2);
    v.says([done(), done()]);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_late_change_never_lands_on_a_new_run_of_the_same_task() {
    let mut v = change_on_its_way();
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    v.stop();
    v.turn_on(false);
    v.start("Export this report");
    v.app.task = "t1".into(); // the same task id, a new run
    v.speak("现在进度怎么样");
    let ours = v.with(|s, w, _| s.steered(w, "t1", "改成读取最后两行", true));
    v.wait(3.2);
    assert!(!ours && v.app.held == Held::Speaking, "only the new sentence's hold");
    assert!(!v.intents().iter().any(|i| i.0 == "steer" && i.2));
}

#[test]
fn a_noise_taken_back_lets_nothing_go_while_a_sentence_still_waits_for_its_reply() {
    let mut v = Voice::running();
    v.utter("改成读取最后两行，然后保存");
    v.begin();
    v.knock_taken_back();
    assert_eq!(v.app.held, Held::Speaking);
}

#[test]
fn a_noise_taken_back_pays_a_pause_owed_by_a_sentence_spoken_over() {
    let mut v = Voice::running();
    v.speak("改成读取最后两行");
    v.begin();
    v.says([done()]);
    assert!(v.s.owed_pause.is_some());
    v.knock_taken_back();
    assert_eq!(v.app.held, Held::Voice);
    assert_eq!(v.last_intent().3, UNDELIVERED);
}

// --- a question to the voice ------------------------------------------------------------------------------------------

const PARIS: &str = "What is the capital of France";

fn asked(event: LiveEvent) -> Voice {
    let mut v = Voice::on();
    v.speak(PARIS);
    v.says([event]);
    v
}

fn question() -> LiveEvent {
    ear("question", PARIS)
}

#[test]
fn a_question_is_answered_aloud_and_that_reply_can_start_nothing() {
    let mut v = asked(question());
    assert_eq!(v.responses(), [ANSWER_ALOUD]);
    v.says([done(), reply(0.1)]);
    assert!(!v.audio().is_empty());
    v.says([old_text("start_task", "delete everything"), done()]);
    assert!(v.requests().is_empty() && v.alerts().is_empty());
    assert!(v.s.turn.is_none() && v.s.pending.is_empty());
}

#[test]
fn small_talk_and_a_question_cut_short_are_not_answered() {
    for event in [
        ear("chat", PARIS),
        ear("ack", PARIS),
        ear("unclear", PARIS),
        ear_with("question", PARIS, json!({"complete": false})),
    ] {
        assert!(asked(event).responses().is_empty());
    }
}

#[test]
fn muted_unheard_faint_or_spoken_over_a_question_is_not_answered() {
    let mut muted = Voice::on();
    muted.with(|s, w, _| s.set_sound(w, false));
    muted.speak(PARIS);
    let mut unheard = Voice::on();
    unheard.speak("");
    let mut faint = Voice::on();
    faint.speak(PARIS);
    faint.s.turns.at(1).faint = true;
    let mut spoken_over = Voice::on();
    spoken_over.speak(PARIS);
    spoken_over.begin();
    for mut v in [muted, unheard, faint, spoken_over] {
        v.says([question()]);
        assert!(v.responses().is_empty());
    }
}

#[test]
fn the_apps_own_words_coming_back_are_not_answered() {
    let mut v = asked(question());
    v.says([done(), said("Do you mean the capital of France?"), reply(1.0), done()]);
    v.speak("the capital of France");
    v.says([ear("question", "the capital of France"), done()]);
    assert_eq!(v.responses().len(), 1);
}

#[test]
fn a_question_said_while_a_task_runs_or_starts_is_not_answered() {
    let mut v = Voice::running();
    v.speak(PARIS);
    v.says([question(), done()]);
    assert!(v.responses().is_empty() && v.app.held == Held::Voice);
    let mut v = Voice::on();
    v.speak("open the calculator");
    v.says([ear("request", "open the calculator"), done()]);
    v.speak(PARIS);
    v.says([question(), done()]);
    assert!(v.responses().is_empty());
}

#[test]
fn a_voice_whose_direct_replies_are_heard_is_not_asked_a_second_time() {
    let mut v = Voice::off(
        Limits::default(),
        Profile {
            plays_direct_replies: true,
            ..able()
        },
    );
    v.turn_on(false);
    v.speak(PARIS);
    v.says([question()]);
    assert!(v.responses().is_empty());
}

#[test]
fn an_answer_longer_than_the_wait_for_a_reply_is_heard_to_its_end() {
    let mut v = asked(question());
    let id = v.conn();
    v.says([done()]);
    for _ in 0..3 {
        v.wait(5.0);
        v.says([reply(0.1)]);
    }
    assert!(v.closed.is_empty() && v.audio().len() == 3);
    v.wait(9.0); // its end never comes: the wait counts from the last of it
    assert_eq!(v.closed, [id]);
}
