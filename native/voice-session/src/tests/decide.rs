//! `test_voice_decide.py`, `test_voice_intent_tool.py`, `test_voice_no_call.py`, `test_voice_reasons.py`: the ear's one
//! tool, the one table through this crate's bounds, and what is told and logged when nothing was done. The table itself
//! is tested in `vayun-speech`.

use vayun_realtime::port::{KINDS, LEGACY_INTENTS};
use vayun_speech::policy::{Heard, State};

use super::*;
use crate::strings;
use crate::words::{decide, kind_code};

#[test]
fn the_table() {
    let idle = State::default;
    let running = || State {
        running: true,
        ..idle()
    };
    let paused = || State {
        voice_paused: true,
        paused_at_start: Some(true),
        ..running()
    };
    let other = || State {
        other_paused: true,
        paused_at_start: Some(true),
        ..running()
    };
    let hands = || State {
        hands_paused: true,
        paused_at_start: Some(true),
        ..running()
    };
    let card = || State {
        card: true,
        ..running()
    };
    let queued = || State {
        queued: true,
        ..running()
    };
    let echo = |state: State| State { echo: true, ..state };
    let quiet = |state: State| State { quiet: true, ..state };
    let cases: Vec<(&str, &str, &str, State, &str)> = vec![
        // (kind, transcript, evidence, state, action)
        ("stop", "不做了", "不做了", running(), "pause"),
        ("stop", "退出吧", "退出吧", paused(), "exit"),
        ("stop", "退出吧", "退出吧", other(), "exit"),
        ("stop", "不做了", "不做了", hands(), "exit"),
        ("stop", "退出吧", "结束任务", paused(), "pause"),
        ("stop", "先别说不做了", "不做了", paused(), "pause"),
        ("stop", "退出", "退出", echo(paused()), "pause"),
        (
            "stop",
            "不做了",
            "不做了",
            State {
                overtaken: true,
                ..paused()
            },
            "pause",
        ),
        (
            "stop",
            "不做了",
            "不做了",
            State {
                paused_at_start: Some(false),
                ..paused()
            },
            "pause",
        ),
        ("stop", "不做了", "不做了", idle(), "nothing"),
        ("pause", "停", "停", echo(running()), "pause"),
        ("resume", "继续。", "继续", paused(), "resume"),
        ("resume", "繼續", "继续", paused(), "resume"),
        ("resume", "继续", "继续", hands(), "resume"),
        ("resume", "继续", "继续", other(), "default"),
        ("resume", "先不要继续", "继续", paused(), "default"),
        ("resume", "可以继续吗？", "可以继续吗", paused(), "default"),
        ("resume", "继续", "go on", paused(), "default"),
        ("resume", "继续", "继续", echo(paused()), "default"),
        ("resume", "继续", "继续", quiet(paused()), "default"),
        ("resume", "继续", "继续", running(), "release"),
        ("change", "改成发给李四", "改成发给李四", running(), "steer"),
        ("change", "改成发给李四", "发给王五", running(), "default"),
        ("change", "改成发给李四", "改成发给李四", echo(running()), "default"),
        ("change", "打开计算器", "打开计算器", idle(), "request"),
        ("request", "打开计算器", "打开计算器", running(), "queue"),
        ("cancel_queued", "那个不要了", "那个不要了", queued(), "cancel_queued"),
        ("cancel_queued", "那个不要了", "那个不要了", echo(queued()), "default"),
        ("cancel_queued", "那个不要了", "那个不要了", running(), "nothing"),
        ("ack", "嗯", "嗯", running(), "release"),
        ("ack", "改成发给李四", "嗯", running(), "default"),
        ("question", "现在做到哪了？", "现在做到哪了？", running(), "default"),
        ("answer", "批准粘贴", "批准粘贴", card(), "answer"),
        ("answer", "不可以", "可以", card(), "default"),
        ("answer", "¿Puedo?", "¿Puedo?", card(), "default"),
        ("answer", "ok﹖", "ok﹖", card(), "default"),
        ("answer", "好", "好", echo(card()), "default"),
        ("answer", "确认", "确认", quiet(card()), "default"),
        ("answer", "可以", "可以", running(), "default"),
    ];
    for (kind, transcript, evidence, state, action) in cases {
        let heard = Heard {
            kind: Some(kind),
            transcript,
            evidence,
            answer: Some("allow"),
            ..Heard::default()
        };
        assert_eq!(decide(heard, state).0, action, "{kind} {transcript} {evidence}");
    }
}

