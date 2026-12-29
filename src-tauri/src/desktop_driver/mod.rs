//! The Windows computer-use driver: `vayun.exe --desktop-driver`.
//!
//! The app starts itself again in this mode, as a child in a job object with
//! a cleared environment and two pipes. A separate process is the point: a
//! call into another program that hangs can only be ended with its process.
//!
//! What it reads and answers is protocol 6, one JSON object per line. It has
//! no settings, files, keys, network or log. Input is sent only for one
//! approved operation at a time, and never for a window that changed.
//!
//! | Module      | Job                                                     |
//! | ----------- | ------------------------------------------------------- |
//! | `process`   | start and end of the process, everything before `hello` |
//! | `serve`     | the pipes, one request at a time, cancel, repeats       |
//! | `wire`      | strict requests, replies and error codes                |
//! | `request`   | deadline, cancel, and the time of our last input        |
//! | `session`   | operations: who may do what, in which order             |
//! | `directory` | which windows exist, and proof that one is still itself |
//! | `observer`  | hears which windows end, and the lid and the display    |
//! | `screen`    | the desktop: unlocked, awake, layout, right to input    |
//! | `rights`    | whether another program has more rights than this one   |
//! | `capture`   | pictures of one window                                  |
//! | `input`     | the desktop's cursor and keyboard                       |
//! | `directed`  | messages to one covered window                          |
//! | `elements`  | the controls in a window, and actions on one of them    |
//! | `graphics`  | the compositor's pixels, for `capture` and `stream`     |
//! | `stream`    | the second mode, `--desktop-stream`                     |
//!
//! Windows calls sit behind traits, so everything else is tested anywhere.
// Only the Windows build with the native runtime has a process to run this in.
#![cfg_attr(not(all(windows, feature = "native-runtime")), allow(dead_code))]

mod capture;
mod directed;
mod directory;
mod elements;
#[cfg(all(windows, feature = "native-runtime"))]
mod graphics;
#[cfg(all(test, windows, feature = "native-runtime"))]
pub(crate) mod hosted;
mod input;
#[cfg(all(windows, feature = "native-runtime"))]
mod observer;
#[cfg(all(windows, feature = "native-runtime"))]
mod process;
mod request;
#[cfg(all(windows, feature = "native-runtime"))]
mod rights;
mod screen;
mod serve;
mod session;
pub(crate) mod stream;
#[cfg(all(test, windows, feature = "native-runtime"))]
pub(crate) mod testbed;
mod wire;

#[cfg(all(test, windows, feature = "native-runtime"))]
pub(crate) use process::parent_for_test;
#[cfg(all(windows, feature = "native-runtime"))]
pub use process::run;
#[cfg(all(test, windows, feature = "native-runtime"))]
pub(crate) use process::tests::TestWindow;
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use process::DRIVER;

/// Every display by the name Windows gives it, with its left, top, right and
/// bottom on the desktop. Empty if they could not all be read.
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) fn displays() -> Vec<(String, [i32; 4])> {
    use screen::Desktop as _;
    let layout = screen::win32::Live::new(Default::default()).layout();
    let displays = layout.map(|layout| layout.displays).unwrap_or_default();
    let sides = |area: screen::Rect| [area.left, area.top, area.right, area.bottom];
    displays.into_iter().map(|(name, area)| (name, sides(area))).collect()
}

/// The reply for a window point, for the tests of the client that checks it.
#[cfg(test)]
pub(crate) fn input_context_for_test(target: &serde_json::Value, primitive: &str, click: bool) -> serde_json::Value {
    let session = target["session"].as_str().unwrap();
    let Ok(directory::binding::Target::Window(binding)) = directory::binding::Target::parse(target, session) else {
        panic!("a bound window");
    };
    directory::context::input_context(&binding, "context:1", primitive, click)
}

#[cfg(test)]
pub(crate) use directed::tests::reply as gesture_reply_for_test;

/// What `hello` promises. The client refuses a driver that lacks a name it
/// needs. A part adds its own when it can keep the promise.
fn capabilities(permits: wire::Permits) -> Vec<&'static str> {
    const FRAME: &[&str] = &[
        "cancel",
        "requestDedup",
        "nativeOperations",
        "nativeDirectory",
        "nativeWindowCatalogue",
        "nativeWindowTitleSelection",
    ];
    let mut names = [FRAME, capture::CAPABILITIES, input::CAPABILITIES].concat();
    if !permits.pixels_only {
        names.extend([directed::CAPABILITIES, elements::CAPABILITIES].concat());
    }
    names
}
