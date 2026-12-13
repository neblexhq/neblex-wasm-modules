//! Port of textord/textlineprojection.{h,cpp} — the textline density map the
//! blob grading and noise insertion measure distances against.
//!
//! Ported here: the projection state (the ~100 ppi scale factor, the map
//! origin and the map itself) and the coordinate transforms that map blob
//! space into the map. `ConstructProjection`'s smearing and the distance and
//! evaluation helpers follow.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

/// textlineprojection.cpp:39 — a parallel gap weighs a quarter of the
/// perpendicular gap.
const K_PARA_PERP_DIST_RATIO: i32 = 4;

/// textlineprojection.cpp:34 — the penalty for stepping against the density
/// gradient.
const K_WRONG_WAY_PENALTY: i32 = 4;

use crate::textord::blobgrid::GridBox;

/// `ICOORD::rotate` (points.h) for an exact multiple of 90 degrees: the
/// FCOORD holds (cos, sin), and the coordinates truncate to integers.
fn rotate_point_90(pt: (i32, i32), rotation: (f64, f64)) -> (i32, i32) {
    let (c, s) = (rotation.0, rotation.1);
    (
        (f64::from(pt.0) * c - f64::from(pt.1) * s) as i32,
        (f64::from(pt.0) * s + f64::from(pt.1) * c) as i32,
    )
}

/// `TBOX::rotate` (rect.cpp) for an exact multiple of 90 degrees: rotate both
/// corners and rebuild the box from them.
fn rotate_box_90(
    boxed: crate::textord::blobgrid::GridBox,
    rotation: (f64, f64),
) -> crate::textord::blobgrid::GridBox {
    let a = rotate_point_90((boxed.left, boxed.bottom), rotation);
    let b = rotate_point_90((boxed.right, boxed.top), rotation);
    crate::textord::blobgrid::GridBox {
        left: a.0.min(b.0),
        bottom: a.1.min(b.1),
        right: a.0.max(b.0),
        top: a.1.max(b.1),
    }
}

/// `TBOX::operator&=` (rect.h): the largest box inside both.
fn intersect_boxes(
    a: &crate::textord::blobgrid::GridBox,
    b: &crate::textord::blobgrid::GridBox,
) -> crate::textord::blobgrid::GridBox {
    crate::textord::blobgrid::GridBox {
        left: a.left.max(b.left),
        bottom: a.bottom.max(b.bottom),
        right: a.right.min(b.right),
        top: a.top.min(b.top),
    }
}

/// `DivRounded` (ccutil/helpers.h:176): integer division rounding to nearest.
fn div_rounded(a: i32, b: i32) -> i32 {
    if b < 0 {
        return -div_rounded(a, -b);
    }
    if a >= 0 {
        (a + b / 2) / b
    } else {
        (a - b / 2) / b
    }
}

/// `IntCastRounded` (helpers.h) for the non-negative values used here.
#[inline]
fn int_cast_rounded(v: f64) -> i32 {
    (v + 0.5).floor() as i32
}

/// `TextlineProjection` (textlineprojection.h:33) — the down-sampled
/// textline density map. The C++ holds a Leptonica `Image`; the port keeps
/// the 8-bit map and its dimensions directly.
#[derive(Clone, Debug, Default)]
pub struct TextlineProjection {
    /// `scale_factor_` — the down-sampling used in building the map.
    pub scale_factor: i32,
    /// `x_origin_`/`y_origin_` — the blob coordinates of the map's corner.
    /// The y origin is used to flip into the top-down map coordinates.
    pub x_origin: i32,
    pub y_origin: i32,
    /// The map's dimensions and 8-bit pixels, row-major from the top.
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
}

impl TextlineProjection {
    /// `TextlineProjection(resolution)` (textlineprojection.cpp:48): the map
    /// should be about 100 ppi whatever the input, so the scale factor is the
    /// rounded resolution over 100, and at least 1.
    pub fn new(resolution: i32) -> Self {
        let mut scale_factor = int_cast_rounded(f64::from(resolution) / 100.0);
        if scale_factor < 1 {
            scale_factor = 1;
        }
        TextlineProjection {
            scale_factor,
            x_origin: 0,
            y_origin: 0,
            width: 0,
            height: 0,
            pixels: Vec::new(),
        }
    }

    /// Set the map size (as `ConstructProjection` does when it creates the
    /// pix).
    pub fn set_size(&mut self, width: i32, height: i32) {
        self.width = width;
        self.height = height;
        self.pixels = vec![0u8; (width.max(0) * height.max(0)) as usize];
    }

    /// `ImageXToProjectionX` (textlineprojection.cpp:764): blob x to map x,
    /// clipped to the map.
    pub fn image_x_to_projection_x(&self, x: i32) -> i32 {
        ((x - self.x_origin) / self.scale_factor).clamp(0, (self.width - 1).max(0))
    }

