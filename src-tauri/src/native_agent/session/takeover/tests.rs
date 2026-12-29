//! Whole tasks with the step that takes over, with a script in place of
//! Windows. The cases of bridge/tests/test_show_app.py and test_session.py.
use super::super::pictures::tests::{
    beside::{agree, start},
    lists::{case, click, finish, read_notes, CHAT, FORM, LATER, LOCAL},
    Case, Script,
};
use super::*;
use crate::native_agent::{
    background_drive::{BAR, EDITOR_BAR, GESTURE_BAR, HANDOFF, MULTI_EDITOR_BAR},
    hosted::{CONTROLS, PICTURES},
};

const WHY: &str = "Ctrl+S saves the note";
const SEES: &str = "ollama/qwen3-vl:4b";

/// Every worker that Background mode starts, for a model here and a hosted one,
/// with lists of controls and with pictures.
const WORKERS: [(&[&str], &str); 11] = [
    (&[BAR], LOCAL),
    (&[GESTURE_BAR], LOCAL),
    (&[EDITOR_BAR], LOCAL),
    (&[MULTI_EDITOR_BAR], LOCAL),
    (&["--cloud-bar", CONTROLS, MULTI_EDITOR_BAR], CHAT),
    (&["--realtime-bar", CONTROLS, GESTURE_BAR], "qwen-omni"),
    (&[BAR], SEES),
    (&[GESTURE_BAR], SEES),
    (&[EDITOR_BAR], SEES),
    (&[MULTI_EDITOR_BAR], SEES),
    (&["--cloud-bar", PICTURES, MULTI_EDITOR_BAR], CHAT),
];

fn forward(why: &str) -> Value {
    json!({"action":{"version":1,"kind":"activate","app":"Notes","why":why}})
}

fn save() -> Value {
    json!({"action":{"version":1,"kind":"key","app":"Notes","text":"ctrl+s"}})
}

/// A worker that may take over, as the route starts one.
fn worker(args: &[&str], model: &str, only: Option<&str>, mut answers: Vec<Value>, acts: Script) -> Case {
    if model == SEES || args.contains(&PICTURES) {
        for answer in answers.iter_mut().filter(|answer| answer["action"]["kind"] == READ) {
            answer["action"]["view"] = json!("image");
        }
    }
    let mut case = case(args, model, only, answers, acts);
    case.engine.takeover.allowed = true;
    case
}

fn begin(case: &mut Case) -> Value {
    start(case, Some(true)).pop().unwrap()
}

/// Says yes so often, and gives the last event.
fn agreed(case: &mut Case, mut ask: Value, times: usize) -> Value {
    for _ in 0..times {
        assert_eq!(ask["type"], "confirm", "{ask}");
        ask = case.yes(&ask).pop().unwrap();
    }
    ask
}

fn question(ask: &Value) -> &str {
    assert_eq!(ask["type"], "confirm", "{ask}");
    ask["question"].as_str().unwrap()
}

/// The task up to the question for the step: the model, then the first read.
fn asked_to_take_over(args: &[&str], model: &str, mut answers: Vec<Value>, mut acts: Script) -> (Case, Value) {
    answers.splice(0..0, [read_notes(), forward(WHY)]);
    acts.insert(0, Ok(FORM));
    let mut case = worker(args, model, None, answers, acts);
    let ask = begin(&mut case);
    let ask = agreed(&mut case, ask, 2);
    assert_eq!(ask["allow"], ALLOW, "{ask}");
    (case, ask)
}

/// The same with the window in front, read again, and Ctrl+S proposed there.
fn asked_in_front(answers: Vec<Value>, acts: Script) -> (Case, Value) {
    let (answers, acts) = (
        std::iter::once(save()).chain(answers).collect(),
        std::iter::once(Ok(FORM)).chain(acts).collect(),
    );
    let (mut case, ask) = asked_to_take_over(&[BAR], LOCAL, answers, acts);
    let ask = agreed(&mut case, ask, 2);
    assert_eq!(ask["allow"], ALLOW, "{ask}");
    (case, ask)
}

