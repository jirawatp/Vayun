//! One owner for the task, outstanding approval and last observation.
//! A refusal, cancellation or driver error never retries input.
mod batch;
mod beside;
#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod cautions;
mod client_form;
pub(super) mod cloud_bar;
mod controls;
#[cfg(all(windows, feature = "native-runtime"))]
mod current;
mod demo_drive;
mod dry;
mod expiry;
mod follow_up;
mod hold;
mod hosted;
mod label;
mod lists;
#[cfg(all(windows, feature = "native-runtime"))]
mod locator;
mod mode;
mod pictures;
#[cfg(all(windows, feature = "native-runtime"))]
mod policy_read;
#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod private_drive_tests;
#[cfg(all(
    test,
    windows,
    feature = "native-runtime",
    any(feature = "qa-agent", not(feature = "qa-shell"))
))]
mod private_plain_tests;
mod reach;
mod recall;
mod review;
#[cfg(all(windows, feature = "native-runtime"))]
mod screen;
#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod scrubbed;
mod sentence;
mod steering;
mod takeover;
mod text_handoff;
mod timings;
mod unanswered;
#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod visual_tests;
mod walk;
mod words;

#[test]
fn pending_prompt_wakes_an_idle_worker_without_an_answer() {
    let config = Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: vec!["--native-agent".into(), "--local-visual".into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    };
    let monitor = input_monitor::Monitor::new(&config);
    let mut engine = Engine::new(config, |_| {});
    engine.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
    engine.begin(
        json!({"dir":"command","type":"start","task":"timer","text":"Check Notes",
            "mode":"act","ui":["confirm_picture"]}),
        &Arc::new(AtomicBool::new(false)),
    );
    assert!(engine.task.as_ref().unwrap().waiting.is_some());
    assert!(engine.desktop.is_none());
    let wake = monitor.timeout(&engine).expect("a pending question needs a deadline");
    assert!(wake <= Duration::from_secs(600) && !wake.is_zero());
}

use super::planner::limits::{HISTORY, MAX_TURNS, REQUEST_BYTES};
use super::{
    background_drive,
    conversation::Earlier,
    desktop::Desktop,
    holds::{Controls, Holder},
    input_monitor,
    planner::{Planner, Recap, Turn},
    private_drive,
};
use crate::accessibility::Door;
use crate::backend::Invocation;
use crate::mcp_native::{
    action,
    scrub::{self, Scrubber},
    DRY, GUIDE,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CAUTION: &str = "Potentially sensitive action. ";

// A secondary warning only. No classification can approve or bypass
// the per-operation question, even if a plan explicitly says risky=false.
fn caution(step: Option<&Value>, code: &str, sensitive_label: bool) -> &'static str {
    use super::{commitment::risky_words, title};
    if sensitive_label
        || step.is_some_and(|msg| msg["risky"] == true || field(msg, "title", 180 * 4).is_some_and(title::risky))
        || risky_words(code)
    {
        CAUTION
    } else {
        ""
    }
}

const SCRIPT: [&str; 4] = [
    "Reading the window",
    "Opening the File menu",
    "Clicking Export",
    "Checking the saved file",
];
// A one-second overlay beat includes the render turn after the step event.
// Leave one frame for that turn. Only the fixed, input-free UI demo uses it.
const UI_DEMO_HOLD: Duration = Duration::from_millis(984);
const READ: &str = "read";
const LIST: &str = "list_apps";
const LIMIT: usize = 4096;
const FRESH: Duration = Duration::from_secs(15);
const EXPIRED: &str = "The observation expired. Read the foreground window again.";
const INVALID: &str = "Unsupported native action. No input was sent.";
const LONG: &str =
    "This text is too long to show in full in one question. Send it in shorter parts. No input was sent.";
const RESTRICTED: &str = if cfg!(all(windows, feature = "native-runtime")) {
    "This task or setting is unavailable in the native Windows build. No action was sent."
} else {
    "This mode requires the standard agent. No action was sent."
};
const INTERRUPTED: &str = "Interrupted. Check the window before continuing.";
const NO_KEY: &str = "The selected cloud model needs an API key.";

/// The app in front can choose such a note too, so the person may not know which one it is.
const NOTE_KEPT: &str = "A saved note for an app in this request or in front may hold a key, a file path or your account name, so it stays on this PC. Change it in Settings → Notes for one app, or turn on Never send notes. No action was sent.";

struct Operation {
    // Bound to this exact prompt. A later flag change cannot expand it.
    stream: Option<Arc<AtomicBool>>,
    id: Option<String>,
    data: Value,
    title: String,
    code: String,
}

enum Approval {
    #[cfg(all(windows, feature = "native-runtime"))]
    Locator(locator::Stage),
    #[cfg(all(windows, feature = "native-runtime"))]
    Current(Option<Box<super::desktop::FirstWindow>>),
    #[cfg(all(windows, feature = "native-runtime"))]
    Policy {
        read: bool,
    },
    Model,
    Operation(Operation),
}

struct Prompt {
    id: String,
    kind: Approval,
    question: String,
    issued: Instant,
}

enum Route {
    #[cfg(all(windows, feature = "native-runtime"))]
    Locator(Option<Instant>),
    Drive,
    DemoDrive(Box<demo_drive::Demo>),
    Script {
        next: usize,
        completed: usize,
        delay: Option<(Instant, Arc<AtomicBool>)>,
    },
    PlannerConsent(String, Option<Box<Recap>>),
    Model(Box<Planner>),
    /// `Reads` has the conversation of a task under `VAYUN_TASK_POLICY`.
    #[cfg(all(windows, feature = "native-runtime"))]
    Policy,
}

struct Task {
    id: String,
    route: Route,
    mode: String,
    /// Started in Background mode: the person goes on using the computer.
    apart: bool,
    steps: usize,
    guided: usize,
    background_edits: usize,
    changes: steering::Changes,
    notes: Option<Box<Value>>,
    review: Option<Box<review::Review>>,
    seen: HashSet<String>,
    paused: bool,
    // This read already followed a step that brought its window forward.
    reached: bool,
    /// The hold the overlay was told about. Only `paused` drops a question.
    held: Option<Holder>,
    /// The last full hold in the shared record that this task has followed.
    epoch: u64,
    deferred: Option<Box<hold::Deferred>>,
    /// The turns before this one, for the model that the next question names.
    earlier: Option<Box<Earlier>>,
    /// The request without a change that the model has not been asked with yet, while there is one.
    asked: Option<String>,
    /// The steps that ran, for a later request in the same conversation.
    did: Vec<String>,
    /// The list of a guide that may follow along.
    walk: Option<Box<walk::Walk>>,
    /// Said before the next question to use the model.
    cut_note: Option<String>,
    /// Why the last step did not run, said before the next one.
    refused: Option<&'static str>,
    refusals: u8,
    waiting: Option<Prompt>,
    observation: Option<(String, Instant)>,
    /// The apps whose windows the model was given, each once. No more than it may make requests.
    looked_at: Vec<String>,
    log: super::run_log::RunLog,
}

impl Task {
    fn new(id: &str, mode: &str, route: Route, notes: Option<Box<Value>>) -> Self {
        Self {
            id: id.into(),
            mode: mode.into(),
            apart: false,
            route,
            steps: 0,
            guided: 0,
            background_edits: 0,
            changes: Default::default(),
            notes,
            review: None,
            seen: HashSet::new(),
            paused: false,
            reached: false,
            held: None,
            epoch: 0,
            deferred: None,
            earlier: None,
            asked: None,
            did: Vec::new(),
            walk: None,
            cut_note: None,
            refused: None,
            refusals: 0,
            waiting: None,
            observation: None,
            looked_at: Vec::new(),
            log: Default::default(),
        }
    }

    fn locating(&self) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        {
            matches!(self.route, Route::Locator(_))
        }
        #[cfg(not(all(windows, feature = "native-runtime")))]
        {
            false
        }
    }

    fn drive(&self) -> bool {
        matches!(self.route, Route::Drive | Route::DemoDrive(_))
    }

    /// The model is given what this app's window shows now.
    fn saw(&mut self, app: &str) {
        self.observation = Some((app.to_owned(), Instant::now()));
        if !self.looked_at.iter().any(|known| known == app) {
            self.looked_at.push(app.to_owned());
        }
    }

    fn simulating(&self) -> bool {
        matches!(&self.route, Route::DemoDrive(demo) if demo.busy())
    }

    fn planning(&self) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        if matches!(self.route, Route::Policy) {
            return true;
        }
        matches!(self.route, Route::PlannerConsent(..) | Route::Model(_))
    }
}

fn field<'a>(command: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    command[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control))
}

#[cfg(all(windows, feature = "native-runtime"))]
pub(super) fn valid_recap(command: &Value) -> bool {
    follow_up::fields(command).is_some()
}

#[cfg(test)]
type WindowAnswer = fn(&str) -> Result<String, &'static str>;

/// One literal emitted by run_plan, never a general list-windows capability.
fn plan_window(source: &str) -> Option<String> {
    let raw = source
        .strip_prefix("print(computer.list_windows(app_name=")?
        .strip_suffix("))")?;
    let app: String = serde_json::from_str(raw).ok()?;
    (!app.trim().is_empty()
        && app.encode_utf16().count() <= 256
        && !app.chars().any(char::is_control)
        && serde_json::to_string(&app).ok()? == raw)
        .then_some(app)
}

pub(super) fn interrupted(cancelled: &AtomicBool) -> bool {
    cancelled.load(Ordering::Acquire) || input_monitor::interrupted()
}

pub(super) struct Engine<F> {
    #[cfg(all(test, windows, feature = "native-runtime"))]
    current_fixture: Option<current::Fixture>,
    #[cfg(all(test, windows, feature = "native-runtime"))]
    locator_fixture: Option<locator::Fixture>,
    #[cfg(all(test, windows, feature = "native-runtime"))]
    position_fixture: Option<locator::PositionFixture>,
    #[cfg(all(test, windows, feature = "native-runtime"))]
    tool_fixture: Option<locator::ToolFixture>,
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) planner_locator: bool,
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) locator_click: bool,
    #[cfg(all(windows, feature = "native-runtime"))]
    pub(super) locator_watch: bool,
    #[cfg(test)]
    pub(super) dry_response: Option<fn(&Value) -> Vec<u8>>,
    #[cfg(all(test, windows, feature = "native-runtime"))]
    pub(super) scripted: Option<super::planner::scripted::Scripted>,
    // Only the worker of the app has someone to ask about Esc and the bar.
    pub(super) aside: Option<super::aside::Aside>,
    #[cfg(test)]
    window_answer: Option<WindowAnswer>,
    #[cfg(test)]
    eyes: Option<walk::Eyes>,
    pub(super) captures: Option<super::CaptureSource>,
    // Only a Core-admitted local bar worker can revalidate saved notes.
    #[cfg(all(windows, feature = "native-runtime"))]
    policy: Option<Box<policy_read::Reads>>,
    pub(super) local_bar: Option<super::NotePolicy>,
    pub(super) dry_handoff: bool,
    pub(super) text_handoff: bool,
    pub(super) visual_handoff: bool,
    pub(super) background_handoff: bool,
    pub(super) classic: bool,
    /// The one app of a caption-only task in Private mode.
    pub(super) one_app: Option<String>,
    /// The local model gets lists of controls. A hosted worker's arguments say it themselves.
    pub(super) lists: bool,
    /// Numbered controls go with each picture.
    pub(super) numbers: bool,
    /// Closed with **Visible pixels only**, for as long as this worker lives.
    pub(super) door: Door,
    /// Where the timing log of each task goes, if the person named a folder.
    run_logs: Option<std::path::PathBuf>,
    pub(super) takeover: takeover::Takeover,
    invocation: Invocation,
    cloud: Option<&'static str>,
    pub(super) key_available: fn(&str) -> bool,
    #[cfg(all(windows, feature = "native-runtime"))]
    running_apps: fn(&std::path::Path, &Arc<AtomicBool>) -> Result<Vec<String>, &'static str>,
    fake: bool,
    ui_demo_confirm_all: Option<bool>,
    demo_policy: demo_drive::Policy,
    // Consume a mode only once, even on malformed follow-ups.
    follow_mode: bool,
    // That mode was Background mode. A follow-up does not say it itself.
    follow_apart: bool,
    #[cfg(all(windows, feature = "native-runtime"))]
    completed: Option<cloud_bar::Completion>,
    // A private Drive keeps its original one-app selection for its
    // entire lifetime. 'private' is a separate hard revocation latch.
    scoped_drive: bool,
    background_read: bool,
    private: bool,
    task: Option<Task>,
    /// Only while a request begins with a sentence that is over.
    heard: Option<sentence::Heard>,
    desktop: Option<Desktop>,
    pub(super) warm: fn(&std::path::Path, Door, &Arc<AtomicBool>) -> Option<Desktop>,
    pub(super) controls: Arc<Controls>,
    pub(super) seat: super::conversation::Seat,
    scrubber: std::sync::LazyLock<Scrubber>,
    emit: F,
    mode: String,
}

// Test fixtures use many distinct closures. Erase their type once so
// rustc does not generate another full desktop/session engine per fixture.
// Production and the backend integration tests keep the direct callback.
#[cfg(test)]
impl<'a> Engine<Box<dyn Fn(String) + 'a>> {
    pub(super) fn new(invocation: Invocation, emit: impl Fn(String) + 'a) -> Self {
        Self::with_sink(invocation, Box::new(emit))
    }
}

