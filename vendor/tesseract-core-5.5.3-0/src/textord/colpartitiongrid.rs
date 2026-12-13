//! Port of textord/colpartitiongrid.{h,cpp} — the grid of `ColPartition`s
//! that colfind's merging, margin and type passes all work through.
//!
//! Ported here: the grid backbone (insert/remove with spreading, cell lists
//! kept in the C++ `SortByBoxLeft` order, region queries, reflection) plus
//! the image/equation partition list the passes use for quick lookup. The
//! type/margin/resolve passes follow with colfind's main loop.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::textord::blobgrid::GridBase;
use crate::textord::blobgrid::GridBox;
use crate::textord::colpartition::{
    BlobNeighbourDir, BlobRegionType, BlobTextFlowType, ColPartition, K_COLUMN_WIDTH_FACTOR,
    PartBlob, PolyBlockType,
};
use crate::textord::colpartitionset::ColPartitionSet;

/// `ColPartitionGrid` (colpartitiongrid.h) — a grid owning partitions and
/// indexing them by cell. Partitions live in this grid's arena; the cells
/// hold indices into it.
#[derive(Clone, Debug)]
pub struct ColPartitionGrid {
    pub base: GridBase,
    /// The partitions, in insertion order.
    partitions: Vec<ColPartition>,
    /// One list of partition indices per cell, sorted by box left.
    cells: Vec<Vec<usize>>,
    /// `ime_parts_`: image and equation partitions, for quick access.
    pub ime_parts: Vec<usize>,
}

