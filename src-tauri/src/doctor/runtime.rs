//! The packaged Windows interpreter is needed only for its own dependency
//! checks. Never pass it the task model, a key, a policy or an endpoint.
use super::{line, render_local_model, Invocation, Line, LocalModel, Status, PROBE_TIMEOUT};
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

const LIMIT: usize = 16 * 1024;
const UNAVAILABLE: &str = "Could not verify the installed runtime.";
const IMPORT_FAILURE: &str = "A required agent module did not load.";
const DRIVER_FAILURE: &str = "The agent's native helper is not usable.";
pub(super) type Result = std::result::Result<Option<LocalModel>, &'static str>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Imports,
    Local,
}

pub(super) fn packaged(dir: &Path) -> bool {
    !dir.join(".venv").is_dir()
}

pub(super) fn unknown_local() -> Line {
    line(
        "local_model",
        Status::Warn,
        "Fast local model: availability could not be verified.".into(),
        None,
    )
}

pub(super) fn status_line(result: Result) -> Line {
    match result {
        Ok(Some(found)) => render_local_model(&found, false),
        _ => unknown_local(),
    }
}

fn command(dir: &Path, background: bool, scope: Scope, var: impl Fn(&str) -> Option<OsString>) -> Command {
    let spec = Invocation::runtime_probe(dir, scope == Scope::Local);
    let mut cmd = spec.command();
    cmd.env_clear();
    for name in [
        "SYSTEMROOT",
        "WINDIR",
        "SYSTEMDRIVE",
        "COMSPEC",
        "TEMP",
        "TMP",
        "LOCALAPPDATA",
        "APPDATA",
        "USERPROFILE",
        "HOME",
        "PATH",
        "PROCESSOR_ARCHITECTURE",
        "PROCESSOR_ARCHITEW6432",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "NUMBER_OF_PROCESSORS",
        "PATHEXT",
        "VAYUN_AGENT",
        "VAYUN_LOCATE",
        "VAYUN_LOCATE_BACKEND",
        "VAYUN_LOCATE_DEVICE",
        "VAYUN_LOCATE_WEIGHTS",
        "VAYUN_SCREEN_STREAM",
        "HF_HOME",
        "HF_HUB_CACHE",
    ] {
        if let Some(value) = var(name) {
            cmd.env(name, value);
        }
    }
    cmd.env("VAYUN_BACKGROUND_INPUT", if background { "1" } else { "0" })
        .env("HF_HUB_OFFLINE", "1")
        .env("OTEL_SDK_DISABLED", "true")
        // This process verifies imports and capabilities. Loading NumPy
        // must not allocate a worker pool sized for the whole machine.
        .env("OPENBLAS_NUM_THREADS", "1")
        .env("OMP_NUM_THREADS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    cmd
}

fn read_output(out: impl Read) -> Option<Vec<u8>> {
    let mut data = Vec::with_capacity(1024);
    out.take(LIMIT as u64 + 1).read_to_end(&mut data).ok()?;
    (data.len() <= LIMIT).then_some(data)
}

fn parse(scope: Scope, success: bool, data: &[u8]) -> Result {
    if !success || data.len() > LIMIT {
        return Err(UNAVAILABLE);
    }
    let mut reply = crate::mcp_native::parse_json(data).ok_or(UNAVAILABLE)?;
    let fields = reply.as_object_mut().ok_or(UNAVAILABLE)?;
    let expected = if scope == Scope::Imports { "imports" } else { "local" };
    if fields.len() != 3 || fields.get("scope").is_none_or(|v| v != expected) {
        return Err(UNAVAILABLE);
    }
    let local = fields.remove("local_model").ok_or(UNAVAILABLE)?;
    let problem = fields.get("runtime").ok_or(UNAVAILABLE)?;
    if !problem.is_null() {
        // Never reflect a traceback, CLI text or provider data in the report.
        return Err(if problem == DRIVER_FAILURE {
            DRIVER_FAILURE
        } else {
            IMPORT_FAILURE
        });
    }
    if local.is_null() {
        return Ok(None);
    }
    let info = local.as_object().ok_or(UNAVAILABLE)?;
    if info.len() != 5 || !info.contains_key("reason") || !info.contains_key("stream") {
        return Err(UNAVAILABLE);
    }
    let model: LocalModel = serde_json::from_value(local).map_err(|_| UNAVAILABLE)?;
    if model.watch_and_click && !model.locate {
        return Err(UNAVAILABLE);
    }
    for text in [&model.reason, &model.stream].into_iter().flatten() {
        if text.len() > 2048 || text.chars().any(char::is_control) || text.contains("://") {
            return Err(UNAVAILABLE);
        }
    }
    Ok(Some(model))
}

pub(super) fn inspect(dir: &Path, background: bool, scope: Scope) -> Result {
    use std::sync::mpsc;
    use std::time::Duration;
    if !dir.is_absolute() || !packaged(dir) {
        return Err(UNAVAILABLE);
    }
    let check = match scope {
        Scope::Imports => super::native::DriverCheck::Contents,
        Scope::Local => super::native::DriverCheck::Manifest,
    };
    super::native::driver(dir, check).ok_or(DRIVER_FAILURE)?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let mut child = command(dir, background, scope, |key| std::env::var_os(key))
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    #[cfg(windows)]
    let _job = crate::bridge_job::attach_or_stop(&mut child).map_err(|_| UNAVAILABLE)?;
    let (tx, rx) = mpsc::sync_channel(1);
    // Drain concurrently so a full pipe cannot block exit. The fixed size
    // and one deadline bound both a chatty import and a hung descendant.
    let result = (|| {
        let out = child.stdout.take().ok_or(UNAVAILABLE)?;
        std::thread::Builder::new()
            .name("vayun-runtime".into())
            .spawn(move || {
                let _ = tx.send(read_output(out));
            })
            .map_err(|_| UNAVAILABLE)?;
        let bytes = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| UNAVAILABLE)?
            .ok_or(UNAVAILABLE)?;
        loop {
            if Instant::now() >= deadline {
                return Err(UNAVAILABLE);
            }
            if let Some(exit) = child.try_wait().map_err(|_| UNAVAILABLE)? {
                return parse(scope, exit.success(), &bytes);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests;
