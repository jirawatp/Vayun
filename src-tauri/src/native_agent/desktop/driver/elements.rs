//! Reads the controls of one bound window from the driver, proves that a
//! control is still the listed one, and asks for one action on it. The driver
//! compares name, role and place with its own list directly before the action.
//!
//! A refusal of one of these requests is an ordinary answer: nothing happened
//! and the connection stays. Everything else ends it, as with other requests.
use super::super::super::input_monitor;
use super::super::{
    elements::{Act, Mark, DEPTH, ROWS, VALUE},
    UNANSWERED,
};
use super::{
    check_cancel, confirmed, json, token, Access, Arc, AtomicBool, Driver, Guard, Result, Value, WriteGuard, UNKNOWN,
};

const CAPABILITY: &str = "nativeElementsV1";
const CHANGED: &str = "The control or its window changed since the read. Read again. No input was sent.";
const UNABLE: &str = "The app does not accept this input for this control now. Read again. No input was sent.";
const SILENT: &str = "The app did not answer about this control. Read again. No input was sent.";
/// Shorter than the wait for the answer, so that the driver says itself that
/// an app does not answer and can go on.
pub(super) const PATIENCE: u64 = 5_000;

pub(super) fn offered(hello: &Value) -> bool {
    hello["capabilities"]
        .as_array()
        .is_some_and(|names| names.iter().any(|name| name == CAPABILITY))
}

fn about_controls(method: &str, params: &Value) -> bool {
    match method {
        "elements" => true,
        "begin" => params["intent"]["kind"] == "element",
        "execute" => params["command"]["kind"] == "element_action",
        _ => false,
    }
}

/// Why the driver refused, if that ends nothing but this one request.
pub(super) fn declined(method: &str, controls: bool, error: &Value) -> Option<&'static str> {
    // An action that could have reached the app is never an ordinary answer.
    if !controls || error["effect"] != "none" {
        return None;
    }
    match error["code"].as_str()? {
        "stale_target" | "snapshot_expired" => Some(CHANGED),
        "input_unavailable" | "unsupported_operation" => Some(UNABLE),
        "observation_unavailable" => Some(SILENT),
        // The app took too long to list. It can still be read as a picture.
        "deadline_exceeded" if method == "elements" => Some(SILENT),
        _ => None,
    }
}

pub(super) fn watched(method: &str, params: &Value) -> bool {
    about_controls(method, params)
}

/// The window itself, never a picture of it or one node in it.
fn window(target: &Value, session: Option<&str>) -> bool {
    target.as_object().is_some_and(|fields| fields.len() == 6)
        && ["session", "instance", "rootWindow", "surface"]
            .iter()
            .all(|key| token(&target[*key]).is_ok())
        && ["node", "capture"]
            .iter()
            .all(|key| target.get(*key).is_some_and(Value::is_null))
        && session.is_none_or(|session| target["session"] == session)
}

fn list(target: &Value, operation: &str) -> Value {
    json!({"operation":operation, "target":target,
        "read":{"maxElements":ROWS, "maxDepth":DEPTH, "maxText":VALUE, "offscreen":false}})
}

/// The one read of controls that a session without input may send.
pub(super) fn reads(params: &Value) -> bool {
    window(&params["target"], None)
        && token(&params["operation"]).is_ok_and(|operation| *params == list(&params["target"], operation))
}

fn wanted(mark: &Mark, act: Option<Act>, focused: bool) -> Value {
    let mut parameters = json!({"snapshot":mark.snapshot, "element":mark.element, "rect":mark.rect,
        "action":act.map_or("prove", Act::name)});
    if focused {
        parameters["focused"] = json!(true);
    }
    json!({"kind":"element", "parameters":parameters})
}

pub(super) fn command(target: &Value, operation: &str) -> Value {
    json!({"operation":operation, "step":1,
        "command":{"kind":"element_action", "primitiveId":"element", "target":target, "foreground":false}})
}

