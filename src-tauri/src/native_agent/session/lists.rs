//! A model that gets no pictures works from the controls of a window. Their
//! names and values are more than a caption says, so every question that lets
//! them go says so in words of its own. Core decides which worker gets them.
use super::*;
use crate::native_agent::{desktop::UNREADABLE, planner};

/// What one approved read gives away.
struct Words {
    text: &'static str,
    /// What a finished action keeps of the control it was for.
    names: &'static str,
    kept: &'static str,
}
const CONTROLS: Words = Words {
    text: "the names, values and places of its controls, or the text recognized in it if the app reports none",
    names: "names of controls",
    kept: "No pictures. Password fields give no value, and known kinds of keys are taken out first.",
};
/// With **Visible pixels only** no control is asked for its text or its kind.
const SEEN: Words = Words {
    text: "only the text recognized in its picture on this PC, with its places",
    names: "lines of that text",
    kept: "No pictures. Known kinds of keys are taken out first.",
};
const EDITOR: &str =
    " Check locally for an already focused, unmasked text box and its position. This read cannot send input.";

const COVERED: &str = " A background window is read even if it is covered.";

impl<F: Fn(String)> Engine<F> {
    /// An approved read of this worker's task sends the model a list.
    pub(super) fn gives_lists(&self) -> bool {
        (self.lists || self.hosted_worker().is_some_and(|worker| worker.controls))
            && !self.fake
            && !self.private
            && !self.scoped_drive
            && !self.background_read
            && self.captures.is_none()
    }

    /// The modes for lists. The older preview worker shows captions.
    pub(super) fn lists_fit(&self, task: &Task) -> bool {
        !self.gives_lists() || task.mode == "act" || self.local_guide(task) || self.dry_plan()
    }

    /// The input is for a control in the last list, or for what has the focus.
    pub(super) fn listed_scope(&self, action: &Value) -> bool {
        match action["kind"].as_str() {
            Some(READ) => action["view"] == "tree" && action.get("full").is_none(),
            _ if self.background_planner() => background_drive::listed_input(&self.invocation, action),
            _ => ["view", "full"].iter().all(|key| action.get(*key).is_none()),
        }
    }

