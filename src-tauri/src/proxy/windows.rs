//! The proxy a person set in Windows Settings → Network & internet → Proxy, as WinHTTP reads it.
use super::Manual;
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpGetIEProxyConfigForCurrentUser, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG,
};

/// Far longer than a list of exceptions a person makes. What is longer is cut, never read past.
const LONGEST: usize = 64 * 1024;

/// Copies a string that Windows allocated for this process, and gives it back.
///
/// # Safety
/// `text` is null, or a string with a zero at its end that `WinHttpGetIEProxyConfigForCurrentUser` returned and that
/// nothing else uses or frees.
unsafe fn taken(text: *mut u16) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the string ends with a zero, so every unit up to it can be read.
    let length = (0..LONGEST)
        .find(|at| unsafe { *text.add(*at) } == 0)
        .unwrap_or(LONGEST);
    // SAFETY: `length` units were just read. The copy is made before the memory is freed, once.
    let copy = unsafe {
        let copy = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        GlobalFree(text.cast());
        copy
    };
    let copy = copy.trim();
    (!copy.is_empty()).then(|| copy.to_owned())
}

/// Nothing if Windows gives no answer: then no proxy is set for this person.
pub(super) fn manual() -> Manual {
    let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: a live, zeroed structure, which the call fills.
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) } == 0 {
        return Manual::default();
    }
    // SAFETY: all three come from the call above and are used only here.
    unsafe {
        Manual {
            server: taken(config.lpszProxy),
            except: taken(config.lpszProxyBypass),
            script: taken(config.lpszAutoConfigUrl).is_some(),
        }
    }
}

#[cfg(test)]
#[test]
fn windows_answers_or_has_none() {
    // What it says is this computer's own matter. Reading it twice must give the same and free each string once.
    let (first, second) = (manual(), manual());
    assert!(first.server == second.server && first.except == second.except && first.script == second.script);
}
