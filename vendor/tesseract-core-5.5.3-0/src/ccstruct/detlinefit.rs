// Port of ccstruct/detlinefit.{h,cpp} — deterministic least-median-squares
// line fitting. Every candidate line is formed by a pair drawn from the
// first/last `kNumEndPoints` points; the evaluation metric is the squared
// upper-quartile cross-product distance, replaced by a misfit count once
// enough points exist. Transcribed arithmetic for arithmetic for the Fit path.
//
// Coordinate ops follow points.h: `%` is the SCALAR (dot) product,
// `*` is the CROSS product, `sqlength()` is the self dot product.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

/// detlinefit.cpp constants.
const K_NUM_END_POINTS: i32 = 3;
const K_MIN_POINTS_FOR_ERROR_COUNT: usize = 16;
/// `const int kMaxRealDistance = 2.0;` — truncated to int 2 by C++.
const K_MAX_REAL_DISTANCE: f64 = 2.0;

/// One added sample: ICOORD point + half-width guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DetLineFitPoint {
    pub x: i32,
    pub y: i32,
    pub halfwidth: i32,
}

/// Scalar (dot) product — tesseract's `%`.
#[inline]
fn dot(ax: i32, ay: i32, bx: i32, by: i32) -> i32 {
    ax * bx + ay * by
}

/// Cross product — tesseract's `*`.
#[inline]
fn cross(ax: i32, ay: i32, bx: i32, by: i32) -> i32 {
    ax * by - ay * bx
}

/// `IntCastRounded(sqrt(v))` = floor(v.sqrt() + 0.5).
#[inline]
fn int_sqrt_round(v: f64) -> i32 {
    (v.sqrt() + 0.5).floor() as i32
}

/// FCOORD (points.h): a float direction/point vector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FCoord {
    pub x: f32,
    pub y: f32,
}

impl FCoord {
    pub fn new(x: f32, y: f32) -> Self {
        FCoord { x, y }
    }

    /// `sqlength()` — the self dot product.
    pub fn sqlength(&self) -> f32 {
        self.x * self.x + self.y * self.y
    }
}

/// Order the stored distances the way C++ `std::pair<double, ICOORD>`
/// compares: key first, then the point.
fn dist_order(a: &(f64, DetLineFitPoint), b: &(f64, DetLineFitPoint)) -> std::cmp::Ordering {
    a.0.partial_cmp(&b.0)
        .unwrap_or(std::cmp::Ordering::Equal)
        .then(a.1.x.cmp(&b.1.x))
        .then(a.1.y.cmp(&b.1.y))
}

#[derive(Clone, Debug)]
pub struct DetLineFit {
    pts: Vec<DetLineFitPoint>,
    /// (signed cross-product distance, point). Rebuilt by
    /// `compute_distances` for every candidate line.
    distances: Vec<(f64, DetLineFitPoint)>,
    /// `square_length_`: sqlength of the last fitted line vector.
    square_length: f64,
}

impl Default for DetLineFit {
    fn default() -> Self {
        Self::new()
    }
}

impl DetLineFit {
    pub fn new() -> Self {
        DetLineFit {
            pts: Vec::new(),
            distances: Vec::new(),
            square_length: 0.0,
        }
    }

    pub fn clear(&mut self) {
        self.pts.clear();
        self.distances.clear();
    }

    pub fn add(&mut self, pt: (i32, i32)) {
        self.pts.push(DetLineFitPoint {
            x: pt.0,
            y: pt.1,
            halfwidth: 0,
        });
    }

    /// `Add(pt, halfwidth)`: overlaps the previous point → the more
    /// distant one is ignored in the distance computation (diacritics).
    pub fn add_with_halfwidth(&mut self, pt: (i32, i32), halfwidth: i32) {
        self.pts.push(DetLineFitPoint {
            x: pt.0,
            y: pt.1,
            halfwidth,
        });
    }

    pub fn len(&self) -> usize {
        self.pts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pts.is_empty()
    }

