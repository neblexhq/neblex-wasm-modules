//! The class pruner and integer matcher
//! (`classify/intmatcher.cpp:127-1155`, `classify/intmatcher.h`).
//!
//! `Classify::PruneClasses` scores every class in the 3-D quantised feature
//! space, applies the expected-feature/cutoff/x-height corrections and sorts
//! the survivors with the upstream heap sort. `IntegerMatcher::Match` then
//! measures one class's prototypes against the features, accumulating
//! config evidence, and reports a 0..1 rating.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::unicharset::Unicharset;

use super::intproto::{
    CLASS_PRUNER_CLASS_MASK, IntClass, IntTemplates, MAX_NUM_CONFIGS, MAX_NUM_PROTOS,
    MAX_PROTO_INDEX, NUM_CP_BUCKETS, NUM_PP_BUCKETS, PROTOS_PER_PROTO_SET, WERDS_PER_CP_VECTOR,
};

/// `CP_RESULT_STRUCT` (intmatcher.h:38).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CpResult {
    pub rating: f32,
    pub class: i32,
}

/// `offset_table` (intmatcher.cpp:42): trailing-zero index of a byte.
fn offset_table(byte: u8) -> u8 {
    if byte == 0 {
        255
    } else {
        byte.trailing_zeros() as u8
    }
}

/// `next_table` (intmatcher.cpp:53): clear the lowest set bit.
fn next_table(byte: u8) -> u8 {
    byte & byte.wrapping_sub(1)
}

/// `ClassPruner` (intmatcher.cpp:127).
struct ClassPruner {
    max_classes: usize,
    class_count: Vec<i32>,
    norm_count: Vec<i32>,
    sort_key: Vec<i32>,
    sort_index: Vec<i32>,
    pruning_threshold: i32,
    num_features: i32,
    num_classes: usize,
}

impl ClassPruner {
    fn new(max_classes: usize) -> Self {
        let rounded = round_up(max_classes, WERDS_PER_CP_VECTOR * 32 / 2);
        ClassPruner {
            max_classes,
            class_count: vec![0; rounded],
            norm_count: vec![0; rounded],
            sort_key: vec![0; rounded + 1],
            sort_index: vec![0; rounded + 1],
            pruning_threshold: 0,
            num_features: 0,
            num_classes: 0,
        }
    }

    /// `ComputeScores` (intmatcher.cpp:160).
    fn compute_scores(
        &mut self,
        templates: &IntTemplates,
        features: &[super::intproto::IntFeature],
    ) {
        self.num_features = features.len() as i32;
        for feature in features {
            let mut class_id = 0usize;
            let x = (feature.x as usize * NUM_CP_BUCKETS) >> 8;
            let y = (feature.y as usize * NUM_CP_BUCKETS) >> 8;
            let theta = (feature.theta as usize * NUM_CP_BUCKETS) >> 8;
            for pruner in &templates.class_pruners {
                let base = (x * NUM_CP_BUCKETS + y) * NUM_CP_BUCKETS * WERDS_PER_CP_VECTOR
                    + theta * WERDS_PER_CP_VECTOR;
                for word in 0..WERDS_PER_CP_VECTOR {
                    let mut pruner_word = pruner[base + word];
                    // BITS_PER_WERD / NUM_BITS_PER_CLASS = 16 classes per word.
                    for _ in 0..16 {
                        self.class_count[class_id] +=
                            (pruner_word & CLASS_PRUNER_CLASS_MASK) as i32;
                        class_id += 1;
                        pruner_word >>= 2;
                    }
                }
            }
        }
    }

    /// `AdjustForExpectedNumFeatures` (intmatcher.cpp:230).
    fn adjust_for_expected_num_features(&mut self, expected: &[u16], cutoff_strength: i32) {
        for (class_id, &expected) in expected.iter().enumerate().take(self.max_classes) {
            let exp = i32::from(expected);
            if self.num_features < exp {
                let deficit = exp - self.num_features;
                self.class_count[class_id] -= self.class_count[class_id] * deficit
                    / (self.num_features * cutoff_strength + deficit);
            }
        }
    }

    /// `DisableDisabledClasses` (intmatcher.cpp:242).
    fn disable_disabled_classes(&mut self, unicharset: &Unicharset) {
        for class_id in 0..self.max_classes {
            if !unicharset.get_enabled(class_id as i32) {
                self.class_count[class_id] = 0;
            }
        }
    }

