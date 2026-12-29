// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Capture/NativeCaptureWorker.cs, Workers/Capture/Program.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The one thread that talks to the graphics driver. Such a call can hang and
//! has no time limit, so the thread that answers the client never makes one.
//! A thread cannot be killed. If it does not come back, no second one is
//! started, and the client ends the process.
use super::{
    image::{self, Made, Want},
    registry::Geometry,
    unavailable, Surface,
};
use crate::{
    desktop_driver::{
        directory::identity::Window,
        request::{Bell, Request, Settle},
        screen::Rect,
        wire::{Code, Failure, Result},
    },
    resample::Pixel,
};
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
        Arc,
    },
    thread::JoinHandle,
    time::Duration,
};

/// For everything between the last check before the pixels and the first one
/// after them.
const LIMIT: Duration = Duration::from_millis(2500);
/// How long the thread may take to notice a stop. The client kills this
/// process 900 ms after its cancel, and the answer must arrive before that.
const GRACE: Duration = Duration::from_millis(400);

/// After this long without a picture the thread gives the graphics device and
/// all memory back. Making them again takes a small part of such a pause.
const IDLE: Duration = Duration::from_secs(10);

const SLOW: Failure = unavailable("The window gave no complete picture in time.");
const BROKEN: Failure = unavailable("Taking the picture failed.");
const STUCK: Failure = Failure::new(Code::ExecutionFailed, "the graphics driver does not answer");

/// The pixels of a part of the screen, and where it is.
pub(super) struct Pixels {
    pub(super) area: Rect,
    /// As many as `area` has, or made smaller already for the wanted picture.
    pub(super) rgb: Vec<Pixel>,
}

/// Where pixels come from. It is made, used and dropped on the thread.
pub(super) trait Source {
    /// A picture of this window is wanted at the end of the wait. Whatever is
    /// opened for it stays until `grab` or `forget`, and reads nothing yet.
    /// `true` after a wait: the effect of the input is there, and the picture
    /// may be taken now. A stop is not a failure here.
    fn prepare(&mut self, _window: &Window, _settle: &Settle, _request: &Request) -> Result<bool> {
        Ok(false)
    }

    /// Closes what `prepare` opened.
    fn forget(&mut self) {}

    /// The longest side of the next picture. A source that makes it smaller
    /// on the way never needs all pixels at once. Any other may ignore it.
    fn limit(&mut self, _max: u32) {}

    /// One complete picture of exactly this window. Nothing that was started
    /// for it may outlive the call.
    fn grab(&mut self, window: &Window, request: &Request) -> Result<Pixels>;

    /// The same for everything that is visible on the display at this place.
    fn grab_display(&mut self, _area: Rect, _request: &Request) -> Result<Pixels> {
        Err(BROKEN)
    }

    /// Whether this failure says something about the window only, so that the
    /// next picture may use the same graphics device.
    fn sound(&mut self, _failure: &Failure) -> bool {
        false
    }
}

pub(super) enum Subject {
    Window(Window),
    Display(Rect),
}

/// Makes a source on the thread, again after each failure that can be its own.
pub(super) type Make = Box<dyn Fn() -> Result<Box<dyn Source>> + Send>;

pub(super) struct Job {
    pub(super) of: Subject,
    /// We sent input just now, so wait until its effect is on the screen.
    pub(super) settle: bool,
    pub(super) max: u32,
    pub(super) want: Want,
}

pub(super) struct Picture {
    pub(super) geometry: Geometry,
    pub(super) made: Made,
}

enum Order {
    Prepare(Window, Settle, Request, Answer<bool>),
    Forget,
    Take(Job, Request, Answer<Result<Picture>>),
}

/// Wakes the thread that waits for it, also when it is dropped unsent.
struct Answer<T> {
    to: Option<Sender<T>>,
    bell: Bell,
}

impl<T> Answer<T> {
    fn new(request: &Request) -> (Self, Receiver<T>) {
        let (to, result) = mpsc::channel();
        let bell = request.bell();
        (Self { to: Some(to), bell }, result)
    }

    fn send(mut self, answer: T) {
        if let Some(to) = self.to.take() {
            let _ = to.send(answer);
        }
    }
}

impl<T> Drop for Answer<T> {
    fn drop(&mut self) {
        self.to = None;
        self.bell.ring();
    }
}

pub(super) struct Worker {
    orders: Option<Sender<Order>>,
    thread: Option<JoinHandle<()>>,
    /// The answer nobody waited for any more. Until it arrives the thread
    /// may be stuck, and nothing else is given to it.
    late: Option<Receiver<Result<Picture>>>,
    /// Something may be open from `prepare`.
    open: bool,
}

impl Worker {
    pub(super) fn new(surface: Arc<dyn Surface>, make: Make) -> Self {
        Self::resting(surface, make, IDLE)
    }

    pub(super) fn resting(surface: Arc<dyn Surface>, make: Make, idle: Duration) -> Self {
        let (orders, queue) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("driver-capture".into())
            .spawn(move || serve(&*surface, &make, &queue, idle))
            .ok();
        Self {
            orders: Some(orders),
            thread,
            late: None,
            open: false,
        }
    }

    fn send(&self, order: Order) -> bool {
        self.orders.as_ref().is_some_and(|orders| orders.send(order).is_ok())
    }

