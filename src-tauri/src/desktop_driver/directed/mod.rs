// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/NativeWindowPoint.cs, Sources/Control/Click/NativeWindowMessageClick.cs, Sources/Control/NativeWindowWheel.cs, Sources/Control/NativeWindowDrag.cs, Sources/Control/NativeDragSession.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! A click, a scroll or a drag in one covered window, by messages to that
//! window alone. It is never activated, and the desktop's cursor, keyboard,
//! focus and clipboard are not touched. The reply says whether they changed.
//!
//! `pair` presses and releases, `events` notices the person and lost
//! captures, `queue` and `marker` make the target see the button and the
//! position, `shield` lets the person take over from a drag, and `impact`
//! compares the desktop before and after.
mod events;
#[cfg(test)]
mod fake;
mod impact;
mod marker;
mod pair;
mod point;
mod queue;
mod shield;
mod system;
#[cfg(test)]
pub(super) mod tests;
#[cfg(all(windows, feature = "native-runtime"))]
mod win32;

use super::{
    capture::registry::Image,
    directory::{binding::Binding, whole::Whole},
    request::Request,
    session::{Context, WriteOperation},
    wire::{integer, number, text, Code, Dispatch, Failure, Receipt, Result},
};
use events::Owner;
use impact::Impact;
use pair::{guard, wheel, Notch, Pair, Press, Sent, World, TAKEN_OVER};
use point::{path, recipient, unavailable, Recipient, ENDED};
use serde_json::{json, Map, Value};
use std::{sync::Arc, time::Duration};
use system::{Button, Point, WM_MOUSEHWHEEL, WM_MOUSEWHEEL};

/// Names the client looks for in `hello`.
pub(super) const CAPABILITIES: &[&str] = &[
    "nativeDirectedFallbackV1",
    "nativeDispatchEvidenceV1",
    "nativeClickPipelineV3",
];

/// What this part keeps between operations.
#[derive(Default)]
pub(crate) struct State {
    /// Set up for the first gesture: most sessions never need the hooks.
    world: Option<World>,
}

fn exactly(map: &Map<String, Value>, keys: &[&str]) -> Result<()> {
    match map.len() == keys.len() && keys.iter().all(|key| map.contains_key(*key)) {
        true => Ok(()),
        false => Err(Failure::invalid("invalid gesture fields")),
    }
}

/// A gesture in the pixels of its picture.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Click { button: Button, count: u32 },
    Scroll { id: u32, forward: bool, pages: f64 },
    Drag,
}

impl Kind {
    fn parse(kind: &str, map: &Map<String, Value>) -> Result<(Self, Vec<[u32; 2]>)> {
        let pixel = |x: &str, y: &str| -> Result<[u32; 2]> {
            let axis = |key: &str| integer(map, key, 0, 32_767).map(|value| value as u32);
            Ok([axis(x)?, axis(y)?])
        };
        match kind {
            "click" => {
                exactly(map, &["button", "count", "x", "y"])?;
                let (button, most) = match text(map, "button")? {
                    "left" => (Button::Left, 2),
                    "right" => (Button::Right, 1),
                    _ => return Err(Failure::invalid("the button must be left or right")),
                };
                let count = integer(map, "count", 1, most)? as u32;
                Ok((Self::Click { button, count }, vec![pixel("x", "y")?]))
            }
            "scroll" => {
                exactly(map, &["x", "y", "direction", "pages"])?;
                let (id, forward) = match text(map, "direction")? {
                    "up" => (WM_MOUSEWHEEL, true),
                    "down" => (WM_MOUSEWHEEL, false),
                    "left" => (WM_MOUSEHWHEEL, false),
                    "right" => (WM_MOUSEHWHEEL, true),
                    _ => return Err(Failure::invalid("the direction must be up, down, left or right")),
                };
                let pages = number(map, "pages", 0.0, 10.0)?;
                if pages <= 0.0 {
                    return Err(Failure::invalid("there must be something to scroll"));
                }
                Ok((Self::Scroll { id, forward, pages }, vec![pixel("x", "y")?]))
            }
            "drag" => {
                exactly(map, &["fromX", "fromY", "toX", "toY"])?;
                Ok((Self::Drag, vec![pixel("fromX", "fromY")?, pixel("toX", "toY")?]))
            }
            _ => Err(Failure::invalid("the gesture must be click, scroll or drag")),
        }
    }
}

