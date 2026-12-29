//! What macOS lets the agent do. The agent sees and uses apps through the computer-use helper
//! (Jiuwen CUA), so the permissions belong to that helper; its own command reports and asks for them.

use std::path::Path;
#[cfg(not(windows))]
use std::path::PathBuf;
use std::process::Command;
#[cfg(not(windows))]
use std::time::Duration;

use serde::{Deserialize, Serialize};
#[cfg(not(windows))]
use serde_json::Value;

#[cfg(not(windows))]
use crate::{backend::python, login_env::run_with_timeout};

/// The tray menu's item that opens the setup window. Only macOS has permissions to give.
pub const SETUP_ITEM: &str = if cfg!(target_os = "macos") { "Permissions and key…" } else { "Setup and keys…" };

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    /// Accessibility, which also covers sending clicks and keys.
    pub accessibility: bool,
    /// Screen Recording.
    pub screen: bool,
}

impl Permissions {
    pub const ALL: Self = Self {
        accessibility: true,
        screen: true,
    };

    pub fn all(&self) -> bool {
        self.accessibility && self.screen
    }
}

/// How long a check or a request may take before it is given up on.
#[cfg(not(windows))]
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// The status line the helper's command prints, among whatever else it prints.
#[cfg(not(windows))]
pub fn parse(output: &str) -> Option<Permissions> {
    let value = output
        .lines()
        .filter(|line| line.trim_start().starts_with('{'))
        .find_map(|line| serde_json::from_str::<Value>(line).ok())?;
    let flag = |name: &str| value.get(name).and_then(Value::as_bool);
    Some(Permissions {
        accessibility: flag("accessibility")? && flag("input").unwrap_or(true),
        screen: flag("screenCapture")?,
    })
}

/// The helper's `computer-use-permissions` command, run through the bridge's Python. Installed
/// console scripts name the interpreter by an absolute path, which a bundled runtime does not keep.
#[cfg(not(windows))]
const HELPER: &str =
    "import sys; from computer_use_native_tools.native import permissions_cli; sys.exit(permissions_cli())";

/// The program and arguments that run the permission helper, asking for permissions when `request`.
#[cfg(not(windows))]
pub fn helper(bridge_dir: &Path, request: bool) -> (PathBuf, Vec<&'static str>) {
    let python = python(bridge_dir);
    let mut args = python.flags.to_vec();
    args.extend(["-c", HELPER]);
    if request {
        args.push("--request");
    }
    (python.program, args)
}

/// Windows asks for no permission.
#[cfg(windows)]
pub fn check(_bridge_dir: &Path) -> Result<Permissions, String> {
    Ok(Permissions::ALL)
}

/// Windows has no permission to ask for.
#[cfg(windows)]
pub fn request(_bridge_dir: &Path) -> Result<(), String> {
    Ok(())
}

/// What is granted now. Only macOS asks; elsewhere everything counts as granted.
#[cfg(not(windows))]
pub fn check(bridge_dir: &Path) -> Result<Permissions, String> {
    if !cfg!(target_os = "macos") {
        return Ok(Permissions::ALL);
    }
    let (program, args) = helper(bridge_dir, false);
    let output = run_with_timeout(&program.to_string_lossy(), &args, TIMEOUT)
        .ok_or_else(|| "Couldn't check permissions: run scripts/start.sh once to set up the agent.".to_string())?;
    parse(&output).ok_or_else(|| "Couldn't read the permission check.".to_string())
}

/// Opens System Settings at the first missing permission, with the helper's guide beside it.
#[cfg(not(windows))]
pub fn request(bridge_dir: &Path) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    let (program, args) = helper(bridge_dir, true);
    run_with_timeout(&program.to_string_lossy(), &args, TIMEOUT)
        .map(|_| ())
        .ok_or_else(|| "Couldn't open System Settings.".to_string())
}

/// One permission page of the welcome window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Permission {
    Accessibility,
    Screen,
}

/// The bundle id macOS files the helper's permissions under, whichever build of it asked.
pub const HELPER_BUNDLE: &str = "com.openjiuwen.cua";

/// The privacy services that `tccutil reset` clears for `permission`.
pub fn tcc_services(permission: Permission) -> &'static [&'static str] {
    // The helper's input check is CGPreflightPostEventAccess, which System Settings lists under Accessibility.
    match permission {
        Permission::Accessibility => &["Accessibility", "PostEvent"],
        Permission::Screen => &["ScreenCapture"],
    }
}

/// Forgets what macOS granted the helper for `permission`. An ad hoc signed helper is trusted
/// by its exact build, so a switch turned on for another build shows as on but grants nothing.
/// Only macOS has tccutil; the welcome window asks for permissions only there.
pub fn reset(permission: Permission) -> Result<(), String> {
    reset_with(Path::new("/usr/bin/tccutil"), permission)
}

