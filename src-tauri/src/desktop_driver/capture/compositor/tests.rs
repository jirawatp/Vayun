//! The compositor's part of a picture on a graphics card that only counts, for
//! a window whose content follows a script on a clock that only moves when
//! somebody waits.
use super::{super::tests::*, *};
use crate::desktop_driver::{
    capture::fake::Glass,
    directory::system::fake::Fake,
    request::{fake::Manual, Clock},
    screen::{Desktop, Layout, Lease},
};
use std::{
    cell::Cell,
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
    /// Frames wait here until they are taken.
    pool: VecDeque<Shot>,
    /// Captures that exist, and those of them that run.
    open: u32,
    running: u32,
    opened_at: Vec<Instant>,
    bell: Option<Bell>,
    /// The window is gone.
    ended: bool,
    /// The window sends nothing.
    silent: bool,
    lost: bool,
}

impl Desk {
    fn ring(&self) {
        if let Some(bell) = &self.bell {
            bell.ring();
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
    runs: Cell<bool>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let mut desk = self.card.desk();
        desk.open -= 1;
        if self.runs.get() {
            desk.running -= 1;
            desk.pool.clear();
        }
    }
}

impl Card {
    fn new(clock: &Manual) -> Self {
        Self(Arc::new(Mutex::new(Desk {
            clock: clock.clone(),
            made: Made::default(),
            shade: 1,
            size: AREA.size().unwrap(),
            pool: VecDeque::new(),
            open: 0,
            running: 0,
            opened_at: Vec::new(),
            bell: None,
            ended: false,
            silent: false,
            lost: false,
        })))
    }

    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.0.lock().unwrap()
    }

    /// Captures that exist now, and those of them that run.
    fn open(&self) -> [u32; 2] {
        let desk = self.desk();
        [desk.open, desk.running]
    }

    /// Captures so far, and those of them that ran.
    fn captures(&self) -> (u32, u32) {
        let made = self.desk().made;
        (made.captures, made.runs)
    }

    /// The window draws something. A running capture gets a frame of it.
    fn draw(&self) {
        let mut desk = self.desk();
        if desk.running > 0 && !desk.silent {
            let shot = Shot {
                shade: desk.shade,
                size: desk.size,
            };
            desk.pool.push_back(shot);
            desk.ring();
        }
    }

    fn close(&self) {
        let mut desk = self.desk();
        desk.ended = true;
        desk.ring();
    }

    fn scene(&self, mut scene: Scene) -> Scene {
        let (card, surface) = (self.clone(), scene.glass.clone());
        scene.see(Box::new(move || {
            Ok(Box::new(Compositor::new(card.clone(), Arc::new(surface.clone()))))
        }));
        scene
    }
}

impl Graphics for Card {
    type Item = ();
    type Device = ();
    type Capture = Capture;
    type Frame = Shot;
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
        desk.open += 1;
        let now = desk.clock.now();
        desk.opened_at.push(now);
        desk.bell = Some(bell);
        Ok(Capture {
            card: self.clone(),
            runs: Cell::new(false),
        })
    }
    fn run(&self, capture: &Capture) -> Result<()> {
        assert!(!capture.runs.replace(true));
        let mut desk = self.desk();
        desk.made.runs += 1;
        desk.running += 1;
        let card = self.clone();
        desk.clock.after(FIRST, move || card.draw());
        Ok(())
    }
    fn ended(&self, _: &Capture) -> bool {
        self.desk().ended
    }
    fn next(&self, _: &Capture) -> Result<Option<Shot>> {
        let mut desk = self.desk();
        let shot = desk.pool.pop_front();
        desk.made.frames += u32::from(shot.is_some());
        Ok(shot)
    }
    fn content(&self, shot: &Shot) -> Result<Option<[u32; 2]>> {
        Ok(Some(shot.size))
    }
    fn memory(&self, (): &(), size: [u32; 2]) -> Result<Memory> {
        self.desk().made.memories += 1;
        Ok(Memory {
            shot: None,
            ready: Arc::default(),
            size,
        })
    }
    fn copy(&self, (): &(), memory: &mut Memory, shot: &Shot) -> Result<()> {
        let mut desk = self.desk();
        desk.made.copies += 1;
        memory.shot = Some(*shot);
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
    assert_eq!(card.desk().open, 0);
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
    for (change, reply) in changes {
        for during in [false, true] {
            let (card, mut scene) = stage();
            scene.take(1280).unwrap();
            let request = scene.clock.request(LIMIT).0;
            scene.cx.last_input.note(&request);
            let (glass, fake) = (scene.glass.clone(), scene.fake.clone());
            if during {
                scene.clock.after(200 * MS, move || change(&glass, &fake));
            } else {
                change(&glass, &fake);
            }
            let taken = scene.take_with(1280, &request);
            assert_eq!(taken.is_ok(), reply);
            assert!(taken.is_err() || taken.unwrap()["image"]["png"].is_null());
            soon("closed", || card.desk().open == 0);
            let made = card.desk().made;
            assert_eq!((made.captures, made.runs), (1 + u32::from(during), 1));
        }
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
    soon("closed", || card.desk().open == 0);
    assert_eq!(card.desk().made.runs, 1);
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
    soon("closed", || card.desk().open == 0);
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
    let quick = card.clone();
    scene.clock.after(7 * MS, move || quick.draw());
    scene.take(1280).unwrap();
    assert_eq!(scene.clock.waits()[0], 7 * MS);
    // The call of Windows never comes.
    let (card, mut scene) = stage();
    let deaf = card.clone();
    scene.clock.after(MS, move || deaf.desk().bell = None);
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
