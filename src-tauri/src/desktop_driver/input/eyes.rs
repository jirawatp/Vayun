// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/NativePointer.cs, Sources/Control/NativePointerWin32.cs, Sources/Control/NativeInputAccess.cs, Sources/Control/NativeDesktopKeyboard.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! What must be true directly before input. Everything here only reads, and
//! whatever Windows does not say counts as a refusal. The app makes most of
//! these checks too, but in another process and a little earlier.
use super::system::{Point, System};
use crate::desktop_driver::{
    directory::{events::Watch, system::Hwnd, whole::Whole, Windows},
    request::Request,
    screen::{require_awake, require_interactive, Desktop, Layout, Rect},
    session::Context,
    wire::{Code, Failure, Result},
};
use std::rc::Rc;

/// Shift, Ctrl, Alt and both Windows keys.
const MODIFIERS: [u16; 5] = [16, 17, 18, 91, 92];
/// The five mouse buttons.
const BUTTONS: [u16; 5] = [1, 2, 4, 5, 6];

const fn refuse(detail: &'static str) -> Failure {
    Failure::new(Code::InputUnavailable, detail)
}

pub(super) struct Eyes {
    pub(super) system: Rc<dyn System>,
    pub(super) desktop: Rc<dyn Desktop>,
}

/// The window that has the foreground and is meant to get the input.
pub(super) struct Front {
    window: Whole,
    rect: Rect,
}

impl Front {
    pub(super) const fn new(window: Whole, rect: Rect) -> Self {
        Self { window, rect }
    }

    pub(super) fn hwnd(&self) -> Hwnd {
        self.window.hwnd()
    }
}

/// Where a pointer input goes.
pub(super) struct Place {
    pub(super) front: Front,
    /// The displays as they were when the points were chosen.
    pub(super) layout: Layout,
    /// The scale of the window then. Zero, which is unknown, fits nothing.
    pub(super) dpi: u32,
}

/// Where a click on a picture of the whole screen goes: the window that the
/// person was told about, wherever it is in the order of windows.
pub(super) struct Over {
    pub(super) window: Whole,
    pub(super) layout: Layout,
}

/// Where typed input goes.
pub(super) struct Reader {
    front: Front,
    focus: Option<(Hwnd, u32, Watch)>,
}

impl Eyes {
    pub(super) fn new(cx: &Context) -> Self {
        Self {
            system: cx.input.system.clone(),
            desktop: cx.desktop.clone(),
        }
    }

    /// The window in front right now, for input that names no window.
    pub(super) fn front(&self, windows: &Windows) -> Result<Front> {
        let hwnd = self.system.foreground().ok_or(refuse("no window has the foreground"))?;
        let window = windows.whole(windows.identify(hwnd)?)?;
        let rect = self.system.rect(hwnd).ok_or(refuse("the window has no position"))?;
        Ok(Front::new(window, rect))
    }

    /// The same for a pointer input without a picture.
    pub(super) fn place(&self, cx: &Context) -> Result<Place> {
        let front = self.front(&cx.windows)?;
        Ok(Place {
            dpi: self.system.dpi(front.hwnd()),
            front,
            layout: self.desktop.layout()?,
        })
    }

    fn free(&self, keys: impl IntoIterator<Item = u16>) -> Result<()> {
        match keys.into_iter().any(|key| self.system.held(key)) {
            false => Ok(()),
            true => Err(refuse("a key or mouse button is held down")),
        }
    }

    /// Still the window in front, still the same one and still usable.
    fn stays(&self, front: &Front) -> Result<()> {
        let hwnd = front.hwnd();
        if self.system.foreground() != Some(hwnd) {
            return Err(refuse("another window has the foreground"));
        }
        front.window.validate()?;
        if !self.system.shown(hwnd) || !self.system.enabled(hwnd) {
            return Err(refuse("the window is hidden, minimised or blocked by a dialog"));
        }
        if !front.window.programs().all(|pid| self.system.drivable(pid)) {
            return Err(refuse("the window belongs to a program with higher rights"));
        }
        Ok(())
    }

    /// Also between the steps of one gesture. `own` is the physical button
    /// this gesture holds itself.
    pub(super) fn steady(&self, request: &Request, place: &Place, own: Option<u16>) -> Result<()> {
        require_awake(&*self.desktop)?;
        self.free(BUTTONS.into_iter().filter(|key| Some(*key) != own).chain(MODIFIERS))?;
        require_interactive(&*self.desktop, request)?;
        if self.desktop.layout()? != place.layout {
            return Err(refuse("the displays changed"));
        }
        self.stays(&place.front)?;
        let hwnd = place.front.hwnd();
        if self.system.rect(hwnd) != Some(place.front.rect) {
            return Err(refuse("the window moved or changed its size"));
        }
        // Its content can move in a frame that stays the same.
        if place.dpi == 0 || self.system.dpi(hwnd) != place.dpi {
            return Err(refuse("the scale of the window changed"));
        }
        if self.system.protected(hwnd) {
            return Err(refuse("the window does not allow pictures of its content"));
        }
        Ok(())
    }

