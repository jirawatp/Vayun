//! Changes around or over an agreed area, measured in 32-pixel blocks.
use super::appearance::{grey, vertical_first};
use super::{Rect, Rgb};

const BLOCK: usize = 32;
const DIFFERS: u8 = 26;
const MARGIN: i64 = 8;

#[derive(Debug, PartialEq, Eq)]
pub struct Grid {
    pub columns: usize,
    pub rows: usize,
    pub means: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Size,
    Outside(usize, usize),
    Span,
    Cover(usize, usize),
}

// BOX at exactly 32:1 has an exact fixed-point weight. Pillow rounds
// each axis independently. A single 1024-pixel average would differ.
fn average(sum: i16) -> i16 {
    (sum + 16) / 32
}

fn block_mean(image: Rgb<'_>, x: usize, y: usize, vertical: bool) -> u8 {
    // The original crop starts at (0, 0). A narrow content dimension
    // still takes one whole block, padding only beyond the actual image.
    let left = 3 * x.min(image.width);
    let right = 3 * (x + BLOCK).min(image.width);
    let mut sums = [0_i16; BLOCK];
    let rows = image.data.chunks_exact(image.width * 3).skip(y).take(BLOCK);
    for (i, row) in rows.enumerate() {
        let pixels = row[left..right].as_chunks::<3>().0;
        if vertical {
            for (sum, &pixel) in sums.iter_mut().zip(pixels) {
                *sum += grey(pixel);
            }
        } else {
            sums[i] = pixels.iter().copied().map(grey).sum();
        }
    }
    average(sums.into_iter().map(average).sum()) as u8
}

/// Discard partial blocks at the right and bottom, retaining at least
/// one block in each direction. No full-size greyscale image is needed.
pub fn grid(image: Rgb<'_>, [width, height]: [usize; 2]) -> Option<Grid> {
    if !(1..=32768).contains(&width)
        || !(1..=32768).contains(&height)
        || width.checked_mul(height)? > super::MAX_PIXELS
    {
        return None;
    }
    let columns = (width / BLOCK).max(1);
    let rows = (height / BLOCK).max(1);
    let vertical = vertical_first(columns * BLOCK, rows * BLOCK, columns, rows);
    let mut means = Vec::new();
    means.try_reserve_exact(columns * rows).ok()?;
    for row in 0..rows {
        for col in 0..columns {
            means.push(block_mean(image, col * BLOCK, row * BLOCK, vertical));
        }
    }
    Some(Grid {
        columns,
        rows,
        means,
    })
}

fn comparable(a: &Grid, b: &Grid) -> bool {
    a.columns > 0
        && a.rows > 0
        && a.columns == b.columns
        && a.rows == b.rows
        && a.columns.checked_mul(a.rows) == Some(a.means.len())
        && a.means.len() == b.means.len()
}

pub fn differing(a: &Grid, b: &Grid) -> Option<usize> {
    comparable(a, b).then(|| {
        a.means
            .iter()
            .zip(&b.means)
            .filter(|&(&x, &y)| x.abs_diff(y) > DIFFERS)
            .count()
    })
}

/// Half-open pixel bounds. Keep the signed margin arithmetic wide enough
/// for any Rect, then use floor on the left and ceiling on the right.
fn touched(lo: i32, hi: i32, margin: i64, count: usize) -> std::ops::Range<usize> {
    let start = (i64::from(lo) - margin).max(0) as usize / BLOCK;
    let end = ((i64::from(hi) + margin).max(0) as usize).div_ceil(BLOCK);
    start.min(count)..end.min(count)
}

