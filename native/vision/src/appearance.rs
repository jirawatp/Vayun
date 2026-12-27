//! Control appearance at the best small translation. Match the Python
//! guard's RGB -> L, FIND_EDGES and two-pass 8-bit BOX operations.
use super::{Rect, Rgb};

const PAD: i32 = 4;
const SHIFT: usize = 3;
const BLOCK: usize = 6;
const SHAPE_LIMIT: u8 = 18;
const TONE_LIMIT: u32 = 26;

#[derive(Debug)]
pub struct Look {
    pub rect: Rect,
    pub edges: Vec<u8>,
    pub tone: [u8; 48],
}

// One output sample along a single axis of Pillow's BOX resize. Its
// support is open on the left and closed on the right. Use the same
// floating-point centre calculation at half-pixel boundaries.
#[derive(Clone, Copy)]
struct Bin {
    start: usize,
    end: usize,
    weight: u64,
}

impl Bin {
    const ONE: u64 = 1 << 22;

    fn new(input: usize, output: usize, index: usize) -> Self {
        let scale = input as f64 / output as f64;
        let centre = (index as f64 + 0.5) * scale;
        let support = 0.5 * scale;
        let inverse = 1.0 / scale;
        let mut start = (centre - support + 0.5) as usize;
        let mut end = ((centre + support + 0.5) as usize).min(input);
        if start < end && (start as f64 - centre + 0.5) * inverse <= -0.5 {
            start += 1;
        }
        if start < end && ((end - 1) as f64 - centre + 0.5) * inverse > 0.5 {
            end -= 1;
        }
        // Both callers only downsample (or copy), so each bin has a sample.
        let weight = (Self::ONE as f64 / (end - start) as f64 + 0.5) as u64;
        Self { start, end, weight }
    }

    fn mean(self, sum: u64) -> u8 {
        ((sum * self.weight + Self::ONE / 2) / Self::ONE).min(255) as u8
    }
}

fn blocks(size: usize) -> Option<Vec<Bin>> {
    let count = (size / BLOCK).max(1);
    let mut result = Vec::new();
    result.try_reserve_exact(count).ok()?;
    result.extend((0..count).map(|i| Bin::new(size, count, i)));
    Some(result)
}

// Pillow 13 changes pass order when the vertical reduction exceeds
// twice the horizontal reduction. BOX rounds after each axis, so the
// order can change both edge thresholds and tone by one level.
pub(super) fn vertical_first(w: usize, h: usize, out_w: usize, out_h: usize) -> bool {
    h - out_h > 2 * (w - out_w)
}

fn tone(image: Rgb<'_>, [left, top]: [usize; 2], [w, h]: [usize; 2]) -> [u8; 48] {
    let xs: [Bin; 4] = std::array::from_fn(|i| Bin::new(w, 4, i));
    let ys: [Bin; 4] = std::array::from_fn(|i| Bin::new(h, 4, i));
    let vertical = vertical_first(w, h, 4, 4);
    let mut out = [0; 48];
    for (i, rgb) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let (col, row) = (xs[i % 4], ys[i / 4]);
        let (first, last) = if vertical { (row, col) } else { (col, row) };
        let mut sum = [0_u64; 3];
        for i in last.start..last.end {
            let mut line = [0_u64; 3];
            for j in first.start..first.end {
                let (x, y) = if vertical { (i, j) } else { (j, i) };
                let pixel = image.pixel(left + x, top + y);
                for c in 0..3 {
                    line[c] += u64::from(pixel[c]);
                }
            }
            for c in 0..3 {
                sum[c] += u64::from(first.mean(line[c]));
            }
        }
        for c in 0..3 {
            rgb[c] = last.mean(sum[c]);
        }
    }
    out
}

pub(super) fn grey([r, g, b]: [u8; 3]) -> i16 {
    ((19595 * u32::from(r) + 38470 * u32::from(g) + 7471 * u32::from(b) + 32768) >> 16) as i16
}

