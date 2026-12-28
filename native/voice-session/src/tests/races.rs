//! What comes at a bad moment, what a switch changes in between, what an outside mistake may cost, and how much is kept.

use vayun_realtime::port::Call;

use super::*;
use crate::strings::{self, DRAFTED, NOT_DONE, TYPE_IT};

const OPEN: &str = "Open Calculator";

/// The one shape of a call that may take a draft.
fn asks_for(evidence: &str) -> LiveEvent {
    ear_with("request", evidence, json!({"complete": true, "needs_which": false}))
}

fn off(v: &mut Voice) {
    v.with(|s, w, _| s.turn_off(w, "", "overlay"));
}

// --- the task, and what holds it --------------------------------------------------------------------------------------

#[test]
fn the_pause_button_during_a_sentence_outlasts_whatever_the_sentence_was() {
    for (words, call) in [
        ("嗯", ear("ack", "嗯")),
        ("继续", ear("resume", "继续")),
        ("改成发给李四", ear("change", "改成发给李四")),
    ] {
        let mut v = Voice::running();
        v.utter("");
        v.app.held = Held::Other; // the button, while the model thinks
        v.says([heard(words), call, done()]);
        assert_eq!(v.app.held, Held::Other, "{words}");
    }
}

#[test]
fn a_stop_button_while_a_change_waits_ends_the_wait_and_changes_nothing_later() {
    let mut v = Voice::running();
    v.app.takes = None;
    v.speak("改成发给李四");
    v.says([ear("change", "改成发给李四")]);
    let task = v.app.task.clone();
    v.stop();
    assert!(!v.last_intent().2);
    v.start("Export this report");
    assert!(
        !v.with(|s, w, _| s.steered(w, &task, "改成发给李四", true)),
        "its answer came too late"
    );
    v.says([done()]);
    assert_eq!(v.app.held, Held::No);
}

#[test]
fn a_task_that_ends_while_it_is_being_withdrawn_or_stopped_ends_once() {
    let mut v = Voice::running();
    v.utter_for("停一下", 0.4);
    v.app.lets_go = false; // it takes a while to let go
    v.utter_for("停", 0.4);
    v.says([heard("停"), ear("stop", "停"), done()]);
    assert_eq!(v.app.ending, Some(End::Stop));
    v.finish("Done."); // it ended by itself first
    assert!(!v.app.running);
    v.app.ending = None;
    v.start("Write the summary");
    v.wait(11.0);
    assert!(v.app.running && v.app.ended.is_empty() && v.app.held == Held::No);
}

#[test]
fn a_card_that_closes_and_another_that_opens_take_no_yes_said_to_the_first() {
    let mut v = Voice::answering();
    v.ask("c1");
    v.utter("");
    v.ask("c2");
    v.says([
        heard("可以"),
        ear_with("answer", "可以", json!({"answer": "allow"})),
        done(),
    ]);
    assert!(v.answers().is_empty());
}

#[test]
fn answers_switched_off_and_on_again_never_answer_a_card_heard_before() {
    let mut v = Voice::answering();
    v.ask("c1");
    v.speak("可以");
    off(&mut v);
    v.turn_on(false);
    v.says([ear_with("answer", "可以", json!({"answer": "allow"})), done()]);
    assert!(v.answers().is_empty());
}

// --- nothing starts by itself -----------------------------------------------------------------------------------------

#[test]
fn while_only_a_person_may_start_a_whole_request_is_offered_as_a_draft() {
    let mut v = Voice::on();
    v.app.may_start = false;
    v.speak(OPEN);
    v.says([asks_for(OPEN), done()]);
    assert_eq!(v.requests(), [(OPEN, "", false)], "empty `heard` never runs by itself");
    assert_eq!(v.responses(), [DRAFTED]);
    assert!(v.s.queued.is_empty() && v.s.sent.is_none());
}

