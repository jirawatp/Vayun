//! The compositor's part of a picture on a graphics card that only counts, for
//! a window whose content follows a script on a clock that only moves when
//! somebody waits.
use super::{super::tests::*, *};
use crate::desktop_driver::{
    capture::{display, fake::Glass, worker::Worker, Eyes, State},
    directory::system::fake::Fake,
    request::{fake::Manual, Clock},
    screen::{Desktop, Layout, Lease},
};
use std::{
    collections::VecDeque,
    rc::Rc,
    sync::{Mutex, MutexGuard},
    time::Instant,
};

const MS: Duration = Duration::from_millis(1);
/// From the start of a capture to its first frame, and from the start of a
/// copy to its pixels.
const FIRST: Duration = Duration::from_millis(20);
const COPY: Duration = Duration::from_millis(3);

/// Everything that was made or done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Made {
    devices: u32,
    captures: u32,
    runs: u32,
    memories: u32,
    frames: u32,
    copies: u32,
}

struct Desk {
    clock: Manual,
    made: Made,
    /// What the window shows now, as one grey for all of it.
    shade: u8,
    size: [u32; 2],
    /// Captures that exist now.
    open: Vec<Pool>,
    opened_at: Vec<Instant>,
    ran_at: Vec<Instant>,
    /// Windows tells nobody about a frame.
    mute: bool,
    /// The window is gone.
    ended: bool,
    /// The window sends nothing.
    silent: bool,
    lost: bool,
}

/// The buffers of one capture. A frame that finds both of them full is lost.
struct Pool {
    id: u32,
    runs: bool,
    bell: Bell,
    waiting: VecDeque<Shot>,
    taken: usize,
}

impl Desk {
    fn pool(&mut self, id: u32) -> Option<&mut Pool> {
        self.open.iter_mut().find(|pool| pool.id == id)
    }

    /// Every running capture, or only this one, gets a frame.
    fn send(&mut self, only: Option<u32>) {
        let shot = Shot {
            shade: self.shade,
            size: self.size,
        };
        if self.silent {
            return;
        }
        let to = |pool: &&mut Pool| pool.runs && only.is_none_or(|id| id == pool.id);
        for pool in self.open.iter_mut().filter(to) {
            if pool.waiting.len() + pool.taken < 2 {
                pool.waiting.push_back(shot);
                if !self.mute {
                    pool.bell.ring();
                }
            }
        }
    }
}

/// Takes up a buffer until it is dropped.
struct Frame {
    shot: Shot,
    card: Card,
    of: u32,
}

impl Drop for Frame {
    fn drop(&mut self) {
        if let Some(pool) = self.card.desk().pool(self.of) {
            pool.taken -= 1;
        }
    }
}

#[derive(Clone, Copy)]
struct Shot {
    shade: u8,
    size: [u32; 2],
}

#[derive(Clone)]
struct Card(Arc<Mutex<Desk>>);

struct Memory {
    shot: Option<Shot>,
    ready: Arc<Mutex<bool>>,
    size: [u32; 2],
}

struct Capture {
    card: Card,
    id: u32,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.card.desk().open.retain(|pool| pool.id != self.id);
    }
}

