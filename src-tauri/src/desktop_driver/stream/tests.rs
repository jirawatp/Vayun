//! The writer against the app's own reader, on a clock that only moves when
//! the stream waits or copies.
use super::*;
use crate::{
    desktop_driver::{capture::fake::Glass, directory::system::fake::Fake, screen::fake::Fake as Screen},
    native_agent::region::{latest, After, Error, Frame, Mapping, Target, PAGE},
};
use std::{cell::RefCell, collections::VecDeque};

const TARGET: Target = Target {
    helper_pid: 24,
    hwnd: 41,
    x: -40,
    y: 32,
    width: 91,
    height: 51,
    slots: 3,
};
const HERE: Rect = Rect {
    left: -40,
    top: 32,
    right: 51,
    bottom: 83,
};
const MS: u64 = 1_000_000;
/// The reader rounds the arrival of a picture down by one frame.
const START: u64 = 1000 * MS;

#[derive(Clone)]
struct Shelf(Rc<RefCell<Vec<u8>>>);

impl Memory for Shelf {
    fn store(&mut self, at: usize, value: u64) {
        assert!(at.is_multiple_of(8));
        self.0.borrow_mut()[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    fn bytes(&mut self, at: usize, bytes: &[u8]) {
        self.0.borrow_mut()[at..at + bytes.len()].copy_from_slice(bytes);
    }
    fn clear(&mut self, at: usize, length: usize) {
        self.0.borrow_mut()[at..at + length].fill(0);
    }
}

impl Mapping for Shelf {
    fn byte_len(&self) -> usize {
        self.0.borrow().len()
    }
    fn copy(&mut self, offset: usize, out: &mut [u8]) -> bool {
        out.copy_from_slice(&self.0.borrow()[offset..offset + out.len()]);
        true
    }
    fn pixels(&mut self, offset: usize, len: usize, out: &mut Vec<u8>) -> Option<()> {
        out.extend_from_slice(&self.0.borrow()[offset..offset + len]);
        Some(())
    }
    fn counter(&mut self, offset: usize) -> Option<u64> {
        let mut bytes = [0; 8];
        self.copy(offset, &mut bytes);
        Some(u64::from_le_bytes(bytes))
    }
}

/// A picture the compositor makes. All its bytes are `colour`.
#[derive(Clone, Copy)]
struct Shot {
    arrives: u64,
    made: u64,
    colour: u8,
}

/// What the reader got when it was told about a picture.
type Got = std::result::Result<(u64, u64, u8), Error>;

struct Stage {
    now: u64,
    end: u64,
    shelf: Shelf,
    coming: VecDeque<Shot>,
    kept: Option<Shot>,
    /// Where the window is from which moment on.
    looks: Vec<(u64, Look)>,
    looked: Vec<u64>,
    copied: Vec<u8>,
    copy_takes: u64,
    waits: usize,
    /// Bytes a copy leaves out.
    missing: usize,
    told: Vec<(u64, Got)>,
}

const THERE: Look = Look {
    state: State::OnScreen,
    place: HERE,
};

fn read(shelf: &Shelf, sequence: u64, now: u64) -> std::result::Result<Frame, Error> {
    let after = After {
        sequence: sequence - 1,
        time_ns: 1,
    };
    latest(&mut shelf.clone(), TARGET, after, None, || now)
}

impl Stage {
    /// Pictures at these milliseconds after the start, coloured 1, 2, 3...
    /// Each arrives two milliseconds after it was made.
    fn new(pictures: impl IntoIterator<Item = u64>, end: u64) -> Self {
        let length = TARGET.bounds().unwrap().2;
        let shot = |(n, at): (usize, u64)| Shot {
            arrives: START + at * MS,
            made: START + at * MS - 2 * MS,
            colour: n as u8 + 1,
        };
        Self {
            now: START,
            end: START + end * MS,
            shelf: Shelf(Rc::new(RefCell::new(vec![0; length]))),
            coming: pictures.into_iter().enumerate().map(shot).collect(),
            kept: None,
            looks: vec![(0, THERE)],
            looked: Vec::new(),
            copied: Vec::new(),
            copy_takes: MS / 10,
            waits: 0,
            missing: 0,
            told: Vec::new(),
        }
    }

    fn then(mut self, at: u64, look: Look) -> Self {
        self.looks.push((START + at * MS, look));
        self
    }

    fn run(&mut self, fps: u32) -> i32 {
        let mut writer = Writer::new(self.shelf.clone(), &TARGET).unwrap();
        serve(self, &mut writer, fps)
    }

    /// Milliseconds after the start and what the reader got then.
    fn told(&self) -> Vec<(u64, std::result::Result<u8, &Error>)> {
        let told = self.told.iter();
        told.map(|(at, got)| ((at - START) / MS, got.as_ref().map(|(_, _, colour)| *colour)))
            .collect()
    }
}

impl World for Stage {
    fn now(&self) -> u64 {
        self.now
    }

    fn wait(&mut self, ns: u64) -> Result<()> {
        self.waits += 1;
        let picture = self.coming.front().map_or(u64::MAX, |shot| shot.arrives);
        self.now = (self.now + ns).min(picture.max(self.now));
        if self.now >= self.end {
            return Err(DONE);
        }
        Ok(())
    }

    fn look(&mut self) -> Look {
        self.looked.push(self.now);
        self.looks.iter().rev().find(|(from, _)| *from <= self.now).unwrap().1
    }

    fn newest(&mut self) -> Result<Option<u64>> {
        let mut made = None;
        while let Some(shot) = self.coming.front().filter(|shot| shot.arrives <= self.now) {
            made = Some(shot.made);
            self.kept = self.coming.pop_front();
        }
        Ok(made)
    }

    fn copy(&mut self, row: &mut dyn FnMut(&[u8])) -> Result<()> {
        let shot = self.kept.take().unwrap();
        self.copied.push(shot.colour);
        self.now += self.copy_takes;
        let bytes = vec![shot.colour; 91 * 51 * 4 - self.missing];
        bytes.chunks(91 * 4).for_each(row);
        Ok(())
    }

    fn published(&mut self, sequence: u64) {
        let got = read(&self.shelf, sequence, self.now).map(|frame| {
            assert!(frame.bgra.iter().all(|byte| *byte == frame.bgra[0]));
            (frame.sequence, frame.captured_ns, frame.bgra[0])
        });
        self.told.push((self.now, got));
    }
}

#[test]
fn the_reader_of_the_app_gets_every_picture() {
    // More pictures than slots, so that each slot is used again.
    let mut stage = Stage::new((1..=10).map(|n| n * 20), 230);
    assert_eq!(stage.run(60), DONE);
    let expected: Vec<_> = (1..=10).map(|n| (n * 20, Ok(n as u8))).collect();
    assert_eq!(stage.told(), expected);
    for (n, (at, got)) in stage.told.iter().enumerate() {
        let (sequence, captured, _) = got.as_ref().unwrap();
        assert_eq!(*sequence, n as u64 + 1);
        // Its own time or one frame before the arrival, whichever is earlier.
        assert_eq!(*captured, at - stage.copy_takes - 16_666_667);
    }
}

#[test]
fn a_picture_from_the_future_gets_the_time_of_its_arrival() {
    let mut stage = Stage::new([20], 30);
    stage.coming[0].made = START + 45 * MS;
    stage.run(60);
    let mut shelf = stage.shelf.clone();
    let times = [16, 24, 32, 40].map(|at| shelf.counter(512 + at).unwrap() - START);
    assert_eq!(times, [20 * MS, 20 * MS + stage.copy_takes, 20 * MS, 20 * MS]);
    assert_eq!(
        stage.told(),
        [(20, Ok(1))],
        "the reader refuses pictures newer than their arrival"
    );
}

#[test]
fn there_are_never_more_pictures_than_asked_for_and_always_the_newest() {
    let mut stage = Stage::new(1..=100, 101);
    assert_eq!(stage.run(50), DONE);
    let at: Vec<_> = stage.told.iter().map(|(at, _)| *at).collect();
    assert!(at.windows(2).all(|pair| pair[1] - pair[0] >= 20 * MS), "{at:?}");
    assert_eq!(at.len(), 5);
    // Its number is the millisecond at which it arrived.
    for (at, got) in stage.told() {
        assert_eq!(got.map(u64::from), Ok(at));
    }
    assert_eq!(stage.copied.len(), 5, "the others are never read");
}

/// Ten seconds of a screen that changes with each of its pictures, one every
/// `period` nanoseconds. They arrive up to a millisecond late. For each picture
/// that goes out: when it does, and how old it is.
fn ten_seconds(period: u64, fps: u32) -> (Stage, Vec<[u64; 2]>) {
    let mut stage = Stage::new([], 10_000);
    let shots = (0..10_000 * MS / period).map(|n| {
        let made = START + n * period;
        Shot {
            arrives: made + MS + [0, 900_000, 100_000, 500_000, 300_000][n as usize % 5],
            made,
            colour: n as u8,
        }
    });
    stage.coming = shots.collect();
    let made: Vec<u64> = stage.coming.iter().map(|shot| shot.made).collect();
    stage.copy_takes = 2 * MS;
    assert_eq!(stage.run(fps), DONE);
    let out = stage.told.iter().map(|(at, got)| {
        // The number of the last picture with this colour.
        let last = made.partition_point(|made| made < at) - 1;
        let back = (last as u8).wrapping_sub(got.as_ref().unwrap().2);
        [*at, at - made[last - usize::from(back)]]
    });
    let out = out.collect();
    (stage, out)
}

#[test]
fn a_screen_with_the_rate_of_the_stream_is_never_held_back() {
    // 59.94 and 60 pictures a second.
    for period in [16_683_350, 16_666_667] {
        let (stage, out) = ten_seconds(period, 60);
        assert_eq!(out.len() as u64, 10_000 * MS / period);
        assert!(out.iter().all(|[_, age]| *age <= 4 * MS));
        // It wakes for a picture and seldom for a turn.
        assert!(stage.waits <= out.len() * 3 / 2);
    }
}

#[test]
fn a_faster_screen_does_not_raise_the_rate_of_the_stream() {
    for (period, fps) in [(6_944_444, 60), (13_333_333, 60), (16_600_000, 60), (MS, 50)] {
        let (_, out) = ten_seconds(period, fps);
        let count = out.len() as u64;
        // Whatever part of the time one looks at.
        let turn = 1_000_000_000 / u64::from(fps);
        for from in 0..out.len() {
            let time = out[out.len() - 1][0] - out[from][0];
            assert!((out.len() - from - 1) as u64 * turn <= time + turn / 2);
        }
        assert!(count + 2 >= 10 * u64::from(fps), "{count} of {fps}");
    }
}

#[test]
fn the_window_is_looked_at_all_the_time() {
    let mut stage = Stage::new([20], 1000);
    assert_eq!(stage.run(60), DONE);
    assert!(stage.looked.windows(2).all(|pair| pair[1] - pair[0] <= CHECK_NS));
    let checked = stage.shelf.counter(176).unwrap();
    assert!(stage.end - checked <= CHECK_NS);
    // The picture itself is too old by then, and the reader notices.
    assert_eq!(read(&stage.shelf, 1, stage.now).err(), Some(Error::Stale));
    assert!(
        read(&stage.shelf, 1, START + 200 * MS).is_err(),
        "looked at later than that"
    );
}

fn moved(place: Rect) -> Look {
    Look { place, ..THERE }
}

const HIDDEN: Look = Look {
    state: State::OffScreen,
    ..THERE
};

#[test]
fn nothing_is_read_while_the_window_is_away_and_the_reader_knows_at_once() {
    for away in [
        HIDDEN,
        moved(Rect { left: -39, ..HERE }),
        moved(Rect {
            right: 52,
            bottom: 84,
            ..HERE
        }),
    ] {
        let mut stage = Stage::new([20, 95, 140, 150, 160, 210], 250)
            .then(90, away)
            .then(155, THERE);
        // This one was made while the window was away but arrives after it
        // came back.
        stage.coming[4].made = START + 154 * MS;
        assert_eq!(stage.run(100), DONE);
        assert_eq!(stage.copied, [1, 6], "{away:?}");
        assert_eq!(
            stage.told(),
            [(20, Ok(1)), (95, Err(&Error::TargetChanged)), (210, Ok(6))]
        );
    }
}

/// The screen does not change, so no picture announces that the window left.
#[test]
fn a_quiet_screen_does_not_hide_that_the_window_left() {
    let mut stage = Stage::new([20], 300).then(130, HIDDEN);
    stage.run(60);
    let [(20, Ok(1)), (at, Err(Error::TargetChanged))] = stage.told()[..] else {
        panic!("{:?}", stage.told());
    };
    assert!((130..=180).contains(&at));
}

#[test]
fn pixels_of_a_window_that_leaves_during_the_copy_are_wiped() {
    let mut stage = Stage::new([20, 60], 100).then(65, HIDDEN);
    stage.copy_takes = 10 * MS;
    stage.run(60);
    assert_eq!(stage.copied, [1, 2]);
    let told = stage.told();
    assert_eq!(told[0].1, Ok(1));
    assert_eq!(told[1].1, Err(&Error::TargetChanged));
    assert!(!stage.shelf.0.borrow()[PAGE..].contains(&2));
}

#[test]
fn a_window_that_is_gone_ends_the_stream() {
    let mut stage = Stage::new([20, 60, 120], 1000).then(55, Look::GONE);
    assert_eq!(stage.run(60), STOPPED);
    assert_eq!(stage.told(), [(20, Ok(1)), (60, Err(&Error::TargetChanged))]);
    let state = stage.shelf.counter(168);
    assert_eq!(state, Some(3));
}

#[test]
fn a_picture_with_missing_rows_ends_the_stream_and_cannot_be_read() {
    let mut stage = Stage::new([20, 60], 100);
    stage.missing = 4;
    assert_eq!(stage.run(60), STOPPED);
    assert!(stage.told.is_empty());
    assert_eq!(read(&stage.shelf, 1, stage.now).err(), Some(Error::Stale));
}

#[test]
fn a_slot_is_unreadable_from_its_first_byte_until_it_is_published() {
    let stage = Stage::new([], 0);
    let shelf = stage.shelf.clone();
    let mut writer = Writer::new(shelf.clone(), &TARGET).unwrap();
    writer.window(THERE, START);
    let fill = |writer: &mut Writer<Shelf>, colour: u8| {
        let mut slot = writer.slot();
        assert!(!slot.full());
        slot.write(&vec![colour; 91 * 51 * 4 + 9]);
        assert!(slot.full(), "what is too much is left out");
        slot.publish(THERE, [START, START], START, 1)
    };
    for colour in 1..=3 {
        assert_eq!(fill(&mut writer, colour), u64::from(colour));
    }
    // The fourth picture takes the place of the first. The third, which the
    // reader would take now, is not touched by that.
    let mut slot = writer.slot();
    slot.write(&[4; 40]);
    assert_eq!(read(&shelf, 3, START).unwrap().bgra[0], 3);
    assert_eq!(shelf.clone().counter(512).unwrap(), 3, "odd: being written");
    fill(&mut writer, 5);
    assert_eq!(read(&shelf, 4, START).unwrap().bgra[0], 5);
    assert_eq!(shelf.clone().counter(512), Some(4));
}

#[test]
fn only_the_same_window_in_plain_sight_counts() {
    let fake = Fake::new();
    fake.process(4, "notes");
    let hwnd = fake.window(41, 4, "Draft");
    let (glass, screen) = (Glass::new(HERE), Screen::new());
    let watch = || {
        Watched::new(
            Arc::new(fake.clone()),
            Arc::new(glass.clone()),
            Rc::new(screen.clone()),
            hwnd,
        )
    };
    let watched = watch().unwrap();
    assert_eq!(watched.look(), THERE);

    let hidden = |what: &str| {
        assert_eq!(watched.look(), HIDDEN, "{what}");
    };
    glass.facts().minimized = true;
    hidden("minimised");
    glass.facts().minimized = false;
    glass.facts().protected = Some(true);
    hidden("closed to pictures");
    glass.facts().protected = None;
    assert_eq!(watched.look(), THERE, "Windows did not say");
    glass.facts().protected = Some(false);
    for unclear in [Some(true), None] {
        fake.change(hwnd, |window| window.cloaked = unclear);
        hidden("on another desktop");
        fake.change(hwnd, |window| window.cloaked = Some(false));
    }
    fake.change(hwnd, |window| window.visible = false);
    hidden("hidden");
    fake.change(hwnd, |window| window.visible = true);
    screen.0.borrow_mut().interactive = false;
    hidden("the screen is locked");
    screen.0.borrow_mut().interactive = true;
    glass.facts().bounds = None;
    assert_eq!(watched.look().state, State::OffScreen);
    glass.facts().bounds = Some(HERE);
    assert_eq!(watched.look(), THERE);

    fake.process(5, "other");
    fake.change(hwnd, |window| window.pid = 5);
    assert_eq!(watched.look(), Look::GONE, "the number belongs to another program now");
    fake.destroy(hwnd);
    assert_eq!(watched.look(), Look::GONE);
    assert!(watch().is_none());
}
