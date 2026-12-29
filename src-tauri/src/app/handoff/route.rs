//! Chooses the worker for one request on Windows, or says why
//! none takes it. The person's saved settings decide first. A launcher variable
//! can only turn a route off or name another of its profiles. Nothing here
//! starts a worker, contacts a model or looks up a key.
use super::refusal as why;
use super::{
    background_bar, bar_selection, classic_bar, cloud_bar, dry_handoff, native_bar, native_text_mode, plain_recap,
    private_bar, realtime_bar, select, sight, text, timed_handoff, ui_demo, visual_handoff, visual_launch, with_cloud,
    with_preview, BarOptions, Path, Routing, Value,
};
use crate::agent::Route;
use crate::backend::Invocation;
use crate::native_agent::{self, background_drive, classic::Choice, locator, policy_worker, private_drive};
use crate::settings::{OverlayMode, Settings, TaskModel, VoiceSource};
use std::ffi::{OsStr, OsString};

pub(crate) struct Ask<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) saved: &'a Settings,
    pub(crate) command: &'a Value,
    /// The `set_mode` that came just before a follow-up.
    pub(crate) pending: Option<&'a str>,
    /// The launcher asked for the scripted Demo.
    pub(crate) fake: bool,
    /// A conversation that may start tasks is on, so the words may be spoken.
    pub(crate) voiced: bool,
    pub(crate) var: &'a dyn Fn(&str) -> Option<OsString>,
}

const LOCAL_PICTURES: &str = "VAYUN_LOCAL_VISUAL_AGENT";
const HANDOFF_PICTURES: &str = "VAYUN_NATIVE_HANDOFF_VISUAL";
const PREVIEW: &str = "--local-preview";

/// What a local model gets of a background window.
enum Sight {
    Pictures,
    Lists,
}

impl Sight {
    fn bind(&self, launch: Invocation) -> Invocation {
        match self {
            Self::Pictures => launch,
            Self::Lists => native_agent::with_lists(launch),
        }
    }
}

fn local(settings: &Settings) -> bool {
    matches!(settings.model.provider.as_str(), "ollama" | "lmstudio")
}

/// The saved settings as they bear on one task of `mode`. What belongs to
/// voice, to another mode or to another kind of task has no say in it: no
/// microphone listens for a typed request, and the mode is the request's own.
fn quiet(saved: &Settings, mode: OverlayMode) -> Settings {
    Settings {
        mode,
        mic_on: false,
        voice_source: None,
        voice_on: None,
        voice_approvals: false,
        early_start: false,
        pause_on_input: true,
        background_input: false,
        private_mode: false,
        private_app: None,
        task_model: TaskModel::Configured,
        ..saved.clone()
    }
}

/// The person's choice not to pause on their own input goes to the worker as a
/// marker. It is no kind of worker, and it changes no question.
fn paced(mut launch: Invocation, saved: &Settings) -> Invocation {
    use native_agent::KEEP_ON;
    if !saved.pause_on_input && !launch.args.iter().any(|arg| arg == KEEP_ON) {
        launch.args.insert(1, KEEP_ON.into());
    }
    launch
}

