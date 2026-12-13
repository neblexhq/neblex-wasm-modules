//! The `TBLOB` polygon model the OSD classifier consumes
//! (`ccstruct/blobs.h`, `ccstruct/blobs.cpp`).
//!
//! OSD calls `TBLOB::PolygonalCopy(tess->poly_allow_detailed_fx, blob)` and
//! the default `poly_allow_detailed_fx=false` means the whole feature chain
//! works from the polygonal approximation, never from the C_OUTLINE's
//! sub-pixel edge data. The port therefore builds TESSLINEs from
//! `CBlob`/`C_OUTLINE` chain codes exactly as `ApproximateOutline` does:
//! `edgesteps_to_edgepts` → `fix2` → `poly2` → `cutline`.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use std::ops::Sub;

use crate::ccstruct::coutln::{CBlob, COutline, step_delta};
use crate::ccstruct::dir::Dir128;
use crate::ccstruct::linlsq::Llsq;
use crate::ccutil::trand::int_cast_rounded;
use crate::textord::blobgrid::GridBox;

pub use super::normalis::Denorm;

/// `TPOINT` (ccstruct/blobs.h:55).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TPoint {
    pub x: i32,
    pub y: i32,
}

impl TPoint {
    pub fn new(x: i32, y: i32) -> Self {
        TPoint { x, y }
    }
    /// `TPOINT::cross` (blobs.h:90).
    pub fn cross(&self, other: &TPoint) -> i32 {
        self.x * other.y - self.y * other.x
    }
    /// `TPOINT::length2` (blobs.h:97).
    pub fn length2(&self) -> i32 {
        self.x * self.x + self.y * self.y
    }
}

/// `FCOORD` (ccstruct/points.h:184): a 2-D float vector.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FCoord {
    pub x: f32,
    pub y: f32,
}

impl FCoord {
    pub fn new(x: f32, y: f32) -> Self {
        FCoord { x, y }
    }
    pub fn sqlength(&self) -> f32 {
        self.x * self.x + self.y * self.y
    }
    pub fn length(&self) -> f32 {
        self.sqlength().sqrt()
    }
    /// `FCOORD::rotate` (points.h:704).
    pub fn rotate(&mut self, vec: FCoord) {
        let tmp = self.x * vec.x - self.y * vec.y;
        self.y = self.y * vec.x + self.x * vec.y;
        self.x = tmp;
    }
    /// `operator*(FCOORD, float)` (points.h).
    pub fn scale(self, v: f32) -> FCoord {
        FCoord::new(self.x * v, self.y * v)
    }
}

impl std::ops::Sub for FCoord {
    type Output = FCoord;
    fn sub(self, other: FCoord) -> FCoord {
        FCoord::new(self.x - other.x, self.y - other.y)
    }
}

impl std::ops::Add for FCoord {
    type Output = FCoord;
    fn add(self, other: FCoord) -> FCoord {
        FCoord::new(self.x + other.x, self.y + other.y)
    }
}

/// `EDGEPT` (ccstruct/blobs.h:95), minus the `src_outline` pointer (the OSD
/// default path never enables detailed feature extraction).
#[derive(Clone, Copy, Debug, Default)]
pub struct EdgePt {
    pub pos: TPoint,
    pub vec: TPoint,
    pub is_hidden: bool,
    pub runlength: i32,
    pub dir: i8,
    pub fixed: bool,
    pub start_step: i32,
    pub step_count: i32,
    /// `EDGEPT::next` as an index into the `Vec<EdgePt>`.
    pub next_index: usize,
    /// `EDGEPT::prev` as an index into the `Vec<EdgePt>`.
    pub prev_index: usize,
}

impl EdgePt {
    pub fn is_hidden(&self) -> bool {
        self.is_hidden
    }
}

/// `TESSLINE` (ccstruct/blobs.h:211): one closed polygon loop.
#[derive(Clone, Debug, Default)]
pub struct TessLine {
    pub loop_: Vec<EdgePt>,
    /// Index the circular traversal starts at (always 0 here after building).
    pub start_index: usize,
    pub topleft: TPoint,
    pub botright: TPoint,
    pub start: TPoint,
    pub is_hole: bool,
}

