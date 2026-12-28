//! The elements of one window through UI Automation: a numbered list of its
//! controls, and actions on one of them. An action names the list and the
//! number the person approved, and runs only if the element is still the same
//! one with the same name. No action uses the desktop's mouse or keyboard.
//!
//! `tree` is what a window is made of, `reader` lists and proves, `worker` is
//! the thread that may hang, and `uia` asks Windows.
//!
//! Text of a password field is never read, and it cannot be set.
#[cfg(test)]
mod fake;
#[cfg(all(test, windows, feature = "native-runtime"))]
mod planted;
mod reader;
#[cfg(test)]
mod tests;
mod tree;
#[cfg(all(windows, feature = "native-runtime"))]
mod uia;
mod worker;

use super::{
    directory::binding::Binding,
    request::Request,
    screen::{require_awake, require_interactive},
    session::{Context, WriteOperation},
    wire::{fields, flag, integer, text, Code, Dispatch, Effect, Failure, Receipt, Result},
};
use crate::accessibility::{Call, Pass};
use reader::{Limits, Wanted};
use serde_json::{json, Map, Value};
use std::sync::Arc;
use tree::Action;
use worker::{Open, Worker};

/// Names the client can look for in `hello`.
pub(super) const CAPABILITIES: &[&str] = &["nativeElementsV1"];

/// What `begin` and `execute` call an action on an element.
pub(super) const KIND: &str = "element";
pub(super) const UNIT: &str = "element_action";
/// The one thing `execute` can name: the action that `begin` was given.
pub(super) const PRIMITIVE: &str = "element";

/// An action that changes nothing: `begin` proves that the element is still
/// the listed one, for an input that takes another way. It has no `execute`.
const PROOF: &str = "prove";

/// Characters `set_value` accepts.
const VALUE: usize = 10_000;

/// What this part keeps between requests: the thread that knows the lists.
pub(crate) struct State(Worker);

impl Default for State {
    fn default() -> Self {
        #[cfg(all(windows, feature = "native-runtime", not(test)))]
        let open: Arc<Open> = Arc::new(uia::open);
        #[cfg(all(windows, feature = "native-runtime", test))]
        let open: Arc<Open> = Arc::new(planted::open);
        #[cfg(not(all(windows, feature = "native-runtime")))]
        let open: Arc<Open> = Arc::new(|| Err(Failure::unsupported("there is no UI Automation here")));
        Self(Worker::new(open))
    }
}

fn pass(cx: &Context) -> Result<Pass> {
    cx.door.pass(Call::Tree).ok_or(Failure::new(
        Code::PermissionRequired,
        "this session does not ask programs for their controls",
    ))
}

/// Older queries of the protocol. The client asks none of them.
pub(super) fn query(_kind: &str) -> Result<Value> {
    Err(Failure::unsupported("this driver answers no element queries"))
}

/// Lists the elements of a bound window. Nothing in it changes.
pub(super) fn read(cx: &mut Context, binding: &Binding, query: &Value, request: &Request) -> Result<Value> {
    let query = fields(query, &["maxElements", "maxDepth", "maxText", "offscreen"], &[])?;
    let limits = Limits {
        elements: integer(query, "maxElements", 1, 2000)? as usize,
        depth: integer(query, "maxDepth", 0, 128)? as u32,
        text: integer(query, "maxText", 0, 20_000)? as usize,
        offscreen: flag(query, "offscreen")?,
    };
    let window = cx.windows.resolve(binding)?;
    require_interactive(&*cx.desktop, request)?;
    // Right after an input the window would still show its old state.
    cx.last_input.settle(request)?;
    let own = window.clone();
    let pass = pass(cx)?;
    let reply = cx
        .elements
        .0
        .ask(pass, request, move |inside, request, _| {
            inside.read(&own, &limits, request)
        })
        .unwrap_or_else(|lost| Err(lost.failure))?;
    require_interactive(&*cx.desktop, request)?;
    window.validate()?;
    Ok(reply)
}

