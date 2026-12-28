//! The words that a model, or an MCP client, gives a step. They stand beside
//! what Vayun itself says of the step, are marked as somebody's words, and
//! never take the place of the kind of action, the app or the target.

/// MAX_TITLE of the Python bridge, in characters.
const LONGEST: usize = 160;

/// Signs that show nothing, or turn the direction of the text after them.
/// U+200C and U+200D stay: some scripts and emoji are wrong without them.
fn unseen(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180b}'..='\u{180e}' | '\u{200b}'
            | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// One line that fits the panel, or None if nothing is left to read. The
/// quotes that mark a title cannot be closed from inside it.
pub(super) fn clean(text: &str) -> Option<String> {
    // Whatever is far longer is no title. Its start says enough.
    let start: String = text.chars().take(LONGEST * 8).collect();
    let mut line = String::new();
    for word in start.split_whitespace() {
        let word: String = word
            .chars()
            .filter(|c| !unseen(*c))
            .map(|c| {
                if matches!(c, '“' | '”' | '„' | '‟') {
                    '"'
                } else {
                    c
                }
            })
            .collect();
        if word.is_empty() {
            continue;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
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
