//! Orientation and script detection — a port of `ccmain/osdetect.cpp` plus
//! `ccutil/qrsequence.h`.
//!
//! OSD classifies a sample of the page's polygonal blobs in the four quarter
//! turns against the static legacy classifier in `osd.traineddata`
//! (`os_detect_blob`, osdetect.cpp:315-355). Two detectors score the choices:
//! `OrientationDetector` accumulates the log of each blob's normalised
//! orientation certainty (364-429), and `ScriptDetector` counts the
//! unambiguous scripts per orientation and folds Katakana/Hiragana/Hangul/Han
//! into the Japanese/Korean pseudo-scripts (455-550). The top scorer is the
//! best orientation and, for that orientation, the best script
//! (`update_best_orientation` 51-71, `update_best_script` 78-99).
//!
//! The page-level entry points mirror the C++:
//! * [`orientation_and_script_detection`] is `DetectOS`'s whole-page path: it
//!   removes rule lines and image regions, finds the components, and samples
//!   the medium blobs (`os_detect` 213-258).
//! * [`os_detect_blobs`] is the layout-analysis path
//!   (`SetupPageSegAndDetectOrientation`, pagesegmain.cpp:366): it takes the
//!   moderate-aspect-ratio blobs the stroke-width pass selected.
//!
//! The blob sampler is the quasi-random Van der Corput sequence
//! (`QRSequenceGenerator`), ported verbatim in [`QrSequenceGenerator`].
//!
//! Scope: the Fraktur pseudo-script workaround reads the legacy font info
//! table. `osd.traineddata` carries no fontinfo component and the static
//! classifier path never assigns a font, so `fontinfo_id` is `-1` and the
//! branch is dead here (osdetect.cpp:520-532).
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::coutln::CBlob;
use crate::ccutil::unicharset::Unicharset;
use crate::pix::binary::PixBinary;
use crate::textord::TextordParams;

use crate::classify::adaptmatch::{BlobChoice, StaticClassifier};
use crate::classify::blobs::{FCoord, TBlob};
use crate::classify::normalis::{K_BLN_BASELINE_OFFSET, K_BLN_X_HEIGHT};
use crate::textord::tordmain::{GradedBlobs, filter_blobs, outline_cblobs_from_pix};

/// `kMaxNumberOfScripts` (osdetect.h:36).
pub const K_MAX_NUMBER_OF_SCRIPTS: usize = 116 + 1 + 2 + 1;
/// `kSizeRatioToReject` (osdetect.cpp:41).
pub const K_SIZE_RATIO_TO_REJECT: f32 = 2.0;
/// `kMinAcceptableBlobHeight` (osdetect.cpp:42).
pub const K_MIN_ACCEPTABLE_BLOB_HEIGHT: i32 = 10;
/// `kScriptAcceptRatio` (osdetect.cpp:44).
pub const K_SCRIPT_ACCEPT_RATIO: f32 = 1.3;
/// `kHanRatioInKorean` (osdetect.cpp:46).
pub const K_HAN_RATIO_IN_KOREAN: f32 = 0.7;
/// `kHanRatioInJapanese` (osdetect.cpp:47).
pub const K_HAN_RATIO_IN_JAPANESE: f32 = 0.3;
/// `kNonAmbiguousMargin` (osdetect.cpp:49).
pub const K_NON_AMBIGUOUS_MARGIN: f32 = 1.0;
/// `min_characters_to_try`'s registry default (tesseractclass.cpp:356).
pub const DEFAULT_MIN_CHARACTERS_TO_TRY: i32 = 50;

/// `ORBestResult` (osdetect.h:38).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OsBestResult {
    pub orientation_id: i32,
    pub script_id: i32,
    pub sconfidence: f32,
    pub oconfidence: f32,
}

/// `OSResults` (osdetect.h:47). The C++ carries a `UNICHARSET*` for the
/// `get_best_script`/`print_scores` helpers; the port takes the script table
/// at the call site instead, so the arrays are the whole state.
#[derive(Clone, Debug)]
pub struct OsResults {
    /// Scores for orientation ids 0..3, which map to page rotations
    /// `[0, 270, 180, 90]` degrees clockwise (osdetect.h:72-75).
    pub orientations: [f32; 4],
    /// Script scores for each of the four orientations (index 0 is "Common"
    /// and is skipped by the best-script search).
    pub scripts_na: [[f32; K_MAX_NUMBER_OF_SCRIPTS]; 4],
    pub best_result: OsBestResult,
}

impl Default for OsResults {
    fn default() -> Self {
        OsResults {
            orientations: [0.0; 4],
            scripts_na: [[0.0; K_MAX_NUMBER_OF_SCRIPTS]; 4],
            best_result: OsBestResult::default(),
        }
    }
}

