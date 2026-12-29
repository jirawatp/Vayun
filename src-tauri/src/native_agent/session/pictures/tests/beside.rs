//! Whole tasks while the person goes on working. In Background mode their hands
//! pause nothing: `_hands_pause` in session.py, and the cases of
//! bridge/tests/test_show_app.py.
use super::{lists::*, *};
use crate::native_agent::{
    background_drive::{BAR, EDITOR_BAR, GESTURE_BAR, MULTI_EDITOR_BAR},
    hosted::{CONTROLS, DRY},
    TEXT_HANDOFF,
};

const WHY: &str = "You use this window, or it changed since the read. Read again. No input was sent.";

/// From here on the person moves the mouse with everything the task says.
fn busy(case: &mut Case) {
    let log = case.events.clone();
    let places = std::cell::Cell::new(0);
    case.engine.emit = Box::new(move |line| {
        places.set(places.get() + 1);
        input_monitor::act([places.get(), 7], None);
        log.borrow_mut().push(serde_json::from_str(&line).unwrap());
    });
}

pub(in crate::native_agent::session) fn start(case: &mut Case, background: Option<bool>) -> Vec<Value> {
    let mut start = json!({"type":"start","text":"Save the note","mode":"act","ui":["confirm_picture"]});
    if let Some(on) = background {
        start["background"] = json!(on);
    }
    case.send(start)
}

/// Says yes until there is no question. Every event, in order.
pub(in crate::native_agent::session) fn agree(case: &mut Case, mut events: Vec<Value>) -> Vec<Value> {
    let mut all = Vec::new();
    loop {
        assert!(all.len() < 200);
        let last = events.last().unwrap().clone();
        all.append(&mut events);
        if last["type"] != "confirm" {
            return all;
        }
        case.monitor.timeout(&case.engine);
        case.monitor.poll(&mut case.engine);
        events = case.yes(&last);
    }
}

fn count(events: &[Value], kind: &str) -> usize {
    events.iter().filter(|event| event["type"] == kind).count()
}

fn notes(args: &[&str]) -> Case {
    let acts = vec![Ok(FORM), Ok("Clicked"), Ok(LATER)];
    let mut case = case(args, LOCAL, None, vec![read_notes(), click(1), finish()], acts);
    busy(&mut case);
    case
}

#[test]
fn a_background_task_is_never_paused_by_the_persons_hands() {
    for args in [&[BAR][..], &[GESTURE_BAR], &[EDITOR_BAR], &[MULTI_EDITOR_BAR]] {
        let mut case = notes(args);
        let first = start(&mut case, Some(true));
        let all = agree(&mut case, first);
        assert_eq!(count(&all, "paused"), 0, "{args:?} {all:?}");
        assert_eq!(all.last().unwrap()["type"], "done", "{all:?}");
        // The next task of the same worker is in Act and pauses again.
        let desktop = case.engine.desktop.as_mut().unwrap();
        desktop.script.as_mut().unwrap().acts = vec![Ok(FORM)].into();
        case.engine.scripted.as_mut().unwrap().answers = vec![read_notes(), click(1)].into();
        let first = start(&mut case, None);
        let all = agree(&mut case, first);
        let last = all.last().unwrap();
        assert_eq!(last["type"], "paused", "{args:?} {all:?}");
        let reason = last["reason"].as_str().unwrap();
        assert!(reason.starts_with("Paused: you used the mouse or keyboard"), "{reason}");
        assert!(!case.calls().ends_with(&["click".into()]));
    }
}

/// The same worker, chosen with "Send input directly to controls" in Act.
#[test]
fn direct_input_in_act_and_another_agents_task_keep_the_pause() {
    for background in [None, Some(false)] {
        let mut case = notes(&[BAR]);
        let first = start(&mut case, background);
        let all = agree(&mut case, first);
        // `false` is no start this worker takes.
        let end = if background.is_none() { "paused" } else { "failed" };
        assert_eq!(all.last().unwrap()["type"], end, "{all:?}");
        assert!(!case.calls().contains(&"click".into()));
    }
}

