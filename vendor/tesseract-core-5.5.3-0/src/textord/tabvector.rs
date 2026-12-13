//! Port of textord/tabvector.{h,cpp}: the tab-stop / rule-line vector.
//!
//! A `TabVector` is a (usually vertical) line segment fitted through the
//! aligned edges of a set of blobs, used as a column separator or tab stop.
//! This module ports the geometry and bookkeeping — fitting, evaluation,
//! merging and partner constraints — method for method.
//!
//! Coordinates are Tesseract's (y up); `startpt` is the bottom, `endpt` the
//! top.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::detlinefit::DetLineFit;
use crate::ccutil::statistics::Stats;
use crate::textord::blobgrid::{BlobGrid, GridBox, GridSearch};

/// tabvector.cpp:40 — max sort-key distance between vectors that may merge.
const K_SIMILAR_VECTOR_DIST: i32 = 10;
/// tabvector.cpp:43 — the same limit for ragged tabs.
const K_SIMILAR_RAGGED_DIST: i32 = 50;
/// tabvector.cpp:36 — multiple of the mean height for a plain gutter.
const K_GUTTER_MULTIPLE: i32 = 4;
/// tabvector.cpp:38 — gutter/neighbour-gap ratio for a good box.
const K_GUTTER_TO_NEIGHBOUR_RATIO: i32 = 3;
/// tabvector.cpp:45 — largest vertical gap to fill between good boxes.
const K_MAX_FILLIN_MULTIPLE: f64 = 11.0;
/// tabvector.cpp:47 — acceptable fraction of the median gutter.
const K_MIN_GUTTER_FRACTION: f64 = 0.5;
/// tabvector.cpp:49 — reciprocal of the line count in the gutter limit.
const K_LINE_COUNT_RECIPROCAL: f64 = 4.0;
/// tabvector.cpp:51 — extra gutter headroom for aligned tabs.
const K_MIN_ALIGNED_GUTTER: f64 = 0.25;
/// tabvector.cpp:53 — extra gutter headroom for ragged tabs.
const K_MIN_RAGGED_GUTTER: f64 = 1.5;

/// `IntCastRounded` (helpers.h) — round half away from zero.
#[inline]
fn int_cast_rounded(v: f64) -> i32 {
    if v < 0.0 {
        (v - 0.5).ceil() as i32
    } else {
        (v + 0.5).floor() as i32
    }
}

/// `TabAlignment` (tabvector.h:40) — keep synced with `kAlignmentNames` in
/// the C++.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabAlignment {
    LeftAligned,
    LeftRagged,
    CenterJustified,
    RightAligned,
    RightRagged,
    #[default]
    Separator,
}

/// `TabVector` — the subset needed before the tab-finding pass.
#[derive(Clone, Debug, Default)]
pub struct TabVector {
    /// The bottom of the tab line.
    pub startpt: (i32, i32),
    /// The top of the tab line.
    pub endpt: (i32, i32),
    /// Maximum possible extension at the bottom (for line fitting).
    pub extended_ymin: i32,
    /// Maximum possible extension at the top.
    pub extended_ymax: i32,
    /// The projection of the vector on the page vertical (x for vertical
    /// vectors), used for sorting.
    pub sort_key: i32,
    /// Average "width" of the gutter/space this vector bounds.
    pub mean_width: i32,
    pub alignment: TabAlignment,
    /// True when this is a vertical line (a horizontal tab separator).
    pub vertical: bool,
    /// True when a horizontal rule crosses this vector.
    pub intersects_other_lines: bool,
    /// Set when the blob list changed and the line must be refitted.
    pub needs_refit: bool,
    /// `needs_evaluation_` — the line changed, so `Evaluate` must rerun.
    pub needs_evaluation: bool,
    pub obsolete: bool,
    pub mergeable: bool,
    /// Index of a partner vector (ragged tabs pair up), if any.
    pub partner: Option<usize>,
    /// Indices of the blobs supporting this vector, sorted by box top
    /// (`ExtendToBox` keeps that order).
    pub boxes: Vec<usize>,
    /// Reference count for `mean_width`.
    pub width_count: i32,
    pub normed_width: i32,
    /// `percent_score_`: the fraction of the vector covered by good boxes.
    pub percent_score: i32,
    /// `top_constraints_`/`bottom_constraints_` — the constraint list the
    /// vector's top (or bottom) end belongs to, as an index into the store the
    /// C++ keeps as a cooperatively owned list.
    pub top_constraints: Option<usize>,
    pub bottom_constraints: Option<usize>,
}

/// `TabConstraint` (tabvector.h:67): a `[y_min, y_max]` range for the top or
/// bottom end of a TabVector. The C++ keeps these in reference-counted lists
/// cooperatively owned by the vectors; the port keeps the lists in a store, so
/// a "list" is an index and two lists are the same when the indices match,
/// exactly as the C++ compares pointers.
#[derive(Clone, Copy, Debug)]
pub struct TabConstraint {
    /// The vector this constraint constrains.
    pub vector: usize,
    /// True for the vector's top end, false for its bottom.
    pub is_top: bool,
    pub y_min: i32,
    pub y_max: i32,
}

/// The C++'s `TabConstraint_LIST`.
pub type TabConstraintList = Vec<TabConstraint>;

/// The store owning every constraint list (the C++'s shared lists).
pub type ConstraintStore = Vec<TabConstraintList>;

/// `TabConstraint::CreateConstraint` (tabvector.cpp:63): make a constraint for
/// the vector's top or bottom and start a list holding it. Returns the list.
pub fn create_constraint(
    vectors: &mut [TabVector],
    store: &mut ConstraintStore,
    idx: usize,
    is_top: bool,
) -> usize {
    let v = &vectors[idx];
    let constraint = if is_top {
        TabConstraint {
            vector: idx,
            is_top,
            y_min: v.endpt.1,
            y_max: v.extended_ymax,
        }
    } else {
        TabConstraint {
            vector: idx,
            is_top,
            y_min: v.extended_ymin,
            y_max: v.startpt.1,
        }
    };
    store.push(vec![constraint]);
    let list = store.len() - 1;
    if is_top {
        vectors[idx].top_constraints = Some(list);
    } else {
        vectors[idx].bottom_constraints = Some(list);
    }
    list
}

