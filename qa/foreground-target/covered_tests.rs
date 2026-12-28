//! Pure state transitions. These never create a window or dispatch input.
use super::*;

const SERIES: [(u32, i32); 8] = [
    (WM_LBUTTONDOWN, 60),
    (WM_LBUTTONUP, 60),
    (WM_RBUTTONDOWN, 160),
    (WM_RBUTTONUP, 160),
    (WM_LBUTTONDOWN, 260),
    (WM_LBUTTONUP, 260),
    (WM_LBUTTONDBLCLK, 260),
    (WM_LBUTTONUP, 260),
];
const SPAN: Duration = Duration::from_millis(400);

fn prefix(n: usize, now: Instant) -> Sequence {
    let mut state = Sequence::default();
    for (step, &(msg, x)) in SERIES[..n].iter().enumerate() {
        assert!(state.accept(msg, [x, Y], true, now, SPAN));
        assert_eq!(state.completed(), [0, 1, 1, 2, 2, 2, 2, 3][step]);
    }
    state
}

#[test]
fn only_three_whole_gestures_and_no_replay() {
    let now = Instant::now();
    let mut state = prefix(8, now);
    assert!(!state.accept(WM_LBUTTONDOWN, [60, Y], true, now, SPAN));
    assert_eq!(state.completed(), 3);
    let mut pair = prefix(6, now);
    assert!(pair.accept(WM_LBUTTONDOWN, [260, Y], true, now + SPAN, SPAN));
    assert!(pair.accept(WM_LBUTTONUP, [260, Y], true, now + SPAN, SPAN));
    assert_eq!(pair.completed(), 3);
}

#[test]
fn wrong_button_location_or_lost_cover_revokes_the_sequence() {
    let now = Instant::now();
    for (i, &(msg, x)) in SERIES.iter().enumerate() {
        for (event, point, stable) in [
            (msg, [x, Y], false),
            (msg, [x + 17, Y], true),
            (msg, [x, Y - 17], true),
            (WM_MOUSEWHEEL, [x, Y], true),
            (WM_SETFOCUS, [x, Y], true),
            (WM_KEYDOWN, [x, Y], true),
        ] {
            let mut state = prefix(i, now);
            assert!(!state.accept(event, point, stable, now, SPAN));
            assert!(!state.accept(msg, [x, Y], true, now, SPAN));
            assert_eq!(state.next, i);
        }
    }
    assert!(!prefix(2, now).accept(WM_LBUTTONDOWN, [160, Y], true, now, SPAN));
}

#[test]
fn two_unrelated_left_clicks_are_never_a_double_click() {
    let now = Instant::now();
    for msg in [WM_LBUTTONDOWN, WM_LBUTTONDBLCLK] {
        let mut state = prefix(6, now);
        assert!(!state.accept(
            msg,
            [260, Y],
            true,
            now + SPAN + Duration::from_millis(1),
            SPAN
        ));
        assert_eq!(state.completed(), 2);
    }
}
