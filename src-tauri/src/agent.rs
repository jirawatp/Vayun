//! Owns the bridge process: starts it when the app opens or on the first command, restarts it after it dies,
//! and reports a task the dead process left unfinished.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::backend::{AgentBackend, Invocation, ProcessBackend};
use crate::tracker::TaskTracker;

pub type Sink = Arc<dyn Fn(String) + Send + Sync>;
const VOICE_LOST: &str = r#"{"dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":"Voice stopped with the agent. Turn Cloud voice on again."}"#;
pub type ExitHook = Arc<dyn Fn() + Send + Sync>;

struct Running {
    backend: Box<dyn AgentBackend>,
    native: bool,
    alive: Arc<AtomicBool>,
    /// Whether cloud voice was turned on in this process, so that it can hear a sentence to its end.
    listens: bool,
}

impl Running {
    fn is_up(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn hears(&self) -> bool {
        self.listens && self.is_up()
    }
}

fn turns_voice_on(command: &serde_json::Value) -> bool {
    command["type"] == "set_live_voice" && command["on"] == true
}

pub struct Agent {
    invocation: Box<dyn Fn() -> Invocation + Send + Sync>,
    drive: Option<Box<dyn Fn() -> Option<Invocation> + Send + Sync>>,
    sink: Sink,
    tracker: Arc<Mutex<TaskTracker>>,
    running: Arc<Mutex<Option<Running>>>,
    pub(crate) duplex: Arc<crate::voice::duplex::Duplex>,
    /// Which bridge process is the current one; lines and exits from a replaced one are ignored.
    generation: Arc<AtomicU64>,
    /// Set when the bridge must be replaced once the task it is running is over.
    stale: AtomicBool,
    /// Called when the current bridge process exits or its output closes, after any failure it left is sent.
    exit_hook: Arc<Mutex<Option<ExitHook>>>,
}

impl Agent {
    pub fn new(invocation: impl Fn() -> Invocation + Send + Sync + 'static, sink: Sink) -> Self {
        Self {
            invocation: Box::new(invocation),
            drive: None,
            sink,
            tracker: Arc::new(Mutex::new(TaskTracker::default())),
            running: Arc::default(),
            duplex: Arc::default(),
            generation: Arc::new(AtomicU64::new(0)),
            stale: AtomicBool::new(false),
            exit_hook: Arc::new(Mutex::new(None)),
        }
    }

    /// Choose the Windows foreground backend once at task admission. No
    /// switching or replay while the current backend owns a live task.
    pub(crate) fn with_drive(mut self, route: impl Fn() -> Option<Invocation> + Send + Sync + 'static) -> Self {
        self.drive = Some(Box::new(route));
        self
    }

    /// Calls `hook` each time the current bridge process exits or closes its output.
    pub fn on_exit(&self, hook: ExitHook) {
        *self.exit_hook.lock().unwrap() = Some(hook);
    }

    pub fn send(&self, line: &str) {
        let command = serde_json::from_str::<serde_json::Value>(line).unwrap_or_default();
        // Closing an overlay can send voice-off before anything has run. Reply
        // exactly as an uninitialized voice session would, without starting one.
        // A running bridge must handle its own voice teardown and usage totals.
        if command["type"] == "set_live_voice"
            && command["on"] == false
            && !self.is_busy()
            && self.running.lock().unwrap().is_none()
        {
            (self.sink)(
                r#"{"dir":"event","type":"live_voice","on":false,"connected":false,"spent_usd":0.0,"reason":""}"#
                    .to_owned(),
            );
            return;
        }
        let opening = turns_voice_on(&command);
        if !self.is_busy() && self.stale.swap(false, Ordering::SeqCst) {
            self.replace(opening);
        }
        let idle = !self.is_busy();
        let route = idle
            && self.drive.is_some()
            && (opening || matches!(command["type"].as_str(), Some("drive" | "start" | "follow_up")));
        let native = if route && command["type"] == "drive" {
            self.drive.as_ref().and_then(|select| select())
        } else {
            None
        };
        if route
            && self
                .running
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|r| r.native != native.is_some())
        {
            self.replace(opening);
        }
        self.tracker.lock().unwrap().sent(line);
        let mut running = self.running.lock().unwrap();
        // Only the bridge that heard a sentence's first words gets the rest of it.
        if command["early"] == true && !running.as_ref().is_some_and(Running::hears) {
            drop(running);
            return self.withdraw();
        }
        if let Err(error) = self.ensure_running(&mut running, || native.unwrap_or_else(|| (self.invocation)())) {
            return self.fail(&format!("Couldn't start the agent: {error}"));
        }
        if let Some(started) = running.as_mut() {
            started.listens |= opening;
            if let Err(error) = started.backend.send(line) {
                drop(running);
                self.fail(&format!("Couldn't reach the agent: {error}"));
            }
        }
    }

