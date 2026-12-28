//! One sentence the person said, from its first sound to the end of its reply.

use serde_json::{Map, Value};
use vayun_realtime::port::{PAUSE, STOP};

use crate::draft::Draft;
use crate::output::{size, ConnId, Field};
use crate::words;

/// A sentence that belongs to no task any more: its reply is refused.
pub(crate) const NO_EPOCH: i64 = -1;
/// The reply's audio: PCM16 at 24 kHz.
const REPLY_BYTES_PER_S: f64 = 48_000.0;
/// Text kept of one sentence. More than 30 s of speech holds.
const MAX_HEARD: usize = 32 * 1024;

/// The ear's one `intent` call for a sentence, as far as it is sound.
#[derive(Clone)]
pub(crate) struct Intent {
    pub kind: &'static str,
    /// The words it rests on. Empty when a field of the call is not what the tool's schema says.
    pub evidence: String,
    pub allow: Option<bool>,
    /// False only when the ear said that the sentence was cut off.
    pub complete: bool,
    pub needs_which: bool,
}

impl Intent {
    pub fn read(args: &Map<String, Value>) -> Self {
        let flag = |name: &str| match args.get(name) {
            None => (None, true),
            Some(value) => (value.as_bool(), value.is_boolean()),
        };
        let ((complete, complete_ok), (needs_which, which_ok)) = (flag("complete"), flag("needs_which"));
        let evidence = args.get("evidence").and_then(Value::as_str);
        Self {
            kind: words::kind_code(args.get("kind").and_then(Value::as_str).unwrap_or_default()),
            evidence: evidence
                .filter(|_| complete_ok && which_ok)
                .unwrap_or_default()
                .to_owned(),
            allow: match args.get("answer").and_then(Value::as_str) {
                Some("allow") => Some(true),
                Some("deny") => Some(false),
                _ => None,
            },
            complete: complete != Some(false),
            needs_which: needs_which == Some(true),
        }
    }

    /// The whole sentence was said and names its thing. Without that nothing goes on, ends or is allowed.
    pub fn clear(&self) -> bool {
        self.complete && !self.needs_which
    }
}

/// The picture a sentence may carry.
#[derive(Default)]
pub(crate) enum Picture {
    #[default]
    None,
    /// Being taken: under the task's switch, or the one for the idle screen.
    Asked {
        task: bool,
    },
    Here {
        task: bool,
        jpeg: Vec<u8>,
    },
}

/// No Debug: it holds what the person said.
#[derive(Default)]
pub(crate) struct Turn {
    pub n: u32,
    pub heard: Vec<String>,
    heard_bytes: usize,
    /// It ended here: the next reply is the reply to it.
    pub spoken: bool,
    pub intents: Vec<&'static str>,
    /// The intents that did something.
    pub done: Vec<&'static str>,
    pub held: bool,
    /// This computer's final words for it.
    pub local_words: String,
    /// This computer's words so far.
    pub partial: String,
    /// Every microphone frame was too quiet for a task.
    pub faint: bool,
    /// Frames loud enough for an approval. None before the first.
    pub clear_frames: Option<u32>,
    pub loudest: f64,
    /// It began over a sentence of this task that is still undecided.
    pub unfinished_before: bool,
    /// The recognizer has it.
    pub spotting: bool,
    /// Nothing of it was sent yet.
    pub local: bool,
    pub buffer: Vec<u8>,
    /// It may have been a holding word, misheard: with nothing done the task stays paused.
    pub keep_hold: bool,
    pub answer_note: &'static str,
    /// A holding word was heard while it was said: the task was paused there and then.
    pub cut: bool,
    pub intent: Option<Intent>,
    /// The sentence it began right after: (its number, its end).
    pub after: Option<(u32, f64)>,
    /// It was the rest of that sentence's request.
    pub joined: bool,
    /// The ear found no speech in it.
    pub no_speech: bool,
    pub handled: bool,
    pub began: f64,
    pub ended: f64,
    /// The model made its one call for it.
    pub called: bool,
    /// Its reply stays audible through an acknowledgement, and may ask for nothing.
    pub playback_only: bool,
    pub progress: f64,
    pub committed: Option<f64>,
    pub speaking: f64,
    pub slow: bool,
    pub overlapped: bool,
    /// The recognizer was loading or failed: nothing of it leaves this computer.
    pub withheld: bool,
    pub audio_s: f64,
    /// The task it was said in.
    pub task_epoch: i64,
    /// The model was asked to speak once more for it.
    pub asking: bool,
    /// It was too vague, or its number was read back.
    pub asked: bool,
    /// Its first words started the task.
    pub early: bool,
    /// All of it is with that task, or on its way.
    pub handed: bool,
    pub one_hearing: bool,
    /// A number in it waits for the person's yes.
    pub checking: bool,
    /// It was that yes.
    pub confirmed: bool,
    pub picture: Picture,
    pub said_chars: usize,
    pub reply_bytes: usize,
    /// The question on screen when it began: the only one it answers.
    pub question: String,
    pub paused_at_start: bool,
    /// It began while the app's own audio played, or just after.
    pub near_playback: bool,
    pub loss_told: bool,
    pub draft: Draft,
    /// The connection its audio went to.
    pub link: Option<ConnId>,
}

