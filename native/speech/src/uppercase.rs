//! Uppercase output of the streaming command recognizer. Preserve the
//! original punctuation and never convert only part of a number run.
use crate::words::is_word;
use std::fmt::Write;

fn separator(c: char) -> bool {
    c != '_' && !is_word(c)
}

fn number(word: &str) -> Option<u32> {
    const SMALL: [&str; 19] = [
        "ONE",
        "TWO",
        "THREE",
        "FOUR",
        "FIVE",
        "SIX",
        "SEVEN",
        "EIGHT",
        "NINE",
        "TEN",
        "ELEVEN",
        "TWELVE",
        "THIRTEEN",
        "FOURTEEN",
        "FIFTEEN",
        "SIXTEEN",
        "SEVENTEEN",
        "EIGHTEEN",
        "NINETEEN",
    ];
    const TENS: [&str; 8] = [
        "TWENTY", "THIRTY", "FORTY", "FIFTY", "SIXTY", "SEVENTY", "EIGHTY", "NINETY",
    ];
    match word {
        "HUNDRED" => Some(100),
        "THOUSAND" => Some(1_000),
        "MILLION" => Some(1_000_000),
        // These extend a possible number but prevent digit conversion.
        "ZERO" | "OH" | "POINT" | "BILLION" => Some(0),
        _ => SMALL
            .iter()
            .position(|&w| w == word)
            .map(|i| i as u32 + 1)
            .or_else(|| {
                TENS.iter()
                    .position(|&w| w == word)
                    .map(|i| (i as u32 + 2) * 10)
            }),
    }
}

// Byte offsets preserve Unicode word boundaries and the exact intervening text.
fn tokens(text: &str) -> impl Iterator<Item = (usize, usize, u32)> + '_ {
    let mut start = 0;
    text.match_indices(separator)
        .chain(std::iter::once((text.len(), "")))
        .filter_map(move |(end, sep)| {
            let at = start;
            start = end + sep.len();
            if at == end {
                return None;
            }
            number(&text[at..end]).map(|value| (at, end, value))
        })
}

pub fn ends_on_a_number(text: &str) -> bool {
    tokens(text).any(|(_, end, _)| {
        let tail = &text[end..];
        let tail = tail.strip_prefix(" AND").unwrap_or(tail);
        tail.is_empty() || tail == "\n" || tail.starts_with('"')
    })
}

// A single spoken group permits "TWELVE HUNDRED" as well as "ONE HUNDRED".
fn group(words: &[u32]) -> Option<u32> {
    let (base, rest) = match words {
        [n @ 1..=19, 100, rest @ ..] => (*n * 100, rest),
        _ => (0, words),
    };
    match rest {
        [] if base != 0 => Some(base),
        [n @ 1..=99] => Some(base + *n),
        [t @ 20..=90, u @ 1..=9] => Some(base + *t + *u),
        _ => None,
    }
}

fn spoken(mut words: &[u32]) -> Option<u32> {
    let mut total = 0;
    for scale in [1_000_000, 1_000] {
        if let Some(at) = words.iter().position(|&v| v == scale) {
            total += group(&words[..at])? * scale;
            words = &words[at + 1..];
        }
    }
    if !words.is_empty() {
        total += group(words)?;
    }
    (total >= 100).then_some(total)
}

fn ordinal(word: &str) -> bool {
    matches!(
        word,
        "FIRST"
            | "SECOND"
            | "THIRD"
            | "FIFTH"
            | "EIGHTH"
            | "NINTH"
            | "TWELFTH"
            | "FOURTH"
            | "SIXTH"
            | "SEVENTH"
            | "TENTH"
            | "ELEVENTH"
            | "HUNDREDTH"
    ) || word
        .strip_suffix("TIETH")
        .or_else(|| word.strip_suffix("TEENTH"))
        .is_some_and(|prefix| !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_uppercase()))
}

fn first_word(s: &str) -> &str {
    s.split(separator).next().unwrap_or_default()
}