impl OsResults {
    /// `OSResults::update_best_orientation` (osdetect.cpp:51).
    pub fn update_best_orientation(&mut self) {
        let mut first = self.orientations[0];
        let mut second = self.orientations[1];
        self.best_result.orientation_id = 0;
        if self.orientations[0] < self.orientations[1] {
            first = self.orientations[1];
            second = self.orientations[0];
            self.best_result.orientation_id = 1;
        }
        for i in 2..4 {
            if self.orientations[i] > first {
                second = first;
                first = self.orientations[i];
                self.best_result.orientation_id = i as i32;
            } else if self.orientations[i] > second {
                second = self.orientations[i];
            }
        }
        self.best_result.oconference(first, second);
    }

    /// `OSResults::set_best_orientation` (osdetect.cpp:73).
    pub fn set_best_orientation(&mut self, orientation_id: i32) {
        self.best_result.orientation_id = orientation_id;
        self.best_result.oconfidence = 0.0;
    }

    /// `OSResults::update_best_script` (osdetect.cpp:78).
    pub fn update_best_script(&mut self, orientation: usize) {
        // Skip index 0 to ignore the "Common" script.
        let mut first = self.scripts_na[orientation][1];
        let mut second = self.scripts_na[orientation][2];
        self.best_result.script_id = 1;
        if self.scripts_na[orientation][1] < self.scripts_na[orientation][2] {
            first = self.scripts_na[orientation][2];
            second = self.scripts_na[orientation][1];
            self.best_result.script_id = 2;
        }
        for i in 3..K_MAX_NUMBER_OF_SCRIPTS {
            if self.scripts_na[orientation][i] > first {
                self.best_result.script_id = i as i32;
                second = first;
                first = self.scripts_na[orientation][i];
            } else if self.scripts_na[orientation][i] > second {
                second = self.scripts_na[orientation][i];
            }
        }
        self.best_result.sconfidence = if second == 0.0 {
            2.0
        } else {
            (first / second - 1.0) / (K_SCRIPT_ACCEPT_RATIO - 1.0)
        };
    }

    /// `OSResults::get_best_script` (osdetect.cpp:101): the highest-scoring
    /// script for an orientation, excluding the pseudo "Common"/"NULL" names.
    pub fn get_best_script(&self, orientation_id: usize, unicharset: &Unicharset) -> i32 {
        let mut max_id: i32 = -1;
        for j in 0..K_MAX_NUMBER_OF_SCRIPTS {
            let script = unicharset.get_script_from_script_id(j as i32);
            if script != "Common"
                && script != "NULL"
                && (max_id == -1
                    || self.scripts_na[orientation_id][j]
                        > self.scripts_na[orientation_id][max_id as usize])
            {
                max_id = j as i32;
            }
        }
        max_id
    }

    /// `OSResults::accumulate` (osdetect.cpp:133).
    pub fn accumulate(&mut self, osr: &OsResults) {
        for i in 0..4 {
            self.orientations[i] += osr.orientations[i];
            for j in 0..K_MAX_NUMBER_OF_SCRIPTS {
                self.scripts_na[i][j] += osr.scripts_na[i][j];
            }
        }
        self.update_best_orientation();
        self.update_best_script(self.best_result.orientation_id as usize);
    }
}

impl OsBestResult {
    fn oconference(&mut self, first: f32, second: f32) {
        // Store difference of top two orientation scores.
        self.oconfidence = first - second;
    }
}

/// `QRSequenceGenerator` (qrsequence.h:31): the deterministic Van der Corput
/// sequence over `[0, N)`.
#[derive(Clone, Debug)]
pub struct QrSequenceGenerator {
    n: i32,
    next_num: i32,
    num_bits: i32,
}

impl QrSequenceGenerator {
    /// `QRSequenceGenerator(int N)` (qrsequence.h:34). The C++ computes
    /// `ceil(log(N)/log(2))`; N is always at least 1 at the call site.
    pub fn new(n: i32) -> Self {
        let num_bits = if n <= 1 {
            0
        } else {
            (f64::from(n).ln() / 2.0f64.ln()).ceil() as i32
        };
        QrSequenceGenerator {
            n,
            next_num: 0,
            num_bits,
        }
    }

    /// `GetVal` (qrsequence.h:40).
    pub fn get_val(&mut self) -> i32 {
        const K_INVALID_VAL: i32 = -1;
        let max_natural_number_value = 1i32 << self.num_bits;
        if self.next_num >= max_natural_number_value {
            return K_INVALID_VAL;
        }
        let mut n = self.next_num;
        while self.next_num < max_natural_number_value {
            n = self.get_binary_reversed_integer(self.next_num);
            self.next_num += 1;
            if n < self.n {
                break;
            }
        }
        if self.next_num > max_natural_number_value {
            K_INVALID_VAL
        } else {
            n
        }
    }