impl ColPartitionGrid {
    pub fn new(gridsize: i32, bleft: (i32, i32), tright: (i32, i32)) -> Self {
        let base = GridBase::new(gridsize, bleft, tright);
        let n = base.cell_count();
        ColPartitionGrid {
            base,
            partitions: Vec::new(),
            cells: vec![Vec::new(); n],
            ime_parts: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.partitions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.partitions.is_empty()
    }

    /// The partitions' arena, for the passes that walk the whole grid by index.
    pub fn partitions_mut(&mut self) -> &mut [ColPartition] {
        &mut self.partitions
    }

    /// Take the partitions' arena out of the grid.
    ///
    /// The C++'s `ColumnFinder::TransformToBlocks` reaches its own
    /// `part_grid_` member, so it can hand the partitions out while also
    /// using the finder. A Rust free function cannot hold `&mut finder` and
    /// `&mut finder.part_grid` at once, so the caller lends the arena out and
    /// puts it back; the cell indices stay valid across the move.
    pub fn take_partitions(&mut self) -> Vec<ColPartition> {
        std::mem::take(&mut self.partitions)
    }

    /// Put an arena taken by [`take_partitions`](Self::take_partitions) back.
    pub fn restore_partitions(&mut self, partitions: Vec<ColPartition>) {
        self.partitions = partitions;
    }

    pub fn partition(&self, idx: usize) -> &ColPartition {
        &self.partitions[idx]
    }

    /// The partition at `idx`, or None when it is out of range (the C++'s
    /// null owner check).
    pub fn partition_opt(&self, idx: usize) -> Option<&ColPartition> {
        self.partitions.get(idx)
    }

    pub fn partition_mut(&mut self, idx: usize) -> &mut ColPartition {
        &mut self.partitions[idx]
    }

    pub fn partitions(&self) -> &[ColPartition] {
        &self.partitions
    }

    /// The cell range a box covers.
    fn cell_range(&self, b: &GridBox) -> (i32, i32, i32, i32) {
        let (sx, sy) = self.base.grid_coords(b.left, b.bottom);
        let (ex, ey) = self.base.grid_coords(b.right, b.top);
        (sx, sy, ex, ey)
    }

    /// `ColPartitionGrid::InsertBBox`: put `partition` into the cells it
    /// covers (the C++ `BBGrid::InsertBBox` with both spreads on).
    pub fn insert_partition(&mut self, partition: ColPartition) -> usize {
        let idx = self.partitions.len();
        let b = partition.bbox;
        if partition.is_image_type() || partition.box_type().is_line_type() {
            self.ime_parts.push(idx);
        }
        self.partitions.push(partition);
        let (sx, sy, ex, ey) = self.cell_range(&b);
        for gy in sy..=ey {
            for gx in sx..=ex {
                let ci = self.base.cell_index(gx, gy);
                if self.cells[ci].contains(&idx) {
                    continue;
                }
                // The C++ keeps each cell sorted by box left.
                let pos =
                    self.cells[ci].partition_point(|&o| self.partitions[o].bbox.left < b.left);
                self.cells[ci].insert(pos, idx);
            }
        }
        idx
    }

    /// `BBGrid::RemoveBBox` for partitions (the index stays valid).
    pub fn remove_partition(&mut self, idx: usize) {
        let b = self.partitions[idx].bbox;
        let (sx, sy, ex, ey) = self.cell_range(&b);
        for gy in sy..=ey {
            for gx in sx..=ex {
                let ci = self.base.cell_index(gx, gy);
                self.cells[ci].retain(|&v| v != idx);
            }
        }
        self.ime_parts.retain(|&v| v != idx);
    }

    /// `BBGrid::Clear`: forget every cell entry but keep the partitions.
    pub fn clear_cells(&mut self) {
        for c in self.cells.iter_mut() {
            c.clear();
        }
    }

    /// `ColPartitionGrid::DeleteParts`: drop every partition.
    pub fn delete_parts(&mut self) {
        self.clear_cells();
        self.partitions.clear();
        self.ime_parts.clear();
    }

    /// `BBGrid::InsertBBox` for a partition already in the arena — the form
    /// the merge pass needs after changing a partition's box.
    pub fn insert_registered(&mut self, idx: usize, h_spread: bool, v_spread: bool) {
        let b = self.partitions[idx].bbox;
        let (sx, sy, mut ex, mut ey) = self.cell_range(&b);
        if !h_spread {
            ex = sx;
        }
        if !v_spread {
            ey = sy;
        }
        for gy in sy..=ey {
            for gx in sx..=ex {
                let ci = self.base.cell_index(gx, gy);
                if self.cells[ci].contains(&idx) {
                    continue;
                }
                let pos =
                    self.cells[ci].partition_point(|&o| self.partitions[o].bbox.left < b.left);
                self.cells[ci].insert(pos, idx);
            }
        }
    }

    /// Every distinct partition index in the cells covering `rect`.
    pub fn partitions_in_rect(&self, rect: &GridBox) -> Vec<usize> {
        let (sx, sy, ex, ey) = self.cell_range(rect);
        let mut out: Vec<usize> = Vec::new();
        for gy in sy..=ey {
            for gx in sx..=ex {
                for &idx in self.cell(&gx, &gy) {
                    if !out.contains(&idx) {
                        out.push(idx);
                    }
                }
            }
        }
        out
    }

    /// The indices in one cell, in box-left order.
    pub fn cell(&self, gx: &i32, gy: &i32) -> &[usize] {
        &self.cells[self.base.cell_index(*gx, *gy)]
    }

    /// `ColPartitionGrid::ReflectInYAxis`: mirror every partition box in x
    /// (used for right-to-left pages, which are processed reflected).
    pub fn reflect_in_y_axis(&mut self) {
        for p in self.partitions.iter_mut() {
            let b = p.bbox;
            p.bbox = GridBox {
                left: -b.right,
                bottom: b.bottom,
                right: -b.left,
                top: b.top,
            };
        }
    }

    /// `ColPartitionGrid::MakeColPartSets` (colpartitiongrid.cpp): build one
    /// candidate column set per grid row, from the partitions whose
    /// bottom-left cell lands in that row. Noise, and single-blob unknowns,
    /// are skipped. Returns None when there are no usable partitions.
    pub fn make_col_part_sets(&self) -> Option<Vec<Option<ColPartitionSet>>> {
        let rows = self.base.gridheight.max(0) as usize;
        let mut sets: Vec<Option<ColPartitionSet>> = vec![None; rows];
        let mut any_parts_found = false;
        for p in self.partitions.iter() {
            let blob_type = p.blob_type();
            if blob_type != BlobRegionType::Noise
                && (blob_type != BlobRegionType::Unknown || p.boxes.len() != 1)
            {
                let gy = self.base.grid_coords(p.bbox.left, p.bbox.bottom).1;
                let slot = sets.get_mut(gy as usize)?;
                match slot {
                    Some(set) => set.add_partition(p.clone()),
                    None => *slot = Some(ColPartitionSet::from_partition(p.clone())),
                }
                any_parts_found = true;
            }
        }
        if any_parts_found { Some(sets) } else { None }
    }

    /// `FindMargin` (colpartitiongrid.cpp:1764): the margin in one
    /// direction, reduced by the first neighbour that overlaps enough and
    /// lies before the current limit.
    pub fn find_margin(
        &self,
        x: i32,
        right_to_left: bool,
        mut x_limit: i32,
        y_bottom: i32,
        y_top: i32,
        not_this: usize,
    ) -> i32 {
        const K_MARGIN_OVERLAP_FRACTION: f64 = 0.25; // colpartitiongrid.cpp:45
        let height = y_top - y_bottom;
        let mut side_search = ColPartitionGridSearch::new(self);
        side_search.set_unique_mode(true);
        side_search.start_side_search(x, y_bottom, y_top);
        while let Some(idx) = side_search.next_side_search(right_to_left) {
            if idx == not_this {
                continue; // Ignore itself.
            }
            // The overlap must be enough, based on the smaller height, so a
            // large partition cannot smash through a small one.
            let boxed = self.partitions[idx].bbox;
            let mut min_overlap = height.min(boxed.height());
            min_overlap = (f64::from(min_overlap) * K_MARGIN_OVERLAP_FRACTION + 0.5) as i32;
            let y_overlap = y_top.min(boxed.top) - y_bottom.max(boxed.bottom);
            if y_overlap < min_overlap {
                continue;
            }
            // Must be going the right way.
            let x_edge = if right_to_left {
                boxed.right
            } else {
                boxed.left
            };
            if (x_edge < x) != right_to_left {
                continue;
            }
            // Past the limit: the limit does.
            if (x_edge < x_limit) == right_to_left {
                break;
            }
            // It reduces the limit, so keep it.
            x_limit = x_edge;
        }
        x_limit
    }

    /// `FindPartitionMargins` (colpartitiongrid.cpp:1731): set the margins
    /// of one partition, starting from its column (when it has one).
    pub fn find_partition_margins(&mut self, columns: Option<&ColPartitionSet>, idx: usize) {
        let boxed = self.partitions[idx].bbox;
        let y = self.partitions[idx].mid_y();
        // The initial margins come from the column, when there is one.
        let mut left_margin = self.base.bleft.0;
        let mut right_margin = self.base.tright.0;
        if let Some(cols) = columns {
            if let Some(ci) = cols.column_containing(boxed.left, y) {
                if let Some(c) = cols.column(ci) {
                    left_margin = c.left_at_y(y);
                }
            }
            if let Some(ci) = cols.column_containing(boxed.right, y) {
                if let Some(c) = cols.column(ci) {
                    right_margin = c.right_at_y(y);
                }
            }
        }
        left_margin -= K_COLUMN_WIDTH_FACTOR;
        right_margin += K_COLUMN_WIDTH_FACTOR;
        // Search for partitions that reduce each margin.
        let left_margin = self.find_margin(
            boxed.left + boxed.height(),
            true,
            left_margin,
            boxed.bottom,
            boxed.top,
            idx,
        );
        self.partitions[idx].left_margin = left_margin;
        let right_margin = self.find_margin(
            boxed.right - boxed.height(),
            false,
            right_margin,
            boxed.bottom,
            boxed.top,
            idx,
        );
        self.partitions[idx].right_margin = right_margin;
    }

    /// `GridFindMargins` (colpartitiongrid.cpp:988): recompute the margins
    /// of every partition, using the column set of its grid row.
    pub fn grid_find_margins(&mut self, best_columns: Option<&[Option<ColPartitionSet>]>) {
        for idx in 0..self.partitions.len() {
            let gy = self
                .base
                .grid_coords(
                    self.partitions[idx].bbox.left,
                    self.partitions[idx].bbox.bottom,
                )
                .1;
            let columns = best_columns
                .and_then(|bc| bc.get(gy as usize))
                .and_then(|c| c.as_ref());
            self.find_partition_margins(columns, idx);
        }
    }

    /// `SmoothInOneDirection` (colpartitiongrid.cpp:1565): look for definite
    /// text or image in one direction and report the region type and the
    /// distance at which the decision was reached. `count_pixels` and
    /// `blank_in_between` are the C++'s `ImageFind` helpers over the non-text
    /// map.
    ///
    /// The C++ counts are unsigned, so the scores wrap exactly as there; the
    /// port keeps that arithmetic.
    fn smooth_in_one_direction(
        &self,
        direction: BlobNeighbourDir,
        part_idx: usize,
        blobs: &[PartBlob],
        count_pixels: &dyn Fn(&GridBox) -> i32,
        blank_in_between: &dyn Fn(&GridBox, &GridBox) -> bool,
    ) -> (BlobRegionType, i32) {
        let part = self.partition(part_idx);
        let part_box = part.bbox;
        let (search_box, dist_scaling) =
            compute_search_box_and_scaling(direction, &part_box, self.base.gridsize);
        let image_region = count_pixels(&search_box) > 0;
        let dists = accumulate_part_distances(
            self,
            part_idx,
            dist_scaling,
            &search_box,
            blobs,
            blank_in_between,
        );
        let mut counts = [0u32; NPT_COUNT];
        // Image in the search box tips the balance in image's favour.
        let image_bias = if image_region {
            K_SMOOTH_DECISION_MARGIN / 2
        } else {
            0
        };
        let text_dir = part.blob_type();
        let flow_type = part.flow;
        // Assigned before every exit from the loop below.
        let mut best_distance;
        loop {
            // Find the smallest entry across the vectors.
            let mut min_dist = i32::MAX;
            for i in 0..NPT_COUNT {
                if (counts[i] as usize) < dists[i].len() && dists[i][counts[i] as usize] < min_dist
                {
                    min_dist = dists[i][counts[i] as usize];
                }
            }
            // Step every count forward to include min_dist.
            for i in 0..NPT_COUNT {
                while (counts[i] as usize) < dists[i].len()
                    && dists[i][counts[i] as usize] <= min_dist
                {
                    counts[i] += 1;
                }
            }
            let image_count = counts[NeighbourPartitionType::Image as usize];
            let htext_score = counts[NeighbourPartitionType::HText as usize]
                .wrapping_add(counts[NeighbourPartitionType::WeakHText as usize])
                .wrapping_sub(
                    image_count.wrapping_add(counts[NeighbourPartitionType::WeakVText as usize]),
                );
            let vtext_score = counts[NeighbourPartitionType::VText as usize]
                .wrapping_add(counts[NeighbourPartitionType::WeakVText as usize])
                .wrapping_sub(
                    image_count.wrapping_add(counts[NeighbourPartitionType::WeakHText as usize]),
                );
            let margin = K_SMOOTH_DECISION_MARGIN as u32;
            if image_count > 0
                && (image_bias as u32).wrapping_sub(htext_score) >= margin
                && (image_bias as u32).wrapping_sub(vtext_score) >= margin
            {
                let image_dists = &dists[NeighbourPartitionType::Image as usize];
                let mut bd = image_dists.first().copied().unwrap_or(min_dist);
                if let Some(&d) = dists[NeighbourPartitionType::WeakVText as usize].first() {
                    if bd > d {
                        bd = d;
                    }
                }
                if let Some(&d) = dists[NeighbourPartitionType::WeakHText as usize].first() {
                    if bd > d {
                        bd = d;
                    }
                }
                return (BlobRegionType::PolyImage, bd);
            }
            best_distance = min_dist;
            if (text_dir != BlobRegionType::VertText || flow_type != BlobTextFlowType::Chain)
                && counts[NeighbourPartitionType::HText as usize] > 0
                && htext_score >= margin
            {
                return (
                    BlobRegionType::Text,
                    dists[NeighbourPartitionType::HText as usize][0],
                );
            } else if (text_dir != BlobRegionType::Text || flow_type != BlobTextFlowType::Chain)
                && counts[NeighbourPartitionType::VText as usize] > 0
                && vtext_score >= margin
            {
                return (
                    BlobRegionType::VertText,
                    dists[NeighbourPartitionType::VText as usize][0],
                );
            }
            if min_dist == i32::MAX {
                break;
            }
        }
        (BlobRegionType::Unknown, best_distance)
    }

    /// `SmoothRegionType` (colpartitiongrid.cpp:1444): ask each of the four
    /// directions what lies around the partition and, when one of them answers
    /// close enough, give the partition that type. Returns true when it
    /// changed.
    fn smooth_region_type(
        &mut self,
        part_idx: usize,
        blobs: &mut [PartBlob],
        count_pixels: &dyn Fn(&GridBox) -> i32,
        blank_in_between: &dyn Fn(&GridBox, &GridBox) -> bool,
    ) -> bool {
        let part_box = self.partition(part_idx).bbox;
        let mut best_type = BlobRegionType::Unknown;
        let mut best_dist = i32::MAX;
        let mut max_dist = part_box.width().min(part_box.height());
        max_dist = (max_dist * K_MAX_NEIGHBOUR_DIST_FACTOR).max(self.base.gridsize * 2);
        // Search with the pad truncated on each side of the box in turn.
        let mut any_image = false;
        let mut all_image = true;
        for direction in [
            BlobNeighbourDir::Left,
            BlobNeighbourDir::Below,
            BlobNeighbourDir::Right,
            BlobNeighbourDir::Above,
        ] {
            let (region, dist) = self.smooth_in_one_direction(
                direction,
                part_idx,
                blobs,
                count_pixels,
                blank_in_between,
            );
            if region != BlobRegionType::Unknown && dist < best_dist {
                best_dist = dist;
                best_type = region;
            }
            if region == BlobRegionType::PolyImage {
                any_image = true;
            } else {
                all_image = false;
            }
        }
        if best_dist > max_dist {
            return false; // Too far away to set the type with it.
        }
        let (flow, blob_type) = (
            self.partition(part_idx).flow,
            self.partition(part_idx).blob_type(),
        );
        if flow == BlobTextFlowType::StrongChain && !all_image {
            return false; // We are not modifying it.
        }
        let mut new_type = blob_type;
        let mut new_flow = flow;
        if best_type == BlobRegionType::Text && !any_image {
            new_flow = BlobTextFlowType::StrongChain;
            new_type = BlobRegionType::Text;
        } else if best_type == BlobRegionType::VertText && !any_image {
            new_flow = BlobTextFlowType::StrongChain;
            new_type = BlobRegionType::VertText;
        } else if best_type == BlobRegionType::PolyImage {
            new_flow = BlobTextFlowType::Nontext;
            new_type = BlobRegionType::Unknown;
        }
        if new_type != blob_type || new_flow != flow {
            {
                let part = self.partition_mut(part_idx);
                part.flow = new_flow;
                part.set_blob_type(new_type);
            }
            let part = self.partition(part_idx).clone();
            part.set_blob_types(blobs);
            return true;
        }
        false
    }

    /// `GridSmoothNeighbours` (colpartitiongrid.cpp:635): smooth the region
    /// type of every partition whose flow matches `source_type`, skipping
    /// lines. Returns true when anything changed, so the caller can repeat.
    pub fn grid_smooth_neighbours(
        &mut self,
        source_type: BlobTextFlowType,
        blobs: &mut [PartBlob],
        count_pixels: &dyn Fn(&GridBox) -> i32,
        blank_in_between: &dyn Fn(&GridBox, &GridBox) -> bool,
    ) -> bool {
        let count = self.count_partitions();
        let mut any_changed = false;
        for idx in 0..count {
            let part = self.partition(idx);
            if part.flow != source_type || part.blob_type().is_line() {
                continue;
            }
            if self.smooth_region_type(idx, blobs, count_pixels, blank_in_between) {
                any_changed = true;
            }
        }
        any_changed
    }

    /// `ReTypeBlobs` (colpartitiongrid.cpp:898): mark every blob with its
    /// partition's type and flow, pull the noise blobs out of the grid and
    /// their partition, move an image partition's blobs to the image list, and
    /// drop the partitions that are noise or now empty. Returns the blobs
    /// moved to the image list.
    /// `FindFigureCaptions` (colpartitiongrid.cpp:1081): for every image
    /// partition, find its best caption candidate — the nearest wholly
    /// overlapping text partner above or below — and, when that candidate is
    /// separable from the body text by a small line count or a big gap, mark
    /// those lines as caption text.
    pub fn find_figure_captions(&mut self, blobs: &mut [PartBlob]) {
        // colpartitiongrid.cpp:39-43.
        const K_MAX_CAPTION_LINES: i32 = 7;
        const K_MIN_CAPTION_GAP_RATIO: f64 = 2.0;
        const K_MIN_CAPTION_GAP_HEIGHT_RATIO: f64 = 0.5;
        let count = self.count_partitions();
        for idx in 0..count {
            if idx >= self.count_partitions() || !self.partition(idx).is_image_type() {
                continue;
            }
            let part_box = self.partition(idx).bbox;
            let mut best_caption: Option<usize> = None;
            let mut best_dist = 0;
            let mut best_upper = false;
            // Handle the lower and the upper direction.
            for upper in [false, true] {
                let partners = if upper {
                    self.partition(idx).upper_partners.clone()
                } else {
                    self.partition(idx).lower_partners.clone()
                };
                // If there are image partners, this direction is not usable.
                if partners.iter().any(|&p| self.partition(p).is_image_type()) {
                    continue;
                }
                // Find the nearest wholly overlapping text partner.
                for &p in &partners {
                    let partner = self.partition(p);
                    if !partner.is_text_type() || partner.box_type() == PolyBlockType::Table {
                        continue;
                    }
                    let partner_box = partner.bbox;
                    if partner_box.left >= part_box.left && partner_box.right <= part_box.right {
                        let dist = partner_box.y_gap(&part_box);
                        if best_caption.is_none() || dist < best_dist {
                            best_dist = dist;
                            best_caption = Some(p);
                            best_upper = upper;
                        }
                    }
                }
            }
            let Some(caption) = best_caption else {
                continue;
            };
            // Look for either a small number of lines or a gap separating the
            // caption from the body text.
            let mut line_count = 0;
            let mut biggest_gap = 0;
            let mut smallest_gap = i32::from(i16::MAX);
            let mut total_height = 0;
            let mut mean_height = 0;
            let mut end_partner: Option<usize> = None;
            let mut next_partner = Some(caption);
            while let Some(partner) = next_partner {
                if line_count > K_MAX_CAPTION_LINES {
                    break;
                }
                if !self.partition(partner).is_text_type() {
                    end_partner = Some(partner);
                    break;
                }
                line_count += 1;
                total_height += self.partition(partner).bbox.height();
                next_partner = self.partition(partner).singleton_partner(best_upper);
                if let Some(next) = next_partner {
                    let gap = self
                        .partition(partner)
                        .bbox
                        .y_gap(&self.partition(next).bbox);
                    if gap > biggest_gap {
                        biggest_gap = gap;
                        end_partner = Some(next);
                        mean_height = total_height / line_count;
                    } else if gap < smallest_gap {
                        smallest_gap = gap;
                    }
                    // Stop when the gap looks big against both the text size
                    // and the smallest gap seen so far.
                    if f64::from(biggest_gap)
                        > f64::from(mean_height) * K_MIN_CAPTION_GAP_HEIGHT_RATIO
                        && f64::from(biggest_gap)
                            > f64::from(smallest_gap) * K_MIN_CAPTION_GAP_RATIO
                    {
                        break;
                    }
                }
            }
            if next_partner.is_none() && line_count <= K_MAX_CAPTION_LINES {
                end_partner = None; // No gap, but the line count is small.
            }
            if line_count <= K_MAX_CAPTION_LINES {
                // This is a qualified caption: mark the text as caption.
                let mut partner = Some(caption);
                while let Some(p) = partner {
                    if end_partner == Some(p) {
                        break;
                    }
                    let next = self.partition(p).singleton_partner(best_upper);
                    self.partition_mut(p).set_type(PolyBlockType::CaptionText);
                    self.partition_mut(p).set_blob_types(blobs);
                    partner = next;
                }
            }
        }
    }

    pub fn re_type_blobs(&mut self, blobs: &mut [PartBlob]) -> Vec<usize> {
        let mut image_blobs: Vec<usize> = Vec::new();
        let count = self.count_partitions();
        for idx in 0..count {
            if idx >= self.count_partitions() {
                continue;
            }
            let (blob_type, flow) = {
                let part = self.partition(idx);
                (part.blob_type(), part.flow)
            };
            let mut any_blobs_moved = false;
            if blob_type == BlobRegionType::PolyImage || blob_type == BlobRegionType::RectImage {
                // The whole partition is image material.
                image_blobs.extend(self.partition(idx).boxes.iter().copied());
            } else if blob_type != BlobRegionType::Noise {
                // Make sure the blobs carry the correct type and flow.
                let boxes = self.partition(idx).boxes.clone();
                let mut kept: Vec<usize> = Vec::new();
                for b in boxes {
                    if blobs[b].region == BlobRegionType::Noise {
                        // Deprecated in the C++: the blob leaves the partition.
                        blobs[b].owner = None;
                        any_blobs_moved = true;
                    } else {
                        blobs[b].region = blob_type;
                        if blobs[b].flow != BlobTextFlowType::Leader {
                            blobs[b].flow = flow;
                        }
                        kept.push(b);
                    }
                }
                if any_blobs_moved {
                    let part = self.partition_mut(idx);
                    part.boxes = kept;
                    part.compute_limits(blobs);
                }
            }
            if blob_type == BlobRegionType::Noise || self.partition(idx).boxes.is_empty() {
                // Disown the boxes and drop the partition from the grid.
                let boxes = self.partition(idx).boxes.clone();
                for b in boxes {
                    if blobs[b].owner == Some(idx) {
                        blobs[b].owner = None;
                    }
                }
                self.remove_partition(idx);
            } else if any_blobs_moved {
                // The partition's limits changed, so it moves in the grid.
                self.remove_partition(idx);
                self.insert_registered(idx, true, true);
            }
        }
        image_blobs
    }

    /// `DeleteUnknownParts` (colpartitiongrid.cpp:1044): mark every partition of
    /// unknown type as non-text noise, let its blobs take that type, release
    /// them so the caller sweeps them up, and drop the partition from the
    /// grid. Returns the partitions that were dropped.
    pub fn delete_unknown_parts(&mut self, blobs: &mut [PartBlob]) -> Vec<usize> {
        let count = self.count_partitions();
        let mut dropped: Vec<usize> = Vec::new();
        for idx in 0..count {
            if idx >= self.count_partitions() {
                continue;
            }
            if self.partition(idx).blob_type() != BlobRegionType::Unknown {
                continue;
            }
            self.remove_partition(idx);
            {
                let part = self.partition_mut(idx);
                part.flow = BlobTextFlowType::Nontext;
                part.set_blob_type(BlobRegionType::Noise);
                // The blobs take the type before they are released.
                part.set_blob_types(blobs);
            }
            let boxes = self.partition(idx).boxes.clone();
            for b in boxes {
                if blobs[b].owner == Some(idx) {
                    blobs[b].owner = None;
                }
            }
            self.partition_mut(idx).boxes.clear();
            dropped.push(idx);
        }
        dropped
    }

    /// `DeleteNonLeaderParts` (colpartitiongrid.cpp:1063): every partition that
    /// is not a leader releases its non-leader boxes; one left holding leader
    /// boxes stays in the grid, and one left empty is dropped.
    pub fn delete_non_leader_parts(&mut self, blobs: &mut [PartBlob]) {
        let count = self.count_partitions();
        for idx in 0..count {
            if idx >= self.count_partitions() {
                continue;
            }
            if self.partition(idx).flow == BlobTextFlowType::Leader {
                continue;
            }
            self.remove_partition(idx);
            if self.partition_mut(idx).release_non_leader_boxes(blobs, idx) {
                self.insert_registered(idx, true, true);
            }
        }
    }

    /// `SplitOverlappingPartitions` (colpartitiongrid.cpp:523): resolve the
    /// overlaps that cannot be merged — where removing a much bigger box fixes
    /// the overlap, that box gets its own big partition; otherwise the side
    /// with more overlapping boxes is split; and a lone partition that still
    /// has more than two unresolved overlaps is handed to the big-parts list.
    pub fn split_overlapping_partitions(
        &mut self,
        blobs: &mut [PartBlob],
        first_owner: usize,
    ) -> Vec<ColPartition> {
        let ok_overlap = tiny_enough_overlap(self);
        let mut big_parts: Vec<ColPartition> = Vec::new();
        let count = self.count_partitions();
        for part_idx in 0..count {
            if part_idx >= self.count_partitions() || self.partition(part_idx).boxes.is_empty() {
                continue;
            }
            let boxed = self.partition(part_idx).bbox;
            let mut unresolved_overlaps = 0;
            let neighbours = find_overlapping_partitions(self, &boxed, part_idx);
            let mut restarted = false;
            for &n in &neighbours {
                if n == part_idx {
                    continue;
                }
                let part = self.partition(part_idx).clone();
                let neigh = self.partition(n).clone();
                if !neigh.bbox.overlaps(&part.bbox) {
                    continue;
                }
                if neigh.ok_merge_overlap(&part, &part, ok_overlap)
                    && part.ok_merge_overlap(&neigh, &neigh, ok_overlap)
                {
                    continue; // The overlap is OK both ways.
                }
                // If removing the biggest box from the partition eliminates
                // the overlap and it is much bigger than what is left behind,
                // it is a drop-cap or junk: give it its own partition.
                if !part.is_singleton() {
                    if let Some(excluded) = part.biggest_box(blobs) {
                        let shrunken = part.bounds_without_box(blobs, excluded);
                        if !shrunken.overlaps(&neigh.bbox)
                            && f64::from(blobs[excluded].bbox.height())
                                > K_BIG_PART_SIZE_RATIO * f64::from(shrunken.height())
                        {
                            let owner = first_owner + big_parts.len();
                            // Leave the grid before the box shrinks, as the C++ does
                            // (colpartitiongrid.cpp:561, 578): `remove_partition`
                            // finds the cells from the current box, so afterwards it
                            // misses the old ones and the stale entries make
                            // `merge_part` absorb this partition for ever.
                            self.remove_partition(part_idx);
                            big_parts.push(remove_bad_box(self, blobs, part_idx, excluded, owner));
                            self.insert_registered(part_idx, true, true);
                            restarted = true;
                            break;
                        }
                    }
                } else if part.bbox.contains_box(&neigh.bbox) {
                    unresolved_overlaps += 1;
                    continue; // No amount of splitting will fix it.
                }
                // The same test for the neighbour.
                if !neigh.is_singleton() {
                    if let Some(excluded) = neigh.biggest_box(blobs) {
                        let shrunken = neigh.bounds_without_box(blobs, excluded);
                        if !shrunken.overlaps(&part.bbox)
                            && f64::from(blobs[excluded].bbox.height())
                                > K_BIG_PART_SIZE_RATIO * f64::from(shrunken.height())
                        {
                            let owner = first_owner + big_parts.len();
                            self.remove_partition(n);
                            big_parts.push(remove_bad_box(self, blobs, n, excluded, owner));
                            self.insert_registered(n, true, true);
                            restarted = true;
                            break;
                        }
                    }
                }
                // Split whichever side has the more overlapping boxes.
                let part_overlap_count = part.count_overlapping_boxes(blobs, &neigh.bbox);
                let neighbour_overlap_count = neigh.count_overlapping_boxes(blobs, &part.bbox);
                let mut right_part: Option<ColPartition> = None;
                if neighbour_overlap_count <= part_overlap_count || part.is_singleton() {
                    if let Some(split_blob) = neigh.overlap_split_blob(blobs, &part.bbox) {
                        self.remove_partition(n);
                        right_part = self.partition_mut(n).split_at_blob(blobs, split_blob);
                        self.insert_registered(n, true, true);
                    }
                } else if let Some(split_blob) = part.overlap_split_blob(blobs, &neigh.bbox) {
                    self.remove_partition(part_idx);
                    right_part = self
                        .partition_mut(part_idx)
                        .split_at_blob(blobs, split_blob);
                    self.insert_registered(part_idx, true, true);
                }
                if let Some(right) = right_part {
                    self.insert_partition(right);
                    restarted = true;
                    break;
                }
            }
            if restarted {
                continue;
            }
            if unresolved_overlaps > 2 && self.partition(part_idx).is_singleton() {
                // This partition is no good: give it its own big partition.
                let mut part = self.partition(part_idx).clone();
                part.block_owned = true;
                self.remove_partition(part_idx);
                big_parts.push(part);
            }
        }
        big_parts
    }

    /// `ComputeTotalOverlap` (colpartitiongrid.cpp:322): the total pairwise
    /// overlap of the partitions. When `with_overlap_grid` is set, a grid of
    /// shallow copies of the overlapping partitions is returned as well, so a
    /// caller can see where the overlap is.
    pub fn compute_total_overlap(
        &self,
        with_overlap_grid: bool,
    ) -> (i32, Option<ColPartitionGrid>) {
        let mut total_overlap = 0;
        let mut overlap_grid: Option<ColPartitionGrid> = None;
        for idx in 0..self.count_partitions() {
            let part = self.partition(idx);
            let part_box = part.bbox;
            let neighbours = find_overlapping_partitions(self, &part_box, idx);
            let mut any_part_overlap = false;
            for &n in &neighbours {
                let n_box = self.partition(n).bbox;
                let overlap = n_box.intersection(&part_box).area();
                if overlap > 0 && with_overlap_grid {
                    let grid = overlap_grid.get_or_insert_with(|| {
                        ColPartitionGrid::new(self.base.gridsize, self.base.bleft, self.base.tright)
                    });
                    grid.insert_partition(self.partition(n).shallow_copy());
                    if !any_part_overlap {
                        grid.insert_partition(part.shallow_copy());
                    }
                }
                any_part_overlap = true;
                total_overlap += overlap;
            }
        }
        (total_overlap, overlap_grid)
    }

    /// `MergePart` (colpartitiongrid.cpp:118): repeatedly merge `part_idx`
    /// with the best candidate whose overlap increase is at most zero, using
    /// `box_cb` to size the search box and `confirm_cb` to vet the candidate.
    /// Returns true when any merge happened.
    pub fn merge_part(
        &mut self,
        part_idx: usize,
        box_cb: &dyn Fn(&ColPartition, &mut GridBox) -> bool,
        confirm_cb: &dyn Fn(&ColPartition, &ColPartition, &[PartBlob]) -> bool,
        blobs: &mut [PartBlob],
    ) -> bool {
        if self.partition(part_idx).is_unmergeable_type() {
            return false;
        }
        let mut any_done = false;
        loop {
            let mut merge_done = false;
            // Each round the box may have grown, so recompute it.
            let mut boxed = self.partition(part_idx).bbox;
            if !box_cb(self.partition(part_idx), &mut boxed) {
                break;
            }
            let ok_overlap = tiny_enough_overlap(self);
            let candidates = find_merge_candidates(self, part_idx, &boxed, ok_overlap, blobs);
            if let Some((neighbour, increase)) =
                best_merge_candidate(self, part_idx, &candidates, blobs, confirm_cb)
            {
                if increase <= 0 {
                    // Looks like a good candidate, so merge it: the neighbour
                    // leaves the grid, is absorbed, and the changed partition
                    // is re-inserted.
                    let neighbour_part = self.partition(neighbour).clone();
                    self.remove_partition(neighbour);
                    self.partition_mut(part_idx)
                        .absorb(&neighbour_part, blobs, None);
                    self.remove_partition(part_idx);
                    self.insert_registered(part_idx, true, true);
                    merge_done = true;
                    any_done = true;
                }
            }
            if !merge_done {
                break;
            }
        }
        any_done
    }

    /// `Merges` (colpartitiongrid.cpp:99): run `merge_part` over every
    /// partition in the grid.
    pub fn merges(
        &mut self,
        box_cb: &dyn Fn(&ColPartition, &mut GridBox) -> bool,
        confirm_cb: &dyn Fn(&ColPartition, &ColPartition, &[PartBlob]) -> bool,
        blobs: &mut [PartBlob],
    ) {
        let count = self.count_partitions();
        for idx in 0..count {
            self.merge_part(idx, box_cb, confirm_cb, blobs);
        }
    }

    /// `ColPartitionGrid::MakeSingleColumnSet` (colpartitiongrid.cpp): one
    /// candidate set covering the whole page's text — the union of the text
    /// (or image) partitions' left and right tabs. None when the page has no
    /// such partition.
    pub fn make_single_column_set(
        &self,
        width_is_good: &dyn Fn(i32) -> bool,
    ) -> Option<ColPartitionSet> {
        let mut single: Option<ColPartition> = None;
        for p in self.partitions.iter() {
            let blob_type = p.blob_type();
            if blob_type == BlobRegionType::Noise
                || (blob_type == BlobRegionType::Unknown && p.boxes.len() == 1)
            {
                continue; // Not usable as column material.
            }
            let flow = p.flow;
            let is_text_flow = blob_type == BlobRegionType::Text
                && matches!(
                    flow,
                    BlobTextFlowType::StrongChain
                        | BlobTextFlowType::Chain
                        | BlobTextFlowType::Leader
                        | BlobTextFlowType::TextOnImage
                );
            if is_text_flow
                || matches!(
                    blob_type,
                    BlobRegionType::RectImage | BlobRegionType::PolyImage
                )
            {
                match single.as_mut() {
                    None => {
                        let mut s = p.shallow_copy();
                        s.set_blob_type(BlobRegionType::Text);
                        // Copy the tabs from itself to set up the margins.
                        let src = s.clone();
                        s.copy_left_tab(&src, false);
                        s.copy_right_tab(&src, false);
                        single = Some(s);
                    }
                    Some(s) => {
                        // Extend the single column to cover this partition's
                        // tabs when they reach further out.
                        if p.left_key < s.left_key {
                            s.copy_left_tab(p, false);
                        }
                        if p.right_key > s.right_key {
                            s.copy_right_tab(p, false);
                        }
                    }
                }
            }
        }
        let mut single = single?;
        single.set_column_goodness(width_is_good(single.column_width()));
        Some(ColPartitionSet::from_partition(single))
    }

    /// `CountPartitions`.
    pub fn count_partitions(&self) -> usize {
        self.partitions.len()
    }
}

/// `OKMergeCandidate` (colpartitiongrid.cpp:181): whether the two partitions
/// might believably be part of a single text line — the types must match,
/// neither may be unmergeable, they must be close enough across the textline,
/// and either their medians overlap or one is an acceptable diacritic.
pub fn ok_merge_candidate(
    part: &ColPartition,
    candidate: &ColPartition,
    blobs: &[PartBlob],
) -> bool {
    if std::ptr::eq(part, candidate) {
        return false; // Ignore itself.
    }
    if !part.types_match(candidate) || candidate.is_unmergeable_type() {
        return false; // Don't mix inappropriate types.
    }
    let part_box = part.bbox;
    let c_box = candidate.bbox;
    if candidate.is_vertical_type() || part.is_vertical_type() {
        let h_dist = -part.h_core_overlap(candidate);
        if h_dist >= part_box.width().max(c_box.width()) / 2 {
            return false; // Too far away.
        }
    } else {
        // A coarse filter by vertical distance.
        let v_dist = -part.v_core_overlap(candidate);
        if v_dist >= part_box.height().max(c_box.height()) / 2 {
            return false; // Too far away.
        }
        // Either the medians overlap in y, or one is a good diacritic base.
        if !part.v_significant_core_overlap(candidate)
            && !part.ok_diacritic_merge(candidate, blobs)
            && !candidate.ok_diacritic_merge(part, blobs)
        {
            return false;
        }
    }
    true
}

/// `IncreaseInOverlap` (colpartitiongrid.cpp:233): the increase in overlap of
/// the partitions in `part_idxs` when `merge1` and `merge2` are combined. An
/// overlap is not counted when it passes the `OKMergeOverlap` test. The C++
/// walks pointers; the port walks grid indices, and skips `part_idxs` entries
/// that are the merging pair themselves.
pub fn increase_in_overlap(
    grid: &ColPartitionGrid,
    merge1: usize,
    merge2: usize,
    ok_overlap: i32,
    part_idxs: &[usize],
) -> i32 {
    let m1 = grid.partition(merge1);
    let m2 = grid.partition(merge2);
    let mut total_area = 0;
    let merged_box = m1.bbox.union(&m2.bbox);
    for &idx in part_idxs {
        if idx == merge1 || idx == merge2 {
            continue;
        }
        let part = grid.partition(idx);
        let part_box = part.bbox;
        // The overlap of the merged box with this partition.
        let mut overlap_area = part_box.intersection(&merged_box).area();
        if overlap_area > 0 && !part.ok_merge_overlap(m1, m2, ok_overlap) {
            total_area += overlap_area;
            // Subtract the overlap with each of the two merge parts.
            overlap_area = part_box.intersection(&m1.bbox).area();
            if overlap_area > 0 {
                total_area -= overlap_area;
            }
            let mut intersection_box = part_box.intersection(&m2.bbox);
            overlap_area = intersection_box.area();
            if overlap_area > 0 {
                total_area -= overlap_area;
                // Add back the three-way area.
                intersection_box.intersect_with(&m1.bbox);
                overlap_area = intersection_box.area();
                if overlap_area > 0 {
                    total_area += overlap_area;
                }
            }
        }
    }
    total_area
}

/// `TestCompatibleCandidates` (colpartitiongrid.cpp:294): every candidate must
/// either be a good diacritic merge with `part`, or be an OK merge candidate
/// with every other candidate — the escape hatch that lets a row like
/// "join-this" merge when a stray dash touches both words.
pub fn test_compatible_candidates(
    part: &ColPartition,
    candidates: &[ColPartition],
    blobs: &[PartBlob],
) -> bool {
    for candidate in candidates {
        if !candidate.ok_diacritic_merge(part, blobs) {
            for candidate2 in candidates {
                if !std::ptr::eq(candidate2, candidate)
                    && !ok_merge_candidate(candidate, candidate2, blobs)
                {
                    return false;
                }
            }
        }
    }
    true
}

/// `FindMergeCandidates` (colpartitiongrid.cpp:1354): the partitions
/// inside `search_box` that `part` could believably merge with, rejecting
/// any whose combined box would overlap a third partition
/// inappropriately. The C++ runs a unique-mode rect search; the port
/// filters the cell candidates by real box overlap, which is the same set.
pub fn find_merge_candidates(
    grid: &ColPartitionGrid,
    part_idx: usize,
    search_box: &GridBox,
    ok_overlap: i32,
    blobs: &[PartBlob],
) -> Vec<usize> {
    let part = grid.partition(part_idx);
    let part_box = part.bbox;
    let mut candidates: Vec<usize> = Vec::new();
    for candidate_idx in grid.partitions_in_rect(search_box) {
        if candidate_idx == part_idx {
            continue;
        }
        let candidate = grid.partition(candidate_idx);
        if !candidate.bbox.overlaps(search_box) {
            continue;
        }
        if !ok_merge_candidate(part, candidate, blobs) {
            continue;
        }
        let c_box = candidate.bbox;
        // If one box contains the other the merge is a no-brainer;
        // otherwise the combined box must not inappropriately overlap
        // anything new.
        if !part_box.contains_box(&c_box) && !c_box.contains_box(&part_box) {
            let merged_box = part_box.union(&c_box);
            let mut rejected = false;
            for neighbour_idx in grid.partitions_in_rect(&merged_box) {
                if neighbour_idx == part_idx || neighbour_idx == candidate_idx {
                    continue; // Ignore itself.
                }
                let neighbour = grid.partition(neighbour_idx);
                if !neighbour.bbox.overlaps(&merged_box) {
                    continue;
                }
                if neighbour.ok_merge_overlap(part, candidate, ok_overlap) {
                    continue; // This kind of merge overlap is OK.
                }
                let n_box = neighbour.bbox;
                // The overlap is OK if the neighbour already overlapped
                // one of the pair, or would be a suitable merge with one.
                if !n_box.overlaps(&part_box)
                    && !n_box.overlaps(&c_box)
                    && !ok_merge_candidate(part, neighbour, blobs)
                    && !ok_merge_candidate(candidate, neighbour, blobs)
                {
                    rejected = true;
                    break;
                }
            }
            if rejected {
                continue;
            }
        }
        candidates.push(candidate_idx);
    }
    candidates
}

/// colpartitiongrid.cpp:47 — the ratio of the excluded box's height to the
/// height of what is left, for it to be big-part material.
const K_BIG_PART_SIZE_RATIO: f64 = 1.75;

/// `RemoveBadBox` (colpartitiongrid.cpp:511): take the box out of its
/// partition and give it its own big partition.
pub fn remove_bad_box(
    grid: &mut ColPartitionGrid,
    blobs: &mut [PartBlob],
    part_idx: usize,
    box_idx: usize,
    owner: usize,
) -> ColPartition {
    grid.partition_mut(part_idx).remove_box(blobs, box_idx);
    ColPartition::make_big_partition(blobs, box_idx, owner)
}

/// `StartVerticalSearch`/`NextVerticalSearch` over the partition grid: the
/// partitions in the column strip `[xmin, xmax]`, walking the rows
/// outwards from the row of `y` (downwards first when `down` is false,
/// i.e. searching upwards), each row left to right, without duplicates.
pub fn vertical_strip_candidates(
    grid: &ColPartitionGrid,
    xmin: i32,
    xmax: i32,
    y: i32,
    up: bool,
) -> Vec<usize> {
    let (sx, sy) = grid.base.grid_coords(xmin, y);
    let (ex, _) = grid.base.grid_coords(xmax, y);
    let (sx, ex) = (sx.max(0), ex.min(grid.base.gridwidth - 1));
    let mut out: Vec<usize> = Vec::new();
    let mut gy = sy;
    loop {
        if gy < 0 || gy >= grid.base.gridheight {
            break;
        }
        for gx in sx..=ex {
            let ci = grid.base.cell_index(gx, gy);
            for &idx in &grid.cells[ci] {
                if !out.contains(&idx) {
                    out.push(idx);
                }
            }
        }
        if up {
            gy += 1;
        } else {
            gy -= 1;
        }
    }
    out
}

/// `FindPartitionPartners` (colpartitiongrid.cpp:1212): every partition
/// finds its best partner above and below — or left and right when it is a
/// vertical partition — and links them.
pub fn find_partition_partners(grid: &mut ColPartitionGrid) {
    let count = grid.count_partitions();
    for idx in 0..count {
        if idx >= grid.count_partitions() {
            continue;
        }
        if grid.partition(idx).is_vertical_type() {
            find_v_partition_partners(grid, true, idx);
            find_v_partition_partners(grid, false, idx);
        } else {
            find_partition_partners_one(grid, true, idx);
            find_partition_partners_one(grid, false, idx);
        }
    }
}

/// `FindPartitionPartners(upper, part)` (colpartitiongrid.cpp:1229): the
/// best partner in the given vertical direction, stored with AddPartner.
pub fn find_partition_partners_one(grid: &mut ColPartitionGrid, upper: bool, part_idx: usize) {
    // colpartitiongrid.cpp:62.
    const K_MAX_PARTITION_SPACING: f64 = 1.75;
    if grid.partition(part_idx).box_type() == PolyBlockType::Noise {
        return; // Noise is not allowed to partner anything.
    }
    let (boxed, top, bottom, mid_y) = {
        let part = grid.partition(part_idx);
        (
            part.bbox,
            part.median_top,
            part.median_bottom,
            (part.median_bottom + part.median_top) / 2,
        )
    };
    // The C++ subtracts these medians as ints and lets them wrap; a partition
    // that never went through the tab passes can carry extremes, so the port
    // wraps the same way rather than panicking.
    let height = top.wrapping_sub(bottom);
    let mut best_neighbour: Option<usize> = None;
    let mut best_dist = i32::MAX;
    // `upper` searches upwards, so walk the rows in that direction.
    for neighbour in vertical_strip_candidates(grid, boxed.left, boxed.right, mid_y, upper) {
        if neighbour == part_idx || grid.partition(neighbour).box_type() == PolyBlockType::Noise {
            continue; // Noise is not allowed to partner anything.
        }
        let (neighbour_bottom, neighbour_top) = {
            let n = grid.partition(neighbour);
            (n.median_bottom, n.median_top)
        };
        let neighbour_y = (neighbour_bottom + neighbour_top) / 2;
        if upper != (neighbour_y > mid_y) {
            continue;
        }
        {
            let (part, other) = (grid.partition(part_idx), grid.partition(neighbour));
            if !part.h_overlaps(other) && !part.within_same_margins(other) {
                continue;
            }
            if !part.types_match(other) {
                if best_neighbour.is_none() {
                    best_neighbour = Some(neighbour);
                }
                continue;
            }
        }
        let dist = if upper {
            neighbour_bottom - top
        } else {
            bottom - neighbour_top
        };
        if f64::from(dist) <= K_MAX_PARTITION_SPACING * f64::from(height) {
            if dist < best_dist {
                best_dist = dist;
                best_neighbour = Some(neighbour);
            }
        } else {
            break;
        }
    }
    if let Some(best) = best_neighbour {
        ColPartition::add_partner(&mut grid.partitions, part_idx, best, upper);
    }
}

/// `FindVPartitionPartners(to_the_left, part)` (colpartitiongrid.cpp:1280):
/// the mirror image for a vertical partition, searching along its row.
pub fn find_v_partition_partners(grid: &mut ColPartitionGrid, to_the_left: bool, part_idx: usize) {
    if grid.partition(part_idx).box_type() == PolyBlockType::Noise {
        return; // Noise is not allowed to partner anything.
    }
    let (boxed, left, right) = {
        let part = grid.partition(part_idx);
        (part.bbox, part.median_left, part.median_right)
    };
    let width = if right >= left { right - left } else { -1 };
    let mid_x = (left + right) / 2;
    // The candidates along the part's row, in the search direction.
    let mut candidates: Vec<usize> = Vec::new();
    {
        let mut hsearch = ColPartitionGridSearch::new(grid);
        hsearch.start_side_search(mid_x, boxed.bottom, boxed.top);
        while let Some(n) = hsearch.next_side_search(to_the_left) {
            candidates.push(n);
        }
    }
    let mut best_neighbour: Option<usize> = None;
    let mut best_dist = i32::MAX;
    for neighbour in candidates {
        if neighbour == part_idx || grid.partition(neighbour).box_type() == PolyBlockType::Noise {
            continue; // Noise is not allowed to partner anything.
        }
        let (neighbour_left, neighbour_right) = {
            let n = grid.partition(neighbour);
            (n.median_left, n.median_right)
        };
        let neighbour_x = (neighbour_left + neighbour_right) / 2;
        if to_the_left != (neighbour_x < mid_x) {
            continue;
        }
        {
            let (part, other) = (grid.partition(part_idx), grid.partition(neighbour));
            if !part.v_overlaps(other) {
                continue;
            }
            if !part.types_match(other) {
                continue; // Only match to other vertical text.
            }
        }
        let dist = if to_the_left {
            left - neighbour_right
        } else {
            neighbour_left - right
        };
        if dist <= (1.75 * f64::from(width)) as i32 {
            if dist < best_dist || best_neighbour.is_none() {
                best_dist = dist;
                best_neighbour = Some(neighbour);
            }
        } else {
            break;
        }
    }
    // For a vertical partition the upper partner is to the left, and the
    // lower partner to the right.
    if let Some(best) = best_neighbour {
        ColPartition::add_partner(&mut grid.partitions, part_idx, best, to_the_left);
    }
}

/// `ColPartition::RefineTextPartnersByMerge` (colpartition.cpp:2115): while
/// the partition has more than one partner in the direction, merge the
/// candidate sharing the single column whose merge costs the least
/// overlap — allowed to increase it only when `desperate` — marking the
/// partition desperately merged when it does.
fn refine_text_partners_by_merge(
    grid: &mut ColPartitionGrid,
    blobs: &[PartBlob],
    this: usize,
    upper: bool,
    desperate: bool,
) {
    loop {
        let partners = if upper {
            grid.partition(this).upper_partners.clone()
        } else {
            grid.partition(this).lower_partners.clone()
        };
        if partners.len() <= 1 {
            return;
        }
        // The C++ merges the partners with EACH OTHER, not with this: the first
        // partner is the merge target and the candidates are the rest (the loop
        // starts at `it.forward()`, colpartition.cpp:2134), filtered to the same
        // single column as the target.
        let part0 = partners[0];
        let candidates: Vec<usize> = partners[1..]
            .iter()
            .copied()
            .filter(|&c| {
                grid.partition(part0).first_column == grid.partition(c).last_column
                    && grid.partition(part0).last_column == grid.partition(c).first_column
            })
            .collect();
        let merged = best_merge_candidate(grid, part0, &candidates, blobs, &|_, _, _| true);
        let Some((candidate, overlap_increase)) = merged else {
            return; // Can't merge.
        };
        if !(overlap_increase <= 0 || desperate) {
            return;
        }
        // Remove before merging, then re-insert to keep the grid intact.
        let candidate_part = grid.partition(candidate).clone();
        grid.remove_partition(candidate);
        grid.remove_partition(part0);
        // Absorb the candidate into the target, then repoint the partner lists
        // as the C++ Absorb's tail does (colpartition.cpp:743-756): every
        // partner of the absorbed partition drops it and links to the survivor.
        // Without this the refined list never shrinks and the loop never ends.
        let absorbed_lists = [
            candidate_part.upper_partners.clone(),
            candidate_part.lower_partners.clone(),
        ];
        grid.partition_mut(part0)
            .absorb(&candidate_part, blobs, None);
        // The C++ Absorb extracts the absorbed partition's partner lists and
        // deletes it (colpartition.cpp:745-757). The port keeps its slot, and
        // refine_partition_partners still visits it, so empty its lists:
        // otherwise its stale links are one-sided and the refined list of the
        // partition being merged into never shrinks, so the loop never ends.
        grid.partition_mut(candidate).upper_partners.clear();
        grid.partition_mut(candidate).lower_partners.clear();
        for (li, list) in absorbed_lists.iter().enumerate() {
            // li 0 is the absorbed partition's upper partners: they sit above
            // the absorbed one, so from their side both the absorbed one and
            // the survivor sit BELOW them — the C++'s `!upper` on the partner
            // (colpartition.cpp:752-754). li 1, the lower partners, mirrors.
            let partner_upper = li == 1;
            for &p in list {
                ColPartition::remove_partner(grid.partitions_mut(), p, partner_upper, candidate);
                ColPartition::remove_partner(grid.partitions_mut(), p, partner_upper, part0);
                ColPartition::add_partner(grid.partitions_mut(), p, part0, partner_upper);
            }
        }
        grid.insert_registered(part0, true, true);
        if overlap_increase > 0 {
            grid.partition_mut(part0).desperately_merged = true;
        }
    }
}

/// `ColPartition::RefinePartnersInternal` (colpartition.cpp:1981): clean up
/// the partners in one direction by type, then shortcuts, then merging (for
/// flowing text when desperate) and finally by overlap.
fn refine_partners_internal(
    grid: &mut ColPartitionGrid,
    blobs: &[PartBlob],
    this: usize,
    upper: bool,
    get_desperate: bool,
) {
    let count = if upper {
        grid.partition(this).upper_partners.len()
    } else {
        grid.partition(this).lower_partners.len()
    };
    if count <= 1 {
        return;
    }
    ColPartition::refine_partners_by_type(grid.partitions_mut(), this, upper);
    let count = if upper {
        grid.partition(this).upper_partners.len()
    } else {
        grid.partition(this).lower_partners.len()
    };
    if count <= 1 {
        return;
    }
    // Break the transitive partnerships.
    ColPartition::refine_partner_shortcuts(grid.partitions_mut(), this, upper);
    let count = if upper {
        grid.partition(this).upper_partners.len()
    } else {
        grid.partition(this).lower_partners.len()
    };
    if count <= 1 {
        return;
    }
    // Types didn't fix it: flowing text keeps the longest singleton chain.
    if ColPartition::types_similar(grid.partition(this).box_type(), PolyBlockType::FlowingText)
        && get_desperate
    {
        refine_text_partners_by_merge(grid, blobs, this, upper, false);
        let count = if upper {
            grid.partition(this).upper_partners.len()
        } else {
            grid.partition(this).lower_partners.len()
        };
        if count > 1 {
            refine_text_partners_by_merge(grid, blobs, this, upper, true);
        }
    }
    // The last resort is overlap.
    let count = if upper {
        grid.partition(this).upper_partners.len()
    } else {
        grid.partition(this).lower_partners.len()
    };
    if count > 1 {
        ColPartition::refine_partners_by_overlap(grid.partitions_mut(), this, upper);
    }
}

/// `ColPartition::RefinePartners` (colpartition.cpp:1954): refine the
/// partners of one partition, first by type similarity and, on the final
/// pass, by exact type and then by overlap.
pub fn refine_partners(
    grid: &mut ColPartitionGrid,
    blobs: &[PartBlob],
    this: usize,
    block_type: Option<PolyBlockType>,
    get_desperate: bool,
) {
    match block_type {
        Some(t) => {
            if ColPartition::types_similar(grid.partition(this).box_type(), t) {
                refine_partners_internal(grid, blobs, this, true, get_desperate);
                refine_partners_internal(grid, blobs, this, false, get_desperate);
            }
        }
        None => {
            // The final pass (PT_COUNT in the C++): keep only the correctly
            // typed partners, however many there are, and fall back to overlap
            // for the rest, which leaves at most one partner.
            ColPartition::refine_partners_by_type(grid.partitions_mut(), this, true);
            ColPartition::refine_partners_by_type(grid.partitions_mut(), this, false);
            if grid.partition(this).upper_partners.len() > 1 {
                ColPartition::refine_partners_by_overlap(grid.partitions_mut(), this, true);
            }
            if grid.partition(this).lower_partners.len() > 1 {
                ColPartition::refine_partners_by_overlap(grid.partitions_mut(), this, false);
            }
        }
    }
}

/// `RefinePartitionPartners` (colpartitiongrid.cpp:1332): refine the partners
/// of every partition, in block-type order so that chasing multiple
/// partners happens before mismatched types are eliminated, ending with the
/// final pass that keeps only correctly typed partners.
pub fn refine_partition_partners(
    grid: &mut ColPartitionGrid,
    blobs: &[PartBlob],
    get_desperate: bool,
) {
    for type_idx in 1..=crate::textord::colpartition::PolyBlockType::POLY_BLOCK_TYPE_COUNT {
        let block_type = crate::textord::colpartition::PolyBlockType::from_index(type_idx);
        for idx in 0..grid.count_partitions() {
            if idx >= grid.count_partitions() {
                continue;
            }
            refine_partners(grid, blobs, idx, block_type, get_desperate);
        }
    }
}

/// `ColPartitionGrid::Deskew` (colpartitiongrid.cpp:751): rebuild the grid
/// with the rotated page bounds and put every partition back after
/// recomputing its limits.
pub fn deskew(grid: &mut ColPartitionGrid, blobs: &[PartBlob], rotation: (f32, f32)) {
    let mut grid_box = GridBox {
        left: grid.base.bleft.0,
        bottom: grid.base.bleft.1,
        right: grid.base.tright.0,
        top: grid.base.tright.1,
    };
    grid_box.rotate_large(rotation);
    // Reinitializing the grid with rotated coords clears the cell lists.
    let gridsize = grid.base.gridsize;
    grid.base = GridBase::new(
        gridsize,
        (grid_box.left, grid_box.bottom),
        (grid_box.right, grid_box.top),
    );
    grid.cells = vec![Vec::new(); (grid.base.gridwidth * grid.base.gridheight).max(0) as usize];
    for p in grid.partitions.iter_mut() {
        p.compute_limits(blobs);
    }
    for idx in 0..grid.partitions.len() {
        grid.insert_registered(idx, true, true);
    }
}

/// `SetTabStops` (colpartitiongrid.cpp:775): give every partition the tab
/// vectors bounding it — a crossing vector preferred, a non-crossing one as
/// the fallback — and let it judge its own width through `width_is_good`.
pub fn set_tab_stops(
    grid: &mut ColPartitionGrid,
    tabfind: &mut crate::textord::tabfind::TabFind,
    width_is_good: &dyn Fn(i32) -> bool,
) {
    let count = grid.count_partitions();
    for idx in 0..count {
        if idx >= grid.count_partitions() {
            continue;
        }
        let part_box = grid.partition(idx).bbox;
        // Prefer a vector crossing the box, and accept it only when it is
        // a left tab; otherwise look for a non-crossing one.
        let mut left_line = tabfind.left_tab_for_box(&part_box, true, false);
        if let Some(l) = left_line {
            if !tabfind.vectors[l].is_left_tab() {
                left_line = tabfind.left_tab_for_box(&part_box, false, false);
            }
        }
        if let Some(l) = left_line {
            if tabfind.vectors[l].is_left_tab() {
                let key = tabfind.vectors[l].sort_key;
                grid.partition_mut(idx).set_left_tab(Some(key));
            }
        }
        let mut right_line = tabfind.right_tab_for_box(&part_box, true, false);
        if let Some(r) = right_line {
            if !tabfind.vectors[r].is_right_tab() {
                right_line = tabfind.right_tab_for_box(&part_box, false, false);
            }
        }
        if let Some(r) = right_line {
            if tabfind.vectors[r].is_right_tab() {
                let key = tabfind.vectors[r].sort_key;
                grid.partition_mut(idx).set_right_tab(Some(key));
            }
        }
        let width = grid.partition(idx).bbox.width();
        let good = width_is_good(width);
        grid.partition_mut(idx).set_column_goodness(good);
    }
}

/// `kTinyEnoughTextlineOverlapFraction` (colpartitiongrid.cpp:49) times the
/// grid size, rounded: the overlap a merge may be allowed to create.
pub fn tiny_enough_overlap(grid: &ColPartitionGrid) -> i32 {
    (0.25 * f64::from(grid.base.gridsize) + 0.5) as i32
}

/// `FindOverlappingPartitions` (colpartitiongrid.cpp:356): the partitions
/// overlapping `boxed`, other than `not_this`, in box-left order.
pub fn find_overlapping_partitions(
    grid: &ColPartitionGrid,
    boxed: &GridBox,
    not_this: usize,
) -> Vec<usize> {
    let mut parts: Vec<usize> = grid
        .partitions_in_rect(boxed)
        .into_iter()
        .filter(|&i| i != not_this && grid.partition(i).bbox.overlaps(boxed))
        .collect();
    parts.sort_by(|&a, &b| {
        grid.partition(a)
            .bbox
            .left
            .cmp(&grid.partition(b).bbox.left)
    });
    parts
}

/// `BestMergeCandidate` (colpartitiongrid.cpp:410): the candidate that
/// causes the least increase in pairwise overlap, with that increase.
///
/// When the best increase is positive, the worst increase among the
/// non-candidate neighbours is preferred if it is smaller and every
/// candidate is compatible with the others (see
/// `test_compatible_candidates`).
pub fn best_merge_candidate(
    grid: &ColPartitionGrid,
    part_idx: usize,
    candidates: &[usize],
    blobs: &[PartBlob],
    confirm_cb: &dyn Fn(&ColPartition, &ColPartition, &[PartBlob]) -> bool,
) -> Option<(usize, i32)> {
    if candidates.is_empty() {
        return None;
    }
    let ok_overlap = tiny_enough_overlap(grid);
    let part = grid.partition(part_idx);
    let part_box = part.bbox;
    // The total combined box of all the candidates and the original.
    let mut full_box = part_box;
    for &c in candidates {
        full_box = full_box.union(&grid.partition(c).bbox);
    }
    let neighbours = find_overlapping_partitions(grid, &full_box, part_idx);
    // The neighbours that are not candidates.
    let non_candidates: Vec<usize> = neighbours
        .iter()
        .copied()
        .filter(|n| !candidates.contains(n))
        .collect();
    let mut best: Option<usize> = None;
    let mut best_increase = i32::MAX;
    let mut best_area = 0;
    let mut worst_nc_increase = 0;
    for &c in candidates {
        let candidate = grid.partition(c);
        if !confirm_cb(part, candidate, blobs) {
            continue;
        }
        let increase = increase_in_overlap(grid, part_idx, c, ok_overlap, &neighbours);
        let cand_box = candidate.bbox;
        if best.is_none() || increase < best_increase {
            best = Some(c);
            best_increase = increase;
            best_area = cand_box.union(&part_box).area() - cand_box.area();
        } else if increase == best_increase {
            // The same increase: prefer the smaller added area.
            let area = cand_box.union(&part_box).area() - cand_box.area();
            if area < best_area {
                best_area = area;
                best = Some(c);
            }
        }
        let nc_increase = increase_in_overlap(grid, part_idx, c, ok_overlap, &non_candidates);
        if nc_increase > worst_nc_increase {
            worst_nc_increase = nc_increase;
        }
    }
    if best_increase > 0 {
        let candidate_parts: Vec<ColPartition> = candidates
            .iter()
            .map(|&c| grid.partition(c).clone())
            .collect();
        if worst_nc_increase < best_increase
            && test_compatible_candidates(part, &candidate_parts, blobs)
        {
            best_increase = worst_nc_increase;
        }
    }
    best.map(|b| (b, best_increase))
}

/// colpartitiongrid.cpp:34/65 — the padding scale and the decision margin the
/// region smoothing uses.
const K_MAX_PAD_FACTOR: i32 = 6;
const K_SMOOTH_DECISION_MARGIN: i32 = 4;
/// colpartitiongrid.cpp:37 — the multiple of the part's smaller dimension
/// that bounds the neighbour search.
const K_MAX_NEIGHBOUR_DIST_FACTOR: i32 = 4;

/// `NeighbourPartitionType` (colpartitiongrid.cpp:1548) — the partition
/// neighbour classes the smoothing counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeighbourPartitionType {
    /// Definite horizontal text.
    HText,
    /// Definite vertical text.
    VText,
    /// Weakly horizontal text: counts as htext for htext, image otherwise.
    WeakHText,
    /// Weakly vertical text: counts as vtext for vtext, image otherwise.
    WeakVText,
    /// Definite non-text.
    Image,
}

