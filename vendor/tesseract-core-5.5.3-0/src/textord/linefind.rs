//! Port of the parts of textord/linefind.cpp that turn a line mask into the
//! rule-line `TabVector`s the tab finder consumes: the line blobs, the
//! intersections they touch, and the vectors themselves.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::pix::binary::PixBinary;
use crate::textord::alignedblob::{AlignedBlob, AlignedBlobParams};
use crate::textord::blobgrid::GridBox;
use crate::textord::colpartition::PartBlob;
use crate::textord::tabvector::TabVector;

/// linefind.cpp:41 — the spacing of the crack cut into every line so its boxes
/// break up.
pub const K_CRACK_SPACING: i32 = 100;
/// linefind.cpp:43 — the grid the line blobs are put into.
pub const K_LINE_FIND_GRID_SIZE: i32 = 50;
/// linefind.cpp:39 — the length a line must reach, as a fraction of its width.
pub const K_MIN_LINE_LENGTH_FRACTION: i32 = 4;

/// `NumTouchingIntersections` (linefind.cpp:133): how many connected
/// components of the intersection mask lie inside the line's box (given in the
/// mask's own coordinates).
pub fn num_touching_intersections(line_box: &GridBox, intersection_pix: Option<&PixBinary>) -> i32 {
    let Some(pix) = intersection_pix else {
        return 0;
    };
    let w = line_box.width().max(0);
    let h = line_box.height().max(0);
    if w == 0 || h == 0 {
        return 0;
    }
    let clipped = pix.crop(line_box.left, line_box.bottom, w, h);
    crate::pix::conncomp::pix_conn_comp(&clipped, 8).len() as i32
}

/// `CountPixelsAdjacentToLine` (linefind.cpp:151): the black pixels of the
/// non-line mask in a box grown by the line width across the line.
pub fn count_pixels_adjacent_to_line(
    line_width: i32,
    line_box: &GridBox,
    nonline_pix: &PixBinary,
) -> i32 {
    let (mut x, mut y) = (line_box.left, line_box.bottom);
    let (mut w, mut h) = (line_box.width(), line_box.height());
    if w > h {
        // A horizontal line: grow vertically.
        let bottom = nonline_pix.height.min(y + h + line_width);
        y = 0.max(y - line_width);
        h = bottom - y;
    } else {
        // A vertical line: grow horizontally.
        let right = nonline_pix.width.min(x + w + line_width);
        x = 0.max(x - line_width);
        w = right - x;
    }
    if w <= 0 || h <= 0 {
        return 0;
    }
    let clipped = nonline_pix.crop(x, y, w, h);
    clipped.count_black() as i32
}

/// `GetLineBoxes` (linefind.cpp:267): crack every line so the components break
/// up, take the connected components, and convert each to a blob — recording
/// the intersections it touches and flipping the coordinates so the same code
/// finds vertical and horizontal lines.
pub fn get_line_boxes(
    horizontal_lines: bool,
    pix_lines: &PixBinary,
    intersection_pix: Option<&PixBinary>,
) -> Vec<PartBlob> {
    // Put a single-pixel crack in every line at an arbitrary spacing.
    let mut cracked = pix_lines.clone();
    let (width, height) = (cracked.width, cracked.height);
    if horizontal_lines {
        for y in 0..height {
            let mut x = K_CRACK_SPACING;
            while x < width {
                cracked.clear(x, y);
                x += K_CRACK_SPACING;
            }
        }
    } else {
        let mut y = K_CRACK_SPACING;
        while y < height {
            for x in 0..width {
                cracked.clear(x, y);
            }
            y += K_CRACK_SPACING;
        }
    }
    let mut out: Vec<PartBlob> = Vec::new();
    for cc in crate::pix::conncomp::pix_conn_comp(&cracked, 8) {
        let bb = cc.bbox;
        // Note the box is in the mask's coordinates, so `bottom` is the min y.
        let mask_box = GridBox {
            left: bb.x,
            bottom: bb.y,
            right: bb.x + bb.w,
            top: bb.y + bb.h,
        };
        let mut blob = PartBlob {
            line_crossings: num_touching_intersections(&mask_box, intersection_pix),
            ..Default::default()
        };
        // Flip x and y for horizontal lines so one line finder serves both.
        if horizontal_lines {
            blob.bbox = GridBox {
                left: height - mask_box.top,
                bottom: mask_box.left,
                right: height - mask_box.bottom,
                top: mask_box.right,
            };
        } else {
            blob.bbox = GridBox {
                left: mask_box.left,
                bottom: height - mask_box.top,
                right: mask_box.right,
                top: height - mask_box.bottom,
            };
        }
        out.push(blob);
    }
    out
}

