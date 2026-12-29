//! The cases of `test_foreground.py` and of the third app in `test_show_app.py`,
//! without Windows.
use super::*;
use std::cell::RefCell;

const OWN: u32 = 9;

fn window(hwnd: usize, pid: u32) -> Window {
    Window {
        hwnd,
        pid,
        title: format!("window {hwnd}"),
        program: format!("program {pid}"),
    }
}

/// The task's window is 1 of process 10, the person's 2 of process 20.
struct Fake {
    focus: Option<(usize, u32)>,
    windows: Vec<Window>,
    floats: Vec<usize>,
    minimized: Vec<usize>,
    hung: usize,
    refuses: bool,
    raised: RefCell<Vec<(usize, bool)>>,
}

fn fake(focus: Option<(usize, u32)>, windows: &[(usize, u32)]) -> Fake {
    Fake {
        focus,
        windows: windows.iter().map(|(hwnd, pid)| window(*hwnd, *pid)).collect(),
        floats: Vec::new(),
        minimized: Vec::new(),
        hung: 0,
        refuses: false,
        raised: RefCell::default(),
    }
}

impl Screen for Fake {
    fn unchanged(&self, window: &Window) -> bool {
        self.windows
            .iter()
            .any(|now| now.hwnd == window.hwnd && now.pid == window.pid && now.program == window.program)
    }
    fn hung(&self, hwnd: usize) -> bool {
        self.hung == hwnd
    }
    fn restore(&self, _: usize) {
        panic!("a minimized window stays as it is");
    }
    fn raise(&self, hwnd: usize, joined: bool) {
        self.raised.borrow_mut().push((hwnd, joined));
    }
    fn front(&self) -> usize {
        match self.raised.borrow().last() {
            Some((hwnd, _)) if !self.refuses => *hwnd,
            _ => self.focus.map_or(0, |(hwnd, _)| hwnd),
        }
    }
}

impl Look for Fake {
    fn focus(&self) -> Option<(usize, u32)> {
        self.focus
    }
    fn own(&self, pid: u32) -> bool {
        pid == OWN
    }
    fn windows(&self) -> Vec<Window> {
        self.windows.clone()
    }
    fn floats(&self, hwnd: usize) -> bool {
        self.floats.contains(&hwnd)
    }
    fn minimized(&self, hwnd: usize) -> bool {
        self.minimized.contains(&hwnd)
    }
}

fn front() -> Front {
    Front {
        agent: window(1, 10),
        person: Some(window(2, 20)),
    }
}

/// `test_vayuns_own_bar_in_front_is_not_an_app_to_type_into_or_bring_back`
#[test]
fn vayuns_own_bar_is_not_the_window_that_the_person_uses() {
    let mut screen = fake(Some((90, OWN)), &[(3, 30), (2, 20), (1, 10)]);
    assert_eq!(used(&screen), Some(window(3, 30)));
    // A clock that stays on top, or a window on the taskbar, is not in use.
    screen.floats = vec![3];
    assert_eq!(used(&screen), Some(window(2, 20)));
    screen.minimized = vec![2];
    assert_eq!(used(&screen), Some(window(1, 10)));
    // One that has the focus is, even if it stays on top.
    screen.focus = Some((3, 30));
    assert_eq!(used(&screen), Some(window(3, 30)));
    // The taskbar is no window to come back to.
    screen.focus = Some((70, 70));
    assert_eq!(used(&screen), None);
}

#[test]
fn the_front_is_given_back_once_and_never_by_force() {
    for focus in [Some((1, 10)), Some((4, 10)), Some((90, OWN)), None] {
        let screen = fake(focus, &[(1, 10), (2, 20)]);
        assert!(give_back(&screen, &front()), "{focus:?}");
        assert_eq!(*screen.raised.borrow(), [(2, false)]);
    }
    let mut screen = fake(Some((1, 10)), &[(1, 10), (2, 20)]);
    screen.refuses = true;
    give_back(&screen, &front());
    assert_eq!(*screen.raised.borrow(), [(2, false)], "no second try");
}

/// `test_paused_after_you_moved_to_a_third_app_your_focus_is_left_alone`
#[test]
fn a_person_who_went_elsewhere_is_left_alone() {
    for focus in [Some((3, 30)), Some((2, 20)), Some((70, 70)), Some((90, OWN)), None] {
        let screen = fake(focus, &[(3, 30), (1, 10), (2, 20)]);
        assert!(!give_back(&screen, &front()), "{focus:?}");
        assert!(screen.raised.borrow().is_empty());
        assert!(!still(&screen, &window(1, 10)));
    }
}

/// `test_an_app_that_has_quit_is_not_brought_back`
#[test]
fn a_window_that_is_gone_or_put_away_is_not_brought_back() {
    let unused = fake(Some((1, 10)), &[(1, 10), (2, 20)]);
    let none = Front {
        person: None,
        ..front()
    };
    assert!(!give_back(&unused, &none));
    // Its handle can belong to another program by now.
    for windows in [&[(1, 10)][..], &[(1, 10), (2, 40)]] {
        let screen = fake(Some((1, 10)), windows);
        assert!(!give_back(&screen, &front()));
        assert!(screen.raised.borrow().is_empty());
    }
    let mut screen = fake(Some((1, 10)), &[(1, 10), (2, 20)]);
    screen.hung = 2;
    assert!(!give_back(&screen, &front()));
    (screen.hung, screen.minimized) = (0, vec![2]);
    assert!(!give_back(&screen, &front()));
    assert!(screen.raised.borrow().is_empty() && unused.raised.borrow().is_empty());
}

/// Store apps share one process, and so do the desktop and every folder.
#[test]
fn another_window_of_a_shared_process_is_another_app() {
    for (program, same) in [
        ("program 10", true),
        ("ApplicationFrameHost", false),
        ("explorer", false),
    ] {
        let agent = Window {
            program: program.into(),
            ..window(1, 10)
        };
        let mut screen = fake(Some((4, 10)), &[(4, 10), (1, 10), (2, 20)]);
        assert_eq!(still(&screen, &agent), same, "{program}");
        screen.focus = Some((90, OWN));
        assert_eq!(still(&screen, &agent), same, "{program}");
        screen.focus = Some((1, 10));
        assert!(still(&screen, &agent), "{program}");
    }
}

#[test]
fn a_task_window_that_stays_on_top_is_still_in_front_behind_the_bar() {
    let mut screen = fake(Some((90, OWN)), &[(1, 10), (2, 20)]);
    screen.floats = vec![1];
    assert!(still(&screen, &window(1, 10)));
    // Not once the person uses another one.
    screen.focus = Some((2, 20));
    assert!(!still(&screen, &window(1, 10)));
    screen.focus = Some((90, OWN));
    screen.minimized = vec![1];
    assert!(!still(&screen, &window(1, 10)));
}
