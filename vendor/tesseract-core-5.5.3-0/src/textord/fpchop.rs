//! `fixed_chop_coutline` and the outline fragments (textord/fpchop.cpp).
//!
//! Cutting a blob at a vertical chop line splits its outline loops: the part of
//! a loop that runs left of the line becomes a fragment, so does the part right
//! of it, and the cut edges are closed later by matching a fragment's head to
//! its tail. This module holds the cutting half — the fragments themselves and
//! the walk that makes them.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::coutln::{CBlob, COutline, step_delta};
use crate::ccstruct::dir::Dir128;

/// `C_OUTLINE_FRAG` (textord/fpchop.h:27): a piece of an outline cut at a chop
/// line, or the "tail" that stands for the cut edge opposite a head.
///
/// The C++ links a head and its tail through each other (`other_end`); the port
/// keeps that as an arena index.
#[derive(Clone, Debug)]
pub struct COutlineFrag {
    /// `start` — the fragment's first point.
    pub start: (i32, i32),
    /// `end` — the fragment's last point.
    pub end: (i32, i32),
    /// `steps` — the fragment's directions, empty for a tail.
    pub steps: Vec<Dir128>,
    /// `other_end` — the head a tail belongs to, or the tail of a head.
    pub other_end: Option<usize>,
    /// `ycoord` — the y of the cut point.
    pub ycoord: i32,
}

impl COutlineFrag {
    /// `C_OUTLINE_FRAG::C_OUTLINE_FRAG(head, tail_y)` (fpchop.cpp:586): the
    /// unseen end of a cut — a fragment with no steps that points back at its
    /// head and takes the head's own start and end.
    pub fn tail(head: &COutlineFrag, tail_y: i32) -> Self {
        COutlineFrag {
            start: head.start,
            end: head.end,
            steps: Vec::new(),
            other_end: None,
            ycoord: tail_y,
        }
    }

    /// `stepcount` — the fragment's number of steps.
    pub fn stepcount(&self) -> usize {
        self.steps.len()
    }
}

/// The fragments a cut made, and the two lists it filled: the fragments left of
/// the chop line and the ones right of it, each in ascending `ycoord` order as
/// `add_frag_to_list` keeps them.
#[derive(Clone, Debug, Default)]
pub struct Frags {
    pub frags: Vec<COutlineFrag>,
    pub left: Vec<usize>,
    pub right: Vec<usize>,
}

impl Frags {
    fn push(&mut self, frag: COutlineFrag) -> usize {
        self.frags.push(frag);
        self.frags.len() - 1
    }

    /// `add_frag_to_list` (fpchop.cpp:604): insert keeping ascending `ycoord`
    /// order, with a same-ycoord tie going before an entry whose other end sits
    /// below it.
    fn add_ordered(list: &mut Vec<usize>, frags: &[COutlineFrag], frag: usize) {
        let y = frags[frag].ycoord;
        let other_y = frags[frag]
            .other_end
            .map(|o| frags[o].ycoord)
            .unwrap_or(i32::MAX);
        let mut at = list.len();
        for (i, &existing) in list.iter().enumerate() {
            if frags[existing].ycoord > y || (frags[existing].ycoord == y && other_y < y) {
                at = i;
                break;
            }
        }
        list.insert(at, frag);
    }

