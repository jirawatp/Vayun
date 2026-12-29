// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/Directed/DirectedPair.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! One press and its release, with moves between them for a drag. Every
//! message is sent once: no answer means "unknown", never "try again".
//! If anything goes wrong while the button is down, the window is told to
//! drop what it is doing. It never gets a release, because a release at the
//! wrong moment is a click or a drop.
use super::{
    events::{Events, Owner, Token},
    marker::{self, turn, Marked, Marker},
    point::{self, pack, to_client, unavailable, Recipient, ENDED},
    queue::let_go,
    system::{
        message, modifiers, pressed_on, Borrowed, Button, Gui, Helpers, Loan, Message, Point, Shield, Win32, EM_GETSEL,
        WM_CANCELMODE, WM_GETOBJECT, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_MOUSEMOVE, WM_NULL,
    },
};
use crate::accessibility::{Call, Door};
use crate::desktop_driver::{
    directory::{system::Hwnd, whole::Whole},
    request::{LastInput, Request},
    screen::{require_awake, require_interactive, Desktop, Rect},
    wire::{Code, Failure, Result},
};
use std::{rc::Rc, sync::Arc, time::Duration};

const fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

const BUTTON: Duration = ms(500);
const MOVE: Duration = ms(100);
/// What is left for the queue of the target to take a posted button.
const QUEUE: Duration = ms(240);
/// How long to look for the capture of a posted button.
const LOOK: Duration = ms(40);
const ESCAPE: usize = 0x1b;

/// Everything one gesture works with.
#[derive(Clone)]
pub(super) struct World {
    pub(super) win: Arc<dyn Win32>,
    pub(super) helpers: Arc<dyn Helpers>,
    pub(super) events: Arc<Events>,
    pub(super) desktop: Rc<dyn Desktop>,
    pub(super) last_input: LastInput,
    pub(super) door: Door,
}

/// What reached the target, for the reply.
#[derive(Default, Clone, Copy)]
pub(super) struct Sent {
    /// Requested events that Windows accepted.
    pub(super) accepted: u32,
    /// One more was handed over and nobody knows what became of it.
    pub(super) uncertain: bool,
    pub(super) queued: bool,
    pub(super) marked: bool,
    pub(super) shielded: bool,
    /// A thread of ours may still share the window's queue after a wheel.
    pub(super) joined: bool,
}

pub(super) const TAKEN_OVER: Failure = unavailable("the person started to use this window");
const NOT_ANSWERED: Failure = Failure::new(
    Code::ExecutionUnknown,
    "the window did not confirm the input in time; it is not repeated",
);
const REPLACED: Failure = unavailable("another action took the mouse in this window");

/// Everything that must still be true directly before a message.
pub(super) fn guard(world: &World, root: &Whole, to: &Recipient, owner: &Owner, request: &Request) -> Result<()> {
    request.check()?;
    root.validate()?;
    to.check(&*world.win)?;
    if owner.lost(&*world.win) {
        return Err(TAKEN_OVER);
    }
    require_awake(&*world.desktop)?;
    require_interactive(&*world.desktop, request)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Down,
    Move,
    Up,
}

pub(super) struct Press {
    pub(super) button: Button,
    /// The whole gesture has only this one press.
    pub(super) only: bool,
    /// The second press of a double click.
    pub(super) again: bool,
    pub(super) dragging: bool,
    pub(super) at: Point,
    /// Where the window was when `at` was worked out.
    pub(super) frame: Rect,
}

pub(super) struct Pair<'a> {
    world: &'a World,
    root: &'a Whole,
    source: Recipient,
    owner: &'a Owner,
    sent: &'a mut Sent,
    press: Press,
    /// Posted instead of sent. Decided once, never changed in between.
    queued: bool,
    loan: Option<Box<dyn Borrowed>>,
    shield: Option<Box<dyn Shield>>,
    token: Option<Arc<Token>>,
    capture: Option<Recipient>,
    sampled: bool,
    captured_once: bool,
    pressed: bool,
    closed: bool,
    moved: bool,
    /// A DOWN or MOVE that nobody answered.
    unanswered: bool,
    /// A posted DOWN whose capture nobody saw. It may still wait in the queue,
    /// and what we send, also the request to drop it, can be handled before.
    unseen: bool,
    /// Still waits for the capture of such a DOWN. No step may use it, only
    /// the cleaning up: a capture that comes that late ends the gesture.
    late: Option<Arc<Token>>,
    /// An UP that nobody answered.
    releasing: bool,
    /// The target came to the front while it held our capture.
    exposed: bool,
    /// Whether our capture is gone cannot be told. Then nothing more is sent.
    unknown: bool,
    done: bool,
}

