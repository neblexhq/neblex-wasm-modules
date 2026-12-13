//! Behaviour parameters for the OSD-only legacy static classifier subset.
//!
//! Ported from `classify/classify.cpp` (the member initialisers),
//! `classify/normmatch.cpp` and `dict/dict.cpp`. Only the knobs that the
//! `tess_cn_matching = true` static-classifier path actually reads are present;
//! display/debug switches stay in the registry and never change output.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

/// The subset of `tesseract::Classify` parameters used by the OSD classifier.
///
/// Defaults are copied from the C++ member initialisers:
/// `classify/classify.cpp:89-135`, `classify/normmatch.cpp:70-71`,
/// `dict/dict.cpp:106`, `classify.cpp:114` (`disable_character_fragments`).
#[derive(Clone, Debug, PartialEq)]
pub struct ClassifyParams {
    /// `classify_nonlinear_norm` (classify.cpp:316, default false). OSD uses
    /// the linear (anisotropic) char normalization because osdetect does not
    /// change it.
    pub classify_nonlinear_norm: bool,
    /// `classify_integer_matcher_multiplier` (classify.cpp:135, default 10).
    pub classify_integer_matcher_multiplier: i32,
    /// `classify_class_pruner_multiplier` (classify.cpp:131, default 15).
    pub classify_class_pruner_multiplier: i32,
    /// `classify_class_pruner_threshold` (classify.cpp:129, default 229).
    pub classify_class_pruner_threshold: i32,
    /// `classify_cp_cutoff_strength` (classify.cpp:133, default 7).
    pub classify_cp_cutoff_strength: i32,
    /// `classify_adapt_feature_threshold` (classify.cpp:112, default 230).
    /// Only consulted by debug/match-threshold paths, but it is part of the
    /// IntegerMatcher call signature, so keep it wired.
    pub classify_adapt_feature_threshold: i32,
    /// `classify_norm_adj_midpoint` (normmatch.cpp:70, default 32.0).
    pub classify_norm_adj_midpoint: f64,
    /// `classify_norm_adj_curl` (normmatch.cpp:71, default 2.0).
    pub classify_norm_adj_curl: f64,
    /// `matcher_bad_match_pad` (classify.cpp:89, default 0.15).
    pub matcher_bad_match_pad: f64,
    /// `matcher_avg_noise_size` (classify.cpp, default 12).
    pub matcher_avg_noise_size: f64,
    /// `tessedit_class_miss_scale` (classify.cpp:104, default 1/256).
    pub tessedit_class_miss_scale: f64,
    /// `rating_scale` (classify.cpp:103, default 1.5).
    pub rating_scale: f64,
    /// `certainty_scale` (dict/dict.cpp:106, default 20.0).
    pub certainty_scale: f64,
    /// `classify_misfit_junk_penalty` (classify.cpp:99, default 0.0).
    pub classify_misfit_junk_penalty: f64,
    /// `classify_adapted_pruning_factor` (classify.cpp, default 2.5).
    pub classify_adapted_pruning_factor: f64,
    /// `classify_adapted_pruning_threshold` (classify.cpp, default -1.0).
    pub classify_adapted_pruning_threshold: f64,
    /// `tess_cn_matching` (default false; osdetect forces true).
    pub tess_cn_matching: bool,
    /// `tess_bn_matching` (default false; osdetect forces false).
    pub tess_bn_matching: bool,
    /// `disable_character_fragments` (classify.cpp:114, default true).
    pub disable_character_fragments: bool,
    /// `speckle_large_max_size` (default 0.3).
    pub speckle_large_max_size: f64,
    /// `speckle_rating_penalty` (default 10).
    pub speckle_rating_penalty: f64,
}

impl Default for ClassifyParams {
    fn default() -> Self {
        ClassifyParams {
            classify_nonlinear_norm: false,
            classify_integer_matcher_multiplier: 10,
            classify_class_pruner_multiplier: 15,
            classify_class_pruner_threshold: 229,
            classify_cp_cutoff_strength: 7,
            classify_adapt_feature_threshold: 230,
            classify_norm_adj_midpoint: 32.0,
            classify_norm_adj_curl: 2.0,
            matcher_bad_match_pad: 0.15,
            matcher_avg_noise_size: 12.0,
            tessedit_class_miss_scale: 0.00390625,
            rating_scale: 1.5,
            certainty_scale: 20.0,
            classify_misfit_junk_penalty: 0.0,
            classify_adapted_pruning_factor: 2.5,
            classify_adapted_pruning_threshold: -1.0,
            tess_cn_matching: false,
            tess_bn_matching: false,
            disable_character_fragments: true,
            speckle_large_max_size: 0.3,
            speckle_rating_penalty: 10.0,
        }
    }
}

impl ClassifyParams {
    /// The parameters osdetect.cpp:318-319 forces on before classifying.
    pub fn osd() -> Self {
        ClassifyParams {
            tess_cn_matching: true,
            tess_bn_matching: false,
            ..ClassifyParams::default()
        }
    }
}
