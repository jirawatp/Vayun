//! Local speech intent policy. The caller passes NFKC/case-folded utterances,
//! original intent and answer tags, and a traditional-to-simplified converter.
//! A failed comparison is never permission to resume or answer a card.
use crate::numbers::to_compare;
use crate::words::{decimal, is_digit, is_word};

#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    pub running: bool,
    pub voice_paused: bool,
    pub other_paused: bool,
    pub hands_paused: bool,
    pub card: bool,
    pub queued: bool,
    pub echo: bool,
    pub overtaken: bool,
    pub quiet: bool,
    pub paused_at_start: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Heard<'a> {
    pub kind: Option<&'a str>,
    pub evidence: &'a str,
    pub transcript: &'a str,
    pub answer: Option<&'a str>,
    pub needs_which: bool,
    pub no_speech: bool,
    pub unsent_noise: bool,
    pub local: &'a str,
}

fn cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
}

/// Whether a character that counts as a syllable by itself is in the text.
/// The session answers in Chinese then, else in English.
pub fn has_cjk(text: &str) -> bool {
    text.chars().any(cjk)
}

fn letter(c: char) -> bool {
    !cjk(c) && is_word(c) && !decimal(c)
}

// Kana, Han and Hangul count individually. Other words allow one internal
// apostrophe. Only the immediate hold rule folds a curly apostrophe here.
fn scan(text: &str, command: bool) -> (usize, bool) {
    scan_tokens(text, command, |_| {}, |_| {})
}

fn scan_tokens(
    text: &str,
    command: bool,
    mut on_syllable: impl FnMut(char),
    mut on_word: impl FnMut(&str),
) -> (usize, bool) {
    let mut chars = text.char_indices().peekable();
    let mut count = 0;
    let mut held = false;
    let mut after_hold = false;
    let mut last_cjk = ('\0', '\0');
    while let Some((start, c)) = chars.next() {
        if cjk(c) {
            on_syllable(c);
            count += 1;
            held |= c == '停' || (last_cjk == ('等', '一') && c == '下');
            last_cjk = (last_cjk.1, c);
        } else if letter(c) {
            count += 1;
            while chars.next_if(|&(_, ch)| letter(ch)).is_some() {}
            let mut end = chars.peek().map_or(text.len(), |p| p.0);
            if chars
                .next_if(|&(_, ch)| ch == '\'' || (command && ch == '’'))
                .is_some()
                && chars.next_if(|&(_, ch)| letter(ch)).is_some()
            {
                while chars.next_if(|&(_, ch)| letter(ch)).is_some() {}
                end = chars.peek().map_or(text.len(), |p| p.0);
            }
            let word = &text[start..end];
            on_word(word);
            held |= matches!(word, "stop" | "wait" | "pause") || (after_hold && word == "on");
            after_hold = word == "hold";
        }
        if command && count > 4 {
            return (count, false);
        }
    }
    (count, held)
}

pub fn syllables(text: &str) -> usize {
    scan(text, false).0
}

pub fn hold(text: &str) -> bool {
    scan(text, true).1
}

/// Compare a partial utterance without granting permission to start its
/// task. The live session separately enforces timing, scope and echo rules.
pub fn enough_to_start(text: &str) -> Option<bool> {
    let mut shape = String::new();
    let ascii = text.is_ascii();
    let folded = if ascii {
        crate::normalize::nfkc_casefold(text)?
    } else {
        crate::normalize::nfkc_with_observer(text, |ch| append_word_shape(&mut shape, ch))?
    };
    if hold(&folded) {
        return Some(false);
    }
    let words = if ascii { &folded } else { &shape };
    let mut syllables = 0;
    let mut latin = 0;
    scan_tokens(
        words,
        false,
        |ch| {
            if !"嗯啊呃哦唔嘛呀哈噢欸诶".contains(ch) {
                syllables += 1;
            }
        },
        |word| {
            if !matches!(
                word,
                "uh" | "um"
                    | "umm"
                    | "er"
                    | "erm"
                    | "ah"
                    | "eh"
                    | "oh"
                    | "hm"
                    | "hmm"
                    | "mm"
                    | "mhm"
                    | "huh"
            ) {
                latin += 1;
            }
        },
    );
    Some(if syllables == 0 {
        latin >= 3
    } else {
        syllables + 2 * latin >= 4
    })
}

