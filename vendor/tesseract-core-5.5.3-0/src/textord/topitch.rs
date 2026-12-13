//! Port of textord/topitch.cpp: the fixed-pitch decision that precedes the
//! word cutter — `row_pitch_stats` first, the rest of the decision tree to
//! follow.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::coutln::CBlob;
use crate::ccutil::statistics::Stats;
use crate::textord::baselinespline::blob_box;
use crate::textord::blobgrid::GridBox;
use crate::textord::makerow::{PitchType, ToRow};
use crate::textord::pitsync::{PITSYNC_LINEAR_VERSION, tune_row_pitch};
use crate::textord::wordseg::BLOCK_STATS_CLUSTERS;
use crate::textord::workingpartset::ToBlock;

/// `row_pitch_stats` (topitch.cpp:623): a row's initial proportional and
/// fixed-pitch space/non-space estimates, from a clustering of its gaps.
///
/// The gap histogram is smoothed and clustered repeatedly until it stops
/// finding clusters (BLOCK_STATS_CLUSTERS at most); the cluster medians are
/// sorted, the last one at or below `xheight * words_default_prop_nonspace`
/// becomes the proportional non-space with the first above
/// `xheight * textord_words_min_minspace` as the space, and the same walk at
/// `xheight * words_default_fixed_space` fills the fixed-pitch pair. False
/// when the row gave no gaps or no clusters.
pub fn row_pitch_stats(
    row: &mut ToRow,
    maxwidth: i32,
    params: &crate::textord::TextordParams,
) -> bool {
    let mut gap_stats = Stats::new(0, maxwidth - 1);
    let smooth_factor = (f64::from(row.xheight) * params.wordstats_smooth_factor + 1.5) as i32;

    // The gaps between consecutive real blobs; the C++'s circular walk starts
    // at the first blob's right edge and stops when it wraps, so the pairs are
    // (1,2)..(n-1,n). A gap past maxwidth is not believed; the C++ has no
    // lower bound here, so an overlap would be added as a negative.
    let mut prev_x = match row.blobs.first() {
        Some(first) => first.x + first.w,
        None => return false,
    };
    for blob in row.blobs.iter().skip(1) {
        if !blob.joined_to_prev {
            if blob.x - prev_x < maxwidth {
                gap_stats.add(blob.x - prev_x, 1);
            }
            prev_x = blob.x + blob.w;
        }
    }
    if gap_stats.get_total() == 0 {
        return false;
    }

    let lower = row.xheight * params.block_words_initial_lower as f32;
    let upper = row.xheight * params.block_words_initial_upper as f32;
    gap_stats.smooth(smooth_factor);
    let mut cluster_stats: Vec<Stats> = (0..=BLOCK_STATS_CLUSTERS)
        .map(|_| Stats::new(0, 0))
        .collect();
    let ratio = params.spacesize_ratioprop as f32;
    let max_clusters = BLOCK_STATS_CLUSTERS as i32;
    let mut cluster_count = 0i32;
    loop {
        let prev_count = cluster_count;
        cluster_count = gap_stats.cluster(lower, upper, ratio, max_clusters, &mut cluster_stats);
        if !(cluster_count > prev_count && cluster_count < max_clusters) {
            break;
        }
    }
    if cluster_count < 1 {
        return false;
    }
    let mut gaps: Vec<f32> = (0..cluster_count)
        .map(|i| cluster_stats[(i + 1) as usize].ile(0.5) as f32)
        .collect();
    // `qsort(gaps, ..., sort_floats)`.
    gaps.sort_by(f32::total_cmp);

    // Try to find proportional non-space and space for the row.
    let prop_nonspace = row.xheight * params.words_default_prop_nonspace as f32;
    let min_minspace = row.xheight * params.words_min_minspace as f32;
    let mut gap_index = 0usize;
    while gap_index < gaps.len() && gaps[gap_index] < prop_nonspace {
        gap_index += 1;
    }
    if gap_index == 0 {
        // No clusters below the non-space threshold: take the two lowest.
        if cluster_count > 1 {
            row.pr_nonsp = gaps[0];
            row.pr_space = gaps[1];
        } else {
            row.pr_nonsp = prop_nonspace;
            row.pr_space = gaps[0];
        }
    } else {
        row.pr_nonsp = gaps[gap_index - 1];
        while gap_index < gaps.len() && gaps[gap_index] < min_minspace {
            gap_index += 1;
        }
        if gap_index == gaps.len() {
            // No clusters above the non-space threshold.
            row.pr_space = prop_nonspace * params.spacesize_ratioprop as f32;
        } else {
            row.pr_space = gaps[gap_index];
        }
    }

    // Now try to find the fixed pitch space and non-space.
    let fixed_space = row.xheight * params.words_default_fixed_space as f32;
    let mut gap_index = 0usize;
    while gap_index < gaps.len() && gaps[gap_index] < fixed_space {
        gap_index += 1;
    }
    if gap_index == 0 {
        // No clusters below the space threshold.
        row.fp_nonsp = fixed_space;
        row.fp_space = gaps[0];
    } else {
        row.fp_nonsp = gaps[gap_index - 1];
        if gap_index == gaps.len() {
            // No clusters above the space threshold.
            row.fp_space = row.xheight;
        } else {
            row.fp_space = gaps[gap_index];
        }
    }
    true // Computed some stats.
}