// The one-pixel halo lets us compute all inner pixels, including the
// boundary of the kept box. Only three greyscale rows are live at a time.
fn edges(image: Rgb<'_>, [left, top]: [usize; 2], [w, h]: [usize; 2]) -> Option<Vec<u8>> {
    if left == 0
        || top == 0
        || left.checked_add(w)? >= image.width
        || top.checked_add(h)? >= image.height
    {
        return None;
    }
    let stride = w.checked_add(2)?;
    let mut rows = Vec::new();
    let size = stride.checked_mul(3)?;
    rows.try_reserve_exact(size).ok()?;
    rows.resize(size, 0_i16);
    let mut output = Vec::new();
    output.try_reserve_exact(w.checked_mul(h)?).ok()?;
    for y in 0..h.checked_add(2)? {
        let slot = y % 3 * stride;
        for (x, cell) in rows[slot..slot + stride].iter_mut().enumerate() {
            *cell = grey(image.pixel(left - 1 + x, top - 1 + y));
        }
        if y < 2 {
            continue;
        }
        let a = &rows[(y - 2) % 3 * stride..];
        let b = &rows[(y - 1) % 3 * stride..];
        let c = &rows[slot..];
        for x in 1..=w {
            let neighbours =
                a[x - 1] + a[x] + a[x + 1] + b[x - 1] + b[x + 1] + c[x - 1] + c[x] + c[x + 1];
            output.push((8 * b[x] - neighbours).clamp(0, 255) as u8);
        }
    }
    Some(output)
}

fn dimensions([l, t, r, b]: Rect) -> Option<[usize; 2]> {
    let (w, h) = (r.checked_sub(l)?, b.checked_sub(t)?);
    (l >= 1 && t >= 1 && w >= 4 && h >= 4).then_some([w as usize, h as usize])
}

/// Pad within the visible content. A valid crop needs a one-pixel halo
/// in the actual image and at least four pixels per axis after padding.
pub fn look(image: Rgb<'_>, [l, t, r, b]: Rect, limit: [usize; 2]) -> Option<Look> {
    let cap = |side: usize| i32::try_from(side.saturating_sub(1)).unwrap_or(i32::MAX);
    let rect = [
        l.saturating_sub(PAD).max(1),
        t.saturating_sub(PAD).max(1),
        r.saturating_add(PAD).min(cap(limit[0])),
        b.saturating_add(PAD).min(cap(limit[1])),
    ];
    let size = dimensions(rect)?;
    let origin = [rect[0] as usize, rect[1] as usize];
    Some(Look {
        rect,
        edges: edges(image, origin, size)?,
        tone: tone(image, origin, size),
    })
}

fn shape(
    kept: &[u8],
    current: &[u8],
    width: usize,
    stride: usize,
    columns: &[Bin],
    rows: &[Bin],
    cutoff: u8,
) -> u8 {
    let vertical = vertical_first(width, kept.len() / width, columns.len(), rows.len());
    let mut worst = 0;
    for row in rows {
        for col in columns {
            let mut sum = 0;
            let value = if vertical {
                for x in col.start..col.end {
                    let line = (row.start..row.end)
                        .map(|y| u64::from(kept[y * width + x].abs_diff(current[y * stride + x])))
                        .sum();
                    sum += u64::from(row.mean(line));
                }
                col.mean(sum)
            } else {
                for y in row.start..row.end {
                    let a = &kept[y * width + col.start..y * width + col.end];
                    let b = &current[y * stride + col.start..y * stride + col.end];
                    let line = a
                        .iter()
                        .zip(b)
                        .map(|(&x, &y)| u64::from(x.abs_diff(y)))
                        .sum();
                    sum += u64::from(col.mean(line));
                }
                row.mean(sum)
            };
            worst = worst.max(value);
            if worst > cutoff {
                return worst;
            }
        }
    }
    worst
}