impl<'a> Pair<'a> {
    pub(super) fn new(
        world: &'a World,
        root: &'a Whole,
        source: Recipient,
        owner: &'a Owner,
        sent: &'a mut Sent,
        press: Press,
        request: &Request,
    ) -> Result<Self> {
        let win = &*world.win;
        let whole = source.hwnd == root.hwnd() && !win.has_child(root.hwnd());
        let queued = whole
            && press.button == Button::Left
            // A second press that is sent could overtake a first one that
            // still waits in the queue.
            && press.only
            && win.foreground().is_some_and(|front| front != root.hwnd());
        let token = Some(world.events.await_capture(win, root.hwnd(), source.thread));
        let mut pair = Self {
            world,
            root,
            source,
            owner,
            sent,
            press,
            queued,
            loan: None,
            shield: None,
            token,
            capture: None,
            sampled: false,
            captured_once: false,
            pressed: false,
            closed: false,
            moved: false,
            unanswered: false,
            unseen: false,
            late: None,
            releasing: false,
            exposed: false,
            unknown: false,
            done: false,
        };
        pair.sent.queued = queued;
        pair.validate(request)?;
        pair.first_hit()?;
        Ok(pair)
    }

    fn win(&self) -> &'a dyn Win32 {
        &*self.world.win
    }

    fn front(&self) -> bool {
        self.win().foreground() == Some(self.root.hwnd())
    }

    fn gui(&self) -> Option<Gui> {
        self.win().gui(self.source.thread)
    }

    /// The target came to the front with our capture still alive, and the
    /// cursor is on it. The next real move would go into our drag.
    fn is_exposed(&mut self) -> bool {
        if self.exposed || !self.press.dragging || !self.pressed || self.closed || !self.front() {
            return self.exposed;
        }
        let (Some(capture), Some(token), Some(gui)) = (&self.capture, &self.token, self.gui()) else {
            return false;
        };
        self.exposed = !token.ended()
            && gui.capture == Some(capture.hwnd)
            && gui.active == Some(self.root.hwnd())
            && !token.replaced_by(capture.hwnd)
            && matches!((self.win().cursor(), self.win().rect(self.root.hwnd())),
                (Some(cursor), Some(rect)) if rect.contains(cursor));
        self.exposed
    }

    fn taken_over(&mut self) -> bool {
        self.is_exposed() || self.shield.as_ref().is_some_and(|shield| shield.touched()) || self.owner.lost(self.win())
    }

    fn free(&mut self) -> Result<()> {
        if self.taken_over() {
            return Err(TAKEN_OVER);
        }
        match self.shield.as_ref().is_some_and(|shield| shield.lost()) {
            true => Err(unavailable("the sign over the dragged window disappeared")),
            false => Ok(()),
        }
    }

    fn validate(&mut self, request: &Request) -> Result<()> {
        guard(self.world, self.root, &self.source, self.owner, request)?;
        self.free()
    }

    /// The press still goes to the same control, and nobody else uses the
    /// mouse on that thread. Follows a window that was moved.
    fn first_hit(&mut self) -> Result<()> {
        let win = self.win();
        let now = win.rect(self.root.hwnd()).ok_or(ENDED)?;
        self.press.at = point::follow(self.press.at, self.press.frame, now)?;
        self.press.frame = now;
        if self.hit(self.press.at)? != self.source {
            return Err(unavailable("the point now belongs to another control"));
        }
        self.idle()
    }

    fn hit(&self, at: Point) -> Result<Recipient> {
        point::recipient(self.win(), self.world.events.registry(), self.root, at)
    }

    fn idle(&self) -> Result<()> {
        match self.gui() {
            Some(gui) if gui.capture.is_none() && !gui.busy => Ok(()),
            Some(_) => Err(unavailable("the window is busy with another mouse action or a menu")),
            None => Err(unavailable("the window's input queue could not be read")),
        }
    }

    fn replaced(&self, capture: Option<Hwnd>) -> bool {
        let (Some(current), true) = (capture, self.sampled) else {
            return false;
        };
        self.token.as_ref().is_none_or(|token| token.replaced_by(current))
    }

    /// Nobody else took the mouse since the last step.
    fn continued(&self) -> Result<()> {
        let Some(gui) = self.gui() else { return Ok(()) };
        let ours = self.capture.as_ref().map(|capture| capture.hwnd);
        if gui.capture.is_some() && gui.capture != ours || self.replaced(gui.capture) {
            return Err(REPLACED);
        }
        Ok(())
    }

    fn captured(&mut self, window: Option<Hwnd>) -> Result<Option<Recipient>> {
        let Some(window) = window else {
            self.capture = None;
            return Ok(None);
        };
        if self.capture.as_ref().is_none_or(|capture| capture.hwnd != window) {
            self.capture = Some(match window == self.source.hwnd {
                true => self.source.clone(),
                false => Recipient::bind(self.win(), self.world.events.registry(), self.root, window)?,
            });
        }
        if let Some(capture) = &self.capture {
            if capture.thread != self.source.thread {
                return Err(ENDED);
            }
            capture.check(self.win())?;
        }
        Ok(self.capture.clone())
    }

    /// Who gets the next MOVE or UP: whoever holds the mouse.
    fn resolve(&mut self, at: Point) -> Result<Recipient> {
        let Some(gui) = self.gui() else {
            if self.capture.is_some() && self.token.as_ref().is_some_and(|token| token.ended()) {
                return Err(REPLACED);
            }
            let kept = self.capture.as_ref().unwrap_or(&self.source).clone();
            kept.check(self.win())?;
            return Ok(kept);
        };
        if self.replaced(gui.capture) {
            return Err(REPLACED);
        }
        if let Some(capture) = self.captured(gui.capture)? {
            return Ok(capture);
        }
        // Without a capture a drag stays with the control it began on.
        if self.press.dragging && !self.captured_once {
            return Ok(self.source.clone());
        }
        let hit = self.hit(at)?;
        if hit.thread != self.source.thread || !self.press.dragging && hit != self.source {
            return Err(unavailable("the control changed while the button was down"));
        }
        Ok(hit)
    }

    /// Remembers who holds the mouse as the result of the last step. Later
    /// steps cannot claim a capture that began between them.
    fn remember(&mut self, request: &Request) -> Result<()> {
        let Some(gui) = self.gui() else { return Ok(()) };
        self.sampled = true;
        let Some(window) = gui.capture else {
            self.late = self.token.take().filter(|_| self.unseen);
            self.captured(None)?;
            return Ok(());
        };
        self.unseen = false;
        let win = self.win();
        win.drain(ms(20).min(request.remaining()));
        if self.token.is_some() && self.taken_over() {
            self.unknown |= self.replaced(Some(window));
        } else {
            self.token = Some(self.world.events.follow(win, window, self.root.hwnd()));
        }
        self.captured_once = true;
        self.captured(Some(window)).map(drop)
    }

    /// Text that is already selected in an edit control: with the button bit
    /// set, the control would wait inside DOWN for a real drag to begin.
    fn owns_press(&self, request: &Request) -> bool {
        let win = self.win();
        let (window, time) = (self.source.hwnd, request.within(ms(125)));
        let ask = |id, lparam, limit: u64| win.send(window, message(id, 0, lparam), ms(limit).min(time.remaining()));
        let base = win.base_class(window).unwrap_or_default().to_ascii_lowercase();
        let known = ["edit", "richedit20w", "richedit50w", "richeditd2dpt", "richeditd2d"].contains(&base.as_str());
        // The control itself says which system class it behaves like.
        let object = |_| matches!(ask(WM_GETOBJECT, -12, 80), Some(65_540 | 65_566));
        let edit = known || win.unicode(window) && self.world.door.pass(Call::Object).is_some_and(object);
        if !edit {
            return false;
        }
        match ask(EM_GETSEL, 0, 100) {
            // All ones: the positions do not fit into the answer.
            Some(selection) if selection as u32 != u32::MAX => selection & 0xffff != (selection >> 16) & 0xffff,
            _ => true,
        }
    }

    /// Lets the target see the button as pressed when it asks for the key
    /// state. Only an improvement: the messages work without it.
    fn borrow(&mut self, request: &Request) -> Result<()> {
        let win = self.win();
        request.sending()?;
        let neutral = self.press.button == Button::Left && self.owns_press(request);
        if neutral && !modifiers(win) {
            return Ok(());
        }
        let loan = Loan {
            window: self.source.hwnd,
            pid: self.source.pid,
            thread: self.source.thread,
            button: (!neutral).then_some(self.press.button),
        };
        let limit = ms(300).min(request.remaining());
        match self.world.helpers.borrow(loan.clone(), &self.world.events, limit) {
            Ok(lent) => self.loan = lent,
            Err(failure) if failure.code == Code::InputUnavailable => {}
            Err(failure) => {
                // Our helper may still share the window's queue.
                self.unknown = true;
                return Err(failure);
            }
        }
        if self.loan.as_ref().is_some_and(|loan| loan.applied()) {
            let_go(win, &loan, request)?;
        }
        self.free()
    }

    /// Only a drag. The shield is shown before the button goes down: later
    /// it would be too late for a person who clicks at that moment.
    pub(super) fn cover(&mut self, request: &Request) -> Result<()> {
        request.sending()?;
        let limit = ms(600).min(request.remaining().saturating_sub(ms(120)));
        let mut stop = || guard(self.world, self.root, &self.source, self.owner, request);
        self.shield = Some(self.world.helpers.shield(self.root.window(), limit, &mut stop)?);
        self.sent.shielded = true;
        self.validate(request)?;
        self.first_hit()
    }

    pub(super) fn down(&mut self, request: &Request) -> Result<()> {
        self.first_hit()?;
        self.borrow(request)?;
        self.validate(request)?;
        self.first_hit()?;
        self.step(Step::Down, self.source.clone(), self.press.at, BUTTON, request)
    }

    pub(super) fn drag(&mut self, to: Point, request: &Request) -> Result<()> {
        self.validate(request)?;
        let recipient = self.resolve(to)?;
        self.step(Step::Move, recipient, to, MOVE, request)
    }

    pub(super) fn up(&mut self, at: Point, request: &Request) -> Result<()> {
        self.validate(request)?;
        // The click must be able to run without our bit in its key table.
        if let Some(loan) = &mut self.loan {
            loan.release(None)?;
        }
        self.free()?;
        self.validate(request)?;
        let recipient = self.resolve(at)?;
        self.step(Step::Up, recipient, at, BUTTON, request)
    }

    /// Where the press will go, and where the window is meanwhile.
    pub(super) fn start(&self) -> (Point, Rect) {
        (self.press.at, self.press.frame)
    }

    pub(super) fn window(&self) -> Result<Rect> {
        self.win().rect(self.root.hwnd()).ok_or(ENDED)
    }

    fn step(&mut self, step: Step, to: Recipient, mut at: Point, limit: Duration, request: &Request) -> Result<()> {
        self.free()?;
        let win = self.win();
        // The limit is for the one message, not for everything before it:
        // the marker alone can take most of a MOVE's time.
        let left = || limit.min(request.remaining());
        let edge = self.queued && step != Step::Move;
        let buttons = if step == Step::Up { 0 } else { self.press.button.key() };
        let marked = if edge && (step == Step::Down || !self.moved) {
            // Taking the posted button from the queue sets the position.
            request.sending()?;
            match turn(win, to.hwnd, ms(35).min(left())) {
                true => Marked::Waited,
                false => Marked::Skipped,
            }
        } else {
            let marker = Marker {
                point: at,
                buttons: if step == Step::Move { buttons } else { 0 },
                press: step == Step::Down,
            };
            marker::place(win, self.root.hwnd(), &to, &marker, request, || {
                request.check()?;
                self.free()?;
                match step {
                    Step::Down => self.idle(),
                    _ => self.continued(),
                }
            })?
        };
        self.sent.marked |= marked == Marked::Posted;
        if marked != Marked::Skipped {
            // The target ran its own code. Look at everything again.
            self.validate(request)?;
            to.check(win)?;
            if step == Step::Down {
                self.first_hit()?;
                at = self.press.at;
            }
        }
        let place = pack(to_client(win, to.hwnd, at)?)?;
        if step != Step::Up {
            if let Some(loan) = self.loan.as_mut().filter(|loan| loan.applied()) {
                loan.confirm(request)?;
            }
        }
        to.check(win)?;
        self.free()?;
        request.check()?;
        // Last: nobody else took the mouse in the meantime.
        match step {
            Step::Down => self.idle()?,
            _ => self.continued()?,
        }
        if step == Step::Move && self.capture.is_none() {
            // The capture may begin inside this very move.
            self.token = Some(
                self.world
                    .events
                    .await_capture(win, self.root.hwnd(), self.source.thread),
            );
        }
        request.sending()?;
        // From here on nothing may be sent twice, whatever the answer is.
        self.closed = step == Step::Up;
        self.releasing = step == Step::Up;
        self.pressed = step != Step::Up;
        self.unanswered = step != Step::Up;
        self.sent.uncertain = true;
        let id = match step {
            Step::Down if self.press.again && win.double_clicks(to.hwnd) => WM_LBUTTONDBLCLK,
            Step::Down => self.press.button.down(),
            Step::Move => WM_MOUSEMOVE,
            Step::Up => self.press.button.up(),
        };
        let message = message(id, buttons, place);
        if edge {
            self.post(step == Step::Up, &to, message, left(), request)?;
        } else {
            self.emit(step, &to, message, left())?;
        }
        self.releasing = false;
        self.unanswered = false;
        self.sent.uncertain = false;
        self.sent.accepted += 1;
        request.accepted();
        self.world.last_input.note_message(request);
        self.moved |= step == Step::Move;
        match step {
            Step::Up => Ok(()),
            _ => self.remember(request),
        }
    }

    fn emit(&mut self, step: Step, to: &Recipient, message: Message, limit: Duration) -> Result<()> {
        let events = &self.world.events;
        let nested = step == Step::Move && self.press.dragging && self.capture.as_ref() == Some(to);
        if nested {
            events.expect_transfer(to.hwnd, self.source.thread);
        }
        let limit = limit.max(ms(1));
        // It may have arrived even if nobody answers.
        let answer = self.win().send(to.hwnd, message, limit);
        self.world.last_input.note_message_now();
        answer.ok_or(NOT_ANSWERED)?;
        events.forget_transfer();
        Ok(())
    }

    /// Windows put a posted button into the queue or it did not. What the
    /// window does with it can only be seen from the capture.
    fn post(&mut self, release: bool, to: &Recipient, sent: Message, limit: Duration, request: &Request) -> Result<()> {
        let win = self.win();
        let time = request.within(limit.min(QUEUE));
        const REFUSED: Failure = unavailable("the window's queue did not take the input");
        let notified = release && self.moved;
        if notified && !win.notify(to.hwnd, message(WM_MOUSEMOVE, 0, sent.lparam)) {
            self.refused(release);
            return Err(REFUSED);
        }
        if !win.post(to.hwnd, sent) {
            self.refused(release);
            self.sent.uncertain = notified;
            return Err(if notified { NOT_ANSWERED } else { REFUSED });
        }
        self.world.last_input.note_message(request);
        self.unseen = !release;
        let ending = release && self.capture.is_some();
        // A stop does not take a posted DOWN back. The whole look is needed to
        // know what there is to cancel. The next step sees the stop.
        let look = match release {
            true if ending => time.deadline(),
            true => time.within(LOOK).deadline(),
            false => request.now() + LOOK,
        };
        let mut known = false;
        loop {
            if self.taken_over() {
                return Err(TAKEN_OVER);
            }
            if let Some(gui) = self.gui() {
                known = true;
                match gui.capture {
                    None if ending => return Ok(()),
                    Some(window) if window != to.hwnd => return Err(REPLACED_AFTER),
                    Some(_) if !release => {
                        self.unseen = false;
                        break;
                    }
                    _ => {}
                }
            }
            if request.now() >= look {
                break;
            }
            match release {
                true => request.wait(ms(1))?,
                false => win.pause(ms(1)),
            }
        }
        if ending || !known {
            return Err(NOT_ANSWERED);
        }
        // Let the window take the button before the next one follows. An
        // answer here does not prove that it did.
        if request.check().is_ok() {
            turn(win, to.hwnd, time.remaining());
        }
        Ok(())
    }

    /// The queue said no, so this event does not exist. A refused UP still
    /// leaves the DOWN before it.
    fn refused(&mut self, release: bool) {
        self.closed = false;
        self.releasing = false;
        self.unanswered = false;
        self.sent.uncertain = false;
        self.pressed = release;
    }

    /// After the UP, or instead of it. `false`: something may still be held.
    pub(super) fn end(mut self) -> bool {
        self.cancel()
    }

    /// Every part runs, whatever became of the ones before.
    fn cancel(&mut self) -> bool {
        if std::mem::replace(&mut self.done, true) {
            return !self.unknown;
        }
        let mut clean = true;
        let exposed = self.press.dragging && self.exposed && !self.unanswered && !self.releasing;
        if let Some(loan) = self.loan.as_mut().filter(|_| !self.closed) {
            clean &= loan.release(self.token.clone().filter(|_| exposed)).is_ok();
        }
        clean &= match self.abort() {
            // A DOWN that nobody saw arrive can still do so.
            Ok(()) => !self.unseen,
            // The window is gone, and everything it held with it.
            Err(failure) => failure.code == Code::StaleTarget,
        };
        if let Some(mut loan) = self.loan.take() {
            clean &= loan.end();
        }
        self.world.events.end();
        if let Some(mut shield) = self.shield.take() {
            clean &= shield.close();
        }
        self.unknown |= !clean;
        !self.unknown
    }

    fn queue(&self) -> Result<Gui> {
        self.gui().ok_or(NOT_ANSWERED)
    }

    /// Tells the window to drop the press, if and only if it is still ours.
    fn abort(&mut self) -> Result<()> {
        let releasing = std::mem::take(&mut self.releasing);
        if !releasing && (self.closed || !self.pressed) {
            return Ok(());
        }
        self.closed = true;
        let win = self.win();
        let alive = |pair: &Self| pair.root.validate().and_then(|()| pair.source.check(pair.win()));
        alive(self)?;
        if self.unanswered || releasing || self.unseen {
            // The window may still be working on our message. Give it time.
            win.send(self.source.hwnd, message(WM_NULL, 0, 0), ms(1500));
            alive(self)?;
        }
        if self.unseen {
            self.look_again();
        }
        // It never took the mouse and is now being used by the person. It may
        // still be on its way to the front, so an empty queue proves nothing.
        let unconfirmed = self.press.dragging && self.sampled && !self.captured_once;
        if !releasing && unconfirmed && self.taken_over() {
            self.unknown = true;
        }
        if self.unknown {
            return Ok(());
        }
        let mut gui = self.queue()?;
        if let Some(foreign) = gui.capture.filter(|_| self.press.dragging) {
            if !win.inside(self.root.hwnd(), foreign) {
                self.cancel_nested(foreign);
                return Ok(());
            }
        }
        if self.unanswered && self.token.is_some() && self.taken_over() {
            win.drain(ms(20));
            gui = self.queue()?;
            if let (Some(token), Some(current)) = (&self.token, gui.capture) {
                if token.replaced_by(current) {
                    self.unknown = true;
                    return Ok(());
                }
            }
        }
        if self.loan.as_ref().is_some_and(|loan| loan.released_capture()) {
            if let Some(capture) = self.capture.clone() {
                return self.cancel_released(&capture);
            }
        }
        if self.leave_to_person(&mut gui, !releasing && !self.unanswered)? {
            return Ok(());
        }
        if !self.unanswered && self.replaced(gui.capture) {
            self.unknown = true;
            return Ok(());
        }
        if pressed_on(win, self.root.hwnd()) {
            // The person's own release will end it. We cannot see the result.
            self.unknown = true;
            return Ok(());
        }
        let ours = self.capture.as_ref().map(|capture| capture.hwnd);
        if releasing && (ours.is_none() || gui.capture != ours || gui.busy || self.taken_over()) {
            return Ok(());
        }
        let receiver = self.captured(gui.capture)?;
        if let Some(receiver) = &receiver {
            if self.press.dragging && !releasing && !self.unanswered {
                let last = self.queue()?.capture;
                if last != Some(receiver.hwnd) || self.replaced(last) {
                    self.unknown |= last.is_some();
                    return Ok(());
                }
            }
        } else if gui.busy || self.taken_over() {
            return Ok(());
        }
        self.cancel_mode(receiver.as_ref().unwrap_or(&self.source).clone())?;
        // A DOWN that comes only now takes the mouse after the cancel.
        let late = self.unseen.then(|| self.source.clone());
        self.check_cancelled(receiver.or(late).as_ref())
    }

    /// Waits a little longer for a posted DOWN, so that it can be cancelled.
    fn look_again(&mut self) {
        let win = self.win();
        self.token = self.token.take().or(self.late.take());
        for _ in 0..LOOK.as_millis() {
            if self.gui().is_some_and(|gui| gui.capture.is_some()) {
                win.drain(ms(20));
                self.unseen = false;
                return;
            }
            win.pause(ms(1));
        }
    }

    /// `DefWindowProc` lets go of the mouse without clicking anything.
    fn cancel_mode(&self, to: Recipient) -> Result<()> {
        to.check(self.win())?;
        let answer = self.win().send(to.hwnd, message(WM_CANCELMODE, 0, 0), BUTTON);
        self.world.last_input.note_message_now();
        answer.map(drop).ok_or(NOT_ANSWERED)
    }

    /// The person brought the window to the front or clicks on it. It may let
    /// go by itself and take the mouse again for them. That must not be
    /// cancelled. `true`: send nothing.
    fn leave_to_person(&mut self, gui: &mut Gui, answered: bool) -> Result<bool> {
        let Some(ours) = self.capture.as_ref().map(|capture| capture.hwnd) else {
            return Ok(false);
        };
        let win = self.win();
        if !self.taken_over() || !(self.front() || pressed_on(win, self.root.hwnd())) {
            return Ok(false);
        }
        let ended = self.token.as_ref().is_some_and(|token| token.ended());
        if ended && self.token.as_ref().is_some_and(|token| !token.activated()) {
            return Ok(true);
        }
        if !self.press.dragging {
            return Ok(ended || gui.capture != Some(ours));
        }
        if answered && self.front() && (gui.capture.is_none() || gui.capture == Some(ours)) {
            let kept = gui.capture.is_some() && !self.replaced(gui.capture);
            if !turn(win, self.source.hwnd, ms(120)) {
                self.unknown = true;
                return Ok(true);
            }
            self.root.validate()?;
            self.source.check(win)?;
            *gui = self.queue()?;
            if gui.capture.is_none() {
                return Ok(true);
            }
            if kept && gui.capture == Some(ours) && !self.replaced(gui.capture) {
                return Ok(false);
            }
            self.unknown = true;
            return Ok(true);
        }
        if gui.capture == Some(ours) && !ended {
            return Ok(false);
        }
        self.unknown |= gui.capture.is_some();
        Ok(true)
    }

    /// Our thread already ended the capture. The window still needs to hear
    /// that its drag is over, unless the person uses it by now.
    fn cancel_released(&mut self, capture: &Recipient) -> Result<()> {
        let win = self.win();
        if !turn(win, self.source.hwnd, ms(200)) {
            self.unknown = true;
            return Ok(());
        }
        capture.check(win)?;
        let gui = self.queue()?;
        if gui.capture.is_some() || gui.busy || pressed_on(win, self.root.hwnd()) {
            self.unknown = true;
            return Ok(());
        }
        self.cancel_mode(capture.clone())?;
        self.check_cancelled(Some(capture))
    }

    /// A window can take the mouse again while it cancels. Never send a
    /// second cancel to that.
    fn check_cancelled(&mut self, receiver: Option<&Recipient>) -> Result<()> {
        if receiver.is_none() && !self.press.dragging {
            return Ok(());
        }
        let Some(left) = self.queue()?.capture else {
            return Ok(());
        };
        let Some(receiver) = receiver.filter(|receiver| receiver.hwnd == left) else {
            // A click leaves another control's capture alone.
            self.unknown |= self.press.dragging;
            return Ok(());
        };
        if std::mem::take(&mut self.unseen) {
            self.win().drain(ms(20));
        }
        if self.taken_over() || self.replaced(Some(left)) {
            self.unknown = true;
            return Ok(());
        }
        // Some controls ignore the message. Take the mouse from exactly this
        // one, on its own queue.
        receiver.check(self.win())?;
        let loan = Loan {
            window: receiver.hwnd,
            pid: receiver.pid,
            thread: receiver.thread,
            button: None,
        };
        self.world.helpers.uncapture(loan, ms(350))?;
        match self.queue()?.capture {
            None => Ok(()),
            Some(window) if window == receiver.hwnd => Err(NOT_ANSWERED),
            Some(_) => {
                self.unknown |= self.press.dragging;
                Ok(())
            }
        }
    }

    fn owns_nested(&mut self, window: Hwnd) -> bool {
        let win = self.win();
        win.exists(window)
            && win.owner(window) == (self.source.pid, self.source.thread)
            && !win.visible(window)
            && !win.inside(self.root.hwnd(), window)
            && win.foreground().is_some_and(|front| front != self.root.hwnd())
            && !self.taken_over()
            && self.gui().is_some_and(|gui| gui.capture == Some(window) && !gui.busy)
            && self.world.events.transferred_to(window)
            && win.permitted(window) == Some(true)
    }

    /// Our MOVE made the app start a drag of its own, which runs until the
    /// button goes up or Escape is pressed. An UP would drop it on whatever
    /// is under the real cursor. The result stays unknown either way.
    fn cancel_nested(&mut self, window: Hwnd) {
        self.unknown = true;
        if !self.unanswered || self.capture.is_none() {
            return;
        }
        let win = self.win();
        win.drain(ms(20));
        if !self.owns_nested(window)
            || !self.owns_nested(window)
            || !win.post(window, message(WM_KEYDOWN, ESCAPE, 0x0001_0001))
        {
            return;
        }
        if win.owner(window) != (self.source.pid, self.source.thread)
            || !win.exists(window)
            || !win.post(window, message(WM_KEYUP, ESCAPE, 0xc001_0001_u32 as i32 as isize))
        {
            return;
        }
        for _ in 0..70 {
            match self.gui() {
                Some(gui) if gui.capture == Some(window) => {}
                Some(gui) => {
                    self.unknown = gui.capture.is_some();
                    return;
                }
                None => return,
            }
            if !self.owns_nested(window) {
                return;
            }
            win.pause(ms(4));
        }
    }
}

