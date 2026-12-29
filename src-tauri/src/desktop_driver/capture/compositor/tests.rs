//! The compositor's part of a picture on a graphics card that only counts, for
//! a window whose content follows a script on a clock that only moves when
//! somebody waits.
use super::{super::tests::*, *};
use crate::desktop_driver::request::fake::Manual;
use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard},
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
    running: u32,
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

struct Running(Card);

impl Drop for Running {
    fn drop(&mut self) {
        let mut desk = self.0.desk();
        desk.running -= 1;
        desk.pool.clear();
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
            running: 0,
            bell: None,
            ended: false,
            silent: false,
            lost: false,
        })))
    }

    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.0.lock().unwrap()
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
    type Capture = Running;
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
    fn start(&self, (): &(), (): &(), _: [u32; 2], bell: Bell) -> Result<Running> {
        let mut desk = self.desk();
        if desk.lost {
            return Err(FAILED);
        }
        desk.made.captures += 1;
        desk.running += 1;
        desk.bell = Some(bell);
        let card = self.clone();
        desk.clock.after(FIRST, move || card.draw());
        Ok(Running(self.clone()))
    }
    fn ended(&self, _: &Running) -> bool {
        self.desk().ended
    }
    fn next(&self, _: &Running) -> Result<Option<Shot>> {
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
            memories: 1,
            frames: 10,
            copies: 10,
        }
    );
    // One wait for the frame and two looks for its pixels, for each picture.
    assert_eq!((waits.len(), waits.iter().sum()), (30, 240 * MS));
    assert_eq!(card.desk().running, 0);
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
    assert_eq!(card.desk().running, 0);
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
