//! Port of the parts of textord/imagefind.cpp the block finder drives: the
//! image-mask writes, the small-image cleanup and the text scan they use.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::pix::binary::PixBinary;
use crate::textord::blobgrid::GridBox;
use crate::textord::colpartition::{BlobRegionType, BlobTextFlowType};
use crate::textord::colpartitiongrid::ColPartitionGrid;

/// imagefind.h:39 — the padding a box gets while scanning for text.
pub const K_NOISE_PADDING: i32 = 4;
/// imagefind.cpp:47 — the smallest image worth keeping.
pub const K_MIN_IMAGE_FIND_SIZE: i32 = 100;

/// `ScanForOverlappingText` (imagefind.cpp:1024): whether strong text overlaps
/// the box. When no text at all lies in the padded box the box grows to the
/// padding, so a later pass can see it.
pub fn scan_for_overlapping_text(part_grid: &ColPartitionGrid, boxed: &mut GridBox) -> bool {
    let mut padded_box = *boxed;
    padded_box.pad(K_NOISE_PADDING, K_NOISE_PADDING);
    let mut any_text_in_padded_rect = false;
    for idx in part_grid.partitions_in_rect(&padded_box) {
        let part = part_grid.partition(idx);
        if !part.bbox.overlaps(&padded_box) {
            continue;
        }
        if matches!(
            part.flow,
            BlobTextFlowType::Chain | BlobTextFlowType::StrongChain
        ) {
            // Text intersects the box.
            any_text_in_padded_rect = true;
            if boxed.overlaps(&part.bbox) {
                return true;
            }
        }
    }
    if !any_text_in_padded_rect {
        *boxed = padded_box;
    }
    false
}

/// `MarkAndDeleteImageParts` (imagefind.cpp:1051): render the image parts onto
/// the mask — rotated to match it — except where they interfere with strong
/// text, then delete them from the grid.
pub fn mark_and_delete_image_parts(
    rerotate: (f32, f32),
    part_grid: &mut ColPartitionGrid,
    parts: &[usize],
    image_mask: Option<&mut PixBinary>,
) {
    let Some(mask) = image_mask else {
        return;
    };
    let imageheight = mask.height;
    for &idx in parts {
        let mut part_box = part_grid.partition(idx).bbox;
        let region = part_grid.partition(idx).blob_type();
        if !scan_for_overlapping_text(part_grid, &mut part_box)
            || region == BlobRegionType::RectImage
            || region == BlobRegionType::PolyImage
        {
            // Mark the box on the image; all coords are rotated to match it.
            part_box.rotate(rerotate);
            let (left, top) = (part_box.left, part_box.top);
            for y in (imageheight - top)..(imageheight - part_box.bottom) {
                for x in left..part_box.right {
                    if x >= 0 && y >= 0 && x < mask.width && y < mask.height {
                        mask.set(x, y);
                    }
                }
            }
        }
        // DeletePartition.
        part_grid.remove_partition(idx);
    }
}

/// `TransferImagePartsToImageMask` (imagefind.cpp:1083): take the noise, rect
/// image and poly image partitions out of the grid and render them onto the
/// mask, so a second image pass sees them as image and stops breaking the
/// image up.
pub fn transfer_image_parts_to_image_mask(
    rerotation: (f32, f32),
    part_grid: &mut ColPartitionGrid,
    image_mask: &mut PixBinary,
) {
    // Extract the image-like parts from the grid onto a temporary list.
    let mut parts: Vec<usize> = Vec::new();
    for idx in 0..part_grid.count_partitions() {
        let t = part_grid.partition(idx).blob_type();
        if t == BlobRegionType::Noise
            || t == BlobRegionType::RectImage
            || t == BlobRegionType::PolyImage
        {
            parts.push(idx);
        }
    }
    mark_and_delete_image_parts(rerotation, part_grid, &parts, Some(image_mask));
}

/// `DeleteSmallImages` (imagefind.cpp:1105): drop the rectangular image
/// partitions too small to be worth keeping. A poly image is evidence of
/// importance, so it is never dropped.
pub fn delete_small_images(part_grid: &mut ColPartitionGrid) {
    let count = part_grid.count_partitions();
    for idx in 0..count {
        if idx >= part_grid.count_partitions() {
            continue;
        }
        let part = part_grid.partition(idx);
        if part.blob_type() == BlobRegionType::RectImage {
            let (w, h) = (part.bbox.width(), part.bbox.height());
            if w < K_MIN_IMAGE_FIND_SIZE || h < K_MIN_IMAGE_FIND_SIZE {
                // Too small to keep: make it disappear.
                part_grid.remove_partition(idx);
            }
        }
    }
}

