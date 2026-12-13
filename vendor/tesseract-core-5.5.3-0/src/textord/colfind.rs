//! Port of textord/colfind.{h,cpp} — the column finder.
//!
//! Ported here: the `SetPartitionTypes` pass the layout analysis ends with,
//! which resolves every partition's block type from the column set of its
//! grid row. `FindBlocks`/`DetectColumns`, `MakeColumns` and the
//! split/merge/margin passes follow.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::statistics::Stats;
use crate::textord::blobgrid::BlobGrid;
use crate::textord::blobgrid::GridBase;
use crate::textord::blobgrid::GridBox;
use crate::textord::blobgrid::GridSearch;
use crate::textord::colpartition::{BlobRegionType, ColPartition, PartBlob, PolyBlockType};
use crate::textord::colpartitiongrid::ColPartitionGrid;
use crate::textord::colpartitionset::ColPartitionSet;
use crate::textord::tabvector::TabVector;

/// `BoxFromHLine` (colfind.cpp:1223): the box around a horizontal line, one
/// mean width thick.
fn box_from_h_line(hline: &TabVector) -> GridBox {
    let mut top = hline.startpt.1.max(hline.endpt.1);
    let mut bottom = hline.startpt.1.min(hline.endpt.1);
    top += hline.mean_width;
    if top == bottom {
        if bottom > 0 {
            bottom -= 1;
        } else {
            top += 1;
        }
    }
    GridBox {
        left: hline.startpt.0,
        bottom,
        right: hline.endpt.0,
        top,
    }
}

/// `ColumnFinder` (colfind.h) — the state the layout analysis works on.
/// `ReleaseAllBlobsAndDeleteUnused` (colfind.cpp:949): take every blob off
/// the list; the ones a partition owns live on (the partitions pass them to
/// the output blocks) and the rest are dropped. Returns the survivors.
pub fn release_all_blobs_and_delete_unused(blobs: &[PartBlob], order: &[usize]) -> Vec<usize> {
    order
        .iter()
        .copied()
        .filter(|&b| blobs[b].owner.is_some())
        .collect()
}

/// `ColumnFinder::ReleaseBlobsAndCleanupUnused` (colfind.cpp:961): hoover up
/// the unowned blobs of every list of the block, releasing the rest so the
/// ColPartitions own what is left. `lists` are the block's blob lists in the
/// C++ order (normal, small, noise, large) plus the image list. Returns the
/// survivors of each list.
pub fn release_blobs_and_cleanup_unused(blobs: &[PartBlob], lists: &[&[usize]]) -> Vec<Vec<usize>> {
    lists
        .iter()
        .map(|order| release_all_blobs_and_delete_unused(blobs, order))
        .collect()
}

/// `ColPartition::AddToWorkingSet` (colpartition.cpp:1411): give the partition
/// its working set — its upper partner's when that has one, otherwise the
/// set of the column its left edge falls in, scooping up the sets between
/// its first and last column for a spanning block.
#[allow(clippy::too_many_arguments)]
pub fn add_to_working_set(
    part_idx: usize,
    parts: &mut [ColPartition],
    work_sets: &mut [crate::textord::workingpartset::WorkingPartSet],
    blobs: &[PartBlob],
    bleft: (i32, i32),
    tright: (i32, i32),
    resolution: i32,
    good_parts: &mut Vec<usize>,
) {
    if parts[part_idx].block_owned {
        return; // Done it already.
    }
    parts[part_idx].block_owned = true;
    // An upper partner's working set is used directly.
    let partner = parts[part_idx].singleton_partner(true);
    if let Some(p) = partner {
        if let Some(ws) = parts[p].working_set {
            parts[part_idx].working_set = Some(ws);
            let partners: Vec<Option<usize>> =
                parts.iter().map(|q| q.singleton_partner(false)).collect();
            work_sets[ws].add_partition(part_idx, &|q, _upper| partners[q]);
            return;
        }
    }
    // The column the left edge fits in.
    let first = parts[part_idx].first_column;
    let last = parts[part_idx].last_column;
    let is_pullout = parts[part_idx].is_pullout_type();
    if first < 0 || first as usize >= work_sets.len() {
        return;
    }
    let target = first as usize;
    if last != first && !is_pullout {
        // Scoop up the blocks between here and the last column.
        let mut ended: Vec<crate::textord::workingpartset::Block> = Vec::new();
        let mut ended_to: Vec<crate::textord::workingpartset::ToBlock> = Vec::new();
        let mut i = target;
        while i <= last as usize {
            if i >= work_sets.len() {
                break;
            }
            let (mut b, mut t) = work_sets[i]
                .extract_completed_blocks(bleft, tright, resolution, parts, blobs, good_parts);
            ended.append(&mut b);
            ended_to.append(&mut t);
            i += 1;
        }
        work_sets[target].insert_completed_blocks(ended, ended_to);
    }
    parts[part_idx].working_set = Some(target);
    let partners: Vec<Option<usize>> = parts.iter().map(|q| q.singleton_partner(false)).collect();
    work_sets[target].add_partition(part_idx, &|q, _upper| partners[q]);
}

/// `ColumnFinder::EmptyTempPartList` (colfind.cpp:1421): hand every
/// partition of the temp list to its working set, in order.
pub fn empty_temp_part_list(
    finder: &mut ColFinder,
    temp_list: &mut Vec<usize>,
    work_set: &mut [crate::textord::workingpartset::WorkingPartSet],
    parts: &mut [ColPartition],
    blobs: &[PartBlob],
    good_parts: &mut Vec<usize>,
) {
    let (bleft, tright) = (finder.part_grid.base.bleft, finder.part_grid.base.tright);
    while !temp_list.is_empty() {
        let part = temp_list.remove(0);
        add_to_working_set(
            part,
            parts,
            work_set,
            blobs,
            bleft,
            tright,
            finder.resolution,
            good_parts,
        );
    }
}