// Counting uses Python NFKC followed by lower(), unlike the command
// check above. Preserve only information seen by this token grammar.
// U+0130 lowers to i then a non-word combining dot. Other non-ASCII
// letters stay in the letter class after lowering and cannot become any
// ASCII filler letter. Both Greek sigma variants count the same way.
// An x is an ordinary non-filler letter. It cannot form a filler in any
// context. This is a private counting representation, never a transcript.
// A test compares this with real lowering for every Unicode scalar.
fn append_word_shape(out: &mut String, ch: char) {
    if ch.is_ascii() {
        out.push(ch.to_ascii_lowercase());
    } else if cjk(ch) {
        out.push(ch);
    } else if ch == '\u{130}' {
        out.push_str("i ");
    } else {
        out.push(if letter(ch) { 'x' } else { ' ' });
    }
}

fn plain(text: &str) -> String {
    text.chars().filter(|&ch| is_word(ch)).collect()
}

fn asks(text: &str) -> bool {
    text.contains(['?', '؟', '¿'])
}

fn blank(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

pub fn grounded(evidence: &str, transcript: &str) -> bool {
    let quoted = plain(&to_compare(evidence));
    if quoted.is_empty() {
        return false;
    }
    let text = plain(&to_compare(transcript));
    if text.len() < quoted.len() {
        return false;
    }
    let left = quoted.chars().next().is_some_and(is_digit);
    let right = quoted.chars().next_back().is_some_and(is_digit);
    if !left && !right {
        return text.contains(&quoted);
    }

    // A quote cannot split a decimal run at either end. Rejected matches
    // can overlap a good one ("1a1" in "01a1a1"). Keep prefix lengths
    // to avoid repeatedly scanning a long run of the same digit.
    let needle = quoted.as_bytes();
    let mut prefix = vec![0; needle.len()];
    let mut matched = 0;
    for i in 1..needle.len() {
        while matched != 0 && needle[matched] != needle[i] {
            matched = prefix[matched - 1];
        }
        if needle[matched] == needle[i] {
            matched += 1;
        }
        prefix[i] = matched;
    }
    matched = 0;
    for (i, byte) in text.bytes().enumerate() {
        while matched != 0 && byte != needle[matched] {
            matched = prefix[matched - 1];
        }
        if byte == needle[matched] {
            matched += 1;
        }
        if matched == needle.len() {
            // A full UTF-8 match starts and ends at character boundaries.
            let end = i + 1;
            if !(left
                && text[..end - matched]
                    .chars()
                    .next_back()
                    .is_some_and(decimal)
                || right && text[end..].chars().next().is_some_and(decimal))
            {
                return true;
            }
            matched = prefix[matched - 1];
        }
    }
    false
}

pub fn whole(
    evidence: &str,
    transcript: &str,
    simplify: impl Fn(&str) -> Option<String>,
) -> Option<bool> {
    if asks(transcript) {
        return Some(false);
    }
    let quoted = simplify(&plain(&to_compare(evidence)))?;
    Some(!quoted.is_empty() && quoted == simplify(&plain(&to_compare(transcript)))?)
}

// Each cell holds (total edits, longest consecutive run, current run).
// Lexicographic order resolves ties exactly as in the original policy.
type Cell = (usize, usize, usize);

fn edited((edits, longest, run): Cell) -> Cell {
    (edits + 1, longest.max(run + 1), run + 1)
}

fn near_part(heard: &str, said: &[char]) -> (usize, usize) {
    // All starting offsets in the app's reply are equally good.
    let mut row = vec![(0, 0, 0); said.len() + 1];
    for (i, h) in heard.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = (i + 1, i + 1, i + 1);
        for (j, &s) in said.iter().enumerate() {
            let up = row[j + 1];
            let substitution = if h == s {
                (diagonal.0, diagonal.1, 0)
            } else {
                edited(diagonal)
            };
            row[j + 1] = substitution.min(edited(up)).min(edited(row[j]));
            diagonal = up;
        }
    }
    let (edits, longest, _) = row.into_iter().min().unwrap();
    (edits, longest)
}

