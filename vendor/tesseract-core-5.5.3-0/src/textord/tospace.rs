//! Port of the geometry predicates of textord/tospace.cpp: how wide a gap must
//! be before the word maker believes it, and which blobs look like punctuation.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::coutln::{CBlob, find_cblob_hlimits, vertical_cblob_projection};
use crate::ccstruct::quspline::Qspline;
use crate::ccutil::statistics::Stats;
use crate::textord::baselinespline::blob_box;
use crate::textord::blobgrid::GridBox;
use crate::textord::gap_map::GapMap;
use crate::textord::makerow::{BlobBox, PitchType, ToRow};
use crate::textord::wordseg::MAXSPACING;
use crate::textord::workingpartset::ToBlock;

/// `tosp_narrow_fraction` (textord.cpp:93) — a blob narrower than this fraction
/// of the x-height looks like punctuation.
pub const TOSP_NARROW_FRACTION: f64 = 0.3;
/// `tosp_narrow_aspect_ratio` (textord.cpp:94).
pub const TOSP_NARROW_ASPECT_RATIO: f64 = 0.48;
/// `tosp_wide_fraction` (textord.cpp:96).
pub const TOSP_WIDE_FRACTION: f64 = 0.52;
/// `tosp_wide_aspect_ratio` (textord.cpp:97) — 0 disables the aspect test.
pub const TOSP_WIDE_ASPECT_RATIO: f64 = 0.0;
/// `tosp_ignore_big_gaps` (textord.cpp:108) — -1 keeps column gaps unless they
/// are part of a detected table.
pub const TOSP_IGNORE_BIG_GAPS: f64 = -1.0;
/// `tosp_ignore_very_big_gaps` (textord.cpp:109).
pub const TOSP_IGNORE_VERY_BIG_GAPS: f64 = 3.5;
/// `tosp_fuzzy_space_factor` (textord.cpp:98).
pub const TOSP_FUZZY_SPACE_FACTOR: f64 = 0.6;
/// `tosp_near_lh_edge` (textord.cpp:135) — 0, so a reduced box whose left edge
/// sits left of the above-x-height ink is kept as is.
pub const TOSP_NEAR_LH_EDGE: f64 = 0.0;
/// `tosp_only_use_prop_rows` (textord.cpp:49) — the block stats read only rows
/// whose pitch decision is proportional.
pub const TOSP_ONLY_USE_PROP_ROWS: bool = true;
/// `tosp_use_pre_chopping` (textord.cpp:55) — off, so the walks use the
/// reduced boxes rather than the pre-chopped pieces.
pub const TOSP_USE_PRE_CHOPPING: bool = false;
/// `tosp_block_use_cert_spaces` (textord.cpp:57) — the block's space estimate
/// counts only obvious spaces.
pub const TOSP_BLOCK_USE_CERT_SPACES: bool = true;
/// `tosp_narrow_blobs_not_cert` (textord.cpp:59) — a gap between narrow blobs
/// is not a certain space.
pub const TOSP_NARROW_BLOBS_NOT_CERT: bool = true;
/// `tosp_fuzzy_space_factor1` (textord.cpp:100).
pub const TOSP_FUZZY_SPACE_FACTOR1: f64 = 0.5;
/// `tosp_fuzzy_space_factor2` (textord.cpp:102).
pub const TOSP_FUZZY_SPACE_FACTOR2: f64 = 0.72;
/// `tosp_init_guess_kn_mult` (textord.cpp:123).
pub const TOSP_INIT_GUESS_KN_MULT: f64 = 2.2;
/// `tosp_init_guess_xht_mult` (textord.cpp:125).
pub const TOSP_INIT_GUESS_XHT_MULT: f64 = 0.28;

/// `Textord::narrow_blob` (tospace.cpp:1447): narrow in width, or in aspect.
pub fn narrow_blob(
    xheight: f32,
    width: i32,
    height: i32,
    params: &crate::textord::TextordParams,
) -> bool {
    (width as f64) <= params.narrow_fraction * f64::from(xheight)
        || (width as f64) / (height as f64) <= params.narrow_aspect_ratio
}

/// `Textord::wide_blob` (tospace.cpp:1455): with the default aspect ratio of 0
/// the aspect test is skipped, so width alone decides.
pub fn wide_blob(
    xheight: f32,
    width: i32,
    height: i32,
    params: &crate::textord::TextordParams,
) -> bool {
    if params.wide_fraction > 0.0 {
        if params.wide_aspect_ratio > 0.0 {
            (width as f64) >= params.wide_fraction * f64::from(xheight)
                && (width as f64) / (height as f64) > params.wide_aspect_ratio
        } else {
            (width as f64) >= params.wide_fraction * f64::from(xheight)
        }
    } else {
        !narrow_blob(xheight, width, height, params)
    }
}

/// `Textord::suspected_punct_blob` (tospace.cpp:1471): short, or hanging below
/// the baseline band, or sitting under the x-height band at the blob's centre.
///
/// The box is in the C++'s TBOX frame (y up), which is what `blob_box` returns.
pub fn suspected_punct_blob(row: &ToRow, left: i32, right: i32, bottom: i32, top: i32) -> bool {
    let blob_x_centre = (f64::from(right) + f64::from(left)) / 2.0;
    let baseline = row.baseline.y(blob_x_centre) as f32;
    let height = top - bottom;
    (height as f32) <= 0.66 * row.xheight
        || (top as f32) < baseline + row.xheight / 2.0
        || (bottom as f32) > baseline + row.xheight / 2.0
}

/// `Textord::ignore_big_gap` (tospace.cpp:1600): whether a gap this wide is
/// layout (a column or table gutter) rather than a word break.
///
/// `row_length` is the row's own span, which only the `tosp_ignore_big_gaps ==
/// 0` branch reads; the defaults take the -1 branch.
pub fn ignore_big_gap(
    xheight: f32,
    row_length: i32,
    gapmap: &GapMap,
    left: i32,
    right: i32,
    params: &crate::textord::TextordParams,
) -> bool {
    let gap = right - left + 1;
    let xht = f64::from(xheight);

    if params.ignore_big_gaps > 999.0 {
        return false; // Don't ignore.
    }
    if params.ignore_big_gaps > 0.0 {
        return gap as f64 > params.ignore_big_gaps * xht;
    }
    if gap as f64 > params.ignore_very_big_gaps * xht {
        return true;
    }
    if params.ignore_big_gaps == 0.0 {
        if (gap as f64 > 2.1 * xht) && (row_length as f64 > 20.0 * xht) {
            return true;
        }
        if (gap as f64 > 1.75 * xht)
            && ((row_length as f64 > 35.0 * xht) || gapmap.table_gap(left, right))
        {
            return true;
        }
    } else {
        // The only time gaps < 3.0 xht are ignored is inside a table.
        if (gap as f64 > params.gapmap_big_gaps * xht) && gapmap.table_gap(left, right) {
            return true;
        }
    }
    false
}

/// `TBOX()` (rect.h): the null box — `left >= right` is its `null_box()`.
fn null_box() -> GridBox {
    GridBox {
        left: i16::MAX as i32,
        bottom: -i16::MAX as i32,
        right: -i16::MAX as i32,
        top: i16::MAX as i32,
    }
}

/// `TBOX::operator+=` (rect.h): union, treating null boxes as identity.
fn tbox_union(a: GridBox, b: &GridBox) -> GridBox {
    let is_null = |t: &GridBox| t.left >= t.right || t.bottom >= t.top;
    if is_null(b) {
        return a;
    }
    if is_null(&a) {
        return *b;
    }
    GridBox {
        left: a.left.min(b.left),
        bottom: a.bottom.min(b.bottom),
        right: a.right.max(b.right),
        top: a.top.max(b.top),
    }
}

/// `Textord::reduced_box_for_blob` (tospace.cpp:1710): the blob's box tightened
/// to its ink inside the x-height band — the left limit from the region at or
/// above the baseline, the right limit from the region below baseline +
/// x-height, the box's own bottom and top kept.
///
/// The outline is the blob's `cblob` in the C++'s y-up frame, which the port
/// matches out of the caller's arena. Returns the box (the C++ null `TBOX()`
/// when the blob has no ink in the band) and the left limit of the ink above
/// baseline + 1.1 x-height, which caps heights that must not be reduced.
pub fn reduced_box_for_blob(
    outline: Option<&CBlob>,
    blob: &BlobBox,
    baseline: &Qspline,
    xheight: f32,
    page_height: i32,
) -> (GridBox, i32) {
    // A blob with no cblob has no ink in any band: the C++'s
    // find_cblob_hlimits leaves the seeds untouched, so the caller sees "no
    // area" and the sentinel left limit.
    let Some(outline) = outline else {
        return (null_box(), i16::MAX as i32);
    };
    let box_yup = blob_box(blob, page_height);
    let blob_x_centre = f64::from(box_yup.left + box_yup.right) / 2.0;
    let baseline = baseline.y(blob_x_centre) as f32;
    let top_y = i16::MAX as f32;
    let bottom_y = -i16::MAX as f32;

    // The left limit of the ink above baseline + 1.1 x-height: caps like T, Y,
    // V, W must not have their box reduced.
    let (above_left, above_right) = find_cblob_hlimits(outline, baseline + 1.1 * xheight, top_y);
    let left_above_xht = if above_left > above_right {
        i16::MAX as i32 // No area above the x-height.
    } else {
        above_left.floor() as i32
    };
    // The reduced left limit: the left extent of the region above the baseline.
    let (left_limit, junk) = find_cblob_hlimits(outline, baseline, top_y);
    if left_limit > junk {
        return (null_box(), left_above_xht); // No area within the x-height.
    }
    // The reduced right limit: the right extent of the region below baseline +
    // x-height.
    let (junk, right_limit) = find_cblob_hlimits(outline, bottom_y, baseline + xheight);
    if junk > right_limit {
        return (null_box(), left_above_xht);
    }

    (
        GridBox {
            left: left_limit.floor() as i32,
            bottom: box_yup.bottom,
            right: right_limit.ceil() as i32,
            top: box_yup.top,
        },
        left_above_xht,
    )
}

