//! Port of the baseline-spline fitting in textord/makerow.cpp: cutting a row's
//! baseline into segments and fitting each a straight or quadratic piece.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::detlinefit::DetLineFit;
use crate::ccstruct::quspline::Qspline;
use crate::textord::blobgrid::GridBox;
use crate::textord::makerow::{BlobBox, ToRow};
use crate::textord::sortflts::SortedFloats;

/// makerow.cpp:67/68/71 — the spline segmentation constants.
pub const TEXTORD_SPLINE_MINBLOBS: i32 = 8;
pub const TEXTORD_SPLINE_MEDIANWIN: i32 = 6;
pub const TEXTORD_SPLINE_SHIFT_FRACTION: f32 = 0.02;
/// makerow.cpp:53/54 — force parallel, straight or old baselines.
pub const TEXTORD_PARALLEL_BASELINES: bool = true;
pub const TEXTORD_STRAIGHT_BASELINES: bool = false;
pub const TEXTORD_OLD_BASELINES: bool = true;

/// The blob's box in the C++'s TBOX frame the makerow passes work in: y runs
/// upward from the page's bottom edge, so `bottom` is the lower edge — the
/// baseline side — and `top` the upper (TBOX::bottom()/top()).
pub fn blob_box(b: &BlobBox, page_height: i32) -> GridBox {
    GridBox {
        left: b.x,
        bottom: page_height - (b.y + b.h),
        right: b.x + b.w,
        top: page_height - b.y,
    }
}

/// `box_next` (ccstruct/blobbox.cpp:636): the box of the current blob with the
/// pre-chopped pieces that follow it merged in, then advance to the next real
/// blob. The C++ walks a circular list; the port keeps the cursor, which stops
/// once it comes back round.
///
/// A blob with no `cblob` was pre-chopped, so its piece of the box belongs to
/// the box being assembled; a real blob ends the run, joined or not.
pub fn box_next(blobs: &[BlobBox], cursor: &mut usize, page_height: i32) -> GridBox {
    let mut result = blob_box(&blobs[*cursor], page_height);
    loop {
        *cursor = (*cursor + 1) % blobs.len();
        let b = &blobs[*cursor];
        if b.pre_chopped {
            // `blob->cblob() == nullptr` — a fake piece, merged into the box.
            result = result.union(&blob_box(b, page_height));
        }
        if !b.pre_chopped && !b.joined_to_prev {
            break;
        }
    }
    result
}

/// `box_next_pre_chopped` (blobbox.cpp:665): the box of the current blob, then
/// advance past the blobs that were joined into it. The C++ walks a circular
/// list; the port keeps the cursor and reports when it wraps.
pub fn box_next_pre_chopped(blobs: &[BlobBox], cursor: &mut usize, page_height: i32) -> GridBox {
    let result = blob_box(&blobs[*cursor], page_height);
    loop {
        *cursor = (*cursor + 1) % blobs.len();
        if !blobs[*cursor].joined_to_prev {
            break;
        }
    }
    result
}