// Bound both the single DP row and total work across all recent playback.
// None means the session cannot safely distinguish a user from playback.
const MAX_ECHO_BYTES: usize = 64 * 1024;
const MAX_ECHO_CELLS: usize = 2_000_000;

pub fn echoes(
    heard: &str,
    local: &str,
    app_said: &[&str],
    simplify: impl Fn(&str) -> Option<String>,
) -> Option<bool> {
    let mut source = MAX_ECHO_BYTES.checked_sub(app_said.len())?;
    let mut converted = MAX_ECHO_BYTES;
    let mut cells = MAX_ECHO_CELLS;
    let mut normalize = |s: &str| {
        source = source.checked_sub(s.len())?;
        let result = simplify(&plain(s))?;
        converted = converted.checked_sub(result.len())?;
        Some(result)
    };
    let heard = normalize(heard)?;
    let local = normalize(local)?;
    let queries = [
        (heard.as_str(), heard.chars().count()),
        (
            local.as_str(),
            if heard == local {
                0
            } else {
                local.chars().count()
            },
        ),
    ];
    for phrase in app_said {
        let said = normalize(phrase)?;
        if said.is_empty() {
            continue;
        }
        let mut reply = None;
        for (words, len) in queries {
            if len == 0 {
                continue;
            }
            if said.contains(words) {
                return Some(true);
            }
            if len < 4 {
                continue;
            }
            let chars = reply.get_or_insert_with(|| said.chars().collect::<Vec<_>>());
            if chars.len() < len - len / 3 {
                continue;
            }
            cells = cells.checked_sub(len.checked_mul(chars.len())?)?;
            let (edits, run) = near_part(words, chars);
            if edits <= len / 3 && run <= 2 {
                return Some(true);
            }
        }
    }
    Some(false)
}

fn agreement(
    h: Heard<'_>,
    simplify: &impl Fn(&str) -> Option<String>,
) -> Option<(bool, &'static str)> {
    let agrees = blank(h.local)
        || (!asks(h.local)
            && simplify(&plain(h.transcript))?.contains(&simplify(&plain(h.local))?));
    let meant = if blank(h.transcript) {
        // Only a resume can rely on a quote and local hearing alone.
        h.kind == Some("resume") && !asks(h.evidence) && whole(h.evidence, h.local, simplify)?
    } else {
        agrees && whole(h.evidence, h.transcript, simplify)?
    };
    let why = if agrees {
        "not_grounded"
    } else {
        "local_differs"
    };
    Some((meant, why))
}

