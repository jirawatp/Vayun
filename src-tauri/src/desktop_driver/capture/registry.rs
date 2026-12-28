// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Capture/NativeCaptureGeometry.cs, Sources/Control/NativePointerCapture.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! What the session remembers of each picture it gave out, so that a point
//! on it can be turned into a point on the screen. No pixels are kept.
#![allow(dead_code, reason = "used by the capture and input parts")]
use crate::desktop_driver::{
    directory::binding::Binding,
    screen::{Layout, Rect},
    wire::{self, Code, Failure, Result},
};
use serde_json::{json, Value};
use std::{collections::VecDeque, sync::Arc};

/// From the pixels of a picture to physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Geometry {
    origin: [i32; 2],
    native: [u32; 2],
    size: [u32; 2],
}

impl Geometry {
    /// `origin` and `native` are the captured area on the screen, `max` the
    /// longest side the client wants. Never larger than the window itself.
    pub(crate) fn new(origin: [i32; 2], native: [u32; 2], max: u32) -> Result<Self> {
        let [width, height] = native;
        let fits = |side: u32| (1..=32_768).contains(&side);
        if !fits(width) || !fits(height) || u64::from(width) * u64::from(height) > 64_000_000 || max == 0 {
            return Err(Failure::new(
                Code::ObservationUnavailable,
                "the window has no usable size",
            ));
        }
        let scale = (f64::from(max) / f64::from(width.max(height))).min(1.0);
        // Half to even, as the C# driver rounds.
        let side = |native: u32| ((f64::from(native) * scale).round_ties_even() as u32).max(1);
        Ok(Self {
            origin,
            native,
            size: [side(width), side(height)],
        })
    }

    /// Width and height of the picture.
    pub(crate) fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Width and height on the screen.
    pub(crate) fn native(&self) -> [u32; 2] {
        self.native
    }

    pub(crate) fn origin(&self) -> [i32; 2] {
        self.origin
    }

    /// The `coordinates` object of the reply.
    pub(crate) fn coordinates(&self) -> Value {
        let ratio = |axis: usize| f64::from(self.native[axis]) / f64::from(self.size[axis]);
        json!({"space": "window-pixels", "origin": "top-left", "nativeSpace": "screen-pixels",
            "toNative": [ratio(0), 0, 0, ratio(1), self.origin[0], self.origin[1]]})
    }

    /// The screen pixel a picture pixel starts at. `None` outside the picture.
    pub(crate) fn point(&self, pixel: [u32; 2]) -> Option<[i32; 2]> {
        let axis = |n: usize| {
            let inside = pixel[n] < self.size[n];
            let offset = u64::from(pixel[n]) * u64::from(self.native[n]) / u64::from(self.size[n]);
            self.origin[n]
                .checked_add(i32::try_from(offset).ok()?)
                .filter(|_| inside)
        };
        Some([axis(0)?, axis(1)?])
    }
}

/// Everything input needs to know about one picture.
#[derive(Clone, Debug)]
pub(crate) struct Image {
    /// The binding a click on this picture must name, `capture` included.
    pub(crate) binding: Binding,
    pub(crate) geometry: Geometry,
    pub(crate) layout: Layout,
    /// The window's own rectangle. The picture can be smaller than it.
    pub(crate) window: Rect,
    /// Zero if it changed while the picture was taken.
    pub(crate) dpi: u32,
}

const KEPT: usize = 64;

/// The last 64 pictures of this session, oldest dropped first.
#[derive(Default)]
pub(crate) struct Captures(VecDeque<(String, Arc<Image>)>);

impl Captures {
    /// Call it last, when nothing can fail any more. `binding` is the one from
    /// the request. The returned id goes into the reply.
    pub(crate) fn add(
        &mut self,
        binding: &Binding,
        geometry: Geometry,
        layout: Layout,
        window: Rect,
        dpi: u32,
    ) -> Result<String> {
        let id = wire::token("capture")?;
        if self.0.len() == KEPT {
            self.0.pop_front();
        }
        let image = Image {
            binding: binding.with_capture(&id),
            geometry,
            layout,
            window,
            dpi,
        };
        self.0.push_back((id.clone(), Arc::new(image)));
        Ok(id)
    }

