//! Port of textord/strokewidth.{h,cpp} — blob stroke-width analysis and the
//! blending of blobs into `ColPartition`s that colfind's FindBlocks starts
//! with. The `TextlineProjection` declared in the same C++ header follows
//! with the rest of the grading path.
//!
//! Ported here: `OrientationSearchBox`, the merge-search box the easy-merge
//! pass uses.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::statistics::Stats;
use crate::textord::blobgrid::{BlobGrid, GridBox, GridSearch};
use crate::textord::colpartition::{
    BlobNeighbourDir, BlobRegionType, BlobTextFlowType, ColPartition, PartBlob, dir_other_way,
};
use crate::textord::tabfind::{different_sizes, very_different_sizes};

/// `StrokeWidth` (strokewidth.h:53) — the blob grid the grading passes work
/// on. The C++ derives from BlobGrid; here the grid is a member.
pub struct StrokeWidth {
    /// The blob grid the neighbour and flow searches run on.
    pub grid: BlobGrid,
    /// `grid_box_` — the page bounds every search is clipped to.
    pub grid_box: GridBox,
    /// `rerotation_` — the rotation that maps skew-fixed coordinates back to
    /// image coordinates.
    pub rerotation: (f64, f64),
}

impl StrokeWidth {
    /// Build the finder over the same grid the partitions will use.
    pub fn new(grid: BlobGrid) -> Self {
        let (bleft, tright) = (grid.base.bleft, grid.base.tright);
        StrokeWidth {
            grid,
            grid_box: GridBox {
                left: bleft.0,
                bottom: bleft.1,
                right: tright.0,
                top: tright.1,
            },
            rerotation: (0.0, 0.0),
        }
    }

    /// `StrokeWidth::CorrectForRotation` (strokewidth.cpp:252): (re)setup the
    /// grid for the page and remember the rerotation. The C++ inverts the y
    /// component to go back to image coordinates.
    pub fn correct_for_rotation(
        rotation: (f64, f64),
        gridsize: i32,
        bleft: (i32, i32),
        tright: (i32, i32),
    ) -> Self {
        let mut s = StrokeWidth::new(BlobGrid::new(gridsize, bleft, tright));
        s.grid_box = GridBox {
            left: bleft.0,
            bottom: bleft.1,
            right: tright.0,
            top: tright.1,
        };
        s.rerotation = (rotation.0, -rotation.1);
        s
    }

    /// `StrokeWidth::FindLeadersAndMarkNoise` (strokewidth.cpp:448): find the
    /// leader rows among the small and noise blobs. Marks the blobs, and
    /// returns the leader partitions along with the blobs that move to the
    /// normal blob list and those that move to the small blob list. The grid
    /// is emptied again, as the C++ does.
    #[allow(clippy::type_complexity)]
    pub fn find_leaders_and_mark_noise(
        &mut self,
        blobs: &mut [PartBlob],
        small_order: &[usize],
        noise_order: &[usize],
        first_owner: usize,
    ) -> (Vec<ColPartition>, Vec<usize>, Vec<usize>) {
        // The small and noise blobs are inserted for the duration.
        let mut order: Vec<usize> = Vec::new();
        order.extend_from_slice(small_order);
        order.extend_from_slice(noise_order);
        for &b in &order {
            let boxed = blobs[b].bbox;
            self.grid.insert_box_with_id(boxed, b, true, true);
        }
        // Give every blob its neighbours, with the lenient leader rules.
        for &b in &order {
            set_neighbours(blobs, &self.grid, true, false, b);
        }
        let mut leader_parts: Vec<ColPartition> = Vec::new();
        for &bbox in &order {
            if blobs[bbox].flow != BlobTextFlowType::None {
                continue;
            }
            let right = blobs[bbox].neighbour(BlobNeighbourDir::Right);
            let left = blobs[bbox].neighbour(BlobNeighbourDir::Left);
            if right.is_none() && left.is_none() {
                continue;
            }
            // Put all the linked blobs into a partition.
            let mut part = ColPartition::new(BlobRegionType::Unknown, (0, 1));
            let mut blob = Some(bbox);
            while let Some(b) = blob {
                if blobs[b].flow != BlobTextFlowType::None {
                    break;
                }
                part.add_box(blobs, b);
                blob = blobs[b].neighbour(BlobNeighbourDir::Right);
            }
            let mut blob = left;
            while let Some(b) = blob {
                if blobs[b].flow != BlobTextFlowType::None {
                    break;
                }
                part.add_box(blobs, b);
                blob = blobs[b].neighbour(BlobNeighbourDir::Left);
            }
            if part.mark_as_leader_if_monospaced(blobs) {
                leader_parts.push(part);
            }
        }
        let _ = first_owner;
        // Move any non-leaders from the small list to the normal blobs: they
        // are most likely dashes or broken characters.
        let mut to_blobs: Vec<usize> = Vec::new();
        for &b in small_order {
            if blobs[b].flow != BlobTextFlowType::Leader {
                if blobs[b].flow == BlobTextFlowType::Neighbours {
                    blobs[b].flow = BlobTextFlowType::None;
                }
                blobs[b].clear_neighbours();
                to_blobs.push(b);
            }
        }
        // Move the leaders (and joined blobs) from the noise list to the small
        // list, so the small list holds only leaders, which are not processed
        // further, and the rest of the small blobs stay in the noise list.
        let mut to_small: Vec<usize> = Vec::new();
        for &b in noise_order {
            if blobs[b].flow == BlobTextFlowType::Leader || blobs[b].joined_to_prev {
                to_small.push(b);
            } else if blobs[b].flow == BlobTextFlowType::Neighbours {
                blobs[b].flow = BlobTextFlowType::None;
                blobs[b].clear_neighbours();
            }
        }
        // Clear the grid: the small stuff should not hang around in it.
        self.grid.clear_cells();
        (leader_parts, to_blobs, to_small)
    }

    /// `StrokeWidth::FindLeaderPartitions` (strokewidth.cpp:260): find the
    /// leaders among the small and noise blobs, set the grid up with the
    /// block's remaining blobs, mark the blobs beside each leader and return
    /// the leader partitions.
    pub fn find_leader_partitions(
        &mut self,
        blobs: &mut [PartBlob],
        small_order: &[usize],
        noise_order: &[usize],
        normal_blob_boxes: &[crate::textord::blobgrid::GridBox],
        first_owner: usize,
    ) -> (Vec<ColPartition>, Vec<usize>, Vec<usize>) {
        self.grid.clear_cells();
        let (leader_parts, to_blobs, to_small) =
            self.find_leaders_and_mark_noise(blobs, small_order, noise_order, first_owner);
        // Set up the grid with the block's remaining (non-noise) blobs: the
        // C++ inserts `block->blobs`, which now ends with the non-leader small
        // blobs FindLeadersAndMarkNoise moved there (strokewidth.cpp:492-503).
        self.grid.insert_blob_list(normal_blob_boxes);
        let moved_boxes: Vec<crate::textord::blobgrid::GridBox> =
            to_blobs.iter().map(|&b| blobs[b].bbox).collect();
        self.grid.insert_blob_list(&moved_boxes);
        let mut result: Vec<ColPartition> = Vec::new();
        for (i, part) in leader_parts.into_iter().enumerate() {
            let owner = first_owner + i;
            part.claim_boxes(blobs, owner);
            mark_leader_neighbours(blobs, &self.grid, &part.bbox, true);
            mark_leader_neighbours(blobs, &self.grid, &part.bbox, false);
            result.push(part);
        }
        (result, to_blobs, to_small)
    }

    /// `StrokeWidth::ConfirmEasyMerge` (strokewidth.cpp:1911): the merge
    /// confirmation the easy merge pass uses — a confirmed image is not merged
    /// with text, the overlap must lie across the textline (diacritic bases
    /// counting for singletons), and no tab stop may be violated. When either
    /// partition is more than non-text, the last word is the blank-pixel test,
    /// which the C++ takes from ImageFind; the port takes it as a callback.
    pub fn confirm_easy_merge(
        p1: &ColPartition,
        p2: &ColPartition,
        blobs: &[PartBlob],
        blank_in_between: &dyn Fn(
            &crate::textord::blobgrid::GridBox,
            &crate::textord::blobgrid::GridBox,
        ) -> bool,
    ) -> bool {
        if (p1.flow == BlobTextFlowType::Nontext && p2.flow >= BlobTextFlowType::Chain)
            || (p1.flow >= BlobTextFlowType::Chain && p2.flow == BlobTextFlowType::Nontext)
        {
            return false; // Don't merge confirmed image with text.
        }
        if (p1.is_vertical_type() || p2.is_vertical_type())
            && p1.h_core_overlap(p2) <= 0
            && ((!p1.is_singleton() && !p2.is_singleton()) || !p1.bbox.major_overlap(&p2.bbox))
        {
            return false; // The overlap must be in the text line.
        }
        if (p1.is_horizontal_type() || p2.is_horizontal_type())
            && p1.v_core_overlap(p2) <= 0
            && ((!p1.is_singleton() && !p2.is_singleton())
                || (!p1.bbox.major_overlap(&p2.bbox)
                    && !p1.ok_diacritic_merge(p2, blobs)
                    && !p2.ok_diacritic_merge(p1, blobs)))
        {
            return false; // The overlap must be in the text line.
        }
        if !p1.confirm_no_tab_violation(p2, blobs) {
            return false;
        }
        if p1.flow <= BlobTextFlowType::Nontext && p2.flow <= BlobTextFlowType::Nontext {
            return true;
        }
        blank_in_between(&p1.bbox, &p2.bbox)
    }

    /// `StrokeWidth::EasyMerges` (strokewidth.cpp:1890): merge every pair the
    /// grid offers as a candidate when the orientation search box and the
    /// confirmation both accept it. `candidates` supplies the partition pairs
    /// to consider (the C++ walks them with `ColPartitionGrid::Merges`).
    /// Returns the pair indices that were merged, in order.
    pub fn easy_merges(
        blobs: &mut [PartBlob],
        partitions: &mut [ColPartition],
        candidates: &[(usize, usize)],
        blank_in_between: &dyn Fn(
            &crate::textord::blobgrid::GridBox,
            &crate::textord::blobgrid::GridBox,
        ) -> bool,
    ) -> Vec<(usize, usize)> {
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for &(p1, p2) in candidates {
            if p1 == p2 || p1 >= partitions.len() || p2 >= partitions.len() {
                continue;
            }
            let (part1, part2) = (partitions[p1].clone(), partitions[p2].clone());
            if !orientation_search_box(&part1, &mut part1.bbox.clone()) {
                continue;
            }
            if Self::confirm_easy_merge(&part1, &part2, blobs, blank_in_between) {
                // Absorb the second into the first, as the grid merge does.
                partitions[p1].absorb(&part2, blobs, None);
                merged.push((p1, p2));
            }
        }
        merged
    }

    /// strokewidth.cpp:105 — the largest aspect ratio kept for orientation
    /// detection.
    const K_SIZE_RATIO_TO_REJECT: f32 = 2.0;

    /// `CollectHorizVertBlobs` (strokewidth.cpp:172): count the uniquely vertical
    /// and uniquely horizontal blobs and sort them into lists, keeping the
    /// moderate-aspect ones for the orientation detector.
    #[allow(clippy::too_many_arguments)]
    fn collect_horiz_vert_blobs(
        blobs: &[PartBlob],
        order: &[usize],
        num_vertical: &mut i32,
        num_horizontal: &mut i32,
        vertical: &mut Vec<usize>,
        horizontal: &mut Vec<usize>,
        nondescript: &mut Vec<usize>,
    ) {
        for &b in order {
            let boxed = blobs[b].bbox;
            // Select the ratio that is at least one.
            let y_x = boxed.height() as f32 / boxed.width() as f32;
            let x_y = 1.0 / y_x;
            let ratio = if x_y > y_x { x_y } else { y_x };
            let ok_blob = ratio <= Self::K_SIZE_RATIO_TO_REJECT;
            if blobs[b].uniquely_vertical() {
                *num_vertical += 1;
                if ok_blob {
                    vertical.push(b);
                }
            } else if blobs[b].uniquely_horizontal() {
                *num_horizontal += 1;
                if ok_blob {
                    horizontal.push(b);
                }
            } else if ok_blob {
                nondescript.push(b);
            }
        }
    }

    /// `IntCastRounded` (helpers.h) for the non-negative values used here.
    #[inline]
    fn round_half_up(v: f64) -> i32 {
        (v + 0.5).floor() as i32
    }

    /// `DiacriticXGapFilled` (strokewidth.cpp:1724): true when the gap between a
    /// base character and its diacritic holds no gap bigger than a fraction of the
    /// base's height — other marks filling the gap keep a long quote attached to
    /// the line it belongs to.
    pub fn diacritic_x_gap_filled(
        grid: &BlobGrid,
        diacritic_box: &GridBox,
        base_box: &GridBox,
    ) -> bool {
        // strokewidth.cpp:87.
        const K_MAX_DIACRITIC_GAP_TO_BASE_CHAR_HEIGHT: f64 = 1.0;
        let max_gap = Self::round_half_up(
            f64::from(base_box.height()) * K_MAX_DIACRITIC_GAP_TO_BASE_CHAR_HEIGHT,
        );
        let mut occupied_box = *base_box;
        loop {
            let diacritic_gap = diacritic_box.x_gap(&occupied_box);
            if diacritic_gap <= max_gap {
                break;
            }
            let mut search_box = occupied_box;
            if diacritic_box.left > search_box.right {
                // Looking right.
                search_box.left = search_box.right;
                search_box.right = occupied_box.left + max_gap;
            } else {
                // Looking left.
                search_box.right = search_box.left;
                search_box.left = occupied_box.left - max_gap;
            }
            // Find a mark filling the gap.
            let mut found = false;
            let mut rsearch = GridSearch::new(grid);
            rsearch.start_rect_search(&search_box);
            while let Some(n) = rsearch.next_rect_search() {
                let nbox = grid.box_at(n);
                // Only marks closer to the diacritic than the current gap count.
                if nbox.x_gap(diacritic_box) < diacritic_gap {
                    if nbox.left < occupied_box.left {
                        occupied_box.left = nbox.left;
                    }
                    if nbox.right > occupied_box.right {
                        occupied_box.right = nbox.right;
                    }
                    found = true;
                    break;
                }
            }
            if !found {
                return false; // Found a big gap.
            }
        }
        true // The gap was filled.
    }