pub fn in_digits(text: &str, more_to_come: bool) -> String {
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    let mut stream = tokens(text).peekable();
    while let Some((start, mut end, first)) = stream.next() {
        // Three four-word groups, separated by MILLION and THOUSAND.
        // Consume the entire run even when it cannot fit the grammar.
        let mut words = [0; 14];
        words[0] = first;
        let mut len = 1;
        while let Some(&(next, stop, value)) = stream.peek() {
            if &text[end..next] != " " {
                break;
            }
            if let Some(slot) = words.get_mut(len) {
                *slot = value;
            }
            len += 1;
            end = stop;
            stream.next();
        }
        let Some(value) = words.get(..len).and_then(spoken) else {
            continue;
        };
        let after = &text[end..];
        if (more_to_come && !after.starts_with(' '))
            || after
                .strip_prefix(' ')
                .is_some_and(|tail| ordinal(first_word(tail)))
            || (matches!(words[len - 1], 100 | 1_000 | 1_000_000)
                && after
                    .strip_prefix(" AND ")
                    .is_some_and(|tail| number(first_word(tail)).is_some()))
            || ["HUNDRED AND ", "THOUSAND AND ", "MILLION AND "]
                .iter()
                .any(|&s| text[..start].ends_with(s))
        {
            continue;
        }
        output.push_str(&text[copied..start]);
        write!(output, "{value}").expect("writing to a String");
        copied = end;
    }
    output.push_str(&text[copied..]);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_end_includes_quotes_and_unfinished_conjunctions() {
        for t in [
            "ONE",
            "TEN AND",
            "OH\n",
            "POINT",
            "BILLION",
            r#"heard "SIXTEEN" then"#,
            r#""NINE AND"."#,
        ] {
            assert!(ends_on_a_number(t), "{t}");
        }
        for t in [
            "one", "SOMEONE", "1ONE", "_ONE", "四ONE", "ONE!", "ONE ", "ONE AND?", "FIVE\r\n",
        ] {
            assert!(!ends_on_a_number(t), "{t}");
        }
        let partial = r#"so far: "ADD ONE THOUSAND TWO HUNDRED PLUS ONE HUNDRED TWENTY". Go on"#;
        assert_eq!(
            in_digits(partial, true),
            r#"so far: "ADD 1200 PLUS ONE HUNDRED TWENTY". Go on"#
        );
    }

    #[test]
    fn ambiguous_runs_and_ordinals_are_never_partially_converted() {
        for t in [
            "TWO HUNDRED FIFTIETH ROW", "ONE HUNDRED FIRST", "ONE HUNDRED THIRTEENTH.",
            "ONE THOUSAND AND TWO HUNDRED", "ONE HUNDRED POINT FIVE", "THREE HUNDRED OH",
            "ONE TWO THREE", "TWENTY TWENTY SIX", "TWO THOUSAND THREE THOUSAND",
            "ONE HUNDRED ONE HUNDRED ONE HUNDRED ONE HUNDRED ONE HUNDRED ONE HUNDRED ONE HUNDRED ONE",
            "one hundred", "ONE HUNDRED_1", "零ONE HUNDRED", "ONE  HUNDRED",
        ] {
            assert_eq!(in_digits(t, false), t);
        }
    }

    #[test]
    fn scales_and_independent_groups_preserve_separators() {
        let words = "ONE HUNDRED TWENTY NINE MILLION THREE HUNDRED THIRTY FIVE THOUSAND SEVEN HUNDRED NINETY SIX";
        assert_eq!(in_digits(words, false), "129335796");
        assert_eq!(
            in_digits("TWO MILLION FIVE, TWELVE HUNDRED", false),
            "2000005, 1200"
        );
        assert_eq!(
            in_digits("ONE HUNDRED TEN AND ONE HUNDRED FIVE", false),
            "110 AND 105"
        );
        assert_eq!(in_digits("ONE HUNDRED FIRSTLY", false), "100 FIRSTLY");
        assert_eq!(in_digits("“ONE HUNDRED”", false), "“100”");
    }
}