/// `ColumnFinder::TransformToBlocks` (colfind.cpp:1430): walk the grid from
/// the top, bucket each grid row's partitions in reading order, hand them to
/// the working sets of their columns — changing the column groups when the
/// row's column set changes — and finally extract the blocks.
pub fn transform_to_blocks(
    finder: &mut ColFinder,
    parts: &mut [ColPartition],
    blobs: &[PartBlob],
) -> (
    Vec<crate::textord::workingpartset::Block>,
    Vec<crate::textord::workingpartset::ToBlock>,
) {
    let (bleft, tright) = (finder.part_grid.base.bleft, finder.part_grid.base.tright);
    let resolution = finder.resolution;
    let mut work_set: Vec<crate::textord::workingpartset::WorkingPartSet> = Vec::new();
    let mut temp_part_list: Vec<usize> = Vec::new();
    let mut good_parts: Vec<usize> = Vec::new();
    let mut noise_parts: Vec<usize> = Vec::new();
    let mut prev_grid_y = -1;
    // `gsearch.StartFullSearch()` / `NextFullSearch()` (bbgrid.h:685-715):
    // rows from the top down, columns left to right, each partition only at
    // the cell its (left, bottom) corner falls in and only while it is still
    // registered there; `GridY()` is that cell's row. Walking the arena by
    // index instead re-emitted partitions a merge had absorbed (duplicated
    // paragraphs in PSM 3) and read the page out of order.
    let order: Vec<(usize, i32)> = {
        let g = &finder.part_grid;
        let (gw, gh) = (g.base.gridwidth, g.base.gridheight);
        let mut by_cell: Vec<Vec<usize>> = vec![Vec::new(); (gw * gh).max(0) as usize];
        for (idx, p) in parts.iter().enumerate() {
            let (gx, gy) = g.base.grid_coords(p.bbox.left, p.bbox.bottom);
            if !g.cell(&gx, &gy).contains(&idx) {
                continue;
            }
            by_cell[g.base.cell_index(gx, gy)].push(idx);
        }
        let mut order = Vec::new();
        for gy in (0..gh).rev() {
            for gx in 0..gw {
                let ci = g.base.cell_index(gx, gy);
                let mut cell = std::mem::take(&mut by_cell[ci]);
                cell.sort_by_key(|&i| parts[i].bbox.left);
                order.extend(cell.into_iter().map(|i| (i, gy)));
            }
        }
        order
    };
    for (idx, grid_y) in order {
        let (box_type, is_noise) = {
            let p = &parts[idx];
            (p.box_type(), p.box_type() == PolyBlockType::Noise)
        };
        if grid_y != prev_grid_y {
            empty_temp_part_list(
                finder,
                &mut temp_part_list,
                &mut work_set,
                parts,
                blobs,
                &mut good_parts,
            );
            prev_grid_y = grid_y;
        }
        // Change the column groups when the row's column set changes.
        //
        // The C++'s ColPartitionSet::ChangeWorkColumns builds two working sets
        // per column — the column itself and the gap between it and its
        // neighbour — and addresses them by that index, where the odd ones are
        // the real columns (a two-column page uses 1 and 3). Sizing the list to
        // the column count instead leaves the right-hand column's index out of
        // range, and the partition is dropped with it.
        if let Some(cs) = finder
            .best_columns
            .get(grid_y as usize)
            .and_then(|c| c.as_ref())
        {
            let want = 2 * cs.column_count();
            if want != work_set.len() {
                work_set.resize_with(want, crate::textord::workingpartset::WorkingPartSet::new);
            }
        }
        let _ = box_type;
        if is_noise {
            noise_parts.push(idx);
        } else {
            crate::textord::workingpartset::add_to_temp_part_list(&mut temp_part_list, parts, idx);
        }
    }
    empty_temp_part_list(
        finder,
        &mut temp_part_list,
        &mut work_set,
        parts,
        blobs,
        &mut good_parts,
    );
    // Finish the working sets and collect the blocks.
    let mut blocks: Vec<crate::textord::workingpartset::Block> = Vec::new();
    let mut to_blocks: Vec<crate::textord::workingpartset::ToBlock> = Vec::new();
    for ws in work_set.iter_mut() {
        let (mut b, mut t) =
            ws.extract_completed_blocks(bleft, tright, resolution, parts, blobs, &mut good_parts);
        blocks.append(&mut b);
        to_blocks.append(&mut t);
    }
    let _ = noise_parts;
    (blocks, to_blocks)
}

/// `ColumnFinder::FindBlocks`'s partition-building core (colfind.cpp:362-397):
/// refill the grid with rectangular spreading so the finished tab vectors mark
/// each blob's rule edges, find the margins, split and merge the partitions,
/// add the leftover noise and the line rules, recompute the margins and give
/// every partition its type.
///
/// The C++ inherits the blob insertion from TabFind; the port takes that finder
/// explicitly.
#[allow(clippy::too_many_arguments)]
pub fn find_blocks_core(
    finder: &mut ColFinder,
    tabfind: &mut crate::textord::tabfind::TabFind,
    blobs: &mut [PartBlob],
    grid: &mut BlobGrid,
    image_bblobs: &[usize],
    normal_order: &[usize],
    noise_order: &[usize],
    horizontal_lines: &[TabVector],
    dead_vectors: &[TabVector],
    projection: &crate::textord::textlineprojection::TextlineProjection,
    width_is_good: &dyn Fn(i32) -> bool,
) {
    // Refill the grid using rectangular spreading, and get the benefit of the
    // completed tab vectors marking the rule edges of each blob.
    grid.clear_cells();
    tabfind.insert_blobs_to_grid(blobs, grid, image_bblobs, false, false);
    tabfind.insert_blobs_to_grid(blobs, grid, normal_order, true, true);
    finder
        .part_grid
        .grid_find_margins(Some(&finder.best_columns));
    // Split and merge the partitions by looking at local neighbours.

    finder.grid_split_partitions(blobs, grid);

    // Resolve unknown partitions by adding to an existing partition, fixing
    // the type, or declaring them noise.
    finder
        .part_grid
        .grid_find_margins(Some(&finder.best_columns));

    finder.grid_merge_partitions(blobs, width_is_good);
    // Insert any unused noise blobs that are close enough to a partition.
    finder.insert_remaining_noise(blobs, noise_order, projection, finder.gridsize);
    // Add horizontal and vertical line separators as partitions.
    finder.grid_insert_h_line_partitions(horizontal_lines);
    finder.grid_insert_v_line_partitions(dead_vectors);
    // Recompute the margins based on a local neighbourhood search.
    finder
        .part_grid
        .grid_find_margins(Some(&finder.best_columns));
    finder.set_partition_types();
}

