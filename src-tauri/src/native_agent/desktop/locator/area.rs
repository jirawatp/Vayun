//! The desktop behind the area mode of `watch_and_click`: one foreground
//! window, one driver, frames of that window when Windows gives them, and the
//! person's own mouse and keyboard. The loop itself is `native_agent::area`.
use super::{active, check_cancel, frames, input_monitor, Desktop, Driver, Foreground, Frame, Guard, Live, Result};
#[cfg(test)]
use crate::desktop_driver::testbed;
use crate::{
    desktop_driver::stream::MODE,
    native_agent::{
        area::{self, Asked, Asking, End, Lines, Look, Picture, Pointed, Report, Shot, Terms, Why, World},
        desktop::{win32, OURS},
        locator, ocr,
    },
};
use std::{
    cell::Cell,
    path::PathBuf,
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};
use vayun_vision::{block, Rect};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::GetDoubleClickTime,
    WindowsAndMessaging::{GetSystemMetrics, SM_CXDOUBLECLK, SM_CYDOUBLECLK},
};

const CLICK_TIMEOUT: Duration = Duration::from_secs(2);
const READ_TIMEOUT: Duration = Duration::from_secs(3);
/// The counter of input is in milliseconds. A click can move it once more just
/// after the driver said that it was sent. The bridge left 100 ms for this.
const ECHO: u32 = 30;
/// A window can need a moment after a click until it can be read again.
const SETTLE: Duration = Duration::from_millis(100);
const TURN: Duration = Duration::from_millis(10);
const OTHER: &str = "its title or size is not the one asked about";

/// Our own answers for the loop, kept apart from the reasons that end a task.
pub(in crate::native_agent) enum Refused {
    /// Interrupted, or the window could not be read at all.
    Task(&'static str),
    /// Nothing to ask about. The text goes to the planner or to the person.
    Answer(String),
}

/// From red, green and blue, until a stop.
type ReadText = fn(&[u8], [u32; 2], &dyn Fn() -> bool) -> Result<Lines>;

struct Tools {
    text: ReadText,
    /// The mode of this program that makes them, if any.
    frames: Option<&'static str>,
}

const TOOLS: Tools = Tools {
    text: ocr::lines_of,
    frames: Some(MODE),
};

/// What is asked, and all that a yes to it can start.
pub(in crate::native_agent) struct AreaOffer {
    scene: Box<Scene>,
    terms: Terms,
    asked: Asked,
    pub(in crate::native_agent) question: String,
    pub(in crate::native_agent) preview: String,
    pub(in crate::native_agent) screen_text: Vec<String>,
    pub(in crate::native_agent) target: String,
}

pub(in crate::native_agent) struct AreaTerms<'a> {
    pub(in crate::native_agent) app: &'a str,
    pub(in crate::native_agent) target: &'a str,
    pub(in crate::native_agent) region: Rect,
    pub(in crate::native_agent) seconds: u32,
    pub(in crate::native_agent) clicks: u32,
}

struct Scene {
    live: Live,
    exe: PathBuf,
    app: String,
    cancel: Arc<AtomicBool>,
    begun: Instant,
    /// The input counter after our own last click, and where that left the pointer.
    tick: Cell<u32>,
    clicked: Option<u32>,
    pointer: Option<[i32; 2]>,
    pressed: Option<([i32; 2], Instant)>,
    frames: Option<frames::Frames>,
    tools: Tools,
    held: Box<dyn Fn() -> bool>,
}

impl Desktop {
    /// Looks once and makes the question. Nothing is clicked. The caller has a
    /// yes for this picture and for the search in it.
    pub(in crate::native_agent) fn area_offer(
        self,
        wanted: &AreaTerms,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
        look: Look,
        scrub: impl Fn(&str) -> String,
    ) -> std::result::Result<AreaOffer, Refused> {
        let exe = super::driver_program().map_err(Refused::Task)?;
        let (live, _, bytes) =
            Live::open(self, wanted.app, cancel, deadline, Driver::start_watch).map_err(Refused::Task)?;
        #[cfg(not(test))]
        let tools = TOOLS;
        // Wine has no pictures to stream, so painted ones come from there.
        #[cfg(test)]
        let tools = Tools {
            frames: Some(if testbed::wine() { testbed::STREAM } else { MODE }),
            ..TOOLS
        };
        let scene = Scene::new(live, exe, wanted.app, cancel, tools).map_err(Refused::Task)?;
        scene.offer(wanted, &bytes, deadline, look, scrub)
    }
}