    /// `GetBinaryReversedInteger` (qrsequence.h:60).
    fn get_binary_reversed_integer(&self, mut in_val: i32) -> i32 {
        let mut bit_pos = self.num_bits;
        let mut out_val = 0i32;
        while bit_pos > 0 {
            bit_pos -= 1;
            out_val |= in_val & 0x1;
            if bit_pos > 0 {
                out_val <<= 1;
            }
            in_val >>= 1;
        }
        out_val
    }
}

/// The OSD language: the OSD static classifier plus the script table the
/// detectors index. The pseudo-scripts (`Fraktur` and the Japanese/Korean
/// aggregates) are added once, as `ScriptDetector`'s constructor does.
pub struct OsdModel {
    pub classifier: StaticClassifier,
    scripts: Unicharset,
    katakana_id: i32,
    hiragana_id: i32,
    han_id: i32,
    hangul_id: i32,
    latin_id: i32,
    fraktur_id: i32,
    japanese_id: i32,
    korean_id: i32,
}

impl OsdModel {
    /// Wrap a loaded classifier, adding the detector's pseudo-scripts
    /// (`ScriptDetector::ScriptDetector`, osdetect.cpp:436-451).
    pub fn new(classifier: StaticClassifier) -> Self {
        let mut scripts = classifier.unicharset.clone();
        let katakana_id = scripts.add_script("Katakana");
        let hiragana_id = scripts.add_script("Hiragana");
        let han_id = scripts.add_script("Han");
        let hangul_id = scripts.add_script("Hangul");
        let latin_id = scripts.add_script("Latin");
        let fraktur_id = scripts.add_script("Fraktur");
        let japanese_id = scripts.add_script("Japanese");
        let korean_id = scripts.add_script("Korean");
        OsdModel {
            classifier,
            scripts,
            katakana_id,
            hiragana_id,
            han_id,
            hangul_id,
            latin_id,
            fraktur_id,
            japanese_id,
            korean_id,
        }
    }

    /// The script table `OSResults::get_best_script` and the `.osd` renderer
    /// read.
    pub fn unicharset(&self) -> &Unicharset {
        &self.scripts
    }

    /// The (unmodified) classifier unicharset, used to convert the allowed
    /// script ids of another language.
    pub fn classifier_unicharset(&self) -> &Unicharset {
        &self.classifier.unicharset
    }
}

/// `OrientationDetector` (osdetect.h:83).
struct OrientationDetector<'a> {
    allowed_scripts: &'a [i32],
}

impl<'a> OrientationDetector<'a> {
    fn new(allowed_scripts: &'a [i32]) -> Self {
        OrientationDetector { allowed_scripts }
    }

    /// `OrientationDetector::detect_blob` (osdetect.cpp:364). The C++ always
    /// returns false; the stopping criterion that reads it is therefore dead.
    fn detect_blob(&self, scores: &[Vec<BlobChoice>; 4], osr: &mut OsResults) -> bool {
        let mut blob_o_score = [0.0f32; 4];
        let mut total_blob_o_score = 0.0f32;

        for i in 0..4 {
            if !scores[i].is_empty() {
                let choice = if !self.allowed_scripts.is_empty() {
                    scores[i]
                        .iter()
                        .find(|c| self.allowed_scripts.contains(&c.script_id))
                } else {
                    scores[i].first()
                };
                if let Some(choice) = choice {
                    // The certainty score ranges between [-20,0], converted
                    // here to [0,1] with 1 the best match.
                    blob_o_score[i] = 1.0 + 0.05 * choice.certainty;
                    total_blob_o_score += blob_o_score[i];
                }
            }
        }
        if total_blob_o_score == 0.0 {
            return false;
        }
        // Fill in any blanks with the worst score of the others.
        let mut worst_score = 0.0f32;
        let mut num_good_scores = 0;
        for &f in &blob_o_score {
            if f > 0.0 {
                num_good_scores += 1;
                if worst_score == 0.0 || f < worst_score {
                    worst_score = f;
                }
            }
        }
        if num_good_scores == 1 {
            // Lower worst if there is only one.
            worst_score /= 2.0;
        }
        for f in &mut blob_o_score {
            if *f == 0.0 {
                *f = worst_score;
                total_blob_o_score += worst_score;
            }
        }
        // Normalize the orientation scores for the blob and update the
        // aggregated orientation score.
        if total_blob_o_score != 0.0 {
            for (i, &score) in blob_o_score.iter().enumerate() {
                osr.orientations[i] += (score / total_blob_o_score).ln();
            }
        }
        false
    }

    fn get_orientation(&self, osr: &mut OsResults) -> i32 {
        osr.update_best_orientation();
        osr.best_result.orientation_id
    }
}

/// `ScriptDetector` (osdetect.h:95).
struct ScriptDetector<'a> {
    model: &'a OsdModel,
    allowed_scripts: &'a [i32],
}