    /// `save_chop_cfragment` (fpchop.cpp:511): record a fragment running from
    /// `head` to `tail` on the source outline, together with the tail that
    /// stands for the cut edge. A fragment whose cut is a straight jump of its
    /// own length is a no-op and is not recorded.
    #[allow(clippy::too_many_arguments)]
    fn save(
        &mut self,
        head_index: usize,
        head_pos: (i32, i32),
        tail_index: usize,
        tail_pos: (i32, i32),
        srcline: &COutline,
        right: bool,
    ) {
        let length = srcline.pathlength();
        let mut stepcount = tail_index as i32 - head_index as i32;
        if stepcount < 0 {
            stepcount += length as i32;
        }
        let mut jump = tail_pos.1 - head_pos.1;
        if jump < 0 {
            jump = -jump;
        }
        if jump == stepcount {
            return; // It is a nop.
        }
        // The head's steps, wrapping around the loop when the fragment does.
        let mut steps: Vec<Dir128> = Vec::with_capacity(stepcount.max(0) as usize);
        if tail_index > head_index {
            for i in head_index..tail_index {
                steps.push(Dir128::from_chain_code(srcline.steps[i]));
            }
        } else {
            for i in head_index..length {
                steps.push(Dir128::from_chain_code(srcline.steps[i]));
            }
            if tail_index > 0 {
                for i in 0..tail_index {
                    steps.push(Dir128::from_chain_code(srcline.steps[i]));
                }
            }
        }
        let head = self.push(COutlineFrag {
            start: head_pos,
            end: tail_pos,
            steps,
            other_end: None,
            ycoord: head_pos.1,
        });
        let tail = self.push(COutlineFrag::tail(&self.frags[head].clone(), tail_pos.1));
        self.frags[head].other_end = Some(tail);
        self.frags[tail].other_end = Some(head);
        let list = if right {
            &mut self.right
        } else {
            &mut self.left
        };
        Self::add_ordered(list, &self.frags, head);
        Self::add_ordered(list, &self.frags, tail);
    }
}

/// `fixed_chop_coutline` (fpchop.cpp:407): cut the outline into fragments on
/// either side of the chop line. None when the outline does not reach far
/// enough left of the line to be worth cutting, or when it never crosses it.
///
/// The walk starts at the outline's leftmost point and runs around the loop,
/// cutting at every crossing of the chop line: each stretch between two
/// crossings becomes a fragment on the side it lies.
pub fn fixed_chop_coutline(srcline: &COutline, chop_coord: i32, pitch_error: f32) -> Option<Frags> {
    let length = srcline.pathlength();
    if length == 0 {
        return None;
    }
    let step = |i: usize| -> (i32, i32) { step_delta(srcline.steps[i]) };
    let mut pos = srcline.start;
    // Find the leftmost point, which is where the walk starts.
    let mut left_edge = pos.0;
    let mut tail_index = 0usize;
    let mut tail_pos = pos;
    for stepindex in 0..length {
        if pos.0 < left_edge {
            left_edge = pos.0;
            tail_index = stepindex;
            tail_pos = pos;
        }
        let (dx, dy) = step(stepindex);
        pos.0 += dx;
        pos.1 += dy;
    }
    if left_edge as f32 >= chop_coord as f32 - pitch_error {
        return None; // Not worth cutting.
    }
    let mut frags = Frags::default();
    let startindex = tail_index;
    let mut first_frag = true;
    let mut head_index = tail_index;
    let mut head_pos = tail_pos;
    let mut first_index = 0usize;
    let mut first_pos = (0, 0);
    loop {
        // Run to the next crossing of the chop line.
        loop {
            let (dx, dy) = step(tail_index);
            tail_pos.0 += dx;
            tail_pos.1 += dy;
            tail_index += 1;
            if tail_index == length {
                tail_index = 0;
            }
            if tail_pos.0 == chop_coord || tail_index == startindex {
                break;
            }
        }
        if tail_index == startindex {
            if first_frag {
                return None; // Does not cross the line.
            }
            break;
        }
        if !first_frag {
            frags.save(head_index, head_pos, tail_index, tail_pos, srcline, false);
        } else {
            first_index = tail_index;
            first_pos = tail_pos;
            first_frag = false;
        }
        // Skip any step that runs along the chop line.
        while step(tail_index).0 == 0 {
            let (dx, dy) = step(tail_index);
            tail_pos.0 += dx;
            tail_pos.1 += dy;
            tail_index += 1;
            if tail_index == length {
                tail_index = 0;
            }
        }
        head_index = tail_index;
        head_pos = tail_pos;
        // Every rightward run between crossings is a fragment on the right.
        while step(tail_index).0 > 0 {
            loop {
                let (dx, dy) = step(tail_index);
                tail_pos.0 += dx;
                tail_pos.1 += dy;
                tail_index += 1;
                if tail_index == length {
                    tail_index = 0;
                }
                if tail_pos.0 == chop_coord {
                    break;
                }
            }
            frags.save(head_index, head_pos, tail_index, tail_pos, srcline, true);
            while step(tail_index).0 == 0 {
                let (dx, dy) = step(tail_index);
                tail_pos.0 += dx;
                tail_pos.1 += dy;
                tail_index += 1;
                if tail_index == length {
                    tail_index = 0;
                }
            }
            head_index = tail_index;
            head_pos = tail_pos;
        }
        if tail_index == startindex {
            break;
        }
    }
    frags.save(head_index, head_pos, first_index, first_pos, srcline, false);
    Some(frags)
}

