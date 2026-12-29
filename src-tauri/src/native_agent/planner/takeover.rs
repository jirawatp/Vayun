//! A Background task whose window does not take a step where it is may ask for
//! the front. Once the person agreed, the planner works by the rules for a
//! window in front, and for that one app alone, until it is behind again.
use super::*;

const OFFER: &str = r#"
There is one exception. Right after a read, and only if the goal needs something that none of these inputs can do in the background (a shortcut, Enter or Tab, a longer text, a field without the focus, a control that did not react), you may propose {"action":{"version":1,"kind":"activate","app":"the same app","why":"at most 12 words in the user's language"}}. It takes over the person's own mouse and keyboard: the window comes to the front, and they cannot go on working beside it. They are asked first. Never use it for what an input here can do, or to be faster."#;

const AHEAD: &str = "\nThe person let you take over their mouse and keyboard, so the window of this one app is in front now. Use only this app. No activate, open or list_apps. Each input holds the person up and is asked separately: do here only what could not be done in the background, then finish. If they go to another window, you work in the background again.";

/// Characters of the model's reason that a question shows.
const REASON: usize = 120;

#[derive(Default)]
pub(super) struct Takeover {
    allowed: bool,
    /// The app in front, and what is kept for the time behind it.
    ahead: Option<(Box<str>, bool, visual::Editor)>,
    why: Option<String>,
}

impl Takeover {
    pub(super) fn ahead(&self) -> bool {
        self.ahead.is_some()
    }

    /// What the usual rules of this moment add.
    pub(super) fn rules(&self) -> &'static str {
        match (&self.ahead, self.allowed) {
            (Some(_), _) => AHEAD,
            (None, true) => OFFER,
            (None, false) => "",
        }
    }
}

/// The model's words for a question: one line, without anything that turns or
/// hides text, and not long enough to push the rest out of sight.
fn reason(words: &str) -> Option<String> {
    let hidden = |c: char| {
        matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{ffff}' | '\u{e0000}'..='\u{e0fff}')
    };
    let line: String = words
        .chars()
        .filter(|c| !hidden(*c))
        // The question puts them between these marks.
        .map(|c| {
            if c.is_control() || matches!(c, '“' | '”') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = line.chars().take(REASON).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    (!short.is_empty()).then_some(short)
}

/// `activate` with a reason. `asks_for_front` refuses it from a planner that
/// may not take over.
pub(super) fn explained(action: &Value) -> bool {
    let mut plain = action.clone();
    let why = plain.as_object_mut().and_then(|fields| fields.remove("why"));
    why.is_some_and(|why| why.as_str().is_some_and(|why| why.len() <= 2048))
        && plain["kind"] == "activate"
        && valid_action(&plain)
}

impl Planner {
    /// The session says so, from the worker and the mode of the task.
    pub(in crate::native_agent) fn allow_takeover(&mut self) {
        self.takeover.allowed = self.background && !self.remote;
    }

    /// The window of the takeover just proposed is in front.
    pub(in crate::native_agent) fn go_ahead(&mut self, app: &str) {
        if self.background {
            let editor = std::mem::replace(&mut self.background_editor, visual::Editor::Off);
            self.takeover.ahead = Some((app.into(), self.background_gestures, editor));
            (self.background, self.background_gestures) = (false, false);
        }
    }

    pub(in crate::native_agent) fn go_behind(&mut self) {
        if let Some((_, gestures, editor)) = self.takeover.ahead.take() {
            (self.background, self.background_gestures, self.background_editor) = (true, gestures, editor);
        }
    }

    /// Why the model wants the front, in its own words.
    pub(in crate::native_agent) fn takeover_reason(&self) -> Option<&str> {
        self.takeover.why.as_deref()
    }

    /// Whether the answer asks for the front, after a look at the window behind.
    /// In front it may name this app only, which is there already.
    pub(super) fn asks_for_front(&mut self, turn: &mut Turn, looked: bool) -> Result<bool, &'static str> {
        let Turn::Action(action) = turn else { return Ok(false) };
        let why = action.as_object_mut().and_then(|fields| fields.remove("why"));
        if let Some((app, ..)) = &self.takeover.ahead {
            let known = !matches!(action["kind"].as_str(), Some("open" | "list_apps"));
            let wrong = why.is_some() && action["kind"] != "activate";
            if !known || wrong || action["app"].as_str() != Some(&**app) {
                return Err(INVALID);
            }
            if action["kind"] == "activate" {
                *action = self.conversation.look(&action["app"]);
            }
            return Ok(false);
        }
        if !self.takeover.allowed || action["kind"] != "activate" {
            return if why.is_some() { Err(INVALID) } else { Ok(false) };
        }
        let last = self.conversation.history.back().filter(|step| !restart::lost(step));
        let same = last.is_some_and(|step| step["action"]["kind"] == "read" && step["action"]["app"] == action["app"]);
        if !looked || !same {
            return Err(READ_FIRST);
        }
        self.takeover.why = why.as_ref().and_then(Value::as_str).and_then(reason);
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
