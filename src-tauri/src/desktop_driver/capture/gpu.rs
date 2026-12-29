// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Workers/Capture/Program.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! `Graphics` as Windows answers it, through `graphics.rs`.
use super::compositor::{Graphics, FAILED, GONE};
use crate::desktop_driver::{
    directory::system::Hwnd,
    graphics::{display_item, item_size, window_item, Apartment, Capture, Device, Events, Frame, Readback},
    request::Bell,
    screen::Rect,
    stream::win32::display_of,
    wire::Result,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use windows::Graphics::Capture::GraphicsCaptureItem;

/// Holds the apartment that everything below was made in.
pub(super) struct Gpu(Apartment);

impl Gpu {
    pub(super) fn enter() -> Result<Self> {
        Apartment::enter().map(Self).map_err(|_| FAILED)
    }
}

pub(super) struct Running {
    capture: Capture,
    ended: Arc<AtomicBool>,
}

impl Graphics for Gpu {
    type Item = GraphicsCaptureItem;
    type Device = Device;
    type Capture = Running;
    type Frame = Frame;
    type Memory = Readback;

    fn window(&self, window: Hwnd) -> Result<Self::Item> {
        window_item(window).map_err(|_| FAILED)
    }

    fn display(&self, area: Rect) -> Result<(Self::Item, Rect)> {
        let (monitor, all) = display_of(area).ok_or(GONE)?;
        Ok((display_item(monitor).map_err(|_| FAILED)?, all))
    }

    fn size(&self, item: &Self::Item) -> Result<[u32; 2]> {
        item_size(item).map_err(|_| FAILED)?.ok_or(FAILED)
    }

    fn device(&self) -> Result<Device> {
        Device::new().map_err(|_| FAILED)
    }

    fn alive(&self, device: &Device) -> bool {
        device.alive()
    }

    fn open(&self, device: &Device, item: &Self::Item, size: [u32; 2], bell: Bell) -> Result<Running> {
        let ended = Arc::new(AtomicBool::new(false));
        let (frame, last, end) = (bell.clone(), bell, ended.clone());
        let events = Events {
            arrived: Box::new(move || frame.ring()),
            closed: Box::new(move || {
                end.store(true, Ordering::Release);
                last.ring();
            }),
        };
        let capture = Capture::open(device, item, size, events).map_err(|_| FAILED)?;
        Ok(Running { capture, ended })
    }

    fn run(&self, running: &Running) -> Result<()> {
        running.capture.run().map_err(|_| FAILED)
    }

    fn ended(&self, running: &Running) -> bool {
        running.ended.load(Ordering::Acquire)
    }

    fn next(&self, running: &Running) -> Result<Option<Frame>> {
        running.capture.next().map_err(|_| FAILED)
    }

    fn content(&self, frame: &Frame) -> Result<Option<[u32; 2]>> {
        frame.size().map_err(|_| FAILED)
    }

    fn memory(&self, device: &Device, size: [u32; 2]) -> Result<Readback> {
        Readback::new(device, size).map_err(|_| FAILED)
    }

    fn copy(&self, device: &Device, memory: &mut Readback, frame: &Frame) -> Result<()> {
        memory.copy(device, frame, [0, 0]).map_err(|_| FAILED)
    }

    fn rows<T>(
        &self,
        device: &Device,
        memory: &mut Readback,
        read: impl FnOnce(&mut dyn Iterator<Item = &[u8]>) -> T,
    ) -> Result<Option<T>> {
        let mapped = memory.map(device).map_err(|_| FAILED)?;
        Ok(mapped.map(|mapped| read(&mut mapped.rows())))
    }
}
