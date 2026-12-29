//! An app opened from the Dock or Explorer does not see variables set in a shell profile.
//! The key variable is looked up in the login shell once, when it is not already set.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};
#[cfg(not(windows))]
use std::{
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[cfg(unix)]
pub const MARKER: &str = "__VAYUN_VALUE__";

/// The value a shell printed after the marker, ignoring anything its profile printed before.
#[cfg(unix)]
pub fn value_after_marker(output: &str) -> Option<String> {
    let (_, value) = output.rsplit_once(MARKER)?;
    let value = value.trim_end_matches(['\r', '\n']);
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(unix)]
pub fn is_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// How long a login shell may take to start before it is given up on.
#[cfg(unix)]
pub const SHELL_TIMEOUT: Duration = Duration::from_secs(4);

/// What the login shell said about each variable, asked at most once per run of the app.
#[derive(Default)]
pub struct ShellCache {
    seen: Mutex<HashMap<String, Option<String>>>,
}

impl ShellCache {
    pub fn get(&self, name: &str, fetch: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        if let Some(known) = self.seen.lock().unwrap().get(name) {
            return known.clone();
        }
        let value = fetch(name);
        self.seen.lock().unwrap().insert(name.to_string(), value.clone());
        value
    }
}

static CACHE: OnceLock<ShellCache> = OnceLock::new();

/// What `recheck` found last. It wins over this process's environment, which is as old as the process.
static RECHECKED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// Reads these variables again where the person sets them: the login shell, or on Windows the user's and the system's
/// variables. Returns whether any value is new. A variable that is gone there still counts until the app restarts.
pub fn recheck(names: &[&str]) -> bool {
    recheck_with(names, &lookup, &set_now, &RECHECKED)
}

fn recheck_with(
    names: &[&str],
    known: &(dyn Fn(&str) -> Option<String> + Sync),
    fetch: &(dyn Fn(&str) -> Option<String> + Sync),
    found: &Mutex<BTreeMap<String, String>>,
) -> bool {
    // Side by side: each may start a login shell, which can take seconds.
    let fresh: Vec<(&str, String)> = std::thread::scope(|scope| {
        let asked: Vec<_> = names
            .iter()
            .map(|name| scope.spawn(move || fetch(name).filter(|now| known(name).as_ref() != Some(now)).map(|now| (*name, now))))
            .collect();
        asked.into_iter().filter_map(|thread| thread.join().ok().flatten()).collect()
    });
    let changed = !fresh.is_empty();
    found.lock().unwrap().extend(fresh.into_iter().map(|(name, value)| (name.to_string(), value)));
    changed
}

/// The variable from the environment, or else from the person's login shell.
pub fn lookup(name: &str) -> Option<String> {
    if let Some(value) = RECHECKED.lock().unwrap().get(name) {
        return Some(value.clone());
    }
    if let Ok(value) = std::env::var(name) {
        if !value.is_empty() {
            return Some(value);
        }
    }
    CACHE.get_or_init(ShellCache::default).get(name, &from_login_shell)
}

/// Runs a program and returns what it printed, or `None` if it fails or outlives the timeout.
#[cfg(not(windows))]
pub fn run_with_timeout(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut command = Command::new(program);
    command.args(args);
    output_within(command, timeout)
}

/// Everything `output` holds. Bytes that are not UTF-8 are replaced: a program may print window titles in another
/// encoding, and one such byte must not lose the lines around it.
#[cfg(not(windows))]
fn text_of(mut output: impl Read) -> String {
    let mut bytes = Vec::new();
    let _ = output.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Runs `command` and returns what it printed, or `None` if it fails or outlives the timeout.
#[cfg(not(windows))]
pub fn output_within(mut command: Command, timeout: Duration) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || text_of(stdout));
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return reader.join().ok(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(unix)]
fn from_login_shell(name: &str) -> Option<String> {
    if !is_variable_name(name) {
        return None;
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let script = format!("printf '%s%s' '{MARKER}' \"${name}\"");
    value_after_marker(&run_with_timeout(&shell, &["-ilc", &script], SHELL_TIMEOUT)?)
}

#[cfg(not(unix))]
fn from_login_shell(_name: &str) -> Option<String> {
    None
}

/// The variable as it is set now, whenever this process started.
#[cfg(unix)]
fn set_now(name: &str) -> Option<String> {
    from_login_shell(name)
}

/// The variable as it is set now, whenever this process started: the user's, or else the system's.
#[cfg(windows)]
fn set_now(name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    const SYSTEM: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
    registry_text(HKEY_CURRENT_USER, "Environment", name).or_else(|| registry_text(HKEY_LOCAL_MACHINE, SYSTEM, name))
}

/// A text value in the registry, with the variables in it expanded; none when it is missing or empty.
#[cfg(windows)]
fn registry_text(root: windows_sys::Win32::System::Registry::HKEY, key: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name) = (wide(key), wide(name));
    // The longest value a Windows environment variable can have.
    let mut value = vec![0u16; 32_768];
    let mut bytes = (value.len() * 2) as u32;
    // SAFETY: both names end in a zero, and `bytes` is the size of `value`, which outlives the call.
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&value[..value.iter().position(|unit| *unit == 0)?]);
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recheck_keeps_only_values_that_are_new() {
        let known = |name: &str| (name != "NEW").then(|| "old".to_string());
        let now = |name: &str| match name {
            "GONE" => None,
            "SAME" => Some("old".to_string()),
            _ => Some("fresh".to_string()),
        };
        let found = Mutex::new(BTreeMap::new());
        assert!(!recheck_with(&["GONE", "SAME"], &known, &now, &found));
        assert!(recheck_with(&["GONE", "SAME", "CHANGED", "NEW"], &known, &now, &found));
        let kept = found.into_inner().unwrap();
        let kept: Vec<(&str, &str)> = kept.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
        assert_eq!(kept, [("CHANGED", "fresh"), ("NEW", "fresh")]);
    }

    #[cfg(windows)]
    #[test]
    fn reads_the_systems_variables_as_they_are_set_now() {
        assert_eq!(set_now("OS").as_deref(), Some("Windows_NT"));
        // Kept as "%SystemRoot%" in the registry.
        assert!(set_now("windir").is_some_and(|dir| !dir.contains('%')));
        assert_eq!(set_now("VAYUN_NO_SUCH_VARIABLE"), None);
    }

    #[cfg(unix)]
    #[test]
    fn reads_the_value_after_the_marker() {
        assert_eq!(
            value_after_marker("motd noise\n__VAYUN_VALUE__abc123"),
            Some("abc123".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn trims_a_trailing_line_break() {
        assert_eq!(value_after_marker("__VAYUN_VALUE__abc\n"), Some("abc".into()));
    }

    #[cfg(unix)]
    #[test]
    fn an_empty_value_is_none() {
        assert_eq!(value_after_marker("__VAYUN_VALUE__"), None);
    }

    #[cfg(unix)]
    #[test]
    fn output_without_the_marker_is_none() {
        assert_eq!(value_after_marker("zsh: command not found"), None);
    }

    #[test]
    fn asks_the_shell_once_per_variable() {
        let calls = std::cell::Cell::new(0);
        let cache = ShellCache::default();
        let fetch = |_: &str| {
            calls.set(calls.get() + 1);
            Some("value".to_string())
        };
        assert_eq!(cache.get("OPENROUTER_API_KEY", &fetch), Some("value".into()));
        assert_eq!(cache.get("OPENROUTER_API_KEY", &fetch), Some("value".into()));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn remembers_that_a_variable_is_missing() {
        let calls = std::cell::Cell::new(0);
        let cache = ShellCache::default();
        let fetch = |_: &str| {
            calls.set(calls.get() + 1);
            None
        };
        cache.get("X", &fetch);
        cache.get("X", &fetch);
        assert_eq!(calls.get(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn gives_up_on_a_shell_that_takes_too_long() {
        let started = std::time::Instant::now();
        let output = run_with_timeout("/bin/sh", &["-c", "sleep 5"], std::time::Duration::from_millis(200));
        assert_eq!(output, None);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[cfg(unix)]
    #[test]
    fn returns_what_a_quick_shell_printed() {
        let output = run_with_timeout("/bin/sh", &["-c", "printf hi"], std::time::Duration::from_secs(5));
        assert_eq!(output.as_deref(), Some("hi"));
    }

    #[cfg(not(windows))]
    #[test]
    fn output_in_another_code_page_keeps_the_lines_that_can_be_read() {
        // A window title in Windows-1252 ("Résumé"), then the list the caller looks for.
        let printed: &[u8] = b"R\xe9sum\xe9 - Word\n[\"Mail\", \"Notes\"]\n";
        let text = text_of(printed);
        assert_eq!(text.lines().last(), Some("[\"Mail\", \"Notes\"]"));
    }

    #[cfg(unix)]
    #[test]
    fn only_variable_names_are_put_into_the_shell_command() {
        assert!(is_variable_name("OPENROUTER_API_KEY"));
        assert!(!is_variable_name("X; rm -rf ~"));
        assert!(!is_variable_name(""));
        assert!(!is_variable_name("1ABC"));
    }
}
