//! Window pixel checks. No capture, inference, input or system handles here.
// Only `lanes` calls instructions of the processor by name.
#![deny(unsafe_code)]

pub mod appearance;
pub mod block;
pub mod control;
pub mod dense;
pub mod filter;
pub mod grid;
pub mod labels;
mod lanes;
pub mod locator;
pub mod picture;
pub mod pointer;
pub mod scale;
pub mod watch;

pub type Rect = [i32; 4];

/// A normalized OCR label, with a second form that masks decimal runs.
/// The caller supplies both forms, with its own Unicode rules.
#[derive(Debug, Clone, Copy)]
pub struct Line<'a> {
    pub text: &'a str,
    pub kind: &'a str,
    pub rect: Rect,
}
const MAX_PIXELS: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
pub struct Rgb<'a> {
    width: usize,
    height: usize,
    data: &'a [u8],
}
impl<'a> Rgb<'a> {
    pub fn new(width: usize, height: usize, data: &'a [u8]) -> Option<Self> {
        if width == 0 || height == 0 || width > 32768 || height > 32768 {
            return None;
        }
        let count = width * height;
        (count <= MAX_PIXELS && data.len() == 3 * count).then_some(Self {
            width,
            height,
            data,
        })
    }

    #[inline]
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        assert!(x < self.width && y < self.height);
        let pos = 3 * (self.width * y + x);
        [self.data[pos], self.data[pos + 1], self.data[pos + 2]]
    }

    fn contains(&self, [l, t, r, b]: Rect) -> bool {
        0 <= l && l < r && r <= self.width as i32 && 0 <= t && t < b && b <= self.height as i32
    }
}

#[derive(Debug, PartialEq)]
pub struct Change {
    pub changed: bool,
    pub pixels: usize,
    pub bounds: Option<Rect>,
}

/// Both windows must have the same dimensions. Caller may crop both images
/// identically first. Bounds are relative to the supplied RGB buffers.
// Inside a function of the app it would be compiled for size with it.
#[inline(never)]
pub fn difference(
    before: Rgb<'_>,
    after: Rgb<'_>,
    threshold: u8,
    min_pixels: usize,
    min_side: usize,
) -> Option<Change> {
    if before.width != after.width || before.height != after.height {
        return None;
    }
    let mut pixels = 0usize;
    let [mut x0, mut y0, mut x1, mut y1] = [before.width, before.height, 0, 0];
    let stride = before.width * 3;
    for (y, (a, b)) in before
        .data
        .chunks_exact(stride)
        .zip(after.data.chunks_exact(stride))
        .enumerate()
    {
        if a == b {
            continue;
        }
        for (x, (p, q)) in a
            .as_chunks::<3>()
            .0
            .iter()
            .zip(b.as_chunks::<3>().0)
            .enumerate()
        {
            if p[0]
                .abs_diff(q[0])
                .max(p[1].abs_diff(q[1]))
                .max(p[2].abs_diff(q[2]))
                > threshold
            {
                pixels += 1;
                x0 = x0.min(x);
                x1 = x1.max(x + 1);
                y0 = y0.min(y);
                y1 = y + 1;
            }
        }
    }
    let bounds = (pixels != 0).then_some([x0 as i32, y0 as i32, x1 as i32, y1 as i32]);
    let changed = pixels != 0 && pixels >= min_pixels && (x1 - x0).min(y1 - y0) >= min_side;
    Some(Change {
        changed,
        pixels,
        bounds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_and_size_checked_before_access() {
        assert!(Rgb::new(usize::MAX, 2, &[]).is_none());
        assert!(Rgb::new(2, 2, &[0; 11]).is_none());
        assert!(Rgb::new(0, 1, &[]).is_none());
        let data = [0; 3 * 16];
        assert!(difference(
            Rgb::new(1, 16, &data).unwrap(),
            Rgb::new(4, 4, &data).unwrap(),
            10,
            16,
            4
        )
        .is_none());
    }

    #[test]
    fn threshold_count_and_spread_are_independent() {
        let mut data = [10u8; 3 * 25];
        let a = Rgb::new(5, 5, &[0; 3 * 25]).unwrap();
        for y in 1..5 {
            for x in 1..5 {
                data[3 * (y * 5 + x) + 2] = 11;
            }
        }
        let b = Rgb::new(5, 5, &data).unwrap();
        assert_eq!(
            difference(a, b, 10, 16, 4),
            Some(Change {
                changed: true,
                pixels: 16,
                bounds: Some([1, 1, 5, 5])
            })
        );
        for (threshold, count, side) in [(11, 16, 4), (10, 17, 4), (10, 16, 5)] {
            assert!(!difference(a, b, threshold, count, side).unwrap().changed);
        }
        assert_eq!(
            difference(a, a, 10, 0, 0),
            Some(Change {
                changed: false,
                pixels: 0,
                bounds: None
            })
        );
    }
}
