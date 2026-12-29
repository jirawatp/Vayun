//! A mode that is chosen while a task runs is for the next one:
//! `test_set_mode_does_not_change_a_run_already_under_way` in
//! bridge/tests/test_session.py.
use super::{
    beside::{agree, start},
    lists::*,
    *,
};
use crate::native_agent::{
    background_drive::{BAR, HANDOFF, MULTI_EDITOR_BAR},
    TEXT_HANDOFF,
};

fn modes() -> [Value; 4] {
    [
        json!({"type":"set_mode","mode":"dry"}),
        json!({"type":"set_mode","mode":"guide"}),
        json!({"type":"set_mode","mode":"act"}),
        json!({"type":"set_mode","mode":"act","background":true}),
    ]
}

/// Says yes, but chooses every mode before each answer.
fn go_on(case: &mut Case, mut events: Vec<Value>) -> Vec<Value> {
    let mut all = Vec::new();
    while events.last().unwrap()["type"] == "confirm" {
        assert!(all.len() < 200);
        for mode in modes() {
            assert!(case.send(mode).is_empty());
        }
        let ask = events.last().unwrap().clone();
        all.append(&mut events);
        events = case.yes(&ask);
    }
    all.append(&mut events);
    all
}

#[test]
fn a_new_mode_does_not_change_a_run_already_under_way() {
    for (args, only, background) in [
        (&["--local-act"][..], None, None),
        (&["--local-act"], Some("Notes"), None),
        (&[TEXT_HANDOFF], None, None),
        (&[BAR], None, None),
        (&[BAR], None, Some(true)),
        (&[MULTI_EDITOR_BAR], None, Some(true)),
        (&[HANDOFF], None, None),
    ] {
        let acts = || vec![Ok(FORM), Ok("Clicked"), Ok(LATER)];
        let answers = || vec![read_notes(), click(1), finish()];
        let mut plain = case(args, LOCAL, only, answers(), acts());
        let first = start(&mut plain, background);
        let expected = agree(&mut plain, first);
        assert_eq!(expected.last().unwrap()["type"], "done", "{args:?} {expected:?}");
        let mut case = case(args, LOCAL, only, answers(), acts());
        let first = start(&mut case, background);
        let all = go_on(&mut case, first);
        let kinds = |all: &[Value]| all.iter().map(|event| event["type"].clone()).collect::<Vec<_>>();
        assert_eq!(kinds(&all), kinds(&expected), "{args:?} {background:?}");
        assert!(all.iter().all(|event| event["dry"] != true));
        assert_eq!(case.calls(), plain.calls());
    }
}

/// A task that waits after a pause keeps waiting, and Resume asks as before.
#[test]
fn a_new_mode_neither_resumes_a_task_nor_ends_its_pause() {
    let mut case = case(&["--local-act"], LOCAL, None, vec![read_notes()], vec![Ok(FORM)]);
    start(&mut case, None);
    case.send(json!({"type":"pause"}));
    for mode in modes() {
        assert!(case.send(mode).is_empty());
        assert!(case.engine.task.as_ref().unwrap().paused);
    }
    let resumed = case.send(json!({"type":"resume"}));
    asked(&resumed);
    assert_eq!(resumed[0]["type"], "resumed");
}
