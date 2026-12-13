//! Port of textord/alignedblob.{h,cpp} — finding sets of vertically aligned
//! blob edges, shared by tab-stop finding (TabFind) and vertical-line
//! finding (LineFind).
//!
//! Ported here: the alignment search parameters. The search itself
//! (`AlignTabs`/`FindAlignedBlob`/`FindVerticalAlignment`) follows.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::textord::blobgrid::{BlobGrid, GridBox, GridSearch};
use crate::textord::colpartition::{PartBlob, TabType};
use crate::textord::tabvector::{TabAlignment, TabVector};

/// alignedblob.cpp:46 — alignment tolerance fraction for aligned tabs.
pub const K_ALIGNED_FRACTION: f64 = 0.03125;
/// alignedblob.cpp:48 — alignment tolerance fraction for ragged tabs.
pub const K_RAGGED_FRACTION: f64 = 2.5;
/// alignedblob.cpp:50 — minimum gutter gap fraction for aligned blobs.
pub const K_ALIGNED_GAP_FRACTION: f64 = 0.75;
/// alignedblob.cpp:52 — minimum gutter gap fraction for ragged tabs.
pub const K_RAGGED_GAP_FRACTION: f64 = 1.0;
/// alignedblob.cpp:54 — alignment tolerance for line finding.
pub const K_VLINE_ALIGNMENT: i32 = 3;
/// alignedblob.cpp:56 — gutter gap tolerance for line finding.
pub const K_VLINE_GUTTER: i32 = 1;
/// alignedblob.cpp:58 — search size for line finding.
pub const K_VLINE_SEARCH_SIZE: i32 = 150;
/// alignedblob.cpp:60 — min points for a ragged tab stop.
pub const K_MIN_RAGGED_TABS: i32 = 5;
/// alignedblob.cpp:62 — min points for an aligned tab stop.
pub const K_MIN_ALIGNED_TABS: i32 = 4;
/// alignedblob.cpp:64 — minimum height of a vertical line.
pub const K_VLINE_MIN_LENGTH: i32 = 300;
/// alignedblob.cpp:68 — minimum gradient for a vertical tab vector.
pub const K_MIN_TAB_GRADIENT: f64 = 4.0;
/// alignedblob.cpp:72 — skew tolerance divisor.
pub const K_MAX_SKEW_FACTOR: i32 = 15;

/// `AlignedBlobParams` (alignedblob.h:38) — the search parameters.
#[derive(Clone, Debug)]
pub struct AlignedBlobParams {
    pub gutter_fraction: f64,
    /// We are looking at right edges.
    pub right_tab: bool,
    /// We are looking for a ragged (vs aligned) edge.
    pub ragged: bool,
    pub alignment: TabAlignment,
    /// Type to flag blobs if accepted.
    pub confirmed_type: TabType,
    /// Max vertical gap to be tolerated.
    pub max_v_gap: i32,
    /// Minimum gutter between columns.
    pub min_gutter: i32,
    /// Tolerances allowed on horizontal alignment of aligned edges.
    pub l_align_tolerance: i32,
    pub r_align_tolerance: i32,
    /// Conditions for accepting a line.
    pub min_points: i32,
    pub min_length: i32,
    /// Current estimate of the logical vertical.
    pub vertical: (i32, i32),
}

/// `int(x + 0.5)` as the C++ writes the tolerance rounding.
#[inline]
fn rounded(v: f64) -> i32 {
    (v + 0.5).floor() as i32
}

