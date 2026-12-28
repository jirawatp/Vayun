//! RGB crop to Qwen2-VL's single-image pixel_values and image_grid_thw.
//! The caller supplies the same approved frame for both locator passes.

use vayun_vision::locator::{fit_size, SIDE, TOKEN_PX};

const PATCH: usize = 14;
const MERGE: usize = 2;
const TEMPORAL: usize = 2;
const MEAN: [f32; 3] = [0.48145466, 0.4578275, 0.40821073];
const STD: [f32; 3] = [0.26862954, 0.261_302_6, 0.2757771];
const ONE: u32 = 1 << 22;
type Pixel = [u8; 3];

pub(super) struct ImageInput {
    /// Each raw patch is contiguous in [channel, time, height, width] order.
    pub(super) pixels: Vec<f32>,
    pub(super) grid_thw: [usize; 3],
}

impl ImageInput {
    pub(super) fn rows(&self) -> usize {
        self.grid_thw[1] / MERGE
    }

    pub(super) fn columns(&self) -> usize {
        self.grid_thw[2] / MERGE
    }
}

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

#[derive(Clone, Copy)]
struct View<'a> {
    pixels: &'a [Pixel],
    stride: usize,
    w: usize,
    h: usize,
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

    fn resize(self, w: usize, h: usize) -> Option<Vec<Pixel>> {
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

    fn pack(self) -> Option<ImageInput> {
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(self.w * self.h * 3 * TEMPORAL).ok()?;
        let (grid_h, grid_w) = (self.h / PATCH, self.w / PATCH);
        // The four siblings of one merged token must be adjacent before
        // moving to the next token. Repeat the single frame per channel.
        for row in (0..grid_h).step_by(MERGE) {
            for column in (0..grid_w).step_by(MERGE) {
                for dy in 0..MERGE {
                    for dx in 0..MERGE {
                        let x = (column + dx) * PATCH;
                        let y = (row + dy) * PATCH;
                        for c in 0..3 {
                            let start = pixels.len();
                            for j in y..y + PATCH {
                                let index = j * self.stride + x;
                                for pixel in &self.pixels[index..index + PATCH] {
                                    pixels.push((f32::from(pixel[c]) / 255.0 - MEAN[c]) / STD[c]);
                                }
                            }
                            pixels.extend_from_within(start..);
                        }
                    }
                }
            }
        }
        Some(ImageInput {
            pixels,
            grid_thw: [1, grid_h, grid_w],
        })
    }
}

/// Packed RGB8 with absolute, exclusive crop bounds in source pixels.
pub(super) fn prepare(rgb: &[u8], width: u32, height: u32, crop: [u32; 4]) -> Option<ImageInput> {
    let [left, top, right, bottom] = crop;
    if width > 32768 || height > 32768 || left >= right || top >= bottom || right > width || bottom > height {
        return None;
    }
    let count = width as usize * height as usize;
    if count > 16 * 1024 * 1024 || rgb.len() != count * 3 {
        return None;
    }
    let (w, h) = fit_size(right - left, bottom - top, SIDE, TOKEN_PX)?;
    // Smaller grids can trigger a second, backend-specific smart resize
    // below the processor's four-token minimum. Do not guess their pixels.
    if w * h < 4 * TOKEN_PX * TOKEN_PX {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let offset = top as usize * width as usize + left as usize;
    let original = View {
        pixels: &rgb.as_chunks::<3>().0[offset..],
        stride: width as usize,
        w: (right - left) as usize,
        h: (bottom - top) as usize,
    };
    if (w, h) == (original.w, original.h) {
        return original.pack();
    }
    let pixels = original.resize(w, h)?;
    View {
        pixels: &pixels,
        stride: w,
        w,
        h,
    }
    .pack()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilinear_rounds_at_each_axis_and_renormalizes_edge_weights() {
        let line = [[0; 3], [64; 3], [128; 3], [255; 3]];
        let view = View {
            pixels: &line,
            stride: 4,
            w: 4,
            h: 1,
        };
        assert_eq!(view.resize(2, 1).unwrap(), [[46; 3], [173; 3]]);
        let line = [[0; 3], [255; 3]];
        let view = View {
            pixels: &line,
            stride: 2,
            w: 2,
            h: 1,
        };
        assert_eq!(view.resize(4, 1).unwrap(), [[0; 3], [64; 3], [191; 3], [255; 3]]);
        let square = [[0; 3], [0; 3], [0; 3], [1; 3]];
        let view = View {
            pixels: &square,
            stride: 2,
            w: 2,
            h: 2,
        };
        assert_eq!(view.resize(1, 1).unwrap(), [[1; 3]]);
    }

    #[test]
    fn crop_preserves_merge_order_rgb_planes_and_both_temporal_samples() {
        let mut frame = vec![[255; 3]; 60 * 59];
        for y in 0..56 {
            for x in 0..56 {
                let index = (y / 14 * 4 + x / 14) as u8;
                frame[(y + 2) * 60 + x + 1] = [index, 100 + index, 200 + index];
            }
        }
        let input = prepare(frame.as_flattened(), 60, 59, [1, 2, 57, 58]).unwrap();
        assert_eq!(input.grid_thw, [1, 4, 4]);
        assert_eq!((input.rows(), input.columns()), (2, 2));
        let order = [0, 1, 4, 5, 2, 3, 6, 7, 8, 9, 12, 13, 10, 11, 14, 15];
        assert_eq!(input.pixels.len(), 16 * 3 * 2 * 14 * 14);
        let mut values = input.pixels.as_chunks::<{ 2 * 14 * 14 }>().0.iter();
        for block in order {
            for c in 0..3 {
                let both = values.next().unwrap();
                let expected = ((block + 100 * c) as f32 / 255.0 - MEAN[c]) / STD[c];
                assert!(both.iter().all(|&x| (x - expected).abs() < 1e-6));
            }
        }
        assert!(values.next().is_none());
    }

    #[test]
    fn original_row_stride_survives_vertical_and_horizontal_resizes() {
        for (w, h) in [(103, 53), (53, 103), (56, 111), (111, 56)] {
            let mut frame = vec![[255_u8; 3]; (w + 2) * (h + 2)];
            for y in 1..=h {
                let first = y * (w + 2) + 1;
                frame[first..first + w].fill([0, 127, 255]);
            }
            let (width, height) = (w as u32 + 2, h as u32 + 2);
            let input = prepare(frame.as_flattened(), width, height, [1, 1, width - 1, height - 1]).unwrap();
            assert_eq!(input.grid_thw, if w > h { [1, 4, 8] } else { [1, 8, 4] });
            for patch in input.pixels.as_chunks::<{ 3 * 2 * 14 * 14 }>().0 {
                assert!((patch[0] + 1.7922626).abs() < 1e-5);
                assert!((patch[4 * 14 * 14] - 2.145897).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn malformed_buffers_and_unusable_crops_are_rejected_before_packing() {
        let rgb = vec![0; 56 * 56 * 3];
        for crop in [[0, 1, 56, 1], [32, 5, 0, 56], [1, 1, 57, 56], [0, 0, 1, 1]] {
            assert!(prepare(&rgb, 56, 56, crop).is_none());
        }
        assert!(prepare(&rgb[1..], 56, 56, [0, 0, 56, 56]).is_none());
        assert!(prepare(&rgb, u32::MAX, u32::MAX, [0, 0, 56, 56]).is_none());
    }
}
