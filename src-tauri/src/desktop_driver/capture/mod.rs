// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Capture/NativeCapture.cs, Sources/Capture/NativeWindowPixels.cs, Sources/System/Native.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Pictures of one bound window: the window's own pixels from the compositor,
//! so nothing that covers it is in them. A picture only reads. The window is
//! never shown, raised, activated or asked to paint, and no input is sent.
//!
//! A picture is complete or there is none. A window that cannot be pictured
//! right now gets a reply without pixels, which the client refuses while the
//! session stays usable. Everything that casts doubt on the window itself, a
//! stop and a graphics driver that hangs are errors, which end the session.
mod compositor;
pub(crate) mod digest;
pub(super) mod display;
#[cfg(windows)]
mod gpu;
mod image;
#[cfg(all(test, windows))]
mod painted;
pub(crate) mod registry;
#[cfg(windows)]
pub(crate) mod win32;
mod worker;

use super::{
    directory::{
        binding::Binding,
        identity::Window,
        system::{Hwnd, System},
    },
    request::Request,
    screen::{require_interactive, Layout, Rect},
    session::Context,
    wire::{Code, Failure, Result},
};
pub(super) use image::Want;
use registry::Geometry;
use serde_json::{json, Value};
use std::sync::Arc;
use worker::{Job, Subject, Worker};

/// Names the client looks for in `hello`.
pub(super) const CAPABILITIES: &[&str] = &["nativeCapture", "nativeCaptureKinds", digest::CAPABILITY];

/// What Windows says about a window's place and its pictures. Every call only
/// reads. Rectangles are physical screen pixels.
pub(crate) trait Surface: Send + Sync {
    fn minimized(&self, window: Hwnd) -> bool;
    /// The window's rectangle. It can include borders nobody sees.
    fn bounds(&self, window: Hwnd) -> Option<Rect>;
    /// The part the compositor draws.
    fn frame(&self, window: Hwnd) -> Option<Rect>;
    /// Zero when unknown.
    fn dpi(&self, window: Hwnd) -> u32;
    /// The program asked Windows to keep this window out of pictures. `None`:
    /// Windows did not say. That is no reason to refuse: Windows itself leaves
    /// such content out of every picture.
    fn protected(&self, window: Hwnd) -> Option<bool>;
    /// Returns once everything drawn so far is on the screen.
    fn composed(&self);
}

const fn unavailable(reason: &'static str) -> Failure {
    Failure::new(Code::ObservationUnavailable, reason)
}

/// Whether a picture of this window may be taken and can show it. Unknown is
/// no, except for `Surface::protected`. Asked again after the pixels, because a
/// program can change both.
pub(crate) fn readable(system: &dyn System, surface: &dyn Surface, window: Hwnd) -> Result<()> {
    if !system.visible(window) || surface.minimized(window) {
        return Err(unavailable("The window is hidden or minimized."));
    }
    if system.cloaked(window) != Some(false) {
        return Err(unavailable("The window is not shown on this desktop."));
    }
    if surface.protected(window) == Some(true) {
        return Err(unavailable("The window does not allow pictures of itself."));
    }
    Ok(())
}

/// What this part keeps between captures: one thread with its graphics device.
#[derive(Default)]
pub(crate) struct State(Option<Eyes>);

struct Eyes {
    surface: Arc<dyn Surface>,
    worker: Worker,
}

impl State {
    fn eyes(&mut self) -> Result<&mut Eyes> {
        #[cfg(windows)]
        if self.0.is_none() {
            self.0 = Some(win32::eyes());
        }
        self.0
            .as_mut()
            .ok_or(Failure::unsupported("this driver cannot take pictures here"))
    }
}

/// The whole `result` of a `capture` of kind `window`. The session has checked
/// the request, its operation and the 1..=4096 limit of `max`. The request
/// already ends with the operation.
pub(super) fn window(cx: &mut Context, binding: &Binding, max: u32, want: Want, request: &Request) -> Result<Value> {
    let taken = picture(cx, binding, max, want, request);
    if let (Err(_), Some(eyes)) = (&taken, &mut cx.capture.0) {
        eyes.worker.forget();
    }
    match taken {
        // One missed frame must not cost the client its driver and the pause
        // that follows. The client refuses any image with a stop reason.
        Err(failure) if failure.code == Code::ObservationUnavailable => {
            Ok(json!({"kind": "capture", "binding": binding.value(),
            "image": {"kind": "window", "scope": binding.surface, "stopReasons": [failure.detail]}}))
        }
        other => other,
    }
}

/// Waits until our last input had its effect. `true` if there was something to
/// wait for. Meanwhile the capture is made ready, and after a message to the
/// window the thread looks for the effect.
fn settled(cx: &mut Context, binding: &Binding, request: &Request) -> Result<bool> {
    let Some(settle) = cx.last_input.pending(request) else {
        return cx.last_input.settle(request);
    };
    // Nothing is opened for a window that may not be pictured. The answer to
    // the client comes from the same questions after the wait.
    let window = cx.windows.resolve(binding);
    let eyes = cx.capture.eyes()?;
    let readable = |window: &Window| readable(&**cx.windows.system(), &*eyes.surface, window.hwnd());
    let window = window.ok().filter(|window| readable(window).is_ok());
    if !window.is_some_and(|window| eyes.worker.prepare(window, settle, request)) {
        cx.last_input.settle(request)?;
    }
    request.check()?;
    Ok(true)
}