impl AlignedBlobParams {
    /// The tab-stop constructor (alignedblob.cpp:81).
    #[allow(clippy::too_many_arguments)]
    pub fn for_tabs(
        vertical_x: i32,
        vertical_y: i32,
        height: i32,
        v_gap_multiple: i32,
        min_gutter_width: i32,
        resolution: i32,
        align0: TabAlignment,
    ) -> Self {
        let right_tab = matches!(
            align0,
            TabAlignment::RightRagged | TabAlignment::RightAligned
        );
        let ragged = matches!(align0, TabAlignment::LeftRagged | TabAlignment::RightRagged);
        let mut p = AlignedBlobParams {
            right_tab,
            ragged,
            alignment: align0,
            confirmed_type: TabType::Confirmed,
            min_length: 0,
            gutter_fraction: 0.0,
            max_v_gap: height * v_gap_multiple,
            min_gutter: 0,
            l_align_tolerance: 0,
            r_align_tolerance: 0,
            min_points: 0,
            vertical: (0, 0),
        };
        if ragged {
            // Ragged edges are much more generous with the inside alignment
            // fraction, but require a much bigger gutter.
            p.gutter_fraction = K_RAGGED_GAP_FRACTION;
            if align0 == TabAlignment::RightRagged {
                p.l_align_tolerance = rounded(f64::from(resolution) * K_RAGGED_FRACTION);
                p.r_align_tolerance = rounded(f64::from(resolution) * K_ALIGNED_FRACTION);
            } else {
                p.l_align_tolerance = rounded(f64::from(resolution) * K_ALIGNED_FRACTION);
                p.r_align_tolerance = rounded(f64::from(resolution) * K_RAGGED_FRACTION);
            }
            p.min_points = K_MIN_RAGGED_TABS;
        } else {
            p.gutter_fraction = K_ALIGNED_GAP_FRACTION;
            p.l_align_tolerance = rounded(f64::from(resolution) * K_ALIGNED_FRACTION);
            p.r_align_tolerance = rounded(f64::from(resolution) * K_ALIGNED_FRACTION);
            p.min_points = K_MIN_ALIGNED_TABS;
        }
        p.min_gutter = rounded(f64::from(height) * p.gutter_fraction);
        if p.min_gutter < min_gutter_width {
            p.min_gutter = min_gutter_width;
        }
        p.set_vertical(vertical_x, vertical_y);
        p
    }

    /// The vertical-line constructor (alignedblob.cpp:121).
    pub fn for_lines(vertical_x: i32, vertical_y: i32, width: i32) -> Self {
        let mut p = AlignedBlobParams {
            gutter_fraction: 0.0,
            right_tab: false,
            ragged: false,
            alignment: TabAlignment::Separator,
            confirmed_type: TabType::VLine,
            max_v_gap: K_VLINE_SEARCH_SIZE,
            min_gutter: K_VLINE_GUTTER,
            l_align_tolerance: 0,
            r_align_tolerance: 0,
            min_points: 1,
            min_length: K_VLINE_MIN_LENGTH,
            vertical: (0, 0),
        };
        p.l_align_tolerance = K_VLINE_ALIGNMENT.max(width);
        p.r_align_tolerance = K_VLINE_ALIGNMENT.max(width);
        p.set_vertical(vertical_x, vertical_y);
        p
    }

    /// `set_vertical`: fit the vertical vector into a 16-bit coordinate pair.
    fn set_vertical(&mut self, vertical_x: i32, vertical_y: i32) {
        let mut factor = 1i32;
        if vertical_y > i16::MAX as i32 {
            factor = vertical_y / i16::MAX as i32 + 1;
        }
        self.vertical = (vertical_x / factor, vertical_y / factor);
    }
}

/// `AtLeast2LineCrossings` (alignedblob.cpp:214).
fn at_least_2_line_crossings(blobs: &[PartBlob], good_points: &[usize]) -> bool {
    let total: i32 = good_points.iter().map(|&i| blobs[i].line_crossings).sum();
    total >= 2
}

/// `AlignedBlob` — the aligned-edge search over a BlobGrid. The C++ derives
/// from BlobGrid; here the grid is borrowed, and the blob arena is passed in
/// (the search classifies the blobs it accepts).
pub struct AlignedBlob<'a> {
    pub grid: &'a BlobGrid,
}

impl<'a> AlignedBlob<'a> {
    pub fn new(grid: &'a BlobGrid) -> Self {
        AlignedBlob { grid }
    }

    /// The tab type of the side the search cares about.
    fn tab_type(blobs: &[PartBlob], idx: usize, right_tab: bool) -> TabType {
        if right_tab {
            blobs[idx].right_tab_type
        } else {
            blobs[idx].left_tab_type
        }
    }

