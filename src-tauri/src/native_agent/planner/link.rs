//! The way to a model's server: a client with one open connection at most, and the runtime that drives it. The first
//! request makes both.
//!
//! A task of the bar that got its final answer leaves its link to the next request of the same conversation. That one
//! has a question of its own first, as every request, and takes the link only after the yes. Nothing is sent while the
//! link waits. It is closed when it waited too long, and by a stop, a failure, another conversation, another worker or
//! Private mode. A task of another program, of Private mode or in a background window leaves none.
use super::{runtime, Client, Destination, Duration, Instant, Invocation, UNAVAILABLE};
use std::{
    cell::{OnceCell, RefCell},
    future::Future,
    hash::{BuildHasher, RandomState},
    ops::Deref,
    rc::Rc,
    sync::LazyLock,
};

/// How long a connection may be quiet before it is closed here. Servers do it too, nginx after 75 seconds unless it is
/// told otherwise, and a request should not meet that.
pub(super) const QUIET: Duration = Duration::from_secs(55);
/// How often a connection that was quiet is looked at before the next request. The first look asks Windows, the second
/// gets its answer and the third can close the connection. The others are to spare, and none of them waits.
const LOOKS: usize = 8;

pub(super) struct Link {
    client: RefCell<Option<Made>>,
    /// It drives the client's connection.
    runtime: OnceCell<runtime::Runtime>,
    /// The time to connect.
    connect: Duration,
}

struct Made {
    client: Client,
    /// What its connection was opened with, see `mark`. None before the first request that has a key or could have one.
    with: Option<u64>,
}

/// Tells one key and one proxy from another, and keeps neither. The seed is new in every process.
fn mark(key: Option<&str>) -> u64 {
    static SEED: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    SEED.hash_one((key, crate::proxy::settings()))
}

impl Link {
    pub(super) fn new(destination: &Destination) -> Self {
        Self {
            client: RefCell::new(None),
            runtime: OnceCell::new(),
            connect: super::connection_budget(destination),
        }
    }

    /// Runs one request. Nothing drives a connection between two of them, so one that the server closed meanwhile still
    /// looks open, and a request written to it is lost. A server for models may do that after 5 seconds. So the
    /// connection first gets to hear what came.
    pub(super) fn run<T>(&self, request: impl Future<Output = T>) -> Result<T, &'static str> {
        let used = self.client.borrow().is_some();
        Ok(self.runtime()?.block_on(async {
            for _ in 0..if used { LOOKS } else { 0 } {
                tokio::task::yield_now().await;
            }
            request.await
        }))
    }

    fn runtime(&self) -> Result<&runtime::Runtime, &'static str> {
        if self.runtime.get().is_none() {
            let made = runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|_| UNAVAILABLE)?;
            let _ = self.runtime.set(made);
        }
        self.runtime.get().ok_or(UNAVAILABLE)
    }

    pub(super) fn client(&self) -> Result<Client, &'static str> {
        if let Some(made) = &*self.client.borrow() {
            return Ok(made.client.clone());
        }
        let client = super::client(self.connect)?;
        let made = Made {
            client: client.clone(),
            with: None,
        };
        *self.client.borrow_mut() = Some(made);
        Ok(client)
    }

    /// The client for a request with this key. An open connection knows nothing of a key or a proxy that has changed
    /// since, so after a change it is closed and the request gets a new one.
    pub(super) fn client_for(&self, key: Option<&str>) -> Result<Client, &'static str> {
        let now = mark(key);
        let old = self.client.borrow().as_ref().and_then(|made| made.with);
        if old.is_some_and(|old| old != now) {
            *self.client.borrow_mut() = None;
        }
        let client = self.client()?;
        if let Some(made) = &mut *self.client.borrow_mut() {
            made.with = Some(now);
        }
        Ok(client)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        *self.client.borrow_mut() = None;
        // Its own end would wait for a name that Windows still looks up, and a stop with it.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

enum Place {
    /// Nothing may outlive its task.
    Closed,
    /// A request of the bar was taken. Its task may leave its link here.
    Open,
    Left(Left),
}