    /// Everything before a press or the first wheel event. Returns the window
    /// that will get it, which can be a child.
    pub(super) fn aim(&self, request: &Request, place: &Place, point: Point) -> Result<Hwnd> {
        self.steady(request, place, None)?;
        if !place.layout.shows(point) {
            return Err(refuse("the point is on no display"));
        }
        let inside = |window: Hwnd| {
            self.system.root(window) == Some(place.front.hwnd())
                && place.front.window.owns(window, self.system.pid(window))
        };
        let queue = self.system.queue().ok_or(refuse("the input queue could not be read"))?;
        if !queue.capture.is_none_or(inside) {
            return Err(refuse("another window has captured the mouse"));
        }
        let hit = self
            .system
            .hit(point)
            .filter(|hit| inside(*hit) && self.system.enabled(*hit))
            .ok_or(refuse("the point is covered or blocked"))?;
        // A confined cursor would stop somewhere else and press there.
        if !self.system.clip().is_some_and(|area| area.contains(point)) {
            return Err(refuse("the cursor cannot move to the point"));
        }
        Ok(queue.capture.unwrap_or(hit))
    }

    /// Before a click on a picture of the whole screen. The window need not be
    /// in front: the taskbar never is, and a click by hand brings others there.
    /// Everything else is as strict as for the window in front.
    pub(super) fn over(&self, request: &Request, to: &Over, point: Point) -> Result<Hwnd> {
        require_awake(&*self.desktop)?;
        self.free(BUTTONS.into_iter().chain(MODIFIERS))?;
        require_interactive(&*self.desktop, request)?;
        if self.desktop.layout()? != to.layout || !to.layout.shows(point) {
            return Err(refuse("the displays changed"));
        }
        let hwnd = to.window.hwnd();
        to.window.validate()?;
        if !self.system.shown(hwnd) || !self.system.enabled(hwnd) {
            return Err(refuse("the window is hidden, minimised or blocked by a dialog"));
        }
        let front = self.system.foreground().map(|front| self.system.pid(front));
        if !to.window.programs().chain(front).all(|pid| self.system.drivable(pid)) {
            return Err(refuse("the window belongs to a program with higher rights"));
        }
        // The picture did not show it, so nobody saw what would be clicked.
        if self.system.protected(hwnd) {
            return Err(refuse("the window does not allow pictures of its content"));
        }
        let queue = self.system.queue().ok_or(refuse("the input queue could not be read"))?;
        // An open menu holds the mouse for the window it belongs to. A click
        // elsewhere would go to that program instead of the one named.
        let own = |window: Hwnd| to.window.programs().any(|pid| pid == self.system.pid(window));
        if !queue.capture.is_none_or(own) {
            return Err(refuse("another window has captured the mouse"));
        }
        let inside = |window: &Hwnd| {
            self.system.root(*window) == Some(hwnd)
                && to.window.owns(*window, self.system.pid(*window))
                && self.system.enabled(*window)
        };
        let hit = self.system.hit(point).filter(inside);
        let hit = hit.ok_or(refuse("the point is covered or blocked"))?;
        if !self.system.clip().is_some_and(|area| area.contains(point)) {
            return Err(refuse("the cursor cannot move to the point"));
        }
        Ok(hit)
    }

    pub(super) fn reader(&self, windows: &Windows) -> Result<Reader> {
        let front = self.front(windows)?;
        let queue = self.system.queue().ok_or(refuse("the input queue could not be read"))?;
        let focus = queue.focus.map(|focus| {
            let watch = windows.watch(focus);
            (focus, self.system.pid(focus), watch)
        });
        Ok(Reader { front, focus })
    }

    /// Before a key and before every character. `begun`: some characters are
    /// already there. The field may then report no focus for a moment.
    pub(super) fn listening(&self, request: &Request, reader: &Reader, begun: bool) -> Result<()> {
        require_interactive(&*self.desktop, request)?;
        require_awake(&*self.desktop)?;
        self.free(MODIFIERS)?;
        self.stays(&reader.front)?;
        let focus = self
            .system
            .queue()
            .ok_or(refuse("the input queue could not be read"))?
            .focus;
        let Some((window, pid, watch)) = &reader.focus else {
            return match focus {
                None => Ok(()),
                Some(_) => Err(refuse("the keyboard focus changed")),
            };
        };
        if focus != Some(*window) && !(begun && focus.is_none()) {
            return Err(refuse("the keyboard focus changed"));
        }
        let same = reader.front.window.owns(*window, *pid)
            && self.system.pid(*window) == *pid
            && self.system.root(*window) == Some(reader.front.hwnd())
            && !watch.ended();
        if !same || !self.system.enabled(*window) {
            return Err(refuse("the focused field is gone or blocked"));
        }
        Ok(())
    }

    /// Text needs a field, and one that hides what is typed belongs to the
    /// person alone.
    pub(super) fn takes_text(&self, reader: &Reader, field: bool) -> Result<()> {
        match &reader.focus {
            None if field => Err(refuse("no field has the keyboard focus")),
            Some((window, ..)) if self.system.password(*window) => {
                Err(refuse("a password field must be filled in by the person"))
            }
            _ => Ok(()),
        }
    }

    pub(super) fn not_held(&self, key: u16) -> Result<()> {
        self.free([key])
    }
}
