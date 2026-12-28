//! The running apps Private mode can share, as the bridge's computer-use library names them.

use std::path::Path;
use std::time::Duration;

#[cfg(any(not(windows), all(test, not(feature = "native-runtime"))))]
use crate::{backend::python, login_env::run_with_timeout};

#[cfg(any(windows, test))]
pub(crate) mod picker;
#[cfg(windows)]
mod windows;

/// Listing starts the computer-use helper, which takes a few seconds.
pub const TIMEOUT: Duration = Duration::from_secs(20);

#[cfg(any(not(windows), all(test, not(feature = "native-runtime"))))]
/// Runs `openskydive_bridge.running_apps` from the bridge folder, which needs no working directory.
const LISTER: &str =
    "import sys; sys.path.insert(0, sys.argv[1]); from openskydive_bridge.running_apps import main; main()";

/// The JSON list of names the lister prints, among whatever else is printed.
pub fn parse(output: &str) -> Option<Vec<String>> {
    output
        .lines()
        .rev()
        .filter(|line| line.trim_start().starts_with('['))
        .find_map(|line| serde_json::from_str(line).ok())
}

pub fn list(bridge_dir: &Path) -> Result<Vec<String>, String> {
    #[cfg(windows)]
    return windows::list(bridge_dir);
    #[cfg(not(windows))]
    list_with(bridge_dir, LISTER)
}

#[cfg(any(not(windows), all(test, not(feature = "native-runtime"))))]
fn list_with(bridge_dir: &Path, script: &str) -> Result<Vec<String>, String> {
    let python = python(bridge_dir, cfg!(windows));
    let dir = bridge_dir.to_string_lossy();
    let mut args = python.flags.to_vec();
    args.extend(["-c", script, &dir]);
    let output = run_with_timeout(&python.program.to_string_lossy(), &args, TIMEOUT)
        .ok_or_else(|| "Couldn't list the running apps: run scripts/start.sh once to set up the agent.".to_string())?;
    parse(&output).ok_or_else(|| "Couldn't read the list of running apps.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_read_from_the_list_line_whatever_else_is_printed() {
        let output = "INFO helper started\n[\"Mail\", \"Notes\"]\n";
        assert_eq!(parse(output), Some(vec!["Mail".to_string(), "Notes".to_string()]));
    }

    #[test]
    fn output_without_a_list_of_names_reads_as_nothing() {
        assert_eq!(parse("Traceback (most recent call last):\n  [frame]\n"), None);
        assert_eq!(parse("[1, 2]"), None);
    }

    #[cfg(not(all(windows, feature = "native-runtime")))]
    #[test]
    fn the_bridge_lists_the_running_apps_through_its_own_python() {
        let bridge = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bridge");
        if !bridge.join(".venv").is_dir() {
            return;
        }
        // Keep the real interpreter, lister, stdout and parser. Never enumerate personal
        // windows in a unit test or depend on permission to run the native helper.
        let fake = r#"
import sys, types
class Computer:
    def __enter__(self): return self
    def __exit__(self, *args): pass
    def list_apps(self):
        return [dict(display_name=name, is_running=running) for name, running in
                [('Notes', True), ('', True), ('Mail', False), ('Notes', True), ('สมุด', True)]]
sys.modules['computer_use'] = types.SimpleNamespace(Computer=Computer)
"#;
        let names = list_with(&bridge, &format!("{fake}\n{LISTER}")).unwrap();
        assert_eq!(names, ["Notes", "สมุด"]);
    }
}
