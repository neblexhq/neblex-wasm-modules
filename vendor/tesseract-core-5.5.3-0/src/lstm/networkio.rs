// Port of src/lstm/networkio.h/.cpp — the activation buffer every Network
// layer reads/writes: either f32 in [-1,1] or int8 quantized (scaled by
// INT8_MAX), laid out [width][num_features] with a StrideMap so several
// different-sized images share one array.
//
// Scalar-port note: the C++ build may swap in a SIMD int8 layout with extra
// per-row padding (IntSimdMatrix::RoundInputs). We deliberately use the
// *padding-free scalar* layout (GetPadding == 0) everywhere; activation
// VALUES are identical because padding columns are zero-filled and never
// read. M1-6 parity tests check for int8 accumulation-order drift instead.
//
// Pix→input rasterization (FromPixes/Copy2DImage) is part of the
// preprocessing slice and lives in `input.rs` (M1-3), not here.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use super::functions::TFloat;
use super::stridemap::{FD_BATCH, FD_HEIGHT, FD_WIDTH, Index, StrideMap};
use crate::ccutil::trand::{TRand, clip_to_range, int_cast_rounded, int_cast_rounded_f32};

const INT8_MAX_F: f64 = 127.0;
/// kMinCertainty — the floor used by ProbToCertainty.
pub const K_MIN_CERTAINTY: f32 = -20.0;
/// Probability corresponding to kMinCertainty (expf of it).
pub const K_MIN_PROB: f32 = 2.066786e-9;

/// Activation array for one layer edge.
#[derive(Clone, Debug, Default)]
pub struct NetworkIO {
    int_mode: bool,
    stride_map: StrideMap,
    /// f32 storage [width][num_features] when !int_mode.
    f: Vec<f32>,
    /// int8 storage [width][num_features] when int_mode.
    i: Vec<i8>,
    d1: i32, // width
    d2: i32, // num_features
}

impl NetworkIO {
    #[inline]
    pub fn width(&self) -> i32 {
        self.d1
    }
    #[inline]
    pub fn num_features(&self) -> i32 {
        self.d2
    }
    pub fn int_mode(&self) -> bool {
        self.int_mode
    }
    pub fn set_int_mode(&mut self, m: bool) {
        self.int_mode = m;
    }
    pub fn stride_map(&self) -> &StrideMap {
        &self.stride_map
    }
    pub fn set_stride_map(&mut self, map: StrideMap) {
        self.stride_map = map;
    }

    // ---- allocation ------------------------------------------------------

    /// `Resize2d(int_mode, width, num_features)` — no stride map.
    pub fn resize_2d(&mut self, int_mode: bool, width: i32, num_features: i32) {
        self.stride_map = StrideMap::default();
        self.int_mode = int_mode;
        self.d1 = width;
        self.d2 = num_features;
        let n = (width * num_features) as usize;
        if int_mode {
            self.i = vec![0i8; n];
            self.f.clear();
        } else {
            self.f = vec![0f32; n];
            self.i.clear();
        }
    }

    /// `ResizeToMap(int_mode, stride_map, num_features)`.
    pub fn resize_to_map(&mut self, int_mode: bool, stride_map: StrideMap, num_features: i32) {
        let width =
            stride_map.size(FD_BATCH) * stride_map.size(FD_HEIGHT) * stride_map.size(FD_WIDTH);
        self.stride_map = stride_map;
        self.int_mode = int_mode;
        self.d1 = width;
        self.d2 = num_features;
        let n = (width * num_features) as usize;
        if int_mode {
            self.i = vec![0i8; n];
            self.f.clear();
        } else {
            self.f = vec![0f32; n];
            self.i.clear();
        }
        self.zero_invalid_elements();
    }

    /// `Resize(src, num_features)`.
    pub fn resize(&mut self, src: &NetworkIO, num_features: i32) {
        self.resize_to_map(src.int_mode, src.stride_map.clone(), num_features);
    }