    /// Starts the bridge if none runs and `ready` accepts how, so that it is up before the first command. A failure
    /// is only logged: the next command tries again and reports it.
    pub fn start(&self, ready: impl FnOnce(&Invocation) -> bool) {
        // Finding the key may take seconds, so it is done before the lock that saving the settings waits for.
        let generation = self.generation.load(Ordering::SeqCst);
        let invocation = (self.invocation)();
        if !ready(&invocation) {
            return;
        }
        let mut running = self.running.lock().unwrap();
        if self.generation.load(Ordering::SeqCst) != generation {
            return; // started or replaced meanwhile: this invocation may have old settings
        }
        if let Err(error) = self.ensure_running(&mut running, || invocation) {
            diagnostic!("Vayun: couldn't start the agent early: {error}");
        }
    }

    fn ensure_running(
        &self,
        running: &mut Option<Running>,
        invocation: impl FnOnce() -> Invocation,
    ) -> std::io::Result<()> {
        if !running.as_ref().is_some_and(Running::is_up) {
            *running = None;
            *running = Some(self.spawn(&invocation())?);
        }
        Ok(())
    }

    /// Gives a line to the bridge that runs now, if one does; starts none. For news the core alone has, such as
    /// Private mode being chosen while a task keeps the old bridge.
    pub fn tell_if_running(&self, line: &str) -> std::io::Result<()> {
        let mut running = self.running.lock().unwrap();
        if let Some(started) = running.as_mut().filter(|r| r.is_up()) {
            return started.backend.send(line);
        }
        // A future bridge reads the saved settings at startup. A busy one must receive them now.
        if self.is_busy() {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }

    /// True while a task the bridge was given has not ended.
    pub fn is_busy(&self) -> bool {
        self.tracker.lock().unwrap().is_busy()
    }

    /// Ends the bridge so that the next task uses new settings, for example a new model.
    /// A task that is running is left to finish on the bridge it started on.
    pub fn restart(&self) {
        if self.is_busy() {
            self.stale.store(true, Ordering::SeqCst);
        } else {
            self.replace(false);
        }
    }

    fn replace(&self, opening: bool) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        // Keep a pending click for the new process. Never re-arm a request revoked by close or Private.
        let lost = if opening { self.duplex.stop_device() } else { self.duplex.stop() };
        if lost {
            (self.sink)(VOICE_LOST.to_owned());
        }
        self.stale.store(false, Ordering::SeqCst);
        *self.running.lock().unwrap() = None;
    }

    fn fail(&self, reason: &str) {
        if let Some(event) = self.tracker.lock().unwrap().failure(reason) {
            (self.sink)(event);
        }
    }

    fn withdraw(&self) {
        if let Some(event) = self.tracker.lock().unwrap().withdrawal() {
            (self.sink)(event);
        }
    }

    fn spawn(&self, invocation: &Invocation) -> std::io::Result<Running> {
        let alive = Arc::new(AtomicBool::new(true));
        let mine = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let current = self.generation.clone();
        let (sink, tracker) = (self.sink.clone(), self.tracker.clone());
        let running = Arc::downgrade(&self.running);
        let generation = current.clone();
        let write: crate::voice::duplex::SendLine = Arc::new(move |line| {
            if let Some(running) = running.upgrade() {
                let mut slot = running.lock().unwrap();
                if generation.load(Ordering::Acquire) == mine {
                    if let Some(child) = slot.as_mut().filter(|r| r.alive.load(Ordering::Acquire)) {
                        let _ = child.backend.send(line);
                    }
                }
            }
        });
        let duplex = self.duplex.clone();
        let on_line = move |line: String| {
            if current.load(Ordering::SeqCst) == mine {
                if duplex.receive(&line, write.clone()) {
                    return;
                }
                tracker.lock().unwrap().received(&line);
                sink(line);
            }
        };
        let (sink, tracker, flag) = (self.sink.clone(), self.tracker.clone(), alive.clone());
        let current = self.generation.clone();
        let hook = self.exit_hook.clone();
        let duplex = self.duplex.clone();
        let on_exit = move || {
            flag.store(false, Ordering::SeqCst);
            if current.load(Ordering::SeqCst) != mine {
                return;
            }
            if duplex.stop() {
                sink(VOICE_LOST.to_owned());
            }
            let failure = tracker.lock().unwrap().failure("The agent stopped unexpectedly");
            if let Some(event) = failure {
                sink(event);
            }
            let hook = hook.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook();
            }
        };
        let backend: Box<dyn AgentBackend> = if crate::native_agent::selected(invocation) {
            Box::new(crate::native_agent::Backend::start(invocation, on_line, on_exit)?)
        } else {
            Box::new(ProcessBackend::spawn(invocation, on_line, on_exit)?)
        };
        Ok(Running {
            backend,
            native: crate::native_agent::selected(invocation),
            alive,
            listens: false,
        })
    }
}

