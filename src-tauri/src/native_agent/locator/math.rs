//! Single-image CPU projection and attention. Queries and key/value rows
//! are token-major, then head-major. No KV cache or decoding.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

pub(super) fn linear(
    input: &[f32],
    weight: &[f32],
    bias: Option<&[f32]>,
    width: usize,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<f32>> {
    if width == 0
        || input.is_empty()
        || weight.is_empty()
        || !input.len().is_multiple_of(width)
        || !weight.len().is_multiple_of(width)
    {
        return None;
    }
    let output = weight.len() / width;
    let elements = (input.len() / width).checked_mul(output)?;
    if elements > 16 * 1024 * 1024 || bias.is_some_and(|b| b.len() != output) {
        return None;
    }
    let mut values = Vec::with_capacity(elements);
    for token in input.chunks_exact(width) {
        if stop() {
            return None;
        }
        for (i, row) in weight.chunks_exact(width).enumerate() {
            let value = dot(token, row) + bias.map_or(0.0, |b| b[i]);
            if !value.is_finite() {
                return None;
            }
            values.push(value);
        }
    }
    Some(values)
}

/// The second half of each head is paired with the first half. Apply the
/// same per-axis angles across heads, not across consecutive coordinates.
pub(super) fn rotate(vec: &mut [f32], dim: usize, angles: &[f32]) -> Option<()> {
    if dim == 0 || angles.len().checked_mul(2)? != dim || vec.is_empty() || !vec.len().is_multiple_of(dim) {
        return None;
    }
    for head in vec.chunks_exact_mut(dim) {
        let (lo, hi) = head.split_at_mut(dim / 2);
        for ((a, b), theta) in lo.iter_mut().zip(hi).zip(angles) {
            let (s, c) = theta.sin_cos();
            (*a, *b) = (*a * c - *b * s, *a * s + *b * c);
            if !a.is_finite() || !b.is_finite() {
                return None;
            }
        }
    }
    Some(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn attention(
    q: &[f32],
    k: &[f32],
    v: &[f32],
    heads: usize,
    kv_heads: usize,
    dim: usize,
    causal: bool,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<f32>> {
    let width = heads.checked_mul(dim)?;
    let stride = kv_heads.checked_mul(dim)?;
    if width == 0 || stride == 0 || !heads.is_multiple_of(kv_heads) || !q.len().is_multiple_of(width) {
        return None;
    }
    let tokens = q.len() / width;
    if !(1..=1024).contains(&tokens)
        || stride.checked_mul(tokens)? != k.len()
        || v.len() != k.len()
        || q.len() > 16 * 1024 * 1024
    {
        return None;
    }
    let mut result = vec![0.0; q.len()];
    let mut scores = vec![0.0; tokens];
    let scale = (dim as f32).sqrt().recip();
    for t in 0..tokens {
        if stop() {
            return None;
        }
        let active = if causal { t + 1 } else { tokens };
        for h in 0..heads {
            let start = t * width + h * dim;
            let kv = h / (heads / kv_heads) * dim;
            let query = &q[start..start + dim];
            let output = &mut result[start..start + dim];
            let row = &mut scores[..active];
            let mut maximum = f32::NEG_INFINITY;
            for (score, key) in row.iter_mut().zip(k.chunks_exact(stride)) {
                *score = dot(query, &key[kv..kv + dim]) * scale;
                if !score.is_finite() {
                    return None;
                }
                maximum = maximum.max(*score);
            }
            let mut total = 0.0;
            for score in row.iter_mut() {
                *score = (*score - maximum).exp();
                total += *score;
            }
            for (&score, value) in row.iter().zip(v.chunks_exact(stride)) {
                let fraction = score / total;
                for (a, b) in output.iter_mut().zip(&value[kv..kv + dim]) {
                    *a += fraction * b;
                }
            }
            if !output.iter().all(|f| f.is_finite()) {
                return None;
            }
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn causal_grouped_query_and_full_image_attention_do_not_mix_heads() {
        let project = |causal| attention(&[0.; 8], &[1.; 4], &[1., 3., 5., 7.], 4, 2, 1, causal, &|| false).unwrap();
        assert_eq!(project(true), [1., 1., 3., 3., 3., 3., 5., 5.]);
        assert_eq!(project(false), [3., 3., 5., 5., 3., 3., 5., 5.]);
        let q = [1., 1.];
        let k = [0., 3f32.ln()];
        let a = attention(&q, &k, &[10., 30.], 1, 1, 1, false, &|| false).unwrap();
        assert!(a.iter().all(|x| (x - 25.).abs() < 1e-5));
        assert!(attention(&q, &k, &[10., 30.], 1, 1, 1, false, &|| true).is_none());
        assert!(attention(&q, &k, &[10., 30.], 1, 0, 1, false, &|| false).is_none());
    }
    #[test]
    fn projection_validates_shapes_and_rotation_pairs_split_halves() {
        let input = [1., 2., 3., 4.];
        assert_eq!(linear(&input, &[2., -1.], Some(&[1.]), 2, &|| false).unwrap(), [1., 3.]);
        assert!(linear(&input, &[2., -1.], None, 2, &|| true).is_none());
        assert!(linear(&input, &[2., -1.], None, 0, &|| false).is_none());
        assert!(linear(&input, &[f32::NAN, 1.], None, 2, &|| false).is_none());
        let mut v = [1., 2., 3., 4., 5., 6., 7., 8.];
        rotate(&mut v, 4, &[0., std::f32::consts::FRAC_PI_2]).unwrap();
        for (a, b) in v.iter().zip([1., -4., 3., 2., 5., -8., 7., 6.]) {
            assert!((a - b).abs() < 1e-5);
        }
    }
}