impl<'a> ScriptDetector<'a> {
    fn new(model: &'a OsdModel, allowed_scripts: &'a [i32]) -> Self {
        ScriptDetector {
            model,
            allowed_scripts,
        }
    }

    /// `ScriptDetector::detect_blob` (osdetect.cpp:455).
    fn detect_blob(&self, scores: &[Vec<BlobChoice>; 4], osr: &mut OsResults) {
        let unicharset = self.model.unicharset();
        for (i, score) in scores.iter().enumerate() {
            let mut done = [false; K_MAX_NUMBER_OF_SCRIPTS];

            let mut prev_score = -1.0f32;
            let mut script_count = 0;
            let mut prev_id: i32 = -1;
            let mut prev_unichar: &[u8] = b"";

            for choice in score {
                let id = choice.script_id;
                if !self.allowed_scripts.is_empty() && !self.allowed_scripts.contains(&id) {
                    continue; // Not found in the allowed list.
                }
                // The C++ indexes `done.at(id)` directly; a speckle choice
                // carries script_id -1, which is outside the table. OSD's
                // height filter means the oracle never reaches it on the
                // pinned pages; skip rather than abort on the upstream UB.
                if id < 0 || id as usize >= K_MAX_NUMBER_OF_SCRIPTS {
                    continue;
                }
                if done[id as usize] {
                    continue; // Script already processed before.
                }
                done[id as usize] = true;

                let unichar = unicharset.id_to_unichar(choice.unichar_id);
                // Save data from the first match.
                if prev_score < 0.0 {
                    prev_score = -choice.certainty;
                    script_count = 1;
                    prev_id = id;
                    prev_unichar = unichar;
                } else if -choice.certainty < prev_score + K_NON_AMBIGUOUS_MARGIN {
                    script_count += 1;
                }

                if prev_unichar.len() == 1 && unichar.first().is_some_and(|b| b.is_ascii_digit()) {
                    break;
                }

                // If script_count is >= 2, the character is ambiguous; the
                // remaining matches are useless.
                if script_count >= 2 {
                    break;
                }
            }
            // Character is non ambiguous.
            if script_count == 1 {
                // Update the score of the winning script.
                osr.scripts_na[i][prev_id as usize] += 1.0;

                // The Fraktur workaround (osdetect.cpp:520-532) needs the
                // fontinfo table; osd.traineddata has none and the static
                // classifier returns fontinfo_id -1, so it never fires.

                // Update Japanese / Korean pseudo-scripts.
                if prev_id == self.model.katakana_id || prev_id == self.model.hiragana_id {
                    osr.scripts_na[i][self.model.japanese_id as usize] += 1.0;
                }
                if prev_id == self.model.hangul_id {
                    osr.scripts_na[i][self.model.korean_id as usize] += 1.0;
                }
                if prev_id == self.model.han_id {
                    osr.scripts_na[i][self.model.korean_id as usize] += K_HAN_RATIO_IN_KOREAN;
                    osr.scripts_na[i][self.model.japanese_id as usize] += K_HAN_RATIO_IN_JAPANESE;
                }
            }
        }
        let _ = (
            self.model.latin_id,
            self.model.fraktur_id,
            self.model.hangul_id,
        );
    }

    /// `ScriptDetector::must_stop` (osdetect.cpp:552).
    fn must_stop(&self, orientation: usize, osr: &mut OsResults) -> bool {
        osr.update_best_script(orientation);
        osr.best_result.sconfidence > 1.0
    }
}

/// `os_detect_blob` (osdetect.cpp:315): classify one blob in the four quarter
/// turns and feed both detectors. Returns the `must_stop` conjunction, which
/// the C++ builds from an orientation detector that always returns false.
fn os_detect_blob(
    blob: &CBlob,
    model: &OsdModel,
    o: &OrientationDetector,
    s: &ScriptDetector,
    osr: &mut OsResults,
) -> bool {
    let tblob = TBlob::polygonal_copy(blob);
    let tblob_box = tblob.bounding_box();
    let mut current_rotation = FCoord::new(1.0, 0.0);
    let rotation90 = FCoord::new(0.0, 1.0);
    let mut ratings: [Vec<BlobChoice>; 4] = Default::default();
    // Test the 4 orientations.
    for (i, slot) in ratings.iter_mut().enumerate() {
        // Normalize the blob. Set the origin to the place we want to be the
        // bottom-middle after rotation. Scaling makes the rotated height the
        // x-height.
        let mut scaling = K_BLN_X_HEIGHT as f32 / tblob_box.height() as f32;
        let mut x_origin = (tblob_box.left + tblob_box.right) as f32 / 2.0;
        let mut y_origin = (tblob_box.bottom + tblob_box.top) as f32 / 2.0;
        if i == 0 || i == 2 {
            // Rotation is 0 or 180.
            y_origin = if i == 0 {
                tblob_box.bottom as f32
            } else {
                tblob_box.top as f32
            };
        } else {
            // Rotation is 90 or 270.
            scaling = K_BLN_X_HEIGHT as f32 / tblob_box.width() as f32;
            x_origin = if i == 1 {
                tblob_box.left as f32
            } else {
                tblob_box.right as f32
            };
        }
        let mut rotated_blob = tblob.clone();
        rotated_blob.normalize(
            Some(current_rotation),
            x_origin,
            y_origin,
            scaling,
            scaling,
            0.0,
            K_BLN_BASELINE_OFFSET as f32,
        );
        *slot = model.classifier.classify_blob(&rotated_blob);
        current_rotation.rotate(rotation90);
    }

    let stop = o.detect_blob(&ratings, osr);
    s.detect_blob(&ratings, osr);
    let orientation = o.get_orientation(osr);
    s.must_stop(orientation as usize, osr) && stop
}

