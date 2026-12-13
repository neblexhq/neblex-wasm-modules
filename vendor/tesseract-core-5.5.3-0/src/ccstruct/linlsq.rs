//! Port of ccstruct/linlsq.{h,cpp} — the weighted least-squares accumulator
//! the baseline, textline and image fitting all build on.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

/// `LLSQ` (linlsq.h:29) — the sums a least-squares line fit needs.
#[derive(Clone, Debug, Default)]
pub struct Llsq {
    /// `total_weight` — the number of elements or the sum of the weights.
    total_weight: f64,
    sigx: f64,
    sigy: f64,
    sigxx: f64,
    sigxy: f64,
    sigyy: f64,
}

impl Llsq {
    pub fn new() -> Self {
        Llsq::default()
    }

    /// `LLSQ::clear` (linlsq.cpp:34).
    pub fn clear(&mut self) {
        *self = Llsq::default();
    }

    /// `LLSQ::add(x, y)` (linlsq.cpp:49): an element with weight 1.
    pub fn add(&mut self, x: f64, y: f64) {
        self.total_weight += 1.0;
        self.sigx += x;
        self.sigy += y;
        self.sigxx += x * x;
        self.sigxy += x * y;
        self.sigyy += y * y;
    }

    /// `LLSQ::add(x, y, weight)` (linlsq.cpp:58).
    pub fn add_weighted(&mut self, x: f64, y: f64, weight: f64) {
        self.total_weight += weight;
        self.sigx += x * weight;
        self.sigy += y * weight;
        self.sigxx += x * x * weight;
        self.sigxy += x * y * weight;
        self.sigyy += y * y * weight;
    }

    /// `LLSQ::add(const LLSQ &other)` (linlsq.cpp:67).
    pub fn add_llsq(&mut self, other: &Llsq) {
        self.total_weight += other.total_weight;
        self.sigx += other.sigx;
        self.sigy += other.sigy;
        self.sigxx += other.sigxx;
        self.sigxy += other.sigxy;
        self.sigyy += other.sigyy;
    }

    /// `LLSQ::remove(x, y)` (linlsq.cpp:82): delete an element of weight 1.
    /// The C++ aborts when the accumulator is empty; the port leaves it as is.
    pub fn remove(&mut self, x: f64, y: f64) {
        if self.total_weight <= 0.0 {
            return;
        }
        self.total_weight -= 1.0;
        self.sigx -= x;
        self.sigy -= y;
        self.sigxx -= x * x;
        self.sigxy -= x * y;
        self.sigyy -= y * y;
    }

    /// `LLSQ::count` (linlsq.h:44).
    pub fn count(&self) -> i32 {
        (self.total_weight + 0.5) as i32
    }

    /// `LLSQ::covariance` (linlsq.h:76).
    pub fn covariance(&self) -> f64 {
        if self.total_weight > 0.0 {
            (self.sigxy - self.sigx * self.sigy / self.total_weight) / self.total_weight
        } else {
            0.0
        }
    }

    /// `LLSQ::x_variance` (linlsq.h:83).
    pub fn x_variance(&self) -> f64 {
        if self.total_weight > 0.0 {
            (self.sigxx - self.sigx * self.sigx / self.total_weight) / self.total_weight
        } else {
            0.0
        }
    }

    /// `LLSQ::y_variance` (linlsq.h:90).
    pub fn y_variance(&self) -> f64 {
        if self.total_weight > 0.0 {
            (self.sigyy - self.sigy * self.sigy / self.total_weight) / self.total_weight
        } else {
            0.0
        }
    }

    /// `LLSQ::m` (linlsq.cpp:100): the gradient of the line fit.
    pub fn m(&self) -> f64 {
        let covar = self.covariance();
        let x_var = self.x_variance();
        if x_var != 0.0 {
            covar / x_var
        } else {
            0.0 // Too little data.
        }
    }

