//! A desktop made of values for the tests of this area. It records every
//! message and every helper, in order. A test decides how the program behind
//! the window reacts, also by changing something at the worst moment.
use super::{
    events::{Events, Hooks, Token, CAPTURE_END, CAPTURE_START, FOREGROUND},
    system::{Borrowed, Gui, Helpers, Loan, Message, Point, Shield, Win32},
};
use crate::desktop_driver::{
    directory::{events::Registry, identity::Window, system::Hwnd},
    request::{fake::Manual, Clock, Request},
    screen::Rect,
    wire::{Code, Failure, Result},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) struct FakeWindow {
    pub(super) pid: u32,
    pub(super) thread: u32,
    pub(super) parent: Option<Hwnd>,
    pub(super) rect: Rect,
    pub(super) class: String,
    pub(super) base: String,
    pub(super) visible: bool,
    pub(super) enabled: bool,
    pub(super) minimised: bool,
    pub(super) cloaked: Option<bool>,
    pub(super) protected: Option<bool>,
    pub(super) permitted: Option<bool>,
    pub(super) double_clicks: bool,
    pub(super) dpi: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lending {
    Works,
    /// This queue cannot be joined.
    Refused,
    /// Our thread is stuck in it.
    Stuck,
}

pub(super) struct State {
    pub(super) windows: HashMap<Hwnd, FakeWindow>,
    /// Top-level windows from front to back.
    pub(super) order: Vec<Hwnd>,
    /// Answers about the window above another one that hold once: a window
    /// moved between two questions.
    pub(super) crossing: Vec<(Hwnd, Hwnd)>,
    pub(super) front: Option<Hwnd>,
    pub(super) guis: HashMap<u32, Gui>,
    /// These threads do not say anything about their queue.
    pub(super) silent: HashSet<u32>,
    pub(super) keys: HashSet<usize>,
    pub(super) swapped: bool,
    pub(super) cursor: Option<Point>,
    pub(super) clip: Option<Rect>,
    pub(super) activity: Option<u32>,
    pub(super) tick: u32,
    pub(super) clipboard: u32,
    /// The person types without a pause.
    pub(super) typing: bool,
    pub(super) scaled: bool,
    pub(super) pauses: Vec<Duration>,
    /// How long each sent message was allowed to take.
    pub(super) limits: Vec<(u32, Duration)>,
    pub(super) lending: Lending,
    pub(super) shield_fails: bool,
    pub(super) touched: bool,
    pub(super) shield_lost: bool,
    /// Messages and helpers, in order.
    pub(super) log: Vec<String>,
}

/// One message on its way to the program.
pub(super) struct Call {
    pub(super) how: &'static str,
    pub(super) to: Hwnd,
    pub(super) message: Message,
}

type App = Box<dyn FnMut(&Fake, &Call) -> Option<usize> + Send>;
type Later = Vec<(Instant, Box<dyn FnOnce(&Fake) + Send>)>;

#[derive(Clone)]
pub(super) struct Fake {
    state: Arc<Mutex<State>>,
    app: Arc<Mutex<Option<App>>>,
    later: Arc<Mutex<Later>>,
    events: Arc<Events>,
    pub(super) clock: Manual,
}

impl Fake {
    pub(super) fn new() -> Self {
        let registry = Arc::new(Registry::default());
        registry.set_active(true);
        Self::with(registry, Manual::new())
    }

    pub(super) fn with(registry: Arc<Registry>, clock: Manual) -> Self {
        let events = Arc::new(Events::new(registry));
        events.set_hooks(Hooks {
            foreground: true,
            focus: true,
            capture: true,
        });
        let state = State {
            windows: HashMap::new(),
            order: Vec::new(),
            crossing: Vec::new(),
            front: None,
            guis: HashMap::new(),
            silent: HashSet::new(),
            keys: HashSet::new(),
            swapped: false,
            cursor: Some([1500, 900]),
            clip: Some(area([0, 0, 1920, 1080])),
            activity: Some(77),
            tick: 5000,
            clipboard: 3,
            typing: false,
            scaled: false,
            pauses: Vec::new(),
            limits: Vec::new(),
            lending: Lending::Works,
            shield_fails: false,
            touched: false,
            shield_lost: false,
            log: Vec::new(),
        };
        Self {
            state: Arc::new(Mutex::new(state)),
            app: Arc::default(),
            later: Arc::default(),
            events,
            clock,
        }
    }

    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub(super) fn events(&self) -> &Arc<Events> {
        &self.events
    }

    /// A top-level window in front of the existing ones. Its thread is ten
    /// times its process number.
    pub(super) fn window(&self, hwnd: Hwnd, pid: u32, rect: [i32; 4]) {
        let mut state = self.state();
        state.windows.insert(hwnd, plain(pid, None, rect));
        state.order.insert(0, hwnd);
        state.guis.entry(pid * 10).or_default();
        state.guis.entry(0).or_default();
    }

    pub(super) fn child(&self, hwnd: Hwnd, parent: Hwnd, rect: [i32; 4]) {
        let pid = self.state().windows[&parent].pid;
        self.state().windows.insert(hwnd, plain(pid, Some(parent), rect));
    }

    pub(super) fn change(&self, hwnd: Hwnd, change: impl FnOnce(&mut FakeWindow)) {
        change(self.state().windows.get_mut(&hwnd).unwrap());
    }

    pub(super) fn gui<T>(&self, thread: u32, change: impl FnOnce(&mut Gui) -> T) -> T {
        change(self.state().guis.entry(thread).or_default())
    }

    /// How the program reacts. `None` is no answer, or a full queue.
    pub(super) fn app(&self, app: impl FnMut(&Fake, &Call) -> Option<usize> + Send + 'static) {
        *self.app.lock().unwrap() = Some(Box::new(app));
    }

    /// What the program does with a posted message once it gets to it. A sent
    /// message is answered before.
    pub(super) fn later(&self, after: Duration, act: impl FnOnce(&Fake) + Send + 'static) {
        let due = self.clock.now() + after;
        self.later.lock().unwrap().push((due, Box::new(act)));
    }

    /// Lets time pass, also for the program.
    pub(super) fn pass(&self, time: Duration) {
        self.clock.advance(time);
        let now = self.clock.now();
        let all = std::mem::take(&mut *self.later.lock().unwrap());
        let (due, rest): (Later, Later) = all.into_iter().partition(|(due, _)| *due <= now);
        self.later.lock().unwrap().extend(rest);
        for (_, act) in due {
            act(self);
        }
    }

    /// The program takes or releases the mouse, and Windows reports it.
    pub(super) fn capture(&self, thread: u32, window: Option<Hwnd>) {
        let old = self.gui(thread, |gui| std::mem::replace(&mut gui.capture, window));
        if let Some(old) = old {
            self.events.handle(self, CAPTURE_END, old, thread);
        }
        if let Some(new) = window {
            self.events.handle(self, CAPTURE_START, new, thread);
        }
    }

    pub(super) fn bring_to_front(&self, window: Hwnd) {
        {
            let mut state = self.state();
            state.front = Some(window);
            state.order.retain(|other| *other != window);
            state.order.insert(0, window);
            state.guis.entry(0).or_default().active = Some(window);
            let thread = state.windows[&window].thread;
            state.guis.entry(thread).or_default().active = Some(window);
        }
        self.events.handle(self, FOREGROUND, window, 0);
    }

    pub(super) fn note(&self, line: impl Into<String>) {
        self.state().log.push(line.into());
    }

    /// Everything that happened, except messages that only wait or ask.
    pub(super) fn log(&self) -> Vec<String> {
        let asks = |line: &&String| {
            [" null ", " class ", " selection "]
                .iter()
                .any(|name| line.contains(name))
        };
        let state = self.state();
        state.log.iter().filter(|line| !asks(line)).cloned().collect()
    }

    fn deliver(&self, how: &'static str, to: Hwnd, message: Message) -> Option<usize> {
        let [x, y] = [message.lparam as i16, (message.lparam >> 16) as i16];
        let name = match message.id {
            0 => "null",
            0x1f => "cancel",
            0x3d => "class",
            0xb0 => "selection",
            0x100 => "keydown",
            0x101 => "keyup",
            0x200 => "move",
            0x201 => "left",
            0x202 => "left-up",
            0x203 => "left-again",
            0x204 => "right",
            0x205 => "right-up",
            0x20a => "wheel",
            0x20e => "hwheel",
            _ => "other",
        };
        self.note(format!(
            "{how} {name} {} {} {x},{y}",
            to.0, message.wparam as isize as i32
        ));
        // Not locked while it runs: it may look at the desktop or change it.
        let app = self.app.lock().unwrap().take();
        let Some(mut app) = app else { return Some(0) };
        let answer = app(self, &Call { how, to, message });
        self.app.lock().unwrap().get_or_insert(app);
        answer
    }

    fn read<T>(&self, window: Hwnd, read: impl FnOnce(&FakeWindow) -> T) -> Option<T> {
        self.state().windows.get(&window).map(read)
    }
}

pub(super) fn area([left, top, width, height]: [i32; 4]) -> Rect {
    Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn plain(pid: u32, parent: Option<Hwnd>, rect: [i32; 4]) -> FakeWindow {
    FakeWindow {
        pid,
        thread: pid * 10,
        parent,
        rect: area(rect),
        class: "App".into(),
        base: "App".into(),
        visible: true,
        enabled: true,
        minimised: false,
        cloaked: Some(false),
        protected: Some(false),
        permitted: Some(true),
        double_clicks: true,
        dpi: 96,
    }
}

impl Win32 for Fake {
    fn exists(&self, window: Hwnd) -> bool {
        self.state().windows.contains_key(&window)
    }
    fn owner(&self, window: Hwnd) -> (u32, u32) {
        self.read(window, |w| (w.pid, w.thread)).unwrap_or_default()
    }
    fn inside(&self, root: Hwnd, window: Hwnd) -> bool {
        window == root
            || self
                .read(window, |w| w.parent)
                .flatten()
                .is_some_and(|parent| self.inside(root, parent))
    }
    fn root(&self, window: Hwnd) -> Option<Hwnd> {
        match self.read(window, |w| w.parent)? {
            Some(parent) => self.root(parent),
            None => Some(window),
        }
    }
    fn above(&self, window: Hwnd) -> Option<Hwnd> {
        let mut state = self.state();
        if let Some(nth) = state.crossing.iter().position(|(below, _)| *below == window) {
            return Some(state.crossing.remove(nth).1);
        }
        let place = state.order.iter().position(|other| *other == window)?;
        place.checked_sub(1).map(|place| state.order[place])
    }
    fn has_child(&self, window: Hwnd) -> bool {
        self.state().windows.values().any(|other| other.parent == Some(window))
    }
    fn visible(&self, window: Hwnd) -> bool {
        self.read(window, |w| w.visible).unwrap_or(false)
    }
    fn enabled(&self, window: Hwnd) -> bool {
        self.read(window, |w| w.enabled).unwrap_or(false)
    }
    fn minimised(&self, window: Hwnd) -> bool {
        self.read(window, |w| w.minimised).unwrap_or(false)
    }
    fn cloaked(&self, window: Hwnd) -> Option<bool> {
        self.read(window, |w| w.cloaked).flatten()
    }
    fn on_display(&self, window: Hwnd) -> bool {
        self.read(window, |w| w.rect.right > 0 && w.rect.left < 1920)
            .unwrap_or(false)
    }
    fn protected(&self, window: Hwnd) -> Option<bool> {
        self.read(window, |w| w.protected).flatten()
    }
    fn permitted(&self, window: Hwnd) -> Option<bool> {
        self.read(window, |w| w.permitted).flatten()
    }
    fn dpi(&self, window: Hwnd) -> u32 {
        self.read(window, |w| w.dpi).unwrap_or(0)
    }
    fn class(&self, window: Hwnd) -> Option<String> {
        self.read(window, |w| w.class.clone())
    }
    fn base_class(&self, window: Hwnd) -> Option<String> {
        self.read(window, |w| w.base.clone())
    }
    fn unicode(&self, window: Hwnd) -> bool {
        self.exists(window)
    }
    fn double_clicks(&self, window: Hwnd) -> bool {
        self.read(window, |w| w.double_clicks).unwrap_or(false)
    }
    fn rect(&self, window: Hwnd) -> Option<Rect> {
        self.read(window, |w| w.rect)
    }
    fn client(&self, window: Hwnd) -> Option<Point> {
        self.read(window, |w| [w.rect.right - w.rect.left, w.rect.bottom - w.rect.top])
    }
    fn to_client(&self, window: Hwnd, [x, y]: Point) -> Option<Point> {
        self.read(window, |w| [x - w.rect.left, y - w.rect.top])
    }
    fn child_at(&self, window: Hwnd, [x, y]: Point) -> Option<Hwnd> {
        let state = self.state();
        let parent = state.windows.get(&window)?.rect;
        let point = [x + parent.left, y + parent.top];
        let hit = |(hwnd, w): (&Hwnd, &FakeWindow)| {
            (w.parent == Some(window) && w.visible && w.rect.contains(point)).then_some(*hwnd)
        };
        state.windows.iter().find_map(hit).or(Some(window))
    }
    fn logical(&self, _: Hwnd, _: Hwnd, screen: Point) -> Option<(Point, bool)> {
        Some((screen, self.state().scaled))
    }
    fn foreground(&self) -> Option<Hwnd> {
        self.state().front
    }
    fn gui(&self, thread: u32) -> Option<Gui> {
        let state = self.state();
        let gui = state
            .guis
            .get(&thread)
            .filter(|_| !state.silent.contains(&thread))
            .copied()?;
        // The queue in front always knows its active window.
        let active = if thread == 0 {
            gui.active.or(state.front)
        } else {
            gui.active
        };
        Some(Gui { active, ..gui })
    }
    fn cursor(&self) -> Option<Point> {
        self.state().cursor
    }
    fn clip(&self) -> Option<Rect> {
        self.state().clip
    }
    fn window_at(&self, screen: Point) -> Option<Hwnd> {
        let state = self.state();
        state.order.iter().copied().find(|hwnd| {
            state
                .windows
                .get(hwnd)
                .is_some_and(|w| w.visible && w.rect.contains(screen))
        })
    }
    fn key_down(&self, key: usize) -> bool {
        self.state().keys.contains(&key)
    }
    fn swapped(&self) -> bool {
        self.state().swapped
    }
    fn activity(&self) -> Option<u32> {
        let mut state = self.state();
        if state.typing {
            state.activity = Some(state.tick);
        }
        state.activity
    }
    fn tick(&self) -> u32 {
        self.state().tick
    }
    fn clipboard(&self) -> u32 {
        self.state().clipboard
    }
    fn send(&self, window: Hwnd, message: Message, limit: Duration) -> Option<usize> {
        self.state().limits.push((message.id, limit));
        self.deliver("send", window, message)
    }
    fn post(&self, window: Hwnd, message: Message) -> bool {
        self.deliver("post", window, message).is_some()
    }
    fn notify(&self, window: Hwnd, message: Message) -> bool {
        self.deliver("notify", window, message).is_some()
    }
    fn post_thread(&self, thread: u32, message: Message) -> bool {
        self.deliver("mark", Hwnd(thread as isize), message).is_some()
    }
    fn drain(&self, _: Duration) {}
    fn pause(&self, time: Duration) {
        let mut state = self.state();
        state.pauses.push(time);
        state.tick += 1;
        drop(state);
        self.pass(time);
    }
}

struct Lent {
    fake: Fake,
    applied: bool,
    released_capture: bool,
    left: bool,
}

impl Borrowed for Lent {
    fn applied(&self) -> bool {
        self.applied
    }
    fn confirm(&mut self, request: &Request) -> Result<()> {
        request.check()?;
        match self.applied && self.fake.state().lending != Lending::Stuck {
            true => Ok(()),
            false => Err(Failure::new(Code::InputUnavailable, "lost")),
        }
    }
    fn release(&mut self, exposed: Option<Arc<Token>>) -> Result<()> {
        if std::mem::take(&mut self.applied) {
            self.fake.note("give back");
        }
        if let Some(window) = exposed.and_then(|token| token.window()) {
            self.fake.note("let go");
            let thread = self.fake.owner(window).1;
            self.fake.capture(thread, None);
            self.released_capture = true;
        }
        Ok(())
    }
    fn released_capture(&self) -> bool {
        self.released_capture
    }
    fn end(&mut self) -> bool {
        if !std::mem::replace(&mut self.left, true) {
            let _ = self.release(None);
            self.fake.note("leave");
        }
        self.fake.state().lending != Lending::Stuck
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        self.end();
    }
}

struct Cover {
    fake: Fake,
    closed: bool,
}

impl Shield for Cover {
    fn touched(&self) -> bool {
        self.fake.state().touched
    }
    fn lost(&self) -> bool {
        self.fake.state().shield_lost
    }
    fn close(&mut self) -> bool {
        if !std::mem::replace(&mut self.closed, true) {
            self.fake.note("uncover");
        }
        true
    }
}

impl Drop for Cover {
    fn drop(&mut self) {
        self.close();
    }
}

impl Helpers for Fake {
    fn borrow(&self, loan: Loan, _: &Arc<Events>, _: Duration) -> Result<Option<Box<dyn Borrowed>>> {
        let lending = self.state().lending;
        self.note(format!("borrow {:?}", loan.button));
        self.pass(Duration::from_millis(1));
        match lending {
            Lending::Refused => Ok(None),
            Lending::Stuck => Err(Failure::new(Code::ExecutionUnknown, "stuck")),
            Lending::Works => Ok(Some(Box::new(Lent {
                fake: self.clone(),
                applied: loan.button.is_some(),
                released_capture: false,
                left: false,
            }))),
        }
    }

    fn uncapture(&self, loan: Loan, _: Duration) -> Result<()> {
        self.note(format!("uncapture {}", loan.window.0));
        if self.gui(loan.thread, |gui| gui.capture) == Some(loan.window) && self.state().lending != Lending::Refused {
            self.capture(loan.thread, None);
        }
        Ok(())
    }

    fn shield(&self, _: &Window, _: Duration, stop: &mut dyn FnMut() -> Result<()>) -> Result<Box<dyn Shield>> {
        stop()?;
        if self.state().shield_fails {
            return Err(Failure::new(Code::InputUnavailable, "no shield"));
        }
        self.note("cover");
        Ok(Box::new(Cover {
            fake: self.clone(),
            closed: false,
        }))
    }
}
