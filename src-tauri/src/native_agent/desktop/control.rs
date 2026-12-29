//! An approved input to a control that the last read numbered: which way it
//! takes, and what is proved again directly before it. The list and its rules
//! are in elements.rs, the requests in driver/elements.rs.
use super::{
    elements::{Act, Aim, List, Mark, Way},
    win32::{Foreground, Guard, CHANGED},
    Arc, AtomicBool, Desktop, Driver, Image, Observation, Result, SENT, STALE,
};
use crate::native_agent::input_monitor;
use serde_json::{json, Value};

const LOST: &str = "The control did not keep the keyboard focus. Nothing was typed. Read the window again.";
const SHOWN: &str = "Windows reports that the control now has the requested state.";

/// Where an input goes, besides its window.
pub(super) enum Place {
    /// A pixel, or whatever has the keyboard focus.
    Free,
    /// A recognized line. The focused control has to be under it.
    Line([i32; 2]),
    Control(Mark, Way),
}

impl Observation {
    pub(super) fn aim(&self, data: &Value) -> Result<Option<Aim>> {
        Image::fresh(self.captured)?;
        if self.app.is_none() || self.app.as_deref() != data["app"].as_str() {
            return Err(STALE);
        }
        self.controls
            .as_ref()
            .map(|list| list.aim(data, &self.image))
            .transpose()
    }
}

/// Right before the keyboard writes: the control is the same one, and what is
/// written goes into it.
pub(super) fn holds(driver: &mut Driver, target: &Value, place: &Place, cancel: &Arc<AtomicBool>) -> Result<()> {
    match place {
        Place::Control(mark, Way::Keys { .. }) => driver.prove(target, mark, true, cancel),
        _ => Ok(()),
    }
}

/// Moves the keyboard focus to the control, as the question said. The guard
/// that comes back is for the same window with its new focus.
pub(super) fn focus(
    driver: &mut Driver,
    target: &Value,
    mark: &Mark,
    guard: Guard,
    cancel: &Arc<AtomicBool>,
) -> Result<Guard> {
    let window = guard.window.clone();
    let captured = guard.captured();
    driver.act(target, mark, Act::Focus, guard, cancel)?;
    // Nothing was typed, and to ask for the focus again changes nothing more.
    input_monitor::withheld();
    let now = Foreground::get()?;
    if !window.same_document(&now) {
        return Err(CHANGED);
    }
    driver.prove(target, mark, true, cancel).map_err(|_| LOST)?;
    Guard::arm(now, captured, cancel)
}

impl Desktop {
    /// The controls of a window that was just captured. `None` if it names
    /// nothing in it: then its text has to be recognized in the picture.
    pub(super) fn list(&mut self, binding: &Value, cancel: &Arc<AtomicBool>) -> Result<Option<List>> {
        let driver = self.driver.as_mut().ok_or(STALE)?;
        let reply = driver.controls(binding, cancel)?;
        let mut list = reply.and_then(|reply| List::read(&reply, binding)).filter(List::usable);
        if let Some(list) = &mut list {
            self.warned.keep(binding, list);
        }
        Ok(list)
    }

    /// Windows hands the action to the app. There is no pointer and no key, so
    /// the driver's proof of the control replaces the comparison of pixels.
    pub(super) fn act(
        &mut self,
        seen: Observation,
        (mark, act): (&Mark, Act),
        cancel: &Arc<AtomicBool>,
    ) -> Result<Vec<Value>> {
        Image::fresh(seen.captured)?;
        let private = self.shared.is_some();
        let driver = self.driver.as_mut().ok_or(STALE)?;
        let guard = Guard::arm(seen.window, seen.captured, cancel)?;
        let target = driver.resolve(&guard.window, seen.app.as_deref(), private, cancel)?;
        if target != seen.binding {
            return Err("The window binding changed since the approved read. Read it again.");
        }
        guard.check_window()?;
        let acted = driver.act(&target, mark, act, guard, cancel)?;
        let text = if acted.confirmed {
            format!("{SENT} {SHOWN}")
        } else {
            SENT.to_owned()
        };
        Ok(vec![json!({"type":"text","text":text})])
    }
}
