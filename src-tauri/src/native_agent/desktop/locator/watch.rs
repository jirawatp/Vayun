//! One approved run, one foreground process, one window and one driver.
//! The match may not move: `area` has the mode for that. Each dispatch consumes a
//! fresh inference and a second pixel-identical capture at the pipe boundary.
use super::{
    active, check_cancel, input_monitor, Desktop, Driver, Frame, Guard, Image, Live, Result, WindowImage, STALE,
};
use crate::native_agent::{locator, ocr};
use std::{
    collections::BTreeSet,
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};
use vayun_vision::{control, watch::Reference, Rgb};

const MAX_CLICKS: u32 = 1_000;
const MAX_DURATION: Duration = Duration::from_secs(120);
const MAX_AGE: Duration = Duration::from_secs(1);
const GAP: Duration = Duration::from_millis(200);
const CHANGED: &str = "The approved control or its surroundings could not be verified.";
const CLOSED: &str = "The approved click run is unavailable or has reached its limit.";

pub(in crate::native_agent) struct Watch {
    label: String,
    source: Option<Source>,
    remaining: Option<u32>,
    until: Instant,
}

enum Source {
    Live(Box<Run>),
    #[cfg(test)]
    Fixture,
}

struct Run {
    live: Live,
    app: String,
    cancel: Arc<AtomicBool>,
    reference: Reference,
    ids: BTreeSet<String>,
    next: Instant,
}

// No full image survives a request for permission, a click or a sleep.
struct Sample {
    size: [u32; 2],
    rgb: Vec<u8>,
    lines: Vec<(String, [u32; 4])>,
    position: [i32; 2],
    scale: f64,
}

fn in_scope(size: [u32; 2], scale: f64, [x, y]: [i32; 2]) -> bool {
    let [w, h] = size.map(|n| n as i32);
    if !(0..w).contains(&x) || !(0..h).contains(&y) {
        return false;
    }
    let Some(buttons) = control::buttons_corner([w, h], scale, "win32") else {
        return false;
    };
    !control::touches([x, y, x + 1, y + 1], Some(buttons))
}

impl Sample {
    fn observe(
        image: &Image,
        pixels: WindowImage,
        bytes: Vec<u8>,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
        infer: impl FnOnce(WindowImage) -> Result<[i32; 2]>,
    ) -> Result<Self> {
        active(cancel, deadline)?;
        let size = [image.width, image.height];
        let [_, _, width, height] = image.rect;
        let scale = (f64::from(width) / f64::from(size[0])).min(f64::from(height) / f64::from(size[1]));
        let lines = ocr::lines(&bytes, size, &|| active(cancel, deadline).is_err());
        active(cancel, deadline)?;
        let lines = lines?;
        let position = infer(pixels)?;
        active(cancel, deadline)?;
        if !in_scope(size, scale, position) {
            return Err(CHANGED);
        }
        let (rgb, decoded) = locator::decode(&bytes).ok_or(CHANGED)?;
        if decoded != size {
            return Err(CHANGED);
        }
        Ok(Self {
            size,
            rgb,
            lines,
            position,
            scale,
        })
    }

    fn frame(&self) -> Result<Rgb<'_>> {
        Rgb::new(self.size[0] as usize, self.size[1] as usize, &self.rgb).ok_or(CHANGED)
    }
}

impl Desktop {
    pub(in crate::native_agent) fn watch_candidate(
        self,
        app: &str,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
        infer: impl FnOnce(WindowImage) -> Result<[i32; 2]>,
    ) -> Result<Watch> {
        let (live, pixels, bytes) = Live::open(self, app, cancel, deadline, Driver::start_watch)?;
        let sample = Sample::observe(&live.image, pixels, bytes, cancel, deadline, infer)?;
        let reference =
            Reference::new(sample.frame()?, sample.position, None, &sample.lines, sample.scale).ok_or(CHANGED)?;
        let [x, y] = sample.position;
        let [dx, dy] = live.image.physical(sample.position, true)?;
        active(cancel, deadline)?;
        live.window.check()?;
        let run = Run {
            app: app.into(),
            cancel: cancel.clone(),
            reference,
            ids: BTreeSet::from([live.image.capture_id().to_owned()]),
            next: Instant::now(),
            live,
        };
        Ok(Watch {
            label: format!("{app} at image ({x}, {y}), screen ({dx}, {dy})"),
            source: Some(Source::Live(Box::new(run))),
            remaining: None,
            until: deadline,
        })
    }
}