/// `RemoveUnusedLineSegments` (linefind.cpp:62): clear from the line mask the
/// segments that never became lines, flipping the coordinates back from the
/// tesseract frame (and, for horizontal lines, from the x/y flip).
pub fn remove_unused_line_segments(
    horizontal_lines: bool,
    blobs: &[PartBlob],
    line_pix: &mut PixBinary,
) {
    let height = line_pix.height;
    for b in blobs {
        if b.left_tab_type == crate::textord::colpartition::TabType::VLine {
            continue;
        }
        let boxed = b.bbox;
        let (x, y, w, h) = if horizontal_lines {
            (
                boxed.bottom,
                height - boxed.right,
                boxed.height(),
                boxed.width(),
            )
        } else {
            (
                boxed.left,
                height - boxed.top,
                boxed.width(),
                boxed.height(),
            )
        };
        for yy in y..(y + h) {
            for xx in x..(x + w) {
                if xx >= 0 && yy >= 0 && xx < line_pix.width && yy < line_pix.height {
                    line_pix.clear(xx, yy);
                }
            }
        }
    }
}

/// `SubtractLinesAndResidue` (linefind.cpp:93): take the lines out of the
/// source image, then the residue that touches them but lies outside the
/// non-line mask.
pub fn subtract_lines_and_residue(
    line_pix: &PixBinary,
    non_line_pix: &PixBinary,
    src_pix: &mut PixBinary,
) {
    // First remove the lines themselves.
    src_pix.subtract(line_pix);
    // Subtract the non-lines to get the residue.
    let mut residue = src_pix.clone();
    residue.subtract(non_line_pix);
    // Dilate the lines so they touch the residue, then seed fill to get it.
    let fat_line_pix = line_pix.dilate_brick(3, 3);
    let filled = PixBinary::seedfill_binary(&fat_line_pix, &residue, 8);
    // Subtract the residue from the image.
    src_pix.subtract(&filled);
}

/// `MaxStrokeWidth` (linefind.cpp:111): twice the maximum of the component's
/// distance function, which is the thickness of its thickest stroke. The
/// port runs a 4-connected Manhattan distance transform with the background
/// as the boundary, which is what the C++ asks Leptonica for.
pub fn max_stroke_width(pix: &PixBinary) -> i32 {
    let (w, h) = (pix.width, pix.height);
    if w <= 0 || h <= 0 {
        return 0;
    }
    let n = (w * h) as usize;
    let mut dist = vec![0i32; n];
    for y in 0..h {
        for x in 0..w {
            if pix.get(x, y) != 0 {
                dist[(y * w + x) as usize] = i32::MAX / 2;
            }
        }
    }
    // Forward pass.
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if dist[i] == 0 {
                continue;
            }
            let mut d = dist[i];
            if x > 0 {
                d = d.min(dist[i - 1] + 1);
            }
            if y > 0 {
                d = d.min(dist[i - w as usize] + 1);
            }
            dist[i] = d;
        }
    }
    // Backward pass.
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = (y * w + x) as usize;
            if dist[i] == 0 {
                continue;
            }
            let mut d = dist[i];
            if x + 1 < w {
                d = d.min(dist[i + 1] + 1);
            }
            if y + 1 < h {
                d = d.min(dist[i + w as usize] + 1);
            }
            dist[i] = d;
        }
    }
    dist.iter().copied().max().unwrap_or(0) * 2
}

