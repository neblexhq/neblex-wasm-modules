//! Port of textord/tabfind.{h,cpp} — the tab-stop / column-separator finder.
//!
//! Ported so far: the module constants, the size predicates, the tab-table
//! search (`SetupTabSearch` + the left/right lookups with their persistent
//! cursor over the sort-key-ordered vector list) and the rule-edge
//! assignment. The tab *discovery* (initial vectors from aligned blob
//! edges, gutter evaluation, merging) follows.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::statistics::Stats;
use crate::textord::alignedblob::{AlignedBlob, AlignedBlobParams};
use crate::textord::blobgrid::{BlobGrid, GridBox, GridSearch};
use crate::textord::colpartition::{
    BlobRegionType, BlobTextFlowType, K_COLUMN_WIDTH_FACTOR, PartBlob, TabType,
};
use crate::textord::tabvector::{TabAlignment, TabVector};

/// tabfind.cpp:41 — minimum lines for a column width to be interesting.
pub const K_MIN_LINES_IN_COLUMN: i32 = 10;
/// tabfind.cpp:43 — minimum column width to be interesting.
pub const K_MIN_COLUMN_WIDTH: i32 = 200;
/// tabfind.cpp:45 — minimum fraction of the total lines for a column.
pub const K_MIN_FRACTIONAL_LINES_IN_COLUMN: f64 = 0.125;
/// tabfind.cpp:47 — fraction of height used as alignment tolerance for
/// aligned tabs.
pub const K_ALIGNED_FRACTION: f64 = 0.03125;
/// tabfind.cpp:49 — maximum gutter width (in absolute inches) we care about.
pub const K_MAX_GUTTER_WIDTH_ABSOLUTE: f64 = 2.00;
/// tabfind.cpp:35 — search radius of TestBoxForTabs in blob heights.
const K_TAB_RADIUS_FACTOR: i32 = 5;
/// tabfind.cpp:51 — multiple of the grid size for the ragged gutter.
const K_RAGGED_GUTTER_MULTIPLE: i32 = 5;

/// `host.h:51 NearlyEqual`.
fn nearly_equal(x: i32, y: i32, tolerance: i32) -> bool {
    let diff = x - y;
    diff <= tolerance && -diff <= tolerance
}

/// `TBOX::y_overlap`: the y ranges overlap (half-open).
fn y_overlap(a: &GridBox, b: &GridBox) -> bool {
    a.top > b.bottom && b.top > a.bottom
}

/// `ICOORD::set_with_shrink` (points.cpp:52): fit a vector into a 16-bit
/// coordinate pair by scaling down when needed.
fn set_with_shrink(x: i32, y: i32) -> (i32, i32) {
    let mut factor = 1i32;
    let max_extent = x.abs().max(y.abs());
    if max_extent > i16::MAX as i32 {
        factor = max_extent / i16::MAX as i32 + 1;
    }
    (x / factor, y / factor)
}

/// `StdSortByBoxLeft`: left, right, bottom, top ascending.
fn cmp_box_left(a: &GridBox, b: &GridBox) -> std::cmp::Ordering {
    a.left
        .cmp(&b.left)
        .then(a.right.cmp(&b.right))
        .then(a.bottom.cmp(&b.bottom))
        .then(a.top.cmp(&b.top))
}

/// `StdSortRightToLeft`: right and left descending, then bottom/top ascending.
fn cmp_right_to_left(a: &GridBox, b: &GridBox) -> std::cmp::Ordering {
    b.right
        .cmp(&a.right)
        .then(b.left.cmp(&a.left))
        .then(a.bottom.cmp(&b.bottom))
        .then(a.top.cmp(&b.top))
}

/// `TabFind::DifferentSizes`: more than a factor of 2 apart.
pub fn different_sizes(size1: i32, size2: i32) -> bool {
    size1 > size2 * 2 || size2 > size1 * 2
}

/// `TabFind::VeryDifferentSizes`: more than a factor of 5 apart.
pub fn very_different_sizes(size1: i32, size2: i32) -> bool {
    size1 > size2 * 5 || size2 > size1 * 5
}

/// `TabFind` — page bounds, the global vertical direction, and the tab
/// vectors kept sorted by sort key, plus the cursor the C++ caches in
/// `v_it_` between lookups.
#[derive(Clone, Debug, Default)]
pub struct TabFind {
    pub bleft: (i32, i32),
    pub tright: (i32, i32),
    /// `vertical_skew_`.
    pub vertical_skew: (i32, i32),
    /// `vectors_`, sorted by `TabVector::sort_key` ascending.
    pub vectors: Vec<TabVector>,
    /// The persistent iterator position (`v_it_`).
    pub v_it: usize,
    /// Grid cell size and page resolution, needed by the tab tests.
    pub gridsize: i32,
    pub resolution: i32,
    /// `left_tab_boxes_`/`right_tab_boxes_` — the sorted tab candidates.
    pub left_tab_boxes: Vec<usize>,
    pub right_tab_boxes: Vec<usize>,
    /// `dead_vectors_` — separators and unpartnered tab vectors. The C++ moves
    /// them into their own list; the port marks their indices, since the live
    /// list's indices are what the partners and boxes refer to.
    pub dead_vectors: Vec<usize>,
    /// The constraint lists the vectors' ends belong to (`TabConstraint_LIST`s
    /// in the C++), shared between vectors by index.
    pub constraint_store: crate::textord::tabvector::ConstraintStore,
    /// `column_widths_` — the common column widths: (largest real partition
    /// width, the width itself) in column-width units.
    pub column_widths: Vec<(i32, i32)>,
    /// `deskew_`/`reskew_` as `TabFind::Deskew` (tabfind.cpp:1287) computed
    /// them. The C++ writes these through out-parameters even when the skew is
    /// too large to apply (it returns false after `ComputeDeskewVectors`), and
    /// `ColumnFinder::RotateAndReskewBlocks` later copies `reskew_` onto every
    /// block's `skew()`. Keeping the pair here lets the layout-only entry read
    /// the same rotation without changing `find_tab_vectors_for_block`'s
    /// success/failure contract.
    pub last_deskew_vectors: Option<((f32, f32), (f32, f32))>,
}

impl TabFind {
    pub fn new(bleft: (i32, i32), tright: (i32, i32), vertical_skew: (i32, i32)) -> Self {
        TabFind {
            bleft,
            tright,
            vertical_skew,
            vectors: Vec::new(),
            v_it: 0,
            // Overridden by `set_grid_scale`; defaults keep the pure-geometry
            // tests meaningful.
            gridsize: 1,
            resolution: 300,
            left_tab_boxes: Vec::new(),
            right_tab_boxes: Vec::new(),
            dead_vectors: Vec::new(),
            constraint_store: Vec::new(),
            column_widths: Vec::new(),
            last_deskew_vectors: None,
        }
    }

    /// The grid scale and resolution `TestBoxForTabs` needs.
    pub fn set_grid_scale(&mut self, gridsize: i32, resolution: i32) {
        self.gridsize = gridsize;
        self.resolution = resolution;
    }

    /// `SetVerticalSkewAndParallelize` (tabfind.cpp:922): adopt the fitted
    /// vertical direction, refit every vector parallel to it, then re-sort
    /// (`SortVectors`).
    pub fn set_vertical_skew_and_parallelize(
        &mut self,
        vertical_x: i32,
        vertical_y: i32,
        boxes: &[GridBox],
    ) {
        self.vertical_skew = set_with_shrink(vertical_x, vertical_y);
        for v in self.vectors.iter_mut() {
            v.fit(self.vertical_skew, true, boxes);
        }
        self.sort_vectors();
    }

    /// `SortVectors` (tabfind.cpp:938): order the vectors by sort key and
    /// reset the lookup cursor.
    pub fn sort_vectors(&mut self) {
        self.vectors.sort_by(TabVector::sort_vectors_by_key);
        self.v_it = 0;
    }

    /// `TabFind::AddPartnerVector` (tabfind.cpp:1212): pair the two vectors that
    /// bound a column. A separator among them is replaced by a nearby ragged
    /// edge when one improves the bound, or by a fake ragged vector otherwise.
    /// Returns the (possibly replaced) left and right vector indices.
    pub fn add_partner_vector(
        &mut self,
        blobs: &[PartBlob],
        left_blob: usize,
        right_blob: usize,
        left_in: usize,
        right_in: usize,
    ) -> (usize, usize) {
        let mut left = left_in;
        let mut right = right_in;
        let left_box = blobs[left_blob].bbox;
        let right_box = blobs[right_blob].bbox;
        if self.vectors[left].is_separator() {
            // Try to find a nearby left edge to extend.
            let v = self.left_tab_for_box(&left_box, true, true);
            let replace = matches!(v, Some(v) if v != left
                && self.vectors[v].is_left_tab()
                && self.vectors[v].x_at_y(left_box.top) > self.vectors[left].x_at_y(left_box.top));
            if replace {
                let v = v.expect("checked above");
                left = v;
                let boxes: Vec<GridBox> = blobs.iter().map(|b| b.bbox).collect();
                self.vectors[left].extend_to_box(&boxes, left_blob);
            } else {
                // Fake a vector.
                let fake = crate::textord::tabvector::fake_from(
                    &self.vectors[left],
                    TabAlignment::LeftRagged,
                    self.vertical_skew,
                    left_box,
                    left_blob,
                );
                self.vectors.push(fake);
                self.sort_vectors();
                left = self.vectors.len() - 1;
                self.v_it = 0;
            }
        }
        if self.vectors[right].is_separator() {
            // Try to find a nearby right edge to extend.
            let v = self.right_tab_for_box(&right_box, true, true);
            let replace = matches!(v, Some(v) if v != right
                && self.vectors[v].is_right_tab()
                && self.vectors[v].x_at_y(right_box.top) < self.vectors[right].x_at_y(right_box.top));
            if replace {
                let v = v.expect("checked above");
                right = v;
                let boxes: Vec<GridBox> = blobs.iter().map(|b| b.bbox).collect();
                self.vectors[right].extend_to_box(&boxes, right_blob);
            } else {
                // Fake a vector.
                let fake = crate::textord::tabvector::fake_from(
                    &self.vectors[right],
                    TabAlignment::RightRagged,
                    self.vertical_skew,
                    right_box,
                    right_blob,
                );
                self.vectors.push(fake);
                self.sort_vectors();
                right = self.vectors.len() - 1;
                self.v_it = 0;
            }
        }
        self.vectors[left].partner = Some(right);
        self.vectors[right].partner = Some(left);
        (left, right)
    }