/// A Windows release must never embed or launch Python from the developer's checkout.
/// A missing installation should point to the missing runtime, not a different interpreter.
pub fn bridge_dir(resources: Option<PathBuf>) -> PathBuf {
    if let Ok(dir) = std::env::var("VAYUN_BRIDGE_DIR") {
        return PathBuf::from(dir);
    }
    let bundled = resources.map(|dir| without_verbatim_prefix(dir).join("bridge"));
    #[cfg(all(windows, not(debug_assertions)))]
    {
        bundled.unwrap_or_else(|| {
            let exe = std::env::current_exe().expect("the path of the running Windows application");
            without_verbatim_prefix(exe).with_file_name("bridge")
        })
    }
    #[cfg(any(not(windows), debug_assertions))]
    match bundled {
        Some(dir) if dir.join("runtime").is_dir() => dir,
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("bridge"),
    }
}

/// The path without Windows' `\\?\` prefix, which the app's resource folder comes with (Tauri canonicalizes the
/// executable's path). Every program the bridge starts inherits that prefix through the runtime's own path, and the
/// computer-use driver, a .NET Framework program, cannot start from such a path ("Illegal characters in path"). Kept
/// when the plain form would not be a path Windows reads as the same file: not a drive or a share, or MAX_PATH or
/// longer.
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    const MAX_PATH: usize = 260;
    let Some(text) = path.to_str() else { return path };
    let plain = match text.strip_prefix(r"\\?\") {
        Some(rest) if matches!(rest.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic()) => {
            rest.to_string()
        }
        // The first four bytes are ASCII, so `rest[4..]` starts on a character.
        Some(rest) if rest.len() > 4 && rest.as_bytes()[..4].eq_ignore_ascii_case(b"UNC\\") => {
            format!(r"\\{}", &rest[4..])
        }
        _ => return path,
    };
    if plain.len() >= MAX_PATH {
        return path;
    }
    PathBuf::from(plain)
}

#[cfg(test)]
mod bridge_dir_tests {
    use super::*;

