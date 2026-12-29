//! The two workers of the voice slot: a Realtime conversation (`cloud`), and pause words for one task without any
//! service (`local`). Each opens the microphone only after the person's own switch (`voice::duplex`).
pub use vayun_realtime as realtime;
pub(crate) mod bar;
pub(crate) mod cloud;
mod desk;
mod ear;
pub(crate) mod local;
mod screen;
#[cfg(test)]
mod tests;
mod text;
pub mod transport;
mod windows;

use crate::voice::duplex::PCM_LINE;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

const FRAME: usize = 640; // Duplex: 320 little-endian i16 samples at 16 kHz
const OFF: &str = "Local pause listening ended.";
const UNAVAILABLE: &str = "Local pause recognition is unavailable. Check the Windows speech models.";
const RESTRICTED: &str = "Local pause words need an active, opted-in foreground task.";
const LOCAL: &str = "Listening for local pause words only. Cloud voice is off.";
const FAILED: &str = "Local pause recognition stopped. Check the microphone and task before continuing.";

struct Frame([u8; FRAME]);

impl Frame {
    fn parse(msg: &Value) -> Option<Self> {
        let encoded = msg["pcm"].as_str()?;
        (msg["dir"] == "command").then(|| Self::decode(encoded)).flatten()
    }

    /// The microphone's own line, read without a JSON tree: one comes every 20 ms. None for any other line, also for one
    /// that says the same in another way.
    fn of_line(line: &str) -> Option<Self> {
        let (before, after) = PCM_LINE;
        Self::decode(line.strip_prefix(before)?.strip_suffix(after)?)
    }

    fn decode(encoded: &str) -> Option<Self> {
        if encoded.len() != FRAME.div_ceil(3) * 4 {
            return None;
        }
        // base64 0.21 checks the decoded upper bound before handling padding.
        let mut bytes = [0; FRAME + 2];
        let mut frame = Self([0; FRAME]);
        let valid = STANDARD.decode_slice(encoded, &mut bytes).ok() == Some(FRAME);
        frame.0.copy_from_slice(&bytes[..FRAME]);
        bytes.fill(0);
        valid.then_some(frame)
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

pub(crate) use windows::models_ready;

// Explicit provider, remote approvals and screen/audio-sharing options
// must never be reinterpreted as a local microphone request.
fn local_request(msg: &Value) -> bool {
    msg["dir"] == "command"
        && msg["type"] == "set_live_voice"
        && msg["on"] == true
        && msg.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| {
                matches!(key.as_str(), "dir" | "type" | "on") || (key == "voice_sound" && value.is_boolean())
            })
        })
}

fn status(emit: &impl Fn(String), on: bool, reason: &str) {
    emit(crate::mcp_native::scrub::line(json!({
        "dir":"event", "type":"live_voice", "on":on,
        "connected":false, "spent_usd":0.0, "reason":reason,
    })));
}