    /// `Fit(skip_first, skip_last, &pt1, &pt2)` — returns (pt1, pt2, error)
    /// where error is the TRUE distance (sqrt of the metric) when positive.
    pub fn fit(&mut self, skip_first: i32, skip_last: i32) -> ((i32, i32), (i32, i32), f64) {
        if self.pts.is_empty() {
            return ((0, 0), (0, 0), 0.0);
        }
        let pt_count = self.pts.len() as i32;
        let mut skip_first = skip_first;
        if skip_first >= pt_count {
            skip_first = pt_count - 1;
        }
        let end_i = (skip_first + K_NUM_END_POINTS).min(pt_count);
        let starts: Vec<i32> = (skip_first..end_i).collect();

        let mut skip_last = skip_last;
        if skip_last >= pt_count {
            skip_last = pt_count - 1;
        }
        let end_i = (pt_count - K_NUM_END_POINTS - skip_last).max(0);
        let ends: Vec<i32> = (end_i..=(pt_count - 1 - skip_last)).rev().collect();

        // 1 or 2 points: just take the end points.
        if pt_count <= 2 {
            let s = self.pts[starts[0] as usize];
            let e = if pt_count > 1 {
                self.pts[ends[0] as usize]
            } else {
                s
            };
            return ((s.x, s.y), (e.x, e.y), 0.0);
        }

        let mut best_uq = -1.0f64;
        let mut pt1 = (0i32, 0i32);
        let mut pt2 = (0i32, 0i32);
        for &i in &starts {
            let start = self.pts[i as usize];
            for &j in &ends {
                let end = self.pts[j as usize];
                if start.x != end.x || start.y != end.y {
                    self.compute_distances(start, end);
                    let dist = self.evaluate_line_fit();
                    if dist < best_uq || best_uq < 0.0 {
                        best_uq = dist;
                        pt1 = (start.x, start.y);
                        pt2 = (end.x, end.y);
                    }
                }
            }
        }
        (
            pt1,
            pt2,
            if best_uq > 0.0 {
                best_uq.sqrt()
            } else {
                best_uq
            },
        )
    }

    /// Backwards-compatible `Fit(float*, float*)`: y = m x + c.
    pub fn fit_gradient(&mut self) -> (f32, f32, f64) {
        let ((x1, y1), (x2, y2), error) = self.fit(0, 0);
        if x2 != x1 {
            let m = (y2 - y1) as f32 / (x2 - x1) as f32;
            let c = y1 as f32 - m * x1 as f32;
            (m, c, error)
        } else {
            (0.0f32, 0.0f32, error)
        }
    }

    /// `ConstrainedFit(direction, min_dist, max_dist)` (detlinefit.cpp:133) —
    /// the point with the median cross-product against `direction` among
    /// those inside the distance range; returns (line_pt, error), distances
    /// centred on the fitted point. Float arithmetic, like the C++.
    pub fn constrained_fit(
        &mut self,
        direction: FCoord,
        min_dist: f64,
        max_dist: f64,
    ) -> ((i32, i32), f64) {
        self.compute_constrained_distances(direction, min_dist, max_dist);
        if self.pts.is_empty() || self.distances.is_empty() {
            return ((0, 0), 0.0);
        }
        let median_index = self.distances.len() / 2;
        // nth_element under the pair comparator == the sorted element there.
        self.distances.sort_by(dist_order);
        let line_pt = self.distances[median_index].1;
        // Centre the distances on the fitted point (direction × line_pt).
        let dist_origin = f64::from(direction.x) * f64::from(line_pt.y)
            - f64::from(direction.y) * f64::from(line_pt.x);
        for d in self.distances.iter_mut() {
            d.0 -= dist_origin;
        }
        ((line_pt.x, line_pt.y), self.evaluate_line_fit().sqrt())
    }

    /// `DetLineFit::SufficientPointsForIndependentFit` (detlinefit.cpp:168): the
    /// fit had enough well-spread points to be trusted on its own. The C++
    /// compares the distance count against kMinPointsForErrorCount.
    pub fn sufficient_points_for_independent_fit(&self) -> bool {
        // detlinefit.cpp:36.
        const K_MIN_POINTS_FOR_ERROR_COUNT: usize = 16;
        self.distances.len() >= K_MIN_POINTS_FOR_ERROR_COUNT
    }

    /// `ConstrainedFit(double m, float *c)` — the gradient form
    /// `fit_parallel_lms` uses; returns (c, error).
    pub fn constrained_fit_gradient(&mut self, m: f64) -> (f32, f64) {
        if self.pts.is_empty() {
            return (0.0, 0.0);
        }
        let cos = 1.0 / (1.0 + m * m).sqrt();
        let direction = FCoord::new(cos as f32, (m * cos) as f32);
        // C++ passes ±FLT_MAX; ±f64::MAX filters identically.
        let (line_pt, error) = self.constrained_fit(direction, -f64::MAX, f64::MAX);
        let c = (f64::from(line_pt.1) - f64::from(line_pt.0) * m) as f32;
        (c, error)
    }