struct Gesture {
    world: World,
    root: Whole,
    image: Arc<Image>,
    kind: Kind,
    /// Screen points at the time of the picture.
    points: Vec<Point>,
    owner: Arc<Owner>,
    impact: Option<Impact>,
    clean: bool,
    /// Still set after a panic: a press was cancelled then too, but nobody
    /// can say how that went.
    running: bool,
}

/// Prepares one approved gesture. Nothing is sent here or in `inspect`.
pub(super) fn begin(
    cx: &mut Context,
    binding: &Binding,
    kind: &str,
    parameters: &Map<String, Value>,
    request: &Request,
) -> Result<Box<dyn WriteOperation>> {
    let root = cx.windows.whole(cx.windows.resolve(binding)?)?;
    let world = world(cx, request)?;
    // First, so that nothing that happens from here on goes unseen.
    let impact = Impact::start(&*world.win, &world.events, root.hwnd(), request);
    let (kind, pixels) = Kind::parse(kind, parameters)?;
    let image = cx.captures.find(binding)?;
    root.shows(image.inner)?;
    let points = pixels
        .into_iter()
        .map(|pixel| image.geometry.point(pixel))
        .collect::<Option<Vec<_>>>()
        .ok_or(Failure::invalid("the point is outside the picture"))?;
    if points.first() == points.last() && points.len() == 2 {
        return Err(Failure::invalid("a drag needs two different points"));
    }
    let hooks = world.events.hooks();
    if !(hooks.foreground && hooks.focus && hooks.capture) {
        return Err(Failure::new(
            Code::ObservationUnavailable,
            "Windows does not report what happens during background input",
        ));
    }
    let owner = world.events.own(&*world.win, root.hwnd(), kind == Kind::Drag);
    request.check()?;
    Ok(Box::new(Gesture {
        world,
        root,
        image,
        kind,
        points,
        owner,
        impact: Some(impact),
        clean: true,
        running: false,
    }))
}

fn world(cx: &mut Context, request: &Request) -> Result<World> {
    if cx.directed.world.is_none() {
        #[cfg(all(windows, feature = "native-runtime"))]
        if let Some(observer) = &cx.observer {
            let events = Arc::new(events::Events::new(cx.windows.registry().clone()));
            let live = Arc::new(win32::Live::start(observer.clone(), &events, request)?);
            cx.directed.world = Some(World {
                win: live.clone(),
                helpers: live,
                events,
                desktop: cx.desktop.clone(),
                last_input: cx.last_input.clone(),
                door: cx.door,
            });
        }
    }
    request.check()?;
    cx.directed.world.clone().ok_or(Failure::new(
        Code::ObservationUnavailable,
        "background input needs a desktop to watch",
    ))
}