    /// `FindAlignedBlob` (alignedblob.cpp:372): search vertically for a blob
    /// aligned with `bbox`, returning it and the end y.
    #[allow(clippy::too_many_arguments)]
    fn find_aligned_blob(
        &self,
        p: &AlignedBlobParams,
        top_to_bottom: bool,
        blobs: &mut [PartBlob],
        boxes: &[GridBox],
        bbox: usize,
        x_start: i32,
    ) -> (Option<usize>, i32) {
        let boxed = boxes[bbox];
        // Forward progress: new blobs must extend the line past start_y.
        let start_y = if top_to_bottom {
            boxed.bottom
        } else {
            boxed.top
        };
        let skew_tolerance = p.max_v_gap / K_MAX_SKEW_FACTOR;
        // The search box must hold everything within max_v_gap in the
        // direction of travel, allowing for the current skew estimate.
        let mut x2 = (p.max_v_gap * p.vertical.0 + p.vertical.1 / 2) / p.vertical.1;
        let mut end_y;
        if top_to_bottom {
            x2 = x_start - x2;
            end_y = start_y - p.max_v_gap;
        } else {
            x2 += x_start;
            end_y = start_y + p.max_v_gap;
        }
        let mut xmin = x_start.min(x2) - skew_tolerance;
        let mut xmax = x_start.max(x2) + skew_tolerance;
        // Direction-specific tolerances.
        if p.right_tab {
            xmax += p.min_gutter;
            xmin -= p.l_align_tolerance;
        } else {
            xmax += p.r_align_tolerance;
            xmin -= p.min_gutter;
        }
        let mut vsearch = GridSearch::new(self.grid);
        vsearch.start_vertical_search(xmin, xmax, start_y);
        let mut result: Option<usize> = None;
        let mut backup_result: Option<usize> = None;
        while let Some(neighbour) = vsearch.next_vertical_search(top_to_bottom) {
            if neighbour == bbox {
                continue;
            }
            let nbox = boxes[neighbour];
            let n_y = (nbox.top + nbox.bottom) / 2;
            if (!top_to_bottom && n_y > start_y + p.max_v_gap)
                || (top_to_bottom && n_y < start_y - p.max_v_gap)
            {
                break; // Gone far enough.
            }
            // Forward progress must be strictly in the search direction.
            if (n_y < start_y) != top_to_bottom || nbox.y_overlap(&boxed) {
                continue;
            }
            if let Some(r) = result {
                if boxes[r].y_gap(&nbox) > self.grid.base.gridsize {
                    return (Some(r), end_y); // This result is clear.
                }
            }
            if let Some(b) = backup_result {
                if p.ragged && result.is_none() && boxes[b].y_gap(&nbox) > self.grid.base.gridsize {
                    return (Some(b), end_y);
                }
            }
            // A separator line makes the neighbour "not exist".
            let x_at_n_y = x_start + (n_y - start_y) * p.vertical.0 / p.vertical.1;
            if x_at_n_y < blobs[neighbour].left_crossing_rule
                || x_at_n_y > blobs[neighbour].right_crossing_rule
            {
                continue;
            }
            let n_left = nbox.left;
            let n_right = nbox.right;
            let n_x = if p.right_tab { n_right } else { n_left };
            if p.right_tab
                && n_left < x_at_n_y + p.min_gutter
                && n_right > x_at_n_y + p.r_align_tolerance
                && (p.ragged
                    || f64::from(n_left)
                        < f64::from(x_at_n_y) + p.gutter_fraction * f64::from(nbox.height()))
            {
                // In the gutter: end of line.
                if blobs[bbox].right_tab_type >= TabType::MaybeAligned {
                    blobs[bbox].right_tab_type = TabType::Deleted;
                }
                end_y = if top_to_bottom { nbox.top } else { nbox.bottom };
                return (None, end_y);
            }
            if !p.right_tab
                && n_left < x_at_n_y - p.l_align_tolerance
                && n_right > x_at_n_y - p.min_gutter
                && (p.ragged
                    || f64::from(n_right)
                        > f64::from(x_at_n_y) - p.gutter_fraction * f64::from(nbox.height()))
            {
                if blobs[bbox].left_tab_type >= TabType::MaybeAligned {
                    blobs[bbox].left_tab_type = TabType::Deleted;
                }
                end_y = if top_to_bottom { nbox.top } else { nbox.bottom };
                return (None, end_y);
            }
            if (p.right_tab && blobs[neighbour].leader_on_right)
                || (!p.right_tab && blobs[neighbour].leader_on_left)
            {
                continue; // Neighbours of leaders are not usable.
            }
            if n_x <= x_at_n_y + p.r_align_tolerance && n_x >= x_at_n_y - p.l_align_tolerance {
                let n_type = Self::tab_type(blobs, neighbour, p.right_tab);
                if n_type != TabType::None && (p.ragged || n_type != TabType::MaybeRagged) {
                    match result {
                        None => result = Some(neighbour),
                        Some(r) => {
                            // Keep the closest neighbour by Euclidean distance.
                            let old = boxes[r];
                            let mut x_diff =
                                (if p.right_tab { old.right } else { old.left }) - x_at_n_y;
                            let mut y_diff = (old.top + old.bottom) / 2 - start_y;
                            let old_dist = x_diff * x_diff + y_diff * y_diff;
                            x_diff = n_x - x_at_n_y;
                            y_diff = n_y - start_y;
                            let new_dist = x_diff * x_diff + y_diff * y_diff;
                            if new_dist < old_dist {
                                result = Some(neighbour);
                            }
                        }
                    }
                } else if let Some(b) = backup_result {
                    let backup_box = boxes[b];
                    if (p.right_tab && backup_box.right < nbox.right)
                        || (!p.right_tab && backup_box.left > nbox.left)
                    {
                        backup_result = Some(neighbour);
                    }
                } else {
                    backup_result = Some(neighbour);
                }
            }
        }
        (result.or(backup_result), end_y)
    }

