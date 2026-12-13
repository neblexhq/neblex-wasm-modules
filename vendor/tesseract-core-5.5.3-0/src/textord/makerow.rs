// Port of the line-formation core of textord/makerow.cpp:
// `assign_blobs_to_rows` (pass-1, gradient==nullptr, make_new_rows=true,
// reject_misses=true) over a TO_BLOCK whose blobs are connected components
// in leptonica top-down coordinates, converted to Tesseract TBOX semantics
// (y up from page bottom). The full-page pipeline (block segmentation,
// LMS line fit, cleanup_rows_making, baselines) arrives with M3; PSM 6
// single-block pages are exactly this core.
//
// Coordinate note: makerow works in Tesseract coords (y up). We feed it
// top-down boxes converted once, and return row bboxes in top-down coords.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::coutln::CBlob;
use crate::textord::colpartition::PartBlob;
use crate::textord::noiserows::box_of;

use crate::ccstruct::detlinefit::DetLineFit;
use crate::ccutil::statistics::Stats;
/// makerow.cpp:60-66 — skew estimation parameters.
pub const TEXTORD_MIN_BLOBS_IN_ROW: i32 = 4;
pub const TEXTORD_SKEW_ILE: f64 = 0.5;
pub const TEXTORD_BIASED_SKEWCALC: bool = true;
/// ccstruct/blobbox.h:557 — error weight in a row's credibility.
const K_ERROR_WEIGHT: f32 = 3.0;
/// makerow.cpp:58 — `textord_fix_makerow_bug` (default true).
pub const TEXTORD_FIX_MAKEROW_BUG: bool = true;
/// makerow.cpp:61 — `textord_interpolating_skew` (default true).
pub const TEXTORD_INTERPOLATING_SKEW: bool = true;
/// makerow.cpp:70 — `textord_min_xheight`.
pub const TEXTORD_MIN_XHEIGHT: f32 = 10.0;
/// makerow.cpp:74 — `textord_linespace_iqrlimit`.
pub const TEXTORD_LINESPACE_IQR_LIMIT: f64 = 0.2;
/// makerow.cpp:77 — `textord_expansion_factor`.
pub const TEXTORD_EXPANSION_FACTOR: f64 = 1.0;
/// makerow.cpp:82 — `textord_occupancy_threshold`.
pub const TEXTORD_OCCUPANCY_THRESHOLD: f64 = 0.4;
/// makerow.cpp:95 — `textord_new_initial_xheight` (default true).
pub const TEXTORD_NEW_INITIAL_XHEIGHT: bool = true;
/// makerow.cpp:81 — `textord_excess_blobsize`.
pub const TEXTORD_EXCESS_BLOBSIZE: f64 = 1.3;

/// textord/makerow.cpp statics (defaults for the pass we port).
pub const TEXTORD_OVERLAP_X: f32 = 0.375;
pub const TEXTORD_SKEW_LAG: f32 = 0.02;
pub const TEXTORD_SKEWSMOOTH_OFFSET: f32 = 4.0;
pub const TEXTORD_SKEWSMOOTH_OFFSET2: f32 = 1.0;
/// ccstruct/ccstruct.h CCStruct fractions.
pub const K_ASCENDER_FRACTION: f32 = 0.25;
pub const K_DESCENDER_FRACTION: f32 = 0.25;
pub const K_XHEIGHT_FRACTION: f32 = 0.5;

/// Input blob: a rectangle in TOP-DOWN coordinates (x, y_top, w, h), i.e.
/// the box as leptonica reports it (y grows downward).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlobBox {
    pub x: i32,
    pub y: i32, // top (leptonica top-down)
    pub w: i32,
    pub h: i32,
    /// `joined_to_prev()` — the blob was merged into its predecessor, so it is
    /// not a character of its own.
    pub joined_to_prev: bool,
    /// `repeated_set()` — the group of repeated characters the blob belongs to,
    /// or 0. The C++ fills this from the outlines (`mark_repeated_chars`),
    /// which the port does not have, so it stays 0.
    pub repeated_set: i32,
    /// `flow()` — how the blob sits in the text flow. Leaders (`BTFT_LEADER`)
    /// are excluded from the x-height statistics and word lengths.
    pub flow: crate::textord::colpartition::BlobTextFlowType,
    /// The arena blob this box came from. The C++'s rows hold `BLOBNBOX`
    /// pointers, so a pass can move a blob from a row into another list and the
    /// blob keeps its identity; the port's rows hold copies, so the passes that
    /// move blobs (`separate_underlines`) need this link. None when the box was
    /// not built from the arena.
    pub source: Option<usize>,
    /// `outline_of(source)` — the arena outline that belongs to this box. It is
    /// kept separately because `pre_associate_blobs` unions the head's box
    /// without changing its `cblob`, so a bounding-box lookup no longer finds
    /// the head's original outline.
    pub outline: Option<usize>,
    /// `cblob() == nullptr` — the blob is a fake piece `BLOBNBOX::chop` left
    /// behind, not a character of its own. `box_next` merges these into the
    /// preceding real blob's box; `box_next_pre_chopped` does not.
    pub pre_chopped: bool,
    /// `reduced_box()`/`red_box_set()` — the within-x-height box
    /// `reduced_box_next` computes and caches on the blob, so the stats passes
    /// and `make_prop_words` walk the same boxes once.
    pub reduced_box: Option<crate::textord::blobgrid::GridBox>,
}

impl BlobBox {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        BlobBox {
            x,
            y,
            w,
            h,
            joined_to_prev: false,
            repeated_set: 0,
            flow: crate::textord::colpartition::BlobTextFlowType::None,
            source: None,
            outline: None,
            pre_chopped: false,
            reduced_box: None,
        }
    }
}

/// TO_ROW::OVERLAP_STATE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverlapState {
    Assign,
    NewRow,
    Reject,
}

/// `PITCH_TYPE` (ccstruct/blobbox.h:48): how strong the fixed-pitch decision is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PitchType {
    /// Insufficient data.
    #[default]
    Dunno,
    /// Definitely fixed.
    DefFixed,
    /// Could be fixed.
    MaybeFixed,
    /// Definitely proportional.
    DefProp,
    /// Could be proportional.
    MaybeProp,
    /// Corrected to fixed.
    CorrFixed,
    /// Corrected to proportional.
    CorrProp,
}

/// TO_ROW (ccstruct/blobbox.h): the row model the makerow passes mutate.
/// Limits are in Tesseract coordinates (y up from the page bottom).
#[derive(Clone, Debug, Default)]
pub struct ToRow {
    pub blobs: Vec<BlobBox>,
    /// `min_y()`/`max_y()` — row limits.
    pub y_min: f32,
    pub y_max: f32,
    /// `initial_min_y()` — the first blob's bottom, kept for skew smoothing.
    pub initial_y_min: f32,
    /// `set_line` — the unconstrained LMS fit (`fit_lms_line`).
    pub line_m: f32,
    pub line_c: f32,
    pub line_error: f32,
    /// `set_parallel_line` — the gradient-constrained fit (`fit_parallel_rows`).
    pub parallel_c: f32,
    pub parallel_error: f32,
    /// `intercept()` — `para_c` rotated into a true intercept.
    pub y_origin: f32,
    /// `believability()` — credibility = blobcount − kErrorWeight·error.
    pub credibility: f32,
    /// Spacing to the next row (`compute_row_stats`).
    pub spacing: f32,
    pub merged: bool,
    /// `xheight()`/`ascrise()`/`descdrop()` — the fitted x-height and the
    /// ascender and descender extents.
    pub xheight: f32,
    pub ascrise: f32,
    pub descdrop: f32,
    /// `xheight_evidence()` — the blobs supporting the chosen x-height.
    pub xheight_evidence: i32,
    /// `all_caps()` — the row was taken to be all caps.
    pub all_caps: bool,
    /// `baseline` — the spline baseline fitted through the row.
    pub baseline: crate::ccstruct::quspline::Qspline,
    /// `rep_chars_marked()`/`num_repeated_sets()` — the repeated-character
    /// marking. The C++ derives it from the blob outlines; the port leaves it
    /// unmarked.
    pub rep_chars_marked: bool,
    pub num_repeated_sets: i32,
    /// `rep_words` — leader runs extracted from `blobs` by
    /// `find_repeated_chars`, each a group of leader blobs.
    pub rep_words: Vec<Vec<BlobBox>>,
    /// `used_dm_model` — the row's pitch was guessed with the document model.
    pub used_dm_model: bool,
    /// `pitch_decision` — how strong the fixed-pitch decision is.
    pub pitch_decision: PitchType,
    /// `fixed_pitch` — the row's pitch in pixels, or 0 when proportional.
    pub fixed_pitch: f32,
    /// `fp_space`/`fp_nonsp` — the space and non-space sizes when fixed pitch.
    pub fp_space: f32,
    pub fp_nonsp: f32,
    /// `pr_space`/`pr_nonsp` — the space and non-space sizes when proportional.
    pub pr_space: f32,
    pub pr_nonsp: f32,
    /// `min_space`/`max_nonspace`/`space_threshold` — the word-break limits
    /// `set_row_spaces` and `row_words` settle on.
    pub min_space: i32,
    pub max_nonspace: i32,
    pub space_threshold: i32,
    /// `kern_size`/`space_size` — the average non-space and space.
    pub kern_size: f32,
    pub space_size: f32,
    /// `projection_left`/`projection_right` — the vertical projection's x
    /// extent, the row's box padded by `PROJECTION_MARGIN`.
    pub projection_left: i32,
    pub projection_right: i32,
    /// `projection` — the row's vertical ink profile along x (`compute_fixed_pitch`
    /// builds it before measuring the pitch).
    pub projection: crate::ccutil::statistics::Stats,
    /// `char_cells` — the fixed-pitch cut positions the pitch fit chose.
    pub char_cells: Vec<i32>,
    /// `body_size` — the CJK body size; x-height plus ascender rise otherwise.
    pub body_size: f32,
    /// `ROW::bounding_box()` before `CleanNoise` moved small outlines out.
    pub noise_row_box: Option<(i32, i32, i32, i32)>,
    /// Union of the words' cblobs after `CleanNoise` (reject blobs excluded),
    /// used for the line/block box.
    pub noise_line_box: Option<(i32, i32, i32, i32)>,
    /// The word ranges cut before `CleanNoise` pruned the outlines. The C++
    /// cuts its WERDs first (`make_words`) and only recomputes each WERD box
    /// lazily from its surviving cblobs, so the recognition path must keep
    /// these boundaries instead of re-cutting the refreshed row.
    pub clean_words: Option<Vec<crate::textord::tospace::PropWord>>,
    /// The `PartBlob` source ids of each pre-clean WERD's members. Source ids
    /// survive the row refresh that drops fully-pruned outlines, so the box
    /// can shrink with the survivors without losing a word's membership.
    pub clean_word_members: Option<Vec<Vec<usize>>>,
    /// Pre-clean WERD boxes as `(left, top, right, bottom)`.
    pub clean_word_boxes: Option<Vec<(i32, i32, i32, i32)>>,
}

impl ToRow {
    pub fn max_y(&self) -> f32 {
        self.y_max
    }

    pub fn min_y(&self) -> f32 {
        self.y_min
    }

    /// `TO_ROW::intercept()` — the real (rotated) parallel intercept.
    pub fn intercept(&self) -> f32 {
        self.y_origin
    }

    pub fn believability(&self) -> f32 {
        self.credibility
    }

    pub fn set_limits(&mut self, new_min: f32, new_max: f32) {
        self.y_min = new_min;
        self.y_max = new_max;
    }

    /// `set_line(m, c, error)`.
    pub fn set_line(&mut self, m: f32, c: f32, error: f64) {
        self.line_m = m;
        self.line_c = c;
        self.line_error = error as f32;
    }

    /// `set_parallel_line(gradient, c, error)` — also derives credibility
    /// and the rotated intercept.
    pub fn set_parallel_line(&mut self, gradient: f32, c: f32, error: f64) {
        self.parallel_c = c;
        self.parallel_error = error as f32;
        self.credibility = self.blobs.len() as f32 - K_ERROR_WEIGHT * error as f32;
        self.y_origin = c / (1.0 + gradient * gradient).sqrt();
    }
}

