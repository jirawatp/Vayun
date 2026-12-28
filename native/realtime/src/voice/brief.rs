//! What a voice model is told of the task and shown of the screen, decided once for every provider: the state its rules
//! are for, the status lines, and one picture a sentence. The messages they go in are each session's own.
//!
//! The words of a question and the progress line are written from what is on the screen, so they need the same consent
//! as the task's picture ([`Consent::screen`]). Without it the model still learns that a task runs, is paused or waits
//! for an answer, because its rules say so, and nothing of what it is about.

use base64::{engine::general_purpose::STANDARD, Engine as _};

use super::{Consent, MAX_FRAME_BYTES, PROGRESS_NOTE, QUESTION_NOTE};
use crate::rules::{Phase, TaskState, TaskView};

/// A progress line or a question longer than this is not told, whole or in part.
pub const MAX_STATUS: usize = 8 * 1024;
const JPEG: [u8; 3] = [0xFF, 0xD8, 0xFF];

/// Whose picture goes with a sentence. Each has a switch of its own, and one never goes under the other's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picture {
    /// The window of the running task, as its own model was given it. With [`Consent::screen`], while the task runs and
    /// is not paused.
    Task,
    /// The whole screen while no task runs. Only after `share_idle_screen(true)`.
    Idle,
}

/// What a service's voice takes beside speech and tool results. Consent is asked for all the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// The task: its rules and tools, the state when it changed, and the progress and question before a sentence.
    pub task: bool,
    /// [`Picture::Task`].
    pub task_picture: bool,
    /// [`Picture::Idle`].
    pub idle_picture: bool,
    /// It reads out a text of this computer.
    pub say: bool,
    /// Saved text (`context`) and lines of status (`note`), neither answered.
    pub notes: bool,
}

pub(super) struct Brief {
    screen: bool,
    idle_screen: bool,
    /// False for a session opened to talk only: it is never told a task afterwards either.
    takes_task: bool,
    task: Option<TaskView>,
    /// The state the model has the rules for.
    configured: Option<TaskState>,
    told_progress: String,
    told_question: String,
    /// The sentence being said has its picture.
    pictured: bool,
}

impl Brief {
    pub fn new(consent: Consent, task: Option<TaskView>, takes_task: bool) -> Self {
        Self {
            screen: consent.screen,
            idle_screen: false,
            takes_task: takes_task || task.is_some(),
            configured: task.as_ref().map(TaskState::of),
            task,
            told_progress: String::new(),
            told_question: String::new(),
            pictured: false,
        }
    }

    pub fn takes_task(&self) -> bool {
        self.takes_task
    }

    pub fn set_task(&mut self, task: Option<TaskView>) {
        if self.takes_task {
            self.task = task;
        }
    }

    pub fn share_idle_screen(&mut self, on: bool) {
        self.idle_screen = on;
    }

    /// The state to give the model the rules for.
    pub fn state(&self) -> Option<TaskState> {
        self.task.as_ref().map(TaskState::of)
    }

    /// The rules for [`Self::state`] are sent now. False when the model had them already.
    pub fn configure(&mut self) -> bool {
        let state = self.state();
        std::mem::replace(&mut self.configured, state) != state
    }

    /// The task's progress and the question on screen, when they changed: status of this computer, as data.
    pub fn notes(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        let Some(task) = &self.task else {
            self.told_progress.clear();
            self.told_question.clear();
            return notes;
        };
        let state = TaskState::of(task);
        let told = |text: &Option<String>, applies: bool| {
            text.as_deref()
                .filter(|text| applies && self.screen && text.len() <= MAX_STATUS)
                .unwrap_or_default()
                .to_owned()
        };
        let progress = told(&task.progress, state.tells_progress());
        let question = told(&task.question, state.confirm);
        if !progress.is_empty() && progress != self.told_progress {
            notes.push(format!("{PROGRESS_NOTE}{progress}"));
            self.told_progress = progress;
        }
        if !question.is_empty() && question != self.told_question {
            notes.push(format!("{QUESTION_NOTE}{question}"));
        }
        self.told_question = question;
        notes
    }

    /// Whether this picture may go with the sentence being said, which has none yet.
    pub fn accepts(&self, picture: Picture) -> bool {
        let phase = self.state().map(|state| state.phase);
        let allowed = match picture {
            Picture::Task => self.screen && phase == Some(Phase::Running),
            Picture::Idle => self.idle_screen && phase == Some(Phase::Idle),
        };
        allowed && !self.pictured
    }

    /// The picture as it goes up, in base64, or None when it does not go. It is the sentence's only one.
    pub fn picture(&mut self, picture: Picture, jpeg: &[u8]) -> Option<String> {
        if !self.accepts(picture) || !jpeg.starts_with(&JPEG) || jpeg.len() > MAX_FRAME_BYTES {
            return None;
        }
        self.pictured = true;
        Some(STANDARD.encode(jpeg))
    }

    /// The sentence went to the model, with its picture if it had one: the next one may have its own. One that was
    /// begun and never sent keeps its picture, as the service keeps it too.
    pub fn sentence_sent(&mut self) {
        self.pictured = false;
    }
}
