//! A pull stream scoped to a single approved named-window read. One driver
//! request at a time. No passive capture, recording or producer thread.
use super::protocol::{Frame, Image, STALE};
use super::Result;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_millis(250);
pub(super) const WINDOW: Duration = Duration::from_secs(3);
const MAX_FRAMES: usize = 3;
pub(super) const TIMEOUT: &str = "The local frame stream expired. Read the named window again.";

pub(super) struct Latest {
    pub(super) frame: Frame,
    pub(super) captured: Instant,
}

// The operation owns the target binding and cancellation token. Each pull
// goes through the same foreground, geometry and driver checks. Keep just
// the metadata of superseded frames so an old capture cannot be replayed.
pub(super) fn sample(
    stream: bool,
    pull: impl FnMut() -> Result<Frame>,
    valid: impl Fn() -> Result<()>,
) -> Result<Latest> {
    collect(stream, pull, valid, INTERVAL, WINDOW)
}

fn collect(
    stream: bool,
    mut pull: impl FnMut() -> Result<Frame>,
    valid: impl Fn() -> Result<()>,
    interval: Duration,
    window: Duration,
) -> Result<Latest> {
    let mut prior: [Option<Image>; MAX_FRAMES - 1] = [None, None];
    let deadline = Instant::now() + window;
    let mut next = Instant::now();
    for i in 0..MAX_FRAMES {
        while Instant::now() < next {
            let left = next.saturating_duration_since(Instant::now());
            valid()?;
            std::thread::sleep(left.min(Duration::from_millis(15)));
        }
        valid()?;
        let captured = Instant::now();
        if stream && captured >= deadline {
            return Err(TIMEOUT);
        }
        let frame = pull()?;
        valid()?;
        if !stream {
            return Ok(Latest { frame, captured });
        }
        if Instant::now() >= deadline {
            return Err(TIMEOUT);
        }
        if prior.iter().flatten().any(|image| !frame.image.successor_of(image)) {
            return Err(STALE);
        }
        let steady = i > 0 && prior[i - 1].as_ref().is_some_and(|p| frame.image.matches(p));
        if steady || i + 1 == MAX_FRAMES {
            return Ok(Latest { frame, captured });
        }
        prior[i] = Some(frame.image);
        next = captured + interval;
        // Both pixel buffers are dropped here, before the next request.
    }
    Err(STALE)
}

#[cfg(test)]
pub(super) fn replay(pull: impl FnMut() -> Result<Frame>) -> Result<Latest> {
    // Benchmark packet processing only. The source supplies frames synchronously.
    collect(true, pull, || Ok(()), Duration::ZERO, WINDOW)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::Cell;

    fn frame(id: usize, x: i32) -> Frame {
        let png =
            "iVBORw0KGgoAAAANSUhEUgAAAAQAAAADCAIAAAA7ljmRAAAAE0lEQVR4nGPUz/7PAANMcBY6BwA66QGfSfzMgAAAAABJRU5ErkJggg==";
        let target = json!({"surface":"window"});
        Image::unpack(
            json!({"kind":"capture","binding":target,
            "image":{"id":format!("image-{id}"),"kind":"window","scope":"window","width":4,"height":3,"png":png},
            "coordinates":{"space":"window-pixels","nativeSpace":"screen-pixels",
            "origin":"top-left","toNative":[2,0,0,2,x,20]}}),
            &target,
        )
        .unwrap()
    }

    #[test]
    fn default_is_one_capture_and_stream_stops_on_a_matching_pair() {
        let mut pulls = 0;
        let mut pull = || {
            pulls += 1;
            Ok(frame(pulls, 0))
        };
        let one = sample(false, &mut pull, || Ok(())).unwrap();
        assert_eq!(pulls, 1);
        assert!(!one.frame.image.successor_of(&frame(1, 0).image));
        let last = replay(|| {
            pulls += 1;
            Ok(frame(pulls, 0))
        })
        .unwrap();
        assert_eq!(pulls, 3);
        assert!(!last.frame.image.successor_of(&frame(3, 0).image));
        assert!(last.captured >= one.captured);
    }

    #[test]
    fn no_previous_frame_survives_an_error_replay_or_geometry_change() {
        for mode in 0..3 {
            let mut n = 0;
            let outcome = replay(|| {
                n += 1;
                if n == 1 {
                    return Ok(frame(1, 0));
                }
                match mode {
                    0 => Err("driver closed"),
                    1 => Ok(frame(1, 0)),
                    _ => Ok(frame(2, 2)),
                }
            });
            assert!(outcome.is_err());
            assert_eq!(n, 2);
        }
    }

    #[test]
    fn deadline_and_manual_interruption_never_return_stale_pixels() {
        assert!(matches!(
            collect(
                true,
                || panic!("deadline already expired"),
                || Ok(()),
                Duration::ZERO,
                Duration::ZERO
            ),
            Err(TIMEOUT)
        ));
        for stop in 0usize..4 {
            let count = Cell::new(0);
            let mut pulls = 0;
            let result = collect(
                true,
                || {
                    pulls += 1;
                    Ok(frame(pulls, 0))
                },
                || {
                    let tick = count.get();
                    count.set(tick + 1);
                    if tick == stop {
                        Err(STALE)
                    } else {
                        Ok(())
                    }
                },
                Duration::ZERO,
                WINDOW,
            );
            assert!(result.is_err());
            assert_eq!(pulls, stop.div_ceil(2));
        }
    }
}
