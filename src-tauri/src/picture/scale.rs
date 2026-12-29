//! Smaller pictures with the filters that Pillow uses, so that they do not
//! depend on the Windows version and small text stays as readable.
use super::pixels::Bgr;
use std::f64::consts::PI;
use vayun_vision::picture::{blend, Shares};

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

fn shares(from: u32, to: u32, filter: Filter) -> Shares {
    let step = f64::from(from) / f64::from(to);
    let reach = filter.radius() * step.max(1.);
    let mut shares = Shares::default();
    for out in 0..to {
        let middle = (f64::from(out) + 0.5) * step;
        let first = (middle - reach + 0.5).max(0.) as usize;
        let last = ((middle + reach + 0.5) as usize).min(from as usize);
        let part = |at: usize| filter.at((at as f64 + 0.5 - middle) / step.max(1.));
        let sum: f64 = (first..last).map(part).sum();
        shares.add(first, (first..last).map(|at| (part(at) / sum) as f32));
    }
    shares
}

/// `size` has no side of 0 and none above the picture's own.
pub(super) fn scale(picture: &Bgr, size: [u32; 2], filter: Filter) -> Bgr {
    let [columns, rows] = [0, 1].map(|side| shares(picture.size[side], size[side], filter));
    let data = blend(&picture.data, picture.size[0] as usize, &columns, &rows);
    Bgr { data, size }
}
