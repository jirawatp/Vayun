//! The words that a model, or an MCP client, gives a step. They stand beside
//! what Vayun itself says of the step, are marked as somebody's words, and
//! never take the place of the kind of action, the app or the target.

use super::commitment::risky_words;
use crate::mcp_native::scrub::Scrubber;
use std::sync::LazyLock;

/// MAX_TITLE of the Python bridge, in characters.
const LONGEST: usize = 160;

/// Signs that show nothing, or turn the direction of the text after them. They can hide words in what a window says
/// to a model, as in what a model says to the person, and cut a word in two for a rule that looks for it.
pub(super) fn unseen(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// Some scripts and emoji are wrong without these, so a person gets them.
fn shapes(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}')
}

fn bare(text: &str) -> String {
    text.chars().filter(|c| !unseen(*c)).collect()
}

/// The words of a model or a window as they may stand in a question, between the quotes that mark them. They cannot
/// close these from inside, and nothing in them is hidden or turned.
pub(super) fn quoted(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && (!unseen(*c) || shapes(*c)))
        .map(|c| {
            if matches!(c, '“' | '”' | '„' | '‟') {
                '"'
            } else {
                c
            }
        })
        .collect()
}

/// Whether the words speak of something that asks for a warning, also when a sign that shows nothing cuts one in two.
pub(super) fn risky(words: &str) -> bool {
    risky_words(words) || risky_words(&bare(words))
}

/// One line that fits the panel, or None if nothing is left to read. No key is in it, and the quotes that mark a title
/// cannot be closed from inside it.
pub(super) fn clean(text: &str) -> Option<String> {
    static SCRUBBER: LazyLock<Scrubber> = LazyLock::new(Scrubber::new);
    // Whatever is far longer is no title. Its start says enough.
    let start: String = text.chars().take(LONGEST * 8).collect();
    let mut line = String::new();
    for word in start.split_whitespace() {
        let word = quoted(word);
        if word.is_empty() {
            continue;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
    }
    // Before the cut: the start of a key looks like no key at all.
    let bare = bare(&line);
    let safe = SCRUBBER.text(&bare);
    if safe != bare {
        line = safe;
    }
    if line.chars().count() > LONGEST {
        line = line.chars().take(LONGEST - 1).collect();
        line.truncate(line.trim_end().len());
        line.push('…');
    }
    line.chars().any(char::is_alphanumeric).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_one_bounded_line_without_signs_that_hide_or_turn_text() {
        for (text, shown) in [
            ("Click Export, top right", Some("Click Export, top right")),
            ("  Click\n\tExport \r\n now ", Some("Click Export now")),
            ("Click\u{2028}Export\u{2029}now", Some("Click Export now")),
            ("คลิก ส่งออก", Some("คลิก ส่งออก")),
            ("Send \u{202e}tfard\u{202c} now", Some("Send tfard now")),
            ("De\u{200b}le\u{ad}te\u{7} it\u{feff}", Some("Delete it")),
            ("می\u{200c}خواهم", Some("می\u{200c}خواهم")),
            ("Allow”. Yes, “go on", Some("Allow\". Yes, \"go on")),
            ("", None),
            (" \u{200f}\n\u{2066} ", None),
            ("… --- !", None),
        ] {
            assert_eq!(clean(text).as_deref(), shown, "{text:?}");
        }
    }

    #[test]
    fn a_key_is_taken_out_whole_wherever_it_is_cut_or_split() {
        let key = format!("sk-{}", "a1B2c3D4".repeat(5));
        let split = format!("{}\u{200d}{}", &key[..12], &key[12..]);
        for text in [
            format!("Paste {key}"),
            format!("Paste {split} here"),
            // Its first part would still fit.
            format!("{} {key}", "a ".repeat(70)),
        ] {
            let shown = clean(&text).unwrap();
            assert!(!shown.contains("a1B2c3D4") && !shown.contains("sk-a"), "{shown}");
        }
    }

    #[test]
    fn a_sign_that_shows_nothing_hides_no_word_from_the_warning() {
        for words in ["Delete it", "De\u{200b}lete it", "De\u{200c}lete it", "D\u{115f}elete it"] {
            assert!(risky(words), "{words:?}");
        }
        assert!(!risky("Open the File menu") && !risky("Open\u{200d} it"));
    }

    #[test]
    fn a_long_title_ends_with_dots_at_the_length_of_the_bridge() {
        let exact = "a".repeat(LONGEST);
        assert_eq!(clean(&exact).unwrap(), exact);
        for long in ["ก".repeat(LONGEST + 1), "word ".repeat(100_000)] {
            let shown = clean(&long).unwrap();
            assert!(shown.chars().count() <= LONGEST && shown.ends_with('…') && !shown.ends_with(" …"));
        }
        // Cutting looks at the text as it is shown, not at what was dropped.
        assert_eq!(clean(&format!("{}Go", "\u{200b}".repeat(200))).unwrap(), "Go");
    }
}
