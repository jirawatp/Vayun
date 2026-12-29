// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/NativePointer.cs, Sources/Control/NativeGlobalPointer.cs, Sources/Control/NativePointerWin32.cs, Sources/Control/Click/NativeGlobalWindowClick.cs, Sources/Control/Click/NativePointerClickHistory.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Click, wheel and drag with the desktop's own cursor.
use super::{
    exactly,
    eyes::{Eyes, Front, Over, Place},
    send::{Event, Hands},
    system::{Answer, DoubleClick, Point},
    Act,
};
use crate::desktop_driver::{
    capture::registry::Image,
    directory::{binding::Target, system::Hwnd},
    request::Request,
    screen::Rect,
    session::Context,
    wire::{fields, integer, number, text, Code, Failure, Result},
};
use serde_json::{Map, Value};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

/// Between the two clicks of a double click.
const AGAIN: Duration = ms(60);
/// Between two moves of a drag.
const STEP: Duration = ms(15);
/// Moves after the press of a drag. The app follows the cursor along the same
/// points, so both sides must count alike.
const MOVES: usize = 24;

/// Our last press. Windows joins it with the next one if that comes soon and
/// close enough, whoever asked for it.
pub(super) struct Press {
    window: Hwnd,
    at: Point,
    right: bool,
    when: Instant,
}

impl Press {
    /// How long a new press must wait to stay a click of its own.
    fn pause(&self, next: &Self, joins: DoubleClick) -> Result<Duration> {
        let near = |axis: usize| {
            let distance = i64::from(self.at[axis]) - i64::from(next.at[axis]);
            distance.abs() * 2 <= i64::from(joins.size[axis])
        };
        // An unusable size counts as near.
        let known = joins.size.iter().all(|side| *side >= 1);
        if (self.window, self.right) != (next.window, next.right) || known && !(near(0) && near(1)) {
            return Ok(Duration::ZERO);
        }
        if !known || !(1..=5000).contains(&joins.time) {
            return Err(Failure::new(
                Code::InputUnavailable,
                "Windows did not say what a double click is",
            ));
        }
        // Two more, because Windows counts from its own clock.
        let end = self.when + ms(u64::from(joins.time) + 2);
        Ok(end.saturating_duration_since(next.when))
    }
}

/// Zero when a press may follow at once.
fn pause(cx: &Context, eyes: &Eyes, next: &Press) -> Result<Duration> {
    let last = cx.input.pressed.as_ref();
    last.map_or(Ok(Duration::ZERO), |last| last.pause(next, eyes.system.double_click()))
}

/// Waits until the next press is one of its own. This belongs before the
/// input starts: from then on the app no longer watches for the person's own
/// mouse and keyboard.
fn apart(cx: &Context, eyes: &Eyes, next: &mut Press, request: &Request) -> Result<()> {
    let time = pause(cx, eyes, next)?;
    if time >= request.remaining() {
        request.check()?;
        return Err(TOO_SOON);
    }
    if !time.is_zero() {
        request.wait(time)?;
        next.when = request.now();
    }
    Ok(())
}

const TOO_SOON: Failure = Failure::new(
    Code::InputUnavailable,
    "the last click is too recent; both would count as a double click",
);

/// Sends a batch that starts with a move and a press, and remembers the press
/// as soon as it may have happened.
fn press(cx: &mut Context, hands: &mut Hands, request: &Request, next: Press, events: &[Event]) -> Result<()> {
    let before = cx.input.pressed.replace(next);
    let sent = hands.send(request, events);
    if hands.reached(2) {
        if let Some(pressed) = &mut cx.input.pressed {
            pressed.when = request.now();
        }
    } else {
        cx.input.pressed = before;
    }
    sent
}

/// The button Windows must be told, so that the app gets the one asked for.
/// Windows swaps sent buttons like those of a real mouse. That still needs a
/// check on real Windows.
fn physical(eyes: &Eyes, right: bool) -> bool {
    right != eyes.system.swapped()
}

fn coordinate(parameters: &Map<String, Value>, key: &str) -> Result<i32> {
    parameters
        .get(key)
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
        .ok_or(Failure::invalid("a coordinate is missing or no whole pixel"))
}

pub(super) struct Click {
    to: Goal,
    point: Point,
    right: bool,
    count: u64,
}

