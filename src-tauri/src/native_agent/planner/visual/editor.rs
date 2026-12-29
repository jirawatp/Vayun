//! The edit limit is independent of the short conversation history. Spend a
//! slot at proposal time. Revocation cannot make a previous attempt reusable.
//! Only the desktop's word that an edit never began gives its slot back.
use super::{editor_input, eligible_edit, Invocation, Value, EDITOR_RULES, GESTURE_RULES};
use crate::native_agent::background_drive;
use ring::digest::{digest, Context, SHA256};
use std::{borrow::Cow, collections::VecDeque};

const LIMIT: usize = 3;
type Fingerprint = [u8; 32];

#[derive(PartialEq, Eq)]
pub(in crate::native_agent::planner) enum Editor {
    Off,
    Available,
    Spent,
    Multiple(Box<Budget>),
}

// Only the two multi-edit profiles allocate this state. Keep neither field
// text nor images here. The desktop independently pins the window and checks
// its focused receiver for every input.
#[derive(Default, PartialEq, Eq)]
pub(in crate::native_agent::planner) struct Budget {
    app: Fingerprint,
    attempts: [Fingerprint; LIMIT],
    used: usize,
    pending: bool,
}

fn identity(action: &Value) -> Option<(Fingerprint, Fingerprint)> {
    if !background_drive::canonical_edit(action) {
        return None;
    }
    let app = digest(&SHA256, action["app"].as_str()?.as_bytes());
    let mut attempt = Context::new(&SHA256);
    attempt.update(action["kind"].as_str()?.as_bytes());
    attempt.update(&[0]);
    attempt.update(action["text"].as_str()?.as_bytes());
    Some((
        app.as_ref().try_into().ok()?,
        attempt.finish().as_ref().try_into().ok()?,
    ))
}

impl Editor {
    pub(in crate::native_agent::planner) fn new(config: &Invocation) -> Self {
        if background_drive::multi_editor(config) {
            Self::Multiple(Box::default())
        } else if background_drive::planner_editor(config) {
            Self::Available
        } else {
            Self::Off
        }
    }

    pub(super) fn rules(&self) -> Cow<'static, str> {
        match self {
            Self::Available => Cow::Borrowed(EDITOR_RULES),
            Self::Multiple(_) if self.left() > 0 => {
                let left = self.left();
                let limit = format!(
                    "Remaining distinct edits for this task: {left}. Propose only one per approved image. \
                     Use exact key names and type only a literal substring of the task."
                );
                Cow::Owned(EDITOR_RULES.replacen("At most one edit for this entire task.", &limit, 1))
            }
            _ => Cow::Borrowed(GESTURE_RULES),
        }
    }

    /// Edits that may still be proposed.
    pub(in crate::native_agent::planner) fn left(&self) -> usize {
        match self {
            Self::Available => 1,
            Self::Multiple(b) if !b.pending => LIMIT - b.used,
            _ => 0,
        }
    }

    pub(in crate::native_agent::planner) fn reserve(
        &mut self,
        action: &Value,
        history: &VecDeque<Value>,
        size: Option<[u32; 2]>,
        remaining: usize,
        goal: &str,
    ) -> bool {
        eligible_edit(action, history, size) && self.spend(action, remaining, goal)
    }

    /// The caller has checked that the model saw the window just now.
    pub(in crate::native_agent::planner) fn spend(&mut self, action: &Value, remaining: usize, goal: &str) -> bool {
        match self {
            Self::Available => *self = Self::Spent,
            Self::Multiple(b) if !b.pending && b.used < LIMIT && remaining >= 3 => {
                let Some((app, attempt)) = identity(action) else {
                    return false;
                };
                if (b.used > 0 && app != b.app)
                    || b.attempts[..b.used].contains(&attempt)
                    || (action["kind"] == "type" && !action["text"].as_str().is_some_and(|s| goal.contains(s)))
                {
                    return false;
                }
                b.app = app;
                b.attempts[b.used] = attempt;
                b.used += 1;
                b.pending = true;
            }
            _ => return false,
        }
        true
    }

    // Only the exact pending input may transition to the verification read.
    // A pause that replaces an unexecuted edit with a read leaves it pending,
    // permanently disabling further edits. That path never refunds a slot.
    pub(in crate::native_agent::planner) fn verify(&mut self, action: &Value) -> bool {
        if !editor_input(action) {
            return false;
        }
        match self {
            Self::Spent => true,
            Self::Multiple(b) if b.pending => {
                let Some((app, attempt)) = identity(action) else {
                    return false;
                };
                if app != b.app || b.attempts[..b.used].last() != Some(&attempt) {
                    return false;
                }
                b.pending = false;
                true
            }
            _ => false,
        }
    }

    /// The desktop refused this very edit before its first character. It still
    /// needs a new look and a new question.
    pub(in crate::native_agent::planner) fn never_began(&mut self, action: &Value) {
        match self {
            Self::Spent => *self = Self::Available,
            Self::Multiple(b) if b.pending => {
                let last = b.attempts[..b.used].last().copied();
                if identity(action).is_some_and(|(app, attempt)| app == b.app && last == Some(attempt)) {
                    b.used -= 1;
                    b.pending = false;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
