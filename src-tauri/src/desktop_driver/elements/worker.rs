//! A call into another program can hang for ever, and no thread can be
//! stopped from outside. So these calls have a thread of their own. If it does
//! not answer in time it is left behind, with everything it knew, and never
//! gets another job.
use super::reader::Inside;
use crate::accessibility::Pass;
use crate::desktop_driver::{
    request::Request,
    wire::{Code, Failure, Result},
};
use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
        Arc,
    },
    time::Duration,
};

/// Runs on the new thread, because what it makes must stay there.
pub(super) type Open = dyn Fn() -> Result<Box<dyn Inside>> + Send + Sync;
type Job = Box<dyn FnOnce(Result<&mut dyn Inside>) + Send>;

/// After so many the client has to start a new driver.
const LOST: u32 = 4;
/// How soon a stop is noticed.
const LOOK: Duration = Duration::from_millis(5);

const GONE: Failure = Failure::new(
    Code::ObservationUnavailable,
    "the reader of the window failed; read it again",
);

/// Settles who was first: a job that wants to act, or a request that gave up.
/// Without it a job could act right after its request looked and saw nothing.
#[derive(Clone, Default)]
pub(super) struct Gate(Arc<AtomicU8>);

impl Gate {
    const OPEN: u8 = 0;
    const ACTING: u8 = 1;
    const DONE: u8 = 2;
    const CLOSED: u8 = 3;

    /// Directly before the one call that changes something.
    pub(super) fn enter(&self, request: &Request) -> Result<()> {
        self.0
            .compare_exchange(Self::OPEN, Self::ACTING, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| GONE)?;
        // Stopped after all: nothing is on its way.
        request.sending().inspect_err(|_| self.leave())
    }

    /// The call came back, whatever it said.
    pub(super) fn leave(&self) {
        self.0.store(Self::DONE, Ordering::Release);
    }

    /// `true`: a call is on its way and nobody can take it back.
    pub(super) fn close(&self) -> bool {
        let before = self
            .0
            .compare_exchange(Self::OPEN, Self::CLOSED, Ordering::AcqRel, Ordering::Acquire);
        before == Err(Self::ACTING)
    }
}

/// There is no answer, and the thread was left behind.
pub(super) struct Lost {
    pub(super) failure: Failure,
    /// An action was started and may still happen.
    pub(super) acting: bool,
}

pub(super) struct Worker {
    open: Arc<Open>,
    jobs: Option<Sender<Job>>,
    lost: u32,
}

impl Worker {
    pub(super) fn new(open: Arc<Open>) -> Self {
        Self {
            open,
            jobs: None,
            lost: 0,
        }
    }

    fn jobs(&mut self) -> Result<Sender<Job>> {
        if let Some(jobs) = &self.jobs {
            return Ok(jobs.clone());
        }
        if self.lost >= LOST {
            return Err(Failure::new(
                Code::ObservationUnavailable,
                "too many windows did not answer; the driver has to be started again",
            ));
        }
        let (jobs, next) = mpsc::channel::<Job>();
        let open = self.open.clone();
        std::thread::Builder::new()
            .name("desktop-elements".into())
            .spawn(move || {
                let mut inside = open();
                while let Ok(job) = next.recv() {
                    job(match &mut inside {
                        Ok(inside) => Ok(&mut **inside),
                        Err(failure) => Err(*failure),
                    });
                }
            })
            .map_err(|_| GONE)?;
        self.jobs = Some(jobs.clone());
        Ok(jobs)
    }

    /// Waits for the answer, but not longer than the request. The job must
    /// pass the gate before it changes anything. This is the only way to the
    /// thread that calls other programs, so it takes the permission to.
    pub(super) fn ask<R: Send + 'static>(
        &mut self,
        _: Pass,
        request: &Request,
        job: impl FnOnce(&mut dyn Inside, &Request, &Gate) -> Result<R> + Send + 'static,
    ) -> std::result::Result<Result<R>, Lost> {
        let jobs = match request.check().and_then(|()| self.jobs()) {
            Ok(jobs) => jobs,
            Err(failure) => return Ok(Err(failure)),
        };
        let (answer, result) = mpsc::channel();
        let gate = Gate::default();
        let (own, theirs) = (request.clone(), gate.clone());
        let job: Job = Box::new(move |inside| {
            drop(answer.send(inside.and_then(|inside| job(inside, &own, &theirs))));
        });
        let mut failed = jobs.send(job).err().map(|_| GONE);
        while failed.is_none() {
            match result.recv_timeout(LOOK) {
                Ok(result) => return Ok(result),
                Err(RecvTimeoutError::Timeout) => failed = request.check().err(),
                Err(RecvTimeoutError::Disconnected) => failed = Some(GONE),
            }
        }
        self.jobs = None;
        self.lost += 1;
        Err(Lost {
            failure: failed.unwrap_or(GONE),
            acting: gate.close(),
        })
    }
}
