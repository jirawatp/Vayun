//! Approved, one-shot actions against an observed foreground window. No app
//! launch, activation, clipboard, element lookup or whole-desktop capture.
use serde_json::Value;
use std::path::Path;
use std::sync::{atomic::AtomicBool, Arc};

#[cfg(windows)]
mod driver;
#[cfg(windows)]
mod win32;

#[cfg(windows)]
use driver::Driver;
#[cfg(windows)]
use win32::{Foreground, Guard};

#[cfg(windows)]
use serde_json::json;
#[cfg(windows)]
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, &'static str>;

pub(super) struct Desktop {
    #[cfg(windows)]
    path: std::path::PathBuf,
    #[cfg(windows)]
    driver: Option<Driver>,
    #[cfg(windows)]
    last_start: Option<Instant>,
    #[cfg(windows)]
    seen: Option<Observation>,
}

impl Desktop {
    pub(super) fn new(bridge: &Path) -> Self {
        #[cfg(not(windows))]
        let _ = bridge;
        Self {
            #[cfg(windows)]
            path: bridge.join(
                "runtime/Lib/site-packages/computer_use/_resources/os_adapter/windows/.build/computer-use-driver.exe",
            ),
            #[cfg(windows)]
            driver: None,
            #[cfg(windows)]
            last_start: None,
            #[cfg(windows)]
            seen: None,
        }
    }

    /// Time the actual protocol without inspecting a window. No target,
    /// capture, execute, user-provided path, or credential is accepted here.
    #[cfg(windows)]
    pub(super) fn probe() -> Result<()> {
        use std::io::{self, BufRead, Read, Write};
        const FAILED: &str = "Driver benchmark failed.";
        let exe = std::env::current_exe().map_err(|_| FAILED)?;
        let root = exe.parent().ok_or(FAILED)?.join("bridge");
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut driver = Driver::connect(&Self::new(&root).path, &cancelled, false)?;
        let mut input = io::stdin().lock();
        let mut output = io::stdout().lock();
        let mut send = |data: &[u8]| output.write_all(data).and_then(|_| output.flush()).map_err(|_| FAILED);
        send(b"ready\n")?;
        for _ in 0..=64 {
            let mut line = String::new();
            if input.by_ref().take(8).read_line(&mut line).map_err(|_| FAILED)? == 0 {
                return Ok(());
            }
            if !matches!(line.as_str(), "read\n" | "read\r\n") {
                return Err(FAILED);
            }
            driver.empty_read(&cancelled)?;
            send(b"ok\n")?;
        }
        Err(FAILED)
    }

    pub(super) fn supports(action: &Value) -> bool {
        #[cfg(any(windows, test))]
        {
            protocol::Action::parse(action).is_ok()
        }
        #[cfg(not(any(windows, test)))]
        {
            let _ = action;
            false
        }
    }

    #[cfg(not(windows))]
    pub(super) fn perform(&mut self, _: &Value, _: &Arc<AtomicBool>) -> Result<Vec<Value>> {
        Err("This native desktop adapter requires Windows.")
    }
}

#[cfg(any(windows, test))]
mod protocol;
#[cfg(windows)]
use protocol::{Action, Dispatch, Image, Input, STALE};

#[cfg(windows)]
struct Observation {
    window: Foreground,
    app: Option<String>,
    binding: Value,
    image: Image,
    captured: Instant,
}

#[cfg(windows)]
fn check_cancel(cancelled: &AtomicBool) -> Result<()> {
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return Err("Desktop operation cancelled.");
    }
    Ok(())
}

#[cfg(windows)]
impl Desktop {
    fn connect(&mut self, cancelled: &Arc<AtomicBool>) -> Result<&mut Driver> {
        if self.driver.is_none() {
            if self.last_start.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
                return Err("Desktop driver was stopped. Wait 30 seconds before requesting another read.");
            }
            check_cancel(cancelled)?;
            self.last_start = Some(Instant::now());
            self.driver = Some(Driver::start(&self.path, cancelled)?);
        }
        self.driver.as_mut().ok_or(STALE)
    }

    pub(super) fn perform(&mut self, action: &Value, cancelled: &Arc<AtomicBool>) -> Result<Vec<Value>> {
        // No retry on partial/unknown dispatch. Each input consumes a read,
        // even on validation failure or cancellation.
        let seen = self.seen.take();
        check_cancel(cancelled)?;
        let parsed = Action::parse(action)?;
        let result = match parsed {
            Action::List => Ok(vec![json!({"type":"text", "text":format!(
                "Only the foreground application is available: {}", Foreground::get()?.app
            )})]),
            Action::Read(app) => self.read(Foreground::get()?, app, cancelled),
            Action::Write(app, input) => {
                let previous = seen.ok_or("Input requires a fresh approved window read.")?;
                if previous.app.as_deref() != app {
                    return Err("The input app differs from the last approved read.");
                }
                self.write(previous, app, input, cancelled)
            }
        };
        if self.driver.as_ref().is_some_and(|d| d.retired) {
            self.driver = None;
        }
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            self.seen = None;
            self.driver = None;
            return Err("Desktop operation cancelled. Read again before continuing.");
        }
        result
    }

    fn read(&mut self, window: Foreground, app: Option<&str>, cancel: &Arc<AtomicBool>) -> Result<Vec<Value>> {
        let driver = self.connect(cancel)?;
        let binding = driver.resolve(&window, app, cancel)?;
        window.check()?;
        let captured = Instant::now();
        let (image, png) = driver.capture(&binding, cancel)?;
        window.check()?;
        window.check_geometry(&image)?;
        check_cancel(cancel)?;
        let coordinates = match app {
            Some(_) => "Use the same app name and image pixel coordinates.".to_owned(),
            None => {
                let [left, top, width, height] = image.rect;
                format!("Desktop rectangle ({left}, {top}), {width} x {height}. Use absolute desktop pixels, or read with an app name first.")
            }
        };
        let label = format!(
            "Foreground app {}. Window image {} x {}. {coordinates} Read again after input.",
            window.app, image.width, image.height
        );
        self.seen = Some(Observation {
            window,
            app: app.map(str::to_owned),
            binding,
            image,
            captured,
        });
        // Move the encoded pixels into the result without another full clone.
        let mut block = json!({"type":"image", "mimeType":"image/png"});
        block["data"] = Value::String(png);
        Ok(vec![json!({"type":"text", "text":label}), block])
    }

    fn write(
        &mut self,
        seen: Observation,
        app: Option<&str>,
        input: Input<'_>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        Image::fresh(seen.captured)?;
        let driver = self.driver.as_mut().ok_or(STALE)?;
        let guard = Guard::arm(seen.window, seen.captured, cancel)?;
        // A consent click may have occurred after observation. Only accept
        // the same focused window and identical pixels after approval. Any
        // further input during these checks invalidates the action.
        let target = driver.resolve(&guard.window, app, cancel)?;
        if target != seen.binding {
            return Err("The window binding changed since the approved read. Read it again.");
        }
        guard.check_window()?;
        let (image, _) = driver.capture(&target, cancel)?;
        if !image.matches(&seen.image) {
            return Err("Window pixels or geometry changed since the approved read. Read it again.");
        }
        match image.intent(target, input, app.is_some())? {
            Dispatch::Move(point) => guard.with_point(Some(point)).move_pointer(cancel)?,
            Dispatch::Driver(intent, point) => driver.dispatch(intent, guard.with_point(point), cancel)?,
        }
        Ok(vec![
            json!({"type":"text","text":"Input dispatched. Read the window again to verify its effect."}),
        ])
    }
}