impl Card {
    fn new(clock: &Manual) -> Self {
        Self(Arc::new(Mutex::new(Desk {
            clock: clock.clone(),
            made: Made::default(),
            shade: 1,
            size: AREA.size().unwrap(),
            open: Vec::new(),
            opened_at: Vec::new(),
            ran_at: Vec::new(),
            mute: false,
            ended: false,
            silent: false,
            lost: false,
        })))
    }

    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.0.lock().unwrap()
    }

    /// Captures that exist now, and those of them that run.
    fn open(&self) -> [usize; 2] {
        let desk = self.desk();
        let running = desk.open.iter().filter(|pool| pool.runs);
        [desk.open.len(), running.count()]
    }

    /// Captures so far, and those of them that ran.
    fn captures(&self) -> (u32, u32) {
        let made = self.desk().made;
        (made.captures, made.runs)
    }

    /// From this moment on the window has this shade.
    fn draws(&self, after: Duration, shade: u8) {
        let card = self.clone();
        let clock = self.desk().clock.clone();
        clock.after(after, move || {
            let mut desk = card.desk();
            desk.shade = shade;
            desk.send(None);
        });
    }

    fn close(&self) {
        let mut desk = self.desk();
        desk.ended = true;
        desk.open.iter().for_each(|pool| pool.bell.ring());
    }

    fn scene(&self, mut scene: Scene) -> Scene {
        let (card, surface) = (self.clone(), scene.glass.clone());
        scene.see(Box::new(move || {
            Ok(Box::new(Compositor::new(card.clone(), Arc::new(surface.clone()))))
        }));
        scene
    }

    /// The same with a thread that gives everything back after this pause.
    fn resting(&self, scene: &mut Scene, idle: Duration) {
        let (card, place) = (self.clone(), scene.glass.clone());
        let surface: Arc<dyn Surface> = Arc::new(place.clone());
        let make = move || Ok(Box::new(Compositor::new(card.clone(), Arc::new(place.clone()))) as Box<dyn Source>);
        scene.cx.capture = State(Some(Eyes {
            worker: Worker::resting(surface.clone(), Box::new(make), idle),
            surface,
        }));
    }
}

impl Graphics for Card {
    type Item = ();
    type Device = ();
    type Capture = Capture;
    type Frame = Frame;
    type Memory = Memory;

    fn window(&self, _: Hwnd) -> Result<()> {
        Ok(())
    }
    fn display(&self, area: Rect) -> Result<((), Rect)> {
        Ok(((), area))
    }
    fn size(&self, (): &()) -> Result<[u32; 2]> {
        Ok(self.desk().size)
    }
    fn device(&self) -> Result<()> {
        let mut desk = self.desk();
        desk.made.devices += 1;
        desk.lost = false;
        Ok(())
    }
    fn alive(&self, (): &()) -> bool {
        !self.desk().lost
    }
    fn open(&self, (): &(), (): &(), _: [u32; 2], bell: Bell) -> Result<Capture> {
        let mut desk = self.desk();
        if desk.lost {
            return Err(FAILED);
        }
        desk.made.captures += 1;
        let id = desk.made.captures;
        desk.open.push(Pool {
            id,
            runs: false,
            bell,
            waiting: VecDeque::new(),
            taken: 0,
        });
        let now = desk.clock.now();
        desk.opened_at.push(now);
        Ok(Capture { card: self.clone(), id })
    }
    fn run(&self, capture: &Capture) -> Result<()> {
        let mut desk = self.desk();
        desk.made.runs += 1;
        assert!(!std::mem::replace(&mut desk.pool(capture.id).unwrap().runs, true));
        let now = desk.clock.now();
        desk.ran_at.push(now);
        let (card, id) = (self.clone(), capture.id);
        desk.clock.after(FIRST, move || card.desk().send(Some(id)));
        Ok(())
    }
    fn ended(&self, _: &Capture) -> bool {
        self.desk().ended
    }
    fn next(&self, capture: &Capture) -> Result<Option<Frame>> {
        let mut desk = self.desk();
        let pool = desk.pool(capture.id).unwrap();
        let Some(shot) = pool.waiting.pop_front() else {
            return Ok(None);
        };
        pool.taken += 1;
        desk.made.frames += 1;
        Ok(Some(Frame {
            shot,
            card: self.clone(),
            of: capture.id,
        }))
    }
    fn content(&self, frame: &Frame) -> Result<Option<[u32; 2]>> {
        Ok(Some(frame.shot.size))
    }
    fn memory(&self, (): &(), size: [u32; 2]) -> Result<Memory> {
        self.desk().made.memories += 1;
        Ok(Memory {
            shot: None,
            ready: Arc::default(),
            size,
        })
    }
    fn copy(&self, (): &(), memory: &mut Memory, frame: &Frame) -> Result<()> {
        let mut desk = self.desk();
        desk.made.copies += 1;
        memory.shot = Some(frame.shot);
        memory.ready = Arc::default();
        let ready = memory.ready.clone();
        desk.clock.after(COPY, move || *ready.lock().unwrap() = true);
        Ok(())
    }
    fn rows<T>(
        &self,
        (): &(),
        memory: &mut Memory,
        read: impl FnOnce(&mut dyn Iterator<Item = &[u8]>) -> T,
    ) -> Result<Option<T>> {
        if !*memory.ready.lock().unwrap() {
            return Ok(None);
        }
        let shade = memory.shot.unwrap().shade;
        let line = [shade, shade, shade, 255].repeat(memory.size[0] as usize);
        Ok(Some(read(&mut (0..memory.size[1]).map(|_| &line[..]))))
    }
}