/// What proves that the window under the point is the one meant.
enum Goal {
    /// The window in front, from a picture of it alone.
    Front(Place),
    /// Any window, from a picture of the whole screen.
    Over(Over),
}

impl Goal {
    fn canvas(&self) -> Rect {
        match self {
            Self::Front(place) => place.layout.canvas,
            Self::Over(over) => over.layout.canvas,
        }
    }

    fn aim(&self, eyes: &Eyes, request: &Request, point: Point) -> Result<Hwnd> {
        match self {
            Self::Front(place) => eyes.aim(request, place, point),
            Self::Over(over) => eyes.over(request, over, point),
        }
    }
}

impl Click {
    pub(super) fn begin(cx: &Context, eyes: &Eyes, parameters: &Map<String, Value>, request: &Request) -> Result<Self> {
        let whole = parameters.contains_key("screenPoint");
        exactly(
            parameters,
            &["button", "count", if whole { "screenPoint" } else { "windowPoint" }],
        )?;
        let right = match text(parameters, "button")? {
            "left" => false,
            "right" => true,
            _ => return Err(Failure::invalid("the button must be left or right")),
        };
        let count = integer(parameters, "count", 1, if right { 1 } else { 2 })?;
        if whole {
            let (over, point) = Self::on_screen(cx, &parameters["screenPoint"])?;
            return Self {
                to: Goal::Over(over),
                point,
                right,
                count,
            }
            .ready(cx, eyes, request);
        }
        let picked = fields(&parameters["windowPoint"], &["target", "point"], &[])?;
        let pixel = fields(&picked["point"], &["x", "y"], &[])?;
        let edge = u64::from(u32::MAX);
        let pixel = [integer(pixel, "x", 0, edge)?, integer(pixel, "y", 0, edge)?].map(|n| n as u32);
        let Target::Window(binding) = Target::parse(&picked["target"], cx.windows.session())? else {
            return Err(Failure::invalid("a click needs the picture of one window"));
        };
        let image: Arc<Image> = cx.captures.find(&binding)?;
        let window = cx.windows.whole(cx.windows.resolve(&binding)?)?;
        window.shows(image.inner)?;
        let point = image
            .geometry
            .point(pixel)
            .ok_or(Failure::invalid("the point is outside the picture"))?;
        let place = Place {
            front: Front::new(window, image.window),
            layout: image.layout.clone(),
        };
        Self {
            to: Goal::Front(place),
            point,
            right,
            count,
        }
        .ready(cx, eyes, request)
    }

    fn ready(self, cx: &Context, eyes: &Eyes, request: &Request) -> Result<Self> {
        apart(cx, eyes, &mut self.next(eyes, request)?, request)?;
        Ok(self)
    }

    /// The point is a pixel of the desktop inside a picture of one display.
    /// The window is the one the person was told about, by its number and the
    /// number of its process.
    fn on_screen(cx: &Context, value: &Value) -> Result<(Over, Point)> {
        let map = fields(value, &["capture", "x", "y", "window", "process"], &[])?;
        let point = [coordinate(map, "x")?, coordinate(map, "y")?];
        let layout = cx.screens.layout_at(text(map, "capture")?, point)?;
        // Window numbers have 32 bits. Windows keeps their sign.
        let window = integer(map, "window", 1, u64::from(u32::MAX))? as u32;
        let window = Hwnd(window.cast_signed() as isize);
        let process = integer(map, "process", 1, u64::from(u32::MAX))? as u32;
        let window = cx.windows.whole(cx.windows.identify(window)?)?;
        if window.window().pid() != process {
            return Err(Failure::stale("the window now belongs to another program"));
        }
        Ok((Over { window, layout }, point))
    }

    /// The press that would happen now, after every check.
    fn next(&self, eyes: &Eyes, request: &Request) -> Result<Press> {
        Ok(Press {
            window: self.to.aim(eyes, request, self.point)?,
            at: self.point,
            right: self.right,
            when: request.now(),
        })
    }
}