    /// `AlignTabs` (alignedblob.cpp:321): collect the aligned blobs in one
    /// direction, returning the point count and the extended end y.
    #[allow(clippy::too_many_arguments)]
    fn align_tabs(
        &self,
        p: &AlignedBlobParams,
        top_to_bottom: bool,
        blobs: &mut [PartBlob],
        boxes: &[GridBox],
        bbox_start: usize,
        good_points: &mut Vec<usize>,
    ) -> (i32, i32) {
        let mut ptcount = 0i32;
        let mut end_y = 0i32;
        let mut bbox = Some(bbox_start);
        let mut x_start = if p.right_tab {
            boxes[bbox_start].right
        } else {
            boxes[bbox_start].left
        };
        while let Some(b) = bbox {
            let t = Self::tab_type(blobs, b, p.right_tab);
            let current = if top_to_bottom {
                good_points.first().copied()
            } else {
                good_points.last().copied()
            };
            if ((t != TabType::None && t != TabType::MaybeRagged) || p.ragged) && current != Some(b)
            {
                if top_to_bottom {
                    good_points.insert(0, b);
                } else {
                    good_points.push(b);
                }
                ptcount += 1;
            }
            // FindAlignedBlob guarantees forward progress, so this ends.
            let (next, ey) = self.find_aligned_blob(p, top_to_bottom, blobs, boxes, b, x_start);
            end_y = ey;
            bbox = next;
            if let Some(n) = next {
                if !p.ragged {
                    x_start = if p.right_tab {
                        boxes[n].right
                    } else {
                        boxes[n].left
                    };
                }
            }
        }
        (ptcount, end_y)
    }