/// The grey of a picture that has only one.
fn shade(reply: &serde_json::Value) -> u8 {
    let (_, bytes) = unpacked(reply);
    assert!(bytes.iter().all(|byte| *byte == bytes[0]));
    bytes[0]
}

fn stage() -> (Card, Scene) {
    let scene = Scene::blind();
    let card = Card::new(&scene.clock);
    let scene = card.scene(scene);
    (card, scene)
}

#[test]
fn ten_pictures_of_a_quiet_window() {
    let (card, mut scene) = stage();
    for _ in 0..10 {
        assert_eq!(shade(&scene.take(1280).unwrap()), 1);
    }
    let waits = scene.clock.waits();
    assert_eq!(
        card.desk().made,
        Made {
            devices: 1,
            captures: 10,
            runs: 10,
            memories: 1,
            frames: 10,
            copies: 10,
        }
    );
    // One wait for the frame and two looks for its pixels, for each picture.
    assert_eq!((waits.len(), waits.iter().sum()), (30, 240 * MS));
    assert_eq!(card.open(), [0, 0]);
}

#[test]
fn ten_pictures_while_the_window_changes_its_size() {
    let (card, mut scene) = stage();
    for turn in 0..10 {
        let size = AREA.size().unwrap();
        card.desk().size = size;
        if turn % 2 == 0 {
            assert!(scene.take(1280).unwrap()["image"]["png"].is_string());
            continue;
        }
        let other = card.clone();
        scene.clock.after(5 * MS, move || other.desk().size[0] += 1);
        assert_eq!(scene.miss(), CHANGED.detail);
    }
    assert_eq!(card.desk().made.devices, 1, "the window's fault, not the device's");
}

const LIMIT: Duration = Duration::from_secs(6);

/// Global input, a pause of the client, then a picture.
fn click_and_take(scene: &mut Scene) -> Result<serde_json::Value> {
    let request = scene.clock.request(LIMIT).0;
    scene.cx.last_input.note(&request);
    scene.clock.advance(100 * MS);
    scene.take_with(1280, &request)
}

#[test]
fn ten_pictures_after_input_open_their_captures_during_the_wait() {
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    for _ in 0..10 {
        let start = scene.clock.now();
        click_and_take(&mut scene).unwrap();
        let settled = start + 500 * MS;
        assert!(*card.desk().opened_at.last().unwrap() < settled);
        assert!(scene.clock.now() >= settled + FIRST, "no frame from the wait");
    }
    let made = card.desk().made;
    assert_eq!((made.devices, made.captures, made.runs), (1, 11, 11));
    assert_eq!(card.open(), [0, 0]);
}

#[test]
fn a_capture_from_before_the_window_changed_its_size_is_not_used() {
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    let wide = Rect {
        right: AREA.right + 9,
        ..AREA
    };
    let (other, glass) = (card.clone(), scene.glass.clone());
    scene.clock.after(300 * MS, move || {
        other.desk().size = wide.size().unwrap();
        glass.facts().bounds = Some(wide);
    });
    let reply = click_and_take(&mut scene).unwrap();
    assert_eq!(reply["image"]["width"], 309);
    assert_eq!(card.captures(), (3, 2));
}