    /// `ComputeConstrainedDistances` (detlinefit.cpp:291): the cross-product
    /// distances against `direction` — FCOORD's `operator*` is the cross
    /// product, `x1*y2 - y1*x2` (points.h:286; `%` is the scalar product) —
    /// keeping only those inside [min_dist, max_dist].
    fn compute_constrained_distances(&mut self, direction: FCoord, min_dist: f64, max_dist: f64) {
        self.distances.clear();
        self.square_length = f64::from(direction.sqlength());
        for pt in &self.pts {
            // |direction||pt|sin(angle between) — the cross product.
            let dist =
                f64::from(direction.x) * f64::from(pt.y) - f64::from(direction.y) * f64::from(pt.x);
            if min_dist <= dist && dist <= max_dist {
                self.distances.push((dist, *pt));
            }
        }
    }

    /// `ComputeDistances`: signed cross products vs. the line start→end,
    /// skipping points that overlap the previous one by half a width and
    /// are FURTHER from the line.
    fn compute_distances(&mut self, start: DetLineFitPoint, end: DetLineFitPoint) {
        self.distances.clear();
        let lvx = end.x - start.x;
        let lvy = end.y - start.y;
        self.square_length = dot(lvx, lvy, lvx, lvy) as f64;
        let line_length = int_sqrt_round(self.square_length);
        let mut prev_abs_dist = 0i32;
        let mut prev_dot = 0i32;
        for i in 0..self.pts.len() {
            let pt = self.pts[i];
            let pvx = pt.x - start.x;
            let pvy = pt.y - start.y;
            let d = dot(lvx, lvy, pvx, pvy);
            // Compute |line_vector||pt_vector|sin(angle between)
            let dist = cross(lvx, lvy, pvx, pvy);
            let abs_dist = if dist < 0 { -dist } else { dist };
            if abs_dist > prev_abs_dist && i > 0 {
                // Ignore this point if it overlaps the previous one.
                let separation = (d - prev_dot).abs();
                if separation < line_length * pt.halfwidth
                    || separation < line_length * self.pts[i - 1].halfwidth
                {
                    continue;
                }
            }
            self.distances.push((dist as f64, pt));
            prev_abs_dist = abs_dist;
            prev_dot = d;
        }
    }

    /// `EvaluateLineFit`: upper quartile error, optionally replaced by the
    /// misfit count for large point sets with a bad fit.
    fn evaluate_line_fit(&mut self) -> f64 {
        let mut dist = self.compute_upper_quartile_error();
        if self.distances.len() >= K_MIN_POINTS_FOR_ERROR_COUNT
            && dist > K_MAX_REAL_DISTANCE * K_MAX_REAL_DISTANCE
        {
            let threshold = K_MAX_REAL_DISTANCE * self.square_length.sqrt();
            dist = self.number_of_misfitted_points(threshold) as f64;
        }
        dist
    }

    /// `ComputeUpperQuartileError`: absolutizes every stored distance (in
    /// place, as C++ does) and returns the squared upper-quartile value.
    fn compute_upper_quartile_error(&mut self) -> f64 {
        let num_errors = self.distances.len();
        if num_errors == 0 {
            return 0.0;
        }
        for (k, _) in self.distances.iter_mut() {
            if *k < 0.0 {
                *k = -*k;
            }
        }
        // nth_element(index) → order statistic; a sorted copy suffices.
        let index = 3 * num_errors / 4;
        let mut keys: Vec<f64> = self.distances.iter().map(|(k, _)| *k).collect();
        keys.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let dist = keys[index];
        // True distance is sqrt(dist²/square_length) — keep it squared.
        if self.square_length > 0.0 {
            dist * dist / self.square_length
        } else {
            0.0
        }
    }

