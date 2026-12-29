//! A closed launcher must never leave an orphan holding the pipes. Exercise both
//! launcher modes without starting a desktop or a socket.
#![cfg(windows)]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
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
fn standalone_mcp_has_no_gui_fallback() {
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

type Running = (Child, ChildStdin, BufReader<ChildStdout>);

fn native_shutdown(exe: &str) {
    let dir = tempfile::tempdir().unwrap();
    let (child, input, reader) = answering(exe, dir.path());
    check_shutdown(child, input, reader);
}

/// An MCP server that has answered its first request.
fn answering(exe: &str, home: &Path) -> Running {
    use std::io::Write;
    let mut child = isolated(exe, home)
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
    (child, input, reader)
}

/// The libraries that a process has loaded by now, in small letters.
fn libraries(process: u32) -> Vec<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
    };
    let mut names = Vec::new();
    // SAFETY: a structure of numbers, for which zero is a value.
    let mut entry: MODULEENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of_val(&entry) as u32;
    // SAFETY: the entry says its size and outlives the calls. The list is closed once, if there is one.
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, process);
        if list == INVALID_HANDLE_VALUE {
            return names;
        }
        let mut more = Module32FirstW(list, &mut entry);
        while more != 0 {
            let name = entry.szModule.iter().take_while(|unit| **unit != 0).copied();
            names.push(String::from_utf16_lossy(&name.collect::<Vec<_>>()).to_lowercase());
            more = Module32NextW(list, &mut entry);
        }
        CloseHandle(list);
    }
    names
}

#[test]
fn only_a_mode_with_a_screen_loads_the_libraries_of_the_screen() {
    let exe = env!("CARGO_BIN_EXE_vayun");
    let dir = tempfile::tempdir().unwrap();
    let screen = [
        "dwmapi.dll",
        "gdi32.dll",
        "ole32.dll",
        "oleaut32.dll",
        "powrprof.dll",
        "user32.dll",
        "wtsapi32.dll",
    ];
    let of = |child: &Child| {
        // A list is not to be had while the process loads something.
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            let loaded = libraries(child.id());
            if !loaded.is_empty() || Instant::now() > limit {
                return loaded;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    paced(|| {
        let (mut child, input, _reader) = answering(exe, dir.path());
        let loaded = of(&child);
        assert!(loaded.iter().any(|name| name == "kernel32.dll"), "{loaded:?}");
        // Only Microsoft's linker leaves them for later.
        if cfg!(target_env = "msvc") {
            assert!(!loaded.iter().any(|name| screen.contains(&name.as_str())), "{loaded:?}");
        }
        drop(input);
        assert!(child.wait().unwrap().success());
    });
    paced(|| {
        let mut child = isolated(exe, dir.path())
            .arg("--desktop-driver")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // It has not been spoken to yet, and has them all.
        let limit = Instant::now() + Duration::from_secs(20);
        let missing = loop {
            let loaded = of(&child);
            let missing: Vec<_> = screen.iter().filter(|name| !loaded.iter().any(|have| have == *name)).collect();
            if missing.is_empty() || Instant::now() > limit {
                break missing;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(missing.is_empty(), "{missing:?}");
        drop(child.stdin.take());
        child.wait().unwrap();
    });
}

fn check_shutdown(mut child: Child, input: ChildStdin, mut reader: BufReader<ChildStdout>) {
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