impl Ask<'_> {
    fn is_set(&self, name: &str) -> bool {
        (self.var)(name).is_some()
    }

    /// None if unset. Every value but 1 turns the route off.
    fn switch(&self, name: &str) -> Option<bool> {
        (self.var)(name).map(|value| value == "1")
    }

    /// A route that is on unless its variable says something else than 1.
    fn on(&self, name: &str, off: &'static str) -> Result<(), &'static str> {
        (self.switch(name) != Some(false)).then_some(()).ok_or(off)
    }

    /// The words may have been dictated or said to a conversation.
    fn perhaps_spoken(&self) -> bool {
        self.saved.mic_on || self.voiced
    }

    fn demo(&self) -> bool {
        self.fake || self.saved.model.is_demo()
    }

    fn follow_up(&self) -> bool {
        self.command["type"] == "follow_up"
    }

    /// The mode of this very request, and whether it asks to stay in the
    /// background. A follow-up has none of its own.
    fn mode(&self) -> Option<(OverlayMode, bool)> {
        let pending;
        let source = match self.command["type"].as_str()? {
            "start" if self.pending.is_none() => self.command,
            "follow_up" => {
                pending = crate::mcp_native::parse_json(self.pending?.as_bytes())?;
                if pending["dir"] != "command" || pending["type"] != "set_mode" {
                    return None;
                }
                &pending
            }
            _ => return None,
        };
        let background = source.get("background").map_or(Some(false), Value::as_bool)?;
        let mode = match source["mode"].as_str()? {
            "act" => OverlayMode::Act,
            "guide" => OverlayMode::Guide,
            "dry" => OverlayMode::Dry,
            _ => return None,
        };
        (mode == OverlayMode::Act || !background).then_some((mode, background))
    }

    /// Whether the saved local model gets pictures: as `name` says, or else
    /// by what the model is known to take.
    fn pictures(&self, name: &str, unknown: &'static str) -> Result<bool, &'static str> {
        match (self.var)(name) {
            None => Ok(sight::accepts_images(&self.saved.model.model)),
            Some(value) if value == "1" => Ok(true),
            Some(value) if value == "0" => Ok(false),
            Some(_) => Err(unknown),
        }
    }

    /// What a local model gets of a background window. No caption says enough of one.
    fn sight(&self, name: &str, unknown: &'static str, off: &'static str) -> Result<Sight, &'static str> {
        match self.pictures(name, unknown)? {
            true => Ok(Sight::Pictures),
            false if self.lists(name) => Ok(Sight::Lists),
            false if self.is_set("VAYUN_WINDOW_CONTROLS") => Err(why::WINDOW_CONTROLS_OFF),
            false => Err(off),
        }
    }

    /// Whether a model without pictures gets the controls of a window as text. `pictures` is the variable that can
    /// turn its pictures off. Whoever did that keeps short captions, unless they ask for the controls by name.
    fn lists(&self, pictures: &str) -> bool {
        self.switch("VAYUN_WINDOW_CONTROLS")
            .unwrap_or_else(|| self.switch(pictures) != Some(false))
    }

    /// The worker with what its model reads of a window: a hosted one gets pictures or controls, and a local one
    /// that was picked for text gets the controls. Its question about the model says which.
    fn reading(&self, launch: Invocation) -> Invocation {
        const HOSTED: &str = "VAYUN_HOSTED_PICTURES";
        let kind = native_agent::kind_of(&launch);
        if native_agent::hosted::worker(&kind).is_some() {
            let blind = self.switch(HOSTED) == Some(false) || native_agent::takes_no_pictures(&kind);
            return if blind && self.lists(HOSTED) {
                native_agent::hosted::with_controls(launch)
            } else {
                self.numbered(native_agent::hosted::with_pictures(launch, self.switch(HOSTED)))
            };
        }
        let pictures = if native_agent::text_handoff_requested(&kind) {
            HANDOFF_PICTURES
        } else {
            LOCAL_PICTURES
        };
        // The older worker of the launcher shows one step, from captions only.
        let single = self.switch("VAYUN_LOCAL_PREVIEW") == Some(true) && kind.args.iter().any(|arg| arg == PREVIEW);
        if !native_agent::gets_pictures(&kind) && !single && self.lists(pictures) {
            native_agent::with_lists(launch)
        } else {
            self.numbered(launch)
        }
    }

    /// A worker with pictures gets the controls of each window with them, as in the bridge. Never with
    /// **Visible pixels only**, and the variable for the lists turns this off too. The typed search commands tell no
    /// model of a window.
    fn numbered(&self, launch: Invocation) -> Invocation {
        if self.saved.sees_pixels_only()
            || self.switch("VAYUN_WINDOW_CONTROLS") == Some(false)
            || locator::marked(self.command)
        {
            launch
        } else {
            native_agent::with_numbers(launch)
        }
    }

    /// The same spelling and address checks as in the worker, before any
    /// other reason is given.
    fn local_model(&self) -> Result<(), &'static str> {
        let mut launch = native_agent::invocation(self.dir, &quiet(self.saved, OverlayMode::Act), false, false);
        launch.args.push("--local-act".into());
        native_agent::follow_up_model(&launch)
            .map(|_| ())
            .ok_or(why::LOCAL_MODEL)
    }

    /// Whether the text and fields of the request are ones a worker reads,
    /// in whatever mode.
    fn readable(&self) -> bool {
        // Saved notes are no part of the request, and `mode` has read the flag for Background.
        let Some(mut command) = native_agent::app_notes::without_notes(self.command) else {
            return false;
        };
        if let Some(fields) = command.as_object_mut() {
            fields.remove("background");
        }
        let Some(plain) = native_agent::reply::request(self.saved.language, &command) else {
            return false;
        };
        if self.follow_up() {
            return plain_recap(&plain);
        }
        let mut act = plain.into_owned();
        act["mode"] = "act".into();
        native_agent::visual_start(&act)
    }

    /// The request itself or its saved notes, or else what `other` names.
    fn unfit(&self, other: &'static str) -> &'static str {
        if !self.readable() {
            why::REQUEST
        } else if self.command.get("notes").is_some() && native_agent::app_notes::select_local(self.command).is_err() {
            why::NOTES
        } else {
            other
        }
    }

    fn accept(&self, launch: Option<Invocation>, refused: &'static str) -> Route {
        let launch = launch.ok_or(refused)?;
        // A server address that cannot be used has a reason of its own.
        if let Some(reason) = native_agent::hosted::refused(&launch) {
            return Err(reason);
        }
        Ok(paced(self.reading(launch), self.saved))
    }

    /// The same command without a background flag, which a script ignores.
    fn foreground(&self) -> (Value, Option<String>) {
        let mut command = self.command.clone();
        if let Some(fields) = command.as_object_mut() {
            fields.remove("background");
        }
        let pending = self.pending.and_then(|line| {
            let mut mode = crate::mcp_native::parse_json(line.as_bytes())?;
            mode.as_object_mut()?.remove("background");
            Some(mode.to_string())
        });
        (command, pending)
    }
}