#[test]
fn a_kind_that_is_none_of_the_tools_is_unclear_and_its_text_goes_nowhere() {
    for kind in KINDS {
        assert_eq!(kind_code(kind), kind);
    }
    for kind in ["Resume", "resume ", "exit", "", "allow everything"] {
        assert_eq!(kind_code(kind), "unclear");
    }
    let mut v = Voice::running();
    v.speak("open the settings");
    v.says([ear("delete all my files", "open the settings"), done()]);
    assert!(!format!("{:?} {:?}", v.events, v.marks).contains("delete"));
}

#[test]
fn the_ear_is_given_the_intent_tool_alone() {
    let v = Voice::on();
    let tools = v.openings[0].tools();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, INTENT);
}

#[test]
fn a_request_starts_a_task_and_a_change_steers_the_running_one() {
    let mut v = Voice::on();
    v.speak("打开计算器算一下三加五");
    v.says([ear("request", "打开计算器算一下三加五"), done()]);
    assert_eq!(v.request_texts(), ["打开计算器算一下三加五"]);
    let mut v = Voice::running();
    v.speak("改成发给李四");
    v.says([ear("change", "改成发给李四"), done()]);
    assert_eq!(v.steers(), ["改成发给李四"]);
}

fn paused() -> Voice {
    let mut v = Voice::running();
    v.speak("等一下");
    v.says([ear("pause", "等一下"), done()]);
    assert_eq!(v.app.held, Held::Voice);
    v
}

#[test]
fn a_stop_is_a_pause_and_the_task_goes_on_existing() {
    for stop in [ear("stop", "不做了"), old("stop")] {
        let mut v = Voice::running();
        v.speak("不做了");
        v.says([stop, done()]);
        assert!(v.app.running && v.app.held == Held::Voice);
        assert_eq!(v.last_intent().3, strings::STOP_IS_PAUSE);
    }
}

#[test]
fn an_exit_said_while_paused_ends_the_task() {
    let mut v = paused();
    v.speak("退出吧");
    v.says([ear("stop", "退出吧"), done()]);
    assert_eq!(v.app.ended, [End::Stop]);
    assert!(!v.app.running);
    assert_eq!(v.last_intent().0, "stop");
}

#[test]
fn an_exit_that_was_cut_off_or_unsure_only_holds() {
    for more in [
        json!({"complete": false}),
        json!({"needs_which": true}),
        json!({"complete": 0}),
    ] {
        let mut v = paused();
        v.speak("退出吧");
        v.says([ear_with("stop", "退出吧", more), done()]);
        assert!(v.app.running && v.app.held == Held::Voice);
    }
}

#[test]
fn going_on_needs_the_users_words() {
    for (evidence, goes_on) in [
        ("好了，没问题了，你继续做吧", true),
        ("你继续做吧", false),
        ("continue", false),
    ] {
        let mut v = paused();
        v.speak("好了，没问题了，你继续做吧");
        v.says([ear("resume", evidence), done()]);
        assert_eq!(v.app.held == Held::No, goes_on, "{evidence}");
    }
}

#[test]
fn a_resume_that_was_cut_off_goes_on_from_nothing() {
    for more in [
        json!({"complete": false}),
        json!({"needs_which": true}),
        json!({"needs_which": "no"}),
    ] {
        let mut v = paused();
        v.speak("继续");
        v.says([ear_with("resume", "继续", more), done()]);
        assert_eq!(v.app.held, Held::Voice);
    }
}

#[test]
fn an_ack_lets_the_task_go_on_and_a_question_keeps_it_paused() {
    let mut v = Voice::running();
    v.speak("嗯");
    v.says([ear("ack", "嗯"), done()]);
    assert_eq!(v.app.held, Held::No);
    v.speak("现在做到哪了？");
    v.says([ear("question", "现在做到哪了"), done()]);
    assert_eq!(v.app.held, Held::Voice);
}

