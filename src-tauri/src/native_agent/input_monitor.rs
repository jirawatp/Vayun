//! Drive is single-owner. Follow the desktop's last-input counter only during
//! an active foreground task. No hooks, key values, or permanent watcher.
use super::{session::Engine, Invocation, Message};
use std::cell::Cell;
use std::time::{Duration, Instant};

mod ears;
mod free;
mod grace;
#[cfg(any(windows, test))]
mod settle;
pub(super) mod takeover;
pub(super) use ears::{listen, quiet, Listening, SPOKEN};
#[cfg(windows)]
pub(super) use ears::still_quiet;
pub(super) use free::pausing;
#[cfg(any(windows, test))]
pub(super) use settle::{hands_may_move, settle};

const POLL: Duration = Duration::from_millis(250);
const RETIRE: Duration = Duration::from_secs(60);
/// How long the driver of a connected agent waits for its next task.
const NEXT: Duration = Duration::from_secs(10);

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
    // Inputs of the approved step under way that may have been sent. Counted
    // just before the driver can act, and taken back only when its writer
    // refused to. Longer text is several inputs, and one refused part takes
    // back no earlier one.
    static SENT: Cell<u32> = const { Cell::new(0) };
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

#[cfg(all(not(windows), not(test)))]
fn cursor() -> Option<[i32; 2]> {
    None
}

/// The mouse button used since the last look at it, right or not. The flags of
/// Windows say so of a click that is already over. No key is looked at.
#[cfg(all(windows, not(test)))]
fn pressed() -> Option<bool> {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON},
    };
    // SAFETY: the queries take a value and return one.
    let (left, right, swapped) = unsafe {
        (
            GetAsyncKeyState(i32::from(VK_LBUTTON)) != 0,
            GetAsyncKeyState(i32::from(VK_RBUTTON)) != 0,
            GetSystemMetrics(SM_SWAPBUTTON) != 0,
        )
    };
    // They name the button under the finger, not what it means.
    (left || right).then_some(right != swapped)
}

#[cfg(all(not(windows), not(test)))]
fn pressed() -> Option<bool> {
    None
}

#[cfg(test)]
pub(super) use tests::act;
#[cfg(all(test, windows))]
pub(super) use tests::{hand_moves, move_after, wait};
#[cfg(test)]
use tests::{cursor, last_input, pressed};

fn arm(active: bool) {
    if !active {
        PHASE.set(Phase::Off);
    } else if matches!(PHASE.get(), Phase::Off) {
        PHASE.set(last_input().map_or(unknown(), Phase::Armed));
    }
}

/// Without a counter the last check before input cannot work. That is a pause,
/// or where hands pause nothing a refusal by every step that needs the check.
fn unknown() -> Phase {
    if lenient() {
        Phase::Off
    } else {
        Phase::Interrupted
    }
}

/// Whether the person may work while the task runs. Their input then only moves
/// the counter. Input for the window in front still compares the exact counter
/// just before it is sent, and addressed input looks at its own window instead.
pub(super) fn lenient() -> bool {
    free::hands()
}

/// Whether a touch would stop what runs now. Live frames of a window need it.
pub(super) fn attended() -> bool {
    armed() && !lenient()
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
        Phase::Armed(tick) if last_input() == Some(tick) => false,
        Phase::Armed(_) if lenient() => {
            let last = last_input();
            // Followed all the same, for a step that needs the hands to rest.
            if let Some(last) = last {
                grace::follows(last);
            }
            PHASE.set(last.map_or(Phase::Off, Phase::Armed));
            false
        }
        // The hand on its way off the button that let the task go on.
        Phase::Armed(_) => match last_input().filter(|last| grace::follows(*last)) {
            Some(last) => {
                PHASE.set(Phase::Armed(last));
                false
            }
            None => true,
        },
        #[cfg(any(windows, test))]
        Phase::Dispatch { stationary, .. } => stationary.is_some_and(|at| cursor() != Some(at)),
    };
    if changed {
        grace::close();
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
    SENT.set(0);
}

/// In doubt the answer is yes.
pub(super) fn may_have_sent() -> bool {
    SENT.get() != 0
}

