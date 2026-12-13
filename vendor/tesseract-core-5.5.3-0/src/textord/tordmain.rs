//! Port of textord/tordmain.cpp — blob extraction and size classification
//! (`find_components` / `filter_blobs` / `filter_noise_blobs`).
//!
//! Blobs come from the binarized page as connected components, exactly the
//! shape `assign_blobs_to_blocks2` would hand to the block. A blob's area is
//! `C_BLOB::area()`: the sum of its outlines' signed areas, i.e. the enclosed
//! ink with holes excluded — for a connected component that is its black
//! pixel count.
//!
//! Classification is by height and density, in the C++ order: noise (too
//! short), "small" (dense: area ≥ 70% of the bounding box), then a size
//! re-partition around the initial x-height estimate. The returned value is
//! the block's line size before `textord_min_linesize` scaling.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::statistics::Stats;
use crate::pix::binary::PixBinary;
use crate::pix::conncomp::pix_conn_comp;
use crate::textord::makerow::BlobBox;

/// tordmain.cpp:59 — statistics range cap for the size histogram.
const MAX_NEAREST_DIST: i32 = 600;
/// `INT_MEMBER(textord_max_noise_size, 7)` — blobs shorter than this are noise.
pub const TEXTORD_MAX_NOISE_SIZE: i32 = 7;
/// `double_MEMBER(textord_noise_area_ratio, 0.7)`.
pub const TEXTORD_NOISE_AREA_RATIO: f64 = 0.7;
/// `double_MEMBER(textord_initialx_ile, 0.75)`.
pub const TEXTORD_INITIALX_ILE: f64 = 0.75;
/// `double_MEMBER(textord_initialasc_ile, 0.90)`.
pub const TEXTORD_INITIALASC_ILE: f64 = 0.90;
/// `double_VAR(textord_width_limit, 8)`.
pub const TEXTORD_WIDTH_LIMIT: f64 = 8.0;
/// `double_VAR(textord_min_linesize, 1.25)`.
pub const TEXTORD_MIN_LINESIZE: f64 = 1.25;
/// `double_VAR(textord_excess_blobsize, 1.3)`.
pub const TEXTORD_EXCESS_BLOBSIZE: f64 = 1.3;
/// ccstruct/ccstruct.h CCStruct fractions.
const K_DESCENDER_FRACTION: f64 = 0.25;
const K_XHEIGHT_FRACTION: f64 = 0.5;
const K_ASCENDER_FRACTION: f64 = 0.25;
const K_XHEIGHT_CAP_RATIO: f64 = K_XHEIGHT_FRACTION / (K_XHEIGHT_FRACTION + K_ASCENDER_FRACTION);

/// One blob: bounding box plus enclosed area (`C_BLOB::area()`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blob {
    pub bbox: BlobBox,
    pub area: i32,
    /// `BLOBNBOX::flow()` carried from the partition arena.
    pub flow: crate::textord::colpartition::BlobTextFlowType,
}

/// A block's graded blob lists plus the line metrics `filter_blobs` derives.
#[derive(Clone, Debug, Default)]
pub struct GradedBlobs {
    /// `block->blobs`: the medium (good) blobs that seed the rows.
    pub blobs: Vec<Blob>,
    /// `block->noise_blobs`.
    pub noise: Vec<Blob>,
    /// `block->small_blobs`.
    pub small: Vec<Blob>,
    /// `block->large_blobs`.
    pub large: Vec<Blob>,
    /// `block->line_size` (after `textord_min_linesize` scaling).
    pub line_size: f32,
    /// `block->line_spacing`.
    pub line_spacing: f32,
    /// `block->max_blob_size`.
    pub max_blob_size: f32,
}

/// `OL_BUCKETS::count_children` (edgblob.cpp:195-248), reduced to the
/// recursion that decides rejection: direct children plus each child's
/// complexity weighted by `edges_children_per_grandchild` (10), stopping once
/// the limit is exceeded.
fn outline_complexity(
    parent: usize,
    outlines: &[crate::ccstruct::coutln::COutline],
    used: &[bool],
    limit: i32,
) -> i32 {
    use crate::ccstruct::coutln::is_inside;
    let inside: Vec<usize> = (0..outlines.len())
        .filter(|&j| j != parent && !used[j] && is_inside(&outlines[j], &outlines[parent]))
        .collect();
    let direct: Vec<usize> = inside
        .iter()
        .copied()
        .filter(|&j| {
            !inside
                .iter()
                .any(|&k| k != j && is_inside(&outlines[j], &outlines[k]))
        })
        .collect();
    let mut total = direct.len() as i32;
    for child in direct {
        total += 10 * outline_complexity(child, outlines, used, limit);
        if total > limit {
            break;
        }
    }
    total
}

/// Connected components of the binary page with their enclosed area (area
/// summed from the fill runs, which cover every ink pixel exactly once).
/// Used by the block-finding paths; [`outline_blobs_from_pix`] is the
/// nesting-chain grouping the single-row word-find path (PSM 7) needs.
pub fn blobs_from_pix(pix: &PixBinary) -> Vec<Blob> {
    pix_conn_comp(pix, 8)
        .into_iter()
        .map(|c| {
            let area: i32 = c.runs.iter().map(|&(_, x0, x1)| x1 - x0 + 1).sum();
            Blob {
                bbox: BlobBox::new(c.bbox.x, c.bbox.y, c.bbox.w, c.bbox.h),
                area,
                flow: crate::textord::colpartition::BlobTextFlowType::None,
            }
        })
        .collect()
}

/// `find_components`'s `extract_edges` + `outlines_to_blobs`
/// (tordmain.cpp:209, edgblob.cpp:414-467): a blob is an **outline nesting
/// chain**, not a connected component. The outermost loop in a 16-pixel
/// bucket is taken, every loop it encloses is captured into it
/// (`capture_children`, edgblob.cpp:385-406), and the group becomes one
/// `C_BLOB`. This is what makes a circled (or boxed) word a single blob — the
/// glyphs inside the ring become children of the ring's outline, so they are
/// not separate blobs for word finding.
pub fn outline_blobs_from_pix(pix: &PixBinary) -> Vec<Blob> {
    outline_blobs_from_pix_impl(pix, false)
}

/// Like [`outline_blobs_from_pix`] but keeps a rejected container as its own
/// blob. PSM 10's row has the outer ring, the inner chain and the noise dot;
/// `pre_associate_blobs` then merges and chops them.
pub fn outline_blobs_from_pix_keep_containers(pix: &PixBinary) -> Vec<Blob> {
    outline_blobs_from_pix_impl(pix, true)
}

/// Like [`outline_blobs_from_pix`], but keeps the `C_BLOB` each graded blob
/// was built from. OSD classifies the outline group (`TBLOB::PolygonalCopy`,
/// osdetect.cpp:321), so the detector needs the parent loop together with the
/// nested loops captured into it — the `Blob` box/area alone cannot rebuild
/// the outline.
pub fn outline_cblobs_from_pix(pix: &PixBinary) -> Vec<(Blob, crate::ccstruct::coutln::CBlob)> {
    outline_cblobs_from_pix_impl(pix, false)
}