/// `Textord::reduced_box_next` (tospace.cpp:1639): the reduced box of the
/// current blob, then advance to the next real blob — the walker the stats
/// passes and `make_prop_words` use instead of `box_next` when
/// `tosp_stats_use_xht_gaps` is on (the default).
///
/// The reduced box is cached on the head blob (`red_box_set`), so a second walk
/// of the row reuses it. A reduced box only survives if it has width, its left
/// edge sits left of the above-x-height ink (`tosp_near_lh_edge` is 0, so that
/// is simply `left < left_above`), and it keeps more than 0.7 x-heights of
/// height; otherwise the full box is used.
pub fn reduced_box_next(
    outlines: &[CBlob],
    page_height: i32,
    blobs: &mut [BlobBox],
    cursor: &mut usize,
    baseline: &Qspline,
    xheight: f32,
    params: &crate::textord::TextordParams,
) -> GridBox {
    let head = *cursor;
    let mut full_box = blob_box(&blobs[head], page_height);
    if let Some(cached) = blobs[head].reduced_box {
        advance_to_next_real_blob(blobs, cursor);
        return cached;
    }
    let outline_of = |b: &BlobBox| -> Option<&CBlob> {
        if let Some(idx) = b.outline {
            return outlines.get(idx);
        }
        let want = blob_box(b, page_height);
        outlines.iter().find(|o| o.bounding_box() == want)
    };
    let (mut reduced_box, mut left_above_xht) = reduced_box_for_blob(
        outline_of(&blobs[head]),
        &blobs[head],
        baseline,
        xheight,
        page_height,
    );
    loop {
        *cursor = (*cursor + 1) % blobs.len();
        let b = &blobs[*cursor];
        if b.pre_chopped {
            // A pre-chopped piece widens the full box only.
            full_box = tbox_union(full_box, &blob_box(b, page_height));
        } else if b.joined_to_prev {
            let (reduced, left_above) =
                reduced_box_for_blob(outline_of(b), b, baseline, xheight, page_height);
            reduced_box = tbox_union(reduced_box, &reduced);
            left_above_xht = left_above_xht.min(left_above);
        }
        if !b.pre_chopped && !b.joined_to_prev {
            break;
        }
    }
    if reduced_box.width() > 0
        && (f64::from(reduced_box.left) + params.near_lh_edge * f64::from(reduced_box.width()))
            < f64::from(left_above_xht)
        && reduced_box.height() as f32 > 0.7 * xheight
    {
        // The reduced box stands.
    } else {
        reduced_box = full_box;
    }
    blobs[head].reduced_box = Some(reduced_box);
    reduced_box
}

/// The walker's advance, shared with the cached path: step until the next real
/// blob (not a pre-chopped piece, not joined into its predecessor).
fn advance_to_next_real_blob(blobs: &[BlobBox], cursor: &mut usize) {
    loop {
        *cursor = (*cursor + 1) % blobs.len();
        let b = &blobs[*cursor];
        if !b.pre_chopped && !b.joined_to_prev {
            break;
        }
    }
}

/// `tosp_only_use_prop_rows`'s test: is the row's pitch decision proportional?
fn is_prop_row(row: &ToRow) -> bool {
    row.pitch_decision == PitchType::DefProp || row.pitch_decision == PitchType::CorrProp
}

