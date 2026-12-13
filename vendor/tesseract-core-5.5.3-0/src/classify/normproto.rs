//! `normproto` loading and char-normalisation matching
//! (`classify/normmatch.cpp`, `classify/normfeat.h`).
//!
//! The OSD static classifier computes one 4-D character-normalisation feature
//! per blob and compares it against each class's norm prototypes. That match
//! becomes the per-class `char_norm_array` entry, which both the class pruner
//! and the integer matcher's CN correction consume.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::serialis::{SerialError, TFile};
use crate::ccutil::unicharset::Unicharset;

use super::clusttool::{ParamDesc, Prototype, read_param_desc, read_prototype, read_sample_size};
use super::params::ClassifyParams;

/// `NORM_PARAM_NAME` (normfeat.h:30).
pub const CHAR_NORM_Y: usize = 0;
pub const CHAR_NORM_LENGTH: usize = 1;
pub const CHAR_NORM_RX: usize = 2;
pub const CHAR_NORM_RY: usize = 3;
/// `LENGTH_COMPRESSION` (normfeat.h:26).
pub const LENGTH_COMPRESSION: f64 = 10.0;
/// `kWidthErrorWeighting` (normmatch.cpp:73).
const WIDTH_ERROR_WEIGHTING: f32 = 0.125;
/// `NO_CLASS` (dict/matchdefs.h:35).
pub const NO_CLASS: i32 = 0;

/// `NORM_PROTOS` (normmatch.cpp:41).
#[derive(Clone, Debug, Default)]
pub struct NormProtos {
    pub num_params: usize,
    pub param_desc: Vec<ParamDesc>,
    /// Prototypes indexed by unichar id.
    pub protos: Vec<Vec<Prototype>>,
}

/// `ReadNormProtos` (normmatch.cpp:174).
pub fn read_norm_protos(
    fp: &mut TFile,
    unicharset: &Unicharset,
) -> Result<NormProtos, SerialError> {
    let num_params = read_sample_size(fp)? as usize;
    let param_desc = read_param_desc(fp, num_params)?;
    let mut norm = NormProtos {
        num_params,
        param_desc,
        protos: vec![Vec::new(); unicharset.size()],
    };
    while let Some(line) = fp.fgets(100) {
        let text = String::from_utf8_lossy(&line);
        let mut tokens = text.split_whitespace();
        let (unichar, count) = match (tokens.next(), tokens.next()) {
            (Some(u), Some(c)) => (u, c),
            _ => continue,
        };
        let num_protos: usize = match count.parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        let known = unicharset.contains_unichar(unichar.as_bytes());
        let unichar_id = if known {
            Some(unicharset.unichar_to_id(unichar.as_bytes()))
        } else {
            None
        };
        for _ in 0..num_protos {
            let proto = read_prototype(fp, num_params)?;
            if let (Some(id), Some(p)) = (unichar_id, proto) {
                if id >= 0 && (id as usize) < norm.protos.len() {
                    norm.protos[id as usize].push(p);
                }
            }
        }
    }
    Ok(norm)
}

/// `NormEvidenceOf` (normmatch.cpp:52-65).
fn norm_evidence_of(mut norm_adj: f32, params: &ClassifyParams) -> f32 {
    norm_adj /= params.classify_norm_adj_midpoint as f32;
    if params.classify_norm_adj_curl == 3.0 {
        norm_adj = norm_adj * norm_adj * norm_adj;
    } else if params.classify_norm_adj_curl == 2.0 {
        norm_adj = norm_adj * norm_adj;
    } else {
        norm_adj = norm_adj.powf(params.classify_norm_adj_curl as f32);
    }
    1.0 / (1.0 + norm_adj)
}

/// `Classify::ComputeNormMatch` (normmatch.cpp:97).
pub fn compute_norm_match(
    class_id: i32,
    feature: &[f32; 4],
    norm: &NormProtos,
    params: &ClassifyParams,
) -> f32 {
    let mut class_id = class_id;
    if class_id as usize >= norm.protos.len() {
        class_id = NO_CLASS;
    }
    if class_id == NO_CLASS {
        let length = feature[CHAR_NORM_LENGTH];
        let rx = feature[CHAR_NORM_RX];
        let ry = feature[CHAR_NORM_RY];
        let m = length * length * 500.0 + rx * rx * 8000.0 + ry * ry * 8000.0;
        return 1.0 - norm_evidence_of(m, params);
    }
    let protos = &norm.protos[class_id as usize];
    if protos.is_empty() {
        // Avoid FP overflow in NormEvidenceOf (normmatch.cpp:131).
        return 1.0;
    }
    let mut best = f32::MAX;
    for proto in protos {
        let mut delta = feature[CHAR_NORM_Y] - proto.mean[CHAR_NORM_Y];
        let mut m = delta * delta * proto.weight[CHAR_NORM_Y];
        delta = feature[CHAR_NORM_RX] - proto.mean[CHAR_NORM_RX];
        m += delta * delta * proto.weight[CHAR_NORM_RX];
        delta = feature[CHAR_NORM_RY] - proto.mean[CHAR_NORM_RY];
        let mut width = delta * delta * proto.weight[CHAR_NORM_RY];
        width *= WIDTH_ERROR_WEIGHTING;
        m += width;
        if m < best {
            best = m;
        }
    }
    1.0 - norm_evidence_of(best, params)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proto(mean: [f32; 4], var: f32) -> Prototype {
        Prototype {
            significant: true,
            merged: false,
            style: super::super::clusttool::ProtoStyle::Elliptical,
            num_samples: 1,
            mean: mean.to_vec(),
            total_magnitude: 1.0,
            log_magnitude: 0.0,
            variance: vec![var; 4],
            magnitude: vec![1.0; 4],
            weight: vec![1.0 / var; 4],
        }
    }

    #[test]
    fn missing_class_is_the_noise_kludge() {
        let params = ClassifyParams::default();
        let norm = NormProtos {
            num_params: 4,
            param_desc: Vec::new(),
            protos: vec![vec![proto([0.0, 0.0, 0.0, 0.0], 1.0)]],
        };
        // Class 0 is NO_CLASS, so the noise formula is used even though a
        // prototype exists (upstream quirk: NO_CLASS == 0).
        let f = [0.0, 0.0, 0.0, 0.0];
        assert_eq!(compute_norm_match(0, &f, &norm, &params), 0.0);
        // Class 1 is beyond the prototype table -> same kludge.
        assert_eq!(compute_norm_match(1, &f, &norm, &params), 0.0);
    }

    #[test]
    fn best_prototype_wins_and_variances_weighted() {
        let params = ClassifyParams::default();
        let norm = NormProtos {
            num_params: 4,
            param_desc: Vec::new(),
            protos: vec![Vec::new(), vec![proto([0.2, 0.2, 0.2, 0.2], 0.01)]],
        };
        let f = [0.2, 0.2, 0.2, 0.2];
        // Exact match: distance 0 -> evidence 1 -> match 0.
        assert_eq!(compute_norm_match(1, &f, &norm, &params), 0.0);
        let f = [0.3, 0.2, 0.2, 0.2];
        assert!(compute_norm_match(1, &f, &norm, &params) > 0.0);
    }
}