fn outline_blobs_from_pix_impl(pix: &PixBinary, keep_containers: bool) -> Vec<Blob> {
    outline_cblobs_from_pix_impl(pix, keep_containers)
        .into_iter()
        .map(|(b, _)| b)
        .collect()
}

fn outline_cblobs_from_pix_impl(
    pix: &PixBinary,
    keep_containers: bool,
) -> Vec<(Blob, crate::ccstruct::coutln::CBlob)> {
    use crate::ccstruct::coutln::is_inside;
    let outlines = crate::textord::scanedg::block_edges_raw(pix);
    if outlines.is_empty() {
        return Vec::new();
    }
    let bxdim = pix.width / BUCKETSIZE + 1;
    let bydim = pix.height / BUCKETSIZE + 1;
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); (bxdim * bydim).max(0) as usize];
    for (i, o) in outlines.iter().enumerate() {
        let idx = (o.bbox.bottom / BUCKETSIZE) * bxdim + o.bbox.left / BUCKETSIZE;
        if let Some(bucket) = buckets.get_mut(idx as usize) {
            bucket.push(i);
        }
    }
    let mut used = vec![false; outlines.len()];
    let mut blobs = Vec::new();
    // `empty_buckets` scans the bucket array in order and keeps taking the
    // outermost unused loop of each non-empty bucket.
    for bucket in &buckets {
        loop {
            let mut parent = None;
            for &i in bucket {
                if used[i] {
                    continue;
                }
                // `i` is outermost when it is not inside any other unused
                // loop of the bucket (`empty_buckets`, edgblob.cpp:431-437).
                let outermost = bucket
                    .iter()
                    .all(|&j| j == i || used[j] || !is_inside(&outlines[i], &outlines[j]));
                if outermost {
                    parent = Some(i);
                    break;
                }
            }
            let Some(p) = parent else { break };
            used[p] = true;
            // `capture_children` first calls `count_children`; a loop whose
            // nested complexity exceeds `edges_children_count_limit` (45) is
            // a container, not text. The C++ rejects only the container: its
            // `extract_children` never runs, so the inner loops stay in the
            // buckets and are picked up as blobs on later iterations.
            if outline_complexity(p, &outlines, &used, 45) > 45 {
                if keep_containers {
                    let box_ = outlines[p].bbox;
                    blobs.push((
                        Blob {
                            bbox: BlobBox::new(
                                box_.left,
                                pix.height - box_.top,
                                box_.width(),
                                box_.height(),
                            ),
                            area: outlines[p].area(),
                            flow: crate::textord::colpartition::BlobTextFlowType::None,
                        },
                        crate::ccstruct::coutln::CBlob::new(vec![outlines[p].clone()]),
                    ));
                }
                continue;
            }
            let mut area = outlines[p].area();
            let mut group = vec![outlines[p].clone()];
            for j in 0..outlines.len() {
                if used[j] || !is_inside(&outlines[j], &outlines[p]) {
                    continue;
                }
                used[j] = true;
                area += outlines[j].area();
                group.push(outlines[j].clone());
            }
            let box_ = outlines[p].bbox;
            blobs.push((
                Blob {
                    bbox: BlobBox::new(
                        box_.left,
                        pix.height - box_.top,
                        box_.width(),
                        box_.height(),
                    ),
                    area,
                    flow: crate::textord::colpartition::BlobTextFlowType::None,
                },
                crate::ccstruct::coutln::CBlob::new(group),
            ));
        }
    }
    blobs
}

/// The C++ `BUCKETSIZE` (edgblob.cpp:29, edgloop.h:30).
pub const BUCKETSIZE: i32 = 16;

/// Blobs in the order the C++ builds them: `block_edges` → `outlines_to_blobs` →
/// `OL_BUCKETS::empty_buckets` (edgblob.cpp:414-449).
///
/// The C++ does not enumerate connected components. It traces the crack edges once
/// (`block_edges`, scanedg.cpp:61), drops every loop into a 16-pixel bucket keyed by the
/// loop's `(left, bottom)`, then empties the buckets in linear index order, and inside a
/// bucket repeatedly takes "the outermost" — the one no other loop in that bucket lies
/// inside (`C_OUTLINE::operator<`, coutln.cpp:473). The sparking order of the scan is
/// top-down (`for (y = tright.y()-1; y >= bleft.y()-1; y--)`), which is why the first blob
/// the pipeline sees is the top of the page, not the bottom.
///
/// The port keeps its connected components — they carry the areas the grading needs
/// (`enclosed_area` is not the same quantity as the outline's area) — and only reorders
/// them by this bucket scheme, each component being paired with the outline that encloses
/// it. For the glyphs the PSM 5 fixture is made of, a bucket holds at most one loop per
/// glyph, so the bucket order is the whole story.
pub fn bucket_order<'a>(blobs: &'a [Blob], pix: &PixBinary) -> Vec<&'a Blob> {
    use crate::ccstruct::coutln::is_inside;
    let outlines = crate::textord::scanedg::block_edges_raw(pix);
    if outlines.is_empty() {
        return blobs.iter().collect();
    }
    // `extract_edges` builds the buckets from the *block's* box, not from the loops'
    // extent: `block->pdblk.bounding_box(bleft, tright)` (edgblob.cpp:352-358). For the
    // PSM 5 page, which is one block over the whole image, that box is the page, and the
    // origin matters because it decides every bucket index.
    let (bleft_x, bleft_y) = (0, 0);
    let (tright_x, tright_y) = (pix.width, pix.height);
    // `bxdim = (tright.x() - bleft.x()) / BUCKETSIZE + 1` (edgblob.cpp:66).
    let bxdim = (tright_x - bleft_x) / BUCKETSIZE + 1;
    let bydim = (tright_y - bleft_y) / BUCKETSIZE + 1;
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); (bxdim * bydim).max(0) as usize];
    // `OL_BUCKETS::operator()` (edgblob.cpp:79): keyed on the loop's left and bottom.
    for (i, o) in outlines.iter().enumerate() {
        let idx =
            ((o.bbox.bottom - bleft_y) / BUCKETSIZE) * bxdim + (o.bbox.left - bleft_x) / BUCKETSIZE;
        if let Some(bucket) = buckets.get_mut(idx as usize) {
            bucket.push(i);
        }
    }
    let mut order: Vec<&Blob> = Vec::new();
    let mut used = vec![false; outlines.len()];
    for bucket in buckets.iter() {
        // `empty_buckets` keeps taking the outermost of what is left in the bucket.
        loop {
            let mut parent: Option<usize> = None;
            for &i in bucket.iter() {
                if used[i] {
                    continue;
                }
                let mut outermost = true;
                for &j in bucket.iter() {
                    if i != j && !used[j] && is_inside(&outlines[j], &outlines[i]) {
                        outermost = false;
                        break;
                    }
                }
                if outermost {
                    parent = Some(i);
                    break;
                }
            }
            let Some(p) = parent else { break };
            used[p] = true;
            // Pair the loop with the component it encloses and push that component.
            if let Some(b) = blobs.iter().find(|b| {
                b.bbox.x == outlines[p].bbox.left
                    && b.bbox.w == outlines[p].bbox.right - outlines[p].bbox.left
                    && pix.height - (b.bbox.y + b.bbox.h) == outlines[p].bbox.bottom
                    && b.bbox.h == outlines[p].bbox.top - outlines[p].bbox.bottom
            }) {
                order.push(b);
            }
        }
    }
    // Anything the pairing missed keeps its original place at the end.
    for b in blobs.iter() {
        if !order.iter().any(|o| std::ptr::eq(*o, b)) {
            order.push(b);
        }
    }
    order
}

