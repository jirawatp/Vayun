//! Hold a candidate to the swatch and size shown for the original agreement.
//! Rectangles are in picture pixels, excluding the right and bottom edges.
use super::{Rect, Rgb};

const TOLERANCE: u8 = 24;
const SPREAD: f64 = 18.0;
const COLOUR: u8 = 30;
const SIZE: f64 = 0.15;
const SIZE_PX: i32 = 2;
const MIN_SIDE: i32 = 6;
const MAX_SHARE: f64 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Block {
    pub rect: Rect,
    pub colour: [u8; 3],
    pub spread: f64,
}

impl Block {
    pub fn size(self) -> [i32; 2] {
        let [l, t, r, b] = self.rect;
        [r.saturating_sub(l), b.saturating_sub(t)]
    }

    pub fn middle(self) -> [i32; 2] {
        let [l, t, r, b] = self.rect;
        let midpoint = |a: i32, b: i32| (i64::from(a) + i64::from(b)).div_euclid(2) as i32;
        [midpoint(l, r), midpoint(t, b)]
    }

    pub fn describe(self) -> String {
        let [w, h] = self.size();
        let [r, g, b] = self.colour;
        format!("a block of about {w}x{h} px of colour #{r:02x}{g:02x}{b:02x}")
    }
}

/// Only the zero-based index of an overlapping line crosses this boundary.
/// The caller keeps the original text, separate from any logged reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    OutsideArea,
    TooLarge,
    TooSmall,
    PastEdge,
    OtherColour([u8; 3]),
    OtherSize([i32; 2]),
    Uneven,
    TextOnBlock(usize),
}

fn frame(image: Rgb<'_>) -> Rect {
    [0, 0, image.width as i32, image.height as i32]
}

fn contains([l, t, r, b]: Rect, x: i32, y: i32) -> bool {
    l <= x && x < r && t <= y && y < b
}

fn inside([l, t, r, b]: Rect, area: Rect) -> bool {
    l < r && t < b && area[0] <= l && area[1] <= t && r <= area[2] && b <= area[3]
}

fn near(pixel: [u8; 3], seed: [u8; 3], tolerance: u8) -> bool {
    (0..3).all(|i| pixel[i].abs_diff(seed[i]) <= tolerance)
}

/// Pillow uses the upper median and population standard deviation for each
/// channel, including every pixel in the box, even holes in the component.
fn statistics(image: Rgb<'_>, rect: Rect) -> Block {
    let [l, t, r, b] = rect;
    let mut histogram = [[0u64; 256]; 3];
    for y in t..b {
        for x in l..r {
            let [red, green, blue] = image.pixel(x as usize, y as usize);
            histogram[0][red as usize] += 1;
            histogram[1][green as usize] += 1;
            histogram[2][blue as usize] += 1;
        }
    }
    let count = (r - l) as u64 * (b - t) as u64;
    let mut colour = [0; 3];
    let mut spread = 0.0_f64;
    for (i, bins) in histogram.iter().enumerate() {
        let (mut cumulative, mut sum, mut squares) = (0u64, 0u64, 0u64);
        for (value, &n) in bins.iter().enumerate() {
            if cumulative <= count / 2 && cumulative + n > count / 2 {
                colour[i] = value as u8;
            }
            cumulative += n;
            sum += value as u64 * n;
            squares += (value * value) as u64 * n;
        }
        // At most 2^24 pixels in Rgb, so the sum is below 2^32. Divide
        // the integer square before conversion, as in ImageStat.var.
        let square = sum * sum;
        let correction = (square / count) as f64 + (square % count) as f64 / count as f64;
        spread = spread.max(((squares as f64 - correction) / count as f64).sqrt());
    }
    Block {
        rect,
        colour,
        spread,
    }
}