impl<F: Fn(String)> Engine<F> {
    pub(super) fn with_sink(invocation: Invocation, emit: F) -> Self {
        let fake = invocation.args.iter().any(|v| v == "--fake");
        let scoped_drive = private_drive::requested(&invocation);
        let background_read = background_drive::requested(&invocation);
        let private = invocation
            .args
            .iter()
            .any(|v| v == "--private-app" || v.starts_with("--private-app="))
            || (scoped_drive && private_drive::scope(&invocation).is_none());
        let ui_demo_confirm_all = (fake && invocation.args.iter().any(|v| v == "--ui-demo"))
            .then(|| invocation.args.iter().any(|v| v == "--confirm-all"));
        Self {
            #[cfg(all(test, windows, feature = "native-runtime"))]
            current_fixture: None,
            #[cfg(all(test, windows, feature = "native-runtime"))]
            locator_fixture: None,
            #[cfg(all(test, windows, feature = "native-runtime"))]
            position_fixture: None,
            #[cfg(all(test, windows, feature = "native-runtime"))]
            tool_fixture: None,
            #[cfg(all(windows, feature = "native-runtime"))]
            planner_locator: false,
            #[cfg(all(windows, feature = "native-runtime"))]
            locator_click: false,
            #[cfg(all(windows, feature = "native-runtime"))]
            locator_watch: false,
            #[cfg(test)]
            dry_response: None,
            #[cfg(all(test, windows, feature = "native-runtime"))]
            scripted: None,
            aside: None,
            #[cfg(test)]
            window_answer: None,
            #[cfg(test)]
            eyes: None,
            captures: None,
            #[cfg(all(windows, feature = "native-runtime"))]
            policy: super::policy_worker::from_environment(&invocation)
                .ok()
                .map(policy_read::Reads::new),
            local_bar: None,
            dry_handoff: false,
            text_handoff: false,
            visual_handoff: false,
            background_handoff: false,
            classic: false,
            one_app: None,
            lists: false,
            numbers: false,
            door: Door::Open,
            takeover: Default::default(),
            cloud: super::planner::cloud_provider(&invocation),
            key_available: super::planner::cloud_ready,
            #[cfg(all(windows, feature = "native-runtime"))]
            running_apps: super::desktop::apps_at_start,
            demo_policy: demo_drive::Policy::new(&invocation),
            // No test writes to the folder of whoever runs it.
            run_logs: super::run_log::folder(|name| std::env::var_os(name)).filter(|_| !cfg!(test)),
            invocation,
            fake,
            ui_demo_confirm_all,
            follow_mode: false,
            follow_apart: false,
            #[cfg(all(windows, feature = "native-runtime"))]
            completed: None,
            scoped_drive,
            background_read,
            private,
            heard: None,
            desktop: None,
            warm: Desktop::warm,
            controls: Default::default(),
            seat: Default::default(),
            task: None,
            scrubber: std::sync::LazyLock::new(Scrubber::new),
            emit,
            mode: "act".into(),
        }
    }

    #[cfg(all(test, windows, any(feature = "qa-agent", not(feature = "qa-shell"))))]
    pub(super) fn check_bench_recap(&self, mode: &str) {
        let task = self.task.as_ref().unwrap();
        let Route::PlannerConsent(goal, Some(recap)) = &task.route else {
            panic!("expected pending recap")
        };
        assert!(task.mode == mode && task.observation.is_none() && self.desktop.is_none());
        assert!(
            goal == "What changed?"
                && recap.request == "Check the draft."
                && recap.summary == "The draft says \"Ready\"."
        );
    }

    pub(super) fn has_driver(&self) -> bool {
        self.desktop.as_ref().is_some_and(Desktop::connected) || self.takeover.has_driver()
    }
    pub(super) fn retire_driver(&mut self) {
        if let Some(desktop) = &mut self.desktop {
            desktop.retire();
        }
        self.takeover.retire_driver();
        if let Some(task) = &mut self.task {
            task.observation = None;
        }
    }

    pub(super) fn watching_input(&self, answering: bool) -> bool {
        !self.fake
            && !self.private
            && self.task.as_ref().is_some_and(|task| {
                (task.mode == "act"
                    || self.text_handoff
                    || self.preview_only()
                    || self.scoped_drive
                    || self.by_policy()
                    || self.background_read)
                    // The person does the steps of a guide, not Vayun.
                    && !task.walking()
                    // Nothing runs yet. The press that sent the task is no touch.
                    && !self.controls.gated()
                    // Hands take over a pause that voice asked for.
                    && (!task.paused || task.held == Some(Holder::Voice))
                    && (answering || task.waiting.is_none())
            })
    }

    /// The person's hands do not pause this task (`_hands_pause` in session.py).
    pub(super) fn hands_free(&self) -> bool {
        self.task.as_ref().is_some_and(|task| task.apart || task.mode != "act")
    }

    fn preview_only(&self) -> bool {
        self.invocation.args.iter().any(|flag| {
            matches!(
                flag.as_str(),
                "--local-preview" | "--local-dry" | super::hosted::GUIDE | super::hosted::DRY
            )
        })
    }

    fn local_guide(&self, task: &Task) -> bool {
        if self.text_handoff {
            return task.mode == "guide" && self.text_task(task);
        }
        if self.hosted_guide(task) {
            return true;
        }
        cfg!(all(windows, feature = "native-drive"))
            && task.mode == "guide"
            && std::env::var_os("VAYUN_LOCAL_PREVIEW").is_none()
            && task.planning()
            && self.local_bar.is_some()
            && !self.fake
            && !self.private
            && !self.classic
            && !self.dry_handoff
            && !self.visual_handoff
            && self.cloud.is_none()
            && super::planner::overlay_model(&self.invocation, "--local-preview").is_some()
    }

    fn by_policy(&self) -> bool {
        self.invocation.args.iter().any(|flag| flag == "--task-policy")
    }

    fn text_act(&self) -> bool {
        self.invocation.args.iter().any(|flag| flag == "--local-act")
    }

    /// This worker works in a background window now, not in front.
    fn background_planner(&self) -> bool {
        self.background_worker() && !self.ahead()
    }

    // A client flag never grants a window or editor profile. Recheck the
    // worker binding before approval and again immediately before dispatch.
    fn background_origin(&self) -> bool {
        !self.private
            && !self.classic
            && !self.dry_handoff
            && !self.visual_handoff
            && self.captures.is_none()
            && if self.background_handoff {
                self.local_bar.is_none() && background_drive::valid_handoff(&self.invocation)
            } else {
                self.local_bar.is_some() && background_drive::valid_bar(&self.invocation)
            }
    }

    /// The person's picked app for a bar task in Private mode.
    fn private_scope(&self) -> Option<&str> {
        self.one_app
            .as_deref()
            .or_else(|| super::private_bar::scope(&self.invocation))
    }

    /// A confined task comes from the bar or from an MCP request, by its own
    /// constructor or its own marker. It is never both or neither.
    fn confined_origin(&self) -> bool {
        let handed_over = self.text_handoff
            || self.dry_handoff
            || self.background_handoff
            || self.background_read
            || self.hosted_worker().is_some_and(|worker| worker.origin.remote());
        self.local_bar.is_some() != handed_over
    }

    /// The modes in which a worker may hold one app apart from its arguments.
    /// A hosted worker's own mode is compared with the request elsewhere.
    fn confined_mode(&self, mode: &str) -> bool {
        match mode {
            "act" => self.text_act() || self.text_handoff || self.background_planner() || self.cloud.is_some(),
            "guide" => !self.text_act() && !self.background_planner(),
            "dry" => self.dry_plan(),
            _ => false,
        }
    }

    fn private_bar(&self) -> bool {
        super::private_bar::requested(&self.invocation)
    }

    /// A model on this PC sees each approved window. Pictures for any other model have rules of their own.
    fn visual(&self) -> bool {
        self.visual_worker() && !self.lists
    }

    /// The kind of worker alone. One in a background window may have lists in place of pictures.
    fn visual_worker(&self) -> bool {
        self.cloud.is_none()
            && self.invocation.args.iter().any(|flag| {
                matches!(
                    flag.as_str(),
                    "--local-visual"
                        | background_drive::BAR
                        | background_drive::GESTURE_BAR
                        | background_drive::EDITOR_BAR
                        | background_drive::MULTI_EDITOR_BAR
                        | background_drive::HANDOFF
                        | background_drive::HANDOFF_EDITOR
                        | background_drive::HANDOFF_MULTI_EDITOR
                        | "--private-visual"
                )
            })
    }

    /// The person approved the step in the overlay, which may still have the focus. A hosted MCP task asks there too.
    fn waits_for_bar(&self, task: &Task) -> bool {
        !self.background_planner() && (self.watched(task) || self.cloud.is_some())
    }

    /// Workers that take no step unless the person's own input is watched.
    fn watched(&self, task: &Task) -> bool {
        self.local_guide(task)
            || self.text_handoff
            || self.shows(task)
            || self.gives_lists()
            || self.cloud_bar()
            || self.text_act()
            || self.dry_plan()
    }

    fn consume_notes(&self, msg: &mut Value) -> Result<Option<Box<Value>>, &'static str> {
        if msg.get("notes").is_none() {
            return Ok(None);
        }
        if !cfg!(windows)
            || self.local_bar.is_none()
            || self.classic
            || self.private
            || self.fake
            || (steering::model(&self.invocation).is_none() && !self.cloud_bar() && !self.by_policy())
        {
            return Err(RESTRICTED);
        }
        let selected = super::app_notes::select(msg, self.private_scope()).map_err(|()| RESTRICTED)?;
        // The app in front only chose among the notes. It goes no further.
        let fields = msg.as_object_mut().ok_or(RESTRICTED)?;
        fields.remove("notes");
        fields.remove("front_app");
        if let Some(selected) = &selected {
            for (app, values) in selected.as_object().ok_or(RESTRICTED)? {
                if self.scrubber.text(app) != *app {
                    return Err(NOTE_KEPT);
                }
                for entry in values.as_array().ok_or(RESTRICTED)? {
                    let note = entry.as_str().ok_or(RESTRICTED)?;
                    if self.scrubber.text(note) != note {
                        return Err(NOTE_KEPT);
                    }
                }
            }
        }
        Ok(selected.map(Box::new))
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    fn local_visual_bar(&self) -> bool {
        self.local_bar.is_some()
            && self.invocation.args.get(1).is_some_and(|s| s == "--local-visual")
            && super::visual_model(&self.invocation).is_some()
            && !self.fake
            && !self.private
            && !self.scoped_drive
            && !self.background_read
            && !self.classic
            && !self.dry_handoff
            && !self.visual_handoff
            && !self.background_handoff
            && self.captures.is_none()
            && self.cloud.is_none()
            && self.policy.is_none()
    }

    #[cfg(all(windows, feature = "native-runtime"))]
    fn initial_visual_task(&self, task: &Task) -> bool {
        self.local_visual_bar()
            && task.mode == "act"
            && task.steps == 0
            && task.notes.is_none()
            && !task.paused
            && task.observation.is_none()
            && task.changes.original()
            && task.waiting.is_none()
    }

