//! Port of textord/colpartitionset.{h,cpp} — a candidate partitioning of the
//! page into columns, where each member `ColPartition` is one column.
//!
//! Ported here: the column list and its accessors, the box, `SpanningType`
//! (which classifies where a partition sits relative to the columns —
//! flowing, heading, pull-out or noise — and feeds
//! `ColPartition::PartitionType`), and the column-building half:
//! `improve_column_candidate`, coverage scoring and the column width/gap
//! accumulation. `ChangeWorkColumns` itself is reproduced inline in
//! [`super::colfind`]'s main loop.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::textord::blobgrid::GridBox;
use crate::textord::colpartition::{BlobRegionType, ColPartition, ColumnSpanningType};

/// colpartitionset.cpp:31 — minimum fraction of the resolution for a
/// partition between columns to count as noise rather than a pull-out.
const K_MIN_COLUMN_WIDTH: f64 = 2.0 / 3.0;

/// `ColPartitionSet` (colpartitionset.h:38) — the columns of one layout
/// candidate, left to right.
#[derive(Clone, Debug, Default)]
pub struct ColPartitionSet {
    /// The columns, ordered by `left_key` (`parts_`).
    parts: Vec<ColPartition>,
    /// The bounding box of the whole set.
    pub bbox: GridBox,
    /// `good_coverage_`/`bad_coverage_` — coverage by frequent-width columns
    /// and by everything else (see `ComputeCoverage`).
    pub good_coverage: i32,
    pub bad_coverage: i32,
    /// `good_column_count_` — accumulated by `ComputeCoverage`, which is a
    /// different measure from the `good_column_count` method below.
    pub coverage_good_column_count: i32,
}

impl ColPartitionSet {
    pub fn new() -> Self {
        ColPartitionSet {
            parts: Vec::new(),
            bbox: GridBox::empty(),
            good_coverage: 0,
            bad_coverage: 0,
            coverage_good_column_count: 0,
        }
    }

    /// `ColPartitionSet(ColPartition_LIST *partitions)`: insert the columns in
    /// key order, then compute the coverage.
    pub fn from_parts(parts: Vec<ColPartition>) -> Self {
        let mut set = ColPartitionSet::new();
        for p in parts {
            set.add_partition(p);
        }
        set.compute_coverage();
        set
    }

    /// `ColPartitionSet(ColPartition *partition)` — a single column.
    pub fn from_partition(partition: ColPartition) -> Self {
        ColPartitionSet::from_parts(vec![partition])
    }

    /// `GoodColumnCount` — the number of columns of good width, recomputed
    /// from the parts.
    pub fn good_column_count(&self) -> i32 {
        self.parts.iter().filter(|p| p.good_width).count() as i32
    }

    /// `ComputeCoverage` (colpartitionset.cpp): accumulate the good and bad
    /// coverage and the bounding box over the columns.
    pub fn compute_coverage(&mut self) {
        self.coverage_good_column_count = 0;
        self.good_coverage = 0;
        self.bad_coverage = 0;
        self.bbox = GridBox::empty();
        for p in self.parts.clone() {
            self.add_partition_coverage_and_box(&p);
        }
    }

    /// `AddPartitionCoverageAndBox`: one column's contribution. Good-width
    /// columns count double and add their width to the good coverage; for the
    /// rest, image/line blob types only count half a width, tabbed text
    /// columns raise the column count, and the width is bad coverage.
    pub fn add_partition_coverage_and_box(&mut self, part: &ColPartition) {
        self.bbox = self.bbox.union(&part.bbox);
        let mut coverage = part.column_width();
        if part.good_width {
            self.good_coverage += coverage;
            self.coverage_good_column_count += 2;
        } else {
            if part.blob_type() < crate::textord::colpartition::BlobRegionType::Unknown {
                coverage /= 2;
            }
            if part.good_column {
                self.coverage_good_column_count += 1;
            }
            self.bad_coverage += coverage;
        }
    }