/// `FilterFalsePositives` (linefind.cpp:183): drop the line candidates that
/// are too thick for their length, or that meet fewer than two intersections
/// and have too much non-line density around them. Returns the number of
/// components left.
pub fn filter_false_positives(
    resolution: i32,
    nonline_pix: &PixBinary,
    intersection_pix: Option<&PixBinary>,
    line_pix: &mut PixBinary,
) -> i32 {
    // linefind.cpp:45-54.
    const K_MIN_THICK_LINE_WIDTH: i32 = 12;
    const K_THICK_LENGTH_MULTIPLE: f64 = 0.75;
    const K_MAX_NON_LINE_DENSITY: f64 = 0.25;
    let min_thick_length = (f64::from(resolution) * K_THICK_LENGTH_MULTIPLE) as i32;
    let mut remaining = 0;
    for cc in crate::pix::conncomp::pix_conn_comp(line_pix, 8) {
        let bb = cc.bbox;
        let (w, h) = (bb.w.max(1), bb.h.max(1));
        let mut comp = PixBinary::new(w, h);
        for &(y, xl, xr) in &cc.runs {
            for x in xl..xr {
                let (lx, ly) = (x - bb.x, y - bb.y);
                if lx >= 0 && ly >= 0 && lx < w && ly < h {
                    comp.set(lx, ly);
                }
            }
        }
        let max_width = max_stroke_width(&comp);
        let boxed = GridBox {
            left: bb.x,
            bottom: bb.y,
            right: bb.x + bb.w,
            top: bb.y + bb.h,
        };
        let mut bad_line = false;
        if bb.w >= K_MIN_THICK_LINE_WIDTH
            && bb.h >= K_MIN_THICK_LINE_WIDTH
            && bb.w < min_thick_length
            && bb.h < min_thick_length
            && max_width > K_MIN_THICK_LINE_WIDTH
        {
            // Too thick for the length.
            bad_line = true;
        }
        if !bad_line && num_touching_intersections(&boxed, intersection_pix) < 2 {
            // Test the non-line density near the line.
            let nonline_count = count_pixels_adjacent_to_line(max_width, &boxed, nonline_pix);
            if f64::from(nonline_count) > f64::from(bb.h) * f64::from(bb.w) * K_MAX_NON_LINE_DENSITY
            {
                bad_line = true;
            }
        }
        if bad_line {
            // Not a good line.
            for y in bb.y..(bb.y + bb.h) {
                for x in bb.x..(bb.x + bb.w) {
                    if x >= 0 && y >= 0 && x < line_pix.width && y < line_pix.height {
                        line_pix.clear(x, y);
                    }
                }
            }
        } else {
            remaining += 1;
        }
    }
    remaining
}

/// The masks `GetLineMasks` produces: the line candidates and the definite
/// non-line areas around them, plus their intersections.
#[derive(Default)]
pub struct LineMasks {
    pub vline: Option<PixBinary>,
    pub non_vline: Option<PixBinary>,
    pub hline: Option<PixBinary>,
    pub non_hline: Option<PixBinary>,
    pub intersections: Option<PixBinary>,
    /// `pix_music_mask` — the music mask `filter_music` derives from the
    /// closed image and the line masks.
    pub music_mask: Option<PixBinary>,
}

