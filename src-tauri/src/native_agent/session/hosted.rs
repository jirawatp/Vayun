//! What a worker whose model runs elsewhere asks before its first request.
//! The question names who gets the data, how it travels and all that may go.
//! The numbers come from planner/limits.rs.
use super::*;
use crate::native_agent::{
    hosted::{self, Mode, Origin, Worker},
    planner,
};

/// Steps in one Guide or Dry answer. The decoders accept no more.
const SHOWN: usize = 16;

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
            && self.hosted_worker().is_some_and(|worker| {
                worker.mode == Mode::Guide && (worker.origin == Origin::Handoff) == self.local_bar.is_none()
            })
    }

    /// Who gets the requests, or none if the name itself holds something that must stay here.
    pub(super) fn recipient(&self) -> Option<planner::Recipient> {
        planner::recipient(&self.invocation).filter(|to| self.scrubber.text(&to.name) == to.name)
    }

    pub(super) fn hosted_question(&self, task: &Task) -> Option<String> {
        let worker = self.hosted_worker()?;
        let to = self.recipient()?;
        let remote = worker.origin == Origin::Handoff;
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
        let none = if self.refused_pictures(task) {
            format!("{} ", pictures::NONE_TAKEN)
        } else {
            String::new()
        };
        let ask = match worker.mode {
            Mode::Act if shows => format!(
                "Allow {name} to plan this {what}{link}? Up to {MAX_TURNS} {paid}requests may send the task{before}, \
                 the last {HISTORY} actions (including typed text), short app captions and a picture of each window \
                 you approve, the latest one only. Text that Vayun reads in a window to check a plan stays on this PC. \
                 Each read and each input needs separate approval."
            ),
            Mode::Guide if shows => format!(
                "Let {name} suggest up to {SHOWN} steps for this {what}{link}? Up to three {paid}requests may send the \
                 task{before}, one short app caption and a picture of the window you approve. Reading the window needs \
                 separate approval. No input."
            ),
            Mode::Act => format!(
                "Allow {name} to plan this {what}{link}? Up to {MAX_TURNS} {paid}requests may send the task{before}, \
                 the last {HISTORY} actions (including typed text) and short app captions. No screenshots or OCR. \
                 Each desktop action needs separate approval."
            ),
            Mode::Guide => format!(
                "Let {name} suggest up to {SHOWN} steps for this {what}{link}? Up to two {paid}requests may send the \
                 task{before} and one short app caption. Reading the window needs separate approval. No screenshots, \
                 OCR or input."
            ),
            Mode::Dry => format!(
                "Send the text of this {what}{before} to {name}{link} for one dry run? One {paid}request. No desktop \
                 access or input. Only the proposed steps or a text answer will be shown."
            ),
        };
        let notes = match &task.notes {
            Some(notes) => {
                let count = note_count(notes);
                format!(
                    "Include {count} saved app note(s) for apps named in this request or in front in each request to {name}. "
                )
            }
            None => String::new(),
        };
        let client = if remote {
            " The requesting MCP client receives step titles and the answer or summary."
        } else {
            ""
        };
        Some(format!(
            "{none}{notes}{ask} The provider may keep what it gets.{}{client}",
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
