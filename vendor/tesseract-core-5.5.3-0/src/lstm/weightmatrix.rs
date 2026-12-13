// Port of src/lstm/weightmatrix.h/.cpp — the WeightMatrix that stores layer
// weights either as f32 or quantized int8 + per-row f64 scales, plus the
// scalar matrix-vector kernels. SIMD variants in C++ only reorder
// accumulation; the scalar path here is the bit-exact reference for our
// oracle build (which uses AVX2 for int8 — see M1-6 parity note).
//
// Serialization format (current, "doubles" flavor marked by kDoubleFlag):
//   uint8 mode = int8?1 | adam?4 | 128
//   int8 mode:  IntMatrix(dim1 u32, dim2 u32, payload i8[])
//               u32 scales_count, f64[scales_count]   (stored pre-scaled)
//   float mode: FloatMatrix(dim1 i32, dim2 i32, empty f32, payload f32[])
//
// The int8 in-memory scales carry an extra /INT8_MAX factor applied at load
// (C++: scales_.push_back(val / INT8_MAX)), and the kernel compensates by
// treating the bias column as wi[num_in] * INT8_MAX.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use super::functions::TFloat;
use crate::ccutil::serialis::{SerialError, TFile};

const K_INT8_FLAG: u8 = 1;
const K_ADAM_FLAG: u8 = 4;
const K_DOUBLE_FLAG: u8 = 128;

/// Row-major 2-D matrix with an `empty` default, mirroring the parts of
/// GENERIC_2D_ARRAY the LSTM uses. C++ index(col, row) = col * dim2 + row:
/// dim1 indexes rows (outputs), dim2 is the row length.
#[derive(Clone, Debug, PartialEq)]
pub struct G2Array<T> {
    pub dim1: i32,
    pub dim2: i32,
    pub data: Vec<T>,
}

impl G2Array<f32> {
    /// Read the current float-array format: i32 dims, empty f32, raw f32.
    pub fn deserialize(fp: &mut TFile) -> Result<Self, SerialError> {
        let dim1 = fp.deserialize_int::<i32>()?;
        let dim2 = fp.deserialize_int::<i32>()?;
        // C++ DeSerializeSize guards dims against UINT16_MAX.
        if dim1 > u16::MAX as i32 || dim2 > u16::MAX as i32 {
            return Err(SerialError::BadLength);
        }
        let _empty: f32 = fp.deserialize_int()?;
        let n = (dim1 * dim2) as usize;
        let mut data = Vec::with_capacity(n);
        for _ in 0..n {
            data.push(fp.deserialize_int::<f32>()?);
        }
        Ok(G2Array { dim1, dim2, data })
    }
}

impl G2Array<i8> {
    /// Same GENERIC_2D_ARRAY member format as f32: i32 dim1, i32 dim2,
    /// 1-byte `empty` (int8_t), then the raw payload.
    pub fn deserialize_int(fp: &mut TFile) -> Result<Self, SerialError> {
        let dim1 = fp.deserialize_int::<i32>()?;
        let dim2 = fp.deserialize_int::<i32>()?;
        if dim1 > u16::MAX as i32 || dim2 > u16::MAX as i32 {
            return Err(SerialError::BadLength);
        }
        let _empty: i8 = fp.deserialize_int()?;
        let n = (dim1 * dim2) as usize;
        let mut raw = vec![0u8; n];
        fp.deserialize_bytes(&mut raw)?;
        let data = raw.into_iter().map(|b| b as i8).collect();
        Ok(G2Array { dim1, dim2, data })
    }
}