fn reset_with(tccutil: &Path, permission: Permission) -> Result<(), String> {
    for service in tcc_services(permission) {
        let output = Command::new(tccutil)
            .args(["reset", service, HELPER_BUNDLE])
            .output()
            .map_err(|error| format!("Couldn't run tccutil: {error}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
    }
    Ok(())
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    const NONE: &str = r#"{"accessibility":false,"executable":"/x/Jiuwen CUA.app/Contents/MacOS/computer-use-driver","input":false,"screenCapture":false}"#;

    #[test]
    fn reads_what_is_missing() {
        assert_eq!(
            parse(NONE),
            Some(Permissions {
                accessibility: false,
                screen: false
            })
        );
    }

    #[test]
    fn reads_the_status_among_other_lines() {
        let output = "warning: something\n{\"accessibility\":true,\"input\":true,\"screenCapture\":true}\nmore\n";
        assert_eq!(parse(output), Some(Permissions::ALL));
    }

    #[test]
    fn accessibility_counts_only_when_input_is_allowed_too() {
        let status = parse(r#"{"accessibility":true,"input":false,"screenCapture":true}"#).unwrap();
        assert!(!status.accessibility && status.screen);
    }

    #[test]
    fn an_older_helper_without_input_is_read_by_accessibility_alone() {
        let status = parse(r#"{"accessibility":true,"screenCapture":false}"#).unwrap();
        assert!(status.accessibility && !status.screen);
    }

    #[test]
    fn output_without_a_status_is_none() {
        assert_eq!(parse("Traceback (most recent call last):"), None);
        assert_eq!(parse(r#"{"accessibility":true}"#), None);
    }

    #[test]
    fn all_means_both() {
        assert!(Permissions::ALL.all());
        assert!(!Permissions {
            accessibility: true,
            screen: false
        }
        .all());
    }

    #[test]
    fn the_helper_runs_through_the_python_that_runs_the_bridge() {
        let dir = tempfile::tempdir().unwrap();
        let (program, args) = helper(dir.path(), false);
        assert_eq!(program, python(dir.path()).program);
        assert_eq!(args[..4], ["-B", "-s", "-E", "-c"]);
        assert!(args[4].contains("permissions_cli"));
        assert_eq!(args.len(), 5);
    }

    /// Writes an executable script at `path` through a child shell, so no handle to it is ever open for
    /// writing in this process. Written here, the handle could be carried into a process another test
    /// thread forks at that moment, and running the script before that process execs fails on Linux
    /// with "Text file busy" (ETXTBSY). The shell and its children have exited when this returns.
    #[cfg(unix)]
    fn write_script(path: &Path, script: &str) {
        use std::io::Write;
        let mut shell = Command::new("/bin/sh")
            .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        shell.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        assert!(shell.wait().unwrap().success(), "couldn't write {}", path.display());
    }

    /// A bridge whose Python prints a granted status, and records `--request` in a file when asked.
    #[cfg(target_os = "macos")]
    fn fake_bridge() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join(".venv").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in *--request) touch '{}';; esac\necho '{{\"accessibility\":true,\"screenCapture\":true}}'\n",
            dir.path().join("requested").display()
        );
        write_script(&bin.join("python"), &script);
        dir
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn checking_reads_the_status_without_asking() {
        let dir = fake_bridge();
        assert_eq!(check(dir.path()), Ok(Permissions::ALL));
        assert!(!dir.path().join("requested").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn requesting_asks_the_helper_to_open_settings() {
        let dir = fake_bridge();
        assert_eq!(request(dir.path()), Ok(()));
        assert!(dir.path().join("requested").exists());
    }

    /// A tccutil that logs its arguments, one call per line, and fails with `exit`.
    #[cfg(unix)]
    fn fake_tccutil(exit: i32) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\necho 'tccutil: Failed to reset' >&2\nexit {exit}\n",
            dir.path().join("calls").display()
        );
        write_script(&dir.path().join("tccutil"), &script);
        dir
    }

    #[cfg(unix)]
    fn calls(dir: &tempfile::TempDir) -> String {
        std::fs::read_to_string(dir.path().join("calls")).unwrap_or_default()
    }

    #[cfg(unix)]
    #[test]
    fn resetting_accessibility_also_resets_posting_clicks_and_keys() {
        let dir = fake_tccutil(0);
        assert_eq!(reset_with(&dir.path().join("tccutil"), Permission::Accessibility), Ok(()));
        assert_eq!(calls(&dir), "reset Accessibility com.openjiuwen.cua\nreset PostEvent com.openjiuwen.cua\n");
    }

    #[cfg(unix)]
    #[test]
    fn resetting_screen_recording_resets_only_screen_capture() {
        let dir = fake_tccutil(0);
        assert_eq!(reset_with(&dir.path().join("tccutil"), Permission::Screen), Ok(()));
        assert_eq!(calls(&dir), "reset ScreenCapture com.openjiuwen.cua\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_reset_says_what_tccutil_said_and_stops() {
        let dir = fake_tccutil(70);
        let error = reset_with(&dir.path().join("tccutil"), Permission::Accessibility).unwrap_err();
        assert!(error.contains("tccutil: Failed to reset"), "{error}");
        assert_eq!(calls(&dir), "reset Accessibility com.openjiuwen.cua\n");
    }

    #[test]
    fn a_missing_tccutil_is_an_error() {
        let error = reset_with(Path::new("/nonexistent/tccutil"), Permission::Screen).unwrap_err();
        assert!(error.contains("tccutil"), "{error}");
    }

    #[test]
    fn the_page_names_its_permission() {
        assert_eq!(serde_json::from_str::<Permission>(r#""screen""#).unwrap(), Permission::Screen);
        assert_eq!(serde_json::from_str::<Permission>(r#""accessibility""#).unwrap(), Permission::Accessibility);
        assert!(serde_json::from_str::<Permission>(r#""input""#).is_err());
    }

    #[test]
    fn asking_for_permissions_passes_request_to_the_helper() {
        let dir = tempfile::tempdir().unwrap();
        let (_, args) = helper(dir.path(), true);
        assert_eq!(args.last(), Some(&"--request"));
    }
}
