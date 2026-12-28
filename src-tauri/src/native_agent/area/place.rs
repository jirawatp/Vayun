//! Where the area is, and what the person reads before they say yes to it.
//! The question has our own words only. The text of the window and the
//! assistant's name for its target go beside it, in fields of their own.
use super::{End, Why, MIN_SCORE};
use vayun_vision::{
    block::Block,
    control,
    labels::inside,
    locator::{MIN_REGION, SIDE},
    Rect,
};

const _: () = assert!(MIN_SCORE > vayun_vision::locator::MIN_SCORE);

/// A block this close to the edge may go on behind it.
pub(super) const EDGE: i32 = 4;
const AREA_PERCENT: i64 = 60;
const SIDE_PERCENT: i64 = 90;
/// What the model sees around the area.
const MODEL_PAD: i32 = 40;
/// Sides of a target in what the model sees. It cannot tell a smaller one.
const MIN_TARGET: f64 = 16.;
/// The limits of the fields in the question.
const SCREEN_LINES: usize = 8;
const SCREEN_LINE: usize = 80;
const TARGET: usize = 200;
const MORE_TEXT: &str = "… more text not shown";

const TO_STOP: &str = "To stop: press Esc, or move the mouse.";
const HALF_SECOND: &str = "From the picture it looks at to the click there is about half a second in which what \
                           happens in the area is not seen.";
const TRUE_TO_YOU: &str = "Every click lands inside this area. Whether it is the thing you mean is as well as the \
                           colour, size and lack of text can tell: something else that looks the same in the area may \
                           be clicked, and a small pop-up inside it may not be noticed.";

/// Whether this can be the area of a window of `size`. `scale` is screen
/// pixels for one pixel of the picture.
pub(in crate::native_agent) fn area_box(area: Rect, size: [i32; 2], scale: f64) -> Result<(), End> {
    let [l, t, r, b] = area;
    let [w, h] = size;
    let bad = |why: String| Err(End::new(Why::BadArea, why));
    if !(0 <= l && l < r && r <= w && 0 <= t && t < b && b <= h) {
        return bad(format!(
            "`region` must lie inside the window's part of the picture ({w}x{h} px)"
        ));
    }
    let [dx, dy] = [r - l, b - t];
    if dx.min(dy) < MIN_REGION as i32 {
        return bad(format!("`region` must be at least {MIN_REGION} px each way"));
    }
    let [wide, high, dx, dy] = [w, h, dx, dy].map(i64::from);
    if dx * dy * 100 > AREA_PERCENT * wide * high {
        return bad(format!(
            "`region` may cover at most {AREA_PERCENT}% of the window: give the part the target shows in"
        ));
    }
    if dx * 100 > SIDE_PERCENT * wide || dy * 100 > SIDE_PERCENT * high {
        return bad(format!(
            "`region` may span at most {SIDE_PERCENT}% of the window's width or height"
        ));
    }
    let buttons = control::buttons_corner(size, scale, "win32");
    if buttons.is_none() || control::touches(area, buttons) {
        return bad("`region` must leave out the window's own close, minimize and zoom buttons in its corner".into());
    }
    Ok(())
}

/// What the model is shown: the area and a band around it.
pub(super) fn model_view([l, t, r, b]: Rect, [w, h]: [i32; 2]) -> Rect {
    [
        (l - MODEL_PAD).max(0),
        (t - MODEL_PAD).max(0),
        (r + MODEL_PAD).min(w),
        (b + MODEL_PAD).min(h),
    ]
}

/// Whether the model could tell this block at all in an area this large.
pub(in crate::native_agent) fn model_scale(area: Rect, size: [i32; 2], block: Block) -> Result<(), End> {
    let [l, t, r, b] = model_view(area, size);
    let [w, h] = block.size();
    let scale = (f64::from(SIDE) / f64::from((r - l).max(b - t))).min(1.);
    if f64::from(w.min(h)) * scale < MIN_TARGET {
        return Err(End::new(
            Why::BadArea,
            format!(
                "the target, {w}x{h} px, is too small for the model in an area this large: give a smaller area \
                 around where it shows"
            ),
        ));
    }
    Ok(())
}