fn check(a: &Grid, b: &Grid, [l, t, r, bottom]: Rect, inside: bool) -> Option<Stop> {
    if !comparable(a, b) {
        return Some(Stop::Size);
    }
    let margin = if inside { 0 } else { MARGIN };
    let xs = touched(l, r, margin, b.columns);
    let ys = touched(t, bottom, margin, b.rows);
    let mut cells = Vec::new();
    if cells.try_reserve_exact(b.means.len()).is_err() {
        return Some(Stop::Size);
    }
    let mut total = 0;
    let mut moved = 0;
    for row in 0..b.rows {
        let in_row = ys.contains(&row);
        for col in 0..b.columns {
            let i = row * b.columns + col;
            let included = (in_row && xs.contains(&col)) == inside;
            let changed = included && a.means[i].abs_diff(b.means[i]) > DIFFERS;
            cells.push(changed);
            total += usize::from(included);
            moved += usize::from(changed);
        }
    }
    if moved == 0 {
        return None;
    }
    // Check overall share before span. All thresholds are strict.
    if !inside && moved > total / 10 {
        return Some(Stop::Outside(moved, total));
    }
    let mut todo = Vec::new();
    if todo.try_reserve_exact(moved).is_err() {
        return Some(Stop::Size);
    }
    // Seed in row-major order for a deterministic reason when more than
    // one patch qualifies. Mark on enqueue, so each cell is visited once.
    for seed in 0..cells.len() {
        if !std::mem::take(&mut cells[seed]) {
            continue;
        }
        let (mut left, mut top) = (seed % b.columns, seed / b.columns);
        let (mut right, mut bottom) = (left, top);
        let mut count = 0;
        todo.push(seed);
        while let Some(i) = todo.pop() {
            let (x, y) = (i % b.columns, i / b.columns);
            count += 1;
            left = left.min(x);
            right = right.max(x);
            top = top.min(y);
            bottom = bottom.max(y);
            let mut visit = |next: usize| {
                if std::mem::take(&mut cells[next]) {
                    todo.push(next);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < b.columns {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - b.columns);
            }
            if y + 1 < b.rows {
                visit(i + b.columns);
            }
        }
        if inside {
            if count > 3 * total / 10 {
                return Some(Stop::Cover(count, total));
            }
        } else if right - left >= b.columns / 4 || bottom - top >= b.rows / 4 {
            // Span includes both endpoints, so a distance of floor(n / 4)
            // is already strictly longer than a quarter of the grid.
            return Some(Stop::Span);
        }
    }
    None
}

pub fn outside(a: &Grid, b: &Grid, area: Rect) -> Option<Stop> {
    check(a, b, area, false)
}

pub fn over(a: &Grid, b: &Grid, area: Rect) -> Option<Stop> {
    check(a, b, area, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(columns: usize, rows: usize, points: &[usize]) -> Grid {
        let mut means = vec![0; columns * rows];
        for &i in points {
            means[i] = 27;
        }
        Grid {
            columns,
            rows,
            means,
        }
    }

    #[test]
    fn crop_discards_remainders_but_pads_a_small_image_with_black() {
        let mut data = vec![255; 65 * 63 * 3];
        for row in data.as_chunks_mut::<{ 65 * 3 }>().0.iter_mut().take(32) {
            for (x, pixel) in row.as_chunks_mut::<3>().0.iter_mut().take(64).enumerate() {
                pixel.copy_from_slice(if x < 32 { &[255, 0, 0] } else { &[0, 255, 0] });
            }
        }
        let image = Rgb::new(65, 63, &data).unwrap();
        let full = grid(image, [65, 63]).unwrap();
        assert_eq!((full.columns, full.rows), (2, 1));
        assert_eq!(full.means, [76, 150]);
        assert_eq!(grid(image, [8, 8]).unwrap().means, [76]);
        let tiny = Rgb::new(16, 16, &[255; 16 * 16 * 3]).unwrap();
        assert_eq!(grid(tiny, [16, 16]).unwrap().means, [64]);
        assert!(grid(tiny, [0, 16]).is_none());
        assert!(grid(tiny, [usize::MAX, 1]).is_none());
    }

    #[test]
    fn box_pass_order_follows_the_cropped_dimensions() {
        let mut data = vec![0; 32 * 96 * 3];
        for row in data.as_chunks_mut::<{ 32 * 3 }>().0.iter_mut().take(16) {
            row[..3].fill(16);
        }
        let image = Rgb::new(32, 96, &data).unwrap();
        // Horizontal first: 16 rows round to 1 then their mean rounds to 1.
        // Vertical first: a single column rounds to 8 then its mean to 0.
        assert_eq!(grid(image, [32, 64]).unwrap().means, [1, 0]);
        assert_eq!(grid(image, [32, 96]).unwrap().means, [0, 0, 0]);
    }

    #[test]
    fn strict_difference_and_size_checks_apply_before_masking() {
        let empty = marked(2, 2, &[]);
        let mut now = marked(2, 2, &[1]);
        now.means[0] = 26;
        assert_eq!(differing(&empty, &now), Some(1));
        assert_eq!(differing(&now, &empty), Some(1));
        now.means.pop();
        for invalid in [now, marked(1, 4, &[])] {
            assert_eq!(differing(&empty, &invalid), None);
            assert_eq!(outside(&empty, &invalid, [0; 4]), Some(Stop::Size));
            assert_eq!(over(&empty, &invalid, [0; 4]), Some(Stop::Size));
        }
    }

    #[test]
    fn outside_excludes_eight_pixels_and_checks_share_before_span() {
        let empty = marked(10, 10, &[]);
        let area = [32, 32, 64, 64];
        assert_eq!(outside(&empty, &marked(10, 10, &[0, 1, 2]), area), None);
        assert_eq!(
            outside(&empty, &marked(10, 10, &[30, 31, 32]), area),
            Some(Stop::Span)
        );
        let all = marked(10, 10, &(0..100).collect::<Vec<_>>());
        assert_eq!(outside(&empty, &all, [0, 0, 320, 320]), None);
        assert_eq!(outside(&empty, &all, area), Some(Stop::Outside(91, 91)));
        let away = [400, 0, 432, 32];
        let mut diagonal = marked(10, 10, &[0, 11, 22, 33, 44, 55, 66, 77, 88, 99]);
        assert_eq!(outside(&empty, &diagonal, away), None);
        diagonal.means[1] = 27;
        assert_eq!(
            outside(&empty, &diagonal, away),
            Some(Stop::Outside(11, 100))
        );
        let wide = marked(8, 8, &[]);
        assert_eq!(outside(&wide, &marked(8, 8, &[1, 9]), away), None);
        assert_eq!(
            outside(&wide, &marked(8, 8, &[1, 9, 17]), away),
            Some(Stop::Span)
        );
    }

    #[test]
    fn over_counts_only_joined_cells_and_reports_first_qualifying_patch() {
        let empty = marked(10, 1, &[]);
        let area = [0, 0, 320, 32];
        let split = marked(10, 1, &[0, 1, 2, 5, 6, 7]);
        assert_eq!(over(&empty, &split, area), None);
        let two = marked(10, 1, &[0, 1, 2, 3, 5, 6, 7, 8, 9]);
        assert_eq!(over(&empty, &two, area), Some(Stop::Cover(4, 10)));
        let one = marked(10, 1, &[1]);
        assert_eq!(over(&empty, &one, [0, 0, 32, 32]), None);
        assert_eq!(over(&empty, &one, [31, 0, 33, 1]), Some(Stop::Cover(1, 2)));
        let square = marked(3, 3, &[]);
        let full = [i32::MIN, i32::MIN, i32::MAX, i32::MAX];
        assert_eq!(over(&square, &marked(3, 3, &[0, 4, 8]), full), None);
        assert_eq!(over(&square, &marked(3, 3, &[1, 2, 3]), full), None);
        assert_eq!(
            over(&square, &marked(3, 3, &[1, 2, 4]), full),
            Some(Stop::Cover(3, 9))
        );
    }
}