impl Turn {
    pub fn new(n: u32, task_epoch: i64, began: f64) -> Self {
        Self {
            n,
            task_epoch,
            began,
            ..Self::default()
        }
    }

    /// Nothing more of it is sent: its sound and its picture go.
    pub fn forget_sound(&mut self) {
        (self.buffer, self.picture) = (Vec::new(), Picture::None);
    }

    /// The task its first words started goes on: it has the whole sentence, or waits for a yes.
    pub fn settled(&self) -> bool {
        self.handed || self.checking
    }

    /// A transcript that does not fit counts as not heard: a part of it must not run without what takes it back.
    pub fn hear(&mut self, text: &str, one_hearing: bool) {
        self.heard_bytes += text.len() + 1;
        if self.heard_bytes <= MAX_HEARD {
            self.heard.push(text.to_owned());
        } else {
            self.heard.clear();
        }
        self.one_hearing = one_hearing;
    }

    pub fn heard(&self) -> String {
        self.heard.join(" ").trim().to_owned()
    }

    pub fn said_stop(&self) -> bool {
        self.intents.iter().any(|i| [PAUSE, STOP].contains(i))
    }

    pub fn did(&self, intent: &str) -> bool {
        self.done.contains(&intent)
    }

    /// Notes one intent, and whether it was done.
    pub fn note(&mut self, intent: &'static str, done: bool) {
        self.intents.push(intent);
        if done {
            self.done.push(intent);
        }
    }

    /// Lengths and loudness for the log.
    pub fn lengths(&self) -> Vec<(&'static str, Field)> {
        let mut fields = Vec::new();
        if self.loudest > 0.0 {
            fields.push((
                "level_db",
                Field::Number(tenth(20.0 * (self.loudest / 32768.0).log10())),
            ));
        }
        fields.push(("heard_len", size(self.heard().chars().count())));
        fields.push(("said_len", size(self.said_chars)));
        fields.push((
            "reply_s",
            Field::Number((self.reply_bytes as f64 / REPLY_BYTES_PER_S * 100.0).round() / 100.0),
        ));
        fields
    }
}

pub(crate) fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// The sentences still spoken of. One that is gone reads as an empty sentence of no task, which decides nothing.
pub(crate) struct Turns {
    kept: Vec<Turn>,
    gone: Turn,
}

impl Default for Turns {
    fn default() -> Self {
        Self {
            kept: Vec::new(),
            gone: Turn::new(0, NO_EPOCH, 0.0),
        }
    }
}

impl Turns {
    pub fn get(&self, n: u32) -> &Turn {
        self.kept.iter().rev().find(|t| t.n == n).unwrap_or(&self.gone)
    }

    pub fn at(&mut self, n: u32) -> &mut Turn {
        match self.kept.iter().rposition(|t| t.n == n) {
            Some(i) => &mut self.kept[i],
            None => {
                self.gone = Turn::new(0, NO_EPOCH, 0.0);
                &mut self.gone
            }
        }
    }

    pub fn add(&mut self, turn: Turn) {
        self.kept.push(turn);
    }

    pub fn keep(&mut self, wanted: impl Fn(u32) -> bool) {
        self.kept.retain(|t| wanted(t.n));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.kept.len()
    }
}
