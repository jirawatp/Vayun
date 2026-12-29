//! What goes on a realtime connection, priced and bounded: one JSON client event ([`Wire`]), the OpenAI Realtime
//! prices (`cost_usd`, `transcription_usd`), the 16 to 24 kHz upsampler, and the spending budget.

use std::fmt;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{Map, Value};

/// One client event for the caller's transport to send as a text frame. It may carry the person's audio or a
/// picture, so its debug form shows only its type and size.
#[derive(Clone, PartialEq, Eq)]
pub struct Wire {
    kind: &'static str,
    text: String,
}

impl Wire {
    pub fn new(kind: &'static str, fields: Value) -> Self {
        let mut event = match fields {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        event.insert("type".into(), kind.into());
        Self {
            kind,
            text: Value::Object(event).to_string(),
        }
    }

    /// One client message of a protocol whose messages have no `type`, such as Gemini Live's: `kind` only names it here.
    pub(crate) fn untyped(kind: &'static str, message: Value) -> Self {
        Self {
            kind,
            text: message.to_string(),
        }
    }

    /// A message whose one changing part is sound, written in one piece: fifty of them leave each second that a person
    /// speaks. `before` and `after` are the JSON around the sound's base64.
    pub(crate) fn sound(kind: &'static str, before: &str, pcm: &[u8], after: &str) -> Self {
        let length = before.len() + pcm.len().div_ceil(3) * 4 + after.len();
        let mut text = String::with_capacity(length);
        text.push_str(before);
        STANDARD.encode_string(pcm, &mut text);
        text.push_str(after);
        Self { kind, text }
    }

    pub fn kind(&self) -> &'static str {
        self.kind
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn into_string(self) -> String {
        self.text
    }
}

impl fmt::Debug for Wire {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Wire({}, {} bytes)", self.kind, self.text.len())
    }
}

/// A token count as the server gives it; anything that is not a count is none.
pub fn count(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| {
            value
                .as_f64()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .map(|n| n as u64)
        })
        .unwrap_or(0)
}

/// USD per 1M tokens (developers.openai.com/api/docs/pricing, read 2026-12-21): (input, cached input) by modality.
const PRICES_IN: [(&str, f64, f64); 3] = [
    ("text_tokens", 4.00, 0.40),
    ("audio_tokens", 32.00, 0.40),
    ("image_tokens", 5.00, 0.50),
];
const PRICE_OUT_TEXT: f64 = 24.00;
const PRICE_OUT_AUDIO: f64 = 64.00;
const TRANSCRIBE_AUDIO: f64 = 3.00;
const TRANSCRIBE_TEXT: f64 = 1.25;
const TRANSCRIBE_OUT: f64 = 5.00;
/// The price list's estimate, for a transcription usage reported as seconds.
pub(crate) const TRANSCRIBE_USD_PER_S: f64 = 0.003 / 60.0;

/// One reply's cost from `response.done`'s usage. Tokens with no detail are priced as text.
pub fn cost_usd(usage: &Value) -> f64 {
    let details = &usage["input_token_details"];
    let cached = &details["cached_tokens_details"];
    let mut total = 0.0;
    // Subtract from the reported total as we go. Provider-supplied counts
    // can exceed that total, or even overflow u64 if added together.
    let mut unclassified = count(&usage["input_tokens"]);
    for (field, fresh, again) in PRICES_IN {
        let n = count(&details[field]);
        let c = n.min(count(&cached[field]));
        total += (n - c) as f64 * fresh + c as f64 * again;
        unclassified = unclassified.saturating_sub(n);
    }
    total += unclassified as f64 * PRICES_IN[0].1;
    let spoken = count(&usage["output_token_details"]["audio_tokens"]);
    total += spoken as f64 * PRICE_OUT_AUDIO;
    total += count(&usage["output_tokens"]).saturating_sub(spoken) as f64 * PRICE_OUT_TEXT;
    total / 1e6
}

/// A transcription's cost, by tokens or by seconds.
pub fn transcription_usd(usage: &Value) -> f64 {
    if !usage.is_object() {
        return 0.0;
    }
    if usage["type"] == "duration" {
        let seconds = usage["seconds"]
            .as_f64()
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(0.0);
        return seconds * TRANSCRIBE_USD_PER_S;
    }
    let audio = count(&usage["input_token_details"]["audio_tokens"]);
    let text = count(&usage["input_tokens"]).saturating_sub(audio);
    (audio as f64 * TRANSCRIBE_AUDIO
        + text as f64 * TRANSCRIBE_TEXT
        + count(&usage["output_tokens"]) as f64 * TRANSCRIBE_OUT)
        / 1e6
}