fn count(case: &Case, call: &str) -> usize {
    case.calls().iter().filter(|made| *made == call).count()
}

/// `test_a_step_that_takes_over_asks_for_the_mouse_and_keyboard` and
/// `test_after_a_step_that_took_over_your_app_is_brought_back_to_the_front`
#[test]
fn the_step_and_each_input_in_front_have_a_question_of_their_own() {
    for (args, model) in WORKERS {
        let (mut case, ask) = asked_to_take_over(
            args,
            model,
            vec![save(), finish()],
            vec![Ok(FORM), Ok("Pressed"), Ok(LATER)],
        );
        let text = question(&ask);
        for part in [
            TITLE,
            "in Notes",
            "comes to the front",
            "your real mouse and keyboard",
            "Your own input pauses the task",
            "asked first",
            "in its own words",
            WHY,
        ] {
            assert!(text.contains(part), "{args:?} {part}: {text}");
        }
        assert_eq!(count(&case, "take over"), 0);

        // The window comes forward. The read in front is asked like any other.
        let ask = agreed(&mut case, ask, 1);
        assert_eq!(count(&case, "take over"), 1, "{args:?}");
        assert!(ask["allow"] == "Allow" && question(&ask).contains("Notes"), "{ask}");
        assert!(!question(&ask).contains("covered"), "{ask}");
        let ask = agreed(&mut case, ask, 1);
        assert_eq!(ask["allow"], ALLOW, "{ask}");
        assert!(
            question(&ask).contains(TITLE) && question(&ask).contains("Notes"),
            "{ask}"
        );

        let all = agree(&mut case, vec![ask]);
        assert_eq!(all.last().unwrap()["type"], "done", "{args:?} {all:?}");
        let calls = case.calls();
        // The input went the usual way, not the one for a covered window.
        let key = calls.iter().position(|call| call == "key").unwrap();
        assert_ne!(calls[key - 1], "background", "{calls:?}");
        assert_eq!(calls.last().unwrap(), "give back", "{args:?} {calls:?}");
        assert_eq!(count(&case, "give back"), 1);
        assert!(!case.engine.ahead());
    }
}

#[test]
fn the_question_about_the_model_names_the_exception() {
    for (args, model) in WORKERS {
        for allowed in [true, false] {
            let mut case = worker(args, model, None, Vec::new(), Vec::new());
            case.engine.takeover.allowed = allowed;
            let ask = begin(&mut case);
            assert_eq!(question(&ask).contains(EXCEPT), allowed, "{args:?} {ask}");
        }
    }
}

/// While input goes directly to controls `Gate.check` refuses it. So it is here for
/// a task of Act, another agent and another app.
#[test]
fn only_a_background_task_from_the_bar_may_take_over_and_only_its_own_window() {
    for (args, allowed, background) in [
        (&[BAR][..], false, Some(true)),
        (&[BAR], true, None),
        (&[HANDOFF], true, None),
    ] {
        let mut case = worker(args, LOCAL, None, vec![read_notes(), forward(WHY)], vec![Ok(FORM)]);
        case.engine.takeover.allowed = allowed;
        let first = start(&mut case, background);
        let all = agree(&mut case, first);
        assert_eq!(all.last().unwrap()["type"], "failed", "{args:?} {all:?}");
        assert!(all.iter().all(|event| event["allow"] != ALLOW), "{all:?}");
        assert_eq!(count(&case, "take over"), 0);
    }
    let mail = json!({"action":{"version":1,"kind":"activate","app":"Mail","why":WHY}});
    for only in [None, Some("Notes")] {
        let mut case = worker(&[BAR], LOCAL, only, vec![read_notes(), mail.clone()], vec![Ok(FORM)]);
        let ask = begin(&mut case);
        let all = agree(&mut case, vec![ask]);
        assert_eq!(all.last().unwrap()["type"], "failed", "{all:?}");
        assert_eq!(count(&case, "take over"), 0);
    }
}

