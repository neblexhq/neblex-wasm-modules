//! Port of the block layer the partition→block transformation needs:
//! `BLOCK`/`TO_BLOCK` (ccstruct/ocrblock.h) as the reduced essentials the
//! colfind passes touch, `WorkingPartSet` (textord/workingpartset.{h,cpp}) and
//! the temp-list assembly the transform runs.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::textord::blobgrid::GridBox;

/// `BLOCK` (ccstruct/ocrblock.h:40) — an output block. The port keeps the
/// geometry, the reading direction and the metrics the block passes set; the
/// recognition-side members belong to the M1 layer.
#[derive(Clone, Debug, Default)]
pub struct Block {
    /// `pdblk.bounding_box_`.
    pub bbox: GridBox,
    /// `pdblk.poly_block()`'s outline, empty for a rectangle. Kept as a vertex
    /// list in the port, since the C++'s POLY_BLOCK only orders its points.
    pub poly: Vec<(i32, i32)>,
    /// `block->skew()` — the rotation that made the textlines horizontal.
    pub skew: (f32, f32),
    /// `median_size()`.
    pub median_width: i32,
    pub median_height: i32,
    /// `right_to_left()`.
    pub right_to_left: bool,
    /// `pdblk.index()`.
    pub index: i32,
    /// `pdblk.poly_block()->isA()` — the partition type the block came from.
    pub block_type: crate::textord::colpartition::PolyBlockType,
    /// `re_rotation()` — the inverse of what was done to the blobs, which the
    /// recogniser needs to get back to image coordinates.
    pub re_rotation: (f32, f32),
    /// `classify_rotation()`.
    pub classify_rotation: (f32, f32),
}

/// `RotateAndExplodeBlobList` (colfind.cpp:1507): rotate each blob's box and
/// record its width and height for the block's median size. The C++ also
/// explodes a blob that carries several outlines from the CJK repair back
/// into separate blobs; the port's blobs carry no outlines, so there is
/// nothing to explode.
pub fn rotate_and_explode_blob_list(
    blob_rotation: (f32, f32),
    blobs: &mut [crate::textord::colpartition::PartBlob],
    order: &[usize],
    widths: &mut crate::ccutil::statistics::Stats,
    heights: &mut crate::ccutil::statistics::Stats,
) {
    for &b in order {
        if blob_rotation != (1.0, 0.0) {
            blobs[b].bbox.rotate(blob_rotation);
        }
        widths.add(blobs[b].bbox.width(), 1);
        heights.add(blobs[b].bbox.height(), 1);
    }
}

/// `FCOORD::rotate` (points.h): the vector rotated by the given rotation.
fn rotate_vec(v: (f32, f32), rot: (f32, f32)) -> (f32, f32) {
    (v.0 * rot.0 - v.1 * rot.1, v.0 * rot.1 + v.1 * rot.0)
}

/// `ColumnFinder::ComputeBlockAndClassifyRotation` (colfind.cpp:1598): the
/// rotation to apply to the blobs of the block — vertical text gets 90
/// degrees relative to the rest — recording the inverse and the classify
/// rotation on the block.
pub fn compute_block_and_classify_rotation(
    block: &mut Block,
    text_rotation: (f32, f32),
    rotation: (f32, f32),
    rerotate: (f32, f32),
) -> (f32, f32) {
    let mut classify_rotation = text_rotation;
    let mut block_rotation = (1.0f32, 0.0f32);
    if block.block_type == crate::textord::colpartition::PolyBlockType::VerticalText {
        // Vertical text is rotated 90 degrees relative to the rest.
        block_rotation = if rerotate.0 == 0.0 {
            rerotate
        } else {
            (0.0f32, -1.0f32)
        };
        block.bbox.rotate(block_rotation);
        classify_rotation = (1.0f32, 0.0f32);
    }
    block_rotation = rotate_vec(block_rotation, rotation);
    // What was done to the blocks is done to the blobs, but the inverse
    // goes on the block, as that is what the DENORM back to the image needs.
    let blob_rotation = block_rotation;
    block.re_rotation = (block_rotation.0, -block_rotation.1);
    block.classify_rotation = classify_rotation;
    blob_rotation
}

