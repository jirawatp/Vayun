//! Window pictures for a model that runs elsewhere. The question about the
//! model says that they go there, and each read asks for the one it takes.
use super::*;

/// Said once the model has refused one. The task goes on with captions.
pub(super) const NONE_TAKEN: &str = "This model takes no pictures.";

impl<F: Fn(String)> Engine<F> {
    /// An approved read of this task sends its picture to a hosted model. Never in Private mode, for one picked
    /// app, for another agent's single steps or in the demo.
    pub(super) fn hosted_pictures(&self, task: &Task) -> bool {
        if self.cloud.is_none()
            || self.fake
            || self.private
            || self.one_app.is_some()
            || self.scoped_drive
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
        Some(format!(
            "Capture the foreground window of {target} and send this one picture and its title to {}{}? The provider \
             may keep it.",
            to.name,
            to.link()
        ))
    }
}

#[cfg(all(test, windows, feature = "native-runtime"))]
mod tests;