pub(super) fn clear_of_edge([l, t, r, b]: Rect, [x, y]: [i32; 2]) -> bool {
    (l + EDGE..=r - EDGE).contains(&x) && (t + EDGE..=b - EDGE).contains(&y)
}

fn placed([l, t, r, b]: Rect, [w, h]: [i32; 2]) -> String {
    let third = |a: i32, b: i32, side: i32| {
        let middle = f64::from(a + b) / 2. / f64::from(side);
        if middle < 1. / 3. {
            0
        } else if middle > 2. / 3. {
            2
        } else {
            1
        }
    };
    let (across, down) = (third(l, r, w), third(t, b, h));
    let place = if (across, down) == (1, 1) {
        "the middle".into()
    } else {
        format!(
            "the {} {}",
            ["top", "middle", "bottom"][down],
            ["left", "middle", "right"][across]
        )
    };
    let share = f64::from(r - l) * f64::from(b - t) / (f64::from(w) * f64::from(h)) * 100.;
    format!(
        "x {l} to {r}, y {t} to {b} of the window's {w}x{h} px picture: {place} of the window, about {share:.0}% of it"
    )
}

/// Everything the question is made from.
pub(in crate::native_agent) struct Asking<'a> {
    /// The system's name for the program. Never the window's title, which the
    /// page in it controls.
    pub(in crate::native_agent) app: &'a str,
    pub(in crate::native_agent) area: Rect,
    pub(in crate::native_agent) size: [i32; 2],
    pub(in crate::native_agent) block: Block,
    pub(in crate::native_agent) clicks: u32,
    pub(in crate::native_agent) seconds: u32,
}

impl Asking<'_> {
    pub(in crate::native_agent) fn question(&self, lines: &[(String, [u32; 4])]) -> String {
        let read = lines_in(lines, self.area);
        let wordy = read.iter().filter(|line| line.chars().any(char::is_alphabetic)).count();
        let text = match wordy {
            0 if read.is_empty() => " There is no text in the area.".into(),
            0 => String::new(),
            1 => " There is text in the area (1 line that is more than numbers, shown below with the window's text); \
                  it is not clicked."
                .into(),
            n => format!(
                " There is text in the area ({n} lines that are more than numbers, shown below with the window's \
                 text); it is not clicked."
            ),
        };
        let app = self.app.trim();
        format!(
            "Click in {}, again and again, {} wherever one shows inside the area {} (outlined in the picture); up to \
             {} clicks within {} s.{text} It stops when the window around the area changes, something comes over the \
             area, new words show in it, another app comes to the front, or you use the mouse or keyboard. \
             {TRUE_TO_YOU} {HALF_SECOND} {TO_STOP}",
            if app.is_empty() { "this window" } else { app },
            self.block.describe(),
            placed(self.area, self.size),
            self.clicks,
            self.seconds,
        )
    }
}

fn lines_in(lines: &[(String, [u32; 4])], area: Rect) -> Vec<&str> {
    lines
        .iter()
        .filter(|(_, [x, y, w, h])| {
            let edge = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
            inside(
                [
                    edge(*x),
                    edge(*y),
                    edge(x.saturating_add(*w)),
                    edge(y.saturating_add(*h)),
                ],
                area,
            )
        })
        .map(|(text, _)| text.as_str())
        .collect()
}

fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.into();
    }
    text.chars().take(limit - 1).chain(['…']).collect()
}

/// The area's text and the assistant's name for its target, as the question
/// may show them. Keys go out first, so that none is cut short of its scrub.
pub(in crate::native_agent) fn shown_text(
    lines: &[(String, [u32; 4])],
    area: Rect,
    target: &str,
    scrub: impl Fn(&str) -> String,
) -> (Vec<String>, String) {
    let mut fitted: Vec<_> = lines_in(lines, area)
        .into_iter()
        .map(|line| cut(&scrub(line), SCREEN_LINE))
        .collect();
    if fitted.len() > SCREEN_LINES {
        fitted.truncate(SCREEN_LINES - 1);
        fitted.push(MORE_TEXT.into());
    }
    (fitted, cut(&scrub(target), TARGET))
}