    /// `LLSQ::c(m)` (linlsq.cpp:116): the constant of the line fit.
    pub fn c(&self, m: f64) -> f64 {
        if self.total_weight > 0.0 {
            (self.sigy - m * self.sigx) / self.total_weight
        } else {
            0.0
        }
    }

    /// `LLSQ::rms(m, c)` (linlsq.cpp:130): the rms error of the fit.
    pub fn rms(&self, m: f64, c: f64) -> f64 {
        if self.total_weight > 0.0 {
            let error = self.sigyy
                + m * (m * self.sigxx + 2.0 * (c * self.sigx - self.sigxy))
                + c * (self.total_weight * c - 2.0 * self.sigy);
            if error >= 0.0 {
                (error / self.total_weight).sqrt()
            } else {
                0.0
            }
        } else {
            0.0
        }
    }

    /// `LLSQ::pearson` (linlsq.cpp:152): the product moment correlation.
    pub fn pearson(&self) -> f64 {
        let covar = self.covariance();
        if covar != 0.0 {
            let var_product = self.x_variance() * self.y_variance();
            if var_product > 0.0 {
                return covar / var_product.sqrt();
            }
        }
        0.0
    }

    /// `LLSQ::mean_point` (linlsq.cpp:166): the x and y means.
    pub fn mean_point(&self) -> (f32, f32) {
        if self.total_weight > 0.0 {
            (
                (self.sigx / self.total_weight) as f32,
                (self.sigy / self.total_weight) as f32,
            )
        } else {
            (0.0, 0.0)
        }
    }

    /// `LLSQ::rms_orth` (linlsq.cpp:195): the rms error measured perpendicular
    /// from the line through the mean point in the given direction.
    pub fn rms_orth(&self, dir: (f32, f32)) -> f64 {
        // `!dir` in the C++ is the 90-degree rotation of the vector.
        let mut v = (-dir.1, dir.0);
        let len = (f64::from(v.0) * f64::from(v.0) + f64::from(v.1) * f64::from(v.1)).sqrt();
        if len > 0.0 {
            v = ((f64::from(v.0) / len) as f32, (f64::from(v.1) / len) as f32);
        }
        (self.x_variance() * f64::from(v.0) * f64::from(v.0)
            + 2.0 * self.covariance() * f64::from(v.0) * f64::from(v.1)
            + self.y_variance() * f64::from(v.1) * f64::from(v.1))
        .sqrt()
    }

    /// `LLSQ::vector_fit` (linlsq.cpp:250): the direction of the fitted line as
    /// a unit vector — the principal component, found by `atan2` as Pearson did.
    pub fn vector_fit(&self) -> (f32, f32) {
        let x_var = self.x_variance();
        let y_var = self.y_variance();
        let covar = self.covariance();
        let theta = 0.5 * (2.0 * covar).atan2(x_var - y_var);
        (theta.cos() as f32, theta.sin() as f32)
    }
}

/// `MedianOfCircularValues` (linlsq.h:117): the median of values that wrap at
/// `modulus`, working on the axis with the smaller variance so the wrap-around
/// point does not fool the median.
pub fn median_of_circular_values(modulus: i32, v: &mut [i32]) -> i32 {
    if v.is_empty() {
        return 0;
    }
    let halfrange = modulus / 2;
    let mut stats = Llsq::new();
    for &i in v.iter() {
        stats.add(f64::from(i), f64::from(i + halfrange));
    }
    let offset_needed = stats.y_variance() < stats.x_variance();
    if offset_needed {
        for i in v.iter_mut() {
            *i += halfrange;
        }
    }
    let median_index = v.len() / 2;
    v.sort_unstable();
    if offset_needed {
        for i in v.iter_mut() {
            *i -= halfrange;
        }
    }
    v[median_index]
}

