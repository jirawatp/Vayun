//! A mode is for the next task, as `_take_mode` in
//! bridge/openskydive_bridge/session.py says.
use super::*;

impl<F: Fn(String)> Engine<F> {
    /// Whether this was a mode for the task after the one that runs. That one
    /// keeps its own, its open question and the step under way.
    pub(super) fn mode_for_the_next(&mut self, msg: &Value) -> bool {
        if msg["type"] != "set_mode" || self.task.is_none() {
            return false;
        }
        self.mode = msg["mode"].as_str().unwrap_or("").into();
        // The bar says the mode again right before each follow-up.
        self.follow_mode = false;
        self.follow_apart = false;
        true
    }
}
