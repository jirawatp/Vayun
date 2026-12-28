// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/Directed/DirectedQueueState.cs, Sources/Control/Directed/DirectedQueueTransition.cs, Sources/Control/VirtualInput/QueueModifiers.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! A button message alone does not change what `GetKeyState` says in the
//! target, and some controls ask it while they track the mouse. A thread of
//! ours joins the target's input queue for one press and sets that one bit.
//!
//! It joins only while the target is in the background and idle, never the
//! thread of the window in front, and it never clears a key the person holds
//! there. The thread that sends the messages does not join anything: it
//! would then wait for itself.
use super::{
    events::{Events, Token},
    point::unavailable,
    system::{held, pressed_on, Borrowed, Loan, Win32},
};
use crate::desktop_driver::{
    directory::system::Hwnd,
    request::Request,
    wire::{Code, Failure, Result},
};
use std::{
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};

const fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

const LOST: Failure = unavailable("the button could not be shown to the window as pressed");
const STUCK: Failure = Failure::new(
    Code::ExecutionUnknown,
    "Windows did not confirm that the window's queue was left",
);
const HIGH: u8 = 0x80;

type Table = [u8; 256];

/// The input queue of the thread that calls.
pub(super) trait Queue {
    /// A thread has a queue only after it asked for one.
    fn open(&self);
    fn attach(&self, thread: u32, on: bool) -> bool;
    fn table(&self) -> Option<Table>;
    fn set(&self, table: &Table) -> bool;
    /// Windows brings one entry of the table up to date when it is asked.
    fn down(&self, key: usize) -> bool;
    fn capture(&self) -> Option<Hwnd>;
    fn release_capture(&self) -> bool;
}

/// No Shift, Ctrl, Alt or Windows key, neither side. Caps Lock and the like
/// stay as they are.
fn hide_modifiers(table: &mut Table) {
    for key in [0x10, 0x11, 0x12, 0x5b, 0x5c].into_iter().chain(0xa0..=0xa5) {
        table[key] &= !HIGH;
    }
}

/// With some input methods, joining any two queues can break a keystroke in
/// the window in front. Wait for a gap in the person's typing, but not long.
fn quiet(win: &dyn Win32) {
    const RECENT: u32 = 30;
    let (poll, limit) = (ms(52), ms(76));
    let age = |stamp: u32| win.tick().wrapping_sub(stamp);
    let Some(mut last) = win.activity().filter(|stamp| age(*stamp) < RECENT) else {
        return;
    };
    let (started, mut waited) = (Instant::now(), Duration::ZERO);
    while waited < limit {
        let age = age(last);
        if age >= RECENT {
            return;
        }
        // Several keys can have the same time. Let that tick end first.
        let settle = age > 0 || waited >= poll;
        let pause = Duration::from_micros(if settle { 8500 } else { 1800 });
        win.pause(pause);
        waited = (waited + pause).max(started.elapsed());
        match win.activity() {
            Some(now) if !(settle && now == last) => last = now,
            _ => return,
        }
    }
}

/// The person drags something in the window in front. A pressed button alone
/// does not say which program it belongs to.
fn foreground_capture(win: &dyn Win32, thread: u32) -> bool {
    let Some(front) = win.foreground() else { return false };
    win.owner(front).1 != thread
        && win
            .gui(0)
            .filter(|gui| gui.active == Some(front))
            .and_then(|gui| gui.capture)
            .is_some_and(|capture| win.inside(front, capture))
}

/// The person releases a button in front at the same moment: let them finish
/// first. A long drag of theirs does not hold us up.
pub(super) fn let_go(win: &dyn Win32, loan: &Loan, request: &Request) -> Result<()> {
    let Some(button) = loan.button else { return Ok(()) };
    let time = request.within(ms(80).min(request.remaining() / 4));
    while held(win, button.key()) && foreground_capture(win, loan.thread) && !time.remaining().is_zero() {
        request.wait(ms(1))?;
    }
    Ok(())
}

struct Helper {
    win: Arc<dyn Win32>,
    loan: Loan,
}