// Visit the unshifted crop first when possible. An exact match makes
// every other translation redundant. Equal edge scores still need tone.
fn positions(start: usize, end: usize, origin: usize) -> impl Iterator<Item = usize> {
    let first = origin.min(end);
    std::iter::once(first).chain((start..=end).filter(move |&n| n != first))
}

/// Return the lexicographic minimum (shape, tone) over all fitting
/// translations. No fitting position means the caller must stop.
pub fn compare(kept: &Look, image: Rgb<'_>) -> Option<(bool, f64, f64)> {
    let size @ [w, h] = dimensions(kept.rect)?;
    if kept.edges.len() != w.checked_mul(h)? {
        return None;
    }
    let [x, y] = [kept.rect[0] as usize, kept.rect[1] as usize];
    let bounds = |origin: usize, span: usize, full: usize| {
        let lo = origin.saturating_sub(SHIFT).max(1);
        let hi = (origin + SHIFT).min(full.checked_sub(span)?.checked_sub(1)?);
        (lo <= hi).then_some((lo, hi))
    };
    let (left, right) = bounds(x, w, image.width)?;
    let (top, bottom) = bounds(y, h, image.height)?;
    let stride = w + (right - left);
    let region = edges(image, [left, top], [stride, h + (bottom - top)])?;
    let (cols, rows) = (blocks(w)?, blocks(h)?);
    let mut best = (u8::MAX, u32::MAX);
    for j in positions(top, bottom, y) {
        for i in positions(left, right, x) {
            let offset = (j - top) * stride + i - left;
            let score = shape(
                &kept.edges,
                &region[offset..],
                w,
                stride,
                &cols,
                &rows,
                best.0,
            );
            if score > best.0 {
                continue;
            }
            let delta: u32 = kept
                .tone
                .iter()
                .zip(tone(image, [i, j], size))
                .map(|(&a, b)| u32::from(a.abs_diff(b)))
                .sum();
            best = best.min((score, delta));
            if best == (0, 0) {
                return Some((true, 0.0, 0.0));
            }
        }
    }
    // The 16 RGB samples have equal weight. Compare the exact sum
    // before rounding to two decimal places with Python's half-even rule.
    let same = best.0 <= SHAPE_LIMIT && best.1 <= TONE_LIMIT * 48;
    let value = (f64::from(best.1) * 100.0 / 48.0).round_ties_even() / 100.0;
    Some((same, f64::from(best.0), value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(w: usize, h: usize, pixel: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        (0..w * h).flat_map(|i| pixel(i % w, i / w)).collect()
    }

    #[test]
    fn padded_crop_and_find_edges_use_the_one_pixel_halo() {
        assert_eq!(grey([255, 0, 0]), 76);
        assert_eq!(grey([0, 255, 0]), 150);
        assert_eq!(grey([0, 0, 255]), 29);
        let pixels = bitmap(8, 7, |x, y| match (x, y) {
            (0, 1) => [3; 3],
            (1, 1) => [10; 3],
            (4, 4) => [255, 0, 0],
            _ => [0; 3],
        });
        let image = Rgb::new(8, 7, &pixels).unwrap();
        let sample = look(image, [2, 2, 3, 3], [6, 6]).unwrap();
        assert_eq!(sample.rect, [1, 1, 5, 5]);
        assert_eq!(
            sample.edges,
            [77, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255]
        );
        assert_eq!(&sample.tone[..3], &[10; 3]);
        assert_eq!(&sample.tone[45..], &[255, 0, 0]);
        assert!(look(image, [0; 4], [8, 7]).is_none());
        assert!(look(image, [2, 2, 4, 4], [100, 100]).is_none());
        assert!(look(image, [i32::MAX; 4], [0, 0]).is_none());
    }

    #[test]
    fn box_rounds_each_pass_and_uses_fixed_precision_coefficients() {
        // 1/10 rounds down at 22 bits, so an exact half can round down.
        assert_eq!(Bin::new(10, 1, 0).mean(5), 0);
        assert_eq!(Bin::new(6, 1, 0).mean(3), 1);
        let pixels = bitmap(10, 10, |x, y| [u8::from(x == 1 && y == 1); 3]);
        let sample = look(Rgb::new(10, 10, &pixels).unwrap(), [1, 1, 9, 9], [10, 10]).unwrap();
        assert_eq!(&sample.tone[..3], &[1; 3]);
        assert_eq!(&sample.tone[3..], &[0; 45]);
        let ramp = bitmap(12, 6, |x, y| [10 * x as u8, y as u8, 10]);
        let sample = look(Rgb::new(12, 6, &ramp).unwrap(), [1, 1, 11, 5], [12, 6]).unwrap();
        for (n, line) in sample.tone.as_chunks::<12>().0.iter().enumerate() {
            let y = n as u8 + 1;
            assert_eq!(*line, [20, y, 10, 45, y, 10, 70, y, 10, 95, y, 10]);
        }
    }

    #[test]
    fn tall_controls_round_the_vertical_bins_first() {
        assert!(!vertical_first(12, 20, 4, 4));
        assert!(vertical_first(12, 21, 4, 4));
        assert!(!vertical_first(12, 24, 2, 4));
        assert!(vertical_first(12, 25, 2, 4));
        // Three rows with two lit pixels each. Horizontal rounding
        // would give 1 while each column's 2 / 5 rounds to zero.
        let pixels = bitmap(14, 23, |x, y| {
            [u8::from((1..=3).contains(&x) && (1..=3).contains(&y) && x != y); 3]
        });
        let frame = Rgb::new(14, 23, &pixels).unwrap();
        assert_eq!(tone(frame, [1, 1], [12, 21]), [0; 48]);
        assert_eq!(tone(frame, [1, 1], [12, 20])[0], 1);
    }

    #[test]
    fn translated_icon_and_missing_crop() {
        let icon = |x0, y0| {
            bitmap(20, 20, |x, y| {
                if (x0..x0 + 4).contains(&x) && (y0..y0 + 4).contains(&y) {
                    [220, 60, 60]
                } else {
                    [240; 3]
                }
            })
        };
        let original = icon(8, 8);
        let sample = look(
            Rgb::new(20, 20, &original).unwrap(),
            [8, 8, 12, 12],
            [20, 20],
        )
        .unwrap();
        assert_eq!(sample.rect, [4, 4, 16, 16]);
        for moved in [icon(5, 5), icon(11, 11), icon(10, 7)] {
            assert_eq!(
                compare(&sample, Rgb::new(20, 20, &moved).unwrap()),
                Some((true, 0.0, 0.0))
            );
        }
        let small = Rgb::new(13, 13, &[0; 13 * 13 * 3]).unwrap();
        assert_eq!(compare(&sample, small), None);
    }

    #[test]
    fn tied_edges_choose_lower_tone_even_after_first_position() {
        let ramp = bitmap(7, 6, |x, _| [10 * x as u8; 3]);
        let sample = Look {
            rect: [2, 1, 6, 5],
            edges: vec![0; 16],
            tone: [0; 48],
        };
        assert_eq!(
            compare(&sample, Rgb::new(7, 6, &ramp).unwrap()),
            Some((true, 0.0, 25.0))
        );
    }

    #[test]
    fn both_thresholds_are_inclusive_and_tone_rounding_is_half_even() {
        let black = Rgb::new(6, 6, &[0; 6 * 6 * 3]).unwrap();
        let mut sample = look(black, [1, 1, 5, 5], [6, 6]).unwrap();
        sample.edges.fill(18);
        sample.tone.fill(26);
        assert_eq!(compare(&sample, black), Some((true, 18.0, 26.0)));
        sample.tone[0] += 1;
        assert_eq!(compare(&sample, black), Some((false, 18.0, 26.02)));
        sample.tone.fill(0);
        sample.tone[0] = 6;
        sample.edges.fill(19);
        assert_eq!(compare(&sample, black), Some((false, 19.0, 0.12)));
        sample.edges.pop();
        assert!(compare(&sample, black).is_none());
    }
}