    /// `BLOBNBOX::BoundsWithinLimits` (blobbox.cpp:233): the blob's bounds clipped
    /// to the given horizontal range. The C++ walks the outline; the port clips
    /// the authoritative box, which is the same thing for a convex glyph.
    fn bounds_within_limits(boxed: &GridBox, left: i32, right: i32) -> GridBox {
        GridBox {
            left: boxed.left.max(left),
            bottom: boxed.bottom,
            right: boxed.right.min(right),
            top: boxed.top,
        }
    }

    /// `StrokeWidth::DiacriticBlob` (strokewidth.cpp:1561): decide whether the
    /// blob is a diacritic of some nearby strong-text blob, recording the base
    /// character and its vertical extent on it. Returns true when it is.
    ///
    /// `grid` is the finder's own grid, `small_grid` the extra grid holding the
    /// small and noise blobs, and `blank_in_between` the C++'s
    /// `NoNoiseInBetween` (an `ImageFind` query).
    #[allow(clippy::too_many_arguments)]
    pub fn diacritic_blob(
        grid: &BlobGrid,
        small_grid: &BlobGrid,
        projection: &crate::textord::textlineprojection::TextlineProjection,
        part_grid: &crate::textord::colpartitiongrid::ColPartitionGrid,
        blobs: &mut [PartBlob],
        blob: usize,
        gridsize: i32,
        blank_in_between: &dyn Fn(&GridBox, &GridBox) -> bool,
    ) -> bool {
        // strokewidth.cpp:75-87.
        const K_DIACRITIC_X_PAD_RATIO: f64 = 7.0;
        const K_DIACRITIC_Y_PAD_RATIO: f64 = 1.75;
        const K_MIN_DIACRITIC_SIZE_RATIO: f64 = 1.0625;
        const K_MAX_DIACRITIC_DISTANCE_RATIO: f64 = 1.25;
        let region = blobs[blob].region;
        if region.is_unmergeable() || region == BlobRegionType::VertText {
            return false;
        }
        let small_box = blobs[blob].bbox;
        let height = small_box.height();
        let x_pad = Self::round_half_up(f64::from(gridsize) * K_DIACRITIC_X_PAD_RATIO);
        let y_pad = Self::round_half_up(f64::from(gridsize) * K_DIACRITIC_Y_PAD_RATIO);
        let mut search_box = small_box;
        search_box.pad(x_pad, y_pad);
        let min_height = (f64::from(height) * K_MIN_DIACRITIC_SIZE_RATIO) as i32;

        // Two kinds of best base character: one overlapping in x (the least y-gap
        // wins) and one without (the least total distance wins).
        let mut best_x_overlap: Option<usize> = None;
        let mut best_y_overlap: Option<usize> = None;
        let mut best_total_dist = 0;
        let mut best_y_gap = 0;
        let mut best_xbox = GridBox::empty();
        let mut rsearch = GridSearch::new(grid);
        rsearch.start_rect_search(&search_box);
        while let Some(n) = rsearch.next_rect_search() {
            let n_region = blobs[n].region;
            if n_region.is_unmergeable() || n == blob || blobs[n].owner == blobs[blob].owner {
                continue;
            }
            let nbox = blobs[n].bbox;
            let owner_part = blobs[n].owner.and_then(|o| part_grid.partition_opt(o));
            // Diacritics attach only to strong text, in a non-vertical partition.
            let weak = match owner_part {
                None => true,
                Some(p) => {
                    p.is_vertical_type()
                        || !matches!(
                            blobs[n].flow,
                            BlobTextFlowType::Chain | BlobTextFlowType::StrongChain
                        )
                }
            };
            if weak {
                continue;
            }
            if nbox.height() < min_height {
                continue; // Too small to be the base character.
            }
            let x_gap = small_box.x_gap(&nbox);
            let total_distance = projection.distance_of_box_from_box(&small_box, &nbox, true);
            let median_height = owner_part.map(|p| p.median_height).unwrap_or(0);
            if f64::from(total_distance) > f64::from(median_height) * K_MAX_DIACRITIC_DISTANCE_RATIO
            {
                continue; // Diacritics must not be too distant.
            }
            if x_gap <= 0 {
                // Measure the y gap to the base clipped to the diacritic's width,
                // so a tall base does not look nearer than it is.
                let left = small_box.left - small_box.width();
                let right = small_box.right + small_box.width();
                let nbox = Self::bounds_within_limits(&nbox, left, right);
                let y_gap = small_box.y_gap(&nbox);
                if best_x_overlap.is_none() || y_gap < best_y_gap {
                    best_x_overlap = Some(n);
                    best_xbox = nbox;
                    best_y_gap = y_gap;
                }
            } else if blobs[blob].confirm_no_tab_violation(&blobs[n])
                && (best_y_overlap.is_none() || total_distance < best_total_dist)
            {
                best_y_overlap = Some(n);
                best_total_dist = total_distance;
            }
        }

        if let Some(x) = best_x_overlap {
            let wins = match best_y_overlap {
                None => true,
                Some(y) => best_xbox.major_y_overlap(&blobs[y].bbox),
            };
            if wins {
                blobs[blob].diacritic_base = Some((best_xbox.top, best_xbox.bottom));
                blobs[blob].base_char_blob = Some(x);
                return true;
            }
        }
        if let Some(y) = best_y_overlap {
            if Self::diacritic_x_gap_filled(small_grid, &small_box, &blobs[y].bbox)
                && blank_in_between(&small_box, &blobs[y].bbox)
            {
                blobs[blob].diacritic_base = Some((blobs[y].bbox.top, blobs[y].bbox.bottom));
                blobs[blob].base_char_blob = Some(y);
                return true;
            }
        }
        false
    }

    /// `StrokeWidth::TestDiacritics` (strokewidth.cpp:1486): find the
    /// diacritics among the noise and normal blobs, detaching them from the
    /// grid and from their partitions, and hand them back for the noise list.
    ///
    /// A blob owned by a small partition becomes a diacritic only when every
    /// blob of that partition qualifies, in which case the partition is
    /// dissolved. Returns (the diacritics to move, small count, medium count).
    #[allow(clippy::too_many_arguments)]
    pub fn test_diacritics(
        &mut self,
        part_grid: &mut crate::textord::colpartitiongrid::ColPartitionGrid,
        blobs: &mut [PartBlob],
        noise_order: &[usize],
        normal_order: &[usize],
        projection: &crate::textord::textlineprojection::TextlineProjection,
        blank_in_between: &dyn Fn(&GridBox, &GridBox) -> bool,
    ) -> (Vec<usize>, i32, i32) {
        // A small grid holds the noise and normal blobs for the gap tests.
        let mut small_grid = BlobGrid::new(
            self.grid.base.gridsize,
            self.grid.base.bleft,
            self.grid.base.tright,
        );
        for &b in noise_order.iter().chain(normal_order.iter()) {
            let boxed = blobs[b].bbox;
            small_grid.insert_box_with_id(boxed, b, true, true);
        }
        let gridsize = self.grid.base.gridsize;
        let mut small_diacritics = 0;
        let mut medium_diacritics = 0;
        let mut moved: Vec<usize> = Vec::new();

        // The small (noise list) blobs first.
        for &b in noise_order {
            if blobs[b].owner.is_none() && !blobs[b].is_diacritic() {
                let is_diacritic = Self::diacritic_blob(
                    &self.grid,
                    &small_grid,
                    projection,
                    part_grid,
                    blobs,
                    b,
                    gridsize,
                    blank_in_between,
                );
                if is_diacritic {
                    small_diacritics += 1;
                }
            }
        }

        // Then the normal blobs.
        for &b in normal_order {
            if blobs[b].is_diacritic() {
                moved.push(b); // Already a diacritic.
                continue;
            }
            // The C++'s `owner` is a pointer, which is null once its partition is gone;
            // the port holds an index into the partition arena, so look it up and
            // let a missing partition play the null owner's part.
            match blobs[b]
                .owner
                .and_then(|o| part_grid.partition_opt(o).cloned())
            {
                None => {
                    let is_diacritic = Self::diacritic_blob(
                        &self.grid,
                        &small_grid,
                        projection,
                        part_grid,
                        blobs,
                        b,
                        gridsize,
                        blank_in_between,
                    );
                    if is_diacritic {
                        medium_diacritics += 1;
                        self.grid.remove_id_from_cells(b);
                        moved.push(b);
                    }
                }
                Some(part) => {
                    let part_idx = blobs[b].owner.expect("the owner was just found");
                    if part.block_owned || part.boxes.len() >= 3 {
                        continue;
                    }
                    // The partition dissolves only if every box qualifies.
                    let mut all_good = true;
                    for &box_idx in &part.boxes {
                        let is_diacritic = Self::diacritic_blob(
                            &self.grid,
                            &small_grid,
                            projection,
                            part_grid,
                            blobs,
                            box_idx,
                            gridsize,
                            blank_in_between,
                        );
                        if !is_diacritic {
                            all_good = false;
                            break;
                        }
                    }
                    if !all_good {
                        continue;
                    }
                    // Liberate the blobs so they can merge with their base
                    // characters, and drop the partition.
                    for &box_idx in &part.boxes {
                        blobs[box_idx].owner = None;
                        medium_diacritics += 1;
                        self.grid.remove_id_from_cells(box_idx);
                    }
                    part_grid.remove_partition(part_idx);
                    moved.push(b);
                }
            }
        }
        (moved, small_diacritics, medium_diacritics)
    }

    /// `StrokeWidth::DetectAndRemoveNoise` (strokewidth.cpp:1340): when the
    /// diacritic passes have grown the total overlap sharply, the noise blobs that
    /// fall inside a noise area become diacritics and the non-leader partitions
    /// release their boxes. Returns the diacritics found when noise was removed.
    ///
    /// The C++ also re-derives the blob's box from its outline before moving it
    /// (`set_owns_cblob`/`compute_bounding_box`); the port's blob boxes are
    /// authoritative, so that step has no counterpart.
    pub fn detect_and_remove_noise(
        blobs: &mut [PartBlob],
        part_grid: &mut crate::textord::colpartitiongrid::ColPartitionGrid,
        pre_overlap: i32,
        grid_box: &GridBox,
        noise_order: &[usize],
        gridsize: i32,
    ) -> Option<Vec<usize>> {
        // strokewidth.cpp:109/112.
        const K_NOISE_OVERLAP_GROWTH_FACTOR: f64 = 4.0;
        const K_NOISE_OVERLAP_AREA_FACTOR: f64 = 1.0 / 512.0;
        let (post_overlap, noise_grid) = part_grid.compute_total_overlap(true);
        let pre_overlap = if pre_overlap == 0 { 1 } else { pre_overlap };
        let noise_grid = noise_grid?;
        if f64::from(post_overlap) > f64::from(pre_overlap) * K_NOISE_OVERLAP_GROWTH_FACTOR
            && f64::from(post_overlap) > f64::from(grid_box.area()) * K_NOISE_OVERLAP_AREA_FACTOR
        {
            // This is noisy enough to fix.
            part_grid.delete_non_leader_parts(blobs);
            let mut diacritics: Vec<usize> = Vec::new();
            for &b in noise_order {
                blobs[b].clear_neighbours();
                if !blobs[b].is_diacritic() || blobs[b].owner.is_some() {
                    continue; // Not a noise candidate.
                }
                let mut search_box = blobs[b].bbox;
                search_box.pad(gridsize, gridsize);
                // Any partition in the noise grid makes the blob noise material.
                if !crate::textord::colpartitiongrid::find_overlapping_partitions(
                    &noise_grid,
                    &search_box,
                    usize::MAX,
                )
                .is_empty()
                {
                    diacritics.push(b);
                }
            }
            return Some(diacritics);
        }
        None
    }

    /// `MergeDiacritics` (strokewidth.cpp:1764): every diacritic whose base
    /// character is owned by a partition — and which is not block owned — joins
    /// that partition, whose box may grow, so it is taken out of the grid and
    /// re-inserted. The base-character links are cleared either way. Returns the
    /// diacritics that merged.
    pub fn merge_diacritics(
        blobs: &mut [PartBlob],
        part_grid: &mut crate::textord::colpartitiongrid::ColPartitionGrid,
        noise_order: &[usize],
    ) -> Vec<usize> {
        let mut merged: Vec<usize> = Vec::new();
        for &b in noise_order {
            let Some(base) = blobs[b].base_char_blob else {
                continue;
            };
            let Some(part) = blobs[base]
                .owner
                .and_then(|o| part_grid.partition_opt(o).cloned())
            else {
                // The base character's partition is gone, which is the C++'s
                // null owner: there is nothing to merge into.
                blobs[b].base_char_blob = None;
                continue;
            };
            let part_idx = blobs[base].owner.expect("the owner was just found");
            if !part.block_owned && blobs[b].owner.is_none() && blobs[b].is_diacritic() {
                // The partition leaves the grid because its box may change.
                part_grid.remove_partition(part_idx);
                part_grid.partition_mut(part_idx).add_box(blobs, b);
                blobs[b].region = part.blob_type();
                blobs[b].flow = part.flow;
                blobs[b].owner = Some(part_idx);
                part_grid.insert_registered(part_idx, true, true);
                merged.push(b);
            }
            // Clear the link before any blobs get deleted.
            blobs[b].base_char_blob = None;
        }
        merged
    }

