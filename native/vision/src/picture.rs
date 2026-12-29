//! Loops over the bytes of a picture that another program reads: in the order
//! of colours it takes, and smaller with weights that the caller chose.

/// The bytes of a pixel in a row that comes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
    Bgra,
}

/// Adds a row as blue, green and red. Alpha is left out.
#[inline(never)]
pub fn bgr(row: &[u8], kind: Kind, out: &mut Vec<u8>) {
    match kind {
        Kind::Gray => put(row, out, |[gray]| [gray; 3]),
        Kind::GrayAlpha => put(row, out, |[gray, _]| [gray; 3]),
        Kind::Rgb => put(row, out, |[red, green, blue]| [blue, green, red]),
        Kind::Rgba => put(row, out, |[red, green, blue, _]| [blue, green, red]),
        Kind::Bgra => put(row, out, |[blue, green, red, _]| [blue, green, red]),
    }
}

/// The same on white paper.
#[inline(never)]
pub fn bgr_on_white(row: &[u8], kind: Kind, out: &mut Vec<u8>) {
    match kind {
        Kind::Gray | Kind::Rgb => bgr(row, kind, out),
        Kind::GrayAlpha => put(row, out, |[gray, alpha]| on_white([gray; 3], alpha)),
        Kind::Rgba => put(row, out, |[red, green, blue, alpha]| {
            on_white([blue, green, red], alpha)
        }),
        Kind::Bgra => put(row, out, |[blue, green, red, alpha]| {
            on_white([blue, green, red], alpha)
        }),
    }
}

/// Adds red, green and blue as opaque BGRA.
#[inline(never)]
pub fn opaque(rgb: &[u8], out: &mut Vec<u8>) {
    put(rgb, out, |[red, green, blue]| [blue, green, red, 255]);
}

fn put<const N: usize, const M: usize>(
    row: &[u8],
    out: &mut Vec<u8>,
    pixel: impl Fn([u8; N]) -> [u8; M],
) {
    let row = row.as_chunks::<N>().0;
    let start = out.len();
    out.resize(start + row.len() * M, 0);
    for (out, from) in out[start..].as_chunks_mut::<M>().0.iter_mut().zip(row) {
        *out = pixel(*from);
    }
}

fn on_white(color: [u8; 3], alpha: u8) -> [u8; 3] {
    // Rounded as Pillow's paste rounds it.
    color.map(|value| {
        let sum = u32::from(value) * u32::from(alpha) + 255 * u32::from(255 - alpha);
        ((sum + 127) / 255) as u8
    })
}

/// For every pixel of a row, or every row, of the result: which ones of the
/// input it is made of, and the weight of each. All weights lie in one list.
#[derive(Default)]
pub struct Shares {
    /// The first one and how many.
    spans: Vec<(usize, usize)>,
    weights: Vec<f32>,
}

impl Shares {
    /// The next one is a sum over the input from `first` on.
    pub fn add(&mut self, first: usize, weights: impl Iterator<Item = f32>) {
        let start = self.weights.len();
        self.weights.extend(weights);
        self.spans.push((first, self.weights.len() - start));
    }

    fn iter(&self) -> impl Iterator<Item = (usize, &[f32])> {
        let mut rest = &self.weights[..];
        self.spans.iter().map(move |&(first, count)| {
            let (weights, after) = rest.split_at(count);
            rest = after;
            (first, weights)
        })
    }

    /// How much of the input it needs.
    fn end(&self) -> usize {
        let ends = self.spans.iter().map(|(first, count)| first + count);
        ends.max().unwrap_or(0)
    }
}

// `as` keeps a sum below 0 or above 255 at the edge of a letter in range.
fn byte(sum: f32) -> u8 {
    (sum + 0.5) as u8
}

#[inline(never)]
fn across(row: &[u8], shares: &Shares, out: &mut [u8]) {
    let row = row.as_chunks::<3>().0;
    for ((first, weights), out) in shares.iter().zip(out.as_chunks_mut::<3>().0) {
        let mut sum = [0.0; 3];
        for (pixel, weight) in row[first..].iter().zip(weights) {
            for (sum, value) in sum.iter_mut().zip(pixel) {
                *sum += weight * f32::from(*value);
            }
        }
        *out = sum.map(byte);
    }
}

#[inline(never)]
fn add(sums: &mut [f32], row: &[u8], weight: f32) {
    for (sum, value) in sums.iter_mut().zip(row) {
        *sum += weight * f32::from(*value);
    }
}

