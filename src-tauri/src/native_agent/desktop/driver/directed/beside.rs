//! Input for a covered window while the person goes on working. Their mouse and
//! keyboard pause nothing then, so the counter of the desktop proves nothing.
//! The window does: the same one, in its place, with the same picture and focus,
//! and nobody works in it.
use super::*;

pub(in crate::native_agent::desktop) const BESIDE: &str =
    "You use this window, or it changed since the read. Read again. No input was sent.";

/// All that a person can change while they work in another window.
const THEIRS: [&str; 7] = [
    "keyboardFocus",
    "cursor",
    "targetOrder",
    "clipboard",
    "inputActivity",
    "capture",
    "cursorClip",
];

impl Directed {
    /// Asked right before the first event. After it the input itself can move
    /// the focus inside the window.
    pub(super) fn untouched(&self) -> Result<()> {
        if !self.beside {
            return Ok(());
        }
        let calm = self.focus.is_some() && self.window.focus().ok() == self.focus && !self.window.pressed();
        calm.then_some(()).ok_or(BESIDE)
    }

    /// The reason for a window that is not as it was read.
    pub(super) fn changed(&self, reason: &'static str) -> &'static str {
        if self.beside {
            BESIDE
        } else {
            reason
        }
    }
}

/// The driver looked for itself and sent nothing. Its session goes on, so the
/// same window can be read again.
pub(in crate::native_agent::desktop::driver) fn declined(error: &Value) -> Option<&'static str> {
    (error["effect"] == "none"
        && matches!(
            error["code"].as_str(),
            Some("stale_target" | "snapshot_expired" | "input_unavailable")
        ))
    .then_some(BESIDE)
}

/// The receipt without what the person did meanwhile, and only if the driver
/// saw input of theirs. What is left still has to pass every other check: the
/// window never came forward, and nothing went to the whole desktop.
pub(super) fn without_the_person(mut reply: Value) -> Value {
    let impact = &mut reply["impact"];
    if impact["desktopChanges"]["inputActivity"] != "yes" {
        return reply;
    }
    let settle = |value: Option<&mut Value>, calm: &str| {
        if let Some(value) = value.filter(|value| **value != "no" && value.is_string()) {
            *value = calm.into();
        }
    };
    for key in THEIRS {
        settle(impact["desktopChanges"].get_mut(key), "no");
    }
    settle(impact.get_mut("foregroundChanged"), "no");
    if matches!(impact["foregroundRestoration"].as_str(), Some("retained" | "unknown")) {
        impact["foregroundRestoration"] = "notNeeded".into();
    }
    let looks = impact.get_mut("observations").and_then(Value::as_array_mut);
    let mut stamp = None;
    for look in looks.into_iter().flatten() {
        // Between two windows none is in front. `target` stays and is refused.
        if look["foreground"] == "unknown" {
            look["foreground"] = "other".into();
        }
        if look["focusKnown"] == false {
            look["focusKnown"] = true.into();
        }
        // Windows counts each change of the window in front.
        if look["activations"].is_u64() {
            look["activations"] = stamp.get_or_insert_with(|| look["activations"].clone()).clone();
        }
    }
    reply
}
