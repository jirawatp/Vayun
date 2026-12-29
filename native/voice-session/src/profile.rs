//! What differs between the voice providers, as far as the session has to know (`live_gemini.py`,
//! `live_openai_realtime.py`, `live_openrouter.py`, `live_qwen.py`). Their wire formats are `vayun-realtime`'s.

/// Whose voice it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Gemini,
    OpenAi,
    OpenRouter,
    Qwen,
}

impl Provider {
    pub fn id(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::OpenAi => "openai",
            Self::OpenRouter => "openrouter",
            Self::Qwen => "qwen",
        }
    }
}

/// What a provider's connection can do. The host may turn a field off when its connection cannot do it, or on when it
/// learned to: nothing is asked of a connection that its profile does not have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    pub provider: Provider,
    /// Its first settings carry the person's language, so a refusal can be about that. OpenRouter's goes with each
    /// sentence. Qwen is not told it.
    pub language_at_setup: bool,
    /// It takes a picture with a sentence. The consent of the connection has to share the screen too: the task's window
    /// and the whole screen each under their own switch.
    pub pictures: bool,
    /// It is told the task's state, which picks its rules. Without it the ear still names kinds, by its tool alone.
    pub task: bool,
    /// It is told what the person said before, when it opens.
    pub context: bool,
    /// It can speak after a tool result, in a reply of its own.
    pub respond: bool,
    /// It can read out a text of this computer.
    pub say: bool,
    /// Its direct replies are heard: a question must not be asked twice.
    pub plays_direct_replies: bool,
    /// It says when it has all of a sentence.
    pub reports_committed: bool,
    /// Audio kept here goes up in pieces of this many bytes.
    pub buffered_audio: usize,
    /// It is told that it is still wanted after this many idle seconds.
    pub keep_alive_s: f64,
    /// It is replaced between sentences once it is this old.
    pub renew_after_s: f64,
}

impl Profile {
    /// What `native/realtime` can do with each provider. A connection that only talks has `pictures`, `task`, `context` and
    /// `say` off.
    pub fn of(provider: Provider) -> Self {
        let (keep_alive_s, renew_after_s) = match provider {
            Provider::Gemini => (60.0, 50.0 * 60.0),
            Provider::OpenAi => (120.0, 50.0 * 60.0),
            Provider::OpenRouter => (120.0, 25.0 * 60.0),
            Provider::Qwen => (120.0, 110.0 * 60.0),
        };
        Self {
            provider,
            language_at_setup: matches!(provider, Provider::Gemini | Provider::OpenAi),
            pictures: true,
            task: true,
            context: provider != Provider::Qwen,
            respond: true,
            say: provider == Provider::Gemini,
            plays_direct_replies: false,
            reports_committed: true,
            buffered_audio: 6400,
            keep_alive_s,
            renew_after_s,
        }
    }
}
