// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/NativeKeyboard.cs, Sources/Control/NativePointer.cs, Sources/Control/NativePointerWin32.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The only place that sends input. It counts what Windows accepted and gives
//! back every button and key it pressed, also after a stop or a panic.
use super::system::{Point, System};
use crate::desktop_driver::{
    request::{LastInput, Request},
    screen::Rect,
    wire::{Code, Dispatch, Failure, Receipt, Result},
};
use serde_json::Map;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    /// Absolute, in 65536 parts of the box around all displays.
    Move(Point),
    /// A physical button. Windows swaps them later if the person asked for it.
    Button { right: bool, down: bool },
    /// 120 is one notch. Positive is up or right.
    Wheel { sideways: bool, delta: i32 },
    /// A virtual key.
    Key { code: u16, down: bool },
    /// One UTF-16 unit as text, whatever the keyboard layout.
    Unit { unit: u16, down: bool },
}

impl Event {
    /// What takes a press back. `None` for everything that is not a press.
    fn undo(self) -> Option<Self> {
        match self {
            Self::Button { right, down: true } => Some(Self::Button { right, down: false }),
            Self::Key { code, down: true } => Some(Self::Key { code, down: false }),
            Self::Unit { unit, down: true } => Some(Self::Unit { unit, down: false }),
            _ => None,
        }
    }

    /// The middle of the pixel's share, so that Windows rounds back to it.
    pub(super) fn to(canvas: Rect, [x, y]: Point) -> Result<Self> {
        const OUTSIDE: Failure = Failure::new(Code::InputUnavailable, "the point is outside the desktop");
        let map = |value: i32, start: i32, extent: u32| {
            let (extent, offset) = (i64::from(extent), i64::from(value) - i64::from(start));
            if !(1..=65536).contains(&extent) || !(0..extent).contains(&offset) {
                return Err(OUTSIDE);
            }
            let share = ((2 * offset + 1) * 32768) / extent;
            i32::try_from(share)
                .ok()
                .filter(|_| share * extent / 65536 == offset)
                .ok_or(OUTSIDE)
        };
        let [width, height] = canvas.size().ok_or(OUTSIDE)?;
        Ok(Self::Move([map(x, canvas.left, width)?, map(y, canvas.top, height)?]))
    }
}

/// Sends for one operation. Whatever is still pressed when it is dropped is
/// released then.
pub(super) struct Hands {
    system: Rc<dyn System>,
    last_input: LastInput,
    /// The releases we owe, oldest first.
    owed: Vec<Event>,
    /// Windows was asked at least once.
    asked: bool,
    /// How many of the last batch were accepted. `None`: nobody knows.
    batch: Option<usize>,
    accepted: usize,
    unknown: bool,
    complete: bool,
}

impl Hands {
    pub(super) fn new(system: Rc<dyn System>, last_input: LastInput) -> Self {
        Self {
            system,
            last_input,
            owed: Vec::new(),
            asked: false,
            batch: Some(0),
            accepted: 0,
            unknown: false,
            complete: false,
        }
    }

    /// One batch of what was asked for. Fails unless Windows accepts all of
    /// it. Never send the rest afterwards, and never the same batch again.
    pub(super) fn send(&mut self, request: &Request, events: &[Event]) -> Result<()> {
        self.batch(request, events)?;
        self.accepted += self.batch.unwrap_or(0);
        self.whole(events)
    }

    /// The cursor's way to the place of the input. The input itself counts as
    /// not sent after it.
    pub(super) fn approach(&mut self, request: &Request, to: Event) -> Result<()> {
        self.batch(request, &[to])?;
        self.whole(&[to])
    }

