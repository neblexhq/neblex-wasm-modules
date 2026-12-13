//! Port of the first part of textord/baselinedetect.{h,cpp}: `BaselineRow`,
//! which adds a straight baseline to a row of blobs and answers the geometry
//! questions the baseline fitting asks of it.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::coutln::CBlob;
use crate::ccstruct::detlinefit::DetLineFit;
use crate::ccstruct::linlsq::Llsq;
use crate::textord::blobgrid::GridBox;
use crate::textord::makerow::{BlobBox, ToRow};

/// baselinedetect.cpp:49-54 — the quantization and error factors, all fractions
/// of the line spacing.
pub const K_OFFSET_QUANTIZATION_FACTOR: f64 = 3.0 / 64.0;
pub const K_FIT_HALFRANGE_FACTOR: f64 = 6.0 / 64.0;
pub const K_MAX_BASELINE_ERROR: f64 = 3.0 / 64.0;

/// `BaselineRow` (baselinedetect.h:36) — a row of blobs with a straight
/// baseline fitted through it.
#[derive(Clone, Debug, Default)]
pub struct BaselineRow {
    /// `blobs_` — the blobs of the row.
    pub blobs: Vec<BlobBox>,
    /// `BLOBNBOX::cblob_ptr` — the outline of each blob, index-aligned with
    /// `blobs`. The C++ reaches it through the BLOBNBOX; the port carries it
    /// beside the copied boxes. `None` where no outline was matched, which is
    /// also the C++'s state for a BLOBNBOX built without one.
    pub outlines: Vec<Option<CBlob>>,
    /// The page height the `outlines` are measured in. Their baseline estimates
    /// are taken in that frame, and `blob_box` works in one shifted by it, so
    /// the estimate is translated by this before the fit.
    pub page_height: i32,
    /// `BLOBNBOX::baseline_y_` — each blob's baseline position in `blob_box`'s
    /// frame, index-aligned with `blobs`. `FitBaseline` fills it and the
    /// displacement modes (`SetupBlobDisplacements`) read it, which is why the
    /// C++ caches it on the BLOBNBOX rather than recomputing it.
    pub baseline_pos: Vec<i32>,
    /// `bounding_box_` — the bounding box of the blobs.
    pub bounding_box: GridBox,
    /// `fitter_` — the deterministic line fitter.
    pub fitter: DetLineFit,
    /// `baseline_pt1_`/`baseline_pt2_` — two points on the straight baseline.
    pub baseline_pt1: (f32, f32),
    pub baseline_pt2: (f32, f32),
    /// `displacement_modes_` — preferable baseline positions.
    pub displacement_modes: Vec<f64>,
    /// `disp_quant_factor_`/`fit_halfrange_`/`max_baseline_error_`.
    pub disp_quant_factor: f64,
    pub fit_halfrange: f64,
    pub max_baseline_error: f64,
    /// `baseline_error_` — the error of the fit.
    pub baseline_error: f64,
    /// `good_baseline_` — the row has a good baseline.
    pub good_baseline: bool,
}

impl BaselineRow {
    /// `BaselineRow::BaselineRow` (baselinedetect.cpp:66): take the row's blobs
    /// and scale the packing factors by the line spacing. The geometry is kept
    /// in the page's own frame, y running up from the page bottom — the frame
    /// the C++'s TBOX uses — because `SetupBlobDisplacements` quantizes those
    /// y values, and quantizing a shifted copy rounds to different buckets.
    pub fn new(line_spacing: f64, row: &ToRow, page_height: i32) -> Self {
        let mut me = BaselineRow {
            blobs: row.blobs.clone(),
            page_height,
            disp_quant_factor: K_OFFSET_QUANTIZATION_FACTOR * line_spacing,
            fit_halfrange: K_FIT_HALFRANGE_FACTOR * line_spacing,
            max_baseline_error: K_MAX_BASELINE_ERROR * line_spacing,
            ..Default::default()
        };
        me.compute_bounding_box();
        me
    }

    /// Attach the blobs' outlines, matched to `blobs` by box, so
    /// [`fit_baseline`](Self::fit_baseline) can read the baseline position off
    /// each blob's shape. The boxes are the same ones `compute_bounding_box`
    /// flips, so the match is exact.
    pub fn with_outlines(mut self, outlines: &[CBlob], page_height: i32) -> Self {
        self.page_height = page_height;
        self.outlines = self
            .blobs
            .iter()
            .map(|b| {
                let want = GridBox::from_blob(b, page_height);
                outlines.iter().find(|o| o.bounding_box() == want).cloned()
            })
            .collect();
        self
    }

    /// `BaselineRow::ComputeBoundingBox` (baselinedetect.cpp): the union of the
    /// blobs' boxes, in the page frame.
    pub fn compute_bounding_box(&mut self) {
        let mut bb = GridBox::empty();
        for b in &self.blobs {
            // Leptonica coordinates run downward; flipping them puts the
            // bottom at the box's far edge.
            bb = bb.union(&GridBox {
                left: b.x,
                bottom: self.page_height - (b.y + b.h),
                right: b.x + b.w,
                top: self.page_height - b.y,
            });
        }
        self.bounding_box = bb;
    }

    /// `BaselineRow::SetupOldLineParameters` (baselinedetect.cpp:80): write the
    /// fitted line onto the row, both as the unconstrained and the parallel fit.
    pub fn setup_old_line_parameters(&self, row: &mut ToRow) {
        let gradient = self.baseline_angle().tan() as f32;
        // `para_c` is the baseline's intercept on the y axis, in the row's own
        // frame — the page frame the fit already works in.
        let para_c = self.straight_y_at_x(0.0) as f32;
        row.set_line(gradient, para_c, self.baseline_error);
        // `set_parallel_line` also derives the rotated intercept (`y_origin`)
        // and credibility; `separate_underlines` reads `intercept()` and
        // previously saw the stale fit value (0 for a single row).
        row.set_parallel_line(gradient, para_c, self.baseline_error);
    }

