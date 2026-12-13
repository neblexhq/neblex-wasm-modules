//! `InitAdaptiveClassifier`'s required components
//! (`classify/adaptmatch.cpp:527-557`) for the OSD static classifier.
//!
//! It loads the legacy unicharset plus inttemp/pffmtable/normproto and skips
//! the optional shapetable (osd.traineddata has none). The adaptive template
//! file (`imagefile.a`) is never read: OSD only uses the static path.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::tessdatamanager::{TessdataManager, TessdataType};
use crate::ccutil::unicharset::Unicharset;

use super::adaptmatch::StaticClassifier;
use super::cutoffs::read_new_cutoffs;
use super::intproto::read_int_templates;
use super::normproto::read_norm_protos;
use super::params::ClassifyParams;

/// Build the OSD static classifier from a loaded `.traineddata`.
///
/// Returns `None` when a required component is missing or malformed, which
/// mirrors the C++ `ASSERT_HOST(GetComponent(...))` contract at the callers.
pub fn load_static_classifier(
    mgr: &TessdataManager,
    params: ClassifyParams,
) -> Option<StaticClassifier> {
    let mut fp = mgr.get_component(TessdataType::Unicharset)?;
    let mut unicharset = Unicharset::new();
    unicharset.load_from_file(&mut fp).ok()?;

    let mut fp = mgr.get_component(TessdataType::IntTemp)?;
    let templates = read_int_templates(&mut fp).ok()?;

    // Shapetable is optional and absent from osd; skip it entirely.
    let mut fp = mgr.get_component(TessdataType::PffmTable)?;
    let cutoffs = read_new_cutoffs(&mut fp, &unicharset).ok()?;

    let mut fp = mgr.get_component(TessdataType::NormProto)?;
    let norm = read_norm_protos(&mut fp, &unicharset).ok()?;

    Some(StaticClassifier::new(
        templates, cutoffs, norm, unicharset, params,
    ))
}