impl TessLine {
    /// `TESSLINE::BuildFromOutlineList` (blobs.cpp:642) for the no-src case:
    /// attach the loop and run `SetupFromPos`.
    pub fn build_from_loop(loop_: Vec<EdgePt>, is_hole: bool) -> Self {
        let mut line = TessLine {
            loop_,
            is_hole,
            ..Default::default()
        };
        line.setup_from_pos();
        line
    }

    /// `TESSLINE::SetupFromPos` (blobs.cpp:751): vectors, start point, box.
    pub fn setup_from_pos(&mut self) {
        let n = self.loop_.len();
        if n == 0 {
            return;
        }
        for i in 0..n {
            let next = self.loop_[(i + 1) % n].pos;
            self.loop_[i].vec =
                TPoint::new(next.x - self.loop_[i].pos.x, next.y - self.loop_[i].pos.y);
        }
        self.start = self.loop_[0].pos;
        self.compute_bounding_box();
    }

    /// `TESSLINE::ComputeBoundingBox` (blobs.cpp:763).
    pub fn compute_bounding_box(&mut self) {
        let n = self.loop_.len();
        if n == 0 {
            return;
        }
        let (mut minx, mut miny) = (i32::MAX, i32::MAX);
        let (mut maxx, mut maxy) = (-i32::MAX, -i32::MAX);
        for i in 0..n {
            let prev = self.loop_[(i + n - 1) % n];
            let cur = self.loop_[i];
            if !cur.is_hidden() || !prev.is_hidden() {
                minx = minx.min(cur.pos.x);
                miny = miny.min(cur.pos.y);
                maxx = maxx.max(cur.pos.x);
                maxy = maxy.max(cur.pos.y);
            }
        }
        self.start = self.loop_[0].pos;
        self.topleft = TPoint::new(minx, maxy);
        self.botright = TPoint::new(maxx, miny);
    }

    /// `TESSLINE::bounding_box` (blobs.cpp:814).
    pub fn bounding_box(&self) -> GridBox {
        GridBox {
            left: self.topleft.x,
            bottom: self.botright.y,
            right: self.botright.x,
            top: self.topleft.y,
        }
    }

    /// `TESSLINE::FindBestStartPt` (blobs.cpp:841). With no detailed outlines
    /// every point has the same `src_outline`, so the first non-hidden point
    /// with the lowest start_step wins (all start_steps are 0 here).
    pub fn find_best_start_pt(&self) -> usize {
        let n = self.loop_.len();
        if n == 0 {
            return usize::MAX;
        }
        let mut best = 0usize;
        let mut best_step = self.loop_[0].start_step;
        for i in 0..n {
            if self.loop_[i].is_hidden() {
                continue;
            }
            let prev = self.loop_[(i + n - 1) % n];
            if prev.is_hidden() {
                return i;
            }
            if self.loop_[i].start_step < best_step {
                best_step = self.loop_[i].start_step;
                best = i;
            }
        }
        best
    }

    /// `TESSLINE::Move` (blobs.cpp:729).
    pub fn move_by(&mut self, dx: i32, dy: i32) {
        for p in &mut self.loop_ {
            p.pos.x += dx;
            p.pos.y += dy;
        }
        self.setup_from_pos();
    }

    /// `TESSLINE::Scale` (blobs.cpp:740): `int(floor(x*factor + 0.5))`.
    pub fn scale(&mut self, factor: f32) {
        for p in &mut self.loop_ {
            p.pos.x = (p.pos.x as f32 * factor + 0.5).floor() as i32;
            p.pos.y = (p.pos.y as f32 * factor + 0.5).floor() as i32;
        }
        self.setup_from_pos();
    }

    /// `TESSLINE::Rotate` (blobs.cpp:717).
    pub fn rotate(&mut self, rot: FCoord) {
        for p in &mut self.loop_ {
            let tmp = (p.pos.x as f32 * rot.x - p.pos.y as f32 * rot.y + 0.5).floor() as i32;
            p.pos.y = (p.pos.y as f32 * rot.x + p.pos.x as f32 * rot.y + 0.5).floor() as i32;
            p.pos.x = tmp;
        }
        self.setup_from_pos();
    }
}