/// `segment_baseline` (makerow.cpp:2078): cut the row's baseline where the
/// blobs' shift from the fitted line changes sign, using a sliding median
/// window so a single outlier does not split the row. Returns whether a curve
/// is needed and the segment boundaries.
pub fn segment_baseline(
    row: &ToRow,
    line_size: i32,
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> (bool, Vec<i32>) {
    let medianwin = params.spline_medianwin;
    let shift_fraction = params.spline_shift_fraction as f32;
    let mut needs_curve = false;
    let mut xstarts: Vec<i32> = vec![0; row.blobs.len().max(2) + 1];
    if row.blobs.is_empty() {
        return (false, xstarts);
    }
    let blob_count = row.blobs.len() as i32;
    let mut blob_it = 0usize;
    let mut cur_box = box_next_pre_chopped(&row.blobs, &mut blob_it, page_height);
    xstarts[0] = cur_box.left;
    let mut segments = 1usize;
    if blob_count <= medianwin || blob_count < params.spline_minblobs {
        // Too few blobs to be worth segmenting.
        let last = blob_box(&row.blobs[row.blobs.len() - 1], page_height);
        xstarts[1] = last.right;
        xstarts.truncate(2);
        return (false, xstarts);
    }
    // Seed the median window with the first few blobs' shifts.
    let mut yshifts = SortedFloats::new();
    let mut new_it = 0usize;
    for blobindex in 0..medianwin {
        let new_box = box_next_pre_chopped(&row.blobs, &mut new_it, page_height);
        if new_it == 0 && blobindex > 0 {
            // The window ran off the end of the list.
            xstarts[1] = new_box.right;
            xstarts.truncate(2);
            return (false, xstarts);
        }
        let middle = f64::from(new_box.left + new_box.right) / 2.0;
        let yshift = new_box.bottom as f32 - row.line_m * middle as f32 - row.line_c;
        yshifts.add(yshift, blobindex);
    }
    // Walk the window along the row.
    let mut blobcount = 0i32;
    let mut last_state = 0i32;
    let mut blobindex = medianwin;
    loop {
        let new_box = box_next_pre_chopped(&row.blobs, &mut new_it, page_height);
        let yshift = yshifts.get((medianwin / 2) as usize);
        let threshold = shift_fraction * line_size as f32;
        let state = if yshift > threshold {
            1
        } else if -yshift > threshold {
            -1
        } else {
            0
        };
        if state != 0 {
            needs_curve = true;
        }
        if state != last_state && blobcount > params.spline_minblobs {
            xstarts[segments] = cur_box.left;
            segments += 1;
            blobcount = 0;
        }
        last_state = state;
        yshifts.remove(blobindex - medianwin);
        cur_box = box_next_pre_chopped(&row.blobs, &mut blob_it, page_height);
        let middle = f64::from(new_box.left + new_box.right) / 2.0;
        let yshift = new_box.bottom as f32 - row.line_m * middle as f32 - row.line_c;
        yshifts.add(yshift, blobindex);
        blobindex += 1;
        blobcount += 1;
        if new_it == 0 {
            break; // The window has been round the row.
        }
    }
    if blobcount > params.spline_minblobs || segments == 1 {
        xstarts[segments] = cur_box.right;
    } else {
        segments -= 1;
        xstarts[segments] = cur_box.right;
    }
    xstarts.truncate(segments + 1);
    (needs_curve, xstarts)
}

/// `linear_spline_baseline` (makerow.cpp:2175): cut the row into equal runs of
/// blobs and fit each a straight line, returning the coefficient triples the
/// spline is built from (the quadratic term staying zero).
pub fn linear_spline_baseline(
    row: &ToRow,
    xstarts: &mut [i32],
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> (i32, Vec<f64>) {
    let medianwin = params.spline_medianwin;
    let mut blob_it = 0usize;
    let mut new_it = 0usize;
    let mut cur_box = box_next_pre_chopped(&row.blobs, &mut blob_it, page_height);
    xstarts[0] = cur_box.left;
    // `blobcount` walks the pre-chopped boxes, so joined blobs count once.
    let mut blobcount = 1i32;
    while blob_it != 0 {
        blobcount += 1;
        cur_box = box_next_pre_chopped(&row.blobs, &mut blob_it, page_height);
    }
    let _ = cur_box;
    let mut segments = blobcount / medianwin;
    if segments < 1 {
        segments = 1;
    }
    let blobs_per_segment = blobcount / segments;
    let mut coeffs = vec![0.0f64; (segments * 3) as usize];
    let mut segment = 1i32;
    for _ in 0..(blobs_per_segment / 2) {
        box_next_pre_chopped(&row.blobs, &mut new_it, page_height);
    }
    let mut index1 = 0i32;
    let mut index2 = blobs_per_segment / 2;
    let mut blobindex = index2;
    loop {
        blobindex += blobs_per_segment;
        let mut lms = DetLineFit::default();
        while index1 < blobindex || (segment == segments && index1 < blobcount) {
            cur_box = box_next_pre_chopped(&row.blobs, &mut blob_it, page_height);
            let middle = (cur_box.left + cur_box.right) / 2;
            lms.add((middle, cur_box.bottom));
            index1 += 1;
            if index1 == blobindex - blobs_per_segment / 2 || index1 == blobcount - 1 {
                xstarts[segment as usize] = cur_box.left;
            }
        }
        let ((p1x, p1y), (p2x, p2y), _error) = lms.fit(0, 0);
        let b = if p2x != p1x {
            f64::from(p2y - p1y) / f64::from(p2x - p1x)
        } else {
            0.0
        };
        let c = f64::from(p1y) - b * f64::from(p1x);
        coeffs[(segment * 3 - 3) as usize] = 0.0;
        coeffs[(segment * 3 - 2) as usize] = b;
        coeffs[(segment * 3 - 1) as usize] = c;
        segment += 1;
        if segment > segments {
            break;
        }
        blobindex += blobs_per_segment;
        let mut lms = DetLineFit::default();
        while index2 < blobindex || (segment == segments && index2 < blobcount) {
            let new_box = box_next_pre_chopped(&row.blobs, &mut new_it, page_height);
            let middle = (new_box.left + new_box.right) / 2;
            lms.add((middle, new_box.bottom));
            index2 += 1;
            if index2 == blobindex - blobs_per_segment / 2 || index2 == blobcount - 1 {
                xstarts[segment as usize] = new_box.left;
            }
        }
        let ((p1x, p1y), (p2x, p2y), _error) = lms.fit(0, 0);
        let b = if p2x != p1x {
            f64::from(p2y - p1y) / f64::from(p2x - p1x)
        } else {
            0.0
        };
        let c = f64::from(p1y) - b * f64::from(p1x);
        coeffs[(segment * 3 - 3) as usize] = 0.0;
        coeffs[(segment * 3 - 2) as usize] = b;
        coeffs[(segment * 3 - 1) as usize] = c;
        segment += 1;
    }
    (segments, coeffs)
}

/// `make_baseline_spline` (makerow.cpp:2048): fit the row's baseline, or make a
/// straight single-segment spline from the row's line when no curve is needed —
/// or when the straight/parallel baselines are forced.
pub fn make_baseline_spline(
    row: &ToRow,
    line_size: i32,
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> Qspline {
    let (needs_curve, mut xstarts) = segment_baseline(row, line_size, page_height, params);
    if needs_curve && !params.straight_baselines && !params.parallel_baselines {
        // `segment_baseline` may have truncated the starts to one segment;
        // `linear_spline_baseline` re-derives the count from the blob run and
        // needs the C++'s full `blob_list()->length() + 1` array.
        xstarts.resize(row.blobs.len().max(2) + 1, 0);
        let (segments, coeffs) = linear_spline_baseline(row, &mut xstarts, page_height, params);
        Qspline::from_parts(segments, &xstarts[..=segments as usize], &coeffs)
    } else {
        // A single straight segment from the row's fitted line.
        let xstarts = [xstarts[0], xstarts[xstarts.len() - 1]];
        let coeffs = [0.0, f64::from(row.line_m), f64::from(row.line_c)];
        Qspline::from_parts(1, &xstarts, &coeffs)
    }
}

/// `Textord::make_spline_rows` (makerow.cpp:1993): fit the spline baseline of
/// every row of the block. The C++ drops the empty rows first
/// (`row_it.extract()`), then — `textord_old_baselines` defaulting on —
/// refits every baseline the old way and takes the first block x-height.
#[allow(clippy::too_many_arguments)]
pub fn make_spline_rows(
    rows: &mut Vec<ToRow>,
    line_size: i32,
    line_size_f: f32,
    gradient: f32,
    page_height: i32,
    block_box: (i32, i32),
    rotation: (f32, f32),
    min_xheight: i32,
    params: &crate::textord::TextordParams,
) {
    rows.retain(|row| !row.blobs.is_empty());
    for row in rows.iter_mut() {
        let spline = make_baseline_spline(row, line_size, page_height, params);
        row.baseline = spline;
    }
    if params.old_baselines {
        crate::textord::oldbasel::make_old_baselines(
            rows,
            gradient,
            line_size,
            line_size_f,
            page_height,
            block_box,
            rotation,
            min_xheight,
            params,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_of(count: usize) -> ToRow {
        let mut row = ToRow {
            line_m: 0.0,
            line_c: 0.0,
            ..Default::default()
        };
        for i in 0..count {
            row.blobs.push(BlobBox::new((i as i32) * 10, 20, 6, 10));
        }
        row
    }

    #[test]
    fn the_blob_walk_skips_joined_blobs() {
        let mut blobs = vec![
            BlobBox::new(0, 0, 5, 5),
            BlobBox::new(6, 0, 5, 5),
            BlobBox::new(12, 0, 5, 5),
        ];
        blobs[1].joined_to_prev = true;
        let mut cursor = 0usize;
        let first = box_next_pre_chopped(&blobs, &mut cursor, 100);
        assert_eq!(first.left, 0);
        // The joined blob is skipped, so the next box is the third ragged one.
        assert_eq!(cursor, 2);
    }

    #[test]
    fn a_short_row_is_not_segmented() {
        let row = row_of(4);
        let p = crate::textord::TextordParams::default();
        let (needs_curve, xstarts) = segment_baseline(&row, 40, 100, &p);
        assert!(!needs_curve, "too few blobs");
        assert_eq!(xstarts.len(), 2, "one segment");
    }

    #[test]
    fn forcing_parallel_baselines_skips_the_segmented_fit() {
        let mut row = ToRow::default();
        // Alternating feet need a curve; the default `parallel_baselines`
        // forces the single-segment straight baseline instead.
        for i in 0..20 {
            let y = if i % 2 == 0 { 20 } else { 30 };
            row.blobs.push(BlobBox::new(i * 10, y, 6, 10));
        }
        let parallel =
            make_baseline_spline(&row, 40, 100, &crate::textord::TextordParams::default());
        assert_eq!(parallel.segments(), 1, "parallel baselines stay straight");
        let segmented = crate::textord::TextordParams {
            parallel_baselines: false,
            ..Default::default()
        };
        let curved = make_baseline_spline(&row, 40, 100, &segmented);
        assert!(
            curved.segments() > 1,
            "turning the switch off exercises the segmented fit"
        );
    }

    #[test]
    fn straight_baselines_refit_the_row_line_when_enough_blobs() {
        let mut row = ToRow::default();
        // A sloped row: the unconstrained fit recovers the slope, while the
        // gradient-constrained fit keeps the page gradient (zero).
        for i in 0..20 {
            let x = i * 10;
            let bottom = i * 2;
            row.blobs.push(BlobBox::new(x, 100 - 10 - bottom, 6, 10));
        }
        let mut default_rows = vec![row.clone()];
        crate::textord::makerow::fit_parallel_rows(
            &mut default_rows,
            0.0,
            100,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(
            default_rows[0].line_m, 0.0,
            "constrained fit keeps the gradient"
        );
        let straight = crate::textord::TextordParams {
            straight_baselines: true,
            ..Default::default()
        };
        let mut straight_rows = vec![row];
        crate::textord::makerow::fit_parallel_rows(&mut straight_rows, 0.0, 100, &straight);
        assert!(
            straight_rows[0].line_m > 0.05,
            "the unconstrained fit replaces the row line: {}",
            straight_rows[0].line_m
        );
    }

    #[test]
    fn a_flat_row_gets_a_straight_spline() {
        let mut rows = vec![row_of(12)];
        // All the blob bottoms sit at y-up 70 (page_height 100), so no curve
        // is needed; the old-baseline refit fits a flat quadratic through
        // them and extrapolates it flat to the block edges.
        make_spline_rows(
            &mut rows,
            40,
            40.0,
            0.0,
            100,
            (0, 200),
            (1.0, 0.0),
            crate::textord::xheight::TEXTORD_MIN_XHEIGHT,
            &crate::textord::TextordParams::default(),
        );
        let row = rows.pop().unwrap();
        // The spline follows the blobs' bottom line, flat at 70, everywhere
        // across the row and out through the extrapolated pieces.
        for x in [0.0, 4.0, 30.0, 60.0, 116.0, 200.0] {
            assert!(
                (row.baseline.y(x) - 70.0).abs() < 1e-6,
                "flat at x={x}: {}",
                row.baseline.y(x)
            );
        }
    }
}
