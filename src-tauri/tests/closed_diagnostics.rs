//! A desktop launcher can exit before the overlay or an MCP client. The same
//! diagnostics are used in the overlay when a remote start arrives too late.
use std::process::{Command, Stdio};

#[test]
fn losing_the_launchers_stderr_reader_does_not_crash_the_process() {
    // This usage error exercises the real executable before GUI or bridge setup.
    let mut command = Command::new(env!("CARGO_BIN_EXE_vayun"));
    command.args(["--mcp", "--print-config", "extra"]).stdin(Stdio::null());
    let normal = command.output().unwrap();
    assert_eq!(normal.status.code(), Some(2));
    assert!(!normal.stderr.is_empty());
    assert!(normal.stdout.is_empty());

    // Keep Windows executable launches apart, including the failure path.
    #[cfg(windows)]
    std::thread::sleep(std::time::Duration::from_secs(30));
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let orphaned = command.stderr(writer).output().unwrap();
    assert_eq!(orphaned.status.code(), Some(2));
    assert!(orphaned.stdout.is_empty());
}