/// Tight rows of three bytes, `width` pixels each, summed along each row and
/// then down the columns. Panics if the shares need more than there is.
pub fn blend(data: &[u8], width: usize, columns: &Shares, rows: &Shares) -> Vec<u8> {
    let (from, to) = (width * 3, columns.spans.len() * 3);
    assert!(columns.end() <= width && rows.end() * from <= data.len());
    let mut narrow = vec![0; to * rows.end()];
    for (row, out) in data.chunks_exact(from).zip(narrow.chunks_exact_mut(to)) {
        across(row, columns, out);
    }
    let mut out = Vec::with_capacity(to * rows.spans.len());
    let mut sums = vec![0.0; to];
    for (first, weights) in rows.iter() {
        sums.fill(0.0);
        for (row, weight) in narrow[first * to..].chunks_exact(to).zip(weights) {
            add(&mut sums, row, *weight);
        }
        out.extend(sums.iter().map(|sum| byte(*sum)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_row_becomes_blue_green_and_red() {
        // The row, then its colours, then the same on white paper.
        let cases = [
            (
                Kind::Gray,
                vec![7, 9],
                [7, 7, 7, 9, 9, 9],
                [7, 7, 7, 9, 9, 9],
            ),
            (
                Kind::GrayAlpha,
                vec![7, 255, 9, 0],
                [7, 7, 7, 9, 9, 9],
                [7, 7, 7, 255, 255, 255],
            ),
            (
                Kind::Rgb,
                vec![1, 2, 3, 4, 5, 6],
                [3, 2, 1, 6, 5, 4],
                [3, 2, 1, 6, 5, 4],
            ),
            (
                Kind::Rgba,
                vec![1, 2, 3, 255, 0, 100, 200, 51],
                [3, 2, 1, 200, 100, 0],
                [3, 2, 1, 244, 224, 204],
            ),
            (
                Kind::Bgra,
                vec![1, 2, 3, 255, 0, 100, 200, 51],
                [1, 2, 3, 0, 100, 200],
                [1, 2, 3, 204, 224, 244],
            ),
        ];
        for (kind, row, plain, white) in cases {
            let mut out = vec![42];
            bgr(&row, kind, &mut out);
            assert_eq!((out[0], &out[1..]), (42, &plain[..]), "{kind:?}");
            out.clear();
            bgr_on_white(&row, kind, &mut out);
            assert_eq!(out, white, "{kind:?}");
        }
        let mut out = Vec::new();
        opaque(&[1, 2, 3, 4, 5, 6], &mut out);
        assert_eq!(out, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    fn shares(list: &[(usize, &[f32])]) -> Shares {
        let mut shares = Shares::default();
        for (first, weights) in list {
            shares.add(*first, weights.iter().copied());
        }
        shares
    }

    #[test]
    fn a_blend_has_the_bytes_of_one_sum_after_the_other() {
        let (width, height) = (11, 90);
        let data: Vec<u8> = (0..width * height * 3)
            .map(|n| (n * n % 253) as u8)
            .collect();
        // Weights below zero and sums beyond both ends, as at a sharp edge.
        let columns = shares(&[(0, &[0.7, 0.2, 0.1]), (3, &[-0.4, 1.5]), (9, &[1.3, -0.2])]);
        let rows = shares(&[
            (0, &[1.0]),
            (5, &[0.3, 0.3, 0.41]),
            (88, &[1.6, -0.6]),
            (2, &[-1.0]),
        ]);
        let mut narrow = Vec::new();
        for y in 0..height {
            for (first, weights) in columns.iter() {
                for c in 0..3 {
                    let mut sum = 0.0;
                    for (i, weight) in weights.iter().enumerate() {
                        sum += weight * f32::from(data[(y * width + first + i) * 3 + c]);
                    }
                    narrow.push((sum + 0.5) as u8);
                }
            }
        }
        let mut plain = Vec::new();
        for (first, weights) in rows.iter() {
            for x in 0..9 {
                let mut sum = 0.0;
                for (i, weight) in weights.iter().enumerate() {
                    sum += weight * f32::from(narrow[(first + i) * 9 + x]);
                }
                plain.push((sum + 0.5) as u8);
            }
        }
        assert_eq!(blend(&data, width, &columns, &rows), plain);
    }
}
