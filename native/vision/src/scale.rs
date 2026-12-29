//! Pillow's 8-bit BILINEAR filter, one row of the picture at a time. The
//! driver's window pictures and the locator's input use it. Pixels are only
//! ever multiplied by integers, so the same pixels always give the same
//! result. Clicks rely on that.

const ONE: u32 = 1 << 22;

pub type Pixel = [u8; 3];

/// The bytes of a pixel in the rows that come in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Rgb,
    /// The fourth byte is left out.
    Bgra,
}

impl Order {
    fn bytes(self) -> usize {
        match self {
            Self::Rgb => 3,
            Self::Bgra => 4,
        }
    }
}

/// One pixel of the result is a sum over `start..end` of the input. Its
/// weights begin at `at`.
struct Span {
    start: usize,
    end: usize,
    at: usize,
}

/// One axis. All weights lie in one list.
struct Table {
    spans: Vec<Span>,
    weights: Vec<u32>,
}

impl Table {
    // The filter widens when reducing, renormalizes at the border and rounds
    // after *each* axis using 22 fractional bits.
    fn new(input: usize, output: usize) -> Self {
        let scale = input as f64 / output as f64;
        let support = scale.max(1.0);
        let inverse = 1.0 / support;
        let mut weights = Vec::new();
        let spans = (0..output)
            .map(|index| {
                let centre = (index as f64 + 0.5) * scale;
                let start = (centre - support + 0.5) as usize;
                let end = ((centre + support + 0.5) as usize).min(input);
                let weight =
                    |i: usize| (1.0 - ((i as f64 - centre + 0.5) * inverse).abs()).max(0.0);
                let sum: f64 = (start..end).map(weight).sum();
                let at = weights.len();
                weights
                    .extend((start..end).map(|i| (weight(i) / sum * f64::from(ONE) + 0.5) as u32));
                Span { start, end, at }
            })
            .collect();
        Self { spans, weights }
    }

    fn longest(&self) -> usize {
        let lengths = self.spans.iter().map(|span| span.end - span.start);
        lengths.max().unwrap_or(0)
    }

    #[inline(never)]
    fn across<const N: usize>(&self, row: &[u8], out: &mut [u8], pixel: fn([u8; N]) -> Pixel) {
        let row = row.as_chunks::<N>().0;
        for (span, out) in self.spans.iter().zip(out.as_chunks_mut::<3>().0) {
            let mut sum = [ONE / 2; N];
            for (from, &weight) in row[span.start..span.end]
                .iter()
                .zip(&self.weights[span.at..])
            {
                for c in 0..N {
                    sum[c] += u32::from(from[c]) * weight;
                }
            }
            *out = pixel(sum.map(byte));
        }
    }

    /// `ring` holds the last rows, row `i` at `i` modulo their number.
    #[inline(never)]
    fn down(&self, index: usize, ring: &[u8], sums: &mut [u32], out: &mut [u8]) {
        let (span, width) = (&self.spans[index], out.len());
        let slots = ring.len() / width;
        sums.fill(ONE / 2);
        for (i, &weight) in (span.start..span.end).zip(&self.weights[span.at..]) {
            let row = &ring[i % slots * width..][..width];
            for (sum, &value) in sums.iter_mut().zip(row) {
                *sum += u32::from(value) * weight;
            }
        }
        for (out, &sum) in out.iter_mut().zip(sums.iter()) {
            *out = byte(sum);
        }
    }
}

fn byte(sum: u32) -> u8 {
    (sum / ONE).min(255) as u8
}

fn rgb(pixel: Pixel) -> Pixel {
    pixel
}

fn bgra([b, g, r, _]: [u8; 4]) -> Pixel {
    [r, g, b]
}

/// Takes the rows of a picture from top to bottom and keeps only the few that
/// the next row of the result needs.
pub struct Scaler {
    order: Order,
    from: [usize; 2],
    /// None when this axis keeps its size.
    across: Option<Table>,
    down: Option<Table>,
    down_first: bool,
    ring: Vec<u8>,
    sums: Vec<u32>,
    line: Vec<u8>,
    out: Vec<Pixel>,
    /// Rows that came in, and rows of the result.
    seen: usize,
    done: usize,
    broken: bool,
    count: usize,
}

impl Scaler {
    /// None for an empty picture, or without memory for the result.
    pub fn new(from: [usize; 2], to: [usize; 2], order: Order) -> Option<Self> {
        if from.contains(&0) || to.contains(&0) {
            return None;
        }
        let count = to[0].checked_mul(to[1])?;
        let mut out = Vec::new();
        out.try_reserve_exact(count).ok()?;
        let across = (from[0] != to[0]).then(|| Table::new(from[0], to[0]));
        let down = (from[1] != to[1]).then(|| Table::new(from[1], to[1]));
        // Pillow 13 changes pass order for a large vertical reduction.
        let down_first = across.is_none()
            || down.is_some()
                && from[1] as i64 - to[1] as i64 > 2 * (from[0] as i64 - to[0] as i64);
        let width = if down_first {
            from[0].checked_mul(order.bytes())?
        } else {
            to[0].checked_mul(3)?
        };
        let rows = down.as_ref().map_or(0, Table::longest);
        let mut ring = Vec::new();
        ring.try_reserve_exact(width.checked_mul(rows)?).ok()?;
        ring.resize(width * rows, 0);
        Some(Self {
            order,
            from,
            across,
            sums: vec![0; if down.is_some() { width } else { 0 }],
            down,
            down_first,
            ring,
            line: vec![0; width],
            out,
            seen: 0,
            done: 0,
            broken: false,
            count,
        })
    }