/// The input counter up to which the monitor knows whose input it was.
fn known_input() -> Option<u32> {
    let tick = input_monitor::observed_tick()?;
    // In a test the monitor has a counter of its own. The clicks are real.
    #[cfg(test)]
    let tick = win32::input_tick().unwrap_or(tick);
    Some(tick)
}

impl Scene {
    fn new(mut live: Live, exe: PathBuf, app: &str, cancel: &Arc<AtomicBool>, tools: Tools) -> Result<Self> {
        live.driver.only_looks();
        Ok(Self {
            live,
            exe,
            app: app.into(),
            cancel: cancel.clone(),
            begun: Instant::now(),
            tick: Cell::new(known_input().ok_or(super::STALE)?),
            clicked: None,
            pointer: None,
            pressed: None,
            frames: None,
            tools,
            held: Box::new(|| false),
        })
    }

    fn offer(
        self,
        wanted: &AreaTerms,
        bytes: &[u8],
        deadline: Instant,
        look: Look,
        scrub: impl Fn(&str) -> String,
    ) -> std::result::Result<AreaOffer, Refused> {
        let cancel = self.cancel.clone();
        let task = Refused::Task;
        let area = wanted.region;
        let mut place = None;
        let no = |end: End, place| Refused::Answer(end.not_run(place));
        let picture = self.picture(bytes, self.now());
        check_cancel(&cancel).map_err(task)?;
        let picture = picture.map_err(|end| no(end, place))?;
        let size = picture.size.map(|side| side as i32);
        let [_, _, width, height] = self.live.image.rect;
        let scale = f64::from(width.max(1)) / f64::from(size[0]);
        let scale = scale.min(f64::from(height.max(1)) / f64::from(size[1]));
        area::area_box(area, size, scale).map_err(|end| no(end, place))?;
        place = Some((area, size));
        active(&cancel, deadline).map_err(task)?;
        let stop = || active(&cancel, deadline).is_err();
        let point = match area::point(look, &picture, area, &stop) {
            Pointed::At(point) => point,
            Pointed::Absent(miss) => return Err(no(End::missed(miss), place)),
            Pointed::Silent => {
                active(&cancel, deadline).map_err(task)?;
                return Err(no(End::new(Why::Model, "it gave no answer"), place));
            }
        };
        active(&cancel, deadline).map_err(task)?;
        let block = picture
            .words()
            .and_then(|words| {
                let boxes = vayun_vision::watch::words::boxes(&words);
                block::agreed(picture.frame()?, point[0], point[1], area, &boxes).map_err(End::not_a_block)
            })
            .and_then(|block| area::model_scale(area, size, block).map(|()| block))
            .map_err(|end| no(end, place))?;
        let lines = picture.lines.as_deref().unwrap_or_default();
        let question = Asking {
            app: &scrub(&self.live.window.app),
            area,
            size,
            block,
            clicks: wanted.clicks,
            seconds: wanted.seconds,
        }
        .question(lines);
        let preview = area::preview(&picture, area, block, point, &stop).map_err(|end| no(end, place))?;
        let (screen_text, target) = area::shown_text(lines, area, wanted.target, scrub);
        let asked = Asked::of(&picture).map_err(|end| no(end, place))?;
        active(&cancel, deadline).map_err(task)?;
        self.live.window.check().map_err(task)?;
        Ok(AreaOffer {
            scene: Box::new(self),
            terms: Terms {
                area,
                block,
                time: Duration::from_secs(wanted.seconds.into()),
                clicks: wanted.clicks,
            },
            asked,
            question,
            preview,
            screen_text,
            target,
        })
    }

    fn picture(&self, bytes: &[u8], at: Duration) -> std::result::Result<Picture, End> {
        let lost = |why: &str| End::new(Why::NoPicture, why);
        let (rgb, size) = locator::decode(bytes).ok_or_else(|| lost("it could not be decoded"))?;
        // Not the input monitor: only `untouched` can tell the echo of our own click from a touch.
        let lines = (self.tools.text)(&rgb, size, &|| check_cancel(&self.cancel).is_err());
        Ok(Picture {
            size,
            rgb,
            at,
            lines: Some(lines.map_err(lost)?),
            sequence: 0,
        })
    }