impl Gesture {
    /// The window can take background input now, and the picture still shows
    /// it. Returns the control at each point.
    fn ready(&self, request: &Request) -> Result<Vec<(Point, Recipient)>> {
        let (win, window) = (&*self.world.win, self.root.hwnd());
        request.check()?;
        self.root.validate()?;
        if self.image.layout != self.world.desktop.layout()? {
            return Err(Failure::new(
                Code::SnapshotExpired,
                "the displays changed after the picture was taken",
            ));
        }
        if self.image.dpi == 0 || win.dpi(window) != self.image.dpi {
            return Err(Failure::new(
                Code::SnapshotExpired,
                "the scale of the window changed after the picture was taken",
            ));
        }
        if !win.visible(window) || win.minimised(window) || !win.enabled(window) || win.cloaked(window) != Some(false) {
            return Err(unavailable("the window is hidden, minimised or disabled"));
        }
        if win.protected(window) == Some(true) {
            return Err(unavailable(
                "the window does not allow pictures, so its points are not used",
            ));
        }
        // A window in front is the person's. Messages would mix with their
        // own input there.
        match win.foreground() {
            Some(front) if front != window && win.owner(front).0 != self.root.pid() => {}
            _ => return Err(unavailable("background input needs another program in front")),
        }
        let now = win.rect(window).ok_or(ENDED)?;
        self.points
            .iter()
            .map(|point| {
                let point = point::follow(*point, self.image.window, now)?;
                let recipient = recipient(win, self.world.events.registry(), &self.root, point)?;
                guard(&self.world, &self.root, &recipient, &self.owner, request)?;
                Ok((point, recipient))
            })
            .collect()
    }

    fn run(&mut self, request: &Request, sent: &mut Sent) -> Result<()> {
        let targets = self.ready(request)?;
        let Some((_, source)) = targets.first() else {
            return Err(ENDED);
        };
        match self.kind {
            Kind::Click { button, count } => {
                for nth in 0..count {
                    let press = Press {
                        only: count == 1,
                        again: nth == 1,
                        ..self.press(button)?
                    };
                    let mut pair = Pair::new(
                        &self.world,
                        &self.root,
                        source.clone(),
                        &self.owner,
                        sent,
                        press,
                        request,
                    )?;
                    let result = pair.down(request).and_then(|()| pair.up(pair.start().0, request));
                    self.clean &= pair.end();
                    result?;
                    self.confirmed()?;
                }
                Ok(())
            }
            Kind::Scroll { id, forward, pages } => {
                for delta in point::notches(pages, forward) {
                    let at = self.press(Button::Left)?.at;
                    let notch = Notch { id, delta, at };
                    let result = wheel(&self.world, &self.root, source, &self.owner, sent, &notch, request);
                    self.clean &= !sent.joined;
                    result?;
                    self.confirmed()?;
                }
                request.check()
            }
            Kind::Drag => {
                let mut press = self.press(Button::Left)?;
                press.dragging = true;
                let mut pair = Pair::new(
                    &self.world,
                    &self.root,
                    source.clone(),
                    &self.owner,
                    sent,
                    press,
                    request,
                )?;
                let result = Self::drag(&mut pair, self.points[0], self.points[1], request);
                self.clean &= pair.end();
                result?;
                self.confirmed()
            }
        }
    }

    fn confirmed(&self) -> Result<()> {
        match self.clean {
            true => Ok(()),
            false => Err(Failure::new(
                Code::ExecutionUnknown,
                "the input was sent, but its end was not confirmed",
            )),
        }
    }

    fn press(&self, button: Button) -> Result<Press> {
        let frame = self.world.win.rect(self.root.hwnd()).ok_or(ENDED)?;
        Ok(Press {
            button,
            only: true,
            again: false,
            dragging: false,
            at: point::follow(self.points[0], self.image.window, frame)?,
            frame,
        })
    }

    fn drag(pair: &mut Pair, from: Point, to: Point, request: &Request) -> Result<()> {
        pair.cover(request)?;
        pair.down(request)?;
        let (start, frame) = pair.start();
        let end = |axis: usize| {
            i32::try_from(i64::from(start[axis]) + i64::from(to[axis]) - i64::from(from[axis]))
                .map_err(|_| unavailable("the end of the drag is off the screen"))
        };
        let mut last = start;
        for at in path(start, [end(0)?, end(1)?]) {
            request.wait(Duration::from_millis(12))?;
            pair.drag(point::follow(at, frame, pair.window()?)?, request)?;
            last = at;
        }
        pair.up(point::shift(last, frame, pair.window()?), request)
    }

