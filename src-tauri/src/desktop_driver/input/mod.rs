//! Input through the desktop's own cursor and keyboard, for the window that
//! is in the foreground. It never brings a window there.
//!
//! | Module     | Job                                                      |
//! | ---------- | -------------------------------------------------------- |
//! | `keys`     | the names of keys                                        |
//! | `eyes`     | what must be true directly before input                  |
//! | `send`     | the only sender, which also gives back what it pressed   |
//! | `pointer`  | click, wheel and drag                                    |
//! | `keyboard` | a key and text                                           |
//! | `system`   | what this area asks of Windows; `win32` is the real one  |
mod eyes;
#[cfg(test)]
mod fake;
mod keyboard;
mod keys;
mod pointer;
mod send;
mod system;
#[cfg(all(windows, feature = "native-runtime"))]
mod win32;

use super::{
    request::Request,
    session::{Context, WriteOperation},
    wire::{Failure, Receipt, Result},
};
use eyes::Eyes;
use send::Hands;
use serde_json::{Map, Value};
use std::rc::Rc;
use system::System;

/// Names the client looks for in `hello`.
pub(super) const CAPABILITIES: &[&str] = &[
    "nativeGlobalWindowClickV1",
    "nativeGlobalInputIntentsV1",
    "nativeGlobalInput:click",
    "nativeGlobalInput:scroll",
    "nativeGlobalInput:drag",
    "nativeGlobalInput:insert",
    "nativeGlobalInput:key",
];

/// What this part keeps between operations.
pub(crate) struct State {
    system: Rc<dyn System>,
    /// Ours, not the person's: noticing theirs would need an input hook.
    pressed: Option<pointer::Press>,
}

impl State {
    fn new(system: Rc<dyn System>) -> Self {
        Self { system, pressed: None }
    }
}

impl Default for State {
    fn default() -> Self {
        #[cfg(all(windows, feature = "native-runtime"))]
        return Self::new(Rc::new(win32::Live));
        // Only tests get here. Their desktop has no window in front.
        #[cfg(all(test, not(all(windows, feature = "native-runtime"))))]
        Self::new(Rc::new(fake::Fake::new(super::request::fake::Manual::new())))
    }
}

/// One approved input that was checked and waits for its `execute`.
trait Act {
    /// Repeats every check and sends. Stops at the first doubt. `Hands` gives
    /// back whatever is still pressed then.
    fn run(&mut self, cx: &mut Context, eyes: &Eyes, hands: &mut Hands, request: &Request) -> Result<()>;
}

struct Operation {
    act: Option<Box<dyn Act>>,
    eyes: Eyes,
    clean: bool,
}

impl WriteOperation for Operation {
    fn execute(&mut self, cx: &mut Context, request: &Request) -> Result<Receipt> {
        let mut act = self
            .act
            .take()
            .ok_or(Failure::invalid("the approved input was already used"))?;
        // Stays so if anything below panics: `Hands` releases then as well,
        // but nobody can say how far it came.
        self.clean = false;
        let mut hands = Hands::new(self.eyes.system.clone(), cx.last_input.clone());
        let result = act.run(cx, &self.eyes, &mut hands, request);
        let receipt = hands.receipt(result);
        self.clean = receipt.as_ref().map_or(true, |receipt| receipt.clean);
        receipt
    }

    fn finish(self: Box<Self>, _: &mut Context) -> bool {
        self.clean
    }
}

/// Exactly these names, for the parameters of an intent.
fn exactly(map: &Map<String, Value>, names: &[&str]) -> Result<()> {
    match map.len() == names.len() && names.iter().all(|name| map.contains_key(*name)) {
        true => Ok(()),
        false => Err(Failure::invalid("invalid object fields")),
    }
}

/// Prepares one approved input. `kind` and `parameters` come from the intent
/// and are not checked yet. The session has checked the permission for global
/// input and holds the desktop lease until the operation is finished.
///
/// Nothing is sent here. But everything that can be refused is refused here
/// already: the client then knows that nothing happened.
pub(super) fn begin(
    cx: &mut Context,
    kind: &str,
    parameters: &Map<String, Value>,
    request: &Request,
) -> Result<Box<dyn WriteOperation>> {
    request.check()?;
    let eyes = Eyes::new(cx);
    let act: Box<dyn Act> = match kind {
        "click" => Box::new(pointer::Click::begin(cx, &eyes, parameters, request)?),
        "scroll" => Box::new(pointer::Scroll::begin(cx, &eyes, parameters, request)?),
        "drag" => Box::new(pointer::Drag::begin(cx, &eyes, parameters, request)?),
        "insert" => Box::new(keyboard::Insert::begin(cx, &eyes, parameters, request)?),
        "key" => Box::new(keyboard::Key::begin(cx, &eyes, parameters, request)?),
        _ => return Err(Failure::unsupported("this driver has no such desktop input")),
    };
    request.check()?;
    Ok(Box::new(Operation {
        act: Some(act),
        eyes,
        clean: true,
    }))
}

#[cfg(test)]
mod tests;
#[cfg(all(test, windows, feature = "native-runtime"))]
mod wine;
