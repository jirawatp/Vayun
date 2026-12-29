//! The one door to the accessibility interfaces of other programs. Asking
//! through them can make a program build a tree of its controls, and gives
//! text that is not in any picture. With **Visible pixels only** the door is
//! closed for the whole life of a session.
//!
//! Every function that makes such a call takes a `Pass`, and only an open door
//! gives one. A test records and refuses the calls here (`record`), and
//! another one looks for calls in the source that do not come through the
//! door.

/// Set once, when a session starts. Nothing opens a closed door again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Door {
    Open,
    Closed,
}

/// The calls there are.
#[cfg(any(test, windows))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Call {
    /// Whether the control with the keyboard focus hides its text.
    Focus,
    /// The controls of a window, or an action on one of them.
    Tree,
    /// `WM_GETOBJECT`, sent to one control.
    Object,
}

/// Permission for one call. It cannot be copied or made anywhere else.
#[cfg(any(test, windows))]
#[must_use]
pub(crate) struct Pass(());

impl Door {
    pub(crate) const fn new(pixels_only: bool) -> Self {
        if pixels_only {
            Self::Closed
        } else {
            Self::Open
        }
    }

    pub(crate) const fn closed(self) -> bool {
        matches!(self, Self::Closed)
    }

    /// `None`: do without the answer, or refuse the step.
    #[cfg(any(test, windows))]
    pub(crate) fn pass(self, call: Call) -> Option<Pass> {
        if self.closed() {
            return None;
        }
        #[cfg(test)]
        if record::took(call) {
            return None;
        }
        let _ = call;
        Some(Pass(()))
    }
}

#[cfg(test)]
pub(crate) mod record;
#[cfg(test)]
mod tests;