/// Output of the line-formation pass: one row of blobs.
#[derive(Clone, Debug)]
pub struct TextRow {
    /// blob boxes, sorted by x (row order after blob_x_order semantics)
    pub blobs: Vec<BlobBox>,
}

/// `make_single_row` + `MakeRowFromBlobs` (PSM 7/8/10 path): ALL blobs of
/// the block go into a single TO_ROW — no row splitting at all. The row's
/// recognition box is the union of the blob boxes (`TO_ROW::bounding_box`
/// = BLOBNBOX union), which is what linerec's GetRectImage crops. The
/// y-limit adjustments of the TO_ROW ctor/add_blob (used only for
/// baseline/skew fitting — LSTM PSM 7 recognition never consults them) are
/// replicated for fidelity. `allow_sub_blobs`' singleton-with-children
/// case is skipped: our blobs are connected components, i.e. leaves.
pub fn make_single_row(blobs_in: &[BlobBox]) -> TextRow {
    let mut blobs = blobs_in.to_vec();

    sort_blobs_x(&mut blobs);
    // line_size: median blob height (colfind would estimate this; for a
    // single row it only influences unused limits).
    let page_hi = blobs.iter().map(|b| b.y + b.h).max().unwrap_or(1);
    let mut sizes = Stats::new(0, page_hi.max(1));
    for b in &blobs {
        sizes.add(b.h, 1);
    }
    let line_size = sizes.median() as f32;
    // TO_ROW ctor limits (y-up space not needed for the box; union is):
    let _ = line_size;
    TextRow { blobs }
}

/// Row box = union of member blob boxes, top-down coords (x, y, w, h).
pub fn row_bounding_box(row: &TextRow) -> BlobBox {
    let x = row.blobs.iter().map(|b| b.x).min().unwrap_or(0);
    let y = row.blobs.iter().map(|b| b.y).min().unwrap_or(0);
    let x1 = row.blobs.iter().map(|b| b.x + b.w).max().unwrap_or(0);
    let y1 = row.blobs.iter().map(|b| b.y + b.h).max().unwrap_or(0);
    BlobBox::new(x, y, x1 - x, y1 - y)
}

/// Same union for a `TO_ROW` (the blob-list bounding box the C++ recognition
/// path crops from).
pub fn to_row_bounding_box(row: &ToRow) -> BlobBox {
    let x = row.blobs.iter().map(|b| b.x).min().unwrap_or(0);
    let y = row.blobs.iter().map(|b| b.y).min().unwrap_or(0);
    let x1 = row.blobs.iter().map(|b| b.x + b.w).max().unwrap_or(0);
    let y1 = row.blobs.iter().map(|b| b.y + b.h).max().unwrap_or(0);
    BlobBox::new(x, y, x1 - x, y1 - y)
}

/// `blob_x_order`: stable sort by bounding-box left edge.
pub(crate) fn sort_blobs_x(blobs: &mut [BlobBox]) {
    // `blob_it.sort(blob_x_order)` (makerow.cpp:2316): the C++ moves the blobs into a
    // pointer array and calls `std::sort` (ELIST::sort, elst.h:1031-1059), and
    // `blob_x_order` (makerow.cpp:2540-2550) returns 0 for equal lefts — so ties come
    // out in libstdc++'s order, not the input's. `lgsort` is that algorithm, and the
    // vertical layout depends on it.
    crate::textord::lgsort::sort_by(blobs, |a, b| a.x < b.x);
}

/// `TO_ROW::insert_blob` (blobbox.cpp:771): insert a blob in x order — before
/// the first blob whose left edge is past it, or at the end. Unlike
/// [`sort_blobs_x`], equal left edges keep the new blob after the existing
/// ones.
pub(crate) fn insert_blob_sorted(row: &mut Vec<BlobBox>, blob: BlobBox) {
    let index = row.iter().position(|b| b.x > blob.x).unwrap_or(row.len());
    row.insert(index, blob);
}
/// `mark_repeated_chars` (makerow.cpp:2553): tag runs of leader blobs with a
/// repeated-set id. A set needs `kMinLeaderCount` consecutive leader blobs;
/// joined or fake blobs break the run.
pub fn mark_repeated_chars(row: &mut ToRow) {
    const K_MIN_LEADER_COUNT: usize = 5;
    let n = row.blobs.len();
    let mut sets = 0i32;
    let mut i = 0usize;
    while i < n {
        let mut len = 0usize;
        if row.blobs[i].flow == crate::textord::colpartition::BlobTextFlowType::Leader
            && !row.blobs[i].joined_to_prev
            && !row.blobs[i].pre_chopped
        {
            len = 1;
            let mut j = i + 1;
            while j < n
                && row.blobs[j].flow == crate::textord::colpartition::BlobTextFlowType::Leader
                && !row.blobs[j].joined_to_prev
                && !row.blobs[j].pre_chopped
            {
                len += 1;
                j += 1;
            }
        }
        if len >= K_MIN_LEADER_COUNT {
            sets += 1;
            for b in row.blobs.iter_mut().skip(i).take(len) {
                b.repeated_set = sets;
            }
            i += len;
        } else {
            row.blobs[i].repeated_set = 0;
            i += 1;
        }
    }
    row.num_repeated_sets = sets;
    row.rep_chars_marked = true;
}

/// `find_repeated_chars` (topitch.cpp:1635): extract the marked leader runs
/// from the row's blob list into `rep_words`, so word generation can place
/// them between the ordinary words.
pub fn find_repeated_chars(row: &mut ToRow) {
    if !row.rep_chars_marked {
        mark_repeated_chars(row);
    }
    if row.num_repeated_sets == 0 {
        return;
    }
    let mut i = 0usize;
    while i < row.blobs.len() {
        let set = row.blobs[i].repeated_set;
        if set == 0 {
            i += 1;
            continue;
        }
        let mut group = Vec::new();
        while i < row.blobs.len() && row.blobs[i].repeated_set == set {
            group.push(row.blobs.remove(i));
        }
        row.rep_words.push(group);
    }
}

/// `fit_lms_line`: LMS-fit the row's blob bottoms at their x centres and
/// store the unconstrained line (`row->set_line`).
pub fn fit_lms_line(row: &mut ToRow, page_height: i32) {
    let mut lms = DetLineFit::new();
    for b in &row.blobs {
        // C++ (box.left() + box.right()) / 2 with an exclusive right edge.
        let x = b.x + b.w / 2;
        // Tesseract coordinates: the bottom is measured up from the page.
        let bottom = page_height - (b.y + b.h);
        lms.add((x, bottom));
    }
    let (m, c, error) = lms.fit_gradient();
    row.set_line(m, c, error);
}

/// `compute_page_skew`: the page gradient and error as the median of the
/// per-row line fits, length-weighted when `textord_biased_skewcalc` (the
/// default) — including the C++'s double division by the row error.
pub fn compute_page_skew(rows: &[ToRow], params: &crate::textord::TextordParams) -> (f32, f32) {
    if rows.is_empty() {
        return (0.0, 0.0);
    }
    let mut gradients: Vec<f32> = Vec::new();
    let mut errors: Vec<f32> = Vec::new();
    for row in rows {
        let mut blob_count = row.blobs.len() as i32;
        let mut row_err = row.line_error.ceil() as i32;
        if row_err <= 0 {
            row_err = 1;
        }
        if params.biased_skewcalc {
            blob_count /= row_err;
            blob_count /= row_err; // C++ divides a second time in the for-init
            while blob_count > 0 {
                gradients.push(row.line_m);
                errors.push(row.line_error);
                blob_count -= 1;
            }
        } else if blob_count >= params.min_blobs_in_row {
            gradients.push(row.line_m);
            errors.push(row.line_error);
        }
    }
    if gradients.is_empty() {
        // "desperate": one vote per row.
        for row in rows {
            gradients.push(row.line_m);
            errors.push(row.line_error);
        }
    }
    let count = gradients.len();
    let idx = ((count as f64) * params.skew_ile) as usize;
    let mut g = gradients;
    g.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let page_m = g[idx];
    let mut e = errors;
    e.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let page_err = e[idx];
    (page_m, page_err)
}

/// Pass-0 convenience wrapper used by `make_single_row`'s tests and the
/// PSM 7 path: all blobs graded, the initial assignment only.
pub fn assign_blobs_to_rows(
    blobs_in: &[BlobBox],
    page_height: i32,
    line_size: f32,
    max_blob_size: f32,
    line_spacing: f32,
) -> Vec<ToRow> {
    let mut blobs = blobs_in.to_vec();
    let mut rows = Vec::new();
    let m = BlockMetrics {
        line_size,
        line_spacing,
        max_blob_size,
        baseline_offset: 0.0,
        key_row: 0,
        params: Default::default(),
    };
    assign_blobs_to_rows_ex(
        &mut blobs,
        &mut rows,
        page_height,
        &m,
        AssignPass::initial(),
    );
    rows
}

/// `TBOX::major_x_overlap`: x-overlap > half the narrower width.
fn major_x_overlap(a: &BlobBox, b: &BlobBox) -> bool {
    // `TBOX::major_x_overlap` (rect.cpp:419): the shared length is counted down from
    // `b`'s width and the answer is yes when at least half of *either* box's width is
    // shared, halves included. Comparing twice the intersection against the smaller
    // width instead flips the answer whenever the share is exactly half, which moves
    // `needs_skew` and with it the whole block skew.
    let mut overlap = b.w;
    if a.x > b.x {
        overlap -= a.x - b.x;
    }
    if a.x + a.w < b.x + b.w {
        overlap -= (b.x + b.w) - (a.x + a.w);
    }
    overlap >= b.w / 2 || overlap >= a.w / 2
}

/// `most_overlapping_row` — may MERGE rows in place (and then assigns).
fn most_overlapping_row(
    rows: &mut Vec<ToRow>,
    best_row: &mut usize,
    top: f32,
    bottom: f32,
    rowsize: f32,
    params: &crate::textord::TextordParams,
) -> OverlapState {
    let mut result = OverlapState::Assign;
    let mut row = *best_row;
    let mut bestover = top - bottom;
    if top > rows[row].y_max {
        bestover -= top - rows[row].y_max;
    }
    if bottom < rows[row].y_min {
        bestover -= rows[row].y_min - bottom;
    }
    let mut test_row = row;
    loop {
        if test_row + 1 < rows.len() {
            test_row += 1;
            if rows[test_row].y_min <= top && rows[test_row].y_max >= bottom {
                let merge_top = rows[test_row].y_max.max(rows[row].y_max);
                let merge_bottom = rows[test_row].y_min.min(rows[row].y_min);
                if merge_top - merge_bottom <= rowsize {
                    rows[test_row].y_min = merge_bottom;
                    rows[test_row].y_max = merge_top;
                    // move row's blobs into test_row, keep x order.
                    let moved = rows.remove(row);
                    // The C++ walks a linked list of pointers, so deleting the
                    // row below the merge target leaves the target where it was;
                    // the port indexes a Vec, so the target's index moves down
                    // with everything above the removed row.
                    if row < test_row {
                        test_row -= 1;
                    }
                    rows[test_row].blobs.extend(moved.blobs);
                    sort_blobs_x(&mut rows[test_row].blobs);
                    row = test_row;
                    bestover = -1.0; // force replacement
                }
                let mut overlap = top - bottom;
                if top > rows[test_row].y_max {
                    overlap -= top - rows[test_row].y_max;
                }
                if bottom < rows[test_row].y_min {
                    overlap -= rows[test_row].y_min - bottom;
                }
                if bestover >= rowsize - 1.0 && overlap >= rowsize - 1.0 {
                    result = OverlapState::Reject;
                }
                if overlap > bestover {
                    bestover = overlap;
                    row = test_row;
                }
                // loop while next rows still overlap the blob
                if test_row + 1 < rows.len()
                    && rows[test_row].y_min <= top
                    && rows[test_row].y_max >= bottom
                {
                    continue;
                }
            }
        }
        break;
    }
    // "doesn't overlap much" — the fix_makerow_bug clause is part of the
    // C++ condition (makerow.cpp:2522) and defaults to true.
    if top - bottom - bestover > rowsize * params.overlap_x as f32
        && (!params.fix_makerow_bug || bestover < rowsize * params.overlap_x as f32)
        && result == OverlapState::Assign
    {
        result = OverlapState::NewRow; // doesn't overlap enough
    }
    *best_row = row;
    result
}