/// `MedianOfCircularValues` (linlsq.h:117) for floats: the C++ template serves
/// both integers and floats, and the baseline code takes its angle and offset
/// medians through it.
pub fn median_of_circular_values_f64(modulus: f64, v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let halfrange = modulus / 2.0;
    let mut stats = Llsq::new();
    for &i in v.iter() {
        stats.add(i, i + halfrange);
    }
    let offset_needed = stats.y_variance() < stats.x_variance();
    if offset_needed {
        for i in v.iter_mut() {
            *i += halfrange;
        }
    }
    let median_index = v.len() / 2;
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    if offset_needed {
        for i in v.iter_mut() {
            *i -= halfrange;
        }
    }
    v[median_index]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_straight_line_fits_exactly() {
        let mut q = Llsq::new();
        for i in 0..10 {
            q.add(f64::from(i), 2.0 * f64::from(i) + 1.0);
        }
        assert_eq!(q.count(), 10);
        assert!((q.m() - 2.0).abs() < 1e-9, "gradient");
        assert!((q.c(q.m()) - 1.0).abs() < 1e-9, "constant");
        assert!(q.rms(q.m(), q.c(q.m())) < 1e-9, "exact fit");
        assert!((q.pearson() - 1.0).abs() < 1e-9, "perfect correlation");
    }

    #[test]
    fn removing_an_element_undoes_the_add() {
        let mut q = Llsq::new();
        q.add(1.0, 3.0);
        q.add(5.0, 11.0);
        let before = q.clone();
        q.remove(5.0, 11.0);
        assert_eq!(q.count(), 1);
        assert_eq!(q.mean_point(), (1.0, 3.0));
        let mut again = q.clone();
        again.add(5.0, 11.0);
        assert!((again.m() - before.m()).abs() < 1e-12);
    }

    #[test]
    fn the_vector_fit_finds_a_diagonal() {
        let mut q = Llsq::new();
        for i in 0..10 {
            q.add(f64::from(i), f64::from(i));
        }
        let (vx, vy) = q.vector_fit();
        // 45 degrees: both components equal in magnitude.
        assert!((vx.abs() - vy.abs()).abs() < 1e-6, "diagonal direction");
        // The perpendicular rms is zero for a perfect line.
        assert!(q.rms_orth(q.vector_fit()) < 1e-6);
    }

    #[test]
    fn circular_values_take_the_plain_median() {
        // The C++ offsets the values by half the modulus when the shifted axis
        // has the smaller variance — but the shift is a translation, so both
        // variances are equal and that branch never fires. The median is then
        // the plain one, which the port reproduces.
        let mut v = vec![1, 2, 3, 4, 5];
        assert_eq!(median_of_circular_values(360, &mut v), 3);
        let mut wrapped = vec![350, 355, 358, 2, 5];
        assert_eq!(median_of_circular_values(360, &mut wrapped), 350);
    }

    // ---------------------------------------------------------------------
    // Upstream `unittest/linlsq_test.cc` (`LLSQTest`), ported. Its helpers
    // `ExpectCorrectLine` / `ExpectCorrectVector` compare against the same
    // `m` / `c` / `rms` / `pearson` / `mean_point` / `vector_fit` accessors.
    // ---------------------------------------------------------------------

    fn expect_correct_line(q: &Llsq, m: f64, c: f64, rms: f64, pearson: f64, tol: f64) {
        assert!((q.m() - m).abs() < tol, "m {} vs {m}", q.m());
        assert!((q.c(q.m()) - c).abs() < tol, "c {} vs {c}", q.c(q.m()));
        assert!(
            (q.rms(q.m(), q.c(q.m())) - rms).abs() < tol,
            "rms {} vs {rms}",
            q.rms(q.m(), q.c(q.m()))
        );
        assert!((q.pearson() - pearson).abs() < tol, "pearson");
    }

    fn expect_correct_vector(q: &Llsq, mean: (f32, f32), vector: (f32, f32), tol: f32) {
        let (mx, my) = q.mean_point();
        let (vx, vy) = q.vector_fit();
        assert!(
            (mx - mean.0).abs() < tol && (my - mean.1).abs() < tol,
            "mean"
        );
        assert!(
            (vx - vector.0).abs() < tol && (vy - vector.1).abs() < tol,
            "vector ({vx},{vy}) vs {vector:?}"
        );
    }

    /// `TEST_F(LLSQTest, BasicLines)` — a perfect fit, then a point that pulls
    /// the line, then the same point again with weight 10.
    #[test]
    fn upstream_basic_lines() {
        let mut q = Llsq::new();
        q.add(1.0, 1.0);
        q.add(2.0, 2.0);
        expect_correct_line(&q, 1.0, 0.0, 0.0, 1.0, 1e-6);
        let half_root_2 = (2.0f64).sqrt() / 2.0;
        expect_correct_vector(
            &q,
            (1.5, 1.5),
            (half_root_2 as f32, half_root_2 as f32),
            1e-6,
        );
        q.remove(2.0, 2.0);
        q.add(1.0, 2.0);
        q.add(10.0, 1.0);
        q.add(-8.0, 1.0);
        // The point at (1,2) pulls the result 0.25 away from a horizontal line,
        // with rms error 0.433.
        expect_correct_line(&q, 0.0, 1.25, 0.433, 0.0, 1e-2);
        expect_correct_vector(&q, (1.0, 1.25), (1.0, 0.0), 1e-3);
        q.add_weighted(1.0, 2.0, 10.0);
        // With a heavy weight the point pulls the line nearer.
        expect_correct_line(&q, 0.0, 1.786, 0.41, 0.0, 1e-2);
        expect_correct_vector(&q, (1.0, 1.786), (1.0, 0.0), 1e-3);
    }

    /// `TEST_F(LLSQTest, Vectors)` — the principal direction of a vertical
    /// spread is (0, 1) and stays so when symmetric pairs are added.
    #[test]
    fn upstream_vectors() {
        let mut q = Llsq::new();
        q.add(1.0, 1.0);
        q.add(1.0, -1.0);
        expect_correct_vector(&q, (1.0, 0.0), (0.0, 1.0), 1e-6);
        q.add(0.9, -2.0);
        q.add(1.1, -3.0);
        q.add(0.9, 2.0);
        q.add(1.10001, 3.0);
        expect_correct_vector(&q, (1.0, 0.0), (0.0, 1.0), 1e-3);
    }

    /// `TEST_F(LLSQTest, RmsOrthWorksAsIntended)` — `rms_orth` really is
    /// `sqrt(sum(!nvec * (x_i - x_avg))^2 / n)`.
    #[test]
    fn upstream_rms_orth_works_as_intended() {
        let pts: [(f32, f32); 5] = [
            (0.56, 0.95),
            (0.09, 0.09),
            (0.13, 0.77),
            (0.16, 0.83),
            (0.45, 0.79),
        ];
        for orth in [(1.0f32, 0.0f32), (1.0, 1.0), (1.0, 2.0), (2.0, 1.0)] {
            let mut q = Llsq::new();
            let xavg = {
                let (sx, sy) = pts
                    .iter()
                    .fold((0.0f32, 0.0f32), |(ax, ay), p| (ax + p.0, ay + p.1));
                (sx / pts.len() as f32, sy / pts.len() as f32)
            };
            // `!orth` then normalise.
            let (mut nx, mut ny) = (-orth.1, orth.0);
            let len = ((nx * nx + ny * ny) as f64).sqrt() as f32;
            nx /= len;
            ny /= len;
            let mut expected = 0.0f64;
            for p in &pts {
                q.add(f64::from(p.0), f64::from(p.1));
                let dot = f64::from(nx * (p.0 - xavg.0) + ny * (p.1 - xavg.1));
                expected += dot * dot;
            }
            expected /= pts.len() as f64;
            expected = expected.sqrt();
            assert!(
                (expected - q.rms_orth(orth)).abs() < 0.0001,
                "orth {orth:?}: {expected} vs {}",
                q.rms_orth(orth)
            );
        }
    }
}
