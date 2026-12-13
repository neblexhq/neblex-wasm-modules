//! Port of textord/wordseg.cpp and the `tovars.cpp` parameters the word
//! segmentation reads.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::statistics::Stats;
use crate::textord::makerow::ToRow;
use crate::textord::workingpartset::ToBlock;

/// `textord_force_make_prop_words` (wordseg.cpp:41) — off.
pub const TEXTORD_FORCE_MAKE_PROP_WORDS: bool = false;
/// `textord_chopper_test` (wordseg.cpp:42) — off.
pub const TEXTORD_CHOPPER_TEST: bool = false;
/// `textord_wordstats_smooth_factor` (tovars.cpp:31).
pub const TEXTORD_WORDSTATS_SMOOTH_FACTOR: f64 = 0.05;
/// `textord_words_maxspace` (tovars.cpp:32).
pub const TEXTORD_WORDS_MAXSPACE: f64 = 4.0;
/// `textord_words_default_maxspace` (tovars.cpp:33).
pub const TEXTORD_WORDS_DEFAULT_MAXSPACE: f64 = 3.5;
/// `textord_words_default_minspace` (tovars.cpp:34).
pub const TEXTORD_WORDS_DEFAULT_MINSPACE: f64 = 0.6;
/// `textord_words_min_minspace` (tovars.cpp:35).
pub const TEXTORD_WORDS_MIN_MINSPACE: f64 = 0.3;
/// `textord_words_default_nonspace` (tovars.cpp:36).
pub const TEXTORD_WORDS_DEFAULT_NONSPACE: f64 = 0.2;
/// `textord_dotmatrix_gap` (tovars.cpp:28) — the gap below which the pitch fit
/// merges blobs (the dot-matrix model).
pub const TEXTORD_DOTMATRIX_GAP: i32 = 3;
/// `textord_words_initial_lower` (tovars.cpp:37).
pub const TEXTORD_WORDS_INITIAL_LOWER: f64 = 0.25;
/// `textord_words_initial_upper` (tovars.cpp:38).
pub const TEXTORD_WORDS_INITIAL_UPPER: f64 = 0.15;
/// `textord_words_minlarge` (tovars.cpp:39).
pub const TEXTORD_WORDS_MINLARGE: f64 = 0.75;
/// `textord_words_pitchsd_threshold` (tovars.cpp:40).
pub const TEXTORD_WORDS_PITCHSD_THRESHOLD: f64 = 0.040;
/// `textord_words_def_fixed` (tovars.cpp:41).
pub const TEXTORD_WORDS_DEF_FIXED: f64 = 0.016;
/// `textord_words_def_prop` (tovars.cpp:42).
pub const TEXTORD_WORDS_DEF_PROP: f64 = 0.090;
/// `textord_words_veto_power` (tovars.cpp:43).
pub const TEXTORD_WORDS_VETO_POWER: i32 = 5;
/// `textord_pitch_rowsimilarity` (tovars.cpp:44).
pub const TEXTORD_PITCH_ROWSIMILARITY: f64 = 0.08;
/// `words_initial_lower` (tovars.cpp:46).
pub const WORDS_INITIAL_LOWER: f64 = 0.5;
/// `words_initial_upper` (tovars.cpp:47).
pub const WORDS_INITIAL_UPPER: f64 = 0.15;
/// `words_default_prop_nonspace` (tovars.cpp:48).
pub const WORDS_DEFAULT_PROP_NONSPACE: f64 = 0.25;
/// `words_default_fixed_space` (tovars.cpp:49).
pub const WORDS_DEFAULT_FIXED_SPACE: f64 = 0.75;
/// `words_default_fixed_limit` (tovars.cpp:50).
pub const WORDS_DEFAULT_FIXED_LIMIT: f64 = 0.6;
/// `textord_words_definite_spread` (tovars.cpp:51).
pub const TEXTORD_WORDS_DEFINITE_SPREAD: f64 = 0.30;
/// `textord_spacesize_ratioprop` (tovars.cpp:52).
pub const TEXTORD_SPACESIZE_RATIOPROP: f64 = 2.0;
/// `textord_fpiqr_ratio` (tovars.cpp:53).
pub const TEXTORD_FPIQR_RATIO: f64 = 1.5;
/// `textord_max_pitch_iqr` (tovars.cpp:54).
pub const TEXTORD_MAX_PITCH_IQR: f64 = 0.20;
/// `textord_pitch_range` (tovars.cpp:30).
pub const TEXTORD_PITCH_RANGE: i32 = 2;
/// `BLOCK_STATS_CLUSTERS` (wordseg.cpp:44).
pub const BLOCK_STATS_CLUSTERS: usize = 10;
/// `MAXSPACING` (ccstruct/ccstruct.h) — the widest spacing the gap histograms
/// cover.
pub const MAXSPACING: i32 = 128;

