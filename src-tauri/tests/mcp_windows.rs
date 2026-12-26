//! A closed launcher must never leave an orphan holding the pipes. Exercise both
//! launcher modes without starting Python, a desktop or a socket.
#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

// Both tests share the same launch schedule even under a parallel test harness.
// Measure the gap from exit so a slow launch cannot consume the wait.
fn paced<T>(run: impl FnOnce() -> T) -> T {
    static LAST_EXIT: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST_EXIT.lock().unwrap();
    if let Some(end) = *last {
        std::thread::sleep(Duration::from_secs(30).saturating_sub(end.elapsed()));
    }
    let result = run();
    *last = Some(Instant::now());
    result
}

fn isolated(exe: &str, home: &Path) -> Command {
    let mut command = Command::new(exe);
    command.env_clear();
    for key in ["PATH", "SYSTEMROOT", "WINDIR"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .current_dir(home)
        .env("VAYUN_HOME", home)
        .env("VAYUN_BRIDGE_DIR", home.join("no-bridge"))
        .env("VAYUN_MCP_FILE", home.join("no-app"));
    command
}

#[test]
fn a_non_unicode_mcp_argument_cannot_start_the_desktop() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    let arguments = [OsString::from("--mcp"), OsString::from_wide(&[0xd800])];
    assert_eq!(vayun_lib::mcp_mode::launch(&arguments), Some(2));
}

#[test]
fn killing_native_mcp_releases_stdout_while_stdin_is_open() {
    paced(|| native_shutdown(env!("CARGO_BIN_EXE_vayun")));
}

#[cfg(feature = "mcp-launcher")]
#[test]
fn standalone_mcp_has_no_gui_or_bridge_fallback() {
    let launcher = env!("CARGO_BIN_EXE_vayun-mcp");
    paced(|| native_shutdown(launcher));
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| paced(|| isolated(launcher, dir.path()).args(args).output().unwrap());
    for args in [
        &[][..],
        &["--doctor"],
        &["--mcp", "--print-config", "--tools", "drive"],
        &["--mcp", "--tools", "invalid"],
    ] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
    let output = run(&["--mcp", "--print-config"]);
    assert!(output.status.success());
    let config = String::from_utf8(output.stdout).unwrap();
    assert!(config.contains("vayun-mcp.exe"));
    assert!(config.contains("[mcp_servers.vayun]"));
    assert!(config.contains("Claude Code:") && config.contains("Cursor (mcp.json):"));
}

fn native_shutdown(exe: &str) {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let mut child = isolated(exe, dir.path())
        .arg("--mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    input
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n")
        .unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&line).unwrap(),
        serde_json::json!({"jsonrpc":"2.0","id":1,"result":{}})
    );
    check_shutdown(child, input, reader);
}

fn check_shutdown(
    mut child: std::process::Child,
    input: std::process::ChildStdin,
    mut reader: BufReader<std::process::ChildStdout>,
) {
    let mut line = String::new();
    child.kill().unwrap();
    child.wait().unwrap();
    let (tx, rx) = mpsc::channel();
    let output = std::thread::spawn(move || tx.send(reader.read_line(&mut line)).unwrap());
    let eof = rx.recv_timeout(Duration::from_secs(3));
    // Release any unexpected reader even if the regression returns.
    drop(input);
    output.join().unwrap();
    assert!(matches!(eof, Ok(Ok(0))), "orphaned stdio server still holds stdout");
}