    /// `StrokeWidth::TestVerticalTextDirection` (strokewidth.cpp:211): whether the
    /// page reads vertically — the uniquely vertical blobs against a fraction of
    /// all oriented blobs. Returns the verdict and the blobs to hand to the
    /// orientation detector.
    pub fn test_vertical_text_direction(
        blobs: &[PartBlob],
        normal_order: &[usize],
        large_order: &[usize],
        find_vertical_text_ratio: f64,
    ) -> (bool, Vec<usize>) {
        let mut vertical_boxes = 0;
        let mut horizontal_boxes = 0;
        let mut vertical: Vec<usize> = Vec::new();
        let mut horizontal: Vec<usize> = Vec::new();
        let mut nondescript: Vec<usize> = Vec::new();
        Self::collect_horiz_vert_blobs(
            blobs,
            normal_order,
            &mut vertical_boxes,
            &mut horizontal_boxes,
            &mut vertical,
            &mut horizontal,
            &mut nondescript,
        );
        Self::collect_horiz_vert_blobs(
            blobs,
            large_order,
            &mut vertical_boxes,
            &mut horizontal_boxes,
            &mut vertical,
            &mut horizontal,
            &mut nondescript,
        );
        if vertical_boxes == 0 && horizontal_boxes == 0 {
            // Only nondescript blobs are available, so return those.
            return (false, nondescript);
        }
        let min_vert_boxes =
            ((vertical_boxes + horizontal_boxes) as f64 * find_vertical_text_ratio) as i32;
        if vertical_boxes >= min_vert_boxes {
            (true, vertical)
        } else {
            (false, horizontal)
        }
    }

    /// strokewidth.cpp:56-72 — the broken-CJK repair constants.
    pub const K_STROKE_WIDTH_FRACTION_CJK: f64 = 0.25;
    pub const K_STROKE_WIDTH_CJK: f64 = 2.0;
    pub const K_CJK_BROKEN_DISTANCE_FRACTION: f64 = 0.25;
    pub const K_CJK_MAX_COMPONENTS: usize = 8;
    pub const K_CJK_ASPECT_RATIO: f64 = 1.25;
    pub const K_CJK_ASPECT_RATIO_INCREASE: f64 = 1.0625;
    pub const K_MAX_CJK_SIZE_RATIO: i32 = 5;
    pub const K_BROKEN_CJK_ITERATION_FRACTION: f64 = 0.125;

    /// `StrokeWidth::AccumulateOverlaps` (strokewidth.cpp:719): collect the blobs
    /// that overlap or lie within `max_dist` of the box, merging their boxes into
    /// it. The search stops once a nearest blob is known in all four directions,
    /// and the whole set is rejected when the final box overlaps one of those
    /// nearests. Returns (the merged box, the blobs to merge), or None when the
    /// result is not acceptable.
    pub fn accumulate_overlaps(
        grid: &BlobGrid,
        blobs: &[PartBlob],
        not_this: usize,
        max_size: i32,
        max_dist: i32,
    ) -> Option<(GridBox, Vec<usize>)> {
        // strokewidth.cpp:60.
        const K_CJK_RADIUS: i32 = 2;
        let mut bbox = blobs[not_this].bbox;
        // While searching, nearests holds the nearest failed blob per direction.
        let mut nearests: [Option<usize>; crate::textord::colpartition::BND_COUNT] =
            [None; crate::textord::colpartition::BND_COUNT];
        let (x, y) = ((bbox.left + bbox.right) / 2, (bbox.bottom + bbox.top) / 2);
        let mut found: Vec<usize> = Vec::new();
        let mut radsearch = GridSearch::new(grid);
        radsearch.start_rad_search(x, y, K_CJK_RADIUS);
        while let Some(n) = radsearch.next_rad_search() {
            if n == not_this {
                continue;
            }
            let nbox = blobs[n].bbox;
            let (x_gap, y_gap, acceptable) =
                Self::acceptable_cjk_merge(&bbox, &nbox, max_size, max_dist);
            if acceptable {
                // Close enough to call overlapping: merge the boxes.
                bbox = bbox.union(&nbox);
                Self::add_sorted_by_box_left(&mut found, n, blobs);
                // Since we merged, some of the nearests may now be mergeable too.
                let mut dir = 0usize;
                while dir < nearests.len() {
                    if let Some(near) = nearests[dir] {
                        let nnbox = blobs[near].bbox;
                        if Self::acceptable_cjk_merge(&bbox, &nnbox, max_size, max_dist).2 {
                            bbox = bbox.union(&nnbox);
                            Self::add_sorted_by_box_left(&mut found, near, blobs);
                            nearests[dir] = None;
                            dir = 0; // Restart the search.
                            continue;
                        }
                    }
                    dir += 1;
                }
            } else if x_gap < 0 && x_gap <= y_gap {
                // A vertical neighbour: record the nearest.
                let dir = if nbox.top > bbox.top {
                    BlobNeighbourDir::Above
                } else {
                    BlobNeighbourDir::Below
                };
                let better = match nearests[dir as usize] {
                    None => true,
                    Some(near) => y_gap < bbox.y_gap(&blobs[near].bbox),
                };
                if better {
                    nearests[dir as usize] = Some(n);
                }
            } else if y_gap < 0 && y_gap <= x_gap {
                // A horizontal neighbour: record the nearest.
                let dir = if nbox.left > bbox.left {
                    BlobNeighbourDir::Right
                } else {
                    BlobNeighbourDir::Left
                };
                let better = match nearests[dir as usize] {
                    None => true,
                    Some(near) => x_gap < bbox.x_gap(&blobs[near].bbox),
                };
                if better {
                    nearests[dir as usize] = Some(n);
                }
            }
            // With a nearest in every direction the search is over.
            if nearests.iter().all(|n| n.is_some()) {
                break;
            }
        }
        // A final overlap with any nearest is not allowed.
        for near in nearests.iter().flatten() {
            if bbox.overlaps(&blobs[*near].bbox) {
                return None;
            }
        }
        Some((bbox, found))
    }

    /// The C++ `add_sorted(SortByBoxLeft, unique=true, …)`: insert by box left,
    /// without duplicates.
    fn add_sorted_by_box_left(out: &mut Vec<usize>, idx: usize, blobs: &[PartBlob]) {
        if out.contains(&idx) {
            return;
        }
        let left = blobs[idx].bbox.left;
        let pos = out.partition_point(|&o| blobs[o].bbox.left <= left);
        out.insert(pos, idx);
    }

    /// `TBOX::rotate` (rect.cpp) for a rotation that is a multiple of 90 degrees:
    /// rotate both corners and rebuild the box from them.
    fn rotate_box(boxed: GridBox, rotation: (f64, f64)) -> GridBox {
        let rot = |pt: (i32, i32)| {
            (
                (f64::from(pt.0) * rotation.0 - f64::from(pt.1) * rotation.1) as i32,
                (f64::from(pt.0) * rotation.1 + f64::from(pt.1) * rotation.0) as i32,
            )
        };
        let a = rot((boxed.left, boxed.bottom));
        let b = rot((boxed.right, boxed.top));
        GridBox {
            left: a.0.min(b.0),
            bottom: a.1.min(b.1),
            right: a.0.max(b.0),
            top: a.1.max(b.1),
        }
    }

    /// `StrokeWidth::FixBrokenCJK` (strokewidth.cpp:587): merge the fragments that
    /// together form one CJK character — the master takes the union of the boxes
    /// and the others are marked noise for deletion. Returns true when enough
    /// merged for another pass to be worthwhile, since the size estimate improves.
    ///
    /// The C++ merges the outlines themselves and re-derives the box; the port's
    /// blobs carry no outlines, so the merge is the box union.
    pub fn fix_broken_cjk(
        grid: &mut BlobGrid,
        blobs: &mut [PartBlob],
        normal_order: &[usize],
        rerotation: (f64, f64),
    ) -> bool {
        let median_height = Self::upper_quartile_cjk_size(grid.base.gridsize, blobs, normal_order);
        let max_dist = (f64::from(median_height) * Self::K_CJK_BROKEN_DISTANCE_FRACTION) as i32;
        let max_height = (f64::from(median_height) * Self::K_CJK_ASPECT_RATIO) as i32;
        let mut num_fixed = 0;
        for &b in normal_order {
            let Some((merged_box, overlapped)) =
                Self::accumulate_overlaps(grid, blobs, b, max_height, max_dist)
            else {
                continue;
            };
            if overlapped.is_empty() {
                continue;
            }
            // The final box must be roughly square.
            if f64::from(merged_box.width())
                > f64::from(merged_box.height()) * Self::K_CJK_ASPECT_RATIO
                || f64::from(merged_box.height())
                    > f64::from(merged_box.width()) * Self::K_CJK_ASPECT_RATIO
            {
                continue;
            }
            // There can't be too many blobs to merge.
            if overlapped.len() >= Self::K_CJK_MAX_COMPONENTS {
                continue;
            }
            // The stroke widths must match amongst the join candidates.
            if !overlapped.iter().all(|&n| {
                blobs[b].matching_stroke_width(
                    &blobs[n],
                    Self::K_STROKE_WIDTH_FRACTION_CJK,
                    Self::K_STROKE_WIDTH_CJK,
                )
            }) {
                continue; // Not good enough.
            }
            // Merge all the candidates into the blob; it leaves the grid and is
            // re-inserted afterwards so the grid stays consistent.
            grid.remove_id_from_cells(b);
            for &n in &overlapped {
                grid.remove_id_from_cells(n);
                // Mark the absorbed blob for deletion.
                blobs[n].region = BlobRegionType::Noise;
                let n_box = blobs[n].bbox;
                blobs[b].bbox = blobs[b].bbox.union(&n_box);
                if rerotation != (1.0, 0.0) {
                    blobs[b].bbox = Self::rotate_box(blobs[b].bbox, rerotation);
                }
            }
            grid.insert_box_with_id(blobs[b].bbox, b, true, true);
            num_fixed += 1;
        }
        // Count the blobs that are still there.
        let num_remaining = normal_order
            .iter()
            .filter(|&&b| blobs[b].region != BlobRegionType::Noise)
            .count() as i32;
        f64::from(num_fixed) > f64::from(num_remaining) * Self::K_BROKEN_CJK_ITERATION_FRACTION
    }

    /// `UpperQuartileCJKSize` (strokewidth.cpp:568): the upper quartile height of
    /// the blobs that are roughly square, which estimates the character size.
    pub fn upper_quartile_cjk_size(gridsize: i32, blobs: &[PartBlob], order: &[usize]) -> i32 {
        let mut sizes = Stats::new(0, gridsize * Self::K_MAX_CJK_SIZE_RATIO - 1);
        for &b in order {
            let boxed = blobs[b].bbox;
            let (width, height) = (boxed.width(), boxed.height());
            if f64::from(width) <= f64::from(height) * Self::K_CJK_ASPECT_RATIO
                && f64::from(height) < f64::from(width) * Self::K_CJK_ASPECT_RATIO
            {
                sizes.add(height, 1);
            }
        }
        Self::round_half_up(sizes.ile(0.75))
    }

    /// `AcceptableCJKMerge` (strokewidth.cpp:687): the two boxes are close enough
    /// in both axes, small enough once merged, and their merged aspect ratio is no
    /// worse by much — so merging them plausibly repairs a broken CJK character.
    /// Returns (x_gap, y_gap, verdict), the gaps being reported either way.
    pub fn acceptable_cjk_merge(
        bbox: &GridBox,
        nbox: &GridBox,
        max_size: i32,
        max_dist: i32,
    ) -> (i32, i32, bool) {
        let x_gap = bbox.x_gap(nbox);
        let y_gap = bbox.y_gap(nbox);
        let merged = nbox.union(bbox);
        if x_gap <= max_dist
            && y_gap <= max_dist
            && merged.width() <= max_size
            && merged.height() <= max_size
        {
            // Close enough to call overlapping. Check the aspect ratios.
            let mut old_ratio = f64::from(bbox.width()) / f64::from(bbox.height());
            if old_ratio < 1.0 {
                old_ratio = 1.0 / old_ratio;
            }
            let mut new_ratio = f64::from(merged.width()) / f64::from(merged.height());
            if new_ratio < 1.0 {
                new_ratio = 1.0 / new_ratio;
            }
            if new_ratio <= old_ratio * Self::K_CJK_ASPECT_RATIO_INCREASE {
                return (x_gap, y_gap, true);
            }
        }
        (x_gap, y_gap, false)
    }

    /// `StrokeWidth::FindTextlineDirectionAndFixBrokenCJK` (strokewidth.cpp:158):
    /// put the remaining blobs into the grid, repair the torn CJK characters
    /// while asked, then settle every blob's flow direction; the grid is
    /// emptied again for the rotation or leader passes.
    #[allow(clippy::too_many_arguments)]
    pub fn find_textline_direction_and_fix_broken_cjk(
        &mut self,
        blobs: &mut [PartBlob],
        normal_order: &[usize],
        large_order: &[usize],
        cjk_merge: bool,
        vertical_only: bool,
        horizontal_only: bool,
        rerotation: (f64, f64),
        outline: &dyn Fn(usize) -> (i32, i32),
    ) {
        // Setup the grid with the remaining (non-noise) blobs.
        for &b in normal_order.iter().chain(large_order.iter()) {
            let boxed = blobs[b].bbox;
            self.grid.insert_box_with_id(boxed, b, true, true);
        }
        // Repair broken CJK characters if needed; each pass improves the size
        // estimate, so keep going while it is worth it.
        while cjk_merge && Self::fix_broken_cjk(&mut self.grid, blobs, normal_order, rerotation) {}
        // Grade the blobs by inspection of neighbours.
        find_textline_flow_direction(
            blobs,
            &self.grid,
            normal_order,
            self.grid.base.gridsize,
            vertical_only,
            horizontal_only,
            outline,
        );
        // Clear the grid ready for rotation or leader finding.
        self.grid.clear_cells();
    }