    /// `DisableFragments` (intmatcher.cpp:251).
    fn disable_fragments(&mut self, unicharset: &Unicharset) {
        for class_id in 0..self.max_classes {
            if unicharset.properties(class_id).fragment.is_some() {
                self.class_count[class_id] = 0;
            }
        }
    }

    /// `NormalizeForXheight` (intmatcher.cpp:265).
    fn normalize_for_xheight(&mut self, norm_multiplier: i32, normalization_factors: &[u8]) {
        for (class_id, &factor) in normalization_factors
            .iter()
            .enumerate()
            .take(self.max_classes)
        {
            self.norm_count[class_id] =
                self.class_count[class_id] - ((norm_multiplier * i32::from(factor)) >> 8);
        }
    }

    /// `PruneAndSort` (intmatcher.cpp:282).
    fn prune_and_sort(
        &mut self,
        pruning_factor: i32,
        keep_this: i32,
        max_of_non_fragments: bool,
        unicharset: &Unicharset,
    ) {
        let mut max_count = 0;
        for c in 0..self.max_classes {
            if self.norm_count[c] > max_count
                && (!max_of_non_fragments || unicharset.properties(c).fragment.is_none())
            {
                max_count = self.norm_count[c];
            }
        }
        self.pruning_threshold = (max_count * pruning_factor) >> 8;
        if self.pruning_threshold < 1 {
            self.pruning_threshold = 1;
        }
        self.num_classes = 0;
        for class_id in 0..self.max_classes {
            if self.norm_count[class_id] >= self.pruning_threshold || class_id as i32 == keep_this {
                self.num_classes += 1;
                self.sort_index[self.num_classes] = class_id as i32;
                self.sort_key[self.num_classes] = self.norm_count[class_id];
            }
        }
        if self.num_classes > 1 {
            heap_sort(self.num_classes, &mut self.sort_key, &mut self.sort_index);
        }
    }

    /// `SetupResults` (intmatcher.cpp:369).
    fn setup_results(&self) -> Vec<CpResult> {
        let denom = CLASS_PRUNER_CLASS_MASK as f32 * self.num_features as f32;
        let mut results = Vec::with_capacity(self.num_classes);
        for c in 0..self.num_classes {
            results.push(CpResult {
                class: self.sort_index[self.num_classes - c],
                rating: 1.0 - self.sort_key[self.num_classes - c] as f32 / denom,
            });
        }
        results
    }
}

fn round_up(value: usize, multiple: usize) -> usize {
    value.div_ceil(multiple) * multiple
}

/// `HeapSort` (intmatcher.cpp:81), transcribed with the C++'s 1-based arrays.
fn heap_sort(n: usize, ra: &mut [i32], rb: &mut [i32]) {
    let mut l = (n >> 1) + 1;
    let mut ir = n;
    loop {
        let (rra, rrb);
        if l > 1 {
            l -= 1;
            rra = ra[l];
            rrb = rb[l];
        } else {
            rra = ra[ir];
            rrb = rb[ir];
            ra[ir] = ra[1];
            rb[ir] = rb[1];
            ir -= 1;
            if ir == 1 {
                ra[1] = rra;
                rb[1] = rrb;
                return;
            }
        }
        let mut i = l;
        let mut j = l << 1;
        while j <= ir {
            if j < ir && ra[j] < ra[j + 1] {
                j += 1;
            }
            if rra < ra[j] {
                ra[i] = ra[j];
                rb[i] = rb[j];
                i = j;
                j += i;
            } else {
                j = ir + 1;
            }
        }
        ra[i] = rra;
        rb[i] = rrb;
    }
}

/// `Classify::PruneClasses` (intmatcher.cpp:422).
pub fn prune_classes(
    templates: &IntTemplates,
    features: &[super::intproto::IntFeature],
    keep_this: i32,
    normalization_factors: &[u8],
    expected_num_features: &[u16],
    unicharset: &Unicharset,
    params: &super::params::ClassifyParams,
) -> Vec<CpResult> {
    let mut pruner = ClassPruner::new(templates.num_classes as usize);
    pruner.compute_scores(templates, features);
    pruner.adjust_for_expected_num_features(
        expected_num_features,
        params.classify_cp_cutoff_strength,
    );
    // shape_table_ is null for osd, so disabled classes and fragments apply.
    pruner.disable_disabled_classes(unicharset);
    if params.disable_character_fragments {
        pruner.disable_fragments(unicharset);
    }
    pruner.normalize_for_xheight(
        params.classify_class_pruner_multiplier,
        normalization_factors,
    );
    pruner.prune_and_sort(
        params.classify_class_pruner_threshold,
        keep_this,
        true,
        unicharset,
    );
    pruner.setup_results()
}