/// `ExpandImageLeft` (imagefind.cpp:645): the leftmost edge the image box may
/// grow to before it touches text that overlaps it vertically, limited by
/// `left_limit`.
pub fn expand_image_left(
    boxed: &GridBox,
    mut left_limit: i32,
    part_grid: &ColPartitionGrid,
) -> i32 {
    let search_box = GridBox {
        left: left_limit,
        bottom: boxed.bottom,
        right: boxed.left,
        top: boxed.top,
    };
    let mut found_any = false;
    // Search right to left for any text that overlaps.
    let mut hsearch = crate::textord::colpartitiongrid::ColPartitionGridSearch::new(part_grid);
    hsearch.start_side_search(boxed.left, boxed.bottom, boxed.top);
    while let Some(idx) = hsearch.next_side_search(true) {
        let part = part_grid.partition(idx);
        if matches!(
            part.flow,
            BlobTextFlowType::StrongChain | BlobTextFlowType::Chain
        ) {
            let part_box = part.bbox;
            if part_box.y_gap(boxed) < 0 {
                found_any = true;
                if part_box.right > left_limit && part_box.right < boxed.left {
                    left_limit = part_box.right;
                }
                break;
            }
        }
    }
    if found_any {
        // Search for the nearest text up to the one already found.
        left_limit = search_text_in_box(
            part_grid,
            &search_box,
            left_limit,
            &|part_box, limit| {
                part_box.y_gap(boxed) < 0 && part_box.right > limit && part_box.right < boxed.left
            },
            &|part_box, _limit| part_box.right,
        );
    }
    left_limit
}

/// `ExpandImageRight` (imagefind.cpp:681): the rightmost edge the image box may
/// grow to before it touches text overlapping it vertically.
pub fn expand_image_right(
    boxed: &GridBox,
    mut right_limit: i32,
    part_grid: &ColPartitionGrid,
) -> i32 {
    let search_box = GridBox {
        left: boxed.left,
        bottom: boxed.bottom,
        right: right_limit,
        top: boxed.top,
    };
    let mut found_any = false;
    let mut hsearch = crate::textord::colpartitiongrid::ColPartitionGridSearch::new(part_grid);
    hsearch.start_side_search(boxed.right, boxed.bottom, boxed.top);
    while let Some(idx) = hsearch.next_side_search(false) {
        let part = part_grid.partition(idx);
        if matches!(
            part.flow,
            BlobTextFlowType::StrongChain | BlobTextFlowType::Chain
        ) {
            let part_box = part.bbox;
            if part_box.y_gap(boxed) < 0 {
                found_any = true;
                if part_box.left < right_limit && part_box.left > boxed.right {
                    right_limit = part_box.left;
                }
                break;
            }
        }
    }
    if found_any {
        right_limit = search_text_in_box(
            part_grid,
            &search_box,
            right_limit,
            &|part_box, limit| {
                part_box.y_gap(boxed) < 0 && part_box.left < limit && part_box.left > boxed.right
            },
            &|part_box, _limit| part_box.left,
        );
    }
    right_limit
}

/// `ExpandImageBottom` (imagefind.cpp:717): the lowest edge the image box may
/// grow to before it touches text overlapping it horizontally.
pub fn expand_image_bottom(
    boxed: &GridBox,
    mut bottom_limit: i32,
    part_grid: &ColPartitionGrid,
) -> i32 {
    let search_box = GridBox {
        left: boxed.left,
        bottom: bottom_limit,
        right: boxed.right,
        top: boxed.bottom,
    };
    let mut found_any = false;
    // The vertical strip walk replaces the C++'s vertical search object.
    for idx in crate::textord::colpartitiongrid::vertical_strip_candidates(
        part_grid,
        boxed.left,
        boxed.right,
        boxed.bottom,
        false,
    ) {
        let part = part_grid.partition(idx);
        if matches!(
            part.flow,
            BlobTextFlowType::StrongChain | BlobTextFlowType::Chain
        ) {
            let part_box = part.bbox;
            if part_box.x_gap(boxed) < 0 {
                found_any = true;
                if part_box.top > bottom_limit && part_box.top < boxed.bottom {
                    bottom_limit = part_box.top;
                }
                break;
            }
        }
    }
    if found_any {
        bottom_limit = search_text_in_box(
            part_grid,
            &search_box,
            bottom_limit,
            &|part_box, limit| {
                part_box.x_gap(boxed) < 0 && part_box.top > limit && part_box.top < boxed.bottom
            },
            &|part_box, _limit| part_box.top,
        );
    }
    bottom_limit
}

/// `ExpandImageTop` (imagefind.cpp:753): the highest edge the image box may
/// grow to before it touches text overlapping it horizontally.
pub fn expand_image_top(boxed: &GridBox, mut top_limit: i32, part_grid: &ColPartitionGrid) -> i32 {
    let search_box = GridBox {
        left: boxed.left,
        bottom: boxed.top,
        right: boxed.right,
        top: top_limit,
    };
    let mut found_any = false;
    for idx in crate::textord::colpartitiongrid::vertical_strip_candidates(
        part_grid,
        boxed.left,
        boxed.right,
        boxed.top,
        true,
    ) {
        let part = part_grid.partition(idx);
        if matches!(
            part.flow,
            BlobTextFlowType::StrongChain | BlobTextFlowType::Chain
        ) {
            let part_box = part.bbox;
            if part_box.x_gap(boxed) < 0 {
                found_any = true;
                if part_box.bottom < top_limit && part_box.bottom > boxed.top {
                    top_limit = part_box.bottom;
                }
                break;
            }
        }
    }
    if found_any {
        top_limit = search_text_in_box(
            part_grid,
            &search_box,
            top_limit,
            &|part_box, limit| {
                part_box.x_gap(boxed) < 0 && part_box.bottom < limit && part_box.bottom > boxed.top
            },
            &|part_box, _limit| part_box.bottom,
        );
    }
    top_limit
}

