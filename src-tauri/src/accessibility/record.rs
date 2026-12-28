//! Only in tests: writes down every accessibility call and lets none of them
//! happen. It covers the thread that armed it, the task workers that this
//! thread starts, and every driver and stream process of this program. So a
//! test holds `testbed::Alone` meanwhile.
use super::Call;
use std::{
    cell::RefCell,
    marker::PhantomData,
    rc::Rc,
    sync::{Arc, Mutex},
};

type Calls = Arc<Mutex<Vec<Call>>>;

thread_local! {
    static CALLS: RefCell<Option<Calls>> = const { RefCell::new(None) };
}

/// `true`: a test wrote the call down instead.
pub(super) fn took(call: Call) -> bool {
    let list = CALLS.with_borrow(Clone::clone);
    let here = list.map(|calls| calls.lock().unwrap().push(call)).is_some();
    #[cfg(all(windows, feature = "native-runtime"))]
    let here = here || driver::took(call);
    here
}

/// What a new worker of this thread takes along with `join`.
pub(crate) fn watched() -> Option<Calls> {
    CALLS.with_borrow(Clone::clone)
}

pub(crate) fn join(calls: Option<Calls>) {
    CALLS.set(calls);
}

pub(crate) struct Recorder {
    #[cfg(all(windows, feature = "native-runtime"))]
    drivers: driver::Counters,
    // The list belongs to this thread.
    _here: PhantomData<Rc<()>>,
}

impl Recorder {
    pub(crate) fn arm() -> Self {
        CALLS.set(Some(Calls::default()));
        Self {
            #[cfg(all(windows, feature = "native-runtime"))]
            drivers: driver::Counters::new(),
            _here: PhantomData,
        }
    }

    /// How many painted streams began since the last look.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(crate) fn streams(&self) -> usize {
        self.drivers.streams()
    }

    /// The calls since the last look: first those of the app, then those of
    /// its driver.
    pub(crate) fn calls(&self) -> Vec<Call> {
        #[cfg_attr(not(all(windows, feature = "native-runtime")), allow(unused_mut))]
        let mut calls = watched().map_or(Vec::new(), |calls| std::mem::take(&mut *calls.lock().unwrap()));
        #[cfg(all(windows, feature = "native-runtime"))]
        calls.extend(self.drivers.take());
        calls
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        CALLS.set(None);
    }
}

/// The painted stream says that it runs, so that a test knows it was there.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use driver::stream_began;

/// A driver is another process with a protocol of its own, which has no room
/// for a test, and so is a stream. Counters with a name say the same.
#[cfg(all(windows, feature = "native-runtime"))]
mod driver {
    use super::Call;
    use crate::desktop_driver::{parent_for_test, stream::MODE, testbed::STREAM, DRIVER};
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::null,
        sync::OnceLock,
    };
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{
            CreateSemaphoreW, GetCurrentProcessId, OpenSemaphoreW, ReleaseSemaphore, WaitForSingleObject,
            SEMAPHORE_MODIFY_STATE,
        },
    };

    const ALL: [Call; 3] = [Call::Focus, Call::Tree, Call::Object];

    /// Each app has its own, so that two test runs do not mix.
    fn name(app: u32, what: &str) -> Vec<u16> {
        let name = format!("Local\\VayunTestAccessibility-{app}-{what}\0");
        name.encode_utf16().collect()
    }

    /// The other processes of the app: the driver, the stream and the painted
    /// one that stands in for it.
    fn helper() -> bool {
        let mode = std::env::args().nth(1);
        mode.is_some_and(|mode| [DRIVER, MODE, STREAM].contains(&mode.as_str()))
    }

    pub(super) fn took(call: Call) -> bool {
        count(&format!("{call:?}"))
    }

    pub(crate) fn stream_began() {
        count("Stream");
    }

    /// `false`: this is no helper, or nobody counts.
    fn count(what: &str) -> bool {
        static APP: OnceLock<Option<u32>> = OnceLock::new();
        let app = *APP.get_or_init(|| helper().then(parent_for_test).flatten());
        let Some(app) = app else { return false };
        // SAFETY: a name that ends in zero. The new handle is owned here, and
        // no old count is asked for.
        unsafe {
            let counter = OpenSemaphoreW(SEMAPHORE_MODIFY_STATE, 0, name(app, what).as_ptr());
            if counter.is_null() {
                return false;
            }
            let counter = OwnedHandle::from_raw_handle(counter);
            ReleaseSemaphore(counter.as_raw_handle(), 1, std::ptr::null_mut());
        }
        true
    }

    pub(super) struct Counters {
        calls: [OwnedHandle; 3],
        streams: OwnedHandle,
    }

    impl Counters {
        pub(super) fn new() -> Self {
            // SAFETY: no arguments.
            let own = unsafe { GetCurrentProcessId() };
            let counter = |what: &str| {
                // SAFETY: a name that ends in zero. The new handle is owned here.
                unsafe {
                    let counter = CreateSemaphoreW(null(), 0, i32::MAX, name(own, what).as_ptr());
                    assert!(!counter.is_null());
                    OwnedHandle::from_raw_handle(counter)
                }
            };
            Self {
                calls: ALL.map(|call| counter(&format!("{call:?}"))),
                streams: counter("Stream"),
            }
        }

        fn empty(counter: &OwnedHandle) -> usize {
            // SAFETY: an open handle, and no waiting.
            let one = || unsafe { WaitForSingleObject(counter.as_raw_handle(), 0) } == WAIT_OBJECT_0;
            std::iter::from_fn(|| one().then_some(())).count()
        }

        pub(super) fn streams(&self) -> usize {
            Self::empty(&self.streams)
        }

        pub(super) fn take(&self) -> Vec<Call> {
            let each = self.calls.iter().zip(ALL);
            each.flat_map(|(counter, call)| vec![call; Self::empty(counter)])
                .collect()
        }
    }
}