impl Act for Click {
    fn run(&mut self, cx: &mut Context, eyes: &Eyes, hands: &mut Hands, request: &Request) -> Result<()> {
        let mut first: Option<(Hwnd, Instant)> = None;
        for _ in 0..self.count {
            if first.is_some() {
                request.wait(AGAIN)?;
            }
            let next = self.next(eyes, request)?;
            match first {
                None if !pause(cx, eyes, &next)?.is_zero() => return Err(TOO_SOON),
                None => first = Some((next.window, next.when)),
                Some((window, when)) => {
                    let limit = ms(u64::from(eyes.system.double_click().time));
                    if window != next.window || next.when.saturating_duration_since(when) >= limit {
                        return Err(Failure::new(
                            Code::InputUnavailable,
                            "the second click would no longer be part of a double click",
                        ));
                    }
                }
            }
            let right = physical(eyes, self.right);
            let events = [
                Event::to(self.to.canvas(), self.point)?,
                Event::Button { right, down: true },
                Event::Button { right, down: false },
            ];
            press(cx, hands, request, next, &events)?;
        }
        hands.complete();
        request.check()
    }
}

pub(super) struct Scroll {
    place: Place,
    point: Point,
    sideways: bool,
    /// One wheel event each.
    steps: Vec<i32>,
}

/// Three notches a page, one event for each begun page.
fn wheel(pages: f64, sign: i32) -> Vec<i32> {
    let mut left = pages;
    let mut steps = Vec::new();
    while left > 0.0 {
        // Half to even, as the C# driver rounds.
        let size = (left.min(1.0) * 360.0).round_ties_even() as i32;
        steps.push(sign * size.max(1));
        left -= 1.0;
    }
    steps
}

impl Scroll {
    const ARRIVAL: Duration = ms(250);

    pub(super) fn begin(cx: &Context, eyes: &Eyes, parameters: &Map<String, Value>, request: &Request) -> Result<Self> {
        exactly(parameters, &["x", "y", "direction", "pages"])?;
        let (sideways, sign) = match text(parameters, "direction")? {
            "up" => (false, 1),
            "down" => (false, -1),
            "left" => (true, -1),
            "right" => (true, 1),
            _ => return Err(Failure::invalid("the direction must be up, down, left or right")),
        };
        let pages = number(parameters, "pages", 0.0, 10.0)?;
        if pages <= 0.0 {
            return Err(Failure::invalid("a scroll needs a positive number of pages"));
        }
        let scroll = Self {
            point: [coordinate(parameters, "x")?, coordinate(parameters, "y")?],
            place: Place {
                front: eyes.front(&cx.windows)?,
                layout: eyes.desktop.layout()?,
            },
            sideways,
            steps: wheel(pages, sign),
        };
        eyes.aim(request, &scroll.place, scroll.point)?;
        Ok(scroll)
    }

    /// The window that must first handle the move. With the wheel tied to the
    /// cursor, Windows may otherwise still send it to the window before.
    fn crossing(&self, eyes: &Eyes, from: Option<Point>) -> Option<Hwnd> {
        if !eyes.system.wheel_follows_cursor() {
            return None;
        }
        let (old, new) = (eyes.system.hit(from?)?, eyes.system.hit(self.point)?);
        (old != new).then_some(new)
    }

    fn approach(&self, eyes: &Eyes, hands: &mut Hands, request: &Request) -> Result<()> {
        let from = eyes.system.cursor();
        if from == Some(self.point) {
            return Ok(());
        }
        let crossing = self.crossing(eyes, from);
        hands.approach(request, Event::to(self.place.layout.canvas, self.point)?)?;
        let end = request.now() + Self::ARRIVAL;
        while eyes.system.cursor() != Some(self.point) {
            if request.now() >= end {
                return Err(ELSEWHERE);
            }
            request.wait(ms(5))?;
        }
        if let Some(window) = crossing {
            settled(eyes, window, request)?;
        }
        Ok(())
    }
}

/// Waits until the window has handled what is in its queue, then for the 16 ms
/// of one frame.
fn settled(eyes: &Eyes, window: Hwnd, request: &Request) -> Result<()> {
    loop {
        request.check()?;
        let limit = request.remaining().clamp(ms(1), ms(60));
        match eyes.system.answers(window, limit) {
            Answer::Handled => return request.wait(ms(16)),
            Answer::TimedOut => {}
            Answer::Failed => return Ok(()),
        }
    }
}

const ELSEWHERE: Failure = Failure::new(Code::InputUnavailable, "the cursor is not at the point");