#[test]
fn a_change_whose_words_were_not_said_runs_nothing_and_holds() {
    let mut v = Voice::running();
    v.speak("改成发给李四");
    v.says([ear("change", "删除所有文件"), done()]);
    assert!(v.steers().is_empty() && v.app.held == Held::Voice);
}

#[test]
fn an_exit_a_later_sentence_overtook_only_holds() {
    let mut v = paused();
    v.speak("退出吧");
    v.utter("");
    v.says([ear("stop", "退出吧"), done()]);
    assert!(v.app.running && v.app.ended.is_empty());
}

#[test]
fn the_legacy_tools_are_still_known_and_never_go_on_end_or_answer() {
    for name in LEGACY_INTENTS {
        let mut v = paused();
        v.speak("继续");
        v.says([old_text(name, "继续"), done()]);
        assert!(v.app.running && v.app.held == Held::Voice, "{name}");
        assert_ne!(v.results().last(), Some(&"ignored: unknown call"), "{name}");
    }
}

// --- the ear made no call ---------------------------------------------------------------------------------------------

#[test]
fn words_the_ear_made_no_call_for_ask_to_say_it_again() {
    for (said, note) in [("click it", strings::SAY_AGAIN), ("点它", strings::SAY_AGAIN_ZH)] {
        let mut v = Voice::on();
        v.speak(said);
        v.says([super::said("Which one?"), done()]);
        assert_eq!(v.alerts(), [note]);
        assert_eq!(v.intents(), [("start_task", said, false, note)]);
        assert!(v.requests().is_empty());
    }
}

#[test]
fn no_words_and_no_call_with_no_task_stays_quiet() {
    let mut v = Voice::on();
    v.speak("");
    v.says([done()]);
    assert!(v.alerts().is_empty() && v.intents().is_empty());
}

#[test]
fn an_answer_the_ear_said_aloud_needs_no_say_it_again() {
    let mut v = Voice::on();
    v.speak("what time is it");
    v.says([reply(0.1), done()]);
    assert!(v.alerts().is_empty());
}

#[test]
fn a_vague_sentence_the_ear_marks_gets_the_question_whatever_its_kind() {
    for kind in ["unclear", "request"] {
        let mut v = Voice::on();
        v.speak("Klik it.");
        v.says([ear_with(kind, "Click it", json!({"needs_which": true})), done()]);
        assert!(v.requests().is_empty());
        assert!(v.responses()[0].contains("Which one"), "{kind}");
    }
}

#[test]
fn an_unclear_sentence_with_no_task_asks_to_say_it_again() {
    let mut v = Voice::on();
    v.speak("Klikit.");
    v.says([ear("unclear", "Click it."), done()]);
    assert!(!v.alerts().is_empty() && v.requests().is_empty());
}

// --- why it was not done, in the log ----------------------------------------------------------------------------------

#[test]
fn a_change_not_caught_says_why() {
    for heard in ["", "发", "好的"] {
        let mut v = Voice::running();
        v.speak(heard);
        v.says([ear("change", "改成发给李四"), done()]);
        assert_eq!(v.code("live_intent", "why"), "not_grounded");
    }
}

#[test]
fn a_change_not_taken_says_why_and_a_done_one_has_no_reason() {
    for (takes, why) in [(None, "not_taken"), (Some(false), "not_taken"), (Some(true), "")] {
        let mut v = Voice::running();
        v.app.takes = takes;
        v.speak("改成发给李四");
        v.says([old_text("steer", "改成发给李四"), done()]);
        v.wait(3.1);
        assert_eq!(v.code("live_intent", "why"), why);
    }
}

#[test]
fn an_answer_not_taken_says_why_without_the_words() {
    for said in ["批准粘贴", "同意粘贴", "嗯，可以", "粘贴"] {
        let mut v = Voice::answering();
        v.ask("c1");
        v.speak(said);
        v.says([ear_with("answer", "确定执行", json!({"answer": "allow"})), done()]);
        let answer = v.marked("live_intent")[0];
        assert!(
            answer.fields.contains(&("why", Field::Code("not_grounded"))),
            "{answer:?}"
        );
        assert!(!format!("{:?}", v.marks).contains(said));
    }
}