// ---------------------------------------------------------------------------
// cleanup_rows_making and its helpers (makerow.cpp:558-1117, 1923-1990)
// ---------------------------------------------------------------------------

/// The block size metrics the cleanup passes read and mutate (the
/// `TO_BLOCK` fields `line_size`/`line_spacing`/`max_blob_size`/
/// `baseline_offset` plus `key_row`).
#[derive(Clone, Copy, Debug, Default)]
pub struct BlockMetrics {
    pub line_size: f32,
    pub line_spacing: f32,
    pub max_blob_size: f32,
    pub baseline_offset: f32,
    /// Index into the page's row list of `block->key_row`.
    pub key_row: usize,
    /// Behavioral `textord_*` tuning (defaults mirror the registry).
    pub params: crate::textord::TextordParams,
}

/// How `assign_blobs_to_rows` was called — the C++ `(gradient, pass,
/// reject_misses, make_new_rows)` for its five call sites.
#[derive(Clone, Copy, Debug)]
pub struct AssignPass {
    /// `gradient` — `None` only for pass 0 (internal skew interpolation).
    pub gradient: Option<f32>,
    pub reject_misses: bool,
    pub make_new_rows: bool,
}

impl AssignPass {
    /// Pass 0, from `make_initial_textrows`.
    pub fn initial() -> Self {
        AssignPass {
            gradient: None,
            reject_misses: true,
            make_new_rows: true,
        }
    }

    /// Passes 1 and 3: no new rows, misses are pulled into the nearest row.
    pub fn reassign(gradient: f32) -> Self {
        AssignPass {
            gradient: Some(gradient),
            reject_misses: false,
            make_new_rows: false,
        }
    }

    /// Pass 2: new rows allowed again, misses rejected.
    pub fn make_rows(gradient: f32) -> Self {
        AssignPass {
            gradient: Some(gradient),
            reject_misses: true,
            make_new_rows: true,
        }
    }

    /// Pass 4, from `expand_rows`.
    pub fn expand(gradient: f32) -> Self {
        AssignPass {
            gradient: Some(gradient),
            reject_misses: true,
            make_new_rows: false,
        }
    }
}

/// The general `assign_blobs_to_rows` (makerow.cpp:2266): moves blobs out of
/// `block_blobs` into `rows`, creating rows only when `make_new_rows`; the
/// blobs it does not take stay in `block_blobs`.
pub fn assign_blobs_to_rows_ex(
    block_blobs: &mut Vec<BlobBox>,
    rows: &mut Vec<ToRow>,
    page_height: i32,
    m: &BlockMetrics,
    p: AssignPass,
) {
    let mut blobs = std::mem::take(block_blobs);
    sort_blobs_x(&mut blobs);
    let (line_size, max_blob_size, line_spacing) = (m.line_size, m.max_blob_size, m.line_spacing);

    let g_length = match p.gradient {
        Some(g) => (1.0 + g * g).sqrt(),
        None => 1.0,
    };
    let mut block_skew = 0.0f32;
    let mut smooth_factor = 1.0f32; // C++ `smooth_factor = 1.0;` (makerow.cpp:2318)
    let mut row_count = rows.len() as f32;
    let left_x = blobs.first().map(|b| b.x).unwrap_or(0);
    let mut last_x = left_x;
    let mut leftover: Vec<BlobBox> = Vec::new();

    for blob in blobs {
        let bbox_left = blob.x;
        let bbox_bottom = (page_height - (blob.y + blob.h)) as f32;
        if let Some(g) = p.gradient {
            block_skew = (1.0 - 1.0 / g_length) * bbox_bottom + g / g_length * bbox_left as f32;
        } else if bbox_left - last_x > (line_size / 2.0) as i32
            && last_x - left_x > (line_size * 2.0) as i32
            && m.params.interpolating_skew
        {
            block_skew *= (bbox_left - left_x) as f32 / (last_x - left_x) as f32;
        }
        last_x = bbox_left;
        let top = (page_height - blob.y) as f32 - block_skew;
        let bottom = bbox_bottom - block_skew;

        let mut overlap_result = OverlapState::NewRow;
        let mut dest_row: usize = usize::MAX;
        let mut search_row: usize = usize::MAX;
        // The C++ drives both jobs with one iterator: `most_overlapping_row` repositions
        // it onto the best row it settles on (makerow.cpp:2519), while the no-overlap
        // path leaves it on the row the walk stopped at. The two row-creation sites
        // therefore insert differently, which is tracked here.
        let mut overlapped = false;
        // `row_it.empty()` as the blob arrives — the two NEW_ROW sites are inside those
        // branches and pick their smoothing constant from which one they are in.
        let had_rows = !rows.is_empty();
        if rows.is_empty() {
            if !(p.make_new_rows && top - bottom < max_blob_size) {
                overlap_result = OverlapState::Reject;
            }
        } else {
            // Rows are descending by min_y: walk while they sit above the blob.
            let mut ri = 0usize;
            while ri + 1 < rows.len() && rows[ri].y_min > top {
                ri += 1;
            }
            search_row = ri;
            if rows[ri].y_min <= top && rows[ri].y_max >= bottom {
                overlapped = true;
                dest_row = ri;
                overlap_result =
                    most_overlapping_row(rows, &mut dest_row, top, bottom, line_size, &m.params);
                if overlap_result == OverlapState::NewRow && !p.reject_misses {
                    overlap_result = OverlapState::Assign;
                }
            } else {
                overlap_result = OverlapState::NewRow;
                if !p.make_new_rows {
                    // makerow.cpp:2346-2382 — no overlap, but new rows are
                    // banned: pull the blob into the nearest row when it is
                    // within the descender/ascender allowance.
                    let prev = if ri == 0 { rows.len() - 1 } else { ri - 1 };
                    let near_dist = rows[prev].y_min - top;
                    if bottom < rows[ri].y_min {
                        if rows[ri].y_min - bottom
                            <= (line_spacing - line_size) * K_DESCENDER_FRACTION
                        {
                            overlap_result = OverlapState::Assign;
                            dest_row = ri;
                        }
                    } else if near_dist > 0.0 && near_dist < bottom - rows[ri].y_max {
                        if rows[prev].y_min - bottom
                            <= (line_spacing - line_size) * K_DESCENDER_FRACTION
                        {
                            overlap_result = OverlapState::Assign;
                            dest_row = prev;
                        }
                    } else if top - rows[ri].y_max
                        <= (line_spacing - line_size)
                            * (m.params.overlap_x as f32 + K_ASCENDER_FRACTION)
                    {
                        overlap_result = OverlapState::Assign;
                        dest_row = ri;
                    }
                }
            }
        }

        match overlap_result {
            OverlapState::Assign => {
                let r = &mut rows[dest_row];
                r.blobs.push(blob);
                let allowed = line_size + r.y_min - r.y_max;
                if allowed > 0.0 {
                    let mut available = if top > r.y_max { top - r.y_max } else { 0.0 };
                    if bottom < r.y_min {
                        available += r.y_min - bottom;
                    }
                    if available > 0.0 {
                        available += available; // do it gradually
                        if available < allowed {
                            available = allowed;
                        }
                        if bottom < r.y_min {
                            r.y_min -= (r.y_min - bottom) * allowed / available;
                        }
                        if top > r.y_max {
                            r.y_max += (top - r.y_max) * allowed / available;
                        }
                    }
                }
                // The C++ leaves smooth_factor alone on an ASSIGN; only the two
                // row-creation sites set it (makerow.cpp:2404 and :2414).
            }
            OverlapState::NewRow => {
                if !(p.make_new_rows && top - bottom < max_blob_size) {
                    leftover.push(blob); // C++ leaves it in block->blobs
                    continue;
                }
                let mut r = ToRow {
                    y_min: bottom,
                    y_max: top,
                    initial_y_min: bottom,
                    blobs: vec![blob],
                    ..ToRow::default()
                };
                let diff = top - bottom - line_size;
                if diff > 0.0 {
                    r.y_max -= diff / 2.0;
                    r.y_min += diff / 2.0;
                } else if (top - bottom) * 3.0 < line_size {
                    let d = line_size / 3.0 + bottom - top;
                    r.y_max += d / 2.0;
                    r.y_min -= d / 2.0;
                }
                row_count += 1.0;
                // C++ inserts relative to the row the search stopped on.
                // Two creation sites in the C++: after a search that found an
                // overlapping row it compares against the row the iterator was
                // repositioned to, which is the best one (makerow.cpp:2390-2395),
                // while the no-overlap path adds unconditionally after the row the
                // walk stopped on (makerow.cpp:2404).
                let pos = if overlapped {
                    if bottom > rows[dest_row].y_min {
                        dest_row
                    } else {
                        dest_row + 1
                    }
                } else if search_row == usize::MAX {
                    rows.len()
                } else {
                    search_row + 1
                };
                rows.insert(pos, r);
                // The two row-creation sites pick their constant by whether the row list
                // was empty when the blob arrived, not by which path reached them:
                // `textord_skewsmooth_offset` inside the `!row_it.empty()` branch
                // (makerow.cpp:2410) and `textord_skewsmooth_offset2` in the
                // `row_it.empty()` branch (makerow.cpp:2420). An ASSIGN leaves it alone.
                smooth_factor = if had_rows {
                    1.0 / (row_count * m.params.skew_lag as f32 + m.params.skewsmooth_offset as f32)
                } else {
                    1.0 / (row_count * m.params.skew_lag as f32
                        + m.params.skewsmooth_offset2 as f32)
                };
                dest_row = pos;
            }
            OverlapState::Reject => {
                leftover.push(blob);
                continue;
            }
        }

        // Keep the rows sorted by min_y (the C++ bubblesort at the tail).
        let mut i = dest_row;
        while i > 0 && rows[i].y_min > rows[i - 1].y_min {
            rows.swap(i, i - 1);
            i -= 1;
        }
        while i + 1 < rows.len() && rows[i].y_min < rows[i + 1].y_min {
            rows.swap(i, i + 1);
            i += 1;
        }
        // Skew re-estimation when the new blob does not x-overlap its
        // predecessor in the row.
        let rblobs = &rows[i].blobs;
        let needs_skew = rblobs.len() == 1 || {
            let prev = *rblobs.get(rblobs.len() - 2).unwrap();
            let cur = *rblobs.last().unwrap();
            !major_x_overlap(&prev, &cur)
        };
        if needs_skew {
            let initial_min_y = rows[i].initial_y_min;
            block_skew =
                (1.0 - smooth_factor) * block_skew + smooth_factor * (bbox_bottom - initial_min_y);
        }
    }
    *block_blobs = leftover;
}

/// `fit_parallel_rows` (makerow.cpp:1923): constrain each row's line to the
/// page gradient, drop empty rows, then re-sort by `parallel_c` descending
/// (`row_y_order`).
pub fn fit_parallel_rows(
    rows: &mut Vec<ToRow>,
    gradient: f32,
    page_height: i32,
    params: &crate::textord::TextordParams,
) {
    rows.retain(|r| !r.blobs.is_empty());
    for r in rows.iter_mut() {
        fit_parallel_lms(gradient, r, page_height, params);
    }
    // `row_it.sort(row_y_order)` (makerow.cpp:1955) is a `std::sort` on the
    // pointer array, so equal `parallel_c` rows come out in libstdc++'s order,
    // not the input's. `lgsort` is that algorithm; a stable sort would keep a
    // different row order and shift the blob move-back that follows.
    crate::textord::lgsort::sort_by(rows, |a, b| a.parallel_c > b.parallel_c);
}

/// `fit_parallel_lms` (makerow.cpp:1965).
fn fit_parallel_lms(
    gradient: f32,
    row: &mut ToRow,
    page_height: i32,
    params: &crate::textord::TextordParams,
) {
    let mut lms = DetLineFit::new();
    let mut blobcount = 0i32;
    for b in &row.blobs {
        // Joined blobs ride inside their predecessor's box; counting them
        // too would drag the fit (the C++ skips them).
        if b.joined_to_prev {
            continue;
        }
        let x = b.x + b.w / 2;
        let bottom = page_height - (b.y + b.h);
        lms.add((x, bottom));
        blobcount += 1;
    }
    let (c, mut error) = lms.constrained_fit_gradient(f64::from(gradient));
    row.set_parallel_line(gradient, c, error);
    let mut line_gradient = gradient;
    let mut line_c = c;
    // `textord_straight_baselines` (makerow.cpp:1981): with enough blobs the
    // unconstrained fit replaces the gradient-constrained one for the row's
    // line (but not for `parallel_c`).
    if params.straight_baselines && blobcount > params.lms_line_trials {
        let (m, c2, e2) = lms.fit_gradient();
        line_gradient = m;
        line_c = c2;
        error = e2;
    }
    row.set_line(line_gradient, line_c, error);
}