/// `ScratchEvidence` (intmatcher.h:63).
struct ScratchEvidence {
    feature_evidence: [u8; MAX_NUM_CONFIGS],
    sum_feature_evidence: [i32; MAX_NUM_CONFIGS],
    proto_evidence: Vec<[u8; MAX_PROTO_INDEX]>,
}

impl ScratchEvidence {
    fn new() -> Self {
        ScratchEvidence {
            feature_evidence: [0; MAX_NUM_CONFIGS],
            sum_feature_evidence: [0; MAX_NUM_CONFIGS],
            proto_evidence: vec![[0; MAX_PROTO_INDEX]; MAX_NUM_PROTOS],
        }
    }
    fn clear(&mut self, class: &IntClass) {
        let nc = class.num_configs as usize;
        let np = class.num_protos as usize;
        self.sum_feature_evidence[..nc].fill(0);
        for p in self.proto_evidence[..np].iter_mut() {
            p.fill(0);
        }
    }
    fn clear_feature_evidence(&mut self, class: &IntClass) {
        self.feature_evidence[..class.num_configs as usize].fill(0);
    }
    /// `UpdateSumOfProtoEvidences` (intmatcher.cpp:1064).
    fn update_sum_of_proto_evidences(&mut self, class: &IntClass, config_mask: u32) {
        let num_protos = class.num_protos as usize;
        for ps in 0..class.num_proto_sets as usize {
            let proto_set = &class.proto_sets[ps];
            let base = ps * PROTOS_PER_PROTO_SET;
            for proto_num in 0..PROTOS_PER_PROTO_SET {
                let actual = base + proto_num;
                if actual >= num_protos {
                    break;
                }
                let mut temp = 0i32;
                let len = (class.proto_lengths[actual] as usize).min(MAX_PROTO_INDEX);
                for i in 0..len {
                    temp += i32::from(self.proto_evidence[actual][i]);
                }
                let mut config_word = proto_set.protos[proto_num].configs[0] & config_mask;
                let mut config = 0usize;
                while config_word != 0 {
                    if config_word & 1 != 0 {
                        self.sum_feature_evidence[config] += temp;
                    }
                    config += 1;
                    config_word >>= 1;
                }
            }
        }
    }
    /// `NormalizeSums` (intmatcher.cpp:1103).
    fn normalize_sums(&mut self, class: &IntClass, num_features: i32) {
        for i in 0..(class.num_configs as usize).min(MAX_NUM_CONFIGS) {
            self.sum_feature_evidence[i] = (self.sum_feature_evidence[i] << 8)
                / (num_features + i32::from(class.config_lengths[i]));
        }
    }
}

/// `IntegerMatcher` (intmatcher.h:73).
pub struct IntegerMatcher {
    similarity_evidence_table: [u8; 512],
    evidence_table_mask: u32,
    mult_trunc_shift_bits: u32,
    table_trunc_shift_bits: u32,
    evidence_mult_mask: u32,
}

/// The result of `Match` for one class.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MatchResult {
    pub rating: f32,
    pub config: u8,
    pub feature_misses: u16,
    /// `(config_id, raw_rating)` for every config.
    pub fonts: Vec<(u8, i32)>,
}

impl Default for IntegerMatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl IntegerMatcher {
    /// Constructor (intmatcher.cpp:663) and `kSE*` constants.
    pub fn new() -> Self {
        const K_SE_TABLE_BITS: u32 = 9;
        const K_SIMILARITY_CENTER: f64 = 0.0075;
        let mut table = [0u8; 512];
        for (i, slot) in table.iter_mut().enumerate() {
            let int_similarity = (i as u32) << (27 - K_SE_TABLE_BITS);
            let similarity = f64::from(int_similarity) / 65536.0 / 65536.0;
            let mut evidence = similarity / K_SIMILARITY_CENTER;
            evidence = 255.0 / (evidence * evidence + 1.0);
            *slot = (evidence + 0.5) as u8;
        }
        // kEvidenceTableBits=9, kIntEvidenceTruncBits=14, kSETableBits=9:
        // evidence_table_mask = ((1<<9)-1) << (9-9) = 511,
        // mult_trunc_shift_bits = 14-14 = 0,
        // table_trunc_shift_bits = 27-9-0 = 18.
        let evidence_table_mask = (1u32 << 9) - 1;
        let mult_trunc_shift_bits = 0u32;
        let table_trunc_shift_bits = 27 - 9;
        IntegerMatcher {
            similarity_evidence_table: table,
            evidence_table_mask,
            mult_trunc_shift_bits,
            table_trunc_shift_bits,
            evidence_mult_mask: (1 << 14) - 1,
        }
    }

