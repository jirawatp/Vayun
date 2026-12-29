//! The two inner loops of `dense`, four numbers in each step. The compiler can
//! make such steps from the plain loops, but not in the program that is
//! shipped: its crates are joined at the size level of the app, and single
//! steps take three to four times as long there. The sums are the same bit for
//! bit, because every one still adds its numbers in the plain order.

/// Sums taken side by side.
pub(crate) const LANES: usize = 16;

/// The product of one row with each of the rows whose numbers lie side by side
/// in `panel`.
#[inline(never)]
#[cfg_attr(target_arch = "x86_64", allow(unsafe_code))]
pub(crate) fn products(row: &[f32], panel: &[f32]) -> [f32; LANES] {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE is part of every x86_64 processor. The function touches no pointer.
    return unsafe { sse::products(row, panel) };
    #[cfg(not(target_arch = "x86_64"))]
    plain::products(row, panel)
}

/// Adds `share` of each value to the sum in the same place.
#[inline(never)]
#[cfg_attr(target_arch = "x86_64", allow(unsafe_code))]
pub(crate) fn add(sums: &mut [f32], values: &[f32], share: f32) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE is part of every x86_64 processor. The function touches no pointer.
    return unsafe { sse::add(sums, values, share) };
    #[cfg(not(target_arch = "x86_64"))]
    plain::add(sums, values, share)
}

#[cfg(target_arch = "x86_64")]
mod sse {
    use super::LANES;
    use std::arch::x86_64::{
        __m128, _mm_add_ps, _mm_cvtss_f32, _mm_mul_ps, _mm_set1_ps, _mm_setr_ps, _mm_shuffle_ps,
    };

    #[inline]
    #[target_feature(enable = "sse")]
    fn load([a, b, c, d]: [f32; 4]) -> __m128 {
        _mm_setr_ps(a, b, c, d)
    }

    #[inline]
    #[target_feature(enable = "sse")]
    fn store(four: __m128) -> [f32; 4] {
        [
            _mm_cvtss_f32(four),
            _mm_cvtss_f32(_mm_shuffle_ps::<1>(four, four)),
            _mm_cvtss_f32(_mm_shuffle_ps::<2>(four, four)),
            _mm_cvtss_f32(_mm_shuffle_ps::<3>(four, four)),
        ]
    }

    #[target_feature(enable = "sse")]
    pub(super) fn products(row: &[f32], panel: &[f32]) -> [f32; LANES] {
        // What an empty sum of floats is.
        let [mut a, mut b, mut c, mut d] = [_mm_set1_ps(-0.0); 4];
        for (value, group) in row.iter().zip(panel.as_chunks::<LANES>().0) {
            let value = _mm_set1_ps(*value);
            let &[e, f, g, h] = group.as_chunks::<4>().0 else {
                unreachable!("sixteen numbers are four times four");
            };
            a = _mm_add_ps(a, _mm_mul_ps(value, load(e)));
            b = _mm_add_ps(b, _mm_mul_ps(value, load(f)));
            c = _mm_add_ps(c, _mm_mul_ps(value, load(g)));
            d = _mm_add_ps(d, _mm_mul_ps(value, load(h)));
        }
        let mut sums = [0.0; LANES];
        for (sums, four) in sums.as_chunks_mut().0.iter_mut().zip([a, b, c, d]) {
            *sums = store(four);
        }
        sums
    }

    #[target_feature(enable = "sse")]
    pub(super) fn add(sums: &mut [f32], values: &[f32], share: f32) {
        let count = sums.len().min(values.len());
        let (sums, last) = sums[..count].as_chunks_mut::<4>();
        let (values, rest) = values[..count].as_chunks::<4>();
        let by = _mm_set1_ps(share);
        for (sum, value) in sums.iter_mut().zip(values) {
            *sum = store(_mm_add_ps(load(*sum), _mm_mul_ps(by, load(*value))));
        }
        for (sum, value) in last.iter_mut().zip(rest) {
            *sum += share * value;
        }
    }
}

#[cfg(any(test, not(target_arch = "x86_64")))]
mod plain {
    use super::LANES;

    pub(super) fn products(row: &[f32], panel: &[f32]) -> [f32; LANES] {
        // What an empty sum of floats is.
        let mut sums = [-0.0; LANES];
        for (value, group) in row.iter().zip(panel.as_chunks::<LANES>().0) {
            for lane in 0..LANES {
                sums[lane] += value * group[lane];
            }
        }
        sums
    }

    pub(super) fn add(sums: &mut [f32], values: &[f32], share: f32) {
        for (sum, value) in sums.iter_mut().zip(values) {
            *sum += share * value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers of very different sizes and both signs, where another order of
    /// adding shows.
    fn numbers(count: usize, mut state: u32) -> Vec<f32> {
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        (0..count)
            .map(|_| (next() as f32 / u32::MAX as f32 - 0.5) * 10f32.powi((next() % 13) as i32 - 6))
            .collect()
    }

    fn bits(values: &[f32]) -> Vec<u32> {
        values.iter().map(|value| value.to_bits()).collect()
    }

    #[test]
    fn four_at_a_time_give_the_bits_of_the_plain_loops() {
        for count in [0, 1, 3, 4, 5, 64, 1281] {
            let (row, panel) = (numbers(count, 7), numbers(count * LANES, 9));
            assert_eq!(
                bits(&products(&row, &panel)),
                bits(&plain::products(&row, &panel)),
                "{count}"
            );
            let (mut sums, mut plain) = (row.clone(), row.clone());
            add(&mut sums, &panel, 0.37);
            plain::add(&mut plain, &panel, 0.37);
            assert_eq!(bits(&sums), bits(&plain), "{count}");
        }
        // The shorter one ends it, as in a loop over both.
        let (mut sums, values) = (numbers(9, 3), numbers(6, 5));
        let kept = sums.clone();
        add(&mut sums, &values, 2.0);
        assert_eq!(sums[6..], kept[6..]);
        assert_eq!(sums[5], kept[5] + 2.0 * values[5]);
        assert_eq!(products(&[1.0; 4], &[1.0; 40]), [2.0; LANES]);
    }

    #[test]
    fn what_is_not_a_number_stays_one() {
        let odd = [f32::NAN, f32::INFINITY, f32::MAX, -0.0];
        let panel: Vec<_> = odd.iter().flat_map(|value| [*value; LANES]).collect();
        assert!(products(&[1.0; 4], &panel).iter().all(|sum| sum.is_nan()));
        assert_eq!(bits(&products(&[], &[])), [(-0.0f32).to_bits(); LANES]);
        let mut sums = [f32::MAX; 5];
        add(&mut sums, &[f32::MAX; 5], 1.0);
        assert_eq!(sums, [f32::INFINITY; 5]);
    }
}
