//! Pictures of one agreed window while the area mode runs, from a second
//! process of ours (`desktop_driver/stream`). It ends with the driver it was
//! started beside, and as soon as this value goes. The pictures are only a
//! faster look: the driver and the loop decide whether the window is still the
//! one that was agreed to.
use super::{Driver, Foreground, Image};
use crate::{
    desktop_driver::stream::options::arguments,
    native_agent::region::{
        windows::{now_ns, LocalName, Reader},
        After, Error, Target,
    },
};
use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Child, ChildStdin, ChildStdout},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

const FPS: u32 = 60;
const SLOTS: u32 = 3;
const READY: Duration = Duration::from_secs(1);
const READY_LINE: u64 = 2048;
const TURN: Duration = Duration::from_millis(4);

pub(super) struct Frames {
    child: Child,
    // The stream ends when its input closes, and stops when nobody holds the
    // other end of its output.
    _pipes: (ChildStdin, BufReader<ChildStdout>),
    reader: Reader<'static>,
    /// Only newer pictures are of use: the last click was here.
    after_ns: u64,
}

pub(super) struct Seen {
    pub(super) sequence: u64,
    pub(super) rgb: Vec<u8>,
    pub(super) age: Duration,
}

pub(super) enum Next {
    New(Seen),
    Still,
    Lost,
}

/// The frames are pixels of the screen. A picture that the driver made smaller
/// has other pixels, and its area would be in another place.
fn target(window: &Foreground, image: &Image, helper_pid: u32) -> Option<Target> {
    let [l, t, r, b] = window.drawn();
    let [x, y, width, height] = image.rect;
    let same = [x, y, x.checked_add(width)?, y.checked_add(height)?] == [l, t, r, b];
    let size = [u32::try_from(width).ok()?, u32::try_from(height).ok()?];
    (same && size == [image.width, image.height]).then_some(Target {
        helper_pid,
        hwnd: u32::try_from(window.identity().0).ok()?,
        x,
        y,
        width: size[0],
        height: size[1],
        slots: SLOTS,
    })
}

/// One line, or nothing. The thread ends with the process.
fn ready(output: ChildStdout, until: Instant, stop: &AtomicBool) -> Option<(Vec<u8>, BufReader<ChildStdout>)> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("area-frames".into())
        .spawn(move || {
            let mut output = BufReader::new(output);
            let mut line = Vec::new();
            if output.by_ref().take(READY_LINE).read_until(b'\n', &mut line).is_ok() {
                let _ = tx.send((line, output));
            }
        })
        .ok()?;
    while Instant::now() < until && !stop.load(Ordering::Acquire) {
        match rx.recv_timeout(Duration::from_millis(15)) {
            Ok(answer) => return Some(answer),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

impl Frames {
    /// Nothing when Windows cannot capture, the window was scaled or the first
    /// answer takes too long. The driver is then the only eye.
    pub(super) fn start(
        exe: &Path,
        mode: &str,
        driver: &Driver,
        window: &Foreground,
        image: &Image,
        stop: &Arc<AtomicBool>,
    ) -> Option<Self> {
        let mut wanted = target(window, image, 0)?;
        let name = LocalName::new().ok()?;
        let mut line = arguments(name.as_str(), &wanted, FPS);
        line[0] = mode.into();
        let mut child = super::super::driver::helper_command(exe, exe.parent()?, &line)
            .spawn()
            .ok()?;
        driver.adopt(&mut child).ok()?;
        wanted.helper_pid = child.id();
        let pipes = child.stdin.take().zip(child.stdout.take());
        let stopped = stop.clone();
        let opened = pipes.and_then(|(input, output)| {
            let (line, output) = ready(output, Instant::now() + READY, stop)?;
            let active = move || !stopped.load(Ordering::Acquire);
            let reader = Reader::open(wanted, &name, FPS, &line, active).ok()?;
            Some(((input, output), reader))
        });
        let Some((pipes, reader)) = opened else {
            end(&mut child);
            return None;
        };
        Some(Self {
            child,
            _pipes: pipes,
            reader,
            after_ns: 0,
        })
    }

    #[cfg(test)]
    pub(super) fn pid(&self) -> u32 {
        self.child.id()
    }

    /// From now on only pictures made after this moment count.
    pub(super) fn clicked(&mut self) {
        self.after_ns = now_ns();
    }

    pub(super) fn next(&mut self, sequence: u64, wait: Duration) -> Next {
        let until = Instant::now() + wait;
        loop {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return Next::Lost;
            }
            let after = After {
                sequence,
                time_ns: self.after_ns,
            };
            match self.reader.next(after, None, now_ns) {
                Ok(frame) => {
                    let age = Duration::from_nanos(now_ns().saturating_sub(frame.captured_ns));
                    return Next::New(Seen {
                        sequence: frame.sequence,
                        rgb: colours(&frame.bgra),
                        age,
                    });
                }
                // Nothing newer, too old, or being written right now.
                Err(Error::Stale | Error::Unstable) => {}
                Err(_) => return Next::Lost,
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Next::Still;
            }
            thread::sleep(left.min(TURN));
        }
    }
}

/// Up to 60 pictures a second go through here, and this file is compiled for its size: writing into bytes that are
/// there already takes less than half the time of adding them pixel by pixel.
fn colours(bgra: &[u8]) -> Vec<u8> {
    let pixels = bgra.as_chunks::<4>().0;
    let mut rgb = vec![0; pixels.len() * 3];
    for (into, &[blue, green, red, _]) in rgb.as_chunks_mut().0.iter_mut().zip(pixels) {
        *into = [red, green, blue];
    }
    rgb
}

#[cfg(test)]
#[test]
fn every_pixel_keeps_its_colour() {
    let bgra: Vec<u8> = (0..=255).collect();
    let rgb = colours(&bgra);
    assert_eq!(rgb.len(), 64 * 3);
    assert!((0..64u8).all(|n| rgb[usize::from(n) * 3..][..3] == [n * 4 + 2, n * 4 + 1, n * 4]));
}

fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Frames {
    fn drop(&mut self) {
        end(&mut self.child);
    }
}
