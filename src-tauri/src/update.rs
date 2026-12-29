//! Whether a newer release exists, and where this system downloads it. It never installs anything.

use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SendError, Sender};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

pub const LATEST_RELEASE: &str = "https://api.github.com/repos/jirawatp/Vayun/releases/latest";
/// How often a check is due, and how often the watcher wakes to see whether one is.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub every: Duration,
    /// Short, because the wait counts only time awake while the gap counts wall-clock time.
    pub tick: Duration,
}

pub const DAILY: Timing = Timing {
    every: Duration::from_secs(86_400),
    tick: Duration::from_secs(3_600),
};
const LINK_PREFIX: &str = "https://github.com/jirawatp/Vayun/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    /// Reads `1.2.3` or `v1.2.3`; anything else, pre-release tags included, is `None`.
    pub fn parse(text: &str) -> Option<Version> {
        let number = |part: &str| part.bytes().all(|b| b.is_ascii_digit()).then(|| part.parse().ok()).flatten();
        let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
        let version = Version {
            major: number(parts.next()?)?,
            minor: number(parts.next()?)?,
            patch: number(parts.next()?)?,
        };
        parts.next().is_none().then_some(version)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    MacOs,
    Windows,
    Linux,
}

impl Os {
    pub fn current() -> Os {
        match std::env::consts::OS {
            "macos" => Os::MacOs,
            "windows" => Os::Windows,
            _ => Os::Linux,
        }
    }

    /// The installer's name on a release, as `.github/workflows/build.yml` uploads it.
    pub fn asset_name(self) -> &'static str {
        match self {
            Os::MacOs => "Vayun-macOS.dmg",
            Os::Windows => "Vayun-Windows-setup.exe",
            Os::Linux => "Vayun-Linux.deb",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
}

/// The parts of a GitHub release this check reads.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub html_url: String,
    pub assets: Vec<Asset>,
}

/// A newer release and the page or file to open for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Update {
    pub version: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckError {
    #[error("no release is published yet")]
    NoRelease,
    #[error("GitHub answered {0}")]
    Status(u16),
    /// `code` is curl's exit code, when curl ran.
    #[error("could not reach GitHub: {detail}")]
    Network { code: Option<i32>, detail: String },
    #[error("could not read GitHub's answer: {0}")]
    BadReply(String),
}

/// Remembers the last failure, so a check that keeps failing the same way is logged once.
#[derive(Debug, Default)]
pub struct Failures {
    last: Option<CheckError>,
}

impl Failures {
    /// The failure to log for this check's result, or `None` when it worked or failed as the last one did.
    pub fn note(&mut self, result: &Result<Option<Update>, CheckError>) -> Option<CheckError> {
        let now = result.as_ref().err().cloned();
        let fresh = now.clone().filter(|error| !self.last.as_ref().is_some_and(|last| same_failure(last, error)));
        self.last = now;
        fresh
    }
}

impl Failures {
    fn log_new(&mut self, host: &dyn Host, result: &Result<Option<Update>, CheckError>) {
        if let Some(error) = self.note(result) {
            host.log(&error);
        }
    }
}

/// Network failures are the same when curl's exit code is; their text has timings in it.
fn same_failure(a: &CheckError, b: &CheckError) -> bool {
    match (a, b) {
        (CheckError::Network { code: x, .. }, CheckError::Network { code: y, .. }) => x == y,
        _ => a == b,
    }
}

/// Whether `every` has passed on the wall clock since the last check; a clock set back counts as due.
pub fn due(last: Option<SystemTime>, now: SystemTime, every: Duration) -> bool {
    match last {
        None => true,
        Some(last) => now.duration_since(last).map_or(true, |gap| gap >= every),
    }
}

/// The newer release for this system, or `None` when this version is the latest.
pub fn newer(current: Version, release: &Release, os: Os) -> Result<Option<Update>, CheckError> {
    let latest = Version::parse(&release.tag_name)
        .ok_or_else(|| CheckError::BadReply(format!("the tag {:?} is not a version", release.tag_name)))?;
    if latest <= current {
        return Ok(None);
    }
    let url = release
        .assets
        .iter()
        .find(|asset| asset.name == os.asset_name())
        .map_or(&release.html_url, |asset| &asset.browser_download_url);
    if !url.starts_with(LINK_PREFIX) {
        return Err(CheckError::BadReply(format!("the link {url:?} is not on GitHub")));
    }
    Ok(Some(Update {
        version: release.tag_name.clone(),
        url: url.clone(),
    }))
}

