//! `C_OUTLINE`/`C_BLOB` (ccstruct/coutln.h, ccstruct/blobs.h) — the port's
//! minimal outline model.
//!
//! Tesseract's blobs own their rasterised outline: a loop of crack-edge steps
//! (`C_OUTLINE`) taken from the image by the edge scanner, with the child loops
//! (the holes) hanging off it. The port's layout analysis works from bounding
//! boxes alone, so this model is built only where an outline is genuinely read
//! — the underline family (`test_underline`, `separate_underlines`,
//! `crotate_cblob`, `restore_underlined_blobs`).
//!
//! Coordinate convention: the C++ reads the image row `height - 1 - y` into
//! TBOX row `y`, so outlines live in the port's y-up grid space (the same space
//! as `GridBox`), with the top of the page at the largest y.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::dir::Dir128;
use crate::ccutil::statistics::Stats;
use crate::textord::blobgrid::GridBox;

/// The crack-edge steps are quarter turns: left, down, right, up.
///
/// `h_edge` writes 0 for a leftward step and 2 for a rightward one; `v_edge`
/// writes 1 for a downward step and 3 for an upward one (scanedg.cpp:246-335).
pub const STEP_LEFT: i8 = 0;
pub const STEP_DOWN: i8 = 1;
pub const STEP_RIGHT: i8 = 2;
pub const STEP_UP: i8 = 3;

/// `C_OUTLINE::step`: a chain code as a displacement.
pub fn step_delta(step: i8) -> (i32, i32) {
    match step {
        STEP_LEFT => (-1, 0),
        STEP_DOWN => (0, -1),
        STEP_RIGHT => (1, 0),
        _ => (0, 1),
    }
}

/// `C_OUTLINE::step_dir` (coutln.h:139): the direction a stored chain code
/// reads back as.
fn dir_of(code: i8) -> Dir128 {
    Dir128::from_chain_code(code)
}

/// Walk one step forward from a point.
fn advance(p: &mut (i32, i32), code: i8) {
    let (dx, dy) = step_delta(code);
    p.0 += dx;
    p.1 += dy;
}

/// Walk one step back from a point.
fn retreat(p: &mut (i32, i32), code: i8) {
    let (dx, dy) = step_delta(code);
    p.0 -= dx;
    p.1 -= dy;
}

/// Grow a box to include a point (`TBOX::operator+=`).
fn grow_to(b: &mut GridBox, p: (i32, i32)) {
    b.left = b.left.min(p.0);
    b.right = b.right.max(p.0);
    b.bottom = b.bottom.min(p.1);
    b.top = b.top.max(p.1);
}

/// `INTERSECTING` (coutln.h:41): the winding number when a step passes through
/// the point, so no winding number can be given.
pub const INTERSECTING: i16 = i16::MAX;

/// `C_OUTLINE::kMaxOutlineLength`: a loop longer than this is not a glyph.
pub const K_MAX_OUTLINE_LENGTH: i32 = 1 << 15;

/// `C_OUTLINE::winding_number` (coutln.cpp:511): how many times the loop winds
/// around a point — counted from the crossings of the horizontal line through
/// it, and `INTERSECTING` when a step passes through the point itself.
pub fn winding_number(outline: &COutline, point: (i32, i32)) -> i16 {
    let step = |code: i8| step_delta(code);
    let mut vec = (outline.start.0 - point.0, outline.start.1 - point.1);
    let mut count = 0i16;
    for &code in &outline.steps {
        let (dx, dy) = step(code);
        if vec.1 <= 0 && vec.1 + dy > 0 {
            let cross = vec.0 * dy - vec.1 * dx;
            if cross > 0 {
                count += 1;
            } else if cross == 0 {
                return INTERSECTING; // Going through the point.
            }
        } else if vec.1 > 0 && vec.1 + dy <= 0 {
            let cross = vec.0 * dy - vec.1 * dx;
            if cross < 0 {
                count -= 1;
            } else if cross == 0 {
                return INTERSECTING; // Illegal.
            }
        }
        vec = (vec.0 + dx, vec.1 + dy);
    }
    count
}

/// `C_OUTLINE::operator<` (coutln.cpp:473): whether the loop lies inside the
/// other. The C++ needs a point of this loop with a definite winding number in
/// the other, and falls back to walking the other loop when every point of this
/// one intersects it.
pub fn is_inside(outline: &COutline, other: &COutline) -> bool {
    if !outline.bbox.overlaps(&other.bbox) {
        return false; // Cannot be contained.
    }
    if outline.steps.is_empty() {
        return other.bbox.contains_box(&outline.bbox);
    }
    let mut pos = outline.start;
    let mut count = 0i16;
    for &code in &outline.steps {
        count = winding_number(other, pos);
        if count != INTERSECTING {
            break;
        }
        let (dx, dy) = step_delta(code);
        pos = (pos.0 + dx, pos.1 + dy);
    }
    if count == INTERSECTING {
        let mut pos = other.start;
        for &code in &other.steps {
            count = winding_number(outline, pos);
            if count != INTERSECTING {
                break;
            }
            let (dx, dy) = step_delta(code);
            pos = (pos.0 + dx, pos.1 + dy);
        }
        return count == INTERSECTING || count == 0;
    }
    count != 0
}

