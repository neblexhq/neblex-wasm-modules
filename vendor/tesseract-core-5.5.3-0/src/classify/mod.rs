//! OSD-only subset of tesseract's legacy static classifier
//! (`src/classify/` + the `ccstruct` blob/normalisation pieces it needs).
//!
//! The main engine is LSTM-only. OSD, however, is a legacy detector: it
//! classifies polygonal blobs against the integer templates in
//! `osd.traineddata` with character-normalised matching
//! (`tess_cn_matching = true`, `tess_bn_matching = false`,
//! osdetect.cpp:315-355). This module ports exactly that closed loop:
//!
//! * `intproto` — `INT_TEMPLATES_STRUCT` + `ReadIntTemplates`
//! * `cutoffs` — `pffmtable` (`CharNormCutoffs`)
//! * `normproto` — `normproto` + `ComputeNormMatch`
//! * `blobs` / `normalis` — polygonal `TBLOB` + affine `DENORM`
//! * `intfx` / `trainingsample` — `BlobToTrainingSample`
//! * `intmatcher` — class pruner + `IntegerMatcher` + CN correction
//! * `adaptmatch` — `CharNormClassifier` and the choice pipeline
//!
//! Not included: adaptive learning, ambigs, the shape table, and the
//! baseline/ambiguity classifiers. `osd.traineddata` has none of those
//! components and osdetect forces the character-normalised branch.
//!
//! Scope limits, all outside the default OSD path:
//! * `classify_nonlinear_norm=true` would need `DENORM::SetupNonLinear`
//!   (normalis.cpp:220); OSD leaves the knob false.
//! * `poly_allow_detailed_fx=true` would need the C_OUTLINE sub-pixel edge
//!   extractor (intfx.cpp:319-420); the default is false.
//! * `classify_bln_numeric_mode` and the baseline/ambiguity matchers are not
//!   ported; OSD sets only `tess_cn_matching`.
//! * `BLOB_CHOICE`'s x-height fields come from `DENORM::XHeightRange`, which
//!   only affects search metadata, not the rating/certainty/script values
//!   this subset returns.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

pub mod adaptmatch;
pub mod blobs;
pub mod clusttool;
pub mod cutoffs;
pub mod intfx;
pub mod intmatcher;
pub mod intproto;
pub mod loader;
pub mod normalis;
pub mod normproto;
pub mod params;
pub mod trainingsample;

pub use adaptmatch::{BlobChoice, StaticClassifier};
pub use intproto::{IntFeature, IntTemplates, read_int_templates};
pub use loader::load_static_classifier;
pub use params::ClassifyParams;