/// `TBLOB` (ccstruct/blobs.h:291).
#[derive(Clone, Debug, Default)]
pub struct TBlob {
    pub outlines: Vec<TessLine>,
    pub denorm_: Denorm,
}

impl TBlob {
    /// `TBLOB::PolygonalCopy` (blobs.cpp:886) with `allow_detailed_fx=false`.
    pub fn polygonal_copy(src: &CBlob) -> Self {
        let mut outlines = Vec::new();
        for outline in &src.outlines {
            approximate_outline_list(outline, false, &mut outlines);
        }
        TBlob {
            outlines,
            denorm_: Denorm::default(),
        }
    }

    /// `TBLOB::Normalize` (blobs.cpp:951) with block/predecessor null, the
    /// pure affine path OSD uses (osdetect.cpp:343).
    #[allow(clippy::too_many_arguments)] // mirrors the C++ signature
    pub fn normalize(
        &mut self,
        rotation: Option<FCoord>,
        x_origin: f32,
        y_origin: f32,
        x_scale: f32,
        y_scale: f32,
        final_xshift: f32,
        final_yshift: f32,
    ) {
        self.denorm_ = Denorm::setup(
            rotation,
            None,
            x_origin,
            y_origin,
            x_scale,
            y_scale,
            final_xshift,
            final_yshift,
        );
        let denorm = self.denorm_.clone();
        denorm.local_norm_blob(self);
    }

    /// `TBLOB::Move` (blobs.cpp:982).
    pub fn move_by(&mut self, dx: i32, dy: i32) {
        for o in &mut self.outlines {
            o.move_by(dx, dy);
        }
    }

    /// `TBLOB::Scale` (blobs.cpp:989).
    pub fn scale(&mut self, factor: f32) {
        for o in &mut self.outlines {
            o.scale(factor);
        }
    }

    /// `TBLOB::Rotate` (blobs.cpp:975).
    pub fn rotate(&mut self, rotation: FCoord) {
        for o in &mut self.outlines {
            o.rotate(rotation);
        }
    }

    /// `TBLOB::bounding_box` (blobs.cpp:1017): union of the top-level outlines.
    pub fn bounding_box(&self) -> GridBox {
        if self.outlines.is_empty() {
            return GridBox {
                left: 0,
                bottom: 0,
                right: 0,
                top: 0,
            };
        }
        let mut box_ = self.outlines[0].bounding_box();
        for o in &self.outlines[1..] {
            let b = o.bounding_box();
            box_ = GridBox {
                left: box_.left.min(b.left),
                bottom: box_.bottom.min(b.bottom),
                right: box_.right.max(b.right),
                top: box_.top.max(b.top),
            };
        }
        box_
    }

    /// `TBLOB::ComputeMoments` (blobs.cpp:1071).
    pub fn compute_moments(&self) -> (FCoord, FCoord, i32) {
        let box_ = self.bounding_box();
        let mut accumulator = Llsq::default();
        self.collect_edges_polygon(box_, &mut accumulator);
        let (mx, my) = accumulator.mean_point();
        let center = FCoord::new(mx + box_.left as f32, my + box_.bottom as f32);
        let mut x2nd = accumulator.x_variance().sqrt();
        let mut y2nd = accumulator.y_variance().sqrt();
        if x2nd < 1.0 {
            x2nd = 1.0;
        }
        if y2nd < 1.0 {
            y2nd = 1.0;
        }
        let second = FCoord::new(x2nd as f32, y2nd as f32);
        (center, second, accumulator.count())
    }

    /// The polygon branch of `TBLOB::CollectEdges`/`CollectEdgesOfRun`
    /// (blobs.cpp:1211-1330): accumulate one `SegmentLLSQ` per polygon edge.
    fn collect_edges_polygon(&self, box_: GridBox, accumulator: &mut Llsq) {
        for ol in &self.outlines {
            let n = ol.loop_.len();
            if n == 0 {
                continue;
            }
            let loop_pt = ol.find_best_start_pt();
            if loop_pt == usize::MAX {
                continue;
            }
            // With no detailed outlines the whole loop is one run.
            let endpt = loop_pt;
            let mut pt = loop_pt;
            loop {
                let next = (pt + 1) % n;
                let next_pos = FCoord::new(
                    (ol.loop_[next].pos.x - box_.left) as f32,
                    (ol.loop_[next].pos.y - box_.bottom) as f32,
                );
                let pos = FCoord::new(
                    (ol.loop_[pt].pos.x - box_.left) as f32,
                    (ol.loop_[pt].pos.y - box_.bottom) as f32,
                );
                segment_llsq(next_pos, pos, accumulator);
                pt = next;
                if pt == endpt {
                    break;
                }
            }
        }
    }
}