    fn batch(&mut self, request: &Request, events: &[Event]) -> Result<()> {
        self.batch = Some(0);
        request.sending()?;
        self.asked = true;
        self.batch = None;
        // Owed before the call: if it does not come back properly, everything
        // it may have pressed is released.
        let before = self.owed.len();
        self.owed.extend(events.iter().filter_map(|event| event.undo()));
        let sent = self.system.send(events);
        if sent > events.len() {
            self.unknown = true;
            self.last_input.note(request);
            return Err(Failure::new(
                Code::ExecutionUnknown,
                "Windows did not say what it accepted",
            ));
        }
        self.batch = Some(sent);
        self.owed.truncate(before);
        for event in events.iter().take(sent) {
            match event.undo() {
                Some(release) => self.owed.push(release),
                None => {
                    if let Some(n) = self.owed.iter().rposition(|owed| owed == event) {
                        self.owed.remove(n);
                    }
                }
            }
        }
        if sent > 0 {
            request.accepted();
            self.last_input.note(request);
        }
        Ok(())
    }

    fn whole(&self, events: &[Event]) -> Result<()> {
        match self.batch {
            Some(sent) if sent == events.len() => Ok(()),
            _ if self.accepted == 0 => Err(Failure::new(Code::InputUnavailable, "Windows accepted no input")),
            _ => Err(Failure::new(
                Code::ExecutionUnknown,
                "Windows accepted only part of the input",
            )),
        }
    }

    /// The last batch may have pressed something: its first `count` events
    /// were accepted, or nobody knows.
    pub(super) fn reached(&self, count: usize) -> bool {
        self.batch.is_none_or(|sent| sent >= count)
    }

    /// Every event was accepted. A stop after this no longer changes that.
    pub(super) fn complete(&mut self) {
        self.complete = true;
    }

    /// Releases what is still pressed, in one batch. It must also run after a
    /// cancel, a deadline or a changed window, so it checks nothing. `false`:
    /// Windows did not take all of it.
    fn release(&mut self) -> bool {
        if self.owed.is_empty() {
            return true;
        }
        let events: Vec<_> = self.owed.iter().rev().copied().collect();
        let sent = self.system.send(&events);
        if sent > 0 {
            self.last_input.note_now();
        }
        if sent <= events.len() {
            self.owed.truncate(events.len() - sent);
        }
        self.owed.is_empty()
    }

