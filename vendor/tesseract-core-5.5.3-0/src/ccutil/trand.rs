// Port of ccutil/helpers.h TRand + IntCastRounded — the LCG that pads
// out-of-image regions in the LSTM input layer. Must match bit-exactly:
// padded pixels feed the network directly.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

/// Knuth LCG: seed*6364136223846793005 + 1442695040888963407.
#[derive(Clone, Debug)]
pub struct TRand {
    seed: u64,
}

impl Default for TRand {
    fn default() -> Self {
        TRand { seed: 1 }
    }
}

impl TRand {
    pub fn set_seed(&mut self, seed: u64) {
        self.seed = seed;
    }

    fn iterate(&mut self) {
        self.seed = self
            .seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
    }

    /// 0..=INT32_MAX.
    pub fn int_rand(&mut self) -> i32 {
        self.iterate();
        (self.seed >> 33) as i32
    }

    /// f64 in [-range, range] (C++ double arithmetic, keep it faithful).
    pub fn signed_rand(&mut self, range: f64) -> f64 {
        range * 2.0 * self.int_rand() as f64 / i32::MAX as f64 - range
    }

    #[allow(dead_code)]
    pub fn unsigned_rand(&mut self, range: f64) -> f64 {
        range * self.int_rand() as f64 / i32::MAX as f64
    }
}

/// IntCastRounded(float/double): round-half-away-from-zero via the C++
/// `x>=0 ? int(x+0.5) : -int(-x+0.5)` pattern.
#[inline]
pub fn int_cast_rounded(x: f64) -> i32 {
    if x >= 0.0 {
        (x + 0.5) as i32
    } else {
        -(-x + 0.5) as i32
    }
}

/// `IntCastRounded(float)` — the C++ float overload. The addition is done in
/// `f32`, which differs from the `f64` overload exactly at `.5` boundaries
/// after a `float * int` product. Quantization sites in `NetworkIO` use the
/// float overload in C++, so parity needs this variant.
#[inline]
pub fn int_cast_rounded_f32(x: f32) -> i32 {
    if x >= 0.0 {
        (x + 0.5) as i32
    } else {
        -(-x + 0.5) as i32
    }
}

#[inline]
pub fn clip_to_range<T: PartialOrd>(x: T, lo: T, hi: T) -> T {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_product_rounding_matches_cpp() {
        // C++ computes the product in float then rounds; the old port
        // promoted to f64 first. Here the f32 product is exactly 0.5 (rounds
        // up) while the f64 product is just below it (rounds down) — a
        // one-value divergence that used to cascade through the LSTM.
        let x: f32 = 0.003_937_008;
        let f32_scaled = x * 127.0f32;
        let f64_scaled = x as f64 * 127.0;
        assert_eq!(f32_scaled, 0.5);
        assert_eq!(int_cast_rounded_f32(f32_scaled), 1);
        assert_eq!(int_cast_rounded(f64_scaled), 0);
        assert_eq!(int_cast_rounded_f32(-f32_scaled), -1);
    }

    #[test]
    fn lcg_matches_reference_stream() {
        // C++: seed=1 → first iterate = 1*6364136223846793005+1442695040888963407
        let mut r = TRand::default();
        let v = r.int_rand();
        assert!(v >= 0); // int_rand returns seed>>33, i32::MAX is the upper bound
        let expect = {
            let s = 1u64
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 33) as i32
        };
        assert_eq!(v, expect);
    }

    #[test]
    fn int_cast_rounding_mode() {
        assert_eq!(int_cast_rounded(2.5), 3);
        assert_eq!(int_cast_rounded(-2.5), -3);
        assert_eq!(int_cast_rounded(-0.4), 0);
    }

    #[test]
    fn seed_reset_reproduces() {
        let mut a = TRand::default();
        a.set_seed(0);
        let mut b = TRand::default();
        b.set_seed(0);
        for _ in 0..10 {
            assert_eq!(a.int_rand(), b.int_rand());
        }
    }
}