/// int8 dot product with int32 accumulation. Integer addition is exact in
/// any order, so the SIMD path returns the same total as the scalar loop.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
#[allow(unsafe_code)]
pub(crate) fn dot_i8(a: &[i8], b: &[i8]) -> i32 {
    use core::arch::wasm32::*;
    let n = a.len().min(b.len());
    let mut acc = i32x4_splat(0);
    let mut k = 0;
    while k + 16 <= n {
        // SAFETY: k + 16 <= n bounds both 16-byte loads; wasm loads may be unaligned.
        let (va, vb) = unsafe {
            (
                v128_load(a.as_ptr().add(k) as *const v128),
                v128_load(b.as_ptr().add(k) as *const v128),
            )
        };
        acc = i32x4_add(
            acc,
            i32x4_dot_i16x8(i16x8_extend_low_i8x16(va), i16x8_extend_low_i8x16(vb)),
        );
        acc = i32x4_add(
            acc,
            i32x4_dot_i16x8(i16x8_extend_high_i8x16(va), i16x8_extend_high_i8x16(vb)),
        );
        k += 16;
    }
    let mut total = i32x4_extract_lane::<0>(acc)
        + i32x4_extract_lane::<1>(acc)
        + i32x4_extract_lane::<2>(acc)
        + i32x4_extract_lane::<3>(acc);
    while k < n {
        total += a[k] as i32 * b[k] as i32;
        k += 1;
    }
    total
}

#[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
#[inline]
pub(crate) fn dot_i8(a: &[i8], b: &[i8]) -> i32 {
    a.iter().zip(b).map(|(&x, &y)| x as i32 * y as i32).sum()
}

#[inline]
fn row_i8(w: &G2Array<i8>, i: usize) -> &[i8] {
    let d2 = w.dim2 as usize;
    &w.data[i * d2..(i + 1) * d2]
}

/// One layer's weights, int8-quantized or f32.
#[derive(Clone, Debug)]
pub struct WeightMatrix {
    pub int_mode: bool,
    pub use_adam: bool,
    /// f32 weights (dim1 outputs x dim2 inputs+bias) when !int_mode.
    pub wf: G2Array<f32>,
    /// int8 weights when int_mode.
    pub wi: G2Array<i8>,
    /// Per-output scale (already divided by INT8_MAX at load).
    pub scales: Vec<TFloat>,
}

impl Default for WeightMatrix {
    fn default() -> Self {
        WeightMatrix {
            int_mode: false,
            use_adam: false,
            wf: G2Array {
                dim1: 0,
                dim2: 0,
                data: Vec::new(),
            },
            wi: G2Array {
                dim1: 0,
                dim2: 0,
                data: Vec::new(),
            },
            scales: Vec::new(),
        }
    }
}

impl WeightMatrix {
    pub fn num_outputs(&self) -> i32 {
        if self.int_mode {
            self.wi.dim1
        } else {
            self.wf.dim1
        }
    }

    /// num inputs including bias column (dim2).
    pub fn num_inputs(&self) -> i32 {
        if self.int_mode {
            self.wi.dim2
        } else {
            self.wf.dim2
        }
    }

    /// `DeSerialize(training, fp)` — inference path only (training state is
    /// never present in distributed models; extra fields would be read).
    pub fn deserialize(fp: &mut TFile) -> Result<Self, SerialError> {
        let mode: u8 = fp.deserialize_int()?;
        let int_mode = mode & K_INT8_FLAG != 0;
        let use_adam = mode & K_ADAM_FLAG != 0;
        if mode & K_DOUBLE_FLAG == 0 {
            // Old float format: in FAST_FLOAT builds C++ ASSERT_HOST-fails.
            return Err(SerialError::BadLength);
        }
        let mut wm = WeightMatrix {
            int_mode,
            use_adam,
            ..Default::default()
        };
        if int_mode {
            wm.wi = G2Array::<i8>::deserialize_int(fp)?;
            let size = fp.deserialize_len_public()?;
            let mut scales = Vec::with_capacity(size);
            for _ in 0..size {
                let val: f64 = fp.deserialize_int()?;
                scales.push((val / i8::MAX as f64) as TFloat);
            }
            wm.scales = scales;
        } else {
            wm.wf = G2Array::<f32>::deserialize(fp)?;
        }
        Ok(wm)
    }