    /// The next row, without padding.
    pub fn push(&mut self, row: &[u8]) {
        if row.len() != self.from[0] * self.order.bytes() || self.seen == self.from[1] {
            self.broken = true;
            return;
        }
        let width = self.line.len();
        let Some(down) = &self.down else {
            self.seen += 1;
            return keep(&mut self.out, self.across.as_ref(), row, self.order);
        };
        let slots = self.ring.len() / width;
        let slot = &mut self.ring[self.seen % slots * width..][..width];
        match &self.across {
            Some(across) if !self.down_first => sample(across, row, slot, self.order),
            _ => slot.copy_from_slice(row),
        }
        self.seen += 1;
        while down
            .spans
            .get(self.done)
            .is_some_and(|span| span.end <= self.seen)
        {
            down.down(self.done, &self.ring, &mut self.sums, &mut self.line);
            self.done += 1;
            if self.down_first {
                keep(&mut self.out, self.across.as_ref(), &self.line, self.order);
            } else {
                keep(&mut self.out, None, &self.line, Order::Rgb);
            }
        }
    }

    /// None when a row was missing, too much or of another length.
    pub fn finish(self) -> Option<Vec<Pixel>> {
        (!self.broken && self.seen == self.from[1] && self.out.len() == self.count)
            .then_some(self.out)
    }
}

fn sample(table: &Table, row: &[u8], out: &mut [u8], order: Order) {
    match order {
        Order::Rgb => table.across::<3>(row, out, rgb),
        Order::Bgra => table.across::<4>(row, out, bgra),
    }
}

