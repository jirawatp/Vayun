//! `--desktop-stream`: the newest pictures of one window's place on the
//! screen, in shared memory, for the area mode of `watch_and_click`.
//!
//! * The app chooses the name of the memory. This process makes it, starts the
//!   capture and then writes one JSON line, `ready`. After that, stdout has
//!   the sequence number of each picture, eight bytes each. Numbers are
//!   skipped if nobody reads them, so a slow reader never holds up a picture.
//! * What is seen is the display, so another window in front of the window is
//!   in the picture. The reader has to look at the order of the windows. While
//!   the window is not in its place, is hidden or keeps itself out of pictures,
//!   the pixels are not read at all.
//! * The memory is `native_agent::region`, the reader of the app. Times are
//!   those of its `now_ns`.
//! * It ends when stdin closes or the app ends (0), after wrong arguments (2),
//!   when the window or the display is gone (4) and when Windows cannot
//!   capture (5). It says nothing else, not even on stderr.
pub(crate) mod options;
#[cfg(windows)]
pub(super) mod win32;
mod writer;

#[cfg(windows)]
pub(super) use win32::run;

use super::{
    capture::{readable, Surface},
    directory::system::{Hwnd, Process, System},
    screen::{Desktop, Rect},
};
use std::{rc::Rc, sync::Arc};
use writer::{Look, Memory, State, Writer};

/// The first argument of this mode.
pub(crate) const MODE: &str = "--desktop-stream";

/// The exit codes of this mode.
const DONE: i32 = 0;
#[cfg(windows)]
const USAGE: i32 = 2;
const STOPPED: i32 = 4;
#[cfg(windows)]
const SYSTEM: i32 = 5;

/// How often the window is looked at. The reader refuses a picture when the
/// last look is older than 100 ms.
const CHECK_NS: u64 = 50_000_000;
/// A picture may go out this much before its turn. Otherwise a screen with the
/// very rate of the stream misses it by a hair, and its pictures wait.
const EARLY_NS: u64 = 500_000;

type Result<T> = std::result::Result<T, i32>;

/// Everything outside this process, for one stream.
trait World {
    /// The clock of the shared memory.
    fn now(&self) -> u64;
    /// Returns when a picture has arrived or the time is over. An error is the
    /// end of the stream with that exit code.
    fn wait(&mut self, ns: u64) -> Result<()>;
    fn look(&mut self) -> Look;
    /// Keeps the newest picture that has arrived and says when it was made.
    /// `None` if there is no new one.
    fn newest(&mut self) -> Result<Option<u64>>;
    /// The kept picture, row by row, then lets it go.
    fn copy(&mut self, row: &mut dyn FnMut(&[u8])) -> Result<()>;
    /// Tells the reader. Must not wait for it.
    fn published(&mut self, sequence: u64);
}

/// Runs until something ends the stream. The answer is the exit code.
fn serve(world: &mut dyn World, writer: &mut Writer<impl Memory>, fps: u32) -> i32 {
    let mut stream = Stream {
        world,
        writer,
        period: 1_000_000_000 / u64::from(fps.max(1)),
        due: 0,
        kept: None,
        seen: 0,
        away: false,
        back: 0,
    };
    loop {
        if let Err(code) = stream.step() {
            return code;
        }
    }
}

struct Stream<'a, M: Memory> {
    world: &'a mut dyn World,
    writer: &'a mut Writer<M>,
    period: u64,
    /// The turn of the next picture. A newer one takes the place of the one
    /// that waits for it.
    due: u64,
    /// When the waiting picture was made and when it arrived.
    kept: Option<[u64; 2]>,
    /// Pictures from the compositor so far.
    seen: u64,
    /// The window was not in its place at the last look.
    away: bool,
    /// A picture made before this moment may show what else was there.
    back: u64,
}