    /// `BaselineRow::BaselineAngle` (baselinedetect.cpp:100): the skew angle in
    /// radians, constrained to [-pi/2, pi/2] since a line is only unique over pi.
    pub fn baseline_angle(&self) -> f64 {
        let dir = (
            f64::from(self.baseline_pt2.0 - self.baseline_pt1.0),
            f64::from(self.baseline_pt2.1 - self.baseline_pt1.1),
        );
        let angle = dir.1.atan2(dir.0);
        let pi = std::f64::consts::PI;
        (angle + pi * 1.5).rem_euclid(pi) - pi * 0.5
    }

    /// `BaselineRow::StraightYAtX` (baselinedetect.cpp:132): the y of the
    /// straight baseline at the given x.
    pub fn straight_y_at_x(&self, x: f64) -> f64 {
        let denominator = f64::from(self.baseline_pt2.0 - self.baseline_pt1.0);
        if denominator == 0.0 {
            return f64::from(self.baseline_pt1.1 + self.baseline_pt2.1) / 2.0;
        }
        f64::from(self.baseline_pt1.1)
            + (x - f64::from(self.baseline_pt1.0))
                * f64::from(self.baseline_pt2.1 - self.baseline_pt1.1)
                / denominator
    }

    /// `BaselineRow::PerpDistanceFromBaseline` (baselinedetect.cpp:397): the
    /// perpendicular distance of the point from the straight baseline. The
    /// C++'s `baseline_vector * offset_vector` is FCOORD `operator*` — the
    /// cross product (`x1*y2 − y1*x2`, points.h:620), so the result is
    /// `|cross| / |baseline|`.
    pub fn perp_distance_from_baseline(&self, pt: (f32, f32)) -> f32 {
        let offset = (pt.0 - self.baseline_pt1.0, pt.1 - self.baseline_pt1.1);
        let line = (
            self.baseline_pt2.0 - self.baseline_pt1.0,
            self.baseline_pt2.1 - self.baseline_pt1.1,
        );
        let distance =
            f64::from(line.0) * f64::from(offset.1) - f64::from(line.1) * f64::from(offset.0);
        let sqlength =
            f64::from(line.0) * f64::from(line.0) + f64::from(line.1) * f64::from(line.1);
        if sqlength == 0.0 {
            return 0.0;
        }
        ((distance * distance) / sqlength).sqrt() as f32
    }

    /// `BaselineRow::SpaceBetween` (baselinedetect.cpp:110): the linespacing at
    /// the middle of the x overlap of the two rows.
    pub fn space_between(&self, other: &BaselineRow) -> f64 {
        let x = (self.bounding_box.left.max(other.bounding_box.left)
            + self.bounding_box.right.min(other.bounding_box.right)) as f64
            / 2.0;
        let y = (self.straight_y_at_x(x) + other.straight_y_at_x(x)) / 2.0;
        f64::from(self.perp_distance_from_baseline((x as f32, y as f32)))
            + f64::from(other.perp_distance_from_baseline((x as f32, y as f32)))
    }

    /// `BaselineRow::PerpDisp` (baselinedetect.cpp:124): the displacement of
    /// the line's centre perpendicular to the given direction.
    pub fn perp_disp(&self, direction: (f32, f32)) -> f64 {
        let middle_x = (self.bounding_box.left + self.bounding_box.right) as f64 / 2.0;
        let middle_pos = (middle_x as f32, self.straight_y_at_x(middle_x) as f32);
        let len = (f64::from(direction.0) * f64::from(direction.0)
            + f64::from(direction.1) * f64::from(direction.1))
        .sqrt();
        if len == 0.0 {
            return 0.0;
        }
        // `direction * middle_pos` is the C++ cross product (`operator*`,
        // points.h:620); the scalar product is the separate `operator%` (`:627`).
        (f64::from(direction.0) * f64::from(middle_pos.1)
            - f64::from(direction.1) * f64::from(middle_pos.0))
            / len
    }
    /// `BaselineBlock::SpacingModelError` (baselinedetect.cpp:438): the absolute
    /// error of a perpendicular displacement from the line spacing model, which
    /// rounds it to the nearest multiple of the spacing plus the offset.
    pub fn spacing_model_error(perp_disp: f64, line_spacing: f64, line_offset: f64) -> f64 {
        let multiple = ((perp_disp - line_offset) / line_spacing + 0.5).floor();
        let model_y = line_spacing * multiple + line_offset;
        (perp_disp - model_y).abs()
    }

    /// baselinedetect.cpp:45 — how many points the refit skips at each end.
    const K_NUM_SKIP_POINTS: i32 = 3;
    /// baselinedetect.cpp:47.
    const K_MAX_SKEW_DEVIATION: f64 = 1.0 / 64.0;
    /// baselinedetect.cpp:43.
    const K_MAX_DISPLACEMENTS_MODES: usize = 3;