/// `ColumnFinder::RotateAndReskewBlocks` (colfind.cpp:1551): undo the deskew
/// on the finished blocks — reflecting first when the input was
/// right-to-left — then rotate the blocks' blobs and record the inverse
/// transformations and the median sizes.
#[allow(clippy::too_many_arguments)]
pub fn rotate_and_reskew_blocks(
    input_is_rtl: bool,
    to_blocks: &mut [ToBlock],
    blobs: &mut [crate::textord::colpartition::PartBlob],
    text_rotation: (f32, f32),
    rotation: (f32, f32),
    rerotate: (f32, f32),
    deskew: &mut (f32, f32),
    reskew: &mut (f32, f32),
) {
    if input_is_rtl {
        // The skew is backwards because of the reflection.
        std::mem::swap(deskew, reskew);
    }
    for (i, to_block) in to_blocks.iter_mut().enumerate() {
        if input_is_rtl {
            // Undo the reflection done before FindTabVectors.
            for v in to_block.block.poly.iter_mut() {
                v.0 = -v.0;
            }
            let bb = to_block.block.bbox;
            to_block.block.bbox = GridBox {
                left: -bb.right,
                bottom: bb.bottom,
                right: -bb.left,
                top: bb.top,
            };
        }
        to_block.block.bbox.rotate(*reskew);
        for v in to_block.block.poly.iter_mut() {
            let rotated = rotate_vec((v.0 as f32, v.1 as f32), *reskew);
            *v = (rotated.0 as i32, rotated.1 as i32);
        }
        // The flags and the skew for the created block.
        to_block.block.right_to_left = input_is_rtl;
        to_block.block.skew = *reskew;
        to_block.block.index = (i + 1) as i32;
        let blob_rotation = compute_block_and_classify_rotation(
            &mut to_block.block,
            text_rotation,
            rotation,
            rerotate,
        );
        // Rotate the blobs and take the median sizes as we go.
        let mut widths =
            crate::ccutil::statistics::Stats::new(0, to_block.block.bbox.width().max(1) - 1);
        let mut heights =
            crate::ccutil::statistics::Stats::new(0, to_block.block.bbox.height().max(1) - 1);
        let order = to_block.blobs.clone();
        rotate_and_explode_blob_list(blob_rotation, blobs, &order, &mut widths, &mut heights);
        to_block.block.median_width = (widths.median() + 0.5) as i32;
        to_block.block.median_height = (heights.median() + 0.5) as i32;
    }
}

/// `TO_BLOCK` (ccstruct/ocrblock.h:200) — the block plus the blobs and rows it
/// owns.
#[derive(Clone, Debug, Default)]
pub struct ToBlock {
    pub block: Block,
    /// The blobs of the block, as indices into the caller's blob arena.
    pub blobs: Vec<usize>,
    /// `get_rows()`.
    pub rows: Vec<crate::textord::makerow::ToRow>,
    /// `line_size` — the median blob size across the block. `TO_BLOCK::line_size`
    /// is a float in the C++ and the colfind path fills it with the blob-height
    /// median (colpartition.cpp:1676), whose fractional part the x-height pass
    /// consumes through `get_min_max_xheight`.
    pub line_size: f32,
    /// `line_spacing`/`max_blob_size`.
    pub line_spacing: f32,
    pub max_blob_size: f32,
    /// `xheight` — the block's fitted x-height.
    pub xheight: f32,
    /// `pitch_decision` — the block's own vote, set by `try_rows_fixed`.
    pub pitch_decision: crate::textord::makerow::PitchType,
    /// `fixed_pitch` — the block's pitch, 0 when proportional; `kern_size`/
    /// `space_size` the average non-space and space (`set_stats` reads them).
    pub fixed_pitch: f32,
    pub kern_size: f32,
    pub space_size: f32,
    /// `min_space`/`max_nonspace` — the block's word-break defaults
    /// (`compute_fixed_pitch` sets them from the x-height, topitch.cpp:296-302).
    pub min_space: i32,
    pub max_nonspace: i32,
    /// `pr_space`/`pr_nonsp` — the block's proportional space and non-space
    /// defaults, also the minimum believable blob width in `row_words2`.
    pub pr_space: f32,
    pub pr_nonsp: f32,
    /// `underlines` — the wide blobs `separate_underlines` took for underlines.
    pub underlines: Vec<usize>,
    /// `large_blobs` — the wide blobs that overlap too many others.
    pub large_blobs: Vec<usize>,
}

/// `WorkingPartSet` (textord/workingpartset.h:35) — the partitions of one
/// column, kept in reading order until they can be turned into blocks.
#[derive(Clone, Debug, Default)]
pub struct WorkingPartSet {
    /// `part_set_` — the partitions, in the order they were added.
    pub part_set: Vec<usize>,
    /// `latest_part_`.
    pub latest_part: Option<usize>,
    /// `completed_blocks_`/`to_blocks_`.
    pub completed_blocks: Vec<Block>,
    pub to_blocks: Vec<ToBlock>,
}