fn picture(cx: &mut Context, binding: &Binding, max: u32, want: Want, request: &Request) -> Result<Value> {
    let desktop = cx.desktop.clone();
    require_interactive(&*desktop, request)?;
    let settle = settled(cx, binding, request)?;
    require_interactive(&*desktop, request)?;

    let whole = cx.windows.whole(cx.windows.resolve(binding)?)?;
    let window = whole.window().clone();
    let system = cx.windows.system().clone();
    let eyes = cx.capture.eyes()?;
    let surface = eyes.surface.clone();
    let hwnd = window.hwnd();
    readable(&*system, &*surface, hwnd)?;
    let layout = desktop.layout()?;
    usable(&layout)?;
    let physical = surface.bounds(hwnd).filter(|area| area.size().is_some());
    let physical = physical.ok_or(Failure::stale("the window has no rectangle"))?;
    let dpi = surface.dpi(hwnd);

    let taken = eyes.worker.take(
        Job {
            of: Subject::Window(window),
            settle,
            max,
            want,
        },
        request,
    )?;

    // The picture counts only if everything it depends on is still the same.
    let same = cx.windows.resolve(binding)?.hwnd() == hwnd;
    require_interactive(&*desktop, request)?;
    if !same || surface.minimized(hwnd) || surface.bounds(hwnd) != Some(physical) {
        return Err(Failure::stale("the window moved or changed size during the capture"));
    }
    whole.validate()?;
    readable(&*system, &*surface, hwnd)?;
    if desktop.layout()? != layout {
        return Err(Failure::stale("the displays changed during the capture"));
    }
    let [width, height] = physical.size().unwrap_or_default();
    Geometry::new([physical.left, physical.top], [width, height], max)?;
    let dpi = if surface.dpi(hwnd) == dpi { dpi } else { 0 };
    let id = cx
        .captures
        .add(binding, taken.geometry, layout, physical, dpi, whole.inner())?;

    let [width, height] = taken.geometry.size();
    let mut reply = json!({"kind": "capture", "binding": binding.value(),
        "image": {"id": id, "kind": "window", "scope": binding.surface, "width": width, "height": height},
        "coordinates": taken.geometry.coordinates()});
    if let Some(digest) = taken.made.digest {
        reply["image"]["digest"] = digest.text().into();
    }
    if let Some(png) = taken.made.png {
        // Moved, not copied: this is the large part.
        reply["image"]["png"] = png.into();
    }
    Ok(reply)
}

const ELSEWHERE: Failure = unavailable("The picture does not match the window's place on the screen.");

/// Where on the screen the pixels of a captured window are. The compositor does
/// not say, so one of the window's two rectangles must have exactly their
/// size. A place that is only likely would send a click somewhere else.
fn place(size: [u32; 2], frame: Option<Rect>, bounds: Option<Rect>) -> Result<Rect> {
    let fits = |area: &Rect| area.size() == Some(size);
    frame.filter(fits).or(bounds.filter(fits)).ok_or(ELSEWHERE)
}

/// Input on a larger desktop is not supported, so no picture of one is taken.
fn usable(layout: &Layout) -> Result<()> {
    let areas = layout.displays.iter().map(|(_, area)| area);
    for area in areas.chain([&layout.canvas]) {
        let size = area.size().unwrap_or_default();
        Geometry::new([area.left, area.top], size, 1)
            .map_err(|_| unavailable("The displays together are larger than this driver supports."))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

/// The answers of `Surface` as values, the same for every window.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    pub(crate) struct Facts {
        pub(crate) minimized: bool,
        /// Both rectangles.
        pub(crate) bounds: Option<Rect>,
        pub(crate) dpi: u32,
        pub(crate) protected: Option<bool>,
        pub(crate) log: Vec<&'static str>,
    }

    #[derive(Clone)]
    pub(crate) struct Glass(Arc<Mutex<Facts>>);

    impl Glass {
        pub(crate) fn new(area: Rect) -> Self {
            Self(Arc::new(Mutex::new(Facts {
                minimized: false,
                bounds: Some(area),
                dpi: 96,
                protected: Some(false),
                log: Vec::new(),
            })))
        }

        pub(crate) fn facts(&self) -> MutexGuard<'_, Facts> {
            self.0.lock().unwrap()
        }

        pub(crate) fn note(&self, what: &'static str) {
            self.facts().log.push(what);
        }
    }

    impl Surface for Glass {
        fn minimized(&self, _: Hwnd) -> bool {
            self.facts().minimized
        }
        fn bounds(&self, _: Hwnd) -> Option<Rect> {
            self.facts().bounds
        }
        fn frame(&self, _: Hwnd) -> Option<Rect> {
            self.facts().bounds
        }
        fn dpi(&self, _: Hwnd) -> u32 {
            self.facts().dpi
        }
        fn protected(&self, _: Hwnd) -> Option<bool> {
            self.facts().protected
        }
        fn composed(&self) {
            self.note("composed");
        }
    }
}
