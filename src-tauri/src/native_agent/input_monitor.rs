//! Drive is single-owner. Follow the desktop's last-input counter only during
//! an active foreground task. No hooks, key values, or permanent watcher.
use super::{session::Engine, Invocation, Message};
use std::cell::Cell;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(250);
const RETIRE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
enum Phase {
    Off,
    Armed(u32),
    #[cfg(any(windows, test))]
    Dispatch {
        prior: u32,
        stationary: Option<[i32; 2]>,
    },
    Interrupted,
}

// A single monitor on the backend thread spans the session, desktop and
// transport. The latter can check input even while waiting for driver I/O.
thread_local! {
    static PHASE: Cell<Phase> = const { Cell::new(Phase::Off) };
    // Whether the approved step under way may have sent input. Set just before
    // the driver can act and cleared only when its writer refused to.
    static SENT: Cell<bool> = const { Cell::new(false) };
}

#[cfg(all(windows, not(test)))]
fn last_input() -> Option<u32> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut last = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: The sized output record lives to the end of the call.
    (unsafe { GetLastInputInfo(&mut last) } != 0).then_some(last.dwTime)
}

#[cfg(all(windows, not(test)))]
fn cursor() -> Option<[i32; 2]> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetPhysicalCursorPos};
    let mut point = POINT::default();
    // SAFETY: Windows writes two coordinates to the supplied stack object.
    (unsafe { GetPhysicalCursorPos(&mut point) } != 0).then_some([point.x, point.y])
}

#[cfg(all(not(windows), not(test)))]
fn last_input() -> Option<u32> {
    None
}

#[cfg(test)]
use tests::{cursor, last_input};

fn arm(active: bool) {
    if !active {
        PHASE.set(Phase::Off);
    } else if matches!(PHASE.get(), Phase::Off) {
        PHASE.set(last_input().map_or(Phase::Interrupted, Phase::Armed));
    }
}

pub(super) fn armed() -> bool {
    matches!(PHASE.get(), Phase::Armed(_))
}

/// The pipe writer has no thread-local monitor. Only allow it to compare
/// the desktop's input counter with the tick approved by the worker.
#[cfg(windows)]
pub(super) fn observed_tick() -> Option<u32> {
    match PHASE.get() {
        Phase::Armed(tick) => Some(tick),
        _ => None,
    }
}

#[cfg(windows)]
pub(super) fn unchanged(tick: u32) -> bool {
    last_input() == Some(tick)
}

pub(super) fn interrupted() -> bool {
    let changed = match PHASE.get() {
        Phase::Off => false,
        Phase::Interrupted => true,
        // Equality, not timestamp ordering: the counter wraps and may regress.
        Phase::Armed(tick) => last_input() != Some(tick),
        #[cfg(any(windows, test))]
        Phase::Dispatch { stationary, .. } => stationary.is_some_and(|at| cursor() != Some(at)),
    };
    if changed {
        PHASE.set(Phase::Interrupted);
    }
    changed
}

#[cfg(any(windows, test))]
pub(super) fn before_dispatch() -> Result<(), &'static str> {
    if interrupted() {
        return Err("Manual input detected or input state unavailable.");
    }
    Ok(())
}

pub(super) fn begin_step() {
    SENT.set(false);
}

/// In doubt the answer is yes.
pub(super) fn may_have_sent() -> bool {
    SENT.get()
}

#[cfg(any(windows, test))]
pub(super) fn dispatching() {
    SENT.set(true);
}

/// The last check before the driver refused, so nothing reached it.
#[cfg(any(windows, test))]
pub(super) fn withheld() {
    SENT.set(false);
}

