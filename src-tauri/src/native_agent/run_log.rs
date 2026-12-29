//! A record on this PC of where one task's time went: one JSONL file per task, with the lines of run_log.py, so that
//! `scripts/run-times.py` reads both. Off unless `VAYUN_RUN_LOGS` names a folder.
//!
//! It holds times, kinds of steps, the model's name and how long a text was. It never holds the task, typed text, a
//! window's name or text, a title or a reason: no function here takes one. Writing never fails a task: a file that
//! cannot be written is given up.
use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const VARIABLE: &str = "VAYUN_RUN_LOGS";
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
/// A bound on the folder. The age is the usual limit.
const KEEP: usize = 2000;
/// Names looked at for old logs. The folder can be one with other files in it.
const MAX_NAMES: usize = 20_000;
/// A task has no bound on how often it is paused, its log has.
const MAX_LINES: usize = 10_000;

/// The folder a person named for timing logs. A task policy keeps none, whatever the folder says.
pub(super) fn folder(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if env("VAYUN_TASK_POLICY").is_some() {
        return None;
    }
    let named = env(VARIABLE)?.into_string().ok()?;
    let named = named.trim();
    if named.is_empty()
        || ["off", "0", "false", "no"]
            .iter()
            .any(|off| named.eq_ignore_ascii_case(off))
    {
        return None;
    }
    let below_home = |rest: &str| Some(dirs::home_dir()?.join(rest));
    match named.strip_prefix('~') {
        Some("") => below_home(""),
        Some(rest) if rest.starts_with(std::path::is_separator) => below_home(&rest[1..]),
        _ => Some(named.into()),
    }
}

/// One task's lines. Without a file it takes the same calls and writes nothing.
#[derive(Default)]
pub(super) struct RunLog(RefCell<Option<Run>>);

struct Run {
    file: File,
    started: Instant,
    lines: usize,
    model_calls: usize,
    step: Option<Step>,
    /// The steps of the checked plan that runs, with the reads that check them.
    plan: Option<Plan>,
    held: Option<&'static str>,
    /// The person pressed Resume. Voice says nothing here when it ends a hold.
    pressed: bool,
}

struct Step {
    kind: String,
    text: Option<usize>,
    started: Instant,
    planned: bool,
}

#[derive(Default)]
struct Plan {
    before: Duration,
    steps: Vec<(Step, Duration, Duration)>,
}

fn ms(time: Duration) -> f64 {
    (time.as_secs_f64() * 10_000.0).round() / 10.0
}

impl RunLog {
    /// A new file in the folder. Logs older than a week go first, and the oldest beyond the bound.
    pub(super) fn start(folder: Option<&Path>) -> Self {
        Self::start_with(folder, KEEP, SystemTime::now())
    }

    fn start_with(folder: Option<&Path>, keep: usize, now: SystemTime) -> Self {
        let run = folder.and_then(|folder| {
            let file = create(folder, keep, now)?;
            Some(Run {
                file,
                started: Instant::now(),
                lines: 0,
                model_calls: 0,
                step: None,
                plan: None,
                held: None,
                pressed: false,
            })
        });
        Self(RefCell::new(run))
    }

    fn with(&self, write: impl FnOnce(&mut Run) -> Option<()>) {
        let mut run = self.0.borrow_mut();
        if run.as_mut().is_some_and(|run| write(run).is_none()) {
            *run = None;
        }
    }

    pub(super) fn received(&self, words: &str, model: &str) {
        self.with(|run| {
            let model = if short(model) { model } else { "unknown" };
            run.mark(
                "task_received",
                json!({"query_len":words.chars().count(), "model":model}),
            )
        });
    }

    pub(super) fn steered(&self, words: &str) {
        self.with(|run| run.mark("steered", json!({"text_len":words.chars().count()})));
    }

    /// A request to the model that has ended, with or without an answer.
    pub(super) fn model_call(&self, sent: Instant, took: Duration) {
        self.with(|run| {
            run.close_step(sent)?;
            run.close_plan()?;
            run.model_calls += 1;
            let n = run.model_calls;
            run.mark_at(sent, "model_call_started", json!({"n":n}))?;
            run.mark_at(sent + took, "model_call_ended", json!({"n":n,"ms":ms(took)}))
        });
    }

    /// The desktop starts on an approved step. The next event of the task ends its time.
    pub(super) fn step(&self, kind: &str, text: Option<&str>, planned: bool) {
        self.with(|run| {
            let now = Instant::now();
            run.close_step(now)?;
            if !planned {
                run.close_plan()?;
            }
            let word = short(kind) && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
            run.step = Some(Step {
                kind: if word { kind.into() } else { "step".into() },
                text: text.map(|text| text.chars().count()),
                started: now,
                planned,
            });
            Some(())
        });
    }

    /// The step under way turned out to be this one.
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) fn step_is(&self, kind: &'static str) {
        self.with(|run| {
            if let Some(step) = &mut run.step {
                step.kind = kind.into();
            }
            Some(())
        });
    }

    /// The next `resumed` is the person's. Any other one is voice's.
    pub(super) fn pressed_resume(&self) {
        self.with(|run| {
            run.pressed = true;
            Some(())
        });
    }

    /// What the overlay is told, by its kind alone. `by` is who holds the task.
    pub(super) fn told(&self, kind: &str, by: Option<&'static str>) {
        let result = match kind {
            "done" => Some("answered"),
            "stopped" => Some("stopped"),
            "failed" => Some("failed"),
            "thinking" | "confirm" | "paused" | "resumed" | "guide" => None,
            _ => return,
        };
        self.with(|run| {
            run.close_step(Instant::now())?;
            if let Some(result) = result {
                run.end(result);
                return None;
            }
            match (kind, by) {
                // The same pause can be told again, with another reason.
                ("paused", Some(by)) if run.held != Some(by) => {
                    run.held = Some(by);
                    run.mark("paused", json!({"by":by}))
                }
                ("resumed", _) if run.held.take().is_some() => {
                    let by = if std::mem::take(&mut run.pressed) {
                        "resume_button"
                    } else {
                        "voice"
                    };
                    run.mark("resumed", json!({"by":by}))
                }
                _ => Some(()),
            }
        });
    }
}

