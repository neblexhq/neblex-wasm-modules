//! The static-classifier half of `Classify::AdaptiveClassifier`
//! (`classify/adaptmatch.cpp`, `classify/float2int.cpp`).
//!
//! OSD forces `tess_cn_matching=true`/`tess_bn_matching=false`
//! (osdetect.cpp:318-319), so `DoAdaptiveMatch` always takes
//! `CharNormClassifier`: char-normalise, prune classes, run the integer
//! matcher, apply the CN correction, then the shared filter/sort/choice
//! conversion. No adaptive learning, ambigs or shape table is involved.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::trand::{clip_to_range, int_cast_rounded};
use crate::ccutil::unicharset::Unicharset;
use crate::textord::lgsort;

use super::blobs::TBlob;
use super::cutoffs::read_new_cutoffs;
use super::intfx::{IntFxResult, blob_to_training_sample};
use super::intmatcher::{IntegerMatcher, MatchResult, prune_classes};
use super::intproto::IntTemplates;
use super::normproto::{NormProtos, compute_norm_match, read_norm_protos};
use super::params::ClassifyParams;
use super::trainingsample::TrainingSample;

/// `INT_CHAR_NORM_RANGE` (intproto.h:118).
const INT_CHAR_NORM_RANGE: i32 = 256;
/// `MAX_MATCHES` (adaptmatch.cpp:82).
const MAX_MATCHES: usize = 10;
/// `WORST_POSSIBLE_RATING` (adaptmatch.cpp:91).
const WORST_POSSIBLE_RATING: f32 = 0.0;
/// `UNICHAR_SPACE` (ccutil/unicharset.h:36).
pub const UNICHAR_SPACE: i32 = 0;
/// `INVALID_UNICHAR_ID` (ccutil/unicharset.h).
pub const INVALID_UNICHAR_ID: i32 = -1;

/// `UnicharRating` (classify/shapetable.h:38).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnicharRating {
    pub unichar_id: i32,
    pub rating: f32,
    pub adapted: bool,
    pub config: u8,
    pub feature_misses: u16,
    pub fonts: Vec<(u8, i32)>,
}

impl From<&MatchResult> for UnicharRating {
    fn from(m: &MatchResult) -> Self {
        UnicharRating {
            unichar_id: 0,
            rating: m.rating,
            adapted: false,
            config: m.config,
            feature_misses: m.feature_misses,
            fonts: m.fonts.clone(),
        }
    }
}

/// One `BLOB_CHOICE` as far as OSD consumes it (ratings + script id).
#[derive(Clone, Debug, PartialEq)]
pub struct BlobChoice {
    pub unichar_id: i32,
    pub rating: f32,
    pub certainty: f32,
    pub script_id: i32,
    pub adapted: bool,
    /// `BCC_STATIC_CLASSIFIER` / `BCC_SPECKLE_CLASSIFIER`
    /// (classify/blobclass.h). `false` for the static classifier.
    pub speckle: bool,
}

/// `ADAPT_RESULTS` (adaptmatch.cpp:93).
#[derive(Clone, Debug, Default)]
struct AdaptResults {
    blob_length: i32,
    has_nonfragment: bool,
    best_unichar_id: i32,
    best_match_index: i32,
    best_rating: f32,
    matches: Vec<UnicharRating>,
}

impl AdaptResults {
    fn initialize() -> Self {
        let mut r = AdaptResults {
            blob_length: i32::MAX,
            ..Default::default()
        };
        r.compute_best();
        r
    }

    /// `ADAPT_RESULTS::ComputeBest` (adaptmatch.cpp:110).
    fn compute_best(&mut self) {
        self.best_unichar_id = INVALID_UNICHAR_ID;
        self.best_match_index = -1;
        self.best_rating = WORST_POSSIBLE_RATING;
        for (i, m) in self.matches.iter().enumerate() {
            if m.rating > self.best_rating {
                self.best_rating = m.rating;
                self.best_unichar_id = m.unichar_id;
                self.best_match_index = i as i32;
            }
        }
    }
}