/// `TabConstraint::GetConstraints` (tabvector.cpp:153): the max of the mins and
/// the min of the maxes over a list.
pub fn get_constraints(store: &ConstraintStore, list: usize) -> (i32, i32) {
    let mut y_min = -i32::MAX;
    let mut y_max = i32::MAX;
    for c in &store[list] {
        y_min = y_min.max(c.y_min);
        y_max = y_max.min(c.y_max);
    }
    (y_min, y_max)
}

/// `TabConstraint::CompatibleConstraints` (tabvector.cpp:76): two different
/// lists are compatible when their combined range is not empty.
pub fn compatible_constraints(store: &ConstraintStore, list1: usize, list2: usize) -> bool {
    if list1 == list2 {
        return false;
    }
    let (mut y_min, mut y_max) = get_constraints(store, list1);
    let (y_min2, y_max2) = get_constraints(store, list2);
    y_min = y_min.max(y_min2);
    y_max = y_max.min(y_max2);
    y_max >= y_min
}

/// `TabConstraint::MergeConstraints` (tabvector.cpp:95): move every constraint
/// of the second list onto the first and empty the second.
pub fn merge_constraints(
    vectors: &mut [TabVector],
    store: &mut ConstraintStore,
    list1: usize,
    list2: usize,
) {
    if list1 == list2 {
        return;
    }
    for c in store[list2].clone() {
        // The vectors of the merged constraints now belong to list1.
        if c.is_top {
            vectors[c.vector].top_constraints = Some(list1);
        } else {
            vectors[c.vector].bottom_constraints = Some(list1);
        }
    }
    let moved = store[list2].clone();
    store[list1].extend(moved);
    store[list2].clear();
}

/// `TabConstraint::ApplyConstraints` (tabvector.cpp:122): set every top and
/// bottom to the mean of the constrained range and clear the constraints.
pub fn apply_constraint_list(vectors: &mut [TabVector], store: &mut ConstraintStore, list: usize) {
    let (y_min, y_max) = get_constraints(store, list);
    let y = (y_min + y_max) / 2;
    for c in store[list].clone() {
        if c.is_top {
            vectors[c.vector].set_y_end(y);
            vectors[c.vector].top_constraints = None;
        } else {
            vectors[c.vector].set_y_start(y);
            vectors[c.vector].bottom_constraints = None;
        }
    }
    store[list].clear();
}

/// `TabVector::TabVector(const TabVector &src, TabAlignment alignment,
/// const ICOORD &vertical_skew, BLOBNBOX *blob)` (tabvector.cpp:196): a fake
/// ragged vector built from an existing one and a single blob, which the
/// column-width pass creates in place of a separator it cannot extend.
pub fn fake_from(
    src: &TabVector,
    alignment: TabAlignment,
    vertical_skew: (i32, i32),
    blob_box: GridBox,
    box_idx: usize,
) -> TabVector {
    let mut v = TabVector::new(src.extended_ymin, src.extended_ymax, alignment);
    v.needs_refit = true;
    v.needs_evaluation = true;
    if v.is_left_tab() {
        v.startpt = (blob_box.left, blob_box.bottom);
        v.endpt = (blob_box.left, blob_box.top);
    } else {
        v.startpt = (blob_box.right, blob_box.bottom);
        v.endpt = (blob_box.right, blob_box.top);
    }
    v.sort_key = TabVector::sort_key_for(
        vertical_skew,
        (v.startpt.0 + v.endpt.0) / 2,
        (v.startpt.1 + v.endpt.1) / 2,
    );
    v.boxes.push(box_idx);
    v
}

/// `TabVector::Partnerless` (tabvector.h:232): the vector has no partner.
pub fn partnerless(v: &TabVector) -> bool {
    v.partner.is_none()
}

/// `TabVector::FitAndEvaluateIfNeeded` (tabvector.cpp:566): refit the line
/// when the blob list changed, and re-evaluate it when the line changed.
#[allow(clippy::too_many_arguments)]
pub fn fit_and_evaluate_if_needed(
    vector: &mut TabVector,
    vertical: (i32, i32),
    finder: &mut crate::textord::tabfind::TabFind,
    blobs: &[crate::textord::colpartition::PartBlob],
    grid: &BlobGrid,
    all_boxes: &[GridBox],
) {
    if vector.needs_refit {
        vector.fit(vertical, true, all_boxes);
    }
    if vector.needs_evaluation {
        vector.evaluate(vertical, finder, blobs, grid, all_boxes);
    }
}

/// `IsSeparator` or `Partnerless`, as the cleanup pass tests them.
pub fn is_separator_or_partnerless(v: &TabVector) -> bool {
    v.is_separator() || partnerless(v)
}

/// `TabVector::SetupConstraints` (tabvector.cpp:289): the initial constraints,
/// the limits of the vector and its extended ends.
pub fn setup_constraints(vectors: &mut [TabVector], store: &mut ConstraintStore, idx: usize) {
    create_constraint(vectors, store, idx, false);
    create_constraint(vectors, store, idx, true);
}

/// `TabVector::SetupPartnerConstraints` (tabvector.cpp:332): with the given
/// partner, a common bottom and a common top where the constraints allow.
pub fn setup_partner_constraint_with(
    vectors: &mut [TabVector],
    store: &mut ConstraintStore,
    idx: usize,
    partner: usize,
) {
    if let (Some(a), Some(b)) = (
        vectors[idx].bottom_constraints,
        vectors[partner].bottom_constraints,
    ) {
        if compatible_constraints(store, a, b) {
            merge_constraints(vectors, store, a, b);
        }
    }
    if let (Some(a), Some(b)) = (
        vectors[idx].top_constraints,
        vectors[partner].top_constraints,
    ) {
        if compatible_constraints(store, a, b) {
            merge_constraints(vectors, store, a, b);
        }
    }
}