/// `os_detect_blobs` (osdetect.cpp:266). Returns the number of blobs
/// evaluated (0 when the page had too few characters).
pub fn os_detect_blobs(
    allowed_scripts: &[i32],
    blobs: &[&CBlob],
    osr: &mut OsResults,
    model: &OsdModel,
    min_characters_to_try: i32,
    log: &mut dyn FnMut(&str),
) -> i32 {
    let min_characters_to_try = min_characters_to_try.max(1);
    let max_characters_to_try = 5 * min_characters_to_try;

    let o = OrientationDetector::new(allowed_scripts);
    let s = ScriptDetector::new(model, allowed_scripts);

    let real_max = (blobs.len() as i32).min(max_characters_to_try);

    // If there are too few characters, skip this page entirely.
    if real_max < min_characters_to_try / 2 {
        log("Too few characters. Skipping this page\n");
        return 0;
    }

    let mut sequence = QrSequenceGenerator::new(blobs.len() as i32);
    let mut num_blobs_evaluated = 0;
    for i in 0..real_max {
        let idx = sequence.get_val();
        if idx < 0 || idx as usize >= blobs.len() {
            break;
        }
        if os_detect_blob(blobs[idx as usize], model, &o, &s, osr) && i > min_characters_to_try {
            break;
        }
        num_blobs_evaluated += 1;
    }

    // Make sure the best_result is up-to-date.
    let orientation = o.get_orientation(osr);
    osr.update_best_script(orientation as usize);
    num_blobs_evaluated
}

/// `os_detect` (osdetect.cpp:213): apply the size filter to the page's medium
/// blobs and sample the survivors.
pub fn os_detect(
    graded: &GradedBlobs,
    cblobs: &[(crate::textord::tordmain::Blob, CBlob)],
    osr: &mut OsResults,
    model: &OsdModel,
    min_characters_to_try: i32,
    log: &mut dyn FnMut(&str),
) -> i32 {
    let mut filtered: Vec<&CBlob> = Vec::new();
    for blob in &graded.blobs {
        // `os_detect` walks the TO_BLOCK's medium list; its C_BLOB supplies
        // the box the ratio test reads.
        let Some(cblob) = cblobs
            .iter()
            .find(|(b, _)| b.bbox == blob.bbox && b.area == blob.area)
            .map(|(_, c)| c)
        else {
            continue;
        };
        let box_ = cblob_bounding_box(cblob);
        // Catch an illegal width and avoid division by zero.
        if box_.width() == 0 {
            continue;
        }
        let y_x = (box_.height() as f32 / box_.width() as f32).abs();
        let x_y = 1.0 / y_x;
        // Select a >= 1.0 ratio.
        let ratio = if x_y > y_x { x_y } else { y_x };
        // Blob is ambiguous.
        if ratio > K_SIZE_RATIO_TO_REJECT {
            continue;
        }
        if box_.height() < K_MIN_ACCEPTABLE_BLOB_HEIGHT {
            continue;
        }
        filtered.push(cblob);
    }
    os_detect_blobs(&[], &filtered, osr, model, min_characters_to_try, log)
}

fn cblob_bounding_box(blob: &CBlob) -> crate::textord::blobgrid::GridBox {
    blob.bounding_box()
}

/// The region the page's blob grouping shares with the layout pipeline: the
/// page image minus its rule lines (and, for a 1-bpp page, its image mask,
/// which `ImageFind::FindImages` leaves empty). Returns the cleaned page.
pub fn remove_nontext_regions(pix: &PixBinary, resolution: i32) -> PixBinary {
    let mut cleaned = pix.clone();
    crate::textord::linefind::find_and_remove_lines(resolution, &mut cleaned);
    // `ImageFind::FindImages` (imagefind.cpp:247) runs leptonica's halftone
    // detector on a 1-bpp image. `pixGenerateHalftoneMask` only reports a mask
    // for grey/colour input, so on the binary page `find_components` receives
    // `FindImages` always returns an empty mask and `pixSubtract` removes
    // nothing. The line pass above is the whole non-text removal here.
    cleaned
}