pub struct ColFinder {
    pub gridsize: i32,
    pub resolution: i32,
    /// `part_grid_` — the partitions being built.
    pub part_grid: ColPartitionGrid,
    /// `best_columns_` — the chosen column set per grid row.
    pub best_columns: Vec<Option<ColPartitionSet>>,
    /// `mean_column_gap_` — the mean gap between columns (or the mean column
    /// width on a single-column page), set by `ComputeMeanColumnGap`.
    pub mean_column_gap: i32,
    /// `vertical_skew_` — the page's vertical direction.
    pub vertical_skew: (i32, i32),
}

impl ColFinder {
    /// Build a finder over the same grid the blobs were inserted into.
    pub fn new(base: &GridBase, resolution: i32) -> Self {
        ColFinder {
            gridsize: base.gridsize,
            resolution,
            part_grid: ColPartitionGrid::new(base.gridsize, base.bleft, base.tright),
            best_columns: vec![None; base.gridheight.max(0) as usize],
            mean_column_gap: 0,
            vertical_skew: (0, 1),
        }
    }

    /// `ColumnFinder::ImproveColumnCandidates` (colfind.cpp:616): improve the
    /// candidate sets against the source sets. The C++ runs a good-only pass
    /// and then a full pass when the first found nothing, and falls back to
    /// the source sets when nothing survives.
    pub fn improve_column_candidates(
        src_sets: &[ColPartitionSet],
        column_sets: &mut Vec<ColPartitionSet>,
        width_is_good: &dyn Fn(i32) -> bool,
    ) {
        column_sets.clear();
        let mut result: Vec<ColPartitionSet> = Vec::new();
        for pass in 0..2 {
            let good_only = pass == 0;
            for candidate in src_sets.iter() {
                if let Some(mut improved) = candidate.copy(good_only) {
                    improved.improve_column_candidate(width_is_good, src_sets);
                    improved.add_to_column_sets_if_unique(&mut result, width_is_good);
                }
            }
            if !result.is_empty() {
                break;
            }
        }
        if result.is_empty() {
            // Nothing improved: keep the source sets.
            *column_sets = src_sets.to_vec();
        } else {
            *column_sets = result;
        }
    }

    /// `BiggestUnassignedRange` (colfind.cpp:769): the largest run of grid
    /// rows that still need a column set and can have one. Returns the
    /// half-open `(start, end)` range, or None when everything is assigned.
    pub fn biggest_unassigned_range(
        best_columns: &[Option<ColPartitionSet>],
        any_columns_possible: &[bool],
    ) -> Option<(usize, usize)> {
        let set_count = best_columns.len();
        let mut best_range_size = 0;
        let mut best_start = set_count;
        let mut best_end = set_count;
        let mut start = 0usize;
        while start < set_count {
            // Find the first unassigned index in start.
            while start < set_count {
                if best_columns[start].is_none() && any_columns_possible[start] {
                    break;
                }
                start += 1;
            }
            // Find the first past the end and count the good ones in between.
            let mut range_size = 1; // Non-null, but unassigned line sets.
            let mut end = start + 1;
            while end < set_count {
                if best_columns[end].is_some() {
                    break;
                }
                if any_columns_possible[end] {
                    range_size += 1;
                }
                end += 1;
            }
            if start < set_count && range_size > best_range_size {
                best_range_size = range_size;
                best_start = start;
                best_end = end;
            }
            if end <= start {
                break; // Guarantee forward progress.
            }
            start = end;
        }
        if best_start < best_end {
            Some((best_start, best_end))
        } else {
            None
        }
    }

    /// `ShrinkRangeToLongestRun` (colfind.cpp:824): shrink the range to the
    /// longest contiguous run where `column_set_id` is compatible, allowing
    /// gaps where no columns are possible.
    ///
    /// Note the C++ compares `column_set_costs[end]` against
    /// `assigned_costs[start]` (not `[end]`) inside the inner loop; that is
    /// reproduced as written.
    pub fn shrink_range_to_longest_run(
        column_set_costs: &[Vec<i32>],
        assigned_costs: &[i32],
        any_columns_possible: &[bool],
        column_set_id: usize,
        best_start: &mut usize,
        best_end: &mut usize,
    ) {
        let orig_start = *best_start;
        let orig_end = *best_end;
        let mut best_range_size = 0usize;
        *best_start = orig_end;
        *best_end = orig_end;
        let mut start = orig_start;
        while start < orig_end {
            // Find the first possible.
            while start < orig_end {
                if column_set_costs[start][column_set_id] < assigned_costs[start]
                    || !any_columns_possible[start]
                {
                    break;
                }
                start += 1;
            }
            // Find the first past the end.
            let mut end = start + 1;
            while end < orig_end {
                if column_set_costs[end][column_set_id] >= assigned_costs[start]
                    && any_columns_possible[end]
                {
                    break;
                }
                end += 1;
            }
            if start < orig_end && end - start > best_range_size {
                best_range_size = end - start;
                *best_start = start;
                *best_end = end;
            }
            if end <= start {
                break; // Guarantee forward progress.
            }
            start = end;
        }
    }

    /// `ExtendRangePastSmallGaps` (colfind.cpp:863): move `start` in the
    /// direction of `step`, up to but not including `end`, while the only
    /// incompatible regions are at most `kMaxIncompatibleColumnCount` wide
    /// and the compatible regions beyond are at least as big.
    pub fn extend_range_past_small_gaps(
        column_set_costs: &[Vec<i32>],
        assigned_costs: &[i32],
        any_columns_possible: &[bool],
        column_set_id: usize,
        step: i32,
        end: i32,
        start: &mut i32,
    ) {
        const K_MAX_INCOMPATIBLE_COLUMN_COUNT: i32 = 2; // colfind.cpp:48
        if *start == end {
            return; // Cannot be expanded.
        }
        let mut good_size;
        loop {
            // Find the size of the incompatible barrier.
            let mut barrier_size = 0;
            let mut i = *start + step;
            while i != end {
                if column_set_costs[i as usize][column_set_id] < assigned_costs[i as usize] {
                    break; // We are back on.
                }
                // Locations where none are possible don't count.
                if any_columns_possible[i as usize] {
                    barrier_size += 1;
                }
                i += step;
            }
            if barrier_size > K_MAX_INCOMPATIBLE_COLUMN_COUNT {
                return; // Barrier too big.
            }
            if i == end {
                // Cannot go further, but the barrier was small: go to the end.
                *start = i - step;
                return;
            }
            // Now find the size of the good region on the other side.
            good_size = 1;
            i += step;
            while i != end {
                if column_set_costs[i as usize][column_set_id] < assigned_costs[i as usize] {
                    good_size += 1;
                } else if any_columns_possible[i as usize] {
                    break;
                }
                i += step;
            }
            // Enough good ones: extend the start and keep looking.
            if good_size >= barrier_size {
                *start = i - step;
            }
            if good_size < barrier_size {
                break;
            }
        }
    }

