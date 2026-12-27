//! Speech that starts during a reply. Only playback may continue on an
//! acknowledgement. These decisions cannot approve input or resume a task.

use crate::policy::hold;
use crate::words::{decimal, is_word};

const ACK_UNDER_S: f64 = 0.6;
const ONSET_BYTES: usize = 640; // 20 ms of mono PCM16 at 16 kHz
const NO_REPLY: i64 = -1;

/// A session owns this state and resets it when a reply is interrupted.
/// The fields have the same representation in the Windows adapter.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlap {
    pub until: f64,
    pub awaiting_until: f64,
    pub reply: i64,
    pub checking: u8,
    pub faint: u8,
    pub pending_words: u8,
    pub protecting: u8,
    pub cut_first: u8,
}

impl Default for Overlap {
    fn default() -> Self {
        Self {
            until: 0.0,
            awaiting_until: 0.0,
            reply: NO_REPLY,
            checking: 0,
            faint: 0,
            pending_words: 0,
            protecting: 0,
            cut_first: 0,
        }
    }
}

fn has_words(text: &str) -> bool {
    text.chars()
        .any(|c| !(c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)))
}

/// The recognizer supplies NFKC case-folded text. A blank final result
/// may have been an unrecognized stop, even on a very short utterance.
pub fn possible_ack(normalized: &str, speech_s: f64, finalized: bool) -> bool {
    speech_s < ACK_UNDER_S && (!finalized || has_words(normalized)) && !hold(normalized)
}

pub fn faint_audio(pcm: &[u8]) -> bool {
    let (pairs, tail) = pcm.as_chunks::<2>();
    tail.is_empty()
        && pairs
            .iter()
            .all(|&p| i16::from_le_bytes(p).unsigned_abs() < 1024)
}

/// Only the last block belongs to the onset. A caller still needs two
/// clear frames before a spoken answer may allow or resume a task.
pub fn frame_level(pcm: &[u8]) -> (f64, bool, bool) {
    let block = &pcm[pcm.len().saturating_sub(ONSET_BYTES)..];
    let (pairs, tail) = block.as_chunks::<2>();
    if pairs.is_empty() || !tail.is_empty() || !pcm.len().is_multiple_of(2) {
        return (0.0, false, false);
    }
    let sum = pairs
        .iter()
        .map(|&p| i64::from(i16::from_le_bytes(p)).pow(2))
        .sum::<i64>();
    let rms = (sum as f64 / pairs.len() as f64).sqrt();
    (rms, rms >= 655.0, rms >= 1305.0)
}

fn syllabic(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
}

fn word_letter(c: char) -> bool {
    !syllabic(c) && is_word(c) && !decimal(c)
}

/// Count the recognizer's original characters, independently of the
/// normalized hold rule. A word can contain one internal ASCII apostrophe.
pub fn keep_local(raw: &str, holding: bool, audio_s: f64) -> bool {
    if audio_s >= 2.0 {
        return false;
    }
    if holding {
        return true;
    }
    let (mut syllables, mut words) = (0, 0);
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if syllabic(c) {
            syllables += 1;
            if syllables > 6 {
                return false;
            }
        } else if word_letter(c) {
            words += 1;
            if words > 4 {
                return false;
            }
            while chars.next_if(|&ch| word_letter(ch)).is_some() {}
            if chars.next_if_eq(&'\'').is_some() {
                while chars.next_if(|&ch| word_letter(ch)).is_some() {}
            }
        }
    }
    true
}

impl Overlap {
    pub fn start(&mut self, now: f64, reply: i64) {
        self.checking = u8::from(now < self.until);
        self.faint = self.checking;
        self.reply = if self.checking != 0 { reply } else { NO_REPLY };
    }

    pub fn observe(&mut self, pcm: &[u8], has_text: bool, speech_s: f64) {
        self.pending_words = u8::from(!has_text);
        if self.faint != 0 && (has_text || speech_s > 0.1 || !faint_audio(pcm)) {
            self.faint = 0;
        }
    }