    /// `Copy(good_only)` (colpartitionset.cpp): a copy holding the text
    /// columns, optionally only those of good width or tabbed, or None when
    /// nothing survives.
    pub fn copy(&self, good_only: bool) -> Option<ColPartitionSet> {
        let kept: Vec<ColPartition> = self
            .parts
            .iter()
            .filter(|p| p.is_text_blob_type() && (!good_only || p.good_width || p.good_column))
            .map(|p| p.shallow_copy())
            .collect();
        if kept.is_empty() {
            None
        } else {
            Some(ColPartitionSet::from_parts(kept))
        }
    }

    /// `LegalColumnCandidate` (colpartitionset.cpp): every text partition is
    /// individually legal, adjacent columns do not overlap, and at least one
    /// text partition exists.
    pub fn legal_column_candidate(&self) -> bool {
        if self.parts.is_empty() {
            return false;
        }
        let mut any_text_parts = false;
        let n = self.parts.len();
        for (i, part) in self.parts.iter().enumerate() {
            if part.is_text_blob_type() {
                if !part.is_legal() {
                    return false; // Individual partition is illegal.
                }
                any_text_parts = true;
            }
            if i + 1 < n {
                let next = &self.parts[i + 1];
                if next.box_left_key() < part.box_right_key() {
                    return false; // Adjacent columns overlap.
                }
            }
        }
        any_text_parts
    }

    /// `ColPartitionSet::ColumnContaining` (colpartitionset.cpp): the index
    /// of the column covering (x, y), if any.
    pub fn column_containing(&self, x: i32, y: i32) -> Option<usize> {
        self.parts.iter().position(|p| p.column_contains(x, y))
    }

    /// `CompatibleColumns` (colpartitionset.cpp): true when every text
    /// partition of `other` lies inside this set's columns, with a
    /// good-width partition confined to one column and no two good-width
    /// partitions sharing a column.
    ///
    /// `width_is_good` is the C++ `WidthCallback` (TabFind::WidthCB).
    pub fn compatible_columns(
        &self,
        other: &ColPartitionSet,
        width_is_good: &dyn Fn(i32) -> bool,
    ) -> bool {
        if other.parts.is_empty() {
            return true;
        }
        for (i, part) in other.parts.iter().enumerate() {
            if part.blob_type() < BlobRegionType::Unknown {
                continue; // Image partitions are irrelevant to compatibility.
            }
            let y = part.mid_y();
            let left = part.bbox.left;
            let right = part.bbox.right;
            let left_col = self.column_containing(left, y);
            let right_col = self.column_containing(right, y);
            let (Some(left_col), Some(right_col)) = (left_col, right_col) else {
                return false; // A partition edge lies outside all columns.
            };
            if right_col != left_col && width_is_good(right - left) {
                return false; // A good width must be in a single column.
            }
            // Look at the following text partition of the other set.
            for next_part in other.parts.iter().skip(i + 1) {
                if !next_part.is_text_blob_type() {
                    continue; // Non-text partitions are irrelevant.
                }
                let next_left = next_part.bbox.left;
                if next_left == right {
                    break; // They share an edge, so one must be a pull-out.
                }
                // Does the break between them fall inside one column?
                let next_left_col = self.column_containing(next_left, y);
                if Some(right_col) == next_left_col {
                    // A column break within a column: allowed for captions,
                    // pull-outs and broken text lines, but not when both
                    // partitions have a good width (a layout change).
                    if part.good_width && next_part.good_width {
                        return false;
                    }
                }
                break;
            }
        }
        true
    }

    /// `AddToColumnSetsIfUnique` (colpartitionset.cpp): insert into the
    /// candidate list — which is kept ordered with `good_coverage` first,
    /// then the coverage column count, then the bad coverage — unless a
    /// compatible set already represents this layout. Returns true when the
    /// set was inserted (the C++ deletes it otherwise).
    pub fn add_to_column_sets_if_unique(
        self,
        column_sets: &mut Vec<ColPartitionSet>,
        width_is_good: &dyn Fn(i32) -> bool,
    ) -> bool {
        if !self.legal_column_candidate() {
            return false; // Not a legal column candidate.
        }
        let mut i = 0;
        while i < column_sets.len() {
            let existing = &column_sets[i];
            let mut better = self.good_coverage > existing.good_coverage;
            if self.good_coverage == existing.good_coverage {
                better = self.coverage_good_column_count > existing.coverage_good_column_count;
                if self.coverage_good_column_count == existing.coverage_good_column_count {
                    better = self.bad_coverage > existing.bad_coverage;
                }
            }
            if better {
                // The new candidate is better, so keep it in front.
                column_sets.insert(i, self);
                return true;
            }
            if existing.compatible_columns(&self, width_is_good) {
                return false; // Duplicate layout.
            }
            i += 1;
        }
        column_sets.push(self);
        true
    }

