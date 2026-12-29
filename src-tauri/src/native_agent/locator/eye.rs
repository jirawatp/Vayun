//! For tests of the whole path: a plain function in place of the local model,
//! with the launcher's switches for it on. Everything before and after the
//! model stays real. A task worker gets it from the thread that starts it.
use std::cell::Cell;
use vayun_vision::locator::Located;

/// The pixels, their size, what to look for and the part to look at. The
/// answer counts from the corner of that part.
pub(crate) type Eye = fn(&[u8], [u32; 2], &str, [u32; 4]) -> Option<Located>;

thread_local! {
    pub(crate) static EYE: Cell<Option<Eye>> = const { Cell::new(None) };
}

pub(super) fn open() -> bool {
    EYE.get().is_some()
}

/// The switches alone, until this is dropped. Nothing is ever found.
pub(crate) struct Switches;

impl Switches {
    pub(crate) fn on() -> Self {
        EYE.set(Some(|_, _, _, _| None));
        Self
    }
}

impl Drop for Switches {
    fn drop(&mut self) {
        EYE.set(None);
    }
}