    /// True requests a cut. The owner then resets playback and notifies
    /// the backend. This never stops the consented microphone stream.
    pub fn preview(&mut self, pcm: &[u8], normalized: &str, speech_s: f64, speaking: bool) -> bool {
        self.cut_first = u8::from(self.protecting != 0 && (!faint_audio(pcm) || hold(normalized)));
        if self.cut_first != 0 {
            return true;
        }
        if self.checking == 0 {
            return false;
        }
        let heard = has_words(normalized);
        if speaking {
            self.observe(pcm, heard, speech_s);
            return !possible_ack(normalized, speech_s, false);
        }
        if possible_ack(normalized, speech_s, true) || (self.faint != 0 && !heard) {
            self.checking = 0;
            return false;
        }
        true
    }

    /// A standalone stop keeps the player muted through noise, not
    /// through the person's next request. This is independent of task pause.
    pub fn end_preview(
        &mut self,
        text: &str,
        speech_s: f64,
        spotting: bool,
        stopped: bool,
        deadline: f64,
    ) -> bool {
        let muted = if !spotting {
            false
        } else if text.is_empty() {
            stopped
        } else if hold(text) {
            true
        } else {
            if self.protecting == 0 && !possible_ack(text, speech_s, true) {
                self.awaiting_until = deadline;
            }
            false
        };
        self.protecting = 0;
        muted
    }