    /// How many events the whole gesture has.
    fn expected(&self) -> u32 {
        match self.kind {
            Kind::Click { count, .. } => 2 * count,
            Kind::Scroll { pages, forward, .. } => point::notches(pages, forward).len() as u32,
            Kind::Drag => 2 + path(self.points[0], self.points[1]).len() as u32,
        }
    }

    fn receipt(&self, sent: Sent, failure: Option<Failure>, impact: Impact, request: &Request) -> Receipt {
        let effect = |stage: &str, mechanism: &str, state: &str| {
            json!({"stage": stage, "device": "mouse", "transport": "process", "mechanism": mechanism,
                "state": state})
        };
        let mut effects = Vec::new();
        if sent.shielded {
            effects.push(effect("preparation", "dragHandoff", "invoked"));
        }
        if sent.marked {
            effects.push(effect("preparation", "PostThreadMessageW(WM_MOUSEMOVE)", "invoked"));
        }
        let mechanism = match (sent.queued, self.kind) {
            (true, Kind::Drag) => "PostMessageW and SendMessageTimeoutW",
            (true, _) => "PostMessageW",
            _ => "SendMessageTimeoutW",
        };
        effects.push(match (sent.uncertain, sent.accepted) {
            (true, _) => effect("input", mechanism, "possible"),
            (false, 0) => effect("input", mechanism, "notInvoked"),
            _ => effect("input", mechanism, "invoked"),
        });
        if failure.is_some() && (sent.accepted > 0 || sent.uncertain) && !matches!(self.kind, Kind::Scroll { .. }) {
            effects.push(effect(
                "cleanup",
                "WM_CANCELMODE",
                if self.clean { "invoked" } else { "possible" },
            ));
        }
        let expected = self.expected();
        let dispatch = match sent {
            Sent { uncertain: true, .. } => Dispatch::Unknown,
            Sent { accepted: 0, .. } => Dispatch::NotDispatched,
            Sent { accepted, .. } if accepted == expected => Dispatch::Dispatched,
            _ => Dispatch::Partial,
        };
        let detail = match sent.queued {
            true => "The queue of the window took the input. What the program did with it was not verified.",
            false => "The window handled the input messages. What the program did with them was not verified.",
        };
        let mut extra = Map::new();
        extra.insert("detail".into(), detail.into());
        extra.insert(
            "preparation".into(),
            if sent.shielded {
                json!(["dragHandoff"])
            } else {
                json!([])
            },
        );
        extra.insert(
            "impact".into(),
            impact.after(&*self.world.win, &self.world.events, request, &effects),
        );
        if matches!(self.kind, Kind::Click { .. }) {
            let entered = sent.accepted > 0 || sent.uncertain;
            extra.insert(
                "click".into(),
                json!({
                    "preparationEvidence": [],
                    "transportEvidence": {"kind": "posted", "callEntered": entered,
                        "callReturned": entered && !sent.uncertain,
                        "submitted": sent.accepted, "expected": expected},
                    "continuation": {"target": self.image.binding.value(), "routeFamily": "windows.windowMessage",
                        "kind": "stop"},
                }),
            );
        }
        Receipt {
            dispatch,
            clean: self.clean,
            error: failure,
            extra,
        }
    }
}

impl WriteOperation for Gesture {
    fn inspect(&mut self, _cx: &mut Context, request: &Request) -> Result<()> {
        self.ready(request).map(drop)
    }

    fn execute(&mut self, _cx: &mut Context, request: &Request) -> Result<Receipt> {
        let mut impact = self.impact.take().ok_or(TAKEN_OVER)?;
        impact.before(&*self.world.win, &self.world.events, request);
        let mut sent = Sent::default();
        self.running = true;
        let failure = self.run(request, &mut sent).err();
        self.running = false;
        if let Some(failure) = failure.filter(|_| sent.accepted == 0 && !sent.uncertain && self.clean) {
            return Err(failure);
        }
        Ok(self.receipt(sent, failure, impact, request))
    }

    fn finish(self: Box<Self>, _cx: &mut Context) -> bool {
        self.world.events.end();
        self.clean && !self.running
    }
}