    /// `NumberOfMisfittedPoints`: distances were already absolutized by
    /// `compute_upper_quartile_error` (C++ relies on the same ordering).
    fn number_of_misfitted_points(&self, threshold: f64) -> usize {
        self.distances
            .iter()
            .filter(|(k, _)| *k > threshold)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_returns_origin() {
        let mut f = DetLineFit::new();
        assert_eq!(f.fit(0, 0), ((0, 0), (0, 0), 0.0));
    }

    #[test]
    fn two_points_take_the_line_through_them() {
        let mut f = DetLineFit::new();
        f.add((10, 3));
        f.add((1, 20));
        let (p1, p2, err) = f.fit(0, 0);
        assert_eq!(p1, (10, 3)); // starts[0]
        assert_eq!(p2, (1, 20)); // ends[0]
        assert_eq!(err, 0.0);
    }

    #[test]
    fn collinear_perfect_fit() {
        let mut f = DetLineFit::new();
        for i in 0..10 {
            f.add((i * 7, i * 14));
        }
        let (p1, p2, err) = f.fit(0, 0);
        assert_eq!(p1, (0, 0));
        assert_eq!(p2, (63, 126));
        assert_eq!(err, 0.0);
    }

    #[test]
    fn one_outlier_yields_quartile_error() {
        // line y = x with a single point at 10 above:
        // upper quartile of 100 distances (one at 10*sqrt2) → that point
        let mut f = DetLineFit::new();
        for i in 0..99 {
            f.add((i, i));
        }
        f.add((50, 60));
        let (p1, p2, err) = f.fit(0, 0);
        assert_eq!(p1, (0, 0));
        assert_eq!(p2, (98, 98));
        // 100 points, index 75: distances are mostly 0 (on-line)
        assert_eq!(err, 0.0); // the 3/4-quantile is still 0 → clean fit
    }

    #[test]
    fn halfwidth_skips_further_overlapping_point() {
        // (0,0) wide, (2, 100) far → the far point dropped: fit stays (0,0)-(4,0)
        let mut f = DetLineFit::new();
        f.add((0, 0));
        f.add_with_halfwidth((2, 0), 10); // dot of diacritic: on line
        f.add((2, 100)); // far, overlaps pt 1 (|separation|=dot 2*… small)
        f.add((4, 0));
        let (p1, p2, _err) = f.fit(0, 0);
        assert_eq!(p1, (0, 0));
        assert_eq!(p2, (4, 0));
    }

    #[test]
    fn gradient_fit_matches_slope() {
        let mut f = DetLineFit::new();
        for i in 0..20 {
            f.add((i, 2 * i));
        }
        let (m, c, _err) = f.fit_gradient();
        assert!((m - 2.0).abs() < 1e-6, "m={m}");
        assert!(c.abs() < 1e-3, "c={c}");
    }

    #[test]
    fn constrained_fit_flat_line_takes_the_median_point() {
        // Bottoms at y = 50, x = 0/10/20; gradient 0 → c is the median y.
        let mut f = DetLineFit::new();
        f.add((0, 50));
        f.add((10, 50));
        f.add((20, 50));
        let (c, err) = f.constrained_fit_gradient(0.0);
        assert!((c - 50.0).abs() < 1e-4, "c={c}");
        assert!(err.abs() < 1e-6, "err={err}");
    }

    #[test]
    fn constrained_fit_sloped_line_recovers_the_offset() {
        // Points on y = 20 + 0.5x with the matching gradient: the fit is
        // exact, so the intercept is 20 and the error 0. (Even x keeps the
        // integer arithmetic exact.)
        let mut f = DetLineFit::new();
        for i in 0..10 {
            let x = i * 2;
            f.add((x, 20 + x / 2));
        }
        let (c, err) = f.constrained_fit_gradient(0.5);
        assert!((c - 20.0).abs() < 1e-3, "c={c}");
        assert!(err < 1e-4, "err={err}");

        // The explicit direction form returns a point ON the line, and the
        // distances are centred on it, so the error is still ~0.
        let mut g = DetLineFit::new();
        for i in 0..10 {
            let x = i * 2;
            g.add((x, 20 + x / 2));
        }
        let cos = 1.0f32 / 1.25f32.sqrt();
        let (pt, err) = g.constrained_fit(FCoord::new(cos, 0.5 * cos), -1e9, 1e9);
        assert!(
            (pt.1 as f64 - (20.0 + 0.5 * pt.0 as f64)).abs() < 1e-6,
            "pt={pt:?}"
        );
        assert!(err < 1e-4, "err={err}");
    }
}