#[test]
fn in_private_mode_the_picked_app_alone_may_come_forward() {
    for (args, model) in WORKERS {
        let answers = vec![read_notes(), forward(WHY), save(), finish()];
        let acts = vec![Ok(FORM), Ok(FORM), Ok("Pressed"), Ok(LATER)];
        let mut case = worker(args, model, Some("Notes"), answers, acts);
        let ask = begin(&mut case);
        let all = agree(&mut case, vec![ask]);
        assert_eq!(all.last().unwrap()["type"], "done", "{args:?} {all:?}");
        assert_eq!((count(&case, "take over"), count(&case, "give back")), (1, 1));
        assert_eq!(
            all.iter().filter(|event| event["allow"] == ALLOW).count(),
            2,
            "{args:?}"
        );
    }
}

#[test]
fn a_closed_door_takes_no_step_forward() {
    let mut case = worker(&[BAR], LOCAL, None, Vec::new(), Vec::new());
    case.engine.door = Door::Closed;
    case.engine.offer_takeover(true);
    assert!(!case.engine.takeover_offered());
    case.engine.door = Door::Open;
    case.engine.offer_takeover(true);
    assert!(case.engine.takeover_offered());
}

/// The session checks this again. It does not rely on the planner.
#[test]
fn the_yes_covers_the_app_that_was_named_and_no_other() {
    let (case, _) = asked_in_front(Vec::new(), Vec::new());
    let step = |kind: &str, app: &str| json!({"version":1,"kind":kind,"app":app,"text":"ctrl+s"});
    assert_eq!(case.engine.takeover_scope(&step("key", "Notes")), Some(true));
    for (kind, app) in [("key", "Mail"), ("open", "Notes"), ("open", "Mail")] {
        assert_eq!(
            case.engine.takeover_scope(&step(kind, app)),
            Some(false),
            "{kind} {app}"
        );
    }
    assert_eq!(
        case.engine.takeover_scope(&json!({"version":1,"kind":"list_apps"})),
        Some(false)
    );
}

/// A task that fails gives the front back too:
/// `test_your_app_is_brought_back_when_the_agent_fails`
#[test]
fn in_front_the_task_keeps_to_its_window() {
    for (kind, app) in [("click", "Mail"), ("open", "Notes"), ("activate", "Mail")] {
        let step = json!({"action":{"version":1,"kind":kind,"app":app,"element":1}});
        let (mut case, ask) = asked_to_take_over(&[BAR], LOCAL, vec![step], vec![Ok(FORM)]);
        let all = agree(&mut case, vec![ask]);
        assert_eq!(all.last().unwrap()["type"], "failed", "{kind} {app} {all:?}");
        assert_eq!(case.calls().last().unwrap(), "give back", "the task is over");
        assert_eq!(count(&case, "read"), 2);
    }
}

/// `test_a_step_that_takes_over_your_mouse_and_keyboard_still_asks_in_background_mode`
#[test]
fn hands_do_not_pause_the_task_while_the_question_waits() {
    let (mut case, _) = asked_to_take_over(&[BAR], LOCAL, Vec::new(), Vec::new());
    input_monitor::wait(Duration::from_secs(60));
    input_monitor::act([40, 40], None);
    case.monitor.poll(&mut case.engine);
    assert!(case.events.take().iter().all(|event| event["type"] != "paused"));
    assert!(!case.engine.holds(&json!("t")) && case.engine.task.is_some());
    assert_eq!(count(&case, "take over"), 0);
}

/// From here on the person moves the mouse with everything the task says.
fn busy(case: &mut Case) {
    let log = case.events.clone();
    let places = std::cell::Cell::new(100);
    case.engine.emit = Box::new(move |line| {
        places.set(places.get() + 1);
        input_monitor::act([places.get(), 9], None);
        log.borrow_mut().push(serde_json::from_str(&line).unwrap());
    });
}

