//! `test_voice_resume.py` and `test_voice_corrections.py`: a paused task goes on only on a clear, complete request, and
//! never past something the person said that got lost.

use super::*;
use crate::strings::{self, QUIET_PAUSED_EN, TOO_QUIET_EN, UNDELIVERED_EN};

const CHANGE: &str = "use the second row of the table";

/// A short sentence, as this computer hears it.
fn short(v: &mut Voice, local: &str) {
    v.utter_for(local, 0.3);
}

fn sentence(v: &mut Voice, local: &str, events: impl IntoIterator<Item = LiveEvent>) {
    short(v, local);
    v.says(events);
    v.says([done()]);
}

/// "Continue", heard by both.
fn go_on(v: &mut Voice) {
    sentence(v, "CONTINUE", [heard("Continue."), ear("resume", "Continue.")]);
}

/// The app refuses every change, as with a task that takes none.
fn running() -> Voice {
    let mut v = Voice::running();
    v.app.takes = Some(false);
    v
}

fn paused() -> Voice {
    let mut v = running();
    short(&mut v, "暂停");
    assert_eq!(v.app.held, Held::Voice);
    v
}

fn hands_paused() -> Voice {
    let mut v = running();
    v.touch();
    v
}

type Make = fn() -> Voice;
const BOTH: [Make; 2] = [paused, hands_paused];

#[test]
fn prohibition_holds_until_a_fresh_resume_without_clearing_a_missed_change() {
    for (local, seconds, missed, goes_on) in [
        ("禁止继续", 0.3, false, true),
        ("", 0.3, false, true),
        ("禁止继续", 2.2, false, true),
        ("禁止继续", 0.3, true, false),
        ("禁止继续，改成500", 0.3, false, false),
    ] {
        let mut v = paused();
        if missed {
            sentence(&mut v, "把金额改成两千元", []);
        }
        v.utter_for(local, seconds);
        if !v.s.pending.is_empty() {
            v.says([heard("禁止繼續。"), ear("pause", "禁止繼續"), done()]);
        }
        assert_eq!(v.app.held, Held::Voice);
        sentence(&mut v, "继续", [heard("继续"), ear("resume", "继续")]);
        assert_eq!(v.app.held == Held::No, goes_on, "{local} {seconds} {missed}");
    }
}

#[test]
fn prohibition_does_not_hide_a_pending_correction() {
    for already_paused in [false, true] {
        for cloud_pause in [false, true] {
            let mut v = if already_paused { paused() } else { running() };
            short(&mut v, "把金额改成两千元");
            v.utter_for("禁止继续", if cloud_pause { 2.2 } else { 0.3 });
            v.says([heard("把金额改成两千元"), done()]);
            if cloud_pause {
                v.says([heard("禁止继续"), old("pause"), done()]);
            } else if !v.s.pending.is_empty() {
                v.says([heard("禁止继续"), done()]);
            }
            sentence(&mut v, "继续", []);
            assert_eq!(v.app.held, Held::Voice);
        }
    }
}

#[test]
fn a_shortened_transcript_cannot_overrule_local_words() {
    for (local, cloud) in [
        ("不要继续", "继续"),
        ("可以继续吗", "继续"),
        ("先改金额再继续", "继续"),
        ("Never resume", "Resume"),
        ("RESUM?", "Resume"),
        ("NEVER RESUM", "Resume"),
    ] {
        let mut v = paused();
        sentence(&mut v, local, [heard(cloud), ear("resume", cloud)]);
        assert_eq!(v.app.held, Held::Voice, "{local}");
        let notices: Vec<_> = v.intents().into_iter().filter(|i| i.0 == "resume").collect();
        assert!(notices.len() == 1 && !notices[0].2, "{notices:?}");
        assert!(v.results().iter().any(|r| r.starts_with("not done")));
    }
}

#[test]
fn a_late_first_half_cannot_turn_a_split_prohibition_into_resume() {
    for reply_during_speech in [false, true] {
        let mut v = paused();
        short(&mut v, "不要");
        v.ear.words = "继续".into();
        v.begin();
        if reply_during_speech {
            v.says([heard("不要"), done()]);
        }
        v.go_on(0.3);
        v.end();
        if !reply_during_speech {
            v.says([heard("不要"), done()]);
        }
        assert_eq!(v.app.held, Held::Voice);
        v.says([heard("继续"), ear("resume", "继续"), done()]);
        assert_eq!(v.app.held, Held::Voice);
    }
}