    /// `ResizeFloat(src, num_features)` — force float storage.
    pub fn resize_float(&mut self, src: &NetworkIO, num_features: i32) {
        self.resize_to_map(false, src.stride_map.clone(), num_features);
    }

    /// `ResizeScaled(src, x_scale, y_scale, num_features)`.
    pub fn resize_scaled(
        &mut self,
        src: &NetworkIO,
        x_scale: i32,
        y_scale: i32,
        num_features: i32,
    ) {
        let mut map = src.stride_map.clone();
        map.scale_xy(x_scale, y_scale);
        self.resize_to_map(src.int_mode, map, num_features);
    }

    /// `ResizeXTo1(src, num_features)`.
    pub fn resize_x_to1(&mut self, src: &NetworkIO, num_features: i32) {
        let mut map = src.stride_map.clone();
        map.reduce_width_to_1();
        self.resize_to_map(src.int_mode, map, num_features);
    }

    /// `Zero()`.
    pub fn zero(&mut self) {
        self.f.iter_mut().for_each(|x| *x = 0.0);
        self.i.iter_mut().for_each(|x| *x = 0);
    }

    #[inline]
    pub fn f_row(&self, t: usize) -> &[f32] {
        let d2 = self.d2 as usize;
        &self.f[t * d2..(t + 1) * d2]
    }
    #[inline]
    pub fn i_row(&self, t: usize) -> &[i8] {
        let d2 = self.d2 as usize;
        &self.i[t * d2..(t + 1) * d2]
    }
    #[inline]
    fn row_f(&mut self, t: usize) -> &mut [f32] {
        let d2 = self.d2 as usize;
        &mut self.f[t * d2..(t + 1) * d2]
    }
    #[inline]
    fn row_i(&mut self, t: usize) -> &mut [i8] {
        let d2 = self.d2 as usize;
        &mut self.i[t * d2..(t + 1) * d2]
    }

    /// `ZeroInvalidElements` — zero the padding regions of rows belonging to
    /// smaller images so stale data never enters convolutions.
    pub fn zero_invalid_elements(&mut self) {
        // Operate on a clone of the map so we can mutably borrow self below.
        let map = self.stride_map.clone();
        let nf = self.d2 as usize;
        let full_width = map.size(FD_WIDTH);
        let full_height = map.size(FD_HEIGHT);
        let mut b_index = Index::new(&map);
        loop {
            // x padding: for every valid y row of this batch, zero cols
            // end_x..full_width.
            let end_x = b_index.max_index_of_dim(FD_WIDTH) + 1;
            if end_x < full_width {
                let batch = b_index.index(FD_BATCH);
                let mut y_index = Index::at(&map, batch, 0, 0);
                loop {
                    let t_start = Index::at(&map, batch, y_index.index(FD_HEIGHT), end_x).t();
                    let len = nf * (full_width - end_x) as usize;
                    self.zero_block(t_start as usize, len);
                    if !y_index.add_offset(1, FD_HEIGHT) {
                        break;
                    }
                }
            }
            // y padding: zero whole rows end_y..full_height in one go.
            let end_y = b_index.max_index_of_dim(FD_HEIGHT) + 1;
            if end_y < full_height {
                let batch = b_index.index(FD_BATCH);
                let t_start = Index::at(&map, batch, end_y, 0).t();
                let len = nf * full_width as usize * (full_height - end_y) as usize;
                self.zero_block(t_start as usize, len);
            }
            if !b_index.add_offset(1, FD_BATCH) {
                break;
            }
        }
    }

    fn zero_block(&mut self, t_start: usize, len: usize) {
        let d2 = self.d2 as usize;
        let start = t_start * d2;
        if self.int_mode {
            for v in &mut self.i[start..start + len] {
                *v = 0;
            }
        } else {
            for v in &mut self.f[start..start + len] {
                *v = 0.0;
            }
        }
    }

