//! The picture in the question: the area with a band of the window around it,
//! the area outlined and the first target marked. A small target is shown
//! again below, larger. Without this picture nothing is asked.
use super::{End, Picture, Why};
use crate::picture::{encode, Alpha, Fit, Order, Recipe, Source};
use base64::{engine::general_purpose::STANDARD, Engine};
use vayun_vision::{block::Block, Rect};

/// `PREVIEW_LIMIT` in src/core/protocol.ts, in characters of the data URL.
const LIMIT: usize = 96 * 1024;
const PREFIX: &str = "data:image/jpeg;base64,";
const SIDE: f64 = 480.;
/// A target that is smaller than this in the overview is shown again.
const ZOOM_BELOW: f64 = 24.;
const ZOOM_TARGET: f64 = 96.;
const ZOOM_HEIGHT: f64 = 200.;
const LOW: usize = 120;
const AREA_INK: [u8; 3] = [255, 140, 0];
const TARGET_INK: [u8; 3] = [230, 0, 90];
const GAP: usize = 6;
const LINE: i32 = 2;

const RECIPE: Recipe = Recipe {
    fit: Fit::Same,
    filter: Recipe::CHAT.filter,
    alpha: Alpha::Ignore,
    qualities: &[80, 65, 50, 40],
    sizes: 1,
    max_bytes: (LIMIT - PREFIX.len()) / 4 * 3,
};

/// One part of the sheet, in RGBA.
struct Canvas {
    width: usize,
    height: usize,
    data: Vec<u8>,
    /// What it shows of the window, and sheet pixels for one of those.
    from: [i32; 2],
    fit: f64,
}

impl Canvas {
    /// `part` of the picture, `fit` times as large. Every pixel is the mean of
    /// what it covers, or the nearest one when the part is made larger.
    fn of(picture: &Picture, part: Rect, fit: f64) -> Option<Self> {
        let [l, t, r, b] = part;
        let frame = picture.frame().ok()?;
        let side = |n: i32| ((f64::from(n) * fit).round() as usize).max(1);
        let (width, height) = (side(r - l), side(b - t));
        let span = |at: usize, n: usize, from: i32, to: i32| {
            let step = f64::from(to - from) / n as f64;
            let first = from + (at as f64 * step) as i32;
            let last = (from + ((at + 1) as f64 * step).ceil() as i32).min(to);
            if step <= 1. {
                let near = (from + ((at as f64 + 0.5) * step) as i32).min(to - 1);
                near..near + 1
            } else {
                first..last.max(first + 1)
            }
        };
        let mut data = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            let rows = span(y, height, t, b);
            for x in 0..width {
                let columns = span(x, width, l, r);
                let (mut sum, mut count) = ([0u32; 3], 0);
                for py in rows.clone() {
                    for px in columns.clone() {
                        for (sum, value) in sum.iter_mut().zip(frame.pixel(px as usize, py as usize)) {
                            *sum += u32::from(value);
                        }
                        count += 1;
                    }
                }
                data.extend(sum.map(|sum| ((sum + count / 2) / count.max(1)) as u8));
                data.push(255);
            }
        }
        Some(Self {
            width,
            height,
            data,
            from: [l, t],
            fit,
        })
    }

    fn at(&self, [x, y]: [i32; 2]) -> [i32; 2] {
        [x - self.from[0], y - self.from[1]].map(|n| (f64::from(n) * self.fit).round() as i32)
    }

    fn fill(&mut self, [l, t, r, b]: Rect, ink: [u8; 3]) {
        let [wide, high] = [self.width, self.height].map(|n| n as i32);
        for y in t.max(0)..b.min(high) {
            for x in l.max(0)..r.min(wide) {
                let at = (y as usize * self.width + x as usize) * 4;
                self.data[at..at + 3].copy_from_slice(&ink);
            }
        }
    }

    /// Two pixels wide, inside `[l, t, r, b)`.
    fn outline(&mut self, [l, t, r, b]: Rect, ink: [u8; 3]) {
        for side in [
            [l, t, r, t + LINE],
            [l, b - LINE, r, b],
            [l, t, l + LINE, b],
            [r - LINE, t, r, b],
        ] {
            self.fill(side, ink);
        }
    }

    fn corners(&self, [l, t, r, b]: Rect) -> Rect {
        let ([l, t], [r, b]) = (self.at([l, t]), self.at([r, b]));
        [l, t, r, b]
    }

    /// A ring around the block, not on it, and a cross where it would click.
    fn mark(&mut self, block: Block, point: [i32; 2]) {
        let [l, t, r, b] = self.corners(block.rect);
        self.outline([l - LINE, t - LINE, r + LINE, b + LINE], TARGET_INK);
        let [x, y] = self.at(point);
        let arm = 3 * LINE;
        self.fill([x - arm, y - LINE / 2, x + arm + 1, y + LINE / 2], TARGET_INK);
        self.fill([x - LINE / 2, y - arm, x + LINE / 2, y + arm + 1], TARGET_INK);
    }
}