    /// `AssignColumnToRange` (colfind.cpp:919): stamp the chosen set over the
    /// range.
    ///
    /// The C++ stores the shared pointer; the port clones the set, which
    /// keeps the same content for the later per-row lookups.
    #[allow(clippy::too_many_arguments)]
    pub fn assign_column_to_range(
        column_sets: &[ColPartitionSet],
        column_set_id: usize,
        start: usize,
        end: usize,
        column_set_costs: &[Vec<i32>],
        assigned_costs: &mut [i32],
        best_columns: &mut [Option<ColPartitionSet>],
    ) {
        for i in start..end {
            assigned_costs[i] = column_set_costs[i][column_set_id];
            best_columns[i] = Some(column_sets[column_set_id].clone());
        }
    }

    /// `ComputeMeanColumnGap` (colfind.cpp:929): the mean gap between
    /// columns across the page, or the mean column width when the page has
    /// no multi-column layout.
    pub fn compute_mean_column_gap(&mut self, any_multi_column: bool) {
        let mut total_gap = 0;
        let mut total_width = 0;
        let mut gap_samples = 0;
        let mut width_samples = 0;
        for set in self.best_columns.iter().flatten() {
            set.accumulate_column_widths_and_gaps(
                &mut total_width,
                &mut width_samples,
                &mut total_gap,
                &mut gap_samples,
            );
        }
        self.mean_column_gap = if any_multi_column && gap_samples > 0 {
            total_gap / gap_samples
        } else if width_samples > 0 {
            total_width / width_samples
        } else {
            0
        };
    }

    /// `RangeModalColumnSet` (colfind.cpp:805): the most common compatible
    /// column set index within the range.
    pub fn range_modal_column_set(
        column_set_costs: &[Vec<i32>],
        assigned_costs: &[i32],
        column_count: usize,
        start: usize,
        end: usize,
    ) -> usize {
        let mut stats = Stats::new(0, column_count as i32 - 1);
        for part_i in start..end {
            for (col_j, _) in (0..column_count).enumerate() {
                if column_set_costs[part_i][col_j] < assigned_costs[part_i] {
                    stats.add(col_j as i32, 1);
                }
            }
        }
        debug_assert!(stats.get_total() > 0, "no compatible column in range");
        stats.mode() as usize
    }

    /// `AssignColumns` (colfind.cpp): divide the page into vertical sections
    /// of uniform column layout — repeatedly take the biggest unassigned
    /// range, pick its modal compatible set, shrink and extend the range, and
    /// stamp the set over it. Returns true when some assigned set has more
    /// than one good column.
    pub fn assign_columns(
        &mut self,
        part_sets: &[Option<ColPartitionSet>],
        column_sets: &[ColPartitionSet],
        width_is_good: &dyn Fn(i32) -> bool,
    ) -> bool {
        let set_count = part_sets.len();
        let column_count = column_sets.len();
        self.best_columns = vec![None; set_count];
        let mut any_columns_possible = vec![false; set_count];
        let mut assigned_costs = vec![i32::MAX; set_count];
        let mut column_set_costs: Vec<Vec<i32>> = vec![vec![i32::MAX; column_count]; set_count];
        for part_i in 0..set_count {
            let Some(line_set) = part_sets[part_i].as_ref() else {
                continue;
            };
            for col_i in 0..column_count {
                if column_sets[col_i].compatible_columns(line_set, width_is_good) {
                    column_set_costs[part_i][col_i] = column_sets[col_i].unmatched_width(line_set);
                    any_columns_possible[part_i] = true;
                }
            }
        }

        let mut any_multi_column = false;
        while let Some((mut start, mut end)) =
            Self::biggest_unassigned_range(&self.best_columns, &any_columns_possible)
        {
            let column_set_id = Self::range_modal_column_set(
                &column_set_costs,
                &assigned_costs,
                column_count,
                start,
                end,
            );
            Self::shrink_range_to_longest_run(
                &column_set_costs,
                &assigned_costs,
                &any_columns_possible,
                column_set_id,
                &mut start,
                &mut end,
            );
            // Extend past small gaps in both directions.
            let mut s = start as i32;
            Self::extend_range_past_small_gaps(
                &column_set_costs,
                &assigned_costs,
                &any_columns_possible,
                column_set_id,
                -1,
                -1,
                &mut s,
            );
            start = s.max(0) as usize;
            let mut e = end as i32 - 1;
            Self::extend_range_past_small_gaps(
                &column_set_costs,
                &assigned_costs,
                &any_columns_possible,
                column_set_id,
                1,
                set_count as i32,
                &mut e,
            );
            end = (e + 1).max(0) as usize;
            if end <= start {
                // Degenerate range: stop rather than loop forever.
                break;
            }
            Self::assign_column_to_range(
                column_sets,
                column_set_id,
                start,
                end,
                &column_set_costs,
                &mut assigned_costs,
                &mut self.best_columns,
            );
            if column_sets[column_set_id].good_column_count() > 1 {
                any_multi_column = true;
            }
        }
        // If the first row is still unassigned, assign the whole page to set 0.
        if self
            .best_columns
            .first()
            .map(|c| c.is_none())
            .unwrap_or(false)
            && !column_sets.is_empty()
        {
            Self::assign_column_to_range(
                column_sets,
                0,
                0,
                set_count,
                &column_set_costs,
                &mut assigned_costs,
                &mut self.best_columns,
            );
        }
        any_multi_column
    }