/// What a model may spend, in dollars: the cap the core reads (`VAYUN_BRAIN_CAP_USD`), and what was billed so far.
#[derive(Clone, Debug, PartialEq)]
pub struct Budget {
    cap: f64,
    spent: f64,
}

impl Budget {
    /// A cap that is not a finite number of dollars, zero or more, spends nothing.
    pub fn new(cap: f64) -> Self {
        Self {
            cap: if cap.is_finite() && cap >= 0.0 {
                cap
            } else {
                0.0
            },
            spent: 0.0,
        }
    }

    pub fn cap(&self) -> f64 {
        self.cap
    }

    pub fn spent(&self) -> f64 {
        self.spent
    }

    /// Bills a reply. A price that is not a finite positive number adds nothing; it can never refund.
    pub fn charge(&mut self, usd: f64) {
        if usd.is_finite() && usd > 0.0 {
            // Keep the running total representable for the JSON status event.
            self.spent = (self.spent + usd).min(f64::MAX);
        }
    }

    /// Past the cap no more is asked.
    pub fn exhausted(&self) -> bool {
        self.spent >= self.cap
    }

    /// What the task fails with once the cap is reached (`live_brain.CAPPED`).
    pub fn capped_reason(&self) -> String {
        format!(
            "The realtime brain reached its spending limit (${:.2}); the task stops here.",
            self.cap
        )
    }
}

/// 16 kHz PCM16 to 24 kHz, linear, carried across blocks so a sentence has no seams.
#[derive(Default)]
pub struct Upsampler {
    last: Option<i16>,
    /// The next output's place, in thirds of an input sample, from `last`.
    at: usize,
}

impl fmt::Debug for Upsampler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Upsampler").finish_non_exhaustive()
    }
}