/// `SegmentLLSQ` (blobs.cpp:1117).
fn segment_llsq(pt1: FCoord, pt2: FCoord, accumulator: &mut Llsq) {
    let step = pt2.sub(pt1);
    let xstart = int_cast_rounded(f64::from(pt1.x.min(pt2.x)));
    let xend = int_cast_rounded(f64::from(pt1.x.max(pt2.x)));
    let ystart = int_cast_rounded(f64::from(pt1.y.min(pt2.y)));
    let yend = int_cast_rounded(f64::from(pt1.y.max(pt2.y)));
    if xstart == xend && ystart == yend {
        return;
    }
    let weight = f64::from(step.length() / (xend - xstart + yend - ystart) as f32);
    for x in xstart..xend {
        let y = f64::from(pt1.y)
            + f64::from(step.y) * (f64::from(x) + 0.5 - f64::from(pt1.x)) / f64::from(step.x);
        accumulator.add_weighted(f64::from(x) + 0.5, y, weight);
    }
    for y in ystart..yend {
        let x = f64::from(pt1.x)
            + f64::from(step.x) * (f64::from(y) + 0.5 - f64::from(pt1.y)) / f64::from(step.y);
        accumulator.add_weighted(x, f64::from(y) + 0.5, weight);
    }
}

/// `ApproximateOutlineList` (blobs.cpp:864): top-level loops then recursively
/// their children, skipping zero-length loops.
fn approximate_outline_list(outline: &COutline, children: bool, out: &mut Vec<TessLine>) {
    if outline.pathlength() > 0 {
        let mut line = approximate_outline(outline);
        line.is_hole = children;
        out.push(line);
    }
    for child in &outline.children {
        approximate_outline_list(child, true, out);
    }
}

/// `ApproximateOutline` (blobs.cpp:551).
fn approximate_outline(c_outline: &COutline) -> TessLine {
    let mut edgepts = edgesteps_to_edgepts(c_outline);
    let loop_box = c_outline.bbox;
    let mut area = loop_box.height();
    // `poly_wide_objects_better` defaults to true.
    area *= area;
    fix2(&mut edgepts, area);
    let start = poly2(&mut edgepts, area);
    // Walk the (possibly rewired) next chain from start.
    let mut loop_ = Vec::new();
    let mut pt = start;
    loop {
        // `ApproximateOutline` only copies src_outline/start_step/step_count
        // when allow_detailed_fx is true (blobs.cpp:580-586). OSD passes
        // false, so the rebuilt EDGEPTs keep the default zero step fields.
        let mut p = edgepts[pt];
        p.start_step = 0;
        p.step_count = 0;
        p.is_hidden = false;
        loop_.push(p);
        pt = edgepts[pt].next_index;
        if pt == start {
            break;
        }
    }
    TessLine::build_from_loop(loop_, false)
}