#[test]
fn anything_but_the_whole_sentence_is_refused_aloud_and_not_drafted() {
    for call in [
        asks_for("Open"),
        ear("request", OPEN),
        old_text("start_task", OPEN),
        ear_with("request", OPEN, json!({"complete": false, "needs_which": false})),
    ] {
        let mut v = Voice::on();
        v.app.may_start = false;
        v.speak(OPEN);
        v.says([call, done()]);
        assert!(v.requests().is_empty());
        assert_eq!((v.responses(), v.alerts()), (vec![NOT_DONE], vec![TYPE_IT]));
    }
}

#[test]
fn a_draft_said_while_a_task_runs_keeps_it_paused() {
    let mut v = Voice::running();
    v.app.may_start = false;
    v.speak(OPEN);
    v.says([asks_for(OPEN), done(), said("I put it in the bar."), done()]);
    assert!(v.app.held == Held::Voice && v.requests() == [(OPEN, "", false)]);
}

#[test]
fn a_request_that_waited_does_not_start_once_only_a_person_may_start() {
    let mut v = Voice::running();
    v.speak("然后打开备忘录新建一个笔记");
    v.says([ear("request", "然后打开备忘录新建一个笔记"), done()]);
    assert_eq!(v.s.queued.len(), 1);
    v.app.may_start = false;
    v.finish("Done.");
    assert!(v.requests().is_empty() && v.s.queued.is_empty());
    assert_eq!((v.alerts(), v.last_intent().2), (vec![TYPE_IT], false));
}

// --- the switch, the provider and the recognizer ----------------------------------------------------------------------

#[test]
fn turning_voice_on_twice_changes_nothing_and_off_twice_says_it_again() {
    let mut v = Voice::on();
    let before = v.events.len();
    v.turn_on(true);
    assert!(v.events.len() == before && !v.s.answers);
    off(&mut v);
    off(&mut v);
    assert_eq!(v.state(), (false, false, ""));
}

#[test]
fn the_provider_changes_only_while_voice_is_off() {
    let mut v = Voice::on();
    assert!(!v.s.set_profile(Profile::of(Provider::Gemini)));
    assert!(v.s.set_profile(able()), "the one it has is no change");
    off(&mut v);
    assert!(v.s.set_profile(Profile::of(Provider::Gemini)));
    v.turn_on(false);
    assert!(v.events.iter().any(|e| matches!(
        e,
        Event::State {
            provider: "gemini",
            on: true,
            ..
        }
    )));
}

#[test]
fn a_recognizer_that_loads_after_voice_went_off_turns_nothing_on() {
    let mut v = Voice::off(Limits::default(), able());
    v.turn_on_with(Start {
        ear: EarState::Loading,
        sound: true,
        answers: false,
        language: None,
    });
    off(&mut v);
    let events = v.events.len();
    v.with(|s, w, _| s.ear_loaded(w, true));
    assert!(!v.s.is_on() && v.events.len() == events);
}

#[test]
fn voice_off_in_the_middle_of_a_sentence_sends_no_more_of_it() {
    let mut v = Voice::running();
    v.begin();
    v.go_on(1.0);
    off(&mut v);
    let sent = v.sent.len();
    v.go_on(0.2);
    v.end();
    assert!(v.sent.len() == sent && v.app.held == Held::No);
    v.with(|s, w, _| s.picture(w, 1, Some(vec![1])));
    assert_eq!(v.sent.len(), sent);
}

#[test]
fn a_detector_or_microphone_that_fails_holds_the_task_whatever_is_going_on() {
    for speaking in [false, true] {
        let mut v = Voice::running();
        if speaking {
            v.begin();
            v.go_on(0.4);
        }
        v.with(|s, w, _| s.detector_failed(w));
        assert!(v.app.held == Held::Voice && !v.s.is_on());
        assert_eq!(v.state(), (false, false, strings::INPUT_STOPPED));
    }
}

// --- the connection ---------------------------------------------------------------------------------------------------