#[test]
fn nothing_is_opened_or_stays_open_for_a_window_that_may_not_be_pictured() {
    type Change = fn(&Glass, &Fake);
    let changes: [(Change, bool); 5] = [
        (|glass, _| glass.facts().protected = Some(true), true),
        (|glass, _| glass.facts().minimized = true, true),
        (|_, fake| fake.change(WINDOW, |window| window.visible = false), true),
        (|_, fake| fake.change(WINDOW, |window| window.cloaked = None), true),
        (|_, fake| fake.destroy(WINDOW), false),
    ];
    // Before the wait or during it, after any input or after a message. The
    // message has its effect, so its wait ends early, and the checks refuse.
    let turns = [(false, false), (true, false), (false, true), (true, true)];
    for ((change, reply), (during, message)) in changes.into_iter().flat_map(|c| turns.map(|t| (c, t))) {
        let (card, mut scene) = stage();
        scene.take(1280).unwrap();
        scene.clock.advance(MS);
        let request = scene.clock.request(LIMIT).0;
        match message {
            true => scene.cx.last_input.note_message(&request),
            false => scene.cx.last_input.note(&request),
        }
        let start = scene.clock.now();
        let (glass, fake) = (scene.glass.clone(), scene.fake.clone());
        if during {
            scene.clock.after(40 * MS, move || change(&glass, &fake));
        } else {
            change(&glass, &fake);
        }
        card.draws(50 * MS, 2);
        let taken = scene.take_with(1280, &request);
        assert_eq!(taken.is_ok(), reply);
        assert!(taken.is_err() || taken.unwrap()["image"]["png"].is_null());
        soon("closed", || card.open() == [0, 0]);
        let look = during && message;
        let wait = if look { 50 + 84 } else { 500 };
        assert_eq!(scene.clock.now() - start, wait * MS);
        let (during, look) = (u32::from(during), u32::from(look));
        assert_eq!(card.captures(), (1 + during + look, 1 + look));
    }
}

/// A picture, a message to the window and another picture. The answer is how
/// long the second one waited before its capture ran, and its shade.
fn step(card: &Card, scene: &mut Scene, script: impl FnOnce(&Card)) -> (u128, u8) {
    scene.take(1280).unwrap();
    scene.clock.advance(MS);
    let request = scene.clock.request(LIMIT).0;
    scene.cx.last_input.note_message(&request);
    let start = scene.clock.now();
    script(card);
    let reply = scene.take_with(1280, &request).unwrap();
    assert_eq!(card.open(), [0, 0]);
    let ran = *card.desk().ran_at.last().unwrap();
    ((ran - start).as_millis(), shade(&reply))
}