/// `SortDescendingRating` (adaptmatch.cpp:131).
fn sort_descending(a: &UnicharRating, b: &UnicharRating) -> bool {
    if a.rating != b.rating {
        a.rating > b.rating
    } else {
        a.unichar_id < b.unichar_id
    }
}

fn is_fragment(unicharset: &Unicharset, id: i32) -> bool {
    id >= 0
        && (id as usize) < unicharset.size()
        && unicharset.properties(id as usize).fragment.is_some()
}

fn id_to_unichar(unicharset: &Unicharset, id: i32) -> &[u8] {
    if id >= 0 && (id as usize) < unicharset.size() {
        unicharset.id_to_unichar(id)
    } else {
        b""
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// `Classify::AddNewResult` (adaptmatch.cpp:986).
fn add_new_result(
    new_result: UnicharRating,
    results: &mut AdaptResults,
    unicharset: &Unicharset,
    params: &ClassifyParams,
) {
    let old_match = results
        .matches
        .iter()
        .position(|m| m.unichar_id == new_result.unichar_id);
    if f64::from(new_result.rating) + params.matcher_bad_match_pad < f64::from(results.best_rating)
        || old_match.is_some_and(|i| new_result.rating <= results.matches[i].rating)
    {
        return;
    }
    if !is_fragment(unicharset, new_result.unichar_id) {
        results.has_nonfragment = true;
    }
    match old_match {
        Some(i) => results.matches[i].rating = new_result.rating,
        None => results.matches.push(new_result.clone()),
    }
    if new_result.rating > results.best_rating && !is_fragment(unicharset, new_result.unichar_id) {
        results.best_match_index = old_match.map_or(results.matches.len() as i32 - 1, |i| i as i32);
        results.best_rating = new_result.rating;
        results.best_unichar_id = new_result.unichar_id;
    }
}

/// `Classify::ComputeCorrectedRating` (adaptmatch.cpp:1171).
#[allow(clippy::too_many_arguments)]
fn compute_corrected_rating(
    unichar_id: i32,
    im_rating: f32,
    feature_misses: u16,
    bottom: i32,
    top: i32,
    blob_length: i32,
    matcher_multiplier: i32,
    cn_factors: &[u8],
    unicharset: &Unicharset,
    params: &ClassifyParams,
) -> f64 {
    let cn_corrected = IntegerMatcher::apply_cn_correction(
        1.0f32 - im_rating,
        blob_length,
        i32::from(cn_factors[unichar_id as usize]),
        matcher_multiplier,
    ) as f64;
    let miss_penalty = params.tessedit_class_miss_scale * f64::from(feature_misses);
    let mut vertical_penalty = 0.0f64;
    if !unicharset.get_isalpha(unichar_id)
        && !unicharset.get_isdigit(unichar_id)
        && cn_factors[unichar_id as usize] != 0
        && params.classify_misfit_junk_penalty > 0.0
    {
        let props = unicharset.properties(unichar_id as usize);
        if top < i32::from(props.min_top)
            || top > i32::from(props.max_top)
            || bottom < i32::from(props.min_bottom)
            || bottom > i32::from(props.max_bottom)
        {
            vertical_penalty = params.classify_misfit_junk_penalty;
        }
    }
    let mut result = 1.0 - (cn_corrected + miss_penalty + vertical_penalty);
    if result < f64::from(WORST_POSSIBLE_RATING) {
        result = f64::from(WORST_POSSIBLE_RATING);
    }
    result
}

/// `Classify::ComputeIntCharNormArray` (float2int.cpp:55).
fn compute_char_norm_array(
    norm_feature: &[f32; 4],
    templates: &IntTemplates,
    unicharset: &Unicharset,
    norm: &NormProtos,
    params: &ClassifyParams,
) -> Vec<u8> {
    let mut array = vec![0u8; unicharset.size()];
    for (i, slot) in array.iter_mut().enumerate() {
        if i < templates.num_classes as usize {
            let adjust = (INT_CHAR_NORM_RANGE as f32
                * compute_norm_match(i as i32, norm_feature, norm, params))
                as i32;
            *slot = clip_to_range(adjust, 0, INT_CHAR_NORM_RANGE - 1) as u8;
        } else {
            *slot = (INT_CHAR_NORM_RANGE - 1) as u8;
        }
    }
    array
}

/// `Classify::CharNormTrainingSample` (adaptmatch.cpp:1288) when there is no
/// shape table. Returns `(inner_blob_length, ratings)`.
fn char_norm_training_sample(
    sample: &TrainingSample,
    templates: &IntTemplates,
    unicharset: &Unicharset,
    norm: &NormProtos,
    cutoffs: &[u16],
    matcher: &IntegerMatcher,
    params: &ClassifyParams,
) -> (i32, Vec<UnicharRating>) {
    let geo_bottom = sample.geo_feature(super::trainingsample::GEO_BOTTOM);
    let geo_top = sample.geo_feature(super::trainingsample::GEO_TOP);
    let norm_feature = *sample.cn_feature();
    let char_norm_array =
        compute_char_norm_array(&norm_feature, templates, unicharset, norm, params);
    let num_pruner_classes = unicharset.size().max(templates.num_classes as usize);
    let mut pruner_norm_array = vec![0u8; num_pruner_classes];
    // ComputeCharNormArrays with shape_table_ == nullptr computes the same
    // array for both; the C++ loop only writes unicharset.size() entries.
    pruner_norm_array[..unicharset.size()].copy_from_slice(&char_norm_array);

    // adapt_results->BlobLength = int(ActualOutlineLength * 20 + 0.5f).
    let actual_outline_length = (f64::from(norm_feature[super::normproto::CHAR_NORM_LENGTH])
        * super::normproto::LENGTH_COMPRESSION) as f32;
    let blob_length = (actual_outline_length * 20.0 + 0.5f32) as i32;

    let cp_results = prune_classes(
        templates,
        sample.features(),
        -1,
        &pruner_norm_array,
        cutoffs,
        unicharset,
        params,
    );

    let mut adapt = AdaptResults {
        blob_length,
        ..Default::default()
    };
    for cp in &cp_results {
        let class_id = cp.class;
        let int_result = matcher.match_class(
            templates.classes[class_id as usize]
                .as_ref()
                .expect("pruned class must exist"),
            sample.features(),
        );
        // ExpandShapesAndApplyCorrections with classes == nullptr and no
        // shape table: only the enabled check and rating correction remain.
        if unicharset.get_enabled(class_id) {
            let rating = compute_corrected_rating(
                class_id,
                int_result.rating,
                int_result.feature_misses,
                geo_bottom,
                geo_top,
                blob_length,
                params.classify_integer_matcher_multiplier,
                &char_norm_array,
                unicharset,
                params,
            );
            let result = UnicharRating {
                unichar_id: class_id,
                rating: rating as f32,
                adapted: false,
                config: int_result.config,
                feature_misses: int_result.feature_misses,
                fonts: int_result.fonts,
            };
            add_new_result(result, &mut adapt, unicharset, params);
        }
    }
    if adapt.matches.len() > 1 {
        lgsort::sort_by(&mut adapt.matches, sort_descending);
    }
    (blob_length, adapt.matches)
}

/// `Classify::RemoveBadMatches` (adaptmatch.cpp:1942) in non-numeric mode.
fn remove_bad_matches(results: &mut AdaptResults, params: &ClassifyParams) {
    let threshold = f64::from(results.best_rating) - params.matcher_bad_match_pad;
    results.matches.retain(|m| f64::from(m.rating) >= threshold);
}

/// `Classify::RemoveExtraPuncs` (adaptmatch.cpp:1999).
fn remove_extra_puncs(results: &mut AdaptResults, unicharset: &Unicharset) {
    const PUNC_CHARS: &[u8] = b". , ; : / ` ~ ' - = \\ | \" ! _ ^";
    const DIGIT_CHARS: &[u8] = b"0 1 2 3 4 5 6 7 8 9";
    let mut punc_count = 0;
    let mut digit_count = 0;
    let mut kept = Vec::with_capacity(results.matches.len());
    for m in &results.matches {
        let text = id_to_unichar(unicharset, m.unichar_id);
        let mut keep = true;
        if contains_bytes(PUNC_CHARS, text) {
            if punc_count >= 2 {
                keep = false;
            }
            punc_count += 1;
        } else if contains_bytes(DIGIT_CHARS, text) {
            if digit_count >= 1 {
                keep = false;
            }
            digit_count += 1;
        }
        if keep {
            kept.push(m.clone());
        }
    }
    results.matches = kept;
}

/// `Classify::ClassifyAsNoise` (adaptmatch.cpp:1347).
fn classify_as_noise(results: &mut AdaptResults, params: &ClassifyParams, unicharset: &Unicharset) {
    let mut rating = results.blob_length as f64 / params.matcher_avg_noise_size;
    rating *= rating;
    rating /= 1.0 + rating;
    add_new_result(
        UnicharRating {
            unichar_id: UNICHAR_SPACE,
            rating: (1.0 - rating) as f32,
            ..Default::default()
        },
        results,
        unicharset,
        params,
    );
}

/// `Classify::ConvertMatchesToChoices` (adaptmatch.cpp:1361).
fn convert_matches_to_choices(
    results: &mut AdaptResults,
    unicharset: &Unicharset,
    params: &ClassifyParams,
) -> Vec<BlobChoice> {
    let mut choices = Vec::new();
    let mut contains_nonfrag = false;
    let mut choices_length = 0usize;
    let mut best_certainty = -f32::MAX;
    for result in &results.matches {
        let current_is_frag = is_fragment(unicharset, result.unichar_id);
        if choices.len() + 1 == MAX_MATCHES && !contains_nonfrag && current_is_frag {
            continue;
        }
        let (rating, certainty) = if results.blob_length == 0 {
            (100.0f32, -20.0f32)
        } else {
            let rc = 1.0f32 - result.rating;
            let rating =
                (f64::from(rc) * (params.rating_scale * f64::from(results.blob_length))) as f32;
            let certainty = (f64::from(rc) * -params.certainty_scale) as f32;
            (rating, certainty)
        };
        if certainty > best_certainty {
            best_certainty = certainty.min(params.classify_adapted_pruning_threshold as f32);
        } else if result.adapted
            && f64::from(certainty) / params.classify_adapted_pruning_factor
                < f64::from(best_certainty)
        {
            continue;
        }
        choices.push(BlobChoice {
            unichar_id: result.unichar_id,
            rating,
            certainty,
            script_id: unicharset.get_script(result.unichar_id as usize),
            adapted: result.adapted,
            speckle: false,
        });
        contains_nonfrag |= !current_is_frag;
        choices_length += 1;
        if choices_length >= MAX_MATCHES {
            break;
        }
    }
    results.matches.truncate(choices_length);
    choices
}

/// `Classify::LargeSpeckle` (classify.cpp:190).
fn large_speckle(blob: &TBlob, params: &ClassifyParams) -> bool {
    let speckle_size = f64::from(super::normalis::K_BLN_X_HEIGHT) * params.speckle_large_max_size;
    let bbox = blob.bounding_box();
    f64::from(bbox.width()) < speckle_size && f64::from(bbox.height()) < speckle_size
}

/// `Classify::AddLargeSpeckleTo` (classify.cpp:169).
fn add_large_speckle_to(choices: &mut Vec<BlobChoice>, blob_length: i32, params: &ClassifyParams) {
    let mut certainty = -params.certainty_scale as f32;
    let mut rating = (params.rating_scale * f64::from(blob_length)) as f32;
    if let Some(worst) = choices.last() {
        if blob_length > 0 {
            rating = (f64::from(worst.rating) + params.speckle_rating_penalty) as f32;
            certainty = (-f64::from(rating) * params.certainty_scale
                / (params.rating_scale * f64::from(blob_length))) as f32;
        }
    }
    choices.push(BlobChoice {
        unichar_id: UNICHAR_SPACE,
        rating,
        certainty,
        script_id: -1,
        adapted: false,
        speckle: true,
    });
}

/// Everything the static classifier needs, loaded once per OSD language.
pub struct StaticClassifier {
    pub templates: IntTemplates,
    pub norm: NormProtos,
    pub cutoffs: Vec<u16>,
    pub unicharset: Unicharset,
    pub params: ClassifyParams,
    matcher: IntegerMatcher,
}

impl StaticClassifier {
    /// `InitAdaptiveClassifier`'s inttemp/pffmtable/normproto subset
    /// (adaptmatch.cpp:527-557).
    pub fn new(
        templates: IntTemplates,
        cutoffs: Vec<u16>,
        norm: NormProtos,
        unicharset: Unicharset,
        params: ClassifyParams,
    ) -> Self {
        StaticClassifier {
            templates,
            norm,
            cutoffs,
            unicharset,
            params,
            matcher: IntegerMatcher::new(),
        }
    }

    /// Load `pffmtable` and `normproto` from raw component bytes, mirroring
    /// `ReadNewCutoffs`/`ReadNormProtos` in `InitAdaptiveClassifier`.
    pub fn read_cutoffs(bytes: &[u8], unicharset: &Unicharset) -> Vec<u16> {
        let mut fp = crate::ccutil::serialis::TFile::open_bytes(bytes.to_vec());
        read_new_cutoffs(&mut fp, unicharset).unwrap_or_else(|_| vec![0; 0])
    }

    pub fn read_norm(bytes: &[u8], unicharset: &Unicharset) -> Option<NormProtos> {
        let mut fp = crate::ccutil::serialis::TFile::open_bytes(bytes.to_vec());
        read_norm_protos(&mut fp, unicharset).ok()
    }

    /// `Classify::AdaptiveClassifier` (adaptmatch.cpp:202) for the static,
    /// character-normalised path OSD uses.
    pub fn classify_blob(&self, blob: &TBlob) -> Vec<BlobChoice> {
        let mut results = AdaptResults::initialize();
        let sample = blob_to_training_sample(blob, self.params.classify_nonlinear_norm);
        let Some((sample, _fx, _bl)) = sample else {
            if self.params.tess_cn_matching {
                // No features: DoAdaptiveMatch returns without touching the
                // results; the noise/large-speckle path still runs.
            }
            results.compute_best();
            if !results.has_nonfragment || results.matches.is_empty() {
                classify_as_noise(&mut results, &self.params, &self.unicharset);
            }
            let mut choices =
                convert_matches_to_choices(&mut results, &self.unicharset, &self.params);
            if large_speckle(blob, &self.params) || choices.is_empty() {
                add_large_speckle_to(&mut choices, results.blob_length, &self.params);
            }
            return choices;
        };

        if self.params.tess_cn_matching {
            // CharNormClassifier (adaptmatch.cpp:1273): the outer BlobLength
            // is rounded from the outline length / kStandardFeatureLength.
            results.blob_length = int_cast_rounded(
                f64::from(sample.outline_length()) / super::intfx::K_STANDARD_FEATURE_LENGTH,
            );
            let (_inner_blob_length, ratings) = char_norm_training_sample(
                &sample,
                &self.templates,
                &self.unicharset,
                &self.norm,
                &self.cutoffs,
                &self.matcher,
                &self.params,
            );
            for r in ratings {
                add_new_result(r, &mut results, &self.unicharset, &self.params);
            }
        } else if self.params.tess_bn_matching {
            // Baseline matching is not part of the OSD static subset.
            results.blob_length = 0;
        }
        if !results.has_nonfragment || results.matches.is_empty() {
            classify_as_noise(&mut results, &self.params, &self.unicharset);
        }

        remove_bad_matches(&mut results, &self.params);
        if results.matches.len() > 1 {
            lgsort::sort_by(&mut results.matches, sort_descending);
        }
        remove_extra_puncs(&mut results, &self.unicharset);
        results.compute_best();
        let mut choices = convert_matches_to_choices(&mut results, &self.unicharset, &self.params);
        if large_speckle(blob, &self.params) || choices.is_empty() {
            add_large_speckle_to(&mut choices, results.blob_length, &self.params);
        }
        choices
    }

    /// Convenience for probes: the extracted feature summary.
    pub fn extract(&self, blob: &TBlob) -> Option<(IntFxResult, usize)> {
        let (fx, _, cn) = super::intfx::extract_features(blob, self.params.classify_nonlinear_norm);
        Some((fx, cn.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccutil::tessdatamanager::{TessdataManager, TessdataType};
    use crate::classify::cutoffs::read_new_cutoffs;
    use crate::classify::normproto::read_norm_protos;
    use crate::classify::read_int_templates;

    fn osd_path() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.oracle/tessdata/osd.traineddata")
    }

    fn load_osd() -> Option<StaticClassifier> {
        let data = std::fs::read(osd_path()).ok()?;
        let mgr = TessdataManager::load_mem_buffer("osd.traineddata", &data).ok()?;
        let mut fp = mgr.get_component(TessdataType::Unicharset)?;
        let mut unicharset = Unicharset::new();
        unicharset.load_from_file(&mut fp).ok()?;
        let mut fp = mgr.get_component(TessdataType::IntTemp)?;
        let templates = read_int_templates(&mut fp).ok()?;
        let cutoffs = {
            let mut fp = mgr.get_component(TessdataType::PffmTable)?;
            read_new_cutoffs(&mut fp, &unicharset).ok()?
        };
        let norm = {
            let mut fp = mgr.get_component(TessdataType::NormProto)?;
            read_norm_protos(&mut fp, &unicharset).ok()?
        };
        Some(StaticClassifier::new(
            templates,
            cutoffs,
            norm,
            unicharset,
            ClassifyParams::osd(),
        ))
    }

    fn square_blob(size: i32) -> TBlob {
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
    fn real_osd_components_parse() {
        let Ok(data) = std::fs::read(osd_path()) else {
            return; // model missing: clean skip
        };
        let mgr = TessdataManager::load_mem_buffer("osd.traineddata", &data).unwrap();
        // Component sizes measured from the pinned osd.traineddata.
        assert_eq!(
            mgr.component_bytes(TessdataType::Unicharset).unwrap().len(),
            62_020
        );
        assert_eq!(
            mgr.component_bytes(TessdataType::IntTemp).unwrap().len(),
            10_274_753
        );
        assert_eq!(
            mgr.component_bytes(TessdataType::PffmTable).unwrap().len(),
            15_026
        );
        assert_eq!(
            mgr.component_bytes(TessdataType::NormProto).unwrap().len(),
            210_836
        );
        let Some(clf) = load_osd() else {
            return;
        };
        assert_eq!(clf.templates.num_classes, 1767);
        assert_eq!(clf.templates.num_class_pruners, 56);
        assert_eq!(clf.templates.trailing.len(), 473);
        assert!(clf.templates.classes.iter().all(|c| {
            c.as_ref()
                .is_none_or(|c| c.num_protos as usize <= super::super::intproto::MAX_NUM_PROTOS)
        }));
        // pffmtable: NULL (space) is 0.
        assert_eq!(clf.cutoffs[UNICHAR_SPACE as usize], 0);
        // normproto: 4 params, one prototype for the first file entry
        // (Devanagari KA + vowel sign E) with the mean read back verbatim.
        assert_eq!(clf.norm.num_params, 4);
        let ka = clf.unicharset.unichar_to_id("के".as_bytes());
        assert!(ka >= 0);
        let protos = &clf.norm.protos[ka as usize];
        assert!(!protos.is_empty());
        assert!(
            (protos[0].mean[0] - 0.370006).abs() < 1e-6,
            "{:?}",
            protos[0].mean
        );
    }

    #[test]
    fn real_osd_classifies_a_normalized_square() {
        let Some(clf) = load_osd() else {
            return;
        };
        let mut blob = square_blob(30);
        // Mirror osdetect.cpp:327-344 orientation 0.
        let scaling = 128.0f32 / 30.0;
        blob.normalize(
            None,
            15.0,
            0.0,
            scaling,
            scaling,
            0.0,
            super::super::normalis::K_BLN_BASELINE_OFFSET as f32,
        );
        let choices = clf.classify_blob(&blob);
        for c in &choices {
            println!(
                "choice {} {:.9} {:.9} {}",
                c.unichar_id, c.rating, c.certainty, c.script_id
            );
        }
        assert!(!choices.is_empty());
        assert!(
            choices
                .iter()
                .all(|c| c.rating.is_finite() && c.certainty.is_finite())
        );
        assert!(choices.iter().all(|c| c.script_id >= -1));
    }
}
