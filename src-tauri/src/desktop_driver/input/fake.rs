//! A desktop made of values, for the tests of this area on every system.
use super::{
    send::Event,
    system::{Answer, DoubleClick, Point, Queue, System},
};
use crate::desktop_driver::{directory::system::Hwnd, request::fake::Manual, screen::Rect};
use std::{
    cell::{RefCell, RefMut},
    collections::{HashMap, VecDeque},
    rc::Rc,
    time::Duration,
};

#[derive(Clone)]
pub(super) struct Window {
    pub(super) root: Hwnd,
    pub(super) pid: u32,
    pub(super) shown: bool,
    pub(super) enabled: bool,
    pub(super) rect: Rect,
    pub(super) dpi: u32,
    pub(super) protected: bool,
    pub(super) password: bool,
}

type Hook = Box<dyn FnMut(usize)>;

pub(super) struct State {
    /// Every call, in order, with all its events.
    pub(super) sent: Vec<Vec<Event>>,
    /// What the next calls accept. After that they accept everything.
    pub(super) accept: VecDeque<usize>,
    /// The call with this number panics.
    pub(super) panics: Option<usize>,
    /// Runs after each call with its number, starting at 1: what the person
    /// or another program does meanwhile.
    pub(super) after_send: Option<Hook>,
    pub(super) held: Vec<u16>,
    pub(super) swapped: bool,
    pub(super) double_click: DoubleClick,
    pub(super) cursor: Option<Point>,
    /// A move shows up only after the position was read this often.
    pub(super) lag: usize,
    moving: Option<(usize, Point)>,
    pub(super) canvas: Rect,
    pub(super) clip: Option<Rect>,
    pub(super) foreground: Option<Hwnd>,
    pub(super) queue: Option<Queue>,
    /// From front to back.
    pub(super) hits: Vec<(Rect, Hwnd)>,
    pub(super) windows: HashMap<Hwnd, Window>,
    /// Processes with more rights than ours.
    pub(super) elevated: Vec<u32>,
    pub(super) wheel_follows_cursor: bool,
    pub(super) answers: VecDeque<(Answer, Duration)>,
    pub(super) asked: Vec<(Hwnd, Duration)>,
}

#[derive(Clone)]
pub(super) struct Fake {
    state: Rc<RefCell<State>>,
    clock: Manual,
}

impl Fake {
    pub(super) fn new(clock: Manual) -> Self {
        let canvas = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let state = State {
            sent: Vec::new(),
            accept: VecDeque::new(),
            panics: None,
            after_send: None,
            held: Vec::new(),
            swapped: false,
            double_click: DoubleClick {
                time: 500,
                size: [4, 4],
            },
            cursor: Some([5, 5]),
            lag: 0,
            moving: None,
            canvas,
            clip: Some(canvas),
            foreground: None,
            queue: Some(Queue::default()),
            hits: Vec::new(),
            windows: HashMap::new(),
            elevated: Vec::new(),
            wheel_follows_cursor: false,
            answers: VecDeque::new(),
            asked: Vec::new(),
        };
        Self {
            state: Rc::new(RefCell::new(state)),
            clock,
        }
    }

    pub(super) fn state(&self) -> RefMut<'_, State> {
        self.state.borrow_mut()
    }

    fn read<T>(&self, window: Hwnd, read: impl FnOnce(&Window) -> T) -> Option<T> {
        self.state().windows.get(&window).map(read)
    }
}

impl State {
    /// What Windows itself would remember of an accepted event.
    fn apply(&mut self, event: Event) {
        let (key, down) = match event {
            Event::Move([x, y]) => {
                let [width, height] = self.canvas.size().unwrap().map(i64::from);
                let point = [
                    self.canvas.left + (i64::from(x) * width / 65536) as i32,
                    self.canvas.top + (i64::from(y) * height / 65536) as i32,
                ];
                match self.lag {
                    0 => self.cursor = Some(point),
                    lag => self.moving = Some((lag, point)),
                }
                return;
            }
            Event::Button { right, down } => (if right { 2 } else { 1 }, down),
            Event::Key { code, down } => (code, down),
            Event::Wheel { .. } | Event::Unit { .. } => return,
        };
        self.held.retain(|held| *held != key);
        if down {
            self.held.push(key);
        }
    }
}

impl System for Fake {
    fn send(&self, events: &[Event]) -> usize {
        let mut state = self.state();
        state.sent.push(events.to_vec());
        let call = state.sent.len();
        assert_ne!(state.panics, Some(call), "a broken send");
        let accepted = state.accept.pop_front().unwrap_or(events.len());
        for event in events.iter().take(accepted) {
            state.apply(*event);
        }
        let hook = state.after_send.take();
        drop(state);
        if let Some(mut hook) = hook {
            hook(call);
            self.state().after_send = Some(hook);
        }
        accepted
    }
    fn held(&self, key: u16) -> bool {
        self.state().held.contains(&key)
    }
    fn swapped(&self) -> bool {
        self.state().swapped
    }
    fn double_click(&self) -> DoubleClick {
        self.state().double_click
    }
    fn cursor(&self) -> Option<Point> {
        let mut state = self.state();
        match state.moving.take() {
            Some((0 | 1, point)) => state.cursor = Some(point),
            Some((lag, point)) => state.moving = Some((lag - 1, point)),
            None => {}
        }
        state.cursor
    }
    fn clip(&self) -> Option<Rect> {
        self.state().clip
    }
    fn foreground(&self) -> Option<Hwnd> {
        self.state().foreground
    }
    fn queue(&self) -> Option<Queue> {
        self.state().queue
    }
    fn hit(&self, point: Point) -> Option<Hwnd> {
        let state = self.state();
        let found = state.hits.iter().find(|(area, _)| area.contains(point));
        found.map(|(_, window)| *window)
    }
    fn root(&self, window: Hwnd) -> Option<Hwnd> {
        self.read(window, |w| w.root)
    }
    fn pid(&self, window: Hwnd) -> u32 {
        self.read(window, |w| w.pid).unwrap_or(0)
    }
    fn shown(&self, window: Hwnd) -> bool {
        self.read(window, |w| w.shown).unwrap_or(false)
    }
    fn enabled(&self, window: Hwnd) -> bool {
        self.read(window, |w| w.enabled).unwrap_or(false)
    }
    fn rect(&self, window: Hwnd) -> Option<Rect> {
        self.read(window, |w| w.rect)
    }
    fn dpi(&self, window: Hwnd) -> u32 {
        self.read(window, |w| w.dpi).unwrap_or(0)
    }
    fn protected(&self, window: Hwnd) -> bool {
        self.read(window, |w| w.protected).unwrap_or(true)
    }
    fn drivable(&self, pid: u32) -> bool {
        pid != 0 && !self.state().elevated.contains(&pid)
    }
    fn password(&self, window: Hwnd) -> bool {
        self.read(window, |w| w.password).unwrap_or(false)
    }
    fn wheel_follows_cursor(&self) -> bool {
        self.state().wheel_follows_cursor
    }
    fn answers(&self, window: Hwnd, limit: Duration) -> Answer {
        let next = self.state().answers.pop_front();
        let (answer, time) = next.unwrap_or((Answer::Handled, Duration::ZERO));
        self.state().asked.push((window, limit));
        self.clock.advance(time.min(limit));
        answer
    }
}
