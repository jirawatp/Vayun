//! Read-only checks over OCR lines. Unicode classification (including
//! Python's distinction between decimals and other digits) belongs to the
//! same adapter that case-folds each label for the current agent.
use super::{Line, Rect};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub struct Label<'a> {
    pub line: Line<'a>,
    pub has_alnum: bool,
    pub has_digit: bool,
}

/// The midpoint belongs to the half-open area. Doubling both sides
/// preserves half-pixel boundaries even with negative OCR coordinates.
pub fn inside(rect: Rect, area: Rect) -> bool {
    (0..2).all(|i| {
        let twice = i64::from(rect[i]) + i64::from(rect[i + 2]);
        twice >= 2 * i64::from(area[i]) && twice < 2 * i64::from(area[i + 2])
    })
}

pub fn same_place(a: Rect, b: Rect) -> bool {
    let (a, b) = (a.map(i64::from), b.map(i64::from));
    let height = (a[3] - a[1]).max(b[3] - b[1]);
    let overlap = a[2].min(b[2]) - a[0].max(b[0]);
    (a[1] + a[3] - b[1] - b[3]).abs() <= height && overlap * 2 >= (a[2] - a[0]).min(b[2] - b[0])
}

fn cjk(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11ff | 0x3040..=0x30ff | 0x3130..=0x318f | 0x31f0..=0x31ff |
        0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0x20000..=0x3ffff)
}

fn misread(now: Label<'_>, known: Label<'_>) -> bool {
    if now.has_digit || known.has_digit || !same_place(now.line.rect, known.line.rect) {
        return false;
    }
    let mut left = now.line.text.chars();
    let mut length = 0;
    let mut swapped = false;
    for y in known.line.text.chars() {
        let Some(x) = left.next() else { return false };
        if cjk(x) || cjk(y) {
            return false;
        }
        length += 1;
        if x != y {
            if swapped
                || !["il|!", "ft", "ce", "uv"]
                    .iter()
                    .any(|group| group.contains(x) && group.contains(y))
            {
                return false;
            }
            swapped = true;
        }
    }
    length >= 6 && swapped && left.next().is_none()
}

/// Return the first new line's index, without echoing the text into
/// diagnostics. Counters can change, but a new prompt must stop the loop.
pub fn new_text(reference: &[Label<'_>], now: &[Label<'_>]) -> Option<usize> {
    let known: BTreeSet<_> = reference.iter().map(|v| v.line.kind).collect();
    now.iter().position(|&value| {
        value.has_alnum
            && !value.line.kind.trim_matches(['#', ' ']).is_empty()
            && !known.contains(value.line.kind)
            && !reference.iter().any(|&r| misread(value, r))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const PLACE: Rect = [10, 10, 30, 18];
    fn sample(text: &'static str) -> Label<'static> {
        Label {
            line: Line {
                text,
                kind: text,
                rect: PLACE,
            },
            has_digit: false,
            has_alnum: true,
        }
    }
    #[test]
    fn line_centres_keep_fractional_and_negative_edges() {
        let area = [0, 0, 10, 10];
        assert!(inside([-1, -1, 1, 1], area));
        assert!(inside([8, 8, 11, 11], area));
        assert!(!inside([8, 8, 12, 12], area));
        assert!(!inside([-2, 0, 1, 1], area));
        assert!(!inside([i32::MAX - 2, 0, i32::MAX, 8], area));
    }
    #[test]
    fn only_one_similar_letter_in_place_is_accepted() {
        let original = sample("buy a life");
        let mut later = sample("buy a lite");
        later.line.rect = [20, 14, 40, 22];
        assert_eq!(new_text(&[original], &[later]), None);
        later.line.rect = [21, 14, 41, 22];
        assert_eq!(new_text(&[original], &[later]), Some(0));
        assert_eq!(new_text(&[original], &[sample("buy a life?")]), Some(0));
        assert_eq!(new_text(&[sample("life")], &[sample("lite")]), Some(0));
        assert_eq!(
            new_text(&[sample("文 a life")], &[sample("文 a lite")]),
            Some(0)
        );
        let digit = Label {
            has_digit: true,
            ..sample("buy a lite")
        };
        assert_eq!(new_text(&[original], &[digit]), Some(0));
    }
    #[test]
    fn skip_counters_and_noise_then_report_the_first_new_label() {
        let mut a = sample("score 11");
        a.line.kind = "score #";
        let mut b = a;
        b.line.text = "score 42";
        b.line.rect = [1, 70, 11, 78];
        let noise = Label {
            has_alnum: false,
            ..sample("?")
        };
        assert_eq!(
            new_text(&[a], &[b, noise, sample("เริ่ม"), sample("more")]),
            Some(2)
        );
    }
}