/// `NPT_COUNT`.
pub const NPT_COUNT: usize = 5;

/// `ComputeSearchBoxAndScaling` (colpartitiongrid.cpp:1512): pad the part's box
/// on every side except the search direction by the larger of its smaller
/// dimension and `min_padding`, scaled by `kMaxPadFactor`, and bias the
/// distance metric along the search direction.
fn compute_search_box_and_scaling(
    direction: BlobNeighbourDir,
    part_box: &GridBox,
    min_padding: i32,
) -> (GridBox, (i32, i32)) {
    let mut search_box = *part_box;
    let mut padding = part_box.height().min(part_box.width());
    padding = padding.max(min_padding);
    padding *= K_MAX_PAD_FACTOR;
    search_box.pad(padding, padding);
    // Truncate the box in the search direction and bias the metric towards it.
    match direction {
        BlobNeighbourDir::Left => {
            search_box.left = part_box.left;
            (search_box, (2, 1))
        }
        BlobNeighbourDir::Below => {
            search_box.bottom = part_box.bottom;
            (search_box, (1, 2))
        }
        BlobNeighbourDir::Right => {
            search_box.right = part_box.right;
            (search_box, (2, 1))
        }
        BlobNeighbourDir::Above => {
            search_box.top = part_box.top;
            (search_box, (1, 2))
        }
    }
}