/// Only the actions this app asks for, on the bound window of this session.
pub(super) fn begins(session: &str, params: &Value) -> bool {
    const ACTIONS: [&str; 5] = ["prove", "invoke", "toggle", "select", "expand"];
    let intent = &params["intent"];
    let fields = |value: &Value, count: usize| value.as_object().is_some_and(|fields| fields.len() == count);
    fields(params, 3)
        && params["mode"] == "write"
        && window(&params["target"], Some(session))
        && fields(intent, 2)
        && intent["kind"] == "element"
        && fields(&intent["parameters"], 4)
        && intent["parameters"]["snapshot"].is_string()
        && intent["parameters"]["element"].is_u64()
        && intent["parameters"]["rect"].is_array()
        && ACTIONS.iter().any(|act| intent["parameters"]["action"] == *act)
}

/// The app got the action and did not answer, and the driver is done with it.
fn unanswered(reply: &Value, target: &Value, act: Act) -> bool {
    reply["target"] == *target
        && reply["dispatch"] == "unknown"
        && reply["errorCode"] == "execution_unknown"
        && reply["cleanup"] == "complete"
        && reply["action"] == act.name()
}

/// What came of an action that the app got.
pub(in crate::native_agent::desktop) struct Acted {
    /// The control now shows what was asked for.
    pub(in crate::native_agent::desktop) confirmed: bool,
    /// Another window came to the front. `None`: nobody knows.
    pub(super) front: Option<bool>,
}

impl Driver {
    pub(in crate::native_agent::desktop) fn lists(&self) -> bool {
        self.elements
    }