impl Helper {
    /// Our window lives, is in the background and does nothing else.
    fn inactive(&self, capture: bool) -> bool {
        let (win, loan) = (&*self.win, &self.loan);
        let Some(front) = win.foreground() else { return false };
        win.exists(loan.window)
            && win.owner(loan.window) == (loan.pid, loan.thread)
            && !matches!(win.owner(front).1, 0)
            && win.owner(front).1 != loan.thread
            && win
                .gui(loan.thread)
                .is_some_and(|gui| gui.active != Some(front) && !gui.busy && (capture || gui.capture.is_none()))
    }

    /// The person's own button belongs to another window. It can show up a
    /// moment before that window takes the mouse.
    fn free(&self) -> bool {
        let Some(button) = self.loan.button else { return true };
        let (win, front) = (&*self.win, self.win.foreground());
        let ours = || !held(win, button.key()) || foreground_capture(win, self.loan.thread);
        for _ in 0..12 {
            if ours() {
                return win.foreground() == front;
            }
            win.pause(ms(1));
        }
        ours() && win.foreground() == front
    }

    fn may_join(&self, capture: bool) -> bool {
        self.inactive(capture) && self.free()
    }

    /// The target is in front now, so its keys are the person's.
    fn theirs(&self) -> bool {
        let front = self.win.foreground();
        front.is_some_and(|front| self.win.owner(front).1 == self.loan.thread)
    }

    fn press(&self, queue: &dyn Queue) -> bool {
        let Some(button) = self.loan.button else { return false };
        let key = button.key();
        // Joining can copy a button the person holds in front.
        if held(&*self.win, key) && !(self.may_join(false) && self.clear(queue, false)) {
            return false;
        }
        let Some(mut table) = queue.table() else { return false };
        // A bit that nobody can explain is not ours to use.
        if self.theirs() || !self.free() || table[key] & HIGH != 0 {
            return false;
        }
        hide_modifiers(&mut table);
        table[key] |= HIGH;
        queue.set(&table)
    }

    fn clear(&self, queue: &dyn Queue, modifiers: bool) -> bool {
        let Some(button) = self.loan.button else { return true };
        let Some(mut table) = queue.table() else { return false };
        let theirs = self.theirs();
        if !(theirs && held(&*self.win, button.key())) {
            table[button.key()] &= !HIGH;
        }
        if modifiers && !theirs && self.inactive(true) {
            hide_modifiers(&mut table);
        }
        queue.set(&table)
    }

    fn neutral(&self, queue: &dyn Queue) {
        if let Some(mut table) = queue.table() {
            hide_modifiers(&mut table);
            if self.inactive(false) {
                queue.set(&table);
            }
        }
    }

    /// A release in the window in front can clear our bit as well.
    fn keep(&self, queue: &dyn Queue) -> Result<()> {
        let Some(button) = self.loan.button else { return Ok(()) };
        let pressed = queue.down(button.key());
        let table = queue.table().ok_or(LOST)?;
        let mut wanted = table;
        hide_modifiers(&mut wanted);
        wanted[button.key()] |= HIGH;
        if pressed && wanted == table {
            return Ok(());
        }
        match self.inactive(true) && queue.set(&wanted) {
            true => Ok(()),
            false => Err(LOST),
        }
    }

    /// Coming to the front can put a real move into the queue, which would
    /// go into our drag. End exactly that capture, and never one the person
    /// is using.
    fn end_exposed(&self, queue: &dyn Queue, token: &Token) -> bool {
        let win = &*self.win;
        let Some(window) = token.window() else { return false };
        let theirs = [1, 2, 4].into_iter().any(|key| win.key_down(key));
        win.foreground() == Some(token.root())
            && !token.replaced_by(window)
            && !theirs
            && queue.capture() == Some(window)
            && !token.ended()
            && queue.release_capture()
            && queue.capture().is_none()
    }
}

/// Joined to the target. Leaves it again on every path.
struct Joined<'a> {
    helper: &'a Helper,
    queue: &'a dyn Queue,
    /// Our bit is set and still wanted.
    bit: bool,
    /// Our bit was set, and nothing confirmed yet that it is cleared.
    owed: bool,
    left: bool,
}

impl Joined<'_> {
    fn release(&mut self) -> bool {
        self.bit = false;
        self.owed = self.owed && !self.helper.clear(self.queue, true);
        !self.owed
    }

    fn leave(&mut self) -> bool {
        if std::mem::replace(&mut self.left, true) {
            return true;
        }
        let released = self.release();
        let (win, loan) = (&*self.helper.win, &self.helper.loan);
        quiet(win);
        // A window that ended took its queue along.
        let left = self.queue.attach(loan.thread, false) || !win.exists(loan.window);
        released && left
    }
}