    /// `ImageYToProjectionY` (textlineprojection.cpp:768): blob y to map y,
    /// flipping from bottom-up blob coordinates to top-down map coordinates.
    // The C++ subtracts these as ints and lets them wrap; the coordinates that
    // reach here can be extremes on a page whose partitions never went through
    // the tab passes, so the port wraps the same way rather than panicking.
    pub fn image_y_to_projection_y(&self, y: i32) -> i32 {
        ((self.y_origin.wrapping_sub(y)) / self.scale_factor).clamp(0, (self.height - 1).max(0))
    }

    /// The 8-bit value at a map position, or None when it is outside.
    pub fn pixel(&self, x: i32, y: i32) -> Option<u8> {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return None;
        }
        self.pixels.get((y * self.width + x) as usize).copied()
    }

    /// `VerticalDistance` (textlineprojection.cpp:273): the distance between
    /// (x, y1) and (x, y2) in map space, where a density decrease is weighted
    /// `kWrongWayPenalty` times an increase.
    pub fn vertical_distance(&self, x: i32, y1: i32, y2: i32) -> i32 {
        let x = self.image_x_to_projection_x(x);
        let y1 = self.image_y_to_projection_y(y1);
        let y2 = self.image_y_to_projection_y(y2);
        if y1 == y2 {
            return 0;
        }
        let step = if y1 < y2 { 1 } else { -1 };
        let mut prev_pixel = self.pixel(x, y1).unwrap_or(0);
        let mut distance = 0;
        let mut right_way_steps = 0;
        let mut y = y1;
        while y != y2 {
            y += step;
            let pixel = self.pixel(x, y).unwrap_or(0);
            if pixel < prev_pixel {
                distance += K_WRONG_WAY_PENALTY;
            } else if pixel > prev_pixel {
                right_way_steps += 1;
            } else {
                distance += 1;
            }
            prev_pixel = pixel;
        }
        distance * self.scale_factor + right_way_steps * self.scale_factor / K_WRONG_WAY_PENALTY
    }

    /// `HorizontalDistance` (textlineprojection.cpp:296): the mirror of
    /// `vertical_distance`.
    pub fn horizontal_distance(&self, x1: i32, x2: i32, y: i32) -> i32 {
        let x1 = self.image_x_to_projection_x(x1);
        let x2 = self.image_x_to_projection_x(x2);
        let y = self.image_y_to_projection_y(y);
        if x1 == x2 {
            return 0;
        }
        let step = if x1 < x2 { 1 } else { -1 };
        let mut prev_pixel = self.pixel(x1, y).unwrap_or(0);
        let mut distance = 0;
        let mut right_way_steps = 0;
        let mut x = x1;
        while x != x2 {
            x += step;
            let pixel = self.pixel(x, y).unwrap_or(0);
            if pixel < prev_pixel {
                distance += K_WRONG_WAY_PENALTY;
            } else if pixel > prev_pixel {
                right_way_steps += 1;
            } else {
                distance += 1;
            }
            prev_pixel = pixel;
        }
        distance * self.scale_factor + right_way_steps * self.scale_factor / K_WRONG_WAY_PENALTY
    }

    /// `MoveNonTextlineBlobs` (textlineprojection.cpp:109): blobs that look
    /// like they hang outside a horizontal textline — and are not uniquely
    /// vertical — have their neighbours cleared and are moved off the textline
    /// list (mainly to keep Thai diacritics from forming bad textlines).
    ///
    /// Returns the blobs to move, in list order; the caller moves them.
    pub fn move_non_textline_blobs(
        &self,
        blobs: &mut [crate::textord::colpartition::PartBlob],
        candidates: &[usize],
    ) -> Vec<usize> {
        let mut moved = Vec::new();
        for &idx in candidates {
            let boxed = blobs[idx].bbox;
            if self.box_out_of_h_textline(&boxed) && !blobs[idx].uniquely_vertical() {
                blobs[idx].clear_neighbours();
                moved.push(idx);
            }
        }
        moved
    }

    /// `BoxOutOfHTextline` (textlineprojection.cpp:340): true when the box
    /// looks like it lies outside a horizontal textline — a likely diacritic,
    /// however large — so it should be kept away from the initial textline
    /// finding.
    pub fn box_out_of_h_textline(&self, boxed: &crate::textord::blobgrid::GridBox) -> bool {
        let (_, grad1, grad2, _, _) = self.evaluate_box_internal(boxed);
        let worst_result = grad1.min(grad2);
        let total_result = grad1 + grad2;
        if total_result >= 6 {
            return false; // Strongly inside a textline.
        }
        // Medium strength: a negative gradient on either edge means the box
        // is probably outside the body of the textline.
        worst_result < 0
    }

    /// `EvaluateColPartition` (textlineprojection.cpp): the partition's
    /// textlineiness. A singleton is judged by its box; otherwise both
    /// orientations are measured — the vertical one with the median
    /// left/right, the horizontal one with the median top/bottom — and the
    /// better wins, positive meaning horizontal.
    pub fn evaluate_col_partition(&self, part: &crate::textord::colpartition::ColPartition) -> i32 {
        if part.is_singleton() {
            return self.evaluate_box(&part.bbox);
        }
        // Test the vertical orientation with the median left/right.
        let mut boxed = part.bbox;
        boxed.left = part.median_left;
        boxed.right = part.median_right;
        let vresult = self.evaluate_box(&boxed);

        // Test the horizontal orientation with the median top/bottom.
        let mut boxed = part.bbox;
        boxed.top = part.median_top;
        boxed.bottom = part.median_bottom;
        let hresult = self.evaluate_box(&boxed);

        if hresult >= -vresult {
            hresult
        } else {
            vresult
        }
    }

    /// `EvaluateBox` (textlineprojection.cpp:414): the box's textlineiness.
    pub fn evaluate_box(&self, boxed: &crate::textord::blobgrid::GridBox) -> i32 {
        self.evaluate_box_internal(boxed).0
    }

    /// `EvaluateBoxInternal` (textlineprojection.cpp:421): the edge gradients
    /// of the box — a positive result means a horizontal textline, a negative
    /// one a vertical textline, and near zero is undecided (most likely
    /// non-text). Returns the result with the four unclipped gradients.
    pub fn evaluate_box_internal(
        &self,
        boxed: &crate::textord::blobgrid::GridBox,
    ) -> (i32, i32, i32, i32, i32) {
        let top_gradient = self.best_mean_gradient_in_row(boxed.left, boxed.right, boxed.top, true);
        let bottom_gradient =
            -self.best_mean_gradient_in_row(boxed.left, boxed.right, boxed.bottom, false);
        let left_gradient =
            self.best_mean_gradient_in_column(boxed.left, boxed.bottom, boxed.top, true);
        let right_gradient =
            -self.best_mean_gradient_in_column(boxed.right, boxed.bottom, boxed.top, false);
        // The gradients are clipped to remain non-negative: a negative
        // horizontal gradient is no evidence of verticality and vice versa.
        let top_clipped = top_gradient.max(0);
        let bottom_clipped = bottom_gradient.max(0);
        let left_clipped = left_gradient.max(0);
        let right_clipped = right_gradient.max(0);
        let result = top_clipped.max(bottom_clipped) - left_clipped.max(right_clipped);
        (
            result,
            top_gradient,
            bottom_gradient,
            left_gradient,
            right_gradient,
        )
    }

    /// `BoundsWithinBox` (textlineprojection.cpp:573): the bounding box of
    /// the non-text pixels inside `boxed` (the C++ clips the Leptonica image
    /// to its foreground; the port scans, which is the same set).
    pub fn bounds_within_box(
        &self,
        nontext: &dyn Fn(i32, i32) -> bool,
        boxed: &GridBox,
    ) -> Option<GridBox> {
        // The C++ works in pix coordinates, where y runs downward.
        let top_down_top = self.height - boxed.top;
        let (mut left, mut right) = (i32::MAX, i32::MIN);
        let (mut bottom, mut top) = (i32::MAX, i32::MIN);
        for y in top_down_top..top_down_top + boxed.height() {
            for x in boxed.left..boxed.right {
                if nontext(x, y) {
                    left = left.min(x);
                    right = right.max(x + 1);
                    top = top.min(y);
                    bottom = bottom.max(y + 1);
                }
            }
        }
        if left > right {
            return None; // No non-text pixels: an empty box.
        }
        // Back to the partition's bottom-up coordinates.
        Some(GridBox {
            left,
            bottom: self.height - bottom,
            right,
            top: self.height - top,
        })
    }

    /// `TruncateBoxToMissNonText` (textlineprojection.cpp:596): split the box
    /// at the middle and pull each half's inner edge to the non-text pixels,
    /// so the box keeps the middle but touches no non-text.
    pub fn truncate_box_to_miss_non_text(
        &self,
        x_middle: i32,
        y_middle: i32,
        split_on_x: bool,
        nontext: &dyn Fn(i32, i32) -> bool,
        bbox: &mut GridBox,
    ) {
        let mut box1 = *bbox;
        let mut box2 = *bbox;
        if split_on_x {
            box1.right = x_middle;
            if let Some(im_box) = self.bounds_within_box(nontext, &box1) {
                box1.left = im_box.right;
            }
            box2.left = x_middle;
            if let Some(im_box) = self.bounds_within_box(nontext, &box2) {
                box2.right = im_box.left;
            }
        } else {
            box1.bottom = y_middle;
            if let Some(im_box) = self.bounds_within_box(nontext, &box1) {
                box1.top = im_box.bottom;
            }
            box2.top = y_middle;
            if let Some(im_box) = self.bounds_within_box(nontext, &box2) {
                box2.bottom = im_box.top;
            }
        }
        *bbox = box1.union(&box2);
    }

    /// `PadBlobBox` (textlineprojection.cpp:680): pad the blob's box along
    /// its textline direction — and by one projection pixel across it when the
    /// neighbours are far enough — then keep the padding within a few pixels
    /// of the blob's tab rule edges. Returns true when the padding was
    /// horizontal.
    pub fn pad_blob_box(
        &self,
        blob: &crate::textord::colpartition::PartBlob,
        blobs: &[crate::textord::colpartition::PartBlob],
        bbox: &mut GridBox,
    ) -> bool {
        // textlineprojection.cpp:30-44.
        const K_ORIENTED_PAD_FACTOR: i32 = 8;
        const K_DEFAULT_PAD_FACTOR: i32 = 2;
        const K_MIN_LINE_SPACING_FACTOR: i32 = 4;
        const K_MAX_TAB_STOP_OVERRUN: i32 = 6;
        let pad_limit = self.scale_factor * K_MIN_LINE_SPACING_FACTOR;
        let mut xpad = 0;
        let mut ypad = 0;
        let mut padding_horizontally = false;
        let above = blob.neighbour(crate::textord::colpartition::BlobNeighbourDir::Above);
        let below = blob.neighbour(crate::textord::colpartition::BlobNeighbourDir::Below);
        let left = blob.neighbour(crate::textord::colpartition::BlobNeighbourDir::Left);
        let right = blob.neighbour(crate::textord::colpartition::BlobNeighbourDir::Right);
        let y_gap = |n: usize| bbox.y_gap(&blobs[n].bbox);
        let x_gap = |n: usize| bbox.x_gap(&blobs[n].bbox);
        if blob.uniquely_horizontal() {
            xpad = bbox.height() * K_ORIENTED_PAD_FACTOR;
            padding_horizontally = true;
            // Well-spaced text: pad one projection pixel across the line to
            // help join diacritics.
            if (above.is_none() || y_gap(above.unwrap()) > pad_limit)
                && (below.is_none() || y_gap(below.unwrap()) > pad_limit)
            {
                ypad = self.scale_factor;
            }
        } else if blob.uniquely_vertical() {
            ypad = bbox.width() * K_ORIENTED_PAD_FACTOR;
            if (left.is_none() || x_gap(left.unwrap()) > pad_limit)
                && (right.is_none() || x_gap(right.unwrap()) > pad_limit)
            {
                xpad = self.scale_factor;
            }
        } else {
            // Ambiguous: pad horizontally only when two blobs point at each
            // other vertically, i.e. a vertical chain.
            let mutual_above = above.and_then(|n| {
                blobs[n].neighbour(crate::textord::colpartition::BlobNeighbourDir::Below)
            });
            let mutual_below = below.and_then(|n| {
                blobs[n].neighbour(crate::textord::colpartition::BlobNeighbourDir::Above)
            });
            if mutual_above.is_some() || mutual_below.is_some() {
                xpad = bbox.height() * K_DEFAULT_PAD_FACTOR;
                padding_horizontally = true;
            }
        }
        bbox.pad(xpad, ypad);
        // Don't step more than a few pixels over a tab stop.
        let pad_limit = self.scale_factor * K_MAX_TAB_STOP_OVERRUN;
        if bbox.left < blob.left_rule - pad_limit {
            bbox.left = blob.left_rule - pad_limit;
        }
        if bbox.right > blob.right_rule + pad_limit {
            bbox.right = blob.right_rule + pad_limit;
        }
        padding_horizontally
    }

    /// `ProjectBlobs` (textlineprojection.cpp:654): smears each blob into the
    /// map — padded along its textline, rotated into the map's frame, clipped
    /// to the image and truncated so it does not touch the non-text pixels.
    pub fn project_blobs(
        &mut self,
        blobs: &[crate::textord::colpartition::PartBlob],
        order: &[usize],
        rotation: (f64, f64),
        image_box: &crate::textord::blobgrid::GridBox,
        nontext: &dyn Fn(i32, i32) -> bool,
    ) {
        for &idx in order {
            let mut bbox = blobs[idx].bbox;
            let middle = ((bbox.left + bbox.right) / 2, (bbox.bottom + bbox.top) / 2);
            let mut spreading_horizontally = self.pad_blob_box(&blobs[idx], blobs, &mut bbox);
            // Rotate to match the non-text map.
            bbox = rotate_box_90(bbox, rotation);
            let middle = rotate_point_90(middle, rotation);
            if rotation.0 == 0.0 {
                spreading_horizontally = !spreading_horizontally;
            }
            // Clip to the image before applying the increments.
            bbox = intersect_boxes(&bbox, image_box);
            self.truncate_box_to_miss_non_text(
                middle.0,
                middle.1,
                spreading_horizontally,
                nontext,
                &mut bbox,
            );
            if bbox.area() > 0 {
                self.increment_rectangle8_bit(&bbox);
            }
        }
    }

    /// `ConstructProjection` (textlineprojection.cpp:59): build the map at
    /// 1/scale of the image, project the blobs into it and blur it.
    pub fn construct_projection(
        &mut self,
        blobs: &[crate::textord::colpartition::PartBlob],
        order: &[usize],
        rotation: (f64, f64),
        image_box: &crate::textord::blobgrid::GridBox,
        nontext: &dyn Fn(i32, i32) -> bool,
    ) {
        self.pixels.clear();
        self.x_origin = 0;
        self.y_origin = image_box.height();
        let width = (image_box.width() + self.scale_factor - 1) / self.scale_factor;
        let height = (image_box.height() + self.scale_factor - 1) / self.scale_factor;
        self.set_size(width, height);
        self.project_blobs(blobs, order, rotation, image_box, nontext);
        // The C++ ends with pixBlockconv(pix_, 1, 1).
        let blurred = self.block_convolve(1, 1);
        self.pixels = blurred;
    }

    /// `pixBlockconv(pix, wc, hc)`: the average over the
    /// `(2wc+1) × (2hc+1)` window, clipped at the map edges.
    pub fn block_convolve(&self, wc: i32, hc: i32) -> Vec<u8> {
        let area = (2 * wc + 1) * (2 * hc + 1);
        let mut out = vec![0u8; self.pixels.len()];
        for y in 0..self.height {
            for x in 0..self.width {
                let mut total = 0i32;
                for dy in -hc..=hc {
                    for dx in -wc..=wc {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx >= 0 && ny >= 0 && nx < self.width && ny < self.height {
                            total += i32::from(self.pixels[(ny * self.width + nx) as usize]);
                        }
                    }
                }
                out[(y * self.width + x) as usize] = div_rounded(total, area).clamp(0, 255) as u8;
            }
        }
        out
    }

    /// `MeanPixelsInLineSegment` (textlineprojection.cpp:516): the mean map
    /// value along the line from start to end, shifted perpendicular to the
    /// line by `offset` map pixels — vertical for a horizontal line and
    /// horizontal for a vertical one.
    pub fn mean_pixels_in_line_segment(
        &self,
        offset: i32,
        start_pt: (i32, i32),
        end_pt: (i32, i32),
    ) -> i32 {
        let mut offset = offset;
        let mut start = self.truncate_to_image_bounds(self.transform_to_pix_coords(start_pt));
        let mut end = self.truncate_to_image_bounds(self.transform_to_pix_coords(end_pt));
        let mut total = 0;
        let mut x_delta = end.0 - start.0;
        let mut y_delta = end.1 - start.1;
        let count;
        if x_delta.abs() >= y_delta.abs() {
            if x_delta == 0 {
                return 0;
            }
            // A horizontal line: add the offset vertically, corrected for the
            // direction so the offset stays anticlockwise of the delta.
            let x_step = if x_delta > 0 { 1 } else { -1 };
            offset *= x_step;
            start.1 += offset;
            end.1 += offset;
            start = self.truncate_to_image_bounds(start);
            end = self.truncate_to_image_bounds(end);
            x_delta = end.0 - start.0;
            y_delta = end.1 - start.1;
            count = x_delta * x_step + 1;
            let mut x = start.0;
            while x != end.0 {
                let y = start.1 + div_rounded(y_delta * (x - start.0), x_delta);
                total += i32::from(self.pixel(x, y).unwrap_or(0));
                x += x_step;
            }
        } else {
            // A vertical line: add the offset horizontally, negated because
            // the map stores y downward.
            let y_step = if y_delta > 0 { 1 } else { -1 };
            offset *= -y_step;
            start.0 += offset;
            end.0 += offset;
            start = self.truncate_to_image_bounds(start);
            end = self.truncate_to_image_bounds(end);
            x_delta = end.0 - start.0;
            y_delta = end.1 - start.1;
            count = y_delta * y_step + 1;
            let mut y = start.1;
            while y != end.1 {
                let x = start.0 + div_rounded(x_delta * (y - start.1), y_delta);
                total += i32::from(self.pixel(x, y).unwrap_or(0));
                y += y_step;
            }
        }
        div_rounded(total, count)
    }

    /// `BestMeanGradientInRow` (textlineprojection.cpp:456): the best mean
    /// gradient across a row segment out of the +2/-2, +1/-3 and +3/-1 pixel
    /// offsets.
    pub fn best_mean_gradient_in_row(
        &self,
        min_x: i32,
        max_x: i32,
        y: i32,
        best_is_max: bool,
    ) -> i32 {
        let start = (min_x, y);
        let end = (max_x, y);
        let upper = self.mean_pixels_in_line_segment(-2, start, end);
        let lower = self.mean_pixels_in_line_segment(2, start, end);
        let mut best_gradient = lower - upper;
        let upper = self.mean_pixels_in_line_segment(-1, start, end);
        let lower = self.mean_pixels_in_line_segment(3, start, end);
        let gradient = lower - upper;
        if (gradient > best_gradient) == best_is_max {
            best_gradient = gradient;
        }
        let upper = self.mean_pixels_in_line_segment(-3, start, end);
        let lower = self.mean_pixels_in_line_segment(1, start, end);
        let gradient = lower - upper;
        if (gradient > best_gradient) == best_is_max {
            best_gradient = gradient;
        }
        best_gradient
    }

    /// `BestMeanGradientInColumn` (textlineprojection.cpp:476): the mirror of
    /// `best_mean_gradient_in_row` for a vertical segment.
    pub fn best_mean_gradient_in_column(
        &self,
        x: i32,
        min_y: i32,
        max_y: i32,
        best_is_max: bool,
    ) -> i32 {
        let start = (x, min_y);
        let end = (x, max_y);
        let left = self.mean_pixels_in_line_segment(-2, start, end);
        let right = self.mean_pixels_in_line_segment(2, start, end);
        let mut best_gradient = right - left;
        let left = self.mean_pixels_in_line_segment(-1, start, end);
        let right = self.mean_pixels_in_line_segment(3, start, end);
        let gradient = right - left;
        if (gradient > best_gradient) == best_is_max {
            best_gradient = gradient;
        }
        let left = self.mean_pixels_in_line_segment(-3, start, end);
        let right = self.mean_pixels_in_line_segment(1, start, end);
        let gradient = right - left;
        if (gradient > best_gradient) == best_is_max {
            best_gradient = gradient;
        }
        best_gradient
    }

    /// `TransformToPixCoords` (textlineprojection.cpp:742): map a point in
    /// blob space into the projection. The C++ denormalizes with the `DENORM`
    /// first when it has one; this port's pipeline has none, so the point is
    /// taken as image coordinates.
    pub fn transform_to_pix_coords(&self, pt: (i32, i32)) -> (i32, i32) {
        (
            self.image_x_to_projection_x(pt.0),
            self.image_y_to_projection_y(pt.1),
        )
    }

    /// `TruncateToImageBounds` (textlineprojection.cpp): clip a map point
    /// into the map.
    pub fn truncate_to_image_bounds(&self, pt: (i32, i32)) -> (i32, i32) {
        (
            pt.0.clamp(0, (self.width - 1).max(0)),
            pt.1.clamp(0, (self.height - 1).max(0)),
        )
    }

    /// `IncrementRectangle8Bit` (textlineprojection.cpp:630): add one to
    /// every map pixel the box covers, saturating at 255. This is how blobs
    /// are smeared into the density map.
    pub fn increment_rectangle8_bit(&mut self, boxed: &crate::textord::blobgrid::GridBox) {
        let scaled_left = self.image_x_to_projection_x(boxed.left);
        let scaled_top = self.image_y_to_projection_y(boxed.top);
        let scaled_right = self.image_x_to_projection_x(boxed.right);
        let scaled_bottom = self.image_y_to_projection_y(boxed.bottom);
        for y in scaled_top..=scaled_bottom {
            for x in scaled_left..=scaled_right {
                if let Some(pixel) = self.pixel(x, y) {
                    if pixel < 255 {
                        self.pixels[(y * self.width + x) as usize] = pixel + 1;
                    }
                }
            }
        }
    }

    /// `DistanceOfBoxFromPartition` (textlineprojection.cpp:161): the
    /// distance from `boxed` to the partition's median line — the median
    /// top/bottom for a horizontal partition, the median left/right for a
    /// vertical one.
    pub fn distance_of_box_from_partition(
        &self,
        boxed: &crate::textord::blobgrid::GridBox,
        part: &crate::textord::colpartition::ColPartition,
    ) -> i32 {
        let mut part_box = part.bbox;
        if part.is_horizontal_type() {
            part_box.top = part.median_top;
            part_box.bottom = part.median_bottom;
        } else {
            part_box.left = part.median_left;
            part_box.right = part.median_right;
        }
        self.distance_of_box_from_box(boxed, &part_box, part.is_horizontal_type())
    }

    /// `DistanceOfBoxFromBox` (textlineprojection.cpp:198): the distance from
    /// one box to another in curved projection space — the perpendicular gap
    /// measured through the density map, plus a quarter of the linear
    /// parallel gap.
    ///
    /// The C++ denormalizes the end points with the `DENORM` when it has one;
    /// the port's pipeline has no denorm yet, so the coordinates are taken as
    /// image coordinates.
    pub fn distance_of_box_from_box(
        &self,
        from_box: &crate::textord::blobgrid::GridBox,
        to_box: &crate::textord::blobgrid::GridBox,
        horizontal_textline: bool,
    ) -> i32 {
        let parallel_gap;
        let start_pt;
        let end_pt;
        if horizontal_textline {
            parallel_gap = from_box.x_gap(to_box) + from_box.width();
            let x = (from_box.left + from_box.right) / 2;
            // The C++ subtracts these coordinates as ints and lets them wrap; the
            // boxes that reach here can hold extremes (an unclaimed or degenerate
            // box), so the port wraps the same way rather than panicking.
            if from_box.top.wrapping_sub(to_box.top) >= to_box.bottom.wrapping_sub(from_box.bottom)
            {
                start_pt = (x, from_box.top);
                end_pt = (x, to_box.top.min(from_box.top));
            } else {
                start_pt = (x, from_box.bottom);
                end_pt = (x, to_box.bottom.max(from_box.bottom));
            }
        } else {
            parallel_gap = from_box.y_gap(to_box) + from_box.height();
            let y = (from_box.bottom + from_box.top) / 2;
            if from_box.right - to_box.right >= to_box.left - from_box.left {
                start_pt = (from_box.right, y);
                end_pt = (to_box.right.min(from_box.right), y);
            } else {
                start_pt = (from_box.left, y);
                end_pt = (to_box.left.max(from_box.left), y);
            }
        }
        // If start and end coincide, the from_box lies within the to_box in
        // the perpendicular direction, so there is no perpendicular gap.
        let mut perpendicular_gap = 0;
        if start_pt.0 != end_pt.0 || start_pt.1 != end_pt.1 {
            perpendicular_gap = if (start_pt.1 - end_pt.1).abs() >= (start_pt.0 - end_pt.0).abs() {
                self.vertical_distance(start_pt.0, start_pt.1, end_pt.1)
            } else {
                self.horizontal_distance(start_pt.0, end_pt.0, start_pt.1)
            };
        }
        // The parallel gap weighs less than the perpendicular gap.
        perpendicular_gap + parallel_gap / K_PARA_PERP_DIST_RATIO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_factor_targets_one_hundred_ppi() {
        assert_eq!(TextlineProjection::new(300).scale_factor, 3);
        assert_eq!(TextlineProjection::new(100).scale_factor, 1);
        assert_eq!(TextlineProjection::new(120).scale_factor, 1);
        // Below 100 ppi the factor is clamped to 1.
        assert_eq!(TextlineProjection::new(50).scale_factor, 1);
        assert_eq!(TextlineProjection::new(0).scale_factor, 1);
    }

    #[test]
    fn coordinates_map_and_clip_into_the_projection() {
        let mut p = TextlineProjection::new(300);
        p.set_size(100, 50);
        p.x_origin = 0;
        p.y_origin = 100;
        // Blob x 30 with scale 3 lands at map x 10.
        assert_eq!(p.image_x_to_projection_x(30), 10);
        // Blob y 70 is 30 below the origin: map y 10 after the flip.
        assert_eq!(p.image_y_to_projection_y(70), 10);
        // 100 is above the origin, so it clips to the top row.
        assert_eq!(p.image_y_to_projection_y(100), 0);
        assert_eq!(p.image_y_to_projection_y(1000), 0);
        // Far outside the map clips to the last column/row.
        assert_eq!(p.image_x_to_projection_x(10_000), 99);
        assert_eq!(p.image_y_to_projection_y(-10_000), 49);
        assert_eq!(p.pixels.len(), 100 * 50);
        assert_eq!(p.pixel(10, 10), Some(0));
        assert_eq!(p.pixel(100, 10), None);
    }

    #[test]
    fn distances_weight_density_decreases_heavily() {
        // A map whose density rises with y: stepping up the map goes with
        // the gradient, stepping down goes against it.
        let mut p = TextlineProjection::new(100); // scale factor 1
        p.set_size(4, 30);
        for y in 0..30i32 {
            for x in 0..4i32 {
                p.pixels[(y * 4 + x) as usize] = y as u8;
            }
        }
        p.x_origin = 0;
        p.y_origin = 0;
        // Map y is (0 - blob y): blob y -0 → map 0, blob y -20 → map 20.
        // Going from map 0 to map 20 climbs the gradient with every step.
        assert_eq!(p.vertical_distance(0, 0, -20), 20 / 4, "20 right-way steps");
        // The reverse goes against the gradient: 20 steps at the penalty.
        assert_eq!(p.vertical_distance(0, -20, 0), 20 * 4, "20 wrong-way steps");
        // No movement at all.
        assert_eq!(p.vertical_distance(0, 0, 0), 0);
        // Flat density counts one per step.
        let mut flat = TextlineProjection::new(100);
        flat.set_size(4, 30);
        assert_eq!(flat.vertical_distance(0, 0, -10), 10);

        // The horizontal mirror.
        let mut h = TextlineProjection::new(100);
        h.set_size(30, 4);
        for y in 0..4i32 {
            for x in 0..30i32 {
                h.pixels[(y * 30 + x) as usize] = x as u8;
            }
        }
        assert_eq!(h.horizontal_distance(0, 20, 0), 20 / 4, "climbing");
        assert_eq!(h.horizontal_distance(20, 0, 0), 20 * 4, "descending");
        assert_eq!(h.horizontal_distance(5, 5, 0), 0, "no movement");
    }

    #[test]
    fn rectangle_increments_saturate_at_255() {
        use crate::textord::blobgrid::GridBox;
        let mut p = TextlineProjection::new(100); // scale factor 1
        p.set_size(10, 10);
        p.x_origin = 0;
        p.y_origin = 0;
        // Blob y is flipped: top -3 → map 3, bottom -5 → map 5.
        let boxed = GridBox {
            left: 2,
            bottom: -5,
            right: 4,
            top: -3,
        };
        p.increment_rectangle8_bit(&boxed);
        // The covered rows/columns each gained one.
        assert_eq!(p.pixel(2, 3), Some(1));
        assert_eq!(p.pixel(4, 5), Some(1));
        // Outside the rectangle is untouched.
        assert_eq!(p.pixel(1, 4), Some(0));
        assert_eq!(p.pixel(3, 2), Some(0));

        // Saturate at 255.
        for _ in 0..300 {
            p.increment_rectangle8_bit(&boxed);
        }
        assert_eq!(p.pixel(3, 4), Some(255));
    }

    #[test]
    fn points_transform_and_truncate_into_the_map() {
        let mut p = TextlineProjection::new(200); // scale factor 2
        p.set_size(20, 10);
        p.x_origin = 0;
        p.y_origin = 0;
        // Blob (40, 60) → map (( 40-0)/2, (0-60)/2 clipped) = (20→19, -30→0).
        assert_eq!(p.transform_to_pix_coords((40, 60)), (19, 0));
        // Truncation clips both directions.
        assert_eq!(p.truncate_to_image_bounds((-5, 100)), (0, 9));
        assert_eq!(p.truncate_to_image_bounds((3, 4)), (3, 4));
    }

    #[test]
    fn col_partition_evaluation_follows_the_medians() {
        use crate::textord::blobgrid::GridBox;
        use crate::textord::colpartition::{BlobRegionType, ColPartition};
        let mut p = TextlineProjection::new(100);
        p.set_size(400, 400);
        p.x_origin = 0;
        p.y_origin = 0;
        let mut part = ColPartition::new(BlobRegionType::Text, (0, 1));
        part.bbox = GridBox {
            left: 10,
            bottom: 20,
            right: 200,
            top: 60,
        };
        part.median_left = 15;
        part.median_right = 190;
        part.median_bottom = 25;
        part.median_top = 55;

        // A singleton is judged by its bounding box.
        let mut single = part.clone();
        single.boxes = vec![0];
        assert_eq!(
            p.evaluate_col_partition(&single),
            p.evaluate_box(&single.bbox)
        );
        // With no ink anywhere the verdict is undecided.
        assert_eq!(p.evaluate_col_partition(&part), 0);
    }

    #[test]
    fn boxes_outside_the_ink_are_out_of_a_textline() {
        use crate::textord::blobgrid::GridBox;
        let mut p = TextlineProjection::new(100); // scale 1
        p.set_size(400, 400);
        p.x_origin = 0;
        p.y_origin = 200; // Map y = 200 - blob y.
        // The box spans map rows 100..140, i.e. blob y 60..100.
        let boxed = GridBox {
            left: 10,
            bottom: 60,
            right: 200,
            top: 100,
        };
        // On a flat map both gradients are zero: nothing is outside.
        assert!(!p.box_out_of_h_textline(&boxed));

        // Ink only below the box's bottom edge makes the bottom gradient
        // negative, so the box reads as outside the textline body.
        for y in 141..400i32 {
            for x in 0..400i32 {
                p.pixels[(y * 400 + x) as usize] = 200;
            }
        }
        assert!(p.box_out_of_h_textline(&boxed));
    }

    #[test]
    fn non_textline_blobs_are_moved_unless_uniquely_vertical() {
        use crate::textord::blobgrid::GridBox;
        use crate::textord::colpartition::PartBlob;
        let mut p = TextlineProjection::new(100);
        p.set_size(400, 400);
        p.x_origin = 0;
        p.y_origin = 200;
        // Ink below the box's bottom edge makes it read as outside.
        for y in 141..400i32 {
            for x in 0..400i32 {
                p.pixels[(y * 400 + x) as usize] = 200;
            }
        }
        let mk = |vert: bool, horz: bool| PartBlob {
            bbox: GridBox {
                left: 10,
                bottom: 60,
                right: 200,
                top: 100,
            },
            vert_possible: vert,
            horz_possible: horz,
            ..Default::default()
        };
        // A plain blob is moved out; a uniquely-vertical one stays.
        let mut blobs = vec![mk(true, true), mk(true, false)];
        let moved = p.move_non_textline_blobs(&mut blobs, &[0, 1]);
        assert_eq!(moved, vec![0], "only the non-uniquely-vertical blob");
    }

    #[test]
    fn constructing_the_projection_smears_blobs_and_blurs() {
        use crate::textord::blobgrid::GridBox;
        use crate::textord::colpartition::{BlobNeighbourDir, BlobRegionType, PartBlob};
        // One wide horizontal blob with no neighbours.
        let mut blobs = vec![PartBlob {
            bbox: GridBox {
                left: 20,
                bottom: 20,
                right: 60,
                top: 30,
            },
            horz_possible: true,
            vert_possible: false,
            left_rule: -1000,
            right_rule: 1000,
            region: BlobRegionType::Text,
            ..Default::default()
        }];
        blobs[0].set_neighbour(BlobNeighbourDir::Above, None, false);
        blobs[0].set_neighbour(BlobNeighbourDir::Below, None, false);
        let mut p = TextlineProjection::new(100); // scale factor 1
        let image_box = GridBox {
            left: 0,
            bottom: 0,
            right: 100,
            top: 100,
        };
        let no_nontext = |_x: i32, _y: i32| false;
        p.construct_projection(&blobs, &[0], (1.0, 0.0), &image_box, &no_nontext);
        assert_eq!((p.width, p.height), (100, 100));
        // The blob was padded horizontally by its height times the oriented
        // pad factor (10 * 8) and then smeared, so the middle of the blob has
        // ink: map y = 100 - 25 = 75, map x = 40.
        assert!(p.pixel(40, 75).unwrap() > 0, "the blob left ink");
        // Far away there is none.
        assert_eq!(p.pixel(5, 5), Some(0));
    }
}
