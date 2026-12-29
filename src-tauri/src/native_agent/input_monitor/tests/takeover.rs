//! The cases of bridge/tests/test_show_app.py for a step of a Background task
//! that takes over the mouse and keyboard.
use super::*;
use crate::native_agent::input_monitor::takeover::take_over;
use std::sync::atomic::AtomicBool;

/// The person said yes a moment ago, and had worked on until then.
fn allowed() {
    free::switch(true);
    free::task(true);
    arm(false);
    CLOCK.set(NOW);
    INPUT.set(Some(NOW));
    POSITION.set(Some([1, 2]));
    MOVES.set(None);
    arm(true);
    grace::begin();
}

fn later(ms: u32) {
    CLOCK.set(CLOCK.get() + ms);
}

#[test]
fn a_person_who_works_goes_before_the_step() {
    // The press for Allow, and the pointer that leaves the button.
    allowed();
    move_after(300);
    assert!(lenient() && !interrupted());
    move_after(300);
    let step = take_over();
    assert!(!lenient() && !interrupted());
    assert_eq!(settle(&AtomicBool::new(false)), Ok(()));
    drop(step);
    // Work of their own a second ago, which paused nothing until now.
    allowed();
    later(4000);
    move_after(0);
    later(1000);
    assert!(!interrupted());
    let step = take_over();
    assert!(interrupted());
    drop(step);
    free::task(false);
    // Nobody was there for three seconds.
    allowed();
    later(4000);
    move_after(0);
    later(3000);
    let _step = take_over();
    assert!(!interrupted() && armed());
}

#[test]
fn a_touch_while_the_step_runs_or_right_after_it_pauses_and_no_later_one() {
    for (ran, after, paused) in [(100, None, true), (0, Some(1400), true), (0, Some(1500), false)] {
        allowed();
        later(4000);
        let step = take_over();
        if ran > 0 {
            move_after(ran);
            assert!(interrupted());
        }
        drop(step);
        if let Some(after) = after {
            move_after(after);
        }
        assert_eq!(interrupted(), paused, "{ran} {after:?}");
        assert_eq!(armed(), !paused);
    }
}

#[test]
fn its_own_input_is_no_touch_and_input_that_goes_on_past_it_is() {
    allowed();
    later(4000);
    let step = take_over();
    dispatch_sent(true).unwrap();
    move_after(50);
    after_dispatch(true);
    assert!(!interrupted());
    drop(step);
    later(100);
    assert!(!interrupted());
    move_after(100);
    assert!(interrupted());
}

#[test]
fn it_takes_nothing_from_the_switch_from_act_or_from_the_next_task() {
    allowed();
    free::switch(false);
    let step = take_over();
    move_after(100);
    assert!(lenient() && !interrupted());
    drop(step);
    assert!(lenient());
    // In Act a touch counts anyway, and one that was found stays one.
    allowed();
    free::task(false);
    move_after(4000);
    let step = take_over();
    assert!(interrupted());
    drop(step);
    // The tail of one task is no part of the next.
    allowed();
    drop(take_over());
    assert!(!lenient());
    free::task(false);
    free::task(true);
    assert!(lenient());
    // Without a counter the step cannot be watched, so it does not run.
    allowed();
    INPUT.set(None);
    assert!(!interrupted());
    let _step = take_over();
    assert!(interrupted());
    free::task(false);
}