#[test]
fn an_english_command_missing_the_last_letter_needs_confirmation() {
    for (local, cloud) in [("CONTINU", "Continue."), ("RESUM", "Resume.")] {
        let mut v = paused();
        sentence(&mut v, local, [heard(cloud), ear("resume", cloud)]);
        assert_eq!(v.app.held, Held::No);
    }
}

#[test]
fn an_unanswered_fragment_keeps_its_timeout_after_a_local_resume() {
    let mut v = paused();
    short(&mut v, "不要");
    short(&mut v, "继续");
    let id = v.conn();
    v.wait(9.0);
    assert!(v.closed.contains(&id) && v.s.pending.is_empty());
    assert_eq!(v.app.held, Held::Voice);
    sentence(&mut v, "继续", [heard("继续"), ear("resume", "继续")]);
    assert_eq!(v.app.held, Held::Voice);
    // Only the button goes on now.
    assert!(v.app.resume());
    v.with(|s, w, _| s.resumed_by_button(w));
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn after_a_delayed_acknowledgement_a_new_resume_works() {
    let mut v = paused();
    short(&mut v, "嗯嗯");
    short(&mut v, "继续");
    v.says([heard("嗯嗯"), ear("ack", "嗯嗯"), done()]);
    v.says([heard("继续"), ear("resume", "继续"), done()]);
    assert_eq!(v.app.held, Held::Voice, "begun over the undecided one: not on its own");
    sentence(&mut v, "继续", [heard("继续"), ear("resume", "继续")]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_short_fragment_waiting_for_a_connection_is_not_noise() {
    let mut v = Voice::off(Limits::default(), able());
    v.line = Line::Hangs;
    v.turn_on(false);
    v.start("Export this report");
    short(&mut v, "暂停");
    short(&mut v, "不要");
    assert!(v.s.pending.is_empty());
    short(&mut v, "继续");
    assert_eq!(v.app.held, Held::Voice);
    // The connection opens: both are sent, in the order they were said.
    let id = v.conn();
    v.with(|s, w, _| s.connected(w, id, Ok(())));
    assert_eq!(v.count(&Send::SpeechEnd), 2);
    v.says([heard("不要"), done(), heard("继续"), ear("resume", "继续"), done()]);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn continue_with_no_transcript_goes_on_only_when_this_computer_heard_the_same() {
    for (local, resumes) in [("CONTINUE", true), ("NEVER CONTINUE", false)] {
        let mut v = paused();
        sentence(&mut v, local, [ear("resume", "continue")]);
        assert_eq!(v.app.held == Held::No, resumes);
    }
}

#[test]
fn a_refused_continue_does_not_block_the_next_one() {
    let mut v = paused();
    sentence(&mut v, "CONTINU", [ear("resume", "continue")]);
    assert_eq!(v.app.held, Held::Voice);
    sentence(&mut v, "CONTINUE", [ear("resume", "continue")]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_change_lost_in_any_pause_voice_can_undo_keeps_the_old_plan_from_going_on() {
    for make in BOTH {
        for calls in [vec![ear("change", CHANGE)], vec![]] {
            for transcript in [vec![], vec![heard("Continue.")]] {
                let mut v = make();
                sentence(&mut v, &CHANGE.to_uppercase(), calls.clone());
                let mut events = transcript;
                events.push(ear("resume", "continue"));
                sentence(&mut v, "CONTINUE", events);
                assert_ne!(v.app.held, Held::No);
                // Said again and taken, it goes on.
                v.app.takes = Some(true);
                sentence(&mut v, &CHANGE.to_uppercase(), [heard(CHANGE), ear("change", CHANGE)]);
                assert_eq!(v.app.steered, [CHANGE]);
                sentence(&mut v, "CONTINUE", [ear("resume", "continue")]);
                assert_eq!(v.app.held, Held::No);
            }
        }
    }
}

#[test]
fn a_change_lost_as_the_mouse_moves_keeps_the_old_plan_from_going_on() {
    let mut v = running();
    v.ear.words = CHANGE.to_uppercase();
    v.begin();
    v.touch();
    v.go_on(0.5);
    v.end();
    v.says([ear("change", CHANGE), done()]);
    go_on(&mut v);
    assert!(matches!(v.app.held, Held::Hands { .. }));
}

#[test]
fn a_sentence_without_a_call_in_a_mouse_pause_is_a_loss_unless_it_is_short() {
    for (words, lost) in [("hmm", false), ("uh one two three", false), (CHANGE, true)] {
        let mut v = hands_paused();
        sentence(&mut v, &words.to_uppercase(), [heard(words)]);
        go_on(&mut v);
        assert_eq!(v.app.held != Held::No, lost, "{words}");
    }
}

#[test]
fn a_mouse_pause_with_nothing_lost_goes_on() {
    let mut v = hands_paused();
    sentence(&mut v, "CONTINU", [ear("resume", "continue")]); // refused, and no loss
    go_on(&mut v);
    assert_eq!(v.app.held, Held::No);
}

/// The next sentence is the app's own words coming back, or too faint to count.
fn not_the_persons(v: &mut Voice, echo: bool, said: &str, events: Vec<LiveEvent>) {
    if echo {
        v.s.app_said.push((None, said.to_owned()));
        v.s.overlap.until = v.now + 0.5;
    }
    short(v, &said.to_uppercase());
    if !echo {
        let n = v.s.pending[0];
        v.s.turns.at(n).faint = true;
    }
    v.says(events);
    v.says([done()]);
    v.wait(2.0);
}

#[test]
fn the_apps_echo_or_a_faint_sentence_is_no_lost_change() {
    let said = "I opened the second row";
    for echo in [true, false] {
        for make in BOTH {
            for called in [true, false] {
                let mut v = make();
                let mut events = vec![heard(said)];
                events.extend(called.then(|| ear("change", said)));
                not_the_persons(&mut v, echo, said, events);
                go_on(&mut v);
                assert_eq!(v.app.held, Held::No, "echo {echo} called {called}");
                assert!(v.steers().is_empty());
            }
        }
    }
}

#[test]
fn nothing_the_apps_echo_or_faint_speech_says_blocks_a_later_continue() {
    let said = "task paused say continue or press resume";
    for make in [paused as Make, hands_paused, running] {
        for echo in [true, false] {
            for events in [
                vec![ear("resume", "continue")],
                vec![heard("continue"), ear("resume", "continue")],
                vec![heard(said)],
                vec![ear("change", "press resume")],
            ] {
                let mut v = make();
                not_the_persons(&mut v, echo, said, events);
                go_on(&mut v);
                assert_eq!(v.app.held, Held::No, "echo {echo}");
            }
        }
    }
}

#[test]
fn a_lost_change_is_told_once() {
    for (local, numbers) in [
        ("CHANGE IT TO FIVE HUNDRED", false),
        ("CHANGE IT TO NINE HUNDRED", true),
    ] {
        let mut v = paused();
        let before = v.alerts().len();
        sentence(
            &mut v,
            local,
            [heard("change it to 500"), ear("change", "change it to 500")],
        );
        assert_eq!(v.alerts().len(), before + 1);
        assert_eq!(v.alerts()[before] == strings::NUMBERS_EN, numbers);
        go_on(&mut v);
        assert_eq!(v.app.held, Held::Voice);
    }
}

#[test]
fn a_change_misheard_as_continue_is_not_forgotten() {
    let mut v = paused();
    sentence(&mut v, "DON'T CONTINUE USE THE SECOND ROW", [ear("resume", "continue")]);
    go_on(&mut v);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_lost_change_spoken_over_is_not_forgotten() {
    let mut v = paused();
    short(&mut v, &CHANGE.to_uppercase());
    short(&mut v, "CONTINUE");
    v.says([ear("change", CHANGE), done(), ear("resume", "continue"), done()]);
    go_on(&mut v);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_change_given_up_for_a_pause_said_after_it_is_told_once() {
    let mut v = paused();
    short(&mut v, &CHANGE.to_uppercase());
    v.says([heard(CHANGE)]);
    short(&mut v, "some other words said here");
    let later = v.s.pending[1];
    v.s.turns.at(later).hear("pause", false);
    let before = v.alerts().len();
    v.says([ear("change", CHANGE), done()]);
    assert_eq!(v.alerts().len(), before + 1);
    assert!(v.alerts()[before].starts_with(strings::STOPPED_AFTER));
}

#[test]
fn the_resume_button_settles_a_lost_change_also_for_the_next_pause() {
    for make in BOTH {
        let mut v = make();
        sentence(&mut v, &CHANGE.to_uppercase(), [ear("change", CHANGE)]);
        assert!(v.app.resume());
        v.with(|s, w, _| s.resumed_by_button(w));
        v.touch();
        go_on(&mut v);
        assert_eq!(v.app.held, Held::No);
    }
}

#[test]
fn a_resume_button_that_does_nothing_settles_nothing() {
    let mut v = paused();
    sentence(&mut v, &CHANGE.to_uppercase(), [ear("change", CHANGE)]);
    go_on(&mut v); // the host tells the session only of a press that did something
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_change_with_no_call_that_was_spoken_over_is_not_forgotten() {
    for make in BOTH {
        for transcript in [vec![], vec![heard(CHANGE)]] {
            for (over, kind) in [("okay thanks", "ack"), ("continue", "resume")] {
                let mut v = make();
                short(&mut v, &CHANGE.to_uppercase());
                short(&mut v, &over.to_uppercase());
                v.says(transcript.clone());
                v.says([done(), heard(over), ear(kind, over), done()]);
                go_on(&mut v);
                assert_ne!(v.app.held, Held::No, "{over}");
            }
        }
    }
}

fn running_and_changed() -> Voice {
    let mut v = running();
    short(&mut v, &CHANGE.to_uppercase());
    v
}

#[test]
fn a_lost_change_followed_by_pause_is_told_and_not_forgotten() {
    for calls in [vec![ear("change", CHANGE)], vec![]] {
        for decided_here in [true, false] {
            let mut v = running_and_changed();
            let pause = if decided_here {
                "暂停"
            } else {
                "please pause the task right now"
            };
            short(&mut v, &pause.to_uppercase());
            v.says(calls.clone());
            v.says([done()]);
            if !decided_here {
                v.says([heard(pause), ear("pause", "please pause"), done()]);
            }
            assert!(v.app.held == Held::Voice && !v.alerts().is_empty());
            go_on(&mut v);
            assert_eq!(v.app.held, Held::Voice);
        }
    }
}

#[test]
fn a_lost_change_followed_by_a_knock_is_not_forgotten_in_a_mouse_pause() {
    for mouse_first in [true, false] {
        let mut v = running_and_changed();
        if mouse_first {
            v.touch();
        }
        v.begin();
        v.says([ear("change", CHANGE), done()]);
        if !mouse_first {
            v.touch();
        }
        v.knock_taken_back();
        go_on(&mut v);
        assert!(matches!(v.app.held, Held::Hands { .. }));
    }
}

#[test]
fn only_clearly_more_words_than_the_quoted_continue_are_kept_as_a_change() {
    for (local, quote, goes_on) in [
        ("YES PLEASE CONTINUE", "continue", true),
        ("好的继续", "继续", true),
        ("CAN TIN YOU", "continue", true),
        ("DON'T CONTINUE CLICK SAVE", "continue", false),
        ("不要继续点保存", "继续", false),
    ] {
        let mut v = paused();
        sentence(&mut v, local, [ear("resume", quote)]);
        assert_eq!(v.app.held, Held::Voice);
        go_on_(&mut v, goes_on, local);
    }
}

fn go_on_(v: &mut Voice, goes_on: bool, why: &str) {
    go_on(v);
    assert_eq!(v.app.held == Held::No, goes_on, "{why}");
}

#[test]
fn a_vague_change_with_no_words_is_told_once() {
    let mut v = paused();
    let before = v.alerts().len();
    let vague = ear_with("change", "click the thing", json!({"needs_which": true}));
    sentence(&mut v, "CLICK THE THING OVER THERE", [vague]);
    assert_eq!(v.alerts()[before..], [strings::SAY_AGAIN]);
    go_on_(&mut v, false, "vague");
}

#[test]
fn a_lost_english_sentence_with_no_transcript_is_told_in_english() {
    let mut v = paused();
    sentence(&mut v, &CHANGE.to_uppercase(), [ear("change", CHANGE)]);
    assert_eq!(v.alerts().last(), Some(&UNDELIVERED_EN));
}

#[test]
fn a_question_or_chat_in_a_pause_is_no_lost_change() {
    for make in BOTH {
        for (words, kind) in [
            ("what is the weather like today", "chat"),
            ("what are you doing now my friend", "question"),
        ] {
            for transcript in [true, false] {
                let mut v = make();
                let before = v.alerts().len();
                let mut events: Vec<_> = transcript.then(|| heard(words)).into_iter().collect();
                events.push(ear(kind, words));
                sentence(&mut v, &words.to_uppercase(), events);
                assert_eq!(v.alerts().len(), before);
                go_on_(&mut v, true, kind);
            }
        }
    }
}

#[test]
fn a_change_lost_while_the_task_runs_pauses_it_and_the_panel_shows_the_pause() {
    let mut v = running_and_changed();
    v.says([heard(CHANGE), done()]);
    assert_eq!(v.app.held, Held::Voice);
    assert_eq!(v.last_intent(), ("pause", CHANGE, true, UNDELIVERED_EN));
}

#[test]
fn a_change_too_quiet_to_take_in_a_pause_is_told_once_and_blocks_no_continue() {
    for (make, note) in [(paused as Make, QUIET_PAUSED_EN), (hands_paused, TOO_QUIET_EN)] {
        for with_words in [true, false] {
            let mut v = make();
            short(&mut v, &CHANGE.to_uppercase());
            let n = v.s.pending[0];
            v.s.turns.at(n).faint = true;
            let before = v.alerts().len();
            if with_words {
                v.says([heard(CHANGE)]);
            }
            v.says([ear("change", CHANGE), done()]);
            assert_eq!(v.alerts().len(), before + 1);
            assert!(v.alerts()[before].starts_with(if with_words { note } else { QUIET_PAUSED_EN }));
            go_on_(&mut v, true, note);
        }
    }
}

#[test]
fn faint_noise_in_a_mouse_pause_says_nothing() {
    let mut v = hands_paused();
    short(&mut v, &CHANGE.to_uppercase());
    let n = v.s.pending[0];
    v.s.turns.at(n).faint = true;
    v.says([done()]);
    assert!(v.alerts().is_empty());
}

#[test]
fn a_sentence_that_got_no_reply_blocks_continue_only_when_it_may_be_a_change() {
    for (make, words, transcript, goes_on) in [
        (hands_paused as Make, "continue", "", true),
        (hands_paused, "hmm", "hmm", true),
        (hands_paused, CHANGE, "", false),
        (hands_paused, CHANGE, CHANGE, false),
        (paused, CHANGE, CHANGE, false),
        (running, CHANGE, CHANGE, false),
    ] {
        let mut v = make();
        short(&mut v, &words.to_uppercase());
        if !transcript.is_empty() {
            v.says([heard(transcript)]);
        }
        v.wait(12.0);
        assert!(v.s.pending.is_empty() && v.s.turn.is_none());
        go_on_(&mut v, goes_on, words);
    }
}

#[test]
fn a_knock_in_a_mouse_pause_adds_no_second_pause_to_the_panel() {
    for faint in [true, false] {
        let mut v = running_and_changed();
        let n = v.s.pending[0];
        v.s.turns.at(n).faint = faint;
        v.begin();
        v.says([ear("change", CHANGE), done()]);
        v.touch();
        v.knock_taken_back();
        assert!(!v.intent_names().contains(&"pause"));
        go_on_(&mut v, faint, "knock");
    }
}

// --- test_voice_corrections.py ----------------------------------------------------------------------------------------

#[test]
fn lost_change_cannot_be_released_by_a_local_continue() {
    for timeout in [false, true] {
        let mut v = running();
        short(&mut v, "把金额改成两千元");
        if timeout {
            v.wait(12.0);
        } else {
            v.says([done()]);
        }
        assert_eq!(v.app.held, Held::Voice);
        let resume = [heard("继续"), ear("resume", "继续")];
        sentence(&mut v, "继续", resume.clone());
        assert_eq!(v.app.held, Held::Voice);
        assert!(v.app.resume());
        v.with(|s, w, _| s.resumed_by_button(w));
        short(&mut v, "等一下");
        assert_eq!(v.app.held, Held::Voice);
        sentence(&mut v, "继续", resume);
        assert_eq!(v.app.held, Held::No);
    }
}

#[test]
fn an_empty_reply_during_an_existing_voice_pause_still_needs_a_retry() {
    let mut v = paused();
    sentence(&mut v, "", []);
    sentence(&mut v, "继续", [heard("继续")]);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn local_continue_does_not_release_a_rejected_change_before_reply_ends() {
    let mut v = running();
    let words = "替换成备用地址";
    short(&mut v, words);
    v.says([heard(words), old_text("steer", words)]);
    short(&mut v, "继续");
    v.says([done()]);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn local_words_cannot_release_an_unanswered_change() {
    for word in ["继续", "好的"] {
        let mut v = running();
        short(&mut v, "把金额改成两千元");
        assert_eq!(v.app.held, Held::Speaking);
        short(&mut v, word);
        assert_ne!(v.app.held, Held::No);
        v.says([done()]);
        let kind = if word == "好的" { "ack" } else { "resume" };
        v.says([heard(word), ear(kind, word), done()]);
        sentence(&mut v, "继续", [heard("继续"), ear("resume", "继续")]);
        assert_eq!(v.app.held, Held::Voice, "{word}");
    }
}
