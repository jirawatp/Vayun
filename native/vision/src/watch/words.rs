//! Adapt the Windows OCR reader's full-image boxes without clipping or
//! silently discarding a malformed line that could cover the next click.
use super::{labels, Line, Rect, Rgb};

const MAX_LINES: usize = 256;
const MAX_TEXT: usize = 32 * 1024;

pub struct Word {
    pub(super) text: String,
    kind: String,
    rect: Rect,
}

impl Word {
    /// `None` when a line cannot be trusted. It must never pass as no text.
    pub fn read(frame: Rgb<'_>, lines: &[(String, [u32; 4])]) -> Option<Vec<Self>> {
        if lines.len() > MAX_LINES {
            return None;
        }
        let mut remaining = MAX_TEXT;
        let mut result = Vec::with_capacity(lines.len());
        for (raw, [x, y, w, h]) in lines {
            remaining = remaining.checked_sub(raw.len())?;
            let rect = [*x, *y, x.checked_add(*w)?, y.checked_add(*h)?].map(|v| v as i32);
            if !frame.contains(rect) || raw.trim().is_empty() || raw.chars().any(char::is_control) {
                return None;
            }
            let mut text = String::with_capacity(raw.len());
            for part in raw.split_whitespace() {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.extend(part.chars().flat_map(char::to_lowercase));
            }
            // Keep unknown numeric scripts literal. is_numeric alone would
            // also mask fractions, superscripts and Roman numerals.
            let mut kind = String::with_capacity(text.len());
            let mut counting = false;
            for ch in text.chars() {
                let digit = matches!(ch, '0'..='9' | '๐'..='๙' | '０'..='９');
                if !digit {
                    kind.push(ch);
                } else if !counting {
                    kind.push('#');
                }
                counting = digit;
            }
            result.push(Self { text, kind, rect });
        }
        Some(result)
    }

    fn line(&self) -> Line<'_> {
        Line {
            text: &self.text,
            kind: &self.kind,
            rect: self.rect,
        }
    }
}

pub(super) fn lines(words: &[Word]) -> Vec<Line<'_>> {
    words.iter().map(Word::line).collect()
}

/// In the order of the lines given to `Word::read`.
pub fn boxes(words: &[Word]) -> Vec<Rect> {
    words.iter().map(|w| w.rect).collect()
}

pub fn in_area(words: &[Word], area: Rect) -> Vec<labels::Label<'_>> {
    words
        .iter()
        .filter(|w| labels::inside(w.rect, area))
        .map(|w| labels::Label {
            line: w.line(),
            has_alnum: w.text.chars().any(char::is_alphanumeric),
            has_digit: w.text.chars().any(char::is_numeric),
        })
        .collect()
}
