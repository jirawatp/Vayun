// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/Directed/DirectedPair.cs, Sources/Control/Directed/DirectedQueueState.cs, Sources/System/Native.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Everything this area asks of Windows, behind two traits. `Win32` reads,
//! and sends messages to a window it is given. Nothing here can activate a
//! window, move the cursor or press a real key: there is no such method.
use super::events::{Events, Token};
use crate::desktop_driver::{
    directory::{identity::Window, system::Hwnd},
    request::Request,
    screen::Rect,
    wire::Result,
};
use std::{sync::Arc, time::Duration};

/// Physical screen pixels unless a name says otherwise.
pub(super) type Point = [i32; 2];

pub(super) const WM_NULL: u32 = 0;
pub(super) const WM_CANCELMODE: u32 = 0x1f;
pub(super) const WM_GETOBJECT: u32 = 0x3d;
pub(super) const EM_GETSEL: u32 = 0xb0;
pub(super) const WM_KEYDOWN: u32 = 0x100;
pub(super) const WM_KEYUP: u32 = 0x101;
pub(super) const WM_MOUSEMOVE: u32 = 0x200;
pub(super) const WM_LBUTTONDBLCLK: u32 = 0x203;
pub(super) const WM_MOUSEWHEEL: u32 = 0x20a;
pub(super) const WM_MOUSEHWHEEL: u32 = 0x20e;

/// A logical button: the left one is the primary one, however the person has
/// set up the mouse. Messages and the key table use logical buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    Left = 1,
    Right = 2,
}

impl Button {
    /// Its place in the key table, and its bit in a mouse message.
    pub(super) const fn key(self) -> usize {
        self as usize
    }

    pub(super) const fn down(self) -> u32 {
        match self {
            Self::Left => 0x201,
            Self::Right => 0x204,
        }
    }

    pub(super) const fn up(self) -> u32 {
        self.down() + 1
    }
}

/// What one input queue says about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Gui {
    pub(super) active: Option<Hwnd>,
    pub(super) focus: Option<Hwnd>,
    pub(super) capture: Option<Hwnd>,
    /// A menu is open, or a window is being moved or resized.
    pub(super) busy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Message {
    pub(super) id: u32,
    pub(super) wparam: usize,
    pub(super) lparam: isize,
}

pub(super) const fn message(id: u32, wparam: usize, lparam: isize) -> Message {
    Message { id, wparam, lparam }
}

/// `None` always means that Windows did not say.
pub(super) trait Win32: Send + Sync {
    fn exists(&self, window: Hwnd) -> bool;
    /// Process and thread id. Zero when unknown.
    fn owner(&self, window: Hwnd) -> (u32, u32);
    /// The window itself or one of its descendants.
    fn inside(&self, root: Hwnd, window: Hwnd) -> bool;
    fn root(&self, window: Hwnd) -> Option<Hwnd>;
    /// The next window towards the front. `None` at the front.
    fn above(&self, window: Hwnd) -> Option<Hwnd>;
    fn has_child(&self, window: Hwnd) -> bool;
    fn visible(&self, window: Hwnd) -> bool;
    fn enabled(&self, window: Hwnd) -> bool;
    fn minimised(&self, window: Hwnd) -> bool;
    /// Hidden by the compositor, for example on another virtual desktop.
    fn cloaked(&self, window: Hwnd) -> Option<bool>;
    /// Any part of it is on a display.
    fn on_display(&self, window: Hwnd) -> bool;
    /// The app keeps this window out of pictures. Only a yes refuses, see
    /// `capture::Surface`.
    fn protected(&self, window: Hwnd) -> Option<bool>;
    /// Its process does not run with more rights than ours.
    fn permitted(&self, window: Hwnd) -> Option<bool>;
    fn dpi(&self, window: Hwnd) -> u32;
    fn class(&self, window: Hwnd) -> Option<String>;
    /// The system class a control was derived from.
    fn base_class(&self, window: Hwnd) -> Option<String>;
    fn unicode(&self, window: Hwnd) -> bool;
    /// It asked for double click messages.
    fn double_clicks(&self, window: Hwnd) -> bool;
    fn rect(&self, window: Hwnd) -> Option<Rect>;
    /// Width and height of the client area.
    fn client(&self, window: Hwnd) -> Option<Point>;
    fn to_client(&self, window: Hwnd, screen: Point) -> Option<Point>;
    /// Looks through invisible and transparent children, not through others.
    fn child_at(&self, window: Hwnd, client: Point) -> Option<Hwnd>;
    /// The point in the units of the receiving thread, and whether they
    /// differ from physical pixels.
    fn logical(&self, root: Hwnd, window: Hwnd, screen: Point) -> Option<(Point, bool)>;