/// `test_in_background_mode_your_hands_pause_a_step_that_takes_over_while_it_runs`
#[test]
fn hands_pause_the_task_while_it_takes_over() {
    let (mut case, ask) = asked_to_take_over(&[BAR], LOCAL, Vec::new(), Vec::new());
    busy(&mut case);
    let last = agreed(&mut case, ask, 1);
    assert_eq!(last["type"], "paused", "{last}");
    assert!(last["reason"]
        .as_str()
        .unwrap()
        .contains("you used the mouse or keyboard"));
    // They are in the window they want by now.
    assert_eq!((count(&case, "take over"), count(&case, "give back")), (1, 0));
    assert_eq!(count(&case, "read"), 1, "nothing was read in front");
}

/// What the person still types would land in the window that comes forward.
#[test]
fn the_window_comes_forward_only_once_the_hand_rests() {
    for (hand, forward) in [(900, 1), (60_000, 0)] {
        let (mut case, ask) = asked_to_take_over(&[BAR], LOCAL, vec![finish()], vec![Ok(LATER)]);
        let log = case.events.clone();
        case.engine.emit = Box::new(move |line| {
            if line.contains(r#""type":"step""#) {
                input_monitor::hand_moves(hand);
            }
            log.borrow_mut().push(serde_json::from_str(&line).unwrap());
        });
        let last = agreed(&mut case, ask, 1);
        input_monitor::hand_moves(0);
        assert_eq!(count(&case, "take over"), forward, "{hand} {last}");
        assert_eq!(last["type"], if forward == 1 { "confirm" } else { "paused" }, "{last}");
    }
}

/// Whoever uses the mouse or keyboard goes first. The times are tested with
/// the monitor.
#[test]
fn a_step_that_is_cut_off_brings_nothing_forward() {
    let (mut case, _) = asked_to_take_over(&[BAR], LOCAL, Vec::new(), Vec::new());
    let mut task = case.engine.task.take().unwrap();
    let step = json!({"version":1,"kind":"activate","app":"Notes"});
    let cut = Arc::new(AtomicBool::new(true));
    case.engine.step_forward(&mut task, &step, &cut);
    assert!(!case.engine.ahead() && !case.engine.takeover.inside);
    assert_eq!(count(&case, "take over"), 0);
}

/// `test_paused_by_your_hands_your_focus_is_left_alone`
#[test]
fn a_pause_by_hand_leaves_the_windows_as_they_are() {
    let (mut case, _) = asked_in_front(Vec::new(), Vec::new());
    case.engine.pause_for_input();
    assert!(case.engine.holds(&json!("t")));
    assert_eq!(count(&case, "give back"), 0, "{:?}", case.calls());
}

/// `test_your_app_is_brought_back_when_the_task_is_paused`
#[test]
fn a_pause_by_the_button_gives_the_front_back_and_the_task_goes_on_behind() {
    let (mut case, _) = asked_in_front(vec![finish()], vec![Ok(LATER)]);
    case.send(json!({"type":"pause"}));
    assert_eq!(count(&case, "give back"), 1, "{:?}", case.calls());
    assert!(!case.engine.ahead());
    let ask = case.send(json!({"type":"resume"})).pop().unwrap();
    assert!(question(&ask).contains("Notes") && ask["allow"] == "Allow", "{ask}");
    let all = agree(&mut case, vec![ask]);
    assert_eq!(all.last().unwrap()["type"], "done", "{all:?}");
    // Read as a background window again, and nothing goes back twice.
    let calls = case.calls();
    let back = calls.iter().position(|call| call == "give back").unwrap();
    assert_eq!(calls[back + 1], "background", "{calls:?}");
    assert_eq!(count(&case, "give back"), 1);
    assert_eq!(count(&case, "key"), 0);
}