    /// `BaselineRow::FitBaseline` (baselinedetect.cpp:146): fit a straight
    /// baseline to the blobs — the deterministic fitter first, refitting
    /// without the first and last few points when that dramatically helps, then
    /// a direction-constrained fit and a least-squares backup for wild angles.
    ///
    /// The C++ can take the baseline position from the blob outlines; the port
    /// uses the box bottoms (its blobs carry no outlines), which is the
    /// `use_box_bottoms` path.
    pub fn fit_baseline(&mut self, use_box_bottoms: bool) -> bool {
        self.fitter.clear();
        self.baseline_pos.clear();
        // Linear least squares is the backup if the deterministic fit is bad.
        let mut llsq = Llsq::new();
        for (i, b) in self.blobs.iter().enumerate() {
            let boxed = self.blob_box(b);
            let x_middle = (boxed.left + boxed.right) / 2;
            // The C++ calls `BLOBNBOX::EstimateBaselinePosition` on every blob
            // before the fit when `use_box_bottoms` is false, and reads the
            // result off the BLOBNBOX; otherwise the box bottom stands. The
            // estimate is taken in the page's own frame, so it is shifted into
            // `blob_box`'s. The value is cached because the displacement modes
            // read the same BLOBNBOX field afterwards.
            let baseline_pos = match self.outlines.get(i).and_then(|o| o.as_ref()) {
                Some(outline) if !use_box_bottoms => outline.estimate_baseline_position(),
                _ => boxed.bottom,
            };
            self.baseline_pos.push(baseline_pos);
            self.fitter
                .add_with_halfwidth((x_middle, baseline_pos), boxed.width() / 2);
            llsq.add(f64::from(x_middle), f64::from(baseline_pos));
        }
        // Fit the line. `pt1`/`pt2` stay as the C++'s local ICOORDs: the
        // skip-refit overwrites them even when its error is not adopted, and
        // the constrained fit below uses those local endpoints for its
        // direction (baselinedetect.cpp:170-211).
        let ((mut p1x, mut p1y), (mut p2x, mut p2y), error) = self.fitter.fit(0, 0);
        self.baseline_pt1 = (p1x as f32, p1y as f32);
        self.baseline_pt2 = (p2x as f32, p2y as f32);
        self.baseline_error = error;
        if self.baseline_error > self.max_baseline_error
            && self.fitter.sufficient_points_for_independent_fit()
        {
            // The fit was bad but there were plenty of points, so skip the
            // first and last few and use the new line if it helps a lot.
            let ((q1x, q1y), (q2x, q2y), error2) = self
                .fitter
                .fit(Self::K_NUM_SKIP_POINTS, Self::K_NUM_SKIP_POINTS);
            p1x = q1x;
            p1y = q1y;
            p2x = q2x;
            p2y = q2y;
            if error2 < self.baseline_error / 2.0 {
                self.baseline_error = error2;
                self.baseline_pt1 = (q1x as f32, q1y as f32);
                self.baseline_pt2 = (q2x as f32, q2y as f32);
            }
        }
        let direction = ((p2x - p1x) as f32, (p2y - p1y) as f32);
        let target_offset =
            f64::from(direction.0) * f64::from(p1y) - f64::from(direction.1) * f64::from(p1x);
        self.good_baseline = false;
        self.fit_constrained_if_better(direction, 0.0, target_offset);
        // DetLineFit allows vertical lines, but vertical text has been rotated,
        // so angles over pi/4 are disallowed.
        let angle = self.baseline_angle();
        if angle.abs() > std::f64::consts::PI * 0.25 {
            // Use the llsq fit as a backup.
            let mean = llsq.mean_point();
            self.baseline_pt1 = mean;
            self.baseline_pt2 = (mean.0 + 1.0, mean.1 + llsq.m() as f32);
            let m = llsq.m();
            self.baseline_error = llsq.rms(m, llsq.c(m));
            self.good_baseline = false;
        }

        self.good_baseline
    }

    /// `BaselineRow::SetupBlobDisplacements` (baselinedetect.cpp:291): the top
    /// few modes of the blobs' perpendicular displacement from the direction,
    /// after quantizing.
    pub fn setup_blob_displacements(&mut self, direction: (f32, f32)) {
        self.displacement_modes.clear();
        let mut perp_blob_dists: Vec<f64> = Vec::new();
        let mut min_dist = f64::MAX;
        let mut max_dist = f64::MIN;
        for (i, b) in self.blobs.iter().enumerate() {
            let boxed = self.blob_box(b);
            // `SetupBlobDisplacements` reads `blob->baseline_position()`, the
            // same BLOBNBOX field the fit was built from — not the box bottom.
            let baseline_pos = self.baseline_pos.get(i).copied().unwrap_or(boxed.bottom);
            let blob_pos = (
                ((boxed.left + boxed.right) as f32) / 2.0,
                baseline_pos as f32,
            );
            // `direction * blob_pos` is the C++ cross product (`operator*`).
            let offset = f64::from(direction.0) * f64::from(blob_pos.1)
                - f64::from(direction.1) * f64::from(blob_pos.0);
            perp_blob_dists.push(offset);
            min_dist = min_dist.min(offset);
            max_dist = max_dist.max(offset);
        }
        // A histogram using disp_quant_factor as the bucket size.
        let quant = self.disp_quant_factor;
        let mut dist_stats = crate::ccutil::statistics::Stats::new(
            (min_dist / quant + 0.5).floor() as i32,
            (max_dist / quant + 0.5).floor() as i32,
        );
        for d in &perp_blob_dists {
            dist_stats.add((d / quant + 0.5).floor() as i32, 1);
        }
        for (key, _count) in dist_stats.top_n_modes(Self::K_MAX_DISPLACEMENTS_MODES) {
            self.displacement_modes.push(quant * f64::from(key));
        }
    }

    /// `BaselineRow::FitConstrainedIfBetter` (baselinedetect.cpp:353): fit a
    /// line in the given direction to the blobs near the target offset, and
    /// replace the current fit when the new one is better, the old one is bad
    /// while the new is good, or the angles differ wildly.
    pub fn fit_constrained_if_better(
        &mut self,
        direction: (f32, f32),
        cheat_allowance: f64,
        target_offset: f64,
    ) {
        let dir_len = (f64::from(direction.0) * f64::from(direction.0)
            + f64::from(direction.1) * f64::from(direction.1))
        .sqrt();
        let halfrange = self.fit_halfrange * dir_len;
        let min_dist = target_offset - halfrange;
        let max_dist = target_offset + halfrange;
        let (line_pt, mut new_error) = self.fitter.constrained_fit(
            crate::ccstruct::detlinefit::FCoord {
                x: direction.0,
                y: direction.1,
            },
            min_dist,
            max_dist,
        );
        // Allow the cheat allowance off the new error.
        new_error -= cheat_allowance;
        let old_angle = self.baseline_angle();
        let new_angle = f64::from(direction.1).atan2(f64::from(direction.0));
        let new_good_baseline = new_error <= self.max_baseline_error
            && (cheat_allowance > 0.0 || self.fitter.sufficient_points_for_independent_fit());
        // The new replaces the old if any of these hold: the new error is
        // better, the old is not good but the new is, or the angles differ
        // wildly (assuming the new is the better guess at the angle).
        if new_error <= self.baseline_error
            || (!self.good_baseline && new_good_baseline)
            || (new_angle - old_angle).abs() > Self::K_MAX_SKEW_DEVIATION
        {
            self.baseline_error = new_error;
            self.baseline_pt1 = (line_pt.0 as f32, line_pt.1 as f32);
            self.baseline_pt2 = (
                self.baseline_pt1.0 + direction.0,
                self.baseline_pt1.1 + direction.1,
            );
            self.good_baseline = new_good_baseline;
        }
    }

