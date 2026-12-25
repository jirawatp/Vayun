//! The stdio server runs in a child on Windows. Exercise the launcher with a
//! stand-in that waits on stdin, without starting Python, a desktop or a socket.
#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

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
