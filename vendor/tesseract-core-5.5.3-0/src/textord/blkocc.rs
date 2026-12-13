//! `test_underline` and the outline's horizontal projection
//! (textord/blkocc.cpp).
//!
//! An underline is a wide, flat blob whose ink sits below the text baseline
//! rather than in the x-height band. The C++ decides that from the blob's
//! outline: it projects the outline into a per-scanline count of the x extents
//! the loop covers, then compares how much ink lies below the baseline, in the
//! x-height band, and above the ascenders.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::coutln::{CBlob, COutline, step_delta};
use crate::ccutil::statistics::Stats;

/// `textord_underline_threshold` (blkocc.cpp:32): the fraction of the blob's
/// width the projection must reach to call the blob an underline.
pub const TEXTORD_UNDERLINE_THRESHOLD: f64 = 0.5;

/// `textord_underline_width` (makerow.cpp:83): the multiple of the line size a
/// blob must be wide before it is even considered.
pub const TEXTORD_UNDERLINE_WIDTH: f64 = 2.0;

/// `textord_min_blob_height_fraction` (makerow.cpp:84).
pub const TEXTORD_MIN_BLOB_HEIGHT_FRACTION: f64 = 0.75;

/// `textord_max_blob_overlaps` (makerow.cpp:69).
pub const TEXTORD_MAX_BLOB_OVERLAPS: i32 = 4;

/// `textord_chop_width` (makerow.cpp:76): the widest a blob may get, in
/// multiples of the x-height, before `pre_associate_blobs` chops it.
pub const TEXTORD_CHOP_WIDTH: f64 = 1.5;

/// `CCStruct::kXHeightFraction` (ccstruct/ccstruct.h:32).
pub const K_XHEIGHT_FRACTION: f64 = 0.5;
/// `CCStruct::kAscenderFraction` (ccstruct/ccstruct.h:33).
pub const K_ASCENDER_FRACTION: f64 = 0.25;

/// `horizontal_cblob_projection` (blkocc.cpp:113): add every loop of the blob
/// into the projection.
pub fn horizontal_cblob_projection(blob: &CBlob, stats: &mut Stats) {
    for outline in &blob.outlines {
        horizontal_coutline_projection(outline, stats);
    }
}

/// `horizontal_coutline_projection` (blkocc.cpp:132): walking the loop, an
/// upward step counts the point's x at its y, a downward step counts it at
/// `y - 1` and negatively — so each scanline ends up holding the x extent the
/// loop covers there. The child loops add theirs.
fn horizontal_coutline_projection(outline: &COutline, stats: &mut Stats) {
    let (mut x, mut y) = outline.start;
    for &step in &outline.steps {
        let (dx, dy) = step_delta(step);
        if dy > 0 {
            stats.add(y, x);
        } else if dy < 0 {
            stats.add(y - 1, -x);
        }
        x += dx;
        y += dy;
    }
    for child in &outline.children {
        horizontal_coutline_projection(child, stats);
    }
}