/// `TabVector::SetupPartnerConstraints` (tabvector.cpp:295): with the first
/// and last partner we want a common bottom and top respectively, and
/// across a change of partner the top of one with the bottom of the next.
///
/// The port's TabVector models a single partner, so the run degenerates to
/// that one pair.
pub fn setup_partner_constraints(
    vectors: &mut [TabVector],
    store: &mut ConstraintStore,
    idx: usize,
) {
    let Some(partner) = vectors[idx].partner else {
        return;
    };
    setup_partner_constraint_with(vectors, store, idx, partner);
}

/// `TabVector::ApplyConstraints` (tabvector.cpp:342): use the constraints to
/// modify the top and bottom.
pub fn apply_constraints(vectors: &mut [TabVector], store: &mut ConstraintStore, idx: usize) {
    if let Some(list) = vectors[idx].top_constraints {
        apply_constraint_list(vectors, store, list);
    }
    if let Some(list) = vectors[idx].bottom_constraints {
        apply_constraint_list(vectors, store, list);
    }
}

impl TabVector {
    /// The C++ private constructor `TabVector(extended_ymin, extended_ymax,
    /// alignment, boxes)`; reachable through `FitVector` there.
    pub fn new(extended_ymin: i32, extended_ymax: i32, alignment: TabAlignment) -> Self {
        TabVector {
            extended_ymin,
            extended_ymax,
            alignment,
            boxes: Vec::new(),
            ..Default::default()
        }
    }

    /// The instance `XAtY(y)`: interpolate between the two endpoints, so it
    /// slides an endpoint along the existing line.
    pub fn x_at_y(&self, y: i32) -> i32 {
        let height = self.endpt.1 - self.startpt.1;
        if height != 0 {
            (y - self.startpt.1) * (self.endpt.0 - self.startpt.0) / height + self.startpt.0
        } else {
            self.startpt.0
        }
    }

    /// The static `XAtY(vertical, sort_key, y)`.
    pub fn x_at_y_for(vertical: (i32, i32), sort_key: i32, y: i32) -> i32 {
        if vertical.1 != 0 {
            (vertical.0 * y + sort_key) / vertical.1
        } else {
            sort_key
        }
    }

    /// `SortKey(vertical, x, y)` — `ICOORD(x, y) * vertical`, and `*` is the
    /// CROSS product in points.h (as in DetLineFit), so the key is the
    /// perpendicular offset of the point from the vertical direction: for a
    /// page of horizontal text with vertical (0, 1) the key is x, which is
    /// what orders vertical tab lines left to right.
    pub fn sort_key_for(vertical: (i32, i32), x: i32, y: i32) -> i32 {
        x * vertical.1 - vertical.0 * y
    }

    /// `VOverlap(other)`.
    pub fn v_overlap(&self, other: &TabVector) -> i32 {
        other.endpt.1.min(self.endpt.1) - other.startpt.1.max(self.startpt.1)
    }

    /// `VOverlap(top_y, bottom_y)`.
    pub fn v_overlap_bounds(&self, top_y: i32, bottom_y: i32) -> i32 {
        top_y.min(self.endpt.1) - bottom_y.max(self.startpt.1)
    }

    /// `ExtendedOverlap(top_y, bottom_y)`.
    pub fn extended_overlap(&self, top_y: i32, bottom_y: i32) -> i32 {
        top_y.min(self.extended_ymax) - bottom_y.max(self.extended_ymin)
    }

    pub fn is_left_tab(&self) -> bool {
        matches!(
            self.alignment,
            TabAlignment::LeftAligned | TabAlignment::LeftRagged
        )
    }

    pub fn is_right_tab(&self) -> bool {
        matches!(
            self.alignment,
            TabAlignment::RightAligned | TabAlignment::RightRagged
        )
    }

    pub fn is_separator(&self) -> bool {
        self.alignment == TabAlignment::Separator
    }

    pub fn is_center_tab(&self) -> bool {
        self.alignment == TabAlignment::CenterJustified
    }

    pub fn is_ragged(&self) -> bool {
        matches!(
            self.alignment,
            TabAlignment::LeftRagged | TabAlignment::RightRagged
        )
    }

    /// `IsLeftOf`.
    pub fn is_left_of(&self, other: &TabVector) -> bool {
        self.sort_key < other.sort_key
    }

    pub fn box_count(&self) -> usize {
        self.boxes.len()
    }

    /// `Freeze`: stop the vector from being refitted.
    pub fn freeze(&mut self) {
        self.boxes.clear();
    }

    /// `XYFlip`: swap x and y on both ends.
    pub fn xy_flip(&mut self) {
        std::mem::swap(&mut self.startpt.0, &mut self.startpt.1);
        std::mem::swap(&mut self.endpt.0, &mut self.endpt.1);
    }

    /// `ReflectInYAxis`: mirror in x, flipping left/right alignments.
    pub fn reflect_in_y_axis(&mut self) {
        self.startpt.0 = -self.startpt.0;
        self.endpt.0 = -self.endpt.0;
        self.sort_key = -self.sort_key;
        self.alignment = match self.alignment {
            TabAlignment::LeftAligned => TabAlignment::RightAligned,
            TabAlignment::RightAligned => TabAlignment::LeftAligned,
            TabAlignment::LeftRagged => TabAlignment::RightRagged,
            TabAlignment::RightRagged => TabAlignment::LeftRagged,
            other => other,
        };
    }

    /// `SetYStart`: move the bottom endpoint along the line.
    pub fn set_y_start(&mut self, start_y: i32) {
        self.startpt.0 = self.x_at_y(start_y);
        self.startpt.1 = start_y;
    }

    /// `SetYEnd`: move the top endpoint along the line.
    pub fn set_y_end(&mut self, end_y: i32) {
        self.endpt.0 = self.x_at_y(end_y);
        self.endpt.1 = end_y;
    }

    /// `Rotate`: rotate both ends, flipping start/end when the result would
    /// point downward or backward.
    pub fn rotate(&mut self, rot: (f32, f32)) {
        let rp = |p: (i32, i32)| -> (i32, i32) {
            let x = f64::from(rot.0) * f64::from(p.0) - f64::from(rot.1) * f64::from(p.1);
            let y = f64::from(rot.1) * f64::from(p.0) + f64::from(rot.0) * f64::from(p.1);
            let round = |v: f64| {
                if v < 0.0 {
                    (v - 0.5).ceil() as i32
                } else {
                    (v + 0.5).floor() as i32
                }
            };
            (round(x), round(y))
        };
        self.startpt = rp(self.startpt);
        self.endpt = rp(self.endpt);
        let dx = self.endpt.0 - self.startpt.0;
        let dy = self.endpt.1 - self.startpt.1;
        if (dy < 0 && dy.abs() > dx.abs()) || (dx < 0 && dx.abs() > dy.abs()) {
            std::mem::swap(&mut self.startpt, &mut self.endpt);
        }
    }