    /// `BaselineRow::AdjustBaselineToParallel` (baselinedetect.cpp:221): make
    /// the baseline parallel to the given direction when that is better.
    pub fn adjust_baseline_to_parallel(&mut self, direction: (f32, f32)) {
        self.setup_blob_displacements(direction);
        if self.displacement_modes.is_empty() {
            return;
        }
        let mode = self.displacement_modes[0];
        self.fit_constrained_if_better(direction, 0.0, mode);
    }

    /// `BaselineRow::AdjustBaselineToGrid` (baselinedetect.cpp:236): snap the
    /// baseline to the textline grid when the current result is not good
    /// enough. Returns the perpendicular displacement modulo the line spacing.
    pub fn adjust_baseline_to_grid(
        &mut self,
        direction: (f32, f32),
        line_spacing: f64,
        line_offset: f64,
    ) -> f64 {
        if self.blobs.is_empty() {
            return line_offset;
        }
        // Find the displacement mode nearest to the grid.
        let mut best_error = 0.0;
        let mut best_index: Option<usize> = None;
        for (i, &blob_y) in self.displacement_modes.iter().enumerate() {
            let error = BaselineRow::spacing_model_error(blob_y, line_spacing, line_offset);
            if best_index.is_none() || error < best_error {
                best_error = error;
                best_index = Some(i);
            }
        }
        // Move the baseline only when the chosen mode is close enough.
        let model_margin = self.max_baseline_error - best_error;
        if let Some(index) = best_index.filter(|_| model_margin > 0.0) {
            // If the current baseline is already close to the mode there is no
            // point, and only the risk of damaging accuracy by changing the
            // angle.
            let perp_disp = self.perp_disp(direction);
            let shift = self.displacement_modes[index] - perp_disp;
            if shift.abs() > self.max_baseline_error {
                let mode = self.displacement_modes[index];
                self.fit_constrained_if_better(direction, model_margin, mode);
            }
        }
        self.perp_disp(direction).rem_euclid(line_spacing)
    }

    /// The blob's box in the flipped (page) frame: Leptonica y runs downward,
    /// so the bottom is the far edge.
    fn blob_box(&self, b: &BlobBox) -> GridBox {
        GridBox {
            left: b.x,
            bottom: self.page_height - (b.y + b.h),
            right: b.x + b.w,
            top: self.page_height - b.y,
        }
    }
}

/// baselinedetect.cpp:57/60 — the largest blob a line may hold, and the
/// fraction of the gaps that must fit the spacing model.
pub const K_MAX_BLOB_SIZE_MULTIPLE: f64 = 1.3;
pub const K_MIN_FITTING_LINESPACINGS: f64 = 0.25;

/// `BaselineBlock::BaselineBlock` (baselinedetect.cpp:419) sorts every row's
/// blob list with `blob_x_order` before taking it. The re-assignment passes of
/// `cleanup_rows_making` append blobs to the ends of the rows they are pulled
/// into, so a row can leave `make_rows` out of x order; the baseline fit, the
/// old-baseline partition walk (`get_blob_coords`/`partition_line`) and the word
/// cutter all read the list left to right. The sort is in place because the
/// C++'s `BaselineRow` keeps a pointer to the same list the later passes walk.
pub fn sort_row_blobs(rows: &mut [ToRow]) {
    for row in rows.iter_mut() {
        crate::textord::makerow::sort_blobs_x(&mut row.blobs);
    }
}

/// `BaselineBlock` (baselinedetect.h:125) — the baseline data of one block:
/// the rows, the skew angle they agree on, and the line-spacing model fitted
/// through them.
#[derive(Clone, Debug, Default)]
pub struct BaselineBlock {
    /// `rows_` — the rows of the block, in reading order.
    pub rows: Vec<BaselineRow>,
    /// `non_text_block_` — non-text blocks keep their blobs as line marks, so
    /// no baselines are fitted.
    pub non_text_block: bool,
    pub debug_level: i32,
    /// `skew_angle_`/`good_skew_angle_`.
    pub skew_angle: f64,
    pub good_skew_angle: bool,
    /// `line_spacing_`/`line_offset_`/`model_error_` — the fitted model.
    pub line_spacing: f64,
    pub line_offset: f64,
    pub model_error: f64,
}

impl BaselineBlock {
    /// `BaselineBlock::BaselineBlock` (baselinedetect.cpp:419): take the block's
    /// rows. The spacing model is seeded from `TO_BLOCK::line_spacing` — a
    /// block whose rows are too few to estimate a spacing keeps it.
    pub fn new(
        debug_level: i32,
        non_text: bool,
        line_spacing_seed: f64,
        rows: Vec<BaselineRow>,
    ) -> Self {
        BaselineBlock {
            rows,
            non_text_block: non_text,
            debug_level,
            line_spacing: line_spacing_seed,
            ..Default::default()
        }
    }

    /// `BaselineBlock::FitBaselinesAndFindSkew` (baselinedetect.cpp:450): fit
    /// every row's baseline and take the median angle of the good ones as the
    /// block's skew.
    pub fn fit_baselines_and_find_skew(&mut self, use_box_bottoms: bool) -> bool {
        if self.non_text_block {
            return false;
        }
        let mut angles: Vec<f64> = Vec::new();
        for row in self.rows.iter_mut() {
            if row.fit_baseline(use_box_bottoms) {
                angles.push(row.baseline_angle());
            }
        }
        if !angles.is_empty() {
            self.skew_angle = crate::ccstruct::linlsq::median_of_circular_values_f64(
                std::f64::consts::PI,
                &mut angles,
            );
            self.good_skew_angle = true;
        } else {
            self.skew_angle = 0.0;
            self.good_skew_angle = false;
        }
        self.good_skew_angle
    }

    /// `BaselineBlock::ComputeBaselinePositions` (baselinedetect.cpp:691): the
    /// signed perpendicular position of each baseline's middle, measured from
    /// the line through the origin parallel to the block's baseline angle.
    pub fn compute_baseline_positions(&self, direction: (f32, f32)) -> Vec<f64> {
        let mut positions: Vec<f64> = Vec::new();
        for row in &self.rows {
            let row_box = row.bounding_box;
            let x_middle = (row_box.left + row_box.right) as f64 / 2.0;
            let row_pos = (x_middle as f32, row.straight_y_at_x(x_middle) as f32);
            positions.push(
                f64::from(direction.0) * f64::from(row_pos.0)
                    + f64::from(direction.1) * f64::from(row_pos.1),
            );
        }
        positions
    }