fn wanted(parameters: &Map<String, Value>) -> Result<Wanted> {
    let action = match text(parameters, "action")? {
        PROOF => None,
        name => Some(Action::parse(name).ok_or(Failure::unsupported("there is no such action"))?),
    };
    let allowed = |key: &String| match key.as_str() {
        "snapshot" | "element" | "action" | "rect" => true,
        "value" => action == Some(Action::SetValue),
        "focused" => action.is_none(),
        _ => false,
    };
    if !parameters.keys().all(allowed) || (action == Some(Action::SetValue)) != parameters.contains_key("value") {
        return Err(Failure::invalid("invalid element action fields"));
    }
    // An empty value is fine: it clears the field.
    let value = match parameters.get("value") {
        Some(value) => Some(
            value
                .as_str()
                .filter(|value| value.chars().count() <= VALUE && !value.contains('\0'))
                .ok_or(Failure::invalid("the value is not a text or too long"))?
                .to_owned(),
        ),
        None => None,
    };
    Ok(Wanted {
        snapshot: text(parameters, "snapshot")?.to_owned(),
        element: integer(parameters, "element", 0, u64::from(u32::MAX))? as u32,
        action,
        value,
        rect: parameters.get("rect").map(place).transpose()?,
        focused: match parameters.get("focused") {
            Some(focused) => focused.as_bool().ok_or(Failure::invalid("focused is not a flag"))?,
            None => false,
        },
    })
}

/// Left, top, width and height, as a list gives them.
fn place(rect: &Value) -> Result<[i32; 4]> {
    let numbers = rect.as_array().filter(|numbers| numbers.len() == 4);
    let mut place = [0; 4];
    for (side, number) in place
        .iter_mut()
        .zip(numbers.ok_or(Failure::invalid("the place has not four numbers"))?)
    {
        *side = number
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .ok_or(Failure::invalid("the place has not four numbers"))?;
    }
    Ok(place)
}

struct Step {
    binding: Binding,
    wanted: Arc<Wanted>,
    /// A call that reached the program has not come back.
    outstanding: bool,
}

/// Prepares one approved action. Nothing is changed here.
pub(super) fn begin(
    cx: &mut Context,
    binding: &Binding,
    parameters: &Map<String, Value>,
    request: &Request,
) -> Result<Box<dyn WriteOperation>> {
    let wanted = Arc::new(wanted(parameters)?);
    let window = cx.windows.resolve(binding)?;
    require_interactive(&*cx.desktop, request)?;
    require_awake(&*cx.desktop)?;
    let own = wanted.clone();
    let pass = pass(cx)?;
    cx.elements
        .0
        .ask(pass, request, move |inside, request, _| {
            inside.check(&window, &own, request)
        })
        .unwrap_or_else(|lost| Err(lost.failure))?;
    Ok(Box::new(Step {
        binding: binding.clone(),
        wanted,
        outstanding: false,
    }))
}

impl WriteOperation for Step {
    fn execute(&mut self, cx: &mut Context, request: &Request) -> Result<Receipt> {
        let window = cx.windows.resolve(&self.binding)?;
        require_interactive(&*cx.desktop, request)?;
        require_awake(&*cx.desktop)?;
        let wanted = self.wanted.clone();
        let pass = pass(cx)?;
        let answer = cx.elements.0.ask(pass, request, move |inside, request, gate| {
            inside.act(&window, &wanted, request, gate)
        });
        // It could still happen later. Only the end of this process is an end.
        self.outstanding = answer.as_ref().is_err_and(|lost| lost.acting);
        if self.outstanding || request.effect() != Effect::None {
            cx.last_input.note(request);
        }
        let acted = match answer {
            Ok(acted) => acted?,
            Err(lost) if lost.acting => return Err(lost.failure.with_effect(Effect::Possible)),
            Err(lost) => return Err(lost.failure),
        };
        let mut extra = Map::new();
        extra.insert("action".into(), self.wanted.action.map_or(PROOF, Action::name).into());
        extra.insert("element".into(), acted.element);
        extra.insert("foregroundChanged".into(), json!(acted.front_changed));
        if acted.confirmed {
            extra.insert("confirmation".into(), "confirmed".into());
        }
        extra.insert(
            "detail".into(),
            match (acted.dispatch, acted.confirmed) {
                (Dispatch::Dispatched, true) => "The element now shows what was asked for.",
                _ => "The program took the action. What it did with it was not verified.",
            }
            .into(),
        );
        Ok(Receipt {
            dispatch: acted.dispatch,
            clean: true,
            error: acted.error,
            extra,
        })
    }

    fn finish(self: Box<Self>, _cx: &mut Context) -> bool {
        !self.outstanding
    }
}