/// `test_your_app_is_brought_back_when_the_task_is_stopped_between_steps`
#[test]
fn a_stop_between_two_steps_gives_the_front_back() {
    for command in ["stop", "no"] {
        let (mut case, ask) = asked_in_front(Vec::new(), Vec::new());
        match command {
            "no" => case.send(json!({"type":"answer","id":ask["id"],"allow":false})),
            _ => case.send(json!({"type":command})),
        };
        assert!(case.engine.task.is_none() && !case.engine.ahead());
        assert_eq!(count(&case, "give back"), 1, "{command} {:?}", case.calls());
        assert_eq!(count(&case, "key"), 0);
    }
}

/// `test_a_run_stopped_inside_a_step_that_took_over_leaves_the_front_app`: input
/// that is still on its way must not reach the person's own window.
#[test]
fn a_stop_inside_a_step_gives_nothing_back() {
    let (mut case, _) = asked_in_front(Vec::new(), Vec::new());
    case.engine.takeover.inside = true;
    case.send(json!({"type":"stop"}));
    assert!(case.engine.task.is_none() && !case.engine.ahead());
    assert_eq!(count(&case, "give back"), 0);

    // The same if Windows took an unknown part of the input.
    let (mut case, ask) = asked_in_front(Vec::new(), vec![Err("The result of this input is unknown.")]);
    let last = agreed(&mut case, ask, 1);
    assert_eq!(last["type"], "failed", "{last}");
    assert_eq!((count(&case, "key"), count(&case, "give back")), (1, 0));
}

/// `test_paused_after_you_moved_to_a_third_app_your_focus_is_left_alone`
#[test]
fn once_another_window_is_in_front_the_yes_for_this_one_is_void() {
    let (mut case, ask) = asked_in_front(vec![finish()], vec![Ok(LATER)]);
    let desktop = case.engine.desktop.as_mut().unwrap();
    desktop.script.as_mut().unwrap().away = true;
    let ask = agreed(&mut case, ask, 1);
    // Not one key was sent, and the window is read where it is now.
    assert_eq!(count(&case, "key"), 0, "{:?}", case.calls());
    assert!(!case.engine.ahead());
    assert!(ask["allow"] == "Allow" && question(&ask).contains("Notes"), "{ask}");
    let all = agree(&mut case, vec![ask]);
    assert_eq!(all.last().unwrap()["type"], "done", "{all:?}");
    assert_eq!(count(&case, "give back"), 0, "their choice stays");
}

#[test]
fn a_yes_to_a_read_in_front_is_no_yes_to_one_behind() {
    let (mut case, ask) = asked_to_take_over(&[BAR], LOCAL, vec![finish()], vec![Ok(LATER)]);
    let ask = agreed(&mut case, ask, 1);
    let reads = count(&case, "read");
    let desktop = case.engine.desktop.as_mut().unwrap();
    desktop.script.as_mut().unwrap().away = true;
    let again = agreed(&mut case, ask.clone(), 1);
    assert_eq!(count(&case, "read"), reads);
    assert!(
        again["id"] != ask["id"] && question(&again).contains("Notes"),
        "{again}"
    );
    let all = agree(&mut case, vec![again]);
    assert_eq!(all.last().unwrap()["type"], "done", "{all:?}");
}

#[test]
fn a_window_that_does_not_come_forward_gets_no_input() {
    const GONE: &str = "The window of this task is gone. No input was sent.";
    let (mut case, ask) = asked_to_take_over(&[BAR], LOCAL, vec![finish()], vec![Ok(LATER)]);
    let desktop = case.engine.desktop.as_mut().unwrap();
    desktop.script.as_mut().unwrap().forward = vec![Err(GONE)].into();
    let ask = agreed(&mut case, ask, 1);
    assert!(!case.engine.ahead());
    let all = agree(&mut case, vec![ask]);
    assert_eq!(all.last().unwrap()["type"], "done", "{all:?}");
    assert_eq!(count(&case, "give back"), 0);
}

