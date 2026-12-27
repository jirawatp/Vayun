// A desktop launcher may close its end of stderr while the overlay is still
// running. std::eprintln! panics on a failed write, including in GUI callbacks.
// Diagnostics are best effort and must never go to MCP's stdout.
macro_rules! diagnostic {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr().lock(), $($arg)*);
    }};
}

pub mod agent;
mod app;
#[cfg(any(test, all(windows, feature = "portable-demo")))]
mod portable;
#[cfg(all(windows, feature = "portable-demo"))]
pub use app::demo_window::run as run_portable;
mod decision;
pub mod backend;
pub mod bar_spot;
pub mod brain;
#[cfg(windows)]
mod bridge_job;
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
mod native_agent;
mod mcp_native;
pub mod notes;
pub mod model_ref;
pub mod permissions;
pub mod providers;
pub mod remote;
pub mod ring;
pub mod running_apps;
pub mod settings;
pub mod shortcuts;
#[cfg(any(test, all(windows, target_arch = "x86_64")))]
mod task_policy;
pub mod tracker;
pub mod update;
pub mod voice;
pub mod voice_setup;

pub use app::run;
