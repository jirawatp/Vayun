//! A read that finds the app gone did nothing, so the task can go on. The
//! model is told what happened, as restart.py does, and may ask for a new read.
use super::*;

/// The person is asked before a native read brings an app forward or opens it, and each read looks the window up afresh.
pub(super) const NOTE: &str = "The app quit, restarted or changed its window since it was last read. Nothing was read or done again. Read it again only if the task still needs it. If the task quit it, do not read it again.";

pub(super) fn lost(step: &Value) -> bool {
    step["feedback"] == NOTE
}

impl Planner {
    /// The feedback for a failed read of an app that this task has read before. Private, background and
    /// guide tasks end instead, as does any failure that says nothing about the window.
    pub(in crate::native_agent) fn after_lost_window(&self, reason: &str) -> Option<&'static str> {
        let mut steps = self.conversation.history.iter().rev();
        let last = steps.next()?;
        let app = &last["action"]["app"];
        let read = |step: &Value| step["action"]["kind"] == "read" && step["action"]["app"] == *app;
        (super::super::desktop::Desktop::window_gone(reason)
            && !self.guide
            && !self.dry
            && !self.background
            && self.conversation.private_app.is_none()
            && self.batch.is_none()
            && read(last)
            && last.get("feedback").is_none()
            && steps.any(|step| read(step) && step["feedback"].is_string() && !lost(step)))
        .then_some(NOTE)
    }
}