impl WorkingPartSet {
    pub fn new() -> Self {
        WorkingPartSet::default()
    }

    /// `WorkingPartSet::AddPartition` (workingpartset.cpp:29): put the
    /// partition after its upper partner, or at the end when it has none (or
    /// the run restarts).
    pub fn add_partition(
        &mut self,
        part: usize,
        partners_of: &dyn Fn(usize, bool) -> Option<usize>,
    ) {
        let partner = partners_of(part, true);
        if let (Some(latest), Some(p)) = (self.latest_part, partner) {
            if partners_of(latest, false) != Some(part) {
                // Reposition to the correct partner, or to the end.
                if let Some(pos) = self.part_set.iter().position(|&q| q == p) {
                    self.part_set.insert(pos + 1, part);
                    self.latest_part = Some(part);
                    return;
                }
            }
        }
        // This partition goes at the end of the list.
        self.part_set.push(part);
        self.latest_part = Some(part);
    }

    /// `WorkingPartSet::MakeBlocks` (workingpartset.cpp:78): gather the
    /// partitions into runs that belong in one block — following the partner
    /// chain, and merging adjacent runs of the same type when the boxes allow —
    /// then make each run into blocks, appending them to the completed lists.
    #[allow(clippy::too_many_arguments)]
    pub fn make_blocks(
        &mut self,
        bleft: (i32, i32),
        tright: (i32, i32),
        resolution: i32,
        parts: &mut [crate::textord::colpartition::ColPartition],
        blobs: &[crate::textord::colpartition::PartBlob],
        used_parts: &mut Vec<usize>,
    ) {
        use crate::textord::colpartition::{BlobRegionType, ColPartition, PolyBlockType};
        while !self.part_set.is_empty() {
            let mut block_parts: Vec<usize> = Vec::new();
            let mut text_block = false;
            loop {
                let part = self.part_set.remove(0);
                let (region, box_type, is_text, is_line) = {
                    let p = &parts[part];
                    (
                        p.blob_type(),
                        p.box_type(),
                        p.is_text_type(),
                        p.blob_type().is_line(),
                    )
                };
                if region == BlobRegionType::Unknown
                    || (is_text && box_type != PolyBlockType::Table)
                {
                    text_block = true;
                }
                block_parts.push(part);
                let mut next_part = parts[part].singleton_partner(false);
                if self.part_set.is_empty() || next_part != Some(self.part_set[0]) {
                    // Sequences of partitions can get split by titles.
                    next_part = None;
                }
                // Merge adjacent runs of the same type, letting the line
                // spacing determine the real boundary.
                if next_part.is_none() && !self.part_set.is_empty() {
                    let next_block_part = self.part_set[0];
                    let part_box = parts[part].bbox;
                    let next_box = parts[next_block_part].bbox;
                    let next_type = parts[next_block_part].box_type();
                    let next_line = parts[next_block_part].blob_type().is_line();
                    if ColPartition::types_similar(box_type, next_type)
                        && !is_line
                        && !next_line
                        && next_box.bottom <= part_box.top
                        && (text_block || part_box.bottom <= next_box.top)
                    {
                        next_part = Some(next_block_part);
                    }
                }
                if self.part_set.is_empty() || next_part.is_none() {
                    break;
                }
            }
            if !text_block {
                if let Some(to_block) = ColPartition::make_block(
                    bleft,
                    tright,
                    &mut block_parts,
                    parts,
                    blobs,
                    used_parts,
                ) {
                    self.completed_blocks.push(to_block.block.clone());
                    self.to_blocks.push(to_block);
                }
            } else {
                // Further sub-divide text blocks where the linespacing changes.
                let (mut blocks, mut to_blocks) = ColPartition::line_spacing_blocks(
                    bleft,
                    tright,
                    resolution,
                    &block_parts,
                    parts,
                    blobs,
                    used_parts,
                );
                self.completed_blocks.append(&mut blocks);
                self.to_blocks.append(&mut to_blocks);
            }
        }
        self.latest_part = None;
    }

    /// `WorkingPartSet::ExtractCompletedBlocks` (workingpartset.cpp:54): make
    /// the blocks this set still holds and return them.
    #[allow(clippy::too_many_arguments)]
    pub fn extract_completed_blocks(
        &mut self,
        bleft: (i32, i32),
        tright: (i32, i32),
        resolution: i32,
        parts: &mut [crate::textord::colpartition::ColPartition],
        blobs: &[crate::textord::colpartition::PartBlob],
        used_parts: &mut Vec<usize>,
    ) -> (Vec<Block>, Vec<ToBlock>) {
        self.make_blocks(bleft, tright, resolution, parts, blobs, used_parts);
        (
            std::mem::take(&mut self.completed_blocks),
            std::mem::take(&mut self.to_blocks),
        )
    }