#[test]
fn a_follow_up_is_free_only_if_its_mode_was_background_mode() {
    for (background, end) in [(json!(true), "done"), (json!(false), "paused"), (Value::Null, "paused")] {
        let mut case = notes(&[BAR]);
        let first = start(&mut case, Some(true));
        agree(&mut case, first);
        let desktop = case.engine.desktop.as_mut().unwrap();
        desktop.script.as_mut().unwrap().acts = vec![Ok(FORM), Ok("Clicked"), Ok(LATER)].into();
        case.engine.scripted.as_mut().unwrap().answers = vec![read_notes(), click(1), finish()].into();
        let mut mode = json!({"type":"set_mode","mode":"act"});
        if !background.is_null() {
            mode["background"] = background.clone();
        }
        case.send(mode);
        let next = case.send(
            json!({"type":"follow_up","text":"Save it once more","ui":["confirm_picture"],
            "previous_request":"Save the note","previous_summary":"Saved"}),
        );
        let all = agree(&mut case, next);
        assert_eq!(all.last().unwrap()["type"], end, "{background} {all:?}");
    }
}

/// The person was asked for one edit. It ran, and only the look after it failed.
#[test]
fn a_failed_look_after_an_edit_does_not_allow_a_second_one() {
    let write = |text| json!({"action":{"version":1,"kind":"type","app":"Notes","element":2,"text":text}});
    let answers = vec![read_notes(), write("note"), write("Save"), finish()];
    let acts = vec![Ok(FORM), Ok("Sent"), Err(WHY), Ok(FORM), Ok("Sent"), Ok(LATER)];
    let mut case = case(&[EDITOR_BAR], LOCAL, None, answers, acts);
    let first = start(&mut case, Some(true));
    let all = agree(&mut case, first);
    assert_eq!(all.last().unwrap()["type"], "failed", "{all:?}");
    let sent = case.calls().iter().filter(|call| *call == "type").count();
    assert_eq!(sent, 1, "{:?}", case.calls());
}

/// Refused before its first event, the window is read again and the model asks
/// for the step again, with a new question. An edit counts only if it began.
#[test]
fn a_step_in_a_window_that_the_person_uses_is_asked_for_again() {
    let write = json!({"action":{"version":1,"kind":"type","app":"Notes","element":2,"text":"note"}});
    for (args, step) in [
        (&[BAR][..], click(1)),
        (&[EDITOR_BAR], write.clone()),
        (&[MULTI_EDITOR_BAR], write),
    ] {
        let acts = vec![Ok(FORM), Err(WHY), Ok(FORM), Err(WHY), Ok(FORM), Ok("Sent"), Ok(LATER)];
        let answers = vec![read_notes(), step.clone(), step.clone(), step, finish()];
        let mut case = case(args, LOCAL, None, answers, acts);
        busy(&mut case);
        let first = start(&mut case, Some(true));
        let all = agree(&mut case, first);
        assert_eq!(all.last().unwrap()["type"], "done", "{args:?} {all:?}");
        // One for the model, one for each of four reads and three steps.
        assert_eq!(count(&all, "confirm"), 8, "{args:?}");
        assert_eq!(count(&all, "paused"), 0);
    }
}

#[test]
fn a_person_who_stays_in_that_window_ends_the_task_with_the_reason() {
    let mut acts = [Ok(FORM), Err(WHY)].repeat(4);
    acts.push(Ok(FORM));
    let mut answers = vec![read_notes()];
    answers.extend(vec![click(1); 5]);
    let mut case = case(&[BAR], LOCAL, None, answers, acts);
    let first = start(&mut case, Some(true));
    let all = agree(&mut case, first);
    assert_eq!(all.last().unwrap()["type"], "failed", "{all:?}");
    assert_eq!(all.last().unwrap()["reason"], WHY);
    assert_eq!(case.calls().iter().filter(|call| *call == "click").count(), 4);
}