    /// `ImproveColumnCandidate` (colpartitionset.cpp): try to improve this
    /// set's columns against the candidate sets in `src_sets` — adding
    /// non-overlapping partitions and expanding edges that leave the width
    /// goodness at least as good as it was. Recomputes the coverage.
    pub fn improve_column_candidate(
        &mut self,
        width_is_good: &dyn Fn(i32) -> bool,
        src_sets: &[ColPartitionSet],
    ) {
        if self.parts.is_empty() {
            return;
        }
        for column_set in src_sets {
            let mut prev_right = i32::MIN;
            let mut pi = 0usize;
            for col_part in column_set.parts.iter() {
                if col_part.blob_type() < BlobRegionType::Unknown {
                    continue; // Ignore image partitions.
                }
                let col_left = col_part.left_key;
                let col_right = col_part.right_key;
                // Sync pi so that the part matches this column partition.
                while pi + 1 < self.parts.len() && self.parts[pi].right_key < col_left {
                    prev_right = self.parts[pi].right_key;
                    pi += 1;
                }
                let mut part_left = self.parts[pi].left_key;
                let part_right = self.parts[pi].right_key;
                if part_right < col_left || col_right < part_left {
                    // No overlap, so this is a new partition.
                    self.insert_part(col_part.shallow_copy());
                    continue;
                }
                let part_width_ok = width_is_good(self.parts[pi].key_width(part_left, part_right));
                // Can the left edge be improved?
                if col_left < part_left && col_left > prev_right {
                    let col_box_left = col_part.box_left_key();
                    let tab_width_ok =
                        width_is_good(self.parts[pi].key_width(col_left, part_right));
                    let box_width_ok =
                        width_is_good(self.parts[pi].key_width(col_box_left, part_right));
                    if tab_width_ok || !part_width_ok {
                        let src = col_part.clone();
                        self.parts[pi].copy_left_tab(&src, false);
                        let g = width_is_good(self.parts[pi].column_width());
                        self.parts[pi].set_column_goodness(g);
                    } else if col_box_left < part_left && box_width_ok {
                        let src = col_part.clone();
                        self.parts[pi].copy_left_tab(&src, true);
                        let g = width_is_good(self.parts[pi].column_width());
                        self.parts[pi].set_column_goodness(g);
                    }
                    part_left = self.parts[pi].left_key;
                }
                // Can the right edge be improved?
                let next_is_clear =
                    pi + 1 >= self.parts.len() || self.parts[pi + 1].left_key > col_right;
                if col_right > part_right && next_is_clear {
                    let col_box_right = col_part.box_right_key();
                    let tab_width_ok =
                        width_is_good(self.parts[pi].key_width(part_left, col_right));
                    let box_width_ok =
                        width_is_good(self.parts[pi].key_width(part_left, col_box_right));
                    if tab_width_ok || !part_width_ok {
                        let src = col_part.clone();
                        self.parts[pi].copy_right_tab(&src, false);
                        let g = width_is_good(self.parts[pi].column_width());
                        self.parts[pi].set_column_goodness(g);
                    } else if col_box_right > part_right && (box_width_ok || !part_width_ok) {
                        let src = col_part.clone();
                        self.parts[pi].copy_right_tab(&src, true);
                        let g = width_is_good(self.parts[pi].column_width());
                        self.parts[pi].set_column_goodness(g);
                    }
                }
            }
        }
        self.compute_coverage();
    }

    /// `AddPartition`: insert keeping the box-left key order.
    fn insert_part(&mut self, part: ColPartition) {
        let key = part.box_left_key();
        let pos = self.parts.partition_point(|p| p.box_left_key() <= key);
        self.parts.insert(pos, part);
    }