/// `AccumulatePartDistances` (colpartitiongrid.cpp:1649): the distances of the
/// compatible neighbours in `search_box`, one sorted vector per neighbour
/// class. `blank_in_between` is the C++'s `ImageFind::BlankImageInBetween`.
fn accumulate_part_distances(
    grid: &ColPartitionGrid,
    base_idx: usize,
    dist_scaling: (i32, i32),
    search_box: &GridBox,
    blobs: &[PartBlob],
    blank_in_between: &dyn Fn(&GridBox, &GridBox) -> bool,
) -> [Vec<i32>; NPT_COUNT] {
    let base_part = grid.partition(base_idx);
    let part_box = base_part.bbox;
    let mut dists: [Vec<i32>; NPT_COUNT] = Default::default();
    for n in grid.partitions_in_rect(search_box) {
        if n == base_idx {
            continue;
        }
        let neighbour = grid.partition(n);
        if !neighbour.bbox.overlaps(search_box) {
            continue;
        }
        // Compatible neighbours, not across a tab vector.
        if neighbour.is_unmergeable_type() || !base_part.confirm_no_tab_violation(neighbour, blobs)
        {
            continue;
        }
        let nbox = neighbour.bbox;
        let n_type = neighbour.blob_type();
        if (n_type == BlobRegionType::Text || n_type == BlobRegionType::VertText)
            && !blank_in_between(&part_box, &nbox)
        {
            continue; // Text not visible the other side of an image.
        }
        if n_type.is_line() {
            continue; // Don't use lines as neighbours.
        }
        let x_gap = part_box.x_gap(&nbox).max(0);
        let y_gap = part_box.y_gap(&nbox).max(0);
        let n_dist = x_gap * dist_scaling.0 + y_gap * dist_scaling.1;
        // Truncate the box count so text doesn't get too much advantage.
        let n_boxes = (neighbour.boxes.len() as i32).min(K_SMOOTH_DECISION_MARGIN);
        let n_flow = neighbour.flow;
        let class = if n_flow == BlobTextFlowType::StrongChain {
            if n_type == BlobRegionType::Text {
                NeighbourPartitionType::HText
            } else {
                NeighbourPartitionType::VText
            }
        } else if (n_type == BlobRegionType::Text || n_type == BlobRegionType::VertText)
            && (n_flow == BlobTextFlowType::Chain || n_flow == BlobTextFlowType::Neighbours)
        {
            // Medium text counts as weak, and all else counts as image.
            if n_type == BlobRegionType::Text {
                NeighbourPartitionType::WeakHText
            } else {
                NeighbourPartitionType::WeakVText
            }
        } else {
            NeighbourPartitionType::Image
        };
        for _ in 0..n_boxes {
            dists[class as usize].push(n_dist);
        }
    }
    for d in dists.iter_mut() {
        d.sort_unstable();
    }
    dists
}