/// `C_OUTLINE` (ccstruct/coutln.h:76): one closed loop of crack-edge steps, its
/// box, and the loops it encloses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct COutline {
    /// `start` — the loop's starting crack point.
    pub start: (i32, i32),
    /// The chain codes, in order (`steps` in the C++).
    pub steps: Vec<i8>,
    /// `box` — the loop's bounding box.
    pub bbox: GridBox,
    /// `children` — the loops inside this one (its holes).
    pub children: Vec<COutline>,
}

impl COutline {
    /// `C_OUTLINE::C_OUTLINE(CRACKEDGE *startpt, ...)` (coutln.cpp:55): take the
    /// loop's start point, box and chain codes.
    pub fn new(start: (i32, i32), bbox: GridBox, steps: Vec<i8>) -> Self {
        COutline {
            start,
            steps,
            bbox,
            children: Vec::new(),
        }
    }

    /// `FakeOutline` (coutln.cpp:240): an outline that is only a box — the C++
    /// creates one with no steps at all.
    pub fn fake(bbox: GridBox) -> Self {
        COutline {
            start: (bbox.left, bbox.top),
            steps: Vec::new(),
            bbox,
            children: Vec::new(),
        }
    }

    /// `pathlength()`: the number of steps in the loop.
    pub fn pathlength(&self) -> usize {
        self.steps.len()
    }

    /// `C_OUTLINE::C_OUTLINE(ICOORD startpt, DIR128 *new_steps, length)`
    /// `C_OUTLINE::C_OUTLINE(ICOORD startpt, DIR128 *new_steps, length)`
    /// (coutln.cpp:80): build a loop from its directions. As the steps are
    /// copied, a there-and-back pair is cancelled, so the loop comes out with
    /// only the steps that go somewhere; the box is grown over the points the
    /// walk passes and a u-turn straddling the start is cancelled at the end.
    pub fn from_steps(mut start: (i32, i32), new_steps: &[Dir128]) -> COutline {
        let mut steps: Vec<i8> = Vec::with_capacity(new_steps.len());
        let mut outline_box = GridBox {
            left: start.0,
            bottom: start.1,
            right: start.0,
            top: start.1,
        };
        let mut pos = start;
        let lastdir = if new_steps.is_empty() {
            Dir128::from_i16(0)
        } else {
            new_steps[new_steps.len() - 1]
        };
        let mut prevdir = lastdir;
        let mut stepindex: i32 = 0;
        for &dir in new_steps {
            grow_to(&mut outline_box, pos);
            if (stepindex as usize) < steps.len() {
                steps[stepindex as usize] = dir.chain_code();
            } else {
                steps.push(dir.chain_code());
            }
            let dirdiff = dir.wrapped_sub(prevdir);
            let (dx, dy) = step_delta(steps[stepindex as usize]);
            pos.0 += dx;
            pos.1 += dy;
            if (dirdiff == 64 || dirdiff == -64) && stepindex > 0 {
                // Cancel the there-and-back pair.
                stepindex -= 2;
                prevdir = if stepindex >= 0 {
                    dir_of(steps[stepindex as usize])
                } else {
                    lastdir
                };
            } else {
                prevdir = dir;
            }
            stepindex += 1;
        }
        // Cancel a u-turn that straddles the loop's start. The C++ does this
        // in a do-while: the body shifts the steps down over the pair, and the
        // condition repeats while the last pair still straddles the first.
        loop {
            let dirdiff = if stepindex > 0 {
                dir_of(steps[(stepindex - 1) as usize]).wrapped_sub(dir_of(steps[0]))
            } else {
                0
            };
            if dirdiff == 64 || dirdiff == -64 {
                let (dx, dy) = step_delta(steps[0]);
                start.0 += dx;
                start.1 += dy;
                stepindex -= 2;
                for i in 0..stepindex.max(0) as usize {
                    steps[i] = steps[i + 1];
                }
            }
            if !(stepindex > 1 && (dirdiff == 64 || dirdiff == -64)) {
                break;
            }
        }
        steps.truncate(stepindex.max(0) as usize);
        COutline {
            start,
            steps,
            bbox: outline_box,
            children: Vec::new(),
        }
    }

    /// `C_OUTLINE::area` (coutln.cpp:253): the loop's enclosed area, counted by
    /// the steps' x direction — a leftward step adds the current y, a rightward
    /// one subtracts it — plus whatever the children enclose.
    pub fn area(&self) -> i32 {
        let (mut x, mut y) = self.start;
        let mut total = 0;
        for &step in &self.steps {
            let (dx, dy) = step_delta(step);
            if dx < 0 {
                total += y;
            } else if dx > 0 {
                total -= y;
            }
            x += dx;
            y += dy;
        }
        let _ = x;
        for child in &self.children {
            total += child.area();
        }
        total
    }

    /// `C_OUTLINE::perimeter` (coutln.cpp:289): the loop's step count plus the
    /// children's — the crack hull's length, not a Euclidean one.
    pub fn perimeter(&self) -> i32 {
        let mut total = self.steps.len() as i32;
        for child in &self.children {
            total += child.perimeter();
        }
        total
    }