impl<M: Memory> Stream<'_, M> {
    fn step(&mut self) -> Result<()> {
        let mut next = self.writer.checked() + CHECK_NS;
        if self.kept.is_some() {
            next = next.min(self.due);
        }
        self.world.wait(next.saturating_sub(self.world.now()))?;
        if let Some(made) = self.world.newest()? {
            let arrival = self.world.now();
            self.seen += 1;
            // Over Remote Desktop the compositor's time can be in the future.
            self.kept = Some([made.min(arrival), arrival]);
        }
        let now = self.world.now();
        let publish = self.kept.is_some() && now + EARLY_NS >= self.due;
        if !publish && now < self.writer.checked() + CHECK_NS {
            return Ok(());
        }
        // Always look first: no pixel is read while the window is away.
        if !self.look()? || !publish {
            return Ok(());
        }
        let Some(times) = self.kept.take().filter(|[made, _]| *made >= self.back) else {
            return Ok(());
        };
        let target = self.writer.target();
        let mut slot = self.writer.slot();
        self.world.copy(&mut |row| slot.write(row))?;
        if !slot.full() {
            return Err(STOPPED);
        }
        // The window can leave during the copy too. Then these pixels go.
        let look = self.world.look();
        if look != target {
            slot.clear();
            return self.left(look);
        }
        let sequence = slot.publish(look, times, self.world.now(), self.seen);
        // One turn after the other, so that neither the copy nor a picture
        // that came a little late moves them all. After a rest from now on.
        let rested = now.saturating_sub(self.due) > self.period / 4;
        self.due = if rested { now } else { self.due } + self.period;
        self.world.published(sequence);
        Ok(())
    }

    /// `true` if the window is in its place and may be read.
    fn look(&mut self) -> Result<bool> {
        // The time before the look: what it says is at least this new.
        let now = self.world.now();
        let look = self.world.look();
        if look != self.writer.target() {
            self.left(look)?;
            return Ok(false);
        }
        self.writer.window(look, now);
        if std::mem::take(&mut self.away) {
            self.back = self.world.now();
        }
        Ok(true)
    }

    /// Says at once that the window left, with a picture that shows nothing,
    /// so that the reader does not wait for the next change on the screen.
    fn left(&mut self, look: Look) -> Result<()> {
        self.kept = None;
        let now = self.world.now();
        self.writer.window(look, now);
        if !std::mem::replace(&mut self.away, true) || look.state == State::Gone {
            let mut slot = self.writer.slot();
            slot.clear();
            let sequence = slot.publish(look, [now, now], now, self.seen);
            self.world.published(sequence);
        }
        if look.state == State::Gone {
            return Err(STOPPED);
        }
        Ok(())
    }
}

/// The window the stream was started for.
struct Watched {
    system: Arc<dyn System>,
    surface: Arc<dyn Surface>,
    desktop: Rc<dyn Desktop>,
    window: Hwnd,
    owner: (u32, u32),
    /// While this is open, Windows gives the number of the process to nobody
    /// else.
    _process: Box<dyn Process>,
}

impl Watched {
    fn new(system: Arc<dyn System>, surface: Arc<dyn Surface>, desktop: Rc<dyn Desktop>, window: Hwnd) -> Option<Self> {
        let owner = system.owner(window);
        let process = system.open(owner.0, false).filter(|_| owner.0 != 0)?;
        // The process could have ended before it was opened.
        let same = system.exists(window) && system.owner(window) == owner;
        same.then_some(Self {
            system,
            surface,
            desktop,
            window,
            owner,
            _process: process,
        })
    }

    fn look(&self) -> Look {
        if !self.system.exists(self.window) || self.system.owner(self.window) != self.owner {
            return Look::GONE;
        }
        let usable = |area: &Rect| area.size().is_some();
        let place = self.surface.frame(self.window).filter(usable);
        let place = place.or_else(|| self.surface.bounds(self.window).filter(usable));
        let shown = readable(&*self.system, &*self.surface, self.window).is_ok() && self.desktop.interactive();
        match place {
            Some(place) if shown => Look {
                state: State::OnScreen,
                place,
            },
            place => Look {
                state: State::OffScreen,
                place: place.unwrap_or_default(),
            },
        }
    }
}

#[cfg(test)]
mod tests;