    /// `ColumnFinder::MakeColumns` (colfind.cpp:548): build the candidate
    /// column sets from the partition grid, improve them, add the single
    /// column set as a backup, and divide the page into sections of uniform
    /// column layout. Returns false for a page with no usable partitions.
    pub fn make_columns(
        &mut self,
        single_column: bool,
        width_is_good: &dyn Fn(i32) -> bool,
    ) -> bool {
        let mut column_sets: Vec<ColPartitionSet> = Vec::new();
        let mut part_sets: Vec<Option<ColPartitionSet>> = Vec::new();
        if !single_column {
            let Some(sets) = self.part_grid.make_col_part_sets() else {
                return false; // Empty page.
            };
            part_sets = sets;
            // Try using only the good parts first.
            let mut good_only = true;
            loop {
                for line_set in part_sets.iter().flatten() {
                    if line_set.legal_column_candidate() {
                        if let Some(candidate) = line_set.copy(good_only) {
                            candidate.add_to_column_sets_if_unique(&mut column_sets, width_is_good);
                        }
                    }
                }
                good_only = !good_only;
                if !column_sets.is_empty() || !good_only {
                    break;
                }
            }
            // Improve the column candidates against themselves, then against
            // the line sets found on the page.
            let snapshot = column_sets.clone();
            let mut improved: Vec<ColPartitionSet> = Vec::new();
            Self::improve_column_candidates(&snapshot, &mut improved, width_is_good);
            let line_sets: Vec<ColPartitionSet> = part_sets.iter().flatten().cloned().collect();
            let mut improved2: Vec<ColPartitionSet> = Vec::new();
            Self::improve_column_candidates(&line_sets, &mut improved2, width_is_good);
            column_sets = improved2;
        }
        // Always add the single column set as a backup.
        if let Some(single_set) = self.part_grid.make_single_column_set(width_is_good) {
            single_set.add_to_column_sets_if_unique(&mut column_sets, width_is_good);
        }
        let has_columns = !column_sets.is_empty();
        if has_columns {
            let any_multi_column = self.assign_columns(&part_sets, &column_sets, width_is_good);
            self.compute_mean_column_gap(any_multi_column);
        }
        has_columns
    }

    /// `GridMergePartitions` (colfind.cpp:1066): merge partitions within one
    /// column that significantly overlap vertically and have matching types,
    /// when the horizontal gap is small enough.
    pub fn grid_merge_partitions(
        &mut self,
        blobs: &[PartBlob],
        width_is_good: &dyn Fn(i32) -> bool,
    ) {
        const K_HORIZONTAL_GAP_MERGE_FRACTION: f64 = 0.5; // colfind.cpp:51
        let mut idx = 0;
        while idx < self.part_grid.count_partitions() {
            let part = self.part_grid.partition(idx);
            if part.is_unmergeable_type() {
                idx += 1;
                continue;
            }
            let gy = self
                .part_grid
                .base
                .grid_coords(part.bbox.left, part.bbox.bottom)
                .1;
            let Some(columns) = self.best_columns.get(gy as usize).and_then(|c| c.as_ref()) else {
                idx += 1;
                continue;
            };
            let mut boxed = part.bbox;
            let y = part.mid_y();
            let left_column = columns.column_containing(boxed.left, y);
            let right_column = columns.column_containing(boxed.right, y);
            if left_column.is_none() || right_column != left_column {
                idx += 1;
                continue; // The partition is in different columns.
            }
            let Some(lc) = left_column.and_then(|i| columns.column(i)) else {
                idx += 1;
                continue;
            };
            boxed.left = lc.left_at_y(y);
            let Some(rc) = right_column.and_then(|i| columns.column(i)) else {
                idx += 1;
                continue;
            };
            boxed.right = rc.right_at_y(y);

            let mut working = part.clone();
            let mut modified_box = false;
            // Rect search over the partition grid (unique mode in the C++).
            for n in self.part_grid.partitions_in_rect(&boxed) {
                if n == idx {
                    continue;
                }
                let neighbour = self.part_grid.partition(n).clone();
                if neighbour.is_unmergeable_type() {
                    continue;
                }
                let nbox = neighbour.bbox;
                if nbox.right < boxed.left || nbox.left > boxed.right {
                    continue; // Not within the same column.
                }
                if !(working.v_significant_core_overlap(&neighbour)
                    && working.types_match(&neighbour))
                {
                    continue;
                }
                // Don't merge if something else is in the way: use the
                // margins, checking both to allow a little overlap.
                let part_box = working.bbox;
                if nbox.left > working.right_margin && part_box.right < neighbour.left_margin {
                    continue; // Neighbour is too far right.
                }
                if nbox.right < working.left_margin && part_box.left > neighbour.right_margin {
                    continue; // Neighbour is too far left.
                }
                let h_gap = part_box.left.max(nbox.left) - part_box.right.min(nbox.right);
                if f64::from(h_gap)
                    < f64::from(self.mean_column_gap) * K_HORIZONTAL_GAP_MERGE_FRACTION
                    || part_box.width() < self.mean_column_gap
                    || nbox.width() < self.mean_column_gap
                {
                    modified_box = true;
                    working.absorb(&neighbour, blobs, Some(width_is_good));
                    // `ColPartition::Absorb` (colpartition.cpp:674) transfers
                    // the neighbour's box list into the absorber: afterwards
                    // the neighbour stays in the grid as an empty shell with
                    // its bounding box unchanged, still reachable by the
                    // later merge, split and typing passes, but contributing
                    // no blobs to `TransformToBlocks` (which walks the grid in
                    // the C++ and each blob exactly one owner). Mirror the
                    // transfer by emptying the neighbour's box list; the shell
                    // keeps its grid membership.
                    self.part_grid.partition_mut(n).boxes.clear();
                }
            }
            if modified_box {
                *self.part_grid.partition_mut(idx) = working;
                // The box changed, so refresh its cells.
                self.part_grid.remove_partition(idx);
                self.part_grid.insert_registered(idx, true, true);
            }
            idx += 1;
        }
    }

