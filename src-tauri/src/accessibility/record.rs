//! Only in tests: writes down every accessibility call and lets none of them
//! happen. It covers the thread that armed it, the task workers that this
//! thread starts, and every driver process of this program. So a test holds
//! `testbed::Alone` meanwhile.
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

/// A driver is another process with a protocol of its own, which has no room
/// for a test. Counters with a name say the same.
#[cfg(all(windows, feature = "native-runtime"))]
mod driver {
    use super::Call;
    use crate::desktop_driver::{parent_for_test, DRIVER};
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
    fn name(app: u32, call: Call) -> Vec<u16> {
        let name = format!("Local\\VayunTestAccessibility-{app}-{call:?}\0");
        name.encode_utf16().collect()
    }

    pub(super) fn took(call: Call) -> bool {
        static APP: OnceLock<Option<u32>> = OnceLock::new();
        let app = *APP.get_or_init(|| {
            let driver = std::env::args().nth(1).as_deref() == Some(DRIVER);
            driver.then(parent_for_test).flatten()
        });
        let Some(app) = app else { return false };
        // SAFETY: a name that ends in zero. The new handle is owned here, and
        // no old count is asked for.
        unsafe {
            let counter = OpenSemaphoreW(SEMAPHORE_MODIFY_STATE, 0, name(app, call).as_ptr());
            if counter.is_null() {
                return false;
            }
            let counter = OwnedHandle::from_raw_handle(counter);
            ReleaseSemaphore(counter.as_raw_handle(), 1, std::ptr::null_mut());
        }
        true
    }

    pub(super) struct Counters([OwnedHandle; 3]);

    impl Counters {
        pub(super) fn new() -> Self {
            // SAFETY: no arguments.
            let own = unsafe { GetCurrentProcessId() };
            Self(ALL.map(|call| {
                // SAFETY: a name that ends in zero. The new handle is owned here.
                unsafe {
                    let counter = CreateSemaphoreW(null(), 0, i32::MAX, name(own, call).as_ptr());
                    assert!(!counter.is_null());
                    OwnedHandle::from_raw_handle(counter)
                }
            }))
        }

        pub(super) fn take(&self) -> Vec<Call> {
            let mut calls = Vec::new();
            for (counter, call) in self.0.iter().zip(ALL) {
                // SAFETY: an open handle, and no waiting.
                while unsafe { WaitForSingleObject(counter.as_raw_handle(), 0) } == WAIT_OBJECT_0 {
                    calls.push(call);
                }
            }
            calls
        }
    }
}