impl Run {
    fn click(
        &mut self,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
        infer: impl FnOnce(WindowImage) -> Result<[i32; 2]>,
    ) -> Result<()> {
        if !Arc::ptr_eq(cancel, &self.cancel) || Instant::now() < self.next {
            return Err(CLOSED);
        }
        active(cancel, deadline)?;
        let live = &mut self.live;
        let (_, Frame { image, png, bytes }) =
            live.driver
                .locator_sample(&live.window, &self.app, Some(&live.binding), cancel, deadline)?;
        if !image.successor_of(&live.image) || !self.ids.insert(image.capture_id().to_owned()) {
            return Err(STALE);
        }
        let pixels = WindowImage::checked(&self.app, png, &bytes)?;
        let sample = Sample::observe(&image, pixels, bytes, cancel, deadline, infer)?;
        let position = sample.position;
        if !self.reference.matches(sample.frame()?, position, &sample.lines) {
            return Err(CHANGED);
        }
        drop(sample);
        let physical = image.physical(position, true)?;
        live.image = image;
        active(cancel, deadline)?;
        let guard = Guard::arm(live.window.clone(), Instant::now(), cancel)?.with_point(Some(physical));
        guard.check()?;
        // A slow inference cannot authorize dispatch on an old or changed
        // picture. The exact same pixels must be captured again within 1 s
        // of the write, even if the control matcher tolerated a small shift.
        let until = deadline.min(Instant::now() + MAX_AGE);
        live.refresh(&self.app, None, cancel, until)?;
        if !self.ids.insert(live.image.capture_id().to_owned()) {
            return Err(STALE);
        }
        let intent = live.left_click(position, physical)?;
        active(cancel, until)?;
        // Each click is held back while the person speaks, also after the first one.
        input_monitor::quiet()?;
        let result = live.driver.watch_click(intent, guard, cancel, until);
        input_monitor::after_dispatch(result.is_ok());
        result?;
        self.next = Instant::now() + GAP;
        Ok(())
    }
}

impl Watch {
    #[cfg(test)]
    pub(in crate::native_agent) fn fixture(app: &str) -> Self {
        Self {
            label: format!("{app} at image (7, 8), screen (107, 208)"),
            source: Some(Source::Fixture),
            remaining: None,
            until: Instant::now() + MAX_DURATION,
        }
    }

    pub(in crate::native_agent) fn label(&self) -> String {
        self.label.clone()
    }

    pub(in crate::native_agent) fn text(&self) -> Option<&str> {
        match self.source.as_ref()? {
            Source::Live(run) => run.reference.text(),
            #[cfg(test)]
            Source::Fixture => None,
        }
    }

    pub(in crate::native_agent) fn approve(&mut self, max_clicks: u32, deadline: Instant) -> Result<()> {
        let now = Instant::now();
        if self.remaining.is_some()
            || self.source.is_none()
            || !(1..=MAX_CLICKS).contains(&max_clicks)
            || now >= self.until.min(deadline)
            || deadline > now + MAX_DURATION
        {
            self.source = None;
            return Err(CLOSED);
        }
        self.remaining = Some(max_clicks);
        self.until = self.until.min(deadline);
        Ok(())
    }

    pub(in crate::native_agent) fn click(
        &mut self,
        cancel: &Arc<AtomicBool>,
        deadline: Instant,
        infer: impl FnOnce(WindowImage) -> Result<[i32; 2]>,
    ) -> Result<()> {
        // Only a fully acknowledged dispatch can return the driver to the
        // same run. No retry after an expired approval or uncertain input.
        let mut source = self.source.take().ok_or(CLOSED)?;
        let remaining = self.remaining.and_then(|n| n.checked_sub(1)).ok_or(CLOSED)?;
        self.until = self.until.min(deadline);
        check_cancel(cancel)?;
        if Instant::now() >= self.until {
            return Err(CLOSED);
        }
        let clicked = match &mut source {
            Source::Live(run) => run.click(cancel, self.until, infer),
            #[cfg(test)]
            Source::Fixture => input_monitor::quiet(),
        };
        if clicked == Err(input_monitor::SPOKEN) {
            // Certainly not sent, so the run can go on.
            self.source = Some(source);
            return clicked;
        }
        clicked?;
        self.remaining = Some(remaining);
        if remaining > 0 {
            self.source = Some(source);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never(_: WindowImage) -> Result<[i32; 2]> {
        panic!("a fixture must never run inference")
    }

    #[test]
    fn a_control_is_inside_the_picture_and_not_in_the_system_corner() {
        let inside = |point| in_scope([800, 600], 1.0, point);
        assert!(inside([0, 0]) && inside([799, 599]) && inside([519, 63]));
        for point in [[520, 63], [800, 200], [-1, 200], [200, 600], [i32::MAX, i32::MAX]] {
            assert!(!inside(point));
        }
        assert!(in_scope([800, 600], 2.0, [520, 63]));
    }

    #[test]
    fn a_single_consent_cannot_be_extended_reused_or_recovered_after_interruption() {
        let cancel = Arc::new(AtomicBool::new(false));
        let until = Instant::now() + Duration::from_secs(10);
        let mut watch = Watch::fixture("Notes");
        assert!(watch.click(&cancel, until, never).is_err());
        assert!(watch.approve(1, until).is_err());
        let mut watch = Watch::fixture("Notes");
        watch.approve(2, until).unwrap();
        watch.click(&cancel, until, never).unwrap();
        watch.click(&cancel, until, never).unwrap();
        assert!(watch.click(&cancel, until, never).is_err());
        assert!(watch.approve(1, until).is_err());
        for (count, expiry) in [
            (0, until),
            (MAX_CLICKS + 1, until),
            (1, Instant::now()),
            (1, until + MAX_DURATION),
        ] {
            let mut watch = Watch::fixture("Notes");
            assert!(watch.approve(count, expiry).is_err());
            assert!(watch.approve(1, until).is_err());
        }
        for reason in ["cancel", "expire", "renew"] {
            let mut watch = Watch::fixture("Notes");
            watch.approve(2, until).unwrap();
            let failed = match reason {
                "cancel" => watch.click(&Arc::new(AtomicBool::new(true)), until, never),
                "expire" => watch.click(&cancel, Instant::now(), never),
                _ => watch.approve(1, until),
            };
            assert!(failed.is_err());
            assert!(watch.click(&cancel, until, never).is_err());
        }
    }
}