/// A worker that goes away with its task stopped it.
impl Drop for RunLog {
    fn drop(&mut self) {
        if let Some(run) = self.0.get_mut() {
            run.end("stopped");
        }
    }
}

impl Run {
    fn mark(&mut self, event: &str, fields: Value) -> Option<()> {
        self.mark_at(Instant::now(), event, fields)
    }

    fn mark_at(&mut self, at: Instant, event: &str, fields: Value) -> Option<()> {
        if self.lines >= MAX_LINES && event != "run_ended" {
            return Some(());
        }
        self.lines += 1;
        let mut line = Map::new();
        line.insert("event".into(), json!(event));
        line.insert("t_ms".into(), json!(ms(at.saturating_duration_since(self.started))));
        if let Value::Object(fields) = fields {
            line.extend(fields);
        }
        // One write per line, so that a reader never sees half of one while the task runs.
        self.file
            .write_all(format!("{}\n", Value::Object(line)).as_bytes())
            .ok()
    }

    fn close_step(&mut self, now: Instant) -> Option<()> {
        let Some(step) = self.step.take() else {
            return Some(());
        };
        let took = now.saturating_duration_since(step.started);
        self.mark_at(now, "tool_call", json!({"name":step.kind,"ms":ms(took)}))?;
        if step.planned {
            let plan = self.plan.get_or_insert_default();
            // A plan has a bound of its own on its steps.
            if step.kind != "read" {
                plan.steps.push((step, took, Duration::ZERO));
            } else if let Some((_, _, check)) = plan.steps.last_mut() {
                *check += took;
            } else {
                plan.before += took;
            }
        }
        Some(())
    }

    fn close_plan(&mut self) -> Option<()> {
        let Some(plan) = self.plan.take() else {
            return Some(());
        };
        let steps: Vec<_> = plan
            .steps
            .iter()
            .map(|(step, execute, check)| {
                let mut line = json!({"kind":step.kind,"execute_ms":ms(*execute),"check_ms":ms(*check)});
                if let Some(len) = step.text {
                    line["text_len"] = json!(len);
                }
                line
            })
            .collect();
        self.mark("plan", json!({"before":{"tree_ms":ms(plan.before)},"steps":steps}))
    }

    fn end(&mut self, result: &str) {
        let written = self.close_step(Instant::now()).and_then(|()| self.close_plan());
        if written.is_some() {
            let _ = self.mark("run_ended", json!({"result":result}));
        }
    }
}

/// A name and not a sentence.
fn short(name: &str) -> bool {
    !name.is_empty() && name.len() <= 200 && !name.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn create(folder: &Path, keep: usize, now: SystemTime) -> Option<File> {
    let mut make = fs::DirBuilder::new();
    let mut open = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        make.mode(0o700);
        open.mode(0o600);
    }
    make.recursive(true).create(folder).ok()?;
    prune(folder, keep.saturating_sub(1), now.checked_sub(MAX_AGE)?)?;
    let part = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .subsec_nanos()
        % 1_000_000;
    let name = format!("{}-{}-{part:06}.jsonl", local_time()?, std::process::id());
    open.append(true).create_new(true).open(folder.join(name)).ok()
}

/// Only a file with the name of a run log is ever removed.
fn prune(folder: &Path, keep: usize, oldest: SystemTime) -> Option<()> {
    let mut runs: Vec<_> = fs::read_dir(folder)
        .ok()?
        .take(MAX_NAMES)
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok().filter(|name| own(name))?;
            // Not followed: a link is not a log.
            let meta = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((meta.modified().ok()?, name))
        })
        .collect();
    runs.sort();
    let extra = runs.len().saturating_sub(keep);
    for (n, (modified, name)) in runs.iter().enumerate() {
        if n < extra || *modified < oldest {
            // Another task may have removed it.
            let _ = fs::remove_file(folder.join(name));
        }
    }
    Some(())
}

/// `YYYYMMDD-HHMMSS-PID-NNNNNN.jsonl`
fn own(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jsonl") else {
        return false;
    };
    let parts: Vec<_> = stem.split('-').collect();
    let [date, time, pid, part] = parts[..] else {
        return false;
    };
    (date.len(), time.len(), part.len()) == (8, 6, 6)
        && !pid.is_empty()
        && parts.iter().all(|part| part.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(windows)]
fn local_time() -> Option<String> {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
    let mut now = SYSTEMTIME::default();
    // SAFETY: it only fills the structure behind this valid pointer, and cannot fail.
    unsafe { GetLocalTime(&mut now) };
    Some(format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    ))
}

#[cfg(unix)]
fn local_time() -> Option<String> {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let now: libc::time_t = now.as_secs().try_into().ok()?;
    // SAFETY: all fields of `tm` are numbers or a pointer that may be null.
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the call, which keeps neither.
    if unsafe { libc::localtime_r(&now, &mut parts) }.is_null() {
        return None;
    }
    Some(format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        parts.tm_year + 1900,
        parts.tm_mon + 1,
        parts.tm_mday,
        parts.tm_hour,
        parts.tm_min,
        parts.tm_sec
    ))
}

#[cfg(test)]
mod tests;
