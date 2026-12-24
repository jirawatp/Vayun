//! Vayun's login item: the system entry that starts it when the person signs in, for their account only.

use auto_launch::{AutoLaunch, AutoLaunchBuilder};
use tauri::AppHandle;
#[cfg(target_os = "linux")]
use tauri::Manager;

/// The login item for this app, named after the app and starting the program it runs from.
pub fn for_app(app: &AppHandle) -> Result<AutoLaunch, String> {
    build(&app.package_info().name, &program(app)?)
}

/// The login item `name` that starts `program` with no argument. Building it writes nothing.
pub fn build(name: &str, program: &str) -> Result<AutoLaunch, String> {
    let mut builder = AutoLaunchBuilder::new();
    builder
        .set_app_name(name)
        .set_app_path(program)
        .set_args(&[] as &[&str]);
    // Windows: enable writes only under HKEY_CURRENT_USER, also when Vayun runs as administrator.
    #[cfg(windows)]
    builder.set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser);
    #[cfg(target_os = "macos")]
    builder.set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent);
    builder.build().map_err(|error| error.to_string())
}

/// The program the login item starts: the AppImage when the app runs from one, else this executable, resolved on macOS.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
fn program(app: &AppHandle) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    if let Some(appimage) = app.env().appimage.and_then(|path| path.to_str().map(str::to_string)) {
        return Ok(appimage);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    #[cfg(target_os = "macos")]
    let exe = exe.canonicalize().map_err(|error| error.to_string())?;
    Ok(exe.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::build;

    const NAME: &str = "Vayun";
    const PROGRAM: &str = "C:\\Program Files\\Vayun\\vayun.exe";

    #[test]
    fn the_item_has_the_given_name_and_program_and_no_argument() {
        let item = build(NAME, PROGRAM).unwrap();
        assert_eq!(item.get_app_name(), NAME);
        assert_eq!(item.get_app_path(), PROGRAM);
        assert!(item.get_args().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_the_item_is_for_the_current_user_only() {
        let expected = auto_launch::AutoLaunch::new(
            NAME,
            PROGRAM,
            auto_launch::WindowsEnableMode::CurrentUser,
            &[] as &[&str],
        );
        assert_eq!(build(NAME, PROGRAM).unwrap(), expected);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn on_macos_the_item_is_a_launch_agent() {
        let none: &[&str] = &[];
        let expected =
            auto_launch::AutoLaunch::new(NAME, PROGRAM, auto_launch::MacOSLaunchMode::LaunchAgent, none, none, "");
        assert_eq!(build(NAME, PROGRAM).unwrap(), expected);
    }
}
