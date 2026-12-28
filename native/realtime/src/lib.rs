//! Provider state machines for a caller-owned transport. Neither the voice
//! session nor the task model may dispatch an action or approve a question.
//! The host owns consent, task identity, budget enforcement and timers.
//! The standard desktop worker continues to handle live connections.
#![forbid(unsafe_code)]

#[path = "../../shared/json.rs"]
mod strict;

fn parse_json(bytes: &[u8]) -> Option<serde_json::Value> {
    serde_json::from_slice::<strict::Frame>(bytes)
        .ok()
        .map(|frame| frame.0)
}

pub mod brain;
pub mod connection;
pub mod port;
pub mod rules;
pub mod voice;
pub mod wire;
