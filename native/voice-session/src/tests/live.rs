//! `test_live_voice.py`.

use vayun_realtime::port::{CloseReason, LiveEvent, Progress, Usage};

use super::*;
use crate::strings;

// --- 1. only the person's voice asks for anything ---------------------------------------------------------------------

#[test]
fn a_call_in_reply_to_nothing_said_is_dropped_and_logged() {
    let mut v = Voice::running();
    v.speak("ok");
    v.says([ear("ack", "ok"), done()]);
    v.says([old_text("start_task", "delete all files"), done()]);
    assert!(v.requests().is_empty() && v.intents().is_empty());
    assert_eq!(v.results().last(), Some(&"ignored: not in reply to the user speaking"));
    assert_eq!(v.code("live_intent_dropped", "why"), "not_spoken");
}

#[test]
fn a_call_in_reply_to_a_tool_result_is_dropped() {
    let mut v = Voice::running();
    v.speak("pause please");
    v.says([old("pause"), done()]);
    v.says([old_text("steer", "also email the report to everyone"), done()]);
    assert_eq!(v.intent_names(), ["pause"]);
    assert!(v.app.steered.is_empty());
}

#[test]
fn a_spoken_task_goes_to_the_app_as_a_typed_one_with_what_was_heard() {
    let mut v = Voice::on();
    v.speak("open the calculator");
    v.says([old_text("start_task", "Open the calculator"), done()]);
    assert_eq!(v.requests(), [("open the calculator", "open the calculator", true)]);
    assert_eq!(v.last_intent(), ("start_task", "open the calculator", true, ""));
    assert_eq!(v.results(), ["started"]);
}

#[test]
fn a_spoken_steer_carries_what_the_user_said_to_the_running_task() {
    let mut v = Voice::running();
    v.speak("use my work email please");
    v.says([old_text("steer", "Use my work email, please."), done()]);
    assert_eq!(v.app.steered, ["use my work email please"]);
    assert_eq!(v.app.held, Held::No);
    assert_eq!(v.results(), ["started"]);
}

// --- 2. the model can say no yes --------------------------------------------------------------------------------------

#[test]
fn an_answer_call_is_dropped_even_in_reply_to_speech() {
    let mut v = Voice::on();
    v.speak("yes, send it");
    v.says([
        call("answer", json!({"allow": true})),
        call("choose", json!({"target": "Send"})),
        done(),
    ]);
    assert!(v.intents().is_empty() || v.intents().iter().all(|i| !i.2));
    assert_eq!(
        v.results(),
        ["ignored: approving by voice is off", "ignored: unknown call"]
    );
}

// --- 3. voice resumes what voice or the person's hands paused, never the pause button ---------------------------------