/// Flood horizontal runs connected by a vertical neighbour. Include one
/// extra pixel on each available side to detect a crossing of the bound.
pub fn grow(image: Rgb<'_>, x: i32, y: i32, bound: Rect) -> Result<Block, Why> {
    let picture = frame(image);
    if !contains(bound, x, y) || !contains(picture, x, y) {
        return Err(Why::OutsideArea);
    }
    let left = bound[0].saturating_sub(1).max(0);
    let top = bound[1].saturating_sub(1).max(0);
    let right = bound[2].saturating_add(1).min(picture[2]);
    let bottom = bound[3].saturating_add(1).min(picture[3]);
    let stride = (right - left) as usize;
    let seed = image.pixel(x as usize, y as usize);
    let mut remaining = vec![true; stride * (bottom - top) as usize];
    let mut spans = vec![(x, x + 1, y)];
    let mut rect = [x, y, x + 1, y + 1];
    while let Some((start, stop, py)) = spans.pop() {
        let offset = (py - top) as usize * stride;
        let row = &mut remaining[offset..offset + stride];
        let mut at = (start - left) as usize;
        while at < (stop - left) as usize {
            let available = |i: usize| {
                row[i] && near(image.pixel(left as usize + i, py as usize), seed, TOLERANCE)
            };
            if !available(at) {
                at += 1;
                continue;
            }
            let (mut lo, mut hi) = (at, at + 1);
            while lo > 0 && available(lo - 1) {
                lo -= 1;
            }
            while hi < stride && available(hi) {
                hi += 1;
            }
            let (px, end) = (left + lo as i32, left + hi as i32);
            if px < bound[0] || end > bound[2] || py < bound[1] || py >= bound[3] {
                return Err(Why::TooLarge);
            }
            rect = [
                rect[0].min(px),
                rect[1].min(py),
                rect[2].max(end),
                rect[3].max(py + 1),
            ];
            row[lo..hi].fill(false);
            if py > top {
                spans.push((px, end, py - 1));
            }
            if py + 1 < bottom {
                spans.push((px, end, py + 1));
            }
            at = hi;
        }
    }
    if rect[2] - rect[0] < MIN_SIDE || rect[3] - rect[1] < MIN_SIDE {
        return Err(Why::TooSmall);
    }
    Ok(statistics(image, rect))
}

fn solid(block: Block, lines: &[Rect]) -> Result<Block, Why> {
    if block.spread > SPREAD {
        return Err(Why::Uneven);
    }
    let [l, t, r, b] = block.rect;
    if let Some(index) = lines
        .iter()
        .position(|line| line[0] < r && l < line[2] && line[1] < b && t < line[3])
    {
        return Err(Why::TextOnBlock(index));
    }
    Ok(block)
}

pub fn agreed(image: Rgb<'_>, x: i32, y: i32, area: Rect, lines: &[Rect]) -> Result<Block, Why> {
    let block = match grow(image, x, y, area) {
        Err(Why::TooLarge) => return Err(Why::PastEdge),
        other => other?,
    };
    let [w, h] = block.size();
    let share =
        MAX_SHARE * f64::from(area[2].abs_diff(area[0])) * f64::from(area[3].abs_diff(area[1]));
    if f64::from(w) * f64::from(h) > share {
        return Err(Why::TooLarge);
    }
    solid(block, lines)
}

fn reach(kept: Block, x: i32, y: i32, within: Rect) -> Rect {
    let [dx, dy] = kept
        .size()
        .map(|side| ((f64::from(side) * (1.0 + SIZE)) as i32).saturating_add(SIZE_PX + 1));
    [
        within[0].max(x.saturating_sub(dx)),
        within[1].max(y.saturating_sub(dy)),
        within[2].min(x.saturating_add(dx).saturating_add(1)),
        within[3].min(y.saturating_add(dy).saturating_add(1)),
    ]
}

fn other_size(block: Block, kept: Block) -> bool {
    block
        .size()
        .into_iter()
        .zip(kept.size())
        .any(|(now, agreed)| {
            f64::from(now.abs_diff(agreed)) > (SIZE * f64::from(agreed)).max(f64::from(SIZE_PX))
        })
}

fn check(block: Block, kept: Block, lines: &[Rect]) -> Result<Block, Why> {
    if !near(block.colour, kept.colour, COLOUR) {
        return Err(Why::OtherColour(block.colour));
    }
    if other_size(block, kept) {
        return Err(Why::OtherSize(block.size()));
    }
    solid(block, lines)
}

pub fn matches(
    image: Rgb<'_>,
    x: i32,
    y: i32,
    area: Rect,
    kept: Block,
    lines: &[Rect],
) -> Result<Block, Why> {
    match grow(image, x, y, reach(kept, x, y, area)) {
        Ok(candidate) => check(candidate, kept, lines),
        Err(reason) => {
            // Retry only to explain a refusal. A clipped block never passes.
            if grow(image, x, y, reach(kept, x, y, frame(image)))
                .is_ok_and(|whole| !other_size(whole, kept) && !inside(whole.rect, area))
            {
                return Err(Why::PastEdge);
            }
            Err(reason)
        }
    }
}

pub fn changed(image: Rgb<'_>, kept: Block) -> bool {
    if !image.contains(kept.rect) {
        return false;
    }
    let current = statistics(image, kept.rect);
    if !near(current.colour, kept.colour, COLOUR) || current.spread > SPREAD {
        return true;
    }
    let [x, y] = kept.middle();
    match grow(image, x, y, reach(kept, x, y, frame(image))) {
        Err(_) => true,
        Ok(block) => other_size(block, kept),
    }
}