/// `ColPartitionGridSearch` — the C++ `GridSearch` over partitions, ported
/// for the side search the margin pass needs (plus unique mode).
pub struct ColPartitionGridSearch<'a> {
    grid: &'a ColPartitionGrid,
    x_origin: i32,
    y_origin: i32,
    /// `max_radius_`: the last grid x of a rect search.
    max_radius: i32,
    radius: i32,
    rad_index: i32,
    rect: GridBox,
    x: i32,
    y: i32,
    unique_mode: bool,
    cell: Vec<usize>,
    pos: usize,
    cycled: bool,
    previous_return: Option<usize>,
    returns: Vec<usize>,
}

impl<'a> ColPartitionGridSearch<'a> {
    pub fn new(grid: &'a ColPartitionGrid) -> Self {
        ColPartitionGridSearch {
            grid,
            x_origin: 0,
            y_origin: 0,
            max_radius: 0,
            radius: 0,
            rad_index: 0,
            rect: GridBox::empty(),
            x: 0,
            y: 0,
            unique_mode: false,
            cell: Vec::new(),
            pos: 0,
            cycled: true,
            previous_return: None,
            returns: Vec::new(),
        }
    }

    pub fn set_unique_mode(&mut self, mode: bool) {
        self.unique_mode = mode;
    }