    /// Return true if the caller must play the ducked PCM in out. Reject
    /// malformed buffers before changing the playback clock. No allocation.
    pub fn playback(&mut self, data: &[u8], now: f64, out: &mut [u8]) -> Option<bool> {
        let (samples, tail) = data.as_chunks::<2>();
        let duck = self.checking != 0;
        if !tail.is_empty() || (duck && out.len() < data.len()) || !now.is_finite() {
            return None;
        }
        if samples
            .iter()
            .any(|&p| i16::from_le_bytes(p).unsigned_abs() > 128)
        {
            self.awaiting_until = 0.0;
            // 24 kHz mono PCM16. Add the jitter allowance once per burst
            // and cap the horizon at 32 queued 200 ms packets.
            self.until =
                (now + 6.4).min((now + 0.16).max(self.until) + data.len() as f64 / 48000.0);
        }
        if duck {
            // Arithmetic right shift rounds negative samples toward minus
            // infinity, matching floor division in the original session.
            let bits = if self.pending_words != 0 { 6 } else { 3 };
            for (&pair, dst) in samples.iter().zip(out.as_chunks_mut::<2>().0.iter_mut()) {
                *dst = (i16::from_le_bytes(pair) >> bits).to_le_bytes();
            }
        }
        Some(duck)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn end_preview_retains_mute_until_a_new_request_and_never_resumes_a_task() {
        let mut state = Overlap::default();
        assert!(state.end_preview("stop", 0.2, true, false, 20.));
        assert!(state.end_preview("", 0., true, true, 21.));
        assert!(!state.end_preview("ok", 0.2, true, true, 22.));
        assert_eq!(state.awaiting_until, 0.);
        assert!(!state.end_preview("show me more", 0.6, true, false, 23.));
        assert_eq!(state.awaiting_until, 23.);
        state.protecting = 1;
        assert!(!state.end_preview("show me more", 0.8, true, false, 24.));
        assert_eq!(state.protecting, 0);
        assert_eq!(state.awaiting_until, 23.);
        assert!(!state.end_preview("stop", 0., false, true, 25.));
    }

    #[test]
    fn pending_and_heard_speech_duck_without_losing_negative_samples() {
        let mut state = Overlap {
            until: 4.0,
            ..Overlap::default()
        };
        let data = pcm(&[i16::MIN, -65, -8, -1, 0, 7, 64, i16::MAX]);
        let mut out = vec![0; data.len()];
        state.start(1.0, 32);
        assert_eq!(state.reply, 32);
        state.observe(&data, false, 0.02);
        assert_eq!(state.playback(&data, 1.1, &mut out), Some(true));
        assert_eq!(out, pcm(&[-512, -2, -1, -1, 0, 0, 1, 511]));
        state.observe(&data, true, 0.04);
        assert_eq!(state.playback(&data, 1.2, &mut out), Some(true));
        assert_eq!(out, pcm(&[-4096, -9, -1, -1, 0, 0, 8, 4095]));
        assert!(!state.preview(&[], "ok", 0.04, false));
        assert_eq!(state.checking, 0);
        assert_eq!(state.playback(&data, 1.3, &mut []), Some(false));
        assert_eq!(state.reply, 32);
        state.start(state.until, 40);
        assert_eq!(state.reply, NO_REPLY);
    }

    #[test]
    fn clock_ignores_silence_and_bounds_a_burst_without_stacking_jitter() {
        let mut state = Overlap {
            awaiting_until: 24.0,
            ..Overlap::default()
        };
        assert_eq!(
            state.playback(&pcm(&[-128, 128]), 8.0, &mut []),
            Some(false)
        );
        assert_eq!((state.until, state.awaiting_until), (0.0, 24.0));
        let packet = (-129i16).to_le_bytes().repeat(4800);
        for _ in 0..2 {
            assert_eq!(state.playback(&packet, 8.0, &mut []), Some(false));
        }
        assert_eq!(state.until, 8.0 + 0.16 + 0.2 + 0.2);
        assert_eq!(state.awaiting_until, 0.0);
        for _ in 0..31 {
            state.playback(&packet, 8.0, &mut []).unwrap();
        }
        assert_eq!(state.until, 8.0 + 6.4);
        state.start(8.1, 3);
        let before = state;
        let mut out = [1u8; 8];
        assert_eq!(state.playback(&packet, 9.0, &mut out), None);
        assert_eq!(state.playback(&[0], 9.0, &mut out), None);
        assert_eq!(state, before);
        assert_eq!(out, [1; 8]);
    }

    #[test]
    fn protected_reply_yields_to_speech_or_a_stop_but_survives_a_click() {
        let mut state = Overlap {
            protecting: 1,
            ..Overlap::default()
        };
        let faint = pcm(&[-1023, 1023]);
        assert!(!state.preview(&faint, "hmm", 0.4, true));
        assert!(state.preview(&faint, "wait", 0.04, true));
        assert!(state.preview(&pcm(&[-1024]), "", 0.02, true));
        assert!(state.preview(&pcm(&[i16::MIN]), "", 0.02, false));
        state = Overlap {
            until: 2.0,
            ..Overlap::default()
        };
        state.start(1.0, 14);
        assert!(!state.preview(&faint, "", 0.1, true));
        assert!(!state.preview(&faint, "", 0.1, false));
        state.start(1.2, 15);
        assert!(!state.preview(&faint, "", 0.101, true));
        assert!(!state.preview(&faint, "", 0.06, true));
        assert!(state.preview(&faint, "", 0.101, false));
        assert!(state.preview(&faint, "停一下", 0.02, true));
    }

    #[test]
    fn incomplete_words_and_final_blank_have_different_ack_rules() {
        assert!(possible_ack("", 0.0, false));
        assert!(!possible_ack("\u{1c}\u{3000}", 0.01, true));
        assert!(!possible_ack("hold on", 0.01, false));
        assert!(possible_ack("嗯", 0.599, true));
        assert!(!possible_ack("嗯", 0.6, false));
    }

    #[test]
    fn trailing_microphone_level_excludes_the_preroll() {
        let mut data = i16::MIN.to_le_bytes().repeat(320);
        data.extend_from_slice(&654i16.to_le_bytes().repeat(320));
        assert_eq!(frame_level(&data), (654.0, false, false));
        assert_eq!(frame_level(&pcm(&[-655, 655])), (655.0, true, false));
        assert_eq!(frame_level(&pcm(&[-1304])), (1304.0, true, false));
        assert_eq!(frame_level(&pcm(&[-1305])), (1305.0, true, true));
        assert_eq!(frame_level(&pcm(&[i16::MIN])), (32768.0, true, true));
        assert_eq!(frame_level(&[]), (0.0, false, false));
    }

    #[test]
    fn raw_command_limits_preserve_independent_word_and_syllable_counts() {
        assert!(keep_local("abc你好吗你好吗def ג ד", false, 1.999));
        assert!(!keep_local("你好你好吗好吗", false, 0.1));
        assert!(keep_local("คน เรา ไป มา ๔", false, 0.2));
        assert!(!keep_local("คน เรา ไป มา คน", false, 0.2));
        assert!(keep_local("واحد اثنان ثلاث أربع", false, 0.2));
        assert!(!keep_local("واحد اثنان ثلاث أربع خمس", false, 0.2));
        assert!(keep_local("don't stop me now", false, 1.0));
        assert!(!keep_local("don’t stop me now", false, 1.0));
        assert!(keep_local("don’t stop me now", true, 1.0));
        assert!(!keep_local("stop", true, 2.0));
    }
}
