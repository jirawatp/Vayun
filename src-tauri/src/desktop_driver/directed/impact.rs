// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Runtime/NativeDesktopImpact.cs, Sources/Runtime/NativeTargetLayer.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Did anything change for the person while we sent messages to a covered
//! window? Three looks at the desktop, and an answer for each thing that
//! could have changed: yes, no, or unknown. The client accepts only "no".
use super::{
    events::Events,
    system::{Gui, Point, Win32},
};
use crate::desktop_driver::{
    directory::{events::Watch, system::Hwnd},
    request::Request,
    screen::Rect,
};
use serde_json::{json, Value};
use std::time::Instant;

/// A window, and a way to tell when its number means another one.
struct Known(Hwnd, Watch);

impl Known {
    fn new(events: &Events, window: Hwnd) -> Self {
        Self(window, events.registry().watch(window))
    }

    /// `self` was seen first.
    fn same(&self, later: &Self) -> bool {
        self.0 == later.0 && !self.1.ended()
    }
}

struct Sample {
    at: Instant,
    front: Option<Known>,
    changes: Option<u64>,
    focuses: Option<u64>,
    /// `None` when the walk was lost, `Some(None)` for the top position.
    above: Option<Option<Known>>,
    clipboard: u32,
    activity: Option<u32>,
    cursor: Option<Point>,
    clip: Option<Rect>,
    queue: Option<Gui>,
}

/// The first window over `target` that a person could see. Hidden helpers,
/// windows outside every display and our own ones do not count.
fn above(win: &dyn Win32, target: Hwnd) -> Option<Option<Hwnd>> {
    let own = std::process::id();
    // A helper can cross the target while we walk. Then start once more.
    'walk: for _ in 0..2 {
        if !win.exists(target) {
            return None;
        }
        let (mut current, mut visited) = (target, vec![target]);
        loop {
            let Some(next) = win.above(current) else {
                return win.exists(current).then_some(None);
            };
            if !win.exists(next) {
                return None;
            }
            if visited.contains(&next) {
                continue 'walk;
            }
            visited.push(next);
            if win.visible(next) && win.on_display(next) && win.owner(next).0 != own {
                return Some(Some(next));
            }
            current = next;
        }
    }
    None
}

impl Sample {
    fn take(win: &dyn Win32, events: &Events, target: Hwnd, request: &Request) -> Self {
        let (front, changes) = events.foreground(win);
        Self {
            at: request.now(),
            changes,
            focuses: events.focuses(),
            above: above(win, target).map(|window| window.map(|window| Known::new(events, window))),
            clipboard: win.clipboard(),
            activity: win.activity(),
            cursor: win.cursor(),
            clip: win.clip(),
            queue: win.gui(0).filter(|gui| front.is_some() && gui.active == front),
            front: front.map(|window| Known::new(events, window)),
        }
    }
}

/// Sticky: what was seen once stays seen, even if it is undone later.
#[derive(Clone, Copy, Default)]
struct Change {
    seen: bool,
    missing: bool,
}

impl Change {
    fn compare<T>(&mut self, start: Option<&T>, end: Option<&T>, same: impl FnOnce(&T, &T) -> bool) {
        match (start, end) {
            (Some(start), Some(end)) => self.seen |= !same(start, end),
            _ => self.missing = true,
        }
    }