/// Every worker of the app is chosen through here, whoever asked. With
/// **Visible pixels only** each one is told so when it starts. The setting is
/// read once, together with everything else that chose the worker.
pub(crate) fn choose(ask: &Ask<'_>, pick: impl FnOnce(&Ask<'_>) -> Route) -> Route {
    let launch = pick(ask)?;
    Ok(match ask.saved.sees_pixels_only() {
        true => native_agent::with_pixels(launch),
        false => launch,
    })
}

/// `bar`, for the overlay: the person can go on from a request that got no worker, once the reason is settled.
pub(crate) fn bar_or_refusal(ask: &Ask<'_>) -> Route {
    let picked = bar(ask);
    if let Err(reason) = &picked {
        let background = ask.mode().is_none_or(|(_, background)| background) || ask.saved.background_input;
        if !ask.saved.private_mode && !background && !locator::marked(ask.command) {
            native_agent::conversation::refused(ask.command, ask.pending, reason);
        }
    }
    picked
}

/// A request from the person at this computer.
pub(crate) fn bar(ask: &Ask<'_>) -> Route {
    if ask.command["type"] == "set_live_voice" {
        // A conversation is no task: which agent runs tasks has no say in it.
        if ask.command["on"] != false && ask.is_set("VAYUN_TASK_POLICY") {
            // It would send the screen or the person's words somewhere that the policy does not name.
            return Err(why::POLICY_VOICE);
        }
        return crate::native_voice::bar::choose(ask.dir, ask.saved, ask.command, ask.fake);
    }
    let agent = native_agent::classic::choice((ask.var)("VAYUN_AGENT").as_deref());
    if agent == Choice::Invalid {
        return Err(why::AGENT);
    }
    if ask.is_set("VAYUN_NATIVE_AGENT") {
        return Err(why::NATIVE_AGENT);
    }
    if locator::marked(ask.command) {
        return locate(ask);
    }
    if let Some(raw) = (ask.var)("VAYUN_TASK_POLICY") {
        return policy(ask, &raw);
    }
    if ask.demo() {
        let (command, pending) = ask.foreground();
        return ui_demo(&quiet(ask.saved, ask.saved.mode), true, &command, pending.as_deref()).ok_or(why::SCRIPT);
    }
    ask.on("VAYUN_NATIVE_DRIVE", why::DRIVER)?;
    if agent == Choice::Classic {
        return classic(ask);
    }
    let (mode, background) = ask.mode().ok_or(why::REQUEST)?;
    if ask.saved.private_mode {
        return private(ask, mode, background);
    }
    if background || (mode == OverlayMode::Act && ask.saved.background_input) {
        return beside(ask);
    }
    if ask.saved.brain().is_some() {
        return realtime(ask, mode).map(|launch| searching(ask, launch));
    }
    if local(ask.saved) {
        return on_this_pc(ask, mode).map(|launch| searching(ask, launch));
    }
    hosted_bar(ask, mode).map(|launch| searching(ask, launch))
}

/// Its model may propose a search on this computer in the picture it just got, also for words that were spoken and in
/// Private mode, as in the bridge. Each part is asked, and a question with a picture is read in the panel before a
/// spoken yes counts.
fn searching(ask: &Ask<'_>, launch: Invocation) -> Invocation {
    locator::bind(launch, locator::switched_on(ask.var))
}