/// The "search for the nearest text up to the one we already found" half of the
/// four `ExpandImage*` helpers: over the given box, take the best limit among
/// the text partitions that `accept` and whose `best_of` beats the limit.
fn search_text_in_box(
    part_grid: &ColPartitionGrid,
    search_box: &GridBox,
    mut limit: i32,
    accept: &dyn Fn(&GridBox, i32) -> bool,
    best_of: &dyn Fn(&GridBox, i32) -> i32,
) -> i32 {
    for idx in part_grid.partitions_in_rect(search_box) {
        let part = part_grid.partition(idx);
        if !matches!(
            part.flow,
            BlobTextFlowType::StrongChain | BlobTextFlowType::Chain
        ) {
            continue;
        }
        let part_box = part.bbox;
        if accept(&part_box, limit) {
            limit = best_of(&part_box, limit);
        }
    }
    limit
}

/// `ExpandImageDir` (imagefind.cpp:791): expand the box one step in the given
/// direction, returning the increase in area and writing the expanded box.
pub fn expand_image_dir(
    dir: crate::textord::colpartition::BlobNeighbourDir,
    im_box: &GridBox,
    limit_box: &GridBox,
    part_grid: &ColPartitionGrid,
) -> (i32, GridBox) {
    use crate::textord::colpartition::BlobNeighbourDir;
    let mut expanded = *im_box;
    match dir {
        BlobNeighbourDir::Left => {
            expanded.left = expand_image_left(im_box, limit_box.left, part_grid);
        }
        BlobNeighbourDir::Right => {
            expanded.right = expand_image_right(im_box, limit_box.right, part_grid);
        }
        BlobNeighbourDir::Above => {
            expanded.top = expand_image_top(im_box, limit_box.top, part_grid);
        }
        BlobNeighbourDir::Below => {
            expanded.bottom = expand_image_bottom(im_box, limit_box.bottom, part_grid);
        }
    }
    (expanded.area() - im_box.area(), expanded)
}

/// `MaximalImageBoundingBox` (imagefind.cpp:817): grow the image box in the
/// order of least area increase until all four directions have been used.
pub fn maximal_image_bounding_box(part_grid: &ColPartitionGrid, im_box: &mut GridBox) {
    use crate::textord::colpartition::BlobNeighbourDir;
    let dirs = [
        BlobNeighbourDir::Left,
        BlobNeighbourDir::Right,
        BlobNeighbourDir::Above,
        BlobNeighbourDir::Below,
    ];
    let limit_box = GridBox {
        left: part_grid.base.bleft.0,
        bottom: part_grid.base.bleft.1,
        right: part_grid.base.tright.0,
        top: part_grid.base.tright.1,
    };
    let mut text_box = *im_box;
    let mut dunnit = [false; 4];
    for _ in 0..4 {
        // Find the direction with the least area increase.
        let mut best_delta = -1;
        let mut best_dir = 0usize;
        let mut expanded_boxes = [*im_box; 4];
        for (i, &dir) in dirs.iter().enumerate() {
            if !dunnit[i] {
                let (area_delta, expanded) =
                    expand_image_dir(dir, &text_box, &limit_box, part_grid);
                expanded_boxes[i] = expanded;
                if best_delta < 0 || area_delta < best_delta {
                    best_delta = area_delta;
                    best_dir = i;
                }
            }
        }
        // Run the best and remember the direction.
        dunnit[best_dir] = true;
        text_box = expanded_boxes[best_dir];
    }
    *im_box = text_box;
}

/// `IntersectArea` (imagefind.cpp:952): the total area the parts cover inside
/// the box.
pub fn intersect_area(
    boxed: &GridBox,
    parts: &[crate::textord::colpartition::ColPartition],
) -> i32 {
    let mut intersect = 0;
    for image_part in parts {
        intersect += boxed.intersection(&image_part.bbox).area();
    }
    intersect
}

/// `TestWeakIntersectedPart` (imagefind.cpp:969): whether the partition is weak
/// text contained in the image box and more than half covered by its parts.
pub fn test_weak_intersected_part(
    im_box: &GridBox,
    parts: &[crate::textord::colpartition::ColPartition],
    part: &crate::textord::colpartition::ColPartition,
) -> bool {
    let p = part;
    if p.flow < BlobTextFlowType::StrongChain {
        // A weak partition intersects the box.
        let part_box = p.bbox;
        if im_box.contains_box(&part_box) {
            let area = part_box.area();
            let intersect = intersect_area(&part_box, parts);
            if area < 2 * intersect {
                return true;
            }
        }
    }
    false
}