    fn consent(&mut self, task: &mut Task) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        if matches!(task.route, Route::Policy) {
            return self.policy_question(task);
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.current_request(task) {
            return self.confirmation(
                task,
                Approval::Current(None),
                "Identify the foreground window on this PC? Vayun checks its app, title and focus locally. No image or model request yet. You can review the app before sharing an image.".into(),
            );
        }
        let (turns, steps) = (MAX_TURNS, HISTORY);
        let question = if self.text_handoff {
            let Some(question) = self.text_question(task) else {
                self.end(task, RESTRICTED);
                return false;
            };
            question
        } else if self.cloud.is_some() {
            let question = if task.changes.needs_consent() && self.local_bar.is_some() {
                self.change_question(task)
            } else {
                self.hosted_question(task)
            };
            let Some(question) = question else {
                self.end(task, RESTRICTED);
                return false;
            };
            question
        } else if self.dry_plan() {
            let Some(question) = self.dry_question(task) else {
                self.end(task, RESTRICTED);
                return false;
            };
            question
        } else if task.changes.needs_consent() && self.local_bar.is_some() {
            let Some(question) = self.change_question(task) else {
                self.end(task, RESTRICTED);
                return false;
            };
            question
        } else if matches!(task.route, Route::PlannerConsent(_, Some(_))) && !self.background_worker() {
            let Some((provider, model)) = super::recap_model(&self.invocation) else {
                self.end(task, RESTRICTED);
                return false;
            };
            if self.scrubber.text(model) != model {
                self.end(task, RESTRICTED);
                return false;
            }
            let detail: String = if self.gives_lists() {
                self.lists_detail(task)
            } else if self.visual() {
                format!("Requests can include the {steps} recent actions, typed text and the latest approved window image. Each read and input needs separate approval.")
            } else if self.text_act() {
                format!("Requests can include {steps} recent actions, typed text and short window captions. No screenshots or OCR. Each read and input needs separate approval.")
            } else if self.local_guide(task) {
                format!("Requests can include the {steps} last steps it showed and short app captions. The first look at an app needs separate approval, which says what more it covers. Steps are only shown. No input.")
            } else {
                "Each read requires approval. Only short app captions can be shared. Stop at the first suggested input without sending it.".into()
            };
            let app = match self.private_scope() {
                Some(app) => format!(" Private mode: only the selected app “{app}”, and its name is shared."),
                None => String::new(),
            };
            format!("Include the previous request and summary with this follow-up to {provider}/{model} on this PC?{app} Up to {turns} requests. The local service may retain or forward data. {detail}")
        } else if self.gives_lists() {
            let Some(question) = self.lists_question(task) else {
                self.end(task, RESTRICTED);
                return false;
            };
            question
        } else if self.visual() {
            let Some((provider, model)) = super::visual_model(&self.invocation) else {
                self.end(task, RESTRICTED);
                return false;
            };
            if self.scrubber.text(model) != model {
                self.end(task, RESTRICTED);
                return false;
            }
            // Only the bar carries a local note policy. A visual Handoff
            // returns a summary even when questions stay on this PC.
            let sharing = if self.local_bar.is_none() {
                let receives = "The requesting MCP client receives the summary. With client forms it can see proposed text before approval.";
                format!(" {}", task.changes.client(receives))
            } else {
                String::new()
            };
            let client = task.changes.client("The MCP client receives the summary.");
            if self.private_bar() {
                let Some(app) = super::private_bar::scope(&self.invocation) else {
                    self.end(task, RESTRICTED);
                    return false;
                };
                format!("Let {provider}/{model} on this PC work only in the selected Private app “{app}”? Up to {turns} requests can include the goal, app name, {steps} recent actions with typed text and the latest approved foreground image. The local server may retain or forward data. If the task explicitly names this app, Vayun may propose an image read before the first model request. Each read and input needs separate approval.")
            } else if self.visual_handoff {
                format!("Let {provider}/{model} on this PC plan the MCP task? Up to {turns} requests can include the task, {steps} recent actions with typed text, and the latest approved foreground image. The server may retain or forward them. {client}{} Each image, local text check and input needs separate approval. Local checks keep recognized text and comparison pixels on this PC.", self.forms_note(task))
            } else if self.background_handoff {
                if !self.background_origin() {
                    self.end(task, RESTRICTED);
                    return false;
                }
                let edit = if background_drive::multi_editor(&self.invocation) {
                    " Up to three distinct edits to an already focused text box require separate approval and fresh images. Images may show typed text."
                } else if background_drive::planner_editor(&self.invocation) {
                    " Also allow proposals for at most one edit of an already focused text box. Images may show typed text."
                } else {
                    " No typing or shortcuts."
                };
                format!("Let {provider}/{model} on this PC plan the MCP task in one background window? Up to {turns} requests may include the task, recent actions and the latest approved image even if covered. The server may retain or forward data. {client} Approve each image, left, right or double click, scroll and drag separately in Vayun.{edit}")
            } else if background_drive::planner_editor(&self.invocation) {
                let limit = if background_drive::multi_editor(&self.invocation) {
                    "up to three distinct edits with fresh images"
                } else {
                    "at most one edit"
                };
                format!("Let {provider}/{model} on this PC work in one background window? Up to {turns} requests may share your task, recent actions and approved images even if covered. Images can show typed text. The server may retain or forward data. Ask in Vayun before each image, click, scroll, drag and {limit} of an already focused text box. No shortcuts or focus changes.")
            } else if background_drive::gestures(&self.invocation) {
                format!("Let {provider}/{model} on this PC work in one background window? Up to {turns} requests can include your task, recent actions and the latest approved image even if covered. The server may retain or forward data. Each image, left, right or double click, scroll and drag needs a separate approval. No typing or shortcuts.")
            } else if self.background_worker() {
                format!("Let {provider}/{model} on this PC work in one background window? Up to {turns} requests can include the goal, recent actions and the latest approved image even if covered. The server may retain or forward data. Every image and left click needs separate approval.")
            } else {
                format!("Let {provider}/{model} on this PC plan this task? Up to {turns} requests can include the goal, {steps} recent actions with typed text, and the latest approved window image. The local server may retain or forward data. Each read and input needs separate approval.{sharing}")
            }
        } else if self.text_act() {
            let Some((provider, model)) = super::follow_up_model(&self.invocation) else {
                self.end(task, RESTRICTED);
                return false;
            };
            if self.scrubber.text(model) != model {
                self.end(task, RESTRICTED);
                return false;
            }
            match &self.one_app {
                Some(app) => format!("Let {provider}/{model} on this PC work only in the selected Private app “{app}”? Up to {turns} requests can include the goal, the app name, {steps} recent actions with typed text, and short captions of its window. No screenshots or OCR. The local server may retain or forward data. Each read and input needs separate approval."),
                None => format!("Let {provider}/{model} on this PC plan this task? Up to {turns} requests can include the goal, {steps} recent actions with typed text, and short window captions. No screenshots or OCR. The local server may retain or forward data. Each read and input needs separate approval."),
            }
        } else if let (Some(app), true) = (&self.one_app, self.local_guide(task)) {
            format!("Let the local model guide you in the selected Private app “{app}”, one step at a time? Up to {turns} requests may send your task, the app name, the {steps} last steps it showed and short captions of it. Reading it needs separate approval. No other app, screenshots, OCR or input. The local server may retain or forward data.")
        } else if self.local_guide(task) {
            format!("Let the local model guide you one step at a time? Up to {turns} requests may send your task, the {steps} last steps it showed and short app captions. Reading an app needs separate approval. No screenshots, OCR or input go to it. The local server may retain or forward data.")
        } else if let (Some(app), true) = (&self.one_app, self.preview_only()) {
            format!("Let the local model plan from this task, the name of the selected Private app “{app}” and short captions of it? No other app. The local server may retain or forward data. Every read requires approval. Stop at the first suggested input without sending it.")
        } else if self.preview_only() {
            "Let the local model plan from this task and short app captions? Every read requires approval. Stop at the first suggested input without sending it.".into()
        } else {
            "Send this task and short text results to the configured local model? Each desktop action will require approval.".into()
        };
        let question = if let Some(notes) = task.notes.as_ref().filter(|_| self.cloud.is_none()) {
            let Some((provider, model)) = steering::model(&self.invocation) else {
                self.end(task, RESTRICTED);
                return false;
            };
            if self.scrubber.text(model) != model {
                self.end(task, RESTRICTED);
                return false;
            }
            let (count, whose) = (hosted::note_count(notes), self.whose_notes());
            format!("Include {count} saved app note(s) for {whose} with each call to {provider}/{model} on this PC? The service may retain or forward them. {question}")
        } else {
            question
        };
        // The usual question of a background task states all the rest. A hosted model has one of its own.
        let question = if self.cloud.is_some() || !self.background_worker() || task.changes.needs_consent() {
            question
        } else if matches!(task.route, Route::PlannerConsent(_, Some(_))) {
            format!(
                "Include the previous request and summary with this follow-up. {question}{}",
                self.only_app()
            )
        } else {
            format!("{question}{}", self.only_app())
        };
        let question = self.with_controls(task, self.except_takeover(question));
        let question = if self.classic {
            format!("Classic mode. {question}")
        } else if let Some(notice) = task.changes.notice() {
            format!("{notice} {question}")
        } else {
            question
        };
        self.confirmation(task, Approval::Model, question)
    }

    fn pause_for_review(&mut self, task: &mut Task, reason: &str) -> bool {
        let revoking = task.waiting.is_some();
        let keep = self.pause(task, reason);
        // While paused the overlay uses thinking only to reset resumeTo.
        // Otherwise it briefly restores the revoked question on resume.
        if keep && revoking {
            self.simple(task, "thinking");
        }
        keep
    }

    fn invalidate(&mut self, task: &mut Task) {
        if let Route::Model(planner) = &mut task.route {
            planner.cancel_batch();
        }
        task.observation = None;
        if let Some(desktop) = &mut self.desktop {
            desktop.invalidate();
        }
    }

    fn event(&self, task: &Task, kind: &str, fields: Value) {
        if let ("step", Some(title)) = (kind, fields["title"].as_str()) {
            self.follow_step(task, title);
        }
        if matches!(kind, "done" | "stopped" | "failed") {
            self.log_return(task);
        }
        task.log_event(kind);
        self.show(task, kind, fields);
    }

    /// The event alone. Voice hears nothing of it.
    fn show(&self, task: &Task, kind: &str, mut fields: Value) {
        fields["dir"] = json!("event");
        fields["type"] = json!(kind);
        fields["task"] = json!(task.id);
        (self.emit)(scrub::line(fields));
    }

    fn simple(&self, task: &Task, kind: &str) {
        self.event(task, kind, json!({}));
    }

    fn reply(&self, id: Option<&str>, outcome: &str, note: &str, content: Vec<Value>) {
        let Some(id) = id else { return };
        (self.emit)(scrub::line(json!({"dir":"reply","type":"step_result","id":id,"outcome":outcome,
          "content":content,"note":note,"is_error":outcome=="failed"})));
    }

    fn clear(&mut self, task: &mut Task, outcome: &str, note: &str) {
        self.controls.drop_question();
        #[cfg(all(windows, feature = "native-runtime"))]
        if let Some(reads) = &mut self.policy {
            reads.rest();
        }
        if let Route::DemoDrive(demo) = &mut task.route {
            if let Some(id) = demo.abort() {
                self.reply(Some(&id), outcome, note, vec![]);
            }
        }
        let deferred = match task.deferred.take().map(|work| *work) {
            Some(hold::Deferred::Ask(prompt)) => Some(prompt),
            Some(hold::Deferred::Step(msg)) => {
                self.reply(field(&msg, "id", 256), outcome, note, vec![]);
                None
            }
            _ => None,
        };
        if let Some(Prompt {
            kind: Approval::Operation(op),
            ..
        }) = task.waiting.take().or(deferred)
        {
            self.reply(op.id.as_deref(), outcome, note, vec![]);
        }
        self.invalidate(task);
    }

    fn end(&mut self, task: &mut Task, reason: &str) {
        self.clear(task, "stopped", reason);
        // The overlay requires both strings. A driver failure can occur
        // after input, so never infer that nothing changed.
        let reason = self.scrubber.text(reason);
        self.remember(task, &reason);
        self.event(task, "failed", json!({"reason":reason, "detail":""}));
    }

    fn done(&mut self, task: &mut Task, summary: &str) {
        self.invalidate(task);
        let clean = self.scrubber.text(summary);
        self.remember(task, &clean);
        self.event(task, "done", json!({"summary":clean,"steps":task.steps}));
    }

    fn confirmation(&mut self, task: &mut Task, kind: Approval, mut question: String) -> bool {
        if let (Approval::Model, Some(note)) = (&kind, &task.cut_note) {
            question.insert_str(0, note);
        }
        if let (Approval::Model, Some(note)) = (&kind, task.earlier.as_ref().and_then(|earlier| earlier.note())) {
            question.insert_str(0, &note);
        }
        if let (Approval::Operation(_), Some(reason)) = (&kind, task.refused.take()) {
            question = format!("The last step did not run: {reason} {question}");
        }
        self.ask(task, kind, question)
    }

