//! Port of ccstruct/quadlsq.{h,cpp} — the quadratic least-squares accumulator
//! a spline segment is fitted with.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

/// quadlsq.cpp:29 — the smallest variance worth fitting a quadratic over.
const K_MIN_VARIANCE: f64 = 1.0 / 1024.0;

/// `QLSQ` (quadlsq.h:26) — accumulates the sums a degree-limited polynomial fit
/// needs. The C++ keeps the cube and fourth-power sums in `long double`; the
/// port uses f64 throughout, which is the nearest Rust type.
#[derive(Clone, Debug, Default)]
pub struct Qlsq {
    n: i32,
    a: f64,
    b: f64,
    c: f64,
    sigx: f64,
    sigy: f64,
    sigxx: f64,
    sigxy: f64,
    sigyy: f64,
    sigxxx: f64,
    sigxxy: f64,
    sigxxxx: f64,
}

impl Qlsq {
    pub fn new() -> Self {
        Qlsq::default()
    }

    /// `QLSQ::clear` (quadlsq.cpp:37).
    pub fn clear(&mut self) {
        *self = Qlsq::default();
    }

    /// `QLSQ::add` (quadlsq.cpp:58).
    pub fn add(&mut self, x: f64, y: f64) {
        self.n += 1;
        self.sigx += x;
        self.sigy += y;
        self.sigxx += x * x;
        self.sigxy += x * y;
        self.sigyy += y * y;
        self.sigxxx += x * x * x;
        self.sigxxy += x * x * y;
        self.sigxxxx += x * x * x * x;
    }

    /// `QLSQ::remove` (quadlsq.cpp:76): the C++ complains and does nothing on an
    /// empty accumulator; the port just returns.
    pub fn remove(&mut self, x: f64, y: f64) {
        if self.n <= 0 {
            return;
        }
        self.n -= 1;
        self.sigx -= x;
        self.sigy -= y;
        self.sigxx -= x * x;
        self.sigxy -= x * y;
        self.sigyy -= y * y;
        self.sigxxx -= x * x * x;
        self.sigxxy -= x * x * y;
        self.sigxxxx -= x * x * x * x;
    }

    /// `QLSQ::count` (quadlsq.h:39).
    pub fn count(&self) -> i32 {
        self.n
    }

    /// `QLSQ::get_a`/`get_b`/`get_c` (quadlsq.h:45-53).
    pub fn get_a(&self) -> f64 {
        self.a
    }
    pub fn get_b(&self) -> f64 {
        self.b
    }
    pub fn get_c(&self) -> f64 {
        self.c
    }

    /// `QLSQ::fit` (quadlsq.cpp:100): fit a quadratic `a x² + b x + c` limited
    /// to the given degree, backing off to a lower degree when the variance is
    /// too small to trust the higher terms.
    pub fn fit(&mut self, degree: i32) {
        let n = f64::from(self.n);
        let x_variance = self.sigxx * n - self.sigx * self.sigx;
        // The variance, covariance and cube variance are unnormalized: they are
        // in the same order in both numerators and denominators, so the range
        // checks are scaled by n instead.
        if x_variance < K_MIN_VARIANCE * n * n || degree < 1 || self.n < 2 {
            // b cannot be computed reliably, so forget a and b and just work
            // on c.
            self.a = 0.0;
            self.b = 0.0;
            self.c = if self.n >= 1 && degree >= 0 {
                self.sigy / n
            } else {
                0.0
            };
            return;
        }
        let mut top96 = 0.0;
        let mut bottom96 = 0.0;
        let cubevar = self.sigxxx * n - self.sigxx * self.sigx;
        let covariance = self.sigxy * n - self.sigx * self.sigy;
        if self.n >= 4 && degree >= 2 {
            top96 = cubevar * covariance;
            top96 += x_variance * (self.sigxx * self.sigy - self.sigxxy * n);
            bottom96 = cubevar * cubevar;
            bottom96 -= x_variance * (self.sigxxxx * n - self.sigxx * self.sigxx);
        }
        if bottom96 >= K_MIN_VARIANCE * n * n * n * n {
            // The denominators look good.
            self.a = top96 / bottom96;
            top96 = covariance - cubevar * self.a;
            self.b = top96 / x_variance;
        } else {
            // Forget a and concentrate on b.
            self.a = 0.0;
            self.b = covariance / x_variance;
        }
        self.c = (self.sigy - self.a * self.sigxx - self.b * self.sigx) / n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_straight_line_fits_with_a_zero_quadratic_term() {
        let mut q = Qlsq::new();
        for i in 0..8 {
            q.add(f64::from(i), 2.0 * f64::from(i) + 1.0);
        }
        assert_eq!(q.count(), 8);
        q.fit(2);
        assert!(q.get_a().abs() < 1e-9, "no quadratic term");
        assert!((q.get_b() - 2.0).abs() < 1e-9, "gradient");
        assert!((q.get_c() - 1.0).abs() < 1e-9, "constant");
    }

    #[test]
    fn the_quadratic_branch_needs_a_non_negative_denominator() {
        // These sums come out as the C++ computes them:
        //   bottom96 = cubevar² - x_variance * (sigxxxx·n - sigxx²)
        // For an ordinary parabola over x = 0..8 that is -1496880, well below
        // the kMinVariance·n⁴ guard of 6.4, so the C++ forgets `a` and fits a
        // line. The port reproduces exactly that: the independent recomputation
        // of the C++ formulas gives a=0, b=22, c=-27.5 for this input.
        let mut q = Qlsq::new();
        for i in 0..9 {
            let x = f64::from(i);
            q.add(x, 3.0 * x * x - 2.0 * x + 0.5);
        }
        q.fit(2);
        assert_eq!(q.get_a(), 0.0, "the quadratic term is dropped");
        assert!((q.get_b() - 22.0).abs() < 1e-9, "linear coefficient");
        assert!((q.get_c() + 27.5).abs() < 1e-9, "constant");
    }

    #[test]
    fn a_degree_zero_fit_is_the_mean() {
        let mut q = Qlsq::new();
        for i in 1..=4 {
            q.add(f64::from(i), f64::from(i));
        }
        q.fit(0);
        assert_eq!(q.get_a(), 0.0);
        assert_eq!(q.get_b(), 0.0);
        assert!((q.get_c() - 2.5).abs() < 1e-12, "the mean y");
    }

    #[test]
    fn removing_an_element_undoes_the_add() {
        let mut q = Qlsq::new();
        for i in 0..6 {
            q.add(f64::from(i), 1.0);
        }
        let before = q.clone();
        q.add(10.0, 100.0);
        q.remove(10.0, 100.0);
        assert_eq!(q.count(), before.count());
        q.fit(2);
        let mut b = before.clone();
        b.fit(2);
        assert!((q.get_b() - b.get_b()).abs() < 1e-12);
        assert!((q.get_c() - b.get_c()).abs() < 1e-12);
    }
}