    // ---- per-timestep IO (the exact C++ formulas) ------------------------

    /// `ReadTimeStep` — row to f32 [-1,1].
    pub fn read_time_step(&self, t: usize, output: &mut [TFloat]) {
        if self.int_mode {
            let line = self.i_row(t);
            for (o, &v) in output.iter_mut().zip(line) {
                *o = v as TFloat / INT8_MAX_F as TFloat;
            }
        } else {
            let line = self.f_row(t);
            output[..line.len()].copy_from_slice(line);
        }
    }

    /// `WriteTimeStep`.
    pub fn write_time_step(&mut self, t: usize, input: &[TFloat]) {
        self.write_time_step_part(t, 0, input.len(), input);
    }

    /// `WriteTimeStepPart` — int mode quantizes with IntCastRounded(x*127).
    pub fn write_time_step_part(
        &mut self,
        t: usize,
        offset: usize,
        num_features: usize,
        input: &[TFloat],
    ) {
        if self.int_mode {
            let line = self.row_i(t);
            for i in 0..num_features {
                // C++: IntCastRounded(input[i] * INT8_MAX) uses the float
                // overload; keep the product and rounding in f32.
                let scaled = input[i] * INT8_MAX_F as f32;
                line[offset + i] = clip_to_range(int_cast_rounded_f32(scaled), -127, 127) as i8;
            }
        } else {
            let line = self.row_f(t);
            line[offset..offset + num_features].copy_from_slice(&input[..num_features]);
        }
    }

    /// `CopyTimeStepFrom`.
    pub fn copy_time_step_from(&mut self, dest_t: usize, src: &NetworkIO, src_t: usize) {
        assert_eq!(self.int_mode, src.int_mode);
        let n = self.d2.min(src.d2) as usize;
        if self.int_mode {
            self.row_i(dest_t)[..n].copy_from_slice(&src.i_row(src_t)[..n]);
        } else {
            self.row_f(dest_t)[..n].copy_from_slice(&src.f_row(src_t)[..n]);
        }
    }

    /// `CopyTimeStepGeneral`.
    #[allow(clippy::too_many_arguments)]
    pub fn copy_time_step_general(
        &mut self,
        dest_t: usize,
        dest_offset: usize,
        num_features: usize,
        src: &NetworkIO,
        src_t: usize,
        src_offset: usize,
    ) {
        assert_eq!(self.int_mode, src.int_mode);
        assert!(dest_offset + num_features <= self.num_features() as usize);
        if self.int_mode {
            let s = &src.i_row(src_t)[src_offset..src_offset + num_features];
            let d = self.row_i(dest_t);
            d[dest_offset..dest_offset + num_features].copy_from_slice(s);
        } else {
            let s = &src.f_row(src_t)[src_offset..src_offset + num_features];
            let d = self.row_f(dest_t);
            d[dest_offset..dest_offset + num_features].copy_from_slice(s);
        }
    }

    /// `MaxpoolTimeStep`.
    pub fn maxpool_time_step(
        &mut self,
        dest_t: usize,
        src: &NetworkIO,
        src_t: usize,
        max_line: &mut [i32],
    ) {
        assert_eq!(self.int_mode, src.int_mode);
        let dim = self.num_features() as usize;
        if self.int_mode {
            let src_line = src.i_row(src_t);
            let dest = self.row_i(dest_t);
            for i in 0..dim {
                if dest[i] < src_line[i] {
                    dest[i] = src_line[i];
                    max_line[i] = src_t as i32;
                }
            }
        } else {
            let src_line = src.f_row(src_t);
            let dest = self.row_f(dest_t);
            for i in 0..dim {
                if dest[i] < src_line[i] {
                    dest[i] = src_line[i];
                    max_line[i] = src_t as i32;
                }
            }
        }
    }

