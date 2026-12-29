//! What a step is called, in the bar and in its question. The kind of step and
//! the app come from the action itself. The words of the model or the MCP
//! client stand beside them and are marked as theirs. They can add the warning
//! about sensitive steps, and no word of theirs takes it away.
use super::*;
use crate::native_agent::title;

/// The character looks around for a step whose title starts like this, see `src/ui/mascotSprite.ts`.
const LOOKING: &str = "Looking at ";
/// Vayun's own titles for the reads of Drive and its plans start like this. They are not the client's words.
const OWN: [&str; 2] = [LOOKING, "Check the app window"];

/// What the planner calls this input, in the shape of a step from Drive.
pub(super) fn of(task: &Task, data: &Value) -> Option<Value> {
    let Route::Model(planner) = &task.route else {
        return None;
    };
    let words = planner.words(data)?;
    // The whole title counts, also the part that is too long to show.
    Some(json!({"title": title::clean(words)?, "risky": title::risky(words)}))
}

/// Whose words they are is said with them.
pub(super) fn sentence(task: &Task, words: &str) -> String {
    let who = if task.drive() { "MCP client" } else { "model" };
    format!("The {who} calls this step “{words}”.")
}

pub(super) fn beside(mut title: String, words: Option<&str>) -> String {
    if let Some(words) = words {
        title.push_str(&format!(" · “{words}”"));
    }
    title
}

impl<F: Fn(String)> Engine<F> {
    /// The words for this step, ready to be shown.
    pub(super) fn called(&self, step: Option<&Value>, read: bool) -> Option<String> {
        let words = field(step?, "title", 180 * 4)?;
        if read && OWN.iter().any(|own| words.starts_with(own)) {
            return None;
        }
        title::clean(&self.scrubber.text(words))
    }

    /// The bar shows the app and the kind, then the words. Another agent's task and Private mode keep to what the
    /// window is, because every connected agent gets the title of a step.
    pub(super) fn step_title(&self, task: &Task, data: &Value, words: Option<&str>) -> String {
        let behind = self.background_read || self.background_planner();
        let known = if task.drive() {
            !self.scoped_drive && self.one_app.is_none()
        } else {
            self.local_bar.is_some() && self.one_app.is_none() && !self.private_bar()
        };
        let kind = data["kind"].as_str().unwrap_or("");
        let app = data["app"].as_str().filter(|_| known && !self.private);
        let screen = !behind && self.on_screen(data);
        let title = match (kind, app) {
            (LIST, _) => format!("{LOOKING}the running apps"),
            (READ, _) if screen => format!("{LOOKING}the whole screen"),
            (kind, _) if screen => format!("Whole screen · {}", kind.replace('_', " ")),
            (READ, Some(app)) if behind => format!("{LOOKING}{app} in the background"),
            (READ, Some(app)) => format!("{LOOKING}{app}"),
            (READ, None) if behind => format!("{LOOKING}a background window"),
            (READ, None) => format!("{LOOKING}the window in front"),
            (kind, Some(app)) if behind => format!("{app} · {} in the background", kind.replace('_', " ")),
            (kind, Some(app)) => format!("{app} · {}", kind.replace('_', " ")),
            (kind, None) if behind => format!("Background window · {}", kind.replace('_', " ")),
            (kind, None) => format!("Foreground window · {}", kind.replace('_', " ")),
        };
        self.scrubber.text(&beside(title, words))
    }

    /// The picture of one whole screen, or a click by it.
    pub(super) fn on_screen(&self, data: &Value) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        return !self.fake && crate::native_agent::desktop::whole(data);
        #[cfg(not(all(windows, feature = "native-runtime")))]
        {
            let _ = data;
            false
        }
    }

    /// The question ends with the words, so all that Vayun knows of the step comes before them. A question that has no
    /// room for them is asked without.
    pub(super) fn with_words(&self, task: &Task, mut question: String, words: Option<&str>) -> String {
        let Some(words) = words else { return question };
        let stop = if question.ends_with(['.', '?', '!']) { "" } else { "." };
        let said = format!("{stop} {}", sentence(task, words));
        if question.len() + said.len() <= 4096 {
            question.push_str(&said);
        }
        question
    }
}