/// `C_OUTLINE_FRAG::close` (fpchop.cpp:765): join the fragment's own ends along
/// the cut with fake steps and turn it into an outline. None when the closed
/// loop would be longer than an outline may be.
pub fn close_frag(frag: &COutlineFrag) -> Option<COutline> {
    let fake_count = frag.start.1 - frag.end.1;
    let (fake_count, fake_step) = if fake_count < 0 {
        (-fake_count, Dir128::from_i16(32))
    } else {
        (fake_count, Dir128::from_i16(96))
    };
    let new_count = frag.steps.len() as i32 + fake_count;
    if new_count > crate::ccstruct::coutln::K_MAX_OUTLINE_LENGTH {
        return None; // Cannot join them.
    }
    let mut steps: Vec<Dir128> = frag.steps.clone();
    steps.extend(std::iter::repeat_n(fake_step, fake_count as usize));
    Some(COutline::from_steps(frag.start, &steps))
}

impl Frags {
    /// `join_segments` (fpchop.cpp:729): append `top`'s steps to `bottom`'s,
    /// filling the cut's gap with the fake steps that run along it, and carry
    /// the far end over.
    fn join_segments(&mut self, bottom: usize, top: usize) {
        let fake_count = self.frags[top].start.1 - self.frags[bottom].end.1;
        let (fake_count, fake_step) = if fake_count < 0 {
            (-fake_count, Dir128::from_i16(32))
        } else {
            (fake_count, Dir128::from_i16(96))
        };
        let mut steps = std::mem::take(&mut self.frags[bottom].steps);
        steps.extend(std::iter::repeat_n(fake_step, fake_count as usize));
        steps.extend_from_slice(&self.frags[top].steps);
        self.frags[bottom].steps = steps;
        self.frags[bottom].end = self.frags[top].end;
        if let Some(other) = self.frags[bottom].other_end {
            self.frags[other].end = self.frags[top].end;
        }
    }

    /// `join_chopped_fragments` (fpchop.cpp:692): join two fragments. When they
    /// are each other's ends the one that has steps closes into an outline;
    /// otherwise their segments are joined and the two far ends become each
    /// other's.
    fn join_chopped_fragments(&mut self, bottom: usize, top: usize) -> Option<COutline> {
        if self.frags[bottom].other_end == Some(top) {
            return if self.frags[bottom].steps.is_empty() {
                close_frag(&self.frags[top])
            } else {
                close_frag(&self.frags[bottom])
            };
        }
        if self.frags[bottom].steps.is_empty() {
            let head = self.frags[bottom]
                .other_end
                .expect("a tail points at its head");
            self.join_segments(head, top);
        } else {
            let head = self.frags[top]
                .other_end
                .expect("a tail points at its head");
            self.join_segments(head, bottom);
        }
        let top_other = self.frags[top].other_end;
        let bottom_other = self.frags[bottom].other_end;
        if let Some(t) = top_other {
            self.frags[t].other_end = bottom_other;
        }
        if let Some(b) = bottom_other {
            self.frags[b].other_end = top_other;
        }
        None
    }
}

