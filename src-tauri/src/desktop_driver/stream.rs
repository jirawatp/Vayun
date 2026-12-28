//! `--desktop-stream`: small pictures of one screen area for `watch_and_click`.
//! Not written yet, so it ends at once and the client sees a closed pipe.
use std::ffi::OsString;

/// `arguments` are those after the mode name. The result is the exit code.
#[cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]
pub(super) fn run(_arguments: &[OsString]) -> i32 {
    2
}
