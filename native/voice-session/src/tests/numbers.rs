//! `test_live_voice_numbers.py`, and the number cases of `test_voice_corrections.py`. The word rules themselves are
//! tested in `vayun-speech`.

use super::*;
use crate::words;

const PAY: &str = "transfer 1500 to Anna";
const READ_BACK: &str = "I heard 1500. Is that right?";

/// A running task that was told these words, heard once, and the question said after it.
fn asked_of(words: &str) -> Voice {
    let mut v = Voice::running();
    v.speak("");
    v.says([heard_once(words), old_text("steer", words), done(), done()]);
    v
}

fn asked() -> Voice {
    asked_of(PAY)
}

#[test]
fn failed_readback_cannot_leave_an_unseen_request_waiting_for_yes() {
    let mut v = Voice::running();
    v.speak("");
    let unreadable = "transfer 1500 to Anna\0"; // no question can be made of it
    v.says([heard_once(unreadable), old_text("steer", unreadable), done()]);
    assert_eq!(v.alerts(), [crate::strings::SAY_AGAIN]);
    assert!(v.s.unchecked.is_none() && v.app.held == Held::Voice);
    v.speak("yes");
    v.says([done()]);
    assert!(v.app.steered.is_empty() && v.app.held != Held::No);
}

#[test]
fn a_number_heard_once_is_read_back_and_the_task_waits() {
    let v = asked();
    assert_eq!(v.responses().len(), 1);
    assert!(v.responses()[0].contains(READ_BACK));
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
    assert_eq!(v.alerts().last(), Some(&READ_BACK));
    assert_eq!((v.last_intent().2, v.last_intent().3), (false, READ_BACK));
    assert_eq!(v.code("live_intent", "why"), "read_back");
    assert!(
        !format!("{:?}", v.marks).contains("1500"),
        "the run log says why, never the words"
    );
}

#[test]
fn a_clear_yes_gives_the_task_the_words_and_it_goes_on() {
    for reply in [vec![], vec![old_text("steer", "yes")], vec![old("resume")]] {
        let mut v = asked();
        v.speak("Yes.");
        v.says(reply);
        v.says([done()]);
        assert_eq!(v.app.steered, [PAY]);
        assert_eq!(v.app.held, Held::No);
    }
}

#[test]
fn anything_but_a_clear_yes_keeps_it_paused() {
    for answer in [
        "no",
        "continue",
        "is that right?",
        "what is the weather",
        "yes but no",
        "yes ไม่",
        "yes؟",
    ] {
        let mut v = asked();
        v.speak(answer);
        v.says([done()]);
        assert!(v.app.steered.is_empty() && v.app.held == Held::Voice, "{answer}");
        v.speak("yes"); // too late: the yes no longer answers the question
        v.says([done()]);
        assert!(v.app.steered.is_empty() && v.app.held == Held::Voice, "{answer}");
    }
}

#[test]
fn no_answer_keeps_it_paused_and_a_noise_does_not_use_the_question_up() {
    use vayun_realtime::port::Progress;
    let mut v = asked();
    v.speak("");
    v.says([LiveEvent::Progress(Progress::NoSpeech), done()]);
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
    v.speak("yes");
    v.says([done()]);
    assert_eq!(v.app.steered.len(), 1);
}