/// Choose an intent only. The session retains responsibility for ownership,
/// applying the action, and checking that the same question is still open.
pub fn decide<'a>(
    heard: Heard<'a>,
    state: State,
    simplify: impl Fn(&str) -> Option<String>,
) -> Option<(&'static str, &'a str)> {
    let idle = if state.running { "default" } else { "nothing" };
    let spoken = !blank(heard.transcript);
    let Some(kind) = heard.kind else {
        return Some(if !spoken && (heard.no_speech || heard.unsent_noise) {
            ("release", "")
        } else {
            (idle, "no_call")
        });
    };
    let proven = || spoken && grounded(heard.evidence, heard.transcript);
    Some(match kind {
        "pause" | "stop" if !state.running => ("nothing", "no_task"),
        "pause" => ("pause", ""),
        "stop" => {
            let paused = state.voice_paused || state.hands_paused || state.other_paused;
            if paused
                && state.paused_at_start.unwrap_or(paused)
                && !state.overtaken
                && !state.echo
                && agreement(heard, &simplify)?.0
            {
                ("exit", "")
            } else {
                ("pause", "")
            }
        }
        "request" | "change" | "answer" | "cancel_queued" if state.echo => (idle, "echo"),
        "request" | "change" => {
            if !proven() {
                (idle, "not_grounded")
            } else if heard.needs_which {
                ("ask_which", "")
            } else if !state.running {
                ("request", "")
            } else if kind == "change" {
                ("steer", "")
            } else {
                ("queue", "")
            }
        }
        "answer" if !state.card => (idle, "no_card"),
        "answer" => {
            let (meant, why) = agreement(heard, &simplify)?;
            if !meant || !matches!(heard.answer, Some("allow" | "deny")) {
                ("default", why)
            } else if heard.answer == Some("allow") && state.quiet {
                ("default", "quiet")
            } else {
                ("answer", "")
            }
        }
        "resume" if state.echo => ("default", "echo"),
        "resume" if state.other_paused => ("default", "not_voice_paused"),
        "resume" if state.voice_paused || state.hands_paused => {
            let (meant, why) = agreement(heard, &simplify)?;
            if !meant {
                ("default", why)
            } else if state.quiet {
                ("default", "quiet")
            } else {
                ("resume", "")
            }
        }
        "resume" if state.running => {
            let (meant, why) = agreement(heard, &simplify)?;
            if meant {
                ("release", "")
            } else {
                ("default", why)
            }
        }
        "resume" => ("nothing", "not_paused"),
        "cancel_queued" if state.queued && proven() => ("cancel_queued", ""),
        "cancel_queued" => ("nothing", "nothing_queued"),
        "ack" if proven() => ("release", ""),
        "ack" => (idle, "not_grounded"),
        _ => (idle, kind),
    })
}

#[cfg(test)]
mod early_tests {
    use super::*;

    #[test]
    fn early_count_honors_controls_fillers_and_mixed_thresholds() {
        for (text, expected) in [
            ("", false),
            ("uh UM oh 嗯哎", false),
            ("Open Calculator", false),
            ("Open Calculator and", true),
            ("stop a b c", false),
            ("stop a b c d", true),
            ("hold on please", false),
            ("Wait a moment", false),
            ("打 Calculator", false),
            ("打开 Calculator", true),
            ("嗯嗯嗯嗯啊", false),
            ("请停一下", false),
            ("停一下再说", true),
            ("กา ขา คา", true),
            ("가나다라", true),
            ("a b'c", false),
            ("a b’c", true),
            ("a b'c'd", true),
            ("a ΐb", false),
            ("a İb", true),
            ("a \u{345}b", false),
            ("Ａ Ｂ Ｃ", true),
            ("a 1 b 2", false),
        ] {
            assert_eq!(enough_to_start(text), Some(expected), "{text:?}");
        }
    }

    #[test]
    fn the_word_shape_counts_every_scalar_as_its_lowercase() {
        for ch in ('\u{80}'..=char::MAX).filter(|c| is_word(*c)) {
            // Only what NFKC leaves as it is reaches the shape.
            if crate::normalize::nfkc_with_observer(&ch.to_string(), |_| ()) != Some(ch.into()) {
                continue;
            }
            let mut shape = String::new();
            append_word_shape(&mut shape, ch);
            let lowered: String = ch
                .to_lowercase()
                .map(|c| match c {
                    _ if c.is_ascii() || cjk(c) => c,
                    _ if letter(c) => 'x',
                    _ => ' ',
                })
                .collect();
            assert_eq!(shape, lowered, "U+{:04X}", u32::from(ch));
        }
    }