/// `ExpandImageIntoParts` (imagefind.cpp:873): absorb the nearest
/// non-contained candidate into the image part, plus everything fully
/// contained in it, one step per call. Returns the new part index when it
/// absorbed something (the caller loops until it returns None), and leaves
/// the grid holding the merged partition.
pub fn expand_image_into_parts(
    max_image_box: &GridBox,
    part_grid: &mut ColPartitionGrid,
    part: usize,
) -> Option<usize> {
    let im_part_box = part_grid.partition(part).bbox;
    let mut best_part: Option<usize> = None;
    let mut best_dist = 0;
    let mut contained: Vec<usize> = Vec::new();
    for idx in part_grid.partitions_in_rect(max_image_box) {
        if idx == part {
            continue;
        }
        let p = part_grid.partition(idx);
        if p.flow == BlobTextFlowType::StrongChain
            || p.flow == BlobTextFlowType::TextOnImage
            || p.blob_type() == BlobRegionType::PolyImage
        {
            continue;
        }
        let cand_box = p.bbox;
        if !max_image_box.contains_box(&cand_box) || p.blob_type() == BlobRegionType::Noise {
            continue;
        }
        if im_part_box.contains_box(&cand_box) {
            // Eat it completely.
            contained.push(idx);
            continue;
        }
        let x_dist = cand_box.x_gap(&im_part_box).max(0);
        let y_dist = cand_box.y_gap(&im_part_box).max(0);
        let dist = x_dist * x_dist + y_dist * y_dist;
        if dist > cand_box.area() || dist > im_part_box.area() {
            continue; // Not close enough.
        }
        if best_part.is_none() || dist < best_dist {
            // We keep the nearest qualifier, which is not necessarily the
            // nearest.
            best_part = Some(idx);
            best_dist = dist;
        }
    }
    for idx in contained {
        part_grid.remove_partition(idx);
    }
    let candidate = best_part?;
    // It needs expanding, which can be done without touching text.
    let merged_box = im_part_box.union(&part_grid.partition(candidate).bbox);
    part_grid.remove_partition(candidate);
    part_grid.remove_partition(part);
    let merged = crate::textord::colpartition::ColPartition::fake_partition(
        merged_box,
        crate::textord::colpartition::PolyBlockType::Unknown,
        BlobRegionType::RectImage,
        BlobTextFlowType::Nontext,
    );
    let idx = part_grid.insert_partition(merged);
    Some(idx)
}

/// imagefind.cpp:40-45 — the rectangularity fractions and skew gradient.
pub const K_MIN_RECTANGULAR_FRACTION: f64 = 0.125;
pub const K_MAX_RECTANGULAR_FRACTION: f64 = 0.75;
pub const K_MAX_RECTANGULAR_GRADIENT: f64 = 0.1;

/// `HScanForEdge` (imagefind.cpp:56): walk the rows from `*y_start` by
/// `y_step` and report whether they show the pattern of a rectangle edge —
/// at least one row below `min_count`, then at most `mid_width` rows
/// between the counts, then a row above `max_count`. `*y_start` becomes the
/// first row that left the min phase.
#[allow(clippy::too_many_arguments)]
fn h_scan_for_edge(
    pix: &PixBinary,
    x_start: i32,
    x_end: i32,
    min_count: i32,
    mid_width: i32,
    max_count: i32,
    y_end: i32,
    y_step: i32,
    y_start: &mut i32,
) -> bool {
    let mut mid_rows = 0;
    let mut y = *y_start;
    while y != y_end {
        let mut pix_count = 0;
        for x in x_start..x_end {
            if x >= 0 && x < pix.width && y >= 0 && y < pix.height && pix.get(x, y) != 0 {
                pix_count += 1;
            }
        }
        if mid_rows == 0 && pix_count < min_count {
            y += y_step;
            continue; // In the min phase.
        }
        if mid_rows == 0 {
            *y_start = y; // Save where we came out of the min phase.
        }
        if pix_count > max_count {
            return true; // Found the pattern.
        }
        mid_rows += 1;
        if mid_rows > mid_width {
            break; // Middle too big.
        }
        y += y_step;
    }
    false
}

/// `VScanForEdge` (imagefind.cpp:93): the column-wise twin of
/// `h_scan_for_edge`.
#[allow(clippy::too_many_arguments)]
fn v_scan_for_edge(
    pix: &PixBinary,
    y_start: i32,
    y_end: i32,
    min_count: i32,
    mid_width: i32,
    max_count: i32,
    x_end: i32,
    x_step: i32,
    x_start: &mut i32,
) -> bool {
    let mut mid_cols = 0;
    let mut x = *x_start;
    while x != x_end {
        let mut pix_count = 0;
        for y in y_start..y_end {
            if x >= 0 && x < pix.width && y >= 0 && y < pix.height && pix.get(x, y) != 0 {
                pix_count += 1;
            }
        }
        if mid_cols == 0 && pix_count < min_count {
            x += x_step;
            continue; // In the min phase.
        }
        if mid_cols == 0 {
            *x_start = x; // Save where we came out of the min phase.
        }
        if pix_count > max_count {
            return true; // Found the pattern.
        }
        mid_cols += 1;
        if mid_cols > mid_width {
            break; // Middle too big.
        }
        x += x_step;
    }
    false
}

