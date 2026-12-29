//! Matrix products and attention for the model that finds a described place.
//! Queries and key/value rows are token-major, then head-major. No KV cache
//! or decoding. Sums are taken in the plain order, many of them side by side,
//! so every bit of a result is the one of a loop over single numbers.

/// Sums taken side by side.
const LANES: usize = 16;
const LARGEST: usize = 16 * 1024 * 1024;

pub fn finite(values: &[f32]) -> bool {
    // Blocks, so that the check needs no branch for each number.
    let block = |values: &[f32]| {
        values
            .iter()
            .fold(true, |all, value| all & value.is_finite())
    };
    values.chunks(1024).all(block)
}

/// The numbers of a tensor as they lie in the file: the upper half of each
/// one if `short`. False if there is one that is not finite.
#[inline(never)]
pub fn read(bytes: &[u8], short: bool, values: &mut Vec<f32>) -> bool {
    let start = values.len();
    if short {
        let numbers = bytes.as_chunks().0.iter();
        values.extend(numbers.map(|&[a, b]| f32::from_le_bytes([0, 0, a, b])));
    } else {
        values.extend(
            bytes
                .as_chunks()
                .0
                .iter()
                .map(|&number| f32::from_le_bytes(number)),
        );
    }
    finite(&values[start..])
}

/// Up to LANES rows of a matrix, turned so that the numbers that meet the same
/// input lie together. Rows that are missing count as zero.
#[inline(never)]
fn turn<'a>(rows: impl Iterator<Item = &'a [f32]>, panel: &mut [f32]) {
    panel.fill(0.0);
    for (lane, row) in rows.enumerate() {
        for (group, value) in panel.as_chunks_mut::<LANES>().0.iter_mut().zip(row) {
            group[lane] = *value;
        }
    }
}

/// The product of one row with each row in the panel.
#[inline(never)]
fn products(row: &[f32], panel: &[f32]) -> [f32; LANES] {
    // What an empty sum of floats is.
    let mut sums = [-0.0; LANES];
    for (value, group) in row.iter().zip(panel.as_chunks::<LANES>().0) {
        for lane in 0..LANES {
            sums[lane] += value * group[lane];
        }
    }
    sums
}

fn zeros(count: usize) -> Option<Vec<f32>> {
    let mut values = Vec::new();
    values.try_reserve_exact(count).ok()?;
    values.resize(count, 0.0);
    Some(values)
}

/// Every row of `input` with every row of `weight`, both `width` long. None
/// for shapes that do not fit, a result that is not finite and a stop.
pub fn linear(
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
    if elements > LARGEST || bias.is_some_and(|bias| bias.len() != output) {
        return None;
    }
    let mut values = zeros(elements)?;
    let mut panel = zeros(width * LANES)?;
    for (index, rows) in weight.chunks(width * LANES).enumerate() {
        if stop() {
            return None;
        }
        turn(rows.chunks_exact(width), &mut panel);
        let place = index * LANES..index * LANES + rows.len() / width;
        let bias = bias.map(|bias| &bias[place.clone()]);
        for (token, values) in input
            .chunks_exact(width)
            .zip(values.chunks_exact_mut(output))
        {
            let sums = products(token, &panel);
            let values = &mut values[place.clone()];
            for (lane, (value, sum)) in values.iter_mut().zip(sums).enumerate() {
                *value = sum + bias.map_or(0.0, |bias| bias[lane]);
            }
            if !finite(values) {
                return None;
            }
        }
    }
    Some(values)
}

/// The second half of each head is paired with the first half. Apply the
/// same per-axis angles across heads, not across consecutive coordinates.
pub fn rotate(vec: &mut [f32], dim: usize, angles: &[f32]) -> Option<()> {
    if dim == 0
        || angles.len().checked_mul(2)? != dim
        || vec.is_empty()
        || !vec.len().is_multiple_of(dim)
    {
        return None;
    }
    let turns: Vec<_> = angles.iter().map(|angle| angle.sin_cos()).collect();
    for head in vec.chunks_exact_mut(dim) {
        let (lo, hi) = head.split_at_mut(dim / 2);
        for ((a, b), (s, c)) in lo.iter_mut().zip(hi).zip(&turns) {
            (*a, *b) = (*a * c - *b * s, *a * s + *b * c);
        }
    }
    finite(vec).then_some(())
}