/// `TBOX::operator+=` (rect.h): the union of two boxes; both are always real
/// here, so a plain min/max union is the whole story.
fn box_union(a: GridBox, b: &GridBox) -> GridBox {
    GridBox {
        left: a.left.min(b.left),
        bottom: a.bottom.min(b.bottom),
        right: a.right.max(b.right),
        top: a.top.max(b.top),
    }
}

/// `count_pitch_stats` (topitch.cpp:983): the gap and centre-to-centre stats
/// the pitch fit reads, over super-blobs.
///
/// Blobs closer than `dm_gap` merge into one super-blob (the dot-matrix model
/// merges the dots of a character; the wrap-around pair never merges), as do
/// pre-chopped pieces, whose `cblob` is null. Each super-blob's width is
/// discounted by whole pitches (`split_outsize`) or rejected unless it is
/// within `words_default_fixed_limit` of one pitch (`ignore_outsize`), and the
/// stats take the gaps and centre distances of the survivors. False unless at
/// least three pairs were counted.
#[allow(clippy::too_many_arguments)]
pub fn count_pitch_stats(
    row: &ToRow,
    gap_stats: &mut Stats,
    pitch_stats: &mut Stats,
    initial_pitch: f32,
    min_space: f32,
    ignore_outsize: bool,
    split_outsize: bool,
    dm_gap: i32,
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> bool {
    gap_stats.clear();
    pitch_stats.clear();
    let blobs = &row.blobs;
    let n = blobs.len();
    if n == 0 {
        return false;
    }
    let mut prev_valid = false;
    let mut prev_centre = 0i32;
    let mut prev_right = 0i32;
    // The C++'s circular iterator: the walk covers the pairs (0,1)..(n-2,n-1)
    // and then the wrap pair (n-1,0), which always emits its pending box.
    let mut joined_box = blob_box(&blobs[0], page_height);
    for step in 1..=n {
        let i = if step == n { 0 } else { step };
        let at_first = i == 0;
        let blob = &blobs[i];
        if blob.joined_to_prev {
            continue;
        }
        let this_box = blob_box(blob, page_height);
        if (!at_first && this_box.left - joined_box.right < dm_gap) || blob.pre_chopped {
            joined_box = box_union(joined_box, &this_box); // Merge blobs.
        } else {
            let blob_width = joined_box.width();
            let width_units: i32 = if split_outsize {
                (((blob_width as f32 / initial_pitch) + 0.5).floor() as i32).max(1) - 1
            } else if ignore_outsize {
                let width = blob_width as f32 / initial_pitch;
                if width < 1.0 + params.words_default_fixed_limit as f32
                    && width > 1.0 - params.words_default_fixed_limit as f32
                {
                    0
                } else {
                    -1
                }
            } else {
                0 // Everything in.
            };
            let x_centre =
                joined_box.left + (blob_width - (width_units as f32 * initial_pitch) as i32) / 2;
            if prev_valid && width_units >= 0 {
                gap_stats.add(joined_box.left - prev_right, 1);
                pitch_stats.add(x_centre - prev_centre, 1);
            }
            prev_centre = x_centre + (width_units as f32 * initial_pitch) as i32;
            prev_right = joined_box.right;
            prev_valid = ((this_box.left - joined_box.right) as f32) < min_space;
            prev_valid = prev_valid && width_units >= 0;
            joined_box = this_box;
        }
    }
    gap_stats.get_total() >= 3
}

/// `find_row_pitch` (topitch.cpp:759): try the row against a fixed pitch, with
/// and without the dot-matrix gap merging, and decide from which interquartile
/// range is tighter. Writes the row's fixed-pitch fields and the limits the
/// word cutter reads. False when there is not enough data (PITCH_DUNNO).
///
/// The C++ keeps updating `initial_pitch`/`min_space` inside the plain pass
/// although nothing reads them afterwards; the allow marks those same dead
/// stores, and the `pitch = 0.0` seed matches its read of the cleared stats
/// (ile of an empty histogram is the range minimum) when the plain pass failed
/// yet won the comparison.
#[allow(unused_assignments)]
pub fn find_row_pitch(
    row: &mut ToRow,
    maxwidth: i32,
    dm_gap: i32,
    block_xheight: f32,
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> bool {
    let mut gap_stats = Stats::new(0, maxwidth - 1);
    // centre-centre
    let mut pitch_stats = Stats::new(0, maxwidth - 1);

    row.fixed_pitch = 0.0;
    let mut initial_pitch = row.fp_space;
    if initial_pitch > row.xheight * (1.0 + params.words_default_fixed_limit as f32) {
        initial_pitch = row.xheight; // Keep the pitch decent.
    }
    let mut non_space = row.fp_nonsp;
    if non_space > initial_pitch {
        non_space = initial_pitch;
    }
    let mut min_space = (initial_pitch + non_space) / 2.0;

    // The dot-matrix pass.
    let (dm_gap_iqr, dm_pitch_iqr, dm_pitch) = if !count_pitch_stats(
        row,
        &mut gap_stats,
        &mut pitch_stats,
        initial_pitch,
        min_space,
        true,
        false,
        dm_gap,
        page_height,
        params,
    ) {
        (0.0001f64, f64::from(maxwidth) * 2.0, initial_pitch as f64)
    } else {
        (
            gap_stats.ile(0.75) - gap_stats.ile(0.25),
            pitch_stats.ile(0.75) - pitch_stats.ile(0.25),
            pitch_stats.ile(0.5),
        )
    };
    // The plain pass.
    let (mut gap_iqr, mut pitch_iqr, mut pitch);
    if !count_pitch_stats(
        row,
        &mut gap_stats,
        &mut pitch_stats,
        initial_pitch,
        min_space,
        true,
        false,
        0,
        page_height,
        params,
    ) {
        gap_iqr = 0.0001;
        pitch_iqr = f64::from(maxwidth) * 3.0;
        pitch = 0.0;
    } else {
        gap_iqr = gap_stats.ile(0.75) - gap_stats.ile(0.25);
        pitch_iqr = pitch_stats.ile(0.75) - pitch_stats.ile(0.25);
        initial_pitch = pitch_stats.ile(0.5) as f32;
        if min_space > initial_pitch
            && count_pitch_stats(
                row,
                &mut gap_stats,
                &mut pitch_stats,
                initial_pitch,
                initial_pitch,
                true,
                false,
                0,
                page_height,
                params,
            )
        {
            min_space = initial_pitch;
            gap_iqr = gap_stats.ile(0.75) - gap_stats.ile(0.25);
            pitch_iqr = pitch_stats.ile(0.75) - pitch_stats.ile(0.25);
            initial_pitch = pitch_stats.ile(0.5) as f32;
        }
        pitch = pitch_stats.ile(0.5);
    }

    if pitch_iqr > f64::from(maxwidth) && dm_pitch_iqr > f64::from(maxwidth) {
        row.pitch_decision = PitchType::Dunno;
        return false; // Insufficient data.
    }
    let mut used_dm_model = false;
    if (pitch_iqr * dm_gap_iqr) <= (dm_pitch_iqr * gap_iqr) {
        // The plain pass wins: re-read its stats (the revised run may have
        // replaced them).
        gap_iqr = gap_stats.ile(0.75) - gap_stats.ile(0.25);
        pitch_iqr = pitch_stats.ile(0.75) - pitch_stats.ile(0.25);
        pitch = pitch_stats.ile(0.5);
    } else {
        gap_iqr = dm_gap_iqr;
        pitch_iqr = dm_pitch_iqr;
        pitch = dm_pitch;
        used_dm_model = true;
    }
    if pitch_iqr < gap_iqr * params.fpiqr_ratio
        && pitch_iqr < f64::from(block_xheight) * params.max_pitch_iqr
        && pitch < f64::from(block_xheight) * params.words_default_maxspace
    {
        row.pitch_decision = PitchType::MaybeFixed;
    } else {
        row.pitch_decision = PitchType::MaybeProp;
    }
    row.fixed_pitch = pitch as f32;
    row.kern_size = gap_stats.ile(0.5) as f32;
    row.min_space = (row.fixed_pitch + non_space) as i32 / 2;
    if (row.min_space as f32) > row.fixed_pitch {
        row.min_space = row.fixed_pitch as i32;
    }
    row.max_nonspace = row.min_space;
    row.space_size = row.fixed_pitch;
    row.space_threshold = (row.max_nonspace + row.min_space) / 2;
    row.used_dm_model = used_dm_model;
    true
}

/// `compute_rows_pitch` (topitch.cpp:322): measure every row of the block —
/// build its vertical projection, take the initial gap estimates, then run the
/// fixed-pitch fit. A row whose fit leaves no pitch keeps the proportional
/// cluster estimates as its space and kern sizes; one that never got stats at
/// all is PITCH_DUNNO with pitch 0. Returns false, as the C++ does.
pub fn compute_rows_pitch(
    rows: &mut [ToRow],
    outlines: &[CBlob],
    page_height: i32,
    block_xheight: f32,
    params: &crate::textord::TextordParams,
) -> bool {
    for row in rows.iter_mut() {
        crate::textord::tospace::compute_vertical_projection(row, outlines, page_height);
        let maxwidth = (f64::from(row.xheight) * params.words_maxspace).ceil() as i32;
        if row_pitch_stats(row, maxwidth, params)
            && find_row_pitch(
                row,
                maxwidth,
                params.dotmatrix_gap + 1,
                block_xheight,
                page_height,
                params,
            )
        {
            if row.fixed_pitch == 0.0 {
                row.space_size = row.pr_space;
                row.kern_size = row.pr_nonsp;
            }
        } else {
            row.fixed_pitch = 0.0; // Insufficient data.
            row.pitch_decision = PitchType::Dunno;
        }
    }
    false
}

/// `textord_min_xheight` (makerow.cpp:70).
pub const TEXTORD_MIN_XHEIGHT: i32 = 10;
/// `textord_all_prop` (topitch.cpp:41) — off, so `fixed_pitch_row` runs the
/// dp fit rather than declaring every row proportional.
pub const TEXTORD_ALL_PROP: bool = false;

/// `fixed_pitch_row` (topitch.cpp:906): tune the row's fixed pitch with the dp
/// fit and grade the sync. `tune_row_pitch` writes the best pitch back into
/// the row's `fixed_pitch`, exactly as the C++'s reference parameter does, and
/// the cut positions land in the row's `char_cells`.
///
/// `textord_all_prop` is off and the port's blocks are text blocks, so the
/// always-proportional shortcut is dead; `pitsync_linear_version & 3` is 2, so
/// every `< 3` guard in the grading passes.
pub fn fixed_pitch_row(
    row: &mut ToRow,
    page_height: i32,
    block_index: i32,
    params: &crate::textord::TextordParams,
) -> bool {
    // The C++ clamps fp_nonsp into a `non_space` and passes it as tune_row_pitch's
    // space_size, which only the dead pre-v4 word loop reads; the port drops it.
    let _ = block_index; // textord_debug_block only feeds the debug print.
    let (pitch_sd, best_pitch, sp_sd, mid_cuts, cells) = tune_row_pitch(
        row,
        page_height,
        &row.projection,
        row.projection_left,
        row.projection_right,
        row.fixed_pitch,
        0,
        0,
        params.pitch_range,
        params,
    );
    row.fixed_pitch = best_pitch;
    row.char_cells = cells;
    let pitch_sd = pitch_sd as f32;
    let version = PITSYNC_LINEAR_VERSION & 3;
    if pitch_sd < params.words_pitchsd_threshold as f32 * row.fixed_pitch
        && (version < 3
            || (version >= 3
                && (row.used_dm_model || sp_sd > 20.0 || (pitch_sd == 0.0 && sp_sd > 10.0))))
    {
        if pitch_sd < params.words_def_fixed as f32 * row.fixed_pitch
            && !row.all_caps
            && (version < 3 || sp_sd > 20.0)
        {
            row.pitch_decision = PitchType::DefFixed;
        } else {
            row.pitch_decision = PitchType::MaybeFixed;
        }
    } else if version < 3
        || sp_sd > 20.0
        || mid_cuts > 0
        || pitch_sd >= params.words_pitchsd_threshold as f32 * row.fixed_pitch
    {
        if pitch_sd < params.words_def_prop as f32 * row.fixed_pitch {
            row.pitch_decision = PitchType::MaybeProp;
        } else {
            row.pitch_decision = PitchType::DefProp;
        }
    } else {
        row.pitch_decision = PitchType::Dunno;
    }
    true
}

/// `count_block_votes` (topitch.cpp:594): how many rows carry each decision.
fn count_block_votes(block: &ToBlock) -> [i32; 7] {
    let mut counts = [0i32; 7];
    for row in &block.rows {
        counts[row.pitch_decision as usize] += 1;
    }
    counts
}

/// `try_rows_fixed` (topitch.cpp:493): tune every row that has a pitch, then
/// vote the block's own decision from the row counts. Returns false, as the
/// C++ does. The vote indexes follow the C++'s PITCH_* order, which is the
/// port's PitchType declaration order.
pub fn try_rows_fixed(
    block: &mut ToBlock,
    page_height: i32,
    block_index: i32,
    params: &crate::textord::TextordParams,
) -> bool {
    for row in block.rows.iter_mut() {
        if row.fixed_pitch > 0.0
            && fixed_pitch_row(row, page_height, block_index, params)
            && row.fixed_pitch == 0.0
        {
            row.space_size = row.pr_space;
            row.kern_size = row.pr_nonsp;
        }
    }
    let [
        _dunno,
        def_fixed,
        maybe_fixed,
        def_prop,
        maybe_prop,
        corr_fixed,
        corr_prop,
    ] = count_block_votes(block);
    let _ = (corr_fixed, corr_prop);
    if def_fixed > def_prop * params.words_veto_power {
        block.pitch_decision = PitchType::DefFixed;
    } else if def_prop > def_fixed * params.words_veto_power {
        block.pitch_decision = PitchType::DefProp;
    } else if def_fixed > 0 || def_prop > 0 {
        block.pitch_decision = PitchType::Dunno;
    } else if maybe_fixed > maybe_prop * params.words_veto_power {
        block.pitch_decision = PitchType::MaybeFixed;
    } else if maybe_prop > maybe_fixed * params.words_veto_power {
        block.pitch_decision = PitchType::MaybeProp;
    } else {
        block.pitch_decision = PitchType::Dunno;
    }
    false
}

/// `compute_block_pitch` (topitch.cpp:286): the block's spacing defaults from
/// its x-height, then the per-row pitch measurement.
///
/// `find_repeated_chars` is not ported: the port never marks repeated-char
/// sets, so every row's `num_repeated_sets` stays 0 and the pass would find
/// nothing to extract.
pub fn compute_block_pitch(
    block: &mut ToBlock,
    outlines: &[CBlob],
    page_height: i32,
    block_index: i32,
    params: &crate::textord::TextordParams,
) {
    let _ = block_index;
    block.min_space = (f64::from(block.xheight) * params.words_default_minspace).floor() as i32;
    block.max_nonspace = (f64::from(block.xheight) * params.words_default_nonspace).ceil() as i32;
    block.fixed_pitch = 0.0;
    block.space_size = block.min_space as f32;
    block.kern_size = block.max_nonspace as f32;
    block.pr_nonsp = block.xheight * params.words_default_prop_nonspace as f32;
    block.pr_space = block.pr_nonsp * params.spacesize_ratioprop as f32;
    if !block.rows.is_empty() {
        assert!(block.xheight > 0.0);
        // Extract leader runs before the pitch statistics and word cut.
        for row in block.rows.iter_mut() {
            crate::textord::makerow::find_repeated_chars(row);
        }
        let xheight = block.xheight;
        compute_rows_pitch(&mut block.rows, outlines, page_height, xheight, params);
    }
}

/// `fix_row_pitch` (topitch.cpp:141): give the row its final decision by
/// voting among similar rows in its own block, then similar rows page-wide.
///
/// `block_target`/`row_target` are the C++'s 1-based indices of the row to
/// fix. A row not already definite votes and lands on CORR_FIXED (with the
/// pitch the winning stats' median) or CORR_PROP; then the final limits are
/// fixed up — the fixed branch derives the word-break limits from the pitch
/// and retunes through `tune_row_pitch` when it has no cells yet (whose result
/// writes back into `fixed_pitch`, exactly as the C++'s reference parameter
/// does), and every prop branch zeroes the pitch and clears the cells. The
/// port's blocks are all text blocks, so the poly-block skip is dead.
pub fn fix_row_pitch(
    blocks: &mut [ToBlock],
    block_target: i32,
    row_target: i32,
    page_height: i32,
    params: &crate::textord::TextordParams,
) {
    let bi = (block_target - 1) as usize;
    let ri = (row_target - 1) as usize;
    let (bad_decision, bad_xheight, bad_ascrise, bad_all_caps) = {
        let bad = &blocks[bi].rows[ri];
        (bad.pitch_decision, bad.xheight, bad.ascrise, bad.all_caps)
    };
    let maxwidth = (f64::from(bad_xheight) * params.words_maxspace).ceil() as i32;
    // The C++ sizes the histograms with set_range, which leaves them empty
    // when the row is tiny; one bucket keeps the port's indexing total and is
    // equally untouched (adds out of range are dropped, ile stays 0).
    let span = (maxwidth - 1).max(0);
    let mut block_votes = 0i32;
    let mut like_votes = 0i32;
    let mut other_votes = 0i32; // Read only by the debug print in the C++.
    let mut block_stats = Stats::new(0, span);
    let mut like_stats = Stats::new(0, span);

    if bad_decision != PitchType::DefFixed && bad_decision != PitchType::DefProp {
        for (index, block) in blocks.iter().enumerate() {
            let this_block = index as i32 + 1 == block_target;
            for row in &block.rows {
                let similar = if bad_all_caps {
                    let target = bad_xheight + bad_ascrise;
                    let other = row.xheight + row.ascrise;
                    other < target * (1.0 + params.pitch_rowsimilarity as f32)
                        && other > target * (1.0 - params.pitch_rowsimilarity as f32)
                } else {
                    row.xheight < bad_xheight * (1.0 + params.pitch_rowsimilarity as f32)
                        && row.xheight > bad_xheight * (1.0 - params.pitch_rowsimilarity as f32)
                };
                if similar {
                    if this_block {
                        match row.pitch_decision {
                            PitchType::DefFixed => {
                                block_votes += params.words_veto_power;
                                block_stats.add(row.fixed_pitch as i32, params.words_veto_power);
                            }
                            PitchType::MaybeFixed | PitchType::CorrFixed => {
                                block_votes += 1;
                                block_stats.add(row.fixed_pitch as i32, 1);
                            }
                            PitchType::DefProp => block_votes -= params.words_veto_power,
                            PitchType::MaybeProp | PitchType::CorrProp => block_votes -= 1,
                            PitchType::Dunno => {}
                        }
                    } else {
                        match row.pitch_decision {
                            PitchType::DefFixed => {
                                like_votes += params.words_veto_power;
                                like_stats.add(row.fixed_pitch as i32, params.words_veto_power);
                            }
                            PitchType::MaybeFixed | PitchType::CorrFixed => {
                                like_votes += 1;
                                like_stats.add(row.fixed_pitch as i32, 1);
                            }
                            PitchType::DefProp => like_votes -= params.words_veto_power,
                            PitchType::MaybeProp | PitchType::CorrProp => like_votes -= 1,
                            PitchType::Dunno => {}
                        }
                    }
                } else {
                    match row.pitch_decision {
                        PitchType::DefFixed => other_votes += params.words_veto_power,
                        PitchType::MaybeFixed | PitchType::CorrFixed => other_votes += 1,
                        PitchType::DefProp => other_votes -= params.words_veto_power,
                        PitchType::MaybeProp | PitchType::CorrProp => other_votes -= 1,
                        PitchType::Dunno => {}
                    }
                }
            }
        }
        let bad = &mut blocks[bi].rows[ri];
        if block_votes > params.words_veto_power {
            bad.fixed_pitch = block_stats.ile(0.5) as f32;
            bad.pitch_decision = PitchType::CorrFixed;
        } else if block_votes <= params.words_veto_power && like_votes > 0 {
            bad.fixed_pitch = like_stats.ile(0.5) as f32;
            bad.pitch_decision = PitchType::CorrFixed;
        } else {
            bad.pitch_decision = PitchType::CorrProp;
        }
    }
    let _ = other_votes;

    let bad = &mut blocks[bi].rows[ri];
    if bad.pitch_decision == PitchType::CorrFixed {
        if bad.fixed_pitch < params.min_xheight as f32 {
            if block_votes > 0 {
                bad.fixed_pitch = block_stats.ile(0.5) as f32;
            } else if block_votes == 0 && like_votes > 0 {
                bad.fixed_pitch = like_stats.ile(0.5) as f32;
            } else {
                bad.fixed_pitch = bad.xheight;
            }
        }
        if bad.fixed_pitch < params.min_xheight as f32 {
            bad.fixed_pitch = params.min_xheight as f32;
        }
        bad.kern_size = bad.fixed_pitch / 4.0;
        bad.min_space = (bad.fixed_pitch * 0.6) as i32;
        bad.max_nonspace = (bad.fixed_pitch * 0.4) as i32;
        bad.space_threshold = (bad.min_space + bad.max_nonspace) / 2;
        bad.space_size = bad.fixed_pitch;
        if bad.char_cells.is_empty() && !bad.blobs.is_empty() {
            // The C++ passes bad_row->fixed_pitch as tune_row_pitch's
            // reference in-parameter, so the tuned pitch lands back on the
            // row; its space_size argument -- (fixed_pitch + max_nonspace*3)/4
            // -- only feeds the dead pre-v4 word loop and is dropped.
            let row_ref = &blocks[bi].rows[ri];
            let (_pitch_sd, best_pitch, _sp_sd, _mid_cuts, cells) = tune_row_pitch(
                row_ref,
                page_height,
                &row_ref.projection,
                row_ref.projection_left,
                row_ref.projection_right,
                row_ref.fixed_pitch,
                0,
                0,
                params.pitch_range,
                params,
            );
            let bad = &mut blocks[bi].rows[ri];
            bad.fixed_pitch = best_pitch;
            bad.char_cells = cells;
        }
    } else if bad.pitch_decision == PitchType::CorrProp || bad.pitch_decision == PitchType::DefProp
    {
        bad.fixed_pitch = 0.0;
        bad.char_cells.clear();
    }
}

/// `compute_fixed_pitch` (topitch.cpp:75): measure every block's rows, vote
/// the block decisions, then give every row its final decision.
///
/// `try_doc_fixed` always returns false (topitch.cpp:484) and clears the only
/// state it touches on the way out, so the port goes straight to
/// `try_rows_fixed`, exactly as the C++'s `!` does.
pub fn compute_fixed_pitch(
    blocks: &mut [ToBlock],
    outlines: &[CBlob],
    page_height: i32,
    params: &crate::textord::TextordParams,
) {
    for (i, block) in blocks.iter_mut().enumerate() {
        compute_block_pitch(block, outlines, page_height, i as i32 + 1, params);
    }
    for (i, block) in blocks.iter_mut().enumerate() {
        try_rows_fixed(block, page_height, i as i32 + 1, params);
    }
    for block_target in 1..=blocks.len() {
        for row_target in 1..=blocks[block_target - 1].rows.len() {
            fix_row_pitch(
                blocks,
                block_target as i32,
                row_target as i32,
                page_height,
                params,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::makerow::BlobBox;

    /// Nine blobs in three groups of three — gaps 4 within words, 14 between —
    /// cluster to medians 4.5 and 14.5 after smoothing (three samples at 14
    /// interpolate to half a step, as in `row_words`). Both sit above the
    /// proportional non-space bar (0.25 x-heights), so the two lowest become
    /// the proportional pair; the fixed-pitch walk at 0.75 x-heights splits at
    /// the same point.
    #[test]
    fn row_pitch_stats_sorts_the_cluster_medians() {
        let mut row = ToRow {
            blobs: [0, 10, 20, 40, 50, 60, 80, 90, 100]
                .iter()
                .map(|&x| BlobBox::new(x, 0, 6, 10))
                .collect(),
            xheight: 10.0,
            ..Default::default()
        };
        let maxwidth = (f64::from(row.xheight) * 4.0).ceil() as i32;
        assert!(row_pitch_stats(
            &mut row,
            maxwidth,
            &crate::textord::TextordParams::default()
        ));
        assert_eq!(row.pr_nonsp, 4.5);
        assert_eq!(row.pr_space, 14.5);
        assert_eq!(row.fp_nonsp, 4.5);
        assert_eq!(row.fp_space, 14.5);
    }

    /// `words_default_minspace` / `words_default_nonspace` are read from the
    /// params when the block's initial limits are set.
    #[test]
    fn compute_block_pitch_reads_the_default_limits() {
        let mut block = ToBlock {
            xheight: 10.0,
            ..Default::default()
        };
        let p = crate::textord::TextordParams {
            words_default_minspace: 1.0,
            words_default_nonspace: 0.5,
            ..crate::textord::TextordParams::default()
        };
        compute_block_pitch(&mut block, &[], 100, 1, &p);
        assert_eq!(block.min_space, 10);
        assert_eq!(block.max_nonspace, 5);
    }

    /// A single blob has no gaps: no stats.
    #[test]
    fn a_row_with_one_blob_has_no_pitch_stats() {
        let mut row = ToRow {
            blobs: vec![BlobBox::new(0, 0, 6, 10)],
            xheight: 10.0,
            ..Default::default()
        };
        assert!(!row_pitch_stats(
            &mut row,
            40,
            &crate::textord::TextordParams::default()
        ));
    }
}
