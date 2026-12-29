// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/System/Native.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The real windows. The real compositor is in `gpu.rs`.
use super::{
    compositor::Compositor,
    gpu::Gpu,
    worker::{Source, Worker},
    Eyes, Surface,
};
use crate::desktop_driver::{directory::system::Hwnd, screen::Rect};
use std::sync::Arc;
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Dwm::{DwmFlush, DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{GetWindowDisplayAffinity, GetWindowRect, IsIconic, WDA_NONE},
    },
};

pub(super) fn eyes() -> Eyes {
    let surface: Arc<dyn Surface> = Arc::new(Live);
    let place = surface.clone();
    let make = move || {
        let source: Box<dyn Source> = Box::new(Compositor::new(Gpu::enter()?, place.clone()));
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