    /// `ShallowCopy`: copy the basic attributes only — no boxes, partners
    /// or constraints.
    pub fn shallow_copy(&self) -> TabVector {
        TabVector {
            startpt: self.startpt,
            endpt: self.endpt,
            alignment: self.alignment,
            extended_ymin: self.extended_ymin,
            extended_ymax: self.extended_ymax,
            intersects_other_lines: self.intersects_other_lines,
            ..Default::default()
        }
    }

    /// `ExtendToBox`: add a supporting blob, keeping `boxes` sorted by box
    /// top; adding anything sets `needs_refit`.
    pub fn extend_to_box(&mut self, boxes: &[GridBox], idx: usize) {
        let new_top = boxes[idx].top;
        if self.boxes.is_empty() {
            self.needs_refit = true;
            self.boxes.push(idx);
            return;
        }
        // Mirror the C++ walk: advance while the current box's top is not
        // above the new box's, checking for the blob as we go.
        let mut i = 0usize;
        loop {
            let blob = self.boxes[i];
            if blob == idx {
                return; // We have it already.
            }
            if i + 1 < self.boxes.len() && boxes[blob].top <= new_top {
                i += 1;
                continue;
            }
            if boxes[blob].top >= new_top {
                self.needs_refit = true;
                self.boxes.insert(i, idx);
                return;
            }
            break;
        }
        self.needs_refit = true;
        self.boxes.push(idx);
    }

    /// `Fit` (tabvector.cpp:783): fit the line through the stored boxes'
    /// aligned edges, then set the sort key, mean width and endpoints.
    /// Returns false when the vector degenerates (zero height).
    pub fn fit(&mut self, vertical: (i32, i32), force_parallel: bool, boxes: &[GridBox]) -> bool {
        self.needs_refit = false;
        let mut vertical = vertical;
        if self.boxes.is_empty() {
            // Don't refit something with no boxes; when forcing parallel we
            // only need the sort key.
            if !force_parallel {
                return false;
            }
            let mid = (
                (self.startpt.0 + self.endpt.0) / 2,
                (self.startpt.1 + self.endpt.1) / 2,
            );
            self.sort_key = TabVector::sort_key_for(vertical, mid.0, mid.1);
            return self.startpt.1 != self.endpt.1;
        }
        if !force_parallel && !self.is_ragged() {
            // Use a fitted line as the vertical.
            let mut linepoints = DetLineFit::new();
            let last = self.boxes.len() - 1;
            for (i, &bi) in self.boxes.iter().enumerate() {
                let b = boxes[bi];
                let x1 = if self.is_right_tab() { b.right } else { b.left };
                linepoints.add((x1, b.bottom));
                if i == last {
                    linepoints.add((x1, b.top));
                }
            }
            let ((sx, sy), (ex, ey), _err) = linepoints.fit(0, 0);
            self.startpt = (sx, sy);
            self.endpt = (ex, ey);
            if self.startpt.1 != self.endpt.1 {
                vertical = (self.endpt.0 - self.startpt.0, self.endpt.1 - self.startpt.1);
            }
        }
        let mut start_y = self.startpt.1;
        let mut end_y = self.endpt.1;
        // Choose a line parallel to the vertical with every box on the
        // correct side of it.
        self.sort_key = if self.is_left_tab() {
            i32::MAX
        } else {
            i32::MIN
        };
        let mut mean_width = 0i32;
        let mut width_count = 0i32;
        let last = self.boxes.len() - 1;
        for (i, &bi) in self.boxes.iter().enumerate() {
            let b = boxes[bi];
            mean_width += b.width();
            width_count += 1;
            let x1 = if self.is_right_tab() { b.right } else { b.left };
            // Test both the bottom and the top: one is more extreme
            // depending on the skew direction.
            let key = TabVector::sort_key_for(vertical, x1, b.bottom);
            if self.is_left_tab() == (key < self.sort_key) {
                self.sort_key = key;
                self.startpt = (x1, b.bottom);
            }
            let key = TabVector::sort_key_for(vertical, x1, b.top);
            if self.is_left_tab() == (key < self.sort_key) {
                self.sort_key = key;
                self.startpt = (x1, b.top);
            }
            if i == 0 {
                start_y = b.bottom;
            }
            if i == last {
                end_y = b.top;
            }
        }
        if width_count > 0 {
            mean_width = (mean_width + width_count - 1) / width_count;
        }
        self.mean_width = mean_width;
        self.width_count = width_count;
        self.endpt = (self.startpt.0 + vertical.0, self.startpt.1 + vertical.1);
        self.needs_evaluation = true;
        if start_y != end_y {
            // Extend the ends to include the first and last boxes fully.
            self.startpt.0 = TabVector::x_at_y_for(vertical, self.sort_key, start_y);
            self.startpt.1 = start_y;
            self.endpt.0 = TabVector::x_at_y_for(vertical, self.sort_key, end_y);
            self.endpt.1 = end_y;
            return true;
        }
        false
    }