    /// `C_OUTLINE::count_transitions` (coutln.cpp:345): the number of x and y
    /// maxes and mins in the loop, counting only extrema farther apart than
    /// `threshold` — the shape statistic the noise rejection reads (a character
    /// outline has many, a box has four).
    ///
    /// The walk tracks, per axis, which extremum it is looking for next, with
    /// hysteresis: moving left it can only close a `min_x` that a leftward run
    /// already reached, and a new `min_x` opens only once the distance from the
    /// running `max_x` exceeds the threshold. The wrap-up correction handles
    /// the extremum the walk started in the middle of: `initial_x`/`initial_y`
    /// remember where that partial extremum began, and the final pair of checks
    /// either completes it (another transition) or retracts the one the walk
    /// counted for it (one fewer).
    pub fn count_transitions(&self, threshold: i32) -> i32 {
        let mut looking_for_max_x = true;
        let mut looking_for_min_x = true;
        let mut looking_for_max_y = true;
        let mut looking_for_min_y = true;
        let mut first_was_max_x = false;
        let mut first_was_max_y = false;
        let (mut x, mut y) = self.start;
        let mut max_x = x;
        let mut min_x = x;
        let mut max_y = y;
        let mut min_y = y;
        let mut initial_x = x;
        let mut initial_y = y;
        let mut total = 0;
        for &step in &self.steps {
            let (dx, dy) = step_delta(step);
            x += dx;
            y += dy;
            if dx < 0 {
                if looking_for_max_x && x < min_x {
                    min_x = x;
                }
                if looking_for_min_x && max_x - x > threshold {
                    if looking_for_max_x {
                        initial_x = max_x;
                        first_was_max_x = false;
                    }
                    total += 1;
                    looking_for_max_x = true;
                    looking_for_min_x = false;
                    min_x = x;
                }
            } else if dx > 0 {
                if looking_for_min_x && x > max_x {
                    max_x = x;
                }
                if looking_for_max_x && x - min_x > threshold {
                    if looking_for_min_x {
                        initial_x = min_x;
                        first_was_max_x = true;
                    }
                    total += 1;
                    looking_for_max_x = false;
                    looking_for_min_x = true;
                    max_x = x;
                }
            } else if dy < 0 {
                if looking_for_max_y && y < min_y {
                    min_y = y;
                }
                if looking_for_min_y && max_y - y > threshold {
                    if looking_for_max_y {
                        initial_y = max_y;
                        first_was_max_y = false;
                    }
                    total += 1;
                    looking_for_max_y = true;
                    looking_for_min_y = false;
                    min_y = y;
                }
            } else {
                if looking_for_min_y && y > max_y {
                    max_y = y;
                }
                if looking_for_max_y && y - min_y > threshold {
                    if looking_for_min_y {
                        initial_y = min_y;
                        first_was_max_y = true;
                    }
                    total += 1;
                    looking_for_max_y = false;
                    looking_for_min_y = true;
                    max_y = y;
                }
            }
        }
        if first_was_max_x && looking_for_min_x {
            if max_x - initial_x > threshold {
                total += 1;
            } else {
                total -= 1;
            }
        } else if !first_was_max_x && looking_for_max_x {
            if initial_x - min_x > threshold {
                total += 1;
            } else {
                total -= 1;
            }
        }
        if first_was_max_y && looking_for_min_y {
            if max_y - initial_y > threshold {
                total += 1;
            } else {
                total -= 1;
            }
        } else if !first_was_max_y && looking_for_max_y {
            if initial_y - min_y > threshold {
                total += 1;
            } else {
                total -= 1;
            }
        }
        total
    }

    /// `C_OUTLINE::RemoveSmallRecursive` (coutln.cpp:644): drop this loop and
    /// everything it encloses when it is smaller than `min_size` in either
    /// dimension; otherwise keep it and prune the children the same way.
    /// Returns whether this loop survived.
    pub fn remove_small_recursive(&mut self, min_size: i32) -> bool {
        if self.bbox.width() < min_size || self.bbox.height() < min_size {
            return false;
        }
        self.children
            .retain_mut(|child| child.remove_small_recursive(min_size));
        true
    }

    /// The loop's points, in order, ending back at the start.
    pub fn points(&self) -> Vec<(i32, i32)> {
        let mut pts = Vec::with_capacity(self.steps.len() + 1);
        let (mut x, mut y) = self.start;
        pts.push((x, y));
        for &step in &self.steps {
            let (dx, dy) = step_delta(step);
            x += dx;
            y += dy;
            pts.push((x, y));
        }
        pts
    }