#[cfg(any(windows, test))]
pub(super) fn dispatching() {
    grace::close();
    SENT.set(SENT.get().saturating_add(1));
}

/// The last check before the driver refused, so nothing reached it.
#[cfg(any(windows, test))]
pub(super) fn withheld() {
    SENT.set(SENT.get().saturating_sub(1));
}

/// Start the own-input interval immediately before execute. Preparation and
/// cleanup stay monitored. The driver's own guard still checks the target
/// and input counter when the command reaches its writer.
#[cfg(any(windows, test))]
pub(super) fn dispatch_sent(pointer: bool) -> Result<(), &'static str> {
    // This check is exact, whatever was forgiven before.
    grace::close();
    before_dispatch()?;
    dispatching();
    if let Phase::Armed(prior) = PHASE.get() {
        let stationary = if pointer || lenient() {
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
            PHASE.set(tick.map_or(unknown(), Phase::Armed));
        }
    }
}

/// The counter moved once more with our own click, which the caller has
/// checked. Only for the counter that this click left, never after an interruption.
#[cfg(windows)]
pub(super) fn echo(left: u32, now: u32) {
    if matches!(PHASE.get(), Phase::Armed(tick) if tick == left) {
        PHASE.set(Phase::Armed(now));
    }
}

/// What the person did since the last look at their hands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Nothing,
    Moved,
    Pressed {
        at: [i32; 2],
        right: bool,
    },
    /// A key, the wheel, or something that cannot be told.
    Other,
}

/// Follows the person through a guide, which sends no input. All of it is theirs.
pub(super) struct Hands {
    tick: Option<u32>,
    at: Option<[i32; 2]>,
}

impl Hands {
    pub(super) fn now() -> Self {
        // A press from before is not one of the steps.
        let _ = pressed();
        Self {
            tick: last_input(),
            at: cursor(),
        }
    }

    pub(super) fn acted(&mut self) -> Act {
        let press = pressed();
        let now = Self {
            tick: last_input(),
            at: cursor(),
        };
        let before = std::mem::replace(self, now);
        match (press, self.at) {
            (Some(right), Some(at)) => Act::Pressed { at, right },
            (None, Some(_)) if self.tick.is_some() && self.tick == before.tick => Act::Nothing,
            (None, Some(_)) if self.tick.is_some() && self.at != before.at => Act::Moved,
            _ => Act::Other,
        }
    }
}

/// A look of a guide and the request after it. Nothing here sends input, so
/// what the person does meanwhile is no reason to pause. A window that changed
/// during the look is refused by the look itself.
pub(super) fn alongside<T>(look: impl FnOnce() -> T) -> T {
    free::during(|| {
        PHASE.set(last_input().map_or(Phase::Off, Phase::Armed));
        let done = look();
        PHASE.set(Phase::Off);
        done
    })
}

pub(super) struct Monitor {
    enabled: bool,
    last_command: Instant,
}

impl Monitor {
    pub(super) fn new(config: &Invocation) -> Self {
        let mut monitor = Self {
            enabled: true,
            last_command: Instant::now(),
        };
        monitor.pause_on_input(!config.args.iter().any(|arg| arg == super::KEEP_ON));
        monitor
    }

    /// Start again from the counter of now. The press that changed the switch
    /// is not a reason to pause, and an earlier one no longer is.
    pub(super) fn pause_on_input(&mut self, on: bool) {
        self.enabled = on;
        free::switch(on);
        arm(false);
        grace::begin();
    }

    fn watch(&self, engine: &Engine<impl Fn(String)>, answering: bool) -> bool {
        let watching = cfg!(any(windows, test)) && engine.watching_input(answering);
        free::task(engine.hands_free());
        arm(watching);
        watching && !lenient()
    }

    /// A poll must never extend the driver's existing idle lifetime.
    pub(super) fn timeout(&self, engine: &Engine<impl Fn(String)>) -> Option<Duration> {
        self.activity_timeout(engine)
            .into_iter()
            .chain(engine.approval_timeout())
            .chain(engine.gate_timeout())
            .chain(engine.spare_timeout(RETIRE))
            .min()
    }