    /// The picture an input target names. The target must be exactly the
    /// window that picture shows. The caller still has to compare the layout
    /// and the window's rectangle with the ones of this moment.
    pub(crate) fn find(&self, target: &Binding) -> Result<Arc<Image>> {
        let id = target
            .capture
            .as_deref()
            .ok_or(Failure::invalid("the input names no picture"))?;
        let (_, image) = self.0.iter().find(|(known, _)| known == id).ok_or(Failure::new(
            Code::SnapshotExpired,
            "this picture is no longer known; capture the window again",
        ))?;
        if image.binding != *target {
            return Err(Failure::stale("the picture shows another window"));
        }
        Ok(image.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(native: [u32; 2]) -> Geometry {
        Geometry::new([0, 0], native, 1280).unwrap()
    }

    #[test]
    fn sizes_round_half_to_even_and_never_grow() {
        for (native, size) in [
            ([800, 600], [800, 600]),
            ([1280, 1280], [1280, 1280]),
            ([1281, 3], [1280, 3]),
            ([2560, 1281], [1280, 640]),
            ([2560, 1283], [1280, 642]),
            ([3840, 2160], [1280, 720]),
            ([4000, 1], [1280, 1]),
            ([1, 32_768], [1, 1280]),
        ] {
            assert_eq!(geometry(native).size(), size, "{native:?}");
        }
        for native in [[0, 1], [1, 0], [32_769, 1], [8001, 8000]] {
            assert_eq!(
                Geometry::new([0, 0], native, 1280).unwrap_err().code,
                Code::ObservationUnavailable
            );
        }
        assert!(Geometry::new([0, 0], [10, 10], 0).is_err());
    }

    #[test]
    fn a_pixel_maps_into_the_window_on_every_display() {
        let geometry = Geometry::new([-1920, -40], [2561, 1441], 1280).unwrap();
        let [width, height] = geometry.size();
        assert_eq!(geometry.point([0, 0]), Some([-1920, -40]));
        let [x, y] = geometry.point([width - 1, height - 1]).unwrap();
        assert!(x < -1920 + 2561 && y < -40 + 1441);
        assert_eq!(geometry.point([width, 0]), None);
        assert_eq!(geometry.point([0, height]), None);
        assert_eq!(geometry.point([3, 5]).unwrap()[0], -1920 + 3 * 2561 / 1280);
        let edge = Geometry::new([i32::MAX - 5, 0], [100, 100], 1280).unwrap();
        assert_eq!(edge.point([50, 0]), None, "no wrap to the other side");
        let to_native = geometry.coordinates()["toNative"].clone();
        assert_eq!(
            to_native,
            json!([2561.0 / 1280.0, 0, 0, 1441.0 / f64::from(height), -1920, -40])
        );
    }

    fn sample() -> (Binding, Rect, Layout) {
        let binding = Binding {
            session: "s".into(),
            instance: "i".into(),
            root: "r".into(),
            surface: "p".into(),
            capture: None,
        };
        let area = Rect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let layout = Layout::new(area, vec![("A".into(), area)]).unwrap();
        (binding, area, layout)
    }

    #[test]
    fn a_click_needs_a_known_picture_of_exactly_that_window() {
        let (binding, area, layout) = sample();
        let mut captures = Captures::default();
        let id = captures.add(&binding, geometry([100, 100]), layout, area, 96).unwrap();
        let target = binding.with_capture(&id);
        assert_eq!(captures.find(&target).unwrap().dpi, 96);
        assert_eq!(captures.find(&binding).unwrap_err().code, Code::InvalidRequest);
        let other = Binding {
            instance: "other".into(),
            ..target.clone()
        };
        assert_eq!(captures.find(&other).unwrap_err().code, Code::StaleTarget);
        let unknown = binding.with_capture("capture:0");
        assert_eq!(captures.find(&unknown).unwrap_err().code, Code::SnapshotExpired);
        assert!(Captures::default().find(&target).is_err(), "never from another session");
    }

    #[test]
    fn the_sixty_fifth_picture_drops_the_first_and_ids_never_repeat() {
        let (binding, area, layout) = sample();
        let mut captures = Captures::default();
        let ids: Vec<_> = (0..=KEPT)
            .map(|_| {
                captures
                    .add(&binding, geometry([100, 100]), layout.clone(), area, 96)
                    .unwrap()
            })
            .collect();
        let found = |id: &String| captures.find(&binding.with_capture(id));
        assert_eq!(found(&ids[0]).unwrap_err().code, Code::SnapshotExpired);
        assert!(ids[1..].iter().all(|id| found(id).is_ok()));
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
    }
}