    /// `Evaluate` (tabvector.cpp:581): keep only boxes whose inside
    /// neighbour is nearer than half the outside gap, then require the
    /// gutter to be a reasonable fraction of the median gutter. Sets
    /// `percent_score` and drops the vector's boxes when it fails the final
    /// gutter test.
    pub fn evaluate(
        &mut self,
        vertical: (i32, i32),
        finder: &mut crate::textord::tabfind::TabFind,
        blobs: &[crate::textord::colpartition::PartBlob],
        grid: &BlobGrid,
        all_boxes: &[GridBox],
    ) {
        self.needs_evaluation = false;
        let length = self.endpt.1 - self.startpt.1;
        if length == 0 || self.boxes.is_empty() {
            self.percent_score = 0;
            return;
        }
        // Mean box height.
        let mut mean_height = 0i32;
        let mut height_count = 0i32;
        for &bi in &self.boxes {
            mean_height += all_boxes[bi].height();
            height_count += 1;
        }
        if height_count > 0 {
            mean_height /= height_count;
        }
        // Ragged edges face the tougher test: the gap must be within the
        // height of the blob.
        let max_gutter = if self.is_ragged() {
            K_GUTTER_TO_NEIGHBOUR_RATIO * mean_height
        } else {
            K_GUTTER_MULTIPLE * mean_height
        };
        let mut gutters = Stats::new(0, max_gutter.max(1));

        let mut num_deleted_boxes = 0i32;
        let mut text_on_image = false;
        let mut good_length = 0i32;
        let mut prev_good_box: Option<GridBox> = None;
        let mut kept: Vec<usize> = Vec::new();
        // Snapshot the box list: the loop mutates self via set_y_start.
        let box_list = self.boxes.clone();
        for &bi in &box_list {
            let b = all_boxes[bi];
            let mid_y = (b.top + b.bottom) / 2;
            let left = self.is_left_tab();
            let tab_x = self.x_at_y(mid_y);
            let (gutter_width, neighbour_gap) =
                finder.gutter_width_and_neighbour_gap(blobs, grid, tab_x, max_gutter, left, bi);
            if neighbour_gap * K_GUTTER_TO_NEIGHBOUR_RATIO <= gutter_width {
                // A good box contributes its height.
                good_length += b.top - b.bottom;
                gutters.add(gutter_width, 1);
                if let Some(prev) = prev_good_box {
                    // Two good boxes also contribute their (bounded) gap.
                    let vertical_gap = b.bottom - prev.top;
                    let size1 = f64::from(prev.area().max(0)).sqrt();
                    let size2 = f64::from(b.area().max(0)).sqrt();
                    if f64::from(vertical_gap) < K_MAX_FILLIN_MULTIPLE * size1.min(size2) {
                        good_length += vertical_gap;
                    }
                } else {
                    // Adjust the start to the first good box.
                    self.set_y_start(b.bottom);
                }
                prev_good_box = Some(b);
                if blobs[bi].flow == crate::textord::colpartition::BlobTextFlowType::TextOnImage {
                    text_on_image = true;
                }
                kept.push(bi);
            } else {
                num_deleted_boxes += 1; // not good: drop it
            }
        }
        self.boxes = kept;

        let mut search_top = self.endpt.1;
        let mut search_bottom = self.startpt.1;
        let median_gutter = int_cast_rounded(gutters.median());
        if gutters.get_total() > 0 {
            // Second pass: the gutter must be a reasonable fraction of the
            // median gutter, which filters coincidental gaps at the ends.
            let mut kept2: Vec<usize> = Vec::new();
            let box_list = self.boxes.clone();
            for &bi in &box_list {
                let b = all_boxes[bi];
                let mid_y = (b.top + b.bottom) / 2;
                let left = self.is_left_tab();
                let tab_x = self.x_at_y(mid_y);
                let (gutter_width, _gap) =
                    finder.gutter_width_and_neighbour_gap(blobs, grid, tab_x, max_gutter, left, bi);
                if f64::from(gutter_width) >= f64::from(median_gutter) * K_MIN_GUTTER_FRACTION {
                    if prev_good_box.is_none() || kept2.is_empty() {
                        self.set_y_start(b.bottom);
                        search_bottom = b.top;
                    }
                    prev_good_box = Some(b);
                    search_top = b.bottom;
                    kept2.push(bi);
                } else {
                    num_deleted_boxes += 1;
                }
            }
            self.boxes = kept2;
        }

        if let Some(last_good) = prev_good_box {
            self.set_y_end(last_good.top);
            // Percentage of the vector occupied by good boxes.
            let length = self.endpt.1 - self.startpt.1;
            self.percent_score = if length != 0 {
                100 * good_length / length
            } else {
                0
            };
            if num_deleted_boxes > 0 {
                // FitAndEvaluateIfNeeded.
                self.needs_refit = true;
                if self.needs_refit {
                    self.fit(vertical, true, all_boxes);
                }
                if self.needs_evaluation {
                    self.evaluate(vertical, finder, blobs, grid, all_boxes);
                }
                if self.boxes.is_empty() {
                    return;
                }
            }
            if search_bottom > search_top {
                search_bottom = self.startpt.1;
                search_top = self.endpt.1;
            }
            let mut min_gutter_width = K_LINE_COUNT_RECIPROCAL / self.boxes.len().max(1) as f64;
            min_gutter_width += if self.is_ragged() {
                K_MIN_RAGGED_GUTTER
            } else {
                K_MIN_ALIGNED_GUTTER
            };
            min_gutter_width *= f64::from(mean_height);
            let mut max_gutter_width = int_cast_rounded(min_gutter_width) + 1;
            if median_gutter > max_gutter_width {
                max_gutter_width = median_gutter;
            }
            let (gutter_width, _shift) = finder.gutter_width(
                blobs,
                grid,
                search_bottom,
                search_top,
                self,
                text_on_image,
                max_gutter_width,
            );
            if f64::from(gutter_width) < min_gutter_width {
                self.freeze();
                self.percent_score = 0;
            }
        } else {
            // No good boxes left: score is 0.
            self.percent_score = 0;
        }
    }

    /// `TabVector::FitVector` (tabvector.cpp:176) — the static factory:
    /// build a vector over `good_points`, fit it, and fold its direction
    /// into the running vertical estimate. Returns None when the fit fails.
    #[allow(clippy::too_many_arguments)]
    pub fn fit_vector(
        alignment: TabAlignment,
        vertical: (i32, i32),
        extended_start_y: i32,
        extended_end_y: i32,
        good_points: &[usize],
        vertical_x: &mut i32,
        vertical_y: &mut i32,
        boxes: &[GridBox],
    ) -> Option<TabVector> {
        let mut vector = TabVector::new(extended_start_y, extended_end_y, alignment);
        vector.boxes = good_points.to_vec();
        if !vector.fit(vertical, false, boxes) {
            return None;
        }
        if !vector.is_ragged() {
            // Aligned vectors contribute their direction to the skew estimate.
            let v = (
                vector.endpt.0 - vector.startpt.0,
                vector.endpt.1 - vector.startpt.1,
            );
            let weight = vector.box_count() as i32;
            *vertical_x += v.0 * weight;
            *vertical_y += v.1 * weight;
        }
        Some(vector)
    }

