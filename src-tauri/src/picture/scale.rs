//! Smaller pictures with the filters that Pillow uses, so that they do not
//! depend on the Windows version and small text stays as readable.
use super::pixels::Bgr;
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Filter {
    /// `Image.thumbnail`. From a side four times as large or more, Pillow
    /// first takes means of whole pixels to save time. That step is left out.
    Bicubic,
    /// `Image.LANCZOS`.
    Lanczos,
}

impl Filter {
    fn radius(self) -> f64 {
        match self {
            Self::Bicubic => 2.,
            Self::Lanczos => 3.,
        }
    }

    fn at(self, x: f64) -> f64 {
        let x = x.abs();
        let sinc = |x: f64| if x == 0. { 1. } else { (PI * x).sin() / (PI * x) };
        match self {
            Self::Bicubic if x < 1. => (1.5 * x - 2.5) * x * x + 1.,
            Self::Bicubic if x < 2. => ((-0.5 * x + 2.5) * x - 4.) * x + 2.,
            Self::Lanczos if x < 3. => sinc(x) * sinc(x / 3.),
            _ => 0.,
        }
    }
}

/// The first source pixel of an output pixel, and the share of each one from there.
type Share = (usize, Vec<f32>);

fn shares(from: u32, to: u32, filter: Filter) -> Vec<Share> {
    let step = f64::from(from) / f64::from(to);
    let reach = filter.radius() * step.max(1.);
    (0..to)
        .map(|out| {
            let middle = (f64::from(out) + 0.5) * step;
            let first = (middle - reach + 0.5).max(0.) as usize;
            let last = ((middle + reach + 0.5) as usize).min(from as usize);
            let part = |at: usize| filter.at((at as f64 + 0.5 - middle) / step.max(1.));
            let sum: f64 = (first..last).map(part).sum();
            (first, (first..last).map(|at| (part(at) / sum) as f32).collect())
        })
        .collect()
}

// `as` keeps a sum below 0 or above 255 at the edge of a letter in range.
fn byte(sum: f32) -> u8 {
    (sum + 0.5) as u8
}

/// `size` has no side of 0 and none above the picture's own.
pub(super) fn scale(picture: &Bgr, size: [u32; 2], filter: Filter) -> Bgr {
    let [from, to] = [picture.size, size].map(|[width, _]| width as usize * 3);
    let across = shares(picture.size[0], size[0], filter);
    let mut narrow = Vec::with_capacity(to * picture.size[1] as usize);
    for row in picture.data.chunks_exact(from) {
        for (first, part) in &across {
            let mut sum = [0f32; 3];
            for (pixel, share) in row.as_chunks::<3>().0[*first..].iter().zip(part) {
                for (sum, value) in sum.iter_mut().zip(pixel) {
                    *sum += share * f32::from(*value);
                }
            }
            narrow.extend(sum.map(byte));
        }
    }
    let mut data = Vec::with_capacity(to * size[1] as usize);
    let mut sums = vec![0f32; to];
    for (first, part) in shares(picture.size[1], size[1], filter) {
        sums.fill(0.);
        for (row, share) in narrow.chunks_exact(to).skip(first).zip(part) {
            for (sum, value) in sums.iter_mut().zip(row) {
                *sum += share * f32::from(*value);
            }
        }
        data.extend(sums.iter().map(|sum| byte(*sum)));
    }
    Bgr { data, size }
}