/// Walk a row's blobs once, yielding each real blob's reduced box in order.
/// With the defaults the walk is `reduced_box_next` (`tosp_stats_use_xht_gaps`);
/// the cursor wraps back to 0 when the row is done.
fn reduced_row_boxes(
    row: &mut ToRow,
    outlines: &[CBlob],
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> Vec<GridBox> {
    let mut boxes = Vec::new();
    if row.blobs.is_empty() {
        return boxes;
    }
    // Split the fields so the walker can take the blob list mutably while
    // reading the row's spline.
    let ToRow {
        blobs,
        baseline,
        xheight,
        ..
    } = row;
    let mut cursor = 0usize;
    loop {
        boxes.push(reduced_box_next(
            outlines,
            page_height,
            blobs,
            &mut cursor,
            baseline,
            *xheight,
            params,
        ));
        if cursor == 0 {
            break; // The walk came back round to the row's start.
        }
    }
    boxes
}

/// The gap-walk boxes for one row, selected by `tosp_use_pre_chopping` /
/// `tosp_stats_use_xht_gaps` (tospace.cpp:132-138): pre-chopped boxes, the
/// x-height reduced boxes (the default), or the plain blob boxes.
fn row_boxes(
    row: &mut ToRow,
    outlines: &[CBlob],
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> Vec<GridBox> {
    if params.stats_use_xht_gaps && !params.use_pre_chopping {
        return reduced_row_boxes(row, outlines, page_height, params);
    }
    let mut out = Vec::new();
    if row.blobs.is_empty() {
        return out;
    }
    let mut cursor = 0usize;
    loop {
        let b = if params.use_pre_chopping {
            crate::textord::baselinespline::box_next_pre_chopped(
                &row.blobs,
                &mut cursor,
                page_height,
            )
        } else {
            crate::textord::baselinespline::box_next(&row.blobs, &mut cursor, page_height)
        };
        out.push(b);
        if cursor == 0 {
            break;
        }
    }
    out
}

/// `Textord::block_spacing_stats` (tospace.cpp:106): the block's estimates of
/// its space and non-space gap widths, pooled from its proportional rows.
///
/// The first pass adds every gap that is not layout (`ignore_big_gap`) and
/// takes the median as the non-space width — it relies on there being more
/// gaps within words than between them. The second pass adds the gaps wider
/// than `2.2 ×` that (or `0.28 ×` the row's x-height) which look like certain
/// spaces, and the median of those is the space width, floored at three times
/// the non-space. Returns whether the centre-to-centre spread marks the block
/// as old-style proportional text (a debug signal only), the space width (-1
/// when there is no estimate), and the non-space width.
pub fn block_spacing_stats(
    block: &mut ToBlock,
    outlines: &[CBlob],
    page_height: i32,
    gapmap: &GapMap,
    params: &crate::textord::TextordParams,
) -> (bool, i32, i32) {
    let mut centre_to_centre_stats = Stats::new(0, MAXSPACING - 1);
    // DEBUG USE ONLY
    let mut all_gap_stats = Stats::new(0, MAXSPACING - 1);
    let mut space_gap_stats = Stats::new(0, MAXSPACING - 1);
    let mut minwidth = MAXSPACING; // The narrowest blob.

    for row in block.rows.iter_mut() {
        if row.blobs.is_empty() || (params.only_use_prop_rows && !is_prop_row(row)) {
            continue;
        }
        // `data_relative(-1)`: the last blob's right edge.
        let end_of_row = blob_box(row.blobs.last().unwrap(), page_height).right;
        let boxes = row_boxes(row, outlines, page_height, params);
        let row_length = end_of_row - boxes[0].left;
        for (i, blob_box_cur) in boxes.iter().enumerate() {
            if blob_box_cur.width() < minwidth {
                minwidth = blob_box_cur.width();
            }
            if i == 0 {
                continue;
            }
            let prev = &boxes[i - 1];
            let left = prev.right;
            let right = blob_box_cur.left;
            let gap_width = right - left;
            if !ignore_big_gap(row.xheight, row_length, gapmap, left, right, params) {
                all_gap_stats.add(gap_width, 1);
                // DEBUG: the distance between the two blobs' centres.
                let centre_to_centre = (right + blob_box_cur.right - (prev.left + left)) / 2;
                centre_to_centre_stats.add(centre_to_centre, 1);
                // DEBUG
            }
        }
    }

    if all_gap_stats.get_total() <= 1 {
        // Inadequate samples.
        return (true, -1, minwidth);
    }
    let iqr_centre_to_centre = centre_to_centre_stats.ile(0.75) - centre_to_centre_stats.ile(0.25);
    let iqr_all_gap_stats = all_gap_stats.ile(0.75) - all_gap_stats.ile(0.25);
    let old_text_ord_proportional = iqr_centre_to_centre * 2.0 > iqr_all_gap_stats;
    // DEBUG ONLY
    let block_non_space_gap_width = all_gap_stats.median().floor() as i32;
    // The median gap.

    for row in block.rows.iter_mut() {
        if row.blobs.is_empty() || (params.only_use_prop_rows && !is_prop_row(row)) {
            continue;
        }
        let xheight = row.xheight;
        let end_of_row = blob_box(row.blobs.last().unwrap(), page_height).right;
        let boxes = row_boxes(row, outlines, page_height, params);
        // The C++ subtracts the other way round here, which makes this
        // negative; nothing on the default parameter path reads it.
        let row_length = boxes[0].left - end_of_row;
        let real_space_threshold = (params.init_guess_kn_mult
            * f64::from(block_non_space_gap_width))
        .max(params.init_guess_xht_mult * f64::from(xheight));
        for pair in boxes.windows(2) {
            let (prev, blob_box_cur) = (&pair[0], &pair[1]);
            let left = prev.right;
            let right = blob_box_cur.left;
            let gap_width = right - left;
            if f64::from(gap_width) > real_space_threshold
                && !ignore_big_gap(xheight, row_length, gapmap, left, right, params)
            {
                // With tosp_block_use_cert_spaces the space estimate is
                // restricted to obvious spaces — clearly wider than half the
                // x-height, or flanked by blobs that are not suspect 1s or
                // wayward punctuation.
                let cert = !params.block_use_cert_spaces
                    || f64::from(gap_width) > params.fuzzy_space_factor2 * f64::from(xheight)
                    || (f64::from(gap_width) > params.fuzzy_space_factor1 * f64::from(xheight)
                        && (!params.narrow_blobs_not_cert
                            || (!narrow_blob(xheight, prev.width(), prev.height(), params)
                                && !narrow_blob(
                                    xheight,
                                    blob_box_cur.width(),
                                    blob_box_cur.height(),
                                    params,
                                ))))
                    || (wide_blob(xheight, prev.width(), prev.height(), params)
                        && wide_blob(xheight, blob_box_cur.width(), blob_box_cur.height(), params));
                if cert {
                    space_gap_stats.add(gap_width, 1);
                }
            }
        }
    }

    let block_space_gap_width = if space_gap_stats.get_total() <= 2 {
        -1 // No est. space width.
    } else {
        (space_gap_stats.median().floor() as i32).max(3 * block_non_space_gap_width)
    };
    (
        old_text_ord_proportional,
        block_space_gap_width,
        block_non_space_gap_width,
    )
}

/// `tosp_enough_space_samples_for_median` (textord.cpp:78).
pub const TOSP_ENOUGH_SPACE_SAMPLES_FOR_MEDIAN: i32 = 3;
/// `tosp_redo_kern_limit` (textord.cpp:80).
pub const TOSP_REDO_KERN_LIMIT: i32 = 10;
/// `tosp_few_samples` (textord.cpp:82).
pub const TOSP_FEW_SAMPLES: i32 = 40;
/// `tosp_short_row` (textord.cpp:84).
pub const TOSP_SHORT_ROW: i32 = 20;
/// `tosp_old_sp_kn_th_factor` (textord.cpp:87).
pub const TOSP_OLD_SP_KN_TH_FACTOR: f64 = 2.0;
/// `tosp_min_sane_kn_sp` (textord.cpp:121).
pub const TOSP_MIN_SANE_KN_SP: f64 = 1.5;
/// `tosp_silly_kn_sp_gap` (textord.cpp:137).
pub const TOSP_SILLY_KN_SP_GAP: f64 = 0.2;
/// `tosp_max_sane_kn_thresh` (textord.cpp:127).
pub const TOSP_MAX_SANE_KN_THRESH: f64 = 5.0;
/// `tosp_table_kn_sp_ratio` (textord.cpp:113).
pub const TOSP_TABLE_KN_SP_RATIO: f64 = 2.25;
/// `tosp_table_xht_sp_ratio` (textord.cpp:115).
pub const TOSP_TABLE_XHT_SP_RATIO: f64 = 0.33;
/// `tosp_table_fuzzy_kn_sp_ratio` (textord.cpp:117).
pub const TOSP_TABLE_FUZZY_KN_SP_RATIO: f64 = 3.0;
/// `tosp_fuzzy_limit_all` (textord.cpp:65).
pub const TOSP_FUZZY_LIMIT_ALL: bool = true;
/// `tosp_fuzzy_sp_fraction` (textord.cpp:120).
pub const TOSP_FUZZY_SP_FRACTION: f64 = 0.5;
/// `tosp_fuzzy_kn_fraction` (textord.cpp:119).
pub const TOSP_FUZZY_KN_FRACTION: f64 = 0.5;
/// `tosp_enough_small_gaps` (textord.cpp:111).
pub const TOSP_ENOUGH_SMALL_GAPS: f64 = 0.65;
/// `tosp_row_use_cert_spaces` (textord.cpp:58).
pub const TOSP_ROW_USE_CERT_SPACES: bool = true;
/// `tosp_row_use_cert_spaces1` (textord.cpp:60).
pub const TOSP_ROW_USE_CERT_SPACES1: bool = true;
/// `tosp_recovery_isolated_row_stats` (textord.cpp:61).
pub const TOSP_RECOVERY_ISOLATED_ROW_STATS: bool = true;

/// `PROJECTION_MARGIN` (blobbox.cpp:38) — arbitrary, the profile's padding.
pub const PROJECTION_MARGIN: i32 = 10;

/// `TO_ROW::compute_vertical_projection` (blobbox.cpp:797): the row's ink
/// profile along x, summed from the blobs' outlines over the row's box padded
/// by the margin. Pre-chopped pieces have no `cblob`, so the C++ skips them
/// here too.
pub fn compute_vertical_projection(row: &mut ToRow, outlines: &[CBlob], page_height: i32) {
    if row.blobs.is_empty() {
        return;
    }
    let mut row_box = blob_box(&row.blobs[0], page_height);
    for b in &row.blobs {
        row_box = tbox_union(row_box, &blob_box(b, page_height));
    }
    row.projection_left = row_box.left - PROJECTION_MARGIN;
    row.projection_right = row_box.right + PROJECTION_MARGIN;
    row.projection = Stats::new(row.projection_left, row.projection_right - 1);
    for b in &row.blobs {
        if b.pre_chopped {
            continue;
        }
        let want = blob_box(b, page_height);
        if let Some(o) = outlines.iter().find(|o| o.bounding_box() == want) {
            vertical_cblob_projection(o, &mut row.projection);
        }
    }
}

/// `Textord::to_spacing` (tospace.cpp:45): measure each block's spacing, then
/// settle the word-break limits of its proportional rows against it.
///
/// The fixed-pitch rows are left for `compute_fixed_pitch`, which set their
/// limits already. `tosp_old_to_method` and `tosp_old_to_constrain_sp_kn` are
/// both off, so the block-level space/non-space sanity constraint the C++
/// applies between the two passes never runs.
pub fn to_spacing(
    blocks: &mut [ToBlock],
    outlines: &[CBlob],
    page_height: i32,
    params: &crate::textord::TextordParams,
) {
    for block in blocks.iter_mut() {
        let gapmap = GapMap::new(&block.rows, page_height, params);
        let (_old_text_ord_proportional, block_space_gap_width, block_non_space_gap_width) =
            block_spacing_stats(block, outlines, page_height, &gapmap, params);
        for row in block.rows.iter_mut() {
            if is_prop_row(row) {
                row_spacing_stats(
                    row,
                    outlines,
                    page_height,
                    &gapmap,
                    block_space_gap_width,
                    block_non_space_gap_width,
                    params,
                );
            }
        }
    }
}

/// `tosp_large_kerning` (textord.cpp:131) — above this fraction of the
/// x-height a kern is "large", so the within-x-height gap is not trusted.
pub const TOSP_LARGE_KERNING: f64 = 0.19;
/// `tosp_dont_fool_with_small_kerns` (textord.cpp:133) — -1 disables the small
/// kern guard.
pub const TOSP_DONT_FOOL_WITH_SMALL_KERNS: f64 = -1.0;
/// `tosp_only_use_xht_gaps` (textord.cpp:70) — off, so the real gap decides.
pub const TOSP_ONLY_USE_XHT_GAPS: bool = false;
/// `tosp_force_wordbreak_on_punct` (textord.cpp:51) — off.
pub const TOSP_FORCE_WORDBREAK_ON_PUNCT: bool = false;
/// `tosp_pass_wide_fuzz_sp_to_context` (textord.cpp:139).
pub const TOSP_PASS_WIDE_FUZZ_SP_TO_CONTEXT: f64 = 0.75;
/// `tosp_flip_caution` (textord.cpp:129) — 0, so the kern-to-space flip never
/// holds back.
pub const TOSP_FLIP_CAUTION: f64 = 0.0;
/// `tosp_rule_9_test_punct` (textord.cpp:72) — off, so rule 9 skips the
/// punctuation test.
pub const TOSP_RULE_9_TEST_PUNCT: bool = false;
/// `tosp_all_flips_fuzzy` (textord.cpp:10 of textord.h defaults) — off, so a
/// flip inside the fuzzy band kills the break outright instead.
pub const TOSP_ALL_FLIPS_FUZZY: bool = false;
/// `tosp_flip_fuzz_sp_to_kn` (textord.cpp:75) — flips of a dubious space land
/// as fuzzy non-space.
pub const TOSP_FLIP_FUZZ_SP_TO_KN: bool = true;
/// `tosp_flip_fuzz_kn_to_sp` (textord.cpp:74) — flips of a dubious kern land
/// as fuzzy space.
pub const TOSP_FLIP_FUZZ_KN_TO_SP: bool = true;
/// `tosp_gap_factor` (textord.cpp:104).
pub const TOSP_GAP_FACTOR: f64 = 0.83;
/// `tosp_kern_gap_factor1` (textord.cpp:105).
pub const TOSP_KERN_GAP_FACTOR1: f64 = 2.0;
/// `tosp_kern_gap_factor2` (textord.cpp:106).
pub const TOSP_KERN_GAP_FACTOR2: f64 = 1.3;
/// `tosp_kern_gap_factor3` (textord.cpp:107).
pub const TOSP_KERN_GAP_FACTOR3: f64 = 2.5;

/// The outcome of `Textord::make_a_word_break` (tospace.cpp:1182): whether to
/// break the row into words at the current gap, and the metadata the new word
/// carries if so. `break_at_next_gap` and `prev_gap_was_a_space` feed the next
/// call, as the C++'s reference parameters do.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WordBreakDecision {
    pub space: bool,
    pub blanks: u8,
    pub fuzzy_sp: bool,
    pub fuzzy_non: bool,
    pub break_at_next_gap: bool,
    pub prev_gap_was_a_space: bool,
}

/// `Textord::make_a_word_break` (tospace.cpp:1182-1445): the gap heuristics
/// that decide a word break, including the flips between dubious spaces and
/// kerns.
///
/// `prev_box`/`next_box` are the flanking blobs' boxes in the C++'s y-up frame
/// (a null box — width 0 — marks the row's ends); `current_gap` is the real
/// gap and `within_xht_current_gap` the within-x-height one from the reduced
/// boxes. With the defaults the real gap decides (`tosp_only_use_xht_gaps` is
/// off), rules 20-22 still compare the two, and the punctuation wordbreak is
/// off.
#[allow(clippy::too_many_arguments)]
pub fn make_a_word_break(
    row: &ToRow,
    prev_box: GridBox,
    prev_gap: i32,
    current_gap: i32,
    within_xht_current_gap: i32,
    next_box: GridBox,
    next_gap: i32,
    prev_gap_was_a_space: bool,
    break_at_next_gap: bool,
    params: &crate::textord::TextordParams,
) -> WordBreakDecision {
    let mut d = WordBreakDecision {
        space: false,
        blanks: 0,
        fuzzy_sp: false,
        fuzzy_non: false,
        break_at_next_gap,
        prev_gap_was_a_space,
    };
    if break_at_next_gap {
        d.break_at_next_gap = false;
        d.space = true;
        return d;
    }
    let mut within_xht_current_gap = within_xht_current_gap;
    // Inhibit the reduced gap when the kerning is large (reducing "f"s can
    // make erroneous blanks) or the real gap is small; the small-kern guard is
    // disabled by its -1 default.
    if (row.kern_size as f64) > params.large_kerning * f64::from(row.xheight)
        || (params.dont_fool_with_small_kerns >= 0.0
            && (current_gap as f64) < params.dont_fool_with_small_kerns * f64::from(row.kern_size))
    {
        within_xht_current_gap = current_gap;
    }
    let real_current_gap = current_gap;
    let current_gap = if params.use_xht_gaps && params.only_use_xht_gaps {
        within_xht_current_gap
    } else {
        current_gap
    };

    if params.old_to_method {
        // Boring old method.
        d.space = current_gap > row.max_nonspace;
        if d.space && current_gap < i16::MAX as i32 {
            if current_gap < row.min_space {
                if current_gap > row.space_threshold {
                    d.blanks = 1;
                    d.fuzzy_sp = true;
                    d.fuzzy_non = false;
                } else {
                    d.blanks = 0;
                    d.fuzzy_sp = false;
                    d.fuzzy_non = true;
                }
            } else {
                d.blanks = if row.space_size == 0.0 {
                    1
                } else {
                    (current_gap as f32 / row.space_size) as u8
                };
                if d.blanks < 1 {
                    d.blanks = 1;
                }
                d.fuzzy_sp = false;
                d.fuzzy_non = false;
            }
        }
        return d;
    }

    // The new heuristic method. A null box marks the beginning of the row.
    if prev_box.width() <= 0 {
        d.prev_gap_was_a_space = true;
    }
    // Default as old TO.
    d.space = current_gap > row.space_threshold;
    let mut num_blanks = current_gap;
    if row.space_size > 1.0 {
        num_blanks = (current_gap as f32 / row.space_size).round() as i32;
    }
    d.blanks = num_blanks.clamp(1, u8::MAX as i32) as u8;

    let prev_w = prev_box.width();
    let next_w = next_box.width();
    let xht = f64::from(row.xheight);

    // The within-x-height measure flipping one of the three thresholds acts
    // despite any other heuristic.
    if params.use_xht_gaps
        && real_current_gap <= row.max_nonspace
        && within_xht_current_gap > row.max_nonspace
    {
        d.space = true;
        d.fuzzy_non = true; // Rule 20.
    } else if params.use_xht_gaps
        && real_current_gap <= row.space_threshold
        && within_xht_current_gap > row.space_threshold
    {
        d.space = true;
        if params.flip_fuzz_kn_to_sp {
            d.fuzzy_sp = true; // Rule 21.
        } else {
            d.fuzzy_non = true;
        }
    } else if params.use_xht_gaps
        && real_current_gap < row.min_space
        && within_xht_current_gap >= row.min_space
    {
        d.space = true; // Rule 22.
    } else if params.force_wordbreak_on_punct
        && !suspected_punct_blob(
            row,
            prev_box.left,
            prev_box.right,
            prev_box.bottom,
            prev_box.top,
        )
        && suspected_punct_blob(
            row,
            next_box.left,
            next_box.right,
            next_box.bottom,
            next_box.top,
        )
    {
        d.break_at_next_gap = true;
    }
    // Heuristics to turn dubious spaces into kerns: the gap sits in the fuzzy
    // band between the threshold and min_space.
    else if current_gap < row.min_space && current_gap > row.space_threshold {
        let fuzzy_sp_to_kn_limit = row.kern_size
            + (params.pass_wide_fuzz_sp_to_context as f32) * (row.space_size - row.kern_size);
        let flip = |d: &mut WordBreakDecision| {
            if params.all_flips_fuzzy || (current_gap as f32) > fuzzy_sp_to_kn_limit {
                if params.flip_fuzz_sp_to_kn {
                    d.fuzzy_non = true;
                } else {
                    d.fuzzy_sp = true;
                }
            } else {
                d.space = false;
            }
        };
        if prev_w > 0
            && narrow_blob(row.xheight, prev_w, prev_box.height(), params)
            && d.prev_gap_was_a_space
            && (current_gap as f64) <= params.gap_factor * f64::from(prev_gap)
        {
            flip(&mut d); // Rule 1.
        } else if prev_w > 0
            && narrow_blob(row.xheight, prev_w, prev_box.height(), params)
            && !d.prev_gap_was_a_space
            && (current_gap as f64) * params.gap_factor <= f64::from(prev_gap)
        {
            flip(&mut d); // Rule 2.
        } else if next_w > 0
            && narrow_blob(row.xheight, next_w, next_box.height(), params)
            && next_gap > row.space_threshold
            && (current_gap as f64) <= params.gap_factor * f64::from(next_gap)
        {
            flip(&mut d); // Rule 3.
        } else if next_w > 0
            && narrow_blob(row.xheight, next_w, next_box.height(), params)
            && next_gap <= row.space_threshold
            && (current_gap as f64) * params.gap_factor <= f64::from(next_gap)
        {
            flip(&mut d); // Rule 4.
        } else if (next_w > 0 && narrow_blob(row.xheight, next_w, next_box.height(), params))
            || (prev_w > 0 && narrow_blob(row.xheight, prev_w, prev_box.height(), params))
        {
            d.fuzzy_sp = true; // Rule 6.
        }
    }
    // Heuristics to turn dubious kerns into spaces: the gap sits between
    // max_nonspace and the threshold.
    else if current_gap > row.max_nonspace && current_gap <= row.space_threshold {
        if prev_w > 0
            && next_w > 0
            && (current_gap as f64) >= params.kern_gap_factor1 * f64::from(prev_gap.max(next_gap))
            && wide_blob(row.xheight, prev_w, prev_box.height(), params)
            && wide_blob(row.xheight, next_w, next_box.height(), params)
        {
            d.space = true; // Rule 7.
            // `tosp_flip_caution`: a positive value holds the flip back when
            // the kern estimate is small against the space estimate.
            if params.flip_fuzz_kn_to_sp
                && (params.flip_caution <= 0.0
                    || params.flip_caution * f64::from(row.kern_size) > f64::from(row.space_size))
            {
                d.fuzzy_sp = true;
            } else {
                d.fuzzy_non = true;
            }
        } else if prev_w > 0
            && next_w > 0
            && current_gap > 5 // Rule 9 handles the small-gap case.
            && (current_gap as f64) >= params.kern_gap_factor2 * f64::from(prev_gap.max(next_gap))
            && !(narrow_blob(row.xheight, prev_w, prev_box.height(), params)
                || suspected_punct_blob(
                    row,
                    prev_box.left,
                    prev_box.right,
                    prev_box.bottom,
                    prev_box.top,
                    ))
            && !(narrow_blob(row.xheight, next_w, next_box.height(), params)
                || suspected_punct_blob(
                    row,
                    next_box.left,
                    next_box.right,
                    next_box.bottom,
                    next_box.top,
                    ))
        {
            d.space = true; // Rule 8.
            d.fuzzy_non = true;
        } else if params.kern_gap_factor3 > 0.0
            && prev_w > 0
            && next_w > 0
            && (current_gap as f64) >= params.kern_gap_factor3 * f64::from(prev_gap.max(next_gap))
            && !params.rule_9_test_punct
        {
            d.space = true; // Rule 9.
            d.fuzzy_non = true;
        }
    }
    let _ = xht;
    d.prev_gap_was_a_space = d.space && !d.fuzzy_non;
    d
}

/// One word `make_prop_words` cut out of a row: its x extent on the row and
/// the spacing metadata the C++ carries on the `WERD` (blanks in front of it,
/// whether that gap was a fuzzy space or a fuzzy non-space, and the
/// beginning/end-of-line flags).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PropWord {
    pub left: i32,
    pub right: i32,
    pub blanks: u8,
    pub fuzzy_sp: bool,
    pub fuzzy_non: bool,
    pub bol: bool,
    pub eol: bool,
}