/// `edgesteps_to_edgepts` (blobs.cpp:145).
fn edgesteps_to_edgepts(c_outline: &COutline) -> Vec<EdgePt> {
    let length = c_outline.steps.len() as i32;
    let mut pos = TPoint::new(c_outline.start.0, c_outline.start.1);
    let mut edgepts: Vec<EdgePt> = Vec::new();
    let mut stepindex = 0i32;
    let mut prevdir = Dir128::from_i16(-1);
    let mut count = 0i32;
    let mut prev_stepindex = 0i32;
    let mut prev_vec = TPoint::default();
    loop {
        let mut dir = Dir128::from_chain_code(c_outline.steps[stepindex as usize]);
        let (dx, dy) = step_delta(c_outline.steps[stepindex as usize]);
        let mut vec = TPoint::new(dx, dy);
        let stepinc = if stepindex < length - 1
            && Dir128::from_chain_code(c_outline.steps[(stepindex + 1) as usize]).wrapped_sub(dir)
                == -32
        {
            dir = Dir128::from_i16(i16::from(dir.get_dir()) + 128 - 16);
            let (dx2, dy2) = step_delta(c_outline.steps[(stepindex + 1) as usize]);
            vec.x += dx2;
            vec.y += dy2;
            2
        } else {
            1
        };
        if count == 0 {
            prevdir = dir;
            prev_vec = vec;
        }
        if prevdir.get_dir() != dir.get_dir() {
            let mut newpt = EdgePt {
                pos,
                vec: TPoint::new(prev_vec.x * count, prev_vec.y * count),
                runlength: count,
                fixed: false,
                start_step: prev_stepindex,
                step_count: stepindex - prev_stepindex,
                ..Default::default()
            };
            let mut pdir = prevdir;
            pdir = pdir + Dir128::from_i16(64);
            let mut epdir = (0i8).wrapping_sub(pdir.get_dir());
            epdir >>= 4;
            newpt.dir = epdir & 7;
            pos.x += prev_vec.x * count;
            pos.y += prev_vec.y * count;
            edgepts.push(newpt);
            prevdir = dir;
            prev_vec = vec;
            count = 1;
            prev_stepindex = stepindex;
        } else {
            count += 1;
        }
        stepindex += stepinc;
        if stepindex >= length {
            break;
        }
    }
    // Final point.
    let mut last = EdgePt {
        pos,
        vec: TPoint::new(prev_vec.x * count, prev_vec.y * count),
        runlength: count,
        fixed: false,
        start_step: prev_stepindex,
        step_count: stepindex - prev_stepindex,
        ..Default::default()
    };
    let mut pdir = prevdir;
    pdir = pdir + Dir128::from_i16(64);
    let mut epdir = (0i8).wrapping_sub(pdir.get_dir());
    epdir >>= 4;
    last.dir = epdir & 7;
    edgepts.push(last);
    // The C++ advances pos by the final run only to assert closure; the final
    // EDGEPT itself sits at the start of that run.
    pos.x += prev_vec.x * count;
    pos.y += prev_vec.y * count;
    let n = edgepts.len();
    for (i, edgept) in edgepts.iter_mut().enumerate() {
        edgept.next_index = (i + 1) % n;
        edgept.prev_index = (i + n - 1) % n;
    }
    debug_assert_eq!(
        (pos.x, pos.y),
        c_outline.start,
        "outline steps must close the loop"
    );
    edgepts
}

/// `cutline` (blobs.cpp:73): recursively split a line at its worst point.
fn cutline(edgepts: &mut [EdgePt], first: usize, last: usize, area: i32) {
    let edge = first;
    if edgepts[edge].next_index == last {
        return;
    }
    let mut vecsum = TPoint::new(
        edgepts[last].pos.x - edgepts[edge].pos.x,
        edgepts[last].pos.y - edgepts[edge].pos.y,
    );
    if vecsum.x == 0 && vecsum.y == 0 {
        let prev = edgepts[edge].prev_index;
        vecsum.x = -edgepts[prev].vec.x;
        vecsum.y = -edgepts[prev].vec.y;
    }
    let mut vlen = if vecsum.x > 0 { vecsum.x } else { -vecsum.x };
    if vecsum.y > vlen {
        vlen = vecsum.y;
    } else if -vecsum.y > vlen {
        vlen = -vecsum.y;
    }
    let mut vec = edgepts[edge].vec;
    let mut maxperp = 0i64;
    let mut squaresum = 0i64;
    let mut ptcount = 0i64;
    let mut e = edgepts[edge].next_index;
    let mut maxpoint = e;
    loop {
        let mut perp = i64::from(vec.cross(&vecsum));
        if perp != 0 {
            perp *= perp;
        }
        squaresum += perp;
        ptcount += 1;
        if perp > maxperp {
            maxperp = perp;
            maxpoint = e;
        }
        vec.x += edgepts[e].vec.x;
        vec.y += edgepts[e].vec.y;
        e = edgepts[e].next_index;
        if e == last {
            break;
        }
    }
    let perp = i64::from(vecsum.length2());
    debug_assert!(perp != 0);
    let maxperp_scaled = if maxperp < 256 * i64::from(i16::MAX) {
        (maxperp << 8) / perp
    } else {
        (maxperp / perp) << 8
    };
    let perp_scaled = if squaresum < 256 * i64::from(i16::MAX) {
        (squaresum << 8) / (perp * ptcount)
    } else {
        ((squaresum / perp) << 8) / ptcount
    };
    const PAR1: i64 = 4500 / (15 * 15);
    const PAR2: i64 = 6750 / (15 * 15);
    if maxperp_scaled * PAR1 >= 10 * i64::from(area)
        || perp_scaled * PAR2 >= 10 * i64::from(area)
        || vlen >= 126
    {
        edgepts[maxpoint].fixed = true;
        cutline(edgepts, first, maxpoint, area);
        cutline(edgepts, maxpoint, last, area);
    }
}