    /// `BaselineBlock::EstimateLineSpacing` (baselinedetect.cpp:705): the
    /// median spacing between adjacent rows that overlap in x.
    pub fn estimate_line_spacing(&mut self) {
        let mut spacings: Vec<f32> = Vec::new();
        for r in 0..self.rows.len() {
            let row = &self.rows[r];
            // Exclude silly lines.
            if row.baseline_angle().abs() > std::f64::consts::PI * 0.25 {
                continue;
            }
            // Find the first row after this one that overlaps it significantly.
            let row_box = row.bounding_box;
            let mut r2 = r + 1;
            while r2 < self.rows.len() && !row_box.major_x_overlap(&self.rows[r2].bounding_box) {
                r2 += 1;
            }
            if r2 < self.rows.len() {
                let row2 = &self.rows[r2];
                if row2.baseline_angle().abs() > std::f64::consts::PI * 0.25 {
                    continue;
                }
                spacings.push(row.space_between(row2) as f32);
            }
        }
        if !spacings.is_empty() {
            let median_index = spacings.len() / 2;
            spacings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            self.line_spacing = f64::from(spacings[median_index]);
        }
    }

    /// `BaselineBlock::FitLineSpacingModel` (baselinedetect.cpp:784): regress
    /// the baselines' positions against their line index, taking the offset from
    /// the median rather than the mean. Returns (spacing, offset, error, index
    /// range).
    pub fn fit_line_spacing_model(&self, positions: &[f64], m_in: f64) -> (f64, f64, f64, i32) {
        if m_in == 0.0 || positions.len() < 2 {
            return (m_in, 0.0, 0.0, 0);
        }
        // The offset (remainder) of each line, then its median.
        let mut offsets: Vec<f64> = positions
            .iter()
            .map(|&position| position.rem_euclid(m_in))
            .collect();
        let median_offset =
            crate::ccstruct::linlsq::median_of_circular_values_f64(m_in, &mut offsets);
        // Fit a line to the quantized line number and position.
        let mut llsq = Llsq::new();
        let mut min_index = i32::MAX;
        let mut max_index = i32::MIN;
        for &y_pos in positions {
            let row_index = ((y_pos - median_offset) / m_in + 0.5).floor() as i32;
            min_index = min_index.min(row_index);
            max_index = max_index.max(row_index);
            llsq.add(f64::from(row_index), y_pos);
        }
        let m_out = llsq.m();
        // Use the median offset rather than the mean.
        let mut c_out = 0.0;
        if m_out != 0.0 {
            let mut offsets: Vec<f64> = positions
                .iter()
                .map(|&position| position.rem_euclid(m_out))
                .collect();
            c_out = crate::ccstruct::linlsq::median_of_circular_values_f64(m_out, &mut offsets);
        }
        // The regression model's intercept gives the error, as it may disagree
        // with the median by a full line spacing.
        let rms_error = llsq.rms(m_out, llsq.c(m_out));
        (m_out, c_out, rms_error, max_index - min_index)
    }

    /// `BaselineBlock::RefineLineSpacing` (baselinedetect.cpp:747): refine the
    /// line spacing by trying the model with a slightly larger and smaller
    /// spacing and keeping the best fit.
    pub fn refine_line_spacing(&mut self, positions: &[f64]) {
        let (mut spacing0, mut offset0, mut error0, index_range) =
            self.fit_line_spacing_model(positions, self.line_spacing);
        if index_range > 1 {
            let spacing_plus = self.line_spacing / (1.0 + 1.0 / f64::from(index_range));
            let (spacing1, offset1, error1, _) =
                self.fit_line_spacing_model(positions, spacing_plus);
            let spacing_minus = self.line_spacing / (1.0 - 1.0 / f64::from(index_range));
            let (spacing2, offset2, error2, _) =
                self.fit_line_spacing_model(positions, spacing_minus);
            for (s, o, e) in [(spacing1, offset1, error1), (spacing2, offset2, error2)] {
                if e < error0 {
                    spacing0 = s;
                    offset0 = o;
                    error0 = e;
                }
            }
        }
        if spacing0 > 0.0 {
            self.line_spacing = spacing0;
            self.line_offset = offset0;
            self.model_error = error0;
        }
    }

    /// `BaselineBlock::ComputeLineSpacing` (baselinedetect.cpp:652): estimate
    /// and refine the line spacing and verify that the model is reasonable —
    /// most of the non-trivial gaps must fit it.
    pub fn compute_line_spacing(&mut self) -> bool {
        let direction = (self.skew_angle.cos() as f32, self.skew_angle.sin() as f32);
        let row_positions = self.compute_baseline_positions(direction);
        if row_positions.len() < 2 {
            return false;
        }
        self.estimate_line_spacing();
        self.refine_line_spacing(&row_positions);
        // Verify that the model is reasonable.
        let max_baseline_error = K_MAX_BASELINE_ERROR * self.line_spacing;
        let mut non_trivial_gaps = 0;
        let mut fitting_gaps = 0;
        for i in 1..row_positions.len() {
            let row_gap = (row_positions[i - 1] - row_positions[i]).abs();
            if row_gap > max_baseline_error {
                non_trivial_gaps += 1;
                if (row_gap - self.line_spacing).abs() <= max_baseline_error {
                    fitting_gaps += 1;
                }
            }
        }
        fitting_gaps as f64 > non_trivial_gaps as f64 * K_MIN_FITTING_LINESPACINGS
    }

