//! The Windows libraries of the screen. `vayun.exe --mcp` answers its client without any of them, so Windows does not
//! load them with the program: that saves their memory and the handles they open. build.rs has the list.
//! Every mode that has a screen or a hand in it loads them before it does anything else.
use std::ptr::null_mut;
use windows_sys::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

const NAMES: &str = env!("VAYUN_SCREEN_LIBRARIES");

/// False if one is missing. Then nothing may start: a stop, letting go of a key or button and the look for the lock
/// screen must not find that out later, nor wait for a library then.
pub(crate) fn load() -> bool {
    NAMES.split(' ').all(|name| {
        let there = library(name);
        #[cfg(target_env = "msvc")]
        if there {
            functions(name);
        }
        there
    })
}

/// Finds every function in it that this program calls, as Windows does for what it loads with the program.
#[cfg(target_env = "msvc")]
fn functions(name: &str) {
    #[link(name = "delayimp")]
    unsafe extern "system" {
        fn __HrLoadAllImportsForDll(name: *const std::ffi::c_char) -> i32;
    }
    // The program has one table for each spelling. Microsoft's own import libraries have some names in capitals.
    for name in [name.to_owned(), name.to_uppercase()] {
        let Ok(name) = std::ffi::CString::new(name + ".dll") else {
            continue;
        };
        // SAFETY: the name ends in zero and outlives the call, which fills in this program's own table. Nothing else
        // runs yet. A function that is missing ends the process here, as it would at a usual start.
        unsafe { __HrLoadAllImportsForDll(name.as_ptr()) };
    }
}

fn library(name: &str) -> bool {
    let name: Vec<u16> = format!("{name}.dll\0").encode_utf16().collect();
    // SAFETY: the name ends in zero and outlives the call. The library stays for the life of the process.
    !unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) }.is_null()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_has_its_libraries_and_a_missing_one_is_noticed() {
        assert!(NAMES.split(' ').any(|name| name == "user32"));
        assert!(load());
        assert!(!library("vayun-does-not-exist"));
    }
}
