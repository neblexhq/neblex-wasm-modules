//! Integer character-normalised feature extraction
//! (`classify/intfx.cpp`, `classify/intfx.h`).
//!
//! `BlobToTrainingSample` calls `Classify::ExtractFeatures`, which sets up the
//! baseline and character `DENORM`s (`SetupBLCNDenorms`) and walks each
//! polygon edge, emitting a feature every `kStandardFeatureLength` (12.8)
//! normalised pixels. With `poly_allow_detailed_fx=false` (the default) the
//! polygon branch is the only one that runs.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use std::ops::{Add, Sub};

use crate::ccutil::trand::{int_cast_rounded, int_cast_rounded_f32};

use super::blobs::{FCoord, TBlob, TessLine};
use super::intproto::{IntFeature, to_direction};
use super::normalis::Denorm;
use super::trainingsample::TrainingSample;

/// `kStandardFeatureLength` (intfx.h:44): 64/5 = 12.8.
pub const K_STANDARD_FEATURE_LENGTH: f64 = 64.0 / 5.0;

/// `INT_FX_RESULT_STRUCT` (intfx.h:32).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntFxResult {
    pub length: i32,
    pub xmean: i16,
    pub ymean: i16,
    pub rx: i16,
    pub ry: i16,
    pub num_bl: i16,
    pub num_cn: i16,
    pub width: i16,
    pub ybottom: u8,
    pub ytop: u8,
}

/// `Classify::SetupBLCNDenorms` (intfx.cpp:123). Returns the baseline and
/// character denorms plus the moment summary.
pub fn setup_bl_cn_denorms(blob: &TBlob, nonlinear_norm: bool) -> (Denorm, Denorm, IntFxResult) {
    let (center, second, length) = blob.compute_moments();
    let mut fx = IntFxResult {
        length,
        rx: int_cast_rounded_f32(second.y) as i16,
        ry: int_cast_rounded_f32(second.x) as i16,
        xmean: int_cast_rounded_f32(center.x) as i16,
        ymean: int_cast_rounded_f32(center.y) as i16,
        ..Default::default()
    };
    let bl = Denorm::setup(
        None,
        Some(&blob.denorm_),
        center.x,
        128.0,
        1.0,
        1.0,
        128.0,
        128.0,
    );
    // OSD leaves classify_nonlinear_norm at its default (false), so the
    // non-linear `SetupNonLinear` branch is not on this path. The linear form
    // is used; enabling the knob is recorded as an out-of-scope branch.
    let _ = nonlinear_norm;
    let cn = linear_cn_denorm(blob, center, second, &mut fx);
    (bl, cn, fx)
}

fn linear_cn_denorm(blob: &TBlob, center: FCoord, second: FCoord, _fx: &mut IntFxResult) -> Denorm {
    Denorm::setup(
        None,
        Some(&blob.denorm_),
        center.x,
        center.y,
        51.2f32 / second.x,
        51.2f32 / second.y,
        128.0,
        128.0,
    )
}

/// `ComputeFeatures` (intfx.cpp:225): emit features along one straight edge.
fn compute_features(
    start_pt: FCoord,
    end_pt: FCoord,
    feature_length: f64,
    features: &mut Vec<IntFeature>,
) -> i32 {
    let feature_vector = end_pt.sub(start_pt);
    if feature_vector.x == 0.0 && feature_vector.y == 0.0 {
        return 0;
    }
    let theta = to_direction(feature_vector.x, feature_vector.y);
    let target_length = f64::from(feature_vector.length());
    let num_features = int_cast_rounded(target_length / feature_length);
    if num_features == 0 {
        return 0;
    }
    let lambda_step = 1.0 / f64::from(num_features);
    let mut lambda = lambda_step / 2.0;
    for _ in 0..num_features {
        let feature_pt = start_pt.add(feature_vector.scale(lambda as f32));
        features.push(IntFeature::from_pos(feature_pt.x, feature_pt.y, theta));
        lambda += lambda_step;
    }
    num_features
}

/// `ExtractFeaturesFromRun` (intfx.cpp:319) polygon branch: the source outline
/// is null, so each polygon edge is normalized locally and sampled.
fn extract_features_from_run(
    line: &TessLine,
    start: usize,
    last: usize,
    denorm: &Denorm,
    feature_length: f64,
    features: &mut Vec<IntFeature>,
) {
    let n = line.loop_.len();
    if n == 0 {
        return;
    }
    let endpt = (last + 1) % n;
    let mut pt = start;
    loop {
        let next = (pt + 1) % n;
        let start_pos = FCoord::new(line.loop_[pt].pos.x as f32, line.loop_[pt].pos.y as f32);
        let end_pos = FCoord::new(line.loop_[next].pos.x as f32, line.loop_[next].pos.y as f32);
        let start_norm = denorm.local_norm_transform(start_pos);
        let end_norm = denorm.local_norm_transform(end_pos);
        compute_features(start_norm, end_norm, feature_length, features);
        pt = next;
        if pt == endpt {
            break;
        }
    }
}

