//! What a worker whose model runs elsewhere asks before its first request.
//! The question names who gets the data, how it travels and all that may go.
//! The numbers come from planner/limits.rs.
use super::*;
use crate::native_agent::{
    background_drive,
    hosted::{self, Mode, Worker},
    planner,
};

impl<F: Fn(String)> Engine<F> {
    pub(super) fn hosted_worker(&self) -> Option<Worker> {
        hosted::worker(&self.invocation)
    }

    /// The worker's own arguments and origin allow showing steps. A command cannot.
    pub(super) fn hosted_guide(&self, task: &Task) -> bool {
        self.cloud.is_some()
            && task.mode == "guide"
            && task.planning()
            && !self.fake
            && !self.private
            && self.captures.is_none()
            && self
                .hosted_worker()
                .is_some_and(|worker| worker.mode == Mode::Guide && worker.origin.remote() == self.local_bar.is_none())
    }

    /// Who gets the requests, or none if the name itself holds something that must stay here.
    pub(super) fn recipient(&self) -> Option<planner::Recipient> {
        planner::recipient(&self.invocation).filter(|to| self.scrubber.text(&to.name) == to.name)
    }

    /// For the question about the model of a worker that holds one picked app.
    pub(super) fn only_app(&self) -> String {
        match &self.one_app {
            Some(app) => {
                format!(" Private mode: only the selected app “{app}” is used, and its name goes along.")
            }
            None => String::new(),
        }
    }

    /// Which apps' notes a question counts.
    pub(super) fn whose_notes(&self) -> String {
        match self.private_scope() {
            Some(app) => format!("the selected app “{app}”"),
            None => "apps named in this request or in front".into(),
        }
    }

    pub(super) fn hosted_question(&self, task: &Task) -> Option<String> {
        let worker = self.hosted_worker()?;
        let to = self.recipient()?;
        let remote = worker.origin.remote();
        let recap = match &task.route {
            Route::PlannerConsent(_, recap) => recap.is_some(),
            Route::Model(planner) => planner.has_recap(),
            _ => return None,
        };
        if task.mode != worker.mode.name() || (remote && (recap || task.notes.is_some())) {
            return None;
        }
        let what = if remote { "MCP task" } else { "task" };
        let before = if recap {
            ", the previous request and summary"
        } else {
            ""
        };
        let (name, link, paid) = (&to.name, to.link(), if to.metered { "paid " } else { "" });
        let shows = self.hosted_pictures(task);
        let lists = self.gives_lists();
        if worker.background.is_some() && !((shows || lists) && self.background_origin()) {
            return None;
        }
        let edits = if background_drive::multi_editor(&self.invocation) {
            "Up to three distinct edits of an already focused text box, each after a fresh picture. Pictures can show typed text. No shortcuts or focus changes."
        } else if background_drive::planner_editor(&self.invocation) {
            "At most one edit of an already focused text box. Pictures can show typed text. No shortcuts or focus changes."
        } else {
            "No typing or shortcuts."
        };
        let none = if self.refused_pictures(task) {
            format!("{} ", pictures::NONE_TAKEN)
        } else {
            String::new()
        };
        let ask = match worker.mode {
            Mode::Act | Mode::Guide if lists => self.hosted_lists(task, what, before)?,
            Mode::Act if worker.background.is_some() => format!(
                "Allow {name} to plan this {what}{link} in one background window? Up to {MAX_TURNS} {paid}requests may \
                 send the task{before}, the last {HISTORY} actions and a picture of each window you approve, even if \
                 it is covered, the latest one only. {edits} Vayun sends input to the window itself. Each picture and \
                 each input needs separate approval."
            ),
            Mode::Act if shows => format!(
                "Allow {name} to plan this {what}{link}? Up to {MAX_TURNS} {paid}requests may send the task{before}, \
                 the last {HISTORY} actions (including typed text), short app captions and a picture of each window \
                 you approve, the latest one only. Text that Vayun reads in a window to check a plan stays on this PC. \
                 Each read and each input needs separate approval."
            ),
            Mode::Guide if shows => format!(
                "Let {name} guide you through this {what}{link}, one step at a time? Up to {MAX_TURNS} {paid}requests \
                 may send the task{before}, the last {HISTORY} steps it showed, short app captions and a picture of \
                 the app you approve, the latest one only. Reading the app needs separate approval. No input."
            ),
            Mode::Act => format!(
                "Allow {name} to plan this {what}{link}? Up to {MAX_TURNS} {paid}requests may send the task{before}, \
                 the last {HISTORY} actions (including typed text) and short app captions. No screenshots or OCR. \
                 Each desktop action needs separate approval."
            ),
            Mode::Guide => format!(
                "Let {name} guide you through this {what}{link}, one step at a time? Up to {MAX_TURNS} {paid}requests \
                 may send the task{before}, the last {HISTORY} steps it showed and short app captions. Reading the app \
                 needs separate approval. No screenshots or OCR go to it. No input."
            ),
            Mode::Dry => format!(
                "Send the text of this {what}{before} to {name}{link} for one dry run? Up to {} {paid}requests. {} No \
                 input. Only the proposed steps or a text answer will be shown.",
                dry::REQUESTS,
                self.dry_sends(task)
            ),
        };
        let notes = match &task.notes {
            Some(notes) => {
                let (count, whose) = (note_count(notes), self.whose_notes());
                format!("Include {count} saved app note(s) for {whose} in each request to {name}. ")
            }
            None => String::new(),
        };
        let client = if remote {
            let receives = "The requesting MCP client receives step titles and the answer or summary.";
            format!(" {}{}", task.changes.client(receives), self.forms_note(task))
        } else {
            String::new()
        };
        Some(format!(
            "{none}{notes}{ask}{} The provider may keep what it gets.{}{client}",
            self.only_app(),
            to.key_note()
        ))
    }
}

pub(super) fn note_count(notes: &Value) -> usize {
    notes
        .as_object()
        .map_or(0, |apps| apps.values().filter_map(Value::as_array).map(Vec::len).sum())
}

#[cfg(test)]
mod tests;