    #[test]
    fn malformed_input_never_starts_a_task() {
        assert_eq!(enough_to_start("open the calculator\0stop"), None);
        assert_eq!(enough_to_start(&"a".repeat(65537)), None);
        assert_eq!(enough_to_start(&"\u{fdfa}".repeat(4096)), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(s: &str) -> Option<String> {
        Some(s.replace("繼續", "继续"))
    }

    fn said<'a>(kind: &'a str, text: &'a str) -> Heard<'a> {
        Heard {
            kind: Some(kind),
            evidence: text,
            transcript: text,
            ..Heard::default()
        }
    }

    #[test]
    fn one_syllable_character_decides_the_language_of_a_message() {
        for (text, expected) in [
            ("", false),
            ("Open Notes", false),
            ("เปิด", false),
            ("open 备忘录", true),
        ] {
            assert_eq!(has_cjk(text), expected, "{text}");
        }
    }

    #[test]
    fn holds_are_short_and_honor_word_boundaries_and_apostrophes() {
        for s in [
            "停",
            "请停一下",
            "暂停",
            "等-一-下",
            "hold, on!",
            "stop for a moment.",
            "i’m here now wait",
        ] {
            assert!(hold(s));
        }
        for s in [
            "先停一下吧",
            "stop for a few minutes",
            "waiting",
            "don't stop's",
            "hold it on",
            "",
        ] {
            assert!(!hold(s));
        }
        assert_eq!(syllables("私は한猫, don't 42!"), 5);
        assert_eq!(syllables("rock'n'roll"), 2);
        assert_eq!(syllables("i’m here"), 3);
    }

    #[test]
    fn evidence_must_not_clip_numbers_at_either_end() {
        assert!(!grounded("200", "pay 2000"));
        assert!(!grounded("200", "pay 1200"));
        assert!(!grounded("200", "pay ١200"));
        assert!(grounded("200", "pay two hundred"));
        assert!(grounded("1a1", "01a1a1"));
        assert!(!grounded("?", "what?"));
        assert!(grounded("go ahead", "yes, go ahead!"));
        assert!(!grounded("继续", "繼續"));
        assert_eq!(whole("继续", "繼續", convert), Some(true));
    }

    #[test]
    fn echo_uses_the_best_substring_and_limits_consecutive_edits() {
        assert_eq!(near_part("abcd", &['x', 'a', 'b', 'd', 'y']), (1, 1));
        assert_eq!(near_part("abcdef", &[]), (6, 6));
        assert_eq!(echoes("繼續", "", &["请继续"], convert), Some(true));
        assert_eq!(echoes("红色", "位置", &["名字或位置"], convert), Some(true));
        assert_eq!(
            echoes("名字和位置", "", &["请说名字或位置"], convert),
            Some(true)
        );
        assert_eq!(echoes("那一个", "", &["哪一个"], convert), Some(false));
        assert_eq!(echoes("xyzabcdef", "", &["abcdef"], convert), Some(false));
        assert_eq!(echoes("xyabcdef", "", &["abcdef"], convert), Some(true));
    }

    #[test]
    fn failed_conversion_and_excess_work_are_inconclusive() {
        let bad = |_: &str| None;
        assert_eq!(echoes("yes", "", &["yes"], bad), None);
        assert_eq!(whole("yes", "yes", bad), None);
        let state = State {
            voice_paused: true,
            running: true,
            ..State::default()
        };
        assert_eq!(decide(said("resume", "yes"), state, bad), None);
        assert_eq!(
            decide(said("pause", "stop"), state, bad),
            Some(("pause", ""))
        );
        assert_eq!(echoes(&"a".repeat(MAX_ECHO_BYTES), "b", &[], convert), None);
        assert_eq!(
            echoes(&"a".repeat(1600), "", &[&"b".repeat(1600)], convert),
            None
        );
    }

    #[test]
    fn no_speech_and_unsupported_intents_cannot_start_a_task() {
        let idle = State::default();
        let running = State {
            running: true,
            ..idle
        };
        let silent = Heard {
            no_speech: true,
            ..Heard::default()
        };
        assert_eq!(decide(silent, running, convert), Some(("release", "")));
        let speech = Heard {
            transcript: "hello",
            ..silent
        };
        assert_eq!(
            decide(speech, running, convert),
            Some(("default", "no_call"))
        );
        assert_eq!(
            decide(said("question", "how"), idle, convert),
            Some(("nothing", "question"))
        );
        assert_eq!(
            decide(said("unclear", "what"), running, convert),
            Some(("default", "unclear"))
        );
    }

    #[test]
    fn exiting_requires_a_preexisting_pause_and_a_current_whole_utterance() {
        let stop = said("stop", "quit");
        let user = State {
            running: true,
            other_paused: true,
            ..State::default()
        };
        assert_eq!(decide(stop, user, convert), Some(("exit", "")));
        for state in [
            State {
                paused_at_start: Some(false),
                ..user
            },
            State {
                overtaken: true,
                ..user
            },
            State { echo: true, ..user },
            State {
                other_paused: false,
                ..user
            },
        ] {
            assert_eq!(decide(stop, state, convert), Some(("pause", "")));
        }
        assert_eq!(
            decide(
                Heard {
                    local: "do not quit",
                    ..stop
                },
                user,
                convert
            ),
            Some(("pause", ""))
        );
        assert_eq!(
            decide(said("resume", "continue"), user, convert),
            Some(("default", "not_voice_paused"))
        );
    }

    #[test]
    fn a_local_only_resume_needs_two_matching_hearings() {
        let state = State {
            running: true,
            hands_paused: true,
            ..State::default()
        };
        let resume = Heard {
            evidence: "继续",
            local: "繼續",
            kind: Some("resume"),
            ..Heard::default()
        };
        assert_eq!(decide(resume, state, convert), Some(("resume", "")));
        for h in [
            Heard {
                evidence: "继续?",
                ..resume
            },
            Heard {
                local: "先不要继续",
                ..resume
            },
            Heard {
                local: "继续؟",
                ..resume
            },
            Heard {
                local: "",
                ..resume
            },
        ] {
            assert_eq!(decide(h, state, convert).unwrap().0, "default");
        }
        let quiet = State {
            quiet: true,
            ..state
        };
        assert_eq!(decide(resume, quiet, convert), Some(("default", "quiet")));
    }

    #[test]
    fn answers_require_the_card_the_whole_sentence_and_no_echo() {
        let card = State {
            running: true,
            card: true,
            ..State::default()
        };
        let yes = Heard {
            answer: Some("allow"),
            ..said("answer", "yes")
        };
        assert_eq!(decide(yes, card, convert), Some(("answer", "")));
        for (state, why) in [
            (
                State {
                    card: false,
                    ..card
                },
                "no_card",
            ),
            (State { echo: true, ..card }, "echo"),
            (
                State {
                    quiet: true,
                    ..card
                },
                "quiet",
            ),
        ] {
            assert_eq!(decide(yes, state, convert), Some(("default", why)));
        }
        let deny = Heard {
            answer: Some("deny"),
            ..said("answer", "no")
        };
        assert_eq!(
            decide(
                deny,
                State {
                    quiet: true,
                    ..card
                },
                convert
            ),
            Some(("answer", ""))
        );
        for transcript in ["not yes", "¿yes", "yes?", "yes؟", ""] {
            let request = Heard { transcript, ..yes };
            assert_eq!(
                decide(request, card, convert),
                Some(("default", "not_grounded"))
            );
        }
        let mismatch = Heard {
            local: "not yes",
            ..yes
        };
        assert_eq!(
            decide(mismatch, card, convert),
            Some(("default", "local_differs"))
        );
    }

    #[test]
    fn requests_changes_and_queue_updates_require_evidence() {
        let idle = State::default();
        let busy = State {
            running: true,
            queued: true,
            ..idle
        };
        let request = said("request", "open");
        let change = said("change", "open");
        let cancel = said("cancel_queued", "cancel");
        assert_eq!(decide(request, idle, convert), Some(("request", "")));
        assert_eq!(decide(request, busy, convert), Some(("queue", "")));
        assert_eq!(decide(change, busy, convert), Some(("steer", "")));
        let ambiguous = Heard {
            needs_which: true,
            ..change
        };
        assert_eq!(decide(ambiguous, busy, convert), Some(("ask_which", "")));
        assert_eq!(decide(cancel, busy, convert), Some(("cancel_queued", "")));
        assert_eq!(
            decide(cancel, idle, convert),
            Some(("nothing", "nothing_queued"))
        );
        for h in [request, change, said("ack", "ok")] {
            let unproven = Heard {
                evidence: "unrelated",
                ..h
            };
            assert_eq!(
                decide(unproven, busy, convert),
                Some(("default", "not_grounded"))
            );
        }
    }
}