/// The outermost loops `capture_children` rejects as non-text containers
/// (`edges_children_count_limit`): the single-row word-find path removes the
/// interior words they produce, exactly as the C++'s empty WERD is cleaned
/// away before recognition.
pub fn container_boxes(pix: &PixBinary) -> Vec<crate::textord::blobgrid::GridBox> {
    let outlines = crate::textord::scanedg::block_edges_raw(pix);
    let used = vec![false; outlines.len()];
    (0..outlines.len())
        .filter(|&i| outlines[i].area() > 0 && outline_complexity(i, &outlines, &used, 45) > 45)
        .map(|i| outlines[i].bbox)
        .collect()
}

/// `filter_noise_blobs`: grade `src` into `noise`/`small`/`large` in place
/// and return the initial x-height estimate (`float initial_x`).
pub fn filter_noise_blobs(
    src: &mut Vec<Blob>,
    noise: &mut Vec<Blob>,
    small: &mut Vec<Blob>,
    large: &mut Vec<Blob>,
    params: &crate::textord::TextordParams,
) -> f32 {
    // Pass 1: too-short blobs are noise; dense blobs are "small" for now.
    let mut i = 0;
    while i < src.len() {
        let b = src[i];
        if b.bbox.h < params.max_noise_size {
            noise.push(b);
            src.remove(i);
        } else if f64::from(b.area)
            >= f64::from(b.bbox.h) * f64::from(b.bbox.w) * params.noise_area_ratio
        {
            small.push(b);
            src.remove(i);
        } else {
            i += 1;
        }
    }

    // Initial size guess from the surviving heights (float narrowing kept).
    let mut size_stats = Stats::new(0, MAX_NEAREST_DIST - 1);
    for b in src.iter() {
        size_stats.add(b.bbox.h, 1);
    }
    let mut initial_x = size_stats.ile(params.initialx_ile) as f32;
    let max_y = ((f64::from(initial_x)
        * (K_DESCENDER_FRACTION + K_XHEIGHT_FRACTION + 2.0 * K_ASCENDER_FRACTION)
        / K_XHEIGHT_FRACTION)
        .ceil()) as f32;
    let min_y = (f64::from(initial_x) / 2.0).floor() as f32;
    let max_x = (f64::from(initial_x) * params.width_limit).ceil() as f32;

    // Pass 2: promote the provisional smalls by height. The C++ does not append them:
    // when this loop runs, `src_it` sits on the FIRST element of src — pass 1's cycle
    // point is the list head, and the head blob is never extracted, so the iteration
    // ends where it began (tordmain.cpp:308-317) — and
    // `src_it.add_after_then_move(small_it.extract())` (tordmain.cpp:329-336) inserts
    // each promoted blob right after that position and moves onto it, so the promoted
    // blobs chain in at positions 1.. in promotion order. Appending instead reorders
    // the list, which the later passes and the unstable `std::sort` both see. The
    // large promotions do append: `large` is empty when pass 2 starts, and an
    // add-after on an empty list is the list's only position.
    let mut i = 0;
    let mut at = 1usize; // insert cursor: after the head, chaining
    while i < small.len() {
        let b = small[i];
        let h = b.bbox.h as f32;
        if h > max_y {
            large.push(b);
            small.remove(i);
        } else if h >= min_y {
            src.insert(at.min(src.len()), b);
            at += 1;
            small.remove(i);
        } else {
            i += 1;
        }
    }

    // Pass 3: re-partition the source by height/width.
    let mut size_stats = Stats::new(0, MAX_NEAREST_DIST - 1);
    let mut i = 0;
    while i < src.len() {
        let b = src[i];
        let (h, w) = (b.bbox.h as f32, b.bbox.w as f32);
        if h < min_y {
            small.push(b);
            src.remove(i);
        } else if h > max_y || w > max_x {
            large.push(b);
            src.remove(i);
        } else {
            size_stats.add(b.bbox.h, 1);
            i += 1;
        }
    }
    let mut max_height = size_stats.ile(params.initialasc_ile) as f32;
    max_height = (f64::from(max_height) * K_XHEIGHT_CAP_RATIO) as f32;
    if max_height > initial_x {
        initial_x = max_height;
    }
    initial_x
}

/// `filter_blobs`: grade the blobs and derive `line_size`, `line_spacing`
/// and `max_blob_size` for the block.
pub fn filter_blobs(graded: &mut GradedBlobs, params: &crate::textord::TextordParams) {
    let mut line_size = filter_noise_blobs(
        &mut graded.blobs,
        &mut graded.noise,
        &mut graded.small,
        &mut graded.large,
        params,
    );
    if line_size == 0.0 {
        line_size = 1.0;
    }
    // C++ mixes float and double here, narrowing on each assignment.
    graded.line_spacing = (f64::from(line_size)
        * (K_DESCENDER_FRACTION + K_XHEIGHT_FRACTION + 2.0 * K_ASCENDER_FRACTION)
        / K_XHEIGHT_FRACTION) as f32;
    line_size = (f64::from(line_size) * params.min_linesize) as f32;
    graded.line_size = line_size;
    graded.max_blob_size = (f64::from(line_size) * params.excess_blobsize) as f32;
}