    // Waiting for permission disarms desktop polling. The mailbox can still
    // wake once at the approval deadline without watching the user's input.
    fn activity_timeout(&self, engine: &Engine<impl Fn(String)>) -> Option<Duration> {
        let active = self.watch(engine, false);
        // A guide with a step on screen asks for its own wake below.
        let wake = if engine.walking() {
            None
        } else if engine.has_driver() {
            let limit = if engine.driver_waits() { NEXT } else { RETIRE };
            let idle = limit.saturating_sub(self.last_command.elapsed());
            Some(if active { POLL.min(idle) } else { idle })
        } else {
            active.then_some(POLL).or_else(|| engine.demo_timeout())
        };
        wake.into_iter()
            .chain(engine.plan_timeout())
            .chain(engine.walk_timeout())
            .min()
    }

    pub(super) fn poll(&self, engine: &mut Engine<impl Fn(String)>) {
        if interrupted() {
            engine.pause_for_input();
            arm(false);
        }
        // A guide looks again without a command.
        if engine.has_driver() && !engine.walking() && self.last_command.elapsed() >= RETIRE {
            engine.retire_driver();
        }
        if engine.driver_waits() && self.last_command.elapsed() >= NEXT {
            engine.end_waiting_driver();
        }
        engine.end_old_spare(RETIRE);
        let now = Instant::now();
        let adrift = engine.adrift();
        engine.expire_approval(now);
        engine.advance_gate(now);
        engine.advance_plan(now);
        engine.advance_demo(now);
        engine.advance_walk(now);
        engine.settle_after_poll(adrift);
    }

