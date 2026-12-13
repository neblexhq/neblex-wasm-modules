// Port of src/lstm/functions.h + functions.cpp — activation non-linearities
// backed by the same 4096-entry f32 lookup tables the C++ build ships
// (extracted bit-exactly into assets/*.bin; see tools note in M1 plan).
//
// IMPORTANT for parity: the C++ tables hold doubles in source but are
// stored as TFloat (== float under FAST_FLOAT), so we embed the f32
// rounding of each entry. Linear interpolation matches C++ expression order.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

pub type TFloat = f32;

const K_TABLE_SIZE: usize = 4096;
const K_SCALE_FACTOR: TFloat = 256.0;

/// Generated from tesseract/src/lstm/functions.cpp (see generate_lut.py).
static TANH_TABLE: &[u8; K_TABLE_SIZE * 4] = include_bytes!("assets/tanhtable.bin");
static LOGISTIC_TABLE: &[u8; K_TABLE_SIZE * 4] = include_bytes!("assets/logistictable.bin");

/// The tables decoded once (the same f32 bit patterns `from_le_bytes`
/// reads); decoding 4 bytes per lookup showed up in the LSTM profile.
fn decoded(bytes: &[u8; K_TABLE_SIZE * 4]) -> Box<[TFloat; K_TABLE_SIZE]> {
    let mut t = Box::new([0.0 as TFloat; K_TABLE_SIZE]);
    for (i, v) in t.iter_mut().enumerate() {
        *v = f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
    }
    t
}
static TANH_F: std::sync::LazyLock<Box<[TFloat; K_TABLE_SIZE]>> =
    std::sync::LazyLock::new(|| decoded(TANH_TABLE));
static LOGISTIC_F: std::sync::LazyLock<Box<[TFloat; K_TABLE_SIZE]>> =
    std::sync::LazyLock::new(|| decoded(LOGISTIC_TABLE));

#[inline]
fn table_entry(table: &[TFloat; K_TABLE_SIZE], index: usize) -> TFloat {
    table[index]
}

/// `Tanh(x)` — LUT + linear interpolation, with the C++ sign fold.
pub fn tanh(x: TFloat) -> TFloat {
    if x < 0.0 {
        return -tanh(-x);
    }
    let x = x * K_SCALE_FACTOR;
    let index = x as usize;
    if index >= K_TABLE_SIZE - 1 {
        return 1.0;
    }
    let t0 = table_entry(&TANH_F, index);
    let t1 = table_entry(&TANH_F, index + 1);
    t0 + (t1 - t0) * (x - index as TFloat)
}

/// `Logistic(x)` — LUT + linear interpolation, with the C++ sign fold.
pub fn logistic(x: TFloat) -> TFloat {
    if x < 0.0 {
        return 1.0 - logistic(-x);
    }
    let x = x * K_SCALE_FACTOR;
    let index = x as usize;
    if index >= K_TABLE_SIZE - 1 {
        return 1.0;
    }
    let l0 = table_entry(&LOGISTIC_F, index);
    let l1 = table_entry(&LOGISTIC_F, index + 1);
    l0 + (l1 - l0) * (x - index as TFloat)
}

/// `ClipF(x)` — clamped linear (posclip output).
#[inline]
pub fn clip_f(x: TFloat) -> TFloat {
    x.clamp(0.0, 1.0)
}

/// `Relu(x)`.
#[inline]
pub fn relu(x: TFloat) -> TFloat {
    if x <= 0.0 { 0.0 } else { x }
}

/// `ClipG(x)` — clamped tanh-ish (symclip output).
#[inline]
pub fn clip_g(x: TFloat) -> TFloat {
    x.clamp(-1.0, 1.0)
}

/// `TFloat` dot product with the C++ scalar accumulation order (sequential
/// f32 adds) — the SIMD variant computes the same math but the *reference*
/// port path must match the non-SIMD C++ build (our oracle uses dispatch at
/// runtime; see M1-6 parity tests to detect any accumulation-order drift).
#[inline]
pub fn dot_product(u: &[TFloat], v: &[TFloat], n: usize) -> TFloat {
    let mut total: TFloat = 0.0;
    for k in 0..n {
        total += u[k] * v[k];
    }
    total
}

/// `SoftmaxInPlace` (functions.h): shift by max, clip exponent arg at -86,
/// exp, normalize. Same accumulation order as C++.
pub fn softmax_in_place(v: &mut [TFloat]) {
    let n = v.len();
    if n == 0 {
        return;
    }
    const K_MAX_SOFTMAX_ACTIVATION: TFloat = 86.0;
    let mut max_output = v[0];
    for &x in &v[1..] {
        if x > max_output {
            max_output = x;
        }
    }
    let mut prob_total: TFloat = 0.0;
    for x in v.iter_mut() {
        let mut prob = *x - max_output;
        prob = prob.clamp(-K_MAX_SOFTMAX_ACTIVATION, 0.0).exp();
        prob_total += prob;
        *x = prob;
    }
    if prob_total > 0.0 {
        for x in v.iter_mut() {
            *x /= prob_total;
        }
    }
}

/// `ceil_log2` from lstm.cpp (n >= 1).
#[inline]
pub fn ceil_log2(n: u32) -> u32 {
    if n <= 1 {
        0
    } else {
        32 - (n - 1).leading_zeros()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tanh_table_endpoints() {
        assert_eq!(tanh(0.0), 0.0);
        // exact table value at x=1 (index 256)
        let expect = table_entry(&TANH_F, 256);
        assert_eq!(tanh(1.0), expect);
        // clipping beyond table
        assert_eq!(tanh(17.0), 1.0);
        assert_eq!(tanh(-17.0), -1.0);
    }

    #[test]
    fn logistic_matches_math_within_interp_error() {
        for x in [-3.0f32, -0.5, 0.0, 0.3, 2.0, 10.0] {
            let got = logistic(x);
            let want = 1.0 / (1.0 + (-x).exp());
            assert!((got - want).abs() < 2e-5, "x={x} got={got} want={want}");
        }
        assert_eq!(logistic(0.0), table_entry(&LOGISTIC_F, 0)); // index 0, x=0
    }

    #[test]
    fn interpolation_between_nodes() {
        // halfway between two table nodes
        let x = (1.5 / K_SCALE_FACTOR) as TFloat; // index 1, frac 0.5
        let t0 = table_entry(&TANH_F, 1);
        let t1 = table_entry(&TANH_F, 2);
        let expect = t0 + (t1 - t0) * (x * K_SCALE_FACTOR - 1.0);
        assert_eq!(tanh(x), expect);
    }

    #[test]
    fn dot_product_order() {
        let u = [1.0f32, 2.0, 3.0];
        let v = [4.0f32, 5.0, 6.0];
        assert_eq!(dot_product(&u, &v, 3), 32.0);
        assert_eq!(dot_product(&u, &v, 2), 14.0);
    }
}