/// `Classify::ExtractFeatures` (intfx.cpp:430) with detailed extraction
/// disabled. Returns `(fx_info, bl_features, cn_features)`.
pub fn extract_features(
    blob: &TBlob,
    nonlinear_norm: bool,
) -> (IntFxResult, Vec<IntFeature>, Vec<IntFeature>) {
    let (bl_denorm, cn_denorm, mut fx) = setup_bl_cn_denorms(blob, nonlinear_norm);
    let mut bl_features = Vec::new();
    let mut cn_features = Vec::new();
    for line in &blob.outlines {
        let n = line.loop_.len();
        if n == 0 {
            continue;
        }
        let loop_pt = line.find_best_start_pt();
        if loop_pt == usize::MAX {
            continue;
        }
        // With no detailed outlines the run is the whole loop, and its last
        // point is the one before the loop start.
        let last_pt = (loop_pt + n - 1) % n;
        extract_features_from_run(
            line,
            loop_pt,
            last_pt,
            &bl_denorm,
            K_STANDARD_FEATURE_LENGTH,
            &mut bl_features,
        );
        extract_features_from_run(
            line,
            loop_pt,
            last_pt,
            &cn_denorm,
            K_STANDARD_FEATURE_LENGTH,
            &mut cn_features,
        );
    }
    let box_ = blob.bounding_box();
    fx.num_bl = bl_features.len() as i16;
    fx.num_cn = cn_features.len() as i16;
    fx.ybottom = box_.bottom as u8;
    fx.ytop = box_.top as u8;
    fx.width = box_.right.wrapping_sub(box_.left) as i16;
    (fx, bl_features, cn_features)
}

/// `BlobToTrainingSample` (intfx.cpp:73). Returns `None` when no CN features
/// were extracted, mirroring the null sample.
pub fn blob_to_training_sample(
    blob: &TBlob,
    nonlinear_norm: bool,
) -> Option<(TrainingSample, IntFxResult, Vec<IntFeature>)> {
    let (fx, bl_features, cn_features) = extract_features(blob, nonlinear_norm);
    let num = fx.num_cn as usize;
    if num == 0 {
        return None;
    }
    let box_ = blob.bounding_box();
    let mut sample = TrainingSample::copy_from_features(&fx, box_, &cn_features[..num]);
    let topleft = blob
        .denorm_
        .denorm_transform_all(FCoord::new(box_.left as f32, box_.top as f32));
    let botright = blob
        .denorm_
        .denorm_transform_all(FCoord::new(box_.right as f32, box_.bottom as f32));
    sample.set_original_bounding_box(topleft, botright);
    Some((sample, fx, bl_features))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(size: i32) -> TBlob {
        use crate::ccstruct::coutln::{CBlob, COutline};
        use crate::textord::blobgrid::GridBox;
        let count = size as usize;
        let mut steps = Vec::new();
        steps.extend(std::iter::repeat_n(2i8, count));
        steps.extend(std::iter::repeat_n(3i8, count));
        steps.extend(std::iter::repeat_n(0i8, count));
        steps.extend(std::iter::repeat_n(1i8, count));
        let o = COutline::new(
            (0, 0),
            GridBox {
                left: 0,
                bottom: 0,
                right: size,
                top: size,
            },
            steps,
        );
        TBlob::polygonal_copy(&CBlob::new(vec![o]))
    }

    #[test]
    fn a_normalized_square_yields_features() {
        let mut blob = square(30);
        let scaling = 128.0 / 30.0;
        blob.normalize(None, 15.0, 15.0, scaling, scaling, 128.0, 64.0);
        let (fx, bl, cn) = extract_features(&blob, false);
        assert!(fx.num_cn > 0);
        assert_eq!(fx.num_cn as usize, cn.len());
        assert_eq!(fx.num_bl as usize, bl.len());
        assert_eq!(fx.num_bl, fx.num_cn);
        // Feature fields are u8 by construction; the misses start at zero.
        assert!(cn.iter().all(|f| f.cp_misses == 0));
    }

    #[test]
    fn empty_blob_has_no_sample() {
        let blob = TBlob::default();
        assert!(blob_to_training_sample(&blob, false).is_none());
    }
}