    /// The agreed window in front, with nothing over it. A click may give the
    /// focus to another part of it.
    fn front(&mut self) -> std::result::Result<(), End> {
        let until = Instant::now() + SETTLE;
        loop {
            let agreed = &self.live.window;
            let end = match Foreground::get() {
                Ok(now) if agreed.same_document(&now) => {
                    self.live.window = now;
                    return Ok(());
                }
                Ok(now) if agreed.identity() == now.identity() => return Err(End::new(Why::WindowChanged, OTHER)),
                Ok(_) | Err(OURS) => return Err(End::new(Why::FrontChanged, "")),
                Err(win32::HIGHER) => return Err(End::new(Why::Covered, "another window is over it")),
                // A menu, a held button or a window that is busy with a click.
                Err(reason) => End::new(Why::FrontUnknown, reason),
            };
            if Instant::now() >= until || check_cancel(&self.cancel).is_err() {
                return Err(end);
            }
            std::thread::sleep(TURN);
        }
    }

    fn sample(&mut self) -> std::result::Result<Picture, End> {
        let at = self.now();
        let deadline = Instant::now() + READ_TIMEOUT;
        let Live {
            driver,
            window,
            binding,
            image,
        } = &mut self.live;
        let (_, Frame { image: next, bytes, .. }) = driver
            .locator_sample(window, &self.app, Some(binding), &self.cancel, deadline)
            .map_err(|reason| End::new(Why::NoPicture, reason))?;
        if !next.successor_of(image) {
            return Err(End::new(Why::WindowChanged, OTHER));
        }
        *image = next;
        self.picture(&bytes, at)
    }

    /// Waits until the hands are off the mouse, once, before the first click.
    fn rest(&mut self) -> std::result::Result<(), End> {
        let quiet = Guard::arm(self.live.window.clone(), Instant::now(), &self.cancel);
        quiet
            .map(drop)
            .map_err(|reason| self.stopped().unwrap_or(End::new(Why::FrontUnknown, reason)))
    }

    /// Nobody but us used the mouse or keyboard. The counter moves with every
    /// key and every move, and the pointer tells a move that came together
    /// with our own click.
    fn untouched(&self) -> bool {
        if !self.pointer.is_none_or(|at| win32::cursor() == Ok(at)) {
            return false;
        }
        let (Ok(now), before) = (win32::input_tick(), self.tick.get()) else {
            return false;
        };
        if now == before {
            return true;
        }
        let echo = self.clicked.is_some_and(|click| now.wrapping_sub(click) <= ECHO);
        if echo {
            self.tick.set(now);
            input_monitor::echo(before, now);
        }
        echo
    }

    fn begin(&mut self) -> std::result::Result<(), End> {
        self.tick.set(known_input().ok_or(End::new(Why::UserInput, ""))?);
        self.front()?;
        self.rest()?;
        // The hand came to rest meanwhile, and what it did until then is known.
        self.tick.set(known_input().ok_or(End::new(Why::UserInput, ""))?);
        Ok(())
    }
}

impl World for Scene {
    fn now(&self) -> Duration {
        self.begun.elapsed()
    }

    fn sleep(&mut self, time: Duration) {
        std::thread::sleep(time);
    }

    fn stopped(&self) -> Option<End> {
        if check_cancel(&self.cancel).is_err() {
            return Some(End::new(Why::Paused, ""));
        }
        (!self.untouched()).then(|| End::new(Why::UserInput, ""))
    }

    fn held(&self) -> bool {
        (self.held)()
    }

    fn read(&mut self) -> std::result::Result<Picture, End> {
        self.front()?;
        match self.sample() {
            // The window changed in the middle of the look. A new focus may be read again, all else is the reason.
            Err(end) => {
                if let Some(end) = self.stopped() {
                    return Err(end);
                }
                self.front()?;
                if self.live.driver.retired {
                    return Err(end);
                }
                self.sample()
            }
            read => read,
        }
    }

    fn window(&mut self) -> std::result::Result<(), End> {
        self.front()
    }