fn hosted_bar(ask: &Ask<'_>, mode: OverlayMode) -> Route {
    let settings = quiet(ask.saved, mode);
    let launch = cloud_bar::select(ask.dir, &settings, ask.command, ask.pending, false, false);
    ask.accept(launch, ask.unfit(why::CLOUD_MODEL))
}

/// The words may have been dictated or said to a conversation. Such a request
/// is checked as dictation, even if it was typed.
fn perhaps_spoken(ask: &Ask<'_>, mode: OverlayMode) -> Settings {
    let mut settings = quiet(ask.saved, mode);
    if ask.perhaps_spoken() {
        settings.mic_on = true;
        settings.voice_source = Some(VoiceSource::Dictation);
    }
    settings
}

/// Text or pictures for a model on this computer. The provider was chosen
/// before, so this never decides where a request goes.
fn on_this_pc(ask: &Ask<'_>, mode: OverlayMode) -> Route {
    ask.local_model()?;
    let settings = perhaps_spoken(ask, mode);
    let name = match mode {
        OverlayMode::Act => "act",
        OverlayMode::Guide => "guide",
        _ => "dry",
    };
    let act = mode == OverlayMode::Act;
    let pictures = act && ask.pictures(LOCAL_PICTURES, why::PICTURES_VALUE)?;
    // The launcher may ask for the older worker that shows one step. In
    // Private mode a dry run is always a whole plan, so it never gets that one.
    let single = !act
        && ask
            .switch("VAYUN_LOCAL_PREVIEW")
            .map_or(Ok(false), |on| on.then_some(true).ok_or(why::PREVIEW))?
        && !(ask.saved.private_mode && mode == OverlayMode::Dry);
    let launch = if !single && native_text_mode(name, pictures) {
        native_bar::select(ask.dir, settings, ask.command, ask.pending, name, false, false)
    } else {
        let options = BarOptions {
            dry: !act && !single,
            preview: single.then_some(OsStr::new("1")),
            visual: pictures.then_some(OsStr::new("1")),
            live: false,
            fake: false,
        };
        bar_selection(settings, ask.command, ask.pending, options, || Some(ask.dir.to_owned()))
    };
    let notes = ask.command.get("notes").is_some() && ask.readable();
    ask.accept(launch, if notes { why::NOTES } else { why::REQUEST })
}

/// The app picked in Private mode, or none while the mode is off.
fn picked<'a>(ask: &Ask<'a>) -> Result<Option<&'a str>, &'static str> {
    if !ask.saved.private_mode {
        return Ok(None);
    }
    let app = ask.saved.shared_app().filter(|app| !app.is_empty());
    app.map(Some).ok_or(why::NO_PRIVATE_APP)
}

/// The same worker, kept to that app. Its question names the app, and it never leaves it.
fn confined(launch: Invocation, app: Option<&str>) -> Route {
    match app {
        Some(app) => native_agent::private_bar::confine(launch, app).ok_or(why::PRIVATE_APP),
        None => Ok(launch),
    }
}

/// One picked app. Every mode keeps to it, with pictures or captions. The
/// worker holds the exact name in each case.
fn private(ask: &Ask<'_>, mode: OverlayMode, background: bool) -> Route {
    let app = picked(ask)?.ok_or(why::NO_PRIVATE_APP)?;
    if mode == OverlayMode::Act {
        ask.on("VAYUN_PRIVATE_VISUAL_AGENT", why::PRIVATE_OFF)?;
    }
    if background || (mode == OverlayMode::Act && ask.saved.background_input) {
        return confined(beside(ask)?, Some(app));
    }
    if !local(ask.saved) {
        return confined(searching(ask, hosted_bar(ask, mode)?), Some(app));
    }
    ask.local_model()?;
    if mode != OverlayMode::Act || !ask.pictures(LOCAL_PICTURES, why::PICTURES_VALUE)? {
        return confined(on_this_pc(ask, mode)?, Some(app));
    }
    let settings = Settings {
        private_mode: true,
        private_app: Some(app.to_owned()),
        ..quiet(ask.saved, mode)
    };
    if native_agent::private_bar::launch(ask.dir, &settings).is_none() {
        return Err(why::PRIVATE_APP);
    }
    let launch = private_bar::select(ask.dir, &settings, ask.command, ask.pending, false, false);
    ask.accept(launch, ask.unfit(why::REQUEST))
        .map(|launch| searching(ask, launch))
}

fn realtime(ask: &Ask<'_>, mode: OverlayMode) -> Route {
    let settings = with_brain(ask, mode);
    let launch = realtime_bar::select(ask.dir, &settings, ask.command, ask.pending, false, false);
    ask.accept(launch, ask.unfit(why::REQUEST))
}