    /// `GridSplitPartitions` (colfind.cpp:970): split text partitions that
    /// cross two columns with nothing in the gap between them.
    ///
    /// The C++ removes and reinserts the partition around the search and
    /// repositions its iterator; the port works on a copy and writes it back,
    /// which leaves the grid in the same state.
    pub fn grid_split_partitions(&mut self, blobs: &[PartBlob], blob_grid: &BlobGrid) {
        let mut dont_repeat: Option<usize> = None;
        let mut idx = 0;
        while idx < self.part_grid.count_partitions() {
            let part = self.part_grid.partition(idx);
            if part.blob_type() < BlobRegionType::Unknown || dont_repeat == Some(idx) {
                idx += 1;
                continue;
            }
            let gy = self
                .part_grid
                .base
                .grid_coords(part.bbox.left, part.bbox.bottom)
                .1;
            let Some(column_set) = self.best_columns.get(gy as usize).and_then(|c| c.as_ref())
            else {
                idx += 1;
                continue;
            };
            let mut working = part.clone();
            // Find which columns the partition spans.
            let (mut first_col, last_col) = working.column_range(self.resolution, column_set);
            if first_col > 0 {
                first_col -= 1;
            }
            // Convert output column indices to physical column indices.
            let first_col = first_col / 2;
            let last_col = last_col / 2;
            // Only a partition spanning exactly two columns is considered.
            if last_col != first_col + 1 {
                idx += 1;
                continue;
            }
            let y = working.mid_y();
            let mut margin_box = working.bbox;
            let Some(column) = column_set.column(first_col as usize) else {
                idx += 1;
                continue;
            };
            margin_box.left = column.right_at_y(y) + 2;
            let Some(column) = column_set.column(last_col as usize) else {
                idx += 1;
                continue;
            };
            margin_box.right = column.left_at_y(y) - 2;
            // Search the main blob grid for anything in the column gap.
            let mut rectsearch = GridSearch::new(blob_grid);
            rectsearch.start_rect_search(&margin_box);
            let mut hit = false;
            while let Some(b) = rectsearch.next_rect_search() {
                if blob_grid.box_at(b).overlaps(&margin_box) {
                    hit = true;
                    break;
                }
            }
            if !hit {
                // Nothing in the hole, so split the partition.
                let x_middle = (margin_box.left + margin_box.right) / 2;
                match working.split_at(x_middle, blobs) {
                    Some(split_part) => {
                        self.part_grid.insert_partition(split_part);
                    }
                    None => {
                        // The split had no effect.
                        dont_repeat = Some(idx);
                    }
                }
                *self.part_grid.partition_mut(idx) = working;
            }
            idx += 1;
        }
    }

    /// `GridRemoveUnderlinePartitions` (colfind.cpp:1239): remove the
    /// horizontal-line partitions that sit under text like an underline and
    /// are not part of a table.
    pub fn grid_remove_underline_partitions(&mut self, horizontal_lines: &[TabVector]) {
        for hline in horizontal_lines {
            if hline.intersects_other_lines {
                continue;
            }
            let line_box = box_from_h_line(hline);
            let mut search_box = line_box;
            search_box.pad(0, line_box.height());
            let mut touched_table = false;
            let mut touched_text = false;
            let mut line_part: Option<usize> = None;
            {
                let mut part_search =
                    crate::textord::colpartitiongrid::ColPartitionGridSearch::new(&self.part_grid);
                part_search.set_unique_mode(true);
                part_search.start_rect_search(&search_box);
                while let Some(covered) = part_search.next_rect_search() {
                    let p = self.part_grid.partition(covered);
                    if p.box_type() == PolyBlockType::Table {
                        touched_table = true;
                        break;
                    } else if p.is_text_type() {
                        // TODO(rays) Add a list of underline sections.
                        let text_bottom = p.median_bottom;
                        if line_box.bottom <= text_bottom && text_bottom <= search_box.top {
                            touched_text = true;
                        }
                    } else if p.blob_type() == BlobRegionType::HLine
                        && line_box.contains_box(&p.bbox)
                        // Not if it is the same instance.
                        && !p.bbox.contains_box(&line_box)
                    {
                        line_part = Some(covered);
                    }
                }
            }
            if let Some(lp) = line_part {
                if !touched_table && touched_text {
                    self.part_grid.remove_partition(lp);
                }
            }
        }
    }

    /// `GridInsertHLinePartitions` (colfind.cpp:1280): add the horizontal
    /// lines as horizontal-line partitions, unless an image partition
    /// already covers them.
    pub fn grid_insert_h_line_partitions(&mut self, horizontal_lines: &[TabVector]) {
        for hline in horizontal_lines {
            let line_box = box_from_h_line(hline);
            let mut part = ColPartition::make_line_partition(
                BlobRegionType::HLine,
                self.vertical_skew,
                line_box.left,
                line_box.bottom,
                line_box.right,
                line_box.top,
            );
            part.set_type(PolyBlockType::HorzLine);
            let covered = self.part_grid.partitions_in_rect(&line_box);
            let any_image = covered
                .iter()
                .any(|&i| self.part_grid.partition(i).is_image_type());
            if !any_image {
                self.part_grid.insert_partition(part);
            }
        }
    }

    /// `GridInsertVLinePartitions` (colfind.cpp:1309): add the vertical
    /// separator vectors as vertical-line partitions, unless an image
    /// partition already covers them.
    pub fn grid_insert_v_line_partitions(&mut self, dead_vectors: &[TabVector]) {
        for vline in dead_vectors {
            if !vline.is_separator() {
                continue;
            }
            let mut left = vline.startpt.0.min(vline.endpt.0);
            let mut right = vline.startpt.0.max(vline.endpt.0);
            right += vline.mean_width;
            if left == right {
                if left > 0 {
                    left -= 1;
                } else {
                    right += 1;
                }
            }
            let mut part = ColPartition::make_line_partition(
                BlobRegionType::VLine,
                self.vertical_skew,
                left,
                vline.startpt.1,
                right,
                vline.endpt.1,
            );
            part.set_type(PolyBlockType::VertLine);
            let covered = self.part_grid.partitions_in_rect(&part.bbox);
            let any_image = covered
                .iter()
                .any(|&i| self.part_grid.partition(i).is_image_type());
            if !any_image {
                self.part_grid.insert_partition(part);
            }
        }
    }

