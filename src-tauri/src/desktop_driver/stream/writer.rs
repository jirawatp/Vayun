//! The writing half of the shared memory that `native_agent::region` reads.
//!
//! A reader in another process can look at any moment. So each picture and
//! the window's place have a counter of their own: it is odd while they are
//! being written, and a reader that saw it odd or changing throws its copy
//! away. The writer never reads the memory, because others could write to it.
use super::Rect;
use crate::native_agent::region::{Target, LATEST, META, PAGE, TABLE, WINDOW};

const MAGIC: u32 = 0x5353_534f;
const VERSION: u32 = 2;
/// "BGRA".
const FORMAT: u32 = 0x4247_5241;

/// Memory other processes can read at any time.
pub(super) trait Memory {
    /// One indivisible store. Everything written before it is visible before
    /// it, and nothing written later is visible earlier.
    fn store(&mut self, at: usize, value: u64);
    fn bytes(&mut self, at: usize, bytes: &[u8]);
    fn clear(&mut self, at: usize, length: usize);
}

/// The numbers that `native_agent::region` reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    OnScreen = 1,
    /// Hidden, minimised, on another desktop or closed to pictures.
    OffScreen = 2,
    Gone = 3,
}

/// What one look at the window said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Look {
    pub(super) state: State,
    pub(super) place: Rect,
}

impl Look {
    pub(super) const GONE: Self = Self {
        state: State::Gone,
        place: Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
    };
}

/// The bounds of a target fit: `Target::bounds` has checked them.
pub(super) fn area(target: &Target) -> Rect {
    Rect {
        left: target.x,
        top: target.y,
        right: target.x.saturating_add_unsigned(target.width),
        bottom: target.y.saturating_add_unsigned(target.height),
    }
}

pub(super) struct Writer<M: Memory> {
    memory: M,
    target: Look,
    size: usize,
    stride: usize,
    slots: usize,
    /// Of the last published picture. The first one is 1.
    sequence: u64,
    generation: [u64; 8],
    window: Option<Look>,
    window_counter: u64,
    checked: u64,
}

impl<M: Memory> Writer<M> {
    /// `memory` is new, all zero and as long as `Target::bounds` says. `None`
    /// if that target has no such length.
    pub(super) fn new(mut memory: M, target: &Target) -> Option<Self> {
        let (size, stride, _) = target.bounds().ok()?;
        let pair = |low: u32, high: u32| u64::from(low) | u64::from(high) << 32;
        let place = area(target);
        memory.store(8, pair(target.width, target.height));
        memory.store(16, pair(target.width * 4, FORMAT));
        // The upper half is the display, which only the macOS program sets.
        memory.store(24, pair(target.slots, 0));
        memory.store(32, PAGE as u64);
        memory.store(40, stride as u64);
        put(&mut memory, 48, place);
        // One pixel of the picture is one pixel of the screen.
        memory.store(80, 1f64.to_bits());
        memory.store(88, 1f64.to_bits());
        memory.store(112, pair(target.helper_pid, target.hwnd));
        // 120 stays zero: a region, not a window.
        memory.store(0, pair(MAGIC, VERSION));
        Some(Self {
            memory,
            target: Look {
                state: State::OnScreen,
                place,
            },
            size,
            stride,
            slots: target.slots as usize,
            sequence: 0,
            generation: [0; 8],
            window: None,
            window_counter: 0,
            checked: 0,
        })
    }

    /// How the window has to look so that its pictures may be read.
    pub(super) fn target(&self) -> Look {
        self.target
    }

    /// When the last look was written.
    pub(super) fn checked(&self) -> u64 {
        self.checked
    }

    /// Writes what a look said, but not more often than needed: a reader must
    /// start again whenever this changes under it.
    pub(super) fn window(&mut self, look: Look, now: u64) {
        if self.window == Some(look) && now < self.checked + super::CHECK_NS {
            return;
        }
        (self.window, self.checked) = (Some(look), now);
        self.memory.store(WINDOW, self.window_counter + 1);
        put(&mut self.memory, WINDOW + 8, look.place);
        self.memory.store(WINDOW + 40, look.state as u64);
        self.memory.store(WINDOW + 48, now);
        self.window_counter += 2;
        self.memory.store(WINDOW, self.window_counter);
    }

    /// The oldest picture's place, ready to be overwritten.
    pub(super) fn slot(&mut self) -> Slot<'_, M> {
        let slot = (self.sequence % self.slots as u64) as usize;
        self.memory.store(TABLE + slot * META, self.generation[slot] + 1);
        Slot {
            slot,
            used: 0,
            writer: self,
        }
    }
}

/// Left, top, width and height as the four numbers of the format.
fn put(memory: &mut impl Memory, at: usize, place: Rect) {
    let length = |from: i32, to: i32| f64::from(to) - f64::from(from);
    let numbers = [
        f64::from(place.left),
        f64::from(place.top),
        length(place.left, place.right),
        length(place.top, place.bottom),
    ];
    for (n, number) in numbers.into_iter().enumerate() {
        memory.store(at + n * 8, number.to_bits());
    }
}

/// One picture while it is being written. Without `publish` it stays marked as
/// unfinished and nobody reads it.
pub(super) struct Slot<'a, M: Memory> {
    writer: &'a mut Writer<M>,
    slot: usize,
    used: usize,
}

impl<M: Memory> Slot<'_, M> {
    fn start(&self) -> usize {
        PAGE + self.slot * self.writer.stride
    }

    /// The next bytes, four for each pixel. More than one picture is ignored.
    pub(super) fn write(&mut self, bytes: &[u8]) {
        let bytes = &bytes[..bytes.len().min(self.writer.size - self.used)];
        let at = self.start() + self.used;
        self.writer.memory.bytes(at, bytes);
        self.used += bytes.len();
    }

    pub(super) fn full(&self) -> bool {
        self.used == self.writer.size
    }

    pub(super) fn clear(&mut self) {
        self.writer.memory.clear(self.start(), self.writer.size);
        self.used = self.writer.size;
    }

    /// `times` are those of the picture itself: made and arrived.
    pub(super) fn publish(self, look: Look, [made, arrived]: [u64; 2], now: u64, seen: u64) -> u64 {
        let meta = TABLE + self.slot * META;
        let writer = self.writer;
        writer.sequence += 1;
        let memory = &mut writer.memory;
        memory.store(meta + 8, writer.sequence);
        memory.store(meta + 16, made);
        memory.store(meta + 24, now);
        memory.store(meta + 32, arrived);
        memory.store(meta + 40, made);
        put(memory, meta + 48, look.place);
        memory.store(meta + 80, look.state as u64);
        writer.generation[self.slot] += 2;
        memory.store(meta, writer.generation[self.slot]);
        memory.store(104, seen);
        memory.store(LATEST, writer.sequence);
        writer.sequence
    }
}