fn each(image: Rgb<'_>, area: Rect, kept: Block, lines: &[Rect], unique: bool) -> Option<Block> {
    if !image.contains(area) {
        return None;
    }
    let [w, h] = kept.size();
    let step = (w.min(h) / 2).max(1) as usize;
    let mut looked = Vec::new();
    let mut found = None;
    for y in (area[1]..area[3]).step_by(step) {
        for x in (area[0]..area[2]).step_by(step) {
            if !near(image.pixel(x as usize, y as usize), kept.colour, COLOUR)
                || looked.iter().any(|&rect| contains(rect, x, y))
            {
                continue;
            }
            let Ok(block) = grow(image, x, y, reach(kept, x, y, area)) else {
                continue;
            };
            // The original search skips an entire inspected rectangle even
            // if it failed the colour, size, spread or text test.
            looked.push(block.rect);
            if check(block, kept, lines).is_ok() {
                if !unique {
                    return Some(block);
                }
                if found.is_some() {
                    return None;
                }
                found = Some(block);
            }
        }
    }
    found
}

pub fn find(image: Rgb<'_>, area: Rect, kept: Block, lines: &[Rect]) -> Option<Block> {
    each(image, area, kept, lines, false)
}

pub fn only(image: Rgb<'_>, area: Rect, kept: Block, lines: &[Rect]) -> Option<Block> {
    each(image, area, kept, lines, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUE: [u8; 3] = [47, 107, 255];
    const AREA: Rect = [0, 0, 128, 128];
    const FIRST: Rect = [12, 12, 52, 52];
    const SECOND: Rect = [64, 72, 104, 112];

    struct Board(Vec<u8>);
    impl Board {
        fn empty() -> Self {
            Self(vec![200; 3 * 128 * 128])
        }

        fn paint(&mut self, [l, t, r, b]: Rect, rgb: [u8; 3]) {
            for y in t..b {
                for x in l..r {
                    let index = 3 * (128 * y + x) as usize;
                    self.0[index..index + 3].copy_from_slice(&rgb);
                }
            }
        }

        fn image(&self) -> Rgb<'_> {
            Rgb::new(128, 128, &self.0).unwrap()
        }
    }

    fn kept() -> Block {
        let mut board = Board::empty();
        board.paint(FIRST, BLUE);
        agreed(board.image(), 32, 32, AREA, &[]).unwrap()
    }

    #[test]
    fn follow_a_moved_block_and_keep_the_original_description() {
        let original = kept();
        assert_eq!(original.rect, FIRST);
        assert_eq!(original.colour, BLUE);
        assert_eq!(original.size(), [40, 40]);
        assert_eq!(original.middle(), [32, 32]);
        assert_eq!(
            original.describe(),
            "a block of about 40x40 px of colour #2f6bff"
        );
        let mut board = Board::empty();
        board.paint(SECOND, BLUE);
        let moved = matches(board.image(), 84, 92, AREA, original, &[]).unwrap();
        assert_eq!(moved.rect, SECOND);
        assert_eq!(moved.colour, BLUE);
        assert_eq!(moved.spread, 0.0);
    }

    #[test]
    fn only_orthogonal_runs_connected_to_the_original_seed_contribute() {
        let mut board = Board::empty();
        board.paint([0, 0, 3, 6], BLUE);
        board.paint([3, 0, 6, 6], [71, 83, 231]); // exactly 24 away in each channel
        board.paint([6, 0, 7, 6], [72, 83, 231]); // close to the neighbour, not to the seed
        board.paint([6, 6, 9, 9], BLUE); // diagonal only
        let found = grow(board.image(), 0, 0, AREA).unwrap();
        assert_eq!(found.rect, [0, 0, 6, 6]);
        assert_eq!(found.colour, [71, 107, 255]); // upper median in each channel
        assert_eq!(found.spread, 12.0);
        assert_eq!(grow(board.image(), 7, 7, AREA), Err(Why::TooSmall));
    }

    #[test]
    fn edges_and_area_fraction_are_independent_limits() {
        let mut board = Board::empty();
        board.paint([0, 0, 64, 64], BLUE);
        assert!(agreed(board.image(), 0, 0, AREA, &[]).is_ok());
        board.paint([64, 0, 65, 64], BLUE);
        assert_eq!(agreed(board.image(), 0, 0, AREA, &[]), Err(Why::TooLarge));
        board = Board::empty();
        board.paint(FIRST, BLUE);
        assert!(grow(board.image(), 12, 12, FIRST).is_ok());
        for cut in [
            [13, 0, 128, 128],
            [0, 13, 128, 128],
            [0, 0, 51, 128],
            [0, 0, 128, 51],
        ] {
            assert_eq!(grow(board.image(), 32, 32, cut), Err(Why::TooLarge));
            assert_eq!(agreed(board.image(), 32, 32, cut, &[]), Err(Why::PastEdge));
            assert_eq!(
                matches(board.image(), 32, 32, cut, kept(), &[]),
                Err(Why::PastEdge)
            );
        }
        assert_eq!(grow(board.image(), 52, 12, FIRST), Err(Why::OutsideArea));
        assert_eq!(grow(board.image(), -1, 0, AREA), Err(Why::OutsideArea));
        board.paint(AREA, BLUE);
        assert_eq!(
            matches(board.image(), 32, 32, FIRST, kept(), &[]),
            Err(Why::TooLarge)
        );
    }

    #[test]
    fn reject_holes_and_text_even_when_colour_and_size_still_match() {
        let mut board = Board::empty();
        board.paint(FIRST, BLUE);
        let lines = [
            [52, 14, 70, 22],
            [10, 52, 31, 72],
            [20, 20, 22, 24],
            [20, 21, 33, 33],
        ];
        assert_eq!(
            agreed(board.image(), 16, 16, AREA, &lines),
            Err(Why::TextOnBlock(2))
        );
        assert_eq!(
            matches(board.image(), 16, 16, AREA, kept(), &lines),
            Err(Why::TextOnBlock(2))
        );
        assert_eq!(find(board.image(), AREA, kept(), &lines), None);
        assert!(matches(board.image(), 16, 16, AREA, kept(), &lines[..2]).is_ok());
        // Runs split around the white centre and rejoin below it.
        board.paint([27, 20, 36, 40], [255; 3]);
        let raw = grow(board.image(), 16, 16, AREA).unwrap();
        assert_eq!(raw.rect, FIRST);
        assert_eq!(raw.colour, BLUE);
        assert!(raw.spread > SPREAD);
        assert_eq!(
            agreed(board.image(), 16, 16, AREA, &lines),
            Err(Why::Uneven)
        );
        assert_eq!(
            matches(board.image(), 16, 16, AREA, kept(), &lines),
            Err(Why::Uneven)
        );
        assert!(changed(board.image(), kept()));
    }

    #[test]
    fn per_channel_colour_and_per_side_size_thresholds_are_inclusive() {
        let original = kept();
        let mut board = Board::empty();
        board.paint(FIRST, [77, 77, 225]);
        assert!(matches(board.image(), 32, 32, AREA, original, &[]).is_ok());
        assert!(!changed(board.image(), original));
        let dimmed = [77, 77, 224];
        board.paint(FIRST, dimmed);
        assert_eq!(
            matches(board.image(), 32, 32, AREA, original, &[]),
            Err(Why::OtherColour(dimmed))
        );
        assert!(changed(board.image(), original));
        for w in [30, 34, 40, 46, 47, 48] {
            let mut board = Board::empty();
            board.paint([12, 12, 12 + w, 52], BLUE);
            let found = matches(board.image(), 32, 32, AREA, original, &[]);
            if (34..=46).contains(&w) {
                assert!(found.is_ok());
            } else {
                assert_eq!(found, Err(Why::OtherSize([w, 40])));
            }
            // A smaller block can change the colour spread in the old box
            // even when its new dimensions would match a fresh candidate.
            assert_eq!(changed(board.image(), original), !(40..=46).contains(&w));
        }
        let small = Block {
            rect: [0, 0, 8, 8],
            ..original
        };
        assert!(!other_size(
            Block {
                rect: [0, 0, 6, 10],
                ..original
            },
            small
        ));
        assert!(other_size(
            Block {
                rect: [0, 0, 8, 11],
                ..original
            },
            small
        ));
        assert!(solid(
            Block {
                spread: 18.0,
                ..original
            },
            &[]
        )
        .is_ok());
    }

    #[test]
    fn find_is_row_major_and_only_refuses_ambiguous_or_missing_choices() {
        let mut board = Board::empty();
        let original = kept();
        assert!(changed(board.image(), original));
        assert_eq!(find(board.image(), AREA, original, &[]), None);
        assert_eq!(only(board.image(), AREA, original, &[]), None);
        board.paint(SECOND, BLUE);
        assert_eq!(
            only(board.image(), AREA, original, &[]).unwrap().rect,
            SECOND
        );
        assert_eq!(find(board.image(), [0, 0, 60, 128], original, &[]), None);
        board.paint(FIRST, BLUE);
        assert_eq!(find(board.image(), AREA, original, &[]), Some(original));
        assert_eq!(only(board.image(), AREA, original, &[]), None);
        assert_eq!(
            only(board.image(), AREA, original, &[FIRST]).unwrap().rect,
            SECOND
        );
    }
}
