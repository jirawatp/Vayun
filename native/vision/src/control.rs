//! Hold an observed control to the agreed location, words and context.
//! The adapter supplies normalized text and its counter-insensitive kind.
//! Successful identity checks still require a separate appearance check.
use super::{Line, Rect};
use std::collections::BTreeSet;

const ICON: f64 = 40.0;
const SLACK: f64 = 3.0;
const OVERLAP: f64 = 0.60;
const WINDOW_SHARE: f64 = 0.70;

#[derive(Clone, Copy)]
pub struct Kept<'a> {
    pub size: [i32; 2],
    pub rect: Rect,
    pub text: &'a str,
    pub lines: &'a [Line<'a>],
}

#[derive(Clone, Copy)]
pub struct View<'a> {
    /// Delivered picture including rulers. The icon search uses content instead.
    pub size: [i32; 2],
    pub content: [i32; 2],
    pub scale: f64,
    pub lines: &'a [Line<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Size,
    Off,
    Position,
    Text,
    Row,
    Window,
}

/// Report only the measurements reached before the first refusal.
/// For a changed label the adapter can look up its index in the current view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Check {
    pub reason: Option<Why>,
    pub overlap: Option<f64>,
    pub window_share: Option<f64>,
    pub line: Option<usize>,
}

/// Reserve the whole corner even if the window is smaller than the exclusion.
pub fn buttons_corner(content: [i32; 2], scale: f64, system: &str) -> Option<Rect> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let (width, height, backing) = match system {
        "darwin" => (84.0, 44.0, 2.0),
        "win32" => (140.0, 32.0, 2.0),
        "linux" => (140.0, 40.0, 1.0),
        _ => return None,
    };
    let w = (width * backing / scale).ceil() as i32;
    let h = (height * backing / scale).ceil() as i32;
    Some(if system == "darwin" {
        [0, 0, w, h]
    } else {
        [content[0].saturating_sub(w), 0, content[0], h]
    })
}

pub fn touches(a: Rect, b: Option<Rect>) -> bool {
    b.is_some_and(|b| a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3])
}

fn holds([l, t, r, b]: Rect, x: f64, y: f64) -> bool {
    f64::from(l) - SLACK <= x
        && x <= f64::from(r) + SLACK
        && f64::from(t) - SLACK <= y
        && y <= f64::from(b) + SLACK
}

fn area([l, t, r, b]: Rect) -> i128 {
    (i128::from(r) - i128::from(l)) * (i128::from(b) - i128::from(t))
}

/// Choose the same minimum (area, text, rectangle) tuple as the original
/// selector. Equal tuples keep the first line in observation order.
pub fn at(
    content: [i32; 2],
    scale: f64,
    lines: &[Line<'_>],
    x: f64,
    y: f64,
) -> (Rect, Option<usize>) {
    let under = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| holds(line.rect, x, y))
        .min_by_key(|(_, line)| (area(line.rect), line.text, line.rect));
    if let Some((index, line)) = under {
        return (line.rect, Some(index));
    }
    // Truncate toward zero after scaling, including the extra pixel on
    // the far edge. Rulers are never part of the fallback icon rectangle.
    let half = ICON / scale / 2.0;
    let rect = [
        ((x - half) as i32).max(0),
        ((y - half) as i32).max(0),
        ((x + half + 1.0) as i32).min(content[0]),
        ((y + half + 1.0) as i32).min(content[1]),
    ];
    (rect, None)
}

fn overlap(a: Rect, b: Rect) -> f64 {
    let left = a[0].max(b[0]);
    let top = a[1].max(b[1]);
    let right = a[2].min(b[2]);
    let bottom = a[3].min(b[3]);
    if left >= right || top >= bottom {
        return 0.0;
    }
    let shared = area([left, top, right, bottom]);
    shared as f64 / (area(a) + area(b) - shared) as f64
}

fn row<'a>(lines: &[Line<'a>], rect: Rect) -> BTreeSet<&'a str> {
    lines
        .iter()
        .filter(|line| line.rect[1] < rect[3] && line.rect[3] > rect[1])
        .map(|line| line.kind)
        .collect()
}

