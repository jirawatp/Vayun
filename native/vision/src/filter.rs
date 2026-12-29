//! Which PNG filter a row of RGB pixels gets. The usual rule takes the filter
//! with the smallest sum of differences, which suits photographs. A window is
//! mostly equal pixels and text, and there packing lives on runs: this rule
//! takes the filter that leaves the fewest changes from one byte to the next.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    None,
    Sub,
    Up,
    Average,
    Paeth,
}

/// Bytes from a value to the one of the pixel on the left.
const PIXEL: usize = 3;

/// `above` is the row before, or empty for the first one. `work` holds what
/// the filters make of the row and can be used again for the next.
#[inline(never)]
pub fn choose(above: &[u8], row: &[u8], work: &mut Vec<u8>) -> Filter {
    work.resize(row.len(), 0);
    let mut better = |best: (usize, Filter), filter, make: fn(&[u8], &[u8], &mut [u8])| {
        make(row, above, work);
        let count = changes(work);
        if count < best.0 {
            (count, filter)
        } else {
            best
        }
    };
    let mut best = better((changes(row), Filter::None), Filter::Sub, sub);
    if above.len() == row.len() {
        best = better(best, Filter::Up, up);
        // These two cost more and only help in busy rows, as in a photograph.
        if best.0 > row.len() / 2 {
            best = better(best, Filter::Average, average);
            best = better(best, Filter::Paeth, paeth);
        }
    }
    best.1
}

/// The values of the first pixel have nothing on their left.
fn left(row: &[u8]) -> impl Iterator<Item = &u8> {
    [0; PIXEL].iter().chain(row)
}

fn sub(row: &[u8], _above: &[u8], out: &mut [u8]) {
    let first = PIXEL.min(row.len());
    out[..first].copy_from_slice(&row[..first]);
    for ((out, value), left) in out[first..].iter_mut().zip(&row[first..]).zip(row) {
        *out = value.wrapping_sub(*left);
    }
}

fn up(row: &[u8], above: &[u8], out: &mut [u8]) {
    for ((out, value), up) in out.iter_mut().zip(row).zip(above) {
        *out = value.wrapping_sub(*up);
    }
}

fn average(row: &[u8], above: &[u8], out: &mut [u8]) {
    for (((out, value), left), up) in out.iter_mut().zip(row).zip(left(row)).zip(above) {
        *out = value.wrapping_sub(((u16::from(*left) + u16::from(*up)) / 2) as u8);
    }
}

fn paeth(row: &[u8], above: &[u8], out: &mut [u8]) {
    let around = left(row).zip(above).zip(left(above));
    for ((out, value), ((left, up), corner)) in out.iter_mut().zip(row).zip(around) {
        *out = value.wrapping_sub(nearest(*left, *up, *corner));
    }
}

/// Of the three, the one closest to `left + up - corner`.
fn nearest(left: u8, up: u8, corner: u8) -> u8 {
    let [a, b, c] = [left, up, corner].map(i16::from);
    let [from_left, from_up, from_corner] = [(b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs()];
    if from_left <= from_up && from_left <= from_corner {
        left
    } else if from_up <= from_corner {
        up
    } else {
        corner
    }
}

fn changes(row: &[u8]) -> usize {
    let next = row.get(1..).unwrap_or_default();
    // In blocks whose sum fits in one byte.
    let blocks = row.chunks(255).zip(next.chunks(255));
    let count = |(row, next): (&[u8], &[u8])| {
        let different = row.iter().zip(next).map(|(a, b)| u8::from(a != b));
        usize::from(different.sum::<u8>())
    };
    blocks.map(count).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(above: &[[u8; 3]], row: &[[u8; 3]]) -> Filter {
        // Left over from a longer row.
        let mut work = vec![9; 1000];
        choose(above.as_flattened(), row.as_flattened(), &mut work)
    }

    #[test]
    fn each_kind_of_row_gets_the_filter_that_leaves_the_longest_runs() {
        let plain = [[255; 3]; 90];
        let stripes: Vec<_> = (0..90).map(|x| [(x % 2 * 255) as u8; 3]).collect();
        let slope: Vec<_> = (0..90).map(|x| [x as u8, x as u8 + 50, 7]).collect();
        let half = |above: &[[u8; 3]], step: u8| {
            let mut row = vec![[0_u8; 3]; above.len()];
            for x in 0..row.len() {
                let left = if x == 0 { [0; 3] } else { row[x - 1] };
                row[x] = std::array::from_fn(|c| {
                    ((u16::from(left[c]) + u16::from(above[x][c])) / 2) as u8 + step
                });
            }
            row
        };
        let mut state = 1_u32;
        let noise: Vec<_> = (0..90)
            .map(|_| {
                state = state.wrapping_mul(48_271) % 0x7fff_ffff;
                state.to_le_bytes()[..3].try_into().unwrap()
            })
            .collect();
        assert_eq!(choice(&[], &plain), Filter::None);
        assert_eq!(choice(&plain, &plain), Filter::None);
        assert_eq!(choice(&[], &slope), Filter::Sub);
        assert_eq!(choice(&plain, &slope), Filter::Sub);
        assert_eq!(choice(&stripes, &stripes), Filter::Up);
        assert_eq!(choice(&noise, &half(&noise, 0)), Filter::Average);
        // One part goes on from the left, one repeats the row above and one is new.
        let mut above = noise.clone();
        let mut mixed = noise.clone();
        for x in 0..36 {
            above[x] = std::array::from_fn(|c| ((x * 3 + c) % 2) as u8);
            mixed[x] = [200; 3];
        }
        for x in 72..90 {
            mixed[x] = noise[161 - x];
        }
        assert_eq!(choice(&above, &mixed), Filter::Paeth);
        // Without a row above nothing is compared with one.
        assert!(matches!(choice(&[], &noise), Filter::None | Filter::Sub));
        assert_eq!(choice(&[], &[]), Filter::None);
    }

    #[test]
    fn changes_are_counted_over_the_blocks() {
        for length in [0, 1, 2, 255, 256, 257, 511, 900] {
            let row: Vec<_> = (0..length).map(|x| (x % 2) as u8).collect();
            assert_eq!(changes(&row), row.len().saturating_sub(1), "{length}");
            assert_eq!(changes(&vec![4; length]), 0);
        }
    }

    #[test]
    fn the_nearest_neighbour_is_the_one_of_the_png_standard() {
        assert_eq!(nearest(10, 20, 10), 20);
        assert_eq!(nearest(20, 10, 10), 20);
        assert_eq!(nearest(10, 20, 15), 15);
        // The left one, then the upper one, when two are as close.
        assert_eq!(nearest(7, 7, 7), 7);
        assert_eq!(nearest(0, 255, 255), 0);
        assert_eq!(nearest(255, 0, 255), 0);
    }
}
