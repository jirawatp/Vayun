//! The question for an input that Windows hands to a control of a covered
//! window. It is no pointer input, so the words for a click would be wrong.
use super::*;

impl<F: Fn(String)> Engine<F> {
    /// `None`: another question fits.
    pub(super) fn control_question(
        &self,
        step: Option<&Value>,
        data: &Value,
        [code, location]: [&str; 2],
        sensitive: bool,
    ) -> Option<String> {
        if !self.background_planner() && !self.background_read {
            return None;
        }
        let profile = background_drive::profile(&self.invocation)?;
        let act = self.desktop.as_ref()?.directed_act(data, profile)?;
        let recipient = match self.background_planner() {
            true => self.model_name()?,
            false => "the MCP client".into(),
        };
        let warning = caution(step, code, sensitive);
        let target = data["app"].as_str()?;
        Some(format!(
            "{warning}Allow {act} of a control in the background window of {target}? {code}{location}. \
             The driver checks directly before that it is still the same control. The window stays behind the \
             others, unless the app itself brings it forward. Share the dispatch status with {recipient}."
        ))
    }
}
