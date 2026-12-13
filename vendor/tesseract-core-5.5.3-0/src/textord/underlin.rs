//! `restore_underlined_blobs` and the underline projections
//! (textord/underlin.cpp).
//!
//! After `separate_underlines` has put an underline aside, the baseline pass
//! decides which parts of it are text: the blob's outline is projected into
//! three bands around the baseline, and where the middle band is inked the
//! underline is cut, with the pieces going back into their row.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::coutln::{CBlob, COutline, step_delta};
use crate::ccstruct::quspline::Qspline;
use crate::ccutil::statistics::Stats;
use crate::textord::blobgrid::GridBox;
use crate::textord::colpartition::PartBlob;
use crate::textord::fpchop::split_to_blob;
use crate::textord::makerow::ToRow;

/// `textord_underline_offset` (underlin.cpp:23): the fraction of the x-height
/// the projection is shrunk by before the middle band is read.
pub const TEXTORD_UNDERLINE_OFFSET: f64 = 0.1;
/// `textord_fp_chop_error` (fpchop.cpp:34): how far a chop cell may bend.
pub const TEXTORD_FP_CHOP_ERROR: i32 = 2;

/// `vertical_cunderline_projection` (underlin.cpp:202): project an outline's
/// steps into three bands around the baseline — below it, across the x-height,
/// and above — each band's statistics taking the ink it covers.
///
/// A step to the right counts at the point's own x, a step to the left at the x
/// it comes from, which is how the C++ keeps the two halves of the loop from
/// cancelling. The child loops are projected too.
pub fn vertical_cunderline_projection(
    outline: &COutline,
    baseline: &Qspline,
    xheight: f32,
    baseline_offset: f32,
    lower: &mut Stats,
    middle: &mut Stats,
    upper: &mut Stats,
) {
    let (mut x, mut y) = outline.start;
    for &code in &outline.steps {
        let (dx, dy) = step_delta(code);
        if dx > 0 {
            let base = baseline.y(f64::from(x)) as f32;
            let lower_y = (base + baseline_offset + 0.5).floor() as i32;
            let upper_y = (base + baseline_offset + xheight + 0.5).floor() as i32;
            if y >= lower_y {
                lower.add(x, -lower_y);
                if y >= upper_y {
                    middle.add(x, lower_y - upper_y);
                    upper.add(x, upper_y - y);
                } else {
                    middle.add(x, lower_y - y);
                }
            } else {
                lower.add(x, -y);
            }
        } else if dx < 0 {
            let base = baseline.y(f64::from(x - 1)) as f32;
            let lower_y = (base + baseline_offset + 0.5).floor() as i32;
            let upper_y = (base + baseline_offset + xheight + 0.5).floor() as i32;
            if y >= lower_y {
                lower.add(x - 1, lower_y);
                if y >= upper_y {
                    middle.add(x - 1, upper_y - lower_y);
                    upper.add(x - 1, y - upper_y);
                } else {
                    middle.add(x - 1, y - lower_y);
                }
            } else {
                lower.add(x - 1, y);
            }
        }
        x += dx;
        y += dy;
    }
    for child in &outline.children {
        vertical_cunderline_projection(
            child,
            baseline,
            xheight,
            baseline_offset,
            lower,
            middle,
            upper,
        );
    }
}

/// `find_underlined_blobs` (underlin.cpp:158): the x ranges where the blob's
/// middle band is inked — the chop cells the restore pass cuts at.
///
/// Each cell runs from the first inked x to the first blank one after it.
pub fn find_underlined_blobs(
    blob_box: &GridBox,
    outlines: &[COutline],
    baseline: &Qspline,
    xheight: f32,
    baseline_offset: f32,
) -> Vec<(i32, i32)> {
    let mut lower = Stats::new(blob_box.left, blob_box.right);
    let mut middle = Stats::new(blob_box.left, blob_box.right);
    let mut upper = Stats::new(blob_box.left, blob_box.right);
    for outline in outlines {
        vertical_cunderline_projection(
            outline,
            baseline,
            xheight,
            baseline_offset,
            &mut lower,
            &mut middle,
            &mut upper,
        );
    }
    let mut cells = Vec::new();
    let mut x = blob_box.left;
    while x < blob_box.right {
        if middle.pile_count(x) > 0 {
            let mut y = x + 1;
            while y < blob_box.right && middle.pile_count(y) > 0 {
                y += 1;
            }
            cells.push((x, y));
            x = y;
        }
        x += 1;
    }
    cells
}