    /// `StrokeWidth::FindInitialPartitions` (strokewidth.cpp:1273): build the
    /// partitions — the text chains first, then the merges, the diacritic and
    /// noise passes, the leftover blobs and more merging — smoothing the
    /// region types between the stages. `evaluate` is the projection's
    /// partition evaluation; `count_pixels` and `blank_in_between` are the
    /// non-text map queries. The big parts are appended to `big_parts`.
    ///
    /// Returns `Noise` when noise was found and removed, which tells the
    /// caller to rebuild and run the pass once more without noise detection.
    #[allow(clippy::too_many_arguments)]
    pub fn find_initial_partitions(
        &mut self,
        part_grid: &mut crate::textord::colpartitiongrid::ColPartitionGrid,
        blobs: &mut [PartBlob],
        normal_order: &[usize],
        large_order: &[usize],
        noise_order: &[usize],
        projection: &crate::textord::textlineprojection::TextlineProjection,
        evaluate: &dyn Fn(&ColPartition) -> i32,
        find_problems: bool,
        vertical_only: bool,
        horizontal_only: bool,
        count_pixels: &dyn Fn(&GridBox) -> i32,
        blank_in_between: &dyn Fn(&GridBox, &GridBox) -> bool,
        first_owner: usize,
        big_parts: &mut Vec<ColPartition>,
    ) -> PartitionFindResult {
        // The C++'s full searches walk the stroke-width grid top-down — high
        // grid row to low — and left-to-right within a row band (bbgrid.h
        // GridSearch::StartFullSearch), so every text line is entered at its
        // leftmost blob and claimed whole. The bucket order the callers hand
        // over instead starts chains mid-line (its x=232 column trace arrives
        // before the line's 111/137/176/205), and each claim cuts the row in
        // half, which is what shattered every line into 4+4 partitions.
        let gridsize = self.grid.base.gridsize.max(1);
        let mut search_order: Vec<usize> = normal_order.to_vec();
        search_order.sort_by(|&a, &b| {
            let (pa, pb) = (blobs[a].bbox, blobs[b].bbox);
            let ga = (pa.top - self.grid.base.bleft.1).div_euclid(gridsize);
            let gb = (pb.top - self.grid.base.bleft.1).div_euclid(gridsize);
            ga.cmp(&gb)
                .reverse()
                .then(pa.left.cmp(&pb.left))
                .then(pa.bottom.cmp(&pb.bottom))
        });
        if !horizontal_only {
            for part in find_vertical_text_chains(blobs, &search_order) {
                let mut part = part;
                // The C++'s FindVerticalTextChains ends by completing the
                // partition (strokewidth.cpp:1405), which is what gives it its
                // region and flow types. Without it the partition stays
                // BTFT_NONE, and the single-column backup — which only takes a
                // text inflow partition — is never made, so the no-tab-stop page
                // never gets its wide column.
                let owner = first_owner + part_grid.len();
                complete_partition(
                    blobs,
                    &mut part,
                    evaluate,
                    vertical_only,
                    horizontal_only,
                    owner,
                );
                part_grid.insert_partition(part);
            }
        }
        if !vertical_only {
            for part in find_horizontal_text_chains(blobs, &search_order) {
                let mut part = part;
                let owner = first_owner + part_grid.len();
                complete_partition(
                    blobs,
                    &mut part,
                    evaluate,
                    vertical_only,
                    horizontal_only,
                    owner,
                );
                part_grid.insert_partition(part);
            }
        }

        let grid_box = GridBox {
            left: self.grid.base.bleft.0,
            bottom: self.grid.base.bleft.1,
            right: self.grid.base.tright.0,
            top: self.grid.base.tright.1,
        };
        let mut found = part_grid.split_overlapping_partitions(blobs, first_owner);
        let box_cb = |part: &ColPartition, boxed: &mut GridBox| orientation_search_box(part, boxed);
        let confirm_cb = |p1: &ColPartition, p2: &ColPartition, blobs: &[PartBlob]| {
            Self::confirm_easy_merge(p1, p2, blobs, blank_in_between)
        };
        part_grid.merges(&box_cb, &confirm_cb, blobs);
        // `RemoveLargeUnusedBlobs` walks `block->large_blobs` only
        // (strokewidth.cpp:1792). Passing the normal blobs here moved every
        // unchained medium blob — isolated one- and two-character words such
        // as table cells — into a big partition that never reaches the page,
        // before `PartitionRemainingBlobs` could claim it.
        found.extend(remove_large_unused_blobs(
            blobs,
            large_order,
            first_owner + found.len(),
        ));
        while part_grid.grid_smooth_neighbours(
            BlobTextFlowType::Chain,
            blobs,
            count_pixels,
            blank_in_between,
        ) {}
        while part_grid.grid_smooth_neighbours(
            BlobTextFlowType::Neighbours,
            blobs,
            count_pixels,
            blank_in_between,
        ) {}
        let (pre_overlap, _) = part_grid.compute_total_overlap(false);
        self.test_diacritics(
            part_grid,
            blobs,
            noise_order,
            normal_order,
            projection,
            blank_in_between,
        );
        Self::merge_diacritics(blobs, part_grid, noise_order);
        if find_problems
            && Self::detect_and_remove_noise(
                blobs,
                part_grid,
                pre_overlap,
                &grid_box,
                noise_order,
                self.grid.base.gridsize,
            )
            .is_some()
        {
            return PartitionFindResult::Noise;
        }
        for part in partition_remaining_blobs(
            blobs,
            normal_order,
            self.grid.base.gridsize,
            evaluate,
            vertical_only,
            horizontal_only,
            first_owner + found.len(),
        ) {
            part_grid.insert_partition(part);
        }
        found.extend(part_grid.split_overlapping_partitions(blobs, first_owner + found.len()));
        part_grid.merges(&box_cb, &confirm_cb, blobs);
        while part_grid.grid_smooth_neighbours(
            BlobTextFlowType::Chain,
            blobs,
            count_pixels,
            blank_in_between,
        ) {}
        while part_grid.grid_smooth_neighbours(
            BlobTextFlowType::Neighbours,
            blobs,
            count_pixels,
            blank_in_between,
        ) {}
        // Now eliminate strong stuff in a sea of the opposite.
        while part_grid.grid_smooth_neighbours(
            BlobTextFlowType::StrongChain,
            blobs,
            count_pixels,
            blank_in_between,
        ) {}
        big_parts.extend(found);
        PartitionFindResult::Ok
    }

    /// `StrokeWidth::GradeBlobsIntoPartitions` (strokewidth.cpp:344): the driver
    /// that grades the blobs into partitions — repair the CJK, settle the flow
    /// direction, build the projection, move the blobs that hang off the
    /// textlines away, and run the partition search, rebuilding and retrying
    /// once when noise was found.
    ///
    /// `move_non_textline_blobs` reports the blobs it moved so the caller can
    /// put them on the noise list, exactly as the C++ moves them between lists.
    #[allow(clippy::too_many_arguments)]
    pub fn grade_blobs_into_partitions(
        &mut self,
        part_grid: &mut crate::textord::colpartitiongrid::ColPartitionGrid,
        projection: &mut crate::textord::textlineprojection::TextlineProjection,
        blobs: &mut [PartBlob],
        normal_order: &[usize],
        large_order: &[usize],
        noise_order: &[usize],
        cjk_script: bool,
        vertical_only: bool,
        horizontal_only: bool,
        find_problems: bool,
        rerotation: (f64, f64),
        image_box: &GridBox,
        nontext: &dyn Fn(i32, i32) -> bool,
        count_pixels: &dyn Fn(&GridBox) -> i32,
        blank_in_between: &dyn Fn(&GridBox, &GridBox) -> bool,
        outline: &dyn Fn(usize) -> (i32, i32),
        evaluate: &dyn Fn(&ColPartition) -> i32,
        first_owner: usize,
        big_parts: &mut Vec<ColPartition>,
    ) -> PartitionFindResult {
        // Clear and re-insert to take advantage of the tab stops in the blobs.
        // The grid holds the remaining non-noise, non-leader blobs.
        let insert = |grid: &mut BlobGrid, blobs: &[PartBlob], skip: &[usize]| {
            for &b in normal_order.iter().chain(large_order.iter()) {
                if skip.contains(&b) {
                    continue;
                }
                grid.insert_box_with_id(blobs[b].bbox, b, true, true);
            }
        };
        self.grid.clear_cells();
        insert(&mut self.grid, blobs, &[]);
        // Run the CJK repair again if the page is CJK.
        if cjk_script {
            Self::fix_broken_cjk(&mut self.grid, blobs, normal_order, rerotation);
        }
        find_textline_flow_direction(
            blobs,
            &self.grid,
            normal_order,
            self.grid.base.gridsize,
            vertical_only,
            horizontal_only,
            outline,
        );
        projection.construct_projection(blobs, normal_order, rerotation, image_box, nontext);
        // Blobs that hang off the textlines are no longer textline material.
        let moved = projection.move_non_textline_blobs(blobs, normal_order);
        // Clear and re-insert to take advantage of the removed blobs.
        self.grid.clear_cells();
        insert(&mut self.grid, blobs, &moved);
        find_textline_flow_direction(
            blobs,
            &self.grid,
            normal_order,
            self.grid.base.gridsize,
            vertical_only,
            horizontal_only,
            outline,
        );
        let result = self.find_initial_partitions(
            part_grid,
            blobs,
            normal_order,
            large_order,
            noise_order,
            projection,
            evaluate,
            find_problems,
            vertical_only,
            horizontal_only,
            count_pixels,
            blank_in_between,
            first_owner,
            big_parts,
        );
        if result == PartitionFindResult::Noise {
            // Noise was found and removed, so rebuild and go again without
            // looking for problems.
            self.grid.clear_cells();
            insert(&mut self.grid, blobs, &moved);
            find_textline_flow_direction(
                blobs,
                &self.grid,
                normal_order,
                self.grid.base.gridsize,
                vertical_only,
                horizontal_only,
                outline,
            );
            return self.find_initial_partitions(
                part_grid,
                blobs,
                normal_order,
                large_order,
                noise_order,
                projection,
                evaluate,
                false,
                vertical_only,
                horizontal_only,
                count_pixels,
                blank_in_between,
                first_owner,
                big_parts,
            );
        }
        result
    }

    /// `StrokeWidth::GradeBlobsIntoPartitions` (strokewidth.cpp:344) with the
    /// projection doing its own partition evaluation.
    ///
    /// The C++ reaches its `projection_` member inside
    /// `MakePartitionsFromCellList`, so the evaluation is never passed in. The
    /// callback-taking form above cannot be driven that way: the caller would
    /// have to hold `&mut projection` for the construction and a closure
    /// borrowing the same projection at once. This form mirrors the C++ body
    /// and supplies `EvaluateColPartition` itself.
    #[allow(clippy::too_many_arguments)]
    pub fn grade_blobs_into_partitions_with_projection(
        &mut self,
        part_grid: &mut crate::textord::colpartitiongrid::ColPartitionGrid,
        projection: &mut crate::textord::textlineprojection::TextlineProjection,
        blobs: &mut [PartBlob],
        normal_order: &[usize],
        large_order: &[usize],
        noise_order: &[usize],
        cjk_script: bool,
        vertical_only: bool,
        horizontal_only: bool,
        find_problems: bool,
        rerotation: (f64, f64),
        image_box: &GridBox,
        nontext: &dyn Fn(i32, i32) -> bool,
        count_pixels: &dyn Fn(&GridBox) -> i32,
        blank_in_between: &dyn Fn(&GridBox, &GridBox) -> bool,
        outline: &dyn Fn(usize) -> (i32, i32),
        first_owner: usize,
        big_parts: &mut Vec<ColPartition>,
    ) -> PartitionFindResult {
        // Clear and re-insert to take advantage of the tab stops in the blobs.
        let insert = |grid: &mut BlobGrid, blobs: &[PartBlob], skip: &[usize]| {
            for &b in normal_order.iter().chain(large_order.iter()) {
                if skip.contains(&b) {
                    continue;
                }
                grid.insert_box_with_id(blobs[b].bbox, b, true, true);
            }
        };
        self.grid.clear_cells();
        insert(&mut self.grid, blobs, &[]);
        // Run the CJK repair again if the page is CJK.
        if cjk_script {
            Self::fix_broken_cjk(&mut self.grid, blobs, normal_order, rerotation);
        }
        find_textline_flow_direction(
            blobs,
            &self.grid,
            normal_order,
            self.grid.base.gridsize,
            vertical_only,
            horizontal_only,
            outline,
        );
        projection.construct_projection(blobs, normal_order, rerotation, image_box, nontext);
        // Blobs that hang off the textlines are no longer textline material.
        let moved = projection.move_non_textline_blobs(blobs, normal_order);
        // Clear and re-insert to take advantage of the removed blobs.
        self.grid.clear_cells();
        insert(&mut self.grid, blobs, &moved);
        find_textline_flow_direction(
            blobs,
            &self.grid,
            normal_order,
            self.grid.base.gridsize,
            vertical_only,
            horizontal_only,
            outline,
        );
        // The projection is built by now, so it can answer for the partitions
        // just as the C++'s member state does.
        let evaluate = |part: &ColPartition| projection.evaluate_col_partition(part);
        let result = self.find_initial_partitions(
            part_grid,
            blobs,
            normal_order,
            large_order,
            noise_order,
            projection,
            &evaluate,
            find_problems,
            vertical_only,
            horizontal_only,
            count_pixels,
            blank_in_between,
            first_owner,
            big_parts,
        );
        if result == PartitionFindResult::Noise {
            // Noise was found and removed, so rebuild and go again without
            // looking for problems.
            self.grid.clear_cells();
            insert(&mut self.grid, blobs, &moved);
            find_textline_flow_direction(
                blobs,
                &self.grid,
                normal_order,
                self.grid.base.gridsize,
                vertical_only,
                horizontal_only,
                outline,
            );
            let evaluate = |part: &ColPartition| projection.evaluate_col_partition(part);
            return self.find_initial_partitions(
                part_grid,
                blobs,
                normal_order,
                large_order,
                noise_order,
                projection,
                &evaluate,
                false,
                vertical_only,
                horizontal_only,
                count_pixels,
                blank_in_between,
                first_owner,
                big_parts,
            );
        }
        result
    }

    /// `StrokeWidth::SetNeighboursOnMediumBlobs` (strokewidth.cpp:144): a
    /// preliminary stroke-width neighbour detection over the medium blobs,
    /// which the caller has inserted into this finder's grid; the grid is
    /// emptied again afterwards.
    pub fn set_neighbours_on_medium_blobs(&mut self, blobs: &mut [PartBlob], order: &[usize]) {
        for &b in order {
            set_neighbours(blobs, &self.grid, false, false, b);
        }
        self.grid.clear_cells();
    }