    /// `GridSearch::GridY` — the current grid row.
    pub fn grid_y(&self) -> i32 {
        self.y
    }

    fn set_iterator(&mut self) {
        self.cell = self.grid.cell(&self.x, &self.y).to_vec();
        self.pos = 0;
        self.cycled = self.cell.is_empty();
    }

    fn common_start(&mut self, x: i32, y: i32) {
        let (gx, gy) = self.grid.base.grid_coords(x, y);
        self.x_origin = gx;
        self.y_origin = gy;
        self.x = gx;
        self.y = gy;
        self.set_iterator();
        self.previous_return = None;
        self.returns.clear();
    }

    fn common_next(&mut self) -> Option<usize> {
        if self.cell.is_empty() {
            self.previous_return = None;
            return None;
        }
        let v = self.cell[self.pos];
        self.pos += 1;
        if self.pos >= self.cell.len() {
            self.pos = 0;
            self.cycled = true;
        }
        self.previous_return = Some(v);
        Some(v)
    }

    /// `StartSideSearch` (bbgrid.h:772).
    pub fn start_side_search(&mut self, x: i32, ymin: i32, ymax: i32) {
        let gs = self.grid.base.gridsize;
        self.radius = ((ymax - ymin) * 2 + gs - 1) / gs;
        self.rad_index = 0;
        self.common_start(x, ymax);
    }