    /// `SortVectorsByKey`.
    pub fn sort_vectors_by_key(a: &TabVector, b: &TabVector) -> std::cmp::Ordering {
        a.sort_key.cmp(&b.sort_key)
    }

    /// `SimilarTo`: same side, overlapping, and close enough to merge — with
    /// the extra grid test for ragged tabs.
    pub fn similar_to(
        &self,
        vertical: (i32, i32),
        other: &TabVector,
        grid: Option<&BlobGrid>,
    ) -> bool {
        if !((self.is_right_tab() && other.is_right_tab())
            || (self.is_left_tab() && other.is_left_tab()))
        {
            return false;
        }
        // If they don't overlap even in extensions, there is no chance.
        if self.extended_overlap(other.extended_ymax, other.extended_ymin) < 0 {
            return false;
        }
        // A fast approximation to the scale factor of the sort key.
        let mut v_scale = vertical.1.abs();
        if v_scale == 0 {
            v_scale = 1;
        }
        if self.sort_key + K_SIMILAR_VECTOR_DIST * v_scale >= other.sort_key
            && self.sort_key - K_SIMILAR_VECTOR_DIST * v_scale <= other.sort_key
        {
            return true;
        }
        // Ragged tabs get a bigger threshold.
        if !self.is_ragged()
            || !other.is_ragged()
            || self.sort_key + K_SIMILAR_RAGGED_DIST * v_scale < other.sort_key
            || self.sort_key - K_SIMILAR_RAGGED_DIST * v_scale > other.sort_key
        {
            return false;
        }
        let Some(grid) = grid else {
            return true; // There is nothing else to test.
        };
        // Merge only if the band between the two vectors is clear.
        let mover = if self.is_right_tab() && self.sort_key < other.sort_key {
            self
        } else {
            other
        };
        let top_y = mover.endpt.1;
        let bottom_y = mover.startpt.1;
        let left0 = mover.x_at_y(top_y).min(mover.x_at_y(bottom_y));
        let right0 = mover.x_at_y(top_y).max(mover.x_at_y(bottom_y));
        let shift = (self.sort_key - other.sort_key).abs() / v_scale;
        let (left, right) = if self.is_right_tab() {
            (left0, right0 + shift)
        } else {
            (left0 - shift, right0)
        };
        let mut search = GridSearch::new(grid);
        search.start_vertical_search(left, right, top_y);
        while let Some(idx) = search.next_vertical_search(true) {
            let b = grid.box_at(idx);
            if b.top > bottom_y {
                return true; // Nothing found.
            }
            if b.bottom < top_y {
                continue; // Doesn't overlap.
            }
            let left_at0 = self.x_at_y(b.bottom);
            let (left_at, right_at) = if self.is_right_tab() {
                (left_at0, left_at0 + shift)
            } else {
                (left_at0 - shift, left_at0)
            };
            if right_at.min(b.right) > left_at.max(b.left) {
                return false;
            }
        }
        true // Nothing found.
    }

    /// `MergeWith`: take over the other vector's extent, alignment (if
    /// ragged) and boxes, merging the two bottom-sorted box lists.
    ///
    /// The C++ ends with `Fit(vertical, true)` to refit the line; that refit
    /// arrives with the fitting pass, so the line geometry is left as-is.
    pub fn merge_with(&mut self, vertical: (i32, i32), other: &TabVector, boxes: &[GridBox]) {
        self.extended_ymin = self.extended_ymin.min(other.extended_ymin);
        self.extended_ymax = self.extended_ymax.max(other.extended_ymax);
        if other.is_ragged() {
            self.alignment = other.alignment;
        }
        let mut merged = self.boxes.clone();
        for &idx2 in &other.boxes {
            let b2 = boxes[idx2].bottom;
            // Insert before the first element at/after b2's bottom; skip if
            // that element is already the same box.
            let pos = merged.partition_point(|&e| boxes[e].bottom < b2);
            if pos < merged.len() && merged[pos] == idx2 {
                continue;
            }
            merged.insert(pos, idx2);
        }
        self.boxes = merged;
        self.needs_refit = true;
        // The C++ refits the merged line parallel to the page vertical.
        self.fit(vertical, true, boxes);
    }