    /// Releases, then says what happened. A refusal before the first call to
    /// Windows stays an error, because nothing was sent.
    pub(super) fn receipt(mut self, result: Result<()>) -> Result<Receipt> {
        let clean = self.release();
        let error = match result {
            Err(failure) if !self.asked => return Err(failure),
            result => result.err(),
        };
        let dispatch = match self.accepted {
            _ if self.unknown => Dispatch::Unknown,
            _ if self.complete => Dispatch::Dispatched,
            0 => Dispatch::NotDispatched,
            _ => Dispatch::Partial,
        };
        Ok(Receipt {
            dispatch,
            clean,
            error,
            extra: Map::new(),
        })
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::{super::fake::Fake, *};
    use crate::desktop_driver::{request::fake::Manual, wire::Effect};
    use std::time::Duration;

    const CTRL: Event = Event::Key { code: 17, down: true };
    const V: Event = Event::Key { code: 86, down: true };

    fn up(event: Event) -> Event {
        event.undo().unwrap()
    }

    struct Desk {
        fake: Fake,
        hands: Hands,
        request: Request,
    }

    fn desk(accept: &[usize]) -> Desk {
        let clock = Manual::new();
        let fake = Fake::new(clock.clone());
        fake.state().accept = accept.iter().copied().collect();
        Desk {
            hands: Hands::new(Rc::new(fake.clone()), LastInput::default()),
            request: clock.request(Duration::from_secs(1)).0,
            fake,
        }
    }

    #[test]
    fn every_pixel_maps_back_to_itself() {
        for (left, width) in [(0, 1), (0, 1366), (-1920, 3840), (-800, 2720), (100, 7680), (0, 65536)] {
            let canvas = Rect {
                left,
                top: -left,
                right: left + width,
                bottom: width - left,
            };
            for offset in 0..width {
                let Ok(Event::Move([x, y])) = Event::to(canvas, [left + offset, offset - left]) else {
                    panic!("{offset} of {width}")
                };
                assert_eq!(x, y);
                assert_eq!(i64::from(x) * i64::from(width) / 65536, i64::from(offset));
            }
            for x in [left - 1, left + width, i32::MIN, i32::MAX] {
                assert!(Event::to(canvas, [x, -left]).is_err());
            }
        }
        let huge = Rect {
            left: 0,
            top: 0,
            right: 65537,
            bottom: 10,
        };
        assert!(Event::to(huge, [0, 0]).is_err());
    }

    /// NativeKeyboard.cs releases exactly the accepted presses, newest first.
    #[test]
    fn a_batch_cut_anywhere_gives_back_what_is_down() {
        let chord = [CTRL, V, up(V), up(CTRL)];
        for (sent, released) in [
            (0, vec![]),
            (1, vec![up(CTRL)]),
            (2, vec![up(V), up(CTRL)]),
            (3, vec![up(CTRL)]),
            (4, vec![]),
        ] {
            let mut desk = desk(&[sent]);
            let result = desk.hands.send(&desk.request, &chord);
            assert_eq!(result.is_ok(), sent == 4);
            if sent == 4 {
                desk.hands.complete();
            }
            let effect = if sent > 0 { Effect::Partial } else { Effect::Possible };
            assert_eq!(desk.request.effect(), effect);
            let receipt = desk.hands.receipt(result).unwrap();
            assert!(receipt.clean);
            let expected = match sent {
                0 => (Dispatch::NotDispatched, Some(Code::InputUnavailable)),
                4 => (Dispatch::Dispatched, None),
                _ => (Dispatch::Partial, Some(Code::ExecutionUnknown)),
            };
            assert_eq!((receipt.dispatch, receipt.error.map(|f| f.code)), expected);
            let calls = desk.fake.state().sent.clone();
            assert_eq!(calls[0], chord);
            assert_eq!(calls[1..].concat(), released, "{sent} accepted");
            assert!(calls.len() <= 2, "one release, nothing twice");
        }
    }

    #[test]
    fn an_answer_that_cannot_be_true_releases_every_press() {
        let mut desk = desk(&[9]);
        let result = desk.hands.send(&desk.request, &[CTRL, V]);
        assert!(desk.hands.reached(2));
        let receipt = desk.hands.receipt(result).unwrap();
        assert_eq!(receipt.dispatch, Dispatch::Unknown);
        assert_eq!(receipt.error.unwrap().code, Code::ExecutionUnknown);
        assert_eq!(desk.fake.state().sent[1], [up(V), up(CTRL)]);
    }

    #[test]
    fn a_refused_release_is_tried_once_more_and_reported() {
        for (accept, clean, calls) in [
            (&[1, 0][..], false, 3),
            (&[1, 0, 0], false, 3),
            (&[1, 9], false, 3),
            (&[1, 1], true, 2),
        ] {
            let mut desk = desk(accept);
            let result = desk.hands.send(&desk.request, &[CTRL, V]);
            let receipt = desk.hands.receipt(result).unwrap();
            assert_eq!(receipt.clean, clean, "{accept:?}");
            assert_eq!(desk.fake.state().sent.len(), calls, "{accept:?}");
        }
    }

    #[test]
    fn nothing_is_sent_after_a_stop_but_releases_are() {
        let clock = Manual::new();
        let fake = Fake::new(clock.clone());
        let (request, cancel) = clock.request(Duration::from_secs(1));
        let mut hands = Hands::new(Rc::new(fake.clone()), LastInput::default());
        hands.send(&request, &[CTRL]).unwrap();
        cancel.set();
        let result = hands.send(&request, &[V]);
        assert_eq!(result.unwrap_err().code, Code::Cancelled);
        drop(hands);
        assert_eq!(fake.state().sent, [vec![CTRL], vec![up(CTRL)]]);
        let mut hands = Hands::new(Rc::new(fake.clone()), LastInput::default());
        let result = hands.send(&request, &[V]);
        assert!(hands.receipt(result).is_err(), "nothing was sent, so it is a refusal");
        assert_eq!(fake.state().sent.len(), 2);
    }
}