/// `set_row_spaces` (wordseg.cpp:128): for a proportional row, derive the
/// word-break limits from the proportional space and non-space sizes, spreading
/// them by `textord_words_definite_spread`.
///
/// A fixed-pitch row keeps whatever `compute_fixed_pitch` left on it.
pub fn set_row_spaces(rows: &mut [ToRow], params: &crate::textord::TextordParams) {
    for row in rows.iter_mut() {
        if row.fixed_pitch == 0.0 {
            let spread = (row.pr_space - row.pr_nonsp) * params.words_definite_spread as f32;
            row.min_space = (row.pr_space - spread).ceil() as i32;
            row.max_nonspace = (row.pr_nonsp + spread).floor() as i32;
            row.space_threshold = (row.max_nonspace + row.min_space) / 2;
            row.space_size = row.pr_space;
            row.kern_size = row.pr_nonsp;
        }
    }
}

/// `row_words` (wordseg.cpp:167): measure the row's word-break limits from a
/// clustering of its own inter-blob gaps.
///
/// The gap histogram is smoothed, then clustered between `xheight * 0.25` and
/// `xheight * 0.15` — the two clusters being the within-word and between-word
/// gaps. The wider one is the space, the narrower the non-space, and the limits
/// spread them by `textord_words_definite_spread`. Returns the number of
/// samples in the space cluster, 0 when the row gave no evidence.
///
/// `block_xheight` is the block's fitted x-height, which the C++ reads off the
/// `TO_BLOCK`; `maxwidth` caps a gap that can be believed.
pub fn row_words(
    row: &mut ToRow,
    block_xheight: f32,
    maxwidth: i32,
    params: &crate::textord::TextordParams,
) -> i32 {
    let mut gap_stats = Stats::new(0, maxwidth - 1);
    let smooth_factor = (f64::from(block_xheight) * TEXTORD_WORDSTATS_SMOOTH_FACTOR + 1.5) as i32;

    // The C++ first adds every blob's width to `gap_stats` and then clears it,
    // which leaves the histogram empty — the loop only existed to fit the
    // histogram's range, and `Stats::new` already does that.
    let mut prev_valid = false;
    let mut prev_x = i32::MIN; // -INT32_MAX in the C++.
    for blob in &row.blobs {
        if !blob.joined_to_prev {
            let left = blob.x;
            if prev_valid && left - prev_x < maxwidth {
                gap_stats.add(left - prev_x, 1);
            }
            prev_valid = true;
            prev_x = blob.x + blob.w;
        }
    }
    if gap_stats.get_total() == 0 {
        row.min_space = 0; // No evidence.
        row.max_nonspace = 0;
        return 0;
    }
    gap_stats.smooth(smooth_factor);
    let mut lower = row.xheight * params.words_initial_lower as f32;
    let mut upper = row.xheight * params.words_initial_upper as f32;
    // The C++ default-constructs these with no range; `cluster` gives each one
    // its range as it seeds it.
    let mut cluster_stats = [
        Stats::new(0, 0),
        Stats::new(0, 0),
        Stats::new(0, 0),
        Stats::new(0, 0),
    ];
    let ratio = TEXTORD_SPACESIZE_RATIOPROP as f32;
    let mut cluster_count = gap_stats.cluster(lower, upper, ratio, 3, &mut cluster_stats);
    while cluster_count < 2 && lower.ceil() < upper.floor() {
        // Shrink the gap. The second assignment reads the upper just updated.
        upper = (upper * 3.0 + lower) / 4.0;
        lower = (lower * 3.0 + upper) / 4.0;
        cluster_count = gap_stats.cluster(lower, upper, ratio, 3, &mut cluster_stats);
    }
    if cluster_count < 2 {
        row.min_space = 0; // No evidence.
        row.max_nonspace = 0;
        return 0;
    }
    let mut gaps = [0f32; 3];
    for (gap_index, gap) in gaps.iter_mut().enumerate().take(cluster_count as usize) {
        *gap = cluster_stats[gap_index + 1].ile(0.5) as f32;
    }
    let min_minspace = block_xheight * TEXTORD_WORDS_MIN_MINSPACE as f32;
    if cluster_count > 2 {
        lower = gaps[0];
        if gaps[1] > lower {
            upper = gaps[1]; // Prefer the most frequent.
            if upper < min_minspace && gaps[2] > gaps[1] {
                upper = gaps[2];
            }
        } else if gaps[2] > lower && gaps[2] >= min_minspace {
            upper = gaps[2];
        } else if lower >= min_minspace {
            upper = lower; // Not nice: swap the pair.
            lower = gaps[1];
        } else {
            row.min_space = 0; // No evidence.
            row.max_nonspace = 0;
            return 0;
        }
    } else if gaps[1] < gaps[0] {
        lower = gaps[1];
        upper = gaps[0];
    } else {
        upper = gaps[1];
        lower = gaps[0];
    }
    if upper < min_minspace {
        row.min_space = 0; // No evidence.
        row.max_nonspace = 0;
        return 0;
    }
    let spread = params.words_definite_spread as f32;
    row.min_space = (upper - (upper - lower) * spread).ceil() as i32;
    row.max_nonspace = (lower + (upper - lower) * spread).floor() as i32;
    row.space_threshold = (row.max_nonspace + row.min_space) / 2;
    row.space_size = upper;
    row.kern_size = lower;
    cluster_stats[2].get_total()
}

