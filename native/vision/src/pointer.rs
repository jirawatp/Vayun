// Parts of this file are adapted from GUI-Actor (https://github.com/microsoft/GUI-Actor),
// used under its licence, reproduced here verbatim from its LICENSE file:
//
// MIT License
//
// Copyright (c) 2025 Microsoft
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! The GUI-Actor multi-patch pointer head in evaluation mode. The caller owns
//! the checkpoint, the merged image embeddings and the pointer hidden state.
//! No tokenizer, model loading, vocabulary projection or desktop access here.

const HEADS: usize = 8;
const MAX_WIDTH: usize = 2048;
const MAX_HIDDEN: usize = 4096;
// The 448 px input has at most 16 x 16 merged 28 px image patches.
const MAX_PATCHES: usize = 256;

/// A PyTorch linear layer, with row-major weights [output, input].
#[derive(Clone, Copy)]
pub struct Linear<'a> {
    pub weight: &'a [f32],
    pub bias: &'a [f32],
}

/// Borrowed f32 tensors under multi_patch_pointer_head in the checkpoint.
#[derive(Clone, Copy)]
pub struct PointerHead<'a> {
    /// Packed self_attention.in_proj rows, Q then K then V.
    pub attention_in: Linear<'a>,
    pub attention_out: Linear<'a>,
    pub norm_weight: &'a [f32],
    pub norm_bias: &'a [f32],
    /// projection_enc layers 0 and 2, with GELU between them.
    pub encoder: [Linear<'a>; 2],
    /// projection_dec layers 0 and 2.
    pub decoder: [Linear<'a>; 2],
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|x| x.is_finite())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

impl Linear<'_> {
    fn valid(self, input: usize, output: usize) -> bool {
        self.bias.len() == output
            && input.checked_mul(output) == Some(self.weight.len())
            && finite(self.bias)
            && finite(self.weight)
    }

    // Shapes have been checked once, before the first patch is processed.
    fn apply(self, input: &[f32], output: &mut [f32]) -> Option<()> {
        for ((row, bias), value) in self
            .weight
            .chunks_exact(input.len())
            .zip(self.bias)
            .zip(output)
        {
            *value = dot(row, input) + bias;
            if !value.is_finite() {
                return None;
            }
        }
        Some(())
    }
}

