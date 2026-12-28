//! One image resampler for everything that makes a picture smaller: the
//! locator's input and the driver's window pictures. Pixels are only ever
//! multiplied by integers, so the same pixels always give the same result.
//! Clicks rely on that.
const ONE: u32 = 1 << 22;
pub(crate) type Pixel = [u8; 3];

// Pillow's 8-bit BILINEAR filter widens when reducing, renormalizes at
// the border and rounds after *each* axis using 22 fractional bits.
struct Kernel {
    start: usize,
    weights: Vec<u32>,
}

impl Kernel {
    fn new(input: usize, output: usize, index: usize) -> Self {
        let scale = input as f64 / output as f64;
        let centre = (index as f64 + 0.5) * scale;
        let support = scale.max(1.0);
        let start = (centre - support + 0.5) as usize;
        let end = ((centre + support + 0.5) as usize).min(input);
        let inverse = 1.0 / support;
        let weight = |i: usize| (1.0 - ((i as f64 - centre + 0.5) * inverse).abs()).max(0.0);
        let sum: f64 = (start..end).map(weight).sum();
        let weights = (start..end)
            .map(|i| (weight(i) / sum * f64::from(ONE) + 0.5) as u32)
            .collect();
        Self { start, weights }
    }

    fn sample(&self, source: &[Pixel], step: usize) -> Pixel {
        let mut sum = [ONE / 2; 3];
        for (i, &weight) in self.weights.iter().enumerate() {
            let pixel = source[(self.start + i) * step];
            for c in 0..3 {
                sum[c] += u32::from(pixel[c]) * weight;
            }
        }
        sum.map(|value| (value / ONE).min(255) as u8)
    }
}

/// A rectangle of an image. `stride` is the length of a whole row in pixels.
#[derive(Clone, Copy)]
pub(crate) struct View<'a> {
    pub(crate) pixels: &'a [Pixel],
    pub(crate) stride: usize,
    pub(crate) w: usize,
    pub(crate) h: usize,
}

impl View<'_> {
    fn axis(self, output: usize, vertical: bool) -> Option<Vec<Pixel>> {
        let (input, w, h) = if vertical {
            (self.h, self.w, output)
        } else {
            (self.w, output, self.h)
        };
        let kernels: Vec<_> = (0..output).map(|i| Kernel::new(input, output, i)).collect();
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(w.checked_mul(h)?).ok()?;
        if vertical {
            for kernel in &kernels {
                for x in 0..w {
                    pixels.push(kernel.sample(&self.pixels[x..], self.stride));
                }
            }
        } else {
            for y in 0..h {
                let row = &self.pixels[y * self.stride..];
                pixels.extend(kernels.iter().map(|kernel| kernel.sample(row, 1)));
            }
        }
        Some(pixels)
    }

    /// `None` when there is no memory for the result.
    pub(crate) fn resize(self, w: usize, h: usize) -> Option<Vec<Pixel>> {
        if w == self.w {
            return self.axis(h, true);
        }
        if h == self.h {
            return self.axis(w, false);
        }
        // Pillow 13 changes pass order for a large vertical reduction.
        let vertical = self.h as i64 - h as i64 > 2 * (self.w as i64 - w as i64);
        let first = self.axis(if vertical { h } else { w }, vertical)?;
        let stride = if vertical { self.w } else { w };
        let middle = View {
            pixels: &first,
            stride,
            w: stride,
            h: if vertical { h } else { self.h },
        };
        middle.axis(if vertical { w } else { h }, !vertical)
    }
}
