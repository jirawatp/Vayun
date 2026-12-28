// Hides the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The app starts itself again as its computer-use driver. That process
    // must not load the interface, the settings or a key.
    #[cfg(all(windows, feature = "native-runtime"))]
    if let Some(code) = vayun_lib::run_desktop_driver() {
        std::process::exit(code);
    }
    vayun_lib::run()
}