/// `GetLineMasks` (linefind.cpp:456): close the small holes, cut out the solid
/// areas, then open in each direction to find the line candidates and the
/// non-line areas beside them.
pub fn get_line_masks(resolution: i32, src_pix: &PixBinary) -> LineMasks {
    // linefind.cpp:37/49.
    const K_THIN_LINE_FRACTION: i32 = 20;
    const K_MAX_LINE_RESIDUE: i32 = 6;
    let max_line_width = resolution / K_THIN_LINE_FRACTION;
    let min_line_length = resolution / K_MIN_LINE_LENGTH_FRACTION;
    let closing_brick = max_line_width / 3;
    // Close up the small holes so thickened text becomes solid and line breaks
    // are smoothed over.
    let pix_closed = src_pix.close_brick(closing_brick, closing_brick);
    // Open with a big box to find the solid areas, which are then subtracted.
    let pix_solid = pix_closed.open_brick(max_line_width, max_line_width);
    let pix_hollow = {
        let mut hollow = pix_closed.clone();
        hollow.subtract(&pix_solid);
        hollow
    };
    // Open in both directions to find lines at least 1 inch/kMinLineLengthFraction.
    let vline = pix_hollow.open_brick(1, min_line_length);
    let hline = pix_hollow.open_brick(min_line_length, 1);
    let mut v_empty = vline.is_zero();
    let mut h_empty = hline.is_zero();
    let mut masks = LineMasks::default();
    if !v_empty && !h_empty {
        // Music detection: a stave mask comes out of the bars and is taken out
        // of both line masks, which may leave them empty.
        let mut vline_mut = vline.clone();
        let mut hline_mut = hline.clone();
        masks.music_mask = filter_music(resolution, &pix_closed, &mut vline_mut, &mut hline_mut);
        if masks.music_mask.is_some() {
            v_empty = vline_mut.is_zero();
            h_empty = hline_mut.is_zero();
        }
        masks.vline = if v_empty { None } else { Some(vline_mut) };
        masks.hline = if h_empty { None } else { Some(hline_mut) };
    } else {
        masks.vline = if v_empty { None } else { Some(vline.clone()) };
        masks.hline = if h_empty { None } else { Some(hline.clone()) };
    }
    let mut pix_nonlines: Option<PixBinary> = None;
    let mut extra_non_hlines: Option<PixBinary> = None;
    if !v_empty {
        let vline = masks.vline.clone().expect("non-empty");
        let hline = masks.hline.clone();
        // Subtract both line candidates from the source to get the non-lines.
        let mut nonlines = src_pix.clone();
        nonlines.subtract(&vline);
        if !h_empty {
            let hline_mask = hline.clone().expect("non-empty");
            nonlines.subtract(&hline_mask);
            // Intersections indicate the likelihood of being a line.
            let mut intersections = vline.clone();
            intersections.and_assign(&hline_mask);
            masks.intersections = Some(intersections.clone());
            // Candidate vlines are not hlines, apart from the intersections.
            let mut extra = vline.clone();
            extra.subtract(&intersections);
            extra_non_hlines = Some(extra);
        }
        pix_nonlines = Some(nonlines.clone());
        let mut non_vline = nonlines.erode_brick(K_MAX_LINE_RESIDUE, 1);
        non_vline = PixBinary::seedfill_binary(&non_vline, &nonlines, 8);
        if !h_empty {
            // Candidate hlines are not vlines.
            if let Some(inter) = &masks.intersections {
                non_vline.or_assign(&hline.expect("non-empty"));
                non_vline.subtract(inter);
            }
        }
        let mut vline_mut = vline.clone();
        if filter_false_positives(
            resolution,
            &non_vline,
            masks.intersections.as_ref(),
            &mut vline_mut,
        ) > 0
        {
            masks.vline = Some(vline_mut);
            masks.non_vline = Some(non_vline);
        } else {
            // No candidates left.
            masks.vline = None;
        }
    } else {
        masks.vline = None;
    }
    if !h_empty {
        let hline = masks.hline.clone().expect("non-empty");
        let nonlines = pix_nonlines.clone().unwrap_or_else(|| src_pix.clone());
        let mut non_hline = nonlines.erode_brick(1, K_MAX_LINE_RESIDUE);
        non_hline = PixBinary::seedfill_binary(&non_hline, &nonlines, 8);
        if let Some(extra) = extra_non_hlines {
            non_hline.or_assign(&extra);
        }
        let mut hline_mut = hline.clone();
        if filter_false_positives(
            resolution,
            &non_hline,
            masks.intersections.as_ref(),
            &mut hline_mut,
        ) > 0
        {
            masks.hline = Some(hline_mut);
            masks.non_hline = Some(non_hline);
        } else {
            masks.hline = None;
        }
    } else {
        masks.hline = None;
    }
    masks
}

/// `FindAndRemoveVLines` (linefind.cpp:595): turn the vertical line mask into
/// TabVectors, remove the segments that did not become lines and take them and
/// their residue out of the source. Returns the vectors and the summed
/// vertical direction, writing the cleaned masks back.
pub fn find_and_remove_vlines(
    masks: &mut LineMasks,
    src_pix: &mut PixBinary,
) -> (Vec<TabVector>, i32, i32) {
    let (Some(vline), Some(non_vline)) = (masks.vline.clone(), masks.non_vline.clone()) else {
        return (Vec::new(), 0, 1);
    };
    let width = src_pix.width;
    let height = src_pix.height;
    let mut blobs = get_line_boxes(false, &vline, masks.intersections.as_ref());
    let (mut vectors, vertical_x, vertical_y) =
        find_line_vectors((0, 0), (width, height), &mut blobs);
    if vectors.is_empty() {
        masks.vline = None;
        return (Vec::new(), vertical_x, vertical_y);
    }
    if let Some(mut linemask) = masks.vline.clone() {
        remove_unused_line_segments(false, &blobs, &mut linemask);
        masks.vline = Some(linemask);
    }
    subtract_lines_and_residue(&vline, &non_vline, src_pix);
    // Merge the vectors that are close and on the same side.
    let shrink = shrink_pair(vertical_x, vertical_y);
    let empty_grid = crate::textord::blobgrid::BlobGrid::new(1, (0, 0), (1, 1));
    TabVector::merge_similar_tab_vectors(shrink, &mut vectors, &empty_grid, &[]);
    (vectors, vertical_x, vertical_y)
}

