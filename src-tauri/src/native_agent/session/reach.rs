//! Get to the app that a step names: list the running apps, open one, bring
//! its window forward or wait for it. Each has its own question and runs once.
use super::*;
use crate::native_agent::{
    aside::{Held, Kind},
    desktop::{self, keys, Reach},
    planner,
    title::quoted,
};

pub(super) const OPEN: &str = "open";
pub(super) const FRONT: &str = "activate";
pub(super) const WAIT: &str = "wait";
const PASTE: &str = "paste";
const CLIENT: &str = "the MCP client";
/// Names in one answer. A planner takes at most 2048 bytes of feedback.
const NAMES: usize = 1800;
const SIMILAR: &str = "Otherwise similar app names";
const SEVERAL: &str = "If several apps match, only their program names";
const PRIVATE_LIST: &str = "Private mode shares only the selected app. No app names were sent.";
const BACKGROUND: &str =
    "Background input never opens an app or changes the window in front. Open it yourself, or turn Background input off.";

/// These need no earlier read, because they neither click nor type.
pub(super) fn free(kind: &str) -> bool {
    matches!(kind, OPEN | FRONT | WAIT)
}

/// What the question adds for keys, long text and the clipboard.
pub(super) fn details(data: &Value) -> (bool, String) {
    let mut notes: Vec<String> = keys::warning(data).into_iter().collect();
    let mut risky = keys::risky(data);
    if matches!(data["kind"].as_str(), Some("type" | PASTE)) && data["text"].as_str().is_some_and(|s| s.contains('\n'))
    {
        risky = true;
        notes.push("Each line break (\\n) can act like Return, which sends a message in some apps.".into());
    }
    if data["kind"] == PASTE {
        notes.push(
            "Vayun puts this text on the clipboard until the app has read it, at most ten seconds, then returns what was there. Other programs can read it in that time.".into(),
        );
    }
    (risky, notes.iter().map(|note| format!(" {note}")).collect())
}

/// The check for a password field asks the app about it. With **Visible pixels
/// only** nobody asks, so the person is told to look.
const UNSEEN_FIELD: &str =
    " Vayun cannot tell whether this field hides its text. Check that the cursor is not in a password field.";

/// A list bounded in names and bytes, as data and never as instructions.
fn listed(names: impl Iterator<Item = String>) -> String {
    let (mut shown, mut size, mut more) = (Vec::new(), 0, 0);
    for name in names {
        let quoted = Value::from(name).to_string();
        if size + quoted.len() + 2 > NAMES {
            more += 1;
        } else {
            size += quoted.len() + 2;
            shown.push(quoted);
        }
    }
    let list = shown.join(", ");
    if more == 0 {
        list
    } else {
        format!("{list} and {more} more")
    }
}