/// `most_overlapping_row` (underlin.cpp:103): the row of `rows` the blob lies
/// on most. The C++ walks the row list from its cycle point, which can wrap
/// back to the first row, and stops when the rows are past the blob.
pub fn most_overlapping_row(rows: &[ToRow], blob_box: &GridBox) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let n = rows.len();
    let x = ((blob_box.left + blob_box.right) / 2) as f32;
    // `QSPLINE::y` returns a float in the C++; the port's takes the x as f64.
    let baseline_y = |i: usize| rows[i].baseline.y(f64::from(x)) as f32;
    let mut best_row: Option<usize> = None;
    let mut best_over = f32::MIN;
    let mut i = 0usize;
    let mut cycled = false;
    let advance = |i: &mut usize, cycled: &mut bool| {
        *i += 1;
        if *i >= n {
            *i = 0;
            *cycled = true;
        }
    };
    // Rows whose descender reaches past the blob's top are already too low.
    while baseline_y(i) + rows[i].descdrop > f32::from(blob_box.top as i16) && !cycled {
        best_row = Some(i);
        best_over = f32::from(blob_box.top as i16) - baseline_y(i) + rows[i].descdrop;
        advance(&mut i, &mut cycled);
    }
    // Then the rows the blob's x-height actually reaches.
    while baseline_y(i) + rows[i].xheight + rows[i].ascrise >= f32::from(blob_box.bottom as i16)
        && !cycled
    {
        let mut overlap = baseline_y(i) + rows[i].xheight + rows[i].ascrise;
        let blob_top = f32::from(blob_box.top as i16);
        let blob_bottom = f32::from(blob_box.bottom as i16);
        if blob_top < overlap {
            overlap = blob_top;
        }
        if blob_bottom > baseline_y(i) + rows[i].descdrop {
            overlap -= blob_bottom;
        } else {
            overlap -= baseline_y(i) + rows[i].descdrop;
        }
        if overlap > best_over {
            best_over = overlap;
            best_row = Some(i);
        }
        advance(&mut i, &mut cycled);
    }
    if best_over < 0.0
        && baseline_y(i) + rows[i].xheight + rows[i].ascrise - f32::from(blob_box.bottom as i16)
            > best_over
    {
        best_row = Some(i);
    }
    best_row
}

/// `restore_underlined_blobs` (underlin.cpp:32): put back the parts of the
/// underlines that turn out to be text.
///
/// Each underline is matched to the row it lies on, its outline is projected to
/// find the x ranges whose middle band is inked, and at every such range wider
/// than the chop error the blob is cut twice — once at the range's start and
/// once at its end — so that the piece between them can go back into the row as
/// text. What is left over stays an underline. The C++ stops the whole pass when
/// an underline has no row at all, leaving the underlines it has not reached.
pub fn restore_underlined_blobs(
    to_block: &mut crate::textord::workingpartset::ToBlock,
    blobs: &mut Vec<PartBlob>,
    outlines: &mut Vec<CBlob>,
    page_height: i32,
    params: &crate::textord::TextordParams,
) {
    if to_block.rows.is_empty() {
        return; // Do not crash when there are no rows.
    }
    let underlines = std::mem::take(&mut to_block.underlines);
    let mut residuals: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < underlines.len() {
        let u = underlines[i];
        let Some(outline) = blobs[u].outline else {
            residuals.push(u);
            i += 1;
            continue;
        };
        let blob_box = outlines[outline].bounding_box();
        let Some(row_index) = most_overlapping_row(&to_block.rows, &blob_box) else {
            // The C++ gives up on the whole pass here, leaving the underlines it
            // has not looked at yet in the block's list.
            to_block.underlines = residuals;
            to_block.underlines.extend_from_slice(&underlines[i..]);
            return;
        };
        let baseline = to_block.rows[row_index].baseline.clone();
        let xheight = to_block.rows[row_index].xheight;
        let cells = find_underlined_blobs(
            &blob_box,
            &outlines[outline].outlines,
            &baseline,
            xheight,
            xheight * params.underline_offset as f32,
        );
        let pitch = params.fp_chop_error as f32 + 0.5;
        let mut u_line: Option<usize> = Some(outline);
        let mut right: Vec<COutline> = Vec::new();
        for (x, y) in cells {
            if y - x > params.fp_chop_error + 1 {
                let mut left: Vec<COutline> = Vec::new();
                split_to_blob(
                    u_line.map(|c| &outlines[c]),
                    x,
                    pitch,
                    &mut left,
                    &mut right,
                );
                if !left.is_empty() {
                    residuals.push(push_new_blob(blobs, outlines, left));
                }
                // The cell's far end is cut with no blob of its own: whatever is
                // still to the right of it becomes the row's text.
                let mut text: Vec<COutline> = Vec::new();
                split_to_blob(None, y, pitch, &mut text, &mut right);
                if !text.is_empty() {
                    let source = push_new_blob(blobs, outlines, text);
                    let new_box = blobs[source].bbox;
                    // `row->insert_blob` (underlin.cpp:74) keeps the row in x
                    // order; appending would leave the restored piece behind
                    // blobs that start further right.
                    crate::textord::makerow::insert_blob_sorted(
                        &mut to_block.rows[row_index].blobs,
                        crate::textord::makerow::BlobBox {
                            x: new_box.left,
                            // The row's boxes are top-down.
                            y: page_height - new_box.top,
                            w: new_box.width(),
                            h: new_box.height(),
                            source: Some(source),
                            ..crate::textord::makerow::BlobBox::new(0, 0, 0, 0)
                        },
                    );
                }
                u_line = None; // No more blobs to add.
            }
        }
        if !right.is_empty() {
            let mut left: Vec<COutline> = Vec::new();
            split_to_blob(None, blob_box.right, pitch, &mut left, &mut right);
            if !left.is_empty() {
                residuals.push(push_new_blob(blobs, outlines, left));
            }
        }
        i += 1;
    }
    to_block.underlines = residuals;
}