    /// `Match` (intmatcher.cpp:477), with `ProtoMask`/`ConfigMask` all ones
    /// (the static classifier passes `AllProtosOn`/`AllConfigsOn`).
    pub fn match_class(
        &self,
        class: &IntClass,
        features: &[super::intproto::IntFeature],
    ) -> MatchResult {
        let mut tables = ScratchEvidence::new();
        tables.clear(class);
        let mut feature_misses = 0u16;
        for (i, feature) in features.iter().enumerate() {
            let csum = self.update_tables_for_feature(
                class,
                0xFFFF_FFFF,
                0xFFFF_FFFF,
                i,
                feature,
                &mut tables,
            );
            if csum == 0 {
                feature_misses += 1;
            }
        }
        tables.update_sum_of_proto_evidences(class, 0xFFFF_FFFF);
        tables.normalize_sums(class, features.len() as i32);
        self.find_best_match(class, &tables, feature_misses)
    }

    /// `UpdateTablesForFeature` (intmatcher.cpp:741).
    fn update_tables_for_feature(
        &self,
        class: &IntClass,
        proto_mask: u32,
        config_mask: u32,
        _feature_num: usize,
        feature: &super::intproto::IntFeature,
        tables: &mut ScratchEvidence,
    ) -> i32 {
        tables.clear_feature_evidence(class);
        let x_addr = (feature.x as usize >> 2) << 1;
        let y_addr = (NUM_PP_BUCKETS << 1) + ((feature.y as usize >> 2) << 1);
        let theta_addr = (NUM_PP_BUCKETS << 2) + ((feature.theta as usize >> 2) << 1);
        for (ps, proto_set) in class.proto_sets.iter().enumerate() {
            let pp = &proto_set.proto_pruner;
            for half in 0..2usize {
                let proto_num = half * (PROTOS_PER_PROTO_SET >> 1);
                let actual_base = ps * PROTOS_PER_PROTO_SET + proto_num;
                // ProtoMask is a bit vector; AllProtosOn is all ones, and the
                // C++ advances one 32-bit word per half. Keep the mask argument
                // for future adapted matching but the static path is all ones.
                let mask = proto_mask;
                let proto_word =
                    pp[half + x_addr] & pp[half + y_addr] & pp[half + theta_addr] & mask;
                if proto_word == 0 {
                    continue;
                }
                let mut proto_word = proto_word;
                let mut proto_byte = (proto_word & 0xff) as u8;
                proto_word >>= 8;
                let mut proto_word_offset = 0usize;
                while proto_word != 0 || proto_byte != 0 {
                    while proto_byte == 0 {
                        proto_byte = (proto_word & 0xff) as u8;
                        proto_word >>= 8;
                        proto_word_offset += 8;
                    }
                    let proto_offset = offset_table(proto_byte) as usize + proto_word_offset;
                    proto_byte = next_table(proto_byte);
                    let proto = &proto_set.protos[proto_num + proto_offset];
                    let config_word = proto.configs[0];
                    let mut a3 = (i32::from(proto.a) * (i32::from(feature.x) - 128)) * 2
                        - i32::from(proto.b) * (i32::from(feature.y) - 128)
                        + i32::from(proto.c) * 512;
                    let mut m3 = (feature.theta.wrapping_sub(proto.angle) as i8) as i32 * 128 * 2;
                    if a3 < 0 {
                        a3 = !a3;
                    }
                    if m3 < 0 {
                        m3 = !m3;
                    }
                    a3 >>= self.mult_trunc_shift_bits;
                    m3 >>= self.mult_trunc_shift_bits;
                    if a3 as u32 > self.evidence_mult_mask {
                        a3 = self.evidence_mult_mask as i32;
                    }
                    if m3 as u32 > self.evidence_mult_mask {
                        m3 = self.evidence_mult_mask as i32;
                    }
                    let mut a4 =
                        (a3 as u32).wrapping_mul(a3 as u32) + (m3 as u32).wrapping_mul(m3 as u32);
                    a4 >>= self.table_trunc_shift_bits;
                    let evidence = if a4 > self.evidence_table_mask {
                        0
                    } else {
                        self.similarity_evidence_table[a4 as usize]
                    };
                    let mut config_word = config_word & config_mask;
                    let mut config_byte = 0u8;
                    let mut feature_evidence_index = 0usize;
                    while config_word != 0 || config_byte != 0 {
                        while config_byte == 0 {
                            config_byte = (config_word & 0xff) as u8;
                            config_word >>= 8;
                            feature_evidence_index += 8;
                        }
                        let config_offset =
                            offset_table(config_byte) as usize + feature_evidence_index - 8;
                        config_byte = next_table(config_byte);
                        if evidence > tables.feature_evidence[config_offset] {
                            tables.feature_evidence[config_offset] = evidence;
                        }
                    }
                    let actual = actual_base + proto_offset;
                    let mut proto_index =
                        class.proto_lengths[actual].min(MAX_PROTO_INDEX as u8) as usize;
                    let mut ev = evidence;
                    let mut j = 0usize;
                    while ev > 0 && proto_index > 0 {
                        if ev > tables.proto_evidence[actual][j] {
                            std::mem::swap(&mut tables.proto_evidence[actual][j], &mut ev);
                        }
                        proto_index -= 1;
                        j += 1;
                    }
                }
            }
        }
        let mut sum = 0i32;
        for c in 0..class.num_configs as usize {
            let ev = i32::from(tables.feature_evidence[c]);
            sum += ev;
            tables.sum_feature_evidence[c] += ev;
        }
        sum
    }