/// TBOX in Tesseract coordinates (y up), for the deskew/occupation math.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TBox {
    left: i32,
    bottom: i32,
    right: i32,
    top: i32,
}

/// `IntCastRounded` (helpers.h) — round half away from zero.
#[inline]
fn int_cast_rounded(v: f64) -> i32 {
    if v < 0.0 {
        (v - 0.5).ceil() as i32
    } else {
        (v + 0.5).floor() as i32
    }
}

impl TBox {
    fn from_blob(b: &BlobBox, page_height: i32) -> Self {
        TBox {
            left: b.x,
            bottom: page_height - (b.y + b.h),
            right: b.x + b.w,
            top: page_height - b.y,
        }
    }

    /// `TBOX::rotate`: rotate the four corners (`ICOORD::rotate` rounds each
    /// coordinate) and keep the bounding box.
    fn rotate(&self, rot: (f32, f32)) -> Self {
        let corners = [
            (self.left, self.top),
            (self.right, self.top),
            (self.left, self.bottom),
            (self.right, self.bottom),
        ];
        let mut out: Option<TBox> = None;
        for (x, y) in corners {
            let rx =
                int_cast_rounded(f64::from(rot.0) * f64::from(x) - f64::from(rot.1) * f64::from(y));
            let ry =
                int_cast_rounded(f64::from(rot.1) * f64::from(x) + f64::from(rot.0) * f64::from(y));
            out = Some(match out {
                None => TBox {
                    left: rx,
                    bottom: ry,
                    right: rx,
                    top: ry,
                },
                Some(t) => TBox {
                    left: t.left.min(rx),
                    bottom: t.bottom.min(ry),
                    right: t.right.max(rx),
                    top: t.top.max(ry),
                },
            });
        }
        out.unwrap_or(*self)
    }

    fn union(&self, other: &TBox) -> TBox {
        TBox {
            left: self.left.min(other.left),
            bottom: self.bottom.min(other.bottom),
            right: self.right.max(other.right),
            top: self.top.max(other.top),
        }
    }
}

/// The deskew rotation vector the C++ builds from the page gradient.
fn deskew_rotation(gradient: f32) -> (f32, f32) {
    let length = (gradient * gradient + 1.0).sqrt();
    (1.0 / length, -gradient / length)
}

/// `deskew_block_coords` (makerow.cpp:735).
fn deskew_block_coords(rows: &[ToRow], gradient: f32, page_height: i32) -> Option<TBox> {
    let rot = deskew_rotation(gradient);
    let mut out: Option<TBox> = None;
    for r in rows {
        for b in &r.blobs {
            let boxed = TBox::from_blob(b, page_height).rotate(rot);
            out = Some(match out {
                None => boxed,
                Some(t) => t.union(&boxed),
            });
        }
    }
    out
}

/// `compute_line_occupation` (makerow.cpp:794) — the y-projection of the
/// deskewed blobs and its first difference: (occupation, deltas).
fn compute_line_occupation(
    rows: &[ToRow],
    gradient: f32,
    min_y: i32,
    max_y: i32,
    page_height: i32,
) -> (Vec<i32>, Vec<i32>) {
    let line_count = (max_y - min_y + 1).max(0) as usize;
    let rot = deskew_rotation(gradient);
    let mut deltas = vec![0i32; line_count];
    for r in rows {
        for b in &r.blobs {
            let bb = TBox::from_blob(b, page_height).rotate(rot);
            let width = bb.right - bb.left;
            let idx = bb.bottom - min_y;
            if idx >= 0 && (idx as usize) < line_count {
                deltas[idx as usize] += width;
            }
            let idx = bb.top - min_y;
            if idx >= 0 && (idx as usize) < line_count {
                deltas[idx as usize] -= width;
            }
        }
    }
    let mut occupation = vec![0i32; line_count];
    if line_count > 0 {
        occupation[0] = deltas[0];
        for i in 1..line_count {
            occupation[i] = occupation[i - 1] + deltas[i];
        }
    }
    (occupation, deltas)
}

/// `compute_occupation_threshold` (makerow.cpp:847) — the rolling-window
/// text/background thresholds.
fn compute_occupation_threshold(
    low_window: i32,
    high_window: i32,
    line_count: i32,
    occupation: &[i32],
    thresholds: &mut [i32],
    params: &crate::textord::TextordParams,
) {
    let divisor = (((low_window + high_window) as f64) / params.occupancy_threshold).ceil() as i32;
    let mut line_index = 0i32;
    let mut sum = 0i32;
    let mut min_occ = occupation.first().copied().unwrap_or(0);
    if low_window + high_window < line_count {
        let mut high_index = 0i32;
        while high_index < low_window && (high_index as usize) < occupation.len() {
            sum += occupation[high_index as usize];
            high_index += 1;
        }
        let mut low_index = 0i32;
        while low_index < high_window && (high_index as usize) < occupation.len() {
            sum += occupation[high_index as usize];
            low_index += 1;
            high_index += 1;
        }
        let mut min_index = 0i32;
        let mut test_index = 1i32;
        while test_index < high_index && (test_index as usize) < occupation.len() {
            if occupation[test_index as usize] <= min_occ {
                min_occ = occupation[test_index as usize];
                min_index = test_index;
            }
            test_index += 1;
        }
        while line_index < low_window && (line_index as usize) < thresholds.len() {
            thresholds[line_index as usize] = (sum - min_occ) / divisor + min_occ;
            line_index += 1;
        }
        low_index = 0;
        while high_index < line_count && (high_index as usize) < occupation.len() {
            sum -= occupation[low_index as usize];
            sum += occupation[high_index as usize];
            if occupation[high_index as usize] <= min_occ {
                min_occ = occupation[high_index as usize];
                min_index = high_index;
            }
            if min_index <= low_index {
                min_occ = occupation[low_index as usize + 1];
                min_index = low_index + 1;
                let mut ti = low_index + 2;
                while ti <= high_index && (ti as usize) < occupation.len() {
                    if occupation[ti as usize] <= min_occ {
                        min_occ = occupation[ti as usize];
                        min_index = ti;
                    }
                    ti += 1;
                }
            }
            if (line_index as usize) < thresholds.len() {
                thresholds[line_index as usize] = (sum - min_occ) / divisor + min_occ;
            }
            line_index += 1;
            low_index += 1;
            high_index += 1;
        }
    } else {
        let mut low_index = 0i32;
        while low_index < line_count && (low_index as usize) < occupation.len() {
            if occupation[low_index as usize] < min_occ {
                min_occ = occupation[low_index as usize];
            }
            sum += occupation[low_index as usize];
            low_index += 1;
        }
    }
    while line_index < line_count && (line_index as usize) < thresholds.len() {
        thresholds[line_index as usize] = (sum - min_occ) / divisor + min_occ;
        line_index += 1;
    }
}

/// `compute_dropout_distances` (makerow.cpp:928) — rewrites `thresholds`
/// with the distance from each scanline to the nearest dropout.
fn compute_dropout_distances(occupation: &[i32], thresholds: &mut [i32], line_count: i32) {
    let mut distance = -line_count;
    let mut line_index = 0i32;
    loop {
        loop {
            distance -= 1;
            let prev_threshold = thresholds[line_index as usize];
            thresholds[line_index as usize] = distance;
            line_index += 1;
            if !(line_index < line_count
                && (occupation[line_index as usize] < thresholds[line_index as usize]
                    || occupation[line_index as usize - 1] >= prev_threshold))
            {
                break;
            }
        }
        if line_index < line_count {
            let mut back_index = line_index - 1;
            let mut next_dist = 1i32;
            while next_dist < -distance && back_index >= 0 {
                thresholds[back_index as usize] = next_dist;
                back_index -= 1;
                next_dist += 1;
                distance += 1;
            }
            distance = 1;
        }
        if !(line_index < line_count) {
            break;
        }
    }
}

/// `find_best_dropout_row` (makerow.cpp:691) — true when the row should be
/// deleted in favour of a neighbour with better dropout characteristics.
fn find_best_dropout_row(
    rows: &[ToRow],
    ri: usize,
    distance: i32,
    dist_limit: f32,
    line_index: i32,
) -> bool {
    let row = &rows[ri];
    let (row_inc, abs_dist) = if distance < 0 {
        (1i32, -distance)
    } else {
        (-1i32, distance)
    };
    if abs_dist as f32 > dist_limit {
        return true; // too far - delete
    }
    if !((distance < 0 && ri + 1 < rows.len()) || (distance >= 0 && ri > 0)) {
        return false;
    }
    let mut row_offset = row_inc;
    loop {
        // `ELIST_ITERATOR::data_relative(int8_t offset)` (elst.h): the offset
        // is narrowed to 8 bits; -1 is the previous row, a positive offset
        // walks forward round the circular list, and an offset below -1
        // (which it documents as invalid) returns the current row in a
        // release build, so the row is then compared with itself.
        let offset = row_offset as i8;
        let idx = if offset == -1 {
            (ri + rows.len() - 1) % rows.len()
        } else if offset < -1 {
            ri
        } else {
            (ri + offset as usize) % rows.len()
        };
        let next_row = &rows[idx];
        let next_index = next_row.intercept().floor() as i32;
        if (distance < 0
            && next_index < line_index
            && next_index > line_index + distance + distance)
            || (distance >= 0
                && next_index > line_index
                && next_index < line_index + distance + distance)
        {
            return true; // other is nearer
        } else if (next_index == line_index || next_index == line_index + distance + distance)
            && row.believability() <= next_row.believability()
        {
            return true; // other is more believable
        }
        row_offset += row_inc;
        if !((next_index == line_index || next_index == line_index + distance + distance)
            // `row_offset` is a signed int32_t in the C++ (makerow.cpp:700):
            // walking backwards it goes negative and stays below the length,
            // so the loop goes on instead of stopping after one step.
            && row_offset < rows.len() as i32)
        {
            break;
        }
    }
    false
}

/// The order `BLOBNBOX_IT::add_list_after` produces (elst.h:426): the
/// iterator is not advanced between calls, so every list after the first is
/// spliced in at the same fixed position and the result is the first list
/// followed by the remaining lists in reverse order.
fn add_lists_like_blob_iterator(dest: &mut Vec<BlobBox>, lists: Vec<Vec<BlobBox>>) {
    let mut lists = lists.into_iter();
    let Some(first) = lists.next() else {
        return;
    };
    if dest.is_empty() {
        // The first list fills the empty list; later splices land right after
        // its end, so it stays at the front.
        dest.extend(first);
        let split = dest.len();
        for list in lists {
            dest.splice(split..split, list);
        }
    } else {
        // The iterator sits on the first existing element; every list is
        // spliced in right after it, so the additions come out in reverse.
        for list in std::iter::once(first).chain(lists) {
            dest.splice(1..1, list);
        }
    }
}

/// One `add_list_after` with `set_to_list` on an existing list: the iterator
/// sits on the first element, so the list is spliced in right after it.
fn add_list_after_first(dest: &mut Vec<BlobBox>, list: Vec<BlobBox>) {
    if list.is_empty() {
        return;
    }
    if dest.is_empty() {
        *dest = list;
    } else {
        dest.splice(1..1, list);
    }
}