    /// `UnmatchedWidth` (colpartitionset.cpp): the total width of the text
    /// blobs of `part_set` that fall outside this set's columns. Used as the
    /// cost of using one column layout over another.
    ///
    /// Faithfully follows the C++ as written: the per-blob loop takes the box
    /// from the *partition* iterator rather than the blob iterator, so every
    /// blob of a partition contributes the partition's own width whenever the
    /// partition's x-middle is outside the columns.
    pub fn unmatched_width(&self, part_set: &ColPartitionSet) -> i32 {
        let mut total_width = 0;
        for part in part_set.parts.iter() {
            if !part.is_text_blob_type() {
                continue; // Non-text is irrelevant to compatibility.
            }
            let y = part.mid_y();
            let boxed = part.bbox;
            // The whole blob is outside iff its x-middle is outside.
            let x = (boxed.left + boxed.right) / 2;
            if self.column_containing(x, y).is_none() {
                total_width += boxed.width() * part.boxes.len() as i32;
            }
        }
        total_width
    }

    /// `AccumulateColumnWidthsAndGaps` (colpartitionset.cpp): sum the column
    /// widths and the gaps between adjacent columns.
    pub fn accumulate_column_widths_and_gaps(
        &self,
        total_width: &mut i32,
        width_samples: &mut i32,
        total_gap: &mut i32,
        gap_samples: &mut i32,
    ) {
        for (i, part) in self.parts.iter().enumerate() {
            *total_width += part.column_width();
            *width_samples += 1;
            if i + 1 < self.parts.len() {
                let next_part = &self.parts[i + 1];
                let gap = part.key_width(part.right_key, next_part.left_key);
                *total_gap += gap;
                *gap_samples += 1;
            }
        }
    }