/// `FindAndRemoveHLines` (linefind.cpp:630): the horizontal twin of
/// `find_and_remove_vlines`, flipping x and y on the way in and the vectors
/// back on the way out.
pub fn find_and_remove_hlines(
    masks: &mut LineMasks,
    src_pix: &mut PixBinary,
    vertical_x: i32,
    vertical_y: i32,
) -> (Vec<TabVector>, i32, i32) {
    let (Some(hline), Some(non_hline)) = (masks.hline.clone(), masks.non_hline.clone()) else {
        return (Vec::new(), vertical_x, vertical_y);
    };
    let width = src_pix.width;
    let height = src_pix.height;
    let mut blobs = get_line_boxes(true, &hline, masks.intersections.as_ref());
    // The bounds are swapped, as the coordinates are flipped for hlines.
    let (mut vectors, vx, vy) = find_line_vectors((0, 0), (height, width), &mut blobs);
    if vectors.is_empty() {
        masks.hline = None;
        return (Vec::new(), vertical_x, vertical_y);
    }
    if let Some(mut linemask) = masks.hline.clone() {
        remove_unused_line_segments(true, &blobs, &mut linemask);
        masks.hline = Some(linemask);
    }
    subtract_lines_and_residue(&hline, &non_hline, src_pix);
    let shrink = shrink_pair(vertical_x, vertical_y);
    let empty_grid = crate::textord::blobgrid::BlobGrid::new(1, (0, 0), (1, 1));
    TabVector::merge_similar_tab_vectors(shrink, &mut vectors, &empty_grid, &[]);
    // x and y were flipped for horizontal lines, so flip the vectors back.
    for v in vectors.iter_mut() {
        v.xy_flip();
    }
    let _ = (vx, vy);
    (vectors, vertical_x, vertical_y)
}

/// `AlignedBlobParams::set_vertical` (alignedblob.cpp:140) shrunk form, used by
/// the vector merging.
fn shrink_pair(vertical_x: i32, vertical_y: i32) -> (i32, i32) {
    set_vertical(vertical_x, vertical_y)
}

/// `LineFinder::FindAndRemoveLines` (linefind.cpp:674): the whole line-finding
/// pass — build the masks, turn the vertical then the horizontal candidates
/// into TabVectors, and take the lines, their joins and their residue out of
/// the source image. Returns the vertical and horizontal rule vectors and the
/// summed vertical direction.
pub fn find_and_remove_lines(
    resolution: i32,
    src_pix: &mut PixBinary,
) -> (Vec<TabVector>, Vec<TabVector>, i32, i32) {
    let mut masks = get_line_masks(resolution, src_pix);
    let (v_lines, vertical_x, vertical_y) = find_and_remove_vlines(&mut masks, src_pix);
    // Recompute the intersections and re-filter the false positive hlines.
    if let (Some(vline), Some(hline)) = (masks.vline.clone(), masks.hline.clone()) {
        let mut intersections = vline.clone();
        intersections.and_assign(&hline);
        if let (Some(non_hline), Some(mut hline_mask)) =
            (masks.non_hline.clone(), masks.hline.clone())
        {
            if filter_false_positives(
                resolution,
                &non_hline,
                Some(&intersections),
                &mut hline_mask,
            ) == 0
            {
                masks.hline = None;
            } else {
                masks.hline = Some(hline_mask);
            }
        }
        masks.intersections = Some(intersections);
    }
    let (h_lines, _, _) = find_and_remove_hlines(&mut masks, src_pix, vertical_x, vertical_y);
    // Remove the joins where the lines cross, and the residue around them.
    if let (Some(vline), Some(hline)) = (masks.vline.as_ref(), masks.hline.as_ref()) {
        let mut intersections = vline.clone();
        intersections.and_assign(hline);
        let join_residue = intersections.dilate_brick(5, 5);
        let filled = PixBinary::seedfill_binary(&join_residue, src_pix, 8);
        src_pix.subtract(&filled);
    }
    (v_lines, h_lines, vertical_x, vertical_y)
}