const REPLACED_AFTER: Failure = Failure::new(
    Code::ExecutionUnknown,
    "another action took the mouse while the button was sent",
);

impl Drop for Pair<'_> {
    /// Also after a panic, a cancel and a passed deadline.
    fn drop(&mut self) {
        self.cancel();
    }
}

/// One wheel message. It has no button, so there is nothing to clean up, and
/// a window that is busy with a menu or a drag gets it like from a real wheel.
pub(super) struct Notch {
    pub(super) id: u32,
    pub(super) delta: i32,
    pub(super) at: Point,
}

pub(super) fn wheel(
    world: &World,
    root: &Whole,
    source: &Recipient,
    owner: &Owner,
    sent: &mut Sent,
    notch: &Notch,
    request: &Request,
) -> Result<()> {
    let win = &*world.win;
    let ready = || {
        guard(world, root, source, owner, request)?;
        match point::recipient(win, world.events.registry(), root, notch.at)? == *source {
            true => Ok(()),
            false => Err(unavailable("the point now belongs to another control")),
        }
    };
    ready()?;
    // Keys the person holds for another window would turn it into a zoom.
    let (mut loan, mut fit) = (None, Ok(()));
    if win.foreground() != Some(root.hwnd()) && modifiers(win) {
        let quiet = || match win.gui(source.thread) {
            Some(gui) if gui.capture.is_none() && !gui.busy => Ok(()),
            _ => Err(unavailable("the window is busy with another mouse action or a menu")),
        };
        quiet()?;
        request.sending()?;
        let plan = Loan {
            window: source.hwnd,
            pid: source.pid,
            thread: source.thread,
            button: None,
        };
        match world
            .helpers
            .borrow(plan, &world.events, ms(300).min(request.remaining()))
        {
            Ok(lent) => loan = lent,
            Err(failure) if failure.code == Code::InputUnavailable => {}
            Err(failure) => {
                sent.joined = true;
                return Err(failure);
            }
        }
        // Not returned here: the loan ends below, and how it ended counts.
        fit = ready().and_then(|()| quiet());
    }
    let result = fit.and_then(|()| turn_wheel(world, root, source, sent, notch, request, &ready));
    sent.joined = loan.is_some_and(|mut loan| !(loan.release(None).is_ok() & loan.end()));
    result
}

fn turn_wheel(
    world: &World,
    root: &Whole,
    source: &Recipient,
    sent: &mut Sent,
    notch: &Notch,
    request: &Request,
    ready: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let win = &*world.win;
    let marker = Marker {
        point: notch.at,
        buttons: 0,
        press: false,
    };
    let marked = marker::place(win, root.hwnd(), source, &marker, request, || Ok(()))?;
    sent.marked |= marked == Marked::Posted;
    ready()?;
    // Unlike other mouse messages this one carries the point on the screen.
    let wheel = message(notch.id, ((notch.delta << 16) as isize) as usize, pack(notch.at)?);
    request.sending()?;
    sent.uncertain = true;
    let answer = win.send(source.hwnd, wheel, BUTTON.min(request.remaining()));
    world.last_input.note_message_now();
    answer.ok_or(NOT_ANSWERED)?;
    sent.uncertain = false;
    sent.accepted += 1;
    request.accepted();
    world.last_input.note_message(request);
    Ok(())
}