    /// v = W·u with the bias column implicit (last column of weights is the
    /// bias, u is missing it). Matches MatrixDotVectorInternal exactly.
    pub fn matrix_dot_vector_f32(&self, u: &[TFloat], v: &mut [TFloat]) {
        assert!(!self.int_mode);
        let d2 = self.wf.dim2 as usize;
        let extent = d2 - 1; // bias column excluded
        for (i, vout) in v[..self.wf.dim1 as usize].iter_mut().enumerate() {
            let wi = &self.wf.data[i * d2..][..d2];
            let mut total: TFloat = 0.0;
            for k in 0..extent {
                total += wi[k] * u[k];
            }
            *vout = total + wi[extent]; // bias
        }
    }

    /// int8 variant matching IntSimdMatrix::MatrixDotVector's *scalar* C++
    /// fallback: int32 accumulation per output, then
    /// `v[i] = (total + bias_i8 * INT8_MAX) * scale_i`. The last input
    /// column is the bias, multiplied by 127 (inputs are scaled to [-127,127]).
    pub fn matrix_dot_vector_i8(&self, u: &[i8], v: &mut [TFloat]) {
        assert!(self.int_mode);
        let n_in = self.wi.dim2 as usize - 1;
        for (i, vout) in v[..self.wi.dim1 as usize].iter_mut().enumerate() {
            let wi = row_i8(&self.wi, i);
            let total = dot_i8(&wi[..n_in], &u[..n_in]);
            *vout = (total + wi[n_in] as i32 * i8::MAX as i32) as TFloat * self.scales[i];
        }
    }