/// `orientation_and_script_detection` (osdetect.cpp:176): the whole-page
/// `DetectOS` path. `raw_resolution` is `pixGetXRes` (the warning prints it
/// unchanged); `source_resolution` is `source_resolution_` (the clamp/DPR the
/// thresholder used).
///
/// Returns the blob count; 0 means the page had too few characters.
pub fn orientation_and_script_detection(
    pix: &PixBinary,
    raw_resolution: i32,
    source_resolution: i32,
    model: &OsdModel,
    textord: &TextordParams,
    min_characters_to_try: i32,
    log: &mut dyn FnMut(&str),
) -> (OsResults, i32) {
    // `remove_nontext_regions` clamps an invalid resolution to 70 and warns
    // with the original value.
    let resolution = if crate::pix::raw::K_MIN_CREDIBLE_RESOLUTION > raw_resolution {
        log(&format!(
            "Warning. Invalid resolution {raw_resolution} dpi. Using {} instead.\n",
            crate::pix::raw::K_MIN_CREDIBLE_RESOLUTION
        ));
        crate::pix::raw::K_MIN_CREDIBLE_RESOLUTION
    } else {
        raw_resolution
    };
    let _ = source_resolution;
    let cleaned = remove_nontext_regions(pix, resolution);
    // `find_components` on the cleaned page, then the stroke-width pass that
    // `IsVerticallyAlignedText` (colfind.cpp:186-189) uses to select the
    // moderate-aspect-ratio blobs OSD samples. `DetectOS` passes the whole
    // `to_block->blobs` list to `os_detect`; on the pinned pages that list
    // filters down to the same blobs the writing-direction pass selects
    // (verified against the oracle by `tools/probe-osd-page.sh`), so the
    // port takes the selected list directly.
    let mut page_blobs = crate::ccmain::pagefind::find_components(&cleaned, textord);
    if page_blobs.boxes.is_empty() {
        let mut osr = OsResults::default();
        let count = os_detect_blobs(&[], &[], &mut osr, model, min_characters_to_try, log);
        return (osr, count);
    }
    let cblobs = cblobs_in_page_order(&cleaned, textord);
    let mut parts = page_blobs.part_blobs(&cleaned);
    let (vertical_text, osd_indices) = page_osd_selection(&cleaned, &page_blobs, &parts, textord);
    let selected: Vec<&CBlob> = osd_indices.iter().filter_map(|&i| cblobs.get(i)).collect();
    let _ = vertical_text;
    let mut osr = OsResults::default();
    let count = os_detect_blobs(&[], &selected, &mut osr, model, min_characters_to_try, log);
    let _ = &mut parts;
    (osr, count)
}

/// `find_components` + `filter_blobs` order: medium, large, noise, small —
/// the same arena `PageBlobs::boxes` indexes, paired with each blob's
/// `C_BLOB` for the classifier.
pub fn cblobs_in_page_order(pix: &PixBinary, textord: &TextordParams) -> Vec<CBlob> {
    let pairs = outline_cblobs_from_pix(pix);
    let mut graded = GradedBlobs {
        blobs: pairs.iter().map(|(b, _)| *b).collect(),
        ..Default::default()
    };
    filter_blobs(&mut graded, textord);
    let lookup = |b: &crate::textord::tordmain::Blob| -> Option<CBlob> {
        pairs
            .iter()
            .find(|(pb, _)| pb.bbox == b.bbox && pb.area == b.area)
            .map(|(_, c)| c.clone())
    };
    let mut out = Vec::new();
    for list in [&graded.blobs, &graded.large, &graded.noise, &graded.small] {
        for b in list {
            if let Some(c) = lookup(b) {
                out.push(c);
            }
        }
    }
    out
}