/// `row_words2` (wordseg.cpp:319): measure the row's word-break limits from its
/// gaps, this time against the *block's* defaults.
///
/// Only gaps following a blob at least `block.pr_space` wide are believed at
/// first (`textord_words_minlarge` of the gaps must be valid); otherwise the
/// histogram is rebuilt from every gap. The clustering repeats until it stops
/// finding clusters (`BLOCK_STATS_CLUSTERS` at most), and the first cluster at
/// or below the block's `max_nonspace` is the non-space, the first above it the
/// space — falling back to the block's own `pr_nonsp`/`pr_space`. Returns 1, or
/// 0 when the row gave no evidence and the limits were zeroed.
pub fn row_words2(
    block: &ToBlock,
    row: &mut ToRow,
    maxwidth: i32,
    params: &crate::textord::TextordParams,
) -> i32 {
    let mut gap_stats = Stats::new(0, maxwidth - 1);
    let smooth_factor = (f64::from(block.xheight) * TEXTORD_WORDSTATS_SMOOTH_FACTOR + 1.5) as i32;
    // The minimum blob width a gap between believable blobs must follow.
    let min_width = block.pr_space as i32;

    let mut prev_valid = false;
    let mut prev_x = -i16::MAX as i32;
    let mut total_count = 0i32;
    for blob in &row.blobs {
        if !blob.joined_to_prev {
            let this_valid = blob.w >= min_width;
            if this_valid && prev_valid && blob.x - prev_x < maxwidth {
                gap_stats.add(blob.x - prev_x, 1);
            }
            total_count += 1; // Count possibles.
            prev_x = blob.x + blob.w;
            prev_valid = this_valid;
        }
    }
    let valid_count = gap_stats.get_total();
    if (valid_count as f64) < total_count as f64 * params.words_minlarge {
        // Too few believable gaps: start again from every gap. The first blob's
        // left minus -32767 is never below maxwidth, so it adds nothing.
        gap_stats.clear();
        prev_x = -i16::MAX as i32;
        for blob in &row.blobs {
            if !blob.joined_to_prev {
                if blob.x - prev_x < maxwidth {
                    gap_stats.add(blob.x - prev_x, 1);
                }
                prev_x = blob.x + blob.w;
            }
        }
    }
    if gap_stats.get_total() == 0 {
        row.min_space = 0; // No evidence.
        row.max_nonspace = 0;
        return 0;
    }

    let mut lower = block.xheight * params.block_words_initial_lower as f32;
    let mut upper = block.xheight * params.block_words_initial_upper as f32;
    gap_stats.smooth(smooth_factor);
    let mut cluster_stats: Vec<Stats> = (0..=BLOCK_STATS_CLUSTERS)
        .map(|_| Stats::new(0, 0))
        .collect();
    let ratio = TEXTORD_SPACESIZE_RATIOPROP as f32;
    let max_clusters = BLOCK_STATS_CLUSTERS as i32;
    // One iteration per call; repeat while the clustering keeps growing.
    let mut cluster_count = 0i32;
    loop {
        let prev_count = cluster_count;
        cluster_count = gap_stats.cluster(lower, upper, ratio, max_clusters, &mut cluster_stats);
        if !(cluster_count > prev_count && cluster_count < max_clusters) {
            break;
        }
    }
    if cluster_count < 1 {
        row.min_space = 0;
        row.max_nonspace = 0;
        return 0;
    }
    // The clusters' medians.
    let gaps: Vec<f32> = (0..cluster_count)
        .map(|i| cluster_stats[(i + 1) as usize].ile(0.5) as f32)
        .collect();

    // Try to find proportional non-space and space for the row: the most
    // frequent cluster below the block's non-space, then the most frequent
    // above it.
    let mut gap_index = 0usize;
    while gap_index < gaps.len() && gaps[gap_index] > block.max_nonspace as f32 {
        gap_index += 1;
    }
    lower = if gap_index < gaps.len() {
        gaps[gap_index] // Most frequent below.
    } else {
        block.pr_nonsp
    };
    let mut gap_index = 0usize;
    while gap_index < gaps.len() && gaps[gap_index] <= block.max_nonspace as f32 {
        gap_index += 1;
    }
    upper = if gap_index < gaps.len() {
        gaps[gap_index] // Most frequent above.
    } else {
        block.pr_space
    };

    let spread = params.words_definite_spread as f32;
    row.min_space = (upper - (upper - lower) * spread).ceil() as i32;
    row.max_nonspace = (lower + (upper - lower) * spread).floor() as i32;
    row.space_threshold = (row.max_nonspace + row.min_space) / 2;
    row.space_size = upper;
    row.kern_size = lower;
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::makerow::BlobBox;

    /// Nine blobs in three groups of three: within a group the gaps are 4 px,
    /// between groups 14 px. The two clusters are therefore 4.5 and 14.5, and
    /// the row's limits come out of those.
    #[test]
    fn row_words_splits_the_two_gap_clusters() {
        let mut blobs = Vec::new();
        for x in [0, 10, 20, 40, 50, 60, 80, 90, 100] {
            blobs.push(BlobBox::new(x, 0, 6, 10));
        }
        let mut row = ToRow {
            blobs,
            xheight: 10.0,
            ..Default::default()
        };
        let total = row_words(
            &mut row,
            10.0,
            128,
            &crate::textord::TextordParams::default(),
        );
        // The space cluster holds the three 14 px gaps, smoothed.
        assert_eq!(total, 8);
        // spread = (14.5 - 4.5) * 0.30 = 3.0 -> [ceil(11.5), floor(7.5)].
        assert_eq!(row.min_space, 12);
        assert_eq!(row.max_nonspace, 7);
        assert_eq!(row.space_threshold, 9);
        assert_eq!(row.space_size, 14.5);
        assert_eq!(row.kern_size, 4.5);
    }

    /// A row whose gaps are all the same gives one cluster, so the C++ reports
    /// no evidence and zeroes the limits.
    #[test]
    fn row_words_without_two_clusters_reports_no_evidence() {
        let mut blobs = Vec::new();
        for x in [0, 12, 24, 36, 48, 60] {
            blobs.push(BlobBox::new(x, 0, 6, 10));
        }
        let mut row = ToRow {
            blobs,
            xheight: 10.0,
            min_space: 5,
            max_nonspace: 5,
            ..Default::default()
        };
        assert_eq!(
            row_words(
                &mut row,
                10.0,
                128,
                &crate::textord::TextordParams::default()
            ),
            0
        );
        assert_eq!(row.min_space, 0);
        assert_eq!(row.max_nonspace, 0);
    }

    /// A proportional row's limits spread the space and non-space sizes apart by
    /// the definite-spread fraction of their difference.
    #[test]
    fn a_proportional_row_gets_spread_limits() {
        let mut rows = vec![ToRow {
            pr_nonsp: 10.0,
            pr_space: 20.0,
            ..Default::default()
        }];
        set_row_spaces(&mut rows, &crate::textord::TextordParams::default());
        // spread = (20 - 10) * 0.30 = 3, so [17, 13].
        assert_eq!(rows[0].min_space, 17);
        assert_eq!(rows[0].max_nonspace, 13);
        assert_eq!(rows[0].space_threshold, 15);
        assert_eq!(rows[0].space_size, 20.0);
        assert_eq!(rows[0].kern_size, 10.0);
    }

    /// The definite-spread fraction is read from the params, not a constant.
    #[test]
    fn definite_spread_changes_the_limits() {
        let mut rows = vec![ToRow {
            pr_nonsp: 10.0,
            pr_space: 20.0,
            ..Default::default()
        }];
        let params = crate::textord::TextordParams {
            words_definite_spread: 0.5,
            ..Default::default()
        };
        set_row_spaces(&mut rows, &params);
        assert_eq!(rows[0].min_space, 15);
        assert_eq!(rows[0].max_nonspace, 15);
        assert_eq!(rows[0].space_threshold, 15);
    }

    /// `row_words` spreads the measured clusters by the same parameter.
    #[test]
    fn row_words_uses_the_definite_spread_parameter() {
        let mut blobs = Vec::new();
        for x in [0, 10, 20, 40, 50, 60, 80, 90, 100] {
            blobs.push(BlobBox::new(x, 0, 6, 10));
        }
        let mut row = ToRow {
            blobs,
            xheight: 10.0,
            ..Default::default()
        };
        let params = crate::textord::TextordParams {
            words_definite_spread: 0.5,
            ..Default::default()
        };
        assert_eq!(row_words(&mut row, 10.0, 128, &params), 8);
        // (14.5 - 4.5) * 0.5 = 5 -> [ceil(9.5), floor(9.5)].
        assert_eq!(row.min_space, 10);
        assert_eq!(row.max_nonspace, 9);
    }

    /// A fixed-pitch row is left alone: its limits come from the pitch model.
    #[test]
    fn a_fixed_pitch_row_is_left_alone() {
        let mut rows = vec![ToRow {
            pr_nonsp: 10.0,
            pr_space: 20.0,
            fixed_pitch: 12.0,
            min_space: 1,
            max_nonspace: 2,
            ..Default::default()
        }];
        set_row_spaces(&mut rows, &crate::textord::TextordParams::default());
        assert_eq!(rows[0].min_space, 1, "unchanged");
        assert_eq!(rows[0].max_nonspace, 2, "unchanged");
    }
}