/// `FilterMusic` (linefind.cpp:376): a mask of the music staves — the vertical
/// bars are the lines with at least five joins within the stave height; the
/// mask is grown over the closed image and the components that are not mostly
/// pixels are dropped. The music is taken out of the line masks, which may
/// leave them empty. Returns None when no music was found.
pub fn filter_music(
    resolution: i32,
    pix_closed: &PixBinary,
    pix_vline: &mut PixBinary,
    pix_hline: &mut PixBinary,
) -> Option<PixBinary> {
    // linefind.cpp:56/58.
    const K_MAX_STAVE_HEIGHT: f64 = 1.0;
    const K_MIN_MUSIC_PIXEL_FRACTION: f64 = 0.75;
    let max_stave_height = (f64::from(resolution) * K_MAX_STAVE_HEIGHT) as i32;
    let mut intersections = pix_vline.clone();
    intersections.and_assign(pix_hline);
    let mut music_mask = PixBinary::new(pix_vline.width, pix_vline.height);
    let mut any_bar = false;
    // Find the music bars: at least 5 joins per max_stave_height of height.
    for cc in crate::pix::conncomp::pix_conn_comp(pix_vline, 8) {
        let bb = cc.bbox;
        let boxed = GridBox {
            left: bb.x,
            bottom: bb.y,
            right: bb.x + bb.w,
            top: bb.y + bb.h,
        };
        let joins = num_touching_intersections(&boxed, Some(&intersections));
        if joins >= 5 && (joins - 1) * max_stave_height >= 4 * bb.h {
            // A music bar: add it to the mask.
            any_bar = true;
            for y in bb.y..(bb.y + bb.h) {
                for x in bb.x..(bb.x + bb.w) {
                    music_mask.set(x, y);
                }
            }
        }
    }
    if !any_bar {
        return None;
    }
    // Use the bars as a seed over the closed image to get the staves.
    let mut mask = PixBinary::seedfill_binary(&music_mask, pix_closed, 8);
    // Filter out the false positives: a music component is mostly pixels.
    for cc in crate::pix::conncomp::pix_conn_comp(&mask, 8) {
        let bb = cc.bbox;
        let (w, h) = (bb.w.max(0), bb.h.max(0));
        if w == 0 || h == 0 {
            continue;
        }
        let music_pixels = mask.crop(bb.x, bb.y, w, h).count_black();
        let all_pixels = pix_closed.crop(bb.x, bb.y, w, h).count_black();
        if (music_pixels as f64) < K_MIN_MUSIC_PIXEL_FRACTION * all_pixels as f64 {
            for y in bb.y..(bb.y + bb.h) {
                for x in bb.x..(bb.x + bb.w) {
                    if x >= 0 && y >= 0 && x < mask.width && y < mask.height {
                        mask.clear(x, y);
                    }
                }
            }
        }
    }
    if mask.is_zero() {
        return None;
    }
    pix_vline.subtract(&mask);
    pix_hline.subtract(&mask);
    Some(mask)
}

/// `AlignedBlobParams::set_vertical` (alignedblob.cpp:140): fit the vertical
/// into the 16-bit coordinates the vectors use.
fn set_vertical(vertical_x: i32, vertical_y: i32) -> (i32, i32) {
    let mut factor = 1;
    if vertical_y > i16::MAX as i32 {
        factor = vertical_y / i16::MAX as i32 + 1;
    }
    (vertical_x / factor, vertical_y / factor)
}

