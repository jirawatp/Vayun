//! Longer text goes to the driver in parts. Each part is checked and
//! confirmed on its own, and the first doubt ends the whole text.
pub(super) const PARTIAL: &str =
    "Part of the text may have been typed. Do not repeat it. Read the window before continuing.";
/// UTF-16 units in one driver call.
const PART: usize = 200;

pub(super) fn parts(text: &str) -> Vec<&str> {
    let (mut out, mut start, mut units) = (Vec::new(), 0, 0);
    for (at, c) in text.char_indices() {
        if units + c.len_utf16() > PART {
            out.push(&text[start..at]);
            (start, units) = (at, 0);
        }
        units += c.len_utf16();
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// Sends every part once. An error before the first part means that nothing
/// was typed. A later one never does, and no part is sent again.
pub(super) fn send(
    text: &str,
    mut each: impl FnMut(usize, &str) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    for (i, part) in parts(text).into_iter().enumerate() {
        each(i, part).map_err(|reason| if i == 0 { reason } else { PARTIAL })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_join_to_the_same_text_and_never_split_a_character() {
        for text in [
            "a".to_owned(),
            "ก".repeat(200),
            "x".repeat(201),
            format!("{}😀b", "x".repeat(199)),
            "line\n".repeat(400),
        ] {
            let parts = parts(&text);
            assert_eq!(parts.concat(), text);
            assert!(parts.iter().all(|p| !p.is_empty() && p.encode_utf16().count() <= PART));
        }
        assert_eq!(parts(&format!("{}😀b", "x".repeat(199))).len(), 2);
        assert!(parts("").is_empty());
    }

    #[test]
    fn the_first_doubt_stops_the_rest_and_is_not_called_unsent() {
        let text = "x".repeat(450);
        let run = |fail: usize| {
            let mut sent = Vec::new();
            let result = send(&text, |i, _| {
                sent.push(i);
                if i == fail {
                    Err("reason")
                } else {
                    Ok(())
                }
            });
            (result, sent)
        };
        assert_eq!(run(9), (Ok(()), vec![0, 1, 2]));
        assert_eq!(run(0), (Err("reason"), vec![0]));
        assert_eq!(run(1), (Err(PARTIAL), vec![0, 1]));
    }
}