impl Upsampler {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Little-endian PCM16 in, little-endian PCM16 out; a trailing odd byte is dropped.
    pub fn push(&mut self, pcm: &[u8]) -> Vec<u8> {
        // Interpolate each pair directly, without two extra copies of the block.
        let (samples, _) = pcm.as_chunks::<2>();
        let mut out = Vec::with_capacity(samples.len() * 3 + samples.len() % 2);
        for pair in samples {
            let sample = i16::from_le_bytes(*pair);
            let prior = i32::from(self.last.unwrap_or(sample));
            let delta = i32::from(sample) - prior;
            while self.at < 3 {
                // Floor division as in the original, including a falling signal.
                let value = prior + (delta * self.at as i32).div_euclid(3);
                out.extend_from_slice(&(value as i16).to_le_bytes());
                self.at += 2;
            }
            self.at -= 3;
            self.last = Some(sample);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    fn samples(bytes: &[u8]) -> Vec<i16> {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(i16::from_le_bytes)
            .collect()
    }

    #[test]
    fn a_message_with_sound_is_what_the_json_writer_would_make_of_it() {
        for length in [2, 640, 1922] {
            let pcm: Vec<u8> = (0..length).map(|n| (n * 7 % 256) as u8).collect();
            let wire = Wire::sound("audio", r#"{"a":""#, &pcm, r#"","type":"audio"}"#);
            let same = Wire::new("audio", json!({"a": STANDARD.encode(&pcm)}));
            assert_eq!(wire, same);
            assert_eq!(
                wire.text.capacity(),
                wire.text.len(),
                "written in one piece"
            );
        }
    }

    #[test]
    fn upsampling_makes_three_samples_of_two_with_no_seam_between_blocks() {
        let mut up = Upsampler::default();
        assert_eq!(
            samples(&up.push(&pcm(&[0, 300, 600, 900]))),
            [0, 0, 100, 300, 500, 700]
        );
        assert_eq!(
            samples(&up.push(&pcm(&[1200]))),
            [900, 1100],
            "the block goes on from the last sample"
        );
        let whole =
            samples(&Upsampler::default().push(&pcm(&[-32768, 32767, 5, -7, 100, 101, -1, 0])));
        let mut split = Upsampler::default();
        let mut parts = samples(&split.push(&pcm(&[-32768, 32767, 5])));
        parts.extend(samples(&split.push(&pcm(&[-7, 100, 101]))));
        parts.extend(samples(&split.push(&pcm(&[-1, 0, 9]))));
        assert_eq!(&parts[..whole.len()], &whole[..]);
        assert!(up.push(&[7]).is_empty(), "a lone byte is no sample");
        up.reset();
        assert_eq!(samples(&up.push(&pcm(&[10, 10]))), [10, 10, 10]);
    }

    #[test]
    fn a_short_block_preserves_the_interpolation_phase_and_hides_the_last_sample() {
        let mut up = Upsampler::default();
        assert_eq!(samples(&up.push(&pcm(&[12345]))), [12345, 12345]);
        assert!(!format!("{up:?}").contains("12345"));
        assert!(up.push(&[1]).is_empty());
        assert_eq!(samples(&up.push(&pcm(&[12344]))), [12344]);
    }

    #[test]
    fn replies_are_priced_by_modality_with_cached_and_undetailed_tokens() {
        let usage = json!({
            "input_tokens": 1_200,
            "input_token_details": {"text_tokens": 100, "audio_tokens": 1_000,
                                    "cached_tokens_details": {"audio_tokens": 400, "text_tokens": 500}},
            "output_tokens": 300, "output_token_details": {"audio_tokens": 200},
        });
        let expected = (100.0 * 0.40
            + 600.0 * 32.0
            + 400.0 * 0.40
            + 100.0 * 4.0
            + 200.0 * 64.0
            + 100.0 * 24.0)
            / 1e6;
        assert!(
            (cost_usd(&usage) - expected).abs() < 1e-12,
            "{}",
            cost_usd(&usage)
        );
        assert_eq!(cost_usd(&json!({})), 0.0);
        assert_eq!(
            cost_usd(&json!({"input_tokens": -5, "output_tokens": "many"})),
            0.0
        );
    }

    #[test]
    fn oversized_usage_neither_wraps_nor_charges_fictitious_unclassified_tokens() {
        let usage = json!({
            "input_tokens": u64::MAX,
            "input_token_details": {
                "text_tokens": u64::MAX,
                "audio_tokens": 1,
                "cached_tokens_details": {"audio_tokens": u64::MAX}
            }
        });
        let cost = cost_usd(&usage);
        assert!(cost.is_finite());
        assert_eq!(cost, (u64::MAX as f64 * 4.0 + 0.40) / 1e6);
        let mut budget = Budget::new(1.0);
        budget.charge(cost);
        assert!(budget.exhausted());
    }

    #[test]
    fn transcriptions_are_priced_by_tokens_or_seconds() {
        let tokens = json!({"input_tokens": 120, "input_token_details": {"audio_tokens": 100}, "output_tokens": 10});
        assert!((transcription_usd(&tokens) - (300.0 + 25.0 + 50.0) / 1e6).abs() < 1e-12);
        assert!(
            (transcription_usd(&json!({"type": "duration", "seconds": 60})) - 0.003).abs() < 1e-12
        );
        assert_eq!(
            transcription_usd(&json!({"type": "duration", "seconds": -3})),
            0.0
        );
        assert_eq!(transcription_usd(&Value::Null), 0.0);
    }

    #[test]
    fn a_budget_never_refunds_and_stops_at_its_cap() {
        let mut budget = Budget::new(1.0);
        for usd in [0.25, -1.0, f64::NAN, f64::INFINITY] {
            budget.charge(usd);
        }
        assert!(!budget.exhausted() && budget.spent() == 0.25);
        budget.charge(0.75);
        assert!(budget.exhausted());
        assert_eq!(
            budget.capped_reason(),
            "The realtime brain reached its spending limit ($1.00); the task stops here."
        );
        assert!(Budget::new(f64::NAN).exhausted() && Budget::new(-1.0).exhausted());
        budget.charge(f64::MAX);
        budget.charge(f64::MAX);
        assert_eq!(budget.spent(), f64::MAX);
        assert!(budget.exhausted());
    }

    #[test]
    fn a_wire_event_names_its_type_and_hides_its_payload_from_debug() {
        let wire = Wire::new(
            "input_audio_buffer.append",
            json!({"audio": "c2VjcmV0", "type": "spoofed"}),
        );
        let sent: Value = serde_json::from_str(wire.as_str()).unwrap();
        assert_eq!(
            sent,
            json!({"type": "input_audio_buffer.append", "audio": "c2VjcmV0"})
        );
        assert!(!format!("{wire:?}").contains("c2VjcmV0"));
        assert_eq!(wire.kind(), "input_audio_buffer.append");
    }
}
