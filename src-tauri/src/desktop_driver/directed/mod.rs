//! Pointer messages to one covered window, without activating it and without
//! the desktop's cursor or keyboard. Nothing is sent yet: every operation is
//! refused.
use super::{
    directory::binding::Binding,
    request::Request,
    session::{Context, WriteOperation},
    wire::{Failure, Result},
};
use serde_json::{Map, Value};

/// Names the client looks for in `hello`.
pub(super) const CAPABILITIES: &[&str] = &[
    "nativeDirectedFallbackV1",
    "nativeDispatchEvidenceV1",
    "nativeClickPipelineV3",
];

/// What this part keeps between operations.
#[derive(Default)]
pub(crate) struct State {}

/// Prepares one approved gesture. `binding` names the window and the picture
/// its points belong to: use `cx.captures.find(binding)`. `kind` is `click`,
/// `scroll` or `drag`. The session has validated the window once and holds the
/// desktop lease until the operation is finished. Nothing may be sent here or
/// in `WriteOperation::inspect`, only in `WriteOperation::execute`. Never
/// activate a window, never use global input.
pub(super) fn begin(
    _cx: &mut Context,
    _binding: &Binding,
    _kind: &str,
    _parameters: &Map<String, Value>,
    request: &Request,
) -> Result<Box<dyn WriteOperation>> {
    request.check()?;
    Err(Failure::unsupported("this driver cannot send window messages yet"))
}