    pub(super) fn accept(&mut self, engine: &mut Engine<impl Fn(String)>, message: Message) {
        let kind = message.command["type"].as_str().unwrap_or_default();
        if kind == "input_settings" {
            if let Some(on) = message.command["pause_on_input"].as_bool() {
                // Only a change. Saving another switch must not forget a touch.
                if on != self.enabled {
                    self.pause_on_input(on);
                }
            }
        }
        // Ignore the press that answered a prompt. Resume watching before
        // the answer is executed. A queued resume cannot clear a new pause.
        self.watch(engine, kind == "answer");
        let task = &message.command["task"];
        if (kind == "resume" && engine.holds(task)) || (kind == "pause" && engine.runs(task)) {
            // The press for Resume is no touch either. Like for a pause of the
            // person's own, watching starts again from here. The press for
            // Pause stays the button's: spoken words may undo only a touch.
            arm(false);
        }
        if interrupted() {
            engine.pause_for_input();
            arm(false);
            if matches!(kind, "resume" | "pause") {
                return;
            }
        }
        if engine.let_go_by(&message.command) {
            grace::begin();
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

/// Lets a test of the driver client begin as an active task does.
#[cfg(all(test, windows))]
pub(super) fn arm_for_test() {
    arm(false);
    arm(true);
}

/// Lets a test of the driver client act as a task that no hands pause.
#[cfg(all(test, windows))]
pub(super) fn free_for_test(free: bool) {
    free::task(free);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};

    /// Far from every counter below, so that input there is a touch of its own.
    const NOW: u32 = 0xc000_0000;

    thread_local! {
        static CLOCK: Cell<u32> = const { Cell::new(NOW) };
        /// The hand moves until then while the worker waits for it.
        static MOVES: Cell<Option<u32>> = const { Cell::new(None) };
        static INPUT: Cell<Option<u32>> = const { Cell::new(Some(123)) };
        static POSITION: Cell<Option<[i32; 2]>> = const { Cell::new(Some([1, 2])) };
        static PRESS: Cell<Option<bool>> = const { Cell::new(None) };
    }

    /// What the person does next, for the tests of a guide.
    pub(in crate::native_agent) fn act(at: [i32; 2], press: Option<bool>) {
        INPUT.set(INPUT.get().map(|tick| tick.wrapping_add(1)));
        POSITION.set(Some(at));
        PRESS.set(press);
    }

    /// The hand moves a little so long after the last thing that happened.
    pub(in crate::native_agent) fn move_after(ms: u32) {
        CLOCK.set(CLOCK.get().wrapping_add(ms));
        INPUT.set(Some(CLOCK.get()));
    }

    /// From now on the hand moves for so long, while the worker waits for it.
    pub(in crate::native_agent) fn hand_moves(ms: u32) {
        INPUT.set(Some(CLOCK.get()));
        MOVES.set((ms > 0).then_some(CLOCK.get().wrapping_add(ms)));
    }

    pub(super) fn pressed() -> Option<bool> {
        PRESS.take()
    }

    pub(super) fn clock() -> u32 {
        CLOCK.get()
    }

    pub(in crate::native_agent) fn wait(time: Duration) {
        let now = CLOCK.get().wrapping_add(time.as_millis() as u32);
        CLOCK.set(now);
        if MOVES.get().is_some_and(|end| end.wrapping_sub(now) as i32 >= 0) {
            INPUT.set(Some(now));
        }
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

    #[cfg(windows)]
    #[test]
    fn an_echo_moves_only_the_counter_it_was_checked_against() {
        reset();
        let left = observed_tick().unwrap();
        INPUT.set(Some(7));
        echo(left.wrapping_sub(1), 7);
        assert_eq!(observed_tick(), Some(left));
        echo(left, 7);
        assert!(observed_tick() == Some(7) && !interrupted());
        INPUT.set(Some(8));
        assert!(interrupted());
        echo(7, 8);
        assert!(interrupted(), "a touch that was seen stays one");
    }

    #[test]
    fn a_refused_part_of_a_text_does_not_take_back_the_parts_before_it() {
        begin_step();
        assert!(!may_have_sent());
        dispatching();
        withheld();
        assert!(!may_have_sent(), "the writer refused the only input");
        for _ in 0..2 {
            dispatching();
        }
        withheld();
        assert!(may_have_sent(), "the first part was typed");
        begin_step();
        assert!(!may_have_sent());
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

    #[test]
    fn a_guide_tells_a_press_from_a_move_and_doubts_the_rest() {
        reset();
        let mut hands = Hands::now();
        assert_eq!(hands.acted(), Act::Nothing);
        act([5, 5], None);
        assert_eq!(hands.acted(), Act::Moved);
        assert_eq!(hands.acted(), Act::Nothing);
        act([5, 5], None);
        assert_eq!(hands.acted(), Act::Other, "a key or the wheel");
        for right in [false, true] {
            act([7, 7], Some(right));
            assert_eq!(hands.acted(), Act::Pressed { at: [7, 7], right });
        }
        PRESS.set(Some(false));
        POSITION.set(None);
        assert_eq!(hands.acted(), Act::Other, "a press at no known place");
        reset();
        let mut hands = Hands::now();
        INPUT.set(None);
        for _ in 0..2 {
            assert_eq!(hands.acted(), Act::Other, "no counter is never calm");
        }
        reset();
        PRESS.set(Some(false));
        assert_eq!(Hands::now().acted(), Act::Nothing, "an earlier press is no step");
        arm(false);
    }

    #[test]
    fn a_look_of_a_guide_goes_on_while_the_person_works_and_leaves_nothing_behind() {
        reset();
        arm(false);
        let look = || {
            assert!(
                armed() && !attended(),
                "it can read, and nothing may stream or be sent on it"
            );
            act([9, 9], Some(false));
            (interrupted(), armed())
        };
        assert_eq!(alongside(look), (false, true));
        assert!(!armed() && !interrupted());
        INPUT.set(None);
        assert!(!alongside(armed), "without a counter nothing reads");
        INPUT.set(Some(1));
        // The switch for the pause is as the person left it.
        for pausing in [true, false] {
            free::switch(pausing);
            alongside(|| assert!(lenient()));
            assert_eq!(lenient(), !pausing);
        }
        free::switch(true);
        arm(true);
        act([9, 9], None);
        assert!(interrupted(), "the next task is watched like any other");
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
        let config = Invocation::offline(&[]);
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
    fn the_press_that_ends_a_spoken_pause_is_no_new_touch() {
        use super::super::holds::{Holder, TaskControl};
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
        let (tx, wakes) = std::sync::mpsc::sync_channel(4);
        engine.controls.connect(tx);
        let voice = TaskControl::new(engine.controls.clone());
        INPUT.set(Some(1));
        monitor.accept(&mut engine, control("drive"));
        for (key, by) in [(2, Holder::Voice), (3, Holder::VoiceSoft), (4, Holder::Voice)] {
            assert!(voice.pause(by));
            monitor.accept(&mut engine, wakes.try_recv().unwrap());
            assert_eq!(monitor.timeout(&engine), Some(POLL), "a touch may still take it over");
            take();
            // The shortcut for Resume counts as input like any other key.
            INPUT.set(Some(key));
            monitor.accept(&mut engine, control("resume"));
            assert_eq!(take()[0]["type"], "resumed");
            assert_eq!(monitor.timeout(&engine), Some(POLL));
            assert!(voice.holder().is_none() && armed());
        }
        // The next touch pauses, and a spoken resume does not get past it.
        assert!(voice.pause(Holder::Voice));
        monitor.accept(&mut engine, wakes.try_recv().unwrap());
        assert_eq!(monitor.timeout(&engine), Some(POLL));
        assert!(voice.resume(Holder::Voice, Instant::now()));
        INPUT.set(Some(9));
        monitor.accept(&mut engine, wakes.try_recv().unwrap());
        assert_eq!(voice.holder(), Some(Holder::Hands));
        assert!(!take().iter().any(|event| event["type"] == "resumed"));
        monitor.accept(&mut engine, control("stop"));
    }

    #[test]
    fn input_during_offer_or_after_approval_revokes_the_step_before_dispatch() {
        for interrupt_at in ["confirm", "step"] {
            INPUT.set(Some(1));
            let config = Invocation::offline(&[]);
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

    #[derive(Clone, Copy)]
    enum Desk {
        Start,
        /// Something moved the desktop's counter, a second after the last thing.
        Input,
        /// The same, but right after it.
        Soon,
        Act,
        Acted,
        Unreadable,
    }

    fn at_the_desk(steps: &[Desk]) {
        free::switch(true);
        arm(false);
        CLOCK.set(100);
        INPUT.set(Some(100));
        POSITION.set(Some([1, 2]));
        for step in steps {
            let gap = if matches!(step, Desk::Soon) { 200 } else { 1000 };
            CLOCK.set(CLOCK.get() + gap);
            match step {
                Desk::Start => {
                    arm(false);
                    arm(true);
                    grace::begin();
                }
                Desk::Input | Desk::Soon => INPUT.set(Some(CLOCK.get())),
                Desk::Act => {
                    let _ = dispatch_sent(true);
                }
                Desk::Acted => after_dispatch(true),
                Desk::Unreadable => INPUT.set(None),
            }
        }
    }

    // The cases of bridge/tests/test_hands_off.py. The bridge knows how long
    // ago the last input was. This worker compares the desktop's counter, so
    // any input outside its own step counts at once, apart from what follows
    // on from a start.
    #[test]
    fn the_hands_off_cases_of_the_bridge_hold_and_none_is_looser() {
        use Desk::{Act, Acted, Input, Soon, Start, Unreadable};
        for (case, steps, active) in [
            ("no input lately", &[Input, Start][..], false),
            ("a move just before a step", &[Start, Input], true),
            ("typing the task and pressing Enter", &[Input, Input, Start], false),
            ("pressing Resume", &[Start, Input, Start], false),
            ("the agent's own click", &[Start, Act, Input, Acted], false),
            ("while the agent still clicks", &[Start, Act, Input], false),
            ("after the agent's click", &[Start, Act, Input, Acted, Input], true),
            (
                "input of the step before a step that sent none",
                &[Start, Act, Input, Acted, Act, Acted],
                false,
            ),
            (
                "between two of the agent's steps",
                &[Start, Act, Input, Acted, Input, Act, Acted],
                true,
            ),
            ("a press soon after the start", &[Start, Soon], false),
            ("and more of it than any look saw", &[Start, Soon, Soon, Soon], true),
            ("a press alone, a second after the start", &[Start, Input], true),
            ("a resume forgives the touch that paused", &[Start, Input, Start], false),
            ("but not the next one", &[Start, Input, Start, Input], true),
            ("right after Resume", &[Start, Input, Start, Soon], false),
            // The last check before input is exact.
            ("a step that is sent before the hand rests", &[Start, Soon, Act], true),
            // The bridge goes on when it cannot tell. This worker does not.
            ("without a way to tell", &[Start, Unreadable], true),
        ] {
            at_the_desk(steps);
            assert_eq!(interrupted(), active, "{case}");
            assert_eq!(before_dispatch().is_err(), active, "{case}");
        }
        arm(false);
    }

    mod cases;
    mod press;
    mod takeover;

    #[test]
    fn with_the_pause_off_a_touch_moves_the_counter_but_a_step_still_compares_it() {
        use Desk::{Act, Acted, Input, Start};
        for steps in [&[Start][..], &[Start, Act, Input, Acted]] {
            at_the_desk(steps);
            free::switch(false);
            for next in 200..203 {
                let before = PHASE.get();
                INPUT.set(Some(next));
                // The writer's own check, right before input, sees the touch.
                #[cfg(windows)]
                assert!(matches!(before, Phase::Armed(tick) if !unchanged(tick)));
                assert!(matches!(before, Phase::Armed(_)));
                assert!(before_dispatch().is_ok() && armed() && !attended());
                assert!(matches!(PHASE.get(), Phase::Armed(tick) if tick == next));
            }
            // Typing goes on while the person moves the pointer elsewhere.
            dispatch_sent(false).unwrap();
            POSITION.set(Some([9, 9]));
            assert!(!interrupted());
            after_dispatch(true);
            assert!(armed());
            // Without a counter nothing pauses, and no step may use the check.
            INPUT.set(None);
            assert!(!interrupted() && !armed());
            #[cfg(windows)]
            assert!(observed_tick().is_none());
        }
        free::switch(true);
        arm(false);
    }

    #[test]
    fn switching_the_pause_off_and_on_never_ends_the_task_or_forgets_a_touch() {
        INPUT.set(Some(1));
        let config = Invocation::offline(&[]);
        let mut monitor = Monitor::new(&config);
        let events = Mutex::new(Vec::new());
        let mut engine = Engine::new(config, |line| {
            events
                .lock()
                .unwrap()
                .push(serde_json::from_str::<Value>(&line).unwrap());
        });
        let take = || std::mem::take(&mut *events.lock().unwrap());
        let paused = |trace: Vec<Value>| trace.iter().any(|event| event["type"] == "paused");
        let switch = |on: Value| message(json!({"type":"input_settings","pause_on_input":on,"confirm_all":true}));
        monitor.accept(&mut engine, message(json!({"type":"drive","task":"t","mode":"act"})));
        monitor.accept(&mut engine, switch(json!(false)));
        assert!(!take().iter().any(|event| event["type"] == "failed"));
        assert!(armed() && !attended() && monitor.timeout(&engine).is_none());
        for touch in 2..5 {
            INPUT.set(Some(touch));
            monitor.poll(&mut engine);
        }
        assert!(!paused(take()));
        // The press that switches it on again is not a touch. The next one is.
        INPUT.set(Some(6));
        monitor.accept(&mut engine, switch(json!(true)));
        assert!(!paused(take()) && attended());
        INPUT.set(Some(7));
        // Another switch of the same page must not swallow it.
        monitor.accept(&mut engine, switch(json!(true)));
        assert!(paused(take()));
        // Pause and Stop work the same with it off.
        monitor.accept(&mut engine, message(json!({"type":"resume","task":"t"})));
        monitor.accept(&mut engine, switch(json!(false)));
        take();
        monitor.accept(&mut engine, message(json!({"type":"pause","task":"t"})));
        assert!(paused(take()));
        monitor.accept(&mut engine, message(json!({"type":"stop","task":"t"})));
        assert_eq!(take().last().unwrap()["type"], "stopped");
        assert!(!armed());
        free::switch(true);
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
