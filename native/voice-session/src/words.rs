//! The local rules on words, from `vayun-speech`, each with the answer that keeps the person in control when it cannot
//! be had (`bridge/windows/voice_decide.py`, `voice_numbers.py`).
//!
//! The rules read text as compared (NFKC, case folded). A text past the bound, or one that cannot be folded, has no
//! answer: it may be a hold, may be the app's echo, may differ in a number, and never starts, resumes or allows anything.

use vayun_speech::policy::{self, Heard, State};
use vayun_speech::{numbers, overlap, t2s, uppercase};

/// One field at most, as the Windows adapter allows.
const MAX_TEXT: usize = 64 * 1024;
/// A sentence this short may be a command (`voice_decide.HOLD_MAX_SYLLABLES`).
pub const HOLD_MAX_SYLLABLES: i64 = 4;

fn folded(text: &str) -> Option<String> {
    if text.len() > MAX_TEXT || text.contains('\0') {
        return None;
    }
    vayun_speech::normalize::nfkc_casefold(text).filter(|t| t.len() <= MAX_TEXT)
}

/// A short sentence with a holding word.
pub fn hold(text: &str) -> bool {
    folded(text).is_none_or(|t| policy::hold(&t))
}

pub fn enough_to_start(text: &str) -> bool {
    text.len() <= MAX_TEXT && policy::enough_to_start(text) == Some(true)
}

/// Spoken length, or -1 when it cannot be told.
pub fn syllables(text: &str) -> i64 {
    folded(text)
        .and_then(|t| i64::try_from(policy::syllables(&t)).ok())
        .unwrap_or(-1)
}

/// The quoted words are in the transcript.
pub fn grounded(evidence: &str, transcript: &str) -> bool {
    match (folded(evidence), folded(transcript)) {
        (Some(e), Some(t)) => policy::grounded(&e, &t),
        _ => false,
    }
}

/// These words are part of what the app itself just said.
pub fn echoes(heard: &str, local: &str, app_said: &[&str]) -> bool {
    let said: Option<Vec<String>> = app_said.iter().map(|text| folded(text)).collect();
    let (Some(heard), Some(local), Some(said)) = (folded(heard), folded(local), said) else {
        return true;
    };
    let said: Vec<&str> = said.iter().map(String::as_str).collect();
    policy::echoes(&heard, &local, &said, t2s::simplify).unwrap_or(true)
}

/// The one table: what a sentence's kind and words do. The kind and the answer are exact tags, never folded.
pub fn decide(heard: Heard<'_>, state: State) -> (&'static str, &'static str) {
    let fallback = if state.running && matches!(heard.kind, Some("pause" | "stop")) {
        ("pause", "")
    } else {
        ("default", "not_grounded")
    };
    let texts = (folded(heard.evidence), folded(heard.transcript), folded(heard.local));
    let (Some(evidence), Some(transcript), Some(local)) = texts else {
        return fallback;
    };
    let kind = heard.kind.map(kind_code);
    let heard = Heard {
        kind,
        evidence: &evidence,
        transcript: &transcript,
        local: &local,
        ..heard
    };
    policy::decide(heard, state, t2s::simplify).map_or(fallback, |(action, reason)| (action, reason_code(reason)))
}

/// A model's kind as one of the known ones. Anything else is `unclear`, so none of its text gets further.
pub fn kind_code(kind: &str) -> &'static str {
    use vayun_realtime::port::{KINDS, START_TASK, STEER};
    KINDS
        .into_iter()
        .chain([STEER, START_TASK])
        .find(|known| *known == kind)
        .unwrap_or("unclear")
}

fn reason_code(reason: &str) -> &'static str {
    const REASONS: [&str; 12] = [
        "",
        "no_call",
        "no_task",
        "echo",
        "not_grounded",
        "no_card",
        "quiet",
        "local_differs",
        "not_voice_paused",
        "not_paused",
        "nothing_queued",
        "not_whole",
    ];
    REASONS
        .into_iter()
        .find(|known| *known == reason)
        .unwrap_or_else(|| kind_code(reason))
}

/// It has a number that must not be wrong.
pub fn needs_checking(text: &str) -> bool {
    folded(text).is_none_or(|t| numbers::needs_checking(&t))
}

/// The whole of it is a yes.
pub fn is_yes(text: &str) -> bool {
    folded(text).is_some_and(|t| numbers::is_yes(&t))
}

fn in_digits(text: &str) -> Option<String> {
    (text.len() <= MAX_TEXT).then(|| uppercase::in_digits(text, false))
}

/// The numbers in the text as a question, or None when they cannot be shown.
pub fn read_back(text: &str) -> Option<String> {
    let text = in_digits(text)?;
    Some(numbers::read_back(&text, &folded(&text)?)).filter(|shown| !shown.trim().is_empty())
}

/// The numbers in the text as they were heard, or None when they cannot be shown.
pub fn heard_once(text: &str) -> Option<String> {
    let text = in_digits(text)?;
    Some(numbers::heard_once(&text, &folded(&text)?)).filter(|shown| !shown.trim().is_empty())
}

/// The hearings of one sentence differ in a number. True when that cannot be told.
pub fn numbers_conflict(hearings: &[&str]) -> bool {
    let texts: Option<Vec<String>> = hearings
        .iter()
        .map(|text| in_digits(text).as_deref().and_then(folded))
        .collect();
    texts.is_none_or(|texts| numbers::numbers_conflict(&texts.iter().map(String::as_str).collect::<Vec<_>>()))
}

/// The quote has a number that the transcript does not have there. True when that cannot be told.
pub fn quote_differs(quote: &str, transcript: &str) -> bool {
    match (folded(quote), folded(transcript)) {
        (Some(quote), Some(transcript)) => numbers::quote_differs(&quote, &transcript),
        _ => true,
    }
}

/// Speech over a reply that may only be a backchannel.
pub fn possible_ack(text: &str, speech_s: f64, finished: bool) -> bool {
    folded(text).is_some_and(|t| overlap::possible_ack(&t, speech_s, finished))
}

/// Without letters or digits there are no words in it.
pub fn blank(text: &str) -> bool {
    text.trim().is_empty()
}
