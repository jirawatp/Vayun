// A desktop launcher may close its end of stderr while the overlay is still
// running. std::eprintln! panics on a failed write, including in GUI callbacks.
// Diagnostics are best effort and must never go to MCP's stdout.
// Many carry an error, a path or an answer from outside, so each is scrubbed
// here, as redact.py's scrub_stderr does for the bridge.
macro_rules! diagnostic {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let text = format_args!($($arg)*).to_string();
        let text = crate::mcp_native::scrub::credentials(&text);
        let _ = writeln!(std::io::stderr().lock(), "{text}");
    }};
}

mod accessibility;
pub mod agent;
mod app;
#[cfg(any(test, all(windows, feature = "portable-demo")))]
mod portable;
#[cfg(all(windows, feature = "portable-demo"))]
pub use app::demo_window::run as run_portable;
pub mod backend;
pub mod bar_spot;
pub mod brain;
#[cfg(windows)]
mod bridge_job;
mod decision;
#[cfg(any(test, all(windows, feature = "native-runtime")))]
mod desktop_driver;
/// The driver and stream modes of the same program. See `src/main.rs`.
#[cfg(all(windows, feature = "native-runtime"))]
pub use desktop_driver::run as run_desktop_driver;
pub mod dev_home;
pub mod doctor;
pub mod esc_esc;
pub mod focus;
#[cfg(windows)]
mod glass;
pub mod hands;
pub mod history;
pub mod key_hold;
pub mod keys;
pub mod language;
pub mod layout;
pub mod login_env;
mod login_item;
mod mascot_sheet;
pub mod mcp_mode;
mod mcp_native;
pub mod model_ref;
mod native_agent;
#[cfg(all(windows, feature = "native-runtime"))]
mod native_voice;
/// Realtime state machines and the Windows WebSocket adapter. The library
/// API exposes no desktop input or WebView commands.
#[cfg(all(windows, feature = "native-runtime"))]
pub use native_voice::{realtime, transport as realtime_transport};
pub mod notes;
pub mod permissions;
// Hosted task models use it. The recipes for cloud voice have no route yet.
#[cfg(all(windows, feature = "native-runtime"))]
#[cfg_attr(not(test), allow(dead_code))]
mod picture;
pub mod providers;
mod proxy;
pub mod remote;
#[cfg(any(test, all(windows, feature = "native-runtime")))]
mod resample;
pub mod ring;
pub mod running_apps;
pub mod settings;
pub mod shortcuts;
#[cfg(any(test, windows))]
mod speech_resources;
#[cfg(windows)]
mod store_app;
#[cfg(any(test, windows))]
mod task_policy;
pub mod tracker;
pub mod update;
pub mod voice;
pub mod voice_setup;

pub use app::run;