/// `pixNearlyRectangular` (imagefind.cpp:130): cut the edges that look like
/// extra bits — rows and columns outside the rectangle hold less than
/// `min_fraction` of the pixels, and just inside at least `max_fraction` —
/// until all four edges show that sharp density gradient. Returns the
/// rectangle, or None when no full rectangle is present.
pub fn pix_nearly_rectangular(pix: &PixBinary) -> Option<(i32, i32, i32, i32)> {
    let mut x_start = 0;
    let mut x_end = pix.width;
    let mut y_start = 0;
    let mut y_end = pix.height;
    let mut left_done = false;
    let mut right_done = false;
    let mut top_done = false;
    let mut bottom_done = false;
    loop {
        let mut any_cut = false;
        // Find the top/bottom edges.
        let width = x_end - x_start;
        let mut min_count = (f64::from(width) * K_MIN_RECTANGULAR_FRACTION) as i32;
        let mut max_count = (f64::from(width) * K_MAX_RECTANGULAR_FRACTION) as i32;
        let mut edge_width = (f64::from(width) * K_MAX_RECTANGULAR_GRADIENT) as i32;
        if h_scan_for_edge(
            pix,
            x_start,
            x_end,
            min_count,
            edge_width,
            max_count,
            y_end,
            1,
            &mut y_start,
        ) && !top_done
        {
            top_done = true;
            any_cut = true;
        }
        y_end -= 1;
        if h_scan_for_edge(
            pix, x_start, x_end, min_count, edge_width, max_count, y_start, -1, &mut y_end,
        ) && !bottom_done
        {
            bottom_done = true;
            any_cut = true;
        }
        y_end += 1;

        // Find the left/right edges.
        let height = y_end - y_start;
        min_count = (f64::from(height) * K_MIN_RECTANGULAR_FRACTION) as i32;
        max_count = (f64::from(height) * K_MAX_RECTANGULAR_FRACTION) as i32;
        edge_width = (f64::from(height) * K_MAX_RECTANGULAR_GRADIENT) as i32;
        if v_scan_for_edge(
            pix,
            y_start,
            y_end,
            min_count,
            edge_width,
            max_count,
            x_end,
            1,
            &mut x_start,
        ) && !left_done
        {
            left_done = true;
            any_cut = true;
        }
        x_end -= 1;
        if v_scan_for_edge(
            pix, y_start, y_end, min_count, edge_width, max_count, x_start, -1, &mut x_end,
        ) && !right_done
        {
            right_done = true;
            any_cut = true;
        }
        x_end += 1;
        if !any_cut {
            break;
        }
    }
    // All edges must show the sharp gradient for the full rectangle.
    if left_done && right_done && top_done && bottom_done {
        Some((x_start, y_start, x_end, y_end))
    } else {
        None
    }
}

/// `ConnCompAndRectangularize` (imagefind.cpp:201): the connected components
/// of the image mask, each with the component in its own pix. A component
/// that is nearly rectangular is replaced by a solid rectangle covering
/// just the rectangle, which clips the extra bits merged onto it.
///
/// The C++ builds a Leptonica Boxa/Pixa pair; the port returns the box and
/// the component pix side by side.
pub fn conn_comp_and_rectangularize(pix: &PixBinary) -> Vec<(crate::pix::rect::Box, PixBinary)> {
    let mut out: Vec<(crate::pix::rect::Box, PixBinary)> = Vec::new();
    for cc in crate::pix::conncomp::pix_conn_comp(pix, 8) {
        let bb = cc.bbox;
        // Render the component into its own pix.
        let mut comp = PixBinary::new(bb.w.max(1), bb.h.max(1));
        for &(y, xl, xr) in &cc.runs {
            for x in xl..xr {
                let (lx, ly) = (x - bb.x, y - bb.y);
                if lx >= 0 && ly >= 0 && lx < comp.width && ly < comp.height {
                    comp.set(lx, ly);
                }
            }
        }
        if let Some((x_start, y_start, x_end, y_end)) = pix_nearly_rectangular(&comp) {
            // A solid pix of the rectangle, and the box to match.
            let (w, h) = ((x_end - x_start).max(1), (y_end - y_start).max(1));
            let simple = PixBinary::new(w, h);
            let mut simple = simple;
            for y in 0..h {
                for x in 0..w {
                    simple.set(x, y);
                }
            }
            out.push((
                crate::pix::rect::Box::new(bb.x + x_start, bb.y + y_start, w, h),
                simple,
            ));
        } else {
            out.push((bb, comp));
        }
    }
    out
}