    /// `StrokeWidth::InsertBlobs` (strokewidth.cpp:521): put the block's
    /// normal and large blobs into the grid.
    pub fn insert_blobs(&mut self, blobs: &[GridBox], large_blobs: &[GridBox]) {
        self.grid.insert_blob_list(blobs);
        self.grid.insert_blob_list(large_blobs);
    }
}

/// `PartitionFindResult` (strokewidth.h:41) — the outcome of the grading pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartitionFindResult {
    /// Everything is OK.
    Ok,
    /// Skew was detected and rotated.
    Skew,
    /// Noise was detected and removed.
    Noise,
}

/// `ImageFind::CountPixelsInRotatedBox` (imagefind.cpp:454): how many set
/// pixels of the non-text map lie inside `boxed`. `nontext` answers whether a
/// map pixel is set, in the map's own top-down coordinates.
pub fn count_pixels_in_rotated_box(
    boxed: &GridBox,
    im_box: &GridBox,
    rotation: (f64, f64),
    nontext: &dyn Fn(i32, i32) -> bool,
) -> i32 {
    // Rotate a box by an exact multiple of 90 degrees.
    let rotate = |b: GridBox| {
        let rot = |pt: (i32, i32)| {
            (
                (f64::from(pt.0) * rotation.0 - f64::from(pt.1) * rotation.1) as i32,
                (f64::from(pt.0) * rotation.1 + f64::from(pt.1) * rotation.0) as i32,
            )
        };
        let a = rot((b.left, b.bottom));
        let c = rot((b.right, b.top));
        GridBox {
            left: a.0.min(c.0),
            bottom: a.1.min(c.1),
            right: a.0.max(c.0),
            top: a.1.max(c.1),
        }
    };
    // Intersect the box with the image box first.
    let boxed = boxed.intersection(im_box);
    if boxed.right < boxed.left || boxed.top < boxed.bottom {
        return 0; // A null box has no pixels.
    }
    let boxed = rotate(boxed);
    let rotated_im_box = rotate(*im_box);
    // Map the box into the map's top-down coordinates.
    let x0 = boxed.left - rotated_im_box.left;
    let y0 = rotated_im_box.top - boxed.top;
    let mut count = 0;
    for y in 0..boxed.height() {
        for x in 0..boxed.width() {
            if nontext(x0 + x, y0 + y) {
                count += 1;
            }
        }
    }
    count
}

/// `ImageFind::BlankImageInBetween` (imagefind.cpp:432): true when no non-text
/// pixel lies in the gap between the two boxes, which is the
/// `StrokeWidth::NoNoiseInBetween` test the merge and diacritic passes use.
///
/// The C++ takes the Leptonica non-text map; the port takes a predicate over
/// its pixels.
pub fn blank_image_in_between(
    box1: &GridBox,
    box2: &GridBox,
    im_box: &GridBox,
    rotation: (f64, f64),
    nontext: &dyn Fn(i32, i32) -> bool,
) -> bool {
    let mut search_box = box1.union(box2);
    if box1.x_gap(box2) >= box1.y_gap(box2) {
        if box1.x_gap(box2) <= 0 {
            return true; // The boxes already touch in x.
        }
        search_box.left = box1.right.min(box2.right);
        search_box.right = box1.left.max(box2.left);
    } else {
        if box1.y_gap(box2) <= 0 {
            return true; // The boxes already touch in y.
        }
        search_box.top = box1.bottom.max(box2.bottom);
        search_box.bottom = box1.top.min(box2.top);
    }
    count_pixels_in_rotated_box(&search_box, im_box, rotation, nontext) == 0
}

/// strokewidth.cpp:97 — the neighbour count below which the gap evidence is
/// too thin to use.
const K_MOSTLY_ONE_DIR_RATIO: usize = 3;

/// `ListNeighbours` (strokewidth.cpp:1063): the blob's direct neighbours,
/// kept in box-left order and without duplicates.
pub fn list_neighbours(blobs: &[PartBlob], blob: usize, out: &mut Vec<usize>) {
    let mut found: Vec<usize> = Vec::new();
    for dir in [
        BlobNeighbourDir::Left,
        BlobNeighbourDir::Below,
        BlobNeighbourDir::Right,
        BlobNeighbourDir::Above,
    ] {
        if let Some(n) = blobs[blob].neighbour(dir) {
            found.push(n);
        }
    }
    found.sort_by(|&a, &b| blobs[a].bbox.left.cmp(&blobs[b].bbox.left));
    for n in found {
        if !out.contains(&n) {
            out.push(n);
        }
    }
}

/// `List2ndNeighbours` (strokewidth.cpp:1074): the first and second order
/// neighbours.
pub fn list_2nd_neighbours(blobs: &[PartBlob], blob: usize, out: &mut Vec<usize>) {
    list_neighbours(blobs, blob, out);
    for dir in [
        BlobNeighbourDir::Left,
        BlobNeighbourDir::Below,
        BlobNeighbourDir::Right,
        BlobNeighbourDir::Above,
    ] {
        if let Some(n) = blobs[blob].neighbour(dir) {
            list_neighbours(blobs, n, out);
        }
    }
}

/// `List3rdNeighbours` (strokewidth.cpp:1086): the first, second and third
/// order neighbours.
pub fn list_3rd_neighbours(blobs: &[PartBlob], blob: usize, out: &mut Vec<usize>) {
    list_2nd_neighbours(blobs, blob, out);
    for dir in [
        BlobNeighbourDir::Left,
        BlobNeighbourDir::Below,
        BlobNeighbourDir::Right,
        BlobNeighbourDir::Above,
    ] {
        if let Some(n) = blobs[blob].neighbour(dir) {
            list_2nd_neighbours(blobs, n, out);
        }
    }
}

/// `CountNeighbourGaps` (strokewidth.cpp:1099): count the neighbours whose
/// gaps are clear evidence of horizontalness or verticalness. Too few
/// neighbours yield no evidence at all.
pub fn count_neighbour_gaps(blobs: &[PartBlob], neighbours: &[usize]) -> (i32, i32) {
    let mut pure_h_count = 0;
    let mut pure_v_count = 0;
    if neighbours.len() <= K_MOSTLY_ONE_DIR_RATIO {
        return (pure_h_count, pure_v_count);
    }
    for &idx in neighbours {
        let blob = &blobs[idx];
        let (h_min, h_max, v_min, v_max) = blob.min_max_gaps_clipped(blobs);
        if h_max < v_min || blob.leader_on_left || blob.leader_on_right {
            // Horizontal gaps are clear winners.
            pure_h_count += 1;
        } else if v_max < h_min {
            // Vertical gaps are clear winners.
            pure_v_count += 1;
        }
    }
    (pure_h_count, pure_v_count)
}

/// `SmoothNeighbourTypes` (strokewidth.cpp:1231): fix a blob's flow type
/// from its second-order neighbours. Only ambiguous blobs are touched unless
/// `reset_all`, and the winning direction must not be forbidden by the page
/// segmentation mode (`vertical_only`/`horizontal_only` mirror the C++
/// `FindingVerticalOnly`/`FindingHorizontalOnly`).
pub fn smooth_neighbour_types(
    blobs: &mut [PartBlob],
    blob: usize,
    reset_all: bool,
    vertical_only: bool,
    horizontal_only: bool,
) {
    if (blobs[blob].vert_possible && blobs[blob].horz_possible) || reset_all {
        // There are both directions, so try to fix it.
        let mut neighbours: Vec<usize> = Vec::new();
        list_2nd_neighbours(blobs, blob, &mut neighbours);
        let (pure_h_count, pure_v_count) = count_neighbour_types(blobs, &neighbours);
        if pure_h_count > pure_v_count && !vertical_only {
            // Horizontal wins: clear the vertical possibility.
            blobs[blob].vert_possible = false;
            blobs[blob].horz_possible = true;
        } else if pure_v_count > pure_h_count && !horizontal_only {
            // Vertical wins: clear the horizontal possibility.
            blobs[blob].horz_possible = false;
            blobs[blob].vert_possible = true;
        }
    }
}

/// `MutualUnusedVNeighbour` (strokewidth.cpp:1393): the neighbour in `dir`
/// when it is unowned, not uniquely horizontal, and points back.
pub fn mutual_unused_v_neighbour(
    blobs: &[PartBlob],
    blob: usize,
    dir: BlobNeighbourDir,
) -> Option<usize> {
    let next_blob = blobs[blob].neighbour(dir)?;
    if blobs[next_blob].owner.is_some() || blobs[next_blob].uniquely_horizontal() {
        return None;
    }
    if blobs[next_blob].neighbour(dir_other_way(dir)) == Some(blob) {
        return Some(next_blob);
    }
    None
}

/// `MutualUnusedHNeighbour` (strokewidth.cpp:1439): the mirror of
/// `mutual_unused_v_neighbour`.
pub fn mutual_unused_h_neighbour(
    blobs: &[PartBlob],
    blob: usize,
    dir: BlobNeighbourDir,
) -> Option<usize> {
    let next_blob = blobs[blob].neighbour(dir)?;
    if blobs[next_blob].owner.is_some() || blobs[next_blob].uniquely_vertical() {
        return None;
    }
    if blobs[next_blob].neighbour(dir_other_way(dir)) == Some(blob) {
        return Some(next_blob);
    }
    None
}

/// `FindVerticalTextChains` (strokewidth.cpp:1405): link mutually vertical
/// neighbours into vertical-text partitions, claiming their boxes so no blob
/// joins two chains.
///
/// The C++ finishes each chain with `CompletePartition`, whose projection
/// evaluation comes from `TextlineProjection`.
pub fn find_vertical_text_chains(blobs: &mut [PartBlob], order: &[usize]) -> Vec<ColPartition> {
    let mut parts: Vec<ColPartition> = Vec::new();
    for &bbox in order {
        if blobs[bbox].owner.is_some() || !blobs[bbox].uniquely_vertical() {
            continue;
        }
        let Some(first) = mutual_unused_v_neighbour(blobs, bbox, BlobNeighbourDir::Above) else {
            continue;
        };
        let mut part = ColPartition::new(BlobRegionType::VertText, (0, 1));
        part.add_box(blobs, bbox);
        let mut blob = Some(first);
        while let Some(b) = blob {
            part.add_box(blobs, b);
            blob = mutual_unused_v_neighbour(blobs, b, BlobNeighbourDir::Above);
        }
        let mut blob = mutual_unused_v_neighbour(blobs, bbox, BlobNeighbourDir::Below);
        while let Some(b) = blob {
            part.add_box(blobs, b);
            blob = mutual_unused_v_neighbour(blobs, b, BlobNeighbourDir::Below);
        }
        // Claim the boxes for this chain.
        let owner = parts.len();
        for &b in &part.boxes {
            blobs[b].owner = Some(owner);
        }
        parts.push(part);
    }
    parts
}

/// `FindHorizontalTextChains` (strokewidth.cpp:1451): link mutually
/// horizontal neighbours into text partitions, claiming their boxes.
///
/// The walk back to the left starts with the H neighbour
/// (`MutualUnusedHNeighbour`, strokewidth.cpp:1470) and continues with the V
/// variant (:1473), exactly as the source reads.
pub fn find_horizontal_text_chains(blobs: &mut [PartBlob], order: &[usize]) -> Vec<ColPartition> {
    let mut parts: Vec<ColPartition> = Vec::new();
    for &bbox in order {
        if blobs[bbox].owner.is_some() || !blobs[bbox].uniquely_horizontal() {
            continue;
        }
        let Some(first) = mutual_unused_h_neighbour(blobs, bbox, BlobNeighbourDir::Right) else {
            continue;
        };
        let mut part = ColPartition::new(BlobRegionType::Text, (0, 1));
        part.add_box(blobs, bbox);
        let mut blob = Some(first);
        while let Some(b) = blob {
            part.add_box(blobs, b);
            blob = mutual_unused_h_neighbour(blobs, b, BlobNeighbourDir::Right);
        }
        // The C++'s first step back to the left is the H neighbour
        // (strokewidth.cpp:1470); only the later steps use the V variant.
        let mut blob = mutual_unused_h_neighbour(blobs, bbox, BlobNeighbourDir::Left);
        while let Some(b) = blob {
            part.add_box(blobs, b);
            blob = mutual_unused_v_neighbour(blobs, b, BlobNeighbourDir::Left);
        }
        // Claim the boxes for this chain.
        let owner = parts.len();
        for &b in &part.boxes {
            blobs[b].owner = Some(owner);
        }
        parts.push(part);
    }
    parts
}

/// `CompletePartition` (strokewidth.cpp:1871): compute the partition's
/// limits, take the textline projection's verdict on its orientation (with
/// the page segmentation mode overriding the value when it disagrees), push
/// the resulting type onto the blobs, and claim them for `owner`.
///
/// The C++'s `TextlineProjection::EvaluateColPartition` supplies `value`.
pub fn complete_partition(
    blobs: &mut [PartBlob],
    part: &mut ColPartition,
    evaluate: &dyn Fn(&ColPartition) -> i32,
    vertical_only: bool,
    horizontal_only: bool,
    owner: usize,
) {
    // The C++ computes the limits first and evaluates the partition only after
    // (strokewidth.cpp:1875-1878). The evaluation reads the medians that the
    // limits computed, so evaluating first leaves them at their extremes and
    // every verdict comes back zero — which kept every partition at BTFT_NONE.
    part.compute_limits(blobs);
    let mut value = evaluate(part);
    if value > 0 && vertical_only {
        value = if part.boxes.len() == 1 { 0 } else { -2 };
    } else if value < 0 && horizontal_only {
        value = if part.boxes.len() == 1 { 0 } else { 2 };
    }

    part.set_region_and_flow_types_from_projection_value(value, blobs);

    part.claim_boxes(blobs, owner);
    // The C++ does this at the end of SetRegionAndFlowTypesFromProjectionValue.
    part.set_blob_types(blobs);
}

