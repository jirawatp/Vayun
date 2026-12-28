//! What the bar is told, with the exact fields of `protocol/fixtures.jsonl`.

use std::fmt;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

/// One event for the bar.
#[derive(Clone, PartialEq)]
pub enum Event {
    /// The switch, the connection, and why something is wrong.
    State {
        provider: &'static str,
        on: bool,
        connected: bool,
        spent_usd: f64,
        reason: String,
    },
    /// What a sentence was taken for, and what came of it.
    Intent {
        intent: &'static str,
        text: String,
        heard: String,
        done: bool,
        note: String,
    },
    /// A request in the person's words. `heard` is empty only for a draft: such a request never runs by itself.
    Request {
        text: String,
        heard: String,
        submit: bool,
        early: bool,
    },
    Steer {
        task: String,
        text: String,
    },
    Answer {
        task: String,
        id: String,
        allow: bool,
    },
    Queue {
        text: String,
        count: usize,
    },
    Alert(String),
    Activity {
        state: &'static str,
        text: String,
        resumes: bool,
    },
    /// 24 kHz PCM16 to play.
    Audio(Vec<u8>),
    /// Stop what is playing and drop what is queued for it.
    Cut,
    Ready,
    Listening,
}

impl Event {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::State { .. } => "live_voice",
            Self::Intent { .. } => "voice_intent",
            Self::Request { .. } => "voice_request",
            Self::Steer { .. } => "voice_steer",
            Self::Answer { .. } => "voice_answer",
            Self::Queue { .. } => "voice_queue",
            Self::Alert(_) => "voice_alert",
            Self::Activity { .. } => "voice_activity",
            Self::Audio(_) => "voice_audio",
            Self::Cut => "voice_cut",
            Self::Ready => "voice_ready",
            Self::Listening => "voice_listening",
        }
    }

    /// The line for the bar.
    pub fn to_json(&self) -> Value {
        let mut line = match self {
            Self::State {
                provider,
                on,
                connected,
                spent_usd,
                reason,
            } => json!({"voice_provider": provider, "on": on, "connected": connected,
                        "spent_usd": (spent_usd * 1e4).round() / 1e4, "reason": reason}),
            Self::Intent {
                intent,
                text,
                heard,
                done,
                note,
            } => json!({"intent": intent, "text": text, "heard": heard, "done": done, "note": note}),
            Self::Request {
                text,
                heard,
                submit,
                early,
            } => {
                let mut line = json!({"text": text, "heard": heard, "submit": submit});
                if *early {
                    line["early"] = Value::Bool(true);
                }
                line
            }
            Self::Steer { task, text } => json!({"task": task, "text": text}),
            Self::Answer { task, id, allow } => json!({"task": task, "id": id, "allow": allow}),
            Self::Queue { text, count } => json!({"text": text, "count": count}),
            Self::Alert(text) => json!({"text": text}),
            Self::Activity { state, text, resumes } => json!({"state": state, "text": text, "resumes": resumes}),
            Self::Audio(pcm) => json!({"pcm": STANDARD.encode(pcm)}),
            Self::Cut | Self::Ready | Self::Listening => json!({}),
        };
        line["dir"] = "event".into();
        line["type"] = self.kind().into();
        line
    }
}

impl fmt::Debug for Event {
    // What the person said and what a task is about stay out of logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::State { on, connected, .. } => write!(f, "live_voice(on: {on}, connected: {connected})"),
            Self::Intent { intent, done, .. } => write!(f, "voice_intent({intent}, done: {done})"),
            Self::Request { submit, early, .. } => write!(f, "voice_request(submit: {submit}, early: {early})"),
            Self::Queue { count, .. } => write!(f, "voice_queue({count})"),
            Self::Activity { state, resumes, .. } => write!(f, "voice_activity({state}, resumes: {resumes})"),
            Self::Audio(pcm) => write!(f, "voice_audio({} bytes)", pcm.len()),
            _ => f.write_str(self.kind()),
        }
    }
}