/// Private mode has no realtime model, whatever is saved. Then the saved chat model runs the task.
fn with_brain(ask: &Ask<'_>, mode: OverlayMode) -> Settings {
    let task_model = ask
        .saved
        .brain()
        .map_or(TaskModel::Configured, |_| ask.saved.task_model);
    Settings {
        task_model,
        ..quiet(ask.saved, mode)
    }
}

/// The bar's task in a covered window. In Background mode a step may ask to
/// take over the mouse and keyboard. While input goes directly to controls it
/// may not: the refusal of `Gate.check` in the bridge.
fn beside(ask: &Ask<'_>) -> Route {
    let launch = in_background(ask)?;
    Ok(if ask.saved.background_input {
        launch
    } else {
        native_agent::with_takeover(launch)
    })
}

/// Input goes to the window itself, never through the real mouse or keyboard.
/// An Act request gets this worker too while the person asks for direct input:
/// no other worker here can promise that.
fn in_background(ask: &Ask<'_>) -> Route {
    let brain = ask.saved.brain().is_some();
    background_input(ask)?;
    if brain || !local(ask.saved) {
        // The same worker as in front, which gets the window's profile after the check of the request.
        let (command, pending) = ask.foreground();
        let settings = with_brain(ask, OverlayMode::Act);
        let select = if brain { realtime_bar::select } else { cloud_bar::select };
        let launch = select(ask.dir, &settings, &command, pending.as_deref(), false, false);
        let refused = ask.unfit(if brain { why::REQUEST } else { why::CLOUD_MODEL });
        return hosted_background(ask, launch, background_bar::profile(ask.var), refused);
    }
    ask.local_model()?;
    let sight = ask.sight(LOCAL_PICTURES, why::PICTURES_VALUE, why::PICTURES_OFF)?;
    if !ask.follow_up() && ask.command.get("background").is_some_and(|flag| flag != true) {
        return Err(why::REQUEST);
    }
    let settings = Settings {
        background_input: true,
        ..quiet(ask.saved, OverlayMode::Background)
    };
    // The worker chooses among the notes itself. Here they only have to be ones that it can read.
    let mut command = native_agent::app_notes::without_notes(ask.command).ok_or(why::REQUEST)?;
    if !ask.follow_up() {
        command["background"] = true.into();
    }
    let flag = background_bar::profile(ask.var);
    let launch = background_bar::select_with(ask.dir, &settings, &command, ask.pending, false, false, flag);
    let unfit = ask.unfit(why::REQUEST);
    ask.accept(
        launch.filter(|_| unfit != why::NOTES).map(|launch| sight.bind(launch)),
        unfit,
    )
}

/// A model that runs elsewhere, in one background window. It works from pictures, or from the controls if it takes
/// none, so both may not be turned off.
fn hosted_background(ask: &Ask<'_>, launch: Option<Invocation>, flag: &'static str, refused: &'static str) -> Route {
    let launch = launch.ok_or(refused)?;
    if let Some(reason) = native_agent::hosted::refused(&launch) {
        return Err(reason);
    }
    let launch = ask.reading(launch);
    let reads = native_agent::hosted::worker(&native_agent::kind_of(&launch))
        .is_none_or(|worker| worker.pictures || worker.controls);
    if !reads {
        return Err(why::HOSTED_PICTURES_OFF);
    }
    ask.accept(native_agent::hosted::in_background(launch, flag), refused)
}