impl Drop for Joined<'_> {
    fn drop(&mut self) {
        self.leave();
    }
}

enum Order {
    Confirm,
    /// The person let go of a button in front. Nobody waits for an answer.
    Repair,
    Release(Option<Arc<Token>>),
    End,
}

enum Answer {
    /// Whether the queue is joined and the bit is set.
    Ready(bool),
    Confirmed(Result<()>),
    /// The bit is gone, and whether we also ended the capture.
    Released(bool, bool),
    Ended(bool),
}

/// `Err`: not joined. `false` if it was, and nothing confirmed that it left.
fn join<'a>(helper: &'a Helper, queue: &'a dyn Queue, capture: bool) -> std::result::Result<Joined<'a>, bool> {
    queue.open();
    quiet(&*helper.win);
    if !helper.inactive(capture) || !queue.attach(helper.loan.thread, true) {
        return Err(true);
    }
    let mut joined = Joined {
        helper,
        queue,
        bit: false,
        owed: false,
        left: false,
    };
    // Joining takes time. The person may have come here meanwhile.
    match helper.may_join(capture) {
        true => Ok(joined),
        false => Err(joined.leave()),
    }
}

fn work(helper: &Helper, queue: &dyn Queue, orders: &Receiver<Order>, answers: &Sender<Answer>) {
    let mut joined = match join(helper, queue, false) {
        Ok(joined) => joined,
        Err(left) => {
            let _ = answers.send(Answer::Ready(false));
            let _ = answers.send(Answer::Ended(left));
            return;
        }
    };
    let applied = match helper.loan.button {
        Some(_) => {
            joined.bit = helper.press(queue);
            joined.owed = joined.bit;
            joined.bit
        }
        None => {
            helper.neutral(queue);
            true
        }
    };
    let mut alive = applied && answers.send(Answer::Ready(applied)).is_ok();
    if !applied {
        let _ = answers.send(Answer::Ready(false));
    }
    while alive {
        let answer = match orders.recv() {
            Ok(Order::Confirm) => Answer::Confirmed(if joined.bit { helper.keep(queue) } else { Err(LOST) }),
            Ok(Order::Repair) => {
                // Too late is no error. The next step asks again.
                if joined.bit {
                    let _ = helper.keep(queue);
                }
                continue;
            }
            Ok(Order::Release(token)) => {
                let ended = token.is_some_and(|token| helper.end_exposed(queue, &token));
                Answer::Released(joined.release(), ended)
            }
            Ok(Order::End) | Err(_) => break,
        };
        alive = answers.send(answer).is_ok();
    }
    let _ = answers.send(Answer::Ended(joined.leave()));
}

/// The sender's end of the helper thread.
struct Lent {
    orders: Sender<Order>,
    answers: Receiver<Answer>,
    events: Arc<Events>,
    applied: bool,
    released_capture: bool,
    ended: Option<bool>,
}

impl Lent {
    fn wait<T>(&self, limit: Duration, wanted: impl Fn(Answer) -> Option<T>) -> Option<T> {
        let end = Instant::now() + limit;
        loop {
            // An answer to an order we gave up on can still be in the way.
            let answer = self.answers.recv_timeout(end.saturating_duration_since(Instant::now()));
            match answer.ok().map(&wanted)? {
                Some(answer) => return Some(answer),
                None => continue,
            }
        }
    }
}

impl Borrowed for Lent {
    fn applied(&self) -> bool {
        self.applied
    }

    fn confirm(&mut self, request: &Request) -> Result<()> {
        request.check()?;
        self.orders.send(Order::Confirm).map_err(|_| LOST)?;
        self.wait(ms(180).min(request.remaining()), |answer| match answer {
            Answer::Confirmed(result) => Some(result),
            _ => None,
        })
        .unwrap_or(Err(LOST))
    }

