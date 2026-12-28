//! The words of one committed sentence, where the session's service writes none down (`live_openrouter.write_down`): the
//! request's exact body, and its answer.
//!
//! OpenRouter refuses to transcribe a session's input, so each sentence goes to its transcription address as well, whole
//! and alone, naming OpenAI as the only provider it may use. The bytes travel with the caller's
//! [`crate::connection::Scribe`]; nothing here holds a key, and neither the sound nor the words are in a debug form.

use std::fmt;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

use super::MAX_ARGUMENTS;
use crate::wire::TRANSCRIBE_USD_PER_S;

/// The one address a sentence is sent to.
pub const URL: &str = "https://openrouter.ai/api/v1/audio/transcriptions";
pub const MODEL: &str = "openai/gpt-4o-mini-transcribe";
/// A sentence with no answer after this long has no words.
pub const TIMEOUT: Duration = Duration::from_secs(8);
/// Speech in one sentence at most: 32 seconds, past where the caller ends one.
pub const MAX_PCM: usize = 32 * BYTES_PER_S;
/// The largest answer that is read.
pub const MAX_ANSWER: usize = 256 * 1024;
const RATE: u32 = 16_000;
const BYTES_PER_S: usize = RATE as usize * 2;
const HEADER: usize = 44;

/// One sentence as the microphone gave it, 16 kHz mono PCM16, overwritten when dropped (best effort).
#[derive(PartialEq)]
pub struct Sentence {
    pcm: Vec<u8>,
    /// The person's language, as a description of the speaker. It goes here and never into the session.
    prompt: Option<String>,
}

impl Sentence {
    pub fn new(pcm: Vec<u8>, prompt: Option<String>) -> Self {
        Self { pcm, prompt }
    }

    /// The whole JSON body of its request.
    pub fn body(&self) -> Vec<u8> {
        let mut file = wav(&self.pcm);
        let mut body = json!({
            "model": MODEL,
            "provider": {"only": ["openai"]},
            "input_audio": {"data": STANDARD.encode(&file), "format": "wav"},
        });
        file.fill(0);
        if let Some(prompt) = &self.prompt {
            body["prompt"] = json!(prompt);
        }
        body.to_string().into_bytes()
    }

    /// What it costs when the service does not say: the price list's estimate for its length.
    pub fn estimate(&self) -> f64 {
        self.pcm.len() as f64 / BYTES_PER_S as f64 * TRANSCRIBE_USD_PER_S
    }
}

impl Drop for Sentence {
    fn drop(&mut self) {
        self.pcm.fill(0);
        std::hint::black_box(&self.pcm);
    }
}

impl fmt::Debug for Sentence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sentence({} bytes)", self.pcm.len())
    }
}

/// A mono 16-bit wave file at 16 kHz. The sentence is bounded ([`MAX_PCM`]), so its sizes fit.
fn wav(pcm: &[u8]) -> Vec<u8> {
    let size = pcm.len() as u32;
    let mut file = Vec::with_capacity(HEADER + pcm.len());
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(HEADER as u32 - 8 + size).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes()); // PCM
    file.extend_from_slice(&1u16.to_le_bytes()); // one channel
    file.extend_from_slice(&RATE.to_le_bytes());
    file.extend_from_slice(&(BYTES_PER_S as u32).to_le_bytes());
    file.extend_from_slice(&2u16.to_le_bytes()); // bytes in a sample
    file.extend_from_slice(&16u16.to_le_bytes()); // bits in a sample
    file.extend_from_slice(b"data");
    file.extend_from_slice(&size.to_le_bytes());
    file.extend_from_slice(pcm);
    file
}

/// What an answer says: the words, empty where there was no speech, and the cost it reports, if any.
#[derive(PartialEq)]
pub struct Words {
    pub text: String,
    pub usd: Option<f64>,
}

impl fmt::Debug for Words {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Words")
            .field("text", &format_args!("{} bytes", self.text.len()))
            .field("usd", &self.usd)
            .finish()
    }
}

/// One untrusted answer, or None for one that is not strict JSON with a text and, if it names a cost, a readable one.
pub fn read(answer: &[u8]) -> Option<Words> {
    if answer.len() > MAX_ANSWER {
        return None;
    }
    let answer = crate::parse_json(answer).filter(Value::is_object)?;
    let text = answer["text"]
        .as_str()
        .filter(|t| t.len() <= MAX_ARGUMENTS)?;
    let usd = match &answer["usage"]["cost"] {
        Value::Null => None,
        cost => Some(cost.as_f64().filter(|usd| usd.is_finite() && *usd >= 0.0)?),
    };
    Some(Words {
        text: text.to_owned(),
        usd,
    })
}