    /// `C_OUTLINE::C_OUTLINE(C_OUTLINE *srcline, FCOORD rotation)`
    /// (coutln.cpp:141): the loop with every step turned by the rotation.
    ///
    /// The C++ walks the source loop, rotates each destination point, and fills
    /// the gap between consecutive rotated points with unit steps: a gap is
    /// quantised to a direction, a direction that is not yet cardinal is split
    /// into two, and u-turns are cancelled as they appear. The whole walk runs
    /// twice with different rounding — 32 then 0, and the reverse — and the
    /// second is kept only when the first came out too short to be a loop.
    ///
    /// Two C++ behaviours are kept as they are: the rotated loop carries no
    /// child loops (the constructor never copies them, so a blob with a hole
    /// loses it when rotated), and the box is grown over the destination points
    /// rather than over the rotated source box.
    pub fn rotated(&self, rotation: (f32, f32)) -> COutline {
        let (cos, sin) = (f64::from(rotation.0), f64::from(rotation.1));
        let rot = |p: (i32, i32)| -> (i32, i32) {
            let (x, y) = (f64::from(p.0), f64::from(p.1));
            (
                (x * cos - y * sin).round() as i32,
                (y * cos + x * sin).round() as i32,
            )
        };
        if self.steps.is_empty() {
            // The C++ rotates the box itself when there are no steps.
            let mut bbox = GridBox::empty();
            for corner in [
                (self.bbox.left, self.bbox.bottom),
                (self.bbox.left, self.bbox.top),
                (self.bbox.right, self.bbox.bottom),
                (self.bbox.right, self.bbox.top),
            ] {
                grow_to(&mut bbox, rot(corner));
            }
            return COutline {
                start: rot(self.start),
                steps: Vec::new(),
                bbox,
                children: Vec::new(),
            };
        }
        let mut steps: Vec<i8> = vec![0; self.steps.len() * 2 + 8];
        let mut start = (0, 0);
        let mut bbox = GridBox::empty();
        let mut destindex = 0usize;
        for iteration in 0..2 {
            let round1 = Dir128::from_i16(if iteration == 0 { 32 } else { 0 });
            let round2 = Dir128::from_i16(if iteration == 0 { 0 } else { 32 });
            let mut pos = self.start;
            let mut prevpos = rot(pos);
            start = prevpos;
            bbox = GridBox {
                left: start.0,
                bottom: start.1,
                right: start.0,
                top: start.1,
            };
            destindex = 0;
            for &code in &self.steps {
                let (dx, dy) = step_delta(code);
                pos = (pos.0 + dx, pos.1 + dy);
                let destpos = rot(pos);
                while destpos != prevpos {
                    let dir = Dir128::from_fcoord(
                        f64::from(destpos.0 - prevpos.0),
                        f64::from(destpos.1 - prevpos.1),
                    ) + Dir128::from_i16(64);
                    if dir.get_dir() & 31 != 0 {
                        steps[destindex] = (dir + round1).chain_code();
                        destindex += 1;
                        advance(&mut prevpos, steps[destindex - 1]);
                        let dirdiff = if destindex >= 2 {
                            dir_of(steps[destindex - 1]).wrapped_sub(dir_of(steps[destindex - 2]))
                        } else {
                            0
                        };
                        if destindex < 2 || (dirdiff != -64 && dirdiff != 64) {
                            steps[destindex] = (dir + round2).chain_code();
                            destindex += 1;
                            advance(&mut prevpos, steps[destindex - 1]);
                        } else {
                            // The two steps would be a u-turn: replace them.
                            retreat(&mut prevpos, steps[destindex - 1]);
                            destindex -= 1;
                            retreat(&mut prevpos, steps[destindex - 1]);
                            steps[destindex - 1] = (dir + round2).chain_code();
                            advance(&mut prevpos, steps[destindex - 1]);
                        }
                    } else {
                        steps[destindex] = dir.chain_code();
                        destindex += 1;
                        advance(&mut prevpos, steps[destindex - 1]);
                    }
                    // Forget any u-turn that has just appeared.
                    while destindex >= 2 {
                        let dirdiff =
                            dir_of(steps[destindex - 1]).wrapped_sub(dir_of(steps[destindex - 2]));
                        if dirdiff != -64 && dirdiff != 64 {
                            break;
                        }
                        retreat(&mut prevpos, steps[destindex - 1]);
                        retreat(&mut prevpos, steps[destindex - 2]);
                        destindex -= 2;
                    }
                    grow_to(&mut bbox, destpos);
                }
            }
            // Cancel a u-turn that straddles the loop's start.
            while destindex > 1 {
                let dirdiff = dir_of(steps[destindex - 1]).wrapped_sub(dir_of(steps[0]));
                if dirdiff != 64 && dirdiff != -64 {
                    break;
                }
                let (dx, dy) = step_delta(steps[0]);
                start = (start.0 + dx, start.1 + dy);
                destindex -= 2;
                for i in 0..destindex {
                    steps[i] = steps[i + 1];
                }
            }
            if destindex >= 4 {
                break;
            }
        }
        steps.truncate(destindex);
        COutline {
            start,
            steps,
            bbox,
            children: Vec::new(),
        }
    }
}

/// `C_BLOB` (ccstruct/blobs.h): a blob's outline loops, with the metrics cached
/// on the blob in the C++ and recomputed here.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CBlob {
    /// `outlines_` — the outer loop first, then its children.
    pub outlines: Vec<COutline>,
}

impl CBlob {
    pub fn new(outlines: Vec<COutline>) -> Self {
        CBlob { outlines }
    }

    /// `C_BLOB::area`: the sum of the outlines' areas.
    pub fn area(&self) -> i32 {
        self.outlines.iter().map(|o| o.area()).sum()
    }