fn share(kept: &[Line<'_>], current: &[Line<'_>]) -> f64 {
    if kept.is_empty() && current.is_empty() {
        return 1.0;
    }
    let a: BTreeSet<_> = kept.iter().map(|line| line.kind).collect();
    let b: BTreeSet<_> = current.iter().map(|line| line.kind).collect();
    let common = a.intersection(&b).count();
    common as f64 / (a.len() + b.len() - common) as f64
}

fn measured(v: f64) -> f64 {
    // Round the actual binary float to two decimal places with ties to
    // even. Multiplying by 100 first would change borderline decisions.
    format!("{v:.2}").parse().expect("formatted measurement")
}

pub fn differs(kept: Kept<'_>, view: View<'_>, x: f64, y: f64) -> Check {
    let mut result = Check::default();
    if kept.size != view.size {
        result.reason = Some(Why::Size);
        return result;
    }
    if !holds(kept.rect, x, y) {
        result.reason = Some(Why::Off);
        return result;
    }
    let (rect, index) = at(view.content, view.scale, view.lines, x, y);
    result.line = index;
    let score = measured(overlap(rect, kept.rect));
    result.overlap = Some(score);
    let text = index.map_or("", |i| view.lines[i].text);
    result.reason = if score < OVERLAP {
        Some(Why::Position)
    } else if kept.text != text {
        Some(Why::Text)
    } else if row(view.lines, rect) != row(kept.lines, kept.rect) {
        Some(Why::Row)
    } else {
        let score = measured(share(kept.lines, view.lines));
        result.window_share = Some(score);
        (score < WINDOW_SHARE).then_some(Why::Window)
    };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: Rect = [100, 40, 140, 60];
    const SIZE: [i32; 2] = [320, 250];

    fn line(text: &'static str, kind: &'static str, rect: Rect) -> Line<'static> {
        Line { text, kind, rect }
    }

    fn target() -> Line<'static> {
        line("save 3", "save #", TARGET)
    }

    fn previous<'a>(lines: &'a [Line<'a>]) -> Kept<'a> {
        Kept {
            size: SIZE,
            rect: TARGET,
            text: "save 3",
            lines,
        }
    }

    fn current<'a>(lines: &'a [Line<'a>]) -> View<'a> {
        View {
            size: SIZE,
            content: [300, 230],
            scale: 2.0,
            lines,
        }
    }

    #[test]
    fn corners_round_outwards_and_contact_requires_positive_overlap() {
        let win = buttons_corner([600, 360], 1.5, "win32");
        assert_eq!(win, Some([413, 0, 600, 43]));
        assert_eq!(
            buttons_corner([100, 60], 1.0, "win32"),
            Some([-180, 0, 100, 64])
        );
        assert_eq!(
            buttons_corner([600, 360], 2.0, "darwin"),
            Some([0, 0, 84, 44])
        );
        assert_eq!(
            buttons_corner([600, 360], 1.0, "linux"),
            Some([460, 0, 600, 40])
        );
        assert_eq!(buttons_corner([600, 360], 1.0, "other"), None);
        assert!(!touches([412, 42, 413, 43], win));
        assert!(!touches([412, 43, 414, 44], win));
        assert!(touches([412, 42, 414, 44], win));
        assert!(!touches(TARGET, None));
    }

    #[test]
    fn smallest_line_uses_lexical_then_geometric_ties_and_inclusive_slack() {
        let lines = [
            line("a", "a", [90, 30, 160, 70]),
            line("z", "z", TARGET),
            line("b", "b", [101, 40, 141, 60]),
            line("b", "b", TARGET),
            line("b", "b", TARGET),
        ];
        assert_eq!(at(SIZE, 2.0, &lines, 120.0, 50.0), (TARGET, Some(3)));
        assert_eq!(at(SIZE, 2.0, &lines, 97.0, 63.0), (TARGET, Some(3)));
        assert_eq!(at(SIZE, 2.0, &lines, 96.99, 63.0).1, Some(0));
        assert_eq!(at(SIZE, 2.0, &[], 120.99, 50.0), ([110, 40, 131, 61], None));
        assert_eq!(at(SIZE, 1.5, &[], 2.0, 248.0), ([0, 234, 16, 250], None));
    }

    #[test]
    fn refuse_resize_then_point_then_overlap_before_reading_text_or_context() {
        let old = [target()];
        let moved = [line("changed", "changed", [116, 47, 124, 53])];
        let kept = previous(&old);
        let view = current(&moved);
        let resized = View {
            size: [321, 250],
            ..view
        };
        assert_eq!(
            differs(kept, resized, 150.0, 50.0),
            Check {
                reason: Some(Why::Size),
                ..Check::default()
            }
        );
        assert_eq!(
            differs(kept, view, 143.01, 50.0),
            Check {
                reason: Some(Why::Off),
                ..Check::default()
            }
        );
        let miss = differs(kept, view, 120.0, 50.0);
        assert_eq!(miss.reason, Some(Why::Position));
        assert_eq!(miss.overlap, Some(0.06));
        assert_eq!(miss.window_share, None);
    }

    #[test]
    fn only_neighbours_and_window_can_ignore_digit_changes() {
        let beside = [4, 59, 30, 78];
        let above = [50, 15, 240, 40];
        let old = [
            target(),
            line("page 1", "page #", above),
            line("item 9", "item #", beside),
        ];
        let kept = previous(&old);
        let mut next = [
            target(),
            line("page 2", "page #", above),
            line("item 10", "item #", beside),
            target(),
        ];
        let check = |lines: &[Line<'_>]| differs(kept, current(lines), 120.0, 50.0);
        let ok = check(&next);
        assert_eq!(
            ok,
            Check {
                reason: None,
                overlap: Some(1.0),
                window_share: Some(1.0),
                line: Some(0)
            }
        );
        next[1] = line("other", "other", above);
        let page = check(&next);
        assert_eq!(page.reason, Some(Why::Window));
        assert_eq!(page.window_share, Some(0.5));
        next[2] = line("different", "different", beside);
        let row = check(&next);
        assert_eq!(row.reason, Some(Why::Row));
        assert_eq!(row.window_share, None);
        next[0] = line("save 4", "save #", TARGET);
        let text = check(&next[..3]);
        assert_eq!(text.reason, Some(Why::Text));
        assert_eq!(text.line, Some(0));
        assert_eq!(text.window_share, None);
    }

    #[test]
    fn empty_icon_and_text_are_distinct_even_at_the_same_location() {
        let old = [line("score 1", "score #", [5, 5, 62, 15])];
        let view = current(&old);
        let (rect, index) = at(view.content, view.scale, &old, 120.0, 50.0);
        assert_eq!(index, None);
        let kept = Kept {
            size: SIZE,
            rect,
            text: "",
            lines: &old,
        };
        assert_eq!(differs(kept, view, 120.0, 50.0).reason, None);
        let shown = [line("pay", "pay", rect)];
        let result = differs(kept, current(&shown), 120.0, 50.0);
        assert_eq!(result.reason, Some(Why::Text));
        assert_eq!(result.line, Some(0));
        let labeled = Kept {
            size: SIZE,
            rect,
            text: "pay",
            lines: &shown,
        };
        let hidden = differs(labeled, view, 120.0, 50.0);
        assert_eq!((hidden.reason, hidden.line), (Some(Why::Text), None));
    }

    #[test]
    fn reversed_ocr_bounds_have_no_overlap() {
        assert_eq!(overlap([9, 9, 17, 17], [16, 16, 10, 10]), 0.0);
    }

    #[test]
    fn use_python_rounding_before_thresholds_and_set_jaccard() {
        assert_eq!(measured(0.625), 0.62);
        assert_eq!(measured(0.695), 0.69);
        assert_eq!(measured(0.699), WINDOW_SHARE);
        assert_eq!(share(&[], &[]), 1.0);
        assert_eq!(overlap([0, 0, 1, 1], [1, 0, 2, 1]), 0.0);
        let original = [line("save 3", "save #", [0, 0, 1000, 10])];
        let kept = Kept {
            size: [1000, 100],
            rect: original[0].rect,
            text: "save 3",
            lines: &original,
        };
        for (width, expected) in [(599, None), (595, Some(Why::Position))] {
            let lines = [line("save 3", "save #", [0, 0, width, 10])];
            let view = View {
                size: kept.size,
                content: kept.size,
                scale: 1.0,
                lines: &lines,
            };
            assert_eq!(differs(kept, view, 15.0, 5.0).reason, expected);
        }
    }
}