    /// `ColumnFinder::SetPartitionTypes` (colfind.cpp:1350): resolve every
    /// partition's type from the column set covering its grid row.
    /// `ColumnFinder::InsertRemainingNoise` (colfind.cpp:1169): hand every
    /// unowned noise blob to the nearest partition when it is close enough
    /// (within the distance/median-height ratio), and mark the rest for
    /// deletion. Returns the blobs that were marked.
    pub fn insert_remaining_noise(
        &mut self,
        blobs: &mut [PartBlob],
        noise_order: &[usize],
        projection: &crate::textord::textlineprojection::TextlineProjection,
        gridsize: i32,
    ) -> Vec<usize> {
        // colfind.cpp:56.
        const K_MAX_DIST_TO_PART_SIZE_RATIO: f64 = 1.5;
        let mut marked: Vec<usize> = Vec::new();
        for &b in noise_order {
            if blobs[b].owner.is_some() {
                continue;
            }
            let boxed = blobs[b].bbox;
            let mut search_box = boxed;
            search_box.pad(gridsize, gridsize);
            // Find the best partition to merge with.
            let mut best: Option<usize> = None;
            let mut best_distance = 0;
            for idx in self.part_grid.partitions_in_rect(&search_box) {
                let part = self.part_grid.partition(idx);
                if !part.bbox.overlaps(&search_box) || part.is_unmergeable_type() {
                    continue;
                }
                let distance = projection.distance_of_box_from_partition(&boxed, part);
                if best.is_none() || distance < best_distance {
                    best = Some(idx);
                    best_distance = distance;
                }
            }
            let close_enough = match best {
                None => false,
                Some(idx) => {
                    let median_height = self.part_grid.partition(idx).median_height;
                    f64::from(best_distance)
                        < K_MAX_DIST_TO_PART_SIZE_RATIO * f64::from(median_height)
                }
            };
            if let Some(idx) = best.filter(|_| close_enough) {
                // Close enough to merge: the partition's box grows, so it
                // leaves the grid and is re-inserted.
                let part = self.part_grid.partition(idx).clone();
                self.part_grid.remove_partition(idx);
                self.part_grid.partition_mut(idx).add_box(blobs, b);
                self.part_grid.insert_registered(idx, true, true);
                blobs[b].owner = Some(idx);
                blobs[b].flow = part.flow;
                blobs[b].region = part.blob_type();
            } else {
                blobs[b].region = BlobRegionType::Noise; // Mark for deletion.
                marked.push(b);
            }
        }
        marked
    }

    /// `ColumnFinder::SmoothPartnerRuns` (colfind.cpp:1361): a partition that has
    /// a singleton lower partner but no upper partner starts a run, whose type
    /// is smoothed over the whole run so a chain of textlines shares one type.
    pub fn smooth_partner_runs(&mut self) {
        let count = self.part_grid.count_partitions();
        for idx in 0..count {
            if idx >= self.part_grid.count_partitions() {
                continue;
            }
            let (upper, lower) = {
                let p = self.part_grid.partition(idx);
                (p.singleton_partner(true), p.singleton_partner(false))
            };
            if let Some(upper_idx) = upper {
                // The C++ asserts the partnership is mutual.
                debug_assert_eq!(
                    self.part_grid.partition(upper_idx).singleton_partner(false),
                    Some(idx)
                );
            } else if lower.is_some() {
                let gy = self
                    .part_grid
                    .base
                    .grid_coords(
                        self.part_grid.partition(idx).bbox.left,
                        self.part_grid.partition(idx).mid_y(),
                    )
                    .1;
                let column_count = self
                    .best_columns
                    .get(gy as usize)
                    .and_then(|c| c.as_ref())
                    .map(|c| c.column_count())
                    .unwrap_or(1);
                crate::textord::colpartition::ColPartition::smooth_partner_run(
                    self.part_grid.partitions_mut(),
                    idx,
                    column_count as i32 * 2 + 1,
                );
            }
        }
    }