    /// `C_BLOB::perimeter`: the sum of the outlines' perimeters.
    pub fn perimeter(&self) -> i32 {
        self.outlines.iter().map(|o| o.perimeter()).sum()
    }

    /// `C_BLOB::count_transitions` (ccstruct/stepblob.cpp:320): the total x and
    /// y maxes and mins over the blob's top-level outlines. Child outlines —
    /// the holes — are not counted.
    pub fn count_transitions(&self, threshold: i32) -> i32 {
        self.outlines
            .iter()
            .map(|o| o.count_transitions(threshold))
            .sum()
    }

    /// `C_BLOB::bounding_box`: union of the loops' boxes.
    pub fn bounding_box(&self) -> GridBox {
        let mut union = GridBox::empty();
        for o in &self.outlines {
            union = union.union(&o.bbox);
        }
        union
    }

    /// `C_BLOB::EstimateBaselinePosition` (ccstruct/stepblob.cpp:416): a baseline
    /// position read off the blob's shape rather than its box bottom.
    ///
    /// The C++ takes the minimum y at every x, then looks for the lowest
    /// horizontal run at `y > bottom + 1` that is longer than the extent of the
    /// bottom (or `bottom + 1`) and is not a local minimum — the flat underside
    /// of a letter, with a short descender or a rounded corner hanging below it.
    /// When it finds none, or the blob has no outline or a perimeter too long for
    /// its width (CJK text), the box bottom is the answer.
    pub fn estimate_baseline_position(&self) -> i32 {
        /// `kMaxPerimeterWidthRatio` (ccstruct/stepblob.cpp:36), for non-CJK blobs.
        const K_MAX_PERIMETER_WIDTH_RATIO: f64 = 8.0;

        let box_ = self.bounding_box();
        let (left, width, bottom) = (box_.left, box_.width(), box_.bottom);
        if self.outlines.is_empty()
            || f64::from(self.perimeter()) > f64::from(width) * K_MAX_PERIMETER_WIDTH_RATIO
        {
            return bottom;
        }
        // The minimum y at every x, seeded with the box top.
        let mut y_mins = vec![box_.top; width as usize + 1];
        for outline in &self.outlines {
            let (mut x, mut y) = outline.start;
            for s in 0..outline.pathlength() {
                let i = (x - left) as usize;
                if y < y_mins[i] {
                    y_mins[i] = y;
                }
                let (dx, dy) = step_delta(outline.steps[s]);
                x += dx;
                y += dy;
            }
        }
        // The total extent of the bottom or bottom + 1.
        let bottom_extent = y_mins
            .iter()
            .filter(|&&v| v == bottom || v == bottom + 1)
            .count() as i32;
        // The lowest run longer than the bottom extent that is not the bottom.
        let mut best_min = box_.top;
        let mut prev_run = 0usize;
        let mut prev_y = box_.top;
        let mut prev_prev_y = box_.top;
        let mut x = 0usize;
        while x < width as usize {
            let y_at_x = y_mins[x];
            let mut run = 1usize;
            while x + run <= width as usize && y_mins[x + run] == y_at_x {
                run += 1;
            }
            if y_at_x > bottom + 1 {
                let mut total_run = run;
                while x + total_run <= width as usize
                    && (y_mins[x + total_run] == y_at_x || y_mins[x + total_run] == y_at_x + 1)
                {
                    total_run += 1;
                }
                // At least one end has to be higher, so it is not a local minimum.
                if prev_prev_y > y_at_x + 1
                    || x + total_run > width as usize
                    || y_mins[x + total_run] > y_at_x + 1
                {
                    // A run at y + 1 to the left joins this one.
                    if prev_run > 0 && prev_y == y_at_x + 1 {
                        total_run += prev_run;
                    }
                    if total_run as i32 > bottom_extent && y_at_x < best_min {
                        best_min = y_at_x;
                    }
                }
            }
            prev_run = run;
            prev_prev_y = prev_y;
            prev_y = y_at_x;
            x += prev_run;
        }
        if best_min == box_.top {
            bottom
        } else {
            best_min
        }
    }

    /// `C_BLOB::rotate` / `C_BLOB::crotate_cblob`: every loop turned by the
    /// angle.
    pub fn rotated(&self, angle: (f32, f32)) -> Self {
        CBlob {
            outlines: self.outlines.iter().map(|o| o.rotated(angle)).collect(),
        }
    }
}

/// The anticlockwise90 turn of a blob, as `TO_BLOCK::rotate` does it for a
/// vertical block: every point maps `(x, y) -> (-y, x)`.
///
/// Exact, unlike [`CBlob::rotated`] — a quarter turn takes crack edges onto
/// crack edges, so each step becomes the next one round the compass
/// (`left -> down -> right -> up`) and no quantisation is needed.
pub fn turn_anticlockwise90(blob: &CBlob) -> CBlob {
    let turned = blob.outlines.iter().map(|o| {
        let (l, b, r, t) = (o.bbox.left, o.bbox.bottom, o.bbox.right, o.bbox.top);
        let bbox = GridBox {
            left: -t,
            bottom: l,
            right: -b,
            top: r,
        };
        let steps: Vec<i8> = o.steps.iter().map(|&s| (s + 1) % 4).collect();
        COutline::new((-o.start.1, o.start.0), bbox, steps)
    });
    CBlob::new(turned.collect())
}