    fn release(&mut self, exposed: Option<Arc<Token>>) -> Result<()> {
        self.applied = false;
        if self.ended.is_some() {
            return Ok(());
        }
        self.orders.send(Order::Release(exposed)).map_err(|_| STUCK)?;
        let (released, ended) = self
            .wait(ms(300), |answer| match answer {
                Answer::Released(released, ended) => Some((released, ended)),
                _ => None,
            })
            .ok_or(STUCK)?;
        self.released_capture |= ended;
        match released {
            true => Ok(()),
            false => Err(STUCK),
        }
    }

    fn released_capture(&self) -> bool {
        self.released_capture
    }

    fn end(&mut self) -> bool {
        if let Some(ended) = self.ended {
            return ended;
        }
        self.events.on_release(None);
        let _ = self.orders.send(Order::End);
        let ended = self
            .wait(ms(500), |answer| match answer {
                Answer::Ended(clean) => Some(clean),
                _ => None,
            })
            .unwrap_or(false);
        self.ended = Some(ended);
        self.applied = false;
        ended
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        self.end();
    }
}

type OpenQueue = Box<dyn FnOnce() -> Box<dyn Queue> + Send>;

/// `open` runs on the new thread: its queue is the one that joins.
pub(super) fn borrow(
    win: Arc<dyn Win32>,
    open: OpenQueue,
    loan: Loan,
    events: &Arc<Events>,
    limit: Duration,
) -> Result<Option<Box<dyn Borrowed>>> {
    let helper = Helper { win, loan };
    if !helper.may_join(false) {
        return Ok(None);
    }
    let ((orders, inbox), (outbox, answers)) = (mpsc::channel(), mpsc::channel());
    std::thread::Builder::new()
        .name("driver-queue".into())
        .spawn(move || work(&helper, &*open(), &inbox, &outbox))
        .map_err(|_| LOST)?;
    let mut lent = Lent {
        orders,
        answers,
        events: events.clone(),
        applied: false,
        released_capture: false,
        ended: None,
    };
    let ready = lent.wait(limit, |answer| match answer {
        Answer::Ready(ready) => Some(ready),
        _ => None,
    });
    if ready != Some(true) {
        return match lent.end() {
            true => Ok(None),
            false => Err(STUCK),
        };
    }
    lent.applied = true;
    let wake = lent.orders.clone();
    events.on_release(Some(Box::new(move || drop(wake.send(Order::Repair)))));
    Ok(Some(Box::new(lent)))
}

/// Joins once more, only to take the mouse from one window that ignored a
/// cancel. Does nothing if anything about it has changed.
pub(super) fn uncapture(win: Arc<dyn Win32>, open: OpenQueue, loan: Loan, limit: Duration) -> Result<()> {
    let helper = Helper { win, loan };
    if !helper.inactive(true) {
        return Ok(());
    }
    let (done, wait) = mpsc::channel();
    std::thread::Builder::new()
        .name("driver-queue".into())
        .spawn(move || {
            let queue = open();
            let mut joined = match join(&helper, &*queue, true) {
                Ok(joined) => joined,
                Err(left) => {
                    let _ = done.send(left);
                    return;
                }
            };
            let (win, window) = (&*helper.win, helper.loan.window);
            let theirs = win.root(window).is_none_or(|root| pressed_on(win, root));
            if !theirs && queue.capture() == Some(window) {
                queue.release_capture();
            }
            let _ = done.send(joined.leave());
        })
        .map_err(|_| STUCK)?;
    match wait.recv_timeout(limit) {
        Ok(true) => Ok(()),
        _ => Err(STUCK),
    }
}

#[cfg(test)]
mod tests {
    use super::{super::fake::Fake, super::system::Button, *};
    use std::sync::Mutex;

    const APP: Hwnd = Hwnd(1);
    const FRONT: Hwnd = Hwnd(9);

    /// The queue of the helper, linked with the target's while joined.
    struct Linked {
        table: Mutex<Table>,
        capture: Mutex<Option<Hwnd>>,
        log: Mutex<Vec<String>>,
        /// What the person's keyboard looks like when it is copied in.
        copied: Table,
        /// Runs when the queue is joined.
        joined: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        refuses: bool,
        /// Windows does not confirm that the queue was left.
        stays: bool,
        /// So many changes of the table fail, after the first one.
        stuck: Mutex<u32>,
    }

