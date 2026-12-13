//! Port of the row-noise pass in textord/makerow.cpp: the vigorous removal of
//! oversize noise before the spline fitting.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::textord::blobgrid::GridBox;
use crate::textord::makerow::{BlobBox, ToRow};

/// makerow.cpp:402/403.
pub const K_NOISE_SIZE: f64 = 0.5;
pub const K_MIN_SIZE: i32 = 8;
/// makerow.cpp:69.
pub const TEXTORD_MAX_BLOB_OVERLAPS: i32 = 4;

/// The blob's box, Leptonica style: `bottom` is the lower edge.
pub fn box_of(b: &BlobBox) -> GridBox {
    GridBox {
        left: b.x,
        // TBOX semantics: bottom is the smaller y, which in Leptonica's
        // downward frame is the blob's top edge.
        bottom: b.y,
        right: b.x + b.w,
        top: b.y + b.h,
    }
}

/// `CountOverlaps` (makerow.cpp:1757): how many blobs of the row are tall
/// enough and overlap the box substantially.
pub fn count_overlaps(boxed: &GridBox, min_height: i32, blobs: &[BlobBox]) -> i32 {
    blobs
        .iter()
        .filter(|b| {
            let blob_box = box_of(b);
            blob_box.height() >= min_height && boxed.major_overlap(&blob_box)
        })
        .count() as i32
}

/// `dot_of_i` (makerow.cpp:409): whether the small blob looks like the dot of
/// an i rather than noise — it must overlap a taller blob horizontally by
/// enough, and either that blob is tall and thin or (in the C++) a piece of
/// its outline is tall near the dot.
///
/// The outline search has no counterpart in the port, whose blobs carry no
/// outlines, so only the tall-and-thin test can accept a dot here.
pub fn dot_of_i(dot: &BlobBox, other: &BlobBox) -> bool {
    let dotbox = box_of(dot);
    let ibox = box_of(other);
    // Must overlap horizontally by enough and be high enough.
    let overlap = dotbox.right.min(ibox.right) - dotbox.left.max(ibox.left);
    if ibox.height() <= 2 * dotbox.height()
        || (overlap * 2 < ibox.width() && overlap < dotbox.width())
    {
        return false;
    }
    // A tall and thin neighbour is a good i.
    ibox.height() > ibox.width() * 2
}

/// `vigorous_noise_removal` (makerow.cpp:503): for every row, estimate its
/// x-height and drop the blobs smaller than a fraction of it, unless they look
/// like the dot of an i. Returns the number of blobs dropped.
pub fn vigorous_noise_removal(rows: &mut [ToRow]) -> i32 {
    let mut dropped = 0;
    for row in rows.iter_mut() {
        // Estimate the x-height of the row.
        let max_height = row.blobs.iter().map(|b| b.h).max().unwrap_or(0);
        let mut hstats = crate::ccutil::statistics::Stats::new(0, max_height);
        for b in &row.blobs {
            if b.h >= K_MIN_SIZE {
                hstats.add(b.h, 1);
            }
        }
        let xheight = hstats.median();
        // Delete small objects, keeping the plausible i dots.
        let mut kept: Vec<BlobBox> = Vec::new();
        for (i, blob) in row.blobs.iter().enumerate() {
            let boxed = box_of(blob);
            let small = f64::from(boxed.height()) < K_NOISE_SIZE * xheight;
            if small {
                let prev_ok = row
                    .blobs
                    .get(i.wrapping_sub(1))
                    .filter(|_| i > 0)
                    .map(|p| dot_of_i(blob, p))
                    .unwrap_or(false);
                let next_ok = row
                    .blobs
                    .get(i + 1)
                    .map(|n| dot_of_i(blob, n))
                    .unwrap_or(false);
                if prev_ok || next_ok {
                    kept.push(*blob); // Looks OK.
                    continue;
                }
                dropped += 1;
            } else {
                kept.push(*blob);
            }
        }
        row.blobs = kept;
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lone_small_blob_is_dropped() {
        let mut row = ToRow::default();
        // One tall blob sets the x-height; a small one is noise.
        row.blobs.push(BlobBox::new(0, 0, 10, 20));
        row.blobs.push(BlobBox::new(30, 0, 2, 2));
        assert_eq!(vigorous_noise_removal(std::slice::from_mut(&mut row)), 1);
        assert_eq!(row.blobs.len(), 1);
        assert_eq!(row.blobs[0].w, 10);
    }

    #[test]
    fn a_dot_above_a_tall_thin_blob_is_kept() {
        let mut row = ToRow::default();
        // A tall, thin blob (the i) and a small dot over it.
        row.blobs.push(BlobBox::new(0, 0, 4, 30));
        row.blobs.push(BlobBox::new(0, 32, 4, 4));
        assert_eq!(vigorous_noise_removal(std::slice::from_mut(&mut row)), 0);
        assert_eq!(row.blobs.len(), 2, "the dot stays");
    }

    #[test]
    fn overlaps_are_counted_by_major_overlap() {
        let boxes = vec![BlobBox::new(0, 0, 10, 10), BlobBox::new(2, 0, 10, 10)];
        let probe = box_of(&boxes[0]);
        assert_eq!(count_overlaps(&probe, 5, &boxes), 2);
        // A height limit excludes them.
        assert_eq!(count_overlaps(&probe, 20, &boxes), 0);
    }
}