/// `find_cblob_vlimits` (ccstruct/blobbox.cpp:541): the y limits the blob's
/// outlines reach between two x limits. The C++ walks the blob's own outline
/// list (its child loops are not in it) and takes the y of every point whose x
/// falls in the range.
pub fn find_cblob_vlimits(blob: &CBlob, leftx: f32, rightx: f32) -> (f32, f32) {
    let mut ymin = f32::MAX; // The C++ seeds with INT32_MAX as a float.
    let mut ymax = -f32::MAX;
    for outline in &blob.outlines {
        let (mut x, mut y) = outline.start;
        for &step in &outline.steps {
            if x as f32 >= leftx && x as f32 <= rightx {
                ymin = ymin.min(y as f32);
                ymax = ymax.max(y as f32);
            }
            let (dx, dy) = step_delta(step);
            x += dx;
            y += dy;
        }
    }
    (ymin, ymax)
}

/// `find_cblob_hlimits` (ccstruct/blobbox.cpp:577): the x limits the blob's
/// outlines reach between two y limits. The C++ walks the blob's own outline
/// list and takes the x of every point whose y falls in the range — the
/// mirror of `find_cblob_vlimits`.
pub fn find_cblob_hlimits(blob: &CBlob, bottomy: f32, topy: f32) -> (f32, f32) {
    let mut xmin = f32::MAX; // The C++ seeds with INT32_MAX as a float.
    let mut xmax = -f32::MAX;
    for outline in &blob.outlines {
        let (mut x, mut y) = outline.start;
        for &step in &outline.steps {
            if y as f32 >= bottomy && y as f32 <= topy {
                xmin = xmin.min(x as f32);
                xmax = xmax.max(x as f32);
            }
            let (dx, dy) = step_delta(step);
            x += dx;
            y += dy;
        }
    }
    (xmin, xmax)
}

/// `vertical_coutline_projection` (ccstruct/blobbox.cpp:888): add an outline's
/// vertical projection to the stats — every rightward edge step counts the
/// crack's height at its x, every leftward one at the x to its left, with the
/// count negated so deeper ink sums further below zero, as the C++ stores it.
/// The outline's children project too.
pub fn vertical_coutline_projection(outline: &COutline, stats: &mut Stats) {
    let (mut x, mut y) = outline.start;
    for &step in &outline.steps {
        let (dx, _dy) = step_delta(step);
        if dx > 0 {
            stats.add(x, -y);
        } else if dx < 0 {
            stats.add(x - 1, y);
        }
        x += dx;
        y += _dy;
    }
    for child in &outline.children {
        vertical_coutline_projection(child, stats);
    }
}

/// `vertical_cblob_projection` (ccstruct/blobbox.cpp:846): every top-level loop
/// of the blob projects.
pub fn vertical_cblob_projection(blob: &CBlob, stats: &mut Stats) {
    for outline in &blob.outlines {
        vertical_coutline_projection(outline, stats);
    }
}

