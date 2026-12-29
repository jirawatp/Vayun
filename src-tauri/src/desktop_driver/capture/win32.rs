// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Workers/Capture/Program.cs, Sources/System/Native.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The real windows and the real compositor.
use super::{
    image, place, unavailable,
    worker::{Pixels, Source, Worker},
    Eyes, Geometry, Surface,
};
use crate::desktop_driver::{
    directory::{identity::Window, system::Hwnd},
    graphics::{display_item, item_size, window_item, Apartment, Capture, Device, Readback},
    request::Request,
    screen::Rect,
    stream::win32::display_of,
    wire::{Failure, Result},
};
use std::{sync::Arc, time::Duration};
use windows::Graphics::Capture::GraphicsCaptureItem;
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Dwm::{DwmFlush, DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{GetWindowDisplayAffinity, GetWindowRect, IsIconic, WDA_NONE},
    },
};

/// How long the window may take to send its first frame. A window that never
/// draws anything new still sends one when the capture starts.
const FIRST_FRAME: Duration = Duration::from_millis(1500);
/// The same for the first frame and its pixels together.
const PIXELS: Duration = Duration::from_millis(2000);

pub(super) fn eyes() -> Eyes {
    let surface: Arc<dyn Surface> = Arc::new(Live);
    let place = surface.clone();
    let make = move || {
        let apartment = Apartment::enter().map_err(|_| FAILED)?;
        let source: Box<dyn Source> = Box::new(Compositor {
            device: None,
            max: u32::MAX,
            surface: place.clone(),
            _apartment: apartment,
        });
        #[cfg(test)]
        let source: Box<dyn Source> = Box::new(super::painted::Painted {
            real: source,
            surface: place.clone(),
        });
        Ok(source)
    };
    Eyes {
        worker: Worker::new(surface.clone(), Box::new(make)),
        surface,
    }
}

/// Stateless. Several threads may use it at once.
pub(crate) struct Live;

fn rect(area: RECT) -> Rect {
    Rect {
        left: area.left,
        top: area.top,
        right: area.right,
        bottom: area.bottom,
    }
}

impl Surface for Live {
    fn minimized(&self, window: Hwnd) -> bool {
        // SAFETY: Windows checks the window number.
        unsafe { IsIconic(window.raw()) != 0 }
    }

    fn bounds(&self, window: Hwnd) -> Option<Rect> {
        let mut area = RECT::default();
        // SAFETY: one exclusive, valid buffer.
        (unsafe { GetWindowRect(window.raw(), &mut area) } != 0).then(|| rect(area))
    }

    fn frame(&self, window: Hwnd) -> Option<Rect> {
        let mut area = RECT::default();
        // SAFETY: this attribute is one RECT, and the buffer is one.
        let answer = unsafe {
            DwmGetWindowAttribute(
                window.raw(),
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                std::ptr::from_mut(&mut area).cast(),
                size_of::<RECT>() as u32,
            )
        };
        (answer == 0).then(|| rect(area))
    }

    fn dpi(&self, window: Hwnd) -> u32 {
        // SAFETY: Windows checks the window number.
        unsafe { GetDpiForWindow(window.raw()) }
    }

    fn protected(&self, window: Hwnd) -> Option<bool> {
        let mut affinity = WDA_NONE;
        // SAFETY: one exclusive, valid buffer.
        let read = unsafe { GetWindowDisplayAffinity(window.raw(), &mut affinity) } != 0;
        read.then_some(affinity != WDA_NONE)
    }

    fn composed(&self) {
        // SAFETY: no arguments. Without a compositor it returns at once.
        unsafe { DwmFlush() };
    }
}

const FAILED: Failure = unavailable("Windows could not capture this window.");
const NO_FRAME: Failure = unavailable("The window sent no picture in time.");
const GONE: Failure = unavailable("This screen is gone or has another size now.");
const CHANGED: Failure = unavailable("The window changed its size during the capture.");

/// The device stays warm between pictures. Nothing else does: no capture runs
/// while the client is not waiting for a picture.
struct Compositor {
    device: Option<Device>,
    /// The longest side of the picture that is wanted.
    max: u32,
    surface: Arc<dyn Surface>,
    _apartment: Apartment,
}

/// The limit is ours, so its end is a missed picture and not the end of the
/// client's request.
fn wait(limited: &Request, time: Duration) -> Result<()> {
    limited.wait(time).map_err(|failure| match failure.code {
        crate::desktop_driver::wire::Code::DeadlineExceeded => NO_FRAME,
        _ => failure,
    })
}

impl Source for Compositor {
    fn limit(&mut self, max: u32) {
        self.max = max;
    }

    fn grab(&mut self, window: &Window, request: &Request) -> Result<Pixels> {
        let hwnd = window.hwnd();
        // The item first: a window that is gone then costs no device.
        let item = window_item(hwnd).map_err(|_| FAILED)?;
        let place = self.surface.clone();
        self.pixels(&item, request, |size| place_of(&*place, size, hwnd))
    }

    fn grab_display(&mut self, area: Rect, request: &Request) -> Result<Pixels> {
        let (monitor, all) = display_of(area).ok_or(GONE)?;
        let item = display_item(monitor).map_err(|_| FAILED)?;
        // Otherwise a pixel of the picture is not a pixel of the screen.
        self.pixels(&item, request, |size| {
            (all == area && all.size() == Some(size)).then_some(all).ok_or(GONE)
        })
    }
}

fn place_of(surface: &dyn Surface, size: [u32; 2], window: Hwnd) -> Result<Rect> {
    place(size, surface.frame(window), surface.bounds(window))
}

impl Compositor {
    fn pixels(
        &mut self,
        item: &GraphicsCaptureItem,
        request: &Request,
        place: impl FnOnce([u32; 2]) -> Result<Rect>,
    ) -> Result<Pixels> {
        let size = item_size(item).map_err(|_| FAILED)?.ok_or(FAILED)?;
        let small = Geometry::new([0, 0], size, self.max)?.size();
        let device = match &mut self.device {
            Some(device) => &*device,
            none => &*none.insert(Device::new().map_err(|_| FAILED)?),
        };
        request.check()?;
        let capture = Capture::start(device, item, size, None).map_err(|_| FAILED)?;
        let (first, pixels) = (request.within(FIRST_FRAME), request.within(PIXELS));
        let frame = loop {
            match capture.next().map_err(|_| FAILED)? {
                Some(frame) => break frame,
                None => wait(&first, Duration::from_millis(5))?,
            }
        };
        if frame.size().map_err(|_| FAILED)? != Some(size) {
            return Err(CHANGED);
        }
        let area = place(size)?;
        let mut readback = Readback::new(device, size).map_err(|_| FAILED)?;
        readback.copy(device, &frame, [0, 0]).map_err(|_| FAILED)?;
        loop {
            if let Some(mapped) = readback.map(device).map_err(|_| FAILED)? {
                let rgb = image::shrink(mapped.rows(), size, small, request)?;
                return Ok(Pixels { area, rgb });
            }
            wait(&pixels, Duration::from_millis(2))?;
        }
    }
}