/// Start the own-input interval immediately before execute. Preparation and
/// cleanup stay monitored. The driver's own guard still checks the target
/// and input counter when the command reaches its writer.
#[cfg(any(windows, test))]
pub(super) fn dispatch_sent(pointer: bool) -> Result<(), &'static str> {
    before_dispatch()?;
    dispatching();
    if let Phase::Armed(prior) = PHASE.get() {
        let stationary = if pointer {
            None
        } else if let Some(at) = cursor() {
            Some(at)
        } else {
            PHASE.set(Phase::Interrupted);
            withheld();
            return Err("Pointer position unavailable.");
        };
        PHASE.set(Phase::Dispatch { prior, stationary });
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub(super) fn after_dispatch(success: bool) {
    if let Phase::Dispatch { prior, .. } = PHASE.get() {
        if !interrupted() {
            // Do not attribute an unexpected input to a failed dispatch.
            let tick = if success { last_input() } else { Some(prior) };
            PHASE.set(tick.map_or(Phase::Interrupted, Phase::Armed));
        }
    }
}

pub(super) struct Monitor {
    enabled: bool,
    last_command: Instant,
}

impl Monitor {
    pub(super) fn new(config: &Invocation) -> Self {
        arm(false);
        Self {
            enabled: !config.args.iter().any(|s| s == "--no-pause-on-input"),
            last_command: Instant::now(),
        }
    }

    fn watch(&self, engine: &Engine<impl Fn(String)>, answering: bool) -> bool {
        let active = cfg!(any(windows, test)) && self.enabled && engine.watching_input(answering);
        arm(active);
        active
    }

    /// A poll must never extend the driver's existing idle lifetime.
    pub(super) fn timeout(&self, engine: &Engine<impl Fn(String)>) -> Option<Duration> {
        self.activity_timeout(engine)
            .into_iter()
            .chain(engine.approval_timeout())
            .min()
    }

    // Waiting for permission disarms desktop polling. The mailbox can still
    // wake once at the approval deadline without watching the user's input.
    fn activity_timeout(&self, engine: &Engine<impl Fn(String)>) -> Option<Duration> {
        let active = self.watch(engine, false);
        let wake = if engine.has_driver() {
            let idle = RETIRE.saturating_sub(self.last_command.elapsed());
            Some(if active { POLL.min(idle) } else { idle })
        } else {
            active.then_some(POLL).or_else(|| engine.demo_timeout())
        };
        wake.into_iter().chain(engine.plan_timeout()).min()
    }

    pub(super) fn poll(&self, engine: &mut Engine<impl Fn(String)>) {
        if interrupted() {
            engine.pause_for_input();
            arm(false);
        }
        if engine.has_driver() && self.last_command.elapsed() >= RETIRE {
            engine.retire_driver();
        }
        let now = Instant::now();
        let adrift = engine.adrift();
        engine.expire_approval(now);
        engine.advance_plan(now);
        engine.advance_demo(now);
        engine.settle_after_poll(adrift);
    }

    pub(super) fn accept(&mut self, engine: &mut Engine<impl Fn(String)>, message: Message) {
        let kind = message.command["type"].as_str().unwrap_or_default();
        if kind == "input_settings" {
            self.enabled = message.command["pause_on_input"].as_bool().unwrap_or(self.enabled);
        }
        // Ignore the press that answered a prompt. Resume watching before
        // the answer is executed. A queued resume cannot clear a new pause.
        self.watch(engine, kind == "answer");
        if interrupted() {
            engine.pause_for_input();
            arm(false);
            if matches!(kind, "resume" | "pause") {
                return;
            }
        }
        engine.accept(message.command, &message.cancelled);
        if interrupted() {
            engine.pause_for_input();
            arm(false);
        }
        if engine.has_driver() {
            self.last_command = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    thread_local! {
        static INPUT: Cell<Option<u32>> = const { Cell::new(Some(123)) };
        static POSITION: Cell<Option<[i32; 2]>> = const { Cell::new(Some([1, 2])) };
    }

    pub(super) fn last_input() -> Option<u32> {
        INPUT.get()
    }

    pub(super) fn cursor() -> Option<[i32; 2]> {
        POSITION.get()
    }

    fn reset() {
        arm(false);
        INPUT.set(Some(u32::MAX));
        POSITION.set(Some([1, 2]));
        arm(true);
    }

    #[test]
    fn a_changed_or_unavailable_input_tick_cannot_reach_dispatch() {
        reset();
        INPUT.set(Some(0));
        assert!(before_dispatch().is_err());
        INPUT.set(Some(u32::MAX));
        assert!(dispatch_sent(false).is_err(), "interruption must latch");
        reset();
        INPUT.set(None);
        assert!(interrupted());
        arm(false);
    }

    #[test]
    fn account_only_for_successful_input_and_never_extend_the_own_interval() {
        for pointer in [true, false] {
            reset();
            dispatch_sent(pointer).unwrap();
            INPUT.set(Some(1));
            assert!(!interrupted());
            after_dispatch(true);
            assert!(!interrupted());
            INPUT.set(Some(2));
            after_dispatch(true);
            assert!(interrupted(), "input during cleanup belongs to the person");
            reset();
            dispatch_sent(pointer).unwrap();
            INPUT.set(Some(3));
            after_dispatch(false);
            assert!(interrupted());
        }
        arm(false);
    }

    #[test]
    fn moving_the_mouse_during_a_keyboard_command_pauses_the_task() {
        reset();
        dispatch_sent(false).unwrap();
        POSITION.set(Some([2, 2]));
        assert!(interrupted());
        after_dispatch(true);
        assert!(interrupted());
        arm(false);
    }

    fn message(mut command: Value) -> Message {
        command["dir"] = "command".into();
        Message {
            command,
            cancelled: Arc::default(),
        }
    }

    #[test]
    fn local_planner_discards_a_reply_if_the_user_intervenes_during_io() {
        use super::super::planner::{interruptible, Turn};
        use std::sync::atomic::AtomicBool;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let cancelled = AtomicBool::new(false);
        for stalled in [true, false] {
            reset();
            let result = rt.block_on(async {
                let request = async {
                    INPUT.set(Some(1));
                    if stalled {
                        std::future::pending::<()>().await;
                    }
                    Ok(Turn::Done("unverified".into()))
                };
                tokio::time::timeout(Duration::from_secs(2), interruptible(&cancelled, request))
                    .await
                    .unwrap()
            });
            assert!(result.is_err());
            assert!(interrupted());
            arm(false);
        }
    }

    fn only_approval_timer(monitor: &Monitor, engine: &Engine<impl Fn(String)>) {
        assert_eq!(monitor.activity_timeout(engine), None);
        let wake = monitor.timeout(engine).expect("pending prompt deadline");
        assert!(!armed());
        assert!(wake > POLL && wake <= Duration::from_secs(600));
    }

    #[test]
    fn local_handoff_disarms_while_asking_and_pauses_if_input_cannot_be_checked() {
        let config = Invocation::bridge(std::path::Path::new("absent"), false, cfg!(windows));
        let mut monitor = Monitor::new(&config);
        let events = Mutex::new(Vec::new());
        let mut engine = Engine::new(config, |line| {
            events
                .lock()
                .unwrap()
                .push(serde_json::from_str::<Value>(&line).unwrap());
        });
        let take = || std::mem::take(&mut *events.lock().unwrap());
        INPUT.set(Some(1));
        monitor.accept(
            &mut engine,
            message(json!({"type":"start","task":"t","mode":"act","text":"check"})),
        );
        let question = take().pop().unwrap();
        only_approval_timer(&monitor, &engine);
        INPUT.set(None);
        monitor.accept(
            &mut engine,
            message(json!({"type":"answer","task":"t","id":question["id"],"allow":true})),
        );
        let paused = take();
        assert_eq!(paused.len(), 1);
        assert_eq!(paused[0]["type"], "paused");
        assert_eq!(paused[0]["resumable"], true);
        assert!(!engine.has_driver());
        INPUT.set(Some(2));
        monitor.accept(&mut engine, message(json!({"type":"resume","task":"t"})));
        let fresh = take().pop().unwrap();
        assert_ne!(fresh["id"], question["id"]);
        only_approval_timer(&monitor, &engine);
        INPUT.set(Some(3));
        monitor.accept(
            &mut engine,
            message(json!({"type":"answer","task":"t","id":fresh["id"],"allow":false})),
        );
        assert_eq!(take()[0]["type"], "stopped");
        assert_eq!(monitor.timeout(&engine), None);
    }

    #[test]
    fn idle_drive_pauses_before_queued_steps_and_only_resumes_explicitly() {
        let settings = crate::settings::Settings {
            model: crate::model_ref::ModelRef::parse("ollama/example").unwrap(),
            ..Default::default()
        };
        let config = super::super::invocation(std::path::Path::new("absent"), &settings, false, false);
        let mut monitor = Monitor::new(&config);
        let events = Mutex::new(Vec::new());
        let mut engine = Engine::new(config, |line| {
            events
                .lock()
                .unwrap()
                .push(serde_json::from_str::<Value>(&line).unwrap());
        });
        let take = || std::mem::take(&mut *events.lock().unwrap());
        let control = |kind: &str| message(json!({"type":kind, "task":"t", "mode":"act"}));
        let read = || message(json!({"type":"step","task":"t","id":"r","title":"Check","code":"computer.read()"}));
        let change = |on: bool| {
            message(json!({"type":"input_settings","pause_on_input":on,"confirm_risky":true,"confirm_all":true}))
        };
        INPUT.set(Some(1));
        assert_eq!(monitor.timeout(&engine), None);
        monitor.accept(&mut engine, control("drive"));
        assert_eq!(monitor.timeout(&engine), Some(POLL));
        take();
        INPUT.set(Some(2));
        monitor.accept(&mut engine, read());
        let paused = take();
        assert_eq!(paused[0]["type"], "paused");
        assert_eq!(paused[0]["resumable"], true);
        assert_eq!(paused[1]["outcome"], "not_run");
        assert_eq!(monitor.timeout(&engine), None);
        monitor.accept(&mut engine, change(false));
        assert!(!take().iter().any(|v| v["type"] == "thinking" || v["type"] == "resumed"));
        monitor.accept(&mut engine, control("resume"));
        assert_eq!(take()[0]["type"], "resumed");
        assert_eq!(monitor.timeout(&engine), None);
        monitor.accept(&mut engine, change(true));
        assert_eq!(monitor.timeout(&engine), Some(POLL));
        take();
        INPUT.set(Some(3));
        monitor.poll(&mut engine);
        assert_eq!(take()[0]["type"], "paused");
        monitor.accept(&mut engine, control("resume"));
        assert_eq!(monitor.timeout(&engine), Some(POLL));
        take();
        monitor.accept(&mut engine, read());
        let question = take();
        assert_eq!(question[0]["type"], "confirm");
        only_approval_timer(&monitor, &engine);
        INPUT.set(Some(4)); // The press that answered the question.
        monitor.accept(
            &mut engine,
            message(json!({"type":"answer","task":"t","id":question[0]["id"],"allow":false})),
        );
        assert!(!take().iter().any(|v| v["type"] == "paused"));
        assert_eq!(monitor.timeout(&engine), Some(POLL));
        monitor.accept(&mut engine, control("stop"));
        assert_eq!(monitor.timeout(&engine), None);
    }

    #[test]
    fn input_during_offer_or_after_approval_revokes_the_step_before_dispatch() {
        for interrupt_at in ["confirm", "step"] {
            INPUT.set(Some(1));
            let config = Invocation::bridge(std::path::Path::new("absent"), false, cfg!(windows));
            let mut monitor = Monitor::new(&config);
            let events = Mutex::new(Vec::new());
            let mut engine = Engine::new(config, |line| {
                let event = serde_json::from_str::<Value>(&line).unwrap();
                if event["type"] == interrupt_at {
                    INPUT.set(Some(2));
                }
                events.lock().unwrap().push(event);
            });
            let take = || std::mem::take(&mut *events.lock().unwrap());
            let command = |kind| message(json!({"type":kind,"task":"t","mode":"act"}));
            monitor.accept(&mut engine, command("drive"));
            assert_eq!(monitor.timeout(&engine), Some(POLL));
            take();
            monitor.accept(
                &mut engine,
                message(json!({"type":"step","task":"t","id":"r","code":"computer.read()"})),
            );
            let mut result = take();
            let prompt = result.remove(0);
            assert_eq!(prompt["type"], "confirm");
            let allow = || message(json!({"type":"answer","task":"t","id":prompt["id"],"allow":true}));
            if interrupt_at == "step" {
                only_approval_timer(&monitor, &engine);
                monitor.accept(&mut engine, allow());
                result = take();
            }
            assert!(result.iter().any(|v| v["id"] == "r" && v["outcome"] == "not_run"));
            assert_eq!(result.last().unwrap()["type"], "paused");
            assert!(!engine.has_driver());
            monitor.accept(&mut engine, command("resume"));
            take();
            monitor.accept(&mut engine, allow());
            assert!(take().is_empty());
            assert!(!engine.has_driver());
            monitor.accept(&mut engine, command("stop"));
            assert_eq!(monitor.timeout(&engine), None);
        }
    }

    #[test]
    fn disabled_or_preview_tasks_do_not_poll_the_desktop() {
        for (mode, pause, fake) in [
            ("act", false, false),
            ("act", true, true),
            ("dry", true, false),
            ("guide", true, false),
        ] {
            let settings = crate::settings::Settings {
                model: crate::model_ref::ModelRef::parse("ollama/example").unwrap(),
                pause_on_input: pause,
                ..Default::default()
            };
            let config = super::super::invocation(std::path::Path::new("absent"), &settings, fake, false);
            let mut monitor = Monitor::new(&config);
            let mut engine = Engine::new(config, |_| {});
            monitor.accept(&mut engine, message(json!({"type":"drive", "task":"t", "mode":mode})));
            assert_eq!(monitor.timeout(&engine), None);
        }
    }
}