impl Act for Scroll {
    fn run(&mut self, _: &mut Context, eyes: &Eyes, hands: &mut Hands, request: &Request) -> Result<()> {
        eyes.aim(request, &self.place, self.point)?;
        self.approach(eyes, hands, request)?;
        eyes.aim(request, &self.place, self.point)?;
        for (n, delta) in self.steps.iter().enumerate() {
            if n > 0 {
                eyes.steady(request, &self.place, None)?;
            }
            if eyes.system.cursor() != Some(self.point) {
                return Err(ELSEWHERE);
            }
            let wheel = Event::Wheel {
                sideways: self.sideways,
                delta: *delta,
            };
            hands.send(request, &[wheel])?;
        }
        // No check after the last event: the scroll is complete, and a stop
        // that comes now has nothing left to prevent.
        hands.complete();
        Ok(())
    }
}

pub(super) struct Drag {
    place: Place,
    path: [Point; MOVES + 1],
}

fn path(from: Point, to: Point) -> [Point; MOVES + 1] {
    let axis = |n: usize, axis: usize| {
        let (start, end) = (f64::from(from[axis]), f64::from(to[axis]));
        (start + ((end - start) * n as f64 / MOVES as f64).round_ties_even()) as i32
    };
    std::array::from_fn(|n| [axis(n, 0), axis(n, 1)])
}

impl Drag {
    pub(super) fn begin(cx: &Context, eyes: &Eyes, parameters: &Map<String, Value>, request: &Request) -> Result<Self> {
        exactly(parameters, &["fromX", "fromY", "toX", "toY"])?;
        let point = |x, y| Ok([coordinate(parameters, x)?, coordinate(parameters, y)?]);
        let (from, to): (Point, Point) = (point("fromX", "fromY")?, point("toX", "toY")?);
        if from == to {
            return Err(Failure::invalid("a drag needs two different points"));
        }
        let drag = Self {
            place: Place {
                front: eyes.front(&cx.windows)?,
                layout: eyes.desktop.layout()?,
            },
            path: path(from, to),
        };
        apart(cx, eyes, &mut drag.next(eyes, request)?, request)?;
        Ok(drag)
    }

    fn next(&self, eyes: &Eyes, request: &Request) -> Result<Press> {
        let window = eyes.aim(request, &self.place, self.path[0])?;
        if !self.path.iter().all(|point| self.place.layout.shows(*point)) {
            return Err(Failure::new(
                Code::InputUnavailable,
                "the drag would leave the displays",
            ));
        }
        Ok(Press {
            window,
            at: self.path[0],
            right: false,
            when: request.now(),
        })
    }
}

impl Act for Drag {
    fn run(&mut self, cx: &mut Context, eyes: &Eyes, hands: &mut Hands, request: &Request) -> Result<()> {
        let next = self.next(eyes, request)?;
        if !pause(cx, eyes, &next)?.is_zero() {
            return Err(TOO_SOON);
        }
        let canvas = self.place.layout.canvas;
        let right = physical(eyes, false);
        let down = [Event::to(canvas, self.path[0])?, Event::Button { right, down: true }];
        press(cx, hands, request, next, &down)?;
        for point in &self.path[1..] {
            request.wait(STEP)?;
            eyes.steady(request, &self.place, Some(if right { 2 } else { 1 }))?;
            hands.send(request, &[Event::to(canvas, *point)?])?;
        }
        hands.send(request, &[Event::Button { right, down: false }])?;
        // No check after the last event, as for the wheel.
        hands.complete();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same numbers as in the app's own test of the way it follows.
    #[test]
    fn a_drag_takes_the_way_the_app_expects() {
        let path = path([0, 0], [24, 12]);
        assert_eq!((path[1], path[3], path[24]), ([1, 0], [3, 2], [24, 12]));
        let path = super::path([-10, 5], [i32::MAX, i32::MIN]);
        assert_eq!((path[0], path[24]), ([-10, 5], [i32::MAX, i32::MIN]));
    }

    /// IntentTests.cs, also with more pages than a request may ask for.
    #[test]
    fn pages_become_wheel_events() {
        assert_eq!(wheel(0.125, 1), [45]);
        assert_eq!(wheel(1e-6, -1), [-1]);
        let long = wheel(101.25, -1);
        assert_eq!((long.len(), long[0], long[100], long[101]), (102, -360, -360, -90));
    }
}