    /// `ColumnCount`.
    pub fn column_count(&self) -> usize {
        self.parts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn parts(&self) -> &[ColPartition] {
        &self.parts
    }

    /// `GetColumnByIndex`.
    pub fn column(&self, index: usize) -> Option<&ColPartition> {
        self.parts.get(index)
    }

    /// `AddPartition`: insert a column keeping the list ordered by
    /// `left_key`, and grow the bounding box.
    pub fn add_partition(&mut self, part: ColPartition) {
        self.bbox = self.bbox.union(&part.bbox);
        let key = part.box_left_key();
        let pos = self.parts.partition_point(|p| p.box_left_key() <= key);
        self.parts.insert(pos, part);
    }

    /// `SpanningType` (colpartitionset.cpp:461): where (left, right, y) sits
    /// relative to the columns, with the first/last column touched and the
    /// leftmost genuinely spanned column.
    ///
    /// Column indices are `2n + 1` for real columns and even values for the
    /// gaps between them, with 0 left of the leftmost column.
    #[allow(clippy::too_many_arguments)]
    pub fn spanning_type(
        &self,
        resolution: i32,
        left: i32,
        right: i32,
        height: i32,
        y: i32,
        left_margin: i32,
        right_margin: i32,
    ) -> (ColumnSpanningType, i32, i32, i32) {
        let mut first_col = -1i32;
        let mut last_col = -1i32;
        let mut first_spanned_col = -1i32;
        let mut margin_columns = 0i32;
        let mut col_index = 1i32;
        let n = self.parts.len();
        for (i, part) in self.parts.iter().enumerate() {
            let at_first = i == 0;
            let at_last = i + 1 == n;
            if part.column_contains(left, y) || (at_first && part.column_contains(left + height, y))
            {
                // In the default case first_col is set but first_spanned_col
                // stays -1, so a partition touching no column is tellable
                // apart from one starting inside a column.
                first_col = col_index;
                if part.column_contains(right, y)
                    || (at_last && part.column_contains(right - height, y))
                {
                    // Both ends within a single column.
                    last_col = col_index;
                    return (
                        ColumnSpanningType::Flowing,
                        first_col,
                        last_col,
                        first_spanned_col,
                    );
                }
                if left_margin <= part.left_at_y(y) {
                    // It completely spans this column.
                    first_spanned_col = col_index;
                    margin_columns = 1;
                }
            } else if part.column_contains(right, y)
                || (at_last && part.column_contains(right - height, y))
            {
                if first_col < 0 {
                    first_col = col_index - 1; // It started in between.
                }
                if right_margin >= part.right_at_y(y) {
                    if margin_columns == 0 {
                        first_spanned_col = col_index;
                    }
                    margin_columns += 1;
                }
                last_col = col_index;
                break;
            } else if left < part.left_at_y(y) && right > part.right_at_y(y) {
                // Neither end is contained, so it spans this column.
                if first_col < 0 {
                    first_col = col_index - 1;
                }
                if margin_columns == 0 {
                    first_spanned_col = col_index;
                }
                last_col = col_index;
            } else if right < part.left_at_y(y) {
                // Gone past the end.
                last_col = col_index - 1;
                if first_col < 0 {
                    first_col = col_index - 1;
                }
                break;
            }
            col_index += 2;
        }
        if first_col < 0 {
            first_col = col_index - 1; // The last in-between.
        }
        if last_col < 0 {
            last_col = col_index - 1;
        }
        debug_assert!(first_col >= 0 && last_col >= 0 && first_col <= last_col);
        if first_col == last_col
            && f64::from(right - left) < K_MIN_COLUMN_WIDTH * f64::from(resolution)
        {
            // Neither end was in a column and it spanned none, so it lies
            // entirely between columns: noise.
            (
                ColumnSpanningType::Noise,
                first_col,
                last_col,
                first_spanned_col,
            )
        } else if margin_columns <= 1 {
            // Exception for headings that stick outside single-column text.
            if margin_columns == 1 && n == 1 {
                return (
                    ColumnSpanningType::Heading,
                    first_col,
                    last_col,
                    first_spanned_col,
                );
            }
            // Left and right were not in the same column, but it does not
            // reach the start and end edges: a pull-out.
            (
                ColumnSpanningType::Pullout,
                first_col,
                last_col,
                first_spanned_col,
            )
        } else {
            // The margins reached the first and last columns: a heading.
            (
                ColumnSpanningType::Heading,
                first_col,
                last_col,
                first_spanned_col,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::colpartition::{BlobRegionType, PolyBlockType};

    /// A column spanning x in [left, right] over y in [bottom, top].
    fn column(left: i32, right: i32, bottom: i32, top: i32) -> ColPartition {
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.set_type(PolyBlockType::FlowingText);
        p.bbox = GridBox {
            left,
            bottom,
            right,
            top,
        };
        p.left_key = left;
        p.right_key = right;
        p
    }

    #[test]
    fn columns_are_kept_ordered_by_left_key() {
        let mut s = ColPartitionSet::new();
        s.add_partition(column(300, 350, 0, 100));
        s.add_partition(column(100, 150, 0, 100));
        s.add_partition(column(200, 250, 0, 100));
        assert_eq!(s.column_count(), 3);
        let keys: Vec<i32> = s.parts().iter().map(|p| p.left_key).collect();
        assert_eq!(keys, vec![100, 200, 300]);
        // The bounding box covers them all.
        assert_eq!(
            s.bbox,
            GridBox {
                left: 100,
                bottom: 0,
                right: 350,
                top: 100
            }
        );
    }

    #[test]
    fn flowing_when_both_ends_are_in_one_column() {
        let mut s = ColPartitionSet::new();
        s.add_partition(column(100, 200, 0, 100));
        s.add_partition(column(300, 400, 0, 100));
        // Both ends inside the first column.
        let (t, first, last, spanned) = s.spanning_type(300, 120, 180, 20, 50, 120, 180);
        assert_eq!(t, ColumnSpanningType::Flowing);
        assert_eq!((first, last, spanned), (1, 1, -1));
    }

    #[test]
    fn heading_when_the_margins_reach_the_outer_columns() {
        let mut s = ColPartitionSet::new();
        s.add_partition(column(100, 200, 0, 100));
        s.add_partition(column(300, 400, 0, 100));
        // The left end sits in column 1 with its margin on the column edge,
        // the right end in column 3 with its margin on that edge: the margins
        // reach two columns, which makes it a heading.
        let (t, first, last, spanned) = s.spanning_type(300, 150, 350, 20, 50, 100, 400);
        assert_eq!(t, ColumnSpanningType::Heading);
        assert_eq!((first, last, spanned), (1, 3, 1));
    }

    #[test]
    fn spanning_two_columns_without_reaching_the_edges_is_a_pullout() {
        let mut s = ColPartitionSet::new();
        s.add_partition(column(100, 200, 0, 100));
        s.add_partition(column(300, 400, 0, 100));
        // Spans from before the first column to past the last, but the
        // margins are outside the columns, so margin_columns stays 0.
        let (t, _first, _last, _spanned) = s.spanning_type(300, 50, 450, 20, 50, 50, 450);
        assert_eq!(t, ColumnSpanningType::Pullout);
    }

    #[test]
    fn pullout_when_it_touches_two_columns_without_reaching_the_edges() {
        let mut s = ColPartitionSet::new();
        s.add_partition(column(100, 200, 0, 100));
        s.add_partition(column(300, 400, 0, 100));
        // Touches column 1 and column 3 but its margins stay inside.
        let (t, first, last, _spanned) = s.spanning_type(300, 150, 350, 20, 50, 150, 350);
        assert_eq!(t, ColumnSpanningType::Pullout);
        assert_eq!((first, last), (1, 3));
    }

    #[test]
    fn noise_when_it_lies_entirely_between_columns() {
        let mut s = ColPartitionSet::new();
        s.add_partition(column(100, 200, 0, 100));
        s.add_partition(column(400, 500, 0, 100));
        // In the gap between the columns and narrower than the width limit:
        // 2/3 * 300 = 200 pixels.
        let (t, first, last, _spanned) = s.spanning_type(300, 220, 380, 20, 50, 220, 380);
        assert_eq!(t, ColumnSpanningType::Noise);
        assert_eq!(first, last, "an in-between span");
    }

    #[test]
    fn a_wide_span_in_the_gap_is_a_pullout_not_noise() {
        let mut s = ColPartitionSet::new();
        s.add_partition(column(100, 200, 0, 100));
        s.add_partition(column(700, 800, 0, 100));
        // 400 pixels wide > 2/3 * 300 = 200, so it is not noise.
        let (t, _first, _last, _spanned) = s.spanning_type(300, 220, 620, 20, 50, 220, 620);
        assert_ne!(t, ColumnSpanningType::Noise);
    }

    #[test]
    fn single_column_headings_stick_out() {
        let mut s = ColPartitionSet::new();
        s.add_partition(column(100, 200, 0, 100));
        // One margin column on a singleton set is a heading.
        let (t, _first, _last, _spanned) = s.spanning_type(300, 90, 300, 20, 50, 90, 300);
        assert_eq!(t, ColumnSpanningType::Heading);
    }

    #[test]
    fn legal_column_candidates_need_text_and_no_overlap() {
        // Two well-formed text columns.
        let mut s = ColPartitionSet::new();
        let mut c1 = column(100, 200, 0, 100);
        c1.set_left_margin(0);
        c1.set_right_margin(1000);
        let mut c2 = column(300, 400, 0, 100);
        c2.set_left_margin(0);
        c2.set_right_margin(1000);
        s.add_partition(c1);
        s.add_partition(c2);
        assert!(s.legal_column_candidate());

        // Overlapping adjacent columns are illegal.
        let mut overlap = ColPartitionSet::new();
        overlap.add_partition(column(100, 200, 0, 100));
        overlap.add_partition(column(150, 250, 0, 100));
        assert!(!overlap.legal_column_candidate());

        // An image-only set has no text parts.
        let mut images = ColPartitionSet::new();
        let mut img = column(100, 200, 0, 100);
        img.set_blob_type(BlobRegionType::RectImage);
        images.add_partition(img);
        assert!(!images.legal_column_candidate());

        // An empty set is not a candidate.
        assert!(!ColPartitionSet::new().legal_column_candidate());

        // A text column with margins inside its box fails the check.
        let mut bad = ColPartitionSet::new();
        let mut b = column(100, 200, 0, 100);
        b.set_left_margin(150);
        bad.add_partition(b);
        assert!(!bad.legal_column_candidate());
    }

    #[test]
    fn column_containing_finds_the_covering_column() {
        let mut s = ColPartitionSet::new();
        s.add_partition(column(100, 200, 0, 100));
        s.add_partition(column(300, 400, 0, 100));
        assert_eq!(s.column_containing(150, 50), Some(0));
        assert_eq!(s.column_containing(350, 50), Some(1));
        // In the gap between the columns, or outside them: nothing.
        assert_eq!(s.column_containing(250, 50), None);
        assert_eq!(s.column_containing(20, 50), None);
        // The one-pixel slack on each edge counts as inside.
        assert_eq!(s.column_containing(99, 50), Some(0));
        assert_eq!(s.column_containing(201, 50), Some(0));
    }

    #[test]
    fn add_to_column_sets_if_unique_orders_and_dedups() {
        let width_is_good = |_w: i32| false;
        // The first candidate goes in.
        let mut a = ColPartitionSet::from_parts(vec![column(100, 200, 0, 100)]);
        a.good_coverage = 100;
        let mut sets: Vec<ColPartitionSet> = Vec::new();
        assert!(a.add_to_column_sets_if_unique(&mut sets, &width_is_good));
        assert_eq!(sets.len(), 1);

        // A better candidate (higher good coverage is king) goes to the front.
        let mut better = ColPartitionSet::from_parts(vec![column(100, 200, 0, 100)]);
        better.good_coverage = 200;
        assert!(better.add_to_column_sets_if_unique(&mut sets, &width_is_good));
        assert_eq!(sets.len(), 2);
        assert_eq!(sets[0].good_coverage, 200);
        assert_eq!(sets[1].good_coverage, 100);

        // A compatible layout with lower coverage is a duplicate: dropped.
        // (Compatibility compares the candidate against each existing set.)
        let mut dup = ColPartitionSet::from_parts(vec![column(100, 200, 0, 100)]);
        dup.good_coverage = 50;
        assert!(!dup.add_to_column_sets_if_unique(&mut sets, &width_is_good));
        assert_eq!(sets.len(), 2);

        // An illegal candidate is refused whatever its coverage.
        let mut illegal = ColPartitionSet::from_parts(vec![{
            let mut c = column(100, 200, 0, 100);
            c.set_left_margin(150); // inside the box
            c
        }]);
        illegal.good_coverage = 999;
        assert!(!illegal.add_to_column_sets_if_unique(&mut sets, &width_is_good));
        assert_eq!(sets.len(), 2);
    }

    #[test]
    fn improve_adds_new_parts_and_expands_edges() {
        let yes = |_w: i32| true;

        // A non-overlapping column in the source becomes a new part.
        let mut target = ColPartitionSet::from_parts(vec![column(100, 200, 0, 100)]);
        let src = ColPartitionSet::from_parts(vec![column(300, 400, 0, 100)]);
        target.improve_column_candidate(&yes, std::slice::from_ref(&src));
        assert_eq!(target.column_count(), 2, "the new column was added");

        // An overlapping source column with a further-right tab expands the
        // right edge (the source's right key becomes the new key).
        let mut target = ColPartitionSet::from_parts(vec![column(100, 200, 0, 100)]);
        let src = ColPartitionSet::from_parts(vec![column(150, 350, 0, 100)]);
        target.improve_column_candidate(&yes, std::slice::from_ref(&src));
        assert_eq!(target.column_count(), 1, "no new column");
        assert_eq!(target.parts()[0].right_key, 350);

        // A width callback that only accepts the current (100 wide) column
        // refuses the expansion: the C++ expands when the new width is good
        // OR when the current width was already bad, and here it was good.
        let only_small = |w: i32| w <= 100;
        let mut target = ColPartitionSet::from_parts(vec![column(100, 200, 0, 100)]);
        let src = ColPartitionSet::from_parts(vec![column(150, 350, 0, 100)]);
        target.improve_column_candidate(&only_small, std::slice::from_ref(&src));
        assert_eq!(target.parts()[0].right_key, 200, "the edge stays put");
    }
}