#[test]
fn corrected_words_go_with_the_request_and_it_goes_on() {
    let mut v = asked();
    v.speak("no, 1900");
    v.says([old_text("start_task", "no, 1900"), done()]);
    assert_eq!(v.app.steered, ["transfer 1500 to Anna, no, 1900"]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_correction_heard_once_is_asked_about_too() {
    let mut v = asked();
    v.speak("");
    v.says([heard_once("no, 1900"), old_text("steer", "no, 1900"), done(), done()]);
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
    v.speak("yes");
    v.says([done()]);
    assert_eq!(v.app.steered, ["transfer 1500 to Anna, no, 1900"]);
}

#[test]
fn a_yes_the_recognizer_here_hears_first_waits_for_the_clouds_words() {
    let mut v = asked();
    v.utter("yes");
    assert!(v.app.steered.is_empty());
    v.says([heard("Yes."), done()]);
    assert_eq!((v.app.steered.len(), v.app.held), (1, Held::No));
}

fn a_new_task_heard_once(words: &str) -> Voice {
    let mut v = Voice::on();
    v.speak("");
    v.says([heard_once(words), old_text("start_task", words), done(), done()]);
    assert!(v.requests().is_empty());
    v
}

#[test]
fn a_new_task_heard_once_starts_only_after_a_yes() {
    let mut v = a_new_task_heard_once(PAY);
    v.speak("yes, go ahead");
    v.says([done()]);
    assert_eq!(v.request_texts(), [PAY]);
}

#[test]
fn two_hearings_or_no_long_number_ask_nothing() {
    for event in [heard(PAY), heard_once("open the settings page")] {
        let mut v = Voice::running();
        v.speak("");
        let LiveEvent::Heard { text, .. } = &event else {
            unreachable!()
        };
        let text = text.clone();
        v.says([event, old_text("steer", &text), done()]);
        assert_eq!(v.app.steered.len(), 1);
        assert!(v.responses().is_empty());
    }
}

#[test]
fn a_sentence_answered_after_the_user_spoke_again_keeps_that_it_was_heard_once() {
    let mut v = Voice::running();
    v.speak("");
    v.begin();
    v.says([heard_once(PAY), old_text("steer", PAY)]);
    assert!(v.app.steered.is_empty());
    assert_eq!(v.alerts().last(), Some(&READ_BACK));
}

#[test]
fn a_control_after_the_question_is_no_correction() {
    let mut v = asked();
    v.speak("wait");
    v.says([old("pause"), done()]);
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
}

#[test]
fn after_the_yes_the_next_change_is_an_ordinary_one() {
    let mut v = asked();
    v.speak("yes");
    v.says([old_text("steer", "yes"), done()]);
    v.speak("use the blue one");
    v.says([old_text("steer", "use the blue one"), done()]);
    assert_eq!(v.app.steered, [PAY, "use the blue one"]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_yes_in_the_next_task_confirms_nothing_of_the_last() {
    let mut v = a_new_task_heard_once(PAY);
    v.start("Export this report");
    v.stop();
    v.speak("yes");
    v.says([done()]);
    assert!(v.requests().is_empty());
}

#[test]
fn a_clear_yes_confirms_whatever_kind_the_ear_makes_of_it() {
    for kind in ["answer", "ack", "resume", "request", "change", "chat"] {
        let mut v = asked();
        v.speak("yes");
        v.says([ear(kind, "yes"), done()]);
        assert_eq!(v.app.steered, [PAY], "{kind}");
        assert_eq!(v.app.held, Held::No, "{kind}");
    }
}

#[test]
fn no_kind_of_the_ears_confirms_what_is_no_clear_yes() {
    for kind in ["answer", "ack", "resume", "question", "unclear"] {
        for said in ["ok", "yes but no", "is that right?", "continue"] {
            let mut v = asked();
            v.speak(said);
            let more = if kind == "answer" {
                json!({"answer": "allow"})
            } else {
                json!({})
            };
            v.says([ear_with(kind, said, more), done()]);
            assert!(v.app.steered.is_empty() && v.app.held == Held::Voice, "{kind} {said}");
        }
    }
}

#[test]
fn a_correction_by_the_ear_goes_with_the_request() {
    let mut v = asked();
    v.speak("no, 1900");
    v.says([ear("change", "no, 1900"), done()]);
    assert_eq!(v.app.steered, ["transfer 1500 to Anna, no, 1900"]);
}

#[test]
fn a_correction_that_the_ear_quotes_with_another_number_is_not_passed_on() {
    let mut v = asked();
    v.speak("no, 1900");
    v.says([ear_with("change", "no, 1800", json!({"needs_which": true})), done()]);
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
}

#[test]
fn rules_that_cannot_read_a_text_never_let_it_through() {
    let long = "1".repeat(65 * 1024);
    assert!(words::hold(&long) && words::needs_checking(&long));
    assert!(words::numbers_conflict(&[&long, "1"]) && words::quote_differs(&long, "1"));
    assert!(!words::is_yes(&long) && !words::grounded(&long, &long) && !words::enough_to_start(&long));
    assert!(words::read_back(&long).is_none() && words::heard_once(&long).is_none());
    assert!(words::echoes(&long, "", &["said"]));
}

// --- hearings that differ ---------------------------------------------------------------------------------------------

#[test]
fn conflict_stays_paused_until_a_corrected_instruction_is_taken() {
    for (local, heard, tool) in [
        ("把金额改成两千元", "把金额改成20000元", "把金额改成2000元"),
        ("把账号改成零零一二三四五六", "把账号改成00123465", "把账号改成00123465"),
        ("把金额改成两千元", "把金额改成2000元", "把金额改成20000元"),
    ] {
        let mut v = Voice::running();
        v.utter(local);
        v.says([super::heard(heard), old_text("steer", tool), done()]);
        assert!(v.steers().is_empty() && v.app.held == Held::Voice && !v.alerts().is_empty());
        v.utter("继续");
        v.says([super::heard("继续"), ear("resume", "继续"), done()]);
        assert_eq!(v.app.held, Held::Voice);
        v.utter(local);
        v.says([super::heard(local), old_text("steer", local), done()]);
        assert_eq!(v.app.steered, [local]);
        assert_eq!(v.app.held, Held::Voice);
        v.utter("继续");
        v.says([super::heard("继续"), ear("resume", "继续"), done()]);
        assert_eq!(v.app.held, Held::No);
    }
}

#[test]
fn conflicting_task_is_neither_started_nor_queued() {
    for active in [false, true] {
        let mut v = if active { Voice::running() } else { Voice::on() };
        v.speak("把金额填成2000元");
        v.says([old_text("start_task", "把金额填成20000元"), done()]);
        assert!(v.requests().is_empty() && v.queue().is_none() && !v.alerts().is_empty());
        assert_eq!(v.app.held, if active { Held::Voice } else { Held::No });
    }
}

#[test]
fn a_number_the_recognizer_wrote_in_words_is_compared_with_the_transcripts_digits() {
    let local = "ADD ONE HUNDRED TWENTY NINE THOUSAND THREE HUNDRED TWELVE";
    for (cloud, taken) in [("Add 129,312", true), ("Add 129,321", false)] {
        let mut v = Voice::running();
        v.utter(local);
        v.says([heard(cloud), old_text("steer", cloud), done()]);
        assert_eq!(!v.app.steered.is_empty(), taken, "{cloud}");
    }
}