/// One row of the result. Its place was reserved.
fn keep(out: &mut Vec<Pixel>, across: Option<&Table>, row: &[u8], order: Order) {
    if let Some(table) = across {
        let start = out.len();
        out.resize(start + table.spans.len(), [0; 3]);
        return sample(table, row, out[start..].as_flattened_mut(), order);
    }
    match order {
        Order::Rgb => out.extend_from_slice(row.as_chunks().0),
        Order::Bgra => out.extend(row.as_chunks().0.iter().map(|pixel| bgra(*pixel))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The filter written down pixel by pixel, one whole axis after the other.
    fn plain(pixels: &[Pixel], from: [usize; 2], to: [usize; 2]) -> Vec<Pixel> {
        let axis = |pixels: &[Pixel], [w, h]: [usize; 2], output: usize, vertical: bool| {
            let (input, lines) = if vertical { (h, w) } else { (w, h) };
            let mut out = vec![[0; 3]; output * lines];
            for index in 0..output {
                let scale = input as f64 / output as f64;
                let centre = (index as f64 + 0.5) * scale;
                let support = scale.max(1.0);
                let start = (centre - support + 0.5) as usize;
                let end = ((centre + support + 0.5) as usize).min(input);
                let weight =
                    |i: usize| (1.0 - ((i as f64 - centre + 0.5) * (1.0 / support)).abs()).max(0.0);
                let sum: f64 = (start..end).map(weight).sum();
                for line in 0..lines {
                    let mut value = [ONE / 2; 3];
                    for i in start..end {
                        let pixel = pixels[if vertical { i * w + line } else { line * w + i }];
                        let part = (weight(i) / sum * f64::from(ONE) + 0.5) as u32;
                        for c in 0..3 {
                            value[c] += u32::from(pixel[c]) * part;
                        }
                    }
                    let at = if vertical {
                        index * w + line
                    } else {
                        line * output + index
                    };
                    out[at] = value.map(|value| (value / ONE).min(255) as u8);
                }
            }
            out
        };
        if to[0] == from[0] {
            return axis(pixels, from, to[1], true);
        }
        if to[1] == from[1] {
            return axis(pixels, from, to[0], false);
        }
        if from[1] as i64 - to[1] as i64 > 2 * (from[0] as i64 - to[0] as i64) {
            let first = axis(pixels, from, to[1], true);
            return axis(&first, [from[0], to[1]], to[0], false);
        }
        let first = axis(pixels, from, to[0], false);
        axis(&first, [to[0], from[1]], to[1], true)
    }

    fn noise(count: usize) -> Vec<Pixel> {
        let mut state = 0x9e37_79b9_u32;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            // Many full black and white values: rounding shows there first.
            match state >> 28 {
                0..=3 => 0,
                4..=7 => 255,
                _ => (state >> 8) as u8,
            }
        };
        (0..count).map(|_| [next(), next(), next()]).collect()
    }

    fn scaled(rows: &[Vec<u8>], from: [usize; 2], to: [usize; 2], order: Order) -> Vec<Pixel> {
        let mut scaler = Scaler::new(from, to, order).unwrap();
        rows.iter().for_each(|row| scaler.push(row));
        scaler.finish().unwrap()
    }

    #[test]
    fn the_same_bytes_as_the_plain_filter_over_odd_sizes() {
        let sizes = [
            ([1, 1], [1, 1]),
            ([1, 1], [3, 2]),
            ([2, 2], [1, 1]),
            ([4, 1], [2, 1]),
            ([2, 1], [4, 1]),
            ([1, 9], [1, 4]),
            ([7, 5], [7, 5]),
            ([33, 21], [33, 8]),
            ([33, 21], [10, 21]),
            ([97, 61], [64, 40]),
            ([97, 61], [13, 59]),
            // Large vertical reductions take the other order.
            ([61, 97], [59, 11]),
            ([61, 97], [59, 91]),
            ([40, 200], [41, 7]),
            ([19, 23], [47, 53]),
            ([19, 53], [47, 23]),
            ([255, 143], [128, 72]),
            ([211, 3], [1, 1]),
            ([3, 211], [1, 1]),
            ([129, 73], [128, 72]),
        ];
        for (from, to) in sizes {
            let pixels = noise(from[0] * from[1]);
            let expected = plain(&pixels, from, to);
            let rgb: Vec<_> = pixels
                .chunks(from[0])
                .map(|row| row.as_flattened().to_vec())
                .collect();
            assert_eq!(
                scaled(&rgb, from, to, Order::Rgb),
                expected,
                "{from:?} {to:?}"
            );
            // The alpha byte must have no influence.
            let row = |row: &[Pixel]| -> Vec<u8> {
                let pixel = |(i, [r, g, b]): (usize, &Pixel)| [*b, *g, *r, i as u8];
                row.iter().enumerate().flat_map(pixel).collect()
            };
            let bgra: Vec<_> = pixels.chunks(from[0]).map(row).collect();
            assert_eq!(
                scaled(&bgra, from, to, Order::Bgra),
                expected,
                "{from:?} {to:?}"
            );
        }
    }

    #[test]
    fn the_same_bytes_as_the_plain_filter_over_sizes_by_chance() {
        let mut state = 0x2545_f491_u32;
        let mut side = |limit: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            ((state >> 8) % limit + 1) as usize
        };
        // One row or column as long as the largest texture of a graphics card.
        let mut sizes = vec![
            ([16_384, 1], [1_280, 1]),
            ([1, 16_384], [1, 1_279]),
            ([16_384, 2], [1, 1]),
            ([2, 16_384], [1, 1]),
            ([1, 1], [2_000, 1]),
            ([16_383, 1], [16_384, 2]),
        ];
        sizes.extend((0..600).map(|_| ([side(70), side(70)], [side(70), side(70)])));
        for (from, to) in sizes {
            let pixels = noise(from[0] * from[1]);
            let expected = plain(&pixels, from, to);
            let rows: Vec<_> = pixels
                .chunks(from[0])
                .map(|row| row.as_flattened().to_vec())
                .collect();
            assert!(
                scaled(&rows, from, to, Order::Rgb) == expected,
                "{from:?} {to:?}"
            );
            let rows: Vec<_> = pixels
                .chunks(from[0])
                .map(|row| {
                    row.iter()
                        .flat_map(|[r, g, b]| [*b, *g, *r, r ^ g])
                        .collect()
                })
                .collect();
            assert!(
                scaled(&rows, from, to, Order::Bgra) == expected,
                "{from:?} {to:?}"
            );
        }
    }

    #[test]
    fn only_a_few_rows_of_a_large_picture_are_kept() {
        // Three times smaller: six rows and the two at the ends.
        for (from, to) in [([3840, 2160], [1280, 720]), ([1000, 3000], [900, 1000])] {
            let scaler = Scaler::new(from, to, Order::Bgra).unwrap();
            let rows = scaler.ring.len() / scaler.line.len();
            assert!((6..=8).contains(&rows), "{rows}");
            assert!(scaler.line.len() <= 4 * from[0]);
        }
    }

    #[test]
    fn a_missing_a_short_or_another_row_too_many_gives_no_picture() {
        let row = &[7; 5 * 4][..];
        let finish = |rows: &[&[u8]], to| {
            let mut scaler = Scaler::new([5, 3], to, Order::Bgra).unwrap();
            rows.iter().for_each(|row| scaler.push(row));
            scaler.finish()
        };
        for to in [[5, 3], [4, 3], [5, 2], [2, 1], [9, 8]] {
            assert_eq!(finish(&[row; 3], to).unwrap(), vec![[7; 3]; to[0] * to[1]]);
            assert!(finish(&[row; 2], to).is_none());
            assert!(finish(&[row; 4], to).is_none());
            assert!(finish(&[row, &row[4..], row], to).is_none());
            assert!(finish(&[row, &row[4..], row, row], to).is_none());
        }
        assert!(Scaler::new([0, 3], [1, 1], Order::Rgb).is_none());
        assert!(Scaler::new([3, 3], [1, 0], Order::Rgb).is_none());
        assert!(Scaler::new([3, 3], [usize::MAX, 2], Order::Rgb).is_none());
    }
}