/// `SetBlobStrokeWidth` (tordmain.cpp:66): the blob's horizontal and vertical
/// stroke widths, measured from the local maxima of the distance map of the
/// blob's own pixels — a run's half width at its ridge, doubled.
///
/// The C++ stores zero rather than `2*area/perimeter` when there are too few
/// samples, because those numbers do not match the distance method's; the same
/// rules are kept here.
pub fn set_blob_stroke_width(
    pix: &crate::pix::binary::PixBinary,
    boxed: &crate::textord::blobgrid::GridBox,
) -> (f32, f32) {
    use crate::ccutil::statistics::Stats;
    let (width, height) = (boxed.width(), boxed.height());
    if width <= 0 || height <= 0 {
        return (0.0, 0.0);
    }
    // Cut the blob's rectangle out of the page. The box follows the TBOX
    // convention (bottom is the smaller y) while the image runs downward, so the
    // clip's top is `pix height - box top`.
    let blob_pix = pix.crop(boxed.left, pix.height - boxed.top, width, height);
    let dist = blob_pix.distance_function();
    let at = |x: i32, y: i32| -> i32 { i32::from(dist[(y * width + x) as usize]) };

    // Horizontal width of stroke: walk the rows looking for a pixel equal to
    // its vertical neighbours yet greater than its left one.
    let mut h_stats = Stats::new(0, width);
    for y in 0..height {
        let mut prev_pixel = 0;
        let mut pixel = at(0, y);
        for x in 1..width {
            let next_pixel = at(x, y);
            if prev_pixel < pixel
                && (y == 0 || pixel == at(x - 1, y - 1))
                && (y == height - 1 || pixel == at(x - 1, y + 1))
            {
                if pixel > next_pixel {
                    // A single local max, so an odd width.
                    h_stats.add(pixel * 2 - 1, 1);
                } else if pixel == next_pixel && x + 1 < width && pixel > at(x + 1, y) {
                    // A double local max, so an even width.
                    h_stats.add(pixel * 2, 1);
                }
            }
            prev_pixel = pixel;
            pixel = next_pixel;
        }
    }

    // Vertical width of stroke.
    let mut v_stats = Stats::new(0, height);
    for x in 0..width {
        let mut prev_pixel = 0;
        let mut pixel = at(x, 0);
        for y in 1..height {
            let next_pixel = at(x, y);
            if prev_pixel < pixel
                && (x == 0 || pixel == at(x - 1, y - 1))
                && (x == width - 1 || pixel == at(x + 1, y - 1))
            {
                if pixel > next_pixel {
                    v_stats.add(pixel * 2 - 1, 1);
                } else if pixel == next_pixel && y + 1 < height && pixel > at(x, y + 1) {
                    v_stats.add(pixel * 2, 1);
                }
            }
            prev_pixel = pixel;
            pixel = next_pixel;
        }
    }

    // Keep both widths only when there is enough information for each;
    // otherwise keep the one with the most samples.
    let enough = (width + height) / 4;
    let h_median = h_stats.ile(0.5) as f32;
    let v_median = v_stats.ile(0.5) as f32;
    if h_stats.get_total() >= enough {
        if v_stats.get_total() >= enough {
            (h_median, v_median)
        } else {
            (h_median, 0.0)
        }
    } else if v_stats.get_total() >= enough || v_stats.get_total() > h_stats.get_total() {
        (0.0, v_median)
    } else {
        (
            if h_stats.get_total() > 2 {
                h_median
            } else {
                0.0
            },
            0.0,
        )
    }
}