/// `MakePartitionsFromCellList` (strokewidth.cpp:1842): if `combine`, all the
/// blobs of the cell become one partition, otherwise each becomes its own.
///
/// `evaluate` supplies the projection verdict per partition (see
/// `complete_partition`), and `first_owner` is the arena index the first new
/// partition takes.
pub fn make_partitions_from_cell_list(
    blobs: &mut [PartBlob],
    cell_list: &[usize],
    combine: bool,
    evaluate: &dyn Fn(&ColPartition) -> i32,
    vertical_only: bool,
    horizontal_only: bool,
    first_owner: usize,
) -> Vec<ColPartition> {
    if cell_list.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<ColPartition> = Vec::new();
    if combine {
        let mut part = ColPartition::new(blobs[cell_list[0]].region, (0, 1));
        part.flow = blobs[cell_list[0]].flow;
        for &b in cell_list {
            part.add_box(blobs, b);
        }
        complete_partition(
            blobs,
            &mut part,
            evaluate,
            vertical_only,
            horizontal_only,
            first_owner,
        );
        parts.push(part);
    } else {
        for (i, &b) in cell_list.iter().enumerate() {
            let mut part = ColPartition::new(blobs[b].region, (0, 1));
            part.flow = blobs[b].flow;
            part.add_box(blobs, b);
            complete_partition(
                blobs,
                &mut part,
                evaluate,
                vertical_only,
                horizontal_only,
                first_owner + i,
            );
            parts.push(part);
        }
    }
    parts
}

/// `PartitionRemainingBlobs` (strokewidth.cpp:1808): put every unowned blob
/// into a partition, grouping the blobs of each grid cell and combining them
/// when the whole cell is non-noise.
#[allow(clippy::too_many_arguments)]
pub fn partition_remaining_blobs(
    blobs: &mut [PartBlob],
    order: &[usize],
    gridsize: i32,
    evaluate: &dyn Fn(&ColPartition) -> i32,
    vertical_only: bool,
    horizontal_only: bool,
    first_owner: usize,
) -> Vec<ColPartition> {
    let mut parts: Vec<ColPartition> = Vec::new();
    let mut prev_cell: Option<(i32, i32)> = None;
    let mut cell_list: Vec<usize> = Vec::new();
    let mut cell_all_noise = true;
    let flush = |cell_list: &mut Vec<usize>,
                 cell_all_noise: bool,
                 parts: &mut Vec<ColPartition>,
                 blobs: &mut [PartBlob]| {
        if cell_list.is_empty() {
            return;
        }
        let owner = first_owner + parts.len();
        let mut made = make_partitions_from_cell_list(
            blobs,
            cell_list,
            cell_all_noise,
            evaluate,
            vertical_only,
            horizontal_only,
            owner,
        );
        parts.append(&mut made);
        cell_list.clear();
    };
    for &bbox in order {
        let cell = (
            blobs[bbox].bbox.left / gridsize,
            blobs[bbox].bbox.bottom / gridsize,
        );
        if prev_cell != Some(cell) {
            // A new cell: process the old one.
            flush(&mut cell_list, cell_all_noise, &mut parts, blobs);
            prev_cell = Some(cell);
            cell_all_noise = true;
        }
        if blobs[bbox].owner.is_none() {
            cell_list.push(bbox);
            if blobs[bbox].flow != BlobTextFlowType::Nontext {
                cell_all_noise = false;
            }
        } else {
            cell_all_noise = false;
        }
    }
    flush(&mut cell_list, cell_all_noise, &mut parts, blobs);
    parts
}

/// strokewidth.cpp:49/54 — the stroke-width match tolerances.
const K_STROKE_WIDTH_FRACTION_TOLERANCE: f64 = 0.125;
const K_STROKE_WIDTH_TOLERANCE: f64 = 1.5;
/// strokewidth.cpp:92/94 — the line-trap dimensions.
const K_LINE_TRAP_LONGEST: i32 = 4;
const K_LINE_TRAP_SHORTEST: i32 = 2;
/// strokewidth.cpp:107 — the multiple of the blob's diagonal searched.
const K_NEIGHBOUR_SEARCH_FACTOR: f64 = 2.5;

/// `FindGoodNeighbour` (strokewidth.cpp:891): look on one side for the best
/// stroke-width-compatible neighbour, store it in the blob (whether or not it
/// was good), and return how many nearby blobs suggest this one is part of a
/// rule line.
pub fn find_good_neighbour(
    blobs: &mut [PartBlob],
    grid: &BlobGrid,
    dir: BlobNeighbourDir,
    leaders: bool,
    blob: usize,
) -> i32 {
    let blob_box = blobs[blob].bbox;
    let (top, bottom, left, right) = (blob_box.top, blob_box.bottom, blob_box.left, blob_box.right);
    let width = right - left;
    let height = top - bottom;

    // A trap to detect lines: the neighbour's smaller dimension must exceed a
    // multiple of the line's, and its larger dimension stay below a fraction
    // of the line's.
    let line_trap_max = width.max(height) / K_LINE_TRAP_LONGEST;
    let line_trap_min = width.min(height) * K_LINE_TRAP_SHORTEST;
    let mut line_trap_count = 0;

    let horizontal_dir = matches!(dir, BlobNeighbourDir::Left | BlobNeighbourDir::Right);
    let mut min_good_overlap = if horizontal_dir {
        height / 2
    } else {
        width / 2
    };
    let mut min_decent_overlap = if horizontal_dir {
        height / 3
    } else {
        width / 3
    };
    if leaders {
        min_good_overlap = 1;
        min_decent_overlap = 1;
    }

    let mut search_pad = (f64::from(width * height).sqrt() * K_NEIGHBOUR_SEARCH_FACTOR) as i32;
    if grid.base.gridsize > search_pad {
        search_pad = grid.base.gridsize;
    }
    let mut search_box = blob_box;
    match dir {
        BlobNeighbourDir::Left => search_box.left -= search_pad,
        BlobNeighbourDir::Right => search_box.right += search_pad,
        BlobNeighbourDir::Below => search_box.bottom -= search_pad,
        BlobNeighbourDir::Above => search_box.top += search_pad,
    }

    let mut rectsearch = GridSearch::new(grid);
    rectsearch.start_rect_search(&search_box);
    let mut best_neighbour: Option<usize> = None;
    let mut best_goodness = 0.0f64;
    let mut best_is_good = false;
    while let Some(neighbour) = rectsearch.next_rect_search() {
        if neighbour == blob {
            continue;
        }
        let nbox = blobs[neighbour].bbox;
        let mid_x = (nbox.left + nbox.right) / 2;
        if mid_x < blobs[blob].left_rule || mid_x > blobs[blob].right_rule {
            continue; // In a different column.
        }
        let n_width = nbox.width();
        let n_height = nbox.height();
        if n_width.min(n_height) > line_trap_min && n_width.max(n_height) < line_trap_max {
            line_trap_count += 1;
        }
        // Heavily joined text may differ in its maxima but not in the
        // dimension across the search direction.
        if very_different_sizes(n_width.max(n_height), width.max(height))
            && ((horizontal_dir && different_sizes(n_height, height))
                || (!horizontal_dir && different_sizes(n_width, width)))
        {
            continue; // A different font size, or not text.
        }
        let overlap;
        let perp_overlap;
        let mut gap;
        if horizontal_dir {
            overlap = nbox.top.min(top) - nbox.bottom.max(bottom);
            perp_overlap = if overlap == nbox.height() && nbox.width() > nbox.height() {
                nbox.width()
            } else {
                overlap
            };
            gap = if dir == BlobNeighbourDir::Left {
                left - nbox.left
            } else {
                nbox.right - right
            };
            if gap <= 0 {
                continue; // On the wrong side.
            }
            gap -= n_width;
        } else {
            overlap = nbox.right.min(right) - nbox.left.max(left);
            perp_overlap = if overlap == nbox.width() && nbox.height() > nbox.width() {
                nbox.height()
            } else {
                overlap
            };
            gap = if dir == BlobNeighbourDir::Below {
                bottom - nbox.bottom
            } else {
                nbox.top - top
            };
            if gap <= 0 {
                continue; // On the wrong side.
            }
            gap -= n_height;
        }
        if -gap > overlap {
            continue; // Overlaps the wrong way.
        }
        if perp_overlap < min_decent_overlap {
            continue; // Doesn't overlap enough.
        }
        let bad_sizes = different_sizes(height, n_height) && different_sizes(width, n_width);
        let is_good = overlap >= min_good_overlap
            && !bad_sizes
            && blobs[blob].matching_stroke_width(
                &blobs[neighbour],
                K_STROKE_WIDTH_FRACTION_TOLERANCE,
                K_STROKE_WIDTH_TOLERANCE,
            );
        // Best is a fuzzy combination of gap, overlap and goodness.
        if gap < 1 {
            gap = 1;
        }
        let goodness = (1.0 + f64::from(i32::from(is_good))) * f64::from(overlap) / f64::from(gap);
        if goodness > best_goodness {
            best_neighbour = Some(neighbour);
            best_goodness = goodness;
            best_is_good = is_good;
        }
    }
    blobs[blob].set_neighbour(dir, best_neighbour, best_is_good);
    line_trap_count
}

/// `SetNeighbours` (strokewidth.cpp:871): look on all four sides, and when
/// the blob looks like a rule line, isolate it by clearing its neighbours and
/// giving it a line region type.
pub fn set_neighbours(
    blobs: &mut [PartBlob],
    grid: &BlobGrid,
    leaders: bool,
    activate_line_trap: bool,
    blob: usize,
) {
    let mut line_trap_count = 0;
    for dir in [
        BlobNeighbourDir::Left,
        BlobNeighbourDir::Below,
        BlobNeighbourDir::Right,
        BlobNeighbourDir::Above,
    ] {
        line_trap_count += find_good_neighbour(blobs, grid, dir, leaders, blob);
    }
    if line_trap_count > 0 && activate_line_trap {
        // Looks like a line: isolate it.
        blobs[blob].neighbours = [None; crate::textord::colpartition::BND_COUNT];
        blobs[blob].good_stroke_neighbours = [false; crate::textord::colpartition::BND_COUNT];
        let boxed = blobs[blob].bbox;
        blobs[blob].region = if boxed.width() > boxed.height() {
            BlobRegionType::HLine
        } else {
            BlobRegionType::VLine
        };
    }
}

/// `SimplifyObviousNeighbours` (strokewidth.cpp:1192): null out the
/// neighbours in the wrong direction where the evidence is clear-cut — good
/// for isolating vertical text from neighbouring horizontal text.
pub fn simplify_obvious_neighbours(blobs: &mut [PartBlob], gridsize: i32, blob: usize) {
    // Case 1: text that is likely several characters, blurry and joined.
    let boxed = blobs[blob].bbox;
    let area_sw = f64::from(blobs[blob].area_stroke_width);
    if f64::from(boxed.width()) > 3.0 * area_sw && f64::from(boxed.height()) > 3.0 * area_sw {
        // The blob is complex (not stick-like).
        if f64::from(boxed.width()) > 4.0 * f64::from(boxed.height()) {
            // Horizontal conjoined text.
            blobs[blob].set_neighbour(BlobNeighbourDir::Above, None, false);
            blobs[blob].set_neighbour(BlobNeighbourDir::Below, None, false);
            return;
        }
        if f64::from(boxed.height()) > 4.0 * f64::from(boxed.width()) {
            // Vertical conjoined text.
            blobs[blob].set_neighbour(BlobNeighbourDir::Left, None, false);
            blobs[blob].set_neighbour(BlobNeighbourDir::Right, None, false);
            return;
        }
    }

    // Case 2: this blob is likely a single character.
    let margin = gridsize / 2;
    let (h_min, h_max, v_min, v_max) = blobs[blob].min_max_gaps_clipped(blobs);
    if (h_max + margin < v_min && h_max < margin / 2)
        || blobs[blob].leader_on_left
        || blobs[blob].leader_on_right
    {
        // Horizontal gaps are clear winners: clear the vertical neighbours.
        blobs[blob].set_neighbour(BlobNeighbourDir::Above, None, false);
        blobs[blob].set_neighbour(BlobNeighbourDir::Below, None, false);
    } else if v_max + margin < h_min && v_max < margin / 2 {
        // Vertical gaps are clear winners: clear the horizontal neighbours.
        blobs[blob].set_neighbour(BlobNeighbourDir::Left, None, false);
        blobs[blob].set_neighbour(BlobNeighbourDir::Right, None, false);
    }
}

/// `SetNeighbourFlows` (strokewidth.cpp:1138): give the blob its flow
/// direction from the third-order neighbours' gaps, unless it already has a
/// definite individual flow.
pub fn set_neighbour_flows(blobs: &mut [PartBlob], blob: usize, perimeter: i32, area: i32) {
    if blobs[blob].definite_individual_flow(perimeter, area) {
        return;
    }
    let mut neighbours: Vec<usize> = Vec::new();
    list_3rd_neighbours(blobs, blob, &mut neighbours);
    let (pure_h_count, pure_v_count) = count_neighbour_gaps(blobs, &neighbours);
    if !neighbours.is_empty() {
        blobs[blob].vert_possible = true;
        blobs[blob].horz_possible = true;
        if pure_h_count > 2 * pure_v_count {
            // Horizontal gaps are clear winners: clear the vertical.
            blobs[blob].vert_possible = false;
        } else if pure_v_count > 2 * pure_h_count {
            // Vertical gaps are clear winners: clear the horizontal.
            blobs[blob].horz_possible = false;
        }
    } else {
        // A lonely blob: cannot tell its flow direction.
        blobs[blob].vert_possible = false;
        blobs[blob].horz_possible = false;
    }
}