    /// `FindVerticalAlignment` (alignedblob.cpp:234): build a `TabVector`
    /// through the aligned blobs, or None when the run is not good enough.
    #[allow(clippy::too_many_arguments)]
    pub fn find_vertical_alignment(
        &self,
        p: AlignedBlobParams,
        blobs: &mut [PartBlob],
        boxes: &[GridBox],
        bbox: usize,
        vertical_x: &mut i32,
        vertical_y: &mut i32,
    ) -> Option<TabVector> {
        let mut good_points: Vec<usize> = Vec::new();
        let (down, ext_end_y) = self.align_tabs(&p, false, blobs, boxes, bbox, &mut good_points);
        let (up, ext_start_y) = self.align_tabs(&p, true, blobs, boxes, bbox, &mut good_points);
        let pt_count = down + up;
        if good_points.is_empty() {
            return None;
        }
        let last = *good_points.last().unwrap();
        let first = good_points[0];
        let end_y = boxes[last].top;
        let end_x = if p.right_tab {
            boxes[last].right
        } else {
            boxes[last].left
        };
        let start_x = if p.right_tab {
            boxes[first].right
        } else {
            boxes[first].left
        };
        let start_y = boxes[first].bottom;
        // A decent vector needs enough points, enough length, and (unless it
        // is ragged) a minimum gradient, i.e. a bounded skew.
        let at_least_2_crossings = at_least_2_line_crossings(blobs, &good_points);
        if (pt_count >= p.min_points
            && end_y - start_y >= p.min_length
            && (p.ragged
                || f64::from(end_y - start_y)
                    >= f64::from((end_x - start_x).abs()) * K_MIN_TAB_GRADIENT))
            || at_least_2_crossings
        {
            let mut confirmed_points = 0i32;
            for &b in &good_points {
                if Self::tab_type(blobs, b, p.right_tab) == p.confirmed_type {
                    confirmed_points += 1;
                }
            }
            // Ragged vectors may not use too many already confirmed points.
            if !p.ragged || confirmed_points + confirmed_points < pt_count {
                for &b in &good_points {
                    if p.right_tab {
                        blobs[b].right_tab_type = p.confirmed_type;
                    } else {
                        blobs[b].left_tab_type = p.confirmed_type;
                    }
                }
                let mut vector = TabVector::fit_vector(
                    p.alignment,
                    p.vertical,
                    ext_start_y,
                    ext_end_y,
                    &good_points,
                    vertical_x,
                    vertical_y,
                    boxes,
                )?;
                vector.intersects_other_lines = at_least_2_crossings;
                return Some(vector);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_tab_params_follow_the_cpp_arithmetic() {
        // resolution 300 → tolerance int(300*0.03125 + 0.5) = int(9.875) = 9
        let p = AlignedBlobParams::for_tabs(1, 0, 20, 5, 30, 300, TabAlignment::LeftAligned);
        assert!(!p.right_tab && !p.ragged);
        assert_eq!((p.l_align_tolerance, p.r_align_tolerance), (9, 9));
        assert_eq!(p.min_points, K_MIN_ALIGNED_TABS);
        assert_eq!(p.max_v_gap, 100);
        // min_gutter = max(int(20*0.75 + 0.5) = 15, 30) = 30
        assert_eq!(p.min_gutter, 30);
        assert_eq!(p.confirmed_type, TabType::Confirmed);
        assert_eq!(p.vertical, (1, 0));
    }

    #[test]
    fn ragged_params_use_the_ragged_fractions() {
        // Right ragged: left tolerance ragged (2.5), right aligned.
        let p = AlignedBlobParams::for_tabs(1, 0, 20, 5, 0, 300, TabAlignment::RightRagged);
        assert!(p.right_tab && p.ragged);
        assert_eq!(p.l_align_tolerance, rounded(300.0 * 2.5)); // 750
        assert_eq!(p.r_align_tolerance, rounded(300.0 * 0.03125)); // 9
        assert_eq!(p.min_points, K_MIN_RAGGED_TABS);
        // Ragged gutter fraction is 1.0 → min_gutter = 20.
        assert_eq!(p.min_gutter, 20);

        // Left ragged mirrors the tolerances.
        let p = AlignedBlobParams::for_tabs(1, 0, 20, 5, 0, 300, TabAlignment::LeftRagged);
        assert_eq!(p.l_align_tolerance, 9);
        assert_eq!(p.r_align_tolerance, 750);
    }

    #[test]
    fn vertical_line_params_use_the_line_constants() {
        let p = AlignedBlobParams::for_lines(0, 1, 2);
        assert_eq!(p.alignment, TabAlignment::Separator);
        assert_eq!(p.confirmed_type, TabType::VLine);
        assert_eq!(p.max_v_gap, K_VLINE_SEARCH_SIZE);
        assert_eq!(p.min_gutter, K_VLINE_GUTTER);
        assert_eq!(p.min_points, 1);
        assert_eq!(p.min_length, K_VLINE_MIN_LENGTH);
        // max(3, width)
        assert_eq!((p.l_align_tolerance, p.r_align_tolerance), (3, 3));
        let p = AlignedBlobParams::for_lines(0, 1, 10);
        assert_eq!((p.l_align_tolerance, p.r_align_tolerance), (10, 10));
        assert_eq!(p.vertical, (0, 1));
    }

    #[test]
    fn oversized_verticals_are_shrunk() {
        let big = i16::MAX as i32 * 3;
        let p = AlignedBlobParams::for_tabs(0, big, 20, 5, 0, 300, TabAlignment::LeftAligned);
        assert_eq!(p.vertical, (0, big / 4));
    }
}