/// `output` becomes the mean of the values, weighted by the scores.
#[inline(never)]
fn mix<'a>(
    scores: &mut [f32],
    maximum: f32,
    values: impl Iterator<Item = &'a [f32]>,
    output: &mut [f32],
) {
    let mut total = 0.0;
    for score in scores.iter_mut() {
        *score = (*score - maximum).exp();
        total += *score;
    }
    for (score, value) in scores.iter().zip(values) {
        let fraction = score / total;
        for (sum, value) in output.iter_mut().zip(value) {
            *sum += fraction * value;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn attention(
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
    if width == 0
        || stride == 0
        || !heads.is_multiple_of(kv_heads)
        || !q.len().is_multiple_of(width)
    {
        return None;
    }
    let tokens = q.len() / width;
    if !(1..=1024).contains(&tokens)
        || stride.checked_mul(tokens)? != k.len()
        || v.len() != k.len()
        || q.len() > LARGEST
    {
        return None;
    }
    let mut result = zeros(q.len())?;
    let mut scores = zeros(tokens.next_multiple_of(LANES))?;
    let mut panels = zeros(scores.len() * dim)?;
    let scale = (dim as f32).sqrt().recip();
    for head in 0..heads {
        let kv = head / (heads / kv_heads) * dim;
        // Heads that share their keys follow each other.
        if head.is_multiple_of(heads / kv_heads) {
            let keys = k.chunks(stride * LANES);
            for (rows, panel) in keys.zip(panels.chunks_exact_mut(dim * LANES)) {
                turn(
                    rows.chunks_exact(stride).map(|row| &row[kv..kv + dim]),
                    panel,
                );
            }
        }
        for token in 0..tokens {
            if stop() {
                return None;
            }
            let start = token * width + head * dim;
            let query = &q[start..start + dim];
            let active = if causal { token + 1 } else { tokens };
            let groups = scores.as_chunks_mut::<LANES>().0.iter_mut();
            for (group, panel) in groups
                .zip(panels.chunks_exact(dim * LANES))
                .take(active.div_ceil(LANES))
            {
                *group = products(query, panel).map(|sum| sum * scale);
            }
            let scores = &mut scores[..active];
            if !finite(scores) {
                return None;
            }
            let maximum = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let output = &mut result[start..start + dim];
            let values = v.chunks_exact(stride).map(|row| &row[kv..kv + dim]);
            mix(scores, maximum, values, output);
            if !finite(output) {
                return None;
            }
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(count: usize, seed: u32) -> Vec<f32> {
        let mut state = seed;
        let mut next = || {
            state = state.wrapping_mul(48_271) % 0x7fff_ffff;
            state as f32 / 0x4000_0000 as f32 - 1.0
        };
        (0..count).map(|_| next()).collect()
    }

    fn dot(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    fn bits(values: &[f32]) -> Vec<u32> {
        values.iter().map(|value| value.to_bits()).collect()
    }

    #[test]
    fn products_have_the_bits_of_one_plain_sum_after_the_other() {
        // Fewer rows than lanes, as many, and some left over.
        for (tokens, width, output) in [(1, 1, 1), (3, 5, 7), (2, 80, 16), (5, 33, 41), (4, 7, 160)]
        {
            let (input, weight) = (noise(tokens * width, 3), noise(width * output, 5));
            let bias = noise(output, 9);
            for bias in [None, Some(&bias[..])] {
                let mut plain = Vec::new();
                for token in input.chunks(width) {
                    let rows = weight.chunks(width).enumerate();
                    plain.extend(rows.map(|(i, row)| dot(token, row) + bias.map_or(0.0, |b| b[i])));
                }
                let values = linear(&input, &weight, bias, width, &|| false).unwrap();
                assert_eq!(bits(&values), bits(&plain), "{tokens} {width} {output}");
            }
        }
    }

    #[test]
    fn attention_has_the_bits_of_plain_loops() {
        for (tokens, heads, kv_heads, dim) in
            [(1, 1, 1, 3), (15, 4, 2, 8), (16, 2, 2, 5), (37, 6, 2, 12)]
        {
            let q = noise(tokens * heads * dim, 11);
            let k = noise(tokens * kv_heads * dim, 13);
            let v = noise(tokens * kv_heads * dim, 17);
            for causal in [false, true] {
                let mut plain = vec![0.0; q.len()];
                for (at, out) in plain.chunks_mut(dim).enumerate() {
                    let (token, head) = (at / heads, at % heads);
                    let place = |row: usize| {
                        let start = (row * kv_heads + head / (heads / kv_heads)) * dim;
                        start..start + dim
                    };
                    let rows = 0..if causal { token + 1 } else { tokens };
                    let scale = (dim as f32).sqrt().recip();
                    let score = |row| dot(&q[at * dim..][..dim], &k[place(row)]) * scale;
                    let scores: Vec<f32> = rows.map(score).collect();
                    let top = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let shares: Vec<f32> = scores.iter().map(|score| (score - top).exp()).collect();
                    let mut total = 0.0;
                    shares.iter().for_each(|share| total += share);
                    for (row, share) in shares.iter().enumerate() {
                        for (sum, value) in out.iter_mut().zip(&v[place(row)]) {
                            *sum += share / total * value;
                        }
                    }
                }
                let values = attention(&q, &k, &v, heads, kv_heads, dim, causal, &|| false);
                assert_eq!(
                    bits(&values.unwrap()),
                    bits(&plain),
                    "{tokens} {heads} {causal}"
                );
            }
        }
    }

    #[test]
    fn causal_grouped_query_and_full_image_attention_do_not_mix_heads() {
        let project = |causal| {
            let (q, v) = ([0.; 8], [1., 3., 5., 7.]);
            attention(&q, &[1.; 4], &v, 4, 2, 1, causal, &|| false).unwrap()
        };
        assert_eq!(project(true), [1., 1., 3., 3., 3., 3., 5., 5.]);
        assert_eq!(project(false), [3., 3., 5., 5., 3., 3., 5., 5.]);
        let q = [1., 1.];
        let k = [0., 3f32.ln()];
        let a = attention(&q, &k, &[10., 30.], 1, 1, 1, false, &|| false).unwrap();
        assert!(a.iter().all(|x| (x - 25.).abs() < 1e-5));
        assert!(attention(&q, &k, &[10., 30.], 1, 1, 1, false, &|| true).is_none());
        assert!(attention(&q, &k, &[10., 30.], 1, 0, 1, false, &|| false).is_none());
        // A key that is not finite only counts where it is looked at.
        let k = [0., f32::INFINITY];
        assert!(attention(&q, &k, &[10., 30.], 1, 1, 1, false, &|| false).is_none());
        assert!(attention(&q, &k, &[10., 30.], 1, 1, 1, true, &|| false).is_none());
    }

    #[test]
    fn projection_validates_shapes_and_rotation_pairs_split_halves() {
        let input = [1., 2., 3., 4.];
        let projected = linear(&input, &[2., -1.], Some(&[1.]), 2, &|| false);
        assert_eq!(projected.unwrap(), [1., 3.]);
        assert!(linear(&input, &[2., -1.], None, 2, &|| true).is_none());
        assert!(linear(&input, &[2., -1.], None, 0, &|| false).is_none());
        assert!(linear(&input, &[2., -1.], Some(&[1., 1.]), 2, &|| false).is_none());
        assert!(linear(&input, &[f32::NAN, 1.], None, 2, &|| false).is_none());
        let mut v = [1., 2., 3., 4., 5., 6., 7., 8.];
        rotate(&mut v, 4, &[0., std::f32::consts::FRAC_PI_2]).unwrap();
        for (a, b) in v.iter().zip([1., -4., 3., 2., 5., -8., 7., 6.]) {
            assert!((a - b).abs() < 1e-5);
        }
        assert!(rotate(&mut v, 4, &[0.]).is_none());
        assert!(rotate(&mut [f32::MAX; 4], 4, &[1., f32::NAN]).is_none());
    }

    #[test]
    fn a_stop_is_seen_between_two_groups_of_rows() {
        let count = std::cell::Cell::new(0);
        let stop = || {
            count.set(count.get() + 1);
            count.get() == 3
        };
        assert!(linear(&[1.; 8], &[1.; 8 * 100], None, 8, &stop).is_none());
        assert_eq!(count.get(), 3);
    }

    #[test]
    fn stored_numbers_are_widened_and_checked() {
        let mut values = vec![1.0];
        assert!(read(&[0x80, 0x3f, 0, 0xc0], true, &mut values));
        assert!(read(&3f32.to_le_bytes(), false, &mut values));
        assert_eq!(values, [1.0, 1.0, -2.0, 3.0]);
        assert!(!read(&[0x80, 0x7f, 0, 0], true, &mut values));
        assert!(!read(&f32::NAN.to_le_bytes(), false, &mut values));
        assert!(finite(&[0.0; 3000]) && finite(&[]));
        for place in [0, 1023, 1024, 2999] {
            let mut values = [0.0; 3000];
            values[place] = f32::INFINITY;
            assert!(!finite(&values));
        }
    }
}