/// `FindImagePartitions` (imagefind.cpp:1136): turn each image component
/// into partitions — cut the text out of it, expand it to absorb fragmented
/// neighbours when it was not cut, eliminate the weak parts it swallows,
/// then put the parts into the grid chained top to bottom. Small
/// rectangular images go at the end.
#[allow(clippy::too_many_arguments)]
pub fn find_image_partitions(
    pix: &PixBinary,
    components: &[(crate::pix::rect::Box, PixBinary)],
    rotation: (f32, f32),
    rerotation: (f32, f32),
    part_grid: &mut ColPartitionGrid,
    blobs: &mut [crate::textord::colpartition::PartBlob],
    big_parts: &mut [usize],
) {
    let imageheight = pix.height;
    for (bb, comp) in components {
        let mut im_box = GridBox {
            left: bb.x,
            bottom: imageheight - bb.y - bb.h,
            right: bb.x + bb.w,
            top: imageheight - bb.y,
        };
        im_box.rotate(rotation); // Now matches all partitions and blobs.
        let mut part_list: Vec<crate::textord::colpartition::ColPartition> = Vec::new();
        divide_image_into_parts(
            &im_box,
            rotation,
            rerotation,
            comp,
            part_grid,
            &mut part_list,
        );
        if part_list.is_empty() {
            continue;
        }
        if part_list.len() == 1 {
            // It was not chopped up, so try expanding it to merge
            // fragmented image parts, as long as it avoids strong text.
            let part = part_list.remove(0);
            let mut text_box = im_box;
            maximal_image_bounding_box(part_grid, &mut text_box);
            let mut idx = part_grid.insert_partition(part);
            while let Some(next) = expand_image_into_parts(&text_box, part_grid, idx) {
                idx = next;
            }
            let part = part_grid.partition(idx).clone();
            part_grid.remove_partition(idx);
            im_box = part.bbox;
            part_list.push(part);
        }
        eliminate_weak_parts(part_grid, blobs, &im_box, &part_list, big_parts);
        // Chain the parts top to bottom, then put them in the grid.
        let n = part_list.len();
        for i in 0..n.saturating_sub(1) {
            crate::textord::colpartition::ColPartition::add_partner(
                &mut part_list,
                i,
                i + 1,
                false,
            );
            crate::textord::colpartition::ColPartition::add_partner(&mut part_list, i + 1, i, true);
        }
        for part in part_list.drain(..) {
            part_grid.insert_partition(part);
        }
    }
    delete_small_images(part_grid);
}

/// `ImageFind::BoundsWithinRect` (imagefind.cpp:338): clip the rectangle to
/// the set pixels of the mask — the C++ asks Leptonica to clip to the
/// foreground; the port scans, which is the same rectangle. False when the
/// rectangle holds no set pixel, in which case the bounds are unchanged.
pub fn bounds_within_rect(
    pix: &PixBinary,
    x_start: &mut i32,
    y_start: &mut i32,
    x_end: &mut i32,
    y_end: &mut i32,
) -> bool {
    let (mut min_x, mut min_y) = (i32::MAX, i32::MAX);
    let (mut max_x, mut max_y) = (i32::MIN, i32::MIN);
    for y in *y_start..*y_end {
        for x in *x_start..*x_end {
            if x >= 0 && y >= 0 && x < pix.width && y < pix.height && pix.get(x, y) != 0 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + 1);
                max_y = max_y.max(y + 1);
            }
        }
    }
    if min_x > max_x {
        return false;
    }
    *x_start = min_x;
    *y_start = min_y;
    *x_end = max_x;
    *y_end = max_y;
    true
}

/// `AttemptToShrinkBox` (imagefind.cpp:477): clip the slice to the mask's
/// foreground in the mask's own coordinates and write back the horizontal
/// extent, which is what keeps the cut pieces tight.
pub fn attempt_to_shrink_box(
    rotation: (f32, f32),
    rerotation: (f32, f32),
    im_box: &GridBox,
    pix: &PixBinary,
    slice: &mut GridBox,
) {
    let mut rotated_box = *slice;
    rotated_box.rotate(rerotation);
    let mut rotated_im_box = *im_box;
    rotated_im_box.rotate(rerotation);
    let mut left = rotated_box.left - rotated_im_box.left;
    let mut right = rotated_box.right - rotated_im_box.left;
    let mut top = rotated_im_box.top - rotated_box.top;
    let mut bottom = rotated_im_box.top - rotated_box.bottom;
    // The C++ ignores the result, keeping the rectangle when it is empty.
    bounds_within_rect(pix, &mut left, &mut top, &mut right, &mut bottom);
    let top = rotated_im_box.top - top;
    let bottom = rotated_im_box.top - bottom;
    let left = left + rotated_im_box.left;
    let right = right + rotated_im_box.left;
    let mut rotated_box = GridBox {
        left,
        bottom,
        right,
        top,
    };
    rotated_box.rotate(rotation);
    slice.left = rotated_box.left;
    slice.right = rotated_box.right;
}

