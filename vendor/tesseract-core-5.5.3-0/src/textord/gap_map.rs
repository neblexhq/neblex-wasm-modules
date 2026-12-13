//! Port of textord/gap_map.{h,cpp}: `GAPMAP`, the quantised histogram of the
//! whitespace regions in a block.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::statistics::Stats;
use crate::textord::baselinespline::box_next;
use crate::textord::makerow::ToRow;

/// `gapmap_debug` (gap_map.cpp:17) — off in the port's pass.
pub const GAPMAP_DEBUG: bool = false;

/// `GAPMAP` (gap_map.h:18): a vertical projection of the wide gaps inside a
/// block's rows — one count per row that has a wide gap over that region.
///
/// Each bucket is about half an x-height wide, using the median x-height of the
/// rows. The block is treated as the rectangle the rows' extremes span, and only
/// gaps *within* a row are counted.
#[derive(Clone, Debug, Default)]
pub struct GapMap {
    /// The number of non-empty rows the map was built from.
    total_rows: i32,
    /// The rows' left and right extremes.
    min_left: i32,
    max_right: i32,
    /// Half the median x-height, rounded; 0 when the block is too small.
    bucket_size: i32,
    /// The empty counts, one per bucket.
    map: Vec<i32>,
    /// The highest defined bucket index.
    map_max: i32,
    /// Whether any bucket covers more than half the rows.
    any_tabs: bool,
}

impl GapMap {
    /// `GAPMAP::GAPMAP` (gap_map.cpp:36): build the map for the rows of one
    /// block.
    pub fn new(rows: &[ToRow], page_height: i32, params: &crate::textord::TextordParams) -> Self {
        let mut me = GapMap::default();

        // Find the left and right extremes and the bucket size.
        let mut xht_stats = Stats::new(0, 127);
        for row in rows {
            if row.blobs.is_empty() {
                continue;
            }
            me.total_rows += 1;
            xht_stats.add((row.xheight as f64 + 0.5).floor() as i32, 1);
            // `data()` and `data_relative(-1)`: the first blob's left and the
            // last blob's right.
            me.min_left = me.min_left.min(row.blobs[0].x);
            let last = &row.blobs[row.blobs.len() - 1];
            me.max_right = me.max_right.max(last.x + last.w);
        }
        if me.total_rows < 3 || me.min_left > me.max_right {
            me.bucket_size = 0;
            me.map_max = 0;
            me.total_rows = 0;
            me.min_left = 0;
            me.max_right = 0;
            return me;
        }
        me.bucket_size = ((xht_stats.median() + 0.5).floor() as i32) / 2;
        if me.bucket_size <= 0 {
            me.bucket_size = 0;
            me.map_max = 0;
            me.total_rows = 0;
            me.min_left = 0;
            me.max_right = 0;
            return me;
        }
        me.map_max = (me.max_right - me.min_left) / me.bucket_size;
        me.map = vec![0; me.map_max as usize + 1];

        for row in rows {
            if row.blobs.is_empty() {
                continue;
            }
            let mut cursor = 0usize;
            let mut prev_blob_box = box_next(&row.blobs, &mut cursor, page_height);
            if params.gapmap_use_ends {
                // Leading space.
                let gap_width = prev_blob_box.left - me.min_left;
                if f64::from(gap_width) > params.gapmap_big_gaps * f64::from(row.xheight)
                    && gap_width > 2
                {
                    let mut max_quantum = (prev_blob_box.left - me.min_left) / me.bucket_size;
                    if max_quantum > me.map_max {
                        max_quantum = me.map_max;
                    }
                    for i in 0..=max_quantum {
                        me.map[i as usize] += 1;
                    }
                }
            }
            // The row's cursor has come back round to its start when the next
            // box is the first one again.
            let start_left = prev_blob_box.left;
            loop {
                let blob_box = box_next(&row.blobs, &mut cursor, page_height);
                if blob_box.left == start_left {
                    break;
                }
                let gap_width = blob_box.left - prev_blob_box.right;
                if f64::from(gap_width) > params.gapmap_big_gaps * f64::from(row.xheight)
                    && gap_width > 2
                {
                    let min_quantum = (prev_blob_box.right - me.min_left) / me.bucket_size;
                    let mut max_quantum = (blob_box.left - me.min_left) / me.bucket_size;
                    if max_quantum > me.map_max {
                        max_quantum = me.map_max;
                    }
                    let lo = min_quantum.max(0);
                    for i in lo..=max_quantum {
                        me.map[i as usize] += 1;
                    }
                }
                prev_blob_box = blob_box;
            }
            if params.gapmap_use_ends {
                // Trailing space.
                let gap_width = me.max_right - prev_blob_box.right;
                if f64::from(gap_width) > params.gapmap_big_gaps * f64::from(row.xheight)
                    && gap_width > 2
                {
                    let min_quantum = ((prev_blob_box.right - me.min_left) / me.bucket_size).max(0);
                    for i in min_quantum..=me.map_max {
                        me.map[i as usize] += 1;
                    }
                }
            }
        }
        for i in 0..=me.map_max {
            if me.map[i as usize] > me.total_rows / 2 {
                let isolated = params.gapmap_no_isolated_quanta
                    && ((i == 0 && me.map[1] <= me.total_rows / 2)
                        || (i == me.map_max && me.map[i as usize - 1] <= me.total_rows / 2)
                        || (i > 0
                            && i < me.map_max
                            && me.map[i as usize - 1] <= me.total_rows / 2
                            && me.map[i as usize + 1] <= me.total_rows / 2));
                if isolated {
                    me.map[i as usize] = 0; // Prevent the isolated quantum.
                } else {
                    me.any_tabs = true;
                }
            }
        }
        me
    }