struct Left {
    link: Rc<Link>,
    /// The provider, the model and the address it leads to.
    to: Recipient,
    until: Instant,
}

type Recipient = Vec<(String, String)>;

// The task worker's thread is the only one that builds, uses and drops a link.
thread_local! {
    static PLACE: RefCell<Place> = const { RefCell::new(Place::Closed) };
}

fn put(next: Place) {
    // What was there goes only after the borrow ends: closing a connection runs code of the client.
    let before = PLACE.try_with(|place| std::mem::replace(&mut *place.borrow_mut(), next));
    drop(before);
}

/// The bar has a request. Only one that `goes_on` from the last turn of this worker may find that turn's link.
pub(in crate::native_agent) fn begin(goes_on: bool) {
    if !goes_on || waits().is_none_or(|left| left.is_zero()) {
        put(Place::Open);
    }
}

/// Closes the link that waits. The task that runs leaves none either.
pub(in crate::native_agent) fn close() {
    put(Place::Closed);
}

/// How long the link that waits may still do so. None if there is none.
pub(in crate::native_agent) fn waits() -> Option<Duration> {
    PLACE.with_borrow(|place| match place {
        Place::Left(left) => Some(left.until.saturating_duration_since(Instant::now())),
        _ => None,
    })
}

/// Closes the link that waited too long.
pub(in crate::native_agent) fn expire() {
    if waits().is_some_and(|left| left.is_zero()) {
        put(Place::Open);
    }
}

/// A planner's hold on its link.
pub(super) struct Lease {
    link: Rc<Link>,
    /// Where it leads, if the next request may have it.
    to: Option<Recipient>,
    /// The model gave its final answer, and nothing was asked of it since.
    answered: bool,
}

impl Lease {
    pub(super) fn new(launch: &Invocation, destination: &Destination) -> Self {
        Self {
            link: Rc::new(Link::new(destination)),
            to: stays(launch, destination).then(|| launch.env.clone()),
            answered: false,
        }
    }

    /// For a request that goes on from an earlier one, after the person's yes: the link which that one left.
    pub(super) fn resume(&mut self) {
        if self.to.is_none() || waits().is_none_or(|left| left.is_zero()) {
            return;
        }
        let found = PLACE.with_borrow_mut(|place| match std::mem::replace(place, Place::Open) {
            Place::Left(left) => Some(left),
            _ => None,
        });
        if let Some(left) = found.filter(|left| self.to.as_ref() == Some(&left.to)) {
            self.link = left.link;
        }
    }

    /// Nobody gets this link after the task.
    pub(super) fn keep_to_itself(&mut self) {
        self.to = None;
    }

    pub(super) fn answered(&mut self, last: bool) {
        self.answered = last;
    }

    pub(super) fn shared(&self) -> Rc<Link> {
        self.link.clone()
    }
}

impl Deref for Lease {
    type Target = Link;
    fn deref(&self) -> &Link {
        &self.link
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let Some(to) = self.to.take().filter(|_| self.answered) else {
            return;
        };
        let open = PLACE.try_with(|place| matches!(&*place.borrow(), Place::Open));
        if open.unwrap_or(false) && self.link.client.borrow().is_some() {
            put(Place::Left(Left {
                link: self.link.clone(),
                to,
                until: Instant::now() + QUIET,
            }));
        }
    }
}

/// Whether another request of the bar can go on from a task of this worker, with the same model and over HTTP.
fn stays(launch: &Invocation, destination: &Destination) -> bool {
    use crate::native_agent::{background_drive, follow_up_model, hosted_follow_up_model, private_bar};
    #[cfg(windows)]
    if matches!(destination, Destination::Realtime(_)) {
        return false;
    }
    let _ = destination;
    (follow_up_model(launch).is_some() || hosted_follow_up_model(launch).is_some())
        && !background_drive::planner(launch)
        && !private_bar::requested(launch)
}

#[cfg(all(test, windows))]
mod tests;