/// `CutChunkFromParts` (imagefind.cpp:522): cut the box out of every
/// partition of the list it overlaps, replacing each with the remains —
/// up to four slices, in the order above, left, right, below — keeping only
/// the slices that still hold black pixels of the mask.
pub fn cut_chunk_from_parts(
    boxed: &GridBox,
    im_box: &GridBox,
    rotation: (f32, f32),
    rerotation: (f32, f32),
    pix: &PixBinary,
    part_list: &mut Vec<crate::textord::colpartition::ColPartition>,
) {
    let mut out: Vec<crate::textord::colpartition::ColPartition> = Vec::new();
    for part in part_list.drain(..) {
        let part_box = part.bbox;
        if !part_box.overlaps(boxed) {
            out.push(part);
            continue;
        }
        let set_pixels = |slice: &GridBox| {
            crate::textord::strokewidth::count_pixels_in_rotated_box(
                slice,
                im_box,
                (f64::from(rerotation.0), f64::from(rerotation.1)),
                &|x, y| x >= 0 && y >= 0 && x < pix.width && y < pix.height && pix.get(x, y) != 0,
            ) > 0
        };
        // Above the box.
        if boxed.top < part_box.top {
            let mut slice = part_box;
            slice.bottom = boxed.top;
            if set_pixels(&slice) {
                attempt_to_shrink_box(rotation, rerotation, im_box, pix, &mut slice);
                out.push(crate::textord::colpartition::ColPartition::fake_partition(
                    slice,
                    crate::textord::colpartition::PolyBlockType::Unknown,
                    BlobRegionType::PolyImage,
                    BlobTextFlowType::Nontext,
                ));
            }
        }
        // Left of the box.
        if boxed.left > part_box.left {
            let mut slice = part_box;
            slice.right = boxed.left;
            if boxed.top < part_box.top {
                slice.top = boxed.top;
            }
            if boxed.bottom > part_box.bottom {
                slice.bottom = boxed.bottom;
            }
            if set_pixels(&slice) {
                attempt_to_shrink_box(rotation, rerotation, im_box, pix, &mut slice);
                out.push(crate::textord::colpartition::ColPartition::fake_partition(
                    slice,
                    crate::textord::colpartition::PolyBlockType::Unknown,
                    BlobRegionType::PolyImage,
                    BlobTextFlowType::Nontext,
                ));
            }
        }
        // Right of the box.
        if boxed.right < part_box.right {
            let mut slice = part_box;
            slice.left = boxed.right;
            if boxed.top < part_box.top {
                slice.top = boxed.top;
            }
            if boxed.bottom > part_box.bottom {
                slice.bottom = boxed.bottom;
            }
            if set_pixels(&slice) {
                attempt_to_shrink_box(rotation, rerotation, im_box, pix, &mut slice);
                out.push(crate::textord::colpartition::ColPartition::fake_partition(
                    slice,
                    crate::textord::colpartition::PolyBlockType::Unknown,
                    BlobRegionType::PolyImage,
                    BlobTextFlowType::Nontext,
                ));
            }
        }
        // Below the box.
        if boxed.bottom > part_box.bottom {
            let mut slice = part_box;
            slice.top = boxed.bottom;
            if set_pixels(&slice) {
                attempt_to_shrink_box(rotation, rerotation, im_box, pix, &mut slice);
                out.push(crate::textord::colpartition::ColPartition::fake_partition(
                    slice,
                    crate::textord::colpartition::PolyBlockType::Unknown,
                    BlobRegionType::PolyImage,
                    BlobTextFlowType::Nontext,
                ));
            }
        }
        // The original part is consumed by its remains.
    }
    *part_list = out;
}

/// `DivideImageIntoParts` (imagefind.cpp:600): start with one partition for
/// the whole component and cut the text out of it, so a polygonal image
/// avoids the text it would otherwise swallow. The parts come out ordered
/// from top to bottom.
pub fn divide_image_into_parts(
    im_box: &GridBox,
    rotation: (f32, f32),
    rerotation: (f32, f32),
    pix: &PixBinary,
    part_grid: &mut ColPartitionGrid,
    part_list: &mut Vec<crate::textord::colpartition::ColPartition>,
) {
    // Start with the whole image box.
    part_list.push(crate::textord::colpartition::ColPartition::fake_partition(
        *im_box,
        crate::textord::colpartition::PolyBlockType::Unknown,
        BlobRegionType::RectImage,
        BlobTextFlowType::Nontext,
    ));
    let candidates = part_grid.partitions_in_rect(im_box);
    for idx in candidates {
        let (part_box, flow) = {
            let p = part_grid.partition(idx);
            (p.bbox, p.flow)
        };
        if part_box.contains_box(im_box) && flow >= BlobTextFlowType::Chain {
            // The image is completely covered by an existing text partition.
            part_list.clear();
        } else if flow == BlobTextFlowType::StrongChain {
            // Text intersects the box.
            let overlap_box = part_box.intersection(im_box);
            let black_area = crate::textord::strokewidth::count_pixels_in_rotated_box(
                &overlap_box,
                im_box,
                (f64::from(rerotation.0), f64::from(rerotation.1)),
                &|x, y| x >= 0 && y >= 0 && x < pix.width && y < pix.height && pix.get(x, y) != 0,
            );
            if black_area * 2 < part_box.area() || !im_box.contains_box(&part_box) {
                // Eat a piece out of the image, padded so the pieces look
                // decent.
                let region = part_grid.partition(idx).blob_type();
                let padding = if region == BlobRegionType::VertText {
                    part_box.width()
                } else {
                    part_box.height()
                };
                let mut cut = part_box;
                cut.top = part_box.top + padding / 2;
                cut.bottom = part_box.bottom - padding / 2;
                cut_chunk_from_parts(&cut, im_box, rotation, rerotation, pix, part_list);
            } else {
                // Strong overlap with the black area: text on image.
                part_grid.partition_mut(idx).flow = BlobTextFlowType::TextOnImage;
            }
        }
        if part_list.is_empty() {
            break;
        }
    }
}