/// `close_chopped_cfragments` (fpchop.cpp:630): clear a fragment list, joining
/// the fragments into outlines. An outline made soaks up the child outlines it
/// encloses, and one narrower than the pitch error disappears. Whatever is left
/// of the children goes to the destination with the outlines.
pub fn close_chopped_cfragments(
    frags: &mut Frags,
    list: &mut Vec<usize>,
    children: &mut Vec<COutline>,
    pitch_error: f32,
    dest: &mut Vec<COutline>,
) {
    while !list.is_empty() {
        // The C++ takes the first fragment, then looks at the next: when both
        // are unseen ends or both are seen ones, it steps over a fragment whose
        // cut sits at the same y.
        let bottom = list.remove(0);
        if list.is_empty() {
            break; // The C++ would run off the list here too.
        }
        let mut top_at = 0usize;
        let candidate = list[0];
        let both_unseen =
            frags.frags[bottom].steps.is_empty() && frags.frags[candidate].steps.is_empty();
        let both_seen =
            !frags.frags[bottom].steps.is_empty() && !frags.frags[candidate].steps.is_empty();
        if (both_unseen || both_seen)
            && list.len() > 1
            && frags.frags[list[1]].ycoord == frags.frags[candidate].ycoord
        {
            top_at = 1;
        }
        let top = list.remove(top_at);
        let closes = frags.frags[bottom].other_end == Some(top);
        let outline = frags.join_chopped_fragments(bottom, top);
        if closes {
            if let Some(mut made) = outline {
                let mut kept: Vec<COutline> = Vec::new();
                for child in children.drain(..) {
                    if crate::ccstruct::coutln::is_inside(&child, &made) {
                        made.children.push(child);
                    } else {
                        kept.push(child);
                    }
                }
                *children = kept;
                if made.bbox.width() as f32 > pitch_error {
                    dest.push(made);
                }
            }
        }
    }
    for child in children.drain(..) {
        dest.push(child);
    }
}

/// `fixed_split_coutline` (fpchop.cpp:326): put one outline's parts on either
/// side of the chop line, cutting it only when it straddles the line. An
/// outline wholly on one side goes there; one that only just crosses goes with
/// the side its middle is on; otherwise it is chopped, its whole children follow
/// it to a side, and a child that needed cutting itself is dropped.
pub fn fixed_split_coutline(
    srcline: COutline,
    chop_coord: i32,
    pitch_error: f32,
    left: &mut Vec<COutline>,
    right: &mut Vec<COutline>,
) {
    let srcbox = srcline.bbox;
    let mid_left = (srcbox.left + srcbox.right) as f64 <= f64::from(chop_coord) * 2.0;
    if mid_left && (srcbox.right as f32) < chop_coord as f32 + pitch_error {
        left.push(srcline); // Whole outline is on the left.
        return;
    }
    if !mid_left && (srcbox.left as f32) > chop_coord as f32 - pitch_error {
        right.push(srcline); // Whole outline is on the right.
        return;
    }
    // Needs real chopping.
    let Some(mut frags) = fixed_chop_coutline(&srcline, chop_coord, pitch_error) else {
        // Chopping failed: use the middle coordinate.
        if mid_left {
            left.push(srcline);
        } else {
            right.push(srcline);
        }
        return;
    };
    let mut left_ch: Vec<COutline> = Vec::new();
    let mut right_ch: Vec<COutline> = Vec::new();
    for child in srcline.children.iter().cloned() {
        let cbox = child.bbox;
        if cbox.right < chop_coord {
            left_ch.push(child); // Whole child is on the left.
        } else if cbox.left > chop_coord {
            right_ch.push(child); // Whole child is on the right.
        } else if fixed_chop_coutline(&child, chop_coord, 0.0).is_some() {
            // A child that had to be cut is dropped, so no impossible outline
            // is made.
        } else if (cbox.left + cbox.right) as f64 <= f64::from(chop_coord) * 2.0 {
            left_ch.push(child);
        } else {
            right_ch.push(child);
        }
    }
    let mut left_list = std::mem::take(&mut frags.left);
    let mut right_list = std::mem::take(&mut frags.right);
    close_chopped_cfragments(&mut frags, &mut left_list, &mut left_ch, pitch_error, left);
    close_chopped_cfragments(
        &mut frags,
        &mut right_list,
        &mut right_ch,
        pitch_error,
        right,
    );
}

/// `fixed_chop_cblob` (fpchop.cpp:286): chop the blob's outlines, and any
/// outline already standing to the right of the chop, sorting the pieces into
/// the left and right lists.
pub fn fixed_chop_cblob(
    blob: Option<&CBlob>,
    chop_coord: i32,
    pitch_error: f32,
    left: &mut Vec<COutline>,
    right: &mut Vec<COutline>,
) {
    if !right.is_empty() {
        // The outlines already on the right are re-split, so what stays right
        // is what belongs right of the line.
        let mut new_right: Vec<COutline> = Vec::new();
        for old_right in std::mem::take(right) {
            fixed_split_coutline(old_right, chop_coord, pitch_error, left, &mut new_right);
        }
        *right = new_right;
    }
    if let Some(blob) = blob {
        for outline in blob.outlines.clone() {
            fixed_split_coutline(outline, chop_coord, pitch_error, left, right);
        }
    }
}

