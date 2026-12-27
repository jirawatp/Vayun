//! A handle belongs to one Live Voice ledger. The adapter serializes calls,
//! including release. No borrowed path or Python object outlives a call.
use crate::abi::{attempt, path};
use crate::budget::{Clock, Ledger, BROKEN_USD};
use std::ptr::null_mut;

#[no_mangle]
extern "C" fn vayun_budget_abi() -> u32 {
    1
}

#[no_mangle]
unsafe extern "C" fn vayun_budget_new(data: *const u8, len: usize) -> *mut Ledger {
    attempt(|| {
        let file = if data.is_null() && len == 0 {
            None
        } else {
            // SAFETY: the adapter provides len borrowed bytes or null.
            Some(unsafe { path(data, len) }?.to_owned())
        };
        Some(Box::into_raw(Box::new(Ledger::new(file))))
    })
    .unwrap_or(null_mut())
}

#[no_mangle]
unsafe extern "C" fn vayun_budget_read(
    ptr: *mut Ledger,
    wall: f64,
    mono: f64,
    last: *mut f64,
) -> f64 {
    attempt(|| {
        // SAFETY: the adapter holds the live handle's exclusive lock and
        // provides a separate initialized output for the last charge.
        let (book, last) = unsafe { (ptr.as_mut()?, last.as_mut()?) };
        let pair = book.snapshot(Clock { wall, mono });
        *last = pair.1;
        Some(pair.0)
    })
    .unwrap_or(BROKEN_USD)
}

#[no_mangle]
unsafe extern "C" fn vayun_budget_add(ptr: *mut Ledger, wall: f64, mono: f64, usd: f64) -> i32 {
    attempt(|| {
        // SAFETY: the adapter holds the live handle's exclusive lock.
        let book = unsafe { ptr.as_mut() }?;
        book.add(Clock { wall, mono }, usd);
        Some(1)
    })
    .unwrap_or(-1)
}

#[no_mangle]
unsafe extern "C" fn vayun_budget_reserve(
    ptr: *mut Ledger,
    wall: f64,
    mono: f64,
    usd: f64,
    cap: f64,
) -> i32 {
    attempt(|| {
        // SAFETY: the adapter holds the live handle's exclusive lock.
        let book = unsafe { ptr.as_mut() }?;
        Some(i32::from(book.reserve(Clock { wall, mono }, usd, cap)))
    })
    .unwrap_or(-1)
}

#[no_mangle]
unsafe extern "C" fn vayun_budget_free(ptr: *mut Ledger) {
    if !ptr.is_null() {
        // SAFETY: the adapter releases a handle from new exactly once.
        let _ = attempt(|| {
            drop(unsafe { Box::from_raw(ptr) });
            Some(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null;

    #[test]
    fn invalid_paths_and_null_handles_never_grant_credit() {
        // SAFETY: buffers are valid byte strings or null, no handle is forged.
        unsafe {
            for invalid in [b"".as_slice(), b"relative", b"C:\\x\0x", b"\xff"] {
                assert!(vayun_budget_new(invalid.as_ptr(), invalid.len()).is_null());
            }
            assert!(vayun_budget_new(null(), 1).is_null());
            assert_eq!(
                vayun_budget_read(null_mut(), 1., 1., null_mut()),
                BROKEN_USD
            );
            assert_eq!(vayun_budget_add(null_mut(), 1., 1., 0.25), -1);
            assert_eq!(vayun_budget_reserve(null_mut(), 1., 1., 0.25, 2.), -1);
            vayun_budget_free(null_mut());
        }
    }

    #[test]
    fn private_handle_counts_additions_and_reservations() {
        // SAFETY: one handle, used serially until free.
        unsafe {
            let ptr = vayun_budget_new(null(), 0);
            assert!(!ptr.is_null());
            assert_eq!(vayun_budget_add(ptr, 1., 1., 0.125), 1);
            assert_eq!(vayun_budget_reserve(ptr, 2., 2., 0.25, 0.375), 1);
            assert_eq!(vayun_budget_reserve(ptr, 2., 2., 0.25, 0.375), 0);
            let mut last = BROKEN_USD;
            assert_eq!(vayun_budget_read(ptr, 2., 2., &mut last), 0.375);
            assert_eq!(last, 0.25);
            assert_eq!(vayun_budget_read(ptr, 2., 2., null_mut()), BROKEN_USD);
            vayun_budget_free(ptr);
        }
    }
}
