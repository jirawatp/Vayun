//! Recheck one Windows control or one kind of unlabelled block using full
//! window pixels. The caller owns consent, window identity, scale, freshness,
//! coverage by other windows, cancellation and click limits.
use crate::{appearance, block, control, grid, labels, Line, Rect, Rgb};

pub mod words;
use words::Word;

// Same limits as the native window adapter and its OCR reader.
const MAX_EDGE: usize = 1280;
const AREA_SLACK: i32 = 8;
const EDGE: i32 = 4;
const MIN_REGION: i32 = 112;
const MODEL_PAD: i32 = 40;
const MODEL_SIDE: i32 = 448;
const MIN_TARGET: i32 = 16;
const NO_REACTION: u8 = 3;

/// A single task's evidence. Never keep a window image or replace the
/// approved target with a later candidate. No Debug or Clone for OCR data.
pub struct Reference {
    size: [i32; 2],
    scale: f64,
    words: Vec<Word>,
    mode: Option<Mode>,
}

enum Mode {
    Control {
        rect: Rect,
        line: Option<usize>,
        look: appearance::Look,
    },
    Region {
        area: Rect,
        target: block::Block,
        outside: grid::Grid,
        previous: Option<(grid::Grid, block::Block)>,
        unchanged: u8,
    },
}

fn inside([l, t, r, b]: Rect, [x, y]: [i32; 2], margin: i32) -> bool {
    l + margin <= x && x < r && x <= r - margin && t + margin <= y && y < b && y <= b - margin
}

fn safe_area(frame: Rgb<'_>, area: Rect, point: [i32; 2], corner: Rect) -> bool {
    if !frame.contains(area) || !inside(area, point, EDGE) || control::touches(area, Some(corner)) {
        return false;
    }
    let [w, h] = [frame.width as i32, frame.height as i32];
    let [dx, dy] = [area[2] - area[0], area[3] - area[1]];
    dx.min(dy) >= MIN_REGION && dx * dy * 5 <= w * h * 3 && dx * 10 <= w * 9 && dy * 10 <= h * 9
}

// The locator sees the area plus a 40 px band, downscaled to at most 448.
fn visible_target(target: block::Block, area: Rect, size: [i32; 2]) -> bool {
    let [w, h] = target.size();
    let side = |i: usize| (area[i + 2] + MODEL_PAD).min(size[i]) - (area[i] - MODEL_PAD).max(0);
    w.min(h) * MODEL_SIDE >= MIN_TARGET * MODEL_SIDE.max(side(0)).max(side(1))
}

fn safe_control([l, t, r, b]: Rect, point: [i32; 2], corner: Rect) -> bool {
    // Keep the whole agreement, including its slack, clear of the caption
    // buttons. OCR's search tolerance does not enlarge the clickable box.
    let allowed = [
        l - AREA_SLACK,
        t - AREA_SLACK,
        r + AREA_SLACK,
        b + AREA_SLACK,
    ];
    inside([l, t, r, b], point, 0) && !control::touches(allowed, Some(corner))
}

impl Reference {
    /// Full window coordinates. Region is [left, top, right, bottom), OCR
    /// boxes are [x, y, width, height]. Scale is capture px per image px.
    /// Failed OCR must be rejected by the caller, never passed as no lines.
    pub fn new(
        frame: Rgb<'_>,
        point: [i32; 2],
        region: Option<Rect>,
        lines: &[(String, [u32; 4])],
        scale: f64,
    ) -> Option<Self> {
        if frame.width.max(frame.height) > MAX_EDGE {
            return None;
        }
        let size = [frame.width as i32, frame.height as i32];
        let corner = control::buttons_corner(size, scale, "win32")?;
        let words = Word::read(frame, lines)?;
        let [x, y] = point;
        let mode = if let Some(area) = region {
            if !safe_area(frame, area, point, corner) {
                return None;
            }
            let target = block::agreed(frame, x, y, area, &words::boxes(&words)).ok()?;
            if !visible_target(target, area, size) {
                return None;
            }
            Mode::Region {
                area,
                target,
                outside: grid::grid(frame, [frame.width, frame.height])?,
                previous: None,
                unchanged: 0,
            }
        } else {
            if words.is_empty() || !inside([0, 0, size[0], size[1]], point, 0) {
                return None;
            }
            let lines = words::lines(&words);
            let (rect, line) = control::at(size, scale, &lines, x.into(), y.into());
            if !safe_control(rect, point, corner) {
                return None;
            }
            Mode::Control {
                rect,
                line,
                look: appearance::look(frame, rect, [frame.width, frame.height])?,
            }
        };
        Some(Self {
            size,
            scale,
            words,
            mode: Some(mode),
        })
    }

    /// Only the original control's label, for the caller to sanitize before display.
    pub fn text(&self) -> Option<&str> {
        match self.mode.as_ref()? {
            Mode::Control { line: Some(i), .. } => Some(&self.words[*i].text),
            _ => None,
        }
    }

    /// Call once per proposed click, including the first fresh frame after
    /// consent. Any mismatch permanently ends this reference. The caller must
    /// also end the task if dispatch of a checked proposal does not succeed.
    pub fn matches(
        &mut self,
        frame: Rgb<'_>,
        point: [i32; 2],
        lines: &[(String, [u32; 4])],
    ) -> bool {
        self.mode = self.mode.take().and_then(|mut mode| {
            if self.size != [frame.width as i32, frame.height as i32] {
                return None;
            }
            let words = Word::read(frame, lines)?;
            let [x, y] = point;
            match &mut mode {
                Mode::Control { rect, line, look } => {
                    if words.is_empty() || !inside(*rect, point, 0) {
                        return None;
                    }
                    let old = words::lines(&self.words);
                    let current = words::lines(&words);
                    let kept = control::Kept {
                        size: self.size,
                        rect: *rect,
                        text: line.map_or("", |i| old[i].text),
                        lines: &old,
                    };
                    let view = control::View {
                        size: self.size,
                        content: self.size,
                        scale: self.scale,
                        lines: &current,
                    };
                    let (now, _) = control::at(self.size, self.scale, &current, x.into(), y.into());
                    let corner = control::buttons_corner(self.size, self.scale, "win32")?;
                    if !safe_control(now, point, corner)
                        || control::differs(kept, view, x.into(), y.into())
                            .reason
                            .is_some()
                        || !appearance::compare(look, frame)?.0
                    {
                        return None;
                    }
                }
                Mode::Region {
                    area,
                    target,
                    outside,
                    previous,
                    unchanged,
                } => {
                    if !inside(*area, point, EDGE) {
                        return None;
                    }
                    let hit =
                        block::matches(frame, x, y, *area, *target, &words::boxes(&words)).ok()?;
                    let current = grid::grid(frame, [frame.width, frame.height])?;
                    let prior = previous.as_ref().map_or(&*outside, |(image, _)| image);
                    if grid::outside(outside, &current, *area).is_some()
                        || grid::over(prior, &current, *area).is_some()
                        || labels::new_text(
                            &words::in_area(&self.words, *area),
                            &words::in_area(&words, *area),
                        )
                        .is_some()
                    {
                        return None;
                    }
                    if let Some((_, last)) = previous {
                        *unchanged = if block::changed(frame, *last) {
                            0
                        } else {
                            *unchanged + 1
                        };
                        if *unchanged >= NO_REACTION {
                            return None;
                        }
                    }
                    *previous = Some((current, hit));
                }
            }
            Some(mode)
        });
        self.mode.is_some()
    }
}

#[cfg(test)]
mod tests;
