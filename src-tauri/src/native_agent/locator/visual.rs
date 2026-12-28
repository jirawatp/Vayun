//! Qwen2-VL vision encoder for one preprocessed still image. The input is
//! already packed in merge order, with each patch in [C, T, H, W] order.
//! A block owns its temporary tensors only until the next residual update.

use super::{checkpoint::Checkpoint, math};
use std::io::{Read, Seek};
use vayun_vision::pointer::gelu;

const PATCH: usize = 14;
const CHANNELS: usize = 3;
const TEMPORAL: usize = 2;
const PATCH_VALUES: usize = CHANNELS * TEMPORAL * PATCH * PATCH;
const MAX_SIDE: usize = 448 / PATCH;
const MERGE: usize = 2;
const GROUP: usize = MERGE * MERGE;
const EPSILON: f32 = 1e-6;

#[derive(Clone, Copy)]
struct Layout {
    width: usize,
    heads: usize,
    depth: usize,
    output: usize,
}

const VISION: Layout = Layout {
    width: 1280,
    heads: 16,
    depth: 32,
    output: 1536,
};

pub(super) fn encode<R: Read + Seek>(
    store: &mut Checkpoint<R>,
    pixels: &[f32],
    grid: [usize; 3],
    stop: &dyn Fn() -> bool,
) -> Option<Vec<f32>> {
    let fetch = |name: &str, shape: &[usize]| store.tensor(name, shape);
    Encoder {
        layout: VISION,
        fetch,
        stop,
    }
    .forward(pixels, grid)
}

fn patches([time, h, w]: [usize; 3]) -> Option<usize> {
    (time == 1
        && [h, w]
            .iter()
            .all(|n| (MERGE..=MAX_SIDE).contains(n) && n.is_multiple_of(MERGE)))
    .then(|| h * w)
}

// Each spatial axis owns one quarter of a head. The shared rotate_half
// implementation applies these angles to paired channels in both halves.
fn angles(grid: [usize; 3], dim: usize) -> Option<Vec<f32>> {
    let count = patches(grid)?;
    if !(4..=VISION.width).contains(&dim) || !dim.is_multiple_of(4) {
        return None;
    }
    let axis = dim / 4;
    let inverse: Vec<_> = (0..axis)
        .map(|i| 10_000.0_f32.powf(-(i as f32) / axis as f32))
        .collect();
    let [_, h, w] = grid;
    let mut table = Vec::new();
    table.try_reserve_exact(count * (dim / 2)).ok()?;
    for top in (0..h).step_by(MERGE) {
        for left in (0..w).step_by(MERGE) {
            for y in top..top + MERGE {
                for x in left..left + MERGE {
                    for position in [y, x] {
                        table.extend(inverse.iter().map(|f| position as f32 * f));
                    }
                }
            }
        }
    }
    Some(table)
}

fn valid(values: &[f32], expected: usize, stop: &dyn Fn() -> bool) -> bool {
    values.len() == expected
        && values
            .chunks(16 * 1024)
            .all(|part| !stop() && part.iter().all(|x| x.is_finite()))
}

fn self_attention(mut packed: Vec<f32>, angles: &[f32], layout: Layout, stop: &dyn Fn() -> bool) -> Option<Vec<f32>> {
    let Layout { width, heads, .. } = layout;
    let dim = width / heads;
    let stride = width * 3;
    let count = packed.len() / stride;
    if !(1..=MAX_SIDE * MAX_SIDE).contains(&count)
        || packed.len() != count * stride
        || angles.len() != count * (dim / 2)
    {
        return None;
    }
    let (mut q, mut k, mut v) = (Vec::new(), Vec::new(), Vec::new());
    for buffer in [&mut q, &mut k, &mut v] {
        buffer.try_reserve_exact(count * width).ok()?;
    }
    // Each packed row contains Q for all heads, then K for all heads,
    // then V. Vision attention spans this entire image and is noncausal.
    for (row, position) in packed.chunks_exact_mut(stride).zip(angles.chunks_exact(dim / 2)) {
        if stop() {
            return None;
        }
        let (query, kv) = row.split_at_mut(width);
        let (key, value) = kv.split_at_mut(width);
        math::rotate(query, dim, position)?;
        math::rotate(key, dim, position)?;
        q.extend_from_slice(query);
        k.extend_from_slice(key);
        v.extend_from_slice(value);
    }
    drop(packed);
    let output = math::attention(&q, &k, &v, heads, heads, dim, false, stop)?;
    valid(&output, count * width, stop).then_some(output)
}