    /// `Randomize(t, offset, num_features, randomizer)` — out-of-image padding.
    pub fn randomize(
        &mut self,
        t: usize,
        offset: usize,
        num_features: usize,
        randomizer: &mut TRand,
    ) {
        assert!(offset + num_features <= self.num_features() as usize);
        if self.int_mode {
            let line = self.row_i(t);
            for i in 0..num_features {
                line[offset + i] = int_cast_rounded(randomizer.signed_rand(INT8_MAX_F)) as i8;
            }
        } else {
            let line = self.row_f(t);
            for i in 0..num_features {
                line[offset + i] = randomizer.signed_rand(1.0) as f32;
            }
        }
    }

    /// `SetPixel` from FromPixes: float_pixel = (pixel - black)/contrast - 1.
    pub fn set_pixel(&mut self, t: usize, f: usize, pixel: i32, black: f32, contrast: f32) {
        let float_pixel = (pixel as f32 - black) / contrast - 1.0f32;
        if self.int_mode {
            // C++: IntCastRounded((INT8_MAX + 1) * float_pixel), float overload.
            let v = int_cast_rounded_f32((INT8_MAX_F as f32 + 1.0) * float_pixel);
            self.row_i(t)[f] = clip_to_range(v, -127, 127) as i8;
        } else {
            self.row_f(t)[f] = float_pixel;
        }
    }

    /// `CopyPacking` — append src's features at feature_offset; returns new end.
    pub fn copy_packing(&mut self, src: &NetworkIO, feature_offset: usize) -> usize {
        assert_eq!(self.int_mode, src.int_mode);
        let width = src.width() as usize;
        let num_features = src.num_features() as usize;
        assert!(num_features + feature_offset <= self.num_features() as usize);
        for t in 0..width {
            if self.int_mode {
                let s = &src.i_row(t)[..num_features];
                let d = self.row_i(t);
                d[feature_offset..feature_offset + num_features].copy_from_slice(s);
            } else {
                let s = &src.f_row(t)[..num_features];
                let d = self.row_f(t);
                d[feature_offset..feature_offset + num_features].copy_from_slice(s);
            }
        }
        // C++ zeroes src-width..dim1 rows in the packed block
        for t in width..self.d1 as usize {
            if self.int_mode {
                let d = self.row_i(t);
                for v in &mut d[feature_offset..feature_offset + num_features] {
                    *v = 0;
                }
            } else {
                let d = self.row_f(t);
                for v in &mut d[feature_offset..feature_offset + num_features] {
                    *v = 0.0;
                }
            }
        }
        num_features + feature_offset
    }

    /// Deep copy of another buffer (`CopyAll`).
    pub fn copy_all(&mut self, src: &NetworkIO) {
        *self = src.clone();
    }

    /// `BestLabel` (float mode): argmax excluding two labels, log score.
    pub fn best_label(
        &self,
        t: usize,
        not_this: i32,
        not_that: i32,
        score: Option<&mut f32>,
    ) -> i32 {
        assert!(!self.int_mode);
        let line = self.f_row(t);
        let mut best_index = -1i32;
        let mut best_score = f32::NEG_INFINITY;
        for (i, &v) in line.iter().enumerate() {
            if v > best_score && i as i32 != not_this && i as i32 != not_that {
                best_score = v;
                best_index = i as i32;
            }
        }
        if let Some(s) = score {
            *s = Self::prob_to_certainty(best_score);
        }
        best_index
    }

    /// `ProbToCertainty`.
    #[inline]
    pub fn prob_to_certainty(prob: f32) -> f32 {
        if prob > K_MIN_PROB {
            prob.ln()
        } else {
            K_MIN_CERTAINTY
        }
    }

    // ---- reversal copies (used by the Reversed wrapper) -------------------

