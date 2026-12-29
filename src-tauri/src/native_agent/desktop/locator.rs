//! A locator position is never an ordinary Drive observation. Each transition
//! consumes its predecessor. Repetition requires a distinct Watch driver.
mod area;
mod frames;
mod watch;
pub(in crate::native_agent) use area::{AreaTerms, Refused};
pub(in crate::native_agent) use watch::Watch;

use super::{
    check_cancel, driver_program, protocol::Frame, Desktop, Dispatch, Driver, Foreground, Guard, Image, Input, Result,
    WindowImage, STALE,
};
use crate::native_agent::{input_monitor, locator, ocr};
use serde_json::Value;
use std::{
    path::Path,
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};

struct Live {
    driver: Driver,
    window: Foreground,
    binding: Value,
    image: Image,
}

enum Source {
    Live(Box<Live>),
    #[cfg(test)]
    Fixture,
}

pub(in crate::native_agent) struct Candidate {
    app: String,
    position: [i32; 2],
    physical: [i32; 2],
    /// What was read at the found place, for the question. None: nothing.
    text: Option<String>,
    source: Source,
}

pub(in crate::native_agent) struct Verified {
    candidate: Candidate,
    captured: Instant,
    first_id: String,
}

fn active(cancel: &AtomicBool, deadline: Instant) -> Result<()> {
    check_cancel(cancel)?;
    if Instant::now() >= deadline || !input_monitor::armed() {
        return Err(STALE);
    }
    input_monitor::before_dispatch()
}

impl Live {
    fn open(
        desktop: Desktop,
        app: &str,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
        start: fn(&Path, &Arc<AtomicBool>) -> Result<Driver>,
    ) -> Result<(Self, WindowImage, Vec<u8>)> {
        if !desktop.fresh_locator(app) {
            return Err(STALE);
        }
        active(cancel, deadline)?;
        let window = Foreground::get()?;
        let exe = driver_program()?;
        active(cancel, deadline)?;
        window.check()?;
        let mut driver = start(&exe, cancel)?;
        let (binding, Frame { image, png, bytes }) = driver.locator_sample(&window, app, None, cancel, deadline)?;
        let pixels = WindowImage::checked(app, png, &bytes)?;
        Ok((
            Self {
                driver,
                window,
                binding,
                image,
            },
            pixels,
            bytes,
        ))
    }
}

impl Desktop {
    pub(in crate::native_agent) fn locator_candidate(
        self,
        app: &str,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
        infer: impl FnOnce(WindowImage) -> Result<[i32; 2]>,
    ) -> Result<Candidate> {
        let (live, pixels, bytes) = Live::open(self, app, cancel, deadline, Driver::start_locator)?;
        active(cancel, deadline)?;
        let position = infer(pixels)?;
        active(cancel, deadline)?;
        let stop = || active(cancel, deadline).is_err();
        let lines = ocr::lines(&bytes, [live.image.width, live.image.height], &stop).unwrap_or_default();
        let text = locator::line_at(&lines, position).map(str::to_owned);
        drop(bytes);
        active(cancel, deadline)?;
        live.window.check()?;
        let physical = live.image.physical(position, true)?;
        Ok(Candidate {
            app: app.into(),
            position,
            physical,
            text,
            source: Source::Live(Box::new(live)),
        })
    }
}

fn unchanged(previous: &Image, next: &Image, first_id: Option<&str>) -> bool {
    first_id != Some(next.capture_id()) && next.successor_of(previous) && next.matches(previous)
}

impl Live {
    fn left_click(&self, [x, y]: [i32; 2], physical: [i32; 2]) -> Result<Value> {
        let click = Input::Click {
            x,
            y,
            button: "left",
            count: 1,
        };
        let Dispatch::Driver(intent, Some(point)) = self.image.intent(self.binding.clone(), click, true)? else {
            return Err(STALE);
        };
        if point != physical {
            return Err(STALE);
        }
        Ok(intent)
    }