    impl Linked {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                table: Mutex::new([0; 256]),
                capture: Mutex::default(),
                log: Mutex::default(),
                copied: [0; 256],
                joined: Mutex::default(),
                refuses: false,
                stays: false,
                stuck: Mutex::default(),
            })
        }

        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }

        fn bit(&self, key: usize) -> bool {
            self.table.lock().unwrap()[key] & HIGH != 0
        }
    }

    struct Hand(Arc<Linked>);

    impl Queue for Hand {
        fn open(&self) {}
        fn attach(&self, _: u32, on: bool) -> bool {
            self.0
                .log
                .lock()
                .unwrap()
                .push(if on { "join" } else { "leave" }.into());
            if on {
                *self.0.table.lock().unwrap() = self.0.copied;
                if let Some(run) = self.0.joined.lock().unwrap().take() {
                    run();
                }
            }
            if on {
                !self.0.refuses
            } else {
                !self.0.stays
            }
        }
        fn table(&self) -> Option<Table> {
            Some(*self.0.table.lock().unwrap())
        }
        fn set(&self, table: &Table) -> bool {
            let mut stuck = self.0.stuck.lock().unwrap();
            if self.0.bit(1) && *stuck > 0 {
                *stuck -= 1;
                return false;
            }
            *self.0.table.lock().unwrap() = *table;
            true
        }
        fn down(&self, key: usize) -> bool {
            self.0.bit(key)
        }
        fn capture(&self) -> Option<Hwnd> {
            *self.0.capture.lock().unwrap()
        }
        fn release_capture(&self) -> bool {
            self.0.log.lock().unwrap().push("let go".into());
            *self.0.capture.lock().unwrap() = None;
            true
        }
    }

    fn desk() -> Fake {
        let fake = Fake::new();
        fake.window(APP, 4, [0, 0, 100, 100]);
        fake.window(FRONT, 5, [0, 0, 500, 500]);
        fake.state().front = Some(FRONT);
        fake
    }

    fn loan(button: Option<Button>) -> Loan {
        Loan {
            window: APP,
            pid: 4,
            thread: 40,
            button,
        }
    }

    fn take(fake: &Fake, queue: &Arc<Linked>, button: Option<Button>) -> Result<Option<Box<dyn Borrowed>>> {
        let hand = Hand(queue.clone());
        let open: OpenQueue = Box::new(move || Box::new(hand));
        borrow(Arc::new(fake.clone()), open, loan(button), fake.events(), ms(2000))
    }

    #[test]
    fn a_press_is_visible_until_its_release_and_without_the_persons_keys() {
        let fake = desk();
        let mut queue = Linked::new();
        let copied = &mut Arc::get_mut(&mut queue).unwrap().copied;
        copied[0x11] = HIGH;
        copied[0xa2] = HIGH;
        copied[0x14] = 1;
        let mut lent = take(&fake, &queue, Some(Button::Right)).unwrap().unwrap();
        assert!(lent.applied() && queue.bit(2) && !queue.bit(1));
        assert!(!queue.bit(0x11) && !queue.bit(0xa2));
        assert_eq!(queue.table.lock().unwrap()[0x14], 1, "Caps Lock stays");
        lent.release(None).unwrap();
        assert!(!queue.bit(2) && !lent.applied());
        assert_eq!(queue.log(), ["join"], "it leaves only after the UP");
        assert!(lent.end() && lent.end());
        drop(lent);
        assert_eq!(queue.log(), ["join", "leave"]);
    }

    #[test]
    fn a_lost_bit_comes_back_only_while_the_window_stays_behind() {
        let fake = desk();
        let queue = Linked::new();
        let mut lent = take(&fake, &queue, Some(Button::Left)).unwrap().unwrap();
        let (request, _) = fake.clock.request(ms(1000));
        queue.table.lock().unwrap()[1] = 0;
        queue.table.lock().unwrap()[0x10] = HIGH;
        lent.confirm(&request).unwrap();
        assert!(queue.bit(1) && !queue.bit(0x10));
        queue.table.lock().unwrap()[1] = 0;
        fake.state().front = Some(APP);
        assert_eq!(lent.confirm(&request).unwrap_err().code, Code::InputUnavailable);
        assert!(!queue.bit(1));
        // Now the button in this queue is the person's.
        fake.state().keys.insert(1);
        queue.table.lock().unwrap()[1] = HIGH;
        lent.release(None).unwrap();
        assert!(queue.bit(1));
        assert!(lent.end());
    }

    #[test]
    fn a_queue_in_use_is_not_joined() {
        type Change = fn(&Fake);
        let cases: [(&str, Change); 7] = [
            ("in front", |fake| fake.state().front = Some(APP)),
            ("nothing in front", |fake| fake.state().front = None),
            ("another thread", |fake| fake.change(APP, |window| window.thread = 41)),
            ("dragging", |fake| fake.gui(40, |gui| gui.capture = Some(APP))),
            ("a menu", |fake| fake.gui(40, |gui| gui.busy = true)),
            ("active in front", |fake| fake.gui(40, |gui| gui.active = Some(FRONT))),
            ("the person clicks somewhere", |fake| {
                fake.state().keys.insert(1);
            }),
        ];
        for (name, change) in cases {
            let (fake, queue) = (desk(), Linked::new());
            change(&fake);
            assert!(take(&fake, &queue, Some(Button::Left)).unwrap().is_none(), "{name}");
            assert!(queue.log().is_empty(), "{name}");
        }
        // Their button is no reason if it belongs to a drag in front.
        let mut queue = Linked::new();
        Arc::get_mut(&mut queue).unwrap().copied[1] = HIGH;
        let fake = desk();
        fake.state().keys.insert(1);
        fake.gui(0, |gui| (gui.active, gui.capture) = (Some(FRONT), Some(FRONT)));
        assert!(take(&fake, &queue, Some(Button::Left)).unwrap().is_some());
    }

    #[test]
    fn a_window_that_comes_to_the_front_while_joining_is_left_at_once() {
        let (fake, queue) = (desk(), Linked::new());
        let other = fake.clone();
        *queue.joined.lock().unwrap() = Some(Box::new(move || other.state().front = Some(APP)));
        assert!(take(&fake, &queue, Some(Button::Left)).unwrap().is_none());
        assert!(!queue.bit(1));
        assert_eq!(queue.log(), ["join", "leave"]);
        let mut refusing = Linked::new();
        Arc::get_mut(&mut refusing).unwrap().refuses = true;
        assert!(take(&desk(), &refusing, None).unwrap().is_none());
        assert_eq!(refusing.log(), ["join"]);
    }

    #[test]
    fn a_queue_that_was_not_left_is_never_called_left() {
        // Joined, but then the window is in front: nothing was lent.
        for button in [Some(Button::Left), None] {
            let (fake, mut queue) = (desk(), Linked::new());
            Arc::get_mut(&mut queue).unwrap().stays = true;
            let other = fake.clone();
            *queue.joined.lock().unwrap() = Some(Box::new(move || other.state().front = Some(APP)));
            let failure = take(&fake, &queue, button).err().unwrap();
            assert_eq!(failure.code, Code::ExecutionUnknown);
            assert_eq!(queue.log(), ["join", "leave"]);
        }
        // The same for the thread that takes a capture away.
        let (fake, mut queue) = (desk(), Linked::new());
        Arc::get_mut(&mut queue).unwrap().stays = true;
        let other = fake.clone();
        *queue.joined.lock().unwrap() = Some(Box::new(move || other.state().front = Some(APP)));
        let hand = Hand(queue.clone());
        let open: OpenQueue = Box::new(move || Box::new(hand));
        let failure = uncapture(Arc::new(fake), open, loan(None), ms(2000)).unwrap_err();
        assert_eq!(failure.code, Code::ExecutionUnknown);
    }

    #[test]
    fn a_bit_that_could_not_be_cleared_is_tried_again_and_not_forgotten() {
        for (failures, first, second, end) in [(1, false, true, true), (9, false, false, false)] {
            let (fake, queue) = (desk(), Linked::new());
            let mut lent = take(&fake, &queue, Some(Button::Left)).unwrap().unwrap();
            *queue.stuck.lock().unwrap() = failures;
            assert_eq!(lent.release(None).is_ok(), first);
            assert!(queue.bit(1));
            // It is given back, so nothing may show it again.
            let (request, _) = fake.clock.request(ms(1000));
            assert!(lent.confirm(&request).is_err());
            assert_eq!(lent.release(None).is_ok(), second);
            assert_eq!(lent.end(), end);
            assert_eq!(queue.bit(1), !end);
        }
    }

    #[test]
    fn an_unexplained_bit_is_not_used() {
        let mut queue = Linked::new();
        Arc::get_mut(&mut queue).unwrap().copied[1] = HIGH;
        assert!(take(&desk(), &queue, Some(Button::Left)).unwrap().is_none());
        assert!(queue.bit(1), "it belongs to somebody else");
        assert_eq!(queue.log(), ["join", "leave"]);
    }

    #[test]
    fn dropping_the_loan_gives_everything_back() {
        let (fake, queue) = (desk(), Linked::new());
        let lent = take(&fake, &queue, Some(Button::Left)).unwrap().unwrap();
        assert!(queue.bit(1));
        drop(lent);
        assert!(!queue.bit(1));
        assert_eq!(queue.log(), ["join", "leave"]);
    }

    #[test]
    fn only_our_own_capture_is_ended_when_the_window_comes_to_the_front() {
        for (theirs, replaced) in [(false, false), (true, false), (false, true)] {
            let (fake, queue) = (desk(), Linked::new());
            let mut lent = take(&fake, &queue, Some(Button::Left)).unwrap().unwrap();
            let token = fake.events().follow(&fake, APP, APP);
            *queue.capture.lock().unwrap() = Some(APP);
            fake.state().front = Some(APP);
            if theirs {
                fake.state().keys.insert(2);
            }
            if replaced {
                fake.events().handle(&fake, super::super::events::CAPTURE_END, APP, 40);
            }
            lent.release(Some(token)).unwrap();
            assert_eq!(lent.released_capture(), !theirs && !replaced);
            assert_eq!(queue.capture.lock().unwrap().is_none(), !theirs && !replaced);
        }
    }

    #[test]
    fn a_stubborn_capture_is_taken_only_from_that_window() {
        let run = |fake: &Fake, queue: &Arc<Linked>| {
            let hand = Hand(queue.clone());
            let open: OpenQueue = Box::new(move || Box::new(hand));
            uncapture(Arc::new(fake.clone()), open, loan(None), ms(2000))
        };
        let (fake, queue) = (desk(), Linked::new());
        fake.gui(40, |gui| gui.capture = Some(APP));
        *queue.capture.lock().unwrap() = Some(APP);
        run(&fake, &queue).unwrap();
        assert_eq!(queue.log(), ["join", "let go", "leave"]);
        *queue.capture.lock().unwrap() = Some(FRONT);
        run(&fake, &queue).unwrap();
        assert_eq!(*queue.capture.lock().unwrap(), Some(FRONT));
        fake.state().front = Some(APP);
        *queue.capture.lock().unwrap() = Some(APP);
        run(&fake, &queue).unwrap();
        assert_eq!(*queue.capture.lock().unwrap(), Some(APP));
    }

    /// The cases of the driver's queue transition: never longer than 76 ms.
    #[test]
    fn typing_delays_joining_a_little_and_never_for_long() {
        let fake = desk();
        fake.state().activity = Some(1000);
        fake.state().tick = 1000 + 30;
        quiet(&fake);
        assert!(fake.state().pauses.is_empty(), "nothing was typed just now");
        fake.state().tick = 1000 + 10;
        quiet(&fake);
        assert_eq!(fake.state().pauses.len(), 1, "one quiet gap is enough");
        // Somebody types without a break.
        fake.state().pauses.clear();
        fake.state().typing = true;
        quiet(&fake);
        let waited: Duration = fake.state().pauses.iter().sum();
        assert!(waited >= ms(70) && waited < ms(86), "{waited:?}");
    }

    #[test]
    fn a_short_overlap_with_the_persons_drag_is_waited_for() {
        let fake = desk();
        let (request, _) = fake.clock.request(ms(1000));
        let plan = loan(Some(Button::Left));
        let_go(&fake, &plan, &request).unwrap();
        assert!(fake.clock.waits().is_empty());
        fake.state().keys.insert(1);
        fake.gui(0, |gui| (gui.active, gui.capture) = (Some(FRONT), Some(FRONT)));
        let_go(&fake, &plan, &request).unwrap();
        let waited: Duration = fake.clock.waits().iter().sum();
        assert_eq!(waited, ms(80));
    }
}
