//! A task that voice begins on the first words of a sentence. A port of what
//! test_early_start.py says about the host, with one stricter rule: nothing at
//! all happens before the whole sentence is here.
use super::*;

const FIRST: &str = "Draft a";
const WHOLE: &str = "Draft a letter to Ada";

thread_local! {
    static WARMED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn warm(_: &mut Option<Desktop>, _: Door, _: Side) {
    WARMED.set(WARMED.get() + 1);
}

fn request(text: &str, mode: &str) -> Value {
    json!({"type":"start","task":"one","mode":mode,"text":text,"ui":["confirm_picture"]})
}

fn early(mode: &str) -> Value {
    let mut first = request(FIRST, mode);
    first["early"] = json!(true);
    first
}

fn change(text: &str) -> Value {
    json!({"type":"follow_up","task":"one","text":text,"steer":true,"ui":["confirm_picture"]})
}

/// A task that waits for the rest of its sentence.
fn said() -> (Check, Heard) {
    let mut check = Check::new(&["--local-visual"]);
    let heard = check.listen(true, true);
    check.send(early("act"));
    assert_eq!(kinds(&check.take()), ["thinking", "task_model"]);
    let Ok(TaskNote::Begun { task, request }) = heard.0.try_recv() else {
        panic!("the task announces itself")
    };
    assert_eq!((task.as_str(), request.as_str()), ("one", FIRST));
    assert!(
        !check.voice.open_gate(),
        "the words fit, and that is not the end of them"
    );
    assert!(check.wake().is_empty() && check.voice.hears() && check.voice.gated());
    (check, heard)
}

/// What the bar does with the whole sentence that voice gives it.
fn pass_on(check: &mut Check) -> Vec<Value> {
    assert!(check.voice.whole(WHOLE));
    assert!(check.wake().is_empty());
    check.send(change(WHOLE));
    check.take()
}

fn goal(check: &Check) -> &str {
    match &check.engine.task.as_ref().unwrap().route {
        Route::PlannerConsent(goal, _) => goal,
        _ => panic!("no question was asked"),
    }
}

#[track_caller]
fn taken_back(trace: &[Value]) {
    assert_eq!(kinds(trace), ["stopped"], "{trace:?}");
    assert_eq!(trace[0]["withdrawn"], true);
}

#[test]
fn nothing_is_asked_or_kept_ready_to_send_before_the_sentence_is_over() {
    let (mut check, heard) = said();
    // Neither a poll nor a command gets a question or a goal out of it.
    check.engine.settle_after_poll(true);
    check.engine.advance_gate(Instant::now() + Duration::from_secs(40));
    check.engine.settle_after_poll(false);
    check.send(json!({"type":"answer","task":"one","id":"native-1","allow":true}));
    check.send(json!({"type":"stop","task":"other"}));
    check.send(json!({"type":"finish","task":"one","summary":"done"}));
    assert!(check.take().is_empty() && heard.notes().is_empty());
    assert_eq!(goal(&check), "");
    assert!(!check.engine.watching_input(true), "a touch pauses nothing yet");

    assert!(!check.voice.whole(" "), "silence is no sentence");
    let (mut check, heard) = said();
    let trace = pass_on(&mut check);
    assert_eq!(kinds(&trace), ["steer", "confirm"]);
    assert_eq!(
        (&trace[0]["state"], &trace[0]["whole"]),
        (&json!("taken"), &json!(true))
    );
    assert_eq!(goal(&check), WHOLE);
    assert_eq!(heard.notes(), ["steered", "asked"], "and it begins once");
    assert!(check.engine.gate_timeout().is_none() && check.engine.watching_input(true));
    let id = question(&trace).clone();
    assert_eq!(check.answer(&id, false).last().unwrap()["type"], "stopped");
}

#[test]
fn the_first_question_is_the_one_of_the_same_words_typed() {
    for (args, mode) in [
        (&["--local-visual"][..], "act"),
        (&["--local-act"], "act"),
        (&["--local-preview"], "guide"),
        (&["--local-preview"], "dry"),
        (&["--local-dry"], "dry"),
    ] {
        let mut typed = Check::new(args);
        typed.send(request(WHOLE, mode));
        let mut typed = typed.take();
        let mut check = Check::new(args);
        let _heard = check.listen(false, false);
        check.send(early(mode));
        let mut trace = check.take();
        assert_eq!(kinds(&trace), ["thinking", "task_model"], "{args:?}");
        trace.extend(pass_on(&mut check));
        trace.retain(|event| event["type"] != "steer");
        for trace in [&mut typed, &mut trace] {
            trace.last_mut().unwrap()["id"].take();
        }
        assert_eq!(trace, typed, "{args:?} {mode}");
        assert_eq!(goal(&check), WHOLE);
    }
}

#[test]
fn it_is_taken_back_whenever_the_sentence_was_no_request_or_nobody_is_left_to_say_so() {
    type Act = fn(&mut Check);
    let ends: [(&str, Act); 6] = [
        ("no request", |check| assert!(check.voice.withdraw())),
        ("voice was turned off", |check| check.voice.let_go(true)),
        ("voice was lost", |check| check.voice.let_go(false)),
        ("another conversation", |check| drop(check.listen(false, false))),
        ("no end came", |check| {
            check.engine.advance_gate(Instant::now() + Duration::from_secs(42));
            check.engine.settle_after_poll(false);
        }),
        ("Private mode", |check| {
            check.send(json!({"type":"private_mode","on":true}))
        }),
    ];
    for (why, end) in ends {
        for paused in [false, true] {
            let (mut check, _heard) = said();
            if paused {
                check.send(json!({"type":"pause","task":"one"}));
                assert_eq!(kinds(&check.take()), ["paused"]);
            }
            end(&mut check);
            let trace = check.wake();
            taken_back(&trace);
            assert!(check.engine.task.is_none(), "{why}");
            check.send(change(WHOLE));
            assert_eq!(check.take()[0]["state"], "not_taken", "{why}: too late");
        }
    }
    let (mut check, _heard) = said();
    check.send(json!({"type":"input_settings","background":true}));
    taken_back(&check.wake());
}

#[test]
fn a_mode_chosen_during_the_sentence_is_for_the_next_task() {
    let (mut check, _heard) = said();
    check.send(json!({"type":"set_mode","mode":"guide"}));
    assert!(check.wake().is_empty());
    assert_eq!(kinds(&pass_on(&mut check)), ["steer", "confirm"]);
    assert_eq!(check.engine.task.as_ref().unwrap().mode, "act");
    // A request that goes on from another has its mode from the command before it.
    let mut check = Check::new(&["--local-preview"]);
    let _heard = check.listen(true, true);
    check.send(json!({"type":"set_mode","mode":"guide"}));
    check.send(
        json!({"type":"follow_up","task":"one","text":FIRST,"early":true,"ui":["confirm_picture"],
        "previous_request":"Earlier task","previous_summary":"One line"}),
    );
    check.take();
    check.send(json!({"type":"set_mode","mode":"dry"}));
    assert_eq!(kinds(&pass_on(&mut check)), ["steer", "confirm"]);
    assert_eq!(check.engine.task.as_ref().unwrap().mode, "guide");
}

#[test]
fn a_stop_is_the_persons_and_no_withdrawal() {
    for spoken in [false, true] {
        let (mut check, _heard) = said();
        if spoken {
            assert!(check.voice.stop());
        } else {
            check.send(json!({"type":"stop","task":"one"}));
        }
        let trace = check.wake();
        assert_eq!(kinds(&trace), ["stopped"]);
        assert!(trace[0].get("withdrawn").is_none());
        assert!(check.engine.task.is_none() && !check.voice.whole(WHOLE));
        // Nothing of it is left for the next one.
        check.send(json!({"type":"start","task":"two","mode":"act","text":"Draft B","ui":["confirm_picture"]}));
        assert_eq!(kinds(&check.take()), ["thinking", "task_model"]);
        assert!(check.voice.open_gate());
        assert_eq!(kinds(&check.wake()), ["confirm"]);
        assert_eq!(goal(&check), "Draft B");
    }
}

/// The bar shows the words that were heard as a stopped request, so the next one can go on from them.
#[test]
fn the_next_request_goes_on_from_the_words_that_a_stop_cut_off() {
    let follow = |request: &str, summary: &str| {
        json!({"type":"follow_up","task":"one","text":"And now?","ui":["confirm_picture"],
            "previous_request":request,"previous_summary":summary})
    };
    for (spoken, complete) in [(false, false), (true, false), (false, true)] {
        let mut check = Check::new(&["--local-preview"]);
        let _heard = check.listen(true, true);
        check.engine.seat.keep(
            &Vec::new(),
            "one",
            Vec::new(),
            crate::native_agent::conversation::Exchange::new("guide", "Earlier task", "One line", &[]),
        );
        check.send(json!({"type":"set_mode","mode":"guide"}));
        let mut first = follow("Earlier task", "One line");
        (first["text"], first["early"]) = (json!(FIRST), json!(true));
        check.send(first);
        assert_eq!(kinds(&check.take()), ["thinking", "task_model"]);
        if complete {
            // Paused, so the whole sentence is there and has not begun.
            check.send(json!({"type":"pause","task":"one"}));
            assert_eq!(kinds(&check.take()), ["paused"]);
            pass_on(&mut check);
        }
        if spoken {
            assert!(check.voice.stop());
        } else {
            check.send(json!({"type":"stop","task":"one"}));
        }
        assert_eq!(kinds(&check.wake()), ["stopped"]);
        let words = if complete { WHOLE } else { FIRST };
        check.send(json!({"type":"set_mode","mode":"guide"}));
        check.send(follow(words, "Stopped"));
        assert_eq!(kinds(&check.take()), ["thinking", "task_model"]);
        let turns = &check.engine.task.as_ref().unwrap().earlier.as_ref().unwrap().turns;
        assert_eq!(turns.len(), 2, "{spoken} {complete}: and what came before them");
    }
    // A sentence that was no request is no turn.
    let (mut check, _heard) = said();
    assert!(check.voice.withdraw());
    taken_back(&check.wake());
    check.send(json!({"type":"set_mode","mode":"act"}));
    check.send(follow(FIRST, "Stopped"));
    assert!(check.engine.task.as_ref().is_none_or(|task| task.earlier.is_none()));
}

#[test]
fn once_voice_said_the_whole_of_it_the_task_goes_on_without_voice() {
    for clean in [true, false] {
        let (mut check, _heard) = said();
        assert!(check.voice.whole(WHOLE));
        check.voice.let_go(clean);
        assert!(check.wake().is_empty(), "the bar has it");
        check.send(change(WHOLE));
        assert_eq!(kinds(&check.take()), ["steer", "confirm"]);
        assert_eq!(goal(&check), WHOLE);
    }
    // The bar never passed it on.
    let (mut check, _heard) = said();
    assert!(check.voice.whole(WHOLE) && !check.voice.whole("Something else"));
    assert!(check.engine.gate_timeout().unwrap() <= Duration::from_secs(3));
    check.engine.advance_gate(Instant::now() + Duration::from_secs(4));
    check.engine.settle_after_poll(false);
    taken_back(&check.wake());
}

#[test]
fn a_pause_during_the_sentence_keeps_its_words_and_a_resume_does_not_end_it() {
    for ends_paused in [false, true] {
        let (mut check, _heard) = said();
        for _ in 0..2 {
            check.send(json!({"type":"pause","task":"one"}));
            assert_eq!(kinds(&check.take()), ["paused"]);
            if !ends_paused {
                check.send(json!({"type":"resume","task":"one"}));
                assert_eq!(kinds(&check.take()), ["resumed"], "and no question");
                continue;
            }
            break;
        }
        let trace = pass_on(&mut check);
        if !ends_paused {
            assert_eq!(kinds(&trace), ["steer", "confirm"]);
        } else {
            assert_eq!(kinds(&trace), ["steer"], "whoever paused it lets it go on");
            check.send(json!({"type":"resume","task":"one"}));
            assert_eq!(kinds(&check.take()), ["resumed", "confirm"]);
        }
        assert_eq!(goal(&check), WHOLE);
        assert!(!check.engine.task.as_ref().unwrap().paused);
        // The pauses before are over: the next poll makes no new one of them.
        check.engine.settle_after_poll(false);
        assert!(check.take().is_empty());
    }
}

#[test]
fn a_hold_of_speaking_at_its_end_puts_the_question_off() {
    let (mut check, _heard) = said();
    assert!(check.voice.soft_hold());
    assert_eq!(kinds(&check.wake()), ["paused"]);
    let trace = pass_on(&mut check);
    assert_eq!(kinds(&trace), ["steer"]);
    assert!(check.voice.release_soft_hold());
    assert_eq!(kinds(&check.wake()), ["resumed", "confirm"]);
    assert_eq!(goal(&check), WHOLE);
}

#[test]
fn a_change_typed_meanwhile_is_not_the_end_of_the_sentence() {
    let (mut check, heard) = said();
    check.send(change("Sign it"));
    let trace = check.take();
    assert_eq!((kinds(&trace), &trace[0]["state"]), (vec!["steer"], &json!("taken")));
    assert!(trace[0].get("whole").is_none());
    assert_eq!(heard.fates(), [("Sign it".to_owned(), true)]);
    assert!(check.voice.hears());
    // Also between the words of voice and those of the bar.
    assert!(check.voice.whole(WHOLE));
    check.send(change("Use blue ink"));
    assert_eq!(kinds(&check.take()), ["steer"]);
    check.send(change(WHOLE));
    let trace = check.take();
    assert_eq!(kinds(&trace), ["steer", "confirm"]);
    assert_eq!(
        goal(&check),
        format!("{WHOLE}\n\nChanged while it ran: Sign it\n\nChanged while it ran: Use blue ink")
    );
    let asked = trace[1]["question"].as_str().unwrap();
    assert!(
        asked.starts_with("The task now also says: “Sign it\nUse blue ink”."),
        "{asked}"
    );
}

#[test]
fn a_change_that_does_not_fit_pauses_and_the_sentence_still_counts() {
    let (mut check, _heard) = said();
    let mut other = change("Sign it");
    other["mode"] = json!("act");
    check.send(other);
    let trace = check.take();
    assert_eq!(kinds(&trace), ["steer", "paused"]);
    assert_eq!(trace[0]["state"], "not_taken");
    assert_eq!(kinds(&pass_on(&mut check)), ["steer"]);
    check.send(json!({"type":"resume","task":"one"}));
    assert_eq!(kinds(&check.take()), ["resumed", "confirm"]);
    assert_eq!(goal(&check), WHOLE);
    // No more changes than any task takes.
    let (mut check, _heard) = said();
    for _ in 0..8 {
        check.send(change("Sign it"));
        assert_eq!(kinds(&check.take()), ["steer"]);
    }
    check.send(change("Sign it"));
    assert_eq!(check.take()[0]["state"], "not_taken");
}

#[test]
fn a_whole_sentence_in_another_shape_is_not_taken_and_begins_nothing() {
    let (mut check, heard) = said();
    assert!(check.voice.whole(WHOLE));
    let mut odd = change(WHOLE);
    odd["background"] = json!(false);
    check.send(odd);
    let trace = check.take();
    assert_eq!(
        (kinds(&trace), &trace[0]["state"]),
        (vec!["steer"], &json!("not_taken"))
    );
    assert_eq!(heard.fates(), [(WHOLE.to_owned(), false)]);
    assert!(check.voice.withdraw());
    taken_back(&check.wake());
}

#[test]
fn the_whole_request_meets_the_checks_of_a_typed_one() {
    let (mut check, _heard) = said();
    let secret = "Draft a letter with sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789";
    let mut typed = Check::new(&["--local-visual"]);
    typed.send(request(secret, "act"));
    let refusal = typed.take().pop().unwrap();
    assert_eq!(refusal["type"], "failed");
    assert!(check.voice.whole(secret));
    check.wake();
    check.send(change(secret));
    let trace = check.take();
    assert_eq!(kinds(&trace), ["steer", "failed"]);
    assert_eq!(trace[1], refusal);
    assert!(check.engine.task.is_none());
}

#[test]
fn a_request_that_goes_on_from_the_last_one_starts_early_too() {
    for paused in [false, true] {
        let mut check = Check::new(&["--local-preview"]);
        let heard = check.listen(true, true);
        check.send(json!({"type":"set_mode","mode":"guide"}));
        check.send(
            json!({"type":"follow_up","task":"one","text":FIRST,"early":true,"ui":["confirm_picture"],
            "previous_request":"Earlier task","previous_summary":"One line"}),
        );
        assert_eq!(kinds(&check.take()), ["thinking", "task_model"]);
        assert_eq!(heard.notes(), ["begun"]);
        if paused {
            for kind in ["pause", "resume"] {
                check.send(json!({"type":kind,"task":"one"}));
            }
            check.take();
        }
        let trace = pass_on(&mut check);
        assert_eq!(kinds(&trace), ["steer", "confirm"]);
        let asked = trace[1]["question"].as_str().unwrap();
        assert!(asked.starts_with("Include the previous request and summary"), "{asked}");
        let Route::PlannerConsent(goal, Some(recap)) = &check.engine.task.as_ref().unwrap().route else {
            panic!("it goes on from nothing")
        };
        assert_eq!((goal.as_str(), recap.request.as_str()), (WHOLE, "Earlier task"));
    }
}

#[test]
fn a_worker_that_cannot_hear_a_sentence_leaves_the_request_to_its_end() {
    for args in [&["--fake"][..], &["--local-visual", "--private-app"]] {
        let mut check = Check::new(args);
        let heard = check.listen(true, true);
        check.send(early("act"));
        taken_back(&check.take());
        assert!(heard.notes().is_empty() && check.engine.task.is_none(), "{args:?}");
    }
    let mut check = Check::new(&["--local-visual"]);
    check.engine.one_app = Some("Notes".into());
    let heard = check.listen(true, true);
    check.send(early("act"));
    taken_back(&check.take());
    assert!(heard.notes().is_empty());
    // Nobody is there who heard the first words.
    let mut check = Check::new(&["--local-visual"]);
    check.send(early("act"));
    let trace = check.take();
    assert_eq!(kinds(&trace), ["thinking", "stopped"]);
    taken_back(&trace[1..]);
    // Only the bar of this PC has a voice.
    check.engine.local_bar = None;
    check.send(early("act"));
    assert_eq!(check.take()[0]["type"], "failed");
}

#[test]
fn the_driver_of_a_task_is_made_ready_once_its_question_is_asked_or_its_sentence_begins() {
    for (args, mode) in [
        (&["--local-visual"][..], "act"),
        (&["--local-act"], "act"),
        (&["--local-preview"], "guide"),
        (&["--local-dry"], "dry"),
    ] {
        WARMED.set(0);
        let mut check = Check::new(args);
        check.engine.warm = warm;
        check.send(request(FIRST, mode));
        assert_eq!(kinds(&check.take()).last(), Some(&"confirm"));
        assert_eq!(WARMED.get(), 1, "{args:?}");
        WARMED.set(0);
        let mut check = Check::new(args);
        check.engine.warm = warm;
        let _heard = check.listen(false, false);
        check.send(early(mode));
        assert_eq!(kinds(&check.take()), ["thinking", "task_model"]);
        assert_eq!(WARMED.get(), 1, "{args:?}");
        pass_on(&mut check);
        assert_eq!(WARMED.get(), 1);
    }
    // A demo never asks a driver for anything.
    WARMED.set(0);
    let mut check = Check::new(&["--fake"]);
    check.engine.warm = warm;
    check.send(request(FIRST, "act"));
    assert!(check.engine.task.is_some() && WARMED.get() == 0);
}

/// Background mode is known from the first words on, also for one that goes on from the last request.
/// Only this build has the mode.
#[cfg(windows)]
#[test]
fn a_background_task_that_starts_early_is_free_of_the_persons_hands_at_once() {
    const BAR: &str = crate::native_agent::background_drive::BAR;
    for (follow, background) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut check = Check::new(&[BAR]);
        check.engine.takeover.allowed = true;
        let _heard = check.listen(true, true);
        let mut first = early("act");
        if follow {
            let mut mode = json!({"type":"set_mode","mode":"act"});
            if background {
                mode["background"] = json!(true);
            }
            check.send(mode);
            first = json!({"type":"follow_up","task":"one","text":FIRST,"early":true,"ui":["confirm_picture"],
                "previous_request":"Earlier task","previous_summary":"One line"});
        } else if background {
            first["background"] = json!(true);
        }
        check.send(first);
        assert_eq!(kinds(&check.take()), ["thinking", "task_model"], "{follow} {background}");
        assert_eq!(check.engine.hands_free(), background, "{follow}");
        // The mode of the next task changes nothing about this one.
        check.send(json!({"type":"set_mode","mode":"act"}));
        assert_eq!(kinds(&pass_on(&mut check)), ["steer", "confirm"]);
        assert_eq!(check.engine.hands_free(), background, "{follow}");
        assert_eq!(check.engine.takeover_offered(), background, "{follow}");
    }
}