    fn words(&self) -> &'static Words {
        if self.door.closed() {
            &SEEN
        } else {
            &CONTROLS
        }
    }

    /// What one approved read gives away.
    pub(super) fn list_text(&self) -> &'static str {
        self.words().text
    }

    /// The part of the first question that says what every request may have.
    fn latest(&self) -> String {
        format!("and the text of the latest approved window: {}", self.words().text)
    }

    /// What the usual follow-up and change questions say of the requests.
    pub(super) fn lists_detail(&self, task: &Task) -> String {
        let Words { text, names, .. } = self.words();
        if self.local_guide(task) {
            return format!(
                "Requests can include the last {HISTORY} steps it showed and the text of the latest approved window: \
                 {text}. No pictures. The first look at an app needs separate approval, which says what more it \
                 covers. Steps are only shown. No input."
            );
        }
        let covered = if self.background_worker() { COVERED } else { "" };
        format!(
            "Requests can include recent actions, typed text, {names} and the text of the latest approved window: \
             {text}. No pictures. Each read and input needs separate approval.{covered}"
        )
    }

    /// The first question for a model on this PC.
    pub(super) fn lists_question(&self, task: &Task) -> Option<String> {
        let (provider, model) =
            planner::keyless_model(&self.invocation).filter(|(_, model)| self.scrubber.text(model) == **model)?;
        let (Words { names, kept, .. }, latest) = (self.words(), self.latest());
        let from_client = self.text_handoff || self.background_handoff;
        let what = if from_client { "the MCP task" } else { "this task" };
        let app = match &self.one_app {
            // A background task gets this from its caller.
            Some(app) if !self.background_worker() => {
                format!(" Only the selected Private app “{app}” is used, and its name goes along.")
            }
            _ => String::new(),
        };
        let client = match from_client {
            true => " The requesting MCP client receives step titles and the answer or summary.",
            false => "",
        };
        let ask = if self.background_worker() {
            if !self.background_origin() {
                return None;
            }
            format!(
                "Let {provider}/{model} on this PC plan {what} in one background window? Up to {MAX_TURNS} requests can \
                 include the task, {HISTORY} recent actions with the names of their controls, {latest}, even if the \
                 window is covered. {kept} {} Each read and each input needs separate approval.",
                self.covered_inputs()
            )
        } else if task.mode == "guide" {
            format!(
                "Let {provider}/{model} on this PC guide you through {what}, one step at a time? Up to {MAX_TURNS} \
                 requests can include the task, the last {HISTORY} steps it showed, {latest}. {kept} Reading the app \
                 needs separate approval. No input."
            )
        } else {
            format!(
                "Let {provider}/{model} on this PC plan {what}? Up to {MAX_TURNS} requests can include the task, \
                 {HISTORY} recent actions with typed text and {names}, {latest}. {kept} Each read and each \
                 input needs separate approval."
            )
        };
        Some(format!(
            "{ask}{app} The local server may retain or forward what it gets.{client}{}",
            self.forms_note(task)
        ))
    }

    /// The inputs of a background worker, as its first question names them.
    fn covered_inputs(&self) -> &'static str {
        if background_drive::multi_editor(&self.invocation) {
            "It can click, scroll and make up to three distinct edits of an already focused text box, each after a fresh read. No shortcuts or focus changes."
        } else if background_drive::planner_editor(&self.invocation) {
            "It can click, scroll and make at most one edit of an already focused text box. No shortcuts or focus changes."
        } else if background_drive::gestures(&self.invocation) {
            "It can click and scroll. No typing or shortcuts."
        } else {
            "It can only click. No typing or shortcuts."
        }
    }

    /// The first question for a model that runs elsewhere. The caller adds who else hears of the task.
    pub(super) fn hosted_lists(&self, task: &Task, what: &str, before: &str) -> Option<String> {
        let to = self.recipient()?;
        let (name, link, paid) = (&to.name, to.link(), if to.metered { "paid " } else { "" });
        let (Words { names, kept, .. }, latest) = (self.words(), self.latest());
        Some(if self.background_worker() {
            if !self.background_origin() {
                return None;
            }
            format!(
                "Allow {name} to plan this {what}{link} in one background window? Up to {MAX_TURNS} {paid}requests may \
                 send the task{before}, the last {HISTORY} actions with the names of their controls, {latest}, even if \
                 the window is covered. {kept} {} Each read and each input needs separate approval.",
                self.covered_inputs()
            )
        } else if task.mode == "guide" {
            format!(
                "Let {name} guide you through this {what}{link}, one step at a time? Up to {MAX_TURNS} {paid}requests \
                 may send the task{before}, the last {HISTORY} steps it showed, {latest}. {kept} Reading the app needs \
                 separate approval. No input."
            )
        } else {
            format!(
                "Allow {name} to plan this {what}{link}? Up to {MAX_TURNS} {paid}requests may send the task{before}, \
                 the last {HISTORY} actions (including typed text and {names}), {latest}. {kept} Each read and each \
                 input needs separate approval."
            )
        })
    }

    /// Who gets the text of a window, and what may become of it there.
    fn lists_go_to(&self) -> Option<(String, &'static str)> {
        if self.cloud.is_some() {
            let to = self.recipient()?;
            return Some((format!("{}{}", to.name, to.link()), "The provider may keep it."));
        }
        let (provider, model) = planner::keyless_model(&self.invocation)?;
        Some((
            format!("{provider}/{model} on this PC"),
            "The server may retain or forward it.",
        ))
    }

    /// The question for one read.
    pub(super) fn list_question(&self, target: &str) -> Option<String> {
        let (to, fate) = self.lists_go_to()?;
        let window = match self.background_planner() {
            true => format!("the background window of {target}, even if covered,"),
            false => format!("the foreground window of {target}"),
        };
        let editor = match self.background_planner() && background_drive::planner_editor(&self.invocation) {
            true => EDITOR,
            false => "",
        };
        let Words { text, kept, .. } = self.words();
        Some(format!(
            "Read {window} and send its text to {to}: {text}? {kept} {fate}{editor}"
        ))
    }

    /// The same words behind a step that first gets to the window.
    pub(super) fn list_sharing(&self) -> Option<String> {
        let (to, _) = self.lists_go_to()?;
        Some(format!("send its text, no picture, to {to}: {}", self.words().text))
    }

    /// Runs one approved read. The list goes with the next request and is dropped there.
    pub(super) fn read_list(&mut self, task: &mut Task, op: &Operation, cancelled: &Arc<AtomicBool>) -> bool {
        let id = op.id.as_deref();
        let target = op.data["app"].as_str().unwrap_or_default();
        let background = self.background_planner();
        let desktop = self
            .desktop
            .get_or_insert_with(|| Desktop::with_door(&self.invocation.cwd, self.door));
        let list = if background {
            let Some(profile) = background_drive::profile(&self.invocation) else {
                return self.refuse(task, id, RESTRICTED);
            };
            desktop.covered_list(&op.data, profile, cancelled)
        } else {
            desktop.window_list(&op.data, self.one_app.as_deref(), cancelled)
        };
        if interrupted(cancelled) {
            return self.interrupted_result(task, id);
        }
        let list = match list {
            Ok(list) if background && list.empty() => return self.refuse(task, id, UNREADABLE),
            Ok(list) => list.scrubbed(|text| self.scrubber.text(text)),
            // The request alone still makes a plan.
            Err(UNREADABLE) if self.dry_plan() => return self.plan_unseen(task, cancelled),
            // Another read of the same window would find no more.
            Err(UNREADABLE) => return self.refuse(task, id, UNREADABLE),
            Err(reason) if crate::native_agent::desktop::behind(reason) && self.can_reach(task, &op.data) => {
                return self.ask_front(task, op.id.clone(), &op.data, cancelled);
            }
            Err(reason) => return self.lost_read(task, id, reason, cancelled),
        };
        if !self.read_in_front() {
            return self.not_sent(task, id, takeover::LEFT, cancelled);
        }
        let Route::Model(planner) = &mut task.route else {
            return self.refuse(task, id, RESTRICTED);
        };
        planner.show_list(list);
        task.observation = Some((target.to_owned(), Instant::now()));
        self.did(task, &op.title, target);
        self.simple(task, "thinking");
        self.plan(task, Some(planner::LISTED), None, cancelled)
    }
}