    /// The controls of one bound window, or `None` if it has no list to give.
    pub(in crate::native_agent::desktop) fn controls(
        &mut self,
        target: &Value,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Option<Value>> {
        if !self.elements || !self.access.may_list() {
            return Ok(None);
        }
        let operation = self.begin(target, None, cancel)?;
        let reply = self.call("elements", list(target, &operation), None, cancel);
        if self.retired {
            return reply.map(|_| None);
        }
        self.finish(&operation, cancel)?;
        Ok(reply.ok())
    }

    /// An error means that no input may follow. Nothing changes in the app.
    pub(in crate::native_agent::desktop) fn prove(
        &mut self,
        target: &Value,
        mark: &Mark,
        focused: bool,
        cancel: &Arc<AtomicBool>,
    ) -> Result<()> {
        let operation = self.begin(target, Some(wanted(mark, None, focused)), cancel)?;
        self.finish(&operation, cancel)
    }

    /// In the window in front.
    pub(in crate::native_agent::desktop) fn act(
        &mut self,
        target: &Value,
        mark: &Mark,
        act: Act,
        guard: Guard,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Acted> {
        if self.access != Access::Foreground {
            return Err(UNABLE);
        }
        guard.check()?;
        self.once(target, mark, act, |_| WriteGuard::Foreground(Box::new(guard)), cancel)
    }

    pub(super) fn once(
        &mut self,
        target: &Value,
        mark: &Mark,
        act: Act,
        guard: impl FnOnce(&str) -> WriteGuard,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Acted> {
        let operation = self.begin(target, Some(wanted(mark, Some(act), false)), cancel)?;
        if let Err(reason) = input_monitor::still_quiet() {
            self.finish(&operation, cancel)?;
            return Err(reason);
        }
        if let Err(reason) = check_cancel(cancel).and_then(|()| input_monitor::before_dispatch()) {
            self.retired = true;
            return Err(reason);
        }
        // Windows hands it over without any input of the desktop, so the
        // person's own mouse and keyboard stay watched all the time.
        input_monitor::dispatching();
        let guard = guard(&operation);
        let reply = match self.call("execute", command(target, &operation), Some(guard), cancel) {
            Ok(reply) => reply,
            Err(reason) if self.retired => return Err(super::outcome(reason)),
            Err(reason) => {
                input_monitor::withheld();
                self.finish(&operation, cancel)?;
                return Err(reason);
            }
        };
        self.finish(&operation, cancel).map_err(|_| UNKNOWN)?;
        if reply["target"] == *target && reply["dispatch"] == "notDispatched" && reply["cleanup"] == "complete" {
            input_monitor::withheld();
            return Err(UNABLE);
        }
        if unanswered(&reply, target, act) {
            return Err(UNANSWERED);
        }
        if !confirmed(&reply, target) || reply["action"] != act.name() {
            self.retired = true;
            return Err(UNKNOWN);
        }
        Ok(Acted {
            confirmed: reply["confirmation"] == "confirmed",
            front: reply["foregroundChanged"].as_bool(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Value {
        json!({"session":"s","instance":"i","rootWindow":"w","surface":"a","node":null,"capture":null})
    }

    fn mark() -> Mark {
        Mark {
            snapshot: "elements:1".into(),
            element: 3,
            rect: [1, 2, 3, 4],
        }
    }

    #[test]
    fn a_session_without_input_can_only_send_the_one_bounded_read() {
        assert!(reads(&list(&target(), "op")));
        for (path, value) in [
            ("/read/offscreen", json!(true)),
            ("/read/maxElements", json!(ROWS + 1)),
            ("/target/capture", json!("c")),
            ("/target/node", json!("n")),
            ("/target/surface", Value::Null),
            ("/operation", Value::Null),
        ] {
            let mut other = list(&target(), "op");
            *other.pointer_mut(path).unwrap() = value;
            assert!(!reads(&other), "{path}");
        }
        let mut more = list(&target(), "op");
        more["read"]["raw"] = json!(true);
        assert!(!reads(&more));
        assert!(!reads(
            &json!({"operation":"op","target":{"session":"s","global":true},"read":{}})
        ));
    }

    #[test]
    fn a_covered_window_gets_only_named_actions_bound_to_their_place() {
        let begin = |act| json!({"mode":"write","target":target(),"intent":wanted(&mark(), act, false)});
        for act in [
            None,
            Some(Act::Invoke),
            Some(Act::Toggle),
            Some(Act::Select),
            Some(Act::Expand),
        ] {
            assert!(begins("s", &begin(act)));
            assert!(!begins("other", &begin(act)));
        }
        // The keyboard focus belongs to the window in front.
        assert!(!begins("s", &begin(Some(Act::Focus))));
        for (path, value) in [
            ("/intent/parameters/action", json!("set_value")),
            ("/intent/parameters/action", json!("scroll_into_view")),
            ("/intent/parameters/rect", Value::Null),
            ("/target/capture", json!("c")),
            ("/mode", json!("read")),
            ("/intent/kind", json!("click")),
        ] {
            let mut other = begin(Some(Act::Invoke));
            *other.pointer_mut(path).unwrap() = value;
            assert!(!begins("s", &other), "{path}");
        }
        let mut unbound = begin(Some(Act::Invoke));
        unbound["intent"]["parameters"].as_object_mut().unwrap().remove("rect");
        assert!(!begins("s", &unbound));
    }

    #[test]
    fn only_a_refusal_before_the_app_was_reached_keeps_the_driver() {
        let error = |code: &str, effect: &str| json!({"code":code,"effect":effect});
        assert_eq!(declined("begin", true, &error("stale_target", "none")), Some(CHANGED));
        assert_eq!(
            declined("execute", true, &error("input_unavailable", "none")),
            Some(UNABLE)
        );
        assert_eq!(
            declined("elements", true, &error("deadline_exceeded", "none")),
            Some(SILENT)
        );
        for (method, controls, code, effect) in [
            ("execute", true, "stale_target", "possible"),
            ("execute", true, "execution_unknown", "none"),
            ("execute", true, "deadline_exceeded", "none"),
            ("elements", true, "cancelled", "none"),
            ("begin", false, "stale_target", "none"),
        ] {
            assert_eq!(declined(method, controls, &error(code, effect)), None, "{code}");
        }
        assert_eq!(declined("begin", true, &Value::Null), None);
        let click = json!({"intent":{"kind":"click"}});
        assert!(!watched("begin", &click) && !watched("capture", &click) && !watched("finish", &click));
    }
}