/// `delete_non_dropout_rows` (makerow.cpp:607): drops rows too far from a
/// dropout and hands every row's blobs back to `block_blobs` (the rows stay
/// as frames for the re-assignment passes).
fn delete_non_dropout_rows(
    rows: &mut Vec<ToRow>,
    block_blobs: &mut Vec<BlobBox>,
    gradient: f32,
    m: &BlockMetrics,
    page_height: i32,
) {
    if rows.is_empty() {
        return;
    }
    let block_box = match deskew_block_coords(rows, gradient, page_height) {
        Some(b) => b,
        None => return,
    };
    let mut min_y = block_box.bottom - 1;
    let mut max_y = block_box.top + 1;
    for r in rows.iter() {
        let line_index = r.intercept().floor() as i32;
        if line_index <= min_y {
            min_y = line_index - 1;
        }
        if line_index >= max_y {
            max_y = line_index + 1;
        }
    }
    let line_count = max_y - min_y + 1;
    if line_count <= 0 {
        return;
    }
    let (occupation, mut thresholds) =
        compute_line_occupation(rows, gradient, min_y, max_y, page_height);
    let low_window = (f64::from(m.line_spacing)
        * (f64::from(K_DESCENDER_FRACTION) + f64::from(K_ASCENDER_FRACTION)))
    .ceil() as i32;
    let high_window = (f64::from(m.line_spacing)
        * (f64::from(K_XHEIGHT_FRACTION) + f64::from(K_ASCENDER_FRACTION)))
    .ceil() as i32;
    compute_occupation_threshold(
        low_window,
        high_window,
        line_count,
        &occupation,
        &mut thresholds,
        &m.params,
    );
    compute_dropout_distances(&occupation, &mut thresholds, line_count);

    let mut i = 0usize;
    // The C++ gives the blobs back with one `BLOBNBOX_IT` that is never
    // advanced: `add_list_after` splices each row's list immediately after
    // the iterator's fixed position, so the first list stays put and the
    // rest come out in reverse addition order. Replicate that order — the
    // later passes' tie-breaking (`DetLineFit` on equal-x blobs) depends on it.
    let mut added: Vec<Vec<BlobBox>> = Vec::new();
    while i < rows.len() {
        let line_index = rows[i].intercept().floor() as i32;
        let idx = (line_index - min_y) as usize;
        let distance = thresholds.get(idx).copied().unwrap_or(i32::MAX);
        let drop = find_best_dropout_row(rows, i, distance, m.line_spacing / 2.0, line_index);
        if drop {
            added.push(rows.remove(i).blobs);
        } else {
            i += 1;
        }
    }
    // Hand the survivors' blobs back (makerow.cpp:686).
    for r in rows.iter_mut() {
        added.push(std::mem::take(&mut r.blobs));
    }
    add_lists_like_blob_iterator(block_blobs, added);
}

/// `adjust_row_limits` (makerow.cpp:1124): re-derive the limits from each
/// row's intercept and the fraction split.
fn adjust_row_limits(rows: &mut [ToRow]) {
    for r in rows.iter_mut() {
        let size = f64::from(r.y_max - r.y_min)
            / (f64::from(K_XHEIGHT_FRACTION)
                + f64::from(K_ASCENDER_FRACTION)
                + f64::from(K_DESCENDER_FRACTION));
        let ymax = size * (f64::from(K_XHEIGHT_FRACTION) + f64::from(K_ASCENDER_FRACTION));
        let ymin = -size * f64::from(K_DESCENDER_FRACTION);
        let intercept = f64::from(r.intercept());
        r.set_limits((intercept + ymin) as f32, (intercept + ymax) as f32);
        r.merged = false;
    }
}

/// `compute_row_stats` (makerow.cpp:1158): linespacing/offset from the row
/// intercepts; updates the block metrics in place.
pub fn compute_row_stats(rows: &mut [ToRow], m: &mut BlockMetrics) {
    let rowcount = rows.len();
    if rowcount == 0 {
        return;
    }
    // The C++ walks the list from the bottom upwards; with rows stored
    // top-first that is a reverse iteration, and `prev_row` is the row below.
    let mut spacing_rows: Vec<usize> = Vec::new();
    let mut prev_row: Option<usize> = None;
    for idx in (0..rowcount).rev() {
        if let Some(p) = prev_row {
            spacing_rows.push(p);
            let spacing = f64::from(rows[idx].intercept() - rows[p].intercept());
            rows[p].spacing = spacing as f32;
            if rows[p].spacing < 0.1 && rows[p].spacing > -0.1 {
                rows[p].spacing = 0.0; // avoid tiny disp_quant_factor values
            }
        }
        prev_row = Some(idx);
    }
    let key = prev_row.unwrap_or(0);
    m.key_row = key;
    m.baseline_offset = (f64::from(rows[key].parallel_c) % f64::from(m.line_spacing)) as f32;

    let spacing_count = spacing_rows.len();
    if spacing_count > 0 {
        let s = |i: usize| rows[spacing_rows[i]].spacing;
        let mut order: Vec<usize> = (0..spacing_count).collect();
        order.sort_by(|&a, &b| s(a).partial_cmp(&s(b)).unwrap_or(std::cmp::Ordering::Equal));
        let iqr = f64::from(s(order[spacing_count * 3 / 4]) - s(order[spacing_count / 4]));
        let mid = order[spacing_count / 2];
        let mid_spacing = s(mid);
        m.key_row = spacing_rows[mid];
        if spacing_count > 2 && iqr < f64::from(mid_spacing) * m.params.linespace_iqrlimit {
            if !m.params.new_initial_xheight {
                if mid_spacing < m.line_spacing && mid_spacing > m.line_size {
                    m.line_size = mid_spacing;
                } else if mid_spacing > m.line_spacing {
                    m.line_size = m.line_spacing;
                }
            } else if mid_spacing < m.line_spacing {
                m.line_size = mid_spacing;
            } else {
                m.line_size = m.line_spacing;
            }
            if m.line_size < m.params.min_xheight as f32 {
                m.line_size = m.params.min_xheight as f32;
            }
            m.line_spacing = mid_spacing;
            m.max_blob_size = (f64::from(m.line_spacing) * m.params.excess_blobsize) as f32;
        }
        m.baseline_offset =
            (f64::from(rows[m.key_row].intercept()) % f64::from(m.line_spacing)) as f32;
    }
}

/// `expand_rows` (makerow.cpp:971): expand each row to the allowed limits,
/// swallowing neighbours that fall inside them.
fn expand_rows(
    rows: &mut Vec<ToRow>,
    block_blobs: &mut Vec<BlobBox>,
    gradient: f32,
    m: &mut BlockMetrics,
    page_height: i32,
) {
    adjust_row_limits(rows);
    if m.params.new_initial_xheight {
        if rows.is_empty() {
            return;
        }
        compute_row_stats(rows, m);
    }
    assign_blobs_to_rows_ex(
        block_blobs,
        rows,
        page_height,
        m,
        AssignPass::expand(gradient),
    );
    if rows.is_empty() {
        return;
    }
    fit_parallel_rows(rows, gradient, page_height, &m.params);
    if !m.params.new_initial_xheight {
        compute_row_stats(rows, m);
    }
    if rows.is_empty() {
        return;
    }
    let mut idx = rows.len() - 1; // C++ starts at the bottom row
    loop {
        let y_max = rows[idx].y_max;
        let y_min = rows[idx].y_min;
        let intercept = rows[idx].intercept();
        let mut y_bottom = (f64::from(intercept)
            - f64::from(m.line_size) * m.params.expansion_factor * f64::from(K_DESCENDER_FRACTION))
            as f32;
        let mut y_top = (f64::from(intercept)
            + f64::from(m.line_size)
                * m.params.expansion_factor
                * (f64::from(K_XHEIGHT_FRACTION) + f64::from(K_ASCENDER_FRACTION)))
            as f32;
        let mut new_min = y_min;
        let mut new_max = y_max;
        if y_min > y_bottom {
            let mut swallowed = true;
            while swallowed && idx + 1 < rows.len() {
                swallowed = false;
                let (t_min, t_max) = (rows[idx + 1].y_min, rows[idx + 1].y_max);
                if t_max > y_bottom {
                    if t_min > y_bottom {
                        // eat the row below
                        let eaten = rows.remove(idx + 1);
                        rows[idx].blobs.extend(eaten.blobs);
                        swallowed = true;
                    } else if t_max < y_min {
                        y_bottom = t_max;
                    } else {
                        y_bottom = y_min; // can't expand it
                    }
                }
            }
            new_min = y_bottom;
        }
        if y_max < y_top {
            let mut swallowed = true;
            while swallowed && idx > 0 {
                swallowed = false;
                let (t_min, t_max) = (rows[idx - 1].y_min, rows[idx - 1].y_max);
                if t_min < y_top {
                    if t_max < y_top {
                        // eat the row above
                        let eaten = rows.remove(idx - 1);
                        idx -= 1;
                        rows[idx].blobs.extend(eaten.blobs);
                        swallowed = true;
                    } else if t_min < y_max {
                        y_top = t_min;
                    } else {
                        y_top = y_max;
                    }
                }
            }
            new_max = y_top;
        }
        rows[idx].set_limits(new_min, new_max);
        if idx == 0 {
            break;
        }
        idx -= 1;
    }
}

/// `cleanup_rows_making` (makerow.cpp:558): the parallel-fit / dropout /
/// expansion passes followed by re-assignment passes 1-3.
#[allow(clippy::too_many_arguments)]
pub fn cleanup_rows_making(
    rows: &mut Vec<ToRow>,
    blobs: &mut Vec<BlobBox>,
    large: &mut Vec<BlobBox>,
    noise: &mut Vec<BlobBox>,
    small: &mut Vec<BlobBox>,
    gradient: f32,
    m: &mut BlockMetrics,
    page_height: i32,
) {
    cleanup_rows_making_with(
        rows,
        blobs,
        large,
        noise,
        small,
        gradient,
        m,
        page_height,
        |_, _| {},
    );
}

/// [`cleanup_rows_making`] with an observer called after each
/// stage, tagged the way the C++ probes print them (`tools/gen-psm5-stages.sh`): `fit`,
/// `del`, `exp`, then `p1`, `p2`, `p3`. The alignment test walks the two dumps together so
/// a divergence can be attributed to one stage instead of only to the final lines.
#[allow(clippy::too_many_arguments)]
pub fn cleanup_rows_making_with(
    rows: &mut Vec<ToRow>,
    blobs: &mut Vec<BlobBox>,
    large: &mut Vec<BlobBox>,
    noise: &mut Vec<BlobBox>,
    small: &mut Vec<BlobBox>,
    gradient: f32,
    m: &mut BlockMetrics,
    page_height: i32,
    mut on_stage: impl FnMut(&str, &[ToRow]),
) {
    fit_parallel_rows(rows, gradient, page_height, &m.params);
    on_stage("fit", rows);
    delete_non_dropout_rows(rows, blobs, gradient, m, page_height);
    on_stage("del", rows);
    expand_rows(rows, blobs, gradient, m, page_height);
    on_stage("exp", rows);
    // Give the blobs back before the re-assignment passes. The C++ uses the
    // same never-advanced `BLOBNBOX_IT`, so the first row's list stays put and
    // the rest are spliced in reverse order.
    let added: Vec<Vec<BlobBox>> = rows
        .iter_mut()
        .map(|r| std::mem::take(&mut r.blobs))
        .collect();
    add_lists_like_blob_iterator(blobs, added);
    assign_blobs_to_rows_ex(blobs, rows, page_height, m, AssignPass::reassign(gradient));
    on_stage("p1", rows);
    // `blob_it.set_to_list(&block->blobs)` puts the iterator on the first
    // element; each `add_list_after` then splices right after it.
    add_list_after_first(blobs, std::mem::take(large));
    assign_blobs_to_rows_ex(blobs, rows, page_height, m, AssignPass::make_rows(gradient));
    on_stage("p2", rows);
    add_list_after_first(blobs, std::mem::take(noise));
    add_list_after_first(blobs, std::mem::take(small));
    assign_blobs_to_rows_ex(blobs, rows, page_height, m, AssignPass::reassign(gradient));
    on_stage("p3", rows);
}

/// `make_rows` + `make_initial_textrows` for a single block: pass-0
/// assignment, per-row line fit, page skew, then the cleanup chain.
/// Returns (page gradient, rows); the C++ computes the skew over all blocks
/// of the page, which for the single-block PSM 6 page is these rows.
pub fn make_rows(
    blobs: &mut Vec<BlobBox>,
    large: &mut Vec<BlobBox>,
    noise: &mut Vec<BlobBox>,
    small: &mut Vec<BlobBox>,
    page_height: i32,
    m: &mut BlockMetrics,
) -> (f32, Vec<ToRow>) {
    make_rows_with(blobs, large, noise, small, page_height, m, |_, _| {})
}