fn hidden(layers: &[Linear<'_>; 2], width: usize) -> Option<usize> {
    let n = layers[0].bias.len();
    ((1..=MAX_HIDDEN).contains(&n) && layers[0].valid(width, n) && layers[1].valid(n, width))
        .then_some(n)
}

// GELU(x) = x * Phi(x). Use the convergent normal integral series in
// double precision to avoid the tanh approximation. Beyond eight standard
// deviations the omitted tail changes the result by less than 1e-14.
pub fn gelu(x: f32) -> f32 {
    if x.abs() >= 8.0 {
        return x.max(0.0);
    }
    let x = f64::from(x);
    let (mut term, mut sum) = (x, x);
    for k in 1..=128 {
        term *= x * x / f64::from(2 * k + 1);
        let next = sum + term;
        if next == sum {
            break;
        }
        sum = next;
    }
    let density = (-0.5 * x * x).exp() / std::f64::consts::TAU.sqrt();
    (x * (0.5 + density * sum).clamp(0.0, 1.0)) as f32
}

fn project(
    layers: &[Linear<'_>; 2],
    input: &[f32],
    scratch: &mut [f32],
    output: &mut [f32],
) -> Option<()> {
    let middle = &mut scratch[..layers[0].bias.len()];
    layers[0].apply(input, middle)?;
    for value in &mut *middle {
        *value = gelu(*value);
    }
    layers[1].apply(middle, output)
}

// One query row at a time. Only this head's patch scores are materialized.
fn attend(qkv: &[f32], query: &[f32], scores: &mut [f32], output: &mut [f32]) -> Option<()> {
    let width = query.len();
    let depth = width / HEADS;
    let scale = (depth as f32).sqrt().recip();
    for (i, (q, out)) in query
        .chunks_exact(depth)
        .zip(output.chunks_exact_mut(depth))
        .enumerate()
    {
        let k = width + i * depth;
        let v = k + width;
        let mut peak = f32::NEG_INFINITY;
        for (row, score) in qkv.chunks_exact(width * 3).zip(scores.iter_mut()) {
            *score = dot(q, &row[k..k + depth]) * scale;
            if !score.is_finite() {
                return None;
            }
            peak = peak.max(*score);
        }
        let mut mass = 0.0;
        for score in scores.iter_mut() {
            let offset = *score - peak;
            if !offset.is_finite() {
                return None;
            }
            *score = offset.exp();
            mass += *score;
        }
        // At least one offset is zero, so 1 <= mass <= MAX_PATCHES.
        out.fill(0.0);
        for (row, score) in qkv.chunks_exact(width * 3).zip(scores.iter()) {
            let weight = score / mass;
            for (value, source) in out.iter_mut().zip(&row[v..v + depth]) {
                *value += weight * source;
            }
        }
    }
    finite(output).then_some(())
}

fn zeros(len: usize) -> Option<Vec<f32>> {
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(len).ok()?;
    buffer.resize(len, 0.0);
    Some(buffer)
}

impl PointerHead<'_> {
    fn normalize(&self, row: &mut [f32], residual: &[f32]) -> Option<()> {
        for (x, original) in row.iter_mut().zip(residual) {
            *x += original;
        }
        let length = row.len() as f32;
        let mean = row.iter().sum::<f32>() / length;
        for x in row.iter_mut() {
            *x -= mean;
        }
        // PyTorch layer_norm uses population variance and epsilon inside sqrt.
        let variance = dot(row, row) / length;
        if !variance.is_finite() {
            return None;
        }
        let scale = (variance + 1e-5).sqrt().recip();
        for ((x, weight), bias) in row.iter_mut().zip(self.norm_weight).zip(self.norm_bias) {
            *x = *x * scale * weight + bias;
        }
        finite(row).then_some(())
    }

    /// One unnormalized logit per patch in image order, widened after scoring
    /// for locator::point_from_logits. Image shape is [patches, width], and
    /// pointer is the last pointer-pad token's hidden state [width].
    #[cfg(test)]
    fn logits(&self, image: &[f32], pointer: &[f32]) -> Option<Vec<f64>> {
        self.logits_until(image, pointer, &|| false)
    }

    /// Check cancellation before loading each projected row or attention query.
    pub fn logits_until(
        &self,
        image: &[f32],
        pointer: &[f32],
        stop: &dyn Fn() -> bool,
    ) -> Option<Vec<f64>> {
        let width = self.norm_weight.len();
        if !(HEADS..=MAX_WIDTH).contains(&width)
            || !width.is_multiple_of(HEADS)
            || pointer.len() != width
            || self.norm_bias.len() != width
            || !image.len().is_multiple_of(width)
        {
            return None;
        }
        let count = image.len() / width;
        if !(1..=MAX_PATCHES).contains(&count)
            || !finite(image)
            || !finite(pointer)
            || !finite(self.norm_weight)
            || !finite(self.norm_bias)
            || !self.attention_in.valid(width, 3 * width)
            || !self.attention_out.valid(width, width)
        {
            return None;
        }
        let enc = hidden(&self.encoder, width)?;
        let dec = hidden(&self.decoder, width)?;
        // At most 6 MiB of packed QKV, plus one scratch row for each stage.
        // Reuse these buffers for every query, independent of patch count.
        let stride = 3 * width;
        let mut qkv = zeros(count * stride)?;
        let mut scores = zeros(count)?;
        let mut scratch = zeros(enc.max(dec))?;
        let mut query = zeros(width)?;
        let mut attended = zeros(width)?;
        let mut context = zeros(width)?;
        let mut logits = Vec::new();
        logits.try_reserve_exact(count).ok()?;
        project(&self.decoder, pointer, &mut scratch, &mut query)?;
        for (patch, row) in image.chunks_exact(width).zip(qkv.chunks_exact_mut(stride)) {
            if stop() {
                return None;
            }
            self.attention_in.apply(patch, row)?;
        }
        let scale = (width as f32).sqrt().recip();
        for (patch, row) in image.chunks_exact(width).zip(qkv.chunks_exact(stride)) {
            if stop() {
                return None;
            }
            attend(&qkv, &row[..width], &mut scores, &mut attended)?;
            self.attention_out.apply(&attended, &mut context)?;
            self.normalize(&mut context, patch)?;
            project(&self.encoder, &context, &mut scratch, &mut attended)?;
            let score = dot(&query, &attended) * scale;
            if !score.is_finite() {
                return None;
            }
            logits.push(f64::from(score));
        }
        Some(logits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: usize = 16;

    fn diagonal(factor: f32) -> [f32; D * D] {
        let mut matrix = [0.0; D * D];
        for (i, row) in matrix.as_chunks_mut::<D>().0.iter_mut().enumerate() {
            row[i] = factor;
        }
        matrix
    }

    fn blank<'a>() -> PointerHead<'a> {
        let square = Linear {
            weight: &[0.0; D * D],
            bias: &[0.0; D],
        };
        PointerHead {
            attention_in: Linear {
                weight: &[0.0; 3 * D * D],
                bias: &[0.0; 3 * D],
            },
            attention_out: square,
            norm_weight: &[1.0; D],
            norm_bias: &[0.0; D],
            encoder: [square; 2],
            decoder: [square; 2],
        }
    }

    #[test]
    fn two_patches_and_eight_distinct_attention_slices_match_closed_form_logits() {
        // Opposite patches. The sign of Q alternates across heads, giving
        // log-odds +/- ln(3) after the sqrt(2) scaling. The correct attention
        // weights are therefore (3/4, 1/4) or (1/4, 3/4), reversed for B.
        let a: [f32; D] = std::array::from_fn(|i| if i % 2 == 0 { 1.0 } else { -1.0 });
        let b = a.map(|x| -x);
        let mut qkv = [0.0; 3 * D * D];
        let mut cross = [0.0; D * D];
        for i in (0..D).step_by(2) {
            let sign = if i % 4 == 0 { 1.0 } else { -1.0 };
            qkv[i * D + i] = sign * 3.0_f32.ln() / 2.0_f32.sqrt();
            qkv[(D + i) * D + i] = 1.0;
            qkv[(2 * D + i) * D + i] = 1.0;
            qkv[(2 * D + i + 1) * D + i + 1] = 1.0;
            // A nonsymmetric matrix catches an accidental transpose.
            cross[i * D + i + 1] = 2.0;
            cross[(i + 1) * D + i] = -2.0;
        }
        // Residual magnitudes alternate between 1.5 and 0.5, for a
        // population variance of 1.25. Affine normalization restores +/-1
        // after centering and the encoder bias cancels the norm bias.
        let norm: [f32; D] =
            std::array::from_fn(|i| (1.25_f32 + 1e-5).sqrt() / if i % 4 < 2 { 1.5 } else { 0.5 });
        let identity = diagonal(1.0);
        let half = diagonal(0.5);
        let head = PointerHead {
            attention_in: Linear {
                weight: &qkv,
                bias: &[0.0; 3 * D],
            },
            attention_out: Linear {
                weight: &identity,
                bias: &[0.125; D],
            },
            norm_weight: &norm,
            norm_bias: &[0.25; D],
            encoder: [
                Linear {
                    weight: &identity,
                    bias: &[-0.25; D],
                },
                Linear {
                    weight: &cross,
                    bias: &[0.5; D],
                },
            ],
            decoder: [
                Linear {
                    weight: &half,
                    bias: &[0.5; D],
                },
                Linear {
                    weight: &identity,
                    bias: &[0.25; D],
                },
            ],
        };
        // GELU(1) and GELU(-1) from the standard normal CDF. Projecting
        // pointer A gives (positive + 1/4, 1/4) in each pair. Eight pairs
        // divided by sqrt(16) give twice their inner product.
        let positive = 0.841_344_746_068_542_9;
        let negative = -0.158_655_253_931_457_07;
        let expected = |even: f64, odd: f64| {
            2.0 * ((positive + 0.25) * (2.0 * odd + 0.5) + 0.25 * (-2.0 * even + 0.5))
        };
        let logits = head.logits(&[a, b].concat(), &a).unwrap();
        assert_eq!(logits.len(), 2);
        assert!(head.logits_until(&[a, b].concat(), &a, &|| true).is_none());
        assert!((logits[0] - expected(positive, negative)).abs() < 1e-5);
        assert!((logits[1] - expected(negative, positive)).abs() < 1e-5);
        let swapped = head.logits(&[b, a].concat(), &a).unwrap();
        assert_eq!(logits, [swapped[1], swapped[0]]);
    }

    #[test]
    fn stable_softmax_and_constant_patch_use_the_attention_and_norm_biases() {
        let mut head = blank();
        let mut bias = [100.0; 3 * D];
        bias[2 * D..].fill(-3.0);
        let identity = diagonal(1.0);
        head.attention_in.bias = &bias;
        head.attention_out.weight = &identity;
        head.norm_bias = &[1.0; D];
        head.encoder[0].weight = &identity;
        head.encoder[1].weight = &identity;
        head.decoder[1].bias = &[1.0; D];
        // The large, equal attention logits would overflow a naive exp().
        let logits = head.logits(&[3.0; D * 3], &[0.0; D]).unwrap();
        assert_eq!(logits.len(), 3);
        for value in logits {
            assert!((value - 4.0 * 0.841_344_746_068_542_9).abs() < 1e-6);
        }
    }

    #[test]
    fn gelu_uses_the_normal_cdf_and_handles_both_tails() {
        for (x, expected) in [
            (0.0, 0.0),
            (1.0, 0.841_344_746),
            (-2.0, -0.045_500_264),
            (3.0, 2.995_950_306),
            (-5.0, -0.000_001_433_257_859),
            (10.0, 10.0),
            (-10.0, 0.0),
        ] {
            assert!((f64::from(gelu(x)) - expected).abs() < 2e-7);
        }
    }

    #[test]
    fn bad_shapes_and_unbounded_patch_counts_never_return_partial_scores() {
        let row = [0.0; D];
        let head = blank();
        assert_eq!(head.logits(&row, &row).unwrap(), [0.0]);
        assert!(head.logits(&[], &row).is_none());
        assert!(head.logits(&row[1..], &row).is_none());
        assert!(head.logits(&row, &row[1..]).is_none());
        assert!(head.logits(&[0.0; D * (MAX_PATCHES + 1)], &row).is_none());
        let rejects = |h: PointerHead<'_>| assert!(h.logits(&row, &row).is_none());
        let mut bad = head;
        bad.attention_in.weight = &[0.0; D * D];
        rejects(bad);
        bad = head;
        bad.attention_out.bias = &[];
        rejects(bad);
        bad = head;
        bad.norm_bias = &[0.0; D - 1];
        rejects(bad);
        bad = head;
        bad.encoder[0].bias = &[0.0; MAX_HIDDEN + 1];
        rejects(bad);
        bad = head;
        bad.decoder[1].weight = &[];
        rejects(bad);
        for width in [0, D - 1, MAX_WIDTH + HEADS] {
            let values = vec![0.0; width];
            let invalid = PointerHead {
                norm_weight: &values,
                norm_bias: &values,
                ..head
            };
            assert!(invalid.logits(&values, &values).is_none());
        }
    }

    #[test]
    fn nonfinite_inputs_parameters_and_intermediate_overflow_are_refused() {
        let row = [1.0; D];
        for number in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut values = row;
            values[D - 1] = number;
            let head = blank();
            assert!(head.logits(&values, &row).is_none());
            assert!(head.logits(&row, &values).is_none());
            let mut bad = head;
            bad.encoder[1].bias = &values;
            assert!(bad.logits(&row, &row).is_none());
            bad = head;
            bad.norm_weight = &values;
            assert!(bad.logits(&row, &row).is_none());
            let mut matrix = diagonal(1.0);
            matrix[D * D - 1] = number;
            bad = head;
            bad.decoder[0].weight = &matrix;
            assert!(bad.logits(&row, &row).is_none());
        }
        let mut head = blank();
        head.attention_in.bias = &[f32::MAX; 3 * D];
        assert!(head.logits(&row, &row).is_none());
        head = blank();
        head.decoder[1].bias = &[f32::MAX; D];
        head.encoder[1].bias = &[f32::MAX; D];
        assert!(head.logits(&row, &row).is_none());
    }
}
