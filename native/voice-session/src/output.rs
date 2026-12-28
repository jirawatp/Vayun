//! What the host does next, in order.

use std::fmt;

use vayun_realtime::port::{instructions, intent_tool, Tool};
use vayun_realtime::rules::TaskView;

use crate::event::Event;

/// One connection to the voice model. A new one is opened for each, so nothing late is taken for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnId(pub(crate) u64);

/// What a connection is opened with.
#[derive(Clone, PartialEq)]
pub struct Opening {
    pub id: ConnId,
    /// The question on screen may be answered aloud.
    pub answers: bool,
    /// The person's language (its tag in Settings), when picked and not refused before.
    pub language: Option<String>,
    /// The task now, for a profile that is told of it.
    pub task: Option<TaskView>,
}

impl Opening {
    pub fn instructions(&self) -> String {
        instructions(self.answers)
    }

    pub fn tools(&self) -> Vec<Tool> {
        vec![intent_tool()]
    }
}

impl fmt::Debug for Opening {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Opening({}, answers: {})", self.id.0, self.answers)
    }
}

/// One thing to do on the open connection. Each is a method of `VoiceConnection`.
#[derive(Clone, PartialEq)]
pub enum Send {
    SpeechStart,
    /// 16 kHz PCM16, at most [`crate::Profile::buffered_audio`] bytes or one block.
    Audio(Vec<u8>),
    /// One JPEG, only after audio of the same sentence. `task`: the running task's window, under its own switch. Else the
    /// whole screen while no task runs, under the other one. The connection checks the same switch again.
    Frame {
        task: bool,
        jpeg: Vec<u8>,
    },
    SpeechEnd,
    /// Told before a sentence, a reply or a sign of life when it changed.
    Task(TaskView),
    /// What the person said before, as context.
    Context(String),
    ToolResult {
        call_id: String,
        result: String,
    },
    /// A tool result the model speaks after.
    Respond {
        call_id: String,
        result: String,
    },
    /// A text of this computer the model reads out. The reply can call nothing.
    Say(String),
    Interrupt,
    KeepAlive,
}

impl fmt::Debug for Send {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SpeechStart => f.write_str("SpeechStart"),
            Self::Audio(pcm) => write!(f, "Audio({} bytes)", pcm.len()),
            Self::Frame { task, jpeg } => write!(f, "Frame(task: {task}, {} bytes)", jpeg.len()),
            Self::SpeechEnd => f.write_str("SpeechEnd"),
            Self::Task(_) => f.write_str("Task"),
            Self::Context(text) => write!(f, "Context({} bytes)", text.len()),
            Self::ToolResult { result, .. } => write!(f, "ToolResult({} bytes)", result.len()),
            Self::Respond { result, .. } => write!(f, "Respond({} bytes)", result.len()),
            Self::Say(text) => write!(f, "Say({} bytes)", text.len()),
            Self::Interrupt => f.write_str("Interrupt"),
            Self::KeepAlive => f.write_str("KeepAlive"),
        }
    }
}

/// A value of a log line. It cannot carry a word that was heard, said or shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Code(&'static str),
    Count(i64),
    Number(f64),
    Flag(bool),
}

pub(crate) fn size(n: usize) -> Field {
    Field::Count(i64::try_from(n).unwrap_or(i64::MAX))
}

/// One line for the run log: lengths, times and fixed codes only.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub event: &'static str,
    pub fields: Vec<(&'static str, Field)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Event(Event),
    /// Open a connection off this thread, then [`crate::Session::connected`].
    Connect(Opening),
    /// Close it, or stop opening it. What it still owes is passed to [`crate::Session::model`] as usage.
    Close(ConnId),
    /// Do this on the connection, and pass the events it returns to [`crate::Session::model`]. When it fails:
    /// [`crate::Session::link_lost`].
    Send(ConnId, Send),
    /// Take the task's window (`task`) or the idle screen now, off this thread, then [`crate::Session::picture`].
    /// Nothing is sent yet.
    TakePicture {
        sentence: u32,
        task: bool,
    },
    /// Give the speech detector a fresh state: the sentence was cut at its longest.
    ResetDetector,
    Mark(Mark),
}