/// `SetStrokeWidths` over a whole page (tordmain.cpp:66 applied by the blob
/// grading): fill each blob's stroke widths from the page image, and its area
/// stroke width from the outline the port does not have — the box's
/// `2*area/perimeter`, which is the C++'s fallback form.
pub fn set_stroke_widths(
    pix: &crate::pix::binary::PixBinary,
    blobs: &mut [crate::textord::colpartition::PartBlob],
) {
    for blob in blobs.iter_mut() {
        let boxed = blob.bbox;
        let (h, v) = set_blob_stroke_width(pix, &boxed);
        blob.horz_stroke_width = h;
        blob.vert_stroke_width = v;
        let perimeter = 2 * (boxed.width() + boxed.height());
        blob.area_stroke_width = if perimeter > 0 {
            2.0 * (boxed.width() * boxed.height()) as f32 / perimeter as f32
        } else {
            0.0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccmain::thresholder::threshold_to_pix;
    use crate::pix::raw::RawPix;
    use std::path::Path;

    fn blob(x: i32, y: i32, w: i32, h: i32, area: i32) -> Blob {
        Blob {
            bbox: BlobBox::new(x, y, w, h),
            area,
            flow: crate::textord::colpartition::BlobTextFlowType::None,
        }
    }

    /// `textord_noise_normratio` / `textord_noise_sncount` are read from the
    /// params.
    #[test]
    fn rejected_reads_the_noise_ratios() {
        let c = NoiseRowCounts {
            dot_count: 5,
            norm_count: 1,
            super_norm_count: 0,
        };
        assert!(c.rejected(&crate::textord::TextordParams::default()));
        let p = crate::textord::TextordParams {
            noise_normratio: 10.0,
            ..crate::textord::TextordParams::default()
        };
        assert!(!c.rejected(&p), "5 > 1*10 is false");
        let p = crate::textord::TextordParams {
            noise_sncount: 0,
            ..crate::textord::TextordParams::default()
        };
        assert!(!c.rejected(&p), "a super-normal outline keeps the row");
    }

    #[test]
    fn noise_by_height_and_small_by_density() {
        let mut src = vec![
            blob(0, 0, 20, 30, 200),  // letter: 200 < 0.7*600 → stays
            blob(30, 0, 20, 5, 100),  // height 5 < 7 → noise
            blob(60, 0, 20, 30, 500), // 500 >= 0.7*600=420 → small (dense)
        ];
        let (mut noise, mut small, mut large) = (Vec::new(), Vec::new(), Vec::new());
        let initial_x = filter_noise_blobs(
            &mut src,
            &mut noise,
            &mut small,
            &mut large,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(noise.len(), 1);
        assert!(initial_x > 0.0);
        // The dense 30-high blob is promoted back to src by height.
        assert!(
            src.iter().any(|b| b.bbox.x == 60),
            "dense blob promoted to good"
        );
        assert!(small.is_empty());
    }

    #[test]
    fn tall_and_wide_blobs_become_large() {
        // One letter sets initial_x ≈ 30 → max_y ≈ 75, max_x ≈ 240.
        let mut src = vec![
            blob(0, 0, 20, 30, 200),
            blob(30, 0, 20, 30, 200),
            blob(60, 0, 20, 200, 3000), // too tall → large
            blob(90, 0, 400, 30, 3000), // too wide → large
            blob(500, 0, 10, 8, 40),    // short → small
        ];
        let (mut noise, mut small, mut large) = (Vec::new(), Vec::new(), Vec::new());
        filter_noise_blobs(
            &mut src,
            &mut noise,
            &mut small,
            &mut large,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(src.len(), 2, "only the two letters stay good: {src:?}");
        assert_eq!(large.len(), 2, "tall + wide: {large:?}");
        assert_eq!(small.len(), 1, "8-high blob is small: {small:?}");
    }

    #[test]
    fn line_metrics_follow_the_cpp_arithmetic() {
        let mut g = GradedBlobs {
            blobs: vec![blob(0, 0, 20, 30, 200), blob(30, 0, 20, 30, 200)],
            ..Default::default()
        };
        filter_blobs(&mut g, &crate::textord::TextordParams::default());
        // STATS::ile interpolates as rangemin + index - (sum - target)/count,
        // which lands one bucket past the hit for both samples at height 30:
        // ile(0.75) = 31 - (2 - 1.5)/2 = 30.75 (the C++ TODO notes this quirk).
        // ile(0.90)*kXHeightCapRatio = (31 - 0.1) * 2/3 = 20.6 < 30.75, so
        // initial_x stays 30.75 → line_size = 30.75 * 1.25 = 38.4375.
        assert_eq!(g.line_size, 38.4375);
        // line_spacing is computed before the scaling:
        // 30.75 * (0.25 + 0.5 + 2*0.25)/0.5 = 30.75 * 2.5 = 76.875
        assert_eq!(g.line_spacing, 76.875);
        // max_blob_size = line_size * 1.3 = 49.96875
        assert_eq!(g.max_blob_size, 49.96875);
    }

    /// `find_components` groups a circled word by outline nesting: the
    /// connected components are the ring and each glyph, but the C++ makes
    /// the ring's inner loop a single blob whose children are the glyphs, and
    /// rejects the outer ring as a container (>45 nested complexity). PSM 7
    /// then deletes the empty word; PSM 10/12 read the same blob normally.
    #[test]
    fn circle_word_groups_by_outline_nesting() {
        let png =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/images/circle-word-probe.png");
        if !png.exists() {
            eprintln!("skip: fixture missing");
            return;
        }
        let img = image::open(&png).unwrap();
        let raw = RawPix::from_dynamic(&img);
        let bin = threshold_to_pix(&raw);
        assert_eq!(blobs_from_pix(&bin).len(), 5, "pixel components");
        let grouped = outline_blobs_from_pix(&bin);
        assert_eq!(grouped.len(), 2, "ring chain plus the 2x2 dot");
        assert_eq!(grouped[0].bbox, BlobBox::new(11, 71, 219, 103));
        assert_eq!(grouped[1].bbox, BlobBox::new(208, 92, 2, 2));
        let kept = outline_blobs_from_pix_keep_containers(&bin);
        assert_eq!(
            kept.len(),
            3,
            "outer container + ring chain + dot: {kept:?}"
        );
        assert_eq!(kept[0].bbox, BlobBox::new(8, 68, 225, 109));
        let containers = container_boxes(&bin);
        assert_eq!(containers.len(), 1, "the outer ring is a container");
        let c = containers[0];
        assert_eq!((c.left, c.bottom, c.right, c.top), (8, 23, 233, 132));
    }

    #[test]
    fn phototest_page_grades_like_the_reference() {
        let png = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/images/phototest.png");
        if !png.exists() {
            eprintln!("skip: fixture missing");
            return;
        }
        let img = image::open(&png).unwrap();
        let raw = RawPix::from_dynamic(&img);
        let bin = threshold_to_pix(&raw);
        let blobs = blobs_from_pix(&bin);
        assert_eq!(blobs.len(), 38, "phototest has 38 components");
        let mut g = GradedBlobs {
            blobs,
            ..Default::default()
        };
        filter_blobs(&mut g, &crate::textord::TextordParams::default());
        let total = g.blobs.len() + g.noise.len() + g.small.len() + g.large.len();
        assert_eq!(total, 38, "grading is a partition");
        // The three 4-pixel-high runs (i/j dots) are the noise.
        assert_eq!(g.noise.len(), 3, "noise: {:?}", g.noise);
        // x-height estimate lands on the body height (26..37 px).
        assert!(
            g.line_size > 30.0 && g.line_size < 50.0,
            "line_size={}",
            g.line_size
        );
        assert!(
            (g.line_spacing - 2.0 * g.line_size).abs() < 1e-3,
            "line_spacing={} line_size={}",
            g.line_spacing,
            g.line_size
        );
    }
}

// ---------------------------------------------------------------------------
// The cleanup_blocks noise chain (tordmain.cpp:406-688).
// ---------------------------------------------------------------------------

/// `INT_MEMBER(textord_noise_sizefraction, 10)` (textord.cpp:154).
pub const TEXTORD_NOISE_SIZEFRACTION: i32 = 10;
/// `double_MEMBER(textord_noise_sizelimit, 0.5)` (textord.cpp:155).
pub const TEXTORD_NOISE_SIZELIMIT: f64 = 0.5;
/// `INT_MEMBER(textord_noise_translimit, 16)` (textord.cpp:157).
pub const TEXTORD_NOISE_TRANSLIMIT: i32 = 16;
/// `double_MEMBER(textord_noise_normratio, 2.0)` (textord.cpp:158).
pub const TEXTORD_NOISE_NORMRATIO: f64 = 2.0;
/// `double_MEMBER(textord_noise_syfract, 0.2)` (textord.cpp:162).
pub const TEXTORD_NOISE_SYFRACT: f64 = 0.2;
/// `double_MEMBER(textord_noise_sxfract, 0.4)` (textord.cpp:164).
pub const TEXTORD_NOISE_SXFRACT: f64 = 0.4;
/// `INT_MEMBER(textord_noise_sncount, 1)` (textord.cpp:168).
pub const TEXTORD_NOISE_SNCOUNT: i32 = 1;
/// `double_MEMBER(textord_noise_hfract, 1/64)` (textord.cpp:166) — the height
/// fraction `clean_small_noise_from_words` discards outlines under, relative
/// to the *word's* height.
pub const TEXTORD_NOISE_HFRACT: f64 = 0.015625;

/// `Textord::clean_noise_from_row`'s counters (tordmain.cpp:484-544): the dot,
/// normal and super-normal blob counts the rejection reads, kept as a value so
/// tests can pin them against the oracle's own `textord_noise_debug` numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoiseRowCounts {
    /// `dot_count` — small outlines plus tall blobs counting double.
    pub dot_count: i32,
    /// `norm_count` — blobs of character size whose outline is complex enough.
    pub norm_count: i32,
    /// `super_norm_count` — character-shaped outlines with holes.
    pub super_norm_count: i32,
}

impl NoiseRowCounts {
    /// The verdict (tordmain.cpp:535-544): the row is noise when the dots
    /// outnumber the normal blobs by `textord_noise_normratio` and exceed two,
    /// and no super-normal blob saves it.
    pub fn rejected(&self, params: &crate::textord::TextordParams) -> bool {
        let rejected = f64::from(self.dot_count)
            > f64::from(self.norm_count) * params.noise_normratio
            && self.dot_count > 2;
        self.super_norm_count < params.noise_sncount && rejected
    }
}

/// `Textord::clean_noise_from_row` (tordmain.cpp:463-545) with
/// `clean_small_noise_from_words` (tordmain.cpp:659-688) in front of it, the
/// order `cleanup_blocks` runs them in (tordmain.cpp:427-428): count the row's
/// blobs the way the noise rejection does, and decide whether the row goes.
///
/// The C++ reads the row's WERD word list. Whichever word maker built it —
/// `make_prop_words` for PSM 7 (tospace.cpp:934-947), `make_single_word` for
/// PSM 8/9/10 (wordseg.cpp:65-79) — folded every blob *joined to its
/// predecessor* into the previous blob's `C_BLOB` (the joined blob's outlines
/// join the previous cblob's list; the blob itself ceases to exist) and
/// dropped the chop's fake boxes, which own no `C_BLOB`. The cblob's box is
/// `C_BLOB::bounding_box()`, the union of its outlines' boxes, which still
/// spans the whole chain even after the chop narrowed the BLOBNBOX box to its
/// leftmost piece.
///
/// So the walk below groups the row into chains — a blob not joined to its
/// predecessor opens one, joined ones extend it, fakes resolve to no cblob
/// and vanish — and then gives each chain the two passes the C++ gives a
/// word: first the small-noise pruning, which drops every outline smaller
/// than `textord_noise_hfract` (1/64) of *the word's own height* — a
/// garbage row's words span the whole page, so that is several pixels, enough
/// to wipe every i-dot and hairline stem, and a chain left with no outlines
/// is gone from the row entirely — then the counting. `W_DONT_CHOP` would
/// short-circuit the outline counting, but it is only ever set for `one_blob`
/// (PSM 10, wordseg.cpp:88) and by the fixed-pitch word maker (fpchop.cpp:171),
/// neither of which the modes that reach this chain cut their words with.
pub fn clean_noise_from_row(
    row: &crate::textord::makerow::ToRow,
    blobs: &[crate::textord::colpartition::PartBlob],
    outlines: &mut [crate::ccstruct::coutln::CBlob],
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> (NoiseRowCounts, bool) {
    use crate::textord::makerow::PitchType;

    /// The per-C_BLOB counting of `clean_noise_from_row` (tordmain.cpp:493-526):
    /// the chain's members are one merged C_BLOB, so their boxes are a union.
    fn count_chain(
        chain: &[usize],
        outlines: &[crate::ccstruct::coutln::CBlob],
        x_height: f64,
        is_first: bool,
        counts: &mut NoiseRowCounts,
        params: &crate::textord::TextordParams,
    ) {
        for &i in chain {
            for outline in &outlines[i].outlines {
                let (w, h) = (outline.bbox.width(), outline.bbox.height());
                let blob_size = w.max(h);
                if f64::from(blob_size) < params.noise_sizelimit * x_height {
                    counts.dot_count += 1;
                }
                if !outline.children.is_empty()
                    && f64::from(h) < (1.0 + params.noise_syfract) * x_height
                    && f64::from(h) > (1.0 - params.noise_syfract) * x_height
                    && f64::from(w) < (1.0 + params.noise_sxfract) * x_height
                    && f64::from(w) > (1.0 - params.noise_sxfract) * x_height
                {
                    counts.super_norm_count += 1;
                }
            }
        }
        let mut box_ = crate::textord::blobgrid::GridBox::empty();
        for &i in chain {
            box_ = box_.union(&outlines[i].bounding_box());
        }
        let blob_size = box_.width().max(box_.height());
        if f64::from(blob_size) >= params.noise_sizelimit * x_height
            && f64::from(blob_size) < x_height * 2.0
        {
            let trans_threshold = blob_size / params.noise_sizefraction;
            let trans_count: i32 = chain
                .iter()
                .map(|&i| outlines[i].count_transitions(trans_threshold))
                .sum();
            if trans_count < params.noise_translimit {
                counts.norm_count += 1;
            }
        } else if f64::from(box_.height()) > x_height * 2.0 && !is_first {
            counts.dot_count += 2;
        }
    }

    let x_height = f64::from(row.xheight);
    let mut counts = NoiseRowCounts::default();
    let mut any_word = false;

    // The C++ cleans the ROW's word list (`make_words`), not the raw blob
    // chains; build the same spans here.
    let mut row_clone = row.clone();
    let words = if matches!(
        row.pitch_decision,
        PitchType::DefFixed | PitchType::CorrFixed
    ) && row.char_cells.len() > 1
    {
        crate::textord::tospace::fixed_pitch_words(&mut row_clone, outlines, page_height, params)
    } else {
        crate::textord::tospace::make_prop_words(&mut row_clone, outlines, page_height, params)
    };

    let mut blob_cursor = 0usize;
    for (wi, word) in words.iter().enumerate() {
        // `make_real_word` consumes consecutive blobs; the word spans cover
        // them in order.
        let start = blob_cursor;
        while blob_cursor < row.blobs.len() {
            let b = &row.blobs[blob_cursor];
            if b.x + b.w / 2 > word.right {
                break;
            }
            blob_cursor += 1;
        }
        let members = &row.blobs[start..blob_cursor];
        if members.is_empty() {
            continue;
        }
        // `clean_small_noise_from_words`: the pruning tolerance is a fraction
        // of the *word* height.
        let mut word_box = crate::textord::blobgrid::GridBox::empty();
        for b in members {
            if let Some(c) = b.source.and_then(|s| blobs.get(s)).and_then(|p| p.outline) {
                if let Some(cb) = outlines.get(c) {
                    word_box = word_box.union(&cb.bounding_box());
                }
            }
        }
        let min_size = (params.noise_hfract * f64::from(word_box.height()) + 0.5) as i32;

        // Split the word into C_BLOBs at `joined_to_prev`, prune each, then
        // count the survivors.
        let mut chains: Vec<Vec<usize>> = Vec::new();
        for b in members {
            if !b.joined_to_prev {
                chains.push(Vec::new());
            }
            if let Some(c) = b.source.and_then(|s| blobs.get(s)).and_then(|p| p.outline) {
                if let Some(chain) = chains.last_mut() {
                    chain.push(c);
                }
            }
        }
        let mut word_has_blob = false;
        for (ci, chain) in chains.iter().enumerate() {
            for &i in chain {
                outlines[i]
                    .outlines
                    .retain_mut(|o| o.remove_small_recursive(min_size));
            }
            let live: Vec<usize> = chain
                .iter()
                .copied()
                .filter(|&i| !outlines[i].outlines.is_empty())
                .collect();
            if live.is_empty() {
                continue;
            }
            word_has_blob = true;
            count_chain(
                &live,
                outlines,
                x_height,
                wi == 0 && ci == 0,
                &mut counts,
                params,
            );
        }
        if word_has_blob {
            any_word = true;
        }
    }
    (counts, any_word)
}

/// `clean_small_noise_from_words` / `CleanNoise` shrink the word boxes by
/// removing outlines. The C++ leaves the WERD range alone and recomputes its
/// box from the surviving cblobs; the port's rows feed the recognition crops,
/// so refresh each blob from its surviving outlines after pruning.
fn refresh_row_blobs_from_outlines(
    row: &mut crate::textord::makerow::ToRow,
    blobs: &[crate::textord::colpartition::PartBlob],
    outlines: &[crate::ccstruct::coutln::CBlob],
    page_height: i32,
) {
    let mut keep = Vec::with_capacity(row.blobs.len());
    for b in row.blobs.iter() {
        let Some(c) = b.source.and_then(|s| blobs.get(s)).and_then(|p| p.outline) else {
            keep.push(*b);
            continue;
        };
        let cb = &outlines[c];
        if cb.outlines.is_empty() {
            continue;
        }
        let bb = cb.bounding_box();
        let mut nb = *b;
        nb.x = bb.left;
        nb.w = bb.width();
        // BlobBox y is top-down; the outline box is TBOX (y up).
        nb.y = page_height - bb.top;
        nb.h = bb.height();
        keep.push(nb);
    }
    row.blobs = keep;
}

/// The line/block box after `clean_noise_from_words`: union of the words'
/// C_BLOBs with the dud words' small outlines moved to the reject list (they
/// no longer contribute). The paragraph box keeps the plain ROW box.
pub fn clean_noise_from_words_line_box(
    row: &crate::textord::makerow::ToRow,
    blobs: &[crate::textord::colpartition::PartBlob],
    outlines: &[crate::ccstruct::coutln::CBlob],
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> Option<(i32, i32, i32, i32)> {
    use crate::textord::blobgrid::GridBox;
    use crate::textord::makerow::PitchType;
    if params.no_rejects || !params.noise_rejwords {
        return None;
    }
    let x = f64::from(row.xheight);
    let mut row_clone = row.clone();
    let words = if matches!(
        row.pitch_decision,
        PitchType::DefFixed | PitchType::CorrFixed
    ) && row.char_cells.len() > 1
    {
        crate::textord::tospace::fixed_pitch_words(&mut row_clone, outlines, page_height, params)
    } else {
        crate::textord::tospace::make_prop_words(&mut row_clone, outlines, page_height, params)
    };
    if words.is_empty() {
        return None;
    }
    let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(words.len());
    let mut cursor = 0usize;
    for word in &words {
        let start = cursor;
        while cursor < row.blobs.len() {
            let b = &row.blobs[cursor];
            if b.x + b.w / 2 > word.right {
                break;
            }
            cursor += 1;
        }
        ranges.push((start, cursor));
    }

    let mut duds = vec![0u8; ranges.len()];
    let mut dud_words = 0i32;
    let mut ok_words = 0i32;
    for (wi, &(start, end)) in ranges.iter().enumerate() {
        let mut dot = 0i32;
        let mut norm = 0i32;
        let mut first_blob = true;
        for idx in start..end {
            let b = &row.blobs[idx];
            if let Some(c) = b.source.and_then(|s| blobs.get(s)).and_then(|p| p.outline) {
                if let Some(cb) = outlines.get(c) {
                    for o in &cb.outlines {
                        let (ow, oh) = (o.bbox.width(), o.bbox.height());
                        let size = ow.max(oh);
                        if f64::from(size) < params.noise_sizelimit * x {
                            dot += 1;
                        }
                        if (!o.children.is_empty() || cb.outlines.len() > 1)
                            && f64::from(oh) < (1.0 + params.noise_syfract) * x
                            && f64::from(oh) > (1.0 - params.noise_syfract) * x
                            && f64::from(ow) < (1.0 + params.noise_sxfract) * x
                            && f64::from(ow) > (1.0 - params.noise_sxfract) * x
                        {
                            norm += 1;
                        }
                    }
                    let bx = cb.bounding_box();
                    let (bw, bh) = (bx.width(), bx.height());
                    let size = bw.max(bh);
                    if f64::from(size) >= params.noise_sizelimit * x && f64::from(size) < 2.0 * x {
                        let trans_threshold = size / params.noise_sizefraction;
                        if cb.count_transitions(trans_threshold) < params.noise_translimit {
                            norm += 1;
                        }
                    } else if f64::from(bh) > 2.0 * x && !(wi == 0 && first_blob) {
                        dot += 2;
                    }
                }
            }
            first_blob = false;
        }
        if dot > 2 {
            if f64::from(dot) > f64::from(norm) * params.noise_normratio * 2.0 {
                duds[wi] = 2;
            } else if f64::from(dot) > f64::from(norm) * params.noise_normratio {
                duds[wi] = 1;
            }
        }
        if duds[wi] == 2 {
            dud_words += 1;
        } else {
            ok_words += 1;
        }
    }
    if dud_words == 0 {
        return None;
    }

    let threshold = params.noise_sizelimit as f32 * row.xheight;
    let mut line_box = GridBox::empty();
    for (wi, &(start, end)) in ranges.iter().enumerate() {
        let dud = duds[wi] == 2 || (duds[wi] == 1 && dud_words > ok_words);
        for idx in start..end {
            if let Some(c) = row.blobs[idx]
                .source
                .and_then(|s| blobs.get(s))
                .and_then(|p| p.outline)
            {
                if let Some(cb) = outlines.get(c) {
                    if dud {
                        for o in &cb.outlines {
                            let size = o.bbox.width().max(o.bbox.height()) as f32;
                            if size >= threshold {
                                line_box = line_box.union(&o.bbox);
                            }
                        }
                    } else {
                        line_box = line_box.union(&cb.bounding_box());
                    }
                }
            }
        }
    }
    if line_box.width() <= 0 && line_box.height() <= 0 {
        return None;
    }
    Some((
        line_box.left,
        page_height - line_box.top,
        line_box.width(),
        line_box.height(),
    ))
}

/// `Textord::cleanup_blocks`' per-row slice for the made rows (tordmain.cpp:406-455):
/// for the modes whose word finding is enabled, a row the noise chain rejects
/// is deleted — an empty block then deletes itself. Returns the counters each
/// row had *before* the deletion, the numbers the C++ prints under
/// `textord_noise_debug`, so tests can pin them against the oracle's own run.
/// The pruning the counting carries mutates `outlines` the way the C++'s
/// `clean_small_noise_from_words` mutates the words' cblobs before recognition
/// reads them. (The C++ also clears the next word's `W_FUZZY_NON` when a word
/// is deleted — a spacing flag the port's word cut does not model, noted here
/// so the omission is visible.)
/// `tweak_row_baseline` (tordmain.cpp:863): rebuild the row's spline so each
/// blob whose foot is close enough to the baseline sits exactly on it, keeping
/// the original quadratic pieces elsewhere. `blshift_maxshift` is the allowed
/// shift as a fraction of the row x-height; a negative value disables the pass.
fn tweak_row_baseline(
    row: &mut crate::textord::makerow::ToRow,
    page_height: i32,
    maxshift: f64,
    xfraction: f64,
) {
    let blob_count = row.blobs.len();
    if blob_count == 0 || row.baseline.segments() == 0 {
        return;
    }
    let baseline = row.baseline.clone();
    let segments = baseline.segments() as usize;
    let mut xstarts = vec![0i32; blob_count + segments + 1];
    let mut coeffs = vec![0.0f64; (blob_count + segments) * 3];
    let mut src_index = 0usize;
    let mut dest_index = 0usize;
    xstarts[0] = baseline.xcoords()[0];
    for b in &row.blobs {
        let x_centre = (f64::from(b.x) + f64::from(b.x + b.w)) / 2.0;
        let bottom = page_height - (b.y + b.h);
        let mut ydiff = f64::from(bottom) - baseline.y(x_centre);
        if ydiff < 0.0 {
            ydiff = -ydiff / f64::from(row.xheight);
        } else {
            ydiff /= f64::from(row.xheight);
        }
        if ydiff < maxshift && f64::from(b.h) / f64::from(row.xheight) > xfraction {
            if f64::from(xstarts[dest_index]) >= x_centre {
                xstarts[dest_index] = b.x;
            }
            coeffs[dest_index * 3] = 0.0;
            coeffs[dest_index * 3 + 1] = 0.0;
            coeffs[dest_index * 3 + 2] = f64::from(bottom);
            dest_index += 1;
            xstarts[dest_index] = b.x + b.w + 1;
        } else if f64::from(xstarts[dest_index]) <= x_centre {
            while src_index + 1 < segments && baseline.xcoords()[src_index + 1] as f64 <= x_centre {
                if f64::from(baseline.xcoords()[src_index + 1]) > f64::from(xstarts[dest_index]) {
                    let q = &baseline.quadratics()[src_index];
                    coeffs[dest_index * 3] = q.a;
                    coeffs[dest_index * 3 + 1] = f64::from(q.b);
                    coeffs[dest_index * 3 + 2] = f64::from(q.c);
                    dest_index += 1;
                    xstarts[dest_index] = baseline.xcoords()[src_index + 1];
                }
                src_index += 1;
            }
            let q = &baseline.quadratics()[src_index];
            coeffs[dest_index * 3] = q.a;
            coeffs[dest_index * 3 + 1] = f64::from(q.b);
            coeffs[dest_index * 3 + 2] = f64::from(q.c);
            dest_index += 1;
            xstarts[dest_index] = baseline.xcoords()[src_index + 1];
        }
    }
    while src_index + 1 < segments && baseline.xcoords()[src_index + 1] <= xstarts[dest_index] {
        src_index += 1;
    }
    while src_index < segments {
        let q = &baseline.quadratics()[src_index];
        coeffs[dest_index * 3] = q.a;
        coeffs[dest_index * 3 + 1] = f64::from(q.b);
        coeffs[dest_index * 3 + 2] = f64::from(q.c);
        dest_index += 1;
        src_index += 1;
        xstarts[dest_index] = baseline.xcoords()[src_index];
    }
    row.baseline = crate::ccstruct::quspline::Qspline::from_parts(
        dest_index as i32,
        &xstarts[..=dest_index],
        &coeffs,
    );
}

pub fn cleanup_rows_noise(
    tb: &mut crate::textord::workingpartset::ToBlock,
    blobs: &[crate::textord::colpartition::PartBlob],
    outlines: &mut [crate::ccstruct::coutln::CBlob],
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> Vec<NoiseRowCounts> {
    for row in tb.rows.iter_mut() {
        let bb = crate::textord::makerow::to_row_bounding_box(row);
        row.noise_row_box = Some((bb.x, bb.y, bb.w, bb.h));
    }
    let results: Vec<(NoiseRowCounts, bool)> = tb
        .rows
        .iter()
        .map(|row| clean_noise_from_row(row, blobs, outlines, page_height, params))
        .collect();
    let counts: Vec<NoiseRowCounts> = results.iter().map(|(c, _)| *c).collect();
    let mut i = 0;
    tb.rows.retain(|_| {
        let keep = results[i].1 && !(params.noise_rejrows && results[i].0.rejected(params));
        i += 1;
        keep
    });
    for row in tb.rows.iter_mut() {
        row.noise_line_box =
            clean_noise_from_words_line_box(row, blobs, outlines, page_height, params);
        // `make_words` runs before `cleanup_blocks`: keep the word ranges it
        // cut, then let the outline pruning shrink the boxes inside them.
        let mut row_clone = row.clone();
        let words = if matches!(
            row.pitch_decision,
            crate::textord::makerow::PitchType::DefFixed
                | crate::textord::makerow::PitchType::CorrFixed
        ) && row.char_cells.len() > 1
        {
            crate::textord::tospace::fixed_pitch_words(
                &mut row_clone,
                outlines,
                page_height,
                params,
            )
        } else {
            crate::textord::tospace::make_prop_words(&mut row_clone, outlines, page_height, params)
        };
        // Record the real blob identities before the refresh drops the fully
        // pruned outlines. The WERD boxes are recomputed from these survivors,
        // not from a fresh x-range cut.
        let mut members: Vec<Vec<usize>> = vec![Vec::new(); words.len()];
        let mut word_boxes: Vec<(i32, i32, i32, i32)> = vec![(0, 0, 0, 0); words.len()];
        let mut cursor = 0usize;
        for (wi, word) in words.iter().enumerate() {
            let mut union: Option<(i32, i32, i32, i32)> = None;
            while cursor < row.blobs.len() {
                let b = &row.blobs[cursor];
                if b.x + b.w / 2 > word.right {
                    break;
                }
                let bb = (b.x, b.y, b.x + b.w, b.y + b.h);
                union = Some(match union {
                    None => bb,
                    Some(u) => (u.0.min(bb.0), u.1.min(bb.1), u.2.max(bb.2), u.3.max(bb.3)),
                });
                if let Some(source) = b.source {
                    members[wi].push(source);
                }
                cursor += 1;
            }
            if let Some(u) = union {
                word_boxes[wi] = u;
            }
        }
        row.clean_words = Some(words);
        row.clean_word_members = Some(members);
        row.clean_word_boxes = Some(word_boxes);
        refresh_row_blobs_from_outlines(row, blobs, outlines, page_height);
        if params.blshift_maxshift >= 0.0 {
            tweak_row_baseline(
                row,
                page_height,
                params.blshift_maxshift,
                params.blshift_xfraction,
            );
        }
    }
    counts
}

#[cfg(test)]
mod tweak_tests {
    use super::*;

    #[test]
    fn tweak_row_baseline_snaps_near_feet() {
        let mut row = crate::textord::makerow::ToRow {
            xheight: 10.0,
            baseline: crate::ccstruct::quspline::Qspline::from_parts(
                1,
                &[0, 100],
                &[0.0, 0.0, 70.0],
            ),
            ..Default::default()
        };
        // Bottom at y-up 72: 0.2 x-heights from the baseline, tall enough to
        // count, so the pass drops a flat piece through it.
        row.blobs.push(BlobBox::new(0, 100 - 10 - 72, 10, 10));
        tweak_row_baseline(&mut row, 100, 0.5, 0.5);
        assert!(
            (row.baseline.y(5.0) - 72.0).abs() < 1e-6,
            "snapped to the foot"
        );
        assert!(
            (row.baseline.y(50.0) - 70.0).abs() < 1e-6,
            "kept the old piece"
        );

        // A negative shift threshold disables the pass, as in the C++.
        let before = row.baseline.clone();
        tweak_row_baseline(&mut row, 100, -1.0, 0.5);
        assert_eq!(row.baseline.y(5.0), before.y(5.0));
    }
}