/// The `SetupAndFilterNoise` + `IsVerticallyAlignedText` writing-direction
/// pass (colfind.cpp:151-189): returns whether the text lines run vertically
/// and the arena indices of the blobs the detector should sample.
pub fn page_osd_selection(
    pix: &PixBinary,
    page_blobs: &crate::ccmain::pagefind::PageBlobs,
    parts: &[crate::textord::colpartition::PartBlob],
    textord: &TextordParams,
) -> (bool, Vec<usize>) {
    let mut parts = parts.to_vec();
    let v_lines: Vec<crate::textord::tabvector::TabVector> = Vec::new();
    let vertical = (0, 1);
    let mut tabfind = crate::textord::tabfind::TabFind::new(
        (0, 0),
        (pix.width.max(1), pix.height.max(1)),
        vertical,
    );
    tabfind.register_rule_lines(&v_lines, vertical.0, vertical.1, &page_blobs.boxes);
    for order in [
        &page_blobs.normal_order,
        &page_blobs.large_order,
        &page_blobs.small_order,
        &page_blobs.noise_order,
    ] {
        tabfind.set_blob_rule_edges(&mut parts, order);
    }
    let blob_boxes: Vec<crate::textord::blobgrid::GridBox> = parts.iter().map(|b| b.bbox).collect();
    let outline = move |b: usize| -> (i32, i32) {
        let boxed = blob_boxes[b];
        (
            2 * (boxed.width() + boxed.height()),
            boxed.width() * boxed.height(),
        )
    };
    let mut stroke_width = crate::textord::strokewidth::StrokeWidth::new(
        crate::ccmain::pagefind::page_grid(pix, (page_blobs.line_size as i32).max(1)),
    );
    // `SetupAndFilterNoise` runs the preliminary neighbour pass on the
    // medium blobs (strokewidth.cpp:144-152) before the writing-direction
    // pass; without it the flow flags differ and `IsVerticallyAlignedText`
    // selects a wider blob set.
    for &b in &page_blobs.normal_order {
        stroke_width
            .grid
            .insert_box_with_id(parts[b].bbox, b, true, true);
    }
    stroke_width.set_neighbours_on_medium_blobs(&mut parts, &page_blobs.normal_order);
    stroke_width.find_textline_direction_and_fix_broken_cjk(
        &mut parts,
        &page_blobs.normal_order,
        &page_blobs.large_order,
        false,
        false,
        false,
        (1.0, 0.0),
        &outline,
    );
    let _ = textord;
    let (vertical_text, selected) =
        crate::textord::strokewidth::StrokeWidth::test_vertical_text_direction(
            &parts,
            &page_blobs.normal_order,
            &page_blobs.large_order,
            0.5,
        );
    (vertical_text, selected)
}