/// `test_underline` (blkocc.cpp:47): whether the blob is an underline (its ink
/// is below the baseline) or an overline (above the ascenders). `baseline` and
/// `xheight` are in the same y-up coordinates as the blob's box, and the C++
/// truncates them to 16 bits before comparing.
pub fn test_underline(
    blob: &CBlob,
    baseline: i32,
    xheight: i32,
    params: &crate::textord::TextordParams,
) -> bool {
    // The C++'s signature takes both as int16_t, truncating whatever the caller
    // computed; the port truncates them the same way here.
    let baseline = i32::from(baseline as i16);
    let xheight = i32::from(xheight as i16);
    let bbox = blob.bounding_box();
    let blob_width = bbox.width();
    if blob_width <= 0 {
        return false;
    }
    let mut projection = Stats::new(bbox.bottom, bbox.top);
    horizontal_cblob_projection(blob, &mut projection);

    let mut desc_occ = 0;
    for occ in bbox.bottom..baseline {
        if occ <= bbox.top && projection.pile_count(occ) > desc_occ {
            desc_occ = projection.pile_count(occ);
        }
    }
    let mut x_occ = 0;
    for occ in baseline..=(baseline + xheight) {
        if occ >= bbox.bottom && occ <= bbox.top && projection.pile_count(occ) > x_occ {
            x_occ = projection.pile_count(occ);
        }
    }
    let mut asc_occ = 0;
    for occ in (baseline + xheight + 1)..=bbox.top {
        if occ >= bbox.bottom && projection.pile_count(occ) > asc_occ {
            asc_occ = projection.pile_count(occ);
        }
    }
    let width_limit = f64::from(blob_width) * params.underline_threshold;
    if desc_occ > x_occ + x_occ && f64::from(desc_occ) > width_limit {
        return true; // A real underline.
    }
    // Otherwise it may be an overline.
    asc_occ > x_occ + x_occ && f64::from(asc_occ) > width_limit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccstruct::coutln::CBlob;
    use crate::pix::binary::PixBinary;
    use crate::textord::scanedg::block_edges;

    /// The one blob of a page holding a single filled rectangle.
    fn blob_of(rect: (i32, i32, i32, i32)) -> CBlob {
        let (x0, y0, x1, y1) = rect;
        let mut pix = PixBinary::new(x1 + 4, y1 + 4);
        for y in y0..y1 {
            for x in x0..x1 {
                pix.set(x, y);
            }
        }
        let loops = block_edges(&pix);
        assert_eq!(loops.len(), 1, "one rectangle, one loop");
        CBlob::new(loops)
    }

    /// The projection of a solid bar is its width on each of its scanlines.
    #[test]
    fn the_projection_counts_the_x_extent_per_scanline() {
        let blob = blob_of((2, 2, 22, 4)); // 20 wide, 2 tall
        let bbox = blob.bounding_box();
        let mut stats = Stats::new(bbox.bottom, bbox.top);
        horizontal_cblob_projection(&blob, &mut stats);
        for y in bbox.bottom..bbox.top {
            assert_eq!(stats.pile_count(y), 20, "the bar's width at y={y}");
        }
    }

    /// A wide, flat blob whose ink is below the baseline is an underline.
    #[test]
    fn a_bar_below_the_baseline_is_an_underline() {
        let blob = blob_of((2, 2, 22, 4));
        let bbox = blob.bounding_box();
        assert_eq!(bbox.width(), 20);
        // The baseline sits just above the bar, so the bar is all descender.
        assert!(
            test_underline(
                &blob,
                bbox.top + 2,
                20,
                &crate::textord::TextordParams::default()
            ),
            "ink below the baseline is an underline"
        );
    }

    /// `textord_underline_threshold` is read from `TextordParams`: raising it
    /// above the bar's occupancy rejects the same bar.
    #[test]
    fn underline_threshold_is_read() {
        let blob = blob_of((2, 2, 22, 4));
        let bbox = blob.bounding_box();
        let mut p = crate::textord::TextordParams::default();
        assert!(test_underline(&blob, bbox.top + 2, 20, &p));
        p.underline_threshold = 1.1;
        assert!(!test_underline(&blob, bbox.top + 2, 20, &p));
    }

    /// The same bar sitting in the x-height band is not an underline.
    #[test]
    fn a_bar_in_the_x_height_band_is_not_an_underline() {
        let blob = blob_of((2, 2, 22, 4));
        let bbox = blob.bounding_box();
        // The baseline is at the bar's own bottom, so the bar's ink is all in
        // the x-height band and nothing is left below the baseline.
        assert!(
            !test_underline(
                &blob,
                bbox.bottom,
                20,
                &crate::textord::TextordParams::default()
            ),
            "a bar in the x-height band is no underline"
        );
    }

    /// A wide bar whose ink sits above the ascenders reads as an overline,
    /// which the C++ reports with the same true.
    #[test]
    fn a_bar_above_the_ascenders_reads_as_an_overline() {
        let blob = blob_of((2, 2, 22, 4)); // 20 wide, 2 tall
        let bbox = blob.bounding_box();
        // The baseline sits well below the bar, so its ink is all ascender.
        assert!(
            test_underline(
                &blob,
                bbox.bottom - 20,
                2,
                &crate::textord::TextordParams::default()
            ),
            "ink above the ascenders is an overline"
        );
    }

    /// `test_underline` has no width gate of its own: the caller
    /// (`separate_underlines`) keeps blobs narrower than
    /// `textord_underline_width` line sizes away from it, so a narrow low bar
    /// still reads as an underline here.
    #[test]
    fn the_width_gate_lives_in_the_caller() {
        let blob = blob_of((2, 2, 6, 3));
        let bbox = blob.bounding_box();
        assert_eq!(bbox.width(), 4);
        assert!(
            test_underline(
                &blob,
                bbox.top + 2,
                20,
                &crate::textord::TextordParams::default()
            ),
            "test_underline only asks where the ink is"
        );
    }

    /// The constants come from the C++ definitions.
    #[test]
    fn the_thresholds_are_the_cpp_ones() {
        assert!((TEXTORD_UNDERLINE_THRESHOLD - 0.5).abs() < f64::EPSILON);
        assert!((TEXTORD_UNDERLINE_WIDTH - 2.0).abs() < f64::EPSILON);
        assert!((TEXTORD_MIN_BLOB_HEIGHT_FRACTION - 0.75).abs() < f64::EPSILON);
        assert_eq!(TEXTORD_MAX_BLOB_OVERLAPS, 4);
        assert!((K_XHEIGHT_FRACTION - 0.5).abs() < f64::EPSILON);
        assert!((K_ASCENDER_FRACTION - 0.25).abs() < f64::EPSILON);
    }
}
