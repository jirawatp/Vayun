//! Longer text goes to the driver in parts. Each part is checked and
//! confirmed on its own, and the first doubt ends the whole text.
use super::Result;

pub(super) const PARTIAL: &str =
    "Part of the text may have been typed. Do not repeat it. Read the window before continuing.";
/// UTF-16 units in one driver call.
const PART: usize = 200;
/// Return can submit a form or move on to the next field, for example to a
/// password. So a part also ends after a line break, up to this often. The
/// limit keeps a long list from taking a driver call for each line.
const BREAKS: usize = 20;

pub(super) fn parts(text: &str) -> Vec<&str> {
    let (mut out, mut start, mut units, mut breaks, mut last) = (Vec::new(), 0, 0, 0, ' ');
    for (at, c) in text.char_indices() {
        let next_line = last == '\n' && c != '\n' && breaks < BREAKS;
        if next_line || units + c.len_utf16() > PART {
            out.push(&text[start..at]);
            (start, units) = (at, 0);
            breaks += usize::from(next_line);
        }
        units += c.len_utf16();
        last = c;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// Sends every part once. An error before the first part means that nothing
/// was typed. A later one never does, and no part is sent again.
///
/// `counter` is the desktop's last-input counter. It is read as soon as a part
/// is out, and the next part gets that value, so a key or click of the person
/// in between ends the text. This holds with the pause on input off too.
pub(super) fn send(
    text: &str,
    counter: impl Fn() -> Result<u32>,
    mut each: impl FnMut(Option<u32>, &str) -> Result<()>,
) -> Result<()> {
    let mut after = None;
    for part in parts(text) {
        each(after.transpose().map_err(|_| PARTIAL)?, part)
            .map_err(|reason| if after.is_none() { reason } else { PARTIAL })?;
        after = Some(counter());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn parts_join_to_the_same_text_and_never_split_a_character() {
        for text in [
            "a".to_owned(),
            "ก".repeat(200),
            "x".repeat(201),
            format!("{}😀b", "x".repeat(199)),
            "line\n".repeat(400),
            "\n".repeat(2000),
            "a\n".repeat(1000),
        ] {
            let parts = parts(&text);
            assert_eq!(parts.concat(), text);
            assert!(parts.iter().all(|p| !p.is_empty() && p.encode_utf16().count() <= PART));
            assert!(parts.len() <= BREAKS + 2000 / PART, "{}", parts.len());
        }
        assert_eq!(parts(&format!("{}😀b", "x".repeat(199))).len(), 2);
        assert!(parts("").is_empty());
    }

    #[test]
    fn a_line_break_ends_a_part_so_that_the_next_field_is_checked() {
        assert_eq!(parts("user\nsecret"), ["user\n", "secret"]);
        assert_eq!(parts("a\n\n\nb\n"), ["a\n\n\n", "b\n"]);
        assert_eq!(parts("one line"), ["one line"]);
    }

    #[test]
    fn the_first_doubt_stops_the_rest_and_is_not_called_unsent() {
        let text = "x".repeat(450);
        let run = |fail: usize| {
            let mut sent = 0;
            let result = send(
                &text,
                || Ok(7),
                |_, _| {
                    sent += 1;
                    if sent == fail {
                        Err("reason")
                    } else {
                        Ok(())
                    }
                },
            );
            (result, sent)
        };
        assert_eq!(run(9), (Ok(()), 3));
        assert_eq!(run(1), (Err("reason"), 1));
        assert_eq!(run(2), (Err(PARTIAL), 2));
    }

    #[test]
    fn every_later_part_carries_the_counter_from_right_after_the_part_before() {
        // The monitor is off here, as it is with the pause on input off.
        assert!(!crate::native_agent::input_monitor::armed());
        let (text, clock) = ("x".repeat(450), Cell::new(10));
        let mut seen = Vec::new();
        let result = send(
            &text,
            || Ok(clock.get()),
            |after, _| {
                seen.push(after);
                clock.set(clock.get() + 1);
                Ok(())
            },
        );
        assert_eq!((result, seen), (Ok(()), vec![None, Some(11), Some(12)]));
        // Without a counter nobody knows whose input came last.
        let mut parts = 0;
        let result = send(
            &text,
            || Err("no counter"),
            |_, _| {
                parts += 1;
                Ok(())
            },
        );
        assert_eq!((result, parts), (Err(PARTIAL), 1));
        // A single part needs no counter afterwards.
        assert_eq!(send("x", || Err("no counter"), |_, _| Ok(())), Ok(()));
    }
}
