// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/System/Native.cs, Sources/Control/NativePointerWin32.cs, Sources/Contracts/NativeKeyboardPorts.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! What global input asks of Windows, behind one trait. `send` is the only
//! function that changes anything. Everything else reads.
use super::send::Event;
use crate::desktop_driver::{directory::system::Hwnd, screen::Rect};
use std::time::Duration;

/// Physical screen pixels.
pub(super) type Point = [i32; 2];

/// What the input queue of the foreground window says about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Queue {
    pub(super) focus: Option<Hwnd>,
    pub(super) capture: Option<Hwnd>,
}

/// When Windows joins two clicks: milliseconds, width and height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DoubleClick {
    pub(super) time: u32,
    pub(super) size: [i32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Handled,
    TimedOut,
    Failed,
}

/// `None` always means that Windows did not say.
pub(super) trait System {
    /// One `SendInput` call. How many of the events Windows accepted, from
    /// the first one on. More than there are means that it gave no answer.
    fn send(&self, events: &[Event]) -> usize;
    /// The person, or we, hold this key or physical mouse button right now.
    fn held(&self, key: u16) -> bool;
    /// The person made the right button the primary one.
    fn swapped(&self) -> bool;
    fn double_click(&self) -> DoubleClick;

    fn cursor(&self) -> Option<Point>;
    /// The area the cursor may move in.
    fn clip(&self) -> Option<Rect>;
    fn foreground(&self) -> Option<Hwnd>;
    fn queue(&self) -> Option<Queue>;
    /// The window, often a child, that a mouse event at this point reaches.
    fn hit(&self, point: Point) -> Option<Hwnd>;

    fn root(&self, window: Hwnd) -> Option<Hwnd>;
    /// Zero when unknown.
    fn pid(&self, window: Hwnd) -> u32;
    /// Visible and not minimised.
    fn shown(&self, window: Hwnd) -> bool;
    fn enabled(&self, window: Hwnd) -> bool;
    fn rect(&self, window: Hwnd) -> Option<Rect>;
    /// The scale the window is drawn with. Zero when unknown.
    fn dpi(&self, window: Hwnd) -> u32;
    /// The app keeps this window out of pictures. Unknown is `false`, see
    /// `capture::Surface`.
    fn protected(&self, window: Hwnd) -> bool;
    /// This process does not run with more rights than ours. Unknown is
    /// `false`: Windows drops blocked input without telling the sender.
    fn drivable(&self, pid: u32) -> bool;
    /// A native text field that hides what is typed.
    fn password(&self, window: Hwnd) -> bool;

    /// The person lets the wheel scroll whatever is under the cursor.
    fn wheel_follows_cursor(&self) -> bool;
    /// Sends a message without meaning and waits until the window has handled
    /// everything before it.
    fn answers(&self, window: Hwnd, limit: Duration) -> Answer;
}