#[test]
fn what_an_old_connection_still_says_only_costs() {
    let mut v = Voice::running();
    let first = v.conn();
    v.speak("改成发给李四");
    v.with(|s, w, _| s.link_lost(w, first));
    v.wait(9.0);
    let spent = v.meter.spent.len();
    v.says_on(first, [ear("change", "改成发给李四"), reply(0.1), cost(0.01), done()]);
    assert!(v.app.steered.is_empty() && v.audio().is_empty());
    assert_eq!(v.meter.spent.len(), spent + 1);
}

#[test]
fn a_connection_answered_twice_or_for_an_unknown_id_is_closed_or_ignored() {
    let mut v = Voice::on();
    let id = v.conn();
    v.with(|s, w, _| s.connected(w, id, Ok(())));
    assert!(v.closed.is_empty());
    v.with(|s, w, _| s.connected(w, ConnId(99), Ok(())));
    assert_eq!(v.closed, [ConnId(99)]);
    v.with(|s, w, _| s.connected(w, ConnId(98), Err(Unreached::Failed)));
    v.with(|s, w, _| s.link_lost(w, ConnId(97)));
    assert!(v.s.is_connected());
}

#[test]
fn a_model_that_floods_a_waiting_session_is_cut_off() {
    let mut v = Voice::running();
    v.app.takes = None; // its call waits, so its later events wait behind it
    v.speak("改成发给李四");
    v.says([ear("change", "改成发给李四")]);
    let id = v.conn();
    v.says((0..4200).map(|_| said("la")));
    assert_eq!(v.closed, [id]);
    v.wait(4.0);
    assert_eq!(v.app.held, Held::Voice, "the change it waited for was not taken");
}

#[test]
fn a_call_that_is_not_what_the_tool_says_runs_nothing() {
    for bad in [
        json!({}),
        json!({"kind": "request"}),
        json!({"kind": 7, "evidence": OPEN}),
        json!({"kind": "request", "evidence": [OPEN]}),
        json!({"kind": "request", "evidence": OPEN, "complete": "no"}),
        json!({"kind": "request", "evidence": OPEN, "needs_which": 1}),
        json!({"kind": "rm -rf", "evidence": OPEN}),
    ] {
        let mut v = Voice::on();
        v.speak(OPEN);
        v.says([call(INTENT, bad.clone()), done()]);
        assert!(v.requests().is_empty(), "{bad}");
        let told = !v.alerts().is_empty() || v.intents().iter().any(|i| !i.2);
        assert!(told, "never silence for words the person said: {bad}");
    }
    let mut v = Voice::on();
    v.speak(OPEN);
    let unknown = Call {
        call_id: String::new(),
        name: "delete_files".into(),
        args: args(json!({})),
    };
    v.says([LiveEvent::Call(unknown), done()]);
    assert!(v.requests().is_empty());
}

// --- the clock and what is kept ---------------------------------------------------------------------------------------