impl<F: Fn(String)> Engine<F> {
    /// What the question for typed text adds when no app is asked about its field.
    pub(super) fn field_note(&self, data: &Value) -> &'static str {
        if self.door.closed() && data["kind"] == "type" {
            UNSEEN_FIELD
        } else {
            ""
        }
    }

    fn keeps_to_one_app(&self) -> bool {
        self.scoped_drive || self.private_scope().is_some()
    }

    // In Private mode no name of another app leaves this process.
    fn names_go(&self, what: &str, reader: &str) -> String {
        if self.keeps_to_one_app() {
            String::new()
        } else {
            format!(" {what} go to {reader}.")
        }
    }

    /// A task that an MCP client handed over gets its result back there.
    pub(super) fn for_client(&self) -> bool {
        let hosted = self.hosted_worker();
        self.text_handoff || self.visual_handoff || hosted.is_some_and(|w| w.origin.remote())
    }

    /// Who receives names that the step finds.
    fn reader(&self, task: &Task) -> String {
        if task.drive() {
            return CLIENT.into();
        }
        let local = super::super::visual_model(&self.invocation).or_else(|| planner::keyless_model(&self.invocation));
        let model = match (self.cloud, local) {
            (Some(provider), _) => self.recipient().map_or_else(|| provider.to_owned(), |to| to.name),
            (None, Some((provider, model))) => format!("{provider}/{model} on this PC"),
            _ => "the local model".into(),
        };
        if self.for_client() {
            format!("{model} and {CLIENT}")
        } else {
            model
        }
    }

    /// The question for the kinds of this file. None for every other kind.
    pub(super) fn reach_question(&self, task: &Task, data: &Value) -> Option<String> {
        let reader = self.reader(task);
        let app = data["app"].as_str().unwrap_or_default();
        Some(match data["kind"].as_str()? {
            LIST => format!("Share the names of all running apps with {reader}? Names only, no window titles."),
            OPEN => format!(
                "Open the installed app with the name or program file name “{}” from the Start menu? No key or click is sent. Nothing opens without one exact match.{}",
                quoted(app),
                self.names_go(SIMILAR, &reader)
            ),
            FRONT => format!(
                "Bring a window of {app} to the front? No key or click is sent.{}",
                self.names_go(SEVERAL, &reader)
            ),
            _ => return None,
        })
    }

    /// The person approved this read, but the app is not in front. Ask again
    /// with the exact extra step. Nothing was captured so far.
    pub(super) fn can_reach(&self, task: &Task, data: &Value) -> bool {
        task.mode == "act"
            && !task.reached
            && !self.fake
            && !self.private
            && !self.background_read
            && !self.background_worker()
            && !self.preview_only()
            && data["kind"] == READ
            && data["app"]
                .as_str()
                .is_some_and(|app| private_drive::valid_name(app) && !app.contains(['/', '\\', ':', '*']))
            && self.within_scope(data)
    }

    pub(super) fn ask_front(
        &mut self,
        task: &mut Task,
        id: Option<String>,
        read: &Value,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        self.ask_then(task, id, read, FRONT, cancelled)
    }

    fn ask_then(
        &mut self,
        task: &mut Task,
        id: Option<String>,
        read: &Value,
        kind: &str,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        if interrupted(cancelled) {
            return self.interrupted_result(task, id.as_deref());
        }
        let app = read["app"].as_str().unwrap_or_default();
        let Some(share) = self.sharing(task, read) else {
            return self.refuse(task, id.as_deref(), RESTRICTED);
        };
        let names = if task.drive() || self.for_client() {
            CLIENT
        } else {
            "the bar"
        };
        let (question, code) = if kind == FRONT {
            (format!("{app} is not the window in front. Bring its window forward, then capture it and {share}? No key or click is sent.{}", self.names_go(SEVERAL, names)), "bring forward")
        } else {
            (format!("No open window belongs to {app}. Open the installed app with that name or program file name from the Start menu, then capture it and {share}? No key or click is sent. Nothing opens without one exact match.{}", self.names_go(SIMILAR, names)), "open")
        };
        if question.len() > 4096 {
            return self.refuse(task, id.as_deref(), INVALID);
        }
        let op = Operation {
            stream: None,
            id,
            data: json!({"version":1,"kind":kind,"app":app,"then":read}),
            title: format!("Foreground window · {code}"),
            code: code.into(),
        };
        self.confirmation(task, Approval::Operation(op), question)
    }

    // The same words as in the question for the read itself.
    fn sharing(&self, task: &Task, read: &Value) -> Option<String> {
        Some(if task.drive() {
            format!("share {} with {CLIENT}", shared(read, self.door))
        } else if self.gives_lists() {
            self.list_sharing()?
        } else if self.hosted_pictures(task) {
            let to = self.recipient()?;
            format!(
                "send this one picture and its title{} to {}{}, which may keep it",
                self.beside().0,
                to.name,
                to.link()
            )
        } else if self.visual() {
            let (provider, model) = super::super::visual_model(&self.invocation)?;
            let controls = self.beside().0;
            format!("send this one image{controls} to {provider}/{model} on this PC, which may retain or forward it")
        } else if self.text_handoff {
            let (provider, model) = planner::keyless_model(&self.invocation)?;
            format!("send only a short caption to {provider}/{model} on this PC")
        } else {
            // The same name as in the question about the model.
            let model = match self.cloud {
                None => "the local model".into(),
                Some(_) => self.recipient()?.name,
            };
            format!("send only a short text result to {model}")
        })
    }

    /// Runs the approved step. None for every other kind.
    pub(super) fn reach(&mut self, task: &mut Task, op: &Operation, cancelled: &Arc<AtomicBool>) -> Option<bool> {
        let id = op.id.as_deref();
        let kind = op.data["kind"].as_str()?;
        if kind == LIST {
            return Some(self.list_running(task, id, cancelled));
        }
        if !free(kind) {
            return None;
        }
        if kind != WAIT && !self.controls.free() {
            return Some(self.not_sent(task, id, input_monitor::SPOKEN, cancelled));
        }
        if self.takeover_title(&op.data).is_some() {
            return Some(self.step_forward(task, &op.data, cancelled));
        }
        if self.background_read || self.background_planner() {
            return Some(self.refuse(task, id, BACKGROUND));
        }
        let app = op.data["app"].as_str()?;
        if task.mode != "act" || self.private || self.preview_only() || !self.within_scope(&op.data) {
            return Some(self.refuse(task, id, RESTRICTED));
        }
        if kind == WAIT {
            let seconds = action::seconds(&op.data)?;
            let result = Desktop::wait(Duration::from_secs_f64(seconds), cancelled);
            return Some(match result {
                _ if interrupted(cancelled) => self.interrupted_result(task, id),
                Ok(()) => self.reached(task, app, &format!("Waited {seconds} s. Read {app} again."), cancelled),
                Err(reason) => self.refuse(task, id, reason),
            });
        }
        let scope = if self.scoped_drive {
            private_drive::scope(&self.invocation)
        } else {
            self.private_scope()
        }
        .map(str::to_owned);
        let ears = self.ears();
        let desktop = self
            .desktop
            .get_or_insert_with(|| Desktop::with_door(&self.invocation.cwd, self.door));
        let bound = scope.map_or(Ok(()), |shared| desktop.bind_private(&shared, &op.data));
        let result = bound.and_then(|()| {
            if kind == OPEN {
                desktop.open_app(app, cancelled)
            } else {
                desktop.bring_front(app, cancelled)
            }
        });
        drop(ears);
        if interrupted(cancelled) {
            return Some(self.interrupted_result(task, id));
        }
        Some(match result {
            Ok(Reach::Front) => match op.data.get("then") {
                Some(read) => self.read_then(task, op, read.clone(), cancelled),
                None => {
                    let done = if kind == OPEN { "Opened" } else { "Brought forward" };
                    self.reached(
                        task,
                        app,
                        &format!("{done} {app}. Read it before any input."),
                        cancelled,
                    )
                }
            },
            Ok(Reach::Missing(_)) if kind == FRONT && op.data.get("then").is_some() => {
                let read = op.data["then"].clone();
                return Some(self.ask_then(task, op.id.clone(), &read, OPEN, cancelled));
            }
            Ok(Reach::Missing(names)) if names.is_empty() || self.keeps_to_one_app() => {
                let why = if kind == OPEN {
                    "No installed app has this name"
                } else {
                    "No open window belongs to this app"
                };
                self.not_reached(task, op, &format!("{why}. Nothing was opened or changed."), cancelled)
            }
            Ok(Reach::Missing(names)) => {
                let names = self.names(names);
                self.not_reached(
                    task,
                    op,
                    &format!("No installed app has exactly this name. Nothing was opened. Similar names: {names}"),
                    cancelled,
                )
            }
            Ok(Reach::Several(_)) if self.keeps_to_one_app() => self.not_reached(
                task,
                op,
                "More than one window matches, so none was chosen. Click the right one, then read again.",
                cancelled,
            ),
            Ok(Reach::Several(names)) => {
                let names = self.names(names);
                self.not_reached(
                    task,
                    op,
                    &format!("More than one app matches, so none was chosen. Use one of these names: {names}"),
                    cancelled,
                )
            }
            Err(input_monitor::SPOKEN) => self.not_sent(task, id, input_monitor::SPOKEN, cancelled),
            Err(reason) => self.not_reached(task, op, reason, cancelled),
        })
    }

    fn names(&self, names: Vec<String>) -> String {
        listed(names.into_iter().map(|name| self.scrubber.text(&name)))
    }

    // One approval covered both. A second failure ends it, so the same read
    // never leads to a third question about the same window.
    fn read_then(&mut self, task: &mut Task, op: &Operation, read: Value, cancelled: &Arc<AtomicBool>) -> bool {
        let Some(code) = action::render(&read).filter(|_| self.within_scope(&read) && Desktop::supports(&read)) else {
            return self.refuse(task, op.id.as_deref(), INVALID);
        };
        let next = Operation {
            stream: None,
            id: op.id.clone(),
            title: self.step_title(task, &read, None),
            data: read,
            code,
        };
        task.reached = true;
        let keep = self.execute(task, next, cancelled);
        task.reached = false;
        keep
    }

    // The planner asked for this step itself. A visual planner now needs an
    // image, and any other planner chooses its next read.
    fn reached(&mut self, task: &mut Task, app: &str, text: &str, cancelled: &Arc<AtomicBool>) -> bool {
        let text = self.scrubber.text(text);
        if self.shows(task) || self.gives_lists() {
            self.simple(task, "thinking");
            return self.verify_input(task, &text, app, cancelled);
        }
        self.tell(task, &text, cancelled)
    }

    fn tell(&mut self, task: &mut Task, text: &str, cancelled: &Arc<AtomicBool>) -> bool {
        self.simple(task, "thinking");
        self.plan(task, Some(text), None, cancelled)
    }

    fn not_reached(&mut self, task: &mut Task, op: &Operation, note: &str, cancelled: &Arc<AtomicBool>) -> bool {
        // A client gets the note and keeps its task. A planner that asked for
        // this step can choose another one. Nothing else goes on by itself.
        let answers = !task.drive() && !self.private_bar() && op.data.get("then").is_none();
        if answers {
            self.invalidate_desktop(task);
            self.tell(task, note, cancelled)
        } else {
            self.refuse(task, op.id.as_deref(), note)
        }
    }

    fn invalidate_desktop(&mut self, task: &mut Task) {
        task.observation = None;
        if let Some(desktop) = &mut self.desktop {
            desktop.invalidate();
        }
    }

    fn list_running(&mut self, task: &mut Task, id: Option<&str>, cancelled: &Arc<AtomicBool>) -> bool {
        if self.private || self.keeps_to_one_app() {
            return self.refuse(task, id, PRIVATE_LIST);
        }
        let desktop = self
            .desktop
            .get_or_insert_with(|| Desktop::with_door(&self.invocation.cwd, self.door));
        let result = desktop.app_names(cancelled);
        if interrupted(cancelled) {
            return self.interrupted_result(task, id);
        }
        let names = match result {
            Ok(names) => names,
            Err(reason) => return self.refuse(task, id, reason),
        };
        let text = if names.is_empty() {
            "No running app has a name.".into()
        } else {
            format!("Running apps: {}", self.names(names))
        };
        if task.drive() {
            self.simple(task, "thinking");
            self.reply(id, "ran", "", vec![json!({"type":"text","text":text})]);
            true
        } else {
            self.tell(task, &text, cancelled)
        }
    }

    /// Esc and clicks belong to the person while a task runs. Borrow the one
    /// that this approved step needs until the returned value drops.
    pub(super) fn borrow(
        &self,
        task: &Task,
        data: &Value,
        cancelled: &AtomicBool,
    ) -> Result<Option<Held>, &'static str> {
        let kind = match data["kind"].as_str() {
            Some("key") if keys::escape(data) => Kind::Keys,
            Some("click" | "double_click" | "right_click" | "scroll" | "drag" | "point") => Kind::Pointer,
            _ => return Ok(None),
        };
        if self.fake || self.background_read || self.background_planner() {
            return Ok(None);
        }
        match &self.aside {
            Some(aside) => aside.ask(kind, &task.id, cancelled).map(Some),
            // Only the synthetic stdio worker and tests have no app to ask.
            None if kind == Kind::Keys && !cfg!(test) => Err(RESTRICTED),
            None => Ok(None),
        }
    }

    /// An answer in the bar leaves it in front for a moment. Wait until it
    /// lets go. If it stays, a named read can ask to bring its window forward
    /// and no input is sent. Some when the step ends here.
    pub(super) fn after_bar(&mut self, task: &mut Task, op: &Operation, cancelled: &Arc<AtomicBool>) -> Option<bool> {
        if !cfg!(windows) || self.fake || op.data["kind"] == LIST {
            return None;
        }
        let reason = Desktop::wait_for_bar(cancelled).err()?;
        if desktop::behind(reason) {
            if matches!(op.data["kind"].as_str(), Some(OPEN | FRONT)) {
                return None;
            }
            if self.can_reach(task, &op.data) {
                return Some(self.ask_front(task, op.id.clone(), &op.data, cancelled));
            }
        }
        Some(self.not_sent(task, op.id.as_deref(), reason, cancelled))
    }

    /// An input that can leave its window has no fixed next read. In Private mode it still has: the one app. So
    /// has the window of a Background task.
    pub(super) fn left_window(&self, data: &Value) -> bool {
        !self.keeps_to_one_app() && !self.private_bar() && !self.background_worker() && keys::leaves(data)
    }

    pub(super) fn unsupported(data: &Value) -> &'static str {
        desktop::refusal(data).unwrap_or(INVALID)
    }
}

#[cfg(all(
    test,
    windows,
    feature = "native-drive",
    any(feature = "qa-agent", not(feature = "qa-shell"))
))]
mod tests;

/// The parts of a read that a client receives.
pub(super) fn shared(read: &Value, door: Door) -> &'static str {
    // Only the driver in this program can list the controls of a window, and only where it may ask for them.
    if cfg!(all(windows, feature = "native-runtime")) && !door.closed() && read.get("app").is_some() {
        return match read["view"].as_str() {
            Some("tree") => {
                "the names, states and text of its controls, or else text recognized locally from the window image,"
            }
            Some("both") | None => {
                "the window image and text recognized locally from it, or instead of that text the names, states and \
                 text of its controls,"
            }
            _ => "the window image",
        };
    }
    match read["view"].as_str() {
        Some("tree") => "text recognized locally from the window image",
        Some("both") | None if read.get("app").is_some() => "the window image and text recognized locally from it",
        _ => "the window image",
    }
}