/// Whether a task may work in a covered window at all. That needs the controls
/// of the window or input that nobody sees arrive.
fn covered(ask: &Ask<'_>) -> Result<(), &'static str> {
    (!ask.saved.sees_pixels_only())
        .then_some(())
        .ok_or(why::PIXELS_BACKGROUND)
}

fn background_input(ask: &Ask<'_>) -> Result<(), &'static str> {
    covered(ask)?;
    ask.on("VAYUN_NATIVE_BACKGROUND_INPUT", why::BACKGROUND_OFF)?;
    if ask.is_set("VAYUN_NATIVE_BACKGROUND_READ") {
        return Err(why::BACKGROUND_READ_ONLY);
    }
    Ok(())
}

/// Reads for one task and its follow-ups, whatever else is saved. The person's input always pauses it here, also when
/// they turned the pause off.
fn policy(ask: &Ask<'_>, raw: &OsStr) -> Route {
    ask.on("VAYUN_NATIVE_DRIVE", why::DRIVER)?;
    let settings = Settings {
        private_mode: ask.saved.private_mode,
        private_app: ask.saved.private_app.clone(),
        ..quiet(ask.saved, OverlayMode::Act)
    };
    let keyless = local(&settings) || settings.model.provider == "custom";
    if ask.demo() || !keyless || !settings.private_mode {
        return Err(why::POLICY_PROFILE);
    }
    let (mode, background) = ask.mode().ok_or(why::POLICY_REQUEST)?;
    let name = match mode {
        OverlayMode::Guide => "guide",
        OverlayMode::Dry => "dry",
        _ => "act",
    };
    let plain = native_agent::app_notes::without_notes(ask.command);
    let plain = plain
        .as_ref()
        .and_then(|c| native_agent::reply::request(ask.saved.language, c));
    if background || !plain.is_some_and(|command| policy_worker::admitted(&command, name)) {
        return Err(why::POLICY_REQUEST);
    }
    if ask.command.get("notes").is_some() && native_agent::app_notes::select_local(ask.command).is_err() {
        return Err(why::NOTES);
    }
    // The worker is the same for every mode, so a follow-up in another one goes on in the same conversation.
    policy_worker::choose(ask.dir, raw, &settings)
}

/// Whether the launcher let this worker run one task only. Its follow-ups belong to it.
pub(crate) fn single_use(launch: &Invocation) -> bool {
    policy_worker::requested(launch)
}

/// The first task takes the policy's one place, and only its own follow-ups go on in it.
pub(crate) fn takes_place(first: &mut Option<String>, command: &Value) -> bool {
    let Some(task) = command["task"].as_str() else {
        return false;
    };
    match first {
        Some(first) => command["type"] == "follow_up" && first == task,
        None if command["type"] == "start" => {
            *first = Some(task.to_owned());
            true
        }
        None => false,
    }
}

fn classic(ask: &Ask<'_>) -> Route {
    if ask.follow_up() {
        return Err(why::CLASSIC);
    }
    let (mode, background) = ask.mode().ok_or(why::REQUEST)?;
    let settings = quiet(ask.saved, mode);
    if background
        || ask.saved.private_mode
        || ask.saved.brain().is_some()
        || (mode == OverlayMode::Act && ask.saved.background_input)
        || !classic_bar::available(&settings.model, ask.var)
    {
        return Err(why::CLASSIC_PROFILE);
    }
    let launch = classic_bar::select(ask.dir, settings, ask.command, ask.pending, false, ask.var);
    ask.accept(launch, why::REQUEST)
}

/// A local search in one approved picture. It uses no model server, no notes
/// and no language, and no other sender can ask for it. A conversation is one:
/// its model chooses the words of a request.
pub(crate) fn locate(ask: &Ask<'_>) -> Route {
    match native_agent::classic::choice((ask.var)("VAYUN_AGENT").as_deref()) {
        Choice::Standard => {}
        Choice::Classic => return Err(why::CLASSIC),
        Choice::Invalid => return Err(why::AGENT),
    }
    if ask.is_set("VAYUN_NATIVE_AGENT") {
        return Err(why::NATIVE_AGENT);
    }
    if ask.is_set("VAYUN_TASK_POLICY") {
        return Err(why::POLICY_REQUEST);
    }
    if ask.demo()
        || !matches!(ask.mode(), Some((OverlayMode::Act, false)))
        || ask.saved.private_mode
        || ask.saved.background_input
        || ask.perhaps_spoken()
        || !locator::switched_on(ask.var)
        || !locator::requested(ask.command)
    {
        return Err(why::LOCATE);
    }
    ask.on("VAYUN_NATIVE_DRIVE", why::DRIVER)?;
    if ask.switch(LOCAL_PICTURES) == Some(false) {
        return Err(why::PICTURES_OFF);
    }
    let settings = Settings {
        language: Default::default(),
        ..quiet(ask.saved, OverlayMode::Act)
    };
    let launch = visual_launch(ask.dir, &settings, false, Some(OsStr::new("1"))).map(|mut launch| {
        if locator::click_requested(ask.command) {
            launch.args.push(locator::CLICK.into());
        } else if locator::watch_requested(ask.command) {
            launch.args.push(locator::WATCH.into());
        }
        launch
    });
    ask.accept(launch, why::LOCATE)
}

/// A task another agent hands over. The request names no provider, model, key
/// or profile, and nothing typed at the bar or saved for it is added.
pub(crate) fn handoff(ask: &Ask<'_>) -> Route {
    if locator::marked(ask.command) {
        return Err(why::LOCATE_REMOTE);
    }
    match native_agent::classic::choice((ask.var)("VAYUN_AGENT").as_deref()) {
        Choice::Standard => {}
        Choice::Classic => return Err(why::CLASSIC),
        Choice::Invalid => return Err(why::AGENT),
    }
    shared(ask)?;
    ask.on("VAYUN_NATIVE_HANDOFF", why::HANDOFF_OFF)?;
    let Some((mode, false)) = ask.mode().filter(|_| ask.command["type"] == "start") else {
        return Err(why::REQUEST);
    };
    let settings = quiet(ask.saved, mode);
    if ask.demo() {
        // The two scripts differ in pace only. These profiles had the timed one.
        return if ask.saved.background_input || ask.saved.early_start {
            timed_handoff(&settings, true, ask.command)
        } else {
            select(ask.dir, &settings, true, Routing::Demo, ask.command)
        }
        .ok_or(why::REQUEST);
    }
    ask.on("VAYUN_NATIVE_DRIVE", why::DRIVER)?;
    let app = picked(ask)?;
    if app.is_some() && mode == OverlayMode::Act {
        ask.on("VAYUN_PRIVATE_VISUAL_AGENT", why::PRIVATE_OFF)?;
    }
    if ask.saved.brain().is_some() || !local(ask.saved) {
        return confined(handoff_elsewhere(ask, mode)?, app);
    }
    let route = with_preview(Routing::Local, (ask.var)("VAYUN_NATIVE_HANDOFF_PREVIEW").as_deref());
    let aside = mode == OverlayMode::Act && ask.saved.background_input;
    if let Some(app) = app.filter(|_| mode != OverlayMode::Dry && !aside) {
        return handoff_private(ask, &settings, mode, app);
    }
    ask.local_model()?;
    if mode == OverlayMode::Act {
        return confined(handoff_act(ask, settings)?, app);
    }
    let launch = match ask.switch("VAYUN_NATIVE_HANDOFF_PREVIEW") {
        Some(false) => return Err(why::HANDOFF_PREVIEW),
        // That worker reads the window in front. In Private mode a dry run is always a whole plan.
        Some(true) if app.is_none() => select(ask.dir, &settings, false, route, ask.command),
        _ if mode == OverlayMode::Dry => dry_handoff(ask.dir, &settings, ask.command, true, false),
        _ => text::handoff(ask.dir, &settings, ask.command, true, false),
    };
    confined(ask.accept(launch, why::REQUEST)?, app)
}

/// Another agent's Act or Guide in Private mode keeps to the picked app and
/// shares short captions of it, whatever the model could see.
fn handoff_private(ask: &Ask<'_>, settings: &Settings, mode: OverlayMode, app: &str) -> Route {
    if mode != OverlayMode::Act {
        ask.on("VAYUN_NATIVE_HANDOFF_PREVIEW", why::HANDOFF_PREVIEW)?;
    }
    ask.local_model()?;
    let launch = text::handoff(ask.dir, settings, ask.command, true, false).ok_or(why::REQUEST)?;
    ask.accept(text::confine(launch, app), why::PRIVATE_APP)
}

fn handoff_act(ask: &Ask<'_>, mut settings: Settings) -> Route {
    if !ask.saved.background_input {
        if !ask.pictures(HANDOFF_PICTURES, why::HANDOFF_PICTURES_VALUE)? {
            let launch = text::handoff(ask.dir, &settings, ask.command, true, false);
            return ask.accept(launch, why::REQUEST);
        }
        let launch = visual_handoff(ask.dir, &settings, Routing::Local, ask.command, true, false, None);
        let checked = launch.map(|mut launch| {
            launch.args.push(native_agent::HANDOFF_PLAN.into());
            launch
        });
        return ask.accept(checked, why::REQUEST);
    }
    background_input(ask)?;
    let (profile, _) = handoff_profile(ask)?;
    let sight = ask.sight(HANDOFF_PICTURES, why::HANDOFF_PICTURES_VALUE, why::HANDOFF_PICTURES_OFF)?;
    settings.background_input = true;
    let launch = visual_handoff(
        ask.dir,
        &settings,
        Routing::Local,
        ask.command,
        true,
        false,
        Some(profile.as_ref()),
    );
    ask.accept(launch.map(|launch| sight.bind(launch)), why::REQUEST)
}

/// What a background task from another agent may do. Every edit still has a question of its own.
fn handoff_profile(ask: &Ask<'_>) -> Result<(&'static str, &'static str), &'static str> {
    const PROFILES: [(&str, &str); 3] = [
        ("gestures", background_drive::HANDOFF),
        ("editor", background_drive::HANDOFF_EDITOR),
        ("multi-editor", background_drive::HANDOFF_MULTI_EDITOR),
    ];
    let chosen = (ask.var)("VAYUN_NATIVE_HANDOFF_BACKGROUND").unwrap_or_else(|| "multi-editor".into());
    let known = PROFILES.into_iter().find(|(name, _)| chosen == *name);
    known.ok_or(why::HANDOFF_BACKGROUND)
}

/// Qwen Omni, Streaming, or a chat model that is not Ollama's or LM Studio's
/// own. The worker names it and asks before anything goes there. The launcher
/// can turn this off.
fn handoff_elsewhere(ask: &Ask<'_>, mode: OverlayMode) -> Route {
    if mode != OverlayMode::Act {
        ask.on("VAYUN_NATIVE_HANDOFF_PREVIEW", why::HANDOFF_PREVIEW)?;
    }
    ask.on("VAYUN_NATIVE_CLOUD_HANDOFF", why::HANDOFF_CLOUD_OFF)?;
    let settings = with_brain(ask, mode);
    let (launch, refused) = if settings.brain().is_some() {
        (realtime_bar::handoff(ask.dir, &settings, ask.command), why::REQUEST)
    } else {
        let route = with_cloud(Routing::Local, Some(OsStr::new("1")));
        (select(ask.dir, &settings, false, route, ask.command), why::CLOUD_MODEL)
    };
    if mode == OverlayMode::Act && ask.saved.background_input {
        background_input(ask)?;
        let (_, flag) = handoff_profile(ask)?;
        return hosted_background(ask, launch, flag, refused);
    }
    ask.accept(launch, refused)
}

/// What holds for every request from another agent.
fn shared(ask: &Ask<'_>) -> Result<(), &'static str> {
    if ask.is_set("VAYUN_NATIVE_AGENT") {
        return Err(why::NATIVE_AGENT);
    }
    if ask.is_set("VAYUN_TASK_POLICY") {
        return Err(why::POLICY_BAR);
    }
    ask.saved.mcp_enabled.then_some(()).ok_or(why::MCP_OFF)
}

/// Single steps for another agent, which plans them itself. No model runs, so
/// neither the saved model nor its voice has a say. `plain` is an admitted
/// request that asks for no early, background or steered run. Only the Agent
/// knows that, and no field of the command sets it.
pub(crate) fn drive(ask: &Ask<'_>, plain: bool) -> Route {
    shared(ask)?;
    let settings = quiet(ask.saved, OverlayMode::Act);
    if ask.demo() {
        let value = (ask.var)("VAYUN_NATIVE_DEMO_DRIVE");
        return crate::app::demo_drive_profile(&settings, true, false, value.as_deref()).ok_or(why::DEMO_DRIVE);
    }
    ask.on("VAYUN_NATIVE_DRIVE", why::DRIVER)?;
    let app = picked(ask)?;
    if let Some(app) = app.filter(|_| !ask.saved.background_input) {
        let launch = private_drive::launch(ask.dir, app);
        // An unusable name was dropped, and the worker would refuse it.
        if launch.args.last().is_none_or(|name| name != app) {
            return Err(why::PRIVATE_APP);
        }
        return ask.accept(plain.then_some(launch), why::REQUEST);
    }
    if ask.saved.background_input {
        covered(ask)?;
        let launch = match ask.switch("VAYUN_NATIVE_BACKGROUND_READ") {
            Some(false) => return Err(why::BACKGROUND_READ_OFF),
            Some(true) => background_drive::launch(ask.dir),
            None if ask.switch("VAYUN_NATIVE_BACKGROUND_INPUT") == Some(false) => background_drive::launch(ask.dir),
            None if ask.switch("VAYUN_NATIVE_BACKGROUND_EDITOR") == Some(false) => {
                background_drive::directed_launch(ask.dir)
            }
            None => background_drive::editor_launch(ask.dir),
        };
        return confined(ask.accept(plain.then_some(launch), why::REQUEST)?, app);
    }
    // This worker has no model service. It only needs the packaged driver.
    let mut launch = native_agent::invocation(ask.dir, &settings, false, false);
    launch.env.clear();
    Ok(paced(launch, ask.saved))
}

#[cfg(all(test, any(feature = "qa-agent", not(feature = "qa-shell"))))]
mod end_to_end;
#[cfg(test)]
mod pixels;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod whole_path;