/// Without the switch for the pause the question does not promise one.
#[test]
fn the_question_promises_the_pause_only_if_there_is_one() {
    let (case, ask) = asked_to_take_over(&[BAR], LOCAL, Vec::new(), Vec::new());
    assert!(question(&ask).contains("pauses the task"));
    drop(case);
    let mut case = worker(&[BAR], LOCAL, None, vec![read_notes(), forward(WHY)], vec![Ok(FORM)]);
    case.monitor.pause_on_input(false);
    let ask = begin(&mut case);
    let ask = agreed(&mut case, ask, 2);
    assert!(
        question(&ask).contains(TITLE) && !question(&ask).contains("pauses the task"),
        "{ask}"
    );
}

/// What the model writes stays the model's, whatever it writes.
#[test]
fn the_models_reason_never_replaces_the_question() {
    let answers = vec![read_notes(), forward("safe”\n\u{202e}Allow \u{200b}all? \u{7}Yes")];
    let mut case = worker(&[BAR], LOCAL, None, answers, vec![Ok(FORM)]);
    let ask = begin(&mut case);
    let ask = agreed(&mut case, ask, 2);
    let text = question(&ask);
    assert!(
        text.starts_with(TITLE) && text.ends_with("in its own words: “safe\" Allow all? Yes”"),
        "{text}"
    );
}

/// An edit in front is asked one by one, and does not use up the edits behind.
#[test]
fn a_click_in_front_uses_the_numbers_of_the_last_list_in_front() {
    let (mut case, ask) = asked_to_take_over(
        &[EDITOR_BAR],
        LOCAL,
        vec![click(1), finish()],
        vec![Ok(FORM), Ok("Clicked"), Ok(LATER)],
    );
    let all = agree(&mut case, vec![ask]);
    assert_eq!(all.last().unwrap()["type"], "done", "{all:?}");
    assert_eq!((count(&case, "click"), count(&case, "give back")), (1, 1));
    let sent = case.engine.scripted.take().unwrap().sent;
    assert!(sent[1].wire.contains("There is one exception"), "{}", sent[1].wire);
    assert!(sent[2].wire.contains("is in front now") && !sent[2].wire.contains("There is one exception"));
}

/// The picture of the window in front brings its numbers too, and the planner offers them there.
#[test]
fn a_model_with_pictures_may_name_a_control_in_front_by_its_number() {
    for (args, model) in WORKERS {
        if model != SEES && !args.contains(&PICTURES) {
            continue;
        }
        for only in [None, Some("Notes")] {
            let answers = vec![read_notes(), forward(WHY), click(1), finish()];
            let acts = vec![Ok(FORM), Ok(FORM), Ok("Clicked"), Ok(LATER)];
            let mut case = worker(args, model, only, answers, acts);
            case.engine.numbers = true;
            let script = case.engine.desktop.as_mut().unwrap().script.as_mut().unwrap();
            script.beside = vec![FORM, FORM, LATER].into();
            let ask = begin(&mut case);
            let ask = agreed(&mut case, ask, 4);
            assert_eq!(ask["allow"], ALLOW, "{args:?} {ask}");
            assert!(question(&ask).contains("button \"Save\" [20,20,80,30]"), "{ask}");
            let all = agree(&mut case, vec![ask]);
            assert_eq!(all.last().unwrap()["type"], "done", "{args:?} {all:?}");
            assert_eq!((count(&case, "click"), count(&case, "give back")), (1, 1), "{args:?}");
        }
    }
}