/// In a guide the person does the steps, and a dry run does none. The case
/// `test_a_dry_run_never_pauses_since_it_clicks_nothing` of the bridge.
#[test]
fn hands_never_pause_a_guide_or_a_dry_run() {
    let guide = json!({"app":"Notes","step":{"title":"Click File","element":1}});
    let plan = json!({"plan":[{"version":1,"kind":"key","app":"Notes","text":"tab"}]});
    for (args, model, mode) in [
        (&["--local-preview"][..], LOCAL, "guide"),
        (&[TEXT_HANDOFF], LOCAL, "guide"),
        (&["--cloud-bar", GUIDE, CONTROLS], CHAT, "guide"),
        (&["--cloud-handoff", GUIDE, CONTROLS], CHAT, "guide"),
        (&["--local-dry"], LOCAL, "dry"),
        (&["--cloud-bar", DRY], CHAT, "dry"),
        (&["--cloud-handoff", DRY], CHAT, "dry"),
    ] {
        let (answers, acts) = match mode {
            "guide" => (vec![read_notes(), guide.clone()], vec![Ok(FORM)]),
            _ => (vec![plan.clone()], Vec::new()),
        };
        let mut case = case(args, model, None, answers, acts);
        case.engine.lists &= mode == "guide";
        busy(&mut case);
        let first = case.send(json!({"type":"start","text":"Save the note","mode":mode,"ui":["confirm_picture"]}));
        // While it works nothing looks at the hands four times a second.
        assert_eq!(first.last().unwrap()["type"], "confirm", "{args:?} {first:?}");
        let question = case.engine.task.as_mut().unwrap().waiting.take();
        assert_eq!(case.monitor.timeout(&case.engine), None, "{args:?}");
        assert!(input_monitor::armed(), "{args:?}: a look still has its counter");
        case.engine.task.as_mut().unwrap().waiting = question;
        let all = agree(&mut case, first);
        assert_eq!(count(&all, "paused"), 0, "{args:?} {all:?}");
        // A guide waits with its step on screen.
        let end = if mode == "guide" { "guide" } else { "done" };
        assert_eq!(all.last().unwrap()["type"], end, "{args:?} {all:?}");
    }
}

/// In Act, after each press: the pointer leaves the button, and then rests or
/// comes back later. Only what follows on from the press is part of it. What
/// an input waits for is tested with the monitor.
#[test]
fn the_hand_on_its_way_off_the_button_does_not_pause_a_task() {
    for (gap, end) in [(100, "done"), (700, "paused")] {
        let answers = vec![read_notes(), finish()];
        let mut case = case(&["--local-act"], LOCAL, None, answers, vec![Ok(FORM)]);
        let log = case.events.clone();
        case.engine.emit = Box::new(move |line| {
            input_monitor::move_after(gap);
            log.borrow_mut().push(serde_json::from_str(&line).unwrap());
        });
        let first = start(&mut case, None);
        let all = agree(&mut case, first);
        assert_eq!(all.last().unwrap()["type"], end, "{gap} {all:?}");
    }
}

/// For the time of a step that takes over the mouse and keyboard, and for its
/// tail, a Background task is watched as one in Act.
#[test]
fn hands_pause_a_background_task_only_while_a_step_takes_over() {
    use input_monitor::takeover::take_over;
    for touch in ["none", "before", "during", "right after", "later"] {
        let mut case = case(&[BAR], LOCAL, None, vec![read_notes()], vec![Ok(FORM)]);
        let (ask, _) = asked(&start(&mut case, Some(true)));
        asked(&case.yes(&ask));
        // As after the next yes, while the task works.
        case.engine.task.as_mut().unwrap().waiting = None;
        input_monitor::wait(Duration::from_secs(5));
        assert_eq!(case.monitor.timeout(&case.engine), None);
        let act = |now: &str| {
            if touch == now {
                input_monitor::move_after(10);
            }
        };
        act("before");
        let step = take_over();
        assert!(case.monitor.timeout(&case.engine).is_some(), "{touch}: nobody looks");
        act("during");
        drop(step);
        input_monitor::wait(Duration::from_millis(1400));
        act("right after");
        assert!(case.monitor.timeout(&case.engine).is_some(), "{touch}: still nobody");
        let mut touched = input_monitor::interrupted();
        input_monitor::wait(Duration::from_millis(200));
        act("later");
        assert_eq!(case.monitor.timeout(&case.engine), None, "{touch}");
        touched |= input_monitor::interrupted();
        assert_eq!(touched, !matches!(touch, "none" | "later"), "{touch}");
    }
}