#[test]
fn the_wait_after_a_message_ends_when_the_window_shows_an_effect_and_is_quiet() {
    // When it draws and what, then the wait and what the picture shows. Four
    // milliseconds go into reading the frame that is compared.
    type Case = (&'static [(u32, u8)], u128, u8);
    let cases: [Case; 9] = [
        (&[(40, 2)], 124, 2),
        // Drawn before anybody looked.
        (&[(0, 2)], 104, 2),
        (&[(40, 2), (100, 3)], 184, 3),
        // Too late to be quiet before the end.
        (&[(450, 2)], 500, 2),
        (&[], 500, 1),
        // It only flickered: a button that was pressed and let go.
        (&[(40, 2), (90, 1)], 500, 1),
        (&[(40, 2), (90, 1), (300, 2)], 384, 2),
        // New frames that show nothing new.
        (&[(40, 1), (200, 1)], 500, 1),
        // What comes later is in the picture too.
        (&[(40, 2), (130, 3)], 124, 3),
    ];
    for (draws, wait, shade) in cases {
        let (card, mut scene) = stage();
        let script = |card: &Card| draws.iter().for_each(|(at, shade)| card.draws(*at * MS, *shade));
        assert_eq!(step(&card, &mut scene, script), (wait, shade), "{draws:?}");
        assert_eq!(card.desk().made.devices, 1);
    }
}

#[test]
fn a_window_that_never_rests_gets_the_whole_wait() {
    let (card, mut scene) = stage();
    let (wait, _) = step(&card, &mut scene, |card| {
        (0..60).for_each(|n| card.draws(n * 16 * MS, 2 + n as u8));
    });
    assert_eq!(wait, 500);
    // Compared to nothing: it never was quiet.
    assert_eq!(card.desk().made.copies, 2);
}

#[test]
fn without_the_calls_of_windows_the_wait_is_whole() {
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    let (wait, shade) = step(&card, &mut scene, |card| {
        card.desk().mute = true;
        card.draws(40 * MS, 2);
    });
    assert_eq!((wait, shade), (500, 2));
}

#[test]
fn only_a_picture_of_this_window_from_before_the_message_can_end_the_wait() {
    let changed = |card: &Card, scene: &mut Scene, request: &Request| {
        let start = scene.clock.now();
        card.draws(40 * MS, 2);
        scene.take_with(1280, request).unwrap();
        let ran = *card.desk().ran_at.last().unwrap();
        (ran - start).as_millis()
    };
    // Other input that is not half a second old.
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    scene.clock.advance(MS);
    let request = scene.clock.request(LIMIT).0;
    scene.cx.last_input.note(&request);
    scene.clock.advance(300 * MS);
    scene.cx.last_input.note_message(&request);
    assert_eq!(changed(&card, &mut scene, &request), 500);
    // The last picture showed a display.
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    let request = scene.clock.request(LIMIT).0;
    let (name, area) = scene.cx.desktop.layout().unwrap().displays[0].clone();
    card.desk().size = area.size().unwrap();
    let reply = display::whole(&mut scene.cx, &name, 1280, &request).unwrap();
    assert!(reply["image"]["png"].is_string());
    card.desk().size = AREA.size().unwrap();
    scene.clock.advance(MS);
    scene.cx.last_input.note_message(&request);
    assert_eq!(changed(&card, &mut scene, &request), 500);
    // There was none at all since the device was made.
    let (card, mut scene) = stage();
    let request = scene.clock.request(LIMIT).0;
    scene.cx.last_input.note_message(&request);
    assert_eq!(changed(&card, &mut scene, &request), 500);
}

#[test]
fn a_second_picture_after_the_same_message_waits_for_the_rest_of_the_time() {
    let (card, mut scene) = stage();
    let sent = scene.clock.now() + FIRST + 4 * MS + MS;
    assert_eq!(step(&card, &mut scene, |card| card.draws(40 * MS, 2)), (124, 2));
    let request = scene.clock.request(LIMIT).0;
    scene.take_with(1280, &request).unwrap();
    assert_eq!(*card.desk().ran_at.last().unwrap(), sent + 500 * MS);
}

#[test]
fn a_window_that_changes_its_size_gets_the_whole_wait_and_a_new_capture() {
    let (card, mut scene) = stage();
    let wide = Rect {
        right: AREA.right + 9,
        ..AREA
    };
    let glass = scene.glass.clone();
    let (wait, shade) = step(&card, &mut scene, |card| {
        let other = card.clone();
        let clock = card.desk().clock.clone();
        clock.after(39 * MS, move || {
            other.desk().size = wide.size().unwrap();
            glass.facts().bounds = Some(wide);
        });
        card.draws(40 * MS, 2);
    });
    assert_eq!((wait, shade), (500, 2));
    assert_eq!(card.desk().made.devices, 1);
}

#[test]
fn a_window_that_closes_during_the_wait_is_refused_after_it() {
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    scene.clock.advance(MS);
    let request = scene.clock.request(LIMIT).0;
    scene.cx.last_input.note_message(&request);
    let start = scene.clock.now();
    let (other, fake) = (card.clone(), scene.fake.clone());
    scene.clock.after(60 * MS, move || {
        fake.destroy(WINDOW);
        other.close();
    });
    let failure = scene.take_with(1280, &request).unwrap_err();
    assert_eq!(failure.code, Code::StaleTarget);
    assert_eq!(scene.clock.now() - start, 500 * MS);
    soon("closed", || card.open() == [0, 0]);
    assert_eq!(card.captures().1, 2, "no picture was begun");
}

#[test]
fn a_stop_ends_the_look_at_once_and_nothing_runs_when_it_is_answered() {
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    scene.clock.advance(MS);
    let (request, cancel) = scene.clock.request(LIMIT);
    scene.cx.last_input.note_message(&request);
    let start = scene.clock.now();
    scene.clock.cancel_after(60 * MS, &cancel);
    let failure = scene.take_with(1280, &request).unwrap_err();
    assert_eq!(failure.code, Code::Cancelled);
    assert_eq!(card.open(), [0, 0]);
    assert_eq!(scene.clock.now() - start, 60 * MS);
}

#[test]
fn ten_pictures_after_messages_that_each_change_the_window() {
    let (card, mut scene) = stage();
    let mut waited = 0;
    for turn in 0..10 {
        let (wait, shade) = step(&card, &mut scene, |card| card.draws(40 * MS, turn + 2));
        assert_eq!(shade, turn + 2);
        waited += wait;
        scene.clock.advance(500 * MS);
    }
    assert_eq!(waited, 1240, "it was 5000 when the wait could not end early");
    // For each message one picture before it, one after it and the look.
    let made = Made {
        devices: 1,
        captures: 30,
        runs: 30,
        memories: 1,
        frames: 40,
        copies: 30,
    };
    assert_eq!(card.desk().made, made);
}

#[test]
fn the_digest_sees_every_pixel_and_no_alpha() {
    let rows = |change: Option<(usize, u8)>| {
        let mut bytes: Vec<u8> = (0..3 * 44).map(|n| n as u8).collect();
        if let Some((at, to)) = change {
            bytes[at] = to;
        }
        digest(&mut bytes.chunks(44))
    };
    let same = rows(None);
    assert_eq!(rows(None), same);
    for at in 0..3 * 44 {
        assert_eq!(rows(Some((at, 200))) == same, at % 4 == 3, "{at}");
    }
}

/// The person locks the screen during the wait.
struct Locking(Rc<dyn Desktop>, Manual, Instant);

impl Desktop for Locking {
    fn interactive(&self) -> bool {
        self.1.now() < self.2 && self.0.interactive()
    }
    fn asleep(&self) -> bool {
        self.0.asleep()
    }
    fn layout(&self) -> Result<Layout> {
        self.0.layout()
    }
    fn lease(&self, _: &Request) -> Result<Box<dyn Lease>> {
        panic!("a picture needs no input")
    }
}

#[test]
fn a_screen_that_locks_during_the_wait_is_not_read() {
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    let at = scene.clock.now() + 200 * MS;
    scene.cx.desktop = Rc::new(Locking(scene.cx.desktop.clone(), scene.clock.clone(), at));
    let failure = click_and_take(&mut scene).unwrap_err();
    assert_eq!(failure.code, Code::DesktopUnavailable);
    soon("closed", || card.open() == [0, 0]);
    assert_eq!(card.desk().made.runs, 1);

    // The effect of a message ends the wait, and the lock is seen after it.
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    scene.clock.advance(MS);
    let request = scene.clock.request(LIMIT).0;
    scene.cx.last_input.note_message(&request);
    let at = scene.clock.now() + 60 * MS;
    scene.cx.desktop = Rc::new(Locking(scene.cx.desktop.clone(), scene.clock.clone(), at));
    card.draws(50 * MS, 2);
    let failure = scene.take_with(1280, &request).unwrap_err();
    assert_eq!(failure.code, Code::DesktopUnavailable);
    soon("closed", || card.open() == [0, 0]);
    assert_eq!(card.desk().made.runs, 2, "the look, but no picture");
}

#[test]
fn a_stop_during_the_wait_closes_what_was_opened() {
    let (card, mut scene) = stage();
    scene.take(1280).unwrap();
    let (request, cancel) = scene.clock.request(LIMIT);
    scene.cx.last_input.note(&request);
    scene.clock.cancel_after(200 * MS, &cancel);
    let failure = scene.take_with(1280, &request).unwrap_err();
    assert_eq!(failure.code, Code::Cancelled);
    soon("closed", || card.open() == [0, 0]);
    assert_eq!(card.captures(), (2, 1));
}

#[test]
fn memory_of_another_size_is_made_again() {
    let (card, mut scene) = stage();
    for (turn, wide) in [0, 0, 7, 7, 0].into_iter().enumerate() {
        let area = Rect {
            right: AREA.right + wide,
            ..AREA
        };
        scene.glass.facts().bounds = Some(area);
        card.desk().size = area.size().unwrap();
        card.desk().shade = turn as u8;
        let reply = scene.take(1280).unwrap();
        assert_eq!(reply["image"]["width"], 300 + wide);
        assert_eq!(shade(&reply), turn as u8, "never the picture before");
    }
    assert_eq!(card.desk().made.memories, 3);
}

#[test]
fn a_frame_is_seen_when_it_arrives_and_also_if_nobody_tells() {
    let (card, mut scene) = stage();
    card.draws(7 * MS, 1);
    scene.take(1280).unwrap();
    assert_eq!(scene.clock.waits()[0], 7 * MS);
    // The call of Windows never comes.
    let (card, mut scene) = stage();
    card.desk().mute = true;
    scene.take(1280).unwrap();
    assert_eq!(scene.clock.waits()[0], LOOK);
}

#[test]
fn a_window_that_closes_ends_the_wait_for_its_frame() {
    let (card, mut scene) = stage();
    card.desk().silent = true;
    let closing = card.clone();
    scene.clock.after(30 * MS, move || closing.close());
    assert_eq!(scene.miss(), CLOSED.detail);
    assert_eq!(scene.clock.waits(), [30 * MS]);
    assert_eq!(card.open(), [0, 0]);
}

#[test]
fn a_device_that_may_be_lost_is_made_again() {
    let (card, mut scene) = stage();
    let devices = |card: &Card| card.desk().made.devices;
    scene.take(1280).unwrap();
    // Lost while the window also changed its size.
    let other = card.clone();
    scene.clock.after(5 * MS, move || {
        let mut desk = other.desk();
        desk.size[0] += 1;
        desk.lost = true;
    });
    assert_eq!(scene.miss(), CHANGED.detail);
    card.desk().size = AREA.size().unwrap();
    scene.take(1280).unwrap();
    assert_eq!(devices(&card), 2);
    // Lost between two pictures: this one is missed, the next one is there.
    card.desk().lost = true;
    assert_eq!(scene.miss(), FAILED.detail);
    scene.take(1280).unwrap();
    assert_eq!(devices(&card), 3);
}

#[test]
fn a_window_without_frames_keeps_the_device_once() {
    let (card, mut scene) = stage();
    card.desk().silent = true;
    assert_eq!(scene.miss(), NO_FRAME.detail);
    card.desk().silent = false;
    scene.take(1280).unwrap();
    assert_eq!(card.desk().made.devices, 1);
    card.desk().silent = true;
    for _ in 0..2 {
        assert_eq!(scene.miss(), NO_FRAME.detail);
    }
    card.desk().silent = false;
    scene.take(1280).unwrap();
    assert_eq!(card.desk().made.devices, 2, "twice in a row can be the device");
}

/// One driver serves the whole task, and the person can read a question for
/// longer than the graphics device is kept.
#[test]
fn a_driver_that_rested_starts_from_nothing_and_never_shows_an_old_picture() {
    let (card, mut scene) = stage();
    card.resting(&mut scene, Duration::from_millis(400));
    let holders = Arc::strong_count(&card.0);
    let rested = || soon("the device is gone", || Arc::strong_count(&card.0) == holders);
    let mut turn = 1;
    for (first, wait) in [(false, 500), (true, 124)] {
        assert_eq!(shade(&scene.take(1280).unwrap()), turn);
        rested();
        turn += 1;
        let ran = if first {
            // The client looks once more right before an input, so the wait has something to compare with.
            step(&card, &mut scene, |card| card.draws(40 * MS, turn))
        } else {
            // Nothing is left of the picture, so the wait is whole.
            let request = scene.clock.request(LIMIT).0;
            scene.cx.last_input.note_message(&request);
            let start = scene.clock.now();
            card.draws(40 * MS, turn);
            let reply = scene.take_with(1280, &request).unwrap();
            let ran = *card.desk().ran_at.last().unwrap();
            ((ran - start).as_millis(), shade(&reply))
        };
        assert_eq!(ran, (wait, turn));
        rested();
        scene.clock.advance(500 * MS);
    }
    assert_eq!(card.desk().made.devices, 4, "one for each time it had rested");
    assert_eq!(card.open(), [0, 0]);
}

/// The picture is made smaller while the rows of the memory are read. The same
/// rows are what the next wait compares with.
#[test]
fn a_small_picture_leaves_the_whole_window_to_compare_with() {
    let (card, mut scene) = stage();
    for (turn, max) in [100, 60, 1280].into_iter().enumerate() {
        let next = turn as u8 + 2;
        let small = scene.take(max).unwrap();
        assert_eq!(unpacked(&small).0.width, max.min(300));
        scene.clock.advance(MS);
        let request = scene.clock.request(LIMIT).0;
        scene.cx.last_input.note_message(&request);
        let start = scene.clock.now();
        card.draws(40 * MS, next);
        let reply = scene.take_with(max, &request).unwrap();
        let ran = *card.desk().ran_at.last().unwrap();
        assert_eq!((ran - start, shade(&reply)), (124 * MS, next));
        assert_eq!(unpacked(&reply).0.width, max.min(300));
        scene.clock.advance(500 * MS);
    }
    let made = card.desk().made;
    assert_eq!(
        (made.devices, made.memories),
        (1, 1),
        "one memory for every size of the picture"
    );
}

/// What can happen to a window and to the graphics card around one picture.
/// Whatever the order: nothing stays open, a picture never shows what was
/// there before its capture began, and only an effect ends a wait early.
#[test]
fn many_pictures_in_any_order_leave_nothing_open_and_show_nothing_old() {
    let (card, mut scene) = stage();
    scene.take(60).unwrap();
    let (holders, mut state) = (Arc::strong_count(&card.0), 0x2545_f491_u32);
    let mut below = move |limit: u32| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state >> 8) % limit
    };
    let (mut taken, mut early, mut failed) = (0, 0, 0);
    for turn in 0..200 {
        let input = below(3);
        if input == 2 {
            // The client looks once more right before a message.
            let _ = scene.take(60);
        }
        scene.clock.advance(MS);
        let (request, cancel) = scene.clock.request(LIMIT);
        let start = scene.clock.now();
        match input {
            0 => {}
            1 => scene.cx.last_input.note(&request),
            _ => scene.cx.last_input.note_message(&request),
        }
        // Each shade once in 200 changes, with the moment it was drawn.
        let mut drawn = vec![(None, card.desk().shade)];
        for _ in 0..below(3) {
            let after = below(600) * MS;
            let next = drawn.last().unwrap().1 % 200 + 1;
            if drawn.last().unwrap().0 < Some(start + after) {
                drawn.push((Some(start + after), next));
                card.draws(after, next);
            }
        }
        let later = |after, change: fn(&Card)| {
            let card = card.clone();
            scene.clock.after(after, move || change(&card));
        };
        match below(12) {
            0 => card.desk().lost = true,
            1 => card.desk().silent = true,
            2 => later(below(600) * MS, Card::close),
            3 => later(below(600) * MS, |card| card.desk().size[0] += 1),
            4 => scene.clock.cancel_after(below(600) * MS, &cancel),
            5 => card.desk().mute = true,
            _ => {}
        }
        let runs = card.desk().made.runs;
        let reply = scene.take_with(60, &request);
        soon("closed", || card.open() == [0, 0]);
        if reply.as_ref().is_ok_and(|reply| reply["image"]["png"].is_string()) {
            let ran = *card.desk().ran_at.last().unwrap();
            let since = drawn.iter().rposition(|(at, _)| *at <= Some(ran)).unwrap();
            let shade = shade(&reply.unwrap());
            assert!(
                drawn[since..].iter().any(|(_, now)| *now == shade),
                "{turn}: an old picture"
            );
            if input > 0 && ran < start + 500 * MS {
                assert_eq!((input, card.desk().made.runs), (2, runs + 2), "{turn}");
                let quiet = drawn.iter().any(|(at, _)| at.is_some_and(|at| at + QUIET <= ran));
                assert!(quiet, "{turn}: nothing had changed");
                early += 1;
            }
            taken += 1;
        } else {
            failed += 1;
        }
        // Whatever was planned for later happens, and lets go of the card.
        scene.clock.advance(Duration::from_secs(2));
        assert!(Arc::strong_count(&card.0) <= holders, "{turn}");
        let mut desk = card.desk();
        (desk.size, desk.silent, desk.ended, desk.mute) = (AREA.size().unwrap(), false, false, false);
    }
    let made = card.desk().made;
    assert!(taken > 100 && early > 5 && failed > 15, "{taken} {early} {failed}");
    assert!(
        made.devices as usize <= failed + 1 && made.memories <= made.devices + 40,
        "{made:?}"
    );
}