    /// `MergeSimilarTabVectors`: merge every pair of similar vectors, the
    /// forward one absorbing the earlier one (which is removed).
    ///
    /// Mirrors the C++ cursor behaviour: after a merge the outer walk
    /// advances past the absorbed entry.
    pub fn merge_similar_tab_vectors(
        vertical: (i32, i32),
        vectors: &mut Vec<TabVector>,
        grid: &BlobGrid,
        boxes: &[GridBox],
    ) {
        let mut i1 = 0usize;
        while i1 < vectors.len() {
            let mut merged = false;
            let mut i2 = i1 + 1;
            while i2 < vectors.len() {
                if vectors[i2].similar_to(vertical, &vectors[i1], Some(grid)) {
                    let v1 = vectors[i1].clone();
                    vectors[i2].merge_with(vertical, &v1, boxes);
                    vectors.remove(i1);
                    merged = true;
                    break;
                }
                i2 += 1;
            }
            // The C++ iterator lands on the next element and the for-loop
            // advances once more, so a merge also steps forward.
            i1 += 1;
            let _ = merged;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertical_vec(x: i32, y0: i32, y1: i32) -> TabVector {
        let mut v = TabVector::new(0, 1000, TabAlignment::Separator);
        v.startpt = (x, y0);
        v.endpt = (x, y1);
        v.sort_key = x;
        v.vertical = true;
        v
    }

    #[test]
    fn x_at_y_walks_the_line() {
        let mut v = TabVector::new(0, 100, TabAlignment::Separator);
        v.startpt = (10, 0);
        v.endpt = (30, 100);
        assert_eq!(v.x_at_y(0), 10);
        assert_eq!(v.x_at_y(50), 20);
        assert_eq!(v.x_at_y(100), 30);
        // Degenerate (zero-height) vectors return the start x.
        let mut flat = TabVector::new(0, 0, TabAlignment::Separator);
        flat.startpt = (7, 5);
        flat.endpt = (9, 5);
        assert_eq!(flat.x_at_y(5), 7);
    }

    #[test]
    fn static_keys_are_the_cross_product_with_the_vertical() {
        // For horizontal text the page vertical is (0, 1), so the key is the
        // x of the point: it orders vertical tab lines left to right.
        assert_eq!(TabVector::sort_key_for((0, 1), 42, 99), 42);
        // With the vertical (1, 0) the key is -y.
        assert_eq!(TabVector::sort_key_for((1, 0), 42, 99), -99);
        // A skewed vertical mixes the two.
        assert_eq!(TabVector::sort_key_for((1, 2), 10, 3), 10 * 2 - 3);
        // XAtY resolves the line: x = (vertical.x * y + key) / vertical.y,
        // and degenerates to the key when the vertical has no y component.
        assert_eq!(TabVector::x_at_y_for((0, 1), 42, 99), 42);
        assert_eq!(TabVector::x_at_y_for((1, 2), 100, 10), (10 + 100) / 2);
        assert_eq!(TabVector::x_at_y_for((1, 0), 42, 99), 42);
    }

    #[test]
    fn overlaps_use_the_endpoints_and_the_extended_bounds() {
        let a = vertical_vec(10, 0, 100);
        let b = vertical_vec(20, 50, 150);
        assert_eq!(a.v_overlap(&b), 50); // 50..100
        assert_eq!(a.v_overlap_bounds(120, 90), 10);
        let mut c = vertical_vec(10, 0, 100);
        c.extended_ymin = -50;
        c.extended_ymax = 200;
        assert_eq!(c.extended_overlap(150, -20), 170);
    }

    #[test]
    fn alignment_predicates_and_ordering() {
        let mut v = vertical_vec(10, 0, 100);
        v.alignment = TabAlignment::LeftAligned;
        assert!(v.is_left_tab() && !v.is_right_tab() && !v.is_ragged());
        v.alignment = TabAlignment::RightRagged;
        assert!(v.is_right_tab() && v.is_ragged());
        v.alignment = TabAlignment::CenterJustified;
        assert!(v.is_center_tab());
        v.alignment = TabAlignment::Separator;
        assert!(v.is_separator());

        let left = vertical_vec(10, 0, 10);
        let right = vertical_vec(20, 0, 10);
        assert!(left.is_left_of(&right));
        assert!(!right.is_left_of(&left));
    }

    #[test]
    fn reflection_and_flip() {
        let mut v = vertical_vec(30, 10, 200);
        v.alignment = TabAlignment::LeftRagged;
        v.reflect_in_y_axis();
        assert_eq!(v.startpt, (-30, 10));
        assert_eq!(v.endpt, (-30, 200));
        assert_eq!(v.sort_key, -30);
        assert_eq!(v.alignment, TabAlignment::RightRagged);

        let mut w = vertical_vec(0, 0, 0);
        w.startpt = (1, 2);
        w.endpt = (3, 4);
        w.xy_flip();
        assert_eq!(w.startpt, (2, 1));
        assert_eq!(w.endpt, (4, 3));
    }

    #[test]
    fn set_y_start_and_end_slide_along_the_line() {
        let mut v = TabVector::new(0, 300, TabAlignment::Separator);
        v.startpt = (10, 0);
        v.endpt = (10, 300);
        v.set_y_start(100);
        assert_eq!(v.startpt, (10, 100));
        v.set_y_end(200);
        assert_eq!(v.endpt, (10, 200));
    }

    #[test]
    fn extend_to_box_keeps_boxes_sorted_by_top_and_refits() {
        let boxes = [
            GridBox {
                left: 0,
                bottom: 0,
                right: 10,
                top: 10,
            },
            GridBox {
                left: 0,
                bottom: 20,
                right: 10,
                top: 30,
            },
            GridBox {
                left: 0,
                bottom: 40,
                right: 10,
                top: 50,
            },
        ];
        let mut v = TabVector::new(0, 100, TabAlignment::Separator);
        v.extend_to_box(&boxes, 1); // top 30
        v.needs_refit = false;
        v.extend_to_box(&boxes, 0); // top 10 → before
        v.extend_to_box(&boxes, 2); // top 50 → after
        assert_eq!(v.boxes, vec![0, 1, 2]);
        assert!(v.needs_refit);
        // Adding the same blob again is a no-op.
        v.needs_refit = false;
        v.extend_to_box(&boxes, 1);
        assert_eq!(v.boxes, vec![0, 1, 2]);
        assert!(!v.needs_refit);
    }

    #[test]
    fn shallow_copy_drops_boxes_and_partners() {
        let mut v = vertical_vec(10, 0, 100);
        v.boxes = vec![1, 2];
        v.partner = Some(7);
        let c = v.shallow_copy();
        assert_eq!(c.startpt, v.startpt);
        assert_eq!(c.endpt, v.endpt);
        assert_eq!(c.alignment, v.alignment);
        assert!(c.boxes.is_empty());
        assert_eq!(c.partner, None);
    }

    #[test]
    fn freeze_clears_the_supporting_boxes() {
        let mut v = vertical_vec(10, 0, 100);
        v.boxes = vec![0, 1, 2];
        v.freeze();
        assert_eq!(v.box_count(), 0);
    }

    #[test]
    fn fit_parallel_sets_the_key_extent_and_mean_width() {
        let boxes = [
            GridBox {
                left: 100,
                bottom: 0,
                right: 140,
                top: 20,
            },
            GridBox {
                left: 100,
                bottom: 40,
                right: 150,
                top: 60,
            },
            GridBox {
                left: 100,
                bottom: 80,
                right: 130,
                top: 100,
            },
        ];
        let mut v = TabVector::new(0, 200, TabAlignment::LeftAligned);
        v.boxes = vec![0, 1, 2];
        assert!(v.fit((0, 1), true, &boxes));
        // With vertical (0,1) the sort key is the extreme left edge.
        assert_eq!(v.sort_key, 100);
        // The ends span the first box's bottom to the last box's top.
        assert_eq!(v.startpt, (100, 0));
        assert_eq!(v.endpt, (100, 100));
        // mean_width = (40 + 50 + 30 + count - 1) / count = 40
        assert_eq!(v.mean_width, 40);
        assert!(v.needs_evaluation);
    }

    #[test]
    fn fit_without_boxes_needs_force_parallel() {
        let boxes: [GridBox; 0] = [];
        let mut v = TabVector::new(0, 200, TabAlignment::LeftAligned);
        v.startpt = (10, 0);
        v.endpt = (12, 100);
        assert!(!v.fit((0, 1), false, &boxes));
        assert!(v.fit((0, 1), true, &boxes));
        // Forced: the key is the midpoint's projection (its x here).
        assert_eq!(v.sort_key, 11);
    }

    #[test]
    fn rotate_flips_a_downward_vector() {
        // Rotating (0,10)-(0,0) by 180° gives (0,-10)-(0,0): the vector now
        // points down, so start/end swap to keep start below end.
        let mut v = TabVector::new(0, 0, TabAlignment::Separator);
        v.startpt = (0, 10);
        v.endpt = (0, 0);
        v.rotate((-1.0, 0.0));
        assert!(
            v.startpt.1 <= v.endpt.1,
            "start {:?} must be below end {:?}",
            v.startpt,
            v.endpt
        );
    }

    // ---------------------------------------------------------------------
    // Upstream `unittest/tabvector_test.cc` (`TabVectorTest`), ported. Its
    // `MakeSimpleTabVector(x1, y1, x2, y2)` is the helper below; the port's
    // `startpt`/`endpt` are plain tuples, so the setters are assignments.
    // ---------------------------------------------------------------------

    fn simple_tab_vector(x1: i32, y1: i32, x2: i32, y2: i32) -> TabVector {
        let mut v = TabVector::new(0, 0, TabAlignment::Separator);
        v.startpt = (x1, y1);
        v.endpt = (x2, y2);
        v
    }

    /// `TEST_F(TabVectorTest, SetStartEndPointsMatch)`.
    #[test]
    fn upstream_set_start_end_points_match() {
        let mut v = TabVector::new(0, 0, TabAlignment::Separator);
        let start = (51, 65);
        let end = (7568, 234);
        v.startpt = start;
        assert_eq!(v.startpt.0, start.0);
        assert_eq!(v.startpt.1, start.1);
        v.endpt = end;
        assert_eq!(v.endpt.0, end.0);
        assert_eq!(v.endpt.1, end.1);
    }

    /// `TEST_F(TabVectorTest, XAtY45DegreeSlopeInRangeExact)`.
    #[test]
    fn upstream_x_at_y_45_degree_slope_in_range_exact() {
        let v = simple_tab_vector(0, 0, 100, 100);
        for y in 0..=100 {
            assert_eq!(v.x_at_y(y), y);
        }
    }

    /// `TEST_F(TabVectorTest, XAtYVerticalInRangeExact)`.
    #[test]
    fn upstream_x_at_y_vertical_in_range_exact() {
        let x = 120;
        let v = simple_tab_vector(x, 0, x, 100);
        for y in 0..=100 {
            assert_eq!(v.x_at_y(y), x);
        }
    }

    /// `TEST_F(TabVectorTest, XAtYHorizontal)` — a zero-height vector is
    /// degenerate, and the upstream pins the C++'s "return the start x" answer.
    #[test]
    fn upstream_x_at_y_horizontal() {
        let y = 76;
        let v = simple_tab_vector(0, y, 100, y);
        assert_eq!(v.x_at_y(y), 0);
        assert_eq!(v.x_at_y(10), 0);
    }

    /// `TEST_F(TabVectorTest, XAtYRoundingSimple)` — the integer division
    /// truncates, so the midpoint rounds down.
    #[test]
    fn upstream_x_at_y_rounding_simple() {
        let v = simple_tab_vector(0, 0, 2, 10000);
        assert_eq!(v.x_at_y(1), 0);
        assert_eq!(v.x_at_y(4999), 0);
        assert_eq!(v.x_at_y(5001), 1);
        assert_eq!(v.x_at_y(9999), 1);
    }

    /// `TEST_F(TabVectorTest, XAtYLargeNumbers)` — a 800 DPI page-like vector.
    #[test]
    fn upstream_x_at_y_large_numbers() {
        let v = simple_tab_vector(7804, 504, 7968, 11768);
        assert_eq!(v.x_at_y(6136), 7886);
    }

    /// `TEST_F(TabVectorTest, XAtYHorizontalInRangeExact)`.
    #[test]
    fn upstream_x_at_y_horizontal_in_range_exact() {
        let y = 120;
        let v = simple_tab_vector(50, y, 150, y);
        assert_eq!(v.x_at_y(y), 50);
    }

    /// `TEST_F(TabVectorTest, VOverlapInRangeSimple)` — `VOverlap(top, bottom)`
    /// is the port's `v_overlap_bounds`.
    #[test]
    fn upstream_v_overlap_in_range_simple() {
        let v = simple_tab_vector(0, 0, 100, 100);
        assert_eq!(v.v_overlap_bounds(90, 10), 80);
        assert_eq!(v.v_overlap_bounds(100, 0), 100);
    }

    /// `TEST_F(TabVectorTest, VOverlapOutOfRange)` — a request wider than the
    /// vector clamps to the vector's own extent.
    #[test]
    fn upstream_v_overlap_out_of_range() {
        let v = simple_tab_vector(0, 10, 100, 90);
        assert_eq!(v.v_overlap_bounds(100, 0), 80);
    }

    /// `TEST_F(TabVectorTest, XYFlip)`.
    #[test]
    fn upstream_xy_flip() {
        let mut v = simple_tab_vector(1, 2, 3, 4);
        v.xy_flip();
        assert_eq!(v.startpt.0, 2);
        assert_eq!(v.startpt.1, 1);
        assert_eq!(v.endpt.0, 4);
        assert_eq!(v.endpt.1, 3);
    }
}