/// One GET request: the HTTP status and the body.
pub trait Fetch {
    fn get(&self, url: &str) -> Result<(u16, String), CheckError>;
}

pub fn check(fetch: &dyn Fetch, current: Version, os: Os) -> Result<Option<Update>, CheckError> {
    let release: Release = match fetch.get(LATEST_RELEASE)? {
        (200, body) => serde_json::from_str(&body).map_err(|e| CheckError::BadReply(e.to_string()))?,
        (404, _) => return Err(CheckError::NoRelease),
        (status, _) => return Err(CheckError::Status(status)),
    };
    newer(current, &release, os)
}

/// What the watcher needs from the app around it.
pub trait Host {
    /// The Settings switch "Check for updates".
    fn checks_on(&self) -> bool;
    fn now(&self) -> SystemTime;
    /// Called when the update to show changes; `None` hides it.
    fn show(&self, update: Option<Update>);
    fn log(&self, error: &CheckError);
}

/// Checks at once and on every nudge, otherwise when a check is due, until the nudge sender is dropped.
pub fn watch(host: &dyn Host, fetch: &dyn Fetch, current: Version, os: Os, nudges: &Receiver<()>, timing: Timing) {
    let mut failures = Failures::default();
    let mut shown = None;
    let mut last = None;
    loop {
        let now = host.now();
        let found = match host.checks_on() {
            false => None,
            true if due(last, now, timing.every) => {
                last = Some(now);
                let result = check(fetch, current, os);
                failures.log_new(host, &result);
                result.unwrap_or_else(|_| shown.clone())
            }
            true => shown.clone(),
        };
        if found != shown {
            host.show(found.clone());
            shown = found;
        }
        match nudges.recv_timeout(timing.tick) {
            Ok(()) => last = None,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Wakes the watcher when the switch changed. An error means the watcher has stopped.
pub fn nudge_on_change(nudge: &Sender<()>, was_on: bool, is_on: bool) -> Result<(), SendError<()>> {
    match was_on == is_on {
        true => Ok(()),
        false => nudge.send(()),
    }
}

/// Asks the system's curl, which bounds the request with its own timeout.
pub struct Curl;

impl Fetch for Curl {
    fn get(&self, url: &str) -> Result<(u16, String), CheckError> {
        let mut command = Command::new("curl");
        command
            .args(["--silent", "--show-error", "--location", "--max-time", "20"])
            .args(["--user-agent", "Vayun-update-check"])
            .args(["--header", "Accept: application/vnd.github+json"])
            .args(["--write-out", "\n%{http_code}", url])
            .stdin(Stdio::null());
        hide_console(&mut command);
        let output = command.output().map_err(|e| CheckError::Network {
            code: None,
            detail: format!("curl: {e}"),
        })?;
        if !output.status.success() {
            return Err(CheckError::Network {
                code: output.status.code(),
                detail: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        split_status(&String::from_utf8_lossy(&output.stdout))
            .ok_or_else(|| CheckError::BadReply("curl printed no status".into()))
    }
}

/// Splits curl's output, the body then a line with the status its `--write-out` adds.
pub fn split_status(output: &str) -> Option<(u16, String)> {
    let (body, status) = output.rsplit_once('\n')?;
    Some((status.trim().parse().ok()?, body.to_string()))
}

/// Opens a release link in the default browser.
pub fn open_link(url: &str) -> std::io::Result<()> {
    let mut command = match Os::current() {
        Os::MacOs => Command::new("open"),
        Os::Windows => {
            let mut command = Command::new("rundll32");
            command.arg("url.dll,FileProtocolHandler");
            command
        }
        Os::Linux => Command::new("xdg-open"),
    };
    hide_console(&mut command);
    let mut child = command.arg(url).stdin(Stdio::null()).spawn()?;
    let url = url.to_string();
    std::thread::spawn(move || match child.wait() {
        Ok(status) if status.success() => {}
        Ok(status) => diagnostic!("Vayun: opening {url} failed: {status}"),
        Err(error) => diagnostic!("Vayun: opening {url} failed: {error}"),
    });
    Ok(())
}

// A console program started by a GUI program gets a console window of its own unless this flag is set.
#[cfg(windows)]
fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_command: &mut Command) {}
