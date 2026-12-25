//! A closed launcher must never leave an orphan holding the pipes. Exercise both
//! launcher modes without starting Python, a desktop or a socket.
#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[cfg(not(feature = "native-mcp-drive"))]
#[test]
fn killing_the_mcp_launcher_also_ends_the_server_even_if_stdin_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let scripts = dir.path().join(".venv/Scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    let stub = dir.path().join("standin.rs");
    std::fs::write(
        &stub,
        r#"
fn main() {
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), ["-m", "openskydive_bridge.mcp_server"]);
    println!("ready");
    std::io::stdin().read_line(&mut String::new()).unwrap();
    std::process::exit(7);
}
"#,
    )
    .unwrap();
    let built = Command::new("rustc")
        .arg(stub)
        .arg("-o")
        .arg(scripts.join("python.exe"))
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(built.success());
    let mut launcher = Command::new(env!("CARGO_BIN_EXE_vayun"));
    launcher.arg("--mcp").env("VAYUN_BRIDGE_DIR", dir.path());
    let normal = launcher.output().unwrap();
    assert_eq!(normal.status.code(), Some(7));
    let mut child = launcher.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    // Child::wait closes its stdin. Keep the writing end alive independently.
    let input = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "ready");
    check_shutdown(child, input, reader);
}

#[cfg(feature = "native-mcp-drive")]
#[test]
fn killing_native_mcp_releases_stdout_while_stdin_is_open() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_vayun"))
        .arg("--mcp")
        .env("VAYUN_BRIDGE_DIR", dir.path().join("missing"))
        .env("VAYUN_MCP_FILE", dir.path().join("missing.json"))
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
    // Release the stand-in even if the regression returns.
    drop(input);
    output.join().unwrap();
    assert!(matches!(eof, Ok(Ok(0))), "orphaned stdio server still holds stdout");
}
