//! Voice as a deterministic core (`bridge/openskydive_bridge/live_voice.py`): what a spoken sentence does to the task,
//! what is sent to the voice model, and what the bar is told.
//!
//! It has no thread, clock, file, socket, device or key. The host passes in microphone blocks, what the model sent
//! ([`LiveEvent`]), task and button events and ticks, each with the time ([`World`]). It performs the [`Output`]s in
//! order. The task is reached only through [`Hands`], and at once: a hold is taken before anything else happens.
//!
//! The rules on words, numbers, echo and playback are those of `vayun-speech`, and the ones on the model's one tool
//! those of `vayun-realtime`. This crate decides when they apply, and fails closed when one of them cannot answer
//! ([`words`]): the task is held or voice goes off, never on without hearing.
//!
//! * A stop is a pause. Only one said in a pause that began before it ends the task.
//! * The person's transcript is what runs, never the model's text.
//! * One call for each sentence, and only in reply to speech this computer heard.
//! * A sentence that did not get through keeps a running task paused.
//! * Short commands and holding words stay on this computer.
#![forbid(unsafe_code)]

mod call;
pub mod draft;
pub mod early;
pub mod event;
pub mod hands;
mod join;
mod link;
pub mod local;
mod model;
mod numbers;
mod output;
mod picture;
pub mod profile;
mod queue;
mod reply;
mod session;
mod speech;
pub mod strings;
mod turn;
pub mod words;

#[cfg(test)]
mod tests;

pub use event::Event;
pub use hands::{Hands, Held, Ledger, Question, Text, World};
pub use join::{follows, joined, whole};
pub use local::LocalVoice;
pub use output::{ConnId, Field, Mark, Opening, Output, Send};
pub use profile::{Profile, Provider};
pub use session::{AtStart, Finished, Limits, Session, Start, Unreached};
pub use speech::{Block, Ear, EarFault, EarState, Edge};
pub use vayun_realtime::port::LiveEvent;