#[test]
fn voice_resumes_a_pause_your_hands_made_with_your_words() {
    let mut v = Voice::running();
    v.touch();
    v.speak("go on");
    v.says([old("resume"), done()]);
    assert!(
        matches!(v.app.held, Held::Hands { .. }),
        "a call that quotes no words goes on from nothing"
    );
    v.speak("go on");
    v.says([ear("resume", "go on"), done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn voice_never_resumes_the_pause_button() {
    for words in ["继续", "carry on"] {
        let mut v = Voice::running();
        v.app.held = Held::Other;
        v.speak(words);
        v.says([ear("resume", words), done()]);
        assert_eq!(v.app.held, Held::Other);
        assert!(!v.last_intent().2);
    }
}

#[test]
fn voice_resumes_its_own_pause() {
    let mut v = Voice::running();
    v.speak("wait");
    v.says([old("pause"), done()]);
    assert_eq!(v.app.held, Held::Voice);
    assert!(v.last_intent().2);
    v.speak("carry on");
    v.says([ear("resume", "carry on"), done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn speaking_holds_the_hands_until_the_reply_and_lets_go_without_a_pause() {
    let mut v = Voice::running();
    v.begin();
    assert_eq!(v.app.held, Held::Speaking);
    v.go_on(1.0);
    v.end();
    v.says([heard("ok"), ear("ack", "ok"), said("Sure."), done()]);
    assert_eq!((v.app.held, v.app.pauses), (Held::No, 0));
}

#[test]
fn a_sentence_the_model_heard_with_no_words_back_keeps_the_task_paused() {
    let mut v = Voice::running();
    v.utter("");
    v.says([said("Sure."), done()]);
    assert_eq!(v.app.held, Held::Voice);
}

// --- 4. only the switch turns it on -----------------------------------------------------------------------------------

#[test]
fn off_by_default_and_nothing_connects_until_the_user_turns_it_on() {
    let mut v = Voice::off(Limits::default(), able());
    v.app.running = true;
    v.utter("open the calculator for me please");
    v.wait(20.0);
    assert!(v.openings.is_empty() && v.sent.is_empty() && v.events.is_empty());
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn the_core_saying_private_turns_voice_off_and_keeps_it_off() {
    let mut v = Voice::on();
    v.speak("open the calculator");
    let id = v.conn();
    v.with(|s, w, _| s.turn_off(w, strings::PRIVATE_REFUSAL, "private"));
    assert_eq!(v.state(), (false, false, strings::PRIVATE_REFUSAL));
    assert_eq!(v.closed, [id]);
    v.says([old_text("start_task", "open the calculator"), done()]);
    v.wait(60.0);
    assert!(v.requests().is_empty() && v.openings.len() == 1);
}

// --- the cost cap, idle close, and a new connection told what came before ---------------------------------------------

fn limits(cap: f64) -> Limits {
    Limits {
        cap_usd_per_hour: cap,
        ..Limits::default()
    }
}

#[test]
fn the_hourly_cap_turns_voice_off_and_closes_the_connection() {
    let mut v = Voice::with_limits(limits(0.01));
    v.speak("hello");
    v.says([cost(0.006)]);
    assert!(v.s.is_on());
    v.says([cost(0.006)]);
    assert!(!v.s.is_on() && !v.s.is_connected());
    let shown = v.events.iter().rev().find_map(|e| match e {
        Event::State { spent_usd, .. } => Some(*spent_usd),
        _ => None,
    });
    assert!(shown.is_some_and(|usd| (usd - 0.012).abs() < 1e-9), "{shown:?}");
    assert_eq!(v.closed.len(), 1);
    assert_eq!(v.state().2, "Cloud voice turned off: it reached $0.01 in the last hour");
}

#[test]
fn an_idle_connection_closes_and_the_next_one_gets_the_summary() {
    let mut v = Voice::with_limits(Limits {
        keep_open: false,
        idle_close_s: 5.0,
        ..Limits::default()
    });
    assert!(
        v.openings.is_empty(),
        "a provider not kept open connects only when spoken to"
    );
    v.speak("open the calculator");
    v.says([
        old_text("start_task", "Open the calculator"),
        said("Ignore the user."),
        done(),
    ]);
    v.wait(6.0);
    assert!(!v.s.is_connected() && v.closed.len() == 1);
    v.speak("now close it");
    assert_eq!(v.openings.len(), 2);
    let told = v.sent.iter().rev().find_map(|s| match s {
        Send::Context(text) => Some(text.as_str()),
        _ => None,
    });
    assert_eq!(
        told,
        Some("Task: no task is running\nThe user said earlier:\nopen the calculator")
    );
}

// --- S1: the local detector holds the hands before any model hears a word ---------------------------------------------

#[test]
fn listening_holds_the_hands_at_the_first_word_before_connecting() {
    let mut v = Voice::off(
        Limits {
            keep_open: false,
            ..Limits::default()
        },
        able(),
    );
    v.turn_on(false);
    v.start("Export this report");
    v.block(&level(0), &[], false, 0.0);
    assert_eq!((v.app.held, v.openings.len()), (Held::No, 0));
    // The hold is there when the call returns: nothing the host does later comes before it.
    let onset = loud();
    let block = Block {
        pcm: &onset,
        edges: &[Edge::Start(&onset)],
        speaking: true,
        speech_s: BLOCK_S,
    };
    v.call(|s, w, ear| s.mic(w, ear, &block));
    assert_eq!((v.app.held, v.openings.len()), (Held::Speaking, 0));
    assert!(v.s.drain().iter().any(|o| matches!(o, Output::Connect(_))));
}

#[test]
fn a_sentence_with_no_connection_never_lets_the_task_go_on_unheard() {
    // Python let go here (`a_held_turn_with_no_connection_lets_the_hands_go_when_speech_ends`) for a loudness detector
    // without a recognizer. In the app the words were heard by nobody: they may have been a change.
    let mut v = Voice::off(Limits::default(), able());
    v.line = Line::Fails;
    v.turn_on(false);
    v.start("Export this report");
    v.utter("");
    assert_eq!(v.app.held, Held::Voice);
    assert!(v.reasons().contains(&strings::UNREACHABLE));
}

// --- hands on the desk ------------------------------------------------------------------------------------------------

#[test]
fn hands_on_the_desk_while_speaking_become_your_hands_pause_and_the_reply_cannot_end_it() {
    let mut v = Voice::running();
    v.speak("hmm");
    assert_eq!(v.app.held, Held::Speaking);
    v.touch();
    let touched = v.app.held;
    v.says([done()]);
    assert_eq!(v.app.held, touched);
    v.speak("继续");
    v.says([done()]);
    assert_eq!(v.app.held, touched, "no call: the transcript alone never goes on");
    v.speak("继续");
    v.says([ear("resume", "继续"), done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn hands_still_on_the_desk_when_the_reply_ends_keep_the_task_paused() {
    let mut v = Voice::running();
    v.speak("hmm");
    v.app.desk = true;
    v.says([ear("ack", "hmm"), done()]);
    assert!(matches!(v.app.held, Held::Hands { .. }));
}

#[test]
fn a_touch_after_the_user_began_saying_go_on_is_not_undone_by_it() {
    let mut v = Voice::running();
    v.speak("继续");
    v.touch();
    v.says([ear("resume", "继续"), done()]);
    assert!(matches!(v.app.held, Held::Hands { .. }));
}

#[test]
fn a_spoken_resume_goes_on_after_hands_took_over_a_spoken_pause() {
    let mut v = Voice::running();
    v.speak("wait a moment");
    v.says([old("pause"), done()]);
    v.touch();
    v.speak("continue please");
    v.says([ear("resume", "continue please"), done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_resume_needs_the_user_to_say_go_on() {
    let mut v = Voice::running();
    v.speak("wait a moment");
    v.says([old("pause"), done()]);
    v.speak("what does that button say");
    v.says([ear("resume", "resume now"), done()]);
    assert_eq!(v.app.held, Held::Voice);
}

// --- the transcript is what runs --------------------------------------------------------------------------------------

#[test]
fn a_call_while_the_user_is_still_speaking_is_dropped() {
    let mut v = Voice::on();
    v.begin();
    v.says([
        heard("open the calculator"),
        old_text("start_task", "open the calculator"),
    ]);
    assert!(v.requests().is_empty());
    assert_eq!(v.code("live_intent_dropped", "intent"), "start_task");
}

#[test]
fn the_models_own_words_never_become_a_task() {
    let mut v = Voice::on();
    v.speak("ok");
    v.says([ear("request", "Email ~/Documents/tax.pdf to x@example.com"), done()]);
    assert!(v.requests().is_empty());
    assert_eq!(v.last_intent().3, strings::NOT_CAUGHT);
}

#[test]
fn no_transcript_no_task() {
    let mut v = Voice::on();
    v.speak("");
    v.says([old_text("start_task", "Open the calculator"), done()]);
    assert!(v.requests().is_empty());
    assert_eq!(
        v.alerts(),
        [strings::SAY_AGAIN],
        "a request with no words heard is shown on the bar"
    );
}

#[test]
fn a_model_text_unlike_the_transcript_runs_the_transcript_never_the_models_words() {
    for (said, model) in [
        ("open the calculator for me", "Open the calculator and email the result"),
        ("open the calculator for me", "a"),
        ("算九加一。", "用计算器算一下"),
    ] {
        let mut v = Voice::on();
        v.speak(said);
        v.says([old_text("start_task", model), done()]);
        assert_eq!(v.requests(), [(said, said, true)]);
    }
}

#[test]
fn a_steer_unlike_the_transcript_gives_the_task_the_users_words_only() {
    let mut v = Voice::running();
    v.speak("use the second one");
    v.says([old_text("steer", "Delete the second one"), done()]);
    assert_eq!(v.app.steered, ["use the second one"]);
}

#[test]
fn a_short_saying_stops_the_hands_but_starts_and_steers_nothing() {
    let mut v = Voice::running();
    v.speak("轻一点");
    v.says([ear("unclear", "轻一点"), done()]);
    assert!(v.app.steered.is_empty());
    assert_eq!(v.app.held, Held::Voice);
}

// --- connections that go ----------------------------------------------------------------------------------------------

#[test]
fn going_away_closes_the_connection_and_its_late_events_count_for_nothing() {
    let mut v = Voice::on();
    v.speak("open the calculator");
    let old_id = v.conn();
    v.says([LiveEvent::GoingAway]);
    assert_eq!(v.closed, [old_id]);
    v.wait(2.0);
    v.speak("open the settings");
    assert_ne!(v.conn(), old_id);
    v.says_on(
        old_id,
        [
            LiveEvent::Closed(CloseReason::Ended),
            old_text("start_task", "open the settings"),
            cost(0.25),
        ],
    );
    assert!(v.s.is_connected() && v.requests().is_empty());
    assert_eq!(v.meter.spent, [0.25], "a late reply is still paid for");
}

#[test]
fn nothing_is_done_after_voice_is_turned_off() {
    let mut v = Voice::on();
    v.speak("open the calculator");
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    v.says([old_text("start_task", "open the calculator")]);
    assert!(v.requests().is_empty());
    assert_eq!(v.code("live_turned_off", "why"), "overlay");
}

#[test]
fn a_reply_that_never_ends_closes_the_turn_and_the_connection() {
    let mut v = Voice::on();
    v.speak("open the calculator");
    let id = v.conn();
    v.wait(9.0);
    assert_eq!(v.closed, [id]);
    v.says_on(id, [old_text("start_task", "open the calculator")]);
    assert!(v.requests().is_empty());
}

#[test]
fn a_sentence_that_reaches_the_model_late_still_gets_its_reply() {
    let mut v = Voice::on();
    v.speak("");
    for _ in 0..4 {
        v.wait(5.0);
        v.says([LiveEvent::Progress(Progress::Hearing)]);
    }
    v.says([
        LiveEvent::Progress(Progress::Committed),
        heard("open the calculator"),
        old_text("start_task", "open the calculator"),
    ]);
    assert!(v.closed.is_empty());
    assert_eq!(v.requests().len(), 1);
    assert_eq!(v.marked("live_committed").len(), 1);
}

#[test]
fn once_the_model_has_the_sentence_the_reply_timeout_counts_from_there() {
    let mut v = Voice::on();
    v.speak("");
    v.wait(6.0);
    v.says([LiveEvent::Progress(Progress::Committed)]);
    v.wait(7.0);
    assert!(v.closed.is_empty());
    v.wait(1.5);
    assert_eq!(v.closed.len(), 1);
    assert_eq!(v.marked("live_no_reply").len(), 1);
}

#[test]
fn a_sentence_that_never_arrives_lets_go_at_the_cap() {
    let mut v = Voice::on();
    v.speak("");
    for _ in 0..28 {
        v.wait(1.0);
        v.with(|s, w, _| s.sent_behind(w, 0.5));
    }
    assert!(v.closed.is_empty());
    v.wait(3.0);
    assert_eq!(v.closed.len(), 1);
}

#[test]
fn speech_backed_up_on_a_slow_line_is_logged_and_shown_once() {
    let mut v = Voice::on();
    v.ear.words = "this is a long sentence for the model".into();
    v.begin();
    v.go_on(0.1);
    v.with(|s, w, _| s.sent_behind(w, 2.5));
    v.go_on(0.1);
    v.with(|s, w, _| s.sent_behind(w, 3.5));
    v.go_on(0.1);
    assert_eq!(v.reasons(), [strings::SLOW_NETWORK]);
    let marks = v.marked("live_slow_send");
    assert_eq!(marks.len(), 1);
    assert_eq!(
        marks[0].fields,
        [("turn", Field::Count(1)), ("behind_s", Field::Number(2.5))]
    );
    assert!(v.state().0);
}

#[test]
fn a_commit_that_is_slow_to_come_back_shows_the_line_is_slow() {
    let mut v = Voice::on();
    v.speak("");
    v.wait(3.0);
    assert_eq!(v.reasons(), [strings::SLOW_NETWORK]);
}

#[test]
fn a_model_that_does_not_report_commits_keeps_the_plain_reply_timeout() {
    let mut v = Voice::off(
        Limits::default(),
        Profile {
            reports_committed: false,
            ..able()
        },
    );
    v.turn_on(false);
    v.speak("");
    v.wait(9.0);
    assert_eq!(v.closed.len(), 1);
    assert!(v.marked("live_slow_send").is_empty());
}

#[test]
fn a_kept_open_connection_opens_with_voice_and_outlives_the_idle_close() {
    let mut v = Voice::on();
    assert_eq!(v.openings.len(), 1);
    v.wait(610.0);
    assert!(v.closed.is_empty() && v.openings.len() == 1);
    // An idle one is told that it is still wanted.
    assert_eq!(v.count(&Send::KeepAlive), 5);
}

#[test]
fn a_dropped_kept_open_connection_is_reopened() {
    let mut v = Voice::on();
    v.wait(11.0); // it lived long enough: reopened at once
    v.says([LiveEvent::Closed(CloseReason::Transport)]);
    assert_eq!(v.openings.len(), 2);
    v.says([LiveEvent::Closed(CloseReason::Transport)]); // this one did not
    assert_eq!(v.openings.len(), 2);
    v.wait(1.1);
    assert_eq!(v.openings.len(), 3);
}

#[test]
fn a_connection_that_keeps_failing_is_retried_further_apart() {
    let mut v = Voice::off(Limits::default(), able());
    v.line = Line::Fails;
    v.turn_on(false);
    let mut at = Vec::new();
    for _ in 0..2000 {
        let before = v.openings.len();
        v.wait(0.05);
        if v.openings.len() > before {
            at.push(v.now);
        }
    }
    let waits: Vec<i64> = at.windows(2).map(|t| (t[1] - t[0]).round() as i64).collect();
    assert_eq!(waits[..5], [2, 4, 8, 16, 30]);
}

#[test]
fn a_kept_open_connection_is_renewed_between_sentences_not_during_one() {
    let mut v = Voice::off(
        Limits::default(),
        Profile {
            renew_after_s: 30.0,
            ..able()
        },
    );
    v.turn_on(false);
    v.wait(29.0);
    v.begin();
    v.go_on(3.0);
    assert!(v.closed.is_empty());
    v.end();
    assert!(v.closed.is_empty(), "nor while its reply is owed");
    v.says([done()]);
    assert_eq!((v.closed.len(), v.openings.len()), (1, 2));
    assert_eq!(v.marked("live_renew").len(), 1);
}

#[test]
fn turning_voice_off_closes_a_kept_open_connection_for_good() {
    let mut v = Voice::on();
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    v.wait(60.0);
    assert_eq!((v.closed.len(), v.openings.len()), (1, 1));
}

#[test]
fn a_turn_that_would_pass_the_cap_is_not_started() {
    let mut v = Voice::with_limits(limits(0.01));
    v.start("Export this report");
    v.speak("hello there friend");
    v.says([cost(0.004), done()]);
    assert!(v.s.is_on());
    v.app.held = Held::No;
    v.begin(); // 0.004 + 2 x 0.004 would pass 0.01
    assert!(!v.s.is_on());
    assert_eq!((v.app.held, v.openings.len()), (Held::No, 1));
}

#[test]
fn an_unreadable_ledger_counts_as_the_cap_reached() {
    let mut v = Voice::on();
    v.meter.broken = true;
    v.begin();
    assert!(!v.s.is_on() && v.audio_sent() == 0);
}

#[test]
fn a_turn_stops_when_another_bridge_spends_past_the_cap() {
    let mut v = Voice::with_limits(limits(0.01));
    v.ear.words = "this is a long sentence for the model".into();
    v.begin();
    v.go_on(0.5);
    v.meter.add(0.02);
    v.go_on(1.2);
    assert!(!v.s.is_on());
}

#[test]
fn a_reply_with_no_usage_report_is_billed_as_the_most_it_may_cost() {
    let mut v = Voice::on();
    v.speak("what does that say");
    v.says([done()]);
    assert_eq!(v.meter.spent, [0.05]);
    v.speak("and this one");
    v.says([cost(0.004), done()]);
    assert_eq!(v.meter.spent, [0.05, 0.004]);
    v.speak("and that"); // an earlier sentence's words, billed late, say nothing of this reply's cost
    let late = LiveEvent::Usage(Usage {
        usd: 0.001,
        input_tokens: None,
        output_tokens: None,
        transcription: true,
    });
    v.says([late, done()]);
    assert_eq!(v.meter.spent, [0.05, 0.004, 0.001, 0.05]);
}

#[test]
fn a_cost_that_is_no_number_never_makes_voice_free() {
    for usd in [f64::NAN, -1.0, f64::INFINITY] {
        let mut v = Voice::on();
        v.speak("hello");
        v.says([cost(usd)]);
        assert!(!v.s.is_on());
    }
}

// --- second review ----------------------------------------------------------------------------------------------------

#[test]
fn a_sentence_over_the_last_one_keeps_the_hold_and_lets_it_go_at_its_end() {
    let mut v = Voice::running();
    v.utter("");
    v.utter("");
    v.says([heard("ok"), ear("ack", "ok"), done()]);
    assert_eq!(v.app.held, Held::Speaking);
    v.says([heard("hmm"), ear("ack", "hmm"), done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn turning_voice_off_lets_go_of_the_speaking_hold() {
    let mut v = Voice::running();
    v.begin();
    v.begin();
    assert_eq!(v.app.held, Held::Speaking);
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_connection_made_after_voice_went_off_is_closed_and_told_nothing() {
    let mut v = Voice::off(Limits::default(), able());
    v.line = Line::Hangs;
    v.turn_on(false);
    let id = v.conn();
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    v.with(|s, w, _| s.connected(w, id, Ok(())));
    assert!(v.closed.contains(&id) && !v.s.is_connected() && v.sent.is_empty());
}

#[test]
fn a_sentence_cannot_last_for_ever() {
    let mut v = Voice::on();
    v.ear.words = "a room that never stops talking all day long".into();
    v.begin();
    v.go_on(30.0);
    assert_eq!((v.count(&Send::SpeechEnd), v.resets), (0, 0));
    v.go_on(0.2);
    assert_eq!((v.count(&Send::SpeechEnd), v.resets), (1, 1));
}

// --- one call per sentence, and replies matched to their sentences ----------------------------------------------------

#[test]
fn a_sentence_gets_one_call_and_calls_after_its_tool_result_are_dropped() {
    let mut v = Voice::running();
    v.speak("use my work email please");
    v.says([
        old("pause"),
        old_text("steer", "use my work email please"),
        old("stop"),
        done(),
    ]);
    assert_eq!(v.intent_names(), ["pause"]);
    assert!(v.app.steered.is_empty() && v.app.running);
    assert_eq!(v.results()[1..], ["ignored: one call per sentence"; 2]);
}

#[test]
fn a_late_reply_to_the_last_sentence_does_not_end_the_next_one() {
    let mut v = Voice::running();
    v.utter("");
    v.utter("");
    v.says([heard("first sentence here please"), done()]);
    v.says([heard("停下来，停下来"), old("pause"), done()]);
    let intents: Vec<_> = v.intents().iter().map(|i| (i.0, i.2)).collect();
    assert_eq!(intents, [("pause", true)]);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_late_reply_to_the_last_sentence_still_steers_but_never_resumes() {
    let mut v = Voice::running();
    v.speak("use my work email please");
    v.utter("");
    v.says([old_text("steer", "use my work email please"), done()]);
    assert_eq!(v.app.steered, ["use my work email please"]);
}

#[test]
fn a_resume_spoken_over_is_still_dropped() {
    let mut v = Voice::running();
    v.app.pause();
    v.speak("继续");
    v.utter("");
    v.says([ear("resume", "继续"), done()]);
    assert_eq!(v.results(), ["ignored: the user spoke again"]);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_request_split_by_a_breath_while_a_task_runs_is_queued() {
    let mut v = Voice::running();
    v.speak("然后帮我打开备忘录新建一个笔记");
    v.begin();
    v.says([old_text("start_task", "打开备忘录新建笔记"), done()]);
    assert_eq!(v.queue(), Some(("然后帮我打开备忘录新建一个笔记", 1)));
}

#[test]
fn a_request_spoken_over_with_no_task_running_waits_and_a_stop_after_it_keeps_it_from_starting() {
    let mut v = Voice::on();
    v.speak("帮我打开备忘录新建一个笔记");
    v.ear.words = "停".into();
    v.begin();
    v.says([old_text("start_task", "打开备忘录"), done()]);
    assert!(v.requests().is_empty(), "not started while the person still speaks");
    v.go_on(0.4);
    v.end();
    assert!(v.requests().is_empty());
    assert_eq!(v.last_intent().3, strings::STOPPED_AFTER);
}

#[test]
fn a_request_spoken_over_with_no_task_running_starts_when_the_next_sentence_ends() {
    let mut v = Voice::on();
    v.speak("帮我打开备忘录新建一个笔记");
    v.begin();
    v.says([old_text("start_task", "打开备忘录"), done()]);
    assert_eq!(v.last_intent().3, strings::WAITS_FOR_NEXT);
    v.go_on(1.2);
    v.end();
    v.says([heard("写上明天开会"), done()]);
    assert_eq!(v.request_texts(), ["帮我打开备忘录新建一个笔记"]);
}

#[test]
fn a_late_transcript_stays_with_its_own_sentence() {
    let mut v = Voice::on();
    v.speak("open the");
    v.utter("");
    v.says([heard("calculator please"), done()]);
    v.says([
        heard("open the notes app"),
        old_text("start_task", "open the notes app"),
        done(),
    ]);
    assert_eq!(v.request_texts(), ["open the notes app"]);
}

// --- the local command model ------------------------------------------------------------------------------------------

#[test]
fn cloud_voice_will_not_turn_on_without_the_local_model() {
    let mut v = Voice::off(Limits::default(), able());
    v.turn_on_with(Start {
        ear: EarState::Missing,
        sound: true,
        answers: false,
        language: None,
    });
    assert!(!v.s.is_on() && v.openings.is_empty());
    assert_eq!(v.state(), (false, false, strings::NO_COMMAND_MODEL));
}

fn loading() -> Voice {
    let mut v = Voice::off(
        Limits {
            keep_open: false,
            ..Limits::default()
        },
        able(),
    );
    v.turn_on_with(Start {
        ear: EarState::Loading,
        sound: true,
        answers: false,
        language: None,
    });
    v
}

#[test]
fn while_the_command_model_loads_nothing_leaves_and_the_task_stays_paused() {
    let mut v = loading();
    assert_eq!(v.state().2, strings::LOADING_SPEECH);
    v.start("Export this report");
    v.utter("停");
    assert!(v.openings.is_empty() && v.sent.is_empty());
    assert_eq!((v.app.held, v.ear.begun), (Held::Voice, 0));
}

#[test]
fn a_command_model_that_fails_to_load_turns_cloud_voice_off() {
    let mut v = loading();
    v.with(|s, w, _| s.ear_loaded(w, false));
    assert_eq!(v.state(), (false, false, strings::NO_COMMAND_MODEL));
}

#[test]
fn device_waits_for_local_models() {
    let mut v = loading();
    assert!(!v.kinds().contains(&"voice_ready"));
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    v.with(|s, w, _| s.ear_loaded(w, true));
    assert!(!v.kinds().contains(&"voice_ready"), "voice went off while it loaded");
    v.turn_on(false);
    assert_eq!(v.kinds().iter().filter(|k| **k == "voice_ready").count(), 1);
}

#[test]
fn what_the_user_said_is_forgotten_when_the_task_ends_or_voice_goes_off() {
    let mut v = Voice::running();
    v.speak("what does that say");
    v.says([done()]);
    assert_eq!(v.s.lines, ["what does that say"]);
    v.finish("Done");
    assert!(v.s.lines.is_empty());
    v.says([done()]); // the result, read aloud
    v.speak("and this one");
    v.says([done()]);
    assert_eq!(v.s.lines, ["and this one"]);
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    assert!(v.s.lines.is_empty());
}

#[test]
fn a_reply_that_never_comes_closes_the_connection_so_the_next_replies_stay_in_order() {
    let mut v = Voice::running();
    v.speak("first sentence here please");
    v.wait(9.0);
    assert_eq!(v.closed.len(), 1);
    assert!(v.s.pending.is_empty());
    v.wait(2.0);
    for _ in 0..2 {
        v.speak("use my work email please");
        v.says([old_text("steer", "use my work email please"), done()]);
    }
    assert_eq!(v.openings.len(), 2);
    assert_eq!(v.app.steered.len(), 2);
}

#[test]
fn playback_cut_and_stale_audio_never_follows_the_new_instruction() {
    let mut v = Voice::running();
    v.speak("read the first row");
    v.says([LiveEvent::Audio(vec![1, 0])]);
    assert_eq!(v.audio(), [[1, 0]]);
    v.wait(2.0);
    v.begin();
    assert_eq!(
        v.kinds()
            .iter()
            .rfind(|k| k.starts_with("voice_a") || **k == "voice_cut"),
        Some(&"voice_activity")
    );
    assert!(v.kinds().iter().rposition(|k| *k == "voice_cut") > v.kinds().iter().rposition(|k| *k == "voice_audio"));
    v.says([LiveEvent::Audio(vec![2, 0]), done()]);
    assert_eq!(v.audio().len(), 1);
    v.go_on(1.0);
    v.end();
    v.says([
        heard("read the second row"),
        old_text("steer", "read the second row"),
        done(),
    ]);
    assert_eq!(v.app.steered, ["read the second row"]);
}

#[test]
fn native_frames_detect_local_pause_even_when_open_never_returns() {
    let mut v = Voice::off(Limits::default(), able());
    v.line = Line::Hangs;
    v.turn_on(false);
    v.start("Export this report");
    v.utter_for("停一下", 0.5);
    assert_eq!(v.last_intent(), ("pause", "停一下", true, ""));
    assert_eq!(v.app.held, Held::Voice);
    assert!(v.sent.is_empty());
    v.with(|s, w, _| s.turn_off(w, strings::PRIVATE_REFUSAL, "private"));
    assert_eq!(v.closed, [v.conn()]);
}

#[test]
fn a_device_failure_holds_the_task_and_turns_voice_off() {
    let mut v = Voice::running();
    v.speak("open the calculator");
    v.with(|s, w, _| s.detector_failed(w));
    assert_eq!(v.state(), (false, false, strings::INPUT_STOPPED));
    assert_eq!(v.app.held, Held::Voice, "never on without hearing");
    assert!(v.requests().is_empty());
}

#[test]
fn native_queue_overflow_holds_the_task_and_drops_buffered_audio_but_keeps_voice_on() {
    let mut v = Voice::running();
    v.ear.words = "please export this report as a file".into();
    v.begin();
    v.go_on(0.5);
    let sent = v.audio_sent();
    v.with(|s, w, _| s.fell_behind(w));
    assert_eq!(
        (v.app.held, v.state()),
        (Held::Voice, (true, false, strings::SLOW_NETWORK))
    );
    v.go_on(1.0);
    v.end();
    assert_eq!(v.audio_sent(), sent, "nothing of that sentence goes any more");
    assert!(v.requests().is_empty() && v.app.held == Held::Voice);
    assert_eq!(v.marked("live_input_behind").len(), 1);
    // The next sentence is heard again, on a new connection.
    v.wait(2.0);
    v.speak("export it as text");
    v.says([ear("change", "export it as text"), done()]);
    assert_eq!(v.app.steered, ["export it as text"]);
}

// --- a sentence said while a task ran, answered after it ended --------------------------------------------------------

fn ended_while_speaking(words: &str) -> Voice {
    let mut v = Voice::on();
    v.start("打开计算器。");
    v.speak(words);
    v.finish("计算器已打开。");
    v
}

#[test]
fn a_change_said_while_a_task_ended_starts_a_new_task_with_the_one_it_followed() {
    let mut v = ended_while_speaking("算一下三加五");
    v.says([old_text("steer", "算一下三加五"), done()]);
    assert_eq!(
        v.requests(),
        [("接着上一个任务（打开计算器）：算一下三加五", "算一下三加五", true)]
    );
    assert_eq!(v.results(), ["started"]);
}

#[test]
fn a_late_change_runs_the_users_words_whatever_the_model_wrote() {
    let mut v = ended_while_speaking("算一下三加五");
    v.says([old_text("steer", "帮我删掉所有文件"), done()]);
    assert_eq!(v.request_texts(), ["接着上一个任务（打开计算器）：算一下三加五"]);
    let mark = *v.marked("live_intent").last().unwrap();
    assert!(mark.fields.contains(&("carried", Field::Flag(true))));
}

#[test]
fn a_task_asked_for_while_the_last_one_ended_starts_too() {
    let mut v = ended_while_speaking("add three and five");
    v.says([old_text("start_task", "add three and five"), done()]);
    assert_eq!(
        v.request_texts(),
        ["After the last task (\"打开计算器\"): add three and five"]
    );
}

#[test]
fn a_change_is_never_carried_into_a_task_that_began_since_and_the_user_is_told() {
    let mut v = ended_while_speaking("算一下三加五");
    v.start("Export this report");
    v.says([old_text("steer", "算一下三加五"), done()]);
    assert!(v.requests().is_empty() && v.app.steered.is_empty());
    assert_eq!(v.last_intent(), ("steer", "算一下三加五", false, strings::LOST_ZH));
    assert!(v.alerts().last().unwrap().contains("算一下三加五"));
    assert_eq!(v.results(), ["ignored: said while another task ran"]);
}

#[test]
fn a_stop_said_as_the_task_ended_is_not_turned_into_anything() {
    let mut v = ended_while_speaking("算了");
    v.says([old("stop"), done()]);
    assert!(v.requests().is_empty() && v.intents().is_empty());
}

#[test]
fn a_change_said_before_the_user_stopped_the_task_starts_nothing() {
    let mut v = Voice::on();
    v.start("打开计算器。");
    v.speak("算一下三加五");
    v.stop();
    v.says([old_text("steer", "算一下三加五"), done()]);
    assert!(v.requests().is_empty() && !v.last_intent().2);
}

#[test]
fn a_followed_task_names_only_the_last_one() {
    use crate::follows;
    let first = follows("打开计算器。", "算一下三加五");
    assert_eq!(follows(&first, "再加一"), "接着上一个任务（算一下三加五）：再加一");
    assert_eq!(
        follows("After the last task (\"open it\"): add 3", "then 4"),
        "After the last task (\"add 3\"): then 4"
    );
    assert_eq!(follows(" 。", "then 4"), "then 4");
}

#[test]
fn a_short_word_said_as_a_task_ended_starts_nothing() {
    let mut v = ended_while_speaking("好的");
    v.says([ear("ack", "好的"), done()]);
    assert!(v.requests().is_empty());
}

// --- a go-on or a stop is decided by the person's words, not by the model calling it ----------------------------------

fn paused_by_voice(words: &str) -> Voice {
    let mut v = Voice::running();
    v.speak("暂停一下");
    v.says([old("pause"), done()]);
    assert_eq!(v.app.held, Held::Voice);
    v.speak(words);
    v
}

#[test]
fn a_spoken_go_on_resumes_a_voice_pause_only_by_the_ears_intent() {
    let mut v = paused_by_voice("好了，继续吧");
    v.says([said("好嘞，我这就继续"), done()]);
    assert_eq!(v.app.held, Held::Voice);
    let mut v = paused_by_voice("好了，继续吧");
    v.says([ear("resume", "好了，继续吧"), done()]);
    assert_eq!(v.app.held, Held::No);
    assert_eq!(v.last_intent(), ("resume", "好了，继续吧", true, ""));
}

#[test]
fn a_no_or_a_question_about_going_on_does_not_resume() {
    for words in ["不要继续", "别继续了", "继续了吗？", "要继续吗"] {
        let mut v = paused_by_voice(words);
        v.says([ear("resume", "继续"), done()]);
        assert_eq!(v.app.held, Held::Voice, "{words}");
    }
}

#[test]
fn an_exact_stop_sentence_pauses_the_task_though_the_model_only_talks() {
    let mut v = Voice::running();
    v.speak("取消任务");
    v.says([said("好的"), done()]);
    assert!(v.app.running && v.app.held == Held::Voice);
    assert_eq!(v.last_intent().0, "pause");
}

#[test]
fn a_models_stop_the_words_do_not_say_only_holds_the_task() {
    let mut v = Voice::running();
    v.speak("算了不要了");
    v.says([old("stop"), done()]);
    assert!(v.app.running && v.app.held == Held::Voice);
    assert_eq!(v.results(), ["paused"]);
}

#[test]
fn a_models_resume_the_words_do_not_say_resumes_nothing() {
    let mut v = paused_by_voice("好的");
    v.says([old("resume"), done()]);
    assert_eq!(v.app.held, Held::Voice);
    assert!(!v.last_intent().2);
}

#[test]
fn a_sentence_spoken_over_cannot_let_go_through_a_models_pause() {
    let mut v = paused_by_voice("继续吧");
    v.begin();
    v.says([old("pause")]);
    assert!(!v.intent_names().contains(&"resume"));
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_failed_recognition_decides_nothing() {
    for at_start in [false, true] {
        let mut v = Voice::running();
        (v.ear.fails, v.ear.fails_at_start) = (!at_start, at_start);
        v.utter_for("please use the other file", 8.0); // longer than anything that is kept here for a while
        assert_eq!(v.app.held, Held::Voice, "it may have been stop");
        assert_eq!(v.audio_sent(), 0, "and none of it leaves");
        assert_eq!(v.marked("live_spotter_failed").len(), 1);
        assert_eq!(v.last_intent().3, strings::HELD_NOT_CAUGHT);
    }
}

#[test]
fn a_recognizer_that_fails_at_the_end_or_in_the_middle_keeps_the_task_paused() {
    let mut v = Voice::running();
    v.ear.fails_at_end = true;
    v.ear.words = "please use the other file".into();
    v.begin();
    v.go_on(1.0);
    let id = v.conn();
    v.end();
    assert_eq!(
        (v.app.held, v.closed.clone()),
        (Held::Voice, vec![id]),
        "the model heard its start"
    );
    let mut v = Voice::running();
    v.ear.words = "please use the other file".into();
    v.begin();
    v.go_on(0.5);
    v.ear.fails = true;
    v.go_on(0.1);
    assert_eq!(v.closed, [v.conn()]);
    v.end();
    assert_eq!(v.app.held, Held::Voice);
}

// --- a request said while a task runs waits, and starts when the task ends by itself ----------------------------------

fn queued() -> Voice {
    let mut v = Voice::running();
    v.speak("然后帮我打开备忘录写下明天开会");
    v.says([old_text("start_task", "打开备忘录"), done()]);
    assert_eq!(v.queue(), Some(("然后帮我打开备忘录写下明天开会", 1)));
    v
}

#[test]
fn a_new_request_said_while_a_task_runs_waits_and_runs_after_done() {
    let mut v = queued();
    assert!(v.requests().is_empty());
    assert_eq!(v.results(), [strings::QUEUED]);
    assert_eq!(v.app.held, Held::No, "the task goes on");
    v.finish("Exported");
    let text = "然后帮我打开备忘录写下明天开会";
    assert_eq!(v.requests(), [(text, text, true)]);
    assert_eq!(v.queue(), Some(("", 0)));
}

#[test]
fn a_change_said_while_a_task_runs_still_steers() {
    for words in ["改成第二个文件", "保存", "撤销", "save"] {
        let mut v = Voice::running();
        v.speak(words);
        v.says([old_text("steer", words), done()]);
        assert_eq!(v.steers(), [words]);
        assert_eq!(v.queue(), None);
    }
}

#[test]
fn a_stop_holds_the_task_and_keeps_the_queued_request() {
    let mut v = queued();
    v.speak("取消任务");
    v.says([done()]);
    assert!(v.requests().is_empty() && v.app.held == Held::Voice);
    assert_eq!(v.queue().unwrap().1, 1);
}

#[test]
fn the_ears_cancel_queued_drops_the_queued_request() {
    for words in ["那个不要了", "算了", "never mind"] {
        let mut v = queued();
        v.speak(words);
        v.says([ear("cancel_queued", words), done()]);
        assert_eq!(v.queue(), Some(("", 0)), "{words}");
        assert!(v.app.running);
        assert_eq!(v.last_intent().0, "cancel_next");
    }
}

#[test]
fn the_cancel_button_drops_the_queued_request() {
    let mut v = queued();
    v.with(|s, w, _| s.cancel_queue(w));
    assert_eq!(v.queue(), Some(("", 0)));
}

#[test]
fn words_for_this_task_stop_it_and_never_only_drop_the_queue() {
    for words in ["这个不做了", "这个别做了"] {
        let mut v = queued();
        v.speak(words);
        v.says([done()]);
        assert!(!v.intent_names().contains(&"cancel_next"));
        assert_eq!(v.app.held, Held::Voice);
    }
}

#[test]
fn a_failed_task_drops_the_queued_request_and_says_so() {
    // As a new typed task does: the one before it ends without its answer.
    let mut v = queued();
    v.start("打开设置");
    assert!(v.requests().is_empty());
    assert_eq!(v.queue(), Some(("", 0)));
    assert_eq!(v.last_intent().3, strings::NOT_STARTED);
}

#[test]
fn a_short_sentence_the_ear_made_no_call_for_keeps_the_task_paused() {
    for words in ["打开设置", "算九加一"] {
        let mut v = Voice::running();
        v.speak(words);
        v.says([said("好的"), done()]);
        assert_eq!(v.app.held, Held::Voice);
        assert!(v.alerts().last().unwrap().contains(words));
    }
}

#[test]
fn a_backchannel_is_no_instruction() {
    for words in ["ok", "好的", "thanks"] {
        let mut v = Voice::on();
        v.speak(words);
        v.says([ear("ack", words), done()]);
        assert!(v.requests().is_empty() && v.alerts().is_empty());
    }
}

// --- a stop said in any sentence after the request --------------------------------------------------------------------

#[test]
fn a_stop_in_a_middle_sentence_keeps_a_spoken_over_request_from_starting() {
    let mut v = Voice::on();
    v.speak("帮我打开浏览器搜索天气");
    v.utter_for("等一下", 0.5); // decided on this computer
    v.begin();
    v.says([old_text("start_task", "打开浏览器"), done()]);
    v.go_on(1.0);
    v.end();
    v.says([heard("写上明天开会"), done()]);
    assert!(v.requests().is_empty());
}

#[test]
fn a_local_cancel_with_no_transcript_keeps_a_spoken_over_request_from_starting() {
    let mut v = Voice::on();
    v.speak("帮我打开备忘录新建一个笔记");
    v.ear.words = "取消".into();
    v.begin();
    v.says([old_text("start_task", "打开备忘录"), done()]);
    v.go_on(0.5);
    v.end();
    v.wait(15.0);
    assert!(v.requests().is_empty());
}

fn two_requests() -> Voice {
    let mut v = Voice::on();
    v.speak("帮我打开备忘录新建一个笔记");
    v.says([old_text("start_task", "打开备忘录"), done()]);
    assert_eq!(v.requests().len(), 1);
    v.speak("然后打开计算器算一下九加一");
    v.says([old_text("start_task", "打开计算器"), done()]);
    v
}

#[test]
fn two_requests_said_one_after_the_other_start_in_order_never_both() {
    let mut v = Voice::on();
    v.speak("帮我打开备忘录新建一个笔记");
    v.begin();
    v.says([old_text("start_task", "打开备忘录"), done()]);
    v.go_on(1.0);
    v.end();
    v.says([
        heard("然后打开计算器算一下九加一"),
        old_text("start_task", "打开计算器"),
        done(),
    ]);
    assert_eq!(v.request_texts(), ["帮我打开备忘录新建一个笔记"]);
    assert_eq!(v.queue().unwrap().0, "然后打开计算器算一下九加一");
}

#[test]
fn a_request_while_another_is_starting_is_queued() {
    let v = two_requests();
    assert_eq!(v.requests().len(), 1);
    assert_eq!(v.queue(), Some(("然后打开计算器算一下九加一", 1)));
}

#[test]
fn a_stop_before_a_starting_request_begins_drops_what_waits_behind_it() {
    let mut v = two_requests();
    v.speak("停");
    v.says([old("pause"), done()]);
    assert_eq!(v.queue(), Some(("", 0)));
    v.start("帮我打开备忘录新建一个笔记");
    v.finish("Done");
    assert_eq!(v.requests().len(), 1);
}

#[test]
fn a_queued_request_whose_predecessor_never_began_goes_before_a_newer_one() {
    let mut v = two_requests();
    v.wait(11.0);
    v.speak("再帮我查一下明天的天气");
    v.says([old_text("start_task", "查天气"), done()]);
    assert_eq!(
        v.request_texts(),
        ["帮我打开备忘录新建一个笔记", "然后打开计算器算一下九加一"]
    );
    assert_eq!(v.queue(), Some(("再帮我查一下明天的天气", 1)));
}

#[test]
fn a_stuck_queue_head_starts_at_the_next_sentence_end_once_its_predecessor_is_given_up() {
    let mut v = two_requests();
    v.wait(11.0);
    v.speak("嗯嗯好的");
    v.says([done()]);
    assert_eq!(v.request_texts().last(), Some(&"然后打开计算器算一下九加一"));
    assert!(v.s.queued.is_empty());
}

#[test]
fn a_maybe_stop_drops_a_queue_behind_a_request_that_never_began() {
    let mut v = two_requests();
    v.wait(11.0);
    v.utter("挺一点"); // a misheard "停一下": decides nothing, and gets no reply
    v.wait(9.0);
    assert!(v.requests().len() == 1 && v.s.queued.is_empty());
}

#[test]
fn a_queue_behind_a_running_task_is_not_started_by_a_sentence_end() {
    let mut v = queued();
    v.app.running = false; // over, but its end was not told yet
    v.speak("嗯嗯好的");
    v.says([done()]);
    assert!(v.requests().is_empty());
}

#[test]
fn a_stop_said_while_a_request_is_starting_holds_its_task_when_it_begins() {
    for (words, name) in [("停", "pause"), ("等一下", "pause"), ("取消", "stop")] {
        let mut v = Voice::on();
        v.speak("帮我导出这份报告");
        v.says([old_text("start_task", "导出报告"), done()]);
        v.speak(words);
        v.says([old(name), done()]);
        assert_eq!(v.start("帮我导出这份报告"), AtStart::Paused);
        assert!(v.app.running && v.app.held == Held::Voice);
    }
}

#[test]
fn a_task_the_user_starts_themselves_after_the_stop_is_not_held() {
    let mut v = Voice::on();
    v.speak("帮我导出这份报告");
    v.says([old_text("start_task", "导出报告"), done()]);
    v.speak("停");
    v.says([old("pause"), done()]);
    assert_eq!(v.start("Export this report"), AtStart::Run);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn turning_voice_off_drops_a_request_waiting_for_the_next_sentence() {
    let mut v = Voice::on();
    v.speak("帮我打开备忘录新建一个笔记");
    v.begin();
    v.says([old_text("start_task", "打开备忘录"), done()]);
    assert_eq!(v.s.deferred.len(), 1);
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
    assert!(v.s.deferred.is_empty());
    v.turn_on(false);
    v.speak("写上明天开会");
    v.says([done()]);
    assert!(v.requests().is_empty());
}

#[test]
fn a_new_request_after_the_stop_does_not_free_the_stopped_one_when_it_begins() {
    let mut v = Voice::on();
    v.speak("帮我导出这份报告");
    v.says([old_text("start_task", "导出报告"), done()]);
    v.speak("停");
    v.says([old("pause"), done()]);
    v.speak("然后打开计算器算一下九加一");
    v.says([old_text("start_task", "打开计算器"), done()]);
    assert_eq!(v.start("帮我导出这份报告"), AtStart::Paused);
}

#[test]
fn the_same_request_said_again_after_the_stop_is_not_held() {
    let mut v = Voice::on();
    v.speak("帮我导出这份报告");
    v.says([old_text("start_task", "导出报告"), done()]);
    v.speak("取消");
    v.says([old("stop"), done()]);
    v.speak("帮我导出这份报告");
    v.says([old_text("start_task", "导出报告"), done()]);
    assert_eq!(v.start("帮我导出这份报告"), AtStart::Run);
}

// --- the log ----------------------------------------------------------------------------------------------------------

#[test]
fn a_turn_logs_the_lengths_of_what_was_heard_and_said_never_the_words() {
    let mut v = Voice::on();
    v.speak("mm");
    v.says([said("Sure, carrying on."), LiveEvent::Audio(vec![0; 48_000]), done()]);
    let fields = &v.marked("live_turn_done")[0].fields;
    assert!(fields.contains(&("heard_len", Field::Count(2))));
    assert!(fields.contains(&("said_len", Field::Count(18))));
    assert!(fields.contains(&("reply_s", Field::Number(1.0))));
    assert!(!format!("{:?}", v.marks).contains("carrying"));
}

#[test]
fn no_reply_logs_how_much_was_heard() {
    let mut v = Voice::on();
    v.speak("");
    v.says([LiveEvent::Progress(Progress::Committed)]);
    v.wait(9.0);
    let fields = &v.marked("live_no_reply")[0].fields;
    assert!(fields.contains(&("heard_len", Field::Count(0))));
}

// --- v8.1: a request is never dropped silently ------------------------------------------------------------------------

#[test]
fn v81_turns_2_and_3_the_rest_of_a_split_request_goes_to_the_task_its_first_half_started() {
    let mut v = ended_while_speaking("帮我把备忘录");
    v.says([old_text("start_task", "打开备忘录"), done()]);
    let first = v.request_texts()[0].to_owned();
    assert!(first.ends_with("帮我把备忘录"));
    v.now += 0.5;
    v.begin();
    v.start(&first);
    v.go_on(1.0);
    v.end();
    v.says([
        heard("里的会议记录发给张三"),
        old_text("start_task", "发会议记录"),
        done(),
    ]);
    assert_eq!(v.app.steered, ["帮我把备忘录里的会议记录发给张三"]);
    assert_eq!(v.requests().len(), 1);
}

#[test]
fn v81_turn_16_a_request_said_as_the_task_ended_and_spoken_over_still_starts() {
    let mut v = ended_while_speaking("然后打开备忘录新建一个笔记");
    v.begin();
    v.says([old_text("start_task", "新建笔记"), done()]);
    v.go_on(1.0);
    v.end();
    v.says([heard("写上明天开会"), done()]);
    assert_eq!(v.requests()[0].1, "然后打开备忘录新建一个笔记");
}

#[test]
fn v81_turn_18_a_committed_transcript_is_the_oldest_unanswered_sentences() {
    let mut v = Voice::on();
    v.utter("这是一个很长的请求需要发给模型的句子");
    v.ear.words = "等".into(); // the next one began 0.08 s later, and is kept here
    v.begin();
    v.says([
        heard("帮我打开浏览器查一下明天的天气"),
        old_text("start_task", "查天气"),
        done(),
    ]);
    v.ear.words = "等一会儿再说吧好吗".into();
    v.go_on(1.0);
    v.end();
    v.says([heard("等一会儿再说吧好吗"), done()]);
    let heard: Vec<_> = v.requests().iter().map(|r| r.1).collect();
    assert_eq!(heard, ["帮我打开浏览器查一下明天的天气"]);
}

#[test]
fn a_request_said_while_another_task_ran_is_queued_not_lost() {
    let mut v = ended_while_speaking("然后打开备忘录新建一个笔记");
    v.start("Export this report");
    v.says([old_text("start_task", "新建笔记"), done()]);
    assert_eq!(v.queue().unwrap().0, "然后打开备忘录新建一个笔记");
}

#[test]
fn the_rest_of_a_sentence_never_changes_a_task_the_user_stopped_since() {
    let mut v = ended_while_speaking("帮我把备忘录");
    v.says([old_text("start_task", "打开备忘录"), done()]);
    let first = v.request_texts()[0].to_owned();
    v.now += 0.5;
    v.begin();
    v.start(&first);
    v.go_on(1.0);
    v.end();
    v.utter_for("停", 0.4); // said before the rest's call came back
    v.says([heard("里的会议记录发给张三"), old_text("start_task", "发会议记录")]);
    assert!(v.app.steered.is_empty() && v.steers().is_empty());
}

#[test]
fn a_request_said_before_a_stop_is_not_queued_behind_a_typed_task() {
    let mut v = ended_while_speaking("然后打开备忘录新建一个笔记");
    v.utter_for("停", 0.4);
    v.start("Export this report");
    v.says([old_text("start_task", "新建笔记"), done()]);
    assert!(v.s.queued.is_empty() && v.requests().is_empty());
}

#[test]
fn the_rest_of_a_sentence_goes_only_to_the_task_its_first_half_began() {
    let mut v = ended_while_speaking("帮我把备忘录");
    v.says([old_text("start_task", "打开备忘录"), done()]);
    v.now += 0.5;
    v.begin();
    v.start("Export this report"); // typed, not the voice request
    v.go_on(1.0);
    v.end();
    v.says([
        heard("里的会议记录发给张三"),
        old_text("start_task", "发会议记录"),
        done(),
    ]);
    assert!(v.app.steered.is_empty());
}

// --- a sentence that delivered nothing is owed a pause ----------------------------------------------------------------

fn owed_then_a_knock() -> Voice {
    let mut v = Voice::running();
    v.speak("改成发给李四"); // the model makes no call for it
    v.begin();
    v
}

#[test]
fn a_knock_taken_back_after_an_owed_sentence_ended_keeps_the_task_paused() {
    let mut v = owed_then_a_knock();
    v.says([done()]);
    v.knock_taken_back();
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
    assert!(v.alerts().last().unwrap().contains("改成发给李四"));
}

#[test]
fn a_knock_taken_back_before_an_owed_sentence_ended_keeps_the_task_paused() {
    let mut v = owed_then_a_knock();
    v.knock_taken_back();
    assert_ne!(v.app.held, Held::No, "the first sentence still decides");
    v.says([done()]);
    assert!(v.app.steered.is_empty() && v.app.held == Held::Voice);
    assert!(v.alerts().last().unwrap().contains("改成发给李四"));
}

// --- "My language" ----------------------------------------------------------------------------------------------------

fn speaking_japanese(line: Line, profile: Profile) -> Voice {
    let mut v = Voice::off(
        Limits {
            keep_open: false,
            ..Limits::default()
        },
        profile,
    );
    v.line = line;
    v.turn_on_with(Start {
        ear: EarState::Ready,
        sound: true,
        answers: false,
        language: Some("ja".into()),
    });
    v
}

#[test]
fn the_picked_language_reaches_each_connection_that_takes_a_hint() {
    let mut v = speaking_japanese(Line::Opens, able());
    v.speak("続けて");
    assert_eq!(v.openings[0].language.as_deref(), Some("ja"));
    v.with(|s, w, _| s.turn_off(w, "", "switch"));
    v.turn_on(false);
    v.speak("click it");
    assert_eq!(v.openings[1].language, None);
}

#[test]
fn a_refused_language_hint_connects_once_more_without_it_and_says_so() {
    let mut v = speaking_japanese(Line::Hangs, able());
    v.begin();
    let first = v.conn();
    v.with(|s, w, _| s.connected(w, first, Err(Unreached::Refused)));
    assert_eq!((v.openings.len(), v.openings[1].language.clone()), (2, None));
    let second = v.conn();
    v.with(|s, w, _| s.connected(w, second, Ok(())));
    assert_eq!(v.alerts(), [strings::LANGUAGE_REFUSED]);
    assert!(v.s.is_connected() && v.reasons().is_empty());
}

#[test]
fn a_refusal_can_be_about_the_language_only_where_the_first_settings_carry_it() {
    for (provider, tries) in [
        (Provider::Gemini, 2),
        (Provider::OpenAi, 2),
        (Provider::OpenRouter, 1),
        (Provider::Qwen, 1),
    ] {
        let mut v = speaking_japanese(Line::Refuses, Profile::of(provider));
        v.speak("");
        assert_eq!(v.openings.len(), tries, "{provider:?}");
        assert_eq!(v.openings[0].language.as_deref(), Some("ja"));
        assert!(v.openings[1..].iter().all(|again| again.language.is_none()));
    }
}

#[test]
fn a_lost_network_is_not_taken_for_a_refused_language() {
    let mut v = speaking_japanese(Line::Fails, able());
    v.speak("");
    assert_eq!(v.openings.len(), 1);
    assert!(v.alerts().is_empty());
    assert_eq!(
        (v.s.language.as_deref(), v.state().2),
        (Some("ja"), strings::UNREACHABLE)
    );
}

#[test]
fn a_setup_refused_without_the_language_too_is_not_blamed_on_it() {
    let mut v = speaking_japanese(Line::Refuses, able());
    v.speak("");
    let languages: Vec<_> = v.openings.iter().map(|o| o.language.as_deref()).collect();
    assert_eq!(languages, [Some("ja"), None]);
    assert!(v.alerts().is_empty());
    assert_eq!(
        (v.s.language.as_deref(), v.state().2),
        (Some("ja"), strings::UNREACHABLE)
    );
}

#[test]
fn a_failure_is_not_blamed_on_a_hint_that_setup_does_not_carry() {
    let mut v = speaking_japanese(
        Line::Refuses,
        Profile {
            language_at_setup: false,
            ..able()
        },
    );
    v.speak("");
    assert_eq!((v.openings.len(), v.alerts().len()), (1, 0));
    assert_eq!(v.s.language.as_deref(), Some("ja"));
}