    /// Also for a question that a hold put off. It has its notes already.
    fn ask(&mut self, task: &mut Task, kind: Approval, question: String) -> bool {
        let mut random = [0u8; 16];
        if getrandom::fill(&mut random).is_err() {
            if let Approval::Operation(op) = kind {
                self.reply(op.id.as_deref(), "not_run", INTERRUPTED, vec![]);
            }
            self.end(task, "Could not request approval.");
            return false;
        }
        // A presentation hint for the bar. The random id is still single-use.
        #[cfg(all(windows, feature = "native-runtime"))]
        let current = matches!(kind, Approval::Current(_) | Approval::Locator(_));
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let current = false;
        let sees = self.model_sees(task);
        let prefix = if current
            || self.scoped_drive
            || task.locating()
            || background_drive::editor(&self.invocation)
            || self.by_policy()
            || self.cloud_bar()
            || (sees && !self.form_may_ask(task, &kind))
            || self.background_worker()
            || self.private_bar()
            || self.one_app.is_some()
            // It names a program that the client has not been told of.
            || matches!(&kind, Approval::Operation(op) if self.on_screen(&op.data))
            // The person's own words are in it. No client form shows them.
            || (self.local_bar.is_none() && !task.changes.original())
        {
            "native-private"
        } else if self.dry_plan()
            || task.notes.is_some()
            || task.changes.needs_consent()
            || matches!(task.route, Route::PlannerConsent(_, Some(_)))
        {
            // A revised goal has a new disclosure even without a prior recap.
            "native-recap"
        } else if sees
            || self.background_read
            || self.visual()
            || (matches!(kind, Approval::Operation(_)) && self.local_guide(task))
            || question.contains(CAUTION)
        {
            // For local approval, read the full action below the warning
            // before a shortcut or the panel can grant permission.
            "native-visual"
        } else {
            "native"
        };
        let id = format!("{prefix}-{:032x}", u128::from_le_bytes(random));
        let mut prompt = Prompt {
            id,
            kind,
            question,
            issued: Instant::now(),
        };
        let apart = self.words_apart(task, &prompt.kind);
        let words = self.words_may_leave().then(|| {
            let said = apart.as_ref().map(|said| format!(" {said}")).unwrap_or_default();
            self.scrubber.text(&(prompt.question.clone() + &said))
        });
        if !self.controls.ask(&prompt.id, prompt.kind.about(), words.as_deref()) {
            // Someone holds the task. Ask when they let go of it.
            prompt.id.clear();
            return self.held_back(task, hold::Deferred::Ask(prompt));
        }
        let mut fields = json!({"id":prompt.id,"question":prompt.question,"allow":"Allow"});
        if let Some(said) = apart {
            fields["called"] = json!(said);
        }
        if let Approval::Operation(op) = &prompt.kind {
            if self.ui_demo_confirm_all.is_some() && matches!(task.route, Route::Script { .. }) {
                // The overlay uses the exact title and verb of the fixed demo script.
                fields["question"] = json!(format!("{}?", op.title));
                fields["allow"] = json!(op.title.split_whitespace().next().unwrap_or("Allow"));
            }
            if let Some(step) = &op.id {
                fields["step_id"] = json!(step);
            }
            if let Some(button) = self.takeover_button(&op.data) {
                fields["allow"] = json!(button);
            }
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if let Approval::Locator(stage) = &prompt.kind {
            stage.show(&mut fields);
        }
        task.waiting = Some(prompt);
        task.hold();
        self.event(task, "confirm", fields);
        true
    }

    pub(super) fn accept(&mut self, msg: Value, cancelled: &Arc<AtomicBool>) {
        let adrift = self.adrift() && msg["dir"] == "command";
        if hold::wake(&msg) {
            self.control(cancelled);
        } else {
            self.command(msg, cancelled);
        }
        self.settle(adrift, cancelled);
    }

    fn command(&mut self, msg: Value, cancelled: &Arc<AtomicBool>) {
        if self.mode_for_the_next(&msg) {
            return;
        }
        if self.text_handoff && self.revoke_text_command(&msg) {
            return;
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.completed.is_some() && !self.awaiting_hosted_follow_up(&msg) {
            self.completed = None;
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.task.as_ref().is_some_and(Task::locating) {
            self.locator_command(&msg, cancelled);
            return;
        }
        let kind = msg["type"].as_str().unwrap_or("");
        // A reply can win the mailbox race with the deadline. Never let it
        // revive an expired question, even if the timer has not polled yet.
        if kind == "answer" && !cancelled.load(Ordering::Acquire) {
            self.expire_approval(Instant::now());
        }
        if kind == "private_mode" && msg["on"] != false {
            self.seat.forget();
        } else if kind == "stop" && self.local_bar.is_some() && self.task.is_none() {
            // A task that is open says itself how it ended. One that waits for its sentence goes on from the turn kept here.
            self.seat.stopped_late(&msg["task"]);
        }
        if kind != "follow_up" {
            self.follow_mode = false;
            self.follow_mode = kind == "set_mode"
                && self.exact_mode(&msg)
                && self.task.is_none()
                && msg["dir"] == "command"
                && msg
                    .get("background")
                    .is_none_or(|b| b == false || (b == true && self.background_planner()));
            self.follow_apart = self.follow_mode && msg["background"] == true;
        }
        if kind == "set_live_voice" {
            (self.emit)(
                json!({"dir":"event","type":"live_voice","on":false,"connected":false,
                "spent_usd":0.0,"reason":if msg["on"]==true {RESTRICTED} else {""}})
                .to_string(),
            );
            return;
        }
        if kind == "input_settings" {
            self.demo_policy.update(&msg);
            if self.ui_demo_confirm_all.is_some() {
                self.ui_demo_confirm_all = Some(msg["confirm_all"] != false);
            }
        }
        if kind == "private_mode" {
            // Only a fresh invocation may change or release the one-app scope.
            self.private = self.scoped_drive
                || self.background_read
                || self.private_bar()
                || self.one_app.is_some()
                || msg["on"] != false;
        }
        if kind == "set_mode" {
            self.mode = msg["mode"].as_str().unwrap_or("").into();
        }
        let Some(mut task) = self.task.take() else {
            let recalls = msg.get("previous_request").is_some() || msg.get("previous_summary").is_some();
            if kind == "follow_up" && msg["steer"] == true && !recalls {
                // Sent while the task ended. It changes nothing and starts nothing.
                let task = field(&msg, "task", 256).unwrap_or_default();
                (self.emit)(json!({"dir":"event","type":"steer","task":task,"state":"not_taken"}).to_string());
            } else if self.is_early(&msg) {
                self.begin_early(msg, cancelled);
            } else if matches!(kind, "start" | "drive" | "follow_up") {
                self.begin(msg, cancelled);
            } else if kind == "step" {
                self.reply(field(&msg, "id", 256), "no_task", "No active Drive task.", vec![]);
            }
            return;
        };
        let global = matches!(kind, "private_mode" | "input_settings");
        if !global && msg["task"] != task.id {
            // The backend rotates the cancellation token before checking
            // ownership. A stale stop must not strand a different UI demo.
            if matches!(kind, "pause" | "stop") {
                if let Route::DemoDrive(demo) = &mut task.route {
                    demo.rebind(cancelled);
                }
                if let Route::Model(planner) = &mut task.route {
                    planner.rebind_delay(cancelled);
                }
                task.walk_on(cancelled);
                if let Route::Script {
                    delay: Some((_, owner)),
                    ..
                } = &mut task.route
                {
                    *owner = cancelled.clone();
                }
            }
            if kind == "step" {
                self.reply(
                    field(&msg, "id", 256),
                    "no_task",
                    "The task does not own this step.",
                    vec![],
                );
            }
            self.task = Some(task);
            return;
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.by_policy() {
            let keep = self.policy_command(&mut task, &msg, cancelled);
            if keep {
                self.task = Some(task);
            }
            return;
        }
        if let Some(keep) = self.while_said(&mut task, &msg) {
            if keep {
                self.task = Some(task);
            }
            return;
        }
        if kind == "follow_up" && msg["steer"] == true && task.drive() {
            // The MCP client drives. A change typed here has nobody to read it.
            self.steered(&task, &msg["text"], false);
            self.task = Some(task);
            return;
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if kind == "follow_up" && super::locator::marked(&msg) {
            if msg["steer"] == true {
                self.steered(&task, &msg["text"], false);
            }
            self.end(&mut task, RESTRICTED);
            return;
        }
        let keep = match kind {
            "private_mode"
                if self.background_worker()
                    || self.private_bar()
                    || self.one_app.is_some()
                    || self.classic
                    || self.visual_handoff =>
            {
                self.end(&mut task, RESTRICTED);
                false
            }
            // These switches never widen what the task may reach. Its open
            // question goes and the next one is asked under the new switches.
            "input_settings" if !task.drive() && msg["background"] != true => {
                self.pause_for_review(&mut task, "Settings changed. Resume to review the next step.")
            }
            "stop" => {
                self.keep_words(&mut task);
                self.clear(&mut task, "stopped", "Stopped.");
                self.stopped(&mut task);
                false
            }
            "pause" => self.pause(&mut task, "Holding…"),
            "follow_up" if self.classic && msg["steer"] == true => {
                self.steered(&task, &msg["text"], false);
                self.end(
                    &mut task,
                    "Classic stopped. Start a fresh task for the new instruction.",
                );
                false
            }
            "follow_up" if !task.drive() && msg["steer"] == true => self.change(&mut task, msg, cancelled),
            "resume" => self.resume(&mut task, cancelled),
            "private_mode" if task.planning() && !self.private && msg["background"] != true => {
                self.pause_for_review(&mut task, "Settings changed. Resume to review the next step.")
            }
            "private_mode" | "input_settings" => {
                self.clear(&mut task, "not_run", INTERRUPTED);
                if (self.private && kind != "input_settings")
                    || !task.drive()
                    || !supported_mode(&task.mode)
                    || msg["background"] == true
                {
                    self.end(&mut task, RESTRICTED);
                    false
                } else if task.paused {
                    true
                } else {
                    self.simple(&task, "thinking");
                    true
                }
            }
            // The pending control owns this transition; keep the unexecuted
            // proposal until it can be revoked by pause/stop/settings.
            "answer" if !task.drive() && cancelled.load(Ordering::Acquire) => true,
            // No question, so nothing is allowed by it: the person is done with
            // the step on screen.
            "answer" if task.has_step() && msg["id"].as_str().is_some_and(|id| id.starts_with("guide-")) => {
                self.step_done(&mut task, &msg)
            }
            "answer" if !task.paused && task.waiting.as_ref().is_some_and(|p| msg["id"] == p.id) => {
                let prompt = task.waiting.take().unwrap();
                let allow = msg["allow"] == true
                    && prompt.issued.elapsed() < expiry::LIFETIME
                    && !cancelled.load(Ordering::Acquire);
                if self.yes_is_void(&prompt.id, allow, true) {
                    self.held_back(&mut task, hold::Deferred::Ask(prompt));
                    self.task = Some(task);
                    return;
                }
                if allow && matches!(prompt.kind, Approval::Model) {
                    task.cut_note = None;
                    if let Route::Model(planner) = &mut task.route {
                        planner.ask_agreed();
                    }
                }
                match prompt.kind {
                    Approval::Model
                        if allow
                            && (task.changes.needs_consent() || self.dry_plan())
                            && matches!(task.route, Route::Model(_)) =>
                    {
                        self.review_change(&mut task, cancelled)
                    }
                    Approval::Model if allow && matches!(task.route, Route::Model(_)) => {
                        self.asked_again(&mut task, cancelled)
                    }
                    Approval::Model if allow => {
                        task.changes.consented();
                        let Route::PlannerConsent(goal, recap) = &mut task.route else {
                            self.end(&mut task, INTERRUPTED);
                            return;
                        };
                        match Planner::with_recap(&self.invocation, goal, recap.take()) {
                            Ok(mut planner) => {
                                if let Some(app) = &self.one_app {
                                    planner.confine(app);
                                }
                                if self.lists {
                                    if let Err(reason) = planner.enable_lists() {
                                        self.end(&mut task, reason);
                                        return;
                                    }
                                }
                                self.number_planner(&mut planner);
                                if let Some(earlier) = &task.earlier {
                                    planner.remember(earlier.turns.clone());
                                }
                                if self.takeover_offered() {
                                    planner.allow_takeover();
                                }
                                if self.local_guide(&task) {
                                    planner.enable_guide();
                                } else if self.bar_plans(&task) {
                                    planner.enable_bar_plans();
                                }
                                #[cfg(all(windows, feature = "native-runtime"))]
                                if self.searches_first(&task) {
                                    planner.offer_lookup();
                                }
                                #[cfg(all(windows, feature = "native-runtime"))]
                                planner.offer_tools(self.offered_tools(&task));
                                if !self.dry_plan() {
                                    planner.set_notes(task.notes.take());
                                }
                                task.route = Route::Model(Box::new(planner));
                                self.plan(&mut task, None, None, cancelled)
                            }
                            Err(reason) => {
                                self.end(&mut task, reason);
                                false
                            }
                        }
                    }
                    #[cfg(all(windows, feature = "native-runtime"))]
                    Approval::Current(pin) if allow => {
                        self.current_approved(&mut task, &msg, pin, prompt.issued, cancelled)
                    }
                    #[cfg(all(windows, feature = "native-runtime"))]
                    Approval::Locator(locator::Stage::Tool(step)) if allow => {
                        self.tool_step(&mut task, *step, prompt.issued, cancelled)
                    }
                    Approval::Operation(op) if allow && self.local_guide(&task) => {
                        self.guide_look(&mut task, op, cancelled)
                    }
                    // Only a look. The person may go on with their mouse and keyboard.
                    Approval::Operation(op) if allow && self.dry_plan() => {
                        input_monitor::alongside(|| self.execute(&mut task, op, cancelled))
                    }
                    Approval::Operation(op) if allow => self.execute(&mut task, op, cancelled),
                    // The step stays on screen. Without a yes nothing looks.
                    Approval::Operation(_) if task.has_step() => self.end_walk(&mut task),
                    Approval::Operation(_) if self.dry_plan() => self.plan_unseen(&mut task, cancelled),
                    Approval::Operation(op) if task.drive() => {
                        self.invalidate(&mut task);
                        self.simple(&task, "thinking");
                        self.reply(op.id.as_deref(), "not_run", "Approval was skipped or expired.", vec![]);
                        true
                    }
                    Approval::Operation(_) if self.fake => self.script(&mut task, cancelled),
                    _ => {
                        self.invalidate(&mut task);
                        self.stopped(&mut task);
                        false
                    }
                }
            }
            "step" => self.step(&mut task, &msg, cancelled),
            "finish" if task.simulating() => {
                self.end(&mut task, INTERRUPTED);
                false
            }
            "finish" if task.drive() && task.waiting.is_none() && task.deferred.is_none() && !task.paused => {
                self.done(&mut task, msg["summary"].as_str().unwrap_or(""));
                false
            }
            "follow_up" | "start" | "drive" => {
                self.end(&mut task, "Please start a new task.");
                false
            }
            _ => true,
        };
        if keep {
            self.task = Some(task);
        }
    }

    fn begin(&mut self, mut message: Value, cancelled: &Arc<AtomicBool>) {
        // Consume the previous turn even on malformed or interrupted requests.
        let first = self.seat.is_new();
        let earlier = if self.local_bar.is_some() {
            // Not for a Private or background task, whatever is still kept.
            self.seat.take(&self.invocation, &message).filter(|_| self.converses())
        } else {
            None
        };
        let hosted = self.take_hosted_follow_up(&message) || self.moved_here(&message, earlier.as_ref());
        if (self.text_handoff || super::text_handoff_requested(&self.invocation)) && !self.text_start(&message) {
            if let Some(id) = field(&message, "task", 256) {
                let mut rejected = Task::new(id, "act", Route::PlannerConsent(String::new(), None), None);
                self.end(&mut rejected, RESTRICTED);
            }
            return;
        }
        // Check the original envelope before any optional fields are removed.
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.locator_click || self.locator_watch || super::locator::marked(&message) {
            self.begin_locator(&message, cancelled);
            return;
        }
        self.offer_takeover(false);
        if self.background_planner() {
            if let Some(desktop) = &mut self.desktop {
                desktop.reset_background();
            }
        }
        // Keep Demo, remote Handoff and Drive on their original paths.
        // Their planners do not receive any saved context.
        let notes = if self.local_bar.is_some() {
            self.consume_notes(&mut message)
        } else {
            Ok(None)
        };
        let kept = notes.as_ref().err().copied();
        let follow_apart = std::mem::take(&mut self.follow_apart);
        let apart = self.starts_apart(&message, follow_apart);
        self.offer_takeover(apart);
        // Only a local bar start carries the saved Background mode flag.
        // Authenticated Handoff retains the original, strict Act grammar.
        let background_ok = if self.background_handoff {
            self.background_origin() && super::visual_start(&message)
        } else {
            !self.background_planner()
                || (self.background_origin()
                    && if message["type"] == "follow_up" {
                        // Its mode came just before it, and it has no flag.
                        message.get("background").is_none()
                    } else {
                        // The worker, not this flag, holds the profile. An Act
                        // request comes here too while direct input is chosen.
                        let flag = message.as_object_mut().and_then(|m| m.remove("background"));
                        message["type"] == "start" && flag.is_none_or(|value| value == true)
                    })
        };
        let language_ok = super::reply::consume(&self.invocation, &mut message).is_some();
        let msg = &message;
        let follow_mode = std::mem::take(&mut self.follow_mode);
        let Some(id) = field(msg, "task", 256) else { return };
        let drive = msg["type"] == "drive";
        let scripted_drive = self.invocation.args.iter().any(|v| v == "--demo-drive");
        let mode = if msg["type"] == "follow_up" {
            self.mode.as_str()
        } else {
            msg["mode"].as_str().unwrap_or("")
        };
        let route = if scripted_drive {
            Route::DemoDrive(Box::default())
        } else if drive {
            Route::Drive
        } else if self.fake {
            Route::Script {
                next: 0,
                completed: 0,
                delay: None,
            }
        } else {
            Route::PlannerConsent(String::new(), None)
        };
        let mut task = Task::new(id, mode, route, notes.unwrap_or_default());
        task.apart = apart;
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.by_policy() {
            task.route = Route::Policy;
            let refused = kept.or((!language_ok).then_some(RESTRICTED));
            if self.policy_start(&mut task, msg, refused, cancelled) {
                self.task = Some(task);
            }
            return;
        }
        let continuing =
            msg["type"] == "follow_up" && (hosted || self.visual_worker() || self.text_act() || self.preview_only());
        if msg["type"] == "follow_up"
            && self.converses()
            && ((self.cloud_bar() && !hosted) || (first && earlier.is_none()))
        {
            self.end(&mut task, recall::FORGOTTEN);
            return;
        }
        if !language_ok
            || !background_ok
            || (self.visual_handoff
                && (msg["type"] != "start"
                    || self.local_bar.is_some()
                    || self.captures.is_some()
                    || self.dry_handoff
                    || self.classic
                    || !super::visual_handoff_profile(&self.invocation)
                    || !super::visual_start(msg)))
            || (self.classic
                && (self.local_bar.is_none()
                    || self.dry_handoff
                    || self.captures.is_some()
                    || !super::classic::start(&self.invocation, msg)))
            || (self.one_app.is_some()
                && (!(self.confined_mode(mode) || (drive && self.background_read))
                    || !self.confined_origin()
                    || self.captures.is_some()
                    || (self.dry_handoff && mode != "dry")
                    || self.private_scope().is_none_or(|app| self.scrubber.text(app) != app)))
            || (self.private_bar()
                && (!(msg["type"] == "start" || continuing)
                    || !super::private_bar::admitted(
                        &self.invocation,
                        self.local_bar.is_some(),
                        self.dry_handoff,
                        self.captures.is_some(),
                    )
                    || !super::private_bar::scope(&self.invocation).is_some_and(|app| self.scrubber.text(app) == app)))
            || kept.is_some()
            || !self.valid_cloud_bar_start(msg, mode, hosted)
            || self.private
            || !supported_mode(mode)
            || (continuing && !follow_mode)
            || !self.lists_fit(&task)
            || ((self.visual_worker() || self.text_act() || self.preview_only()) && msg.get("language").is_some())
            || (self.scoped_drive && (!drive || private_drive::scope(&self.invocation).is_none()))
            || (self.background_read
                && (!drive
                    || msg["dir"] != "command"
                    || !background_drive::valid(&self.invocation)
                    || ["early", "background", "steer"]
                        .iter()
                        .any(|k| msg.get(*k).is_some_and(|v| v != false))))
            || (scripted_drive && (!drive || !self.fake || self.ui_demo_confirm_all.is_some()))
            || (self.visual_worker()
                && (mode != "act"
                    || (!continuing && (super::visual_model(&self.invocation).is_none() || !super::visual_start(msg)))))
            || (self.text_act()
                && (self.local_bar.is_none()
                    || mode != "act"
                    || super::follow_up_model(&self.invocation).is_none()
                    || (!continuing && !super::visual_start(msg))))
            || (self.dry_handoff && (!self.dry_origin() || !super::dry_start(msg)))
            || (self.dry_plan()
                && (mode != "dry" || self.dry_model().is_none() || (!continuing && !super::dry_start(msg))))
            || (self.preview_only()
                && (self.fake
                    || (!continuing && msg["type"] != "start")
                    || !matches!(mode, "dry" | "guide")
                    || (!continuing && self.cloud.is_none() && super::planner::endpoint(&self.invocation).is_err())))
            || msg["background"] == true
            || msg["early"] == true
            || msg["steer"] == true
            || self.invocation.args.iter().any(|v| v == "--restricted")
        {
            let reason = super::hosted::refused(&self.invocation).or(kept).unwrap_or(RESTRICTED);
            self.end(&mut task, reason);
            return;
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.background_planner()
            && self.cloud.is_some()
            && !self.gives_lists()
            && !super::planner::takes_pictures(&self.invocation)
        {
            self.end(&mut task, super::planner::NEEDS_PICTURES);
            return;
        }
        self.mode = task.mode.clone();
        self.announce(&mut task, &msg["text"]);
        let keep = if drive {
            true
        } else if self.fake {
            self.script(&mut task, cancelled)
        } else if task.mode != "act" && !self.preview_only() && !self.local_guide(&task) {
            self.end(&mut task, RESTRICTED);
            false
        } else if let Some(goal) = msg["text"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= REQUEST_BYTES)
        {
            let clean = self.scrubber.text(goal);
            if clean == goal {
                // However the task ends from here on, the next request can go on from it.
                task.route = Route::PlannerConsent(clean.clone(), None);
                task.earlier = earlier
                    .filter(|earlier| continuing && earlier.clean(|text| self.scrubber.text(text) == text))
                    .map(Box::new);
                self.hold_place(&task);
                self.log_task(&mut task, goal);
            }
            if clean != goal {
                self.end(&mut task, "Remove sensitive data from the task before planning.");
                false
            } else if !self.cloud_bar() && self.cloud.is_some_and(|provider| !(self.key_available)(provider)) {
                self.end(&mut task, NO_KEY);
                false
            } else if interrupted(cancelled)
                && !self.voice_decides(&task)
                // It is next in the mailbox. A request in two breaths gets here within milliseconds.
                && (input_monitor::interrupted() || !self.controls.cut_for_change())
            {
                self.stopped(&mut task);
                false
            } else {
                let recap = if continuing {
                    let Some(recap) = follow_up::parse(msg, &self.scrubber) else {
                        task.earlier = None;
                        self.end(
                            &mut task,
                            "This follow-up cannot be shared. Start a new request without earlier context.",
                        );
                        return;
                    };
                    Some(recap)
                } else {
                    None
                };
                task.route = Route::PlannerConsent(clean, recap);
                self.first_question(&mut task)
            }
        } else {
            self.end(&mut task, "Invalid task.");
            false
        };
        if keep {
            self.task = Some(task);
        }
    }

    // The overlay shows each simulated operation for one second. Use the
    // existing mailbox timeout, so controls never wait behind a sleeping step.
    pub(super) fn demo_timeout(&self) -> Option<Duration> {
        if !self.controls.free() {
            return None;
        }
        if let Route::DemoDrive(demo) = &self.task.as_ref()?.route {
            return demo.timeout();
        }
        let Route::Script {
            delay: Some((deadline, _)),
            ..
        } = &self.task.as_ref()?.route
        else {
            return None;
        };
        Some(deadline.saturating_duration_since(Instant::now()))
    }

    pub(super) fn advance_demo(&mut self, now: Instant) {
        if !self.controls.free() {
            return;
        }
        let Some(task) = self.task.as_mut() else { return };
        if let Route::DemoDrive(demo) = &mut task.route {
            if let Some((id, text)) = demo.result(now) {
                self.simple(self.task.as_ref().unwrap(), "thinking");
                self.reply(Some(&id), "ran", "", vec![json!({"type":"text","text":text})]);
            }
            return;
        }
        let Route::Script { delay, .. } = &mut task.route else {
            return;
        };
        let Some((deadline, cancelled)) = delay.as_ref() else {
            return;
        };
        // A control already queued in the mailbox owns the next transition.
        if now < *deadline || task.paused || cancelled.load(Ordering::Acquire) {
            return;
        }
        let (_, cancelled) = delay.take().unwrap();
        let mut task = self.task.take().unwrap();
        self.simple(&task, "thinking");
        if self.script(&mut task, &cancelled) {
            self.task = Some(task);
        }
    }

    fn script(&mut self, task: &mut Task, cancelled: &Arc<AtomicBool>) -> bool {
        if cancelled.load(Ordering::Acquire) {
            return true;
        }
        if !self.controls.free() {
            return self.held_back(task, hold::Deferred::Script);
        }
        let Route::Script { next, completed, .. } = &mut task.route else {
            return false;
        };
        let n = *next;
        if n == SCRIPT.len() {
            let count = if *completed == SCRIPT.len() {
                "all ".to_owned()
            } else {
                format!("{completed} of ")
            };
            self.done(task, &format!("Finished {count}{} steps", SCRIPT.len()));
            return false;
        }
        *next += 1;
        let reads = matches!(n, 0 | 3);
        let op = Operation {
            stream: None,
            id: None,
            data: if reads {
                json!({"version":1,"kind":"read"})
            } else {
                json!({"version":1,"kind":"click","app":"Demo","element":if n==1{2}else{7}})
            },
            title: SCRIPT[n].into(),
            code: String::new(),
        };
        // Only the overlay's fixed, simulated menu and Export steps can
        // skip confirmation. MCP Demo still asks for both as before.
        if reads || (task.mode == "act" && self.ui_demo_confirm_all == Some(false)) {
            self.execute(task, op, cancelled)
        } else if task.mode != "act" {
            self.preview(task, None, SCRIPT[n]);
            self.script(task, cancelled)
        } else {
            self.confirmation(task, Approval::Operation(op), format!("Demo: {}?", SCRIPT[n]))
        }
    }

    fn plan(
        &mut self,
        task: &mut Task,
        feedback: Option<&str>,
        image: Option<super::desktop::WindowImage>,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        if interrupted(cancelled) {
            // Not sent, so not counted. The control that cut it comes next.
            return true;
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        if matches!(task.route, Route::Policy) {
            return self.policy_turn(task, cancelled);
        }
        if !self.controls.free() {
            let feedback = feedback.map(str::to_owned);
            return self.held_back(task, hold::Deferred::Plan { feedback, image });
        }
        if self.text_handoff
            && (!self.text_task(task)
                || task.changes.needs_consent()
                || image.is_some()
                || !input_monitor::armed())
        {
            self.end(task, INTERRUPTED);
            return false;
        }
        let shows = self.shows(task) || self.gives_lists();
        let Route::Model(planner) = &mut task.route else {
            return false;
        };
        if (shows || self.text_act() || self.cloud_bar()) && !input_monitor::armed() {
            self.end(task, INTERRUPTED);
            return false;
        }
        if self.dry_plan() {
            // A paused text request needs the same disclosure on resume.
            // Keep the approved selection on the task and recheck it on every send.
            planner.set_notes(task.notes.clone());
        }
        planner.revalidate_notes(self.local_bar.as_ref());
        #[cfg(all(windows, feature = "native-runtime"))]
        if feedback.is_none() && image.is_none() && planner.may_look_first() {
            // The names are compared with the request here and dropped. Without them the model proposes its read.
            if let Ok(running) = (self.running_apps)(&self.invocation.cwd, cancelled) {
                planner.look_first(&running);
            }
            if interrupted(cancelled) {
                return true;
            }
        }
        #[cfg(test)]
        if let Some(fixture) = self.dry_response {
            if self.text_handoff || (self.one_app.is_some() && !self.dry_plan()) {
                let next = planner.text_handoff_fixture(feedback, fixture, cancelled);
                return self.planned(task, next, cancelled);
            }
            assert!((feedback.is_none() || self.dry_plan()) && image.is_none());
            #[cfg(all(windows, feature = "native-runtime"))]
            if self.planner_locator && !self.dry_plan() {
                let next = planner.lookup_fixture(fixture, cancelled);
                return self.planned(task, next, cancelled);
            }
            let next = planner.dry_fixture(feedback, fixture, cancelled);
            return self.planned(task, next, cancelled);
        }
        // A conversation shares the window of a task, never a whole screen.
        if let Some(image) = image
            .as_ref()
            .filter(|image| self.controls.wants_shot() && !image.whole())
        {
            self.controls.show(image.for_voice());
        }
        #[cfg(all(test, windows, feature = "native-runtime"))]
        if let Some(model) = &mut self.scripted {
            let next = planner.next_scripted(feedback, image, model, cancelled);
            return self.planned(task, next, cancelled);
        }
        let next = planner.next(feedback, image, cancelled);
        self.planned(task, next, cancelled)
    }

    // A visual input has exactly one valid successor. Prepare its
    // proposal locally, but never capture on the input's authorization.
    // The model has not yet seen this result or any further steering.
    fn verify_input(&mut self, task: &mut Task, feedback: &str, target: &str, cancelled: &Arc<AtomicBool>) -> bool {
        if !(self.shows(task) || self.gives_lists())
            || self.private
            || self.fake
            || task.mode != "act"
            || !input_monitor::armed()
            || task.paused
            || task.waiting.is_some()
            || interrupted(cancelled)
        {
            // Without a control or a touch behind it, nobody else takes over.
            return if interrupted(cancelled) {
                self.interrupted_result(task, None)
            } else {
                self.pause(task, INTERRUPTED)
            };
        }
        let Route::Model(planner) = &mut task.route else {
            return self.refuse(task, None, RESTRICTED);
        };
        match planner.verification(feedback, cancelled) {
            Ok(Turn::Action(data)) if data["kind"] == READ && data["app"] == target => {
                self.offer(task, None, None, data, cancelled)
            }
            Ok(_) => self.refuse(task, None, INVALID),
            Err(reason) => self.refuse(task, None, reason),
        }
    }

    fn planned(&mut self, task: &mut Task, next: Result<Turn, &'static str>, cancelled: &Arc<AtomicBool>) -> bool {
        task.log_model_call();
        if interrupted(cancelled) {
            return self.cut_off(task);
        }
        if next.is_ok() {
            self.read_changes(task);
        }
        match next {
            #[cfg(all(windows, feature = "native-runtime"))]
            Ok(Turn::Locate(query)) => self.propose_lookup(task, query, false),
            #[cfg(all(windows, feature = "native-runtime"))]
            Ok(Turn::LocateForPlan(query)) => self.propose_lookup(task, query, true),
            #[cfg(all(windows, feature = "native-runtime"))]
            Ok(Turn::Tool(tool)) => self.begin_tool(task, tool, cancelled),
            Ok(Turn::Batch(_) | Turn::Titled(..)) => self.refuse(task, None, INVALID),
            Ok(Turn::Waiting) => {
                if !self.bar_plans(task)
                    || !input_monitor::armed()
                    || task.waiting.is_some()
                    || !task
                        .plan_delay()
                        .is_some_and(|(_, owner)| Arc::ptr_eq(owner, cancelled))
                {
                    return self.refuse(task, None, RESTRICTED);
                }
                task.observation = None;
                self.simple(task, "thinking");
                true
            }
            Ok(Turn::GuideStep(step)) => self.show_step(task, step, cancelled),
            Ok(Turn::DryPlan(steps)) => self.display_plan(task, steps, cancelled),
            Ok(Turn::Done(summary)) if self.dry_plan() => {
                self.done(task, &format!("Dry run only. No input was sent.\n{summary}"));
                false
            }
            Ok(Turn::Done(summary)) => {
                self.done(task, &summary);
                false
            }
            Ok(Turn::Action(mut data)) => {
                // A named Drive read can include OCR. Text planning only
                // has consent for a caption, never text extracted from pixels.
                if data["kind"] == READ && !task.checking_plan() {
                    let view = if self.gives_lists() { "tree" } else { "image" };
                    data["view"] = json!(view);
                }
                self.offer(task, None, None, data, cancelled)
            }
            Err(note) => {
                self.end(task, note);
                false
            }
        }
    }

    fn step(&mut self, task: &mut Task, msg: &Value, cancelled: &Arc<AtomicBool>) -> bool {
        let Some(id) = field(msg, "id", 256) else { return true };
        if !task.drive()
            || task.simulating()
            || task.paused
            || task.waiting.is_some()
            || task.deferred.is_some()
            || interrupted(cancelled)
        {
            self.reply(
                Some(id),
                "not_run",
                "Paused, interrupted or awaiting an answer.",
                vec![],
            );
            return true;
        }
        if !self.controls.free() {
            // Its id counts once it is looked at, after the hold.
            return self.held_back(task, hold::Deferred::Step(msg.clone()));
        }
        if task.seen.len() >= LIMIT || !task.seen.insert(id.to_string()) {
            self.reply(Some(id), "not_run", "Duplicate step or task limit reached.", vec![]);
            return true;
        }
        let source = msg["code"].as_str().unwrap_or("");
        if matches!(task.route, Route::DemoDrive(_)) {
            return self.simulated_step(task, msg, id, source, cancelled);
        }
        if let Some(review) = &task.review {
            // No list, image-only step, window guard or different app may
            // clear the review. Ask for this read just like any other.
            let Some(data) = action::decode(source).filter(|data| review.covers(data) && self.within_scope(data))
            else {
                return self.refuse(task, Some(id), review::LOOK);
            };
            return self.offer(task, Some(id.into()), Some(msg), data, cancelled);
        }
        if !self.fake && msg["risky"] == false {
            if let Some(app) = plan_window(source).filter(|app| self.may_confirm_window(app)) {
                return self.confirm_window(task, id, &app, cancelled);
            }
        }
        if self.background_read {
            let Some(data) = action::decode(source).filter(|a| self.within_scope(a)) else {
                let reason = if self.one_app.is_some() {
                    private_drive::REFUSAL
                } else if background_drive::directed(&self.invocation) {
                    background_drive::DIRECTED_REFUSAL
                } else {
                    background_drive::REFUSAL
                };
                return self.refuse(task, Some(id), reason);
            };
            return self.offer(task, Some(id.into()), Some(msg), data, cancelled);
        }
        if self.scoped_drive {
            // Only the parsed, single named app grammar. Never accept
            // list_apps, global reads, another app or unqualified input.
            let Some(data) = action::decode(source).filter(|a| self.within_scope(a)) else {
                return self.refuse(task, Some(id), private_drive::REFUSAL);
            };
            return self.offer(task, Some(id.into()), Some(msg), data, cancelled);
        }
        let Some(data) = action::decode(source) else {
            return self.refuse(task, Some(id), INVALID);
        };
        if self.fake {
            let Some(code) = action::render(&data) else { return true };
            let title = self.scrubber.text(field(msg, "title", 256).unwrap_or("Demo step"));
            let read = matches!(data["kind"].as_str(), Some(READ | LIST));
            if !read && task.mode != "act" {
                self.preview(task, Some(id), &title);
                return true;
            }
            let op = Operation {
                stream: None,
                id: Some(id.into()),
                data,
                title,
                code,
            };
            if read {
                return self.execute(task, op, cancelled);
            }
            return self.confirmation(task, Approval::Operation(op), "Allow this simulated action?".into());
        }
        self.offer(task, Some(id.into()), Some(msg), data, cancelled)
    }

    /// Whether run_plan may ask about this app here. A read-only background
    /// worker keeps no window to answer from, and no plan could act in it.
    fn may_confirm_window(&self, app: &str) -> bool {
        if self.background_read {
            let own = self.one_app.as_deref().is_none_or(|only| only == app);
            return own && !self.private && background_drive::directed(&self.invocation);
        }
        !self.scoped_drive || (!self.private && private_drive::scope(&self.invocation) == Some(app))
    }

    /// This verifies the single approved window without consuming its
    /// observation, renewing it or enumerating any other windows.
    fn confirm_window(&mut self, task: &mut Task, id: &str, app: &str, cancelled: &AtomicBool) -> bool {
        if !Self::fresh(task, app) {
            return self.refuse(task, Some(id), EXPIRED);
        }
        let label = match self.approved_window(app) {
            Ok(label) => label,
            Err(reason) => return self.refuse(task, Some(id), reason),
        };
        if interrupted(cancelled) {
            return self.refuse(task, Some(id), INTERRUPTED);
        }
        let text = self.scrubber.text(&label);
        self.reply(Some(id), "ran", "", vec![json!({"type":"text","text":text})]);
        true
    }

    fn approved_window(&self, app: &str) -> Result<String, &'static str> {
        #[cfg(test)]
        if let Some(answer) = self.window_answer {
            return answer(app);
        }
        let desktop = self.desktop.as_ref().ok_or(EXPIRED)?;
        if self.background_read {
            let profile = background_drive::profile(&self.invocation).ok_or(EXPIRED)?;
            return desktop.background_window(app, profile);
        }
        desktop.foreground(app)
    }

    fn refuse(&mut self, task: &mut Task, id: Option<&str>, note: &str) -> bool {
        self.invalidate(task);
        if task.drive() {
            self.reply(id, "not_run", note, vec![]);
            true
        } else {
            self.end(task, note);
            false
        }
    }

    fn fresh(task: &Task, target: &str) -> bool {
        task.observation
            .as_ref()
            .is_some_and(|(app, at)| at.elapsed() < FRESH && target == app)
    }

    fn preview(&self, task: &mut Task, id: Option<&str>, title: &str) {
        if task.mode == "guide" {
            task.guided += 1;
            // OCR coordinates are image-relative. Never draw them as desktop coordinates.
            self.event(
                task,
                "guide",
                json!({"n":task.guided,"total":0,"title":title,"label":title,
                "shape":"none","x":0,"y":0,"w":0,"h":0}),
            );
        } else {
            task.steps += 1;
            self.event(task, "step", json!({"title":title,"n":task.steps,"dry":true}));
        }
        if task.drive() {
            self.simple(task, "thinking");
            self.reply(id, "not_run", if task.mode == "dry" { DRY } else { GUIDE }, vec![]);
        }
    }

    fn background_scope(&self, action: &Value) -> bool {
        self.background_origin()
            && action["app"].as_str().is_some_and(private_drive::valid_name)
            && if self.gives_lists() {
                (background_drive::allows(action) || action["kind"] != READ) && self.listed_scope(action)
            } else {
                self.numbered_input(action)
                    || (action.get("element").is_none()
                        && ((background_drive::allows(action) && action["view"] == "image")
                            || background_drive::planner_input(&self.invocation, action)))
            }
    }

    /// The same name as in the question about the model, with the address of a server of the person's own.
    fn model_name(&self) -> Option<String> {
        match self.cloud {
            None => Some("the local model".into()),
            Some(_) => self.recipient().map(|to| to.name),
        }
    }

    fn within_scope(&self, action: &Value) -> bool {
        if let Some(fits) = self.takeover_scope(action) {
            return fits;
        }
        if let Some(app) = self.one_app.as_deref().filter(|_| self.background_read) {
            return !self.private
                && self.confined_origin()
                && background_drive::permits(&self.invocation, action)
                && private_drive::allowed(app, action);
        }
        if let Some(app) = &self.one_app {
            // A read takes the picture of its window. The model gets that or
            // only the caption. Any other view could bring text along. An
            // input has none, and outside Act it is only shown, never sent.
            let view = (action["kind"] == READ).then_some("image");
            let kept = if self.gives_lists() {
                self.listed_scope(action)
            } else {
                action.get("view").map(Value::as_str) == view.map(Some)
                    && action.get("full").is_none()
                    && (action.get("element").is_none() || self.numbered_input(action))
            };
            return !self.private
                && self.confined_origin()
                && self.captures.is_none()
                && kept
                && (!self.background_planner() || self.background_scope(action))
                && private_drive::allowed(app, action);
        }
        if self.private_bar() {
            return !self.private
                && self.local_bar.is_some()
                && self.captures.is_none()
                && super::private_bar::allowed(&self.invocation, action, self.numbered());
        }
        if self.background_planner() {
            return self.background_scope(action);
        }
        if self.background_read {
            return !self.private && background_drive::permits(&self.invocation, action);
        }
        !self.scoped_drive
            || (!self.private
                && private_drive::scope(&self.invocation).is_some_and(|app| private_drive::allowed(app, action)))
    }

    fn offer(
        &mut self,
        task: &mut Task,
        id: Option<String>,
        step: Option<&Value>,
        data: Value,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        if (self.dry_plan() && !self.dry_look(task, id.as_deref(), &data))
            || (self.text_handoff && (id.is_some() || step.is_some() || !self.text_operation(task, &data)))
        {
            return self.refuse(task, id.as_deref(), RESTRICTED);
        }
        let read = matches!(data["kind"].as_str(), Some(READ | LIST));
        if let Some(keep) = self.left_front(task, read, cancelled) {
            return keep;
        }
        if !self.within_scope(&data) {
            return self.refuse(task, id.as_deref(), private_drive::REFUSAL);
        }
        let Some(code) = action::describe(&data) else {
            return self.refuse(task, id.as_deref(), INVALID);
        };
        let own = words::of(task, &data);
        let step = step.or(own.as_ref());
        let kind = data["kind"].as_str().unwrap_or("");
        if !Desktop::supports(&data) {
            return self.refuse(task, id.as_deref(), Self::unsupported(&data));
        }
        if code.len() > 4096 && matches!(kind, "type" | "paste") {
            return self.refuse(task, id.as_deref(), LONG);
        }
        if code.len() > 4096
            || code
                .chars()
                .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            || self.scrubber.text(&code) != code
        {
            return self.refuse(task, id.as_deref(), INVALID);
        }
        if !read
            && !reach::free(kind)
            && (task.mode == "act" || self.preview_only())
            && !Self::fresh(task, data["app"].as_str().unwrap_or(""))
        {
            return self.not_sent(task, id.as_deref(), EXPIRED, cancelled);
        }
        let forward = self.takeover_title(&data);
        let directed = (self.background_planner() && forward.is_none())
            || (self.background_read && background_drive::directed(&self.invocation));
        let (location, sensitive_label) =
            if directed && !read {
                match self.desktop.as_ref().ok_or(EXPIRED).and_then(|d| {
                    d.directed_target(&data, background_drive::profile(&self.invocation).ok_or(RESTRICTED)?)
                }) {
                    Ok((location, sensitive)) => (format!(" · {location}"), sensitive),
                    Err(reason) => return self.not_sent(task, id.as_deref(), reason, cancelled),
                }
            } else if data.get("element").is_some() {
                match self.desktop.as_ref().ok_or(EXPIRED).and_then(|d| d.target(&data)) {
                    Ok((location, sensitive)) => (format!(" · {location}"), sensitive),
                    Err(reason) => return self.not_sent(task, id.as_deref(), reason, cancelled),
                }
            } else {
                (String::new(), false)
            };
        if interrupted(cancelled) {
            return self.cut_short(task, id.as_deref(), cancelled, INTERRUPTED);
        }
        let words = self.called(step, read);
        let sensitive_label = sensitive_label || words.as_deref().is_some_and(super::title::risky);
        let target = data["app"].as_str().unwrap_or("foreground window");
        if !read && self.preview_only() {
            // Never send fabricated success feedback or ask to approve a write.
            // Keep proposed keystrokes and typed content out of the event stream.
            let label = format!("Suggested {kind} in {target}");
            self.preview(task, None, &label);
            self.done(task, &format!("{label}. No input was sent."));
            return false;
        }
        if !read && task.mode != "act" {
            let preview_title = step
                .filter(|_| !self.scoped_drive)
                .and_then(|msg| field(msg, "title", 256));
            let title = self.scrubber.text(preview_title.unwrap_or(kind));
            self.preview(task, id.as_deref(), &format!("{title}{location}"));
            return true;
        }
        if kind == reach::WAIT {
            // It captures, sends and changes nothing. A stop ends it at once.
            let title = words::beside(format!("Foreground window · {code}"), words.as_deref());
            let op = Operation {
                stream: None,
                id,
                data,
                title,
                code,
            };
            return self.execute(task, op, cancelled);
        }
        #[cfg(all(windows, feature = "native-runtime"))]
        let screen = match self.screen_question(task, step, &data) {
            Some(Err(reason)) => return self.not_sent(task, id.as_deref(), reason, cancelled),
            question => question.and_then(Result::ok),
        };
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let screen: Option<String> = None;
        let title = match forward {
            Some(title) => self.scrubber.text(&words::beside(title, words.as_deref())),
            None => self.step_title(task, &data, words.as_deref()),
        };
        let stream = if kind == READ
            && !self.background_read
            && !self.scoped_drive
            && task.drive()
            && task.mode == "act"
            && !self.fake
            && !self.private
            && input_monitor::attended()
            && data["app"].as_str().is_some_and(|name| !name.trim().is_empty())
        {
            self.captures
                .as_ref()
                .and_then(|source| source(&task.id, id.as_deref()?))
        } else {
            None
        };
        if stream.as_ref().is_some_and(|revoked| revoked.load(Ordering::Acquire)) {
            return self.refuse(task, id.as_deref(), INTERRUPTED);
        }
        let edits = directed && !read && (Desktop::supports_editor(&data) || Desktop::supports_field(&data));
        let question = if let Some(prompt) = screen {
            prompt
        } else if task.checking_plan() {
            if !self.bar_plans(task) || id.is_some() || stream.is_some() {
                return self.refuse(task, id.as_deref(), RESTRICTED);
            }
            let Some(prompt) = batch::question(task, &data, &code, &location, sensitive_label) else {
                return self.refuse(task, None, INVALID);
            };
            format!("{prompt}{}", self.field_note(&data))
        } else if let Some(prompt) = self.takeover_question(task, &data) {
            prompt
        } else if let Some(prompt) = self.reach_question(task, &data) {
            prompt
        } else if read && task.drive() {
            let share = reach::shared(&data, self.door);
            if background_drive::editor(&self.invocation) && data["view"] != "tree" {
                format!("Capture one window of {target} even if covered? Share {share} with the MCP client. Locally check whether an enabled text box already has focus, its position and whether it masks passwords. No input will be sent.")
            } else if self.background_read {
                format!("Capture one window of {target} even if another window covers it? Share {share} with the MCP client. No input will be sent.")
            } else if stream.is_some() {
                format!("Capture up to 3 local frames of {target} within 3 seconds? Share only {share} from the last frame with the MCP client.")
            } else {
                format!("Capture {target} and share {share} with the MCP client?")
            }
        } else if edits && background_drive::planner_editor(&self.invocation) {
            let Some(who) = self.model_name() else {
                return self.refuse(task, id.as_deref(), RESTRICTED);
            };
            let result = if self.gives_lists() {
                "in a new list of its controls"
            } else {
                "by image"
            };
            format!("{CAUTION}Let {who} make this one edit in the background window of {target}? {code}{location}. Selected text may change and an interrupted edit may be partial. Vayun will check the same focused text box locally. No focus change or clipboard. A separate approval is required to share the result {result}.")
        } else if edits && background_drive::editor(&self.invocation) {
            format!("{CAUTION}Allow this edit in the background window of {target}? {code}{location}. Selected text may change. Check the same focused text box and window locally before and after sending. Vayun will not switch focus or use the clipboard. Report dispatch status and whether the image changed to the MCP client. An interrupted edit may be partial.")
        } else if let Some(prompt) = self.control_question(step, &data, [&code, &location], sensitive_label) {
            prompt
        } else if directed && !read {
            let warning = caution(step, &code, sensitive_label);
            let recipient = if self.background_planner() {
                self.model_name()
            } else {
                Some("the MCP client".into())
            };
            let Some(recipient) = recipient else {
                return self.refuse(task, id.as_deref(), RESTRICTED);
            };
            let gesture = match kind {
                "click" => "one left click",
                "double_click" => "one double click",
                "right_click" => "one right click",
                "scroll" => "one scroll",
                "drag" => "one drag with a temporary takeover panel",
                _ => return self.refuse(task, id.as_deref(), INVALID),
            };
            format!("{warning}Allow {gesture} in the background window of {target}? {code}{location}. The driver may send a local pointer position. Check this window locally before and after the gesture. Share the dispatch status with {recipient}.")
        } else if read && self.gives_lists() {
            let Some(prompt) = self.list_question(target) else {
                return self.refuse(task, id.as_deref(), RESTRICTED);
            };
            prompt
        } else if read && self.hosted_pictures(task) {
            let Some(prompt) = self.picture_question(target) else {
                return self.refuse(task, id.as_deref(), RESTRICTED);
            };
            prompt
        } else if read && self.visual() {
            let Some((provider, model)) = super::visual_model(&self.invocation) else {
                return self.refuse(task, id.as_deref(), RESTRICTED);
            };
            let scope = if self.background_planner() {
                "background"
            } else {
                "foreground"
            };
            let extra = if self.background_planner() && background_drive::planner_editor(&self.invocation) {
                pictures::EDITOR_READ
            } else {
                ""
            };
            let (controls, kept) = self.beside();
            format!("Capture the {scope} window of {target} and send this one image{controls} to {provider}/{model} on this PC?{kept} The server may retain or forward it.{extra}")
        } else if read && self.text_handoff {
            let Some((provider, model)) = super::planner::keyless_model(&self.invocation) else {
                return self.refuse(task, id.as_deref(), RESTRICTED);
            };
            format!("Capture the foreground window of {target} locally for this MCP task? Send only a short caption to {provider}/{model} on this PC. No image or OCR is shared.")
        } else if read {
            let Some(model) = self.model_name() else {
                return self.refuse(task, id.as_deref(), RESTRICTED);
            };
            let none = if self.refused_pictures(task) {
                format!("{} ", pictures::NONE_TAKEN)
            } else {
                String::new()
            };
            format!("{none}Capture {target} for this step? Only a short text result goes to {model}.")
        } else {
            let (sensitive_point, unknown) = Desktop::at_point(self.desktop.as_ref(), &data);
            let (risky, notes) = reach::details(&data);
            let warning = caution(step, &code, sensitive_label || sensitive_point || risky);
            let field = self.field_note(&data);
            let ask = self.input_question();
            format!("{warning}{ask} {code}{location}{unknown}{notes}{field}")
        };
        // Match the private form's byte limit after adding the prompt. The
        // action parser separately limits the input in UTF-16 code units.
        let question = question + &self.walk_question(task, target) + self.dry_look_note();
        if question.len() > 4096 {
            let long = matches!(kind, "type" | "paste");
            return self.refuse(task, id.as_deref(), if long { LONG } else { INVALID });
        }
        let op = Operation {
            stream,
            id,
            data,
            title,
            code,
        };
        if self.walk_covers(task, &op) {
            return self.execute(task, op, cancelled);
        }
        let kind = Approval::Operation(op);
        let question = match self.words_apart(task, &kind) {
            Some(_) => question,
            None => self.with_words(task, question, words.as_deref()),
        };
        self.confirmation(task, kind, question)
    }

    fn execute(&mut self, task: &mut Task, op: Operation, cancelled: &Arc<AtomicBool>) -> bool {
        if (self.dry_plan() && !self.dry_look(task, op.id.as_deref(), &op.data))
            || (self.text_handoff && (op.id.is_some() || op.stream.is_some() || !self.text_operation(task, &op.data)))
        {
            return self.refuse(task, op.id.as_deref(), RESTRICTED);
        }
        let id = op.id.as_deref();
        let read = matches!(op.data["kind"].as_str(), Some(READ | LIST));
        let target = op.data["app"].as_str().unwrap_or("");
        let approved = Instant::now();
        // Drive in a background window has the check after this one.
        let one_app = self.one_app.is_some() && !self.background_read;
        if (self.background_worker() || self.private_bar() || one_app)
            && (task.drive() || task.checking_plan() || op.stream.is_some() || !self.within_scope(&op.data))
        {
            return self.refuse(task, id, RESTRICTED);
        }
        if self.background_read
            && (!task.drive() || !input_monitor::armed() || op.stream.is_some() || !self.within_scope(&op.data))
        {
            return self.refuse(task, id, background_drive::REFUSAL);
        }
        if self.scoped_drive
            && (!task.drive() || !input_monitor::armed() || op.stream.is_some() || !self.within_scope(&op.data))
        {
            return self.refuse(task, id, private_drive::REFUSAL);
        }
        if interrupted(cancelled)
            || self.private
            || op
                .stream
                .as_ref()
                .is_some_and(|flag| !input_monitor::attended() || flag.load(Ordering::Acquire))
        {
            return self.cut_short(task, id, cancelled, INTERRUPTED);
        }
        if let Route::Model(planner) = &mut task.route {
            if let Err(reason) = planner.check_budget() {
                return self.refuse(task, id, reason);
            }
        }
        if !self.fake && !read && (self.preview_only() || task.mode != "act") {
            return self.refuse(task, id, EXPIRED);
        }
        // This yes was for the window in front. Behind another one it needs a new one.
        if let Some(keep) = self.moved_behind(task, &op, read, cancelled) {
            return keep;
        }
        let free = reach::free(op.data["kind"].as_str().unwrap_or(""));
        if !self.fake && !read && !free && !Self::fresh(task, target) {
            return self.not_sent(task, id, EXPIRED, cancelled);
        }
        // Enforce the number of edits that the question named again at the
        // dispatch boundary. A failed or interrupted edit may be partial.
        if self.background_planner()
            && background_drive::planner_editor(&self.invocation)
            && matches!(op.data["kind"].as_str(), Some("type" | "key"))
        {
            task.background_edits += 1;
            if task.background_edits > background_drive::edits(&self.invocation) {
                return self.refuse(task, id, RESTRICTED);
            }
        }
        task.observation = None;
        task.steps += 1;
        self.event(
            task,
            "step",
            json!({"title":op.title,"n":task.steps,"dry":!read && task.mode!="act"}),
        );
        task.log_step(&op.data);
        if matches!(task.route, Route::DemoDrive(_)) {
            return self.simulate(task, op, cancelled);
        }
        // A UI Demo step only paints the overlay. Once visible it counts
        // as shown, even if the user immediately presses Pause or Stop.
        if let (Some(_), Route::Script { completed, delay, .. }) = (self.ui_demo_confirm_all, &mut task.route) {
            *completed += 1;
            *delay = Some((Instant::now() + UI_DEMO_HOLD, cancelled.clone()));
            return true;
        }
        if interrupted(cancelled) {
            return self.cut_short(task, id, cancelled, INTERRUPTED);
        }
        let guide = self.local_guide(task);
        if self.watched(task)
            && (!input_monitor::armed()
                || !matches!(task.route, Route::Model(_))
                || (guide && (!read || id.is_some() || op.stream.is_some()))
                || (!guide && task.mode != "act" && !self.dry_plan()))
        {
            return self.refuse(task, id, RESTRICTED);
        }
        // Only wait out our own overlay. The desktop must still verify
        // the named foreground window and recheck all evidence for inputs.
        if self.waits_for_bar(task) {
            if let Some(keep) = self.after_bar(task, &op, cancelled) {
                return keep;
            }
        }
        input_monitor::begin_step();
        if !self.fake {
            if let (true, Route::Model(planner)) = (free, &mut task.route) {
                planner.begin_step(&op.data);
            }
            if let Some(keep) = self.reach(task, &op, cancelled) {
                return keep;
            }
        }
        if read && self.gives_lists() {
            return self.read_list(task, &op, cancelled);
        }
        if self.shows(task) {
            if task.checking_plan() {
                if !self.bar_plans(task) || id.is_some() || op.stream.is_some() {
                    return self.refuse(task, id, RESTRICTED);
                }
                if read {
                    return self.local_check(task, &op.data, cancelled);
                }
            }
            if read {
                let private = self.private_bar();
                let background = self.background_planner();
                let numbered = self.numbered();
                let desktop = self
                    .desktop
                    .get_or_insert_with(|| Desktop::with_door(&self.invocation.cwd, self.door));
                desktop.number_controls(numbered);
                let observed = if private {
                    let Some(app) = super::private_bar::scope(&self.invocation) else {
                        return self.refuse(task, id, private_drive::REFUSAL);
                    };
                    desktop.private_image(app, &op.data, cancelled)
                } else if background {
                    let Some(profile) = background_drive::profile(&self.invocation) else {
                        return self.refuse(task, id, RESTRICTED);
                    };
                    desktop.background_image(&op.data, profile, cancelled)
                } else if let Some(app) = &self.one_app {
                    desktop.private_image(app, &op.data, cancelled)
                } else {
                    desktop.local_image(&op.data, cancelled)
                };
                if interrupted(cancelled) {
                    return self.interrupted_result(task, id);
                }
                let (caption, image) = match observed {
                    Ok(result) => result,
                    Err(reason) if super::desktop::behind(reason) && self.can_reach(task, &op.data) => {
                        return self.ask_front(task, op.id.clone(), &op.data, cancelled);
                    }
                    Err(reason) => return self.lost_read(task, id, reason, cancelled),
                };
                if !self.read_in_front() {
                    return self.not_sent(task, id, takeover::LEFT, cancelled);
                }
                self.keep_numbers(task);
                task.saw(target);
                self.did(task, &op.title, target);
                self.simple(task, "thinking");
                return self.plan(task, Some(&self.scrubber.text(&caption)), Some(image), cancelled);
            }
        }
        if !self.background_read && !self.background_planner() {
            if let Some(keep) = self.after_bar(task, &op, cancelled) {
                return keep;
            }
        }
        // For this step the person's hands pause a Background task too.
        let taken = if self.ahead() {
            match self.begin_takeover(cancelled) {
                None => return self.cut_short(task, id, cancelled, INTERRUPTED),
                taken => taken,
            }
        } else {
            None
        };
        // Esc or the bar's clicks go to the app for this one step. Dropping
        // `aside` gives them back, also on every early return below.
        let aside = match self.borrow(task, &op.data, cancelled) {
            Ok(aside) => aside,
            Err(reason) => {
                self.end_takeover(false, cancelled);
                return self.not_sent(task, id, reason, cancelled);
            }
        };
        if let Route::Model(planner) = &mut task.route {
            planner.begin_step(&op.data);
        }
        let ears = (!read && !self.fake).then(|| {
            let controls = self.controls.clone();
            input_monitor::listen(move || !controls.free())
        });
        let result = if let Err(reason) = input_monitor::quiet() {
            Err(reason)
        } else if self.background_planner() {
            let Some(driver) = self.desktop.as_mut() else {
                return self.refuse(task, id, EXPIRED);
            };
            let Some(profile) = background_drive::profile(&self.invocation) else {
                return self.refuse(task, id, RESTRICTED);
            };
            driver.perform_directed(&op.data, profile, cancelled)
        } else if self.background_read {
            let driver = self.desktop.get_or_insert_with(|| Desktop::with_door(&self.invocation.cwd, self.door));
            if background_drive::directed(&self.invocation) {
                let Some(profile) = background_drive::profile(&self.invocation) else {
                    return self.refuse(task, id, RESTRICTED);
                };
                driver.perform_directed(&op.data, profile, cancelled)
            } else {
                driver.read_background(&op.data, cancelled)
            }
        } else if self.scoped_drive || self.private_bar() || self.one_app.is_some() {
            let scope = if self.scoped_drive {
                private_drive::scope(&self.invocation)
            } else {
                self.private_scope()
            };
            let Some(shared) = scope.map(str::to_owned) else {
                return self.refuse(task, id, private_drive::REFUSAL);
            };
            let driver = self.desktop.get_or_insert_with(|| Desktop::with_door(&self.invocation.cwd, self.door));
            driver.perform_private(&shared, &op.data, cancelled)
        } else if self.fake {
            Ok(vec![
                json!({"type":"text","text":format!("Demo: nothing was clicked. Would have run:\n{}",op.code)}),
            ])
        } else {
            let driver = self.desktop.get_or_insert_with(|| Desktop::with_door(&self.invocation.cwd, self.door));
            driver.perform(
                &op.data,
                op.stream.as_ref().map(|flag| (approved, flag.clone())),
                cancelled,
            )
        };
        drop((ears, aside));
        self.end_takeover(result.is_ok(), cancelled);
        drop(taken);
        if interrupted(cancelled) {
            return self.interrupted_result(task, id);
        }
        if op.stream.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return self.refuse(task, id, INTERRUPTED);
        }
        let mut content = match result {
            Ok(content) => content,
            Err(reason) if read && super::desktop::behind(reason) && self.can_reach(task, &op.data) => {
                return self.ask_front(task, op.id.clone(), &op.data, cancelled);
            }
            Err(reason) if read && !task.drive() => return self.lost_read(task, id, reason, cancelled),
            // Nothing was captured or sent, so a client can go on after it.
            Err(reason) if !input_monitor::may_have_sent() => return self.not_sent(task, id, reason, cancelled),
            Err(super::desktop::UNANSWERED) if !read => return self.unanswered(task, id, target, cancelled),
            Err(reason) => {
                self.reply(id, "failed", reason, vec![]);
                self.end(task, reason);
                return false;
            }
        };
        if !read {
            task.refusals = 0;
        }
        self.did(task, &op.title, target);
        let mut feedback = String::new();
        for block in &mut content {
            if let Some(text) = block["text"].as_str() {
                let clean = self.scrubber.text(text);
                if !task.drive() && feedback.is_empty() {
                    feedback = clean.chars().take(512).collect();
                }
                block["text"] = json!(clean);
            }
        }
        if interrupted(cancelled) {
            return self.interrupted_result(task, id);
        }
        if op.data["kind"] == READ && !self.fake {
            if task.drive() && !target.is_empty() {
                if let Some(note) = self.review_read(task, target, &content) {
                    self.reply(id, "ran", &note, content);
                    return true;
                }
            }
            if !self.background_read || background_drive::directed(&self.invocation) {
                task.observation = Some((target.into(), Instant::now()));
            }
        }
        self.simple(task, "thinking");
        if task.drive() {
            self.reply(id, "ran", "", content);
            true
        } else if let Route::Script { completed, .. } = &mut task.route {
            *completed += 1;
            self.script(task, cancelled)
        } else {
            if feedback.is_empty() {
                feedback.push_str("Command completed. No window text returned.");
            }
            // Drop any unused image block before the next model round trip.
            drop(content);
            if (self.shows(task) || self.gives_lists()) && !read && !self.left_window(&op.data) {
                return self.verify_input(task, &feedback, target, cancelled);
            }
            self.plan(task, Some(&feedback), None, cancelled)
        }
    }

    /// A failed read sent nothing. If the app quit or restarted, the model may ask for a new read of its own.
    fn lost_read(&mut self, task: &mut Task, id: Option<&str>, reason: &'static str, cancelled: &Arc<AtomicBool>) -> bool {
        let note = match &task.route {
            Route::Model(planner) if id.is_none() && !task.checking_plan() => planner.after_lost_window(reason),
            _ => None,
        };
        let Some(note) = note else {
            return self.not_sent(task, id, reason, cancelled);
        };
        self.invalidate(task);
        self.simple(task, "thinking");
        self.plan(task, Some(note), None, cancelled)
    }

    fn interrupted_result(&mut self, task: &mut Task, id: Option<&str>) -> bool {
        // Dispatch may already have happened. Never report success or replay it.
        self.reply(id, "failed", INTERRUPTED, vec![]);
        let keep = match &task.route {
            // Part of an edit may be in the box, and there is no second one.
            Route::Model(planner) => !planner.editing(),
            _ => task.drive(),
        };
        if keep {
            // The monitor or queued control command owns the next transition.
            // A planner remembers the step as uncertain and looks again first.
            self.invalidate(task);
            true
        } else {
            self.end(task, INTERRUPTED);
            false
        }
    }
}

fn supported_mode(mode: &str) -> bool {
    matches!(mode, "act" | "dry" | "guide")
}

#[cfg(test)]
mod preview_tests {
    use super::*;
    use std::cell::RefCell;

    fn config() -> Invocation {
        Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec!["--native-agent".into(), "--local-preview".into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), "ollama".into()),
                ("VAYUN_MODEL".into(), "offline-check".into()),
            ],
        }
    }

    fn start(mode: &str) -> Value {
        json!({"dir":"command", "type":"start","task":"t","text":"check","mode":mode})
    }

    #[cfg(all(windows, feature = "native-drive"))]
    #[test]
    fn a_step_of_a_guide_needs_an_approved_look_and_is_only_shown() {
        for scenario in ["valid", "no look", "remote", "paused", "cut", "question"] {
            let c = Arc::new(AtomicBool::new(false));
            let events = RefCell::new(Vec::new());
            let mut e = Engine::new(config(), |s| {
                events.borrow_mut().push(serde_json::from_str::<Value>(&s).unwrap());
            });
            e.local_bar = Some(Arc::new(|_| false));
            e.accept(start("guide"), &c);
            let ask = events.take().pop().unwrap();
            assert_eq!(ask["type"], "confirm");
            assert!(ask["question"].as_str().unwrap().contains("one step at a time"));
            let mut task = e.task.take().unwrap();
            if scenario != "question" {
                task.waiting = None;
            }
            task.paused = scenario == "paused";
            task.route = Route::Model(Box::new(Planner::new(&config(), "check").unwrap()));
            if scenario != "no look" {
                task.observation = Some(("Notes".to_owned(), Instant::now()));
                task.walk = Some(Default::default());
            }
            if scenario == "remote" {
                e.local_bar = None;
            }
            c.store(scenario == "cut", Ordering::Release);
            let step = super::super::planner::GuideStep {
                title: "Click Export, top right".into(),
                place: super::super::planner::Place::Unknown,
                click: true,
            };
            let kept = e.planned(&mut task, Ok(Turn::GuideStep(step)), &c);
            assert_eq!(kept, matches!(scenario, "valid" | "cut"), "{scenario}");
            let trace = events.take();
            let kinds: Vec<_> = trace.iter().map(|ev| ev["type"].as_str().unwrap()).collect();
            let expected: &[_] = match scenario {
                "valid" => &["guide", "guide"],
                "cut" => &[],
                _ => &["failed"],
            };
            assert_eq!(kinds, expected, "{scenario}");
            assert!(!e.has_driver());
        }
    }

    #[test]
    fn preview_rejects_act_and_cannot_change_modes_or_reuse_consent() {
        let c = Arc::new(AtomicBool::new(false));
        for mode in ["dry", "guide"] {
            let events = RefCell::new(Vec::new());
            let mut e = Engine::new(config(), |s| {
                events.borrow_mut().push(serde_json::from_str::<Value>(&s).unwrap())
            });
            e.accept(start("act"), &c);
            assert_eq!(events.take()[0]["type"], "failed");
            e.accept(start(mode), &c);
            let question = events.take().pop().unwrap();
            assert_eq!(question["type"], "confirm");
            assert!(e.watching_input(true));
            e.accept(json!({"type":"set_mode", "mode":"act"}), &c);
            assert!(events.take().is_empty());
            assert_eq!(e.task.as_ref().unwrap().mode, mode);
            e.accept(json!({"type":"private_mode", "on":true}), &c);
            assert_eq!(events.take().last().unwrap()["type"], "failed");
            e.accept(json!({"type":"answer","task":"t","allow":true,"id":question["id"]}), &c);
            assert!(events.take().is_empty());
            assert!(e.task.is_none() && !e.has_driver());
        }
    }

    #[test]
    fn preview_stops_at_the_first_write_without_claiming_a_result_or_echoing_text() {
        let c = Arc::new(AtomicBool::new(false));
        for (mode, shown) in [("guide", "guide"), ("dry", "step")] {
            let events = RefCell::new(Vec::new());
            let mut e = Engine::new(config(), |s| {
                events.borrow_mut().push(serde_json::from_str::<Value>(&s).unwrap())
            });
            e.accept(start(mode), &c);
            events.take();
            let mut task = e.task.take().unwrap();
            task.waiting = None;
            task.observation = Some(("Notes".to_owned(), Instant::now()));
            let input = action::decode("computer.app('Notes').type_text('synthetic words')").unwrap();
            assert!(!e.offer(&mut task, None, None, input, &c));
            let trace = events.take();
            assert_eq!(trace.len(), 2);
            assert_eq!(trace[0]["type"], shown);
            assert_eq!(trace[1]["type"], "done");
            assert!(trace[1]["summary"].as_str().unwrap().contains("No input was sent"));
            assert!(!json!(trace).to_string().contains("synthetic words"));
            assert!(!e.has_driver());
        }
    }
}