/// [`make_rows`] with a stage observer: `p0` after the first assignment,
/// then the `cleanup_rows_making` tags (`fit`, `del`, `exp`, `p1`, `p2`, `p3`). Used by the
/// alignment test to attribute a divergence to one stage.
#[allow(clippy::too_many_arguments)]
pub fn make_rows_with(
    blobs: &mut Vec<BlobBox>,
    large: &mut Vec<BlobBox>,
    noise: &mut Vec<BlobBox>,
    small: &mut Vec<BlobBox>,
    page_height: i32,
    m: &mut BlockMetrics,
    mut on_stage: impl FnMut(&str, &[ToRow]),
) -> (f32, Vec<ToRow>) {
    let mut rows: Vec<ToRow> = Vec::new();
    assign_blobs_to_rows_ex(blobs, &mut rows, page_height, m, AssignPass::initial());
    on_stage("p0", &rows);
    for r in rows.iter_mut() {
        fit_lms_line(r, page_height);
    }
    let (port_m, _port_err) = compute_page_skew(&rows, &m.params);
    cleanup_rows_making_with(
        &mut rows,
        blobs,
        large,
        noise,
        small,
        port_m,
        m,
        page_height,
        &mut on_stage,
    );
    (port_m, rows)
}

/// `pre_associate_blobs` (makerow.cpp:1841): merge the blobs of each row that
/// overlap their neighbour sideways, then chop the wide ones into equal pieces.
///
/// The C++ merges into the running box and marks the neighbour `joined` without
/// dropping it from the list; the port keeps it too, since later passes skip
/// joined blobs. Where the C++'s chop turns to the blob's own outline for each
/// piece's y limits, the port reads the outline arena instead.
pub fn pre_associate_blobs(
    to_block: &mut crate::textord::workingpartset::ToBlock,
    blobs: &[PartBlob],
    outlines: &[CBlob],
    page_height: i32,
) {
    use crate::textord::blkocc::{K_XHEIGHT_FRACTION, TEXTORD_CHOP_WIDTH};
    let chop_xheight = to_block.line_size * K_XHEIGHT_FRACTION as f32 * TEXTORD_CHOP_WIDTH as f32;
    for row in to_block.rows.iter_mut() {
        let mut i = 0;
        while i < row.blobs.len() {
            // Merge the blobs the running box overlaps sideways.
            let mut merged = box_of(&row.blobs[i]);
            let mut last = i;
            loop {
                if last + 1 >= row.blobs.len() {
                    break;
                }
                let next = box_of(&row.blobs[last + 1]);
                if !merged.major_x_overlap(&next) {
                    break;
                }
                merged = merged.union(&next);
                // `BLOBNBOX::merge`: the neighbour is marked joined and stays.
                row.blobs[last + 1].joined_to_prev = true;
                last += 1;
            }
            set_box(&mut row.blobs[i], &merged);
            let inserted = chop_row_blob(
                &mut row.blobs,
                i,
                last,
                blobs,
                outlines,
                page_height,
                chop_xheight,
            );
            // The C++ steps past the merged range and the pieces it inserted.
            i = last + 1 + inserted;
        }
    }
}

/// Write a box back onto a row blob. `box_of` puts the blob's top-down top row
/// in the grid's `bottom`, so the round trip is a straight copy.
fn set_box(blob: &mut BlobBox, grid: &crate::textord::blobgrid::GridBox) {
    blob.x = grid.left;
    blob.y = grid.bottom;
    blob.w = grid.width();
    blob.h = grid.height();
}