/// `FindTextlineFlowDirection` (strokewidth.cpp:812): settle every blob's
/// flow direction — set the neighbours, clear the obviously wrong ones, give
/// each blob a direction (or force one when the page segmentation mode asks
/// for it), then smooth the types with neighbours three times, the first
/// pass only touching ambiguous blobs and the last two resetting all.
///
/// The C++ walks the grid; the port walks `order`. `outline` supplies each
/// blob's perimeter and area, which the C++ reads from the blob's outline.
#[allow(clippy::too_many_arguments)]
pub fn find_textline_flow_direction(
    blobs: &mut [PartBlob],
    grid: &BlobGrid,
    order: &[usize],
    gridsize: i32,
    vertical_only: bool,
    horizontal_only: bool,
    outline: &dyn Fn(usize) -> (i32, i32),
) {
    // Give every blob its neighbours.
    for &bbox in order {
        set_neighbours(blobs, grid, false, false, bbox);
    }
    // Where either direction wins by a big margin, clarify it.
    for &bbox in order {
        simplify_obvious_neighbours(blobs, gridsize, bbox);
    }
    // Make the blobs vertical or horizontal only, using their neighbours.
    for &bbox in order {
        if vertical_only {
            blobs[bbox].vert_possible = true;
            blobs[bbox].horz_possible = false;
        } else if horizontal_only {
            blobs[bbox].vert_possible = false;
            blobs[bbox].horz_possible = true;
        } else {
            let (perimeter, area) = outline(bbox);
            set_neighbour_flows(blobs, bbox, perimeter, area);
        }
    }
    let mut horz_only = 0;
    let mut vert_only = 0;
    let mut both = 0;
    let mut neither = 0;
    for &bbox in order {
        match (blobs[bbox].horz_possible, blobs[bbox].vert_possible) {
            (true, false) => horz_only += 1,
            (false, true) => vert_only += 1,
            (true, true) => both += 1,
            (false, false) => neither += 1,
        }
    }
    let _ = (horz_only, vert_only, both, neither);
    // Improve the flow direction with neighbours: one pass for ambiguous
    // blobs, then two that may reset firm values to fix renegades.
    for &bbox in order {
        smooth_neighbour_types(blobs, bbox, false, vertical_only, horizontal_only);
    }
    for &bbox in order {
        smooth_neighbour_types(blobs, bbox, true, vertical_only, horizontal_only);
    }
    for &bbox in order {
        smooth_neighbour_types(blobs, bbox, true, vertical_only, horizontal_only);
    }
}

/// `RemoveLineResidue` (strokewidth.cpp:279): blobs that look like bits of
/// vertical lines — much taller than wide, and much taller than anything
/// around them — are moved into their own big partitions.
pub fn remove_line_residue(
    blobs: &mut [PartBlob],
    grid: &BlobGrid,
    order: &[usize],
    first_owner: usize,
) -> Vec<ColPartition> {
    // strokewidth.cpp:99-103.
    const K_LINE_RESIDUE_ASPECT_RATIO: f64 = 8.0;
    const K_LINE_RESIDUE_PAD_RATIO: i32 = 3;
    const K_LINE_RESIDUE_SIZE_RATIO: f64 = 1.75;
    let mut big_parts: Vec<ColPartition> = Vec::new();
    for &bbox in order {
        let boxed = blobs[bbox].bbox;
        if f64::from(boxed.height()) < f64::from(boxed.width()) * K_LINE_RESIDUE_ASPECT_RATIO {
            continue; // Not line-like.
        }
        // Find the largest object in the padded search box.
        let padding = boxed.height() * K_LINE_RESIDUE_PAD_RATIO;
        let mut search_box = boxed;
        search_box.pad(padding, padding);
        let mut max_height = 0;
        let mut rsearch = GridSearch::new(grid);
        rsearch.start_rect_search(&search_box);
        while let Some(n) = rsearch.next_rect_search() {
            if n == bbox {
                continue;
            }
            let nbox = grid.box_at(n);
            if nbox.height() > max_height {
                max_height = nbox.height();
            }
        }
        if f64::from(max_height) * K_LINE_RESIDUE_SIZE_RATIO < f64::from(boxed.height()) {
            // Far taller than its neighbours: line residue.
            let owner = first_owner + big_parts.len();
            big_parts.push(ColPartition::make_big_partition(blobs, bbox, owner));
        }
    }
    big_parts
}

/// `RemoveLargeUnusedBlobs` (strokewidth.cpp:1792): large blobs that no
/// partition claimed become their own big partitions — drop caps and
/// vertically touching characters, which would otherwise distort the layout.
pub fn remove_large_unused_blobs(
    blobs: &mut [PartBlob],
    large_blobs: &[usize],
    first_owner: usize,
) -> Vec<ColPartition> {
    let mut big_parts: Vec<ColPartition> = Vec::new();
    for &idx in large_blobs {
        if blobs[idx].owner.is_none() {
            let owner = first_owner + big_parts.len();
            big_parts.push(ColPartition::make_big_partition(blobs, idx, owner));
        }
    }
    big_parts
}

/// `MarkLeaderNeighbours` (strokewidth.cpp:529): flag the blob nearest to one
/// side of a leader partition, so the later passes know a leader touches that
/// side. Returns the blob that was flagged.
pub fn mark_leader_neighbours(
    blobs: &mut [PartBlob],
    grid: &BlobGrid,
    part_box: &GridBox,
    side_is_left: bool,
) -> Option<usize> {
    let mut blobsearch = GridSearch::new(grid);
    blobsearch.start_side_search(
        if side_is_left {
            part_box.left
        } else {
            part_box.right
        },
        part_box.bottom,
        part_box.top,
    );
    let mut best_blob: Option<usize> = None;
    let mut best_gap = 0;
    while let Some(blob) = blobsearch.next_side_search(side_is_left) {
        let blob_box = grid.box_at(blob);
        if !blob_box.y_overlap(part_box) {
            continue;
        }
        let x_gap = blob_box.x_gap(part_box);
        if x_gap > 2 * grid.base.gridsize {
            break; // Too far to be adjacent.
        } else if best_blob.is_none() || x_gap < best_gap {
            best_blob = Some(blob);
            best_gap = x_gap;
        }
    }
    if let Some(b) = best_blob {
        // The leader lies to the left of a blob when we searched leftwards.
        if side_is_left {
            blobs[b].leader_on_right = true;
        } else {
            blobs[b].leader_on_left = true;
        }
    }
    best_blob
}

/// `CountNeighbourTypes` (strokewidth.cpp:1176): count how many of the
/// neighbours are uniquely horizontal and how many uniquely vertical.
pub fn count_neighbour_types(
    blobs: &[crate::textord::colpartition::PartBlob],
    neighbours: &[usize],
) -> (i32, i32) {
    let mut pure_h_count = 0;
    let mut pure_v_count = 0;
    for &idx in neighbours {
        if blobs[idx].uniquely_horizontal() {
            pure_h_count += 1;
        }
        if blobs[idx].uniquely_vertical() {
            pure_v_count += 1;
        }
    }
    (pure_h_count, pure_v_count)
}