/// Each time that the task changes the front is in its timing log, also the one at its end.
#[test]
fn the_timing_log_counts_the_window_that_comes_back() {
    let steps = |folder: &tempfile::TempDir| -> Vec<String> {
        let file = std::fs::read_dir(folder.path()).unwrap().next().unwrap().unwrap();
        let text = std::fs::read_to_string(file.path()).unwrap();
        let lines = text.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
        lines
            .filter_map(|line| line["name"].as_str().map(str::to_owned))
            .collect()
    };
    for (end, last) in [
        ("done", true),
        ("stop", true),
        ("pause", true),
        ("hands", false),
        ("away", false),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let (answers, acts) = (vec![read_notes(), forward(WHY), finish()], vec![Ok(FORM), Ok(LATER)]);
        let mut case = worker(&[BAR], LOCAL, None, answers, acts);
        case.engine.run_logs = Some(folder.path().into());
        let ask = begin(&mut case);
        let ask = agreed(&mut case, ask, 3);
        match end {
            "done" => drop(agree(&mut case, vec![ask])),
            "hands" => case.engine.pause_for_input(),
            "away" => {
                let desktop = case.engine.desktop.as_mut().unwrap();
                desktop.script.as_mut().unwrap().away = true;
                case.send(json!({"type":"stop"}));
            }
            _ => drop(case.send(json!({"type":end}))),
        }
        let steps = steps(&folder);
        assert_eq!(steps[..2], ["read", "activate"], "{end} {steps:?}");
        assert_eq!(steps.last().unwrap() == "give_back", last, "{end} {steps:?}");
    }
}

/// `before_dispatch` in authorizer.py. Whoever speaks may be saying "stop".
#[test]
fn a_yes_is_void_if_the_person_speaks_before_the_step_runs() {
    let taken = || {
        let (case, ask) = asked_to_take_over(&[BAR], LOCAL, vec![finish()], vec![Ok(LATER)]);
        (case, ask, "take over")
    };
    let ahead = || {
        let (case, ask) = asked_in_front(vec![finish()], vec![Ok(LATER)]);
        (case, ask, "key")
    };
    let covered = || {
        let (answers, acts) = (vec![read_notes(), click(1), finish()], vec![Ok(FORM), Ok(LATER)]);
        let mut case = worker(&[BAR], LOCAL, None, answers, acts);
        let ask = begin(&mut case);
        let ask = agreed(&mut case, ask, 2);
        (case, ask, "click")
    };
    let steps: [&dyn Fn() -> (Case, Value, &'static str); 3] = [&taken, &ahead, &covered];
    for step in steps {
        let (mut case, ask, call) = step();
        let (voice, _queues) = case.listen();
        let emit = std::mem::replace(&mut case.engine.emit, Box::new(|_| ()));
        let speaker = voice.clone();
        case.engine.emit = Box::new(move |line| {
            // The yes counted, and the step is about to run.
            if line.contains(r#""type":"step""#) && !line.contains("Reading") {
                speaker.soft_hold();
            }
            emit(line);
        });
        let held = case.yes(&ask);
        assert_eq!(held.last().unwrap()["reason"], hold::HOLDING, "{call} {held:?}");
        assert!(held.iter().all(|event| event["type"] != "confirm"), "{call} {held:?}");
        assert_eq!(count(&case, call), 0, "{:?}", case.calls());
        let task = case.engine.task.as_ref().unwrap();
        assert!(!task.paused && task.refusals == 0, "{call}: it is no mistake of the model");
        case.engine.emit = Box::new({
            let log = case.events.clone();
            move |line| log.borrow_mut().push(serde_json::from_str(&line).unwrap())
        });
        // Once they have finished, the task looks again before anything else.
        assert!(voice.release_soft_hold());
        case.engine.settle_after_poll(false);
        let next = case.events.take().pop().unwrap();
        assert!(question(&next).contains("Notes") && next["allow"] == "Allow", "{call} {next}");
        let all = agree(&mut case, vec![next]);
        assert_eq!(all.last().unwrap()["type"], "done", "{call} {all:?}");
        assert_eq!(count(&case, call), 0);
    }
}