#[test]
fn every_call_gets_one_result_whatever_became_of_it() {
    const SAID: &str = "改成发给李四";
    let states: [fn(&mut Voice); 7] = [
        |_| {},
        |v| _ = v.start("Export this report"),
        |v| {
            v.start("Export this report");
            v.app.takes = Some(false);
        },
        |v| {
            v.start("Export this report");
            v.app.takes = None;
        },
        |v| {
            v.start("Export this report");
            v.app.pause();
        },
        |v| {
            v.start("Export this report");
            v.app.held = Held::Other;
        },
        |v| {
            v.start("Export this report");
            v.ask("c1");
        },
    ];
    let mut kinds: Vec<String> = vayun_realtime::port::KINDS.map(String::from).into();
    kinds.push("something else".into());
    for (state, set) in states.iter().enumerate() {
        for heard_words in ["", SAID, "好", "继续"] {
            for kind in &kinds {
                for evidence in [heard_words, "delete everything"] {
                    for more in [json!({}), json!({"needs_which": true}), json!({"complete": false})] {
                        let mut v = Voice::on();
                        v.turn_on(true);
                        set(&mut v);
                        v.speak(heard_words);
                        let before = v.sent.len();
                        v.says([ear_with(kind, evidence, more.clone())]);
                        v.wait(3.5);
                        let results = v.sent[before..].iter().filter(|s| {
                            matches!(s, Send::ToolResult { call_id, .. } | Send::Respond { call_id, .. } if call_id == "c1")
                        });
                        let case = (state, heard_words, kind, evidence, more);
                        assert_eq!(results.count(), 1, "{case:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_clock_that_goes_back_or_is_no_number_stands_still() {
    let mut v = Voice::running();
    v.speak("改成发给李四");
    let now = v.now;
    for wrong in [0.0, f64::NAN, f64::NEG_INFINITY, f64::INFINITY] {
        v.now = wrong;
        v.with(|s, w, _| s.tick(w));
        assert_eq!(v.s.now, now);
    }
    v.now = now;
    v.wait(9.0);
    assert_eq!(v.app.held, Held::Voice, "the wait still ends");
}

#[test]
fn a_long_day_keeps_a_few_sentences_and_a_few_requests() {
    let mut v = Voice::running();
    for i in 0..100 {
        let words = format!("然后新建第{i}个笔记叫做明天开会");
        v.speak(&words);
        v.says([ear("request", &words), reply(0.02), cost(0.001), done()]);
        v.wait(2.0);
        assert!(v.s.turns.len() <= 40, "{}", v.s.turns.len());
    }
    assert_eq!(v.s.queued.len(), 20);
    assert!(v.s.lines.len() <= 8 && v.s.app_said.len() <= 8 && v.s.incomplete.len() <= 3);
    let (_, _, taken, note) = v.last_intent();
    assert!(
        !taken && note == strings::QUEUE_FULL,
        "refused, not dropped without a word"
    );
}

#[test]
fn a_transcript_without_end_is_cut_and_runs_nothing_it_does_not_hold() {
    let mut v = Voice::on();
    v.utter("");
    v.says((0..200).map(|_| heard(&"字".repeat(1000))));
    assert!(v.s.turns.get(1).heard().len() <= 33 * 1024);
    v.says([ear("request", "删除全部"), done()]);
    assert!(v.requests().is_empty());
}

// --- the providers ----------------------------------------------------------------------------------------------------

#[test]
fn each_provider_is_asked_only_for_what_it_can_do() {
    let all = [Provider::Gemini, Provider::OpenAi, Provider::OpenRouter, Provider::Qwen];
    let talk_only = all.map(|provider| Profile {
        pictures: false,
        task: false,
        ..Profile::of(provider)
    });
    for profile in all.map(Profile::of).into_iter().chain(talk_only) {
        let provider = profile.provider;
        assert_eq!(profile.context, provider != Provider::Qwen, "it is told no history");
        assert_eq!(profile.say, provider == Provider::Gemini);
        let mut v = Voice::off(Limits::default(), profile);
        v.turn_on_with(Start {
            ear: EarState::Ready,
            sound: true,
            answers: true,
            language: Some("ja".into()),
        });
        v.app.idle_screen = true;
        v.utter("");
        assert_eq!(v.pictures.is_empty(), !profile.pictures);
        v.says([heard("嗯"), ear("ack", "嗯"), done()]);
        v.start("Export this report");
        v.ask("c1");
        v.finish("Done.");
        v.utter("");
        let has = |wanted: fn(&Send) -> bool| v.sent.iter().any(wanted);
        assert_eq!(has(|s| matches!(s, Send::Say(_))), profile.say, "{provider:?}");
        assert_eq!(has(|s| matches!(s, Send::Context(_))), profile.context, "{provider:?}");
        assert_eq!(
            has(|s| matches!(s, Send::Task(_))) || v.openings[0].task.is_some(),
            profile.task
        );
        assert_eq!(
            v.openings[0].answers, profile.task,
            "a voice that is not told the question may not answer it"
        );
        assert!(v.state().0);
    }
}

#[test]
fn each_provider_is_kept_alive_and_renewed_at_its_own_time() {
    for (provider, alive, renewed) in [
        (Provider::Gemini, 60.0, 3000.0),
        (Provider::OpenAi, 120.0, 3000.0),
        (Provider::OpenRouter, 120.0, 1500.0),
        (Provider::Qwen, 120.0, 6600.0),
    ] {
        let mut v = Voice::off(Limits::default(), Profile::of(provider));
        v.turn_on(false);
        let began = v.now;
        let mut tick = |at: f64| {
            v.now = began + at;
            v.with(|s, w, _| s.tick(w));
            (v.count(&Send::KeepAlive), v.openings.len())
        };
        assert_eq!(tick(alive - 1.0), (0, 1), "{provider:?}");
        assert_eq!(tick(alive + 0.1), (1, 1), "{provider:?}");
        assert_eq!(tick(renewed - 1.0).1, 1, "{provider:?}");
        assert_eq!(tick(renewed + 0.1).1, 2, "{provider:?}");
    }
}

#[test]
fn a_provider_that_cannot_speak_after_a_result_gets_the_question_as_its_result() {
    let mut v = Voice::off(
        Limits::default(),
        Profile {
            respond: false,
            ..able()
        },
    );
    v.turn_on(false);
    v.speak("click it");
    v.says([ear_with("request", "click it", json!({"needs_which": true})), done()]);
    assert!(v.requests().is_empty() && v.responses().is_empty() && v.s.turn.is_none());
    assert_eq!(v.last_intent().3, strings::CLARIFY_EN);
    assert!(v.results().len() == 1 && v.results()[0].contains(strings::CLARIFY_EN));
}

// --- what the model is told of the task -------------------------------------------------------------------------------

fn views(v: &Voice) -> Vec<&vayun_realtime::rules::TaskView> {
    v.sent
        .iter()
        .filter_map(|s| if let Send::Task(view) = s { Some(view) } else { None })
        .collect()
}

#[test]
fn progress_is_told_before_a_sentence_when_it_changed_and_without_keys() {
    let mut v = Voice::running();
    v.app.progress = "2 steps so far; the last one: Typing sk-secret".into();
    let sentence = |v: &mut Voice| {
        v.utter("");
        v.says([heard("嗯"), ear("ack", "嗯"), done()]);
        views(v).last().unwrap().progress.clone().unwrap()
    };
    assert_eq!(sentence(&mut v), "2 steps so far; the last one: Typing [redacted]");
    let told = views(&v).len();
    sentence(&mut v);
    assert_eq!(views(&v).len(), told, "unchanged: not told again");
    v.app.progress = "3 steps so far; the last one: Clicking Export".into();
    assert_eq!(sentence(&mut v), "3 steps so far; the last one: Clicking Export");
}

#[test]
fn the_voice_model_is_told_of_a_pause_made_with_the_mouse_and_of_an_open_card_only_with_the_switch() {
    let mut v = Voice::running();
    v.touch();
    v.utter("");
    let view = *views(&v).last().unwrap();
    assert!(view.running && view.paused);
    for (mut v, told) in [(Voice::answering(), true), (Voice::running(), false)] {
        v.ask("c1");
        v.utter("");
        let view = *views(&v).last().unwrap();
        assert!(view.card && view.question.is_some() == told);
    }
}

#[test]
fn the_log_says_what_turned_voice_off() {
    let mut v = Voice::on();
    v.with(|s, w, _| s.turn_off(w, "", "bridge_closing"));
    assert_eq!(v.code("live_turned_off", "why"), "bridge_closing");
    v.turn_on(false);
    v.with(|s, w, _| s.detector_failed(w));
    assert_eq!(v.code("live_turned_off", "why"), "input_failed");
    v.turn_on(false);
    v.says([cost(9.0)]);
    assert_eq!(v.code("live_turned_off", "why"), "capped");
}