/// `split_to_blob` (fpchop.cpp:259): split a blob across a chop line into the
/// pieces left of it and the pieces right of it. The C++ frees the blob it was
/// handed; the port borrows it, so the caller keeps ownership.
pub fn split_to_blob(
    blob: Option<&CBlob>,
    chop_coord: i32,
    pitch_error: f32,
    left: &mut Vec<COutline>,
    right: &mut Vec<COutline>,
) {
    if !right.is_empty() || blob.is_some() {
        fixed_chop_cblob(blob, chop_coord, pitch_error, left, right);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pix::binary::PixBinary;
    use crate::textord::scanedg::block_edges;

    fn bar(x0: i32, x1: i32) -> COutline {
        let mut pix = PixBinary::new(x1 + 6, 20);
        for y in 8..12 {
            for x in x0..x1 {
                pix.set(x, y);
            }
        }
        let loops = block_edges(&pix);
        assert_eq!(loops.len(), 1, "one bar");
        loops.into_iter().next().unwrap()
    }

    /// A chop line through a bar cuts both sides of it into fragments.
    #[test]
    fn a_chop_line_through_a_bar_makes_fragments_on_both_sides() {
        let outline = bar(2, 22);
        let mid = 12;
        let frags = fixed_chop_coutline(&outline, mid, 0.0).expect("it crosses the line");
        assert!(
            frags.left.len() >= 2,
            "the left of the bar makes at least a head and its tail: {}",
            frags.left.len()
        );
        assert!(
            frags.right.len() >= 2,
            "so does the right: {}",
            frags.right.len()
        );
        // Every head has steps and points at a tail.
        let heads = frags.frags.iter().filter(|f| !f.steps.is_empty()).count();
        assert_eq!(heads, 2, "one head on each side");
        for f in frags.frags.iter().filter(|f| !f.steps.is_empty()) {
            let other = f.other_end.expect("a head points at its tail");
            assert!(
                frags.frags[other].steps.is_empty(),
                "its other end is a tail"
            );
            assert_eq!(
                frags.frags[other].ycoord, f.end.1,
                "the tail sits at the cut"
            );
        }
    }

    /// A chop line to the left of the bar does not cut it: the outline never
    /// reaches that far.
    #[test]
    fn a_chop_line_clear_of_the_bar_cuts_nothing() {
        let outline = bar(10, 20);
        assert!(fixed_chop_coutline(&outline, 2, 0.0).is_none());
    }

    /// Closing a cut side joins its fragments back into one loop, the half of
    /// the bar that lay on that side.
    #[test]
    fn closing_the_fragments_gives_back_the_halves() {
        let outline = bar(2, 22);
        let mut frags = fixed_chop_coutline(&outline, 12, 0.0).expect("crosses");
        assert_eq!(frags.left.len(), 2, "a head and its tail");
        let mut left = std::mem::take(&mut frags.left);
        let mut children = Vec::new();
        let mut dest = Vec::new();
        close_chopped_cfragments(&mut frags, &mut left, &mut children, 0.0, &mut dest);
        assert!(left.is_empty(), "the list is cleared");
        assert_eq!(dest.len(), 1, "the left half closes into one loop");
        let half = &dest[0];
        assert_eq!(half.bbox.width(), 10, "half of the twenty-wide bar");
        assert_eq!(half.bbox.height(), 4, "still as tall as the bar");
        assert!(half.area() > 0, "a real loop with its area");
    }

    /// An outline narrower than the pitch error is dropped rather than kept.
    #[test]
    fn a_piece_thinner_than_the_pitch_error_disappears() {
        let outline = bar(2, 22);
        let mut frags = fixed_chop_coutline(&outline, 3, 0.0).expect("crosses");
        let mut left = std::mem::take(&mut frags.left);
        let mut children = Vec::new();
        let mut dest = Vec::new();
        // A pitch error past the narrow piece's width drops it.
        close_chopped_cfragments(&mut frags, &mut left, &mut children, 100.0, &mut dest);
        assert!(dest.is_empty(), "nothing wide enough survives");
    }

    /// Splitting a blob across a chop line leaves one outline on each side.
    #[test]
    fn splitting_a_blob_leaves_an_outline_on_each_side() {
        let outline = bar(2, 22);
        let blob = CBlob::new(vec![outline]);
        let mut left: Vec<COutline> = Vec::new();
        let mut right: Vec<COutline> = Vec::new();
        split_to_blob(Some(&blob), 12, 0.0, &mut left, &mut right);
        assert_eq!(left.len(), 1, "the left half");
        assert_eq!(right.len(), 1, "the right half");
        assert_eq!(left[0].bbox.width(), 10, "half of the bar");
        assert_eq!(right[0].bbox.width(), 10, "and the other half");
        assert!(left[0].area() > 0 && right[0].area() > 0);
    }

    /// An outline clear of the chop line is not split at all.
    #[test]
    fn an_outline_clear_of_the_chop_is_not_split() {
        let outline = bar(2, 12);
        let blob = CBlob::new(vec![outline]);
        let mut left: Vec<COutline> = Vec::new();
        let mut right: Vec<COutline> = Vec::new();
        split_to_blob(Some(&blob), 20, 0.0, &mut left, &mut right);
        assert_eq!(left.len(), 1, "it stays whole on the left");
        assert_eq!(left[0].bbox.width(), 10);
        assert!(right.is_empty(), "nothing goes right");
    }

    /// A ring: a 7x7 square with a 3x3 hole.
    fn ring() -> Vec<COutline> {
        let mut pix = PixBinary::new(13, 13);
        for y in 2..9 {
            for x in 2..9 {
                pix.set(x, y);
            }
        }
        for y in 4..7 {
            for x in 4..7 {
                pix.clear(x, y);
            }
        }
        block_edges(&pix)
    }

    /// Cutting a loop that encloses a hole hands the hole to whichever side it
    /// lies on, so a finished outline soaks it up as its child.
    #[test]
    fn a_cut_loop_hands_its_hole_to_a_side() {
        let loops = ring();
        assert_eq!(loops.len(), 1, "one outer loop");
        assert_eq!(loops[0].children.len(), 1, "with the hole under it");
        let outer = loops[0].clone();
        let mid = outer.children[0].bbox.left; // Through the hole's left edge.
        let mut left: Vec<COutline> = Vec::new();
        let mut right: Vec<COutline> = Vec::new();
        fixed_split_coutline(outer, mid, 0.0, &mut left, &mut right);
        assert_eq!(left.len(), 1, "the left of the ring");
        assert_eq!(right.len(), 1, "the right of the ring");
        assert_eq!(
            right[0].children.len(),
            1,
            "the hole went with the right half"
        );
        assert!(left[0].children.is_empty(), "and not the left");
    }

    /// The outlines already standing to the right of a chop are re-split, so one
    /// that belongs on the left moves there.
    #[test]
    fn an_outline_already_right_of_the_chop_is_re_split() {
        let left_bar = bar(2, 12); // x 2..12, well left of the chop at 30
        let right_bar = bar(20, 40);
        let blob = CBlob::new(vec![right_bar]);
        let mut left: Vec<COutline> = vec![left_bar];
        let mut right: Vec<COutline> = Vec::new();
        fixed_chop_cblob(Some(&blob), 30, 0.0, &mut left, &mut right);
        assert_eq!(left.len(), 2, "the moved one and the blob's left piece");
        assert_eq!(right.len(), 1, "the blob's right piece");
        assert_eq!(
            left[0].bbox.width(),
            10,
            "the bar that moved kept its width"
        );
    }

    /// The lists keep ascending ycoord order.
    #[test]
    fn the_fragment_lists_are_ordered_by_ycoord() {
        let outline = bar(2, 22);
        let frags = fixed_chop_coutline(&outline, 12, 0.0).expect("crosses");
        for list in [&frags.left, &frags.right] {
            let ys: Vec<i32> = list.iter().map(|&i| frags.frags[i].ycoord).collect();
            let mut sorted = ys.clone();
            sorted.sort_unstable();
            assert_eq!(ys, sorted, "ascending ycoord");
        }
    }
}
