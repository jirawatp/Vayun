// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Workers/Capture/Program.cs, Sources/System/Native.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Pictures from the compositor: when a graphics device, a capture and the
//! memory for the pixels are made, which frame counts, and when all of it
//! goes. The calls themselves are in `gpu.rs`, so all of this is tested
//! anywhere.
use super::{
    image, place, unavailable,
    worker::{Pixels, Source},
    Geometry, Surface, ELSEWHERE,
};
use crate::{
    desktop_driver::{
        directory::{identity::Window, system::Hwnd},
        request::{Bell, Request, Settle},
        screen::Rect,
        wire::{Code, Failure, Result},
    },
    resample::Pixel,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// How long the window may take to send its first frame. A window that never
/// draws anything new still sends one when the capture starts.
const FIRST_FRAME: Duration = Duration::from_millis(1500);
/// Windows tells us about each frame. If it ever does not, this is how long it
/// takes until the frame is found anyway.
const LOOK: Duration = Duration::from_millis(100);
/// The same as `FIRST_FRAME` for the first frame and its pixels together.
const PIXELS: Duration = Duration::from_millis(2000);

/// After its last frame a window counts as quiet when this much time passed.
const QUIET: Duration = Duration::from_millis(80);

pub(super) const FAILED: Failure = unavailable("Windows could not capture this window.");
const NO_FRAME: Failure = unavailable("The window sent no picture in time.");
const NO_PIXELS: Failure = unavailable("The graphics card gave no pixels in time.");
pub(super) const GONE: Failure = unavailable("This screen is gone or has another size now.");
const CLOSED: Failure = unavailable("The window closed during the capture.");
const CHANGED: Failure = unavailable("The window changed its size during the capture.");

/// The calls of Windows that a picture needs. Everything undoes itself when it
/// is dropped. A failure says `FAILED` unless something better is known.
pub(super) trait Graphics {
    type Item;
    type Device;
    type Capture;
    type Frame;
    /// Memory that the graphics card writes and we read.
    type Memory;
    fn window(&self, window: Hwnd) -> Result<Self::Item>;
    /// The display that shows the whole area, and where it is.
    fn display(&self, area: Rect) -> Result<(Self::Item, Rect)>;
    fn size(&self, item: &Self::Item) -> Result<[u32; 2]>;
    fn device(&self) -> Result<Self::Device>;
    /// `false` when the device is lost for good.
    fn alive(&self, device: &Self::Device) -> bool;
    /// Everything for a capture, which does not run yet. The bell rings for
    /// every frame and at the end.
    fn open(&self, device: &Self::Device, item: &Self::Item, size: [u32; 2], bell: Bell) -> Result<Self::Capture>;
    fn run(&self, capture: &Self::Capture) -> Result<()>;
    /// The window or the display is gone. No more frames come.
    fn ended(&self, capture: &Self::Capture) -> bool;
    /// The oldest waiting frame.
    fn next(&self, capture: &Self::Capture) -> Result<Option<Self::Frame>>;
    /// The size of what the frame shows.
    fn content(&self, frame: &Self::Frame) -> Result<Option<[u32; 2]>>;
    fn memory(&self, device: &Self::Device, size: [u32; 2]) -> Result<Self::Memory>;
    /// Starts to copy the frame.
    fn copy(&self, device: &Self::Device, memory: &mut Self::Memory, frame: &Self::Frame) -> Result<()>;
    /// Hands over the copied rows of BGRA from top to bottom. `None` while the
    /// graphics card is still copying.
    fn rows<T>(
        &self,
        device: &Self::Device,
        memory: &mut Self::Memory,
        read: impl FnOnce(&mut dyn Iterator<Item = &[u8]>) -> T,
    ) -> Result<Option<T>>;
}

/// A capture that does not run yet.
struct Ready<C> {
    window: Window,
    size: [u32; 2],
    capture: C,
}

/// The window whose pixels are in the memory, and when they were read.
struct Shown {
    window: Window,
    at: Instant,
}

/// The device and the memory for the pixels stay between pictures. Nothing
/// else does: no capture runs while the client is not waiting for a picture.
pub(super) struct Compositor<G: Graphics> {
    ready: Option<Ready<G::Capture>>,
    /// For a picture of this size. It is always written before it is read.
    memory: Option<(G::Memory, [u32; 2])>,
    shown: Option<Shown>,
    device: Option<G::Device>,
    /// The last capture sent no frame at all.
    silent: bool,
    surface: Arc<dyn Surface>,
    /// Outlives everything it made.
    graphics: G,
}

/// The limit is ours, so its end is a missed picture and not the end of the
/// client's request.
fn missed(waited: Result<()>, late: Failure) -> Result<()> {
    waited.map_err(|failure| match failure.code {
        Code::DeadlineExceeded => late,
        _ => failure,
    })
}

impl<G: Graphics> Source for Compositor<G> {
    fn prepare(&mut self, window: &Window, settle: &Settle, request: &Request) -> Result<bool> {
        self.forget();
        let Some(device) = &self.device else {
            return Ok(false);
        };
        let item = self.graphics.window(window.hwnd())?;
        let size = self.graphics.size(&item)?;
        Geometry::new([0, 0], size, 1)?;
        self.ready = Some(Ready {
            window: window.clone(),
            size,
            capture: self.graphics.open(device, &item, size, request.bell())?,
        });
        let seen = match self.before(window, settle)? {
            Some(before) => self.watch(&item, size, before, settle, request),
            None => Ok(false),
        };
        match seen {
            Err(failure) if failure.stops() => {
                self.forget();
                Ok(false)
            }
            seen => seen,
        }
    }

    fn forget(&mut self) {
        self.ready = None;
    }

    fn grab(&mut self, window: &Window, request: &Request) -> Result<Pixels> {
        let hwnd = window.hwnd();
        let ready = self.ready.take().filter(|ready| ready.window.same(window));
        // The item first: a window that is gone then costs no device.
        let item = self.graphics.window(hwnd)?;
        let surface = self.surface.clone();
        self.pixels(&item, Some(window), ready, request, |size| {
            place(size, surface.frame(hwnd), surface.bounds(hwnd))
        })
    }

    fn grab_display(&mut self, area: Rect, request: &Request) -> Result<Pixels> {
        self.forget();
        let (item, all) = self.graphics.display(area)?;
        // Otherwise a pixel of the picture is not a pixel of the screen.
        self.pixels(&item, None, None, request, |size| {
            (all == area && all.size() == Some(size)).then_some(all).ok_or(GONE)
        })
    }

    fn sound(&mut self, failure: &Failure) -> bool {
        // One window may have nothing to show. Twice in a row it may as well
        // be the device, which does not always know that it is lost.
        if *failure == NO_FRAME && std::mem::replace(&mut self.silent, true) {
            return false;
        }
        let window = [NO_FRAME, GONE, CLOSED, CHANGED, ELSEWHERE].contains(failure);
        let device = self.device.as_ref();
        window && device.is_none_or(|device| self.graphics.alive(device))
    }
}

impl<G: Graphics> Compositor<G> {
    pub(super) fn new(graphics: G, surface: Arc<dyn Surface>) -> Self {
        Self {
            ready: None,
            memory: None,
            shown: None,
            device: None,
            silent: false,
            surface,
            graphics,
        }
    }

    fn pixels(
        &mut self,
        item: &G::Item,
        window: Option<&Window>,
        ready: Option<Ready<G::Capture>>,
        request: &Request,
        place: impl FnOnce([u32; 2]) -> Result<Rect>,
    ) -> Result<Pixels> {
        let graphics = &self.graphics;
        let size = graphics.size(item)?;
        Geometry::new([0, 0], size, 1)?;
        let device = match &mut self.device {
            Some(device) => &*device,
            none => &*none.insert(graphics.device()?),
        };
        request.check()?;
        let mut heard = request.heard();
        // Our input can have changed the size of the window.
        let capture = match ready.filter(|ready| ready.size == size) {
            Some(ready) => ready.capture,
            None => graphics.open(device, item, size, request.bell())?,
        };
        // Only now, after every check: no frame can be older than that.
        graphics.run(&capture)?;
        let (first, pixels) = (request.within(FIRST_FRAME), request.within(PIXELS));
        let frame = loop {
            // Asked first: a frame may arrive just before the end.
            let ended = graphics.ended(&capture);
            match graphics.next(&capture)? {
                Some(frame) => break frame,
                None if ended => return Err(CLOSED),
                None => missed(first.listen(&mut heard, LOOK), NO_FRAME)?,
            }
        };
        self.silent = false;
        if graphics.content(&frame)? != Some(size) {
            return Err(CHANGED);
        }
        let area = place(size)?;
        self.copy(&frame, size)?;
        let rgb = self.read(&pixels, |rows| opaque(rows, size))??;
        self.shown = window.map(|window| Shown {
            window: window.clone(),
            at: request.now(),
        });
        Ok(Pixels { area, rgb })
    }

    /// Puts the frame into the memory.
    fn copy(&mut self, frame: &G::Frame, size: [u32; 2]) -> Result<()> {
        self.shown = None;
        let device = self.device.as_ref().ok_or(FAILED)?;
        let memory = match &mut self.memory {
            Some((memory, room)) if *room == size => memory,
            other => {
                // The old one first, so that there are never two.
                *other = None;
                &mut other.insert((self.graphics.memory(device, size)?, size)).0
            }
        };
        self.graphics.copy(device, memory, frame)
    }

    /// Reads the memory once the frame is in it.
    fn read<T>(&mut self, limited: &Request, read: impl Fn(&mut dyn Iterator<Item = &[u8]>) -> T) -> Result<T> {
        let device = self.device.as_ref().ok_or(FAILED)?;
        let (memory, _) = self.memory.as_mut().ok_or(FAILED)?;
        loop {
            if let Some(done) = self.graphics.rows(device, memory, &read)? {
                return Ok(done);
            }
            missed(limited.wait(Duration::from_millis(2)), NO_PIXELS)?;
        }
    }

    /// The last picture as a digest, if it shows this window as it was before
    /// a message to it. Without it the wait may not end early.
    fn before(&mut self, window: &Window, settle: &Settle) -> Result<Option<u64>> {
        let old = |shown: &Shown| shown.at < settle.input && shown.window.same(window);
        if !settle.directed || !self.shown.as_ref().is_some_and(old) {
            return Ok(None);
        }
        let (Some(device), Some((memory, _))) = (&self.device, &mut self.memory) else {
            return Ok(None);
        };
        self.graphics.rows(device, memory, digest)
    }

    /// Looks at the window until the wait is over. `true`: it looks different
    /// from `before` and drew nothing more for a while. What is seen here only
    /// decides about the time. The picture comes from another capture, which
    /// starts after all checks.
    fn watch(
        &mut self,
        item: &G::Item,
        size: [u32; 2],
        before: u64,
        settle: &Settle,
        request: &Request,
    ) -> Result<bool> {
        let limited = request.until(settle.end);
        let device = self.device.as_ref().ok_or(FAILED)?;
        let mut heard = request.heard();
        let capture = self.graphics.open(device, item, size, request.bell())?;
        self.graphics.run(&capture)?;
        // The newest frame that was not compared yet, and when it came. The
        // pool has two buffers, so one frame may stay here.
        let mut newest: Option<(G::Frame, Instant)> = None;
        loop {
            let now = request.now();
            if now >= settle.end {
                return Ok(false);
            }
            if self.graphics.ended(&capture) {
                return Err(CLOSED);
            }
            while let Some(frame) = self.graphics.next(&capture)? {
                if self.graphics.content(&frame)? != Some(size) {
                    return Err(CHANGED);
                }
                newest = Some((frame, now));
            }
            let quiet = newest.as_ref().map_or(settle.end, |(_, at)| *at + QUIET);
            if quiet > now {
                request.listen(&mut heard, quiet.min(settle.end) - now)?;
            } else if let Some((frame, _)) = newest.take() {
                self.copy(&frame, size)?;
                let seen = match self.read(&limited, digest) {
                    // The wait was over first.
                    Err(NO_PIXELS) => return Ok(false),
                    seen => seen?,
                };
                if seen != before {
                    return Ok(true);
                }
            }
        }
    }
}

/// One number for all pixels, without their alpha, which no picture shows. Two
/// different pictures can have the same one, by a rare chance. Then a wait is
/// as long as it always was.
fn digest(rows: &mut dyn Iterator<Item = &[u8]>) -> u64 {
    const COLOURS: u64 = 0x00ff_ffff_00ff_ffff;
    const ODD: u64 = 0x9e37_79b9_7f4a_7c15;
    let mix = |sum: u64, more: u64| (sum ^ more).wrapping_mul(ODD).rotate_left(23);
    // Four sums side by side, because each step waits for the one before.
    let mut sums = [1, 2, 3, 4];
    for row in rows {
        let (blocks, rest) = row.as_chunks::<32>();
        for block in blocks {
            for (sum, word) in sums.iter_mut().zip(block.as_chunks::<8>().0) {
                *sum = mix(*sum, u64::from_le_bytes(*word) & COLOURS);
            }
        }
        for pixel in rest.as_chunks::<4>().0 {
            sums[0] = mix(sums[0], u64::from(u32::from_le_bytes(*pixel)) & COLOURS);
        }
    }
    sums.into_iter().fold(0, mix)
}

fn opaque(rows: &mut dyn Iterator<Item = &[u8]>, size: [u32; 2]) -> Result<Vec<Pixel>> {
    let mut rgb = image::room(size)?;
    rows.for_each(|row| image::append(row, &mut rgb));
    Ok(rgb)
}

#[cfg(test)]
mod tests;
