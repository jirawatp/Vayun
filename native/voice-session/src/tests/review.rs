//! `test_live_voice_review.py`: replies that come early or late, a line that is slow or dead, a change that nobody takes.

use super::*;
use crate::strings::STEER_NOT_TAKEN;

const EMAIL: &str = "use my work email please";

fn told_the_model(v: &Voice) -> bool {
    v.sent
        .iter()
        .any(|s| matches!(s, Send::SpeechStart | Send::Audio(_) | Send::SpeechEnd))
}

/// The line breaks at the next thing sent on it.
fn dies(v: &mut Voice) {
    let id = v.conn();
    v.line = Line::Hangs;
    v.with(|s, w, _| s.link_lost(w, id));
}

#[test]
fn a_late_reply_from_the_last_task_does_not_steer_the_next_one() {
    let mut v = Voice::running();
    v.speak(EMAIL); // said during the first task; its reply is late
    v.stop();
    v.start("Write the summary");
    v.says([old_text("steer", EMAIL), done()]);
    assert!(v.app.steered.is_empty() && v.steers().is_empty() && v.requests().is_empty());
    assert_eq!(
        v.intents().iter().map(|i| (i.0, i.2)).collect::<Vec<_>>(),
        [("steer", false)]
    );
}

#[test]
fn a_short_command_on_a_slow_connection_is_still_told_here_and_never_sent() {
    let mut v = Voice::off(Limits::default(), able());
    v.line = Line::Hangs;
    v.turn_on(false);
    v.start("Export this report");
    v.utter_for("停一下", 0.4);
    v.wait(3.0);
    let id = v.conn();
    v.with(|s, w, _| s.connected(w, id, Ok(())));
    assert!(!told_the_model(&v) && v.app.held == Held::Voice);
    assert_eq!(
        v.intents().iter().map(|i| (i.0, i.2)).collect::<Vec<_>>(),
        [("pause", true)]
    );
}

#[test]
fn a_dead_socket_keeps_the_task_paused_when_the_sentence_may_have_mattered() {
    for (local, seconds) in [
        ("打开", 0.4),
        ("等一下不要发这封邮件先别动", 0.4),
        ("", 0.4),
        ("open the settings please", 1.2),
    ] {
        for at in ["start", "middle", "end"] {
            let mut v = Voice::running();
            let first = v.conn();
            if at == "start" {
                dies(&mut v);
            }
            v.ear.words = local.into();
            v.begin();
            v.go_on(seconds);
            if at == "middle" {
                dies(&mut v);
                v.go_on(0.1); // the person goes on after the connection died
                assert_ne!(v.app.held, Held::No);
            }
            v.end();
            if at == "end" {
                dies(&mut v);
            }
            v.wait(9.0);
            let id = v.conn();
            v.with(|s, w, _| s.connected(w, id, Err(Unreached::Failed)));
            v.wait(9.0);
            assert_eq!(v.closed.first(), Some(&first), "{local} {at}");
            assert_eq!(
                v.app.held,
                Held::Voice,
                "{local} {at}: no speaking hold is left, and nothing went on"
            );
            assert!(v.s.pending.is_empty() && v.s.turn.is_none(), "{local} {at}");
        }
    }
}

#[test]
fn a_recognizer_failing_after_the_hand_over_leaves_no_sentence_open() {
    let mut v = Voice::running();
    let first = v.conn();
    v.ear.words = "打开设置把亮度调低一点".into(); // long: handed over as it is said
    v.begin();
    v.go_on(0.4);
    v.ear.fails_at_end = true;
    v.end();
    assert_eq!(v.count(&Send::SpeechStart), 1);
    assert!(v.count(&Send::SpeechEnd) == 1 || v.closed == [first]);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_late_end_of_a_sentence_from_an_ended_task_keeps_its_words_out_of_the_next_context() {
    let mut v = Voice::running();
    v.speak("my secret project name is bluebird");
    v.stop();
    v.start("Write the summary");
    v.says([done()]); // its reply ends after the task did
    dies(&mut v);
    v.line = Line::Opens;
    v.wait(2.0);
    let contexts: Vec<&str> = v
        .sent
        .iter()
        .filter_map(|s| {
            if let Send::Context(text) = s {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(contexts.len(), 2);
    assert!(!contexts.iter().any(|text| text.contains("bluebird")));
}

#[test]
fn a_spoken_change_keeps_the_hands_held_until_the_app_sends_it() {
    let mut v = Voice::running();
    v.app.takes = None;
    v.speak(EMAIL);
    v.says([old_text("steer", EMAIL), done()]);
    assert_eq!(v.app.held, Held::Speaking, "not on with the old plan meanwhile");
    assert!(v.results().is_empty());
    let task = v.app.task.clone();
    assert!(!v.with(|s, w, _| s.steered(w, &task, "a change that was typed", true)));
    assert_eq!(v.app.held, Held::Speaking, "a typed one is not this one");
    assert!(v.with(|s, w, _| s.steered(w, &task, EMAIL, true)));
    assert_eq!((v.app.held, v.results()), (Held::No, vec!["started"]));
}

#[test]
fn a_spoken_change_the_app_does_not_send_is_told_not_taken() {
    let mut v = Voice::running();
    v.app.takes = None;
    v.speak(EMAIL);
    v.says([old_text("steer", EMAIL), done()]);
    v.wait(3.1);
    let intents = v.intents();
    assert_eq!(
        (intents[0].0, intents[0].2, intents[0].3),
        ("steer", false, STEER_NOT_TAKEN)
    );
    assert_eq!(intents[1].0, "pause");
    assert_eq!(v.app.held, Held::Voice);
    assert!(v.results().iter().any(|r| r.starts_with("not done")));
}
