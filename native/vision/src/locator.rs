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

//! GUI-Actor pointer scores and two-pass window geometry. The caller owns
//! the single source image and any model. A point is only a candidate.

pub const SIDE: u32 = 448;
pub const TOKEN_PX: u32 = 28;
pub const MIN_REGION: u32 = 112;
pub const MIN_SCORE: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Located {
    pub x: f64,
    pub y: f64,
    /// Probability mass of the selected region, zero for a diffuse answer.
    /// Even a high score cannot establish that the target exists.
    pub confidence: f64,
}

/// Uniformly scale down before rounding each side to whole model tokens.
/// Python's round() uses the even integer on a tie.
pub fn fit_size(width: u32, height: u32, max_side: u32, multiple: u32) -> Option<(u32, u32)> {
    if [width, height, max_side, multiple].contains(&0) {
        return None;
    }
    let scale = (f64::from(max_side) / f64::from(width.max(height))).min(1.0);
    let fit = |n| {
        let tokens = (f64::from(n) * scale / f64::from(multiple)).round_ties_even() as u32;
        tokens.max(1).checked_mul(multiple)
    };
    Some((fit(width)?, fit(height)?))
}

#[derive(Default)]
struct Region {
    x: f64,
    y: f64,
    mass: f64,
    cells: usize,
}

fn best_region(scores: &[f64], columns: usize, rows: usize) -> Option<Region> {
    let cutoff = scores.iter().copied().fold(0.0, f64::max) * 0.3;
    let mut seen = vec![false; scores.len()];
    let mut pending = Vec::new();
    let mut best = None;
    let mut best_mean = 0.0;
    for start in 0..scores.len() {
        if seen[start] || scores[start] <= cutoff {
            continue;
        }
        seen[start] = true;
        pending.push(start);
        let mut region = Region::default();
        while let Some(i) = pending.pop() {
            let (x, y) = (i % columns, i / columns);
            let score = scores[i];
            region.x += ((x as f64 + 0.5) / columns as f64) * score;
            region.y += ((y as f64 + 0.5) / rows as f64) * score;
            region.mass += score;
            region.cells += 1;
            let mut visit = |next: usize| {
                if !seen[next] && scores[next] > cutoff {
                    seen[next] = true;
                    pending.push(next);
                }
            };
            if y > 0 {
                visit(i - columns);
            }
            if y + 1 < rows {
                visit(i + columns);
            }
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < columns {
                visit(i + 1);
            }
        }
        // The highest mean wins. Equal means keep the first row-major seed.
        let mean = region.mass / region.cells as f64;
        if mean > best_mean {
            best_mean = mean;
            best = Some(region);
        }
    }
    best
}

/// Decode one row-major matrix of pointer logits into the original image's
/// pixel space. Reject malformed scores before allocating any grid storage.
pub fn point_from_logits(
    raw: &[f64],
    rows: usize,
    columns: usize,
    width: u32,
    height: u32,
) -> Option<Located> {
    if width == 0
        || height == 0
        || raw.is_empty()
        || rows.checked_mul(columns)? != raw.len()
        || raw.len() > super::MAX_PIXELS
        || !raw.iter().all(|score| score.is_finite())
    {
        return None;
    }
    let peak = raw.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut scores: Vec<_> = raw.iter().map(|score| (score - peak).exp()).collect();
    let total: f64 = scores.iter().sum();
    for score in &mut scores {
        *score /= total;
    }
    let region = best_region(&scores, columns, rows)?;
    let pixel = |weighted: f64, side: u32| {
        (weighted / region.mass).clamp(0.0, 1.0) * (f64::from(side) - 1e-6)
    };
    Some(Located {
        x: pixel(region.x, width),
        y: pixel(region.y, height),
        confidence: if region.cells <= raw.len() / 2 {
            region.mass.min(1.0)
        } else {
            0.0
        },
    })
}

/// Shift the crop inside the usable content. A narrow dimension is kept whole.
pub fn fine_box(x: f64, y: f64, width: u32, height: u32) -> Option<[u32; 4]> {
    if !x.is_finite() || !y.is_finite() || width == 0 || height == 0 {
        return None;
    }
    let edge = |point: f64, extent: u32| {
        let size = extent.min(SIDE);
        let start = (point - f64::from(size) / 2.0)
            .round_ties_even()
            .clamp(0.0, f64::from(extent - size)) as u32;
        (start, start + size)
    };
    let (left, right) = edge(x, width);
    let (top, bottom) = edge(y, height);
    Some([left, top, right, bottom])
}

fn region_box(region: [f64; 4], [width, height]: [u32; 2]) -> Option<[u32; 4]> {
    if !region.iter().all(|n| n.is_finite()) {
        return None;
    }
    let [left, top, right, bottom] = region.map(|n| n.round_ties_even() as u32);
    let right = right.min(width);
    let bottom = bottom.min(height);
    if right.checked_sub(left)? < MIN_REGION || bottom.checked_sub(top)? < MIN_REGION {
        return None;
    }
    Some([left, top, right, bottom])
}