    fn text(self) -> &'static str {
        match (self.seen, self.missing) {
            (true, _) => "yes",
            (false, false) => "no",
            (false, true) => "unknown",
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Changes {
    foreground: Change,
    focus: Change,
    capture: Change,
    clip: Change,
    cursor: Change,
    order: Change,
    clipboard: Change,
    activity: Change,
}

/// Start it before anything else, so that nothing goes unseen.
pub(super) struct Impact {
    target: Known,
    start: Sample,
    before: Option<Sample>,
    changes: Changes,
}

impl Impact {
    pub(super) fn start(win: &dyn Win32, events: &Events, target: Hwnd, request: &Request) -> Self {
        let watched = Known::new(events, target);
        Self {
            start: Sample::take(win, events, target, request),
            target: watched,
            before: None,
            changes: Changes::default(),
        }
    }

    fn update(&mut self, win: &dyn Win32, events: &Events, request: &Request) -> Sample {
        let end = Sample::take(win, events, self.target.0, request);
        let (start, changes) = (&self.start, &mut self.changes);
        // Unknown in one sample is unknown for good, except for what only
        // the first and the last sample need. `after` clears those.
        changes
            .foreground
            .compare(start.front.as_ref(), end.front.as_ref(), Known::same);
        changes
            .foreground
            .compare(start.changes.as_ref(), end.changes.as_ref(), u64::eq);
        changes.focus.missing = false;
        changes
            .focus
            .compare(start.focuses.as_ref(), end.focuses.as_ref(), u64::eq);
        let queues = (start.queue.as_ref(), end.queue.as_ref());
        changes.focus.compare(queues.0, queues.1, |a, b| a.focus == b.focus);
        changes
            .capture
            .compare(queues.0, queues.1, |a, b| a.capture == b.capture);
        changes.clip.compare(start.clip.as_ref(), end.clip.as_ref(), Rect::eq);
        changes.cursor.missing = false;
        changes
            .cursor
            .compare(start.cursor.as_ref(), end.cursor.as_ref(), Point::eq);
        changes
            .order
            .compare(start.above.as_ref(), end.above.as_ref(), |a, b| match (a, b) {
                (Some(a), Some(b)) => a.same(b),
                (a, b) => a.is_none() && b.is_none(),
            });
        changes.clipboard.missing = false;
        let number = |sample: &Sample| (sample.clipboard != 0).then_some(sample.clipboard);
        changes
            .clipboard
            .compare(number(start).as_ref(), number(&end).as_ref(), u32::eq);
        changes.activity.missing = false;
        changes
            .activity
            .compare(start.activity.as_ref(), end.activity.as_ref(), u32::eq);
        end
    }

    /// Directly before the first step that can reach the target.
    pub(super) fn before(&mut self, win: &dyn Win32, events: &Events, request: &Request) {
        self.before = Some(self.update(win, events, request));
    }

    /// The `impact` of the reply. Call it after everything was cleaned up.
    pub(super) fn after(mut self, win: &dyn Win32, events: &Events, request: &Request, effects: &[Value]) -> Value {
        let end = self.update(win, events, request);
        let mut changes = self.changes;
        changes.order.missing |= !win.exists(self.target.0) || self.target.1.ended();
        let observation = |stage: &str, sample: &Sample| {
            let foreground = match &sample.front {
                None => "unknown",
                Some(front) if front.0 == self.target.0 => "target",
                Some(_) => "other",
            };
            let time = sample.at.saturating_duration_since(self.start.at).as_millis() as u64;
            json!({"source": "desktop", "stage": stage, "timeMs": time, "foreground": foreground,
                "activations": sample.changes, "focusKnown": sample.queue.is_some(),
                "activityKnown": sample.activity.is_some()})
        };
        let mut observations = vec![observation("start", &self.start)];
        observations.extend(self.before.as_ref().map(|before| observation("before", before)));
        let last = if self.before.is_some() { "after" } else { "finish" };
        observations.push(observation(last, &end));
        json!({
            "coverage": "complete",
            "effects": effects,
            "observations": observations,
            "foregroundChanged": changes.foreground.text(),
            "foregroundRestoration": match changes.foreground.text() {
                "yes" => "retained",
                "no" => "notNeeded",
                _ => "unknown",
            },
            "clipboardRestoration": "notUsed",
            "desktopChanges": {
                "keyboardFocus": changes.focus.text(),
                "cursor": changes.cursor.text(),
                "targetOrder": changes.order.text(),
                "clipboard": changes.clipboard.text(),
                "inputActivity": changes.activity.text(),
                "capture": changes.capture.text(),
                "cursorClip": changes.clip.text(),
                // This part has no call that sends desktop input, and no other
                // operation is open at the same time.
                "globalInput": "no",
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{super::fake::Fake, *};

    const TARGET: Hwnd = Hwnd(1);
    const NEIGHBOUR: Hwnd = Hwnd(2);
    const OTHER: Hwnd = Hwnd(3);
    const HIDDEN: Hwnd = Hwnd(4);
    const OURS: Hwnd = Hwnd(5);
    const OUTSIDE: Hwnd = Hwnd(6);
    const PLACE: [i32; 4] = [100, 100, 300, 200];

    /// From front to back.
    fn stack(windows: &[Hwnd]) -> Fake {
        let fake = Fake::new();
        for window in windows.iter().rev() {
            fake.window(*window, 7, PLACE);
            fake.change(*window, |known| match *window {
                HIDDEN => known.visible = false,
                OURS => known.pid = std::process::id(),
                OUTSIDE => known.rect.right = -10,
                _ => {}
            });
        }
        fake
    }

    /// TargetOrder in IntentTests.cs.
    #[test]
    fn the_window_above_is_the_first_one_a_person_can_see() {
        let cases: [(&[Hwnd], Option<Hwnd>); 6] = [
            (&[OTHER, NEIGHBOUR, TARGET], Some(NEIGHBOUR)),
            (&[NEIGHBOUR, HIDDEN, OURS, TARGET], Some(NEIGHBOUR)),
            (&[NEIGHBOUR, HIDDEN, OURS, OUTSIDE, TARGET], Some(NEIGHBOUR)),
            (&[NEIGHBOUR, OTHER, HIDDEN, TARGET], Some(OTHER)),
            // On top is an answer too, and another one than not knowing.
            (&[HIDDEN, TARGET, OTHER], None),
            (&[TARGET], None),
        ];
        for (windows, wanted) in cases {
            assert_eq!(above(&stack(windows), TARGET), Some(wanted), "{windows:?}");
        }
        assert_eq!(above(&stack(&[NEIGHBOUR]), TARGET), None, "the target ended");
    }

    #[test]
    fn a_window_that_moves_during_the_walk_costs_one_more_walk() {
        let fake = stack(&[OTHER, TARGET, OURS]);
        fake.state().crossing = vec![(TARGET, OURS)];
        assert_eq!(above(&fake, TARGET), Some(Some(OTHER)));
        // Again and again: then nobody knows.
        fake.state().crossing = vec![(TARGET, OURS); 5];
        assert_eq!(above(&fake, TARGET), None);
        assert_eq!(fake.state().crossing.len(), 3, "two walks");
        // A neighbour that ended is not asked a second time.
        let fake = stack(&[OTHER, TARGET]);
        fake.state().crossing = vec![(TARGET, Hwnd(9)); 2];
        assert_eq!(above(&fake, TARGET), None);
        assert_eq!(fake.state().crossing.len(), 1);
    }
}
