// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Capture/NativeCapture.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Pictures of one whole display, for a read that names no app. Unlike a
//! picture of a window it shows whatever is visible there, of every program:
//! the app asks for exactly that before each one. Windows itself leaves out
//! what a program keeps out of pictures, our own windows too.
//!
//! The rules are those of a picture of one window: complete or none, and
//! nothing is raised, painted or clicked for it.
use super::{registry::Geometry, usable, Context, Job, Subject, Want};
use crate::desktop_driver::{
    request::Request,
    screen::{require_interactive, Layout, Rect},
    wire::{self, Code, Failure, Result},
};
use serde_json::{json, Value};
use std::collections::VecDeque;

struct Shown {
    id: String,
    area: Rect,
    layout: Layout,
}

/// The last pictures of a display, oldest dropped first. No pixels are kept.
#[derive(Default)]
pub(crate) struct Screens(VecDeque<Shown>);

const KEPT: usize = 8;

impl Screens {
    pub(crate) fn add(&mut self, area: Rect, layout: Layout) -> Result<String> {
        let id = wire::token("display")?;
        if self.0.len() == KEPT {
            self.0.pop_front();
        }
        self.0.push_back(Shown {
            id: id.clone(),
            area,
            layout,
        });
        Ok(id)
    }

    /// How the displays were when this picture was taken. The point has to be
    /// one that the picture shows.
    pub(crate) fn layout_at(&self, id: &str, point: [i32; 2]) -> Result<Layout> {
        let shown = self.0.iter().find(|shown| shown.id == id).ok_or(Failure::new(
            Code::SnapshotExpired,
            "this picture is no longer known; capture the display again",
        ))?;
        if !shown.area.contains(point) {
            return Err(Failure::invalid("the point is outside the picture"));
        }
        Ok(shown.layout.clone())
    }
}

/// The whole `result` of a `capture` of kind `display`. The name is the one
/// Windows gives the display.
pub(crate) fn whole(cx: &mut Context, name: &str, max: u32, request: &Request) -> Result<Value> {
    match picture(cx, name, max, request) {
        // As for a window: one missed frame ends nothing.
        Err(failure) if failure.code == Code::ObservationUnavailable => Ok(json!({"kind": "displayCapture",
            "image": {"kind": "display", "scope": name, "stopReasons": [failure.detail]}})),
        other => other,
    }
}

fn picture(cx: &mut Context, name: &str, max: u32, request: &Request) -> Result<Value> {
    let desktop = cx.desktop.clone();
    require_interactive(&*desktop, request)?;
    let settle = cx.last_input.settle(request)?;
    require_interactive(&*desktop, request)?;
    let layout = desktop.layout()?;
    usable(&layout)?;
    let shown = layout.displays.iter().find(|(known, _)| known == name);
    let area = shown
        .map(|(_, area)| *area)
        .ok_or(super::unavailable("There is no such screen."))?;
    let job = Job {
        of: Subject::Display(area),
        settle,
        max,
        want: Want::Picture,
    };
    let taken = cx.capture.eyes()?.worker.take(job, request)?;
    require_interactive(&*desktop, request)?;
    if desktop.layout()? != layout {
        return Err(Failure::stale("the displays changed during the capture"));
    }
    let [width, height] = area.size().unwrap_or_default();
    if taken.geometry != Geometry::new([area.left, area.top], [width, height], max)? {
        return Err(Failure::stale("the picture shows another part of the desktop"));
    }
    let id = cx.screens.add(area, layout)?;
    let [width, height] = taken.geometry.size();
    let mut reply = json!({"kind": "displayCapture",
        "image": {"id": id, "kind": "display", "scope": name, "width": width, "height": height},
        "coordinates": taken.geometry.coordinates()});
    reply["image"]["png"] = taken.made.png.into();
    Ok(reply)
}