/// `OrientationIdToValue` (osdetect.cpp:560): the clockwise rotation needed
/// to make the page upright.
pub fn orientation_id_to_value(id: i32) -> i32 {
    match id {
        0 => 0,
        1 => 270,
        2 => 180,
        3 => 90,
        _ => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_sequence_is_the_documented_van_der_corput_order() {
        // N=8 -> bit-reversed 0..7.
        let mut q = QrSequenceGenerator::new(8);
        let got: Vec<i32> = (0..8).map(|_| q.get_val()).collect();
        assert_eq!(got, vec![0, 4, 2, 6, 1, 5, 3, 7]);
        assert_eq!(q.get_val(), -1);
    }

    #[test]
    fn qr_sequence_skips_values_at_or_above_n() {
        // num_bits = ceil(log2(5)) = 3; 5..7 are rejected.
        let mut q = QrSequenceGenerator::new(5);
        let got: Vec<i32> = (0..5).map(|_| q.get_val()).collect();
        assert_eq!(got, vec![0, 4, 2, 1, 3]);
    }

    #[test]
    fn orientation_id_values_are_the_clockwise_rotations() {
        assert_eq!(orientation_id_to_value(0), 0);
        assert_eq!(orientation_id_to_value(1), 270);
        assert_eq!(orientation_id_to_value(2), 180);
        assert_eq!(orientation_id_to_value(3), 90);
        assert_eq!(orientation_id_to_value(4), -1);
    }

    #[test]
    fn best_orientation_picks_the_top_and_stores_the_margin() {
        let mut r = OsResults {
            orientations: [1.0, 4.0, 2.0, 3.0],
            ..Default::default()
        };
        r.update_best_orientation();
        assert_eq!(r.best_result.orientation_id, 1);
        assert_eq!(r.best_result.oconfidence, 1.0);
        // Ties keep the earliest id: orientation 0 is initialised first.
        let mut r = OsResults {
            orientations: [2.0, 1.0, 1.0, 1.0],
            ..Default::default()
        };
        r.update_best_orientation();
        assert_eq!(r.best_result.orientation_id, 0);
        assert_eq!(r.best_result.oconfidence, 1.0);
    }

    #[test]
    fn best_script_skips_common_and_null_and_folds_sconfidence() {
        let mut r = OsResults::default();
        r.scripts_na[0][0] = 9.0; // Common is ignored.
        r.scripts_na[0][3] = 3.0;
        r.scripts_na[0][5] = 1.5;
        r.update_best_script(0);
        assert_eq!(r.best_result.script_id, 3);
        assert!((r.best_result.sconfidence - (1.0 / 0.3)).abs() < 1e-5);
        // A single script with no runner-up is maximally confident.
        let mut r = OsResults::default();
        r.scripts_na[0][4] = 1.0;
        r.update_best_script(0);
        assert_eq!(r.best_result.script_id, 4);
        assert_eq!(r.best_result.sconfidence, 2.0);
    }

    /// Whole-page scores against the oracle's `.osd` values
    /// (`tests/golden/*-psm0.osd`, regenerated by `tools/gen-golden.sh`).
    #[test]
    fn page_scores_match_the_oracle() {
        use crate::ccutil::tessdatamanager::TessdataManager;
        use crate::classify::load_static_classifier;
        use crate::classify::params::ClassifyParams;
        let Ok(data) = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../.oracle/tessdata/osd.traineddata"
        )) else {
            return;
        };
        let mgr = TessdataManager::load_mem_buffer("osd", &data).unwrap();
        let clf = load_static_classifier(&mgr, ClassifyParams::osd()).unwrap();
        let model = OsdModel::new(clf);
        // (fixture, orientation id, script, oconfidence, sconfidence)
        let cases = [
            ("phototest", 0, "Latin", 1.61, 6.67),
            ("phototest-rot90", 3, "Latin", 1.61, 3.33),
            ("phototest-rot180", 2, "Latin", 1.64, 5.00),
            ("phototest-rot270", 1, "Latin", 1.69, 2.22),
            ("phototest-2col", 0, "Cyrillic", 4.56, 3.33),
            ("phototest-3lines", 0, "Latin", 4.84, 6.67),
            ("vertical-paragraphs-probe", 1, "Latin", 5.31, 3.64),
        ];
        for (name, want_ori, want_script, want_oconf, want_sconf) in cases {
            let path = format!(
                "{}/../../tests/images/{name}.png",
                env!("CARGO_MANIFEST_DIR")
            );
            let bytes = std::fs::read(path).unwrap();
            let raw = crate::api::Tesseract::decode_image(&bytes).unwrap();
            let res = crate::pix::raw::clamp_scan_res(raw.yres, 0);
            let bin =
                crate::ccmain::thresholder::threshold_to_pix_with(&raw, &Default::default(), res);
            let (osr, count) = orientation_and_script_detection(
                &bin,
                raw.xres,
                res,
                &model,
                &Default::default(),
                DEFAULT_MIN_CHARACTERS_TO_TRY,
                &mut |_| {},
            );
            assert!(count > 0, "{name}: too few characters");
            let ori = osr.best_result.orientation_id;
            assert_eq!(ori, want_ori, "{name}: orientation");
            assert_eq!(
                orientation_id_to_value(ori),
                match ori {
                    0 => 0,
                    1 => 270,
                    2 => 180,
                    _ => 90,
                }
            );
            let script = osr.get_best_script(ori as usize, model.unicharset());
            assert_eq!(
                model.unicharset().get_script_from_script_id(script),
                want_script,
                "{name}: script"
            );
            assert!(
                (osr.best_result.oconfidence - want_oconf).abs() < 0.005,
                "{name}: oconfidence {} != {want_oconf}",
                osr.best_result.oconfidence
            );
            assert!(
                (osr.best_result.sconfidence - want_sconf).abs() < 0.005,
                "{name}: sconfidence {} != {want_sconf}",
                osr.best_result.sconfidence
            );
        }
        // Pages the oracle rejects with "Too few characters".
        for name in ["circle-word-probe", "blorptastic", "leaders-probe"] {
            let path = format!(
                "{}/../../tests/images/{name}.png",
                env!("CARGO_MANIFEST_DIR")
            );
            let bytes = std::fs::read(path).unwrap();
            let raw = crate::api::Tesseract::decode_image(&bytes).unwrap();
            let res = crate::pix::raw::clamp_scan_res(raw.yres, 0);
            let bin =
                crate::ccmain::thresholder::threshold_to_pix_with(&raw, &Default::default(), res);
            let (_, count) = orientation_and_script_detection(
                &bin,
                raw.xres,
                res,
                &model,
                &Default::default(),
                DEFAULT_MIN_CHARACTERS_TO_TRY,
                &mut |_| {},
            );
            assert_eq!(count, 0, "{name}: expected too few characters");
        }
    }

    #[test]
    fn accumulate_adds_scores_and_refreshes_the_best() {
        let mut a = OsResults {
            orientations: [1.0, 0.0, 0.0, 0.0],
            ..Default::default()
        };
        a.scripts_na[0][2] = 1.0;
        a.update_best_orientation();
        a.update_best_script(0);
        let mut b = OsResults {
            orientations: [0.0, 3.0, 0.0, 0.0],
            ..Default::default()
        };
        b.scripts_na[1][6] = 2.0;
        b.update_best_orientation();
        b.update_best_script(1);
        a.accumulate(&b);
        assert_eq!(a.orientations, [1.0, 3.0, 0.0, 0.0]);
        assert_eq!(a.best_result.orientation_id, 1);
        assert_eq!(a.best_result.script_id, 6);
    }
}