fn residual(state: &mut [f32], update: Vec<f32>, stop: &dyn Fn() -> bool) -> Option<()> {
    if update.len() != state.len() {
        return None;
    }
    for (chunk, delta) in state.chunks_mut(4096).zip(update.chunks(4096)) {
        if stop() {
            return None;
        }
        for (value, offset) in chunk.iter_mut().zip(delta) {
            *value += offset;
            if !value.is_finite() {
                return None;
            }
        }
    }
    Some(())
}

fn quick_gelu(x: f32) -> f32 {
    // Evaluate the sigmoid on the side of zero where exp cannot overflow.
    let t = (-1.702 * x.abs()).exp();
    if x >= 0.0 {
        x / (1.0 + t)
    } else {
        x * t / (1.0 + t)
    }
}

struct Encoder<'a, F> {
    layout: Layout,
    fetch: F,
    stop: &'a dyn Fn() -> bool,
}

impl<F: FnMut(&str, &[usize]) -> Option<Vec<f32>>> Encoder<'_, F> {
    fn tensor(&mut self, name: &str, shape: &[usize]) -> Option<Vec<f32>> {
        if (self.stop)() {
            return None;
        }
        let expected = shape.iter().try_fold(1usize, |n, &size| n.checked_mul(size))?;
        let data = (self.fetch)(name, shape)?;
        valid(&data, expected, self.stop).then_some(data)
    }

    fn embed(&mut self, pixels: &[f32], count: usize) -> Option<Vec<f32>> {
        let width = self.layout.width;
        // Kernel and stride both equal the full patch. Flattening this
        // bias-free Conv3d preserves checkpoint order without rearrangement.
        let weight = self.tensor(
            "visual.patch_embed.proj.weight",
            &[width, CHANNELS, TEMPORAL, PATCH, PATCH],
        )?;
        let output = math::linear(pixels, &weight, None, PATCH_VALUES, self.stop)?;
        valid(&output, count * width, self.stop).then_some(output)
    }

    fn dense(&mut self, name: &str, rows: &[f32], input: usize, output: usize) -> Option<Vec<f32>> {
        if rows.is_empty() || !rows.len().is_multiple_of(input) {
            return None;
        }
        let weight = self.tensor(&format!("{name}.weight"), &[output, input])?;
        let bias = self.tensor(&format!("{name}.bias"), &[output])?;
        let values = math::linear(rows, &weight, Some(&bias), input, self.stop)?;
        valid(&values, rows.len() / input * output, self.stop).then_some(values)
    }

    fn norm(&mut self, name: &str, input: &[f32]) -> Option<Vec<f32>> {
        let width = self.layout.width;
        let weight = self.tensor(&format!("{name}.weight"), &[width])?;
        let bias = self.tensor(&format!("{name}.bias"), &[width])?;
        let mut normalized = Vec::new();
        normalized.try_reserve_exact(input.len()).ok()?;
        for row in input.chunks_exact(width) {
            if (self.stop)() {
                return None;
            }
            let mean = row.iter().sum::<f32>() / width as f32;
            let variance = row.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / width as f32;
            if !variance.is_finite() {
                return None;
            }
            let scale = (variance + EPSILON).sqrt().recip();
            for ((value, gain), offset) in row.iter().zip(&weight).zip(&bias) {
                let x = (value - mean) * scale * gain + offset;
                if !x.is_finite() {
                    return None;
                }
                normalized.push(x);
            }
        }
        (normalized.len() == input.len()).then_some(normalized)
    }

    fn activate(&self, values: &mut [f32], activation: fn(f32) -> f32) -> Option<()> {
        for chunk in values.chunks_mut(4096) {
            if (self.stop)() {
                return None;
            }
            for x in chunk {
                *x = activation(*x);
            }
        }
        Some(())
    }

    fn block(&mut self, index: usize, state: &mut [f32], angles: &[f32]) -> Option<()> {
        let prefix = format!("visual.blocks.{index}");
        let d = self.layout.width;
        let qkv = {
            let input = self.norm(&format!("{prefix}.norm1"), state)?;
            self.dense(&format!("{prefix}.attn.qkv"), &input, d, 3 * d)?
        };
        let update = {
            let attended = self_attention(qkv, angles, self.layout, self.stop)?;
            self.dense(&format!("{prefix}.attn.proj"), &attended, d, d)?
        };
        residual(state, update, self.stop)?;
        let mut hidden = {
            let input = self.norm(&format!("{prefix}.norm2"), state)?;
            self.dense(&format!("{prefix}.mlp.fc1"), &input, d, 4 * d)?
        };
        self.activate(&mut hidden, quick_gelu)?;
        let update = self.dense(&format!("{prefix}.mlp.fc2"), &hidden, 4 * d, d)?;
        residual(state, update, self.stop)
    }

    fn forward(&mut self, pixels: &[f32], grid: [usize; 3]) -> Option<Vec<f32>> {
        let count = patches(grid)?;
        let Layout {
            width,
            heads,
            depth,
            output,
        } = self.layout;
        if !(1..=VISION.width).contains(&width)
            || !(1..=VISION.heads).contains(&heads)
            || !(1..=VISION.depth).contains(&depth)
            || !(1..=VISION.output).contains(&output)
            || !width.is_multiple_of(heads)
            || !valid(pixels, count * PATCH_VALUES, self.stop)
        {
            return None;
        }
        let positions = angles(grid, width / heads)?;
        let mut state = self.embed(pixels, count)?;
        for index in 0..depth {
            self.block(index, &mut state, &positions)?;
        }
        // Normalize each patch separately *before* concatenating each
        // adjacent group of four into one language-model image token.
        let normalized = self.norm("visual.merger.ln_q", &state)?;
        drop(state);
        let merged = width * GROUP;
        let mut middle = self.dense("visual.merger.mlp.0", &normalized, merged, merged)?;
        drop(normalized);
        self.activate(&mut middle, gelu)?;
        self.dense("visual.merger.mlp.2", &middle, merged, output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const TINY: Layout = Layout {
        width: 4,
        heads: 1,
        depth: 1,
        output: 2,
    };

    #[test]
    fn rotary_angles_follow_two_by_two_groups_in_a_rectangular_grid() {
        let table = angles([1, 4, 6], 8).unwrap();
        assert_eq!(table.len(), 24 * 4);
        for (row, y, x) in [
            (0, 0.0, 0.0),
            (1, 0.0, 1.0),
            (2, 1.0, 0.0),
            (3, 1.0, 1.0),
            (4, 0.0, 2.0),
            (12, 2.0, 0.0),
            (23, 3.0, 5.0),
        ] {
            for (actual, expected) in table[row * 4..][..4].iter().zip([y, y * 0.01, x, x * 0.01]) {
                assert!((actual - expected).abs() < 1e-6);
            }
        }
        let production = angles([1, 32, 32], 80).unwrap();
        assert_eq!(production.len(), 1024 * 40);
        assert!((production[40 + 20 + 5] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn queries_and_keys_rotate_together_and_the_first_patch_can_see_the_last() {
        let mut qkv = vec![0.0; 4 * 12];
        for (i, row) in qkv.as_chunks_mut::<12>().0.iter_mut().enumerate() {
            row[0] = 1.0;
            row[4] = 1.0;
            row[8] = (i / 2) as f32;
        }
        let positions = angles([1, 2, 2], 4).unwrap();
        let result = self_attention(qkv, &positions, TINY, &|| false).unwrap();
        // Each query sees two keys at its own y and two at distance 1.
        let other = 1.0 / (1.0 + ((1.0 - 1.0_f32.cos()) / 2.0).exp());
        for (row, expected) in result
            .as_chunks::<4>()
            .0
            .iter()
            .zip([other, other, 1.0 - other, 1.0 - other])
        {
            assert!((row[0] - expected).abs() < 1e-6);
            assert_eq!(row[1..], [0.0; 3]);
        }
    }

    // The tiny network has one block and no learned parameter outside this
    // function. Q and K are zero, so each V contributes its exact mean.
    fn fixture(name: &str, shape: &[usize]) -> Option<Vec<f32>> {
        let mut data = vec![0.0; shape.iter().product()];
        match name {
            "visual.patch_embed.proj.weight" => {
                assert_eq!(shape, [4, 3, 2, 14, 14]);
                for row in 0..4 {
                    data[row * PATCH_VALUES + row] = 1.0;
                }
            }
            "visual.blocks.0.norm1.weight" | "visual.blocks.0.norm2.weight" | "visual.merger.ln_q.weight" => {
                assert_eq!(shape, [4]);
                data.fill(1.0);
            }
            "visual.blocks.0.attn.qkv.weight" => {
                assert_eq!(shape, [12, 4]);
                data[8 * 4] = 1.0;
            }
            "visual.blocks.0.attn.proj.weight" => {
                assert_eq!(shape, [4, 4]);
                data[0] = 1.0;
                data[4] = -1.0;
            }
            "visual.blocks.0.mlp.fc1.weight" => {
                assert_eq!(shape, [16, 4]);
                data[0] = 1.0;
                data[4] = -1.0;
            }
            "visual.blocks.0.mlp.fc2.weight" => {
                assert_eq!(shape, [4, 16]);
                data[0] = 1.0;
                data[1] = -1.0;
                data[16] = -1.0;
                data[17] = 1.0;
            }
            "visual.merger.mlp.0.weight" => {
                assert_eq!(shape, [16, 16]);
                for i in 0..4 {
                    data[2 * i * 16 + i * 4] = 1.0;
                    data[(2 * i + 1) * 16 + i * 4] = -1.0;
                }
            }
            "visual.merger.mlp.2.weight" => {
                assert_eq!(shape, [2, 16]);
                for i in 0..4 {
                    let offset = i / 2 * 16 + 2 * i;
                    data[offset] = (i + 1) as f32;
                    data[offset + 1] = -data[offset];
                }
            }
            "visual.merger.mlp.2.bias" => data.copy_from_slice(&[0.25, -0.5]),
            "visual.blocks.0.norm1.bias"
            | "visual.blocks.0.norm2.bias"
            | "visual.merger.ln_q.bias"
            | "visual.blocks.0.attn.qkv.bias"
            | "visual.blocks.0.attn.proj.bias"
            | "visual.blocks.0.mlp.fc1.bias"
            | "visual.blocks.0.mlp.fc2.bias"
            | "visual.merger.mlp.0.bias" => {}
            _ => return None,
        }
        Some(data)
    }

    #[test]
    fn a_tiny_block_projects_each_patch_before_the_merger_concatenates_it() {
        let mut pixels = vec![0.0; 4 * PATCH_VALUES];
        let inputs = [1.0_f32, 2.0, -1.0, 3.0];
        for (patch, x) in pixels.as_chunks_mut::<PATCH_VALUES>().0.iter_mut().zip(inputs) {
            patch[..4].copy_from_slice(&[x, -x, 1.0, -1.0]);
        }
        let mut encoder = Encoder {
            layout: TINY,
            fetch: fixture,
            stop: &|| false,
        };
        let output = encoder.forward(&pixels, [1, 2, 2]).unwrap();
        // For a row [x,-x,1,-1] the normalized first coordinate is f(x).
        // Both activation functions satisfy g(x)-g(-x) = x, so the block
        // has the following independent scalar solution.
        let f = |x: f32| x / (0.5 * (x * x + 1.0) + 1e-6).sqrt();
        let shift = inputs.map(f).iter().sum::<f32>() / 4.0;
        let [a, b, c, d] = inputs.map(|x| f(x + shift + f(x + shift)));
        assert_eq!(output.len(), 2);
        assert!((output[0] - (a + 2.0 * b + 0.25)).abs() < 1e-5);
        assert!((output[1] - (3.0 * c + 4.0 * d - 0.5)).abs() < 1e-5);
        assert!((quick_gelu(1.0) - 0.845_795_8).abs() < 1e-6);
        assert!((quick_gelu(-1.0) + 0.154_204_2).abs() < 1e-6);
        assert!(quick_gelu(-f32::MAX).is_finite());
    }

    #[test]
    fn invalid_frames_and_cancellation_do_not_read_a_tensor() {
        let mut pixels = vec![0.0; 4 * PATCH_VALUES];
        let mut encoder = Encoder {
            layout: VISION,
            fetch: |_: &str, _: &[usize]| -> Option<Vec<f32>> { panic!("unexpected checkpoint access") },
            stop: &|| false,
        };
        for grid in [
            [0, 2, 2],
            [2, 2, 2],
            [1, 0, 2],
            [1, 2, 3],
            [1, 34, 2],
            [1, usize::MAX, usize::MAX],
        ] {
            assert!(encoder.forward(&pixels, grid).is_none());
        }
        assert!(encoder.forward(&pixels[1..], [1, 2, 2]).is_none());
        pixels[0] = f32::NAN;
        assert!(encoder.forward(&pixels, [1, 2, 2]).is_none());
        pixels[0] = 0.0;
        encoder.stop = &|| true;
        assert!(encoder.forward(&pixels, [1, 2, 2]).is_none());
    }

    #[test]
    fn a_short_nonfinite_or_cancelled_block_never_returns_a_partial_embedding() {
        let pixels = vec![0.0; 4 * PATCH_VALUES];
        for scenario in ["missing", "short", "nonfinite", "cancel"] {
            let cancelled = Cell::new(false);
            let stop = || cancelled.get();
            let fetch = |name: &str, shape: &[usize]| {
                assert!(!cancelled.get());
                let mut data = fixture(name, shape)?;
                if name == "visual.blocks.0.attn.qkv.weight" {
                    match scenario {
                        "missing" => return None,
                        "short" => data.truncate(1),
                        "nonfinite" => data[0] = f32::INFINITY,
                        _ => cancelled.set(true),
                    }
                }
                Some(data)
            };
            let mut encoder = Encoder {
                layout: TINY,
                fetch,
                stop: &stop,
            };
            assert!(encoder.forward(&pixels, [1, 2, 2]).is_none());
        }
    }
}