    /// `CopyWithXReversal`.
    pub fn copy_with_x_reversal(&mut self, src: &NetworkIO) {
        let num_features = src.num_features();
        let smap = src.stride_map.clone();
        self.resize(src, num_features);
        let mut b_index = Index::new(&smap);
        loop {
            let batch = b_index.index(FD_BATCH);
            let mut y_index = Index::at(&smap, batch, 0, 0);
            loop {
                let yy = y_index.index(FD_HEIGHT);
                let mut fwd = Index::at(&smap, batch, yy, 0);
                let max_x = fwd.max_index_of_dim(FD_WIDTH);
                let mut rev = Index::at(&smap, batch, yy, max_x);
                loop {
                    self.copy_time_step_from(rev.t() as usize, src, fwd.t() as usize);
                    if !(fwd.add_offset(1, FD_WIDTH) && rev.add_offset(-1, FD_WIDTH)) {
                        break;
                    }
                }
                if !y_index.add_offset(1, FD_HEIGHT) {
                    break;
                }
            }
            if !b_index.add_offset(1, FD_BATCH) {
                break;
            }
        }
    }

    /// `CopyWithYReversal`.
    pub fn copy_with_y_reversal(&mut self, src: &NetworkIO) {
        let num_features = src.num_features();
        let smap = src.stride_map.clone();
        self.resize(src, num_features);
        let mut b_index = Index::new(&smap);
        loop {
            let batch = b_index.index(FD_BATCH);
            let width = (b_index.max_index_of_dim(FD_WIDTH) + 1) as usize;
            let max_y = b_index.max_index_of_dim(FD_HEIGHT);
            let mut fwd = Index::at(&smap, batch, 0, 0);
            let mut rev = Index::at(&smap, batch, max_y, 0);
            loop {
                // C++ copies width contiguous rows: t increases by 1 per x.
                for x in 0..width {
                    let (ft, rt) = (fwd.t() + x as i32, rev.t() + x as i32);
                    self.copy_time_step_from(rt as usize, src, ft as usize);
                }
                if !(fwd.add_offset(1, FD_HEIGHT) && rev.add_offset(-1, FD_HEIGHT)) {
                    break;
                }
            }
            if !b_index.add_offset(1, FD_BATCH) {
                break;
            }
        }
    }

