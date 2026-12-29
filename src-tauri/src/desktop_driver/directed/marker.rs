// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/Directed/DirectedMessagePoint.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! A sent message does not change where the receiving thread thinks the mouse
//! is (`GetMessagePos`). A move posted to the thread itself does, and it
//! cannot press or move anything because it names no window.
use super::{
    point::{pack, Recipient},
    system::{message, Point, Win32, WM_MOUSEMOVE, WM_NULL},
};
use crate::desktop_driver::{directory::system::Hwnd, request::Request, wire::Result};
use std::time::Duration;

pub(super) const LIMIT: Duration = Duration::from_millis(95);
const TURN: Duration = Duration::from_millis(32);
/// A coarse scheduler tick and two further calls.
const RESERVE: Duration = Duration::from_millis(18);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Marked {
    /// Nothing reached the target.
    Skipped,
    /// The target ran some of its own code meanwhile.
    Waited,
    Posted,
}

pub(super) struct Marker {
    pub(super) point: Point,
    pub(super) buttons: usize,
    /// The first press on a window with other units than ours.
    pub(super) press: bool,
}

/// Lets the target handle what it already has. `false`: it did not in time.
pub(super) fn turn(win: &dyn Win32, window: Hwnd, limit: Duration) -> bool {
    !limit.is_zero() && win.send(window, message(WM_NULL, 0, 0), limit).is_some()
}

fn background(win: &dyn Win32, root: Hwnd, thread: u32) -> bool {
    win.foreground()
        .is_some_and(|front| front != root && win.owner(front).1 != thread)
}

/// `ready` runs directly before the marker, after the target ran its own
/// code. Its error stops the whole event, not only the marker.
pub(super) fn place(
    win: &dyn Win32,
    root: Hwnd,
    to: &Recipient,
    marker: &Marker,
    request: &Request,
    ready: impl FnOnce() -> Result<()>,
) -> Result<Marked> {
    let time = request.within(LIMIT);
    if !background(win, root, to.thread) {
        return Ok(Marked::Skipped);
    }
    let Some((point, scaled)) = win.logical(root, to.hwnd, marker.point) else {
        return Ok(Marked::Skipped);
    };
    let Ok(point) = pack(point) else {
        return Ok(Marked::Skipped);
    };
    request.sending()?;
    // An overdue timer that is handled after the marker would replace it, so
    // give the target time to catch up first.
    if turn(win, to.hwnd, TURN.min(time.remaining())) {
        if marker.press && scaled && time.remaining() > RESERVE {
            request.wait(Duration::from_millis(1))?;
        } else {
            std::thread::yield_now();
        }
        to.check(win)?;
        turn(win, to.hwnd, TURN.min(time.remaining()));
    }
    ready()?;
    to.check(win)?;
    if time.remaining().is_zero()
        || !background(win, root, to.thread)
        || !win.post_thread(to.thread, message(WM_MOUSEMOVE, marker.buttons, point))
    {
        return Ok(Marked::Waited);
    }
    turn(win, to.hwnd, TURN.min(time.remaining()));
    Ok(Marked::Posted)
}

#[cfg(test)]
mod tests {
    use super::{super::fake::Fake, *};
    use crate::desktop_driver::directory::{
        binding::{Binding, Target},
        system::fake::Fake as Directory,
        whole::Whole,
        Windows,
    };
    use serde_json::json;
    use std::sync::Arc;

    const APP: Hwnd = Hwnd(40);

    fn window(directory: &Directory, request: &Request) -> Whole {
        let mut windows = Windows::new("s".into(), Arc::new(directory.clone()), directory.registry.clone());
        let row = windows.catalogue("notes", request).unwrap()["windows"][0]["window"].clone();
        let target = json!({"session": "s", "instance": row["instance"], "rootWindow": row["window"],
            "surface": row["surface"], "node": null, "capture": null});
        let binding: Binding = match Target::parse(&target, "s") {
            Ok(Target::Window(binding)) => binding,
            _ => panic!("a bound window"),
        };
        windows.whole(windows.resolve(&binding).unwrap()).unwrap()
    }

    #[test]
    fn the_position_is_posted_only_in_the_background_and_in_time() {
        let run = |change: fn(&Fake), press: bool| {
            let directory = Directory::new();
            directory.process(7, "notes");
            directory.window(APP.0, 7, "Draft");
            let clock = crate::desktop_driver::request::fake::Manual::new();
            let fake = Fake::with(directory.registry.clone(), clock.clone());
            fake.window(APP, 7, [100, 100, 800, 600]);
            fake.window(Hwnd(90), 9, [0, 0, 1920, 1080]);
            fake.state().front = Some(Hwnd(90));
            let request = clock.request(Duration::from_secs(2)).0;
            let root = window(&directory, &request);
            let to = Recipient::bind(&fake, &directory.registry, &root, APP).unwrap();
            change(&fake);
            let marker = Marker {
                point: [-5, 7],
                buttons: 1,
                press,
            };
            let marked = place(&fake, APP, &to, &marker, &request, || Ok(())).unwrap();
            (marked, fake.log(), clock.waits().len())
        };
        let posted = vec!["mark move 70 1 -5,7".to_owned()];
        assert_eq!(run(|_| {}, false), (Marked::Posted, posted.clone(), 0));
        // Another scale: one more moment before the first press.
        assert_eq!(
            run(|fake| fake.state().scaled = true, true),
            (Marked::Posted, posted, 1)
        );
        let front: fn(&Fake) = |fake| fake.state().front = Some(APP);
        assert_eq!(run(front, false), (Marked::Skipped, vec![], 0));
        // It came to the front, or time ran out, while the target caught up.
        let late: fn(&Fake) = |fake| {
            fake.app(|fake, _| {
                fake.clock.advance(LIMIT);
                Some(0)
            });
        };
        assert_eq!(run(late, false), (Marked::Waited, vec![], 0));
        let moved: fn(&Fake) = |fake| {
            fake.app(|fake, _| {
                fake.state().front = Some(APP);
                Some(0)
            });
        };
        assert_eq!(run(moved, false), (Marked::Waited, vec![], 0));
        // The thread does not take it.
        let full: fn(&Fake) = |fake| fake.app(|_, call| (call.how != "mark").then_some(0));
        assert_eq!(run(full, false).0, Marked::Waited);
    }
}