    /// `BaselineBlock::ParallelizeBaselines` (baselinedetect.cpp:481): refit
    /// every baseline to the block skew — the stored one when it is good,
    /// otherwise the supplied default — then enforce the line-spacing model on
    /// the rows outwards from the best-fitting one.
    pub fn parallelize_baselines(&mut self, default_block_skew: f64) {
        if self.non_text_block {
            return;
        }
        if !self.good_skew_angle {
            self.skew_angle = default_block_skew;
        }
        let direction = (self.skew_angle.cos() as f32, self.skew_angle.sin() as f32);
        for row in self.rows.iter_mut() {
            row.adjust_baseline_to_parallel(direction);
        }
        if self.rows.len() < 3 || !self.compute_line_spacing() {
            return;
        }
        // Find the row that fits the model best, then work outwards from it,
        // syncing the offset.
        let mut best_row = 0usize;
        let mut best_error = BaselineRow::spacing_model_error(
            self.rows[0].perp_disp(direction),
            self.line_spacing,
            self.line_offset,
        );
        for r in 1..self.rows.len() {
            let error = BaselineRow::spacing_model_error(
                self.rows[r].perp_disp(direction),
                self.line_spacing,
                self.line_offset,
            );
            if error < best_error {
                best_error = error;
                best_row = r;
            }
        }
        let line_spacing = self.line_spacing;
        let line_offset = self.line_offset;
        let mut offset = line_offset;
        for r in (best_row + 1)..self.rows.len() {
            offset = self.rows[r].adjust_baseline_to_grid(direction, line_spacing, offset);
        }
        offset = line_offset;
        let mut r = best_row as i64 - 1;
        while r >= 0 {
            offset = self.rows[r as usize].adjust_baseline_to_grid(direction, line_spacing, offset);
            r -= 1;
        }
    }

    /// `BaselineBlock::SetupBlockParameters` (baselinedetect.cpp:529): write
    /// the spacing model onto the block and the fitted line onto every row.
    pub fn setup_block_parameters(&self, block: &mut crate::textord::workingpartset::ToBlock) {
        if self.line_spacing > 0.0 {
            let min_spacing = f64::from(block.line_spacing).min(self.line_spacing) as f32;
            if min_spacing < block.line_size {
                block.line_size = min_spacing;
            }
            block.line_spacing = self.line_spacing as f32;
            block.max_blob_size = (self.line_spacing * K_MAX_BLOB_SIZE_MULTIPLE) as f32;
        }
        for (r, row) in self.rows.iter().enumerate() {
            if let Some(to_row) = block.rows.get_mut(r) {
                row.setup_old_line_parameters(to_row);
            }
        }
    }
    /// `BaselineBlock::PrepareForSplineFitting` (baselinedetect.cpp:558): the work
    /// that must happen before the splines are fitted but needs the straight
    /// baselines first — remove the noise when asked, then separate the
    /// underlines and pre-associate the blob fragments.
    ///
    /// The last two work on the blobs' outlines (`test_underline`,
    /// `crotate_cblob`), which the port does not model, so only the noise
    /// removal is performed here.
    pub fn prepare_for_spline_fitting(
        &self,
        block: &mut crate::textord::workingpartset::ToBlock,
        blobs: &[crate::textord::colpartition::PartBlob],
        outlines: &[crate::ccstruct::coutln::CBlob],
        page_height: i32,
        remove_noise: bool,
        params: &crate::textord::TextordParams,
    ) {
        if self.non_text_block {
            return;
        }
        if remove_noise {
            crate::textord::noiserows::vigorous_noise_removal(&mut block.rows);
        }
        // The C++ separates the underlines and pre-associates the blobs here
        // (baselinedetect.cpp:567-568), with the rotation set to (1, 0) and the
        // gradient taken from the skew.
        let gradient = self.skew_angle.tan() as f32;
        let rotation = (1.0f32, 0.0f32);
        crate::textord::makerow::separate_underlines(
            block, blobs, outlines, gradient, rotation, params,
        );
        crate::textord::makerow::pre_associate_blobs(block, blobs, outlines, page_height);
    }

    /// `BaselineBlock::FitBaselineSplines` (baselinedetect.cpp:576): fit the
    /// splines to the textlines — or, when splines are off, make a fake spline
    /// from each row's straight baseline — then compute the x-heights of the
    /// rows and of the block.
    ///
    /// The C++ restores the underlined blobs at the end when asked; that needs
    /// the underline separation, which is not ported yet, so the port leaves it
    /// out.
    #[allow(clippy::too_many_arguments)]
    pub fn fit_baseline_splines(
        &self,
        block: &mut crate::textord::workingpartset::ToBlock,
        blobs: &mut Vec<crate::textord::colpartition::PartBlob>,
        outlines: &mut Vec<crate::ccstruct::coutln::CBlob>,
        page_height: i32,
        enable_splines: bool,
        rotation: (f32, f32),
        single_height_mode: bool,
        min_xheight: i32,
        params: &crate::textord::TextordParams,
    ) {
        let gradient = self.skew_angle.tan() as f32;
        // The histogram paths take `int` parameters, so the C++ truncates
        // (88.5417f -> 88); `compute_block_xheight` keeps the float for its
        // default x-height (baselinedetect.cpp:596, makerow.cpp:1285/1348).
        let line_size = block.line_size as i32;
        if enable_splines {
            let block_box = block.block.bbox;
            crate::textord::baselinespline::make_spline_rows(
                &mut block.rows,
                line_size,
                block.line_size,
                gradient,
                page_height,
                (block_box.left, block_box.right),
                rotation,
                min_xheight,
                params,
            );
        } else {
            // Make a fake spline from the existing line.
            let block_box = block.block.bbox;
            for row in block.rows.iter_mut() {
                let xstarts = [block_box.left, block_box.right];
                let coeffs = [0.0, f64::from(row.line_m), f64::from(row.line_c)];
                row.baseline = crate::ccstruct::quspline::Qspline::from_parts(1, &xstarts, &coeffs);
                crate::textord::xheight::compute_row_xheight(
                    row,
                    rotation,
                    row.line_m,
                    line_size,
                    single_height_mode,
                    min_xheight,
                    page_height,
                    params,
                );
            }
        }
        let (xheight, _ascrise, _descdrop) = crate::textord::xheight::compute_block_xheight(
            &mut block.rows,
            block.line_size,
            rotation,
            gradient,
            single_height_mode,
            min_xheight,
            page_height,
            params,
        );
        block.xheight = xheight;
        // The C++ restores the underlined blobs at the end, behind
        // textord_restore_underlines, which defaults to on (underlin.cpp:24).
        crate::textord::underlin::restore_underlined_blobs(
            block,
            blobs,
            outlines,
            page_height,
            params,
        );
    }
}

