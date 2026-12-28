//! `test_voice_overlap.py`: a short acknowledgement over the app's voice keeps it going and opens no turn; anything else
//! cuts it. The driver's side of `test_voice_interrupt.py` is the engine's.

use super::*;

/// A reply is being played, long enough to speak over.
fn playing(running: bool) -> Voice {
    let mut v = if running { Voice::running() } else { Voice::on() };
    v.speak("说一下今天的安排");
    v.says([reply(1.0)]);
    v
}

fn cuts(v: &Voice) -> usize {
    v.kinds().iter().filter(|k| **k == "voice_cut").count()
}

/// Says it over the reply: these words so far, those at the end.
fn over(v: &mut Voice, partial: &str, last: &str, seconds: f64) {
    v.ear.words = partial.into();
    v.ear.last = Some(last.into());
    v.begin();
    v.go_on(seconds);
}

fn loudest(pcm: &[u8]) -> i16 {
    i16::from_le_bytes([pcm[0], pcm[1]])
}

#[test]
fn acknowledgement_keeps_audio_only_and_never_opens_a_new_turn() {
    for words in ["嗯嗯", "好的", "哦，好的。", "Mm-hmm.", "uh huh"] {
        let mut v = playing(false);
        let (sent, before) = (v.sent.len(), cuts(&v));
        over(&mut v, "", words, 0.2);
        v.says([reply(0.02)]);
        assert!(
            loudest(v.audio().last().unwrap()) < 1000,
            "softer while the person speaks"
        );
        v.end();
        v.says([reply(0.02), old_text("start_task", "Open the calculator")]);
        assert_eq!(loudest(v.audio().last().unwrap()), 1000);
        assert_eq!(cuts(&v), before, "{words}");
        // The late call is refused, and nothing of the acknowledgement was sent.
        let told: Vec<_> = v.sent[sent..].iter().collect();
        assert!(
            told.iter().all(|s| matches!(s, Send::ToolResult { .. })),
            "{words} {}",
            told.len()
        );
        assert!(v.requests().is_empty() && v.s.turn.is_none());
    }
}

#[test]
fn uncertain_speech_or_a_correction_still_cuts_the_old_reply() {
    for (words, seconds) in [
        ("嗯，停一下", 0.2),
        ("no, wait", 0.2),
        ("", 0.2),
        ("嗯，换成上个月的记录", 0.8),
    ] {
        let mut v = playing(true);
        let (before, played) = (cuts(&v), v.audio().len());
        over(&mut v, "嗯", words, seconds);
        v.end();
        assert_ne!(v.app.held, Held::No, "{words}");
        assert_eq!(cuts(&v), before + 1, "{words}");
        v.says([reply(0.1)]);
        assert_eq!(v.audio().len(), played, "nothing of the old reply follows");
    }
}

#[test]
fn old_speech_cannot_cancel_a_task_during_or_after_an_ack() {
    for ended in [false, true] {
        let mut v = playing(true);
        over(&mut v, "嗯嗯", "嗯嗯", 0.2);
        if ended {
            v.end();
        }
        v.says([old("stop")]);
        assert!(v.app.running);
        assert_eq!(v.app.held == Held::No, ended);
        assert!(v.intents().is_empty());
    }
}

#[test]
fn a_backchannel_over_an_answer_leaves_a_running_task_running() {
    for (words, held) in [
        ("嗯嗯", false),
        ("好的", false),
        ("Mm-hmm.", false),
        ("我知道了", false),
        ("停", true),
    ] {
        let mut v = playing(true);
        over(&mut v, "", words, 0.2);
        v.end();
        assert_eq!(v.app.held != Held::No, held, "{words}");
    }
}

#[test]
fn a_backchannel_over_an_answer_owes_the_pause_of_the_sentence_before_it() {
    // Nothing was said back to the change yet: "嗯" over the reply to an older one cannot let it go.
    let mut v = Voice::running();
    v.speak("说一下今天的安排");
    v.says([reply(3.0), done()]);
    v.app.resume();
    v.utter("改成发给李四然后保存");
    v.now += 0.1;
    over(&mut v, "", "嗯嗯", 0.2);
    v.end();
    assert_ne!(v.app.held, Held::No);
}

#[test]
fn an_empty_partial_cannot_keep_playing_indefinitely() {
    let mut v = playing(true);
    let before = cuts(&v);
    over(&mut v, "", "停", 0.9);
    assert_eq!(cuts(&v), before + 1);
}

#[test]
fn a_silent_reply_is_not_spoken_over() {
    let mut v = Voice::on();
    v.speak("说一下今天的安排");
    v.says([LiveEvent::Audio(vec![0; 960])]);
    v.now += 0.1;
    let before = cuts(&v);
    over(&mut v, "", "嗯嗯", 0.2);
    assert_eq!(cuts(&v), before + 1);
}