/// Wrap a set of chopped outlines in a new blob of the arena — the C++'s
/// `new BLOBNBOX(new C_BLOB(&coutlines))` — and return its index.
fn push_new_blob(
    blobs: &mut Vec<PartBlob>,
    outlines: &mut Vec<CBlob>,
    loops: Vec<COutline>,
) -> usize {
    let ci = outlines.len();
    let blob = CBlob::new(loops);
    let bbox = blob.bounding_box();
    outlines.push(blob);
    let bi = blobs.len();
    blobs.push(PartBlob {
        bbox,
        outline: Some(ci),
        ..Default::default()
    });
    bi
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccstruct::coutln::CBlob;
    use crate::ccstruct::quspline::Qspline;
    use crate::textord::scanedg::block_edges;

    /// A flat baseline at `y`: one piece whose coefficients are (a, b, c) with
    /// the line being a*x² + b*x + c.
    fn flat_baseline(y: f32) -> Qspline {
        Qspline::from_parts(1, &[0, 1000], &[0.0, 0.0, f64::from(y)])
    }

    fn row_at(baseline_y: f32, xheight: f32) -> ToRow {
        ToRow {
            baseline: flat_baseline(baseline_y),
            xheight,
            ascrise: 4.0,
            descdrop: 2.0,
            ..Default::default()
        }
    }

    /// A bar sitting below the baseline puts its ink in the lower band.
    #[test]
    fn ink_below_the_baseline_lands_in_the_lower_band() {
        use crate::ccstruct::coutln::CBlob;
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;

        let mut pix = PixBinary::new(20, 20);
        for y in 10..12 {
            for x in 2..18 {
                pix.set(x, y);
            }
        }
        let loops = block_edges(&pix);
        let blob = CBlob::new(loops);
        let bbox = blob.bounding_box();
        // The baseline sits above the bar, so the bar is all descender.
        let baseline = flat_baseline((bbox.top + 4) as f32);
        let mut lower = Stats::new(bbox.left, bbox.right);
        let mut middle = Stats::new(bbox.left, bbox.right);
        let mut upper = Stats::new(bbox.left, bbox.right);
        for outline in &blob.outlines {
            vertical_cunderline_projection(
                outline,
                &baseline,
                10.0,
                0.0,
                &mut lower,
                &mut middle,
                &mut upper,
            );
        }
        let lower_ink: i32 = (bbox.left..bbox.right).map(|x| lower.pile_count(x)).sum();
        let middle_ink: i32 = (bbox.left..bbox.right).map(|x| middle.pile_count(x)).sum();
        assert!(lower_ink > 0, "the bar's ink is below the baseline");
        assert_eq!(middle_ink, 0, "nothing of it is in the x-height band");
    }

    /// The chop cells cover exactly the x range whose middle band is inked.
    #[test]
    fn the_chop_cells_cover_the_inked_band() {
        use crate::ccstruct::coutln::CBlob;
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;

        let mut pix = PixBinary::new(24, 20);
        // A tall bar through the middle band, with a gap in the middle.
        for y in 6..14 {
            for x in 2..10 {
                pix.set(x, y);
            }
            for x in 14..22 {
                pix.set(x, y);
            }
        }
        let loops = block_edges(&pix);
        assert_eq!(loops.len(), 2, "two bars");
        let blob = CBlob::new(loops.clone());
        let bbox = blob.bounding_box();
        let baseline = flat_baseline((bbox.bottom + 2) as f32);
        let cells = find_underlined_blobs(&bbox, &blob.outlines, &baseline, 8.0, 0.0);
        assert!(!cells.is_empty(), "the bars' bands are inked");
        for (x0, x1) in &cells {
            assert!(x1 > x0, "a cell covers some x");
            assert!(*x0 >= bbox.left && *x1 <= bbox.right, "inside the blob");
        }
    }

    fn bar(
        x0: i32,
        x1: i32,
        y0: i32,
        y1: i32,
        w: i32,
        h: i32,
    ) -> (CBlob, crate::pix::binary::PixBinary) {
        use crate::pix::binary::PixBinary;
        let mut pix = PixBinary::new(w, h);
        for y in y0..y1 {
            for x in x0..x1 {
                pix.set(x, y);
            }
        }
        let loops = block_edges(&pix);
        (CBlob::new(loops), pix)
    }

    /// An underline with no ink in its middle band is a real underline, and the
    /// pass drops it: only the remnants of a blob that was cut stay in the
    /// block's underline list, so a blob that was never cut leaves nothing.
    #[test]
    fn an_underline_with_no_text_is_dropped() {
        use crate::textord::workingpartset::ToBlock;
        let page_height = 20;
        let (blob, _) = bar(2, 22, 14, 16, 24, page_height);
        let bbox = blob.bounding_box();
        let mut outlines = vec![blob];
        let mut blobs = vec![PartBlob {
            bbox,
            outline: Some(0),
            ..Default::default()
        }];
        // The baseline sits above the bar, so the bar is all descender and its
        // middle band is empty.
        let mut to_block = ToBlock {
            rows: vec![row_at((bbox.top + 4) as f32, 4.0)],
            underlines: vec![0],
            ..Default::default()
        };
        restore_underlined_blobs(
            &mut to_block,
            &mut blobs,
            &mut outlines,
            page_height,
            &crate::textord::TextordParams::default(),
        );
        assert!(
            to_block.underlines.is_empty(),
            "a real underline is dropped, as the C++ deletes it"
        );
        assert!(to_block.rows[0].blobs.is_empty(), "no text came back");
    }

    /// Ink in the underline's middle band is cut out and put back in the row.
    #[test]
    fn text_in_the_middle_band_goes_back_into_its_row() {
        use crate::textord::workingpartset::ToBlock;
        let page_height = 24;
        let (blob, _) = bar(2, 24, 6, 16, 28, page_height);
        let bbox = blob.bounding_box();
        let mut outlines = vec![blob];
        let mut blobs = vec![PartBlob {
            bbox,
            outline: Some(0),
            ..Default::default()
        }];
        // The baseline sits just inside the bar's bottom, so the bar covers the
        // middle band across its whole width.
        let mut to_block = ToBlock {
            rows: vec![row_at((bbox.bottom + 2) as f32, 4.0)],
            underlines: vec![0],
            ..Default::default()
        };
        restore_underlined_blobs(
            &mut to_block,
            &mut blobs,
            &mut outlines,
            page_height,
            &crate::textord::TextordParams::default(),
        );
        assert!(
            !to_block.rows[0].blobs.is_empty(),
            "the inked band came back as text"
        );
        assert!(
            blobs.len() > 1,
            "the pieces are new blobs in the arena: {}",
            blobs.len()
        );
    }

    /// A blob below every row leaves the walk wrapping back to the first row,
    /// which is what the C++'s list iterators do.
    #[test]
    fn a_blob_below_every_row_wraps_to_the_first() {
        let rows = vec![row_at(100.0, 10.0), row_at(50.0, 10.0)];
        let blob = GridBox {
            left: 0,
            bottom: 6,
            right: 10,
            top: 10,
        };
        assert_eq!(most_overlapping_row(&rows, &blob), Some(0));
    }

    /// Two inked stretches of the middle band make two chop cells.
    #[test]
    fn two_inked_bands_make_two_chop_cells() {
        use crate::pix::binary::PixBinary;
        let page_height = 20;
        // Two bars with a gap between them.
        let mut pix = PixBinary::new(28, page_height);
        for y in 6..16 {
            for x in 2..10 {
                pix.set(x, y);
            }
            for x in 14..22 {
                pix.set(x, y);
            }
        }
        let blob = CBlob::new(block_edges(&pix));
        let bbox = blob.bounding_box();
        let baseline = flat_baseline((bbox.bottom + 2) as f32);
        let cells = find_underlined_blobs(&bbox, &blob.outlines, &baseline, 4.0, 0.0);
        assert_eq!(cells.len(), 2, "two bands, two cells: {cells:?}");
        for (x, y) in &cells {
            assert!(y > x, "a cell covers some x");
        }
    }

    /// A block with no rows leaves the underlines untouched.
    #[test]
    fn an_empty_block_of_rows_leaves_underlines_alone() {
        use crate::textord::workingpartset::ToBlock;
        let page_height = 20;
        let (blob, _) = bar(2, 22, 14, 16, 24, page_height);
        let bbox = blob.bounding_box();
        let mut outlines = vec![blob];
        let mut blobs = vec![PartBlob {
            bbox,
            outline: Some(0),
            ..Default::default()
        }];
        let mut to_block = ToBlock {
            underlines: vec![0],
            ..Default::default()
        };
        restore_underlined_blobs(
            &mut to_block,
            &mut blobs,
            &mut outlines,
            page_height,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(to_block.underlines, vec![0], "nothing was consumed");
    }

    /// Ink in the middle band is cut out and the remnants stay underlines, while
    /// the piece between the cuts goes back into the row.
    #[test]
    fn cutting_leaves_remnants_in_the_underline_list() {
        use crate::pix::binary::PixBinary;
        use crate::textord::workingpartset::ToBlock;
        let page_height = 20;
        // A low bar all the way across, with a taller block over its middle.
        let mut pix = PixBinary::new(28, page_height);
        for y in 14..16 {
            for x in 2..22 {
                pix.set(x, y);
            }
        }
        for y in 8..16 {
            for x in 6..16 {
                pix.set(x, y);
            }
        }
        let blob = CBlob::new(block_edges(&pix));
        let bbox = blob.bounding_box();
        let mut outlines = vec![blob];
        let mut blobs = vec![PartBlob {
            bbox,
            outline: Some(0),
            ..Default::default()
        }];
        let mut to_block = ToBlock {
            rows: vec![row_at((bbox.bottom + 2) as f32, 4.0)],
            underlines: vec![0],
            ..Default::default()
        };
        restore_underlined_blobs(
            &mut to_block,
            &mut blobs,
            &mut outlines,
            page_height,
            &crate::textord::TextordParams::default(),
        );
        assert!(
            !to_block.rows[0].blobs.is_empty(),
            "the inked middle came back as text"
        );
        assert!(
            to_block.underlines.iter().all(|&i| i != 0),
            "the original underline was consumed: {:?}",
            to_block.underlines
        );
        assert!(
            !to_block.underlines.is_empty(),
            "its remnants stay underlines: {:?}",
            to_block.underlines
        );
    }

    /// A blob lying on the second row picks it.
    #[test]
    fn a_blob_picks_the_row_it_overlaps() {
        let rows = vec![row_at(100.0, 10.0), row_at(50.0, 10.0)];
        // A blob whose box sits around the second row's baseline.
        let blob = GridBox {
            left: 0,
            bottom: 48,
            right: 10,
            top: 62,
        };
        assert_eq!(most_overlapping_row(&rows, &blob), Some(1));
        // And one around the first.
        let blob = GridBox {
            left: 0,
            bottom: 98,
            right: 10,
            top: 112,
        };
        assert_eq!(most_overlapping_row(&rows, &blob), Some(0));
    }

    #[test]
    fn no_rows_means_no_row() {
        let blob = GridBox {
            left: 0,
            bottom: 0,
            right: 1,
            top: 1,
        };
        assert_eq!(most_overlapping_row(&[], &blob), None);
    }
}
