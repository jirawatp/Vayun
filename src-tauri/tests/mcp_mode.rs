//! The installed command serves stdio without consulting the checkout's Python.

use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(unix)]
mod common;

const APP: &str = env!("CARGO_BIN_EXE_vayun");

fn fake_bridge() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir
        .path()
        .join(".venv")
        .join(if cfg!(windows) { "Scripts" } else { "bin" });
    std::fs::create_dir_all(&bin).unwrap();
    #[cfg(unix)]
    common::write_script(&bin.join("python"), "#!/bin/sh\ntouch invoked\nexit 7\n");
    // A stale checkout with an unusable interpreter must not affect MCP.
    #[cfg(windows)]
    std::fs::write(bin.join("python.exe"), b"not an executable").unwrap();
    dir
}

fn app(exe: &str, bridge: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(exe);
    command.env_clear();
    for key in ["PATH", "SYSTEMROOT", "WINDIR", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    command
        .current_dir(bridge)
        .args(arguments)
        .env("VAYUN_BRIDGE_DIR", bridge)
        .env("VAYUN_HOME", bridge)
        .env("VAYUN_MCP_FILE", bridge.join("no-app.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn discovery(exe: &str, arguments: &[&str], expected: &[&str]) {
    let bridge = fake_bridge();
    let mut child = app(exe, bridge.path(), arguments).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for frame in [
        json!({"jsonrpc":"2.0","id":1,"method":"ping"}),
        json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{
            "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"offline","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}),
    ] {
        writeln!(input, "{frame}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(!bridge.path().join("invoked").exists());
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let replies: Vec<Value> = stdout.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0], json!({"jsonrpc":"2.0","id":1,"result":{}}));
    assert_eq!(replies[1]["id"], 2);
    assert_eq!(replies[1]["result"]["serverInfo"]["name"], "vayun");
    assert_eq!(replies[2]["id"], 3);
    let tools = replies[2]["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(names, expected);
}

#[test]
fn the_app_serves_both_tool_sets_on_the_callers_pipes_without_python() {
    discovery(
        APP,
        &["--mcp"],
        &[
            "begin",
            "observe",
            "act",
            "run_plan",
            "finish",
            "run_task",
            "set_mode",
            "task_status",
            "stop",
        ],
    );
}

#[cfg(unix)]
#[test]
fn both_tool_filters_use_native_stdio() {
    discovery(
        APP,
        &["--mcp", "--tools", "drive"],
        &["begin", "observe", "act", "run_plan", "finish", "task_status", "stop"],
    );
    discovery(
        APP,
        &["--mcp", "--tools=handoff"],
        &["run_task", "set_mode", "task_status", "stop"],
    );
}

#[cfg(all(unix, feature = "mcp-launcher"))]
#[test]
fn standalone_launcher_uses_the_same_native_handoff_tools() {
    discovery(
        env!("CARGO_BIN_EXE_vayun-mcp"),
        &["--mcp", "--tools=handoff"],
        &["run_task", "set_mode", "task_status", "stop"],
    );
}

#[cfg(unix)]
#[test]
fn print_config_prints_this_binarys_entries_without_starting_the_server() {
    let bridge = tempfile::tempdir().unwrap();
    let output = app(APP, bridge.path(), &["--mcp", "--print-config"]).output().unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let printed = String::from_utf8(output.stdout).unwrap();
    let executable = Path::new(APP).canonicalize().unwrap();
    assert!(
        printed.contains(&format!("claude mcp add vayun -- {} --mcp", executable.display())),
        "{printed}"
    );
    assert!(printed.contains("[mcp_servers.vayun]"), "{printed}");
    assert!(printed.contains("tool_timeout_sec = 600"), "{printed}");
    assert!(printed.contains("\"mcpServers\""), "{printed}");
    assert!(
        printed.contains(&format!("\"command\": \"{}\"", executable.display())),
        "{printed}"
    );
}

#[cfg(unix)]
#[test]
fn print_config_with_other_arguments_ends_with_a_usage_error_without_starting_the_server() {
    let bridge = fake_bridge();
    let output = app(APP, bridge.path(), &["--mcp", "--print-config", "--tools", "drive"])
        .output()
        .unwrap();
    assert!(!bridge.path().join("invoked").exists());
    assert_eq!(output.status.code(), Some(2));
    assert!(
        output.stdout.is_empty(),
        "stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("--print-config takes no other arguments"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn an_argument_that_is_not_unicode_ends_with_a_usage_error() {
    use std::os::unix::ffi::OsStrExt;
    let bridge = fake_bridge();
    let status = app(APP, bridge.path(), &["--mcp"])
        .arg(std::ffi::OsStr::from_bytes(b"--tools=\xff"))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
    assert!(!bridge.path().join("invoked").exists());
}