/// `StrokeWidth::OrientationSearchBox` (strokewidth.cpp:1899): grow the box
/// along the partition's own axis by its cross dimension, so an easy-merge
/// search spans a text line's height (or a vertical line's width).
pub fn orientation_search_box(part: &ColPartition, boxed: &mut GridBox) -> bool {
    if part.is_vertical_type() {
        boxed.top += boxed.width();
        boxed.bottom -= boxed.width();
    } else {
        boxed.left -= boxed.height();
        boxed.right += boxed.height();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::colpartition::{BlobRegionType, PolyBlockType};

    #[test]
    fn horizontal_partitions_grow_sideways() {
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.set_type(PolyBlockType::FlowingText);
        let mut b = GridBox {
            left: 100,
            bottom: 0,
            right: 200,
            top: 40,
        };
        assert!(orientation_search_box(&p, &mut b));
        // Grown by the height on each side, leaving the y range alone.
        assert_eq!(b.left, 60);
        assert_eq!(b.right, 240);
        assert_eq!((b.bottom, b.top), (0, 40));
    }

    #[test]
    fn vertical_partitions_grow_up_and_down() {
        let mut p = ColPartition::new(BlobRegionType::VertText, (1, 0));
        p.set_type(PolyBlockType::VerticalText);
        let mut b = GridBox {
            left: 100,
            bottom: 0,
            right: 160,
            top: 300,
        };
        assert!(orientation_search_box(&p, &mut b));
        // Grown by the width up and down, leaving the x range alone.
        assert_eq!(b.bottom, -60);
        assert_eq!(b.top, 360);
        assert_eq!((b.left, b.right), (100, 160));
    }

    #[test]
    fn correct_for_rotation_sets_the_grid_box_and_inverts_y() {
        let s = StrokeWidth::correct_for_rotation((0.1, 0.2), 10, (0, 0), (500, 300));
        assert_eq!(
            s.grid_box,
            GridBox {
                left: 0,
                bottom: 0,
                right: 500,
                top: 300
            }
        );
        // The rerotation's y component is negated, as the C++ does.
        assert_eq!(s.rerotation, (0.1, -0.2));
    }

    #[test]
    fn insert_blobs_fills_the_grid_from_both_lists() {
        let mut s = StrokeWidth::new(BlobGrid::new(10, (0, 0), (500, 300)));
        s.insert_blobs(
            &[GridBox {
                left: 10,
                bottom: 10,
                right: 40,
                top: 40,
            }],
            &[GridBox {
                left: 100,
                bottom: 10,
                right: 300,
                top: 40,
            }],
        );
        assert_eq!(s.grid.len(), 2, "both the normal and the large blob");
    }

    #[test]
    fn neighbour_types_are_counted_by_direction() {
        use crate::textord::colpartition::{BlobRegionType, PartBlob};
        let mk = |v: bool, h: bool| PartBlob {
            bbox: GridBox {
                left: 0,
                bottom: 0,
                right: 10,
                top: 10,
            },
            vert_possible: v,
            horz_possible: h,
            ..Default::default()
        };
        let blobs = vec![
            mk(false, true),  // uniquely horizontal
            mk(true, false),  // uniquely vertical
            mk(true, true),   // both: counts as neither
            mk(false, false), // neither
        ];
        let _ = BlobRegionType::Text;
        assert_eq!(count_neighbour_types(&blobs, &[0, 1, 2, 3]), (1, 1));
        assert_eq!(count_neighbour_types(&blobs, &[0, 2]), (1, 0));
        assert_eq!(count_neighbour_types(&blobs, &[]), (0, 0));
    }

    #[test]
    fn neighbour_flow_smoothing_picks_the_dominant_direction() {
        let mk = |v: bool, h: bool| PartBlob {
            bbox: GridBox {
                left: 0,
                bottom: 0,
                right: 10,
                top: 10,
            },
            vert_possible: v,
            horz_possible: h,
            ..Default::default()
        };
        // The blob under test is ambiguous; its neighbours are horizontal.
        let mut blobs = vec![mk(true, true), mk(false, true), mk(false, true)];
        blobs[0].set_neighbour(BlobNeighbourDir::Left, Some(1), true);
        blobs[0].set_neighbour(BlobNeighbourDir::Right, Some(2), true);
        smooth_neighbour_types(&mut blobs, 0, false, false, false);
        assert!(
            !blobs[0].vert_possible && blobs[0].horz_possible,
            "horizontal wins"
        );

        // With the page in vertical-only mode the winner cannot be applied.
        let mut blobs = vec![mk(true, true), mk(false, true), mk(false, true)];
        blobs[0].set_neighbour(BlobNeighbourDir::Left, Some(1), true);
        blobs[0].set_neighbour(BlobNeighbourDir::Right, Some(2), true);
        smooth_neighbour_types(&mut blobs, 0, false, true, false);
        assert!(
            blobs[0].vert_possible && blobs[0].horz_possible,
            "left alone"
        );

        // A definite blob is untouched unless reset_all is set.
        let mut blobs = vec![mk(false, true), mk(false, true)];
        blobs[0].set_neighbour(BlobNeighbourDir::Left, Some(1), true);
        smooth_neighbour_types(&mut blobs, 0, false, false, false);
        assert!(!blobs[0].vert_possible && blobs[0].horz_possible);
    }

    #[test]
    fn vertical_chains_are_built_from_mutual_neighbours() {
        use crate::textord::colpartition::{BlobRegionType, PartBlob};
        let mk = |bottom: i32| PartBlob {
            bbox: GridBox {
                left: 100,
                bottom,
                right: 120,
                top: bottom + 20,
            },
            vert_possible: true,
            horz_possible: false,
            ..Default::default()
        };
        // Three stacked uniquely-vertical blobs, mutually neighbouring.
        let mut blobs = vec![mk(0), mk(30), mk(60)];
        blobs[0].set_neighbour(BlobNeighbourDir::Above, Some(1), true);
        blobs[1].set_neighbour(BlobNeighbourDir::Below, Some(0), true);
        blobs[1].set_neighbour(BlobNeighbourDir::Above, Some(2), true);
        blobs[2].set_neighbour(BlobNeighbourDir::Below, Some(1), true);

        let parts = find_vertical_text_chains(&mut blobs, &[0, 1, 2]);
        assert_eq!(parts.len(), 1, "one chain");
        assert_eq!(parts[0].boxes.len(), 3, "all three blobs");
        assert!(parts[0].blob_type() == BlobRegionType::VertText);
        // The boxes are claimed, so a second pass finds nothing.
        assert!(blobs.iter().all(|b| b.owner.is_some()));
        let again = find_vertical_text_chains(&mut blobs, &[0, 1, 2]);
        assert!(again.is_empty(), "claimed boxes are not reused");
    }

    #[test]
    fn mutual_neighbour_requires_the_back_pointer() {
        let mut blobs = vec![PartBlob::default(), PartBlob::default()];
        blobs[0].set_neighbour(BlobNeighbourDir::Above, Some(1), true);
        // 1 does not point back down, so it is not a mutual neighbour.
        assert_eq!(
            mutual_unused_v_neighbour(&blobs, 0, BlobNeighbourDir::Above),
            None
        );
        blobs[1].set_neighbour(BlobNeighbourDir::Below, Some(0), true);
        assert_eq!(
            mutual_unused_v_neighbour(&blobs, 0, BlobNeighbourDir::Above),
            Some(1)
        );
    }

    #[test]
    fn good_neighbour_search_respects_side_and_stroke_width() {
        let mk = |left: i32, right: i32| PartBlob {
            bbox: GridBox {
                left,
                bottom: 0,
                right,
                top: 20,
            },
            left_rule: -1000,
            right_rule: 1000,
            horz_stroke_width: 2.0,
            vert_stroke_width: 2.0,
            ..Default::default()
        };
        let mut blobs = vec![mk(0, 20), mk(30, 50)];
        let mut grid = BlobGrid::new(10, (0, 0), (200, 100));
        grid.insert_box(blobs[0].bbox, true, true);
        grid.insert_box(blobs[1].bbox, true, true);
        // Searching right from blob 0 finds blob 1 as a good neighbour.
        find_good_neighbour(&mut blobs, &grid, BlobNeighbourDir::Right, false, 0);
        assert_eq!(blobs[0].neighbour(BlobNeighbourDir::Right), Some(1));
        assert!(blobs[0].good_stroke_neighbour(BlobNeighbourDir::Right));

        // Searching right from blob 1 finds nothing: blob 0 is behind it.
        find_good_neighbour(&mut blobs, &grid, BlobNeighbourDir::Right, false, 1);
        assert_eq!(blobs[1].neighbour(BlobNeighbourDir::Right), None);

        // A very different stroke width is not a good neighbour, though it is
        // still recorded.
        let mut others = vec![mk(0, 20), mk(30, 50)];
        others[1].horz_stroke_width = 9.0;
        others[1].vert_stroke_width = 9.0;
        find_good_neighbour(&mut others, &grid, BlobNeighbourDir::Right, false, 0);
        assert_eq!(others[0].neighbour(BlobNeighbourDir::Right), Some(1));
        assert!(!others[0].good_stroke_neighbour(BlobNeighbourDir::Right));
    }

    #[test]
    fn obvious_neighbours_are_cleared_by_gaps_and_shape() {
        // Case 1: a wide complex blob loses its vertical neighbours.
        let mut blobs = vec![PartBlob {
            bbox: GridBox {
                left: 0,
                bottom: 0,
                right: 100,
                top: 10,
            },
            area_stroke_width: 1.0,
            ..Default::default()
        }];
        blobs[0].set_neighbour(BlobNeighbourDir::Above, Some(0), true);
        blobs[0].set_neighbour(BlobNeighbourDir::Below, Some(0), true);
        blobs[0].set_neighbour(BlobNeighbourDir::Left, Some(0), true);
        simplify_obvious_neighbours(&mut blobs, 20, 0);
        assert_eq!(blobs[0].neighbour(BlobNeighbourDir::Above), None);
        assert_eq!(blobs[0].neighbour(BlobNeighbourDir::Below), None);
        assert_eq!(blobs[0].neighbour(BlobNeighbourDir::Left), Some(0), "kept");

        // Case 2: close neighbours on both horizontal sides and a far one
        // below clears the vertical slots. A missing side would read
        // INT16_MAX, and the vertical gap must not be smaller than the
        // horizontal ones for the evidence to hold.
        let mk = |left: i32, bottom: i32| PartBlob {
            bbox: GridBox {
                left,
                bottom,
                right: left + 10,
                top: bottom + 10,
            },
            ..Default::default()
        };
        let mut blobs = vec![mk(0, 0), mk(12, 0), mk(24, 0), mk(12, -100)];
        blobs[1].set_neighbour(BlobNeighbourDir::Left, Some(0), true);
        blobs[1].set_neighbour(BlobNeighbourDir::Right, Some(2), true);
        blobs[1].set_neighbour(BlobNeighbourDir::Below, Some(3), true);
        simplify_obvious_neighbours(&mut blobs, 20, 1);
        // The h gaps are 2 < margin/2 = 5 while the vertical gap is 90.
        assert_eq!(blobs[1].neighbour(BlobNeighbourDir::Below), None);
        assert_eq!(blobs[1].neighbour(BlobNeighbourDir::Right), Some(2), "kept");

        // A leader on either side also implies the horizontal direction.
        let mut blobs = vec![mk(0, 0), mk(12, 0), mk(24, 0), mk(12, -100)];
        blobs[1].set_neighbour(BlobNeighbourDir::Right, Some(2), true);
        blobs[1].set_neighbour(BlobNeighbourDir::Below, Some(3), true);
        blobs[1].leader_on_right = true;
        simplify_obvious_neighbours(&mut blobs, 20, 1);
        assert_eq!(blobs[1].neighbour(BlobNeighbourDir::Below), None);
    }

    #[test]
    fn definite_flow_separates_joined_words_from_dashes() {
        let mk = || PartBlob {
            bbox: GridBox {
                left: 0,
                bottom: 0,
                right: 100,
                top: 10,
            },
            vert_stroke_width: 2.0,
            ..Default::default()
        };
        // A joined word: a long perimeter beyond the dash's 2*(width+stroke).
        let mut joined = mk();
        assert!(joined.definite_individual_flow(1000, 500));
        assert!(
            !joined.vert_possible && joined.horz_possible,
            "horizontal flow"
        );

        // A dash: perimeter - 2*(width + stroke) is about zero.
        let mut dash = mk();
        assert!(!dash.definite_individual_flow(204, 50));

        // No outline means no verdict.
        let mut bare = mk();
        assert!(!bare.definite_individual_flow(0, 0));
    }

    #[test]
    fn neighbour_flows_leave_a_lonely_blob_directionless() {
        let mut blobs = vec![PartBlob {
            bbox: GridBox {
                left: 0,
                bottom: 0,
                right: 10,
                top: 10,
            },
            vert_possible: true,
            horz_possible: true,
            ..Default::default()
        }];
        set_neighbour_flows(&mut blobs, 0, 0, 0);
        assert!(!blobs[0].vert_possible && !blobs[0].horz_possible);
    }

    #[test]
    fn medium_blob_neighbours_are_set_then_the_grid_is_cleared() {
        let mk = |left: i32| PartBlob {
            bbox: GridBox {
                left,
                bottom: 0,
                right: left + 10,
                top: 10,
            },
            left_rule: -1000,
            right_rule: 1000,
            horz_stroke_width: 2.0,
            vert_stroke_width: 2.0,
            ..Default::default()
        };
        let mut blobs = vec![mk(0), mk(12)];
        let mut finder = StrokeWidth::new(BlobGrid::new(10, (0, 0), (200, 100)));
        finder.insert_blobs(&[blobs[0].bbox, blobs[1].bbox], &[]);
        finder.set_neighbours_on_medium_blobs(&mut blobs, &[0, 1]);
        // The neighbours were recorded...
        assert_eq!(blobs[0].neighbour(BlobNeighbourDir::Right), Some(1));
        // ...and the grid is empty again, as the C++ leaves it.
        assert!(finder.grid.indices_in_rect(&blobs[0].bbox).is_empty());
    }

    #[test]
    fn line_residue_is_isolated_but_normal_blobs_are_not() {
        // A tall thin blob far taller than its neighbours is line residue.
        let mut blobs = vec![PartBlob {
            bbox: GridBox {
                left: 0,
                bottom: 0,
                right: 10,
                top: 100,
            },
            ..Default::default()
        }];
        let mut grid = BlobGrid::new(10, (0, 0), (200, 200));
        grid.insert_box(blobs[0].bbox, true, true);
        let parts = remove_line_residue(&mut blobs, &grid, &[0], 0);
        assert_eq!(parts.len(), 1, "isolated as a big partition");
        assert!(parts[0].block_owned);
        assert_eq!(blobs[0].owner, Some(0), "it owns the blob");

        // A normal character is not line residue.
        let mut blobs = vec![PartBlob {
            bbox: GridBox {
                left: 0,
                bottom: 0,
                right: 10,
                top: 20,
            },
            ..Default::default()
        }];
        let parts = remove_line_residue(&mut blobs, &grid, &[0], 0);
        assert!(parts.is_empty());
    }

    #[test]
    fn leader_neighbours_are_marked_by_side() {
        let mut blobs = vec![PartBlob {
            bbox: GridBox {
                left: 130,
                bottom: 0,
                right: 140,
                top: 10,
            },
            ..Default::default()
        }];
        let mut grid = BlobGrid::new(10, (0, 0), (300, 100));
        grid.insert_box(blobs[0].bbox, true, true);
        let part_box = GridBox {
            left: 100,
            bottom: 0,
            right: 120,
            top: 10,
        };
        // The leader is to the left of the blob we find searching rightwards.
        assert_eq!(
            mark_leader_neighbours(&mut blobs, &grid, &part_box, false),
            Some(0)
        );
        assert!(blobs[0].leader_on_left && !blobs[0].leader_on_right);

        // Far beyond twice the grid size: nothing is marked.
        let mut blobs = vec![PartBlob {
            bbox: GridBox {
                left: 200,
                bottom: 0,
                right: 210,
                top: 10,
            },
            ..Default::default()
        }];
        let mut grid = BlobGrid::new(10, (0, 0), (300, 100));
        grid.insert_box(blobs[0].bbox, true, true);
        assert_eq!(
            mark_leader_neighbours(&mut blobs, &grid, &part_box, false),
            None
        );
        assert!(!blobs[0].leader_on_left);
    }

    #[test]
    fn unowned_large_blobs_become_big_partitions() {
        let mut blobs = vec![
            PartBlob {
                bbox: GridBox {
                    left: 0,
                    bottom: 0,
                    right: 40,
                    top: 40,
                },
                ..Default::default()
            },
            PartBlob {
                bbox: GridBox {
                    left: 60,
                    bottom: 0,
                    right: 100,
                    top: 40,
                },
                owner: Some(7),
                ..Default::default()
            },
        ];
        let parts = remove_large_unused_blobs(&mut blobs, &[0, 1], 0);
        assert_eq!(parts.len(), 1, "only the unowned one");
        assert_eq!(blobs[0].owner, Some(0));
        assert_eq!(blobs[1].owner, Some(7), "the claimed one is untouched");
    }

    #[test]
    fn the_non_text_map_blocks_a_merge() {
        // The map's coordinates are top-down within the image box.
        let im_box = GridBox {
            left: 0,
            bottom: 0,
            right: 200,
            top: 100,
        };
        let b1 = GridBox {
            left: 10,
            bottom: 10,
            right: 50,
            top: 30,
        };
        let b2 = GridBox {
            left: 60,
            bottom: 10,
            right: 100,
            top: 30,
        };
        let nothing = |_x: i32, _y: i32| false;
        // An empty map never blocks a merge.
        assert!(blank_image_in_between(
            &b1,
            &b2,
            &im_box,
            (1.0, 0.0),
            &nothing
        ));
        // Boxes that already touch are never blocked.
        let touching = GridBox {
            left: 50,
            bottom: 10,
            right: 60,
            top: 30,
        };
        assert!(blank_image_in_between(
            &b1,
            &touching,
            &im_box,
            (1.0, 0.0),
            &nothing
        ));
        // A single non-text pixel in the gap blocks it: map (55, 80) is blob
        // (55, 100 - 80) = (55, 20), inside the gap between the boxes.
        let blocking = |x: i32, y: i32| x == 55 && y == 80;
        assert!(!blank_image_in_between(
            &b1,
            &b2,
            &im_box,
            (1.0, 0.0),
            &blocking
        ));
        assert_eq!(
            count_pixels_in_rotated_box(
                &GridBox {
                    left: 50,
                    bottom: 10,
                    right: 60,
                    top: 30,
                },
                &im_box,
                (1.0, 0.0),
                &blocking
            ),
            1
        );
    }
}

/// Branches of the neighbour helpers that had no test: the order and de-duping
/// of `list_neighbours`, how far the second-order walk reaches, and the gap
/// counter's early return and leader branch.
#[cfg(test)]
mod branch_tests {
    use super::*;
    use crate::textord::colpartition::{BlobNeighbourDir, PartBlob};

    fn blob(left: i32) -> PartBlob {
        PartBlob {
            bbox: GridBox {
                left,
                bottom: 0,
                right: left + 10,
                top: 10,
            },
            ..Default::default()
        }
    }

    /// `list_neighbours` sorts what it found by the neighbours' left edges and
    /// appends nothing it already has in the output.
    #[test]
    fn neighbours_come_back_by_left_edge_and_only_once() {
        let mut blobs = vec![blob(0), blob(50), blob(20), blob(30)];
        blobs[0].neighbours[BlobNeighbourDir::Left as usize] = Some(1);
        blobs[0].neighbours[BlobNeighbourDir::Below as usize] = Some(2);
        blobs[0].neighbours[BlobNeighbourDir::Right as usize] = Some(3);
        blobs[0].neighbours[BlobNeighbourDir::Above as usize] = Some(2);

        let mut out = Vec::new();
        list_neighbours(&blobs, 0, &mut out);
        assert_eq!(out, vec![2, 3, 1], "by left edge, and the repeat once");

        // Anything already in the output stays there only once.
        let mut pre = vec![3];
        list_neighbours(&blobs, 0, &mut pre);
        assert_eq!(pre, vec![3, 2, 1]);
    }

    /// The second-order walk reaches the first-order neighbours and theirs.
    #[test]
    fn the_second_order_walk_reaches_two_steps() {
        let mut blobs = vec![blob(0), blob(10), blob(20), blob(30)];
        blobs[0].neighbours[BlobNeighbourDir::Right as usize] = Some(1);
        blobs[1].neighbours[BlobNeighbourDir::Right as usize] = Some(2);
        blobs[2].neighbours[BlobNeighbourDir::Right as usize] = Some(3);

        let mut out = Vec::new();
        list_2nd_neighbours(&blobs, 0, &mut out);
        let mut sorted = out.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, vec![1, 2], "the first and second order only");

        let mut third = Vec::new();
        list_3rd_neighbours(&blobs, 0, &mut third);
        let mut sorted3 = third.clone();
        sorted3.sort_unstable();
        assert_eq!(sorted3, vec![1, 2, 3], "and the third order reaches on");
    }

    /// Too few neighbours are no evidence at all, whatever their gaps, and a
    /// blob marked as a leader on either side counts as a horizontal winner
    /// before any gap is looked at.
    #[test]
    fn the_gap_counter_needs_evidence_and_honours_leaders() {
        let mut blobs = vec![blob(0), blob(10), blob(20), blob(30), blob(40)];
        // Three neighbours: no evidence is collected at all.
        assert_eq!(count_neighbour_gaps(&blobs, &[1, 2, 3]), (0, 0));
        assert_eq!(count_neighbour_gaps(&blobs, &[]), (0, 0));

        // Four neighbours that are leaders on the left are horizontal winners.
        for b in blobs.iter_mut().skip(1) {
            b.leader_on_left = true;
        }
        assert_eq!(
            count_neighbour_gaps(&blobs, &[1, 2, 3, 4]),
            (4, 0),
            "every leader counts as horizontal"
        );
    }
}