    /// `TabFind::ApplyPartitionsToColumnWidths` (tabfind.cpp:991): for every
    /// partition, pair up the tab vectors bounding it. With `col_widths` given
    /// (pass 1) the widths are accumulated; without it (pass 2) the largest
    /// real partition width is recorded for each known column width.
    pub fn apply_partitions_to_column_widths(
        &mut self,
        blobs: &[PartBlob],
        part_grid: &crate::textord::colpartitiongrid::ColPartitionGrid,
        mut col_widths: Option<&mut Stats>,
    ) {
        for part_idx in 0..part_grid.count_partitions() {
            let part = part_grid.partition(part_idx);
            if part.boxes.is_empty() {
                continue;
            }
            let left_blob = part.boxes[0];
            let right_blob = *part.boxes.last().expect("non-empty");
            let left_box = blobs[left_blob].bbox;
            let right_box = blobs[right_blob].bbox;
            let Some(left_vector) = self.left_tab_for_box(&left_box, true, false) else {
                continue;
            };
            if self.vectors[left_vector].is_right_tab() {
                continue;
            }
            let Some(right_vector) = self.right_tab_for_box(&right_box, true, false) else {
                continue;
            };
            if self.vectors[right_vector].is_left_tab() {
                continue;
            }
            let line_left = self.vectors[left_vector].x_at_y(left_box.bottom);
            let line_right = self.vectors[right_vector].x_at_y(right_box.bottom);
            let width = line_right - line_left;
            match col_widths.as_deref_mut() {
                Some(widths) => {
                    self.add_partner_vector(
                        blobs,
                        left_blob,
                        right_blob,
                        left_vector,
                        right_vector,
                    );
                    if width >= K_MIN_COLUMN_WIDTH {
                        widths.add(width / K_COLUMN_WIDTH_FACTOR, 1);
                    }
                }
                None => {
                    let width = width / K_COLUMN_WIDTH_FACTOR;
                    for w in self.column_widths.iter_mut() {
                        if nearly_equal(width, w.1, 1) {
                            let true_width = part.bbox.width() / K_COLUMN_WIDTH_FACTOR;
                            if true_width <= w.1 && true_width > w.0 {
                                w.0 = true_width;
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    /// `TabFind::MakeColumnWidths` (tabfind.cpp:1048): take the common column
    /// widths out of the histogram by repeatedly finding the mode, erasing the
    /// whole peak around it, and keeping it when enough lines back it.
    pub fn make_column_widths(&mut self, col_widths_size: i32, col_widths: &mut Stats) {
        let total_col_count = col_widths.get_total();
        while col_widths.get_total() > 0 {
            let width = col_widths.mode();
            let mut col_count = col_widths.pile_count(width);
            col_widths.add(width, -col_count);
            // Take the entire peak.
            let mut left = width - 1;
            while left > 0 && col_widths.pile_count(left) > 0 {
                let new_count = col_widths.pile_count(left);
                col_count += new_count;
                col_widths.add(left, -new_count);
                left -= 1;
            }
            let mut right = width + 1;
            while right < col_widths_size && col_widths.pile_count(right) > 0 {
                let new_count = col_widths.pile_count(right);
                col_count += new_count;
                col_widths.add(right, -new_count);
                right += 1;
            }
            if col_count > K_MIN_LINES_IN_COLUMN
                && f64::from(col_count)
                    > K_MIN_FRACTIONAL_LINES_IN_COLUMN * f64::from(total_col_count)
            {
                self.column_widths.push((0, width));
            }
        }
    }

    /// `TabFind::ComputeColumnWidths` (tabfind.cpp:966): accumulate the column
    /// widths of the partitions into a histogram, take the common widths out of
    /// it, then record the largest real partition width for each of them.
    pub fn compute_column_widths(
        &mut self,
        blobs: &[PartBlob],
        part_grid: &crate::textord::colpartitiongrid::ColPartitionGrid,
    ) {
        // tabfind.cpp constants.
        let col_widths_size = (self.tright.0 - self.bleft.0) / K_COLUMN_WIDTH_FACTOR;
        let mut col_widths = Stats::new(0, col_widths_size);
        self.apply_partitions_to_column_widths(blobs, part_grid, Some(&mut col_widths));
        self.make_column_widths(col_widths_size, &mut col_widths);
        // Turn the column width into a range.
        self.apply_partitions_to_column_widths(blobs, part_grid, None);
    }

    /// `TabFind::CommonWidth` (tabfind.cpp:393): whether the width, once
    /// divided by `kColumnWidthFactor`, falls in one of the common column width
    /// ranges the port records as (largest real partition width, common width).
    pub fn common_width(&self, width: i32) -> bool {
        let width = width / K_COLUMN_WIDTH_FACTOR;
        self.column_widths
            .iter()
            .any(|&(first, second)| first - 1 <= width && width <= second + 1)
    }

    /// `TabFind::Deskew` (tabfind.cpp:1287): compute the deskew from the page's
    /// vertical direction and apply it — rotate the blobs of every list, the
    /// horizontal vectors and the dead vectors, reset the vertical skew, and
    /// rebuild the grid to the rotated bounds with the two lists re-inserted.
    /// Returns the deskew and reskew rotations, or None when the skew angle is
    /// too large to correct.
    #[allow(clippy::too_many_arguments)]
    pub fn deskew(
        &mut self,
        blobs: &mut [PartBlob],
        grid: &mut BlobGrid,
        image_order: &[usize],
        normal_order: &[usize],
        small_order: &[usize],
        noise_order: &[usize],
        hlines: &mut [TabVector],
    ) -> Option<((f32, f32), (f32, f32))> {
        // tabfind.cpp:60.
        const K_COS_MAX_SKEW_ANGLE: f32 = 0.866025;
        let (deskew, reskew) = self.compute_deskew_vectors();
        self.last_deskew_vectors = Some((deskew, reskew));
        if deskew.0 < K_COS_MAX_SKEW_ANGLE {
            return None; // Skew angle is too large.
        }
        for list in [image_order, normal_order, small_order, noise_order] {
            for &b in list {
                blobs[b].bbox.rotate(deskew);
            }
        }
        // The vertical vectors can simply be refitted, so only the horizontal
        // ones (and the dead ones) are rotated here.
        for h in hlines.iter_mut() {
            h.rotate(deskew);
        }
        let dead = self.dead_vectors.clone();
        for d in dead {
            if d < self.vectors.len() {
                self.vectors[d].rotate(deskew);
            }
        }
        let all_boxes: Vec<GridBox> = blobs.iter().map(|b| b.bbox).collect();
        self.set_vertical_skew_and_parallelize(0, 1, &all_boxes);
        // Rebuild the grid to the new size.
        let mut grid_box = GridBox {
            left: self.bleft.0,
            bottom: self.bleft.1,
            right: self.tright.0,
            top: self.tright.1,
        };
        grid_box.rotate_large(deskew);
        self.bleft = (grid_box.left, grid_box.bottom);
        self.tright = (grid_box.right, grid_box.top);
        grid.reinit(self.bleft, self.tright);
        self.insert_blobs_to_grid(blobs, grid, image_order, false, false);
        self.insert_blobs_to_grid(blobs, grid, normal_order, true, false);
        Some((deskew, reskew))
    }

    /// `TabFind::FindTabVectors` (tabfind.cpp:422), the outer entry point — the
    /// C++ overloads the name with the per-alignment helper below, so the port
    /// calls this one `find_tab_vectors_for_block`. It finds the initial
    /// vectors, takes the common column widths, merges the similar vectors,
    /// cleans up, deskews, pushes the deskew onto the partition grid and
    /// finishes with the tab constraints. Returns the deskew and reskew
    /// rotations, or None when the skew angle is impossible.
    #[allow(clippy::too_many_arguments)]
    pub fn find_tab_vectors_for_block(
        &mut self,
        blobs: &mut [PartBlob],
        boxes: &[GridBox],
        grid: &mut BlobGrid,
        image_order: &[usize],
        normal_order: &[usize],
        small_order: &[usize],
        noise_order: &[usize],
        hlines: &mut [TabVector],
        part_grid: &mut crate::textord::colpartitiongrid::ColPartitionGrid,
        min_gutter_width: i32,
        tabfind_aligned_gap_fraction: f64,
    ) -> Option<((f32, f32), (f32, f32))> {
        self.find_initial_tab_vectors(
            blobs,
            boxes,
            grid,
            Some(image_order),
            min_gutter_width,
            tabfind_aligned_gap_fraction,
        );
        self.compute_column_widths(blobs, part_grid);
        let mut vectors = std::mem::take(&mut self.vectors);
        TabVector::merge_similar_tab_vectors(self.vertical_skew, &mut vectors, grid, boxes);
        self.vectors = vectors;
        self.sort_vectors();
        self.cleanup_tabs(blobs, grid, boxes);
        let rotations = self.deskew(
            blobs,
            grid,
            image_order,
            normal_order,
            small_order,
            noise_order,
            hlines,
        )?;
        crate::textord::colpartitiongrid::deskew(part_grid, blobs, rotations.0);
        self.apply_tab_constraints();
        Some(rotations)
    }

    /// `TabFind::ApplyTabConstraints` (tabfind.cpp:1415): set up the constraints
    /// of every vector and of every partner pair — including each back-to-back
    /// right/left pair that overlaps — then apply them so that partners end at
    /// common y coordinates where possible. Separators are left alone.
    pub fn apply_tab_constraints(&mut self) {
        let (vectors, store) = (&mut self.vectors, &mut self.constraint_store);
        for i in 0..vectors.len() {
            crate::textord::tabvector::setup_constraints(vectors, store, i);
        }
        for i in 0..vectors.len() {
            crate::textord::tabvector::setup_partner_constraints(vectors, store, i);
        }
        // For each back-to-back pair of vectors, try for common top and bottom.
        for i in 0..vectors.len() {
            if !vectors[i].is_right_tab() {
                continue;
            }
            for j in 0..vectors.len() {
                if j == i || !vectors[j].is_left_tab() {
                    continue;
                }
                if vectors[i].v_overlap(&vectors[j]) > 0 {
                    crate::textord::tabvector::setup_partner_constraint_with(vectors, store, i, j);
                }
            }
        }
        // Now actually apply the constraints to get common start/end points.
        for i in 0..vectors.len() {
            if !vectors[i].is_separator() {
                crate::textord::tabvector::apply_constraints(vectors, store, i);
            }
        }
    }

    /// `TabFind::TabFind` (tabfind.cpp:65): the rule lines the line finder found
    /// are adopted as tab vectors — they are frozen, so they never refit — and
    /// the page's vertical direction from them makes every vector parallel.
    pub fn register_rule_lines(
        &mut self,
        v_lines: &[TabVector],
        vertical_x: i32,
        vertical_y: i32,
        boxes: &[GridBox],
    ) {
        self.vectors.extend_from_slice(v_lines);
        self.sort_vectors();
        self.set_vertical_skew_and_parallelize(vertical_x, vertical_y, boxes);
    }

    /// `TabFind::CleanupTabs` (tabfind.cpp:1260): the separators and the
    /// unpartnered vectors are dead weight and are set aside, while the rest
    /// refit and re-evaluate themselves as needed.
    pub fn cleanup_tabs(&mut self, blobs: &[PartBlob], grid: &BlobGrid, all_boxes: &[GridBox]) {
        let vertical = self.vertical_skew;
        let mut live: Vec<TabVector> = std::mem::take(&mut self.vectors);
        for (i, v) in live.iter_mut().enumerate() {
            if crate::textord::tabvector::is_separator_or_partnerless(v) {
                self.dead_vectors.push(i);
                self.v_it = 0;
            } else {
                crate::textord::tabvector::fit_and_evaluate_if_needed(
                    v, vertical, self, blobs, grid, all_boxes,
                );
            }
        }
        self.vectors = live;
    }

    /// `TabFind::ComputeDeskewVectors` (tabfind.cpp:1404): the deskew rotation
    /// that turns the page's vertical direction upright, and its inverse.
    /// Returns (deskew, reskew).
    pub fn compute_deskew_vectors(&self) -> ((f32, f32), (f32, f32)) {
        let (vx, vy) = self.vertical_skew;
        let length = f64::from(vx * vx + vy * vy).sqrt();
        let deskew = (
            (f64::from(vy) / length) as f32,
            (f64::from(vx) / length) as f32,
        );
        (deskew, (deskew.0, -deskew.1))
    }

    /// `TabFind::DontFindTabVectors` (tabfind.cpp:449): set up for single-column
    /// mode without looking for tab stops — put the image blobs and the normal
    /// blobs into the grid and leave the deskew neutral. Returns the deskew and
    /// reskew rotations, which the C++ writes through its out-parameters.
    pub fn dont_find_tab_vectors(
        &mut self,
        blobs: &mut [PartBlob],
        grid: &mut BlobGrid,
        image_bblobs: &[usize],
        normal_order: &[usize],
    ) -> ((f32, f32), (f32, f32)) {
        self.insert_blobs_to_grid(blobs, grid, image_bblobs, false, false);
        self.insert_blobs_to_grid(blobs, grid, normal_order, true, false);
        let rotations = ((1.0, 0.0), (1.0, 0.0));
        self.last_deskew_vectors = Some(rotations);
        rotations
    }

    /// `TabFind::TidyBlobs` (tabfind.cpp:462): a large blob that ended up
    /// owned by a partition is really text, so it belongs on the normal blob
    /// list. Returns the large blobs to move; the caller sweeps up the unowned
    /// noise afterwards.
    pub fn tidy_blobs(&self, blobs: &[PartBlob], large_order: &[usize]) -> Vec<usize> {
        large_order
            .iter()
            .copied()
            .filter(|&b| blobs[b].owner.is_some())
            .collect()
    }

    /// `TabFind::Reset` (tabfind.cpp:1368): drop every tab vector that is not a
    /// separator line and reset the persistent iterator. The C++ also empties
    /// the blob grid here, which the caller owns in this port.
    pub fn reset(&mut self) {
        self.vectors.retain(|v| v.is_separator());
        self.v_it = 0;
    }

    /// `SetupTabSearch`: the sort-key range that can contain a vector
    /// passing through (x, y).
    pub fn setup_tab_search(&self, x: i32, y: i32) -> (i32, i32) {
        let key1 = TabVector::sort_key_for(self.vertical_skew, x, (y + self.tright.1) / 2);
        let key2 = TabVector::sort_key_for(self.vertical_skew, x, (y + self.bleft.1) / 2);
        (key1.min(key2), key1.max(key2))
    }

    /// `RightTabForBox`: the leftmost vector whose x at the box's mid-y is
    /// at or right of the box edge and which vertically overlaps the box.
    pub fn right_tab_for_box(
        &mut self,
        box_: &GridBox,
        crossing: bool,
        extended: bool,
    ) -> Option<usize> {
        if self.vectors.is_empty() {
            return None;
        }
        let (top_y, bottom_y) = (box_.top, box_.bottom);
        let mid_y = (top_y + bottom_y) / 2;
        let right = if crossing {
            (box_.left + box_.right) / 2
        } else {
            box_.right
        };
        let (min_key, max_key) = self.setup_tab_search(right, mid_y);

        // Position the cursor at the first vector with sort_key >= min_key.
        while self.v_it > 0 && self.vectors[self.v_it].sort_key >= min_key {
            self.v_it -= 1;
        }
        while self.v_it + 1 < self.vectors.len() && self.vectors[self.v_it].sort_key < min_key {
            self.v_it += 1;
        }

        let mut best: Option<usize> = None;
        let mut best_x = -1i32;
        let mut key_limit = -1i32;
        loop {
            let v = &self.vectors[self.v_it];
            let x = v.x_at_y(mid_y);
            let overlaps = v.v_overlap_bounds(top_y, bottom_y) > 0
                || (extended && v.extended_overlap(top_y, bottom_y) > 0);
            if x >= right && overlaps && (best.is_none() || x < best_x) {
                best = Some(self.v_it);
                best_x = x;
                // No better vector can exist past this key.
                key_limit = v.sort_key + max_key - min_key;
            }
            let v_key = v.sort_key;
            let at_last = self.v_it + 1 == self.vectors.len();
            if at_last || (best.is_some() && v_key > key_limit) {
                break;
            }
            self.v_it += 1;
        }
        best
    }

    /// `LeftTabForBox`: the rightmost vector whose x at the box's mid-y is
    /// at or left of the box edge and which vertically overlaps the box.
    pub fn left_tab_for_box(
        &mut self,
        box_: &GridBox,
        crossing: bool,
        extended: bool,
    ) -> Option<usize> {
        if self.vectors.is_empty() {
            return None;
        }
        let (top_y, bottom_y) = (box_.top, box_.bottom);
        let mid_y = (top_y + bottom_y) / 2;
        let left = if crossing {
            (box_.left + box_.right) / 2
        } else {
            box_.left
        };
        let (min_key, max_key) = self.setup_tab_search(left, mid_y);

        // Position the cursor at the last vector with sort_key <= max_key.
        while self.v_it + 1 < self.vectors.len() && self.vectors[self.v_it].sort_key <= max_key {
            self.v_it += 1;
        }
        while self.v_it > 0 && self.vectors[self.v_it].sort_key > max_key {
            self.v_it -= 1;
        }

        let mut best: Option<usize> = None;
        let mut best_x = -1i32;
        let mut key_limit = -1i32;
        loop {
            let v = &self.vectors[self.v_it];
            let x = v.x_at_y(mid_y);
            let overlaps = v.v_overlap_bounds(top_y, bottom_y) > 0
                || (extended && v.extended_overlap(top_y, bottom_y) > 0);
            if x <= left && overlaps && (best.is_none() || x > best_x) {
                best = Some(self.v_it);
                best_x = x;
                key_limit = v.sort_key - (max_key - min_key);
            }
            let v_key = v.sort_key;
            let at_first = self.v_it == 0;
            if at_first || (best.is_some() && v_key < key_limit) {
                break;
            }
            self.v_it -= 1;
        }
        best
    }

    /// `RightEdgeForBox`: the x of the right tab at the box's mid-y, or the
    /// page's right edge when there is none.
    pub fn right_edge_for_box(&mut self, box_: &GridBox, crossing: bool, extended: bool) -> i32 {
        match self.right_tab_for_box(box_, crossing, extended) {
            Some(i) => {
                let mid_y = (box_.top + box_.bottom) / 2;
                self.vectors[i].x_at_y(mid_y)
            }
            None => self.tright.0,
        }
    }

    /// `LeftEdgeForBox`: the x of the left tab at the box's mid-y, or the
    /// page's left edge when there is none.
    pub fn left_edge_for_box(&mut self, box_: &GridBox, crossing: bool, extended: bool) -> i32 {
        match self.left_tab_for_box(box_, crossing, extended) {
            Some(i) => {
                let mid_y = (box_.top + box_.bottom) / 2;
                self.vectors[i].x_at_y(mid_y)
            }
            None => self.bleft.0,
        }
    }

    /// `GutterWidth`: the width of the gutter next to `v` between the given
    /// y limits, plus the x shift needed to clear any intersecting blob.
    /// Returns (gutter_width, required_shift); the C++ returns
    /// `min_gap - abs(shift)` and writes the shift out.
    #[allow(clippy::too_many_arguments)]
    pub fn gutter_width(
        &self,
        blobs: &[PartBlob],
        grid: &BlobGrid,
        bottom_y: i32,
        top_y: i32,
        v: &TabVector,
        ignore_unmergeables: bool,
        max_gutter_width: i32,
    ) -> (i32, i32) {
        let right_to_left = v.is_left_tab();
        let bottom_x = v.x_at_y(bottom_y);
        let top_x = v.x_at_y(top_y);
        let start_x = if right_to_left {
            top_x.max(bottom_x)
        } else {
            top_x.min(bottom_x)
        };
        let mut search = GridSearch::new(grid);
        search.start_side_search(start_x, bottom_y, top_y);
        let mut min_gap = max_gutter_width;
        let mut required_shift = 0i32;
        while let Some(idx) = search.next_side_search(right_to_left) {
            let boxed = grid.box_at(idx);
            if boxed.bottom >= top_y || boxed.top <= bottom_y {
                continue; // Doesn't overlap enough.
            }
            let gs = grid.base.gridsize;
            if boxed.height() >= gs * 2 && boxed.height() > boxed.width() * 10 {
                continue; // Likely separator-line residue.
            }
            if ignore_unmergeables {
                let r = blobs[idx].region;
                if r == BlobRegionType::HLine
                    || r == BlobRegionType::VLine
                    || r == BlobRegionType::RectImage
                    || r == BlobRegionType::PolyImage
                {
                    continue; // Skip non-text if required.
                }
            }
            let mid_y = (boxed.bottom + boxed.top) / 2;
            let tab_x = v.x_at_y(mid_y);
            let gap;
            if right_to_left {
                gap = tab_x - boxed.right;
                if gap < 0 && boxed.left - tab_x < required_shift {
                    required_shift = boxed.left - tab_x;
                }
            } else {
                gap = boxed.left - tab_x;
                if gap < 0 && boxed.right - tab_x > required_shift {
                    required_shift = boxed.right - tab_x;
                }
            }
            if gap > 0 && gap < min_gap {
                min_gap = gap;
            }
        }
        // May be negative: a really bad tabstop.
        (min_gap - required_shift.abs(), required_shift)
    }

    /// `AdjacentBlob`: the nearest blob on the given side that vertically
    /// overlaps enough and is not separated by a worse-fitting one.
    #[allow(clippy::too_many_arguments)]
    pub fn adjacent_blob(
        &self,
        blobs: &[PartBlob],
        grid: &BlobGrid,
        bbox: usize,
        look_left: bool,
        ignore_images: bool,
        min_overlap_fraction: f64,
        gap_limit: i32,
        top_y: i32,
        bottom_y: i32,
    ) -> Option<usize> {
        let boxed = grid.box_at(bbox);
        let (left, right) = (boxed.left, boxed.right);
        let mid_x = (left + right) / 2;
        let mut search = GridSearch::new(grid);
        search.start_side_search(mid_x, bottom_y, top_y);
        let mut best_gap = 0i32;
        let mut result: Option<usize> = None;
        while let Some(neighbour) = search.next_side_search(look_left) {
            if neighbour == bbox {
                continue;
            }
            let region = blobs[neighbour].region;
            // Image/line types sort below Unknown.
            if ignore_images
                && matches!(
                    region,
                    BlobRegionType::Noise
                        | BlobRegionType::HLine
                        | BlobRegionType::VLine
                        | BlobRegionType::RectImage
                        | BlobRegionType::PolyImage
                )
            {
                continue;
            }
            let nbox = grid.box_at(neighbour);
            let (n_top_y, n_bottom_y) = (nbox.top, nbox.bottom);
            let v_overlap = n_top_y.min(top_y) - n_bottom_y.max(bottom_y);
            let height = top_y - bottom_y;
            let n_height = n_top_y - n_bottom_y;
            if (v_overlap as f64) <= min_overlap_fraction * f64::from(height.min(n_height))
                || (min_overlap_fraction != 0.0 && different_sizes(height, n_height))
            {
                continue; // Insufficient overlap.
            }
            let h_gap = nbox.left.max(left) - nbox.right.min(right);
            let n_mid_x = (nbox.left + nbox.right) / 2;
            if look_left != (n_mid_x < mid_x) || n_mid_x == mid_x {
                continue; // Wrong way.
            }
            if h_gap > gap_limit {
                // Hit a big gap before the next tab: give up.
                return result;
            }
            let tab_type = if look_left {
                blobs[neighbour].right_tab_type
            } else {
                blobs[neighbour].left_tab_type
            };
            if h_gap > 0 && tab_type >= TabType::Confirmed {
                // Hit a tab facing the wrong way: stop before the boundary.
                return result;
            }
            if result.is_none() || h_gap < best_gap {
                result = Some(neighbour);
                best_gap = h_gap;
            } else {
                // The new one is worse: the best result is already held.
                return result;
            }
        }
        result
    }

    /// `GutterWidthAndNeighbourGap`: the gutter width on the tab side of
    /// `bbox` and the gap to its inside neighbour. Returns
    /// (gutter_width, neighbour_gap).
    #[allow(clippy::too_many_arguments)]
    pub fn gutter_width_and_neighbour_gap(
        &mut self,
        blobs: &[PartBlob],
        grid: &BlobGrid,
        tab_x: i32,
        max_gutter: i32,
        left: bool,
        bbox: usize,
    ) -> (i32, i32) {
        let boxed = grid.box_at(bbox);
        // The gutter and internal sides of the box.
        let gutter_x = if left { boxed.left } else { boxed.right };
        let internal_x = if left { boxed.right } else { boxed.left };
        // On ragged edges the gutter side is away from the tabstop.
        let tab_gap = if left {
            gutter_x - tab_x
        } else {
            tab_x - gutter_x
        };
        let mut gutter_width = max_gutter;
        if tab_gap > 0 {
            gutter_width += tab_gap;
        }
        let ignore_images = blobs[bbox].flow == BlobTextFlowType::TextOnImage;
        // Nearest blob on the outside of the column.
        if let Some(gb) = self.adjacent_blob(
            blobs,
            grid,
            bbox,
            left,
            ignore_images,
            0.0,
            gutter_width,
            boxed.top,
            boxed.bottom,
        ) {
            let gbox = grid.box_at(gb);
            gutter_width = if left {
                tab_x - gbox.right
            } else {
                gbox.left - tab_x
            };
        }
        if gutter_width >= max_gutter {
            // No blob because a tab was in the way: take the tab coordinate.
            let mut gutter_box = boxed;
            if left {
                gutter_box.left = tab_x - max_gutter - 1;
                gutter_box.right = tab_x - max_gutter;
                let tab_gutter = self.right_edge_for_box(&gutter_box, true, false);
                if tab_gutter < tab_x - 1 {
                    gutter_width = tab_x - tab_gutter;
                }
            } else {
                gutter_box.left = tab_x + max_gutter;
                gutter_box.right = tab_x + max_gutter + 1;
                let tab_gutter = self.left_edge_for_box(&gutter_box, true, false);
                if tab_gutter > tab_x + 1 {
                    gutter_width = tab_gutter - tab_x;
                }
            }
        }
        if gutter_width > max_gutter {
            gutter_width = max_gutter;
        }
        // Now the inside neighbour.
        let mut neighbour_edge = if left {
            self.right_edge_for_box(&boxed, true, false)
        } else {
            self.left_edge_for_box(&boxed, true, false)
        };
        if let Some(neighbour) = self.adjacent_blob(
            blobs,
            grid,
            bbox,
            !left,
            ignore_images,
            0.0,
            gutter_width,
            boxed.top,
            boxed.bottom,
        ) {
            let n_box = grid.box_at(neighbour);
            if left && n_box.left < neighbour_edge {
                neighbour_edge = n_box.left;
            } else if !left && n_box.right > neighbour_edge {
                neighbour_edge = n_box.right;
            }
        }
        let neighbour_gap = if left {
            neighbour_edge - internal_x
        } else {
            internal_x - neighbour_edge
        };
        (gutter_width, neighbour_gap)
    }

    /// `InsertBlob` (tabfind.cpp:113): set the blob's four rule edges from
    /// this finder, then insert it into `grid` unless it joined its
    /// predecessor. Returns false when the blob was rejected.
    pub fn insert_blob(
        &mut self,
        blobs: &mut [PartBlob],
        grid: &mut BlobGrid,
        idx: usize,
        h_spread: bool,
        v_spread: bool,
    ) -> bool {
        let b = blobs[idx].bbox;
        let lr = self.left_edge_for_box(&b, false, false);
        let rr = self.right_edge_for_box(&b, false, false);
        let lcr = self.left_edge_for_box(&b, true, false);
        let rcr = self.right_edge_for_box(&b, true, false);
        {
            let blob = &mut blobs[idx];
            blob.left_rule = lr;
            blob.right_rule = rr;
            blob.left_crossing_rule = lcr;
            blob.right_crossing_rule = rcr;
        }
        if blobs[idx].joined_to_prev {
            return false;
        }
        grid.register_box(idx, b);
        grid.insert_registered(idx, h_spread, v_spread);
        true
    }

    /// `InsertBlobsToGrid` (tabfind.cpp:89): insert every listed blob,
    /// returning (inserted, rejected).
    pub fn insert_blobs_to_grid(
        &mut self,
        blobs: &mut [PartBlob],
        grid: &mut BlobGrid,
        indices: &[usize],
        h_spread: bool,
        v_spread: bool,
    ) -> (usize, usize) {
        let (mut inserted, mut rejected) = (0usize, 0usize);
        for &i in indices {
            if self.insert_blob(blobs, grid, i, h_spread, v_spread) {
                inserted += 1;
            } else {
                rejected += 1;
            }
        }
        (inserted, rejected)
    }

    /// `FindTabBoxes` (tabfind.cpp:561): classify every blob in the grid and
    /// collect the candidates, left tabs sorted by box left and right tabs
    /// by box right.
    pub fn find_tab_boxes(
        &mut self,
        blobs: &mut [PartBlob],
        grid: &BlobGrid,
        min_gutter_width: i32,
        aligned_gap_fraction: f64,
    ) {
        self.left_tab_boxes.clear();
        self.right_tab_boxes.clear();
        // The C++ runs a full grid search; each blob is classified once.
        for idx in 0..grid.len() {
            if self.test_box_for_tabs(blobs, grid, idx, min_gutter_width, aligned_gap_fraction) {
                if blobs[idx].left_tab_type != TabType::None {
                    self.left_tab_boxes.push(idx);
                }
                if blobs[idx].right_tab_type != TabType::None {
                    self.right_tab_boxes.push(idx);
                }
            }
        }
        let boxes = grid.boxes().to_vec();
        self.left_tab_boxes
            .sort_by(|&a, &b| cmp_box_left(&boxes[a], &boxes[b]));
        self.right_tab_boxes
            .sort_by(|&a, &b| cmp_right_to_left(&boxes[a], &boxes[b]));
    }

    /// `TestBoxForTabs` (tabfind.cpp:598): decide whether a blob's left/right
    /// edges could be tab stops, writing the tab types. Returns true when
    /// either side is a candidate.
    pub fn test_box_for_tabs(
        &mut self,
        blobs: &mut [PartBlob],
        grid: &BlobGrid,
        bbox: usize,
        min_gutter_width: i32,
        aligned_gap_fraction: f64,
    ) -> bool {
        let boxed = blobs[bbox].bbox;
        // Separator lines give the column edges.
        let left_column_edge = blobs[bbox].left_rule;
        let right_column_edge = blobs[bbox].right_rule;
        let (left_x, right_x) = (boxed.left, boxed.right);
        let (top_y, bottom_y) = (boxed.top, boxed.bottom);
        let height = boxed.height();
        let gs = self.gridsize;
        let radius = (height * K_TAB_RADIUS_FACTOR + gs - 1) / gs;
        let mut radsearch = GridSearch::new(grid);
        radsearch.start_rad_search((left_x + right_x) / 2, (top_y + bottom_y) / 2, radius);
        let mut min_spacing = (f64::from(height) * aligned_gap_fraction) as i32;
        if min_gutter_width > min_spacing {
            min_spacing = min_gutter_width;
        }
        let mut min_ragged_gutter = K_RAGGED_GUTTER_MULTIPLE * gs;
        if min_gutter_width > min_ragged_gutter {
            min_ragged_gutter = min_gutter_width;
        }
        let target_right = left_x - min_spacing;
        let target_left = right_x + min_spacing;

        let mut is_left_tab = true;
        let mut is_right_tab = true;
        let mut maybe_ragged_left = true;
        let mut maybe_ragged_right = true;
        let mut maybe_left_tab_up = 0i32;
        let mut maybe_right_tab_up = 0i32;
        let mut maybe_left_tab_down = 0i32;
        let mut maybe_right_tab_down = 0i32;
        if blobs[bbox].leader_on_left {
            is_left_tab = false;
            maybe_ragged_left = false;
            maybe_left_tab_up = i32::MIN;
            maybe_left_tab_down = i32::MIN;
        }
        if blobs[bbox].leader_on_right {
            is_right_tab = false;
            maybe_ragged_right = false;
            maybe_right_tab_up = i32::MIN;
            maybe_right_tab_down = i32::MIN;
        }
        let alignment_tolerance = (f64::from(self.resolution) * K_ALIGNED_FRACTION) as i32;
        while let Some(neighbour) = radsearch.next_rad_search() {
            if neighbour == bbox {
                continue;
            }
            let nbox = grid.box_at(neighbour);
            let (n_left, n_right) = (nbox.left, nbox.right);
            // If the neighbour is the wrong side of a separator line it
            // "doesn't exist".
            if n_right > right_column_edge
                || n_left < left_column_edge
                || left_x < blobs[neighbour].left_rule
                || right_x > blobs[neighbour].right_rule
            {
                continue;
            }
            let n_mid_x = (n_left + n_right) / 2;
            let n_mid_y = (nbox.top + nbox.bottom) / 2;
            if n_mid_x <= left_x && n_right >= target_right {
                is_left_tab = false;
                if n_mid_y < top_y {
                    maybe_left_tab_down = i32::MIN;
                }
                if n_mid_y > bottom_y {
                    maybe_left_tab_up = i32::MIN;
                }
            } else if nearly_equal(left_x, n_left, alignment_tolerance) {
                if n_mid_y > top_y && maybe_left_tab_up > i32::MIN {
                    maybe_left_tab_up += 1;
                }
                if n_mid_y < bottom_y && maybe_left_tab_down > i32::MIN {
                    maybe_left_tab_down += 1;
                }
            } else if n_left < left_x && n_right >= left_x {
                // Overlaps but not aligned: negative points on a maybe.
                if n_mid_y > top_y && maybe_left_tab_up > i32::MIN {
                    maybe_left_tab_up -= 1;
                }
                if n_mid_y < bottom_y && maybe_left_tab_down > i32::MIN {
                    maybe_left_tab_down -= 1;
                }
            }
            if n_left < left_x && y_overlap(&nbox, &boxed) && n_right >= target_right {
                maybe_ragged_left = false;
            }
            if n_mid_x >= right_x && n_left <= target_left {
                is_right_tab = false;
                if n_mid_y < top_y {
                    maybe_right_tab_down = i32::MIN;
                }
                if n_mid_y > bottom_y {
                    maybe_right_tab_up = i32::MIN;
                }
            } else if nearly_equal(right_x, n_right, alignment_tolerance) {
                if n_mid_y > top_y && maybe_right_tab_up > i32::MIN {
                    maybe_right_tab_up += 1;
                }
                if n_mid_y < bottom_y && maybe_right_tab_down > i32::MIN {
                    maybe_right_tab_down += 1;
                }
            } else if n_right > right_x && n_left <= right_x {
                if n_mid_y > top_y && maybe_right_tab_up > i32::MIN {
                    maybe_right_tab_up -= 1;
                }
                if n_mid_y < bottom_y && maybe_right_tab_down > i32::MIN {
                    maybe_right_tab_down -= 1;
                }
            }
            if n_right > right_x && y_overlap(&nbox, &boxed) && n_left <= target_left {
                maybe_ragged_right = false;
            }
            if maybe_left_tab_down == i32::MIN
                && maybe_left_tab_up == i32::MIN
                && maybe_right_tab_down == i32::MIN
                && maybe_right_tab_up == i32::MIN
            {
                break;
            }
        }
        blobs[bbox].left_tab_type =
            if is_left_tab || maybe_left_tab_up > 1 || maybe_left_tab_down > 1 {
                TabType::MaybeAligned
            } else if maybe_ragged_left
                && self.confirm_ragged_left(blobs, grid, bbox, min_ragged_gutter)
            {
                TabType::MaybeRagged
            } else {
                TabType::None
            };
        blobs[bbox].right_tab_type =
            if is_right_tab || maybe_right_tab_up > 1 || maybe_right_tab_down > 1 {
                TabType::MaybeAligned
            } else if maybe_ragged_right
                && self.confirm_ragged_right(blobs, grid, bbox, min_ragged_gutter)
            {
                TabType::MaybeRagged
            } else {
                TabType::None
            };
        blobs[bbox].left_tab_type != TabType::None || blobs[bbox].right_tab_type != TabType::None
    }

    /// `ConfirmRaggedLeft`: nothing overlaps in the `min_gutter` strip left
    /// of the blob.
    fn confirm_ragged_left(
        &self,
        blobs: &[PartBlob],
        grid: &BlobGrid,
        bbox: usize,
        min_gutter: i32,
    ) -> bool {
        let b = blobs[bbox].bbox;
        let search_box = GridBox {
            left: b.left - min_gutter,
            bottom: b.bottom,
            right: b.left,
            top: b.top,
        };
        self.nothing_y_overlaps_in_box(grid, &search_box, &b)
    }

    /// `ConfirmRaggedRight`: the mirror of `ConfirmRaggedLeft`.
    fn confirm_ragged_right(
        &self,
        blobs: &[PartBlob],
        grid: &BlobGrid,
        bbox: usize,
        min_gutter: i32,
    ) -> bool {
        let b = blobs[bbox].bbox;
        let search_box = GridBox {
            left: b.right,
            bottom: b.bottom,
            right: b.right + min_gutter,
            top: b.top,
        };
        self.nothing_y_overlaps_in_box(grid, &search_box, &b)
    }

    /// `NothingYOverlapsInBox`: nothing in `search_box` overlaps
    /// `target_box` other than the target itself.
    fn nothing_y_overlaps_in_box(
        &self,
        grid: &BlobGrid,
        search_box: &GridBox,
        target_box: &GridBox,
    ) -> bool {
        let mut rsearch = GridSearch::new(grid);
        rsearch.start_rect_search(search_box);
        while let Some(idx) = rsearch.next_rect_search() {
            let boxed = grid.box_at(idx);
            if y_overlap(&boxed, target_box) && &boxed != target_box {
                return false;
            }
        }
        true
    }

    /// `FindTabVector` (tabfind.cpp:910): a tab vector through `bbox` for the
    /// given alignment, or None when the run is not good enough.
    #[allow(clippy::too_many_arguments)]
    fn find_tab_vector(
        &self,
        search_size_multiple: i32,
        min_gutter_width: i32,
        alignment: TabAlignment,
        blobs: &mut [PartBlob],
        boxes: &[GridBox],
        grid: &BlobGrid,
        bbox: usize,
        vertical_x: &mut i32,
        vertical_y: &mut i32,
    ) -> Option<TabVector> {
        let height = boxes[bbox].height().max(self.gridsize);
        let params = AlignedBlobParams::for_tabs(
            *vertical_x,
            *vertical_y,
            height,
            search_size_multiple,
            min_gutter_width,
            self.resolution,
            alignment,
        );
        AlignedBlob::new(grid)
            .find_vertical_alignment(params, blobs, boxes, bbox, vertical_x, vertical_y)
    }

    /// `FindTabVectors` (tabfind.cpp:882): the vectors of one alignment type
    /// over the matching candidate list.
    #[allow(clippy::too_many_arguments)]
    fn find_tab_vectors(
        &self,
        search_size_multiple: i32,
        alignment: TabAlignment,
        min_gutter_width: i32,
        blobs: &mut [PartBlob],
        boxes: &[GridBox],
        grid: &BlobGrid,
        vertical_x: &mut i32,
        vertical_y: &mut i32,
    ) -> (usize, Vec<TabVector>) {
        let right = matches!(
            alignment,
            TabAlignment::RightAligned | TabAlignment::RightRagged
        );
        let candidates: Vec<usize> = if right {
            self.right_tab_boxes.clone()
        } else {
            self.left_tab_boxes.clone()
        };
        let mut out: Vec<TabVector> = Vec::new();
        for bbox in candidates {
            let t = if right {
                blobs[bbox].right_tab_type
            } else {
                blobs[bbox].left_tab_type
            };
            if t == TabType::MaybeAligned {
                if let Some(v) = self.find_tab_vector(
                    search_size_multiple,
                    min_gutter_width,
                    alignment,
                    blobs,
                    boxes,
                    grid,
                    bbox,
                    vertical_x,
                    vertical_y,
                ) {
                    out.push(v);
                }
            }
        }
        (out.len(), out)
    }

    /// `FindAllTabVectors` (tabfind.cpp:830): estimate the vertical direction
    /// with throwaway vectors, then do the real search for the four alignment
    /// types and adopt the fitted skew.
    pub fn find_all_tab_vectors(
        &mut self,
        blobs: &mut [PartBlob],
        boxes: &[GridBox],
        grid: &BlobGrid,
        min_gutter_width: i32,
    ) {
        // tabfind.cpp:37-39.
        const K_MIN_VERTICAL_SEARCH: i32 = 3;
        const K_MAX_VERTICAL_SEARCH: i32 = 12;
        const K_MAX_RAGGED_SEARCH: i32 = 25;
        let mut vertical_x = 0i32;
        let mut vertical_y = 1i32;

        // Slowly grow the search size until some vectors appear.
        let mut search_size = K_MIN_VERTICAL_SEARCH;
        while search_size < K_MAX_VERTICAL_SEARCH {
            let (c1, _v1) = self.find_tab_vectors(
                search_size,
                TabAlignment::LeftAligned,
                min_gutter_width,
                blobs,
                boxes,
                grid,
                &mut vertical_x,
                &mut vertical_y,
            );
            let (c2, _v2) = self.find_tab_vectors(
                search_size,
                TabAlignment::RightAligned,
                min_gutter_width,
                blobs,
                boxes,
                grid,
                &mut vertical_x,
                &mut vertical_y,
            );
            if c1 + c2 > 0 {
                break;
            }
            search_size += K_MIN_VERTICAL_SEARCH;
        }
        // Get rid of the test vectors and reset the types of the tabs.
        let left = self.left_tab_boxes.clone();
        for b in left {
            if blobs[b].left_tab_type == TabType::Confirmed {
                blobs[b].left_tab_type = TabType::MaybeAligned;
            }
        }
        let right = self.right_tab_boxes.clone();
        for b in right {
            if blobs[b].right_tab_type == TabType::Confirmed {
                blobs[b].right_tab_type = TabType::MaybeAligned;
            }
        }

        // The real search, four alignments in the C++ order.
        let mut vectors: Vec<TabVector> = Vec::new();
        for (size, align) in [
            (K_MAX_VERTICAL_SEARCH, TabAlignment::LeftAligned),
            (K_MAX_VERTICAL_SEARCH, TabAlignment::RightAligned),
            (K_MAX_RAGGED_SEARCH, TabAlignment::LeftRagged),
            (K_MAX_RAGGED_SEARCH, TabAlignment::RightRagged),
        ] {
            let (_count, mut vs) = self.find_tab_vectors(
                size,
                align,
                min_gutter_width,
                blobs,
                boxes,
                grid,
                &mut vertical_x,
                &mut vertical_y,
            );
            vectors.append(&mut vs);
        }
        self.vectors.append(&mut vectors);
        // Use the summed (mean) vertical as the direction for everything.
        self.set_vertical_skew_and_parallelize(vertical_x, vertical_y, boxes);
    }

    /// `FindInitialTabVectors` (tabfind.cpp:512): the driver — insert the
    /// blobs, classify the candidates, find and merge the vectors, evaluate
    /// them and mark vertical text.
    #[allow(clippy::too_many_arguments)]
    pub fn find_initial_tab_vectors(
        &mut self,
        blobs: &mut [PartBlob],
        boxes: &[GridBox],
        grid: &mut BlobGrid,
        image_blobs: Option<&[usize]>,
        min_gutter_width: i32,
        tabfind_aligned_gap_fraction: f64,
    ) {
        if let Some(img) = image_blobs {
            self.insert_blobs_to_grid(blobs, grid, img, true, false);
        }
        let all: Vec<usize> = (0..blobs.len()).collect();
        self.insert_blobs_to_grid(blobs, grid, &all, true, false);
        self.find_tab_boxes(blobs, grid, min_gutter_width, tabfind_aligned_gap_fraction);
        self.find_all_tab_vectors(blobs, boxes, grid, min_gutter_width);
        TabVector::merge_similar_tab_vectors(self.vertical_skew, &mut self.vectors, grid, boxes);
        self.sort_vectors();
        self.evaluate_tabs(blobs, grid, boxes);
        self.mark_vertical_text(blobs, grid);
    }

    /// `EvaluateTabs` (tabfind.cpp:944): evaluate every non-separator vector
    /// and drop the ones left with too few good boxes.
    pub fn evaluate_tabs(&mut self, blobs: &[PartBlob], grid: &BlobGrid, all_boxes: &[GridBox]) {
        const K_MIN_EVALUATED_TABS: usize = 3;
        let vectors = std::mem::take(&mut self.vectors);
        let mut keep: Vec<TabVector> = Vec::with_capacity(vectors.len());
        for mut v in vectors {
            if !v.is_separator() {
                v.evaluate(self.vertical_skew, self, blobs, grid, all_boxes);
                if v.box_count() < K_MIN_EVALUATED_TABS {
                    continue; // Too few boxes: drop the vector.
                }
            }
            keep.push(v);
        }
        self.vectors = keep;
        self.sort_vectors();
    }

    /// `MarkVerticalText` (tabfind.cpp:1081): blobs that are uniquely
    /// vertical become vertical-text regions.
    pub fn mark_vertical_text(&self, blobs: &mut [PartBlob], grid: &BlobGrid) {
        // Only the blobs registered in the grid are considered.
        for blob in blobs.iter_mut().take(grid.len()) {
            // Image and line types sort below Unknown and are skipped.
            if blob.region < BlobRegionType::Unknown {
                continue;
            }
            // `BLOBNBOX::UniquelyVertical`.
            if blob.vert_possible && !blob.horz_possible {
                blob.region = BlobRegionType::VertText;
            }
        }
    }

    /// `SetBlobRuleEdges`: record the outermost tab rules on each blob.
    pub fn set_blob_rule_edges(&mut self, blobs: &mut [PartBlob], indices: &[usize]) {
        for &i in indices {
            let b = blobs[i].bbox;
            let (lr, rr) = (
                self.left_edge_for_box(&b, false, false),
                self.right_edge_for_box(&b, false, false),
            );
            let (lcr, rcr) = (
                self.left_edge_for_box(&b, true, false),
                self.right_edge_for_box(&b, true, false),
            );
            let blob = &mut blobs[i];
            blob.left_rule = lr;
            blob.right_rule = rr;
            blob.left_crossing_rule = lcr;
            blob.right_crossing_rule = rcr;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::tabvector::TabAlignment;

    fn sep(x: i32, y0: i32, y1: i32) -> TabVector {
        let mut v = TabVector::new(0, 1000, TabAlignment::Separator);
        v.startpt = (x, y0);
        v.endpt = (x, y1);
        v.sort_key = x;
        v.vertical = true;
        v
    }

    #[test]
    fn size_predicates_use_the_cpp_factors() {
        assert!(!different_sizes(20, 40));
        assert!(different_sizes(20, 41));
        assert!(different_sizes(41, 20));
        assert_eq!(different_sizes(7, 30), different_sizes(30, 7));
        assert!(!very_different_sizes(10, 50));
        assert!(very_different_sizes(10, 51));
        assert!(very_different_sizes(51, 10));
    }

    #[test]
    fn constants_match_tabfind_cpp() {
        assert_eq!(K_MIN_LINES_IN_COLUMN, 10);
        assert_eq!(K_MIN_COLUMN_WIDTH, 200);
        assert_eq!(K_MIN_FRACTIONAL_LINES_IN_COLUMN, 0.125);
        assert_eq!(K_ALIGNED_FRACTION, 0.03125);
        assert_eq!(K_MAX_GUTTER_WIDTH_ABSOLUTE, 2.00);
    }

    #[test]
    fn tab_search_margins_span_the_halfway_points() {
        // Horizontal text: the page vertical is (0, 1), the sort key is x, so
        // both margins collapse onto the queried x.
        let f = TabFind::new((0, 0), (200, 100), (0, 1));
        assert_eq!(f.setup_tab_search(50, 20), (50, 50));
        // A vertical-text page uses (1, 0): the key is -y, spanning the
        // negative halfway points of the page height, -(20+100)/2 = -60 and
        // -(20+0)/2 = -10.
        let f = TabFind::new((0, 0), (200, 100), (1, 0));
        assert_eq!(f.setup_tab_search(50, 20), (-60, -10));
    }

    #[test]
    fn right_and_left_edge_fall_back_to_the_page_bounds() {
        let mut f = TabFind::new((0, 0), (200, 100), (0, 1));
        let b = GridBox {
            left: 10,
            bottom: 10,
            right: 40,
            top: 40,
        };
        // No vectors → the page edges.
        assert_eq!(f.right_edge_for_box(&b, false, false), 200);
        assert_eq!(f.left_edge_for_box(&b, false, false), 0);
    }

    #[test]
    fn right_edge_finds_the_leftmost_tab_right_of_the_box() {
        let mut f = TabFind::new((0, 0), (500, 100), (0, 1));
        f.vectors = vec![sep(60, 0, 100), sep(150, 0, 100), sep(300, 0, 100)];
        f.sort_vectors();
        let b = GridBox {
            left: 10,
            bottom: 10,
            right: 40,
            top: 40,
        };
        // The nearest tab to the right of x=40 is the one at 60.
        assert_eq!(f.right_edge_for_box(&b, false, false), 60);
    }

    #[test]
    fn left_edge_finds_the_rightmost_tab_left_of_the_box() {
        let mut f = TabFind::new((0, 0), (500, 100), (0, 1));
        f.vectors = vec![sep(60, 0, 100), sep(150, 0, 100), sep(300, 0, 100)];
        f.sort_vectors();
        let b = GridBox {
            left: 200,
            bottom: 10,
            right: 260,
            top: 40,
        };
        // The nearest tab to the left of x=200 is the one at 150.
        assert_eq!(f.left_edge_for_box(&b, false, false), 150);
    }

    #[test]
    fn a_tab_must_overlap_the_box_vertically() {
        let mut f = TabFind::new((0, 0), (500, 300), (0, 1));
        // Only a tab far above the box: no overlap → page edge.
        f.vectors = vec![sep(60, 200, 300)];
        f.sort_vectors();
        let b = GridBox {
            left: 10,
            bottom: 10,
            right: 40,
            top: 40,
        };
        assert_eq!(f.right_edge_for_box(&b, false, false), 500);
        // With extended bounds it is found again.
        f.vectors[0].extended_ymin = 200;
        f.vectors[0].extended_ymax = 300;
        assert_eq!(f.right_edge_for_box(&b, false, true), 500);
        let c = GridBox {
            left: 10,
            bottom: 150,
            right: 40,
            top: 250,
        };
        assert_eq!(f.right_edge_for_box(&c, false, false), 60);
    }

    #[test]
    fn cross_rule_edges_use_the_box_middle() {
        let mut f = TabFind::new((0, 0), (500, 100), (0, 1));
        f.vectors = vec![sep(60, 0, 100)];
        f.sort_vectors();
        // RightTabForBox selects a tab at or right of `crossing ? box middle
        // : box.right`. A box straddling the tab (50..70 with the tab at 60)
        // therefore has no right tab unless the *middle* is used.
        let b = GridBox {
            left: 50,
            bottom: 10,
            right: 70,
            top: 40,
        };
        assert_eq!(f.right_edge_for_box(&b, false, false), 500);
        assert_eq!(f.right_edge_for_box(&b, true, false), 60);
        let b2 = GridBox {
            left: 10,
            bottom: 10,
            right: 30,
            top: 40,
        };
        assert_eq!(f.right_edge_for_box(&b2, true, false), 60);
    }

    #[test]
    fn set_blob_rule_edges_records_four_rules_per_blob() {
        let mut f = TabFind::new((0, 0), (500, 100), (0, 1));
        f.vectors = vec![sep(60, 0, 100), sep(300, 0, 100)];
        f.sort_vectors();
        let mut blobs = vec![
            PartBlob {
                bbox: GridBox {
                    left: 100,
                    bottom: 10,
                    right: 140,
                    top: 40,
                },
                ..Default::default()
            },
            PartBlob {
                bbox: GridBox {
                    left: 350,
                    bottom: 10,
                    right: 380,
                    top: 40,
                },
                ..Default::default()
            },
        ];
        f.set_blob_rule_edges(&mut blobs, &[0, 1]);
        // Blob 0 sits between the 60 and 300 tabs: the rules are the nearest
        // tab on each side.
        assert_eq!(blobs[0].left_rule, 60);
        assert_eq!(blobs[0].right_rule, 300);
        // Blob 1 is right of the 300 tab → the right rule falls back to the page.
        assert_eq!(blobs[1].left_rule, 300);
        assert_eq!(blobs[1].right_rule, 500);
    }

    #[test]
    fn insert_blob_sets_rule_edges_and_fills_cells() {
        let mut f = TabFind::new((0, 0), (500, 100), (0, 1));
        f.vectors = vec![sep(60, 0, 100), sep(300, 0, 100)];
        f.sort_vectors();
        let mut blobs = vec![
            PartBlob {
                bbox: GridBox {
                    left: 100,
                    bottom: 10,
                    right: 140,
                    top: 40,
                },
                ..Default::default()
            },
            PartBlob {
                bbox: GridBox {
                    left: 350,
                    bottom: 10,
                    right: 380,
                    top: 40,
                },
                ..Default::default()
            },
        ];
        // Register both boxes, then start with empty cells like the C++.
        let mut grid = BlobGrid::new(50, (0, 0), (500, 100));
        grid.insert_box(blobs[0].bbox, true, false);
        grid.insert_box(blobs[1].bbox, true, false);
        grid.clear_cells();

        let (ins, rej) = f.insert_blobs_to_grid(&mut blobs, &mut grid, &[0, 1], true, false);
        assert_eq!((ins, rej), (2, 0));
        // Rule edges were recorded from the tab vectors.
        assert_eq!(blobs[0].left_rule, 60);
        assert_eq!(blobs[0].right_rule, 300);
        assert_eq!(blobs[1].left_rule, 300);
        // Both blobs are reachable through the grid now.
        assert!(grid.indices_in_rect(&blobs[0].bbox).contains(&0));
        assert!(grid.indices_in_rect(&blobs[1].bbox).contains(&1));
    }

    /// Three vertically stacked boxes sharing left and right edges, with the
    /// rule edges set to the page bounds (no separator lines).
    fn aligned_column(f: &mut TabFind, blobs: &mut Vec<PartBlob>, grid: &mut BlobGrid) {
        blobs.extend([
            PartBlob {
                bbox: GridBox {
                    left: 100,
                    bottom: 0,
                    right: 140,
                    top: 20,
                },
                ..Default::default()
            },
            PartBlob {
                bbox: GridBox {
                    left: 100,
                    bottom: 60,
                    right: 140,
                    top: 80,
                },
                ..Default::default()
            },
            PartBlob {
                bbox: GridBox {
                    left: 100,
                    bottom: 120,
                    right: 140,
                    top: 140,
                },
                ..Default::default()
            },
        ]);
        for (i, b) in blobs.iter().enumerate() {
            grid.insert_box(b.bbox, true, true);
            let _ = i;
        }
        f.set_blob_rule_edges(blobs, &[0, 1, 2]);
        f.set_grid_scale(10, 300);
    }

    #[test]
    fn aligned_column_boxes_are_all_tab_candidates() {
        let mut f = TabFind::new((0, 0), (500, 300), (0, 1));
        let mut blobs: Vec<PartBlob> = Vec::new();
        let mut grid = BlobGrid::new(10, (0, 0), (500, 300));
        aligned_column(&mut f, &mut blobs, &mut grid);
        // No separator lines → the rules are the page edges.
        assert_eq!(blobs[0].left_rule, 0);
        assert_eq!(blobs[0].right_rule, 500);

        f.find_tab_boxes(&mut blobs, &grid, 20, K_ALIGNED_FRACTION);
        for (i, b) in blobs.iter().enumerate() {
            assert_eq!(b.left_tab_type, TabType::MaybeAligned, "blob {i} left");
            assert_eq!(b.right_tab_type, TabType::MaybeAligned, "blob {i} right");
        }
        // All three are candidates, in both sorted lists.
        assert_eq!(f.left_tab_boxes, vec![0, 1, 2]);
        assert_eq!(f.right_tab_boxes, vec![0, 1, 2]);
    }

    #[test]
    fn a_leader_on_a_side_disqualifies_that_side() {
        let mut f = TabFind::new((0, 0), (500, 300), (0, 1));
        let mut blobs: Vec<PartBlob> = Vec::new();
        let mut grid = BlobGrid::new(10, (0, 0), (500, 300));
        aligned_column(&mut f, &mut blobs, &mut grid);
        blobs[1].leader_on_right = true;
        let ok = f.test_box_for_tabs(&mut blobs, &grid, 1, 20, K_ALIGNED_FRACTION);
        assert!(ok, "the left side is still a candidate");
        assert_eq!(blobs[1].left_tab_type, TabType::MaybeAligned);
        assert_eq!(blobs[1].right_tab_type, TabType::None);
    }

    #[test]
    fn set_vertical_skew_refits_and_resorts_the_vectors() {
        let boxes = [
            GridBox {
                left: 100,
                bottom: 0,
                right: 140,
                top: 20,
            },
            GridBox {
                left: 60,
                bottom: 0,
                right: 90,
                top: 20,
            },
        ];
        let mut f = TabFind::new((0, 0), (500, 100), (0, 1));
        let mut v0 = TabVector::new(0, 100, TabAlignment::LeftAligned);
        v0.boxes = vec![0];
        let mut v1 = TabVector::new(0, 100, TabAlignment::LeftAligned);
        v1.boxes = vec![1];
        f.vectors = vec![v0, v1];

        f.set_vertical_skew_and_parallelize(0, 1, &boxes);
        assert_eq!(f.vertical_skew, (0, 1));
        // With the page vertical (0, 1) the forced-parallel key is x, so the
        // vector on the box at left 60 sorts first.
        assert_eq!(f.vectors[0].sort_key, 60);
        assert_eq!(f.vectors[1].sort_key, 100);
        assert_eq!(f.vectors[0].startpt, (60, 0));
    }

    #[test]
    fn set_with_shrink_only_scales_when_needed() {
        assert_eq!(set_with_shrink(10, 1), (10, 1));
        // Beyond 16 bits the vector is scaled down by a common factor.
        let big = i16::MAX as i32 * 3;
        assert_eq!(set_with_shrink(big, 0), (big / 4, 0));
    }

    #[test]
    fn joined_blob_is_rejected_by_the_insert() {
        let mut f = TabFind::new((0, 0), (500, 100), (0, 1));
        let mut blobs = vec![
            PartBlob {
                bbox: GridBox {
                    left: 10,
                    bottom: 10,
                    right: 40,
                    top: 40,
                },
                ..Default::default()
            },
            PartBlob {
                bbox: GridBox {
                    left: 60,
                    bottom: 10,
                    right: 90,
                    top: 40,
                },
                joined_to_prev: true,
                ..Default::default()
            },
        ];
        let mut grid = BlobGrid::new(50, (0, 0), (500, 100));
        grid.insert_box(blobs[0].bbox, true, false);
        grid.insert_box(blobs[1].bbox, true, false);
        grid.clear_cells();

        let (ins, rej) = f.insert_blobs_to_grid(&mut blobs, &mut grid, &[0, 1], true, false);
        assert_eq!((ins, rej), (1, 1), "the joined blob is rejected");
        assert!(grid.indices_in_rect(&blobs[0].bbox).contains(&0));
        assert!(
            !grid.indices_in_rect(&blobs[1].bbox).contains(&1),
            "a rejected blob is not inserted"
        );
    }

    #[test]
    fn find_initial_tab_vectors_builds_a_tab_line() {
        // Five boxes sharing their left edge in one column: enough points for
        // an aligned tab stop (kMinAlignedTabs is 4).
        let mut f = TabFind::new((0, 0), (500, 400), (0, 1));
        let mut blobs: Vec<PartBlob> = Vec::new();
        let mut boxes: Vec<GridBox> = Vec::new();
        for k in 0..5 {
            let b = GridBox {
                left: 100,
                bottom: k * 60,
                right: 140,
                top: k * 60 + 20,
            };
            boxes.push(b);
            blobs.push(PartBlob {
                bbox: b,
                ..Default::default()
            });
        }
        let mut grid = BlobGrid::new(10, (0, 0), (500, 400));
        f.set_grid_scale(10, 300);
        // Classify first: the column must be a left-tab candidate.
        f.insert_blobs_to_grid(&mut blobs, &mut grid, &[0, 1, 2, 3, 4], true, false);
        f.find_tab_boxes(&mut blobs, &grid, 20, K_ALIGNED_FRACTION);
        assert_eq!(
            f.left_tab_boxes,
            vec![0, 1, 2, 3, 4],
            "all five are candidates"
        );

        // The search itself must build the line through the shared left edge.
        f.find_all_tab_vectors(&mut blobs, &boxes, &grid, 20);
        assert!(
            !f.vectors.is_empty(),
            "a tab line through the aligned column"
        );
        assert!(f.vectors[0].is_left_tab());
        let v = &f.vectors[0];
        assert_eq!(
            v.x_at_y(v.startpt.1),
            100,
            "the line sits on the shared left edge"
        );

        // And the full driver must run to completion (its evaluation may drop
        // vectors whose gutter analysis is degenerate on this synthetic page).
        f.find_initial_tab_vectors(&mut blobs, &boxes, &mut grid, None, 20, K_ALIGNED_FRACTION);
    }

    #[test]
    fn evaluate_tabs_drops_vectors_with_too_few_boxes() {
        let mut f = TabFind::new((0, 0), (500, 300), (0, 1));
        let boxes = [GridBox {
            left: 100,
            bottom: 0,
            right: 140,
            top: 20,
        }];
        let mut grid = BlobGrid::new(10, (0, 0), (500, 300));
        let idx = grid.insert_box(boxes[0], true, true);
        let blobs = vec![PartBlob {
            bbox: boxes[0],
            ..Default::default()
        }];
        // A single-box tab vector and a separator over the same box.
        let mut tab = TabVector::new(0, 100, TabAlignment::LeftAligned);
        tab.boxes = vec![idx];
        let mut sep = TabVector::new(0, 100, TabAlignment::Separator);
        sep.boxes = vec![idx];
        f.vectors = vec![tab, sep];

        f.evaluate_tabs(&blobs, &grid, &boxes);
        // The evaluated tab drops below the 3-box floor; separators are not
        // evaluated and survive.
        assert_eq!(f.vectors.len(), 1);
        assert!(f.vectors[0].is_separator());
    }

    #[test]
    fn uniquely_vertical_blobs_become_vertical_text() {
        let f = TabFind::new((0, 0), (500, 100), (0, 1));
        let mut blobs = vec![
            PartBlob {
                // Unknown and only vertical → vertical text.
                bbox: GridBox {
                    left: 10,
                    bottom: 10,
                    right: 30,
                    top: 40,
                },
                vert_possible: true,
                ..Default::default()
            },
            PartBlob {
                // Both directions possible → left alone.
                bbox: GridBox {
                    left: 50,
                    bottom: 10,
                    right: 70,
                    top: 40,
                },
                vert_possible: true,
                horz_possible: true,
                ..Default::default()
            },
            PartBlob {
                // A line type sorts below Unknown and is skipped.
                bbox: GridBox {
                    left: 90,
                    bottom: 10,
                    right: 110,
                    top: 40,
                },
                region: BlobRegionType::VLine,
                vert_possible: true,
                ..Default::default()
            },
        ];
        let mut grid = BlobGrid::new(50, (0, 0), (500, 100));
        for b in &blobs {
            grid.insert_box(b.bbox, true, true);
        }
        f.mark_vertical_text(&mut blobs, &grid);
        assert_eq!(blobs[0].region, BlobRegionType::VertText);
        assert_eq!(blobs[1].region, BlobRegionType::Unknown);
        assert_eq!(blobs[2].region, BlobRegionType::VLine);
    }
}

/// Branches of the size-comparison pair that had no test: the factor
/// boundaries, which are strict, and how the two tests nest.
#[cfg(test)]
mod branch_tests {
    use super::*;

    /// Both tests are strict: exactly twice (or five times) apart is not
    /// different, and they are symmetric in their arguments.
    #[test]
    fn the_size_tests_are_strict_and_symmetric() {
        assert!(different_sizes(3, 1), "three is more than twice one");
        assert!(!different_sizes(2, 1), "exactly twice is not different");
        assert!(!different_sizes(1, 1));
        assert!(!different_sizes(0, 0));
        assert_eq!(
            different_sizes(1, 3),
            different_sizes(3, 1),
            "argument order does not matter"
        );

        assert!(
            very_different_sizes(6, 1),
            "six is more than five times one"
        );
        assert!(!very_different_sizes(5, 1), "exactly five times is not");
        assert_eq!(
            very_different_sizes(1, 6),
            very_different_sizes(6, 1),
            "argument order does not matter"
        );
    }

    /// Anything very different is different, and the converse does not hold.
    #[test]
    fn the_two_tests_nest() {
        for (a, b) in [(1, 6), (6, 1), (10, 51), (51, 10), (3, 30), (30, 3)] {
            assert!(
                different_sizes(a, b),
                "{a} and {b} are very different, so they are different"
            );
        }
        // A factor between 2 and 5 is different without being very different.
        assert!(different_sizes(3, 1) && !very_different_sizes(3, 1));
        assert!(different_sizes(1, 4) && !very_different_sizes(1, 4));
    }
}