    fn refresh(
        &mut self,
        app: &str,
        first_id: Option<&str>,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<()> {
        let (_, frame) = self
            .driver
            .locator_sample(&self.window, app, Some(&self.binding), cancel, deadline)?;
        if !unchanged(&self.image, &frame.image, first_id) {
            return Err(STALE);
        }
        self.image = frame.image;
        active(cancel, deadline)
    }
}

impl Candidate {
    #[cfg(test)]
    pub(in crate::native_agent) fn fixture(app: &str) -> Self {
        Self {
            app: app.into(),
            position: [7, 8],
            physical: [107, 208],
            text: Some("Save \n as".into()),
            source: Source::Fixture,
        }
    }

    pub(in crate::native_agent) fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    pub(in crate::native_agent) fn label(&self) -> String {
        let [x, y] = self.position;
        let [dx, dy] = self.physical;
        format!("{} at image ({x}, {y}), screen ({dx}, {dy})", self.app)
    }

    pub(in crate::native_agent) fn verify(mut self, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<Verified> {
        active(cancel, deadline)?;
        // The first picture may predate a slow local inference. Grant at most
        // 15 s from the *start* of this separate, freshly approved check.
        let captured = Instant::now();
        let first_id = match &mut self.source {
            Source::Live(live) => {
                let first = live.image.capture_id().to_owned();
                live.refresh(&self.app, None, cancel, deadline)?;
                if live.image.physical(self.position, true)? != self.physical {
                    return Err(STALE);
                }
                first
            }
            #[cfg(test)]
            Source::Fixture => String::new(),
        };
        Image::fresh(captured)?;
        Ok(Verified {
            candidate: self,
            captured,
            first_id,
        })
    }
}

impl Verified {
    pub(in crate::native_agent) fn label(&self) -> String {
        self.candidate.label()
    }

    pub(in crate::native_agent) fn text(&self) -> Option<&str> {
        self.candidate.text()
    }

    pub(in crate::native_agent) fn expires(&self) -> Instant {
        self.captured + Duration::from_secs(15)
    }

    pub(in crate::native_agent) fn send(self, cancel: &Arc<AtomicBool>, deadline: Instant) -> Result<()> {
        let deadline = deadline.min(self.expires());
        active(cancel, deadline)?;
        let Candidate {
            app,
            position,
            physical,
            source,
            ..
        } = self.candidate;
        #[cfg(not(test))]
        let Source::Live(mut live) = source;
        #[cfg(test)]
        let Source::Live(mut live) = source
        else {
            return input_monitor::still_quiet();
        };
        // During the last capture, reject any new input, changed foreground,
        // covered target, stale pixels or reuse of either approved capture.
        let guard = Guard::arm(live.window.clone(), self.captured, cancel)?.with_point(Some(physical));
        guard.check()?;
        live.refresh(&app, Some(&self.first_id), cancel, deadline)?;
        let intent = live.left_click(position, physical)?;
        active(cancel, deadline)?;
        let result = live.driver.click_once(intent, guard, cancel, deadline);
        input_monitor::after_dispatch(result.is_ok());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_fresh_id_cannot_hide_changed_pixels_or_screen_projection() {
        // Same small PNG as the protocol fixture. Only its digest and geometry
        // are inspected here, neither desktop nor inference is opened.
        let image = |id: &str, left: i32, changed: bool| {
            let png = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAE0lEQVR4nGPUz/7PAANMcBY6BwA66QGfSfzMgAAAAABJRU5ErkJggg==";
            let png = if changed {
                png.replace("GPUz", "GPUw")
            } else {
                png.into()
            };
            let target = json!({"surface":"s"});
            let response = json!({"kind":"capture","binding":target,
                "image":{"id":id,"kind":"window","scope":"s","width":4,"height":3,"png":png},
                "coordinates":{"space":"window-pixels","nativeSpace":"screen-pixels",
                    "origin":"top-left","toNative":[2,0,0,2,left,20]}});
            Image::decode(response, &target).unwrap().0
        };
        let prior = image("second", -8, false);
        assert!(unchanged(&prior, &image("third", -8, false), Some("first")));
        for other in [
            image("first", -8, false),
            image("second", -8, false),
            image("third", -7, false),
            image("third", -8, true),
        ] {
            assert!(!unchanged(&prior, &other, Some("first")));
        }
    }
}