    /// Peep-weight accumulation (MultiplyAccumulate): inout += w_row * v.
    pub fn multiply_accumulate(&self, v: &[TFloat], inout: &mut [TFloat]) {
        assert!(!self.int_mode);
        let n = self.wf.dim1 as usize;
        for i in 0..n {
            let row = &self.wf.data[i * self.wf.dim2 as usize..];
            inout[i] += row[0] * v[i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccutil::trand::TRand;

    fn file_of(bytes: Vec<u8>) -> TFile {
        TFile::open_bytes(bytes)
    }

    #[test]
    fn float_matrix_roundtrip_format() {
        // mode byte + dim1,dim2 i32 + empty f32 + payload f32
        let mut raw = vec![K_DOUBLE_FLAG];
        raw.extend_from_slice(&2i32.to_le_bytes());
        raw.extend_from_slice(&3i32.to_le_bytes());
        raw.extend_from_slice(&0f32.to_le_bytes());
        for row in [[1f32, 2.0, 3.0], [4.0, 5.0, 6.0]] {
            for x in row {
                raw.extend_from_slice(&x.to_le_bytes());
            }
        }
        let mut fp = file_of(raw);
        let wm = WeightMatrix::deserialize(&mut fp).unwrap();
        assert!(!wm.int_mode);
        assert_eq!(wm.num_outputs(), 2);
        let mut v = [0f32; 2];
        wm.matrix_dot_vector_f32(&[10.0, 20.0], &mut v);
        // row0: 1*10+2*20 + bias 3 = 53 ; row1: 4*10+5*20+6 = 146
        assert_eq!(v, [53.0, 146.0]);
    }

    #[test]
    fn int8_matrix_dot_matches_reference_math() {
        // int8 matrix: dim1=2 outputs, dim2=3 (2 inputs + bias), i32 dims +
        // 1-byte empty like the f32 member format.
        let mut raw = vec![K_INT8_FLAG | K_DOUBLE_FLAG];
        raw.extend_from_slice(&2i32.to_le_bytes());
        raw.extend_from_slice(&3i32.to_le_bytes());
        raw.push(0u8); // empty_ (int8_t)
        raw.extend_from_slice(
            &[1i8, 2, 3, -4, 5, 6]
                .into_iter()
                .map(|b| b as u8)
                .collect::<Vec<u8>>(),
        );
        raw.extend_from_slice(&2u32.to_le_bytes()); // scales count
        // file stores scale_in_mem * INT8_MAX; deserializer divides back out.
        raw.extend_from_slice(&0.5f64.to_le_bytes());
        raw.extend_from_slice(&1.0f64.to_le_bytes());
        let mut fp = file_of(raw);
        let wm = WeightMatrix::deserialize(&mut fp).unwrap();
        assert!(wm.int_mode);
        let mut v = [0f32; 2];
        wm.matrix_dot_vector_i8(&[10, -20], &mut v);
        // out0: (1*10 + 2*(-20) + 3*127) * (0.5/127) = 351 * 0.5/127
        let e0 = (10 - 40 + 3 * 127) as f32 * (0.5 / 127.0);
        let e1 = (-40 - 100 + 6 * 127) as f32 * (1.0 / 127.0);
        assert!((v[0] - e0).abs() < 1e-4, "{} vs {}", v[0], e0);
        assert!((v[1] - e1).abs() < 1e-4, "{} vs {}", v[1], e1);
    }

    #[test]
    fn old_float_format_rejected() {
        let mut raw = vec![K_DOUBLE_FLAG | K_INT8_FLAG]; // no doubles flag → handled below
        raw.clear();
        raw.push(K_INT8_FLAG); // mode without kDoubleFlag = old format
        let mut fp = file_of(raw);
        assert!(WeightMatrix::deserialize(&mut fp).is_err());
    }

    #[test]
    fn dim_bounds_guard() {
        let mut raw = vec![K_DOUBLE_FLAG];
        raw.extend_from_slice(&70000i32.to_le_bytes()); // > u16::MAX
        raw.extend_from_slice(&1i32.to_le_bytes());
        let mut fp = file_of(raw);
        assert!(WeightMatrix::deserialize(&mut fp).is_err());
    }

    /// Port of upstream `unittest/intsimdmatrix_test.cc`
    /// (`IntSimdMatrixTest.ExpectEqualResults` for the generic matrix). It
    /// sweeps every output/input size in `1..130`, builds the same
    /// `TRand`-seeded int8 weights, input vector and scales, and pins the
    /// running total. `FAST_FLOAT` makes TFloat an f32 in the oracle build,
    /// so the expected sum is the float one. The per-vector comparison in the
    /// C++ is against `IntSimdMatrix::MatrixDotVector`, which is the scalar
    /// kernel this port implements.
    #[test]
    fn intsimdmatrix_upstream_total_matches() {
        let mut random = TRand::default();
        let mut total = 0.0f32;
        for num_out in 1..130i32 {
            for num_in in 1..130i32 {
                let cells = (num_out * (num_in + 1)) as usize;
                let mut wi = G2Array::<i8> {
                    dim1: num_out,
                    dim2: num_in + 1,
                    data: Vec::with_capacity(cells),
                };
                for _ in 0..cells {
                    wi.data.push(random.signed_rand(127.0) as i8);
                }
                let mut u = vec![0i8; num_in as usize];
                for x in u.iter_mut() {
                    *x = random.signed_rand(127.0) as i8;
                }
                let mut scales = vec![0f32; num_out as usize];
                for s in scales.iter_mut() {
                    *s = ((1.0 + random.signed_rand(1.0)) / 127.0) as f32;
                }
                let wm = WeightMatrix {
                    int_mode: true,
                    use_adam: false,
                    wf: G2Array {
                        dim1: 0,
                        dim2: 0,
                        data: Vec::new(),
                    },
                    wi,
                    scales,
                };
                let mut out = vec![0f32; num_out as usize];
                wm.matrix_dot_vector_i8(&u, &mut out);
                for v in out {
                    total += v;
                }
            }
        }
        assert_eq!(total, -423236.53f32);
    }
}