/// `BaselineDetect` (baselinedetect.h:239) — the baseline pass over the page's
/// blocks: fit each block's baselines, smooth the skew page-wide and enforce
/// the line-spacing model.
#[derive(Clone, Debug, Default)]
pub struct BaselineDetect {
    /// `page_skew_` — the page's skew, used as the default for sparse blocks.
    pub page_skew: (f32, f32),
    pub debug_level: i32,
    /// `blocks_` — one BaselineBlock per TO_BLOCK.
    pub blocks: Vec<BaselineBlock>,
}

impl BaselineDetect {
    /// `BaselineDetect::BaselineDetect` (baselinedetect.cpp:848): make a block
    /// per TO_BLOCK, flagging the non-text ones — a non-text block keeps its
    /// blobs as line marks and gets no baselines, but still needs one for the
    /// word maker to work.
    pub fn new(
        page_skew: (f32, f32),
        debug_level: i32,
        blocks: Vec<(bool, f64, Vec<BaselineRow>)>,
    ) -> Self {
        BaselineDetect {
            page_skew,
            debug_level,
            blocks: blocks
                .into_iter()
                .map(|(non_text, seed, rows)| BaselineBlock::new(debug_level, non_text, seed, rows))
                .collect(),
        }
    }

    /// `BaselineDetect::ComputeStraightBaselines` (baselinedetect.cpp:870): fit
    /// every block's baselines, take the median block skew as the page default
    /// for the blocks with too little information, then parallelize the
    /// baselines and write the block parameters back.
    pub fn compute_straight_baselines(&mut self, use_box_bottoms: bool) {
        let mut block_skew_angles: Vec<f64> = Vec::new();
        for bl_block in self.blocks.iter_mut() {
            if bl_block.fit_baselines_and_find_skew(use_box_bottoms) {
                block_skew_angles.push(bl_block.skew_angle);
            }
        }
        // A page-wide default skew for the blocks with too little information.
        let mut default_block_skew = f64::from(self.page_skew.1).atan2(f64::from(self.page_skew.0));
        if !block_skew_angles.is_empty() {
            default_block_skew = crate::ccstruct::linlsq::median_of_circular_values_f64(
                std::f64::consts::PI,
                &mut block_skew_angles,
            );
        }
        // Set the bad lines to the default skew and force the line spacing
        // model where that makes sense.
        for bl_block in self.blocks.iter_mut() {
            bl_block.parallelize_baselines(default_block_skew);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_with(blobs: Vec<BlobBox>) -> ToRow {
        ToRow {
            blobs,
            ..Default::default()
        }
    }

    /// A vertical baseline has the angle's normalised value — the port folds the
    /// angle into [-pi/2, pi/2) — and `straight_y_at_x` cannot divide by its
    /// slope, so it answers with the two points' mean y.
    #[test]
    fn a_vertical_baseline_folds_its_angle_and_averages_its_points() {
        let row = row_with(vec![BlobBox::new(0, 0, 10, 10)]);
        let mut baseline = BaselineRow::new(10.0, &row, 10);
        baseline.baseline_pt1 = (5.0, 0.0);
        baseline.baseline_pt2 = (5.0, 10.0);
        let expected = -std::f64::consts::FRAC_PI_2;
        assert!(
            (baseline.baseline_angle() - expected).abs() < 1e-9,
            "a vertical line folds to -pi/2, got {}",
            baseline.baseline_angle()
        );
        assert!(
            (baseline.straight_y_at_x(99.0) - 5.0).abs() < 1e-9,
            "the mean y"
        );
    }

    /// A slanted baseline folds its angle the same way, so a line rising to the
    /// right reports a positive angle under pi/2.
    #[test]
    fn a_slanted_baseline_folds_its_angle() {
        let row = row_with(vec![BlobBox::new(0, 0, 10, 10)]);
        let mut baseline = BaselineRow::new(10.0, &row, 10);
        baseline.baseline_pt1 = (0.0, 0.0);
        baseline.baseline_pt2 = (10.0, 10.0);
        assert!((baseline.baseline_angle() - std::f64::consts::FRAC_PI_4).abs() < 1e-9);
        // And one falling to the right reports the negative of it.
        baseline.baseline_pt2 = (10.0, -10.0);
        assert!((baseline.baseline_angle() + std::f64::consts::FRAC_PI_4).abs() < 1e-9);
    }

    /// A zero-length direction displaces nothing, which `perp_disp` guards
    /// rather than dividing by it.
    #[test]
    fn a_zero_length_direction_displaces_nothing() {
        let row = row_with(vec![BlobBox::new(0, 0, 10, 10)]);
        let mut baseline = BaselineRow::new(10.0, &row, 10);
        baseline.baseline_pt1 = (0.0, 5.0);
        baseline.baseline_pt2 = (10.0, 5.0);
        assert_eq!(baseline.perp_disp((0.0, 0.0)), 0.0);
        // `PerpDisp` returns `direction * middle_pos / direction.length()`, and for
        // `FCOORD` the `operator*` is the cross product `x1*y2 - y1*x2` (points.h:620);
        // the scalar product is the separate `operator%` (`:627`). The row's middle
        // point is (5, 5), and the origin is not subtracted, so the displacement is
        // `(dx*5 - dy*5) / 1`.
        assert!((baseline.perp_disp((1.0, 0.0)) - 5.0).abs() < 1e-6);
        // A vertical direction puts the point five units to the negative side.
        assert!((baseline.perp_disp((0.0, 1.0)) + 5.0).abs() < 1e-6);
    }

    /// `space_between` sums the two perpendicular distances of the overlap's
    /// middle point from each line (baselinedetect.cpp:110; the C++'s
    /// `operator*` is the FCOORD cross product). A row against itself puts the
    /// midpoint on its own baseline, so both distances vanish.
    #[test]
    fn a_row_against_itself_measures_no_space() {
        let row = row_with(vec![BlobBox::new(0, 0, 10, 10)]);
        let mut baseline = BaselineRow::new(10.0, &row, 10);
        baseline.baseline_pt1 = (0.0, 5.0);
        baseline.baseline_pt2 = (10.0, 5.0);
        assert!(baseline.space_between(&baseline).abs() < 1e-6);
        // Two parallel horizontals 90 apart measure their spacing at the
        // middle of the overlap.
        let other_row = row_with(vec![BlobBox::new(0, 85, 10, 10)]);
        let mut other = BaselineRow::new(10.0, &other_row, 10);
        other.baseline_pt1 = (0.0, 95.0);
        other.baseline_pt2 = (10.0, 95.0);
        assert!((baseline.space_between(&other) - 90.0).abs() < 1e-6);
    }

    #[test]
    fn the_bounding_box_covers_the_blobs() {
        let row = row_with(vec![
            BlobBox::new(10, 20, 5, 10),
            BlobBox::new(40, 25, 6, 12),
        ]);
        // Leptonica y runs downward; the row keeps the page frame, so on a
        // 60px page the blobs span y 20..30 and 25..37, i.e. 30..40 and
        // 23..35 measured up from the page bottom.
        let baseline = BaselineRow::new(20.0, &row, 60);
        assert_eq!(baseline.bounding_box.left, 10);
        assert_eq!(baseline.bounding_box.right, 46);
        assert_eq!(baseline.bounding_box.bottom, 23);
        assert_eq!(baseline.bounding_box.top, 40);
        // The factors are fractions of the line spacing.
        assert!((baseline.max_baseline_error - 20.0 * K_MAX_BASELINE_ERROR).abs() < 1e-12);
        assert!((baseline.disp_quant_factor - 20.0 * K_OFFSET_QUANTIZATION_FACTOR).abs() < 1e-12);
    }

    #[test]
    fn a_horizontal_baseline_has_a_zero_angle_and_constant_y() {
        let row = row_with(vec![BlobBox::new(0, 0, 10, 10)]);
        let mut baseline = BaselineRow::new(10.0, &row, 10);
        baseline.baseline_pt1 = (0.0, 5.0);
        baseline.baseline_pt2 = (10.0, 5.0);
        assert!(baseline.baseline_angle().abs() < 1e-9, "horizontal");
        assert!((baseline.straight_y_at_x(100.0) - 5.0).abs() < 1e-9);
        // A point 4 along and 1 above the line sits 1 perpendicular unit off it
        // (the C++ `baseline_vector * offset_vector` is the FCOORD cross
        // product, points.h:620 — the distance is genuinely perpendicular).
        assert!((baseline.perp_distance_from_baseline((4.0, 6.0)) - 1.0).abs() < 1e-6);
        // Its intercept on the y axis is the line's own y.
        let mut out = row_with(vec![BlobBox::new(0, 0, 10, 10)]);
        baseline.setup_old_line_parameters(&mut out);
        assert!(out.line_m.abs() < 1e-6);
        assert!((out.line_c - 5.0).abs() < 1e-6);
        // `set_parallel_line` must refresh the rotated intercept; a stale
        // `y_origin` made `separate_underlines` cut a whole row.
        assert!((out.intercept() - 5.0).abs() < 1e-6);
    }

    #[test]
    fn setup_old_line_parameters_rotates_the_intercept() {
        let row = row_with(vec![BlobBox::new(0, 0, 10, 10)]);
        let mut baseline = BaselineRow::new(10.0, &row, 10);
        baseline.baseline_pt1 = (0.0, 0.0);
        baseline.baseline_pt2 = (10.0, 10.0);
        let mut out = row_with(vec![BlobBox::new(0, 0, 10, 10)]);
        baseline.setup_old_line_parameters(&mut out);
        assert!((out.line_m - 1.0).abs() < 1e-6);
        assert!((out.line_c - 0.0).abs() < 1e-6);
        // y_origin = c / sqrt(1 + m^2) = 0 for this line through the origin.
        assert!(out.intercept().abs() < 1e-6);
        baseline.baseline_pt1 = (0.0, 10.0);
        baseline.baseline_pt2 = (10.0, 20.0);
        baseline.setup_old_line_parameters(&mut out);
        assert!((out.line_c - 10.0).abs() < 1e-6);
        assert!((out.intercept() - 10.0 / 2f32.sqrt()).abs() < 1e-5);
    }

    #[test]
    fn the_angle_is_constrained_to_a_half_turn() {
        let row = row_with(vec![BlobBox::new(0, 0, 10, 10)]);
        let mut baseline = BaselineRow::new(10.0, &row, 10);
        // A steep line: 80 degrees would leave the range, so it wraps.
        baseline.baseline_pt1 = (0.0, 0.0);
        baseline.baseline_pt2 = (1.0, 5.67);
        let angle = baseline.baseline_angle();
        let pi = std::f64::consts::PI;
        assert!(
            angle >= -pi / 2.0 - 1e-9 && angle <= pi / 2.0 + 1e-9,
            "in range"
        );
    }

    #[test]
    fn preparing_for_spline_fitting_removes_the_noise_when_asked() {
        use crate::textord::makerow::{BlobBox, ToRow};
        use crate::textord::workingpartset::ToBlock;
        let mut block = ToBlock::default();
        let mut row = ToRow::default();
        row.blobs.push(BlobBox::new(0, 0, 10, 20));
        row.blobs.push(BlobBox::new(30, 0, 2, 2));
        block.rows.push(row);
        let baseline = BaselineBlock::new(0, false, 0.0, Vec::new());
        // Without the request nothing is dropped.
        baseline.prepare_for_spline_fitting(
            &mut block,
            &[],
            &[],
            100,
            false,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(block.rows[0].blobs.len(), 2);
        // With it the lone small blob goes.
        baseline.prepare_for_spline_fitting(
            &mut block,
            &[],
            &[],
            100,
            true,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(block.rows[0].blobs.len(), 1);
        // A non-text block is left alone even when asked.
        let mut non_text = ToBlock::default();
        non_text.rows.push(ToRow::default());
        let baseline = BaselineBlock::new(0, true, 0.0, Vec::new());
        baseline.prepare_for_spline_fitting(
            &mut non_text,
            &[],
            &[],
            100,
            true,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(non_text.rows.len(), 1);
    }
}