/// `AlignedBlobParams(int vertical_x, int vertical_y, int width)`
/// (alignedblob.cpp:121): the parameters for finding vertical lines, which the
/// line finder uses.
fn vertical_line_params(vertical_x: i32, vertical_y: i32, width: i32) -> AlignedBlobParams {
    // alignedblob.cpp:53-64.
    const K_VLINE_ALIGNMENT: i32 = 3;
    const K_VLINE_GUTTER: i32 = 1;
    const K_VLINE_SEARCH_SIZE: i32 = 150;
    const K_VLINE_MIN_LENGTH: i32 = 300;
    AlignedBlobParams {
        gutter_fraction: 0.0,
        right_tab: false,
        ragged: false,
        alignment: crate::textord::tabvector::TabAlignment::Separator,
        confirmed_type: crate::textord::colpartition::TabType::VLine,
        max_v_gap: K_VLINE_SEARCH_SIZE,
        min_gutter: K_VLINE_GUTTER,
        l_align_tolerance: K_VLINE_ALIGNMENT.max(width),
        r_align_tolerance: K_VLINE_ALIGNMENT.max(width),
        min_points: 1,
        min_length: K_VLINE_MIN_LENGTH,
        vertical: set_vertical(vertical_x, vertical_y),
    }
}

/// `FindLineVectors` (linefind.cpp:325): put the line blobs into a grid and
/// find the vertical alignment from each one that is not yet used, freezing
/// the vectors made. Returns them along with the summed vertical direction.
pub fn find_line_vectors(
    bleft: (i32, i32),
    tright: (i32, i32),
    blobs: &mut [PartBlob],
) -> (Vec<TabVector>, i32, i32) {
    let mut grid = crate::textord::blobgrid::BlobGrid::new(K_LINE_FIND_GRID_SIZE, bleft, tright);
    for b in blobs.iter_mut() {
        b.left_tab_type = crate::textord::colpartition::TabType::MaybeAligned;
        b.left_rule = bleft.0;
        b.right_rule = tright.0;
        b.left_crossing_rule = bleft.0;
        b.right_crossing_rule = tright.0;
        let boxed = b.bbox;
        grid.insert_box(boxed, false, true);
    }
    if blobs.is_empty() {
        return (Vec::new(), 0, 1);
    }
    let mut vertical_x = 0;
    let mut vertical_y = 1;
    let mut vectors: Vec<TabVector> = Vec::new();
    let boxes: Vec<GridBox> = blobs.iter().map(|b| b.bbox).collect();
    for i in 0..blobs.len() {
        if blobs[i].left_tab_type != crate::textord::colpartition::TabType::MaybeAligned {
            continue;
        }
        let boxed = blobs[i].bbox;
        let params = vertical_line_params(vertical_x, vertical_y, boxed.width());
        let aligned = AlignedBlob::new(&grid);
        let vector = aligned.find_vertical_alignment(
            params,
            blobs,
            &boxes,
            i,
            &mut vertical_x,
            &mut vertical_y,
        );
        if let Some(mut v) = vector {
            v.freeze();
            vectors.push(v);
        }
    }
    (vectors, vertical_x, vertical_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_mask_becomes_blobs_flipped_into_page_coordinates() {
        // A vertical line 4 px wide and 30 tall at (10, 5) in mask coords.
        let mut mask = PixBinary::new(60, 40);
        for y in 5..35 {
            for x in 10..14 {
                mask.set(x, y);
            }
        }
        let blobs = get_line_boxes(false, &mask, None);
        assert_eq!(blobs.len(), 1, "one component");
        // Flipped: bottom = height - top = 40 - 35 = 5, top = 40 - 5 = 35.
        assert_eq!(blobs[0].bbox.left, 10);
        assert_eq!(blobs[0].bbox.right, 14);
        assert_eq!(blobs[0].bbox.bottom, 5);
        assert_eq!(blobs[0].bbox.top, 35);
        assert_eq!(blobs[0].line_crossings, 0);
    }

    #[test]
    fn the_crack_splits_a_long_line() {
        // A horizontal line 250 wide gets cracks at x = 100 and 200.
        let mut mask = PixBinary::new(250, 10);
        for y in 0..4 {
            for x in 0..250 {
                mask.set(x, y);
            }
        }
        let blobs = get_line_boxes(true, &mask, None);
        assert_eq!(blobs.len(), 3, "cracked into three pieces");
    }

    #[test]
    fn intersections_inside_the_box_are_counted() {
        let mut mask = PixBinary::new(60, 40);
        mask.set(11, 10);
        mask.set(13, 11);
        let boxed = GridBox {
            left: 10,
            bottom: 5,
            right: 14,
            top: 15,
        };
        assert_eq!(num_touching_intersections(&boxed, Some(&mask)), 2);
        assert_eq!(num_touching_intersections(&boxed, None), 0);
    }
}

/// Branches of the line finder's pure helpers that had no test: the missing
/// intersection mask, degenerate boxes, the two growth directions of
/// `count_pixels_adjacent_to_line`, and `max_stroke_width`.
#[cfg(test)]
mod branch_tests {
    use super::*;
    use crate::pix::binary::PixBinary;

    fn box_of(left: i32, bottom: i32, w: i32, h: i32) -> GridBox {
        GridBox {
            left,
            bottom,
            right: left + w,
            top: bottom + h,
        }
    }

    /// No intersection mask is no intersections, and a box with no area is none
    /// either — both are guarded before anything is cropped.
    #[test]
    fn intersections_need_a_mask_and_a_box_with_area() {
        let pix = PixBinary::new(10, 10);
        assert_eq!(num_touching_intersections(&box_of(2, 2, 4, 4), None), 0);
        assert_eq!(
            num_touching_intersections(&box_of(2, 2, 4, 4), Some(&pix)),
            0,
            "a blank mask has nothing to count"
        );
        assert_eq!(
            num_touching_intersections(&box_of(2, 2, 0, 4), Some(&pix)),
            0,
            "no width"
        );
        assert_eq!(
            num_touching_intersections(&box_of(2, 2, 4, 0), Some(&pix)),
            0,
            "no height"
        );
    }

    /// Two separate marks in the box are two components, and one mark is one.
    #[test]
    fn each_separate_intersection_mark_counts_once() {
        let mut pix = PixBinary::new(20, 20);
        pix.set(4, 4);
        assert_eq!(
            num_touching_intersections(&box_of(0, 0, 10, 10), Some(&pix)),
            1
        );
        pix.set(8, 8);
        assert_eq!(
            num_touching_intersections(&box_of(0, 0, 10, 10), Some(&pix)),
            2,
            "a second mark away from the first"
        );
        // Only what the box covers is counted.
        assert_eq!(
            num_touching_intersections(&box_of(0, 0, 5, 5), Some(&pix)),
            1
        );
    }

    /// A horizontal line's box grows vertically and a vertical one's grows
    /// horizontally, so the pixels counted beside it are the ones beside it.
    #[test]
    fn the_adjacent_pixel_count_grows_the_right_way() {
        // The box's coordinates are used as pixel coordinates for the crop, as
        // the C++ uses them, so a box at the origin grows over the first rows.
        // Two rows of ink as wide as the box are what the count sees.
        let mut pix = PixBinary::new(20, 20);
        for x in 0..10 {
            for y in 0..2 {
                pix.set(x, y);
            }
        }
        let horizontal = box_of(0, 0, 10, 2);
        let grown_up = count_pixels_adjacent_to_line(1, &horizontal, &pix);
        assert_eq!(grown_up, 20, "the two rows over the ten-wide box");

        // A vertical line's box instead grows across, so the columns over its
        // own x are what is counted.
        let mut side = PixBinary::new(20, 20);
        for y in 0..10 {
            for x in 0..2 {
                side.set(x, y);
            }
        }
        let vertical = box_of(0, 0, 2, 10);
        assert_eq!(count_pixels_adjacent_to_line(1, &vertical, &side), 20);

        // And a box with no area counts nothing.
        assert_eq!(
            count_pixels_adjacent_to_line(1, &box_of(0, 0, 0, 0), &pix),
            0
        );
    }

    /// The stroke width of nothing is nothing, a one-pixel line is thin, and a
    /// solid block is wider than the line.
    #[test]
    fn the_stroke_width_grows_with_the_ink() {
        let empty = PixBinary::new(8, 8);
        assert_eq!(max_stroke_width(&empty), 0, "no ink, no width");

        let mut thin = PixBinary::new(9, 9);
        for x in 0..9 {
            thin.set(x, 4);
        }
        let thin_width = max_stroke_width(&thin);
        assert!(
            (1..=2).contains(&thin_width),
            "a one-pixel line is thin, got {thin_width}"
        );

        let mut thick = PixBinary::new(9, 9);
        for y in 2..7 {
            for x in 2..7 {
                thick.set(x, y);
            }
        }
        assert!(
            max_stroke_width(&thick) > thin_width,
            "a five-by-five block is wider than a one-pixel line"
        );
    }
}
