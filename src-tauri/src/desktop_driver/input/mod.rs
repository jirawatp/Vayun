//! Input through the desktop's own cursor and keyboard, for a window in the
//! foreground. Nothing is sent yet: every operation is refused.
use super::{
    request::Request,
    session::{Context, WriteOperation},
    wire::{Failure, Result},
};
use serde_json::{Map, Value};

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

/// What this part keeps between operations, for example the last click.
#[derive(Default)]
pub(crate) struct State {}

/// Prepares one approved input. `kind` and `parameters` come from the intent
/// and are not checked yet. The session has checked the permission for global
/// input and holds the desktop lease until the operation is finished. Nothing
/// may be sent here, only in `WriteOperation::execute`.
pub(super) fn begin(
    _cx: &mut Context,
    _kind: &str,
    _parameters: &Map<String, Value>,
    request: &Request,
) -> Result<Box<dyn WriteOperation>> {
    request.check()?;
    Err(Failure::unsupported("this driver cannot send desktop input yet"))
}