    fn open(&mut self) -> bool {
        let Live {
            driver, window, image, ..
        } = &self.live;
        if let Some(mode) = self.tools.frames {
            self.frames = frames::Frames::start(&self.exe, mode, driver, window, image, &self.cancel);
        }
        self.frames.is_some()
    }

    fn frame(&mut self, after: u64, wait: Duration) -> Shot {
        let size = [self.live.image.width, self.live.image.height];
        match self.frames.as_mut().map(|frames| frames.next(after, wait)) {
            Some(frames::Next::New(seen)) => Shot::New(Picture {
                size,
                rgb: seen.rgb,
                at: self.now().saturating_sub(seen.age),
                lines: None,
                sequence: seen.sequence,
            }),
            Some(frames::Next::Still) => Shot::Still,
            _ => Shot::Lost,
        }
    }

    fn close(&mut self) {
        self.frames = None;
    }

    /// As the driver counts (`desktop_driver/input/pointer.rs`), which would
    /// otherwise wait with a picture that gets old.
    fn apart(&self, at: [i32; 2]) -> Duration {
        let (Some((last, when)), Ok(next)) = (self.pressed, self.live.image.physical(at, true)) else {
            return Duration::ZERO;
        };
        // SAFETY: plain values in and out.
        let (size, time) = unsafe {
            (
                [GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK)],
                GetDoubleClickTime(),
            )
        };
        let near = (0..2).all(|axis| i64::from(last[axis].abs_diff(next[axis])) * 2 <= i64::from(size[axis]));
        let known = size.iter().all(|side| *side >= 1);
        if known && !near {
            return Duration::ZERO;
        }
        // A little more: the driver counts from a moment later than ours.
        (when + Duration::from_millis(u64::from(time) + 10)).saturating_duration_since(Instant::now())
    }

    fn click(&mut self, at: [i32; 2], before: Duration) -> std::result::Result<(), End> {
        let failed = |reason: &str| End::new(Why::ClickFailed, reason);
        let latest = self.begun + before;
        let point = self.live.image.physical(at, true).map_err(failed)?;
        let intent = self.live.left_click(at, point).map_err(failed)?;
        let late = || End::new(Why::TooSlow, "the picture was too old when the click was ready");
        let guard = Guard::next_click(self.live.window.clone(), self.tick.get(), point, latest).map_err(|reason| {
            if Instant::now() >= latest {
                late()
            } else {
                failed(reason)
            }
        })?;
        let sent = Instant::now();
        let done = self
            .live
            .driver
            .watch_click(intent, guard, &self.cancel, sent + CLICK_TIMEOUT);
        input_monitor::after_dispatch(done.is_ok());
        if let Err(reason) = done {
            return Err(if sent.elapsed() >= CLICK_TIMEOUT {
                End::new(Why::DriverTimeout, "the click did not finish within 2 s")
            } else {
                failed(reason)
            });
        }
        let tick = known_input().ok_or(End::new(Why::UserInput, ""))?;
        self.tick.set(tick);
        self.clicked = Some(tick);
        self.pointer = Some(point);
        self.pressed = Some((point, Instant::now()));
        if let Some(frames) = &mut self.frames {
            frames.clicked();
        }
        Ok(())
    }
}

impl AreaOffer {
    /// What puts off the next click without ending the run.
    pub(in crate::native_agent) fn wait_while(&mut self, held: impl Fn() -> bool + 'static) {
        self.scene.held = Box::new(held);
    }

    /// After the yes, with the overlay out of the way. It ends by itself, and
    /// the driver, the frames and the agreement go with it.
    /// With the flag of the message that allowed it. What cancels the look
    /// before the question says nothing about the run.
    pub(in crate::native_agent) fn run(mut self, look: Look, cancel: &Arc<AtomicBool>) -> Report {
        self.scene.cancel = cancel.clone();
        if let Err(end) = self.scene.begin() {
            return Report::nothing(end);
        }
        area::run(&mut *self.scene, look, &self.terms, &self.asked)
    }

    pub(in crate::native_agent) fn area(&self) -> (Rect, [u32; 2]) {
        (
            self.terms.area,
            [self.scene.live.image.width, self.scene.live.image.height],
        )
    }
}

#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod tests;