    /// `CopyWithXYTranspose`.
    pub fn copy_with_xy_transpose(&mut self, src: &NetworkIO) {
        let num_features = src.num_features() as usize;
        let mut map = src.stride_map.clone();
        map.transpose_xy();
        self.resize_to_map(src.int_mode, map.clone(), num_features as i32);
        let mut src_b = Index::new(&src.stride_map);
        let mut dest_b = Index::new(&map);
        loop {
            let sb = src_b.index(FD_BATCH);
            let db = dest_b.index(FD_BATCH);
            let mut src_y = Index::at(&src.stride_map, sb, 0, 0);
            let mut dest_x = Index::at(&map, db, 0, 0);
            loop {
                let sy = src_y.index(FD_HEIGHT);
                let dx = dest_x.index(FD_WIDTH);
                let mut src_x = Index::at(&src.stride_map, sb, sy, 0);
                let mut dest_y = Index::at(&map, db, 0, dx);
                loop {
                    let s_t = src_x.t() as usize;
                    let d_t = dest_y.t() as usize;
                    self.copy_time_step_from(d_t, src, s_t);
                    if !(src_x.add_offset(1, FD_WIDTH) && dest_y.add_offset(1, FD_HEIGHT)) {
                        break;
                    }
                }
                if !(src_y.add_offset(1, FD_HEIGHT) && dest_x.add_offset(1, FD_WIDTH)) {
                    break;
                }
            }
            if !(src_b.add_offset(1, FD_BATCH) && dest_b.add_offset(1, FD_BATCH)) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map1(h: i32, w: i32) -> StrideMap {
        let mut m = StrideMap::default();
        m.set_stride(&[(h, w)]);
        m
    }

    #[test]
    fn int_quantization_matches_cpp_rounding() {
        let mut nio = NetworkIO::default();
        nio.resize_2d(true, 1, 4);
        nio.write_time_step(0, &[0.5, -0.5, 0.999, 1.0]);
        // IntCastRounded(63.5)=64, IntCastRounded(-63.5)=-64, 126.87→127, 127→127
        assert_eq!(nio.i_row(0), &[64, -64, 127, 127]);
        let mut out = [0f32; 4];
        nio.read_time_step(0, &mut out);
        assert_eq!(out[0], 64.0 / 127.0);
    }

    #[test]
    fn set_pixel_matches_float_formula() {
        let mut nio = NetworkIO::default();
        nio.resize_2d(false, 1, 1);
        nio.set_pixel(0, 0, 0, 0.0, 255.0); // black pixel → -1
        assert!((nio.f_row(0)[0] + 1.0).abs() < 1e-6);
        nio.set_pixel(0, 0, 255, 0.0, 255.0); // white → 0
        assert!(nio.f_row(0)[0].abs() < 1e-6);
    }

    #[test]
    fn randomize_reproducible_seed() {
        let mut r1 = TRand::default();
        let mut r2 = TRand::default();
        r1.set_seed(42);
        r2.set_seed(42);
        let mut a = NetworkIO::default();
        a.resize_2d(true, 2, 3);
        a.randomize(0, 0, 3, &mut r1);
        let mut b = NetworkIO::default();
        b.resize_2d(true, 2, 3);
        b.randomize(0, 0, 3, &mut r2);
        assert_eq!(a.i_row(0), b.i_row(0));
    }

    #[test]
    fn copy_packing_offsets() {
        let mut dst = NetworkIO::default();
        dst.resize_2d(false, 2, 4);
        let mut src = NetworkIO::default();
        src.resize_2d(false, 2, 2);
        src.write_time_step(0, &[1.0, 2.0]);
        src.write_time_step(1, &[3.0, 4.0]);
        let end = dst.copy_packing(&src, 1);
        assert_eq!(end, 3);
        assert_eq!(dst.f_row(0), &[0.0, 1.0, 2.0, 0.0]);
        assert_eq!(dst.f_row(1), &[0.0, 3.0, 4.0, 0.0]);
    }

    #[test]
    fn maxpool_time_step_tracks_source() {
        // src rows in int8: [13, 64] (0.1/0.5) and [114, 25] (0.9/0.2)
        let mut src = NetworkIO::default();
        src.resize_2d(true, 2, 2);
        src.write_time_step(0, &[0.1, 0.5]);
        src.write_time_step(1, &[0.9, 0.2]);
        assert_eq!(src.i_row(0), &[13, 64]);
        assert_eq!(src.i_row(1), &[114, 25]);

        let mut dst = NetworkIO::default();
        dst.resize_2d(true, 1, 2);
        dst.copy_time_step_from(0, &src, 0);
        let mut maxes = [0i32; 2];
        dst.maxpool_time_step(0, &src, 1, &mut maxes);
        assert_eq!(dst.i_row(0), &[114, 64]);
        assert_eq!(maxes, [1, 0]);
    }

    #[test]
    fn prob_to_certainty_floor() {
        assert_eq!(NetworkIO::prob_to_certainty(0.0), K_MIN_CERTAINTY);
        assert!(NetworkIO::prob_to_certainty(1.0).abs() < 1e-9);
    }

    #[test]
    fn x_reversal_roundtrip() {
        let mut src = NetworkIO::default();
        src.resize_to_map(false, map1(1, 3), 2);
        src.write_time_step(0, &[1.0, 1.0]);
        src.write_time_step(1, &[2.0, 2.0]);
        src.write_time_step(2, &[3.0, 3.0]);
        let mut dst = NetworkIO::default();
        dst.copy_with_x_reversal(&src);
        assert_eq!(dst.f_row(0), &[3.0, 3.0]);
        assert_eq!(dst.f_row(1), &[2.0, 2.0]);
        assert_eq!(dst.f_row(2), &[1.0, 1.0]);
    }

    #[test]
    fn xy_transpose_moves_rows() {
        let mut src = NetworkIO::default();
        src.resize_to_map(false, map1(2, 3), 1);
        for t in 0..6 {
            src.write_time_step(t, &[t as f32]);
        }
        let mut dst = NetworkIO::default();
        dst.copy_with_xy_transpose(&src);
        assert_eq!(dst.width(), 6);
        // dest(b=0, x=y_src, y=x_src) = src(b, y_src, x_src): column-major flip
        assert_eq!(dst.f_row(0), &[0.0]); // (y0,x0) ← src(0,0)
        assert_eq!(dst.f_row(1), &[3.0]); // (y0,x1) ← src(1,0)
        assert_eq!(dst.f_row(2), &[1.0]); // (y1,x0) ← src(0,1)
        assert_eq!(dst.f_row(3), &[4.0]); // (y1,x1) ← src(1,1)
        assert_eq!(dst.f_row(5), &[5.0]); // (y2,x1) ← src(1,2)
    }

    #[test]
    fn zero_invalid_pads_smaller_batch() {
        let mut m = StrideMap::default();
        m.set_stride(&[(1, 3), (1, 1)]); // batch0 w=3, batch1 w=1
        let mut nio = NetworkIO::default();
        nio.resize_to_map(false, m, 2);
        // fill everything nonzero
        for t in 0..nio.width() as usize {
            nio.write_time_step(t, &[7.0, 7.0]);
        }
        nio.zero_invalid_elements();
        // batch1 (t offset = full_h*full_w = 3): row y=0 x=0 valid, x=1..2 zeroed
        assert_eq!(nio.f_row(3), &[7.0, 7.0]);
        assert_eq!(nio.f_row(4), &[0.0, 0.0]);
        assert_eq!(nio.f_row(5), &[0.0, 0.0]);
    }

    // ---------------------------------------------------------------------
    // Upstream `unittest/networkio_test.cc` (`NetworkioTest`). The C++ guards
    // every case behind `INCLUDE_TENSORFLOW` (its `xla::Array2D` helper), so
    // upstream *skips* them; the expectations are still valuable and are ported
    // here against plain arrays.
    //
    // The fixture is a batch of two "images" — (3,4) holding 0..11 and (4,5)
    // holding 12..31 — loaded through `SetPixel(t, f, 128 ± value, 0, 128)`.
    // ---------------------------------------------------------------------

    /// (height, width, first value) of the fixture images.
    const FIXTURE_ARRAYS: [(i32, i32, i32); 2] = [(3, 4, 0), (4, 5, 12)];

    /// `SetupArray(y, x, start)` — row-major increasing values.
    fn fixture_value(batch: i32, y: i32, x: i32) -> i32 {
        let (_, w, start) = FIXTURE_ARRAYS[batch as usize];
        start + y * w + x
    }

    /// `NetworkioTest::SetupNetworkIO` — feature 0 holds the cell value and
    /// feature 1 its negation (`SetPixel` with black 0, contrast 128).
    fn setup_network_io() -> NetworkIO {
        let mut map = StrideMap::default();
        map.set_stride(&FIXTURE_ARRAYS.map(|(h, w, _)| (h, w)));
        let mut nio = NetworkIO::default();
        nio.resize_to_map(true, map.clone(), 2);
        let mut index = Index::new(&map);
        loop {
            let value = fixture_value(
                index.index(FD_BATCH),
                index.index(FD_HEIGHT),
                index.index(FD_WIDTH),
            );
            nio.set_pixel(index.t() as usize, 0, 128 + value, 0.0, 128.0);
            nio.set_pixel(index.t() as usize, 1, 128 - value, 0.0, 128.0);
            if !index.increment() {
                break;
            }
        }
        nio
    }

    /// Walk `copy`'s stride map and check each visited row against `expected`,
    /// with the skipped `t` slots still zero.
    fn assert_copy_values(copy: &NetworkIO, expected: &[i32]) {
        let map = copy.stride_map().clone();
        let mut index = Index::new(&map);
        let mut next_t = 0usize;
        for (pos, &want) in expected.iter().enumerate() {
            let t = index.t() as usize;
            assert_eq!(copy.i_row(t)[0], want as i8, "value at pos {pos}");
            assert_eq!(copy.i_row(t)[1], -(want as i8), "negated at pos {pos}");
            while next_t < t {
                assert_eq!(copy.i_row(next_t)[0], 0, "padding t = {next_t}");
                assert_eq!(copy.i_row(next_t)[1], 0, "padding t = {next_t}");
                next_t += 1;
            }
            next_t += 1;
            index.increment();
        }
        assert_eq!(expected.len(), 32);
        assert_eq!(next_t, 40);
    }

    /// `TEST_F(NetworkioTest, InitWithZeroFill)` — `ResizeToMap` wipes the
    /// buffer, and the padding slots of the shorter image stay zero.
    #[test]
    fn upstream_init_with_zero_fill() {
        let mut nio = NetworkIO::default();
        nio.resize_2d(true, 32, 2);
        for t in 0..nio.width() as usize {
            nio.set_pixel(t, 0, 0, 0.0, 128.0);
            nio.set_pixel(t, 1, 0, 0.0, 128.0);
        }
        // The initialization wipes out all previously set values.
        nio = setup_network_io();
        nio.zero_invalid_elements();
        let map = nio.stride_map().clone();
        let mut index = Index::new(&map);
        let mut next_t = 0usize;
        let mut pos = 0i32;
        loop {
            let t = index.t() as usize;
            assert_eq!(nio.i_row(t)[0] as i32, pos, "monotone value");
            assert_eq!(nio.i_row(t)[1] as i32, -pos, "negated value");
            while next_t < t {
                assert_eq!(nio.i_row(next_t)[0], 0, "padding t = {next_t}");
                assert_eq!(nio.i_row(next_t)[1], 0, "padding t = {next_t}");
                next_t += 1;
            }
            pos += 1;
            next_t += 1;
            if !index.increment() {
                break;
            }
        }
        assert_eq!(pos, 32);
        assert_eq!(next_t, 40);
    }

    /// `TEST_F(NetworkioTest, CopyWithYReversal)`.
    #[test]
    fn upstream_copy_with_y_reversal() {
        let nio = setup_network_io();
        let mut copy = NetworkIO::default();
        copy.copy_with_y_reversal(&nio);
        let expected = [
            8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3, 27, 28, 29, 30, 31, 22, 23, 24, 25, 26, 17, 18,
            19, 20, 21, 12, 13, 14, 15, 16,
        ];
        assert_copy_values(&copy, &expected);
    }

    /// `TEST_F(NetworkioTest, CopyWithXReversal)`.
    #[test]
    fn upstream_copy_with_x_reversal() {
        let nio = setup_network_io();
        let mut copy = NetworkIO::default();
        copy.copy_with_x_reversal(&nio);
        let expected = [
            3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8, 16, 15, 14, 13, 12, 21, 20, 19, 18, 17, 26, 25,
            24, 23, 22, 31, 30, 29, 28, 27,
        ];
        assert_copy_values(&copy, &expected);
    }

    /// `TEST_F(NetworkioTest, CopyWithXYTranspose)`.
    #[test]
    fn upstream_copy_with_xy_transpose() {
        let nio = setup_network_io();
        let mut copy = NetworkIO::default();
        copy.copy_with_xy_transpose(&nio);
        let expected = [
            0, 4, 8, 1, 5, 9, 2, 6, 10, 3, 7, 11, 12, 17, 22, 27, 13, 18, 23, 28, 14, 19, 24, 29,
            15, 20, 25, 30, 16, 21, 26, 31,
        ];
        assert_copy_values(&copy, &expected);
    }
}
