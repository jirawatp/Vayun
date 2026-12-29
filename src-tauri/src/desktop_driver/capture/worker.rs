// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Capture/NativeCaptureWorker.cs, Workers/Capture/Program.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! The one thread that talks to the graphics driver. Such a call can hang and
//! has no time limit, so the thread that answers the client never makes one.
//! A thread cannot be killed. If it does not come back, no second one is
//! started, and the client ends the process.
use super::{image, registry::Geometry, unavailable, Surface};
use crate::{
    desktop_driver::{
        directory::identity::Window,
        request::{Bell, Request},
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

/// Raw pixels, and where on the screen they are.
pub(super) struct Pixels {
    pub(super) area: Rect,
    pub(super) rgb: Vec<Pixel>,
}

/// Where pixels come from. It is made, used and dropped on the thread.
pub(super) trait Source {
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
}

pub(super) struct Picture {
    pub(super) geometry: Geometry,
    /// Base64.
    pub(super) png: String,
}

struct Order {
    job: Job,
    request: Request,
    answer: Answer,
}

/// Wakes the thread that waits for it, also when it is dropped unsent.
struct Answer {
    to: Option<Sender<Result<Picture>>>,
    bell: Bell,
}

impl Answer {
    fn send(mut self, taken: Result<Picture>) {
        if let Some(to) = self.to.take() {
            let _ = to.send(taken);
        }
    }
}

impl Drop for Answer {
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
        let (to, result) = mpsc::channel();
        let order = Order {
            job,
            request: limited.clone(),
            answer: Answer {
                to: Some(to),
                bell: limited.bell(),
            },
        };
        let sent = self.orders.as_ref().is_some_and(|orders| orders.send(order).is_ok());
        if !sent {
            return Err(STUCK);
        }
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

fn serve(surface: &dyn Surface, make: &Make, orders: &Receiver<Order>, idle: Duration) {
    let mut source = None;
    loop {
        let next = match &source {
            None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(_) => orders.recv_timeout(idle),
        };
        let order = match next {
            Ok(order) => order,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                let _ = catch_unwind(AssertUnwindSafe(|| source = None));
                continue;
            }
        };
        let Order { job, request, answer } = order;
        let taken = catch_unwind(AssertUnwindSafe(|| {
            let taken = take(surface, make, &mut source, &job, &request);
            let sound = match (&taken, &mut source) {
                (Err(failure), Some(source)) => !failure.stops() && source.sound(failure),
                _ => true,
            };
            (taken, sound)
        }));
        let (taken, sound) = taken.unwrap_or((Err(BROKEN), false));
        if !sound {
            // A graphics device can be lost for good. The next picture starts
            // with a new one. The answer waits, so that nobody uses the
            // thread while it cleans up.
            let _ = catch_unwind(AssertUnwindSafe(|| source = None));
        }
        answer.send(taken);
    }
}

fn take(
    surface: &dyn Surface,
    make: &Make,
    source: &mut Option<Box<dyn Source>>,
    job: &Job,
    request: &Request,
) -> Result<Picture> {
    if job.settle {
        surface.composed();
    }
    request.check()?;
    if let Subject::Window(window) = &job.of {
        window.validate()?;
    }
    let source = match source {
        Some(source) => source,
        None => source.insert(make()?),
    };
    let Pixels { area, rgb } = match &job.of {
        Subject::Window(window) => source.grab(window, request),
        Subject::Display(area) => source.grab_display(*area, request),
    }?;
    request.check()?;
    let native = area.size().ok_or(BROKEN)?;
    let geometry = Geometry::new([area.left, area.top], native, job.max)?;
    let png = image::encode(rgb, native, geometry.size())?;
    request.check()?;
    Ok(Picture { geometry, png })
}