fn sheet(parts: &[Canvas]) -> (Vec<u8>, usize, usize) {
    let width = parts.iter().map(|part| part.width).max().unwrap_or(0);
    let mut data = Vec::new();
    let row = [40, 40, 40, 255].repeat(width);
    for part in parts {
        if !data.is_empty() {
            data.extend(row.repeat(GAP));
        }
        for line in part.data.chunks_exact(part.width * 4) {
            data.extend_from_slice(line);
            data.extend_from_slice(&row[line.len()..]);
        }
    }
    let height = data.len() / (width * 4).max(1);
    (data, width, height)
}

fn draw(picture: &Picture, area: Rect, block: Block, point: [i32; 2]) -> Option<Vec<Canvas>> {
    let [w, h] = picture.size.map(|side| side as i32);
    let [l, t, r, b] = area;
    // A fifth of the area on each side.
    let pad = |side: i32| (f64::from(side) * 0.2).round() as i32;
    let (dx, dy) = (pad(r - l), pad(b - t));
    let view = [(l - dx).max(0), (t - dy).max(0), (r + dx).min(w), (b + dy).min(h)];
    let fit = (SIDE / f64::from(view[2] - view[0])).min(SIDE / f64::from(view[3] - view[1]));
    let mut overview = Canvas::of(picture, view, fit)?;
    let outline = overview.corners(area);
    overview.outline(outline, AREA_INK);
    overview.mark(block, point);
    let [bw, bh] = block.size();
    let small = f64::from(bw.min(bh)) * fit < ZOOM_BELOW || overview.height < LOW;
    let mut parts = vec![overview];
    if small {
        let [x, y] = block.middle();
        let half = bw.max(bh) * 2;
        let near = [
            (x - half).max(0),
            (y - half).max(0),
            (x + half).min(w),
            (y + half).min(h),
        ];
        let zoom = (ZOOM_TARGET / f64::from(bw.max(bh)))
            .min(ZOOM_HEIGHT / f64::from(near[3] - near[1]))
            .min(SIDE / f64::from(near[2] - near[0]));
        let mut detail = Canvas::of(picture, near, zoom)?;
        detail.mark(block, point);
        parts.push(detail);
    }
    Some(parts)
}

/// The data URL for the field `preview`. `area` is one that `area_box` took.
pub(in crate::native_agent) fn preview(
    picture: &Picture,
    area: Rect,
    block: Block,
    point: [i32; 2],
    stop: &dyn Fn() -> bool,
) -> Result<String, End> {
    let none = || End::new(Why::NoPreview, "no picture of the area could be made for the question");
    let (data, width, height) = sheet(&draw(picture, area, block, point).ok_or_else(none)?);
    let source = Source::Pixels {
        data: &data,
        width: width as u32,
        height: height as u32,
        order: Order::Rgba,
    };
    let jpeg = encode(source, &RECIPE, stop).map_err(|_| none())?;
    let url = format!("{PREFIX}{}", STANDARD.encode(jpeg.bytes()));
    if url.len() > LIMIT {
        return Err(none());
    }
    Ok(url)
}

#[cfg(test)]
pub(super) fn drawn(picture: &Picture, area: Rect, block: Block, point: [i32; 2]) -> (Vec<u8>, usize, usize) {
    sheet(&draw(picture, area, block, point).unwrap())
}