/// `BLOBNBOX::chop` (blobbox.cpp:117): chop the blob at `index` — over the boxes
/// from it through `last`, the ones it merged — into equal pieces, using the
/// x-height as a guide. Nothing is really chopped: the blob's own box becomes
/// the leftmost piece and the rest are inserted as fake boxes after it.
#[allow(clippy::too_many_arguments)]
fn chop_row_blob(
    row: &mut Vec<BlobBox>,
    index: usize,
    last: usize,
    blobs: &[PartBlob],
    outlines: &[CBlob],
    page_height: i32,
    xheight: f32,
) -> usize {
    let blob_box = box_of(&row[index]);
    if xheight <= 0.0 {
        return 0;
    }
    let blobcount = (blob_box.width() as f32 / xheight).floor() as i32;
    if blobcount <= 1 {
        return 0;
    }
    // The outlines of the boxes in the range, as the C++ reads their cblobs.
    // A link that does not resolve means no outline, the same as a null cblob —
    // the result-model path hands over no arenas at all.
    let mut range_outlines: Vec<&CBlob> = Vec::new();
    for b in &row[index..=last] {
        if let Some(source) = b.source {
            if let Some(ci) = blobs.get(source).and_then(|b| b.outline) {
                if let Some(cblob) = outlines.get(ci) {
                    range_outlines.push(cblob);
                }
            }
        }
    }
    if range_outlines.is_empty() {
        return 0; // No outline to measure the pieces with, as with a null cblob.
    }
    let blobwidth = (blob_box.width() + 1) as f32 / blobcount as f32;
    let mut rightx = blob_box.right as f32;
    let mut pieces: Vec<BlobBox> = Vec::new();
    let mut leftmost: Option<BlobBox> = None;
    for blobindex in (0..blobcount).rev() {
        let mut ymin = f32::MAX;
        let mut ymax = -f32::MAX;
        for outline in &range_outlines {
            let (lo, hi) =
                crate::ccstruct::coutln::find_cblob_vlimits(outline, rightx - blobwidth, rightx);
            ymin = ymin.min(lo);
            ymax = ymax.max(hi);
        }
        if ymin < ymax {
            let mut leftx = (rightx - blobwidth).floor() as i32;
            if leftx < blob_box.left {
                leftx = blob_box.left; // Clip to the real box.
            }
            let right = rightx.ceil() as i32;
            let top = ymax.ceil() as i32;
            let bottom = ymin.floor() as i32;
            let piece = BlobBox {
                x: leftx,
                // The row's boxes are top-down; the outline's y is TBOX.
                y: page_height - top,
                w: right - leftx,
                h: top - bottom,
                source: None,
                outline: None,
                // `BLOBNBOX::chop` makes these without a C_BLOB: `box_next`
                // folds them into the blob's own box.
                pre_chopped: true,
                ..BlobBox::new(0, 0, 0, 0)
            };
            if blobindex == 0 {
                leftmost = Some(piece);
            } else {
                pieces.push(piece);
            }
        }
        rightx -= blobwidth;
    }
    if let Some(piece) = leftmost {
        // The blob's box becomes the leftmost piece; it keeps its identity.
        row[index].x = piece.x;
        row[index].y = piece.y;
        row[index].w = piece.w;
        row[index].h = piece.h;
    }
    // The C++ adds each fake after its `end_it` without moving the iterator, so
    // the pieces end up left to right; the port inserts them the same way.
    let inserted = pieces.len();
    for (at, piece) in (last + 1..).zip(pieces.iter().rev()) {
        row.insert(at, *piece);
    }
    inserted
}
/// rows for being underlines and move the ones that are into the block's own
/// list; a wide blob that is not an underline but overlaps too many of its row's
/// blobs becomes a large blob instead.
///
/// Each blob's outline is rotated first — its deskew undone and the page's skew
/// applied — because the test measures the ink against a horizontal baseline.
pub fn separate_underlines(
    to_block: &mut crate::textord::workingpartset::ToBlock,
    blobs: &[PartBlob],
    outlines: &[CBlob],
    gradient: f32,
    rotation: (f32, f32),
    params: &crate::textord::TextordParams,
) {
    use crate::textord::blkocc::{K_ASCENDER_FRACTION, K_XHEIGHT_FRACTION, test_underline};
    use crate::textord::noiserows::count_overlaps;

    // The C++: the skew direction is (1, -gradient) normalised, and the blob is
    // rotated by the inverse deskew turned through that direction.
    let length = (1.0 + gradient * gradient).sqrt();
    let g_vec = (1.0 / length, -gradient / length);
    let (rx, ry) = (rotation.0, -rotation.1);
    let blob_rotation = (rx * g_vec.0 - ry * g_vec.1, ry * g_vec.0 + rx * g_vec.1);
    let line_size = f64::from(to_block.line_size);
    let min_blob_height = (params.min_blob_height_fraction * line_size + 0.5) as i32;
    let xheight = (line_size * (K_XHEIGHT_FRACTION + K_ASCENDER_FRACTION / 2.0)) as i32;

    for row in to_block.rows.iter_mut() {
        let intercept = row.intercept() as i32;
        let mut i = 0;
        while i < row.blobs.len() {
            let Some(source) = row.blobs[i].source else {
                i += 1;
                continue;
            };
            let blob_box = box_of(&row.blobs[i]);
            if f64::from(blob_box.width()) <= line_size * params.underline_width {
                i += 1;
                continue;
            }
            // The blob link into the page's arenas is optional in the port, and
            // a caller that has no arena to hand over (the result-model path)
            // passes empty slices: treat a link that does not resolve as an
            // absent outline rather than indexing past the end.
            let Some(blob) = blobs.get(source) else {
                i += 1;
                continue;
            };
            let Some(outline) = blob.outline else {
                i += 1;
                continue;
            };
            let Some(cblob) = outlines.get(outline) else {
                i += 1;
                continue;
            };
            let rotated = crate::ccstruct::coutln::crotate_cblob(cblob, blob_rotation);
            if test_underline(&rotated, intercept, xheight, params) {
                // Moved out of the row into the block's underline list.
                row.blobs.remove(i);
                to_block.underlines.push(source);
            } else if count_overlaps(&blob_box, min_blob_height, &row.blobs)
                > params.max_blob_overlaps
            {
                row.blobs.remove(i);
                to_block.large_blobs.push(source);
            } else {
                i += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A blob wider than `line_size * kXHeightFraction * textord_chop_width`
    /// is chopped into equal pieces: the blob keeps its identity as the leftmost
    /// piece and the rest are inserted as fake boxes.
    #[test]
    fn a_wide_blob_is_chopped_into_equal_pieces() {
        use crate::ccstruct::coutln::CBlob;
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;
        use crate::textord::workingpartset::ToBlock;

        let page_height = 12;
        let mut pix = PixBinary::new(28, page_height);
        for y in 2..4 {
            for x in 2..22 {
                pix.set(x, y);
            }
        }
        let outlines: Vec<CBlob> = block_edges(&pix)
            .into_iter()
            .map(|o| CBlob::new(vec![o]))
            .collect();
        let bbox = outlines[0].bounding_box();
        let blobs = vec![PartBlob {
            bbox,
            outline: Some(0),
            ..Default::default()
        }];
        // line_size 4 gives a chop x-height of 4 * 0.5 * 1.5 = 3, so a twenty
        // wide blob makes floor(20 / 3) = 6 pieces.
        let mut to_block = ToBlock {
            line_size: 4.0,
            ..Default::default()
        };
        let mut row = ToRow::default();
        row.blobs.push(BlobBox {
            x: bbox.left,
            y: page_height - bbox.top,
            w: bbox.width(),
            h: bbox.height(),
            source: Some(0),
            ..BlobBox::new(0, 0, 0, 0)
        });
        to_block.rows.push(row);

        pre_associate_blobs(&mut to_block, &blobs, &outlines, page_height);
        let pieces = &to_block.rows[0].blobs;
        assert_eq!(pieces.len(), 6, "six equal pieces");
        assert_eq!(
            pieces[0].source,
            Some(0),
            "the blob keeps its identity as the leftmost piece"
        );
        assert!(
            pieces[1..].iter().all(|b| b.source.is_none()),
            "the rest are fakes with no arena blob"
        );
        assert!(
            pieces.iter().all(|b| b.w > 0 && b.h > 0),
            "every piece has a box"
        );
    }

    /// A wide blob that is not an underline but overlaps most of its row's
    /// blobs becomes a large blob instead.
    #[test]
    fn a_wide_blob_overlapping_its_row_becomes_a_large_blob() {
        use crate::ccstruct::coutln::CBlob;
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;
        use crate::textord::workingpartset::ToBlock;

        let page_height = 20;
        // A wide block sitting in the x-height band, so it is no underline.
        let mut pix = PixBinary::new(40, page_height);
        for y in 8..12 {
            for x in 2..34 {
                pix.set(x, y);
            }
        }
        let outlines: Vec<CBlob> = block_edges(&pix)
            .into_iter()
            .map(|o| CBlob::new(vec![o]))
            .collect();
        let bbox = outlines[0].bounding_box();
        let blobs = vec![PartBlob {
            bbox,
            outline: Some(0),
            ..Default::default()
        }];
        // line_size 4 puts the width gate at 8 and the height gate at 3.5, so
        // the wide blob qualifies and the small ones count as overlaps.
        let mut to_block = ToBlock {
            line_size: 4.0,
            ..Default::default()
        };
        let mut row = ToRow {
            // The baseline sits at the blob's own bottom, so its ink is in the
            // x-height band and it is not an underline.
            y_origin: (bbox.bottom + 1) as f32,
            xheight: 4.0,
            ..Default::default()
        };
        row.blobs.push(BlobBox {
            x: bbox.left,
            y: page_height - bbox.top,
            w: bbox.width(),
            h: bbox.height(),
            source: Some(0),
            ..BlobBox::new(0, 0, 0, 0)
        });
        // Four more blobs overlapping it, plus the blob itself, is five, which
        // is past the overlap limit of four.
        for i in 0..4 {
            row.blobs.push(BlobBox::new(
                bbox.left + 2 * i,
                page_height - bbox.top,
                6,
                6,
            ));
        }
        to_block.rows.push(row);

        separate_underlines(
            &mut to_block,
            &blobs,
            &outlines,
            0.0,
            (1.0, 0.0),
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(to_block.large_blobs, vec![0], "it became a large blob");
        assert!(to_block.underlines.is_empty(), "it is no underline");
        assert_eq!(to_block.rows[0].blobs.len(), 4, "it left its row");
    }

    /// The blobs a row's blob overlaps sideways are merged into it: the running
    /// box grows over them and the neighbour is marked joined, as the C++ marks
    /// it with `BLOBNBOX::merge`.
    #[test]
    fn pre_associating_merges_the_overlapping_blobs_of_a_row() {
        use crate::textord::workingpartset::ToBlock;

        let mut to_block = ToBlock {
            // A line size large enough that the merged blob is not chopped.
            line_size: 20.0,
            ..Default::default()
        };
        let mut row = ToRow::default();
        row.blobs.push(BlobBox::new(2, 0, 10, 6)); // x 2..12
        row.blobs.push(BlobBox::new(6, 0, 10, 6)); // x 6..16, overlapping
        to_block.rows.push(row);

        pre_associate_blobs(&mut to_block, &[], &[], 20);
        assert_eq!(to_block.rows[0].blobs.len(), 2, "both stay in the row");
        assert!(
            to_block.rows[0].blobs[1].joined_to_prev,
            "the neighbour is marked joined"
        );
        assert_eq!(
            to_block.rows[0].blobs[0].w, 14,
            "the first blob's box grew over both"
        );
    }

    /// A wide, low bar under a baseline is moved out of its row into the
    /// block's underline list.
    #[test]
    fn a_wide_low_bar_becomes_an_underline() {
        use crate::ccstruct::coutln::CBlob;
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;
        use crate::textord::workingpartset::ToBlock;

        // A 20-wide, 2-tall bar at image y=2..4.
        let mut pix = PixBinary::new(28, 12);
        for y in 2..4 {
            for x in 2..22 {
                pix.set(x, y);
            }
        }
        let outlines: Vec<CBlob> = block_edges(&pix)
            .into_iter()
            .map(|o| CBlob::new(vec![o]))
            .collect();
        assert_eq!(outlines.len(), 1);
        let bbox = outlines[0].bounding_box();
        // line_size 2 makes the bar more than twice as wide as it is tall.
        let blobs = vec![PartBlob {
            bbox,
            outline: Some(0),
            ..Default::default()
        }];
        let mut to_block = ToBlock {
            line_size: 2.0,
            ..Default::default()
        };
        let mut row = ToRow {
            // The baseline sits just above the bar's top (TBOX space).
            y_origin: (bbox.top + 2) as f32,
            ..Default::default()
        };
        // The row's box is in top-down coordinates: y = page_height - top.
        row.blobs.push(BlobBox {
            x: bbox.left,
            y: 12 - bbox.top,
            w: bbox.width(),
            h: bbox.height(),
            source: Some(0),
            ..BlobBox::new(0, 0, 0, 0)
        });
        to_block.rows.push(row);

        separate_underlines(
            &mut to_block,
            &blobs,
            &outlines,
            0.0,
            (1.0, 0.0),
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(to_block.underlines, vec![0], "the bar is an underline");
        assert!(to_block.large_blobs.is_empty());
        assert!(
            to_block.rows[0].blobs.is_empty(),
            "it left the row it came from"
        );
    }

    /// `textord_underline_width` gates the same decision: a value larger than
    /// the bar's width in line sizes leaves every blob in its row, which is
    /// what the C++ `blob_box.width() > line_size * textord_underline_width`
    /// test does (makerow.cpp:1806).
    #[test]
    fn underline_width_keeps_the_bar_when_large_enough() {
        use crate::ccstruct::coutln::CBlob;
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;
        use crate::textord::workingpartset::ToBlock;

        let mut pix = PixBinary::new(28, 12);
        for y in 2..4 {
            for x in 2..22 {
                pix.set(x, y);
            }
        }
        let outlines: Vec<CBlob> = block_edges(&pix)
            .into_iter()
            .map(|o| CBlob::new(vec![o]))
            .collect();
        let bbox = outlines[0].bounding_box();
        let blobs = vec![PartBlob {
            bbox,
            outline: Some(0),
            ..Default::default()
        }];
        let mut to_block = ToBlock {
            line_size: 2.0,
            ..Default::default()
        };
        let mut row = ToRow {
            y_origin: (bbox.top + 2) as f32,
            ..Default::default()
        };
        row.blobs.push(BlobBox {
            x: bbox.left,
            y: 12 - bbox.top,
            w: bbox.width(),
            h: bbox.height(),
            source: Some(0),
            ..BlobBox::new(0, 0, 0, 0)
        });
        to_block.rows.push(row);

        let params = crate::textord::TextordParams {
            underline_width: 1000.0,
            ..Default::default()
        };
        separate_underlines(&mut to_block, &blobs, &outlines, 0.0, (1.0, 0.0), &params);
        assert!(
            to_block.underlines.is_empty(),
            "the width gate kept the bar in the row"
        );
        assert_eq!(to_block.rows[0].blobs.len(), 1);
    }

    /// Stand-in for the `filter_blobs` block metrics the pass-0 tests were
    /// tuned against (median height as line_size, block height + 2 as
    /// max_blob_size, line_size * 2.5 as line_spacing).
    fn assign_default(blobs: &[BlobBox], page_height: i32) -> Vec<ToRow> {
        let mut sizes = Stats::new(0, page_height.max(1));
        for b in blobs {
            sizes.add(b.h, 1);
        }
        let line_size = sizes.median() as f32;
        let block_top = blobs.iter().map(|b| b.y).min().unwrap_or(0);
        let block_bottom = blobs.iter().map(|b| b.y + b.h - 1).max().unwrap_or(0);
        let max_blob_size = (block_bottom - block_top + 2) as f32;
        assign_blobs_to_rows(blobs, page_height, line_size, max_blob_size, line_size)
    }

    #[test]
    fn single_line_one_row() {
        let blobs = vec![
            BlobBox::new(19, 50, 28, 35),
            BlobBox::new(50, 50, 21, 35),
            BlobBox::new(206, 50, 21, 35),
        ];
        let rows = assign_default(&blobs, 140);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].blobs.len(), 3);
        assert_eq!(rows[0].blobs[0].x, 19);
    }

    #[test]
    fn two_lines_split_by_gap() {
        // line A at y=20..39, line B at y=90..109 (h=20, page 200)
        let blobs = vec![
            BlobBox::new(10, 20, 20, 20),
            BlobBox::new(40, 20, 15, 20),
            BlobBox::new(10, 90, 20, 20),
            BlobBox::new(40, 90, 15, 20),
        ];
        let rows = assign_default(&blobs, 200);
        assert_eq!(rows.len(), 2);
        // visual order: line A first (top-down rows[0] has smaller y)
        assert!(rows[0].blobs.iter().all(|b| b.y == 20));
        assert!(rows[1].blobs.iter().all(|b| b.y == 90));
    }

    #[test]
    fn small_ascender_stays_in_same_line() {
        // pass-1 keeps blobs whose excess over the row is within
        // rowsize*overlap_x (cleanup merges the rest later): a 25-high
        // blob over a 20-high row joins it, not splits.
        let blobs = vec![
            BlobBox::new(10, 30, 10, 20), // x-height band y=30..49
            BlobBox::new(25, 25, 10, 25), // slight ascender y=25..49
            BlobBox::new(40, 30, 10, 20), // x-height y=30..49
        ];
        let rows = assign_default(&blobs, 140);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].blobs.len(), 3);
    }

    #[test]
    fn x_order_is_stable() {
        let blobs = vec![
            BlobBox::new(50, 10, 10, 10),
            BlobBox::new(10, 10, 10, 10),
            BlobBox::new(30, 10, 10, 10),
        ];
        let rows = assign_default(&blobs, 100);
        let xs: Vec<i32> = rows[0].blobs.iter().map(|b| b.x).collect();
        assert_eq!(xs, vec![10, 30, 50]);
    }

    #[test]
    fn fit_lms_line_follows_a_sloped_baseline() {
        // Bottoms lie on y_up = 21 + 0.1x (page height 200):
        // x centres 10/110/210 with bottoms 21/31/41 → gradient 0.1.
        let mut row = ToRow {
            blobs: vec![
                BlobBox::new(0, 160, 20, 19),   // bottom_up = 200 - 179 = 21
                BlobBox::new(100, 150, 20, 19), // bottom_up = 200 - 169 = 31
                BlobBox::new(200, 140, 20, 19), // bottom_up = 200 - 159 = 41
            ],
            ..ToRow::default()
        };
        fit_lms_line(&mut row, 200);
        assert!((row.line_m - 0.1).abs() < 1e-4, "m={}", row.line_m);
        assert!(row.line_error < 1e-3, "err={}", row.line_error);
    }

    #[test]
    fn page_skew_is_the_median_row_gradient() {
        // biased skewcalc: one vote per row (1 blob, row_err floored to 1).
        let rows = vec![
            ToRow {
                blobs: vec![BlobBox::new(0, 0, 10, 10)],
                line_m: 0.0,
                ..ToRow::default()
            },
            ToRow {
                blobs: vec![BlobBox::new(0, 0, 10, 10)],
                line_m: 0.02,
                ..ToRow::default()
            },
            ToRow {
                blobs: vec![BlobBox::new(0, 0, 10, 10)],
                line_m: 0.04,
                ..ToRow::default()
            },
        ];
        let (m, err) = compute_page_skew(&rows, &crate::textord::TextordParams::default());
        // sorted {0.0, 0.02, 0.04}, skew_ile 0.5 → index 1
        assert_eq!(m, 0.02);
        assert_eq!(err, 0.0);
    }

    /// `textord_skew_ile` selects the row-gradient quantile.
    #[test]
    fn page_skew_reads_the_skew_ile() {
        let rows = vec![
            ToRow {
                blobs: vec![BlobBox::new(0, 0, 10, 10)],
                line_m: 0.0,
                ..ToRow::default()
            },
            ToRow {
                blobs: vec![BlobBox::new(0, 0, 10, 10)],
                line_m: 0.02,
                ..ToRow::default()
            },
            ToRow {
                blobs: vec![BlobBox::new(0, 0, 10, 10)],
                line_m: 0.04,
                ..ToRow::default()
            },
        ];
        let p = crate::textord::TextordParams {
            skew_ile: 0.0,
            ..crate::textord::TextordParams::default()
        };
        assert_eq!(compute_page_skew(&rows, &p).0, 0.0);
        let p = crate::textord::TextordParams {
            skew_ile: 0.99,
            ..crate::textord::TextordParams::default()
        };
        assert_eq!(compute_page_skew(&rows, &p).0, 0.04);
    }

    #[test]
    fn set_parallel_line_rotates_the_intercept() {
        let mut row = ToRow {
            blobs: vec![BlobBox::new(0, 0, 10, 10); 4],
            ..ToRow::default()
        };
        row.set_parallel_line(0.0, 50.0, 0.0);
        assert_eq!(row.intercept(), 50.0);
        assert_eq!(row.believability(), 4.0); // 4 blobs - 3*0 error
        row.set_parallel_line(1.0, 100.0, 1.0);
        // y_origin = 100 / sqrt(2)
        assert!((row.intercept() - 100.0 / 2f32.sqrt()).abs() < 1e-4);
        assert_eq!(row.believability(), 1.0); // 4 - 3*1
    }

    // ---- the cleanup_rows_making chain -----------------------------------

    /// Build rows/blobs for a page straight from the binarized fixture,
    /// mirroring TextordPage: filter_blobs (grading + metrics) then make_rows.
    fn make_rows_for(
        path: &std::path::Path,
    ) -> (f32, Vec<ToRow>, crate::textord::tordmain::GradedBlobs) {
        use crate::ccmain::thresholder::threshold_to_pix;
        use crate::pix::raw::RawPix;
        use crate::textord::tordmain::{GradedBlobs, blobs_from_pix, filter_blobs};

        let img = image::open(path).unwrap();
        let raw = RawPix::from_dynamic(&img);
        let bin = threshold_to_pix(&raw);
        let mut g = GradedBlobs {
            blobs: blobs_from_pix(&bin),
            ..Default::default()
        };
        filter_blobs(&mut g, &crate::textord::TextordParams::default());
        let mut m = BlockMetrics {
            line_size: g.line_size,
            line_spacing: g.line_spacing,
            max_blob_size: g.max_blob_size,
            baseline_offset: 0.0,
            key_row: 0,
            params: Default::default(),
        };
        // The row passes only need the boxes (BLOBNBOX boxes); grading
        // already happened in filter_blobs.
        let boxes = |v: &[crate::textord::tordmain::Blob]| -> Vec<BlobBox> {
            v.iter().map(|b| b.bbox).collect()
        };
        let (mut b, mut l, mut n, mut s) = (
            boxes(&g.blobs),
            boxes(&g.large),
            boxes(&g.noise),
            boxes(&g.small),
        );
        let (gradient, rows) = make_rows(&mut b, &mut l, &mut n, &mut s, bin.height, &mut m);
        (gradient, rows, g)
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/images")
            .join(name)
    }

    #[test]
    fn cleanup_chain_keeps_the_single_line_of_phototest() {
        let p = fixture("phototest.png");
        if !p.exists() {
            eprintln!("skip: fixture missing");
            return;
        }
        let (gradient, rows, _g) = make_rows_for(&p);
        // A single text line must survive the whole cleanup chain as one row.
        assert_eq!(rows.len(), 1, "rows: {}", rows.len());
        assert_eq!(rows[0].blobs.len(), 38, "all blobs in the row");
        // phototest is unskewed, so the page gradient is ~0.
        assert!(gradient.abs() < 0.02, "gradient={gradient}");
    }

    #[test]
    fn cleanup_chain_separates_the_three_synthetic_lines() {
        let p = fixture("phototest-3lines.png");
        if !p.exists() {
            eprintln!("skip: fixture missing");
            return;
        }
        let (gradient, rows, _g) = make_rows_for(&p);
        assert_eq!(rows.len(), 3, "rows: {}", rows.len());
        assert!(gradient.abs() < 0.02, "gradient={gradient}");
        // Every blob lands in exactly one row (the passes partition them).
        let total: usize = rows.iter().map(|r| r.blobs.len()).sum();
        assert_eq!(total, 38 * 3, "all 114 blobs assigned, got {total}");
        // Rows are page-top-first; each line's rows must not interleave.
        for pair in rows.windows(2) {
            assert!(
                pair[0].blobs.iter().all(|b| b.y < 55)
                    || pair[0].intercept() >= pair[1].intercept(),
                "rows must be ordered top-first"
            );
        }
    }

    #[test]
    fn dropout_helpers_find_the_background_between_lines() {
        // Two solid bands of 20 scanlines each, 40 apart, 200 wide.
        let blob = |y_top: i32| BlobBox::new(0, y_top, 200, 20);
        let rows = vec![
            ToRow {
                blobs: vec![blob(10)],
                ..ToRow::default()
            },
            ToRow {
                blobs: vec![blob(70)],
                ..ToRow::default()
            },
        ];
        let (occ, deltas) = compute_line_occupation(&rows, 0.0, 0, 99, 100);
        assert_eq!(occ.len(), 100);
        // In y-up coords the first band spans 70..90, the second 10..30, so
        // the difference spikes on the band edges and the projection is 200
        // inside a band and 0 in the gap.
        assert_eq!(deltas[70], 200);
        assert_eq!(deltas[90], -200);
        assert_eq!(occ[85], 200, "inside the upper band");
        assert_eq!(occ[50], 0, "in the gap between the bands");
        assert_eq!(occ[20], 200, "inside the lower band");
    }

    #[test]
    fn dropout_row_deleted_when_its_distance_is_large() {
        // The row sits at intercept 0 while the dropout distance is 50 >
        // line_spacing/2, so it must be dropped and its blobs returned.
        let row = ToRow {
            blobs: vec![BlobBox::new(0, 0, 10, 10)],
            y_origin: 0.0,
            ..ToRow::default()
        };
        let rows = vec![row];
        assert!(find_best_dropout_row(&rows, 0, 50, 10.0, 0));
        assert!(!find_best_dropout_row(&rows, 0, 5, 10.0, 0));
    }

    #[test]
    fn row_boxes_match_the_oracle_golden() {
        // The decisive check for the M3 text path: the union box of each
        // row's blobs must equal the oracle's level-4 line box (TSV), so the
        // recognition crop needs no baseline/xheight refinement.
        use crate::ccmain::thresholder::threshold_to_pix;
        use crate::pix::raw::RawPix;
        use crate::textord::tordmain::{GradedBlobs, blobs_from_pix, filter_blobs};

        let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/golden/phototest-3lines-psm6.tsv");
        if !golden.exists() {
            eprintln!("skip: golden missing");
            return;
        }
        let expected: Vec<(i32, i32, i32, i32)> = std::fs::read_to_string(&golden)
            .unwrap()
            .lines()
            .filter(|l| l.starts_with("4\t"))
            .map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                (
                    f[6].parse().unwrap(),
                    f[7].parse().unwrap(),
                    f[8].parse().unwrap(),
                    f[9].parse().unwrap(),
                )
            })
            .collect();
        assert_eq!(expected.len(), 3);

        let img = image::open(fixture("phototest-3lines.png")).unwrap();
        let raw = RawPix::from_dynamic(&img);
        let bin = threshold_to_pix(&raw);
        let mut g = GradedBlobs {
            blobs: blobs_from_pix(&bin),
            ..Default::default()
        };
        filter_blobs(&mut g, &crate::textord::TextordParams::default());
        let mut m = BlockMetrics {
            line_size: g.line_size,
            line_spacing: g.line_spacing,
            max_blob_size: g.max_blob_size,
            baseline_offset: 0.0,
            key_row: 0,
            params: Default::default(),
        };
        let boxes = |v: &[crate::textord::tordmain::Blob]| -> Vec<BlobBox> {
            v.iter().map(|b| b.bbox).collect()
        };
        let (mut b, mut l, mut n, mut s) = (
            boxes(&g.blobs),
            boxes(&g.large),
            boxes(&g.noise),
            boxes(&g.small),
        );
        let (_grad, rows) = make_rows(&mut b, &mut l, &mut n, &mut s, bin.height, &mut m);

        let got: Vec<(i32, i32, i32, i32)> = rows
            .iter()
            .map(|r| {
                let bb = to_row_bounding_box(r);
                (bb.x, bb.y, bb.w, bb.h)
            })
            .collect();
        assert_eq!(
            got, expected,
            "row union boxes must equal the oracle line boxes"
        );
    }

    #[test]
    fn expand_rows_swallows_a_neighbour_inside_the_limits() {
        // Row A at y_up 100 with limits, row B 6 units above: expanding A's
        // top to 100 + line_size*(0.5+0.25) = 130 swallows B (min_y > y_max).
        let mut rows = vec![
            ToRow {
                blobs: vec![BlobBox::new(0, 0, 10, 10)],
                y_min: 95.0,
                y_max: 105.0,
                y_origin: 100.0,
                parallel_c: 100.0,
                ..ToRow::default()
            },
            ToRow {
                blobs: vec![BlobBox::new(0, 0, 10, 10)],
                y_min: 111.0,
                y_max: 121.0,
                y_origin: 116.0,
                parallel_c: 116.0,
                ..ToRow::default()
            },
        ];
        let mut m = BlockMetrics {
            line_size: 40.0,
            line_spacing: 80.0,
            max_blob_size: 52.0,
            baseline_offset: 0.0,
            key_row: 0,
            params: Default::default(),
        };
        let mut blobs: Vec<BlobBox> = Vec::new();
        expand_rows(&mut rows, &mut blobs, 0.0, &mut m, 200);
        assert_eq!(rows.len(), 1, "row B swallowed into A");
        assert_eq!(rows[0].blobs.len(), 2);
    }

    /// Leader runs of at least five blobs become one repeated set and are
    /// moved out of the row by `find_repeated_chars`; shorter runs stay.
    #[test]
    fn repeated_leaders_are_marked_and_extracted() {
        use crate::textord::colpartition::BlobTextFlowType;
        let mut row = ToRow::default();
        for i in 0..6 {
            let mut b = BlobBox::new(i * 10, 0, 5, 5);
            b.flow = BlobTextFlowType::Leader;
            row.blobs.push(b);
        }
        row.blobs.push(BlobBox::new(100, 0, 10, 10));
        mark_repeated_chars(&mut row);
        assert_eq!(row.num_repeated_sets, 1);
        assert!(row.blobs[..6].iter().all(|b| b.repeated_set == 1));
        assert_eq!(row.blobs[6].repeated_set, 0);
        find_repeated_chars(&mut row);
        assert_eq!(row.rep_words.len(), 1);
        assert_eq!(row.rep_words[0].len(), 6);
        assert_eq!(row.blobs.len(), 1);

        let mut short = ToRow::default();
        for i in 0..4 {
            let mut b = BlobBox::new(i * 10, 0, 5, 5);
            b.flow = BlobTextFlowType::Leader;
            short.blobs.push(b);
        }
        mark_repeated_chars(&mut short);
        assert_eq!(short.num_repeated_sets, 0);
    }

    /// `BLOBNBOX_IT::add_list_after` (elst.h:426) is called with an iterator
    /// that is never advanced: the first list fills an empty destination, then
    /// every later list is spliced after the same fixed node, so the additions
    /// come out in reverse order. `delete_non_dropout_rows` and the pass-1
    /// move-back rely on this exact order — it decides `DetLineFit`'s tie
    /// break on equal-x blobs.
    #[test]
    fn blob_iterator_moveback_splices_in_reverse_order() {
        let list =
            |xs: &[i32]| -> Vec<BlobBox> { xs.iter().map(|&x| BlobBox::new(x, 0, 1, 1)).collect() };
        let xs = |v: &[BlobBox]| -> Vec<i32> { v.iter().map(|b| b.x).collect() };

        // Empty destination: the first list stays in front, the rest reverse.
        let mut dest = Vec::new();
        add_lists_like_blob_iterator(&mut dest, vec![list(&[1, 2]), list(&[3]), list(&[4, 5])]);
        assert_eq!(xs(&dest), vec![1, 2, 4, 5, 3]);

        // Non-empty destination: the iterator sits on its first element, so
        // every added list is spliced right after it, reversing all of them.
        let mut dest = list(&[0]);
        add_lists_like_blob_iterator(&mut dest, vec![list(&[1, 2]), list(&[3]), list(&[4, 5])]);
        assert_eq!(xs(&dest), vec![0, 4, 5, 3, 1, 2]);
    }

    #[test]
    fn one_list_splices_right_after_the_first_element() {
        let list =
            |xs: &[i32]| -> Vec<BlobBox> { xs.iter().map(|&x| BlobBox::new(x, 0, 1, 1)).collect() };
        let xs = |v: &[BlobBox]| -> Vec<i32> { v.iter().map(|b| b.x).collect() };
        let mut dest = list(&[0, 9]);
        add_list_after_first(&mut dest, list(&[3, 4]));
        assert_eq!(xs(&dest), vec![0, 3, 4, 9]);
        let mut empty = Vec::new();
        add_list_after_first(&mut empty, list(&[7]));
        assert_eq!(xs(&empty), vec![7]);
        add_list_after_first(&mut empty, Vec::new());
        assert_eq!(xs(&empty), vec![7]);
    }
}