    /// `StartRectSearch` (bbgrid.h:867).
    pub fn start_rect_search(&mut self, rect: &GridBox) {
        self.rect = *rect;
        self.common_start(rect.left, rect.top);
        let (mx, my) = self.grid.base.grid_coords(rect.right, rect.bottom);
        self.max_radius = mx;
        self.y_origin = my;
    }

    /// `NextRectSearch` (bbgrid.h:879): only the partitions that actually
    /// overlap the rect are returned.
    pub fn next_rect_search(&mut self) -> Option<usize> {
        loop {
            while self.cycled {
                self.x += 1;
                if self.x > self.max_radius {
                    self.y -= 1;
                    self.x = self.x_origin;
                    if self.y < self.y_origin {
                        self.previous_return = None;
                        return None;
                    }
                }
                self.set_iterator();
            }
            let idx = self.common_next()?;
            if !self.rect.overlaps(&self.grid.partition(idx).bbox) {
                continue;
            }
            if !self.unique_mode {
                return Some(idx);
            }
            if !self.returns.contains(&idx) {
                self.returns.push(idx);
                return Some(idx);
            }
        }
    }

    /// `NextSideSearch` (bbgrid.h:797).
    pub fn next_side_search(&mut self, right_to_left: bool) -> Option<usize> {
        loop {
            while self.cycled {
                self.rad_index += 1;
                if self.rad_index > self.radius {
                    if right_to_left {
                        self.x -= 1;
                    } else {
                        self.x += 1;
                    }
                    self.rad_index = 0;
                    if self.x < 0 || self.x >= self.grid.base.gridwidth {
                        self.previous_return = None;
                        return None;
                    }
                }
                self.y = self.y_origin - self.rad_index;
                if self.y >= 0 && self.y < self.grid.base.gridheight {
                    self.set_iterator();
                }
            }
            let idx = self.common_next()?;
            if !self.unique_mode {
                return Some(idx);
            }
            if !self.returns.contains(&idx) {
                self.returns.push(idx);
                return Some(idx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::colpartition::{BlobRegionType, PolyBlockType};
    use crate::textord::tabvector::TabAlignment;

    fn part(x: i32, y: i32, w: i32, h: i32, block_type: PolyBlockType) -> ColPartition {
        let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
        p.bbox = GridBox {
            left: x,
            bottom: y,
            right: x + w,
            top: y + h,
        };
        p.set_type(block_type);
        p
    }

    #[test]
    fn partitions_are_indexed_by_cell_and_found_by_rect() {
        let mut g = ColPartitionGrid::new(100, (0, 0), (1000, 500));
        let a = g.insert_partition(part(10, 10, 50, 50, PolyBlockType::FlowingText));
        let b = g.insert_partition(part(300, 10, 50, 50, PolyBlockType::FlowingText));
        assert_eq!(g.len(), 2);

        // A's box covers cell (0,0); the query finds exactly it.
        let hits = g.partitions_in_rect(&g.partition(a).bbox);
        assert_eq!(hits, vec![a]);
        let hits = g.partitions_in_rect(&g.partition(b).bbox);
        assert_eq!(hits, vec![b]);
        // A rect spanning both cells (with spreading) sees both.
        let wide = GridBox {
            left: 0,
            bottom: 0,
            right: 400,
            top: 100,
        };
        assert_eq!(g.partitions_in_rect(&wide), vec![a, b]);
    }

    #[test]
    fn image_and_line_partitions_are_tracked_separately() {
        let mut g = ColPartitionGrid::new(100, (0, 0), (1000, 500));
        let text = g.insert_partition(part(10, 10, 50, 50, PolyBlockType::FlowingText));
        let image = g.insert_partition(part(100, 0, 50, 50, PolyBlockType::FlowingImage));
        let line = g.insert_partition(part(200, 0, 50, 50, PolyBlockType::HorzLine));
        assert_eq!(g.len(), 3);
        assert_eq!(g.ime_parts, vec![image, line]);
        assert!(!g.ime_parts.contains(&text));
    }

    #[test]
    fn remove_and_clear_keep_the_arena_consistent() {
        let mut g = ColPartitionGrid::new(100, (0, 0), (1000, 500));
        let a = g.insert_partition(part(10, 10, 50, 50, PolyBlockType::FlowingText));
        let b = g.insert_partition(part(10, 100, 50, 50, PolyBlockType::FlowingImage));
        g.remove_partition(b);
        assert_eq!(g.ime_parts, Vec::<usize>::new());
        assert_eq!(g.partitions_in_rect(&g.partition(a).bbox), vec![a]);
        g.clear_cells();
        assert_eq!(g.len(), 2, "Clear keeps the partitions");
        assert!(g.partitions_in_rect(&g.partition(a).bbox).is_empty());
        g.delete_parts();
        assert_eq!(g.len(), 0);
    }

    #[test]
    fn reflection_mirrors_the_boxes() {
        let mut g = ColPartitionGrid::new(100, (-1000, 0), (1000, 500));
        let a = g.insert_partition(part(10, 10, 50, 50, PolyBlockType::FlowingText));
        g.reflect_in_y_axis();
        let b = g.partition(a).bbox;
        assert_eq!(
            b,
            GridBox {
                left: -60,
                bottom: 10,
                right: -10,
                top: 60
            }
        );
    }

    #[test]
    fn cell_lists_are_sorted_by_box_left() {
        let mut g = ColPartitionGrid::new(100, (0, 0), (1000, 500));
        // Insert right-to-left within the same cell.
        let right = g.insert_partition(part(60, 10, 20, 20, PolyBlockType::FlowingText));
        let left = g.insert_partition(part(10, 10, 20, 20, PolyBlockType::FlowingText));
        assert_eq!(g.cell(&0, &0), &[left, right]);
        let _ = TabAlignment::Separator;
    }

    #[test]
    fn make_col_part_sets_groups_partitions_by_row() {
        let mut g = ColPartitionGrid::new(100, (0, 0), (1000, 500));
        // Text partitions in rows 0 and 1.
        let a = g.insert_partition(part(10, 10, 50, 50, PolyBlockType::FlowingText));
        let b = g.insert_partition(part(10, 150, 50, 50, PolyBlockType::FlowingText));
        // A noise blob type is skipped outright.
        let mut noise = ColPartition::new(BlobRegionType::Noise, (0, 1));
        noise.bbox = GridBox {
            left: 400,
            bottom: 10,
            right: 450,
            top: 60,
        };
        let _noise = g.insert_partition(noise);
        // An unknown with exactly one box is skipped too (the C++ tests
        // boxes()->singleton(), so a 0- or multi-box unknown would be kept).
        let mut unknown = ColPartition::new(BlobRegionType::Unknown, (0, 1));
        unknown.bbox = GridBox {
            left: 500,
            bottom: 10,
            right: 550,
            top: 60,
        };
        unknown.boxes = vec![7];
        let _unk = g.insert_partition(unknown);

        let sets = g.make_col_part_sets().expect("some usable partitions");
        assert_eq!(sets.len(), 5, "one slot per grid row");
        // Row 0 holds A, row 1 holds B; other rows are empty.
        let row0 = sets[0].as_ref().expect("row 0 has a set");
        assert_eq!(row0.column_count(), 1);
        assert_eq!(row0.parts()[0].bbox.left, 10);
        let row1 = sets[1].as_ref().expect("row 1 has a set");
        assert_eq!(row1.parts()[0].bbox.bottom, 150);
        assert!(sets[2].is_none() && sets[3].is_none() && sets[4].is_none());
        let _ = (a, b);

        // A grid with nothing usable gives None.
        let empty = ColPartitionGrid::new(100, (0, 0), (1000, 500));
        assert!(empty.make_col_part_sets().is_none());
    }

    #[test]
    fn grid_find_margins_starts_at_the_page_and_shrinks_to_neighbours() {
        // A lone partition: the margins stay at the page edges less the
        // column-width factor (20), so -20 and tright + 20.
        let mut g = ColPartitionGrid::new(100, (0, 0), (1000, 500));
        let a = g.insert_partition(part(100, 0, 100, 40, PolyBlockType::FlowingText));
        g.grid_find_margins(None);
        assert_eq!(g.partition(a).left_margin, -20);
        assert_eq!(g.partition(a).right_margin, 1020);

        // Two partitions side by side: each margin stops at the neighbour.
        let mut g = ColPartitionGrid::new(100, (0, 0), (1000, 500));
        let a = g.insert_partition(part(100, 0, 100, 40, PolyBlockType::FlowingText));
        let b = g.insert_partition(part(300, 0, 100, 40, PolyBlockType::FlowingText));
        g.grid_find_margins(None);
        assert_eq!(g.partition(a).right_margin, 300, "stops at the neighbour");
        assert_eq!(g.partition(b).left_margin, 200, "and from the other side");
    }

    #[test]
    fn smoothing_gives_the_partition_its_neighbourhood_type() {
        use crate::textord::colpartition::{BlobRegionType, BlobTextFlowType};
        // The partition under test has no flow yet. Its neighbour is a
        // strong-chain text partition with enough boxes to reach the
        // kSmoothDecisionMargin of four. The C++ truncates the search box's
        // *right* edge for the BND_RIGHT search, so that search covers the
        // area to the left of the part, which is where the neighbour sits.
        let mut g = ColPartitionGrid::new(10, (0, 0), (500, 200));
        let mut target = ColPartition::new(BlobRegionType::Unknown, (0, 1));
        target.bbox = GridBox {
            left: 100,
            bottom: 0,
            right: 140,
            top: 20,
        };
        target.boxes = vec![0];
        target.flow = BlobTextFlowType::None;
        let target_idx = g.insert_partition(target);
        let mut neighbour = ColPartition::new(BlobRegionType::Text, (0, 1));
        neighbour.bbox = GridBox {
            left: 40,
            bottom: 0,
            right: 95,
            top: 20,
        };
        neighbour.boxes = vec![1, 2, 3, 4];
        neighbour.flow = BlobTextFlowType::StrongChain;
        g.insert_partition(neighbour);

        // The rule edges are the page bounds, as SetBlobRuleEdges leaves them
        // when there are no tab vectors to bound them.
        let mut blobs: Vec<PartBlob> = (0..5)
            .map(|_| PartBlob {
                bbox: GridBox {
                    left: 0,
                    bottom: 0,
                    right: 10,
                    top: 10,
                },
                left_rule: -1000,
                right_rule: 1000,
                ..Default::default()
            })
            .collect();
        blobs[0].bbox = GridBox {
            left: 100,
            bottom: 0,
            right: 140,
            top: 20,
        };
        blobs[1].bbox = GridBox {
            left: 40,
            bottom: 0,
            right: 95,
            top: 20,
        };
        // No image anywhere, and text is never hidden.
        let no_image = |_b: &GridBox| 0;
        let blank = |_a: &GridBox, _b: &GridBox| true;
        assert!(
            g.grid_smooth_neighbours(BlobTextFlowType::None, &mut blobs, &no_image, &blank),
            "the neighbourhood decided"
        );
        assert_eq!(g.partition(target_idx).blob_type(), BlobRegionType::Text);
        assert_eq!(g.partition(target_idx).flow, BlobTextFlowType::StrongChain);
    }
}
