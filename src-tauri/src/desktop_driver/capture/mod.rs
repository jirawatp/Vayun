//! Pictures of one bound window. The pixel source is not written yet, so
//! every request is refused.
pub(crate) mod registry;

use super::{
    directory::binding::Binding,
    request::Request,
    session::Context,
    wire::{Failure, Result},
};
use serde_json::Value;

/// Names the client looks for in `hello`.
pub(super) const CAPABILITIES: &[&str] = &["nativeCapture", "nativeCaptureKinds"];

/// What this part keeps between captures, for example its graphics device.
/// Dropped on the thread that uses it.
#[derive(Default)]
pub(crate) struct State {}

/// The whole `result` of a `capture` of kind `window`. The session has checked
/// the request, its operation and the 1..=4096 limit of `max`. The request
/// already ends with the operation. Everything else is checked here: settle
/// after our input, interactive desktop, window before and after, layout.
pub(super) fn window(_cx: &mut Context, _binding: &Binding, _max: u32, request: &Request) -> Result<Value> {
    request.check()?;
    Err(Failure::unsupported("this driver cannot take pictures yet"))
}