impl Located {
    fn inside(self, width: u32, height: u32) -> bool {
        (0.0..f64::from(width)).contains(&self.x)
            && (0.0..f64::from(height)).contains(&self.y)
            && (0.0..=1.0).contains(&self.confidence)
    }
}

/// Infer on one or two crops of the same frame. Each callback receives
/// absolute [left, top, right, bottom] bounds (exclusive far edges) and
/// returns a point relative to that crop. Content excludes any right/bottom
/// rulers. Only the first full-frame pass may see them.
///
/// The final result is rounded to frame pixels. A failed or low-scoring
/// fine pass never falls back to the coarse candidate.
pub fn locate(
    frame: [u32; 2],
    content: [u32; 2],
    region: Option<[f64; 4]>,
    min_score: f64,
    mut infer: impl FnMut([u32; 4]) -> Option<Located>,
) -> Option<Located> {
    let [cw, ch] = content;
    if cw == 0 || ch == 0 || cw > frame[0] || ch > frame[1] || !(0.0..=1.0).contains(&min_score) {
        return None;
    }
    let first = match region {
        Some(bounds) => region_box(bounds, content)?,
        None => [0, 0, frame[0], frame[1]],
    };
    let [left, top, right, bottom] = first;
    let (width, height) = (right - left, bottom - top);
    let mut point = infer(first)?;
    if !point.inside(width, height) || point.confidence < min_score {
        return None;
    }
    if width.max(height) > SIDE {
        let [w, h] = if region.is_some() {
            [width, height]
        } else {
            content
        };
        let [x0, y0, x1, y1] = fine_box(point.x, point.y, w, h)?;
        point = infer([left + x0, top + y0, left + x1, top + y1])?;
        if !point.inside(x1 - x0, y1 - y0) || point.confidence < min_score {
            return None;
        }
        point.x += f64::from(x0);
        point.y += f64::from(y0);
    }
    point.x = (point.x + f64::from(left)).round_ties_even();
    point.y = (point.y + f64::from(top)).round_ties_even();
    // Rounding at the last half-pixel must not return a ruler or an
    // out-of-region pixel to a caller that might act on the result.
    point.inside(right.min(cw), bottom.min(ch)).then_some(point)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f64, y: f64, confidence: f64) -> Located {
        Located { x, y, confidence }
    }

    #[test]
    fn whole_tokens_use_even_ties_and_checked_sizing() {
        assert_eq!(fit_size(1000, 500, SIDE, TOKEN_PX), Some((448, 224)));
        assert_eq!(fit_size(100, 50, SIDE, TOKEN_PX), Some((112, 56)));
        assert_eq!(fit_size(70, 98, SIDE, TOKEN_PX), Some((56, 112)));
        assert_eq!(fit_size(1, 1, SIDE, TOKEN_PX), Some((28, 28)));
        assert_eq!(fit_size(u32::MAX, 1, u32::MAX, 2), None);
        for [w, h, max, multiple] in [[0, 1, 2, 1], [1, 0, 2, 1], [1, 1, 0, 1], [1, 1, 2, 0]] {
            assert_eq!(fit_size(w, h, max, multiple), None);
        }
    }

    #[test]
    fn malformed_grids_and_nonfinite_scores_give_no_point() {
        assert!(point_from_logits(&[], 0, 0, 10, 10).is_none());
        assert!(point_from_logits(&[1.0], usize::MAX, 2, 10, 10).is_none());
        assert!(point_from_logits(&[1.0], 2, 2, 10, 10).is_none());
        assert!(point_from_logits(&[1.0], 1, 1, 0, 10).is_none());
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(point_from_logits(&[0.0, bad], 1, 2, 10, 10).is_none());
        }
        let high = point_from_logits(&[-f64::MAX, f64::MAX], 1, 2, 10, 10).unwrap();
        assert_eq!(high.confidence, 1.0);
        assert!((high.x - 7.5).abs() < 1e-6);
    }

    #[test]
    fn regions_use_strict_threshold_four_neighbors_and_best_mean() {
        let winner = best_region(&[0.5, 0.15, 0.45, 0.45], 4, 1).unwrap();
        assert_eq!((winner.cells, winner.mass), (1, 0.5));
        // Diagonal neighbors do not connect, even across a row boundary.
        let diagonal = point_from_logits(&[-900., 0., 0., -900.], 2, 2, 100, 100).unwrap();
        assert_eq!(diagonal.confidence, 0.5);
        assert!((diagonal.x - 75.).abs() < 1e-6 && (diagonal.y - 25.).abs() < 1e-6);
        let weights = [2.0_f64.ln(), 0., -900., -900.];
        let pair = point_from_logits(&weights, 2, 2, 120, 80).unwrap();
        assert!((pair.x - 50.).abs() < 1e-6 && (pair.y - 20.).abs() < 1e-6);
        assert!((pair.confidence - 1.0).abs() < 1e-12);
    }

    #[test]
    fn confidence_uses_whole_region_mass_until_it_covers_a_majority() {
        for (rows, columns) in [(2, 4), (4, 10), (10, 16), (16, 32)] {
            let n = rows * columns;
            for count in [1, 2, 4] {
                let mut raw = vec![(0.1 / (n - count) as f64).ln(); n];
                raw[..count].fill((0.9 / count as f64).ln());
                let found = point_from_logits(&raw, rows, columns, 100, 100).unwrap();
                assert!((found.confidence - 0.9).abs() < 1e-12);
            }
        }
        for (rows, columns) in [(1, 1), (1, 2), (2, 3), (16, 28)] {
            let raw = vec![0.; rows * columns];
            assert_eq!(
                point_from_logits(&raw, rows, columns, 30, 90)
                    .unwrap()
                    .confidence,
                0.
            );
        }
        let wide = [0., 0., 0., 0., 0., -90., -90., -90.];
        assert_eq!(
            point_from_logits(&wide, 2, 4, 100, 100).unwrap().confidence,
            0.
        );
    }

    #[test]
    fn crop_shifts_at_edges_and_never_includes_a_ruler() {
        assert_eq!(
            fine_box(5000., -40., 2048, 1280),
            Some([1600, 0, 2048, 448])
        );
        assert_eq!(fine_box(224.5, 225.5, 900, 900), Some([0, 2, 448, 450]));
        assert_eq!(fine_box(600., 30., 900, 400), Some([376, 0, 824, 400]));
        assert!(fine_box(f64::NAN, 1., 10, 10).is_none());
        // The first image is large only because of its rulers.
        let mut seen = Vec::new();
        let candidate = locate([512, 338], [448, 300], None, MIN_SCORE, |crop| {
            seen.push(crop);
            Some(if seen.len() == 1 {
                point(500., 330., 0.9)
            } else {
                point(440., 290., 0.42)
            })
        });
        assert_eq!(seen, [[0, 0, 512, 338], [0, 0, 448, 300]]);
        assert_eq!(candidate, Some(point(440., 290., 0.42)));
    }

    #[test]
    fn region_is_clipped_before_inference_and_offsets_apply_exactly_once() {
        let frame = [2048, 1280];
        let mut crops = Vec::new();
        let region = Some([600., 400., 1600., 1100.]);
        let result = locate(frame, frame, region, MIN_SCORE, |crop| {
            crops.push(crop);
            Some(if crops.len() == 1 {
                point(960., 640., MIN_SCORE)
            } else {
                point(10.5, 13.5, 0.42)
            })
        });
        assert_eq!(crops, [[600, 400, 1600, 1100], [1152, 652, 1600, 1100]]);
        assert_eq!(result, Some(point(1162., 666., 0.42)));

        let region = Some([-10., 50.5, 900., 162.]);
        let result = locate(frame, [448, 300], region, 0.5, |crop| {
            assert_eq!(crop, [0, 50, 448, 162]);
            Some(point(10., 20., 0.5))
        });
        assert_eq!(result, Some(point(10., 70., 0.5)));
    }

    #[test]
    fn invalid_inputs_and_low_scores_never_expose_a_coordinate() {
        let frame = [800, 600];
        for region in [
            [1., 2., 112., 200.],
            [200., 0., 1., 112.],
            [700., 0., 990., 200.],
            [0., 0., f64::NAN, 300.],
        ] {
            assert!(locate(frame, frame, Some(region), MIN_SCORE, |_| panic!()).is_none());
        }
        assert!(locate(frame, [801, 600], None, MIN_SCORE, |_| panic!()).is_none());
        assert!(locate(frame, frame, None, f64::NAN, |_| panic!()).is_none());
        let mut calls = 0;
        assert!(locate(frame, frame, None, MIN_SCORE, |_| {
            calls += 1;
            Some(point(100., 100., 0.05))
        })
        .is_none());
        assert_eq!(calls, 1);
        for fine in [None, Some(point(5., 5., 0.05)), Some(point(448., 10., 1.))] {
            let mut passes = [Some(point(250., 250., 0.9)), fine].into_iter();
            assert!(locate(frame, frame, None, MIN_SCORE, |_| passes.next().unwrap()).is_none());
            assert_eq!(passes.len(), 0);
        }
        for x in [400., 399.9, f64::NAN] {
            assert!(
                locate([448, 300], [400, 300], None, MIN_SCORE, |_| Some(point(
                    x, 100., 1.
                )))
                .is_none()
            );
        }
    }
}