    /// `FindBestMatch` (intmatcher.cpp:1116).
    fn find_best_match(
        &self,
        class: &IntClass,
        tables: &ScratchEvidence,
        feature_misses: u16,
    ) -> MatchResult {
        let mut best_match = 0i32;
        let mut config = 0u8;
        let mut fonts = Vec::with_capacity(class.num_configs as usize);
        for c in 0..(class.num_configs as usize).min(MAX_NUM_CONFIGS) {
            let rating = tables.sum_feature_evidence[c];
            if rating > best_match {
                config = c as u8;
                best_match = rating;
            }
            fonts.push((c as u8, rating));
        }
        MatchResult {
            rating: best_match as f32 / 65536.0,
            config,
            feature_misses,
            fonts,
        }
    }

    /// `ApplyCNCorrection` (intmatcher.cpp:1147).
    pub fn apply_cn_correction(
        rating: f32,
        blob_length: i32,
        normalization_factor: i32,
        matcher_multiplier: i32,
    ) -> f32 {
        let divisor = blob_length + matcher_multiplier;
        if divisor == 0 {
            1.0
        } else {
            (rating * blob_length as f32
                + (matcher_multiplier * normalization_factor) as f32 / 256.0f32)
                / divisor as f32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heapsort_matches_cpp_example() {
        // Input keys 1..=5 in 1-based form; expect ascending heap-sorted keys.
        let mut key = vec![0, 3, 1, 5, 2, 4];
        let mut idx = vec![0, 0, 1, 2, 3, 4];
        heap_sort(5, &mut key, &mut idx);
        assert_eq!(&key[1..], &[1, 2, 3, 4, 5]);
        // The heap sort is not stable; this is the order the upstream
        // algorithm produces for this input.
        assert_eq!(&idx[1..], &[1, 3, 0, 4, 2]);
    }

    #[test]
    fn cn_correction_is_cpp_float_math() {
        let expected = (0.5f32 * 10.0 + 10.0 * 128.0 / 256.0) / 20.0;
        assert_eq!(
            IntegerMatcher::apply_cn_correction(0.5, 10, 128, 10),
            expected
        );
        assert_eq!(IntegerMatcher::apply_cn_correction(0.5, 0, 0, 0), 1.0);
    }

    #[test]
    fn similarity_table_endpoints() {
        let m = IntegerMatcher::new();
        // i = 0: similarity 0 -> evidence 255.
        assert_eq!(m.similarity_evidence_table[0], 255);
        // i = 511: similarity ~ 511*2^18/2^32 ~ 0.0312 -> evidence 14.
        assert_eq!(m.similarity_evidence_table[511], 14);
        assert_eq!(m.evidence_table_mask, 511);
        assert_eq!(m.table_trunc_shift_bits, 18);
    }
}