/// `crotate_cblob` (ccstruct/blobbox.cpp:612): the blob with every outline
/// rotated. The C++ builds a fresh `C_BLOB` from rotated copies of the loops.
pub fn crotate_cblob(blob: &CBlob, rotation: (f32, f32)) -> CBlob {
    blob.rotated(rotation)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The four leftward and four rightward steps of a 3-wide, 3-tall square
    /// walked from its top-left corner: across the top leftwards, down the left
    /// side, across the bottom rightwards, and up the right side.
    fn square(start: (i32, i32), size: i32) -> COutline {
        let size = size.max(0) as usize;
        let mut steps: Vec<i8> = Vec::with_capacity(4 * size);
        steps.resize(size, STEP_LEFT);
        steps.resize(2 * size, STEP_DOWN);
        steps.resize(3 * size, STEP_RIGHT);
        steps.resize(4 * size, STEP_UP);
        let bbox = GridBox {
            left: start.0 - size as i32,
            bottom: start.1 - size as i32,
            right: start.0,
            top: start.1,
        };
        COutline::new(start, bbox, steps)
    }

    #[test]
    fn step_codes_are_quarter_turns() {
        assert_eq!(step_delta(STEP_LEFT), (-1, 0));
        assert_eq!(step_delta(STEP_DOWN), (0, -1));
        assert_eq!(step_delta(STEP_RIGHT), (1, 0));
        assert_eq!(step_delta(STEP_UP), (0, 1));
    }

    #[test]
    fn a_square_outline_has_its_area_and_perimeter() {
        let o = square((10, 10), 3);
        // The square is walked so that the y values summed over the leftward
        // steps minus those over the rightward ones give its area.
        assert_eq!(o.area().abs(), 9, "a 3x3 square encloses nine units");
        assert_eq!(o.perimeter(), 12, "four sides of three steps");
        assert_eq!(o.pathlength(), 12);
    }

    /// A 10x10 square has one max and one min per axis: four transitions when
    /// the threshold is below its size. The C++'s wrap-up correction makes a
    /// threshold above the size go *negative*: the walk's opening extremum
    /// never closes, so the transition the hysteresis assumed for it is
    /// retracted — once per axis (coutln.cpp:436-461).
    #[test]
    fn a_square_counts_four_transitions_and_retracts_past_threshold() {
        let o = square((10, 10), 10);
        assert_eq!(o.count_transitions(2), 4, "max_x, min_x, max_y, min_y");
        assert_eq!(o.count_transitions(15), -2, "one retraction per axis");
    }

    /// The blob sums its top-level outlines and never counts the children —
    /// a hole's loop is not the blob's own edge (stepblob.cpp:326-329).
    #[test]
    fn a_blob_sums_top_level_outlines_only() {
        let two = CBlob::new(vec![square((10, 10), 10), square((40, 10), 10)]);
        assert_eq!(two.count_transitions(2), 8, "two squares, four each");
        let mut holed = square((10, 10), 10);
        holed.children.push(square((5, 5), 2));
        let holed = CBlob::new(vec![holed]);
        assert_eq!(
            holed.count_transitions(2),
            4,
            "the child hole's loop changes nothing"
        );
    }

    /// A blob with no outline can only answer its box bottom, and a solid block
    /// has no run above its bottom, so it does too.
    #[test]
    fn a_blob_with_no_candidate_answers_its_box_bottom() {
        let empty = CBlob::new(vec![]);
        assert_eq!(
            empty.estimate_baseline_position(),
            empty.bounding_box().bottom,
            "no outline at all, so only the (empty) box is left"
        );

        let solid = CBlob::new(vec![square((5, 8), 5)]);
        assert_eq!(
            solid.estimate_baseline_position(),
            solid.bounding_box().bottom,
            "a solid block has no run above its bottom"
        );
    }

    /// The run the C++ looks for is the flat underside of a letter with a narrow
    /// descender below it: a wide bar two pixels above the box bottom, with a
    /// short stem reaching the bottom. The bar's run is longer than the bottom's
    /// extent and steps up at its ends, so it — not the box bottom — is the
    /// estimate.
    #[test]
    fn a_long_flat_underside_outranks_the_box_bottom() {
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;
        // The bar: columns 2..12, two pixels for its height.
        let mut pix = PixBinary::new(16, 16);
        for y in 6..8 {
            for x in 2..12 {
                pix.set(x, y);
            }
        }
        // The stem: two columns wide, descending two pixels below the bar.
        for y in 8..10 {
            for x in 6..8 {
                pix.set(x, y);
            }
        }
        let blob = CBlob::new(block_edges(&pix));
        let bottom = blob.bounding_box().bottom;
        assert_eq!(
            blob.estimate_baseline_position(),
            bottom + 2,
            "the bar's underside, two above the stem's bottom"
        );
    }

    #[test]
    fn a_fake_outline_is_just_a_box() {
        let bbox = GridBox {
            left: 3,
            bottom: 4,
            right: 9,
            top: 12,
        };
        let o = COutline::fake(bbox);
        assert_eq!(o.pathlength(), 0);
        assert_eq!(o.area(), 0);
        assert_eq!(o.bbox, bbox);
    }

    #[test]
    fn a_blob_sums_its_loops() {
        let outer = square((10, 10), 4);
        let mut inner = square((8, 8), 2);
        inner.children.clear();
        let blob = CBlob::new(vec![outer.clone(), inner.clone()]);
        assert_eq!(blob.area(), outer.area() + inner.area());
        assert_eq!(blob.perimeter(), outer.perimeter() + inner.perimeter());
        assert_eq!(blob.bounding_box(), outer.bbox);
    }

    #[test]
    fn points_walk_back_to_the_start() {
        let o = square((10, 10), 3);
        let pts = o.points();
        assert_eq!(pts.len(), o.pathlength() + 1);
        assert_eq!(pts.first(), pts.last(), "a loop closes on itself");
    }

    /// A small skew — the kind the tab finding measures — keeps the loop closed
    /// and its area, which is what the underline test reads.
    #[test]
    fn a_small_skew_keeps_the_loop_closed_and_its_area() {
        let o = square((20, 20), 4);
        let angle: f64 = 2.0 * std::f64::consts::PI / 180.0;
        let r = o.rotated((angle.cos() as f32, angle.sin() as f32));
        assert!(r.pathlength() >= o.pathlength(), "the steps subdivide");
        let pts = r.points();
        assert_eq!(pts.first(), pts.last(), "still closed");
        assert!(
            (r.area().abs() - o.area().abs()).abs() <= 2,
            "the area survives the skew: {} vs {}",
            r.area(),
            o.area()
        );
    }

    /// The C++'s rotation constructor copies neither the child loops nor their
    /// steps, so a loop that encloses another comes back without it.
    #[test]
    fn a_rotated_loop_drops_its_children() {
        let mut outer = square((20, 20), 5);
        outer.children.push(square((18, 18), 2));
        let r = outer.rotated((0.0, 1.0));
        assert!(r.children.is_empty(), "the C++ does not copy children");
    }

    /// A there-and-back pair in a run of directions goes nowhere, and building
    /// the loop cancels it, so the loop is the one without the pair.
    #[test]
    fn from_steps_cancels_a_there_and_back_pair() {
        use crate::textord::scanedg::rect_steps;
        let start = (10, 10);
        let clean = rect_steps(4, 3);
        let dirs = |codes: &[i8]| -> Vec<Dir128> {
            codes.iter().map(|&c| Dir128::from_chain_code(c)).collect()
        };
        let mut padded = clean.clone();
        padded.insert(2, STEP_DOWN);
        padded.insert(3, STEP_UP);
        let a = COutline::from_steps(start, &dirs(&clean));
        let b = COutline::from_steps(start, &dirs(&padded));
        assert_eq!(a.steps.len(), clean.len(), "the plain run keeps its steps");
        assert_eq!(b.steps.len(), a.steps.len(), "the pointless pair cancels");
        assert_eq!(b.area(), a.area(), "and the loop is the same");
        let pts = b.points();
        assert_eq!(pts.first(), pts.last(), "the loop closes on itself");
    }

    /// The winding number tells a point inside the loop from one outside.
    #[test]
    fn winding_numbers_tell_inside_from_outside() {
        let sq = square((10, 10), 4);
        assert_ne!(winding_number(&sq, (8, 8)), 0, "a point inside winds");
        assert_eq!(winding_number(&sq, (20, 20)), 0, "a point outside does not");
        assert_eq!(winding_number(&sq, (-5, 8)), 0, "nor one far away");
    }

    /// One loop knows whether it lies inside another.
    #[test]
    fn a_loop_knows_when_it_lies_inside_another() {
        let outer = square((20, 20), 10);
        let inner = square((14, 14), 2);
        assert!(is_inside(&inner, &outer), "the small one is inside");
        assert!(!is_inside(&outer, &inner), "and not the other way round");
        let far = square((100, 100), 2);
        assert!(!is_inside(&far, &outer), "a loop elsewhere is not inside");
    }

    /// The vertical limits visit every top-level loop of the blob.
    #[test]
    fn vlimits_walk_every_top_level_loop() {
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;
        // Two bars at different heights and different x.
        let mut pix = PixBinary::new(30, 20);
        for y in 2..6 {
            for x in 2..12 {
                pix.set(x, y);
            }
        }
        for y in 10..14 {
            for x in 16..26 {
                pix.set(x, y);
            }
        }
        let blob = CBlob::new(block_edges(&pix));
        let bbox = blob.bounding_box();
        let (ymin, ymax) = find_cblob_vlimits(&blob, 0.0, 40.0);
        assert_eq!(ymin, bbox.bottom as f32, "the lower bar's bottom");
        assert_eq!(ymax, bbox.top as f32, "the upper bar's top");
        // A range over the second bar alone reports only that bar: the second
        // bar's own extent, which sits below the first in y-up space.
        let (ymin_one, ymax_one) = find_cblob_vlimits(&blob, 16.0, 26.0);
        assert_eq!(ymin_one, 6.0, "the second bar's bottom");
        assert_eq!(ymax_one, 10.0, "and its top");
        assert!(ymax_one < ymax, "it sits below the first bar");
    }

    /// The horizontal limits are the mirror: a y band over one bar reports only
    /// that bar's x extent.
    #[test]
    fn hlimits_walk_every_top_level_loop() {
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;
        // Two bars at different heights and different x.
        let mut pix = PixBinary::new(30, 20);
        for y in 2..6 {
            for x in 2..12 {
                pix.set(x, y);
            }
        }
        for y in 10..14 {
            for x in 16..26 {
                pix.set(x, y);
            }
        }
        let blob = CBlob::new(block_edges(&pix));
        let (xmin, xmax) = find_cblob_hlimits(&blob, f32::MIN, f32::MAX);
        assert_eq!(xmin, 2.0, "the left bar's left edge");
        assert_eq!(xmax, 26.0, "the right bar's right edge");
        // The lower bar's band alone (y-up 14..18) reports only its own span.
        let (xmin_one, xmax_one) = find_cblob_hlimits(&blob, 14.0, 18.0);
        assert_eq!(xmin_one, 2.0);
        assert_eq!(xmax_one, 12.0);
        // A band over neither bar reports nothing.
        let (none_min, none_max) = find_cblob_hlimits(&blob, 0.0, 5.0);
        assert!(none_min > none_max, "no point fell in the band");
    }

    /// A blob whose outline encloses a hole reports the ink and both loops.
    #[test]
    fn a_blob_with_a_hole_sums_its_loops() {
        use crate::pix::binary::PixBinary;
        use crate::textord::scanedg::block_edges;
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
        let blob = CBlob::new(block_edges(&pix));
        assert_eq!(blob.area(), 49 - 9, "the ring's ink");
        assert_eq!(blob.perimeter(), 28 + 12, "both loops' steps");
        assert_eq!(blob.bounding_box().width(), 7, "the outer box");
        assert_eq!(blob.bounding_box().height(), 7);
    }

    #[test]
    fn rotation_keeps_the_loop_closed_and_the_area() {
        let o = square((10, 10), 3);
        // A quarter turn maps every step onto another step.
        let r = o.rotated((0.0, 1.0));
        assert_eq!(r.pathlength(), o.pathlength());
        assert_eq!(r.area().abs(), o.area().abs());
        let pts = r.points();
        assert_eq!(pts.first(), pts.last(), "still a closed loop");
    }
}