    #[cfg(any(not(windows), debug_assertions))]
    fn checkout_bridge() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("bridge")
    }

    #[test]
    fn an_app_with_a_bundled_runtime_uses_it_even_beside_a_checkout() {
        let resources = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(resources.path().join("bridge").join("runtime")).unwrap();
        assert_eq!(
            bridge_dir(Some(resources.path().to_path_buf())),
            resources.path().join("bridge")
        );
    }

    #[test]
    fn the_resource_folder_loses_the_verbatim_prefix_the_driver_cannot_start_from() {
        let plain = |text: &str| without_verbatim_prefix(PathBuf::from(text));
        assert_eq!(
            plain(r"\\?\C:\Users\me\AppData\Local\Vayun"),
            PathBuf::from(r"C:\Users\me\AppData\Local\Vayun")
        );
        assert_eq!(
            plain(r"\\?\UNC\server\share\Vayun"),
            PathBuf::from(r"\\server\share\Vayun")
        );
        // Paths without the prefix, and prefixed ones with no plain equivalent, stay as they are.
        for kept in [
            r"C:\Program Files\Vayun",
            "/Applications/Vayun.app/Contents/Resources",
            r"\\?\Volume{0b1c2d3e-0000-0000-0000-100000000000}\Vayun",
        ] {
            assert_eq!(plain(kept), PathBuf::from(kept));
        }
        let long = format!(r"\\?\C:\{}", "a".repeat(260));
        assert_eq!(plain(&long), PathBuf::from(&long));
    }

    #[cfg(windows)]
    #[test]
    fn a_canonicalized_resource_folder_gives_a_bridge_without_the_prefix() {
        let resources = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(resources.path().join("bridge").join("runtime")).unwrap();
        let canonical = std::fs::canonicalize(resources.path()).unwrap();
        assert!(canonical.to_str().unwrap().starts_with(r"\\?\"));
        assert!(!bridge_dir(Some(canonical)).to_str().unwrap().starts_with(r"\\?\"));
    }

    #[cfg(any(not(windows), debug_assertions))]
    #[test]
    fn an_app_without_a_bundled_runtime_uses_the_checkout() {
        let resources = tempfile::tempdir().unwrap();
        assert_eq!(bridge_dir(Some(resources.path().to_path_buf())), checkout_bridge());
        assert_eq!(bridge_dir(None), checkout_bridge());
    }

    #[cfg(all(windows, not(debug_assertions)))]
    #[test]
    fn a_windows_release_without_a_runtime_stays_in_its_own_folder() {
        let resources = tempfile::tempdir().unwrap();
        assert_eq!(
            bridge_dir(Some(resources.path().to_owned())),
            resources.path().join("bridge")
        );
        let exe = without_verbatim_prefix(std::env::current_exe().unwrap());
        assert_eq!(bridge_dir(None), exe.with_file_name("bridge"));
    }
}

#[test]
fn a_live_update_never_starts_a_bridge_or_succeeds_for_an_unreachable_task() {
    let agent = Agent::new(|| panic!("unexpected startup"), Arc::new(|_| panic!("unexpected event")));
    agent.tell_if_running("{}").unwrap();
    agent.tracker.lock().unwrap().sent(r#"{"dir":"command","type":"drive","task":"t1"}"#);
    let error = agent.tell_if_running("{}").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    assert!(agent.is_busy());
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    const START: &str = r#"{"dir":"command","type":"start","task":"t1","text":"x","mode":"act"}"#;
    const WAIT: Duration = Duration::from_secs(5);

    fn shell(script: &'static str) -> impl Fn() -> Invocation + Send + Sync {
        move || Invocation {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: "/".into(),
            env: vec![],
        }
    }

    fn agent(script: &'static str) -> (Agent, mpsc::Receiver<String>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        (
            Agent::new(
                shell(script),
                Arc::new(move |line| tx.lock().unwrap().send(line).unwrap()),
            ),
            rx,
        )
    }

    #[test]
    fn passes_lines_both_ways() {
        let (agent, rx) = agent("read line; echo \"$line\"; sleep 5");
        agent.send(START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
    }

    #[test]
    fn replacing_a_stale_bridge_keeps_only_the_new_request_for_the_microphone() {
        let (agent, rx) = agent(r#"read line; echo '{"dir":"event","type":"voice_ready"}'; read line; echo "$line"; sleep 1"#);
        agent.stale.store(true, Ordering::SeqCst);
        agent.duplex.request();
        agent.send(r#"{"dir":"command","type":"set_live_voice","on":true}"#);
        // No real device in tests: the new request got as far as the permission check.
        let line = rx.recv_timeout(WAIT).unwrap();
        assert!(line.contains("voice_device_failed"), "{line}");
    }

    #[test]
    fn a_bridge_that_dies_mid_task_is_reported_as_a_failure() {
        let (agent, rx) = agent("read line; exit 1");
        agent.send(START);
        let event: serde_json::Value = serde_json::from_str(&rx.recv_timeout(WAIT).unwrap()).unwrap();
        assert_eq!(
            (event["type"].as_str(), event["task"].as_str()),
            (Some("failed"), Some("t1"))
        );
        assert_eq!(event["reason"], "The agent stopped unexpectedly");
    }

    #[test]
    fn the_exit_hook_runs_when_the_bridge_exits_even_with_no_task_running() {
        let (agent, _rx) = agent("read line; exit 0");
        let (tx, exits) = mpsc::channel();
        let tx = Mutex::new(tx);
        agent.on_exit(Arc::new(move || tx.lock().unwrap().send(()).unwrap()));
        agent.send(r#"{"dir":"command","type":"set_mode","mode":"act"}"#);
        exits.recv_timeout(WAIT).unwrap();
    }

    #[test]
    fn a_bridge_that_cannot_start_is_reported_as_a_failure() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let missing = || Invocation {
            program: "/no/such/python".into(),
            args: vec![],
            cwd: "/".into(),
            env: vec![],
        };
        let agent = Agent::new(missing, Arc::new(move |line| tx.lock().unwrap().send(line).unwrap()));
        agent.send(START);
        let event: serde_json::Value = serde_json::from_str(&rx.recv_timeout(WAIT).unwrap()).unwrap();
        assert!(event["reason"]
            .as_str()
            .unwrap()
            .starts_with("Couldn't start the agent"));
    }

    const DONE: &str = r#"{"dir":"event","type":"done","task":"t1","summary":"","steps":0}"#;

    #[test]
    fn a_replaced_bridge_ending_late_does_not_fail_the_new_task() {
        // The shell's own child keeps the old output open after the shell is killed.
        let (agent, rx) = agent(
            "read line; echo \"$line\"; echo '{\"dir\":\"event\",\"type\":\"done\",\"task\":\"t1\",\"summary\":\"\",\"steps\":0}'; sleep 4",
        );
        agent.send(START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), DONE);
        agent.restart();
        let next = START.replace("t1", "t2");
        agent.send(&next);
        let deadline = std::time::Instant::now() + Duration::from_millis(1500);
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(line) => assert!(!(line.contains("failed") && line.contains("t2")), "{line}"),
                Err(_) => break,
            }
        }
    }

    /// Prints its process id, then echoes every line it is sent.
    const ECHO: &str = "echo \"pid $$\"; while read line; do echo \"$line\"; done";

    #[test]
    fn a_restart_during_a_task_leaves_the_task_running() {
        let (agent, rx) = agent(ECHO);
        agent.send(START);
        let first = rx.recv_timeout(WAIT).unwrap();
        assert!(first.starts_with("pid "), "{first}");
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
        agent.restart();
        let pause = r#"{"dir":"command","type":"pause","task":"t1"}"#;
        agent.send(pause);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), pause, "the running bridge was replaced");
        assert!(agent.is_busy());
    }

    #[test]
    fn a_running_drive_task_gets_the_saved_input_settings_on_its_own_bridge() {
        let (agent, rx) = agent(ECHO);
        let drive = START.replace("start", "drive");
        agent.send(&drive);
        assert_eq!(echoed(&rx), drive);
        let line = include_str!("../../protocol/fixtures.jsonl")
            .lines()
            .find(|line| line.contains("\"input_settings\""))
            .unwrap();
        agent.tell_if_running(line).unwrap();
        agent.restart();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), line);
        assert!(agent.is_busy());
        let pause = r#"{"dir":"command","type":"pause","task":"t1"}"#;
        agent.send(pause);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), pause);
    }

    #[test]
    fn a_restart_during_a_task_takes_effect_once_the_task_is_over() {
        let (agent, rx) = agent(ECHO);
        agent.send(START);
        let first = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
        agent.restart();
        // The echo bridge ends the task by sending the ending back.
        agent.send(DONE);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), DONE);
        assert!(!agent.is_busy());
        let next = START.replace("t1", "t2");
        agent.send(&next);
        let second = rx.recv_timeout(WAIT).unwrap();
        assert!(second.starts_with("pid ") && second != first, "{first} then {second}");
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), next);
    }

    const VOICE_ON: &str = r#"{"dir":"command","type":"set_live_voice","on":true}"#;
    const EARLY: &str = r#"{"dir":"command","type":"follow_up","task":"t1","text":"type the","early":true}"#;

    /// The next line that is not a new bridge's own greeting.
    fn echoed(rx: &mpsc::Receiver<String>) -> String {
        rx.iter().find(|line| !line.starts_with("pid ")).unwrap()
    }

    #[test]
    fn the_bridge_that_listens_takes_the_first_words_of_a_sentence() {
        let (agent, rx) = agent(ECHO);
        for line in [VOICE_ON, EARLY] {
            agent.send(line);
            assert_eq!(echoed(&rx), line);
        }
        assert!(agent.is_busy());
    }

    #[test]
    fn a_bridge_that_did_not_hear_the_sentence_begin_never_gets_its_first_words() {
        let mode = r#"{"dir":"command","type":"set_mode","mode":"act"}"#;
        let voice_off = r#"{"dir":"command","type":"set_live_voice","on":false}"#;
        // The overlay sends a follow-up's mode first, and that starts the new bridge.
        for before in [&[][..], &[mode][..], &[voice_off][..]] {
            let (agent, rx) = agent(ECHO);
            for line in [VOICE_ON, START] {
                agent.send(line);
                assert_eq!(echoed(&rx), line);
            }
            agent.restart();
            agent.send(DONE);
            assert_eq!(echoed(&rx), DONE);
            for line in before {
                agent.send(line);
                assert_eq!(echoed(&rx), *line);
            }
            agent.send(EARLY);
            let ended: serde_json::Value = serde_json::from_str(&echoed(&rx)).unwrap();
            assert_eq!(ended, serde_json::json!({"dir": "event", "type": "stopped", "task": "t1", "withdrawn": true}));
            assert!(!agent.is_busy());
            agent.send(START);
            assert_eq!(echoed(&rx), START, "the whole sentence said again runs");
        }
    }

    #[test]
    fn a_restart_when_idle_replaces_the_bridge_at_once() {
        let (agent, rx) = agent(ECHO);
        let line = r#"{"dir":"command","type":"set_mode","mode":"dry"}"#;
        agent.send(line);
        let first = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), line);
        agent.restart();
        agent.send(line);
        let second = rx.recv_timeout(WAIT).unwrap();
        assert!(second.starts_with("pid ") && second != first, "{first} then {second}");
    }

    #[test]
    fn a_bridge_started_early_takes_the_first_command() {
        let (agent, rx) = agent(ECHO);
        agent.start(|_| true);
        let early = rx.recv_timeout(WAIT).unwrap();
        assert!(early.starts_with("pid "), "{early}");
        agent.start(|_| true);
        agent.send(START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START, "a second bridge was started");
    }

    #[test]
    fn an_early_start_that_fails_shows_nothing_and_the_first_command_tries_again() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let tries = AtomicU64::new(0);
        let echo = shell(ECHO);
        let missing_once = move || {
            let mut invocation = echo();
            if tries.fetch_add(1, Ordering::SeqCst) == 0 {
                invocation.program = "/no/such/python".into();
            }
            invocation
        };
        let agent = Agent::new(
            missing_once,
            Arc::new(move |line| tx.lock().unwrap().send(line).unwrap()),
        );
        agent.start(|_| true);
        assert!(rx.try_recv().is_err());
        agent.send(START);
        assert!(rx.recv_timeout(WAIT).unwrap().starts_with("pid "));
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
    }

    #[test]
    fn a_start_after_a_restart_runs_a_new_bridge_before_any_command() {
        let (agent, rx) = agent(ECHO);
        agent.start(|_| true);
        let first = rx.recv_timeout(WAIT).unwrap();
        agent.restart();
        agent.start(|_| true);
        let second = rx.recv_timeout(WAIT).unwrap();
        assert!(second.starts_with("pid ") && second != first, "{first} then {second}");
    }

    #[test]
    fn a_start_after_a_restart_during_a_task_leaves_the_task_running() {
        let (agent, rx) = agent(ECHO);
        agent.send(START);
        rx.recv_timeout(WAIT).unwrap();
        rx.recv_timeout(WAIT).unwrap();
        agent.restart();
        agent.start(|_| true);
        let pause = r#"{"dir":"command","type":"pause","task":"t1"}"#;
        agent.send(pause);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), pause, "the running bridge was replaced");
    }

    #[test]
    fn an_early_start_that_is_not_ready_leaves_the_start_to_the_first_command() {
        let (agent, rx) = agent(ECHO);
        agent.start(|_| false);
        assert!(agent.running.lock().unwrap().is_none());
        agent.send(START);
        assert!(rx.recv_timeout(WAIT).unwrap().starts_with("pid "));
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
    }

    #[test]
    fn settings_saved_while_an_early_start_looks_up_the_key_neither_wait_nor_get_the_old_bridge() {
        let (agent, _rx) = agent(ECHO);
        agent.start(|_| {
            // As save_settings does, on another thread: both take the lock on the running bridge.
            agent.tell_if_running("{}").unwrap();
            agent.restart();
            true
        });
        assert!(
            agent.running.lock().unwrap().is_none(),
            "a bridge with the old settings was started"
        );
    }

    #[test]
    fn a_dead_bridge_is_started_again_for_the_next_command() {
        let (agent, rx) = agent("read line; echo \"$line\"; exit 0");
        agent.send(START);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), START);
        let _failure = rx.recv_timeout(WAIT).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let again = START.replace("t1", "t2");
        agent.send(&again);
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), again);
    }
}