    /// Opens a capture of this window for the picture that comes after the
    /// wait. A failure shows only there. `true`: the wait is over already.
    /// Call `forget` if no picture is taken.
    pub(super) fn prepare(&mut self, window: Window, settle: Settle, request: &Request) -> bool {
        let limited = request.until(settle.end);
        let mut heard = limited.heard();
        let (answer, result) = Answer::new(&limited);
        self.open = self.send(Order::Prepare(window, settle, request.clone(), answer));
        if !self.open {
            return false;
        }
        loop {
            match result.try_recv() {
                Ok(early) => return early,
                Err(TryRecvError::Disconnected) => return false,
                Err(TryRecvError::Empty) if limited.check().is_ok() => limited.stand_by(&mut heard),
                Err(TryRecvError::Empty) => break,
            }
        }
        // The picture finds out whether the thread is stuck. A stop is
        // answered when nothing runs any more.
        if request.check().is_err() {
            let _ = result.recv_timeout(GRACE);
        }
        false
    }

    pub(super) fn forget(&mut self) {
        if std::mem::take(&mut self.open) {
            self.send(Order::Forget);
        }
    }

    pub(super) fn take(&mut self, job: Job, request: &Request) -> Result<Picture> {
        if let Some(late) = self.late.take() {
            if matches!(late.try_recv(), Err(TryRecvError::Empty)) {
                self.late = Some(late);
                return Err(STUCK);
            }
        }
        let limited = request.within(LIMIT);
        let mut heard = limited.heard();
        let (answer, result) = Answer::new(&limited);
        if !self.send(Order::Take(job, limited.clone(), answer)) {
            return Err(STUCK);
        }
        self.open = false;
        let taken = loop {
            match result.try_recv() {
                Ok(taken) => break taken,
                Err(TryRecvError::Disconnected) => return Err(STUCK),
                Err(TryRecvError::Empty) if limited.check().is_ok() => limited.stand_by(&mut heard),
                Err(TryRecvError::Empty) => match result.recv_timeout(GRACE) {
                    Ok(taken) => break taken,
                    Err(RecvTimeoutError::Disconnected) => return Err(STUCK),
                    Err(RecvTimeoutError::Timeout) => {
                        self.late = Some(result);
                        request.check()?;
                        return Err(STUCK);
                    }
                },
            }
        };
        request.check()?;
        match taken {
            // Its own limit passed, not the one of the request.
            Err(failure) if failure.stops() => Err(SLOW),
            other => other,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.orders = None;
        // A stuck thread ends with the process.
        if let Some(thread) = self.thread.take().filter(|_| self.late.is_none()) {
            let _ = thread.join();
        }
    }
}

type Kept = Option<Box<dyn Source>>;

fn serve(surface: &dyn Surface, make: &Make, orders: &Receiver<Order>, idle: Duration) {
    let mut kept: Kept = None;
    loop {
        let next = match &kept {
            None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(_) => orders.recv_timeout(idle),
        };
        match next {
            Ok(Order::Prepare(window, settle, request, answer)) => {
                // Without a source there was no picture yet, and the next one
                // starts from nothing.
                let early = call(&mut kept, |kept| match kept {
                    Some(source) => source.prepare(&window, &settle, &request),
                    None => Ok(false),
                });
                answer.send(early.unwrap_or(false));
            }
            Ok(Order::Forget) => {
                let _ = call(&mut kept, |kept| {
                    kept.iter_mut().for_each(|source| source.forget());
                    Ok(())
                });
            }
            Ok(Order::Take(job, request, answer)) => {
                let taken = call(&mut kept, |kept| take(surface, make, kept, &job, &request));
                answer.send(taken);
            }
            Err(RecvTimeoutError::Timeout) => clear(&mut kept),
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// A graphics device can be lost for good. After a failure that can mean that,
/// the next picture starts with a new one. The result waits, so that nobody
/// uses the thread while it cleans up.
fn call<T>(kept: &mut Kept, run: impl FnOnce(&mut Kept) -> Result<T>) -> Result<T> {
    let done = catch_unwind(AssertUnwindSafe(|| {
        let result = run(kept);
        let sound = match (&result, kept.as_mut()) {
            (Err(failure), Some(source)) => !failure.stops() && source.sound(failure),
            _ => true,
        };
        (result, sound)
    }));
    let (result, sound) = done.unwrap_or((Err(BROKEN), false));
    if !sound {
        clear(kept);
    }
    result
}

fn clear(kept: &mut Kept) {
    let _ = catch_unwind(AssertUnwindSafe(|| *kept = None));
}

fn take(surface: &dyn Surface, make: &Make, kept: &mut Kept, job: &Job, request: &Request) -> Result<Picture> {
    if job.settle {
        surface.composed();
    }
    request.check()?;
    if let Subject::Window(window) = &job.of {
        window.validate()?;
    }
    let source = match kept {
        Some(source) => source,
        none => none.insert(make()?),
    };
    source.limit(job.max);
    let Pixels { area, rgb } = match &job.of {
        Subject::Window(window) => source.grab(window, request),
        Subject::Display(area) => source.grab_display(*area, request),
    }?;
    request.check()?;
    let native = area.size().ok_or(BROKEN)?;
    let geometry = Geometry::new([area.left, area.top], native, job.max)?;
    let made = image::make(rgb, native, geometry.size(), job.want, request)?;
    request.check()?;
    Ok(Picture { geometry, made })
}