/// `fix2` (blobs.cpp:246): first polygonal approximation.
fn fix2(edgepts: &mut [EdgePt], area_in: i32) {
    let mut area = area_in;
    let start = 0usize;
    let mut edgept = start;
    // Find a suitable start.
    loop {
        let prev = edgepts[edgept].prev_index;
        let next = edgepts[edgept].next_index;
        let c1 = ((i32::from(edgepts[edgept].dir) - i32::from(edgepts[prev].dir) + 1) & 7) < 3;
        let dir = (i32::from(edgepts[prev].dir) - i32::from(edgepts[next].dir)) & 7;
        if !(c1 && dir != 2 && dir != 6) {
            break;
        }
        edgept = next;
    }
    let loopstart = edgept;
    edgepts[edgept].fixed = true;
    let mut stopped = false;
    loop {
        let mut linestart = edgept;
        let dir1 = edgepts[edgept].dir;
        let mut sum1 = edgepts[edgept].runlength;
        edgept = edgepts[edgept].next_index;
        let dir2 = edgepts[edgept].dir;
        let mut sum2 = edgepts[edgept].runlength;
        if ((i32::from(dir1) - i32::from(dir2) + 1) & 7) < 3 {
            while edgepts[edgepts[edgept].prev_index].dir == edgepts[edgepts[edgept].next_index].dir
            {
                edgept = edgepts[edgept].next_index;
                if edgepts[edgept].dir == dir1 {
                    sum1 += edgepts[edgept].runlength;
                } else {
                    sum2 += edgepts[edgept].runlength;
                }
            }
            if edgept == loopstart {
                stopped = true;
            }
            let prev = edgepts[linestart].prev_index;
            if sum2 + sum1 > 2
                && edgepts[prev].dir == dir2
                && (edgepts[prev].runlength > edgepts[linestart].runlength || sum2 > sum1)
            {
                linestart = prev;
                edgepts[linestart].fixed = true;
            }
            let next = edgepts[edgept].next_index;
            let prev = edgepts[edgept].prev_index;
            if (((i32::from(edgepts[next].dir) - i32::from(edgepts[edgept].dir) + 1) & 7) >= 3)
                || (edgepts[edgept].dir == dir1 && sum1 >= sum2)
                || ((edgepts[prev].runlength < edgepts[edgept].runlength
                    || (edgepts[edgept].dir == dir2 && sum2 >= sum1))
                    && edgepts[linestart].next_index != edgept)
            {
                edgept = next;
            }
        }
        edgepts[edgept].fixed = true;
        if edgept == loopstart || stopped {
            break;
        }
    }

    // Mark all long runs fixed.
    edgept = start;
    loop {
        if edgepts[edgept].runlength >= 8 {
            edgepts[edgept].fixed = true;
            let next = edgepts[edgept].next_index;
            edgepts[next].fixed = true;
        }
        edgept = edgepts[edgept].next_index;
        if edgept == start {
            break;
        }
    }

    // Unfix single fixed steps between neighbours of the same direction pair.
    edgept = start;
    loop {
        let next = edgepts[edgept].next_index;
        let next2 = edgepts[next].next_index;
        let prev = edgepts[edgept].prev_index;
        let prev2 = edgepts[prev].prev_index;
        if edgepts[edgept].fixed
            && edgepts[edgept].runlength == 1
            && edgepts[next].fixed
            && !edgepts[prev].fixed
            && !edgepts[next2].fixed
            && edgepts[prev].dir == edgepts[next].dir
            && edgepts[prev2].dir == edgepts[next2].dir
            && ((i32::from(edgepts[prev].dir) - i32::from(edgepts[edgept].dir) + 1) & 7) < 3
        {
            edgepts[edgept].fixed = false;
            edgepts[next].fixed = false;
        }
        edgept = next;
        if edgept == start {
            break;
        }
    }

    // `fix2` resets its completion flag before the gap-minimum pass
    // (blobs.cpp:376); carrying the first loop's wrap flag over stops the
    // pass after one iteration and leaves single-step points fixed.
    stopped = false;
    if area < 450 {
        area = 450;
    }
    const FIXED_DIST: i64 = 20;
    let gapmin = i64::from(area) * FIXED_DIST * FIXED_DIST / 44000;

    // Count fixed points and start at a fixed one.
    let mut fixed_count = 0i32;
    edgept = start;
    loop {
        if edgepts[edgept].fixed {
            fixed_count += 1;
        }
        edgept = edgepts[edgept].next_index;
        if edgept == start {
            break;
        }
    }
    while !edgepts[edgept].fixed {
        edgept = edgepts[edgept].next_index;
    }
    let mut edgefix0 = edgept;
    edgept = edgepts[edgept].next_index;
    while !edgepts[edgept].fixed {
        edgept = edgepts[edgept].next_index;
    }
    let mut edgefix1 = edgept;
    edgept = edgepts[edgept].next_index;
    while !edgepts[edgept].fixed {
        edgept = edgepts[edgept].next_index;
    }
    let mut edgefix2 = edgept;
    edgept = edgepts[edgept].next_index;
    while !edgepts[edgept].fixed {
        edgept = edgepts[edgept].next_index;
    }
    let mut edgefix3 = edgept;
    let startfix = edgefix2;
    let mut edgefix;
    loop {
        if fixed_count <= 3 {
            break;
        }
        let d12 = {
            let dx = i64::from(edgepts[edgefix1].pos.x - edgepts[edgefix2].pos.x);
            let dy = i64::from(edgepts[edgefix1].pos.y - edgepts[edgefix2].pos.y);
            dx * dx + dy * dy
        };
        if d12 <= gapmin {
            let d01 = {
                let dx = i64::from(edgepts[edgefix0].pos.x - edgepts[edgefix1].pos.x);
                let dy = i64::from(edgepts[edgefix0].pos.y - edgepts[edgefix1].pos.y);
                dx * dx + dy * dy
            };
            let d23 = {
                let dx = i64::from(edgepts[edgefix2].pos.x - edgepts[edgefix3].pos.x);
                let dy = i64::from(edgepts[edgefix2].pos.y - edgepts[edgefix3].pos.y);
                dx * dx + dy * dy
            };
            if d01 > d23 {
                edgepts[edgefix2].fixed = false;
                fixed_count -= 1;
            } else {
                edgepts[edgefix1].fixed = false;
                fixed_count -= 1;
                edgefix1 = edgefix2;
            }
        } else {
            edgefix0 = edgefix1;
            edgefix1 = edgefix2;
        }
        edgefix2 = edgefix3;
        edgept = edgepts[edgept].next_index;
        while !edgepts[edgept].fixed {
            if edgept == startfix {
                stopped = true;
            }
            edgept = edgepts[edgept].next_index;
        }
        edgefix3 = edgept;
        edgefix = edgefix2;
        if edgefix == startfix || stopped {
            break;
        }
    }
    let _ = edgefix;
}

