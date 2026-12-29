//! Window pictures for a model that runs elsewhere. The question about the
//! model says that they go there, and each read asks for the one it takes.
use super::*;

/// Said once the model has refused one. The task goes on with captions.
pub(super) const NONE_TAKEN: &str = "This model takes no pictures.";

/// What else a read does for a worker that can edit in a background window.
pub(super) const EDITOR_READ: &str = " The image can show typed text. Check locally for an already focused, unmasked text box and its position. This read cannot send input.";

impl<F: Fn(String)> Engine<F> {
    /// An approved read of this task sends its picture to a hosted model. Never after Private mode was turned on
    /// for it, for another agent's single steps or in the demo.
    pub(super) fn hosted_pictures(&self, task: &Task) -> bool {
        if self.cloud.is_none()
            || self.fake
            || self.private
            || self.scoped_drive
            || self.background_read
            || self.captures.is_some()
        {
            return false;
        }
        match &task.route {
            #[cfg(all(windows, feature = "native-runtime"))]
            Route::PlannerConsent(..) => crate::native_agent::planner::takes_pictures(&self.invocation),
            Route::Model(planner) => planner.sees(),
            _ => false,
        }
    }

    /// An approved read of this task shows its model the window, here or elsewhere.
    pub(super) fn shows(&self, task: &Task) -> bool {
        self.visual() || self.hosted_pictures(task)
    }

    /// The worker would send pictures, but its model has refused one.
    pub(super) fn refused_pictures(&self, task: &Task) -> bool {
        self.hosted_worker().is_some_and(|worker| worker.pictures) && !self.hosted_pictures(task)
    }

    pub(super) fn picture_question(&self, target: &str) -> Option<String> {
        let to = self.recipient()?;
        let window = if self.background_planner() {
            format!("background window of {target}, even if covered,")
        } else {
            format!("foreground window of {target}")
        };
        // An editor's model gets no title. Its picture is the only evidence it has.
        let (title, extra) = if self.background_planner() && background_drive::planner_editor(&self.invocation) {
            ("", EDITOR_READ)
        } else {
            (" and its title", "")
        };
        let (controls, kept) = self.beside();
        Some(format!(
            "Capture the {window} and send this one picture{title}{controls} to {}{}?{kept} The provider may keep it.{extra}",
            to.name,
            to.link()
        ))
    }
}

#[cfg(all(test, windows, feature = "native-runtime"))]
pub(super) mod tests;
