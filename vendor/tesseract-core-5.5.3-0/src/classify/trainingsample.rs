//! `TrainingSample` (classify/trainingsample.h/.cpp) — the subset the static
//! classifier reads. OSD only uses `CopyFromFeatures`, `features`,
//! `num_features`, `outline_length`, `cn_feature`, `geo_feature`.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use super::blobs::FCoord;
use super::intfx::IntFxResult;
use super::intproto::IntFeature;
use super::normproto::{
    CHAR_NORM_LENGTH, CHAR_NORM_RX, CHAR_NORM_RY, CHAR_NORM_Y, LENGTH_COMPRESSION,
};
use crate::textord::blobgrid::GridBox;

/// `GeoParams` (picofeat.h:32).
pub const GEO_BOTTOM: usize = 0;
pub const GEO_TOP: usize = 1;
pub const GEO_WIDTH: usize = 2;
pub const GEO_COUNT: usize = 3;

/// `MF_SCALE_FACTOR` (mfoutline.h:93): `0.5 / kBlnXHeight`.
pub const MF_SCALE_FACTOR: f32 = 0.5 / 128.0;

/// `TrainingSample` (trainingsample.h:70), static-classifier subset.
#[derive(Clone, Debug, Default)]
pub struct TrainingSample {
    pub bounding_box_: GridBox,
    pub num_features_: u32,
    pub outline_length_: i32,
    pub features_: Vec<IntFeature>,
    pub cn_feature_: [f32; 4],
    pub geo_feature_: [i32; GEO_COUNT],
}

impl TrainingSample {
    /// `TrainingSample::CopyFromFeatures` (trainingsample.cpp:189).
    pub fn copy_from_features(
        fx_info: &IntFxResult,
        bounding_box: GridBox,
        features: &[IntFeature],
    ) -> Self {
        let mut sample = TrainingSample {
            num_features_: features.len() as u32,
            features_: features.to_vec(),
            outline_length_: fx_info.length,
            geo_feature_: [
                bounding_box.bottom,
                bounding_box.top,
                bounding_box.right - bounding_box.left,
            ],
            ..Default::default()
        };
        sample.cn_feature_[CHAR_NORM_Y] = MF_SCALE_FACTOR
            * (fx_info.ymean as f32 - super::normalis::K_BLN_BASELINE_OFFSET as f32);
        sample.cn_feature_[CHAR_NORM_LENGTH] =
            MF_SCALE_FACTOR * fx_info.length as f32 / LENGTH_COMPRESSION as f32;
        sample.cn_feature_[CHAR_NORM_RX] = MF_SCALE_FACTOR * fx_info.rx as f32;
        sample.cn_feature_[CHAR_NORM_RY] = MF_SCALE_FACTOR * fx_info.ry as f32;
        sample
    }

    pub fn num_features(&self) -> usize {
        self.num_features_ as usize
    }
    pub fn features(&self) -> &[IntFeature] {
        &self.features_
    }
    pub fn outline_length(&self) -> i32 {
        self.outline_length_
    }
    pub fn cn_feature(&self) -> &[f32; 4] {
        &self.cn_feature_
    }
    pub fn geo_feature(&self, index: usize) -> i32 {
        self.geo_feature_[index]
    }

    /// `BlobToTrainingSample`'s bounding-box update (intfx.cpp:87-97): map the
    /// normalized box corners back to image coordinates. Kept for parity of
    /// the sample metadata; the static classifier rates from `geo_feature`.
    pub fn set_original_bounding_box(&mut self, topleft: FCoord, botright: FCoord) {
        self.bounding_box_ = GridBox {
            left: topleft.x.round() as i32,
            bottom: botright.y.round() as i32,
            right: botright.x.round() as i32,
            top: topleft.y.round() as i32,
        };
    }
}