/// `poly2` (blobs.cpp:380): second approximation, also rewires next/prev to
/// the surviving vertices.
fn poly2(edgepts: &mut [EdgePt], area_in: i32) -> usize {
    let mut area = area_in;
    let start = 0usize;
    if area < 1200 {
        area = 1200;
    }
    let mut loopstart = None;
    let mut edgept = start;
    loop {
        if edgepts[edgept].fixed && !edgepts[edgepts[edgept].next_index].fixed {
            loopstart = Some(edgept);
            break;
        }
        edgept = edgepts[edgept].next_index;
        if edgept == start {
            break;
        }
    }
    if loopstart.is_none() && !edgepts[start].fixed {
        edgepts[start].fixed = true;
        loopstart = Some(start);
    }
    if let Some(mut loopstart) = loopstart {
        let mut edgesum;
        loop {
            edgept = loopstart;
            loop {
                let mut linestart = edgept;
                edgesum = 0;
                loop {
                    edgesum += edgepts[edgept].runlength;
                    edgept = edgepts[edgept].next_index;
                    if edgepts[edgept].fixed || edgept == loopstart || edgesum >= 126 {
                        break;
                    }
                }
                cutline(edgepts, linestart, edgept, area);
                while edgepts[edgepts[edgept].next_index].fixed && edgept != loopstart {
                    edgept = edgepts[edgept].next_index;
                }
                linestart = edgept;
                let _ = linestart;
                if edgept == loopstart {
                    break;
                }
            }
            edgesum = 0;
            loop {
                if edgepts[edgept].fixed {
                    edgesum += 1;
                }
                edgept = edgepts[edgept].next_index;
                if edgept == loopstart {
                    break;
                }
            }
            if edgesum >= 3 {
                break;
            }
            area /= 2;
        }
        loop {
            let linestart = edgept;
            loop {
                edgept = edgepts[edgept].next_index;
                if edgepts[edgept].fixed {
                    break;
                }
            }
            edgepts[linestart].next_index = edgept;
            edgepts[edgept].prev_index = linestart;
            edgepts[linestart].vec = TPoint::new(
                edgepts[edgept].pos.x - edgepts[linestart].pos.x,
                edgepts[edgept].pos.y - edgepts[linestart].pos.y,
            );
            if edgept == loopstart {
                break;
            }
        }
        loopstart = edgept;
        loopstart
    } else {
        edgept
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccstruct::coutln::COutline;

    /// A unit square loop built from chain codes (right, up, left, down).
    fn square(x: i32, y: i32, size: i32) -> COutline {
        let count = size as usize;
        let mut steps = Vec::new();
        steps.extend(std::iter::repeat_n(2i8, count)); // right
        steps.extend(std::iter::repeat_n(3i8, count)); // up
        steps.extend(std::iter::repeat_n(0i8, count)); // left
        steps.extend(std::iter::repeat_n(1i8, count)); // down
        COutline::new(
            (x, y),
            GridBox {
                left: x,
                bottom: y,
                right: x + size,
                top: y + size,
            },
            steps,
        )
    }

    #[test]
    fn edgesteps_close_the_loop() {
        let o = square(10, 10, 5);
        let pts = edgesteps_to_edgepts(&o);
        assert!(!pts.is_empty());
        let last = pts[pts.len() - 1];
        // The final EDGEPT sits at the start of the closing run; its vec
        // returns to the loop's start.
        assert_eq!(
            TPoint::new(last.pos.x + last.vec.x, last.pos.y + last.vec.y),
            TPoint::new(10, 10)
        );
    }

    #[test]
    fn polygonal_copy_of_a_square_is_the_square() {
        let blob = CBlob::new(vec![square(10, 10, 5)]);
        let tblob = TBlob::polygonal_copy(&blob);
        assert_eq!(tblob.outlines.len(), 1);
        let bbox = tblob.bounding_box();
        assert_eq!(bbox, blob.bounding_box());
        // Normalizing to x-height: OSD's scale for a 5-tall box.
        let mut normalized = tblob.clone();
        let scaling = 128.0f32 / 5.0;
        normalized.normalize(None, 12.0, 10.0, scaling, scaling, 0.0, 64.0);
        let nb = normalized.bounding_box();
        assert_eq!(nb.bottom, 64);
        assert_eq!(nb.top, 192);
    }

    #[test]
    fn moments_of_a_filled_square_are_centered() {
        let blob = CBlob::new(vec![square(10, 10, 4)]);
        let tblob = TBlob::polygonal_copy(&blob);
        let (center, second, len) = tblob.compute_moments();
        assert!(len > 0);
        // Center of mass of the outline is the square's centre.
        assert!((center.x - 12.0).abs() < 1.0, "center.x={}", center.x);
        assert!((center.y - 12.0).abs() < 1.0, "center.y={}", center.y);
        assert!(second.x >= 1.0 && second.y >= 1.0);
    }
}