/// The per-real-blob boxes the word walk needs: each blob's `box_next` full
/// box (pre-chopped pieces merged in), its word extent (the full box plus the
/// boxes of blobs joined onto it — their outlines join the word in the C++),
/// and its `reduced_box_next` within-x-height box.
struct RealBlobBoxes {
    full: Vec<GridBox>,
    extent: Vec<GridBox>,
    reduced: Vec<GridBox>,
}

fn real_blob_boxes(
    row: &mut ToRow,
    outlines: &[CBlob],
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> RealBlobBoxes {
    let mut full = Vec::new();
    let mut extent = Vec::new();
    let mut reduced = Vec::new();
    // The C++'s box_next skips blobs marked joined-to-prev, and its callers
    // stop on the cycled flag — the walk visits each *real* blob once, which
    // is fewer than the list length when pieces were joined. Iterating the
    // real indices explicitly is that same walk without the wrap.
    let n = row.blobs.len();
    let real: Vec<usize> = (0..n)
        .filter(|&i| i == 0 || !row.blobs[i].joined_to_prev)
        .collect();
    for &i in &real {
        // `peek_at_next_gap` walks the full boxes with box_next and the
        // within-x-height boxes with reduced_box_next, on separate iterators;
        // both start at the head and land on the next real blob.
        let this = blob_box(&row.blobs[i], page_height);
        full.push(this);
        let mut reduced_cursor = i;
        reduced.push(reduced_box_next(
            outlines,
            page_height,
            &mut row.blobs,
            &mut reduced_cursor,
            &row.baseline,
            row.xheight,
            params,
        ));
        // The word extent takes the joined blobs too: their outlines join the
        // head's word, so the box grows over them.
        let mut ext = this;
        let mut scan = i + 1;
        while scan < n && row.blobs[scan].joined_to_prev {
            ext = tbox_union(ext, &blob_box(&row.blobs[scan], page_height));
            scan += 1;
        }
        extent.push(ext);
    }
    RealBlobBoxes {
        full,
        extent,
        reduced,
    }
}

/// `Textord::make_prop_words` (tospace.cpp:841): cut a proportional row into
/// words.
///
/// The walk keeps a sliding triple of gaps — the gap before the previous blob,
/// the gap being tested, and the one after — each in two flavours: the real
/// gap between full boxes (`box_next`) and the within-x-height gap between
/// reduced boxes (`reduced_box_next`). At every real blob
/// `make_a_word_break` decides; a break closes the word collected so far with
/// the spacing metadata the *previous* break computed, and that decision's own
/// metadata waits for the next word. The iterator wrapping to the row's start
/// closes the last word (the C++ evaluates the heuristics once more against
/// the wrapped blob first, but only the end-of-line flag differs and no
/// metadata outlives the row).
///
/// Repeated-character runs extracted by `find_repeated_chars` are reinserted
/// at their x positions; a row holding only leaders takes the
/// `make_rep_words` shape (one word per run). The port returns word ranges
/// rather than building `WERD`/`ROW` objects — the caller's crops need the x
/// extents and the flags.
pub fn make_prop_words(
    row: &mut ToRow,
    outlines: &[CBlob],
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> Vec<PropWord> {
    if row.blobs.is_empty() {
        let mut words: Vec<PropWord> = row
            .rep_words
            .iter()
            .filter_map(|g| {
                let left = g.iter().map(|b| b.x).min()?;
                let right = g.iter().map(|b| b.x + b.w).max()?;
                Some((left, right))
            })
            .map(|(left, right)| PropWord {
                left,
                right,
                blanks: 1,
                fuzzy_sp: false,
                fuzzy_non: false,
                bol: false,
                eol: false,
            })
            .collect();
        words.sort_by_key(|w| w.left);
        let len = words.len();
        for (i, w) in words.iter_mut().enumerate() {
            w.bol = i == 0;
            w.eol = i + 1 == len;
        }
        return words;
    }
    let boxes = real_blob_boxes(row, outlines, page_height, params);
    let n = boxes.full.len();
    // Between consecutive real blobs: the real gap and the within-x-height gap.
    let gap = |i: usize| -> i32 { boxes.full[i + 1].left - boxes.full[i].right };
    let within_xht_gap = |i: usize| -> i32 { boxes.reduced[i + 1].left - boxes.reduced[i].right };

    let mut words = Vec::new();
    let mut word_start = 0usize;
    // The C++ initialises these to their INT16_MAX / null-box marks and the
    // first break reads them (no gap before the row's first blob).
    let mut prev_gap = i16::MAX as i32;
    let mut prev_blanks = 0u8;
    let mut prev_fuzzy_sp = false;
    let mut prev_fuzzy_non = false;
    let mut prev_gap_was_a_space = false;
    let mut break_at_next_gap = false;

    for k in 1..=n {
        let is_end = k == n;
        let decision = if is_end {
            // The wrapped-iterator break; no metadata outlives the row.
            WordBreakDecision {
                space: true,
                ..Default::default()
            }
        } else {
            let d = make_a_word_break(
                row,
                boxes.full[k - 1],
                prev_gap,
                gap(k - 1),
                within_xht_gap(k - 1),
                boxes.full[k],
                if k + 1 < n { gap(k) } else { i16::MAX as i32 },
                prev_gap_was_a_space,
                break_at_next_gap,
                params,
            );
            prev_gap = gap(k - 1);
            d
        };
        if is_end || decision.space {
            words.push(PropWord {
                left: boxes.extent[word_start].left,
                right: boxes.extent[k - 1].right,
                blanks: prev_blanks,
                fuzzy_sp: prev_fuzzy_sp,
                fuzzy_non: prev_fuzzy_non,
                bol: word_start == 0,
                eol: is_end,
            });
            prev_blanks = decision.blanks;
            prev_fuzzy_sp = decision.fuzzy_sp;
            prev_fuzzy_non = decision.fuzzy_non;
            prev_gap_was_a_space = decision.prev_gap_was_a_space;
            break_at_next_gap = decision.break_at_next_gap;
            word_start = k;
        }
    }
    // `rep_words` were removed from the row by `find_repeated_chars`; put
    // each leader run back as its own word at its x position. A normal word
    // that straddles a run is split around it.
    let mut reps: Vec<(i32, i32, f32)> = row
        .rep_words
        .iter()
        .filter_map(|g| {
            let left = g.iter().map(|b| b.x).min()?;
            let right = g.iter().map(|b| b.x + b.w).max()?;
            // `find_mean_blob_spacing`: the mean left-edge step of the run.
            let spacing = if g.len() > 1 {
                (right - left) as f32 / (g.len() - 1) as f32
            } else {
                row.xheight
            };
            Some((left, right, spacing))
        })
        .collect();
    reps.sort_by_key(|r| r.0);
    for (rl, rr, repetition_spacing) in reps {
        // `tosp_rep_space`: only a gap wider than the multiplier makes blanks.
        let next_gap = row
            .blobs
            .iter()
            .filter(|b| b.x >= rr)
            .map(|b| b.x - rr)
            .min()
            .unwrap_or(0);
        let rep_blanks = if row.space_size > 0.0
            && (next_gap as f32) > (params.rep_space as f32) * repetition_spacing
        {
            ((next_gap as f32) / row.space_size).floor().max(1.0) as u8
        } else {
            0
        };
        if let Some(idx) = words.iter().position(|w| w.left < rl && w.right > rr) {
            let w = words.remove(idx);
            if rl > w.left {
                words.push(PropWord {
                    left: w.left,
                    right: rl,
                    blanks: w.blanks,
                    fuzzy_sp: w.fuzzy_sp,
                    fuzzy_non: w.fuzzy_non,
                    bol: w.bol,
                    eol: false,
                });
            }
            words.push(PropWord {
                left: rl,
                right: rr,
                blanks: 1,
                fuzzy_sp: false,
                fuzzy_non: false,
                bol: false,
                eol: false,
            });
            if rr < w.right {
                words.push(PropWord {
                    left: rr,
                    right: w.right,
                    blanks: rep_blanks,
                    fuzzy_sp: false,
                    fuzzy_non: false,
                    bol: false,
                    eol: w.eol,
                });
            }
        } else if !words.iter().any(|w| w.left == rl && w.right == rr) {
            words.push(PropWord {
                left: rl,
                right: rr,
                blanks: rep_blanks,
                fuzzy_sp: false,
                fuzzy_non: false,
                bol: false,
                eol: false,
            });
        }
    }
    words.sort_by_key(|w| w.left);
    let len = words.len();
    for (i, w) in words.iter_mut().enumerate() {
        w.bol = i == 0;
        w.eol = i + 1 == len;
    }
    words
}

/// `Textord::make_blob_words` (tospace.cpp:1113): the chopper test's word
/// list — one word per non-joined blob (joined pieces ride with it).
pub fn make_blob_words(row: &ToRow) -> Vec<PropWord> {
    let mut words = Vec::new();
    let n = row.blobs.len();
    let mut i = 0usize;
    while i < n {
        if row.blobs[i].joined_to_prev {
            i += 1;
            continue;
        }
        let mut left = row.blobs[i].x;
        let mut right = row.blobs[i].x + row.blobs[i].w;
        let mut j = i + 1;
        while j < n && row.blobs[j].joined_to_prev {
            left = left.min(row.blobs[j].x);
            right = right.max(row.blobs[j].x + row.blobs[j].w);
            j += 1;
        }
        words.push(PropWord {
            left,
            right,
            blanks: 1,
            fuzzy_sp: false,
            fuzzy_non: false,
            bol: i == 0,
            eol: j >= n,
        });
        i = j;
    }
    words
}

/// `fixed_pitch_words` (fpchop.cpp:65): cut a fixed-pitch row at its
/// `char_cells`. A run of occupied cells is one word; each empty cell before
/// it adds a blank. Blob boxes supply the word extent (the port does not
/// split a blob across a cell boundary).
pub fn fixed_pitch_words(
    row: &mut ToRow,
    _outlines: &[CBlob],
    _page_height: i32,
    params: &crate::textord::TextordParams,
) -> Vec<PropWord> {
    if row.char_cells.len() < 2 || row.blobs.is_empty() {
        return make_prop_words(row, _outlines, _page_height, params);
    }
    let cells = &row.char_cells;
    let mut cell_blobs: Vec<Vec<usize>> = vec![Vec::new(); cells.len().saturating_sub(1)];
    for (bi, b) in row.blobs.iter().enumerate() {
        let mut cell = 0usize;
        while cell + 2 < cells.len() && b.x > cells[cell + 1] {
            cell += 1;
        }
        if cell_blobs.is_empty() {
            continue;
        }
        cell = cell.min(cell_blobs.len() - 1);
        if let Some(slot) = cell_blobs.get_mut(cell) {
            slot.push(bi);
        }
    }
    let mut words: Vec<PropWord> = Vec::new();
    let mut empties = 0u8;
    for (ci, group) in cell_blobs.iter().enumerate() {
        if group.is_empty() {
            empties = empties.saturating_add(1);
            continue;
        }
        let left = group.iter().map(|&i| row.blobs[i].x).min().unwrap();
        let right = group
            .iter()
            .map(|&i| row.blobs[i].x + row.blobs[i].w)
            .max()
            .unwrap();
        let blanks = empties.saturating_add(1);
        empties = 0;
        words.push(PropWord {
            left,
            right,
            blanks,
            fuzzy_sp: false,
            fuzzy_non: false,
            bol: false,
            eol: false,
        });
        let _ = ci;
    }
    let len = words.len();
    for (i, w) in words.iter_mut().enumerate() {
        w.bol = i == 0;
        w.eol = i + 1 == len;
    }
    words
}

/// `Textord::stats_count_under` (tospace.cpp): the samples below a threshold.
fn stats_count_under(stats: &Stats, threshold: i32) -> i32 {
    (0..threshold).map(|i| stats.pile_count(i)).sum()
}

/// `Textord::improve_row_threshold` (tospace.cpp:765): on a normal line, move
/// the threshold into the first sufficiently wide empty band between the kern
/// and space estimates.
fn improve_row_threshold(row: &mut ToRow, all_gap_stats: &Stats) {
    let sp = row.space_size;
    let kn = row.kern_size;
    let total = all_gap_stats.get_total();
    if total <= 25 || sp <= 10.0 || sp <= 3.0 * kn {
        return;
    }
    let cutoff = (f64::from(kn) + f64::from(sp - kn) / 3.0 + 0.5).ceil() as i32;
    if stats_count_under(all_gap_stats, cutoff) < (0.75 * total as f32) as i32 {
        return;
    }
    let mut reqd_zero_width = (f64::from(sp - kn) / 3.0 + 0.5).floor() as i32;
    if reqd_zero_width < 3 {
        reqd_zero_width = 3;
    }
    let mut zero_width = 0i32;
    let mut zero_start = 0i32;
    let mut index = kn.ceil() as i32;
    while index < sp.floor() as i32 {
        if all_gap_stats.pile_count(index) == 0 {
            if zero_width == 0 {
                zero_start = index;
            }
            zero_width += 1;
        } else if zero_width >= reqd_zero_width {
            break;
        } else {
            zero_width = 0;
        }
        index += 1;
    }
    index -= 1;
    if zero_width < reqd_zero_width
        || (row.space_threshold >= zero_start && row.space_threshold <= index)
    {
        return;
    }
    if row.space_threshold < zero_start {
        row.space_threshold = zero_start;
    }
    if row.space_threshold > index {
        row.space_threshold = index;
    }
}

/// `Textord::old_to_method` (tospace.cpp:547): set the row's space size,
/// kern size and threshold from the gap clusters, limiting the space to the
/// block's and falling back to the block's non-space for the kern. The port's
/// defaults turn off the bug-fix rescaling, the small-gaps-only kern and the
/// sp/kn constraint.
fn old_to_method(
    row: &mut ToRow,
    all_gap_stats: &Stats,
    space_gap_stats: &Stats,
    small_gap_stats: &Stats,
    block_space_gap_width: i32,
    block_non_space_gap_width: i32,
    params: &crate::textord::TextordParams,
) {
    // First, estimate the row's space size.
    if space_gap_stats.get_total() >= params.enough_space_samples_for_median {
        // Adequate samples: the median of the spaces, limited if wildly out.
        row.space_size = space_gap_stats.median() as f32;
        if row.space_size > block_space_gap_width as f32 * 1.5 {
            row.space_size = if params.old_to_bug_fix {
                block_space_gap_width as f32 * 1.5
            } else {
                // BUG??? should be *1.5
                block_space_gap_width as f32
            };
        }
        if row.space_size < (block_non_space_gap_width * 2) as f32 + 1.0 {
            row.space_size = (block_non_space_gap_width * 2) as f32 + 1.0;
        }
    } else if space_gap_stats.get_total() >= 1 {
        // Only one or two samples, hence the mean.
        row.space_size = space_gap_stats.mean() as f32;
        if row.space_size > block_space_gap_width as f32 * 1.5 {
            row.space_size = if params.old_to_bug_fix {
                block_space_gap_width as f32 * 1.5
            } else {
                block_space_gap_width as f32
            };
        }
        if row.space_size < (block_non_space_gap_width * 3) as f32 + 1.0 {
            row.space_size = (block_non_space_gap_width * 3) as f32 + 1.0;
        }
    } else {
        // Use the block default.
        row.space_size = block_space_gap_width as f32;
    }

    // Next, estimate the row's kern size.
    if params.only_small_gaps_for_kern && small_gap_stats.get_total() > params.redo_kern_limit {
        row.kern_size = small_gap_stats.median() as f32;
    } else if all_gap_stats.get_total() > params.redo_kern_limit {
        row.kern_size = all_gap_stats.median() as f32;
    } else {
        row.kern_size = block_non_space_gap_width as f32;
    }

    // Finally, the threshold.
    row.space_threshold = if params.threshold_bias2 > 0.0 {
        (0.5 + f64::from(row.kern_size)
            + params.threshold_bias2 * f64::from(row.space_size - row.kern_size))
        .floor() as i32
    } else {
        ((row.space_size + row.kern_size) / 2.0).floor() as i32
    };

    if params.old_to_constrain_sp_kn
        && params.sanity_method == 1
        && ((row.space_size < params.min_sane_kn_sp as f32 * row.kern_size.max(2.5))
            || ((row.space_size - row.kern_size) < params.silly_kn_sp_gap as f32 * row.xheight))
    {
        if row.kern_size > 2.5 {
            row.kern_size = row.space_size / params.min_sane_kn_sp as f32;
        }
        row.space_threshold =
            ((row.space_size + row.kern_size) / params.old_sp_kn_th_factor as f32).floor() as i32;
    }
}

/// `Textord::isolated_row_stats` (tospace.cpp:709): set the row's spacing from
/// its own gaps alone, for the row a table or column gutter has starved of
/// neighbours. False (with nothing written) when the row's gaps do not split
/// cleanly enough, or when the sanity check fails.
fn isolated_row_stats(
    row: &mut ToRow,
    outlines: &[CBlob],
    page_height: i32,
    gapmap: &GapMap,
    all_gap_stats: &Stats,
    suspected_table: bool,
    params: &crate::textord::TextordParams,
) -> bool {
    let kern_estimate = all_gap_stats.median() as f32;
    let crude_threshold_estimate = (params.init_guess_kn_mult
        * f64::from(kern_estimate).max(params.init_guess_xht_mult * f64::from(row.xheight)))
        as f32;
    let small_gaps_count = stats_count_under(all_gap_stats, crude_threshold_estimate.ceil() as i32);
    let total = all_gap_stats.get_total();

    if total <= params.redo_kern_limit
        || (small_gaps_count as f64 / total as f64) < params.enough_small_gaps
        || total - small_gaps_count < 1
    {
        return false; // Can't do isolated row stats.
    }

    let mut cert_space_gap_stats = Stats::new(0, MAXSPACING - 1);
    let mut all_space_gap_stats = Stats::new(0, MAXSPACING - 1);
    let mut small_gap_stats = Stats::new(0, MAXSPACING - 1);

    let xheight = row.xheight;
    let end_of_row = blob_box(row.blobs.last().unwrap(), page_height).right;
    let boxes = row_boxes(row, outlines, page_height, params);
    let row_length = end_of_row - boxes[0].left;
    for pair in boxes.windows(2) {
        let (prev, cur) = (&pair[0], &pair[1]);
        let left = prev.right;
        let right = cur.left;
        let gap_width = right - left;
        if !ignore_big_gap(xheight, row_length, gapmap, left, right, params)
            && f64::from(gap_width) > f64::from(crude_threshold_estimate)
        {
            let cert = f64::from(gap_width) > params.fuzzy_space_factor2 * f64::from(xheight)
                || (f64::from(gap_width) > params.fuzzy_space_factor1 * f64::from(xheight)
                    && (!params.narrow_blobs_not_cert
                        || (!narrow_blob(xheight, prev.width(), prev.height(), params)
                            && !narrow_blob(xheight, cur.width(), cur.height(), params))))
                || (wide_blob(xheight, prev.width(), prev.height(), params)
                    && wide_blob(xheight, cur.width(), cur.height(), params));
            if cert {
                cert_space_gap_stats.add(gap_width, 1);
            }
            all_space_gap_stats.add(gap_width, 1);
        }
        if f64::from(gap_width) < f64::from(crude_threshold_estimate) {
            small_gap_stats.add(gap_width, 1);
        }
    }

    if cert_space_gap_stats.get_total() >= params.enough_space_samples_for_median {
        row.space_size = cert_space_gap_stats.median() as f32; // Median.
    } else if suspected_table && cert_space_gap_stats.get_total() > 0 {
        // To avoid spaced 1's in tables.
        row.space_size = cert_space_gap_stats.mean() as f32;
    } else if all_space_gap_stats.get_total() >= params.enough_space_samples_for_median {
        row.space_size = all_space_gap_stats.median() as f32; // Median.
    } else {
        row.space_size = all_space_gap_stats.mean() as f32;
    }

    // tosp_only_small_gaps_for_kern is off: the original all-gaps median.
    row.kern_size = all_gap_stats.median() as f32;
    row.space_threshold = ((row.space_size + row.kern_size) / 2.0).floor() as i32;
    // Sanity check.
    if row.kern_size >= row.space_threshold as f32
        || row.space_threshold as f32 >= row.space_size
        || row.space_threshold <= 0
    {
        row.kern_size = 0.0;
        row.space_threshold = 0;
        row.space_size = 0.0;
        return false;
    }
    true
}

/// `Textord::row_spacing_stats` (tospace.cpp:269): settle the row's word-break
/// limits from its own gaps against the block's estimates.
///
/// The gaps wider than the block midpoint are the space candidates; whether
/// they are "certain" follows the narrow/wide blob tests. A starved row falls
/// back to `isolated_row_stats`, then to the block's own estimates, and the
/// sanity pass finally stops the space, kern and threshold drifting apart.
/// `outlines` feeds the reduced-box walk (`tosp_stats_use_xht_gaps`).
#[allow(clippy::too_many_lines)]
pub fn row_spacing_stats(
    row: &mut ToRow,
    outlines: &[CBlob],
    page_height: i32,
    gapmap: &GapMap,
    block_space_gap_width: i32,
    block_non_space_gap_width: i32,
    params: &crate::textord::TextordParams,
) {
    let mut all_gap_stats = Stats::new(0, MAXSPACING - 1);
    let mut cert_space_gap_stats = Stats::new(0, MAXSPACING - 1);
    let mut all_space_gap_stats = Stats::new(0, MAXSPACING - 1);
    let mut small_gap_stats = Stats::new(0, MAXSPACING - 1);
    let mut large_gap_count = 0i32;

    // Collect the first-pass stats for the row.
    let good_block_space_estimate = block_space_gap_width > 0;
    let block_space_gap_width = if good_block_space_estimate {
        block_space_gap_width
    } else {
        (row.xheight / 2.0).floor() as i32
    };
    if !row.blobs.is_empty() {
        let real_space_threshold = if params.threshold_bias1 > 0.0 {
            block_non_space_gap_width
                + (0.5
                    + params.threshold_bias1
                        * f64::from(block_space_gap_width - block_non_space_gap_width))
                .floor() as i32
        } else {
            (block_space_gap_width + block_non_space_gap_width) / 2
        };
        let xheight = row.xheight;
        let end_of_row = blob_box(row.blobs.last().unwrap(), page_height).right;
        let boxes = row_boxes(row, outlines, page_height, params);
        let row_length = end_of_row - boxes[0].left;
        for pair in boxes.windows(2) {
            let (prev, cur) = (&pair[0], &pair[1]);
            let left = prev.right;
            let right = cur.left;
            let gap_width = right - left;
            if ignore_big_gap(xheight, row_length, gapmap, left, right, params) {
                large_gap_count += 1;
            } else {
                if gap_width >= real_space_threshold {
                    let cert = !params.row_use_cert_spaces
                        || f64::from(gap_width) > params.fuzzy_space_factor2 * f64::from(xheight)
                        || (f64::from(gap_width) > params.fuzzy_space_factor1 * f64::from(xheight)
                            && (!params.narrow_blobs_not_cert
                                || (!narrow_blob(xheight, prev.width(), prev.height(), params)
                                    && !narrow_blob(xheight, cur.width(), cur.height(), params))))
                        || (wide_blob(xheight, prev.width(), prev.height(), params)
                            && wide_blob(xheight, cur.width(), cur.height(), params));
                    if cert {
                        cert_space_gap_stats.add(gap_width, 1);
                    }
                    all_space_gap_stats.add(gap_width, 1);
                } else {
                    small_gap_stats.add(gap_width, 1);
                }
                all_gap_stats.add(gap_width, 1);
            }
        }
    }
    let suspected_table = (large_gap_count > 1)
        || ((large_gap_count > 0) && (all_gap_stats.get_total() <= params.few_samples));

    // Now determine the row's kern size, space size and threshold.
    if (cert_space_gap_stats.get_total() >= params.enough_space_samples_for_median)
        || ((suspected_table || all_gap_stats.get_total() <= params.short_row)
            && cert_space_gap_stats.get_total() > 0)
    {
        old_to_method(
            row,
            &all_gap_stats,
            &cert_space_gap_stats,
            &small_gap_stats,
            block_space_gap_width,
            block_non_space_gap_width,
            params,
        );
    } else if !params.recovery_isolated_row_stats
        || !isolated_row_stats(
            row,
            outlines,
            page_height,
            gapmap,
            &all_gap_stats,
            suspected_table,
            params,
        )
    {
        if params.row_use_cert_spaces1 && good_block_space_estimate {
            // Use the block default.
            row.space_size = block_space_gap_width as f32;
            if all_gap_stats.get_total() > params.redo_kern_limit {
                row.kern_size = all_gap_stats.median() as f32;
            } else {
                row.kern_size = block_non_space_gap_width as f32;
            }
            row.space_threshold = (((row.space_size + row.kern_size)
                / params.old_sp_kn_th_factor as f32)
                .floor()) as i32;
        } else {
            old_to_method(
                row,
                &all_gap_stats,
                &all_space_gap_stats,
                &small_gap_stats,
                block_space_gap_width,
                block_non_space_gap_width,
                params,
            );
        }
    }

    if params.improve_thresh && !suspected_table {
        improve_row_threshold(row, &all_gap_stats);
    }

    // Don't do anything silly with tables when big gaps are being ignored.
    if params.sanity_method == 0 {
        if suspected_table && (row.space_size < params.table_kn_sp_ratio as f32 * row.kern_size) {
            row.space_threshold = (params.table_kn_sp_ratio * f64::from(row.kern_size)) as i32;
            row.space_size = (row.space_threshold as f32 + 1.0).max(row.xheight);
        }
    } else if params.sanity_method == 1 {
        // NEVER let the space size get too close to the kern size.
        if (row.space_size < params.min_sane_kn_sp as f32 * row.kern_size.max(2.5))
            || ((row.space_size - row.kern_size) < params.silly_kn_sp_gap as f32 * row.xheight)
        {
            let sane_space = if good_block_space_estimate
                && block_space_gap_width as f64 >= params.min_sane_kn_sp * f64::from(row.kern_size)
            {
                block_space_gap_width as f32
            } else {
                (params.min_sane_kn_sp as f32 * row.kern_size.max(2.5)).max(row.xheight / 2.0)
            };
            row.space_size = sane_space;
            row.space_threshold = ((row.space_size + row.kern_size)
                / params.old_sp_kn_th_factor as f32)
                .floor() as i32;
        }
        // NEVER let the threshold get very far away from the kern.
        let sane_threshold =
            (params.max_sane_kn_thresh * f64::from(row.kern_size.max(2.5))).floor() as i32;
        if row.space_threshold > sane_threshold {
            row.space_threshold = sane_threshold;
            if row.space_size <= sane_threshold as f32 {
                row.space_size = row.space_threshold as f32 + 1.0;
            }
        }
        // Beware of tables — there may be NO spaces.
        if suspected_table {
            let sane_space = (params.table_kn_sp_ratio * f64::from(row.kern_size))
                .max(params.table_xht_sp_ratio * f64::from(row.xheight));
            let sane_threshold = ((sane_space + f64::from(row.kern_size)) / 2.0).floor() as i32;
            if (f64::from(row.space_size) < sane_space) || (row.space_threshold < sane_threshold) {
                // The minimum sane value.
                row.space_threshold = sane_space as i32;
                row.space_size = (row.space_threshold as f32 + 1.0).max(row.xheight);
            }
        }
    }

    // Put some error limits on the threshold.
    if params.old_to_method {
        // Old textord: a space if gap >= threshold, no fuzzy band.
        row.max_nonspace = row.space_threshold;
        row.min_space = row.space_threshold + 1;
    } else {
        // Any gap greater than 0.6 x-heights is bound to be a space.
        row.min_space = ((params.fuzzy_space_factor * f64::from(row.xheight)).ceil() as i32)
            .min(row.space_size as i32);
        if row.min_space <= row.space_threshold {
            // Don't be silly.
            row.min_space = row.space_threshold + 1;
        }
        // Guess the max certain kern gap from the kern cluster: the kerns
        // cluster tightly at the bottom of the distribution, so piles before
        // the first one with under a tenth of the peak are certain kerns —
        // capped at halfway between the kern and the threshold, since kern and
        // space peaks can merge.
        let max_max_nonspace = ((row.space_threshold as f32 + row.kern_size) / 2.0) as i32;
        row.max_nonspace = max_max_nonspace;
        let mut max = 0i32;
        for index in 0..=max_max_nonspace {
            let pile = all_gap_stats.pile_count(index);
            if pile > max {
                max = pile;
            }
            if index as f32 > row.kern_size && (pile as f64) < 0.1 * f64::from(max) {
                row.max_nonspace = index;
                break;
            }
        }

        // Simpler still: choose a fraction of the threshold-to-space range.
        if row.space_size > row.space_threshold as f32 {
            row.min_space = row.min_space.max(
                (row.space_threshold as f64
                    + params.fuzzy_sp_fraction
                        * f64::from(row.space_size - row.space_threshold as f32))
                .ceil() as i32,
            );
        }
        // In tables any space under this ratio times the kern is fuzzy; with
        // tosp_fuzzy_limit_all it applies everywhere.
        if suspected_table || params.fuzzy_limit_all {
            row.min_space = row
                .min_space
                .max((params.table_fuzzy_kn_sp_ratio * f64::from(row.kern_size)).ceil() as i32);
        }
        if row.kern_size < row.space_threshold as f32 {
            row.max_nonspace = (0.5
                + f64::from(row.kern_size)
                + params.fuzzy_kn_fraction * f64::from(row.space_threshold as f32 - row.kern_size))
            .floor() as i32;
        }
        if row.max_nonspace > row.space_threshold {
            // Don't be silly.
            row.max_nonspace = row.space_threshold;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> crate::textord::TextordParams {
        crate::textord::TextordParams::default()
    }
    use crate::ccstruct::quspline::Qspline;
    use crate::pix::binary::PixBinary;
    use crate::textord::scanedg::block_edges;

    /// An `o` is narrow in aspect but wide enough in width; a period is narrow
    /// outright; a normal letter is neither.
    #[test]
    fn narrow_and_wide_classify_blobs() {
        // 7x7: aspect 1.0 > 0.48, width 7 > 3 — not narrow, and wide (7 >= 5.2).
        assert!(!narrow_blob(10.0, 7, 7, &defaults()));
        assert!(wide_blob(10.0, 7, 7, &defaults()));
        // 3x10: width 3 <= 3 — narrow, and not wide.
        assert!(narrow_blob(10.0, 3, 10, &defaults()));
        assert!(!wide_blob(10.0, 3, 10, &defaults()));

        // The two fractions are read from `TextordParams`.
        let mut p = defaults();
        p.narrow_fraction = 1.0;
        assert!(narrow_blob(10.0, 7, 7, &p));
        p = defaults();
        p.wide_fraction = 1.0;
        assert!(!wide_blob(10.0, 7, 7, &p));
    }

    /// `tosp_flip_caution` holds back the kern-to-space flip when positive and
    /// the kern estimate is small against the space estimate.
    #[test]
    fn flip_caution_holds_back_the_kern_flip() {
        let row = ToRow {
            xheight: 10.0,
            kern_size: 2.0,
            space_size: 10.0,
            space_threshold: 6,
            min_space: 8,
            max_nonspace: 4,
            ..Default::default()
        };
        let prev = GridBox {
            left: 0,
            bottom: 0,
            right: 7,
            top: 7,
        };
        let next = GridBox {
            left: 12,
            bottom: 0,
            right: 19,
            top: 7,
        };
        let mut p = defaults();
        let d = make_a_word_break(&row, prev, 1, 5, 5, next, 1, false, false, &p);
        assert!(
            d.space && d.fuzzy_sp,
            "default caution 0 flips to fuzzy space"
        );
        p.flip_caution = 1.0; // 1 * 2 <= 10: hold back.
        let d = make_a_word_break(&row, prev, 1, 5, 5, next, 1, false, false, &p);
        assert!(d.space && d.fuzzy_non && !d.fuzzy_sp);
    }

    #[test]
    fn old_to_method_uses_the_threshold_without_fuzz() {
        let row = ToRow {
            xheight: 10.0,
            kern_size: 2.0,
            space_size: 10.0,
            space_threshold: 6,
            min_space: 8,
            max_nonspace: 4,
            ..Default::default()
        };
        let mut p = defaults();
        p.old_to_method = true;
        let d = make_a_word_break(
            &row,
            GridBox::default(),
            0,
            7,
            7,
            GridBox::default(),
            0,
            false,
            false,
            &p,
        );
        assert!(d.space, "old method breaks a gap above max_nonspace");
        assert_eq!(d.blanks, 1);
        assert!(d.fuzzy_sp, "a gap in the old fuzzy band is fuzzy space");
        assert!(!d.fuzzy_non);
    }

    /// A gap over 3.5 x-heights is layout no matter what; one over 1.75 is only
    /// ignored when the gap map calls it a table.
    #[test]
    fn big_gaps_are_ignored_by_width_or_table() {
        let g = GapMap::default();
        // 36 > 3.5 * 10 — ignored outright.
        assert!(ignore_big_gap(10.0, 500, &g, 0, 35, &defaults()));
        // 18 is 1.8 xht — under the very-big bar, and the empty map has no
        // table, so it stays a word gap.
        assert!(!ignore_big_gap(10.0, 500, &g, 0, 17, &defaults()));

        // The two thresholds are read from `TextordParams`, not hard-coded.
        let mut p = defaults();
        p.ignore_big_gaps = 1.0;
        assert!(ignore_big_gap(10.0, 500, &g, 0, 17, &p));
        p = defaults();
        p.ignore_very_big_gaps = 1.0;
        assert!(ignore_big_gap(10.0, 500, &g, 0, 17, &p));
    }

    /// A blob whose box sits below the x-height band at its centre — a period
    /// on the baseline — is suspected punctuation.
    #[test]
    fn a_low_small_blob_is_suspected_punctuation() {
        // The spline is one quadratic piece, flat at y = 100 (C++ frame, y up).
        let baseline = Qspline::from_parts(1, &[0, i32::MAX], &[0.0, 0.0, 100.0]);
        let r = ToRow {
            xheight: 20.0,
            baseline,
            ..Default::default()
        };
        // A 4 px tall box sitting on the baseline (y-up 96..100).
        assert!(suspected_punct_blob(&r, 0, 4, 96, 100));
        // A full x-height box standing on the baseline (y-up 100..120) is not.
        assert!(!suspected_punct_blob(&r, 0, 12, 100, 120));
        // The same box hanging *below* the baseline (y-up 80..100) is.
        assert!(suspected_punct_blob(&r, 0, 12, 80, 100));
    }

    /// The helpers take plain box fields, but the row they read must be the one
    /// the blobs belong to — a BlobBox round-trip keeps that honest.
    #[test]
    fn blob_box_fields_feed_the_predicates() {
        let b = BlobBox::new(0, 0, 7, 7);
        assert!(wide_blob(10.0, b.w, b.h, &defaults()));
    }

    /// Three proportional rows, each three 6-wide blobs with a 4 px within-word
    /// gap and a 14 px word gap: the pooled median puts the non-space at 4, the
    /// certain-space median (floored at three times the non-space) at 14, and
    /// the centre-to-centre IQR is twice the gaps IQR — the debug signal for
    /// old-style proportional text.
    #[test]
    fn block_spacing_stats_pools_the_rows_gaps() {
        let blobs = |y: i32| -> Vec<BlobBox> {
            [0, 10, 20, 40, 50, 60]
                .iter()
                .map(|&x| BlobBox::new(x, y, 6, 10))
                .collect()
        };
        let mut block = ToBlock {
            rows: (0..3)
                .map(|i| ToRow {
                    blobs: blobs(i * 20),
                    xheight: 10.0,
                    pitch_decision: PitchType::DefProp,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let (old_prop, space, non_space) =
            block_spacing_stats(&mut block, &[], 40, &GapMap::default(), &defaults());
        assert!(old_prop, "the centre-to-centre IQR is twice the gaps IQR");
        assert_eq!(non_space, 4, "the median gap is the within-word gap");
        assert_eq!(space, 14, "the certain spaces, floored at 3 x non-space");
    }

    /// Three words of three 6-wide blobs — gaps 4 within words, 14 between —
    /// against block estimates of space 14 and non-space 4: the midpoint
    /// threshold is 9, the two 14 px gaps are certain spaces, and the row comes
    /// out at space 14, kern 4, threshold 9, with the fuzzy band [12, 7].
    /// Walking with no outlines falls back to full boxes, which is what makes
    /// the gaps readable here.
    #[test]
    fn row_spacing_stats_settles_the_fuzzy_band() {
        let mut row = ToRow {
            blobs: [0, 10, 20, 40, 50, 60]
                .iter()
                .map(|&x| BlobBox::new(x, 0, 6, 10))
                .collect(),
            xheight: 10.0,
            pitch_decision: PitchType::DefProp,
            ..Default::default()
        };
        row_spacing_stats(&mut row, &[], 40, &GapMap::default(), 14, 4, &defaults());
        assert_eq!(row.space_size, 14.0, "the certain spaces' mean");
        assert_eq!(
            row.kern_size, 4.0,
            "under the redo limit: the block's non-space"
        );
        assert_eq!(row.space_threshold, 9, "halfway between kern and space");
        assert_eq!(row.min_space, 12, "threshold + half the space band");
        assert_eq!(row.max_nonspace, 7, "kern + half the band, from the piles");
    }

    /// The driver pools the block's rows into the space/non-space estimates and
    /// settles every proportional row's limits from them. Three rows are the
    /// minimum for a space estimate (each row holds one 14 px word gap; two
    /// would fall under tosp's three-sample bar and force the fallback path).
    #[test]
    fn to_spacing_settles_every_prop_row() {
        let blobs = |y: i32| -> Vec<BlobBox> {
            [0, 10, 20, 40, 50, 60]
                .iter()
                .map(|&x| BlobBox::new(x, y, 6, 10))
                .collect()
        };
        let mut blocks = vec![ToBlock {
            rows: (0..3)
                .map(|i| ToRow {
                    blobs: blobs(i * 20),
                    xheight: 10.0,
                    pitch_decision: PitchType::DefProp,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }];
        to_spacing(&mut blocks, &[], 40, &defaults());
        for row in &blocks[0].rows {
            assert_eq!(row.space_threshold, 9);
            assert_eq!(row.min_space, 12);
            assert_eq!(row.max_nonspace, 7);
        }
        // A fixed-pitch row keeps whatever the pitch model left on it.
        let mut blocks = vec![ToBlock {
            rows: vec![ToRow {
                blobs: blobs(0),
                xheight: 10.0,
                pitch_decision: PitchType::DefFixed,
                min_space: 5,
                max_nonspace: 3,
                ..Default::default()
            }],
            ..Default::default()
        }];
        to_spacing(&mut blocks, &[], 40, &defaults());
        assert_eq!(blocks[0].rows[0].min_space, 5, "untouched");
        assert_eq!(blocks[0].rows[0].max_nonspace, 3, "untouched");
    }

    /// Three words of three 6-wide blobs — gaps 4 within words, 14 between —
    /// `fixed_pitch_words` groups occupied `char_cells` runs and counts the
    /// empty cells before a word as blanks.
    #[test]
    fn fixed_pitch_words_groups_occupied_cells() {
        let mut row = ToRow {
            char_cells: vec![0, 20, 40, 60, 80, 100],
            blobs: vec![
                BlobBox::new(5, 0, 10, 10),
                BlobBox::new(45, 0, 10, 10),
                BlobBox::new(85, 0, 10, 10),
            ],
            ..Default::default()
        };
        let words = fixed_pitch_words(&mut row, &[], 50, &defaults());
        assert_eq!(
            words
                .iter()
                .map(|w| (w.left, w.right, w.blanks))
                .collect::<Vec<_>>(),
            vec![(5, 15, 1), (45, 55, 2), (85, 95, 2)]
        );
        assert!(words[0].bol && words[2].eol);
    }

    /// `make_blob_words` (chopper test) makes one word per non-joined blob and
    /// keeps joined pieces in the preceding word.
    #[test]
    fn make_blob_words_groups_joined_pieces() {
        let row = ToRow {
            blobs: vec![
                BlobBox::new(0, 0, 6, 10),
                BlobBox::new(8, 0, 4, 10),
                BlobBox::new(20, 0, 6, 10),
            ],
            ..Default::default()
        };
        let mut row = row;
        row.blobs[1].joined_to_prev = true;
        let words = make_blob_words(&row);
        assert_eq!(
            words.iter().map(|w| (w.left, w.right)).collect::<Vec<_>>(),
            vec![(0, 12), (20, 26)]
        );
        assert!(words[0].bol && words[1].eol);
    }

    /// A row whose blobs were all leaders (`make_rep_words`'s empty-row
    /// branch) still yields one word per run, in x order.
    #[test]
    fn make_prop_words_emits_rep_words_for_an_empty_row() {
        let mut row = ToRow {
            rep_words: vec![
                vec![BlobBox::new(20, 0, 5, 5), BlobBox::new(30, 0, 5, 5)],
                vec![BlobBox::new(60, 0, 5, 5), BlobBox::new(70, 0, 5, 5)],
            ],
            ..Default::default()
        };
        let words = make_prop_words(&mut row, &[], 40, &defaults());
        assert_eq!(
            words.iter().map(|w| (w.left, w.right)).collect::<Vec<_>>(),
            vec![(20, 35), (60, 75)]
        );
        assert!(words[0].bol && words[1].eol);
    }

    /// and the row `row_spacing_stats` settled above (threshold 9, fuzzy band
    /// [12, 7]): the two 14 px gaps break the row into three words at x
    /// 0..26, 40..66, 80..106, each carrying one blank, and the first and last
    /// carry the bol/eol flags.
    #[test]
    fn make_prop_words_cuts_at_the_word_gaps() {
        let mut row = ToRow {
            blobs: [0, 10, 20, 40, 50, 60, 80, 90, 100]
                .iter()
                .map(|&x| BlobBox::new(x, 0, 6, 10))
                .collect(),
            xheight: 10.0,
            pitch_decision: PitchType::DefProp,
            space_threshold: 9,
            min_space: 12,
            max_nonspace: 7,
            space_size: 14.0,
            kern_size: 4.0,
            ..Default::default()
        };
        let words = make_prop_words(&mut row, &[], 40, &defaults());
        let spans: Vec<(i32, i32)> = words.iter().map(|w| (w.left, w.right)).collect();
        assert_eq!(spans, vec![(0, 26), (40, 66), (80, 106)]);
        // A WERD's blanks count the spaces *in front of* it: the row's first
        // word carries the initial 0, the later words the value the previous
        // break computed.
        let blanks: Vec<u8> = words.iter().map(|w| w.blanks).collect();
        assert_eq!(blanks, vec![0, 1, 1], "14 px is one space at space_size 14");
        for w in &words {
            assert!(!w.fuzzy_sp && !w.fuzzy_non, "the gap is a certain space");
        }
        assert!(words[0].bol);
        assert!(!words[1].bol && !words[1].eol);
        assert!(words[2].eol);
    }

    /// A gap above the threshold but under min_space — the fuzzy band — still
    /// breaks the row, because the default rule breaks on anything past the
    /// threshold. With no narrow neighbours the heuristics leave it a plain
    /// break: 10 px against threshold 9 and min_space 12.
    #[test]
    fn a_fuzzy_band_gap_still_breaks() {
        let mut row = ToRow {
            blobs: [0, 10, 20, 36, 46, 56]
                .iter()
                .map(|&x| BlobBox::new(x, 0, 6, 10))
                .collect(),
            xheight: 10.0,
            pitch_decision: PitchType::DefProp,
            space_threshold: 9,
            min_space: 12,
            max_nonspace: 7,
            space_size: 10.0,
            kern_size: 4.0,
            ..Default::default()
        };
        let words = make_prop_words(&mut row, &[], 40, &defaults());
        assert_eq!(words.len(), 2, "the 10 px gap sits above the threshold");
        assert_eq!(words[1].blanks, 1, "10 px is one space at space_size 10");
        assert!(!words[1].fuzzy_sp && !words[1].fuzzy_non);
    }

    /// A gap under the threshold is no break at all: six blobs with 4 px gaps
    /// stay one word.
    #[test]
    fn gaps_under_the_threshold_stay_one_word() {
        let mut row = ToRow {
            blobs: [0, 10, 20, 30, 40, 50]
                .iter()
                .map(|&x| BlobBox::new(x, 0, 6, 10))
                .collect(),
            xheight: 10.0,
            pitch_decision: PitchType::DefProp,
            space_threshold: 9,
            min_space: 12,
            max_nonspace: 7,
            space_size: 14.0,
            kern_size: 4.0,
            ..Default::default()
        };
        let words = make_prop_words(&mut row, &[], 40, &defaults());
        assert_eq!(words.len(), 1);
        assert_eq!((words[0].left, words[0].right), (0, 56));
        assert!(words[0].bol && words[0].eol);
    }

    /// The vertical projection counts each column's ink height: a 6-wide,
    /// 10-tall square outline sums to 10 in every column it covers and 0
    /// outside.
    #[test]
    fn the_projection_sums_ink_height_per_column() {
        use crate::ccstruct::coutln::{
            COutline, STEP_DOWN, STEP_LEFT, STEP_RIGHT, STEP_UP, vertical_coutline_projection,
        };
        use crate::ccutil::statistics::Stats;
        // The crack walk: across the top leftwards, down, across the bottom
        // rightwards, up — ink on the left of travel.
        let mut steps = vec![STEP_LEFT; 6];
        steps.extend(vec![STEP_DOWN; 10]);
        steps.extend(vec![STEP_RIGHT; 6]);
        steps.extend(vec![STEP_UP; 10]);
        let outline = COutline::new((11, 20), GridBox::default(), steps);
        let mut stats = Stats::new(0, 20);
        vertical_coutline_projection(&outline, &mut stats);
        assert_eq!(stats.pile_count(7), 10, "the square's height");
        assert_eq!(stats.pile_count(4), 0, "no ink left of the square");
        assert_eq!(stats.pile_count(11), 0, "no ink right of the square");
    }

    /// The row's profile spans its box padded by the margin on both sides,
    /// and with no outlines to match the piles stay empty.
    #[test]
    fn compute_vertical_projection_pads_the_row_box() {
        let mut row = ToRow {
            blobs: vec![BlobBox::new(20, 0, 10, 10), BlobBox::new(40, 0, 8, 10)],
            xheight: 10.0,
            pitch_decision: PitchType::DefProp,
            ..Default::default()
        };
        compute_vertical_projection(&mut row, &[], 40);
        assert_eq!(row.projection_left, 20 - PROJECTION_MARGIN);
        assert_eq!(row.projection_right, 48 + PROJECTION_MARGIN);
        assert_eq!(row.projection.get_total(), 0, "no outlines matched");
    }

    /// A block with a single gap in total has inadequate samples: no space
    /// estimate, and the non-space falls back to the narrowest blob.
    #[test]
    fn a_block_with_one_gap_has_no_space_estimate() {
        let mut block = ToBlock {
            rows: vec![ToRow {
                blobs: vec![BlobBox::new(0, 0, 6, 10), BlobBox::new(30, 0, 8, 10)],
                xheight: 10.0,
                pitch_decision: PitchType::DefProp,
                ..Default::default()
            }],
            ..Default::default()
        };
        let (old_prop, space, non_space) =
            block_spacing_stats(&mut block, &[], 40, &GapMap::default(), &defaults());
        assert!(old_prop, "the inadequate branch forces it on");
        assert_eq!(space, -1, "no space estimate");
        assert_eq!(non_space, 6, "the narrowest blob's width");
    }

    /// Rows whose pitch decision is not proportional are skipped: an
    /// all-fixed-pitch block has no samples at all, and `minwidth` — which the
    /// C++ only updates inside the filtered loop — stays at MAXSPACING.
    #[test]
    fn non_prop_rows_are_skipped() {
        let mut block = ToBlock {
            rows: vec![ToRow {
                blobs: vec![BlobBox::new(0, 0, 6, 10), BlobBox::new(30, 0, 8, 10)],
                xheight: 10.0,
                pitch_decision: PitchType::DefFixed,
                ..Default::default()
            }],
            ..Default::default()
        };
        let (_, space, non_space) =
            block_spacing_stats(&mut block, &[], 40, &GapMap::default(), &defaults());
        assert_eq!(space, -1, "no space estimate");
        assert_eq!(non_space, MAXSPACING, "the narrowest-blob scan never ran");
    }

    /// A blob with a serif foot hanging below the baseline gets its left edge
    /// reduced to the body's: the foot is below the baseline, so it does not
    /// count toward the within-x-height box, and the reduced box stands — it
    /// has width, nothing above the x-height, and full height.
    #[test]
    fn reduced_box_next_trims_below_baseline_serifs() {
        // Page 40 tall (y-up frame); the baseline is flat at 13, x-height 20.
        let mut pix = PixBinary::new(20, 40);
        // Body: y-up 13..33, x 5..11.
        for y in 7..27 {
            for x in 5..11 {
                pix.set(x, y);
            }
        }
        // Foot: y-up 10..12, x 2..11 — the serif.
        for y in 28..30 {
            for x in 2..11 {
                pix.set(x, y);
            }
        }
        let outlines = vec![CBlob::new(block_edges(&pix))];
        // The blob's own box spans the foot: x 2..11, y-up 10..33.
        let mut blobs = vec![BlobBox::new(2, 7, 9, 23)];
        let baseline = Qspline::from_parts(1, &[0, i32::MAX], &[0.0, 0.0, 13.0]);
        let mut cursor = 0usize;
        let reduced = reduced_box_next(
            &outlines,
            40,
            &mut blobs,
            &mut cursor,
            &baseline,
            20.0,
            &defaults(),
        );
        assert_eq!(reduced.left, 5, "the body's left edge wins over the foot's");
        assert_eq!(reduced.right, 11);
        assert_eq!(
            reduced.bottom, 10,
            "the box keeps the blob's own bottom and top"
        );
        assert_eq!(reduced.top, 33);
        // The C++ caches the reduced box on the head blob (red_box_set) and a
        // second walk returns it.
        assert!(blobs[0].reduced_box.is_some());
        let mut cursor = 0usize;
        assert_eq!(
            reduced_box_next(
                &outlines,
                40,
                &mut blobs,
                &mut cursor,
                &baseline,
                20.0,
                &defaults(),
            ),
            reduced
        );
    }
}