    pub fn set_partition_types(&mut self) {
        let n = self.part_grid.count_partitions();
        for idx in 0..n {
            // Grid row of the partition's own box (the C++ uses the search's
            // current grid y, which is the cell the partition sits in).
            let p = self.part_grid.partition(idx);
            let gy = self.part_grid.base.grid_coords(p.bbox.left, p.mid_y()).1;
            let Some(cols) = self.best_columns.get(gy as usize).and_then(|c| c.as_ref()) else {
                continue;
            };
            self.part_grid
                .partition_mut(idx)
                .set_partition_type_from_columns(self.resolution, cols);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::blobgrid::GridBox;
    use crate::textord::colpartition::{BlobRegionType, ColPartition, PolyBlockType};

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
    fn partition_types_come_from_the_row_column_set() {
        let base = GridBase::new(20, (0, 0), (600, 200));
        let mut finder = ColFinder::new(&base, 300);
        // Two columns covering the full height.
        let mut cols = ColPartitionSet::new();
        cols.add_partition(column(100, 200, 0, 200));
        cols.add_partition(column(300, 400, 0, 200));
        for row in finder.best_columns.iter_mut() {
            *row = Some(cols.clone());
        }

        // One partition inside the first column, one in the gap between them.
        let in_col = finder.part_grid.insert_partition(column(110, 190, 40, 90));
        let in_gap = finder.part_grid.insert_partition(column(220, 280, 40, 90));
        finder.set_partition_types();

        assert_eq!(
            finder.part_grid.partition(in_col).box_type(),
            PolyBlockType::FlowingText,
            "a partition inside a column flows"
        );
        assert_eq!(
            finder.part_grid.partition(in_gap).box_type(),
            PolyBlockType::Noise,
            "a narrow partition between columns is noise"
        );
        // The column indices were recorded from SpanningType.
        assert_eq!(finder.part_grid.partition(in_col).first_column, 1);
        assert_eq!(finder.part_grid.partition(in_col).last_column, 1);
    }

    #[test]
    fn rows_without_a_column_set_are_left_alone() {
        let base = GridBase::new(20, (0, 0), (600, 200));
        let mut finder = ColFinder::new(&base, 300);
        // A partition that starts out Unknown, as freshly graded parts do.
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.bbox = GridBox {
            left: 110,
            bottom: 40,
            right: 190,
            top: 90,
        };
        p.left_key = 110;
        p.right_key = 190;
        let idx = finder.part_grid.insert_partition(p);
        finder.set_partition_types();
        // No column set anywhere → the type is untouched.
        assert_eq!(
            finder.part_grid.partition(idx).box_type(),
            PolyBlockType::Unknown
        );
    }

    #[test]
    fn biggest_unassigned_range_finds_the_longest_run() {
        // Rows 1..4 are unassigned and possible; row 0 is already assigned.
        let best = vec![
            Some(ColPartitionSet::new()),
            None::<ColPartitionSet>,
            None::<ColPartitionSet>,
            None::<ColPartitionSet>,
        ];
        let possible = vec![true, true, true, true];
        assert_eq!(
            ColFinder::biggest_unassigned_range(&best, &possible),
            Some((1, 4))
        );

        // A row that cannot have columns does not count towards the size, and
        // the longest run wins.
        let best = vec![
            None::<ColPartitionSet>,
            Some(ColPartitionSet::new()),
            None::<ColPartitionSet>,
            None::<ColPartitionSet>,
        ];
        let possible = vec![true, true, true, false];
        assert_eq!(
            ColFinder::biggest_unassigned_range(&best, &possible),
            Some((0, 1))
        );

        // Everything assigned → nothing to do.
        let best = vec![Some(ColPartitionSet::new()), Some(ColPartitionSet::new())];
        assert_eq!(
            ColFinder::biggest_unassigned_range(&best, &[true, true]),
            None
        );
    }

    #[test]
    fn shrink_range_keeps_the_longest_compatible_run() {
        // Column 0 is compatible (cost < assigned) on rows 0,1 and 3.
        let costs = vec![vec![5, 99], vec![5, 99], vec![10, 99], vec![5, 99]];
        let assigned = vec![10, 10, 10, 10];
        let possible = vec![true, true, true, true];
        let mut start = 0usize;
        let mut end = 4usize;
        ColFinder::shrink_range_to_longest_run(
            &costs, &assigned, &possible, 0, &mut start, &mut end,
        );
        assert_eq!((start, end), (0, 2), "the longest compatible run");

        // When nothing is compatible the range collapses to empty.
        let costs = vec![vec![10], vec![10]];
        let assigned = vec![10, 10];
        let mut start = 0usize;
        let mut end = 2usize;
        ColFinder::shrink_range_to_longest_run(
            &costs,
            &assigned,
            &[true, true],
            0,
            &mut start,
            &mut end,
        );
        assert_eq!((start, end), (2, 2));
    }

    #[test]
    fn assign_columns_stamps_the_best_set_over_the_page() {
        let base = GridBase::new(20, (0, 0), (600, 200));
        let mut finder = ColFinder::new(&base, 300);
        // One candidate layout, and a line set per row that fits inside it.
        let cols = ColPartitionSet::from_parts(vec![column(100, 200, 0, 200)]);
        let line = |y: i32| {
            Some(ColPartitionSet::from_parts(vec![column(
                110,
                190,
                y,
                y + 20,
            )]))
        };
        let part_sets = vec![line(0), line(40), line(80)];

        let any_multi = finder.assign_columns(&part_sets, std::slice::from_ref(&cols), &|_w| false);
        assert!(!any_multi, "a single-column page is not multi-column");
        assert_eq!(finder.best_columns.len(), 3);
        for c in finder.best_columns.iter() {
            assert!(c.is_some(), "every row got the layout");
        }
        // The assigned set is the candidate layout, at its left key.
        assert_eq!(
            finder.best_columns[0].as_ref().unwrap().parts()[0].left_key,
            100
        );
    }

    #[test]
    fn assign_columns_leaves_the_page_to_set_zero_when_nothing_matches() {
        let base = GridBase::new(20, (0, 0), (600, 200));
        let mut finder = ColFinder::new(&base, 300);
        // The line sets sit far away, so no candidate is compatible.
        let cols = ColPartitionSet::from_parts(vec![column(100, 200, 0, 200)]);
        let part_sets = vec![Some(ColPartitionSet::from_parts(vec![column(
            400, 500, 0, 20,
        )]))];
        let any_multi = finder.assign_columns(&part_sets, std::slice::from_ref(&cols), &|_w| false);
        assert!(!any_multi);
        // The C++ falls back to assigning the whole page to set 0.
        assert!(finder.best_columns[0].is_some());
    }

    #[test]
    fn make_columns_builds_and_assigns_a_layout() {
        use crate::textord::colpartition::{BlobTextFlowType, ColPartition};
        let base = GridBase::new(20, (0, 0), (600, 200));
        let mut finder = ColFinder::new(&base, 300);
        // Two stacked text partitions forming one column.
        for (y, h) in [(0, 40), (60, 40)] {
            let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
            p.flow = BlobTextFlowType::StrongChain;
            p.bbox = GridBox {
                left: 110,
                bottom: y,
                right: 190,
                top: y + h,
            };
            p.left_key = 110;
            p.right_key = 190;
            finder.part_grid.insert_partition(p);
        }
        let yes = |_w: i32| true;
        assert!(finder.make_columns(false, &yes), "columns were found");
        assert!(
            finder.best_columns.iter().any(|c| c.is_some()),
            "the page was assigned a layout"
        );
    }
}

/// Branches of the two blob-release helpers that had no test: what a list keeps
/// and what each list of a block keeps.
#[cfg(test)]
mod branch_tests {
    use super::*;
    use crate::textord::colpartition::PartBlob;

    fn blob(owner: Option<usize>) -> PartBlob {
        PartBlob {
            owner,
            ..Default::default()
        }
    }

    /// A list keeps the blobs an owner claimed, in the order it lists them, and
    /// drops the unclaimed ones — the C++ deletes those.
    #[test]
    fn a_released_list_keeps_its_owned_blobs_in_order() {
        let blobs = [blob(Some(1)), blob(None), blob(Some(2)), blob(None)];
        assert_eq!(
            release_all_blobs_and_delete_unused(&blobs, &[0, 1, 2, 3]),
            vec![0, 2]
        );
        // The order is the list's, not the arena's.
        assert_eq!(
            release_all_blobs_and_delete_unused(&blobs, &[2, 1, 0]),
            vec![2, 0]
        );
        // A list that names nothing released nothing, and one naming only
        // unowned blobs releases nothing either.
        assert!(release_all_blobs_and_delete_unused(&blobs, &[]).is_empty());
        assert!(release_all_blobs_and_delete_unused(&blobs, &[1, 3]).is_empty());
    }

    /// Every list of the block is released on its own, so the survivors come
    /// back one list at a time.
    #[test]
    fn every_list_of_the_block_keeps_its_own_survivors() {
        let blobs = [blob(Some(0)), blob(None), blob(Some(0))];
        let released = release_blobs_and_cleanup_unused(&blobs, &[&[0, 1], &[2], &[1, 0]]);
        assert_eq!(released, vec![vec![0], vec![2], vec![0]]);
        // No lists at all, no survivors.
        assert!(release_blobs_and_cleanup_unused(&blobs, &[]).is_empty());
    }
}