    /// `WorkingPartSet::InsertCompletedBlocks` (workingpartset.cpp:68): put the
    /// given blocks at the front, so the reading order stays right.
    pub fn insert_completed_blocks(&mut self, mut blocks: Vec<Block>, mut to_blocks: Vec<ToBlock>) {
        blocks.append(&mut self.completed_blocks);
        self.completed_blocks = blocks;
        // The TO_BLOCKs are the blocks' owners, so they are prepended in step.
        let mut head = std::mem::take(&mut self.to_blocks);
        to_blocks.append(&mut head);
        self.to_blocks = to_blocks;
    }
}

/// `ColumnFinder::AddToTempPartList` (colfind.cpp:1392): insert the partition
/// into the temp list of its grid row, ahead of its lower partner, ahead of any
/// partition it is above, and after the incompatible ones.
pub fn add_to_temp_part_list(
    temp_list: &mut Vec<usize>,
    parts: &[crate::textord::colpartition::ColPartition],
    part: usize,
) {
    let mid_y = parts[part].mid_y();
    let mut insert_at = temp_list.len();
    for (i, &test_part) in temp_list.iter().enumerate() {
        if parts[part].box_type() == crate::textord::colpartition::PolyBlockType::Noise
            || parts[test_part].box_type() == crate::textord::colpartition::PolyBlockType::Noise
        {
            continue; // Noise stays in sequence.
        }
        if Some(test_part) == parts[part].singleton_partner(false) {
            insert_at = i; // Insert before its lower partner.
            break;
        }
        let neighbour_y = (parts[test_part].median_bottom + parts[test_part].median_top) / 2;
        if neighbour_y < mid_y {
            insert_at = i; // part is above test_part, so insert it.
            break;
        }
        if !parts[part].h_overlaps(&parts[test_part])
            && !parts[part].within_same_margins(&parts[test_part])
        {
            continue; // Incompatibles stay in order.
        }
    }
    temp_list.insert(insert_at, part);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::colpartition::{BlobRegionType, ColPartition};

    #[test]
    fn a_partition_without_a_partner_goes_to_the_end() {
        let mut set = WorkingPartSet::new();
        let none = |_p: usize, _upper: bool| None;
        set.add_partition(1, &none);
        set.add_partition(2, &none);
        assert_eq!(set.part_set, vec![1, 2]);
        assert_eq!(set.latest_part, Some(2));
    }

    #[test]
    fn completed_blocks_are_prepended() {
        let mut set = WorkingPartSet::new();
        set.completed_blocks.push(Block::default());
        set.insert_completed_blocks(vec![Block::default(), Block::default()], vec![]);
        assert_eq!(set.completed_blocks.len(), 3);
    }

    #[test]
    fn the_temp_list_keeps_reading_order() {
        let mut parts: Vec<ColPartition> = (0..3)
            .map(|_| {
                let mut p = ColPartition::new(BlobRegionType::Text, (0, 1));
                p.bbox = GridBox {
                    left: 0,
                    bottom: 0,
                    right: 10,
                    top: 20,
                };
                p
            })
            .collect();
        // MidY comes from the bounding box, so the test sets both.
        parts[0].bbox = GridBox {
            left: 0,
            bottom: 0,
            right: 10,
            top: 20,
        };
        parts[0].median_bottom = 0;
        parts[0].median_top = 20;
        parts[1].bbox = GridBox {
            left: 0,
            bottom: 30,
            right: 10,
            top: 50,
        };
        parts[1].median_bottom = 30;
        parts[1].median_top = 50;
        parts[2].bbox = GridBox {
            left: 0,
            bottom: 15,
            right: 10,
            top: 35,
        };
        parts[2].median_bottom = 15;
        parts[2].median_top = 35;
        let mut temp: Vec<usize> = Vec::new();
        add_to_temp_part_list(&mut temp, &parts, 0);
        add_to_temp_part_list(&mut temp, &parts, 1);
        // Part 1 sits above part 0, so it comes first; part 2 in between.
        assert_eq!(temp, vec![1, 0]);
        add_to_temp_part_list(&mut temp, &parts, 2);
        assert_eq!(temp, vec![1, 2, 0], "top to bottom");
    }
}