/// `EliminateWeakParts` (imagefind.cpp:990): remove or mark the weak, mostly
/// covered partitions inside the image box, and drop the covered big parts.
pub fn eliminate_weak_parts(
    part_grid: &mut ColPartitionGrid,
    blobs: &mut [crate::textord::colpartition::PartBlob],
    im_box: &GridBox,
    parts: &[crate::textord::colpartition::ColPartition],
    big_parts: &mut [usize],
) {
    let count = part_grid.count_partitions();
    for idx in 0..count {
        if idx >= part_grid.count_partitions() {
            continue;
        }
        let candidate = part_grid.partition(idx).clone();
        if test_weak_intersected_part(im_box, parts, &candidate) {
            let region = part_grid.partition(idx).blob_type();
            if region == BlobRegionType::PolyImage || region == BlobRegionType::RectImage {
                part_grid.remove_partition(idx);
            } else {
                // The part is mostly covered: mark it, keeping non-image parts
                // around to mark the image for the second pass.
                let p = part_grid.partition_mut(idx);
                p.flow = BlobTextFlowType::Nontext;
                p.set_blob_type(BlobRegionType::Noise);
                p.set_blob_types(blobs);
            }
        }
    }
    let big = big_parts.to_vec();
    for idx in big {
        let candidate = part_grid.partition(idx).clone();
        if test_weak_intersected_part(im_box, parts, &candidate) {
            // Once marked, the blobs are swept up by TidyBlobs.
            part_grid.remove_partition(idx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::colpartition::ColPartition;

    fn part(region: BlobRegionType, flow: BlobTextFlowType, boxed: GridBox) -> ColPartition {
        let mut p = ColPartition::new(region, (0, 1));
        p.bbox = boxed;
        p.flow = flow;
        p.boxes = vec![0];
        p
    }

    #[test]
    fn a_lone_image_box_grows_to_the_padding() {
        use crate::textord::blobgrid::GridBox;
        let mut g = ColPartitionGrid::new(10, (0, 0), (500, 200));
        g.insert_partition(part(
            BlobRegionType::Text,
            BlobTextFlowType::StrongChain,
            GridBox {
                left: 200,
                bottom: 0,
                right: 300,
                top: 40,
            },
        ));
        // A box far from the text has no overlapping text and grows.
        let mut boxed = GridBox {
            left: 10,
            bottom: 10,
            right: 60,
            top: 50,
        };
        assert!(!scan_for_overlapping_text(&g, &mut boxed));
        assert_eq!(boxed.left, 10 - K_NOISE_PADDING);
        assert_eq!(boxed.right, 60 + K_NOISE_PADDING);
        // A box touching the strong text reports it.
        let mut touching = GridBox {
            left: 250,
            bottom: 10,
            right: 350,
            top: 50,
        };
        assert!(scan_for_overlapping_text(&g, &mut touching));
    }

    #[test]
    fn tiny_rectangular_images_are_dropped() {
        use crate::textord::blobgrid::GridBox;
        let mut g = ColPartitionGrid::new(10, (0, 0), (500, 200));
        let small = g.insert_partition(part(
            BlobRegionType::RectImage,
            BlobTextFlowType::Nontext,
            GridBox {
                left: 10,
                bottom: 10,
                right: 60,
                top: 50,
            },
        ));
        let big = g.insert_partition(part(
            BlobRegionType::RectImage,
            BlobTextFlowType::Nontext,
            GridBox {
                left: 100,
                bottom: 10,
                right: 260,
                top: 150,
            },
        ));
        delete_small_images(&mut g);
        // `remove_partition` detaches a partition from the grid (the C++ deletes
        // the object), so the check is on grid membership.
        let small_box = GridBox {
            left: 10,
            bottom: 10,
            right: 60,
            top: 50,
        };
        assert!(
            !g.partitions_in_rect(&small_box).contains(&small),
            "the small one is gone"
        );
        let big_box = GridBox {
            left: 100,
            bottom: 10,
            right: 260,
            top: 150,
        };
        assert!(
            g.partitions_in_rect(&big_box).contains(&big),
            "the big one survives"
        );
    }

    #[test]
    fn image_parts_are_rendered_onto_the_mask() {
        use crate::textord::blobgrid::GridBox;
        let mut g = ColPartitionGrid::new(10, (0, 0), (500, 200));
        let idx = g.insert_partition(part(
            BlobRegionType::RectImage,
            BlobTextFlowType::Nontext,
            GridBox {
                left: 10,
                bottom: 10,
                right: 60,
                top: 50,
            },
        ));
        let mut mask = PixBinary::new(100, 100);
        transfer_image_parts_to_image_mask((1.0, 0.0), &mut g, &mut mask);
        // The box (10,10)-(60,50) lands at rows 100-50 .. 100-10.
        assert_eq!(mask.get(30, 60), 1, "the middle of the box is set");
        assert_eq!(mask.get(5, 5), 0, "nothing else is set");
        // The partition left the grid (see the note in the previous test).
        let boxed = GridBox {
            left: 10,
            bottom: 10,
            right: 60,
            top: 50,
        };
        assert!(!g.partitions_in_rect(&boxed).contains(&idx));
    }
}
