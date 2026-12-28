//! Reads inside a window through UI Automation. The client does not ask for
//! any, so every query is refused and no accessibility call is made.
use super::wire::{Failure, Result};
use serde_json::Value;

pub(super) fn query(_kind: &str) -> Result<Value> {
    Err(Failure::unsupported("this driver answers no element queries"))
}