    fn foreground(&self) -> Option<Hwnd>;
    /// Zero asks for the queue of the foreground window.
    fn gui(&self, thread: u32) -> Option<Gui>;
    fn cursor(&self) -> Option<Point>;
    fn clip(&self) -> Option<Rect>;
    fn window_at(&self, screen: Point) -> Option<Hwnd>;
    /// The person holds this key or physical button right now.
    fn key_down(&self, key: usize) -> bool;
    fn swapped(&self) -> bool;
    /// When the person last used mouse or keyboard, in ticks of this session.
    fn activity(&self) -> Option<u32>;
    fn tick(&self) -> u32;
    fn clipboard(&self) -> u32;

    /// Waits until the window has handled the message. `None`: it did not in
    /// time, but it may still do so. Never send the same message again.
    fn send(&self, window: Hwnd, message: Message, limit: Duration) -> Option<usize>;
    /// `false`: the queue refused it, so it was not sent.
    fn post(&self, window: Hwnd, message: Message) -> bool;
    /// Does not wait. `false` as above.
    fn notify(&self, window: Hwnd, message: Message) -> bool;
    /// To the thread, not to any of its windows.
    fn post_thread(&self, thread: u32, message: Message) -> bool;

    /// Returns when all events up to now have reached `Events`.
    fn drain(&self, limit: Duration);
    /// A short wait outside of a request.
    fn pause(&self, time: Duration);
}

/// The person holds this logical button or key.
pub(super) fn held(win: &dyn Win32, key: usize) -> bool {
    win.key_down(match key {
        1 if win.swapped() => 2,
        2 if win.swapped() => 1,
        key => key,
    })
}

/// Shift, Ctrl, Alt or a Windows key.
pub(super) fn modifiers(win: &dyn Win32) -> bool {
    [0x10, 0x11, 0x12, 0x5b, 0x5c].into_iter().any(|key| win.key_down(key))
}

/// The person presses a mouse button on this window.
pub(super) fn pressed_on(win: &dyn Win32, root: Hwnd) -> bool {
    [1, 2, 4].into_iter().any(|key| win.key_down(key)) && under_cursor(win, root)
}

pub(super) fn under_cursor(win: &dyn Win32, root: Hwnd) -> bool {
    win.cursor()
        .and_then(|cursor| win.window_at(cursor))
        .is_some_and(|window| win.inside(root, window))
}

/// Which queue to borrow the state of, and what to put there.
#[derive(Clone)]
pub(super) struct Loan {
    pub(super) window: Hwnd,
    pub(super) pid: u32,
    pub(super) thread: u32,
    /// `None` only hides the modifiers the person holds elsewhere.
    pub(super) button: Option<Button>,
}

/// A button bit in the key table of the target's thread. Dropping it takes
/// the bit back and leaves the queue.
pub(super) trait Borrowed {
    fn applied(&self) -> bool;
    /// The bit is still there. Directly before each DOWN and MOVE.
    fn confirm(&mut self, request: &Request) -> Result<()>;
    /// Takes the bit back. With a token it also ends that capture, if the
    /// person has brought the window to the front meanwhile.
    fn release(&mut self, exposed: Option<Arc<Token>>) -> Result<()>;
    fn released_capture(&self) -> bool;
    /// Leaves the queue. `false`: Windows did not confirm it.
    fn end(&mut self) -> bool;
}

/// Our own window over the target, just above it: whoever reaches it takes
/// over from the drag. Dropping it closes it.
pub(super) trait Shield {
    /// The person touched it.
    fn touched(&self) -> bool;
    /// It is no longer in place.
    fn lost(&self) -> bool;
    /// `false`: it may still be there.
    fn close(&mut self) -> bool;
}

/// Threads of our own that a gesture needs.
pub(super) trait Helpers: Send + Sync {
    /// `None`: this queue cannot be shared now, use the messages alone.
    fn borrow(&self, loan: Loan, events: &Arc<Events>, limit: Duration) -> Result<Option<Box<dyn Borrowed>>>;
    /// Ends a capture that a cancelled window kept, if it is still this one
    /// and the person is not using it.
    fn uncapture(&self, loan: Loan, limit: Duration) -> Result<()>;
    /// Returns when the shield is visible. An error if it cannot be shown.
    /// `stop` is asked while waiting.
    fn shield(&self, root: &Window, limit: Duration, stop: &mut dyn FnMut() -> Result<()>) -> Result<Box<dyn Shield>>;
}