    /// `GAPMAP::table_gap` (gap_map.cpp:166): is there a bucket in the range
    /// where more than half the block's rows have a wide gap?
    pub fn table_gap(&self, left: i32, right: i32) -> bool {
        if !self.any_tabs {
            return false;
        }
        let min_quantum = ((left - self.min_left) / self.bucket_size).max(0);
        // The C++ clips here rather than at the bucket itself: a big blob
        // followed by a small one can push the index past `map_max`.
        let max_quantum = ((right - self.min_left) / self.bucket_size).min(self.map_max);
        for i in min_quantum..=max_quantum {
            if self.map[i as usize] > self.total_rows / 2 {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::makerow::{BlobBox, ToRow};

    fn row_with(blobs: Vec<BlobBox>, xheight: f32) -> ToRow {
        ToRow {
            blobs,
            xheight,
            ..Default::default()
        }
    }

    /// Three rows that each hold a well-separated pair of blobs, with the gap
    /// in the same place: the gap's buckets cover all three rows, so it is a
    /// table gap.
    #[test]
    fn a_gap_repeated_in_most_rows_is_a_table_gap() {
        let rows: Vec<ToRow> = (0..3)
            .map(|i| {
                row_with(
                    vec![
                        BlobBox::new(0, i * 20, 10, 10),
                        BlobBox::new(60, i * 20, 10, 10),
                    ],
                    10.0,
                )
            })
            .collect();
        let g = GapMap::new(&rows, 100, &crate::textord::TextordParams::default());
        assert_eq!(g.total_rows, 3);
        // The gap runs from x 10 to x 60: five x-heights wide, well over the
        // 1.75 multiplier.
        assert!(g.table_gap(10, 60), "the shared gap is a table gap");
        // x = 10 quantises into the gap's own first bucket, so a range that
        // reaches it answers true, as the C++ does. A range inside the blob
        // (buckets 0..1) does not.
        assert!(g.table_gap(0, 10), "x = 10 is the gap's first bucket");
        assert!(!g.table_gap(0, 8), "the blob's own span is not a gap");
    }

    /// A gap in only one of three rows is under half the rows, so no bucket
    /// covers a gap and no table is reported.
    #[test]
    fn a_gap_in_one_row_is_not_a_table_gap() {
        let rows = vec![
            row_with(
                vec![BlobBox::new(0, 0, 10, 10), BlobBox::new(60, 0, 10, 10)],
                10.0,
            ),
            row_with(vec![BlobBox::new(0, 20, 70, 10)], 10.0),
            row_with(vec![BlobBox::new(0, 40, 70, 10)], 10.0),
        ];
        let g = GapMap::new(&rows, 100, &crate::textord::TextordParams::default());
        assert_eq!(g.total_rows, 3);
        assert!(!g.table_gap(10, 60), "one row in three is not a majority");
    }

    /// Fewer than three rows cannot hold a table, and neither can a block whose
    /// rows all start and end at the same x.
    #[test]
    fn a_block_with_too_few_rows_has_no_table() {
        let rows = vec![
            row_with(vec![BlobBox::new(0, 0, 10, 10)], 10.0),
            row_with(vec![BlobBox::new(60, 20, 10, 10)], 10.0),
        ];
        let g = GapMap::new(&rows, 100, &crate::textord::TextordParams::default());
        assert_eq!(g.total_rows, 0, "two rows is too few");
        assert!(!g.table_gap(0, 100), "and nothing is a table gap");
    }

    /// `gapmap_big_gaps` decides which gaps are wide enough to count.
    #[test]
    fn big_gaps_parameter_decides_what_counts() {
        let rows: Vec<ToRow> = (0..3)
            .map(|i| {
                row_with(
                    vec![
                        BlobBox::new(0, i * 20, 10, 10),
                        BlobBox::new(20, i * 20, 10, 10),
                    ],
                    10.0,
                )
            })
            .collect();
        // The 10 px gap is below the default 1.75 x-height.
        let default = GapMap::new(&rows, 100, &crate::textord::TextordParams::default());
        assert!(!default.any_tabs);
        // A lower multiplier makes the same gap a table gap.
        let eager = crate::textord::TextordParams {
            gapmap_big_gaps: 0.5,
            ..Default::default()
        };
        let eager = GapMap::new(&rows, 100, &eager);
        assert!(eager.any_tabs);
    }

    /// `gapmap_use_ends` counts the space before the first blob of a row.
    #[test]
    fn use_ends_counts_the_leading_space() {
        let wide = |i: i32| {
            row_with(
                vec![
                    BlobBox::new(0, i * 20, 10, 10),
                    BlobBox::new(60, i * 20, 10, 10),
                ],
                10.0,
            )
        };
        let mut rows = vec![wide(0), wide(1), wide(2)];
        // Two rows start further right, so the block's `min_left` stays at 0
        // and those rows have a leading gap.
        rows[1].blobs[0].x = 50;
        rows[2].blobs[0].x = 50;
        let default = GapMap::new(&rows, 100, &crate::textord::TextordParams::default());
        assert!(!default.any_tabs, "leading gaps are ignored by default");
        let ends = crate::textord::TextordParams {
            gapmap_use_ends: true,
            ..Default::default()
        };
        let ends = GapMap::new(&rows, 100, &ends);
        assert!(ends.any_tabs, "the leading gap now counts");
    }
}
