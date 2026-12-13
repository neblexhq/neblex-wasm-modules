//! The crack-edge outline scanner (textord/scanedg.cpp, textord/edgloop.cpp).
//!
//! Tesseract walks a thresholded page row by row and grows crack edges wherever
//! the colour changes, linking them into closed loops; a loop that closes with a
//! legal chain-code sum becomes a `C_OUTLINE`. The port runs the same walk over
//! a whole page, since its blobs come from one pass of connected components
//! rather than the C++'s per-block passes.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::coutln::{CBlob, COutline, STEP_DOWN, STEP_LEFT, STEP_RIGHT, STEP_UP};
use crate::pix::binary::PixBinary;
use crate::textord::blobgrid::GridBox;

/// scanedg.h: the colour of the margin that fills the rows above and below
/// the page. Its opposite, the ink, is what the pix bit turns into: the C++
/// reads the bit and flips it, so a set pixel is the other colour.
const WHITE_PIX: i32 = 1;
/// `C_OUTLINE::kMaxOutlineLength` — a loop longer than this is not a glyph.
const K_MAX_OUTLINE_LENGTH: usize = 1 << 15;
/// edgloop.cpp: the shortest loop that is a glyph's outline.
const MINEDGELENGTH: usize = 8;

fn flip_colour(c: i32) -> i32 {
    c ^ 1
}

/// `CRACKEDGE` (ccstruct/crakedge.h:33): a point on the crack between two
/// pixels, the step that leaves it, and the doubly-linked loop it belongs to.
/// The port keeps the loop's links as arena indices.
#[derive(Clone, Copy, Debug, Default)]
struct CrackEdge {
    pos: (i32, i32),
    stepx: i32,
    stepy: i32,
    stepdir: i8,
    next: usize,
    prev: usize,
}

/// `check_path_legal`'s verdict: which loops are outlines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PathLegal {
    /// A black-inside loop (the C++'s RED).
    BlackInside,
    /// A white-inside loop (the C++'s BLUE).
    WhiteInside,
    /// The loop did not close, was too short, or had an illegal chain sum.
    Reject,
}

/// The scanner: the crack edges it has made, the line in progress, and the
/// outlines it has closed.
struct Scanner {
    edges: Vec<CrackEdge>,
    /// `ptrline` — one entry per column, plus the one past the end that the
    /// line's tail handling reads (scanedg.cpp:72).
    prevline: Vec<Option<usize>>,
    outlines: Vec<COutline>,
}

impl Scanner {
    fn new(width: i32) -> Self {
        Scanner {
            edges: Vec::new(),
            prevline: vec![None; (width + 1).max(1) as usize],
            outlines: Vec::new(),
        }
    }

    fn push(&mut self, e: CrackEdge) -> usize {
        self.edges.push(e);
        self.edges.len() - 1
    }

    /// `h_edge` (scanedg.cpp:246): a horizontal crack edge, joined to `join`.
    fn h_edge(&mut self, sign: i32, join: Option<usize>, x: i32, y: i32) -> usize {
        let mut newpt = CrackEdge {
            pos: (0, 0),
            stepx: 0,
            stepy: 0,
            stepdir: 0,
            next: 0,
            prev: 0,
        };
        newpt.pos.1 = y + 1;
        newpt.stepy = 0;
        if sign > 0 {
            newpt.pos.0 = x + 1;
            newpt.stepx = -1;
            newpt.stepdir = STEP_LEFT;
        } else {
            newpt.pos.0 = x;
            newpt.stepx = 1;
            newpt.stepdir = STEP_RIGHT;
        }
        let idx = self.push(newpt);
        self.link(idx, join, true);
        idx
    }

    /// `v_edge` (scanedg.cpp:295): a vertical crack edge, joined to `join`.
    fn v_edge(&mut self, sign: i32, join: Option<usize>, x: i32, y: i32) -> usize {
        let mut newpt = CrackEdge {
            pos: (0, 0),
            stepx: 0,
            stepy: 0,
            stepdir: 0,
            next: 0,
            prev: 0,
        };
        newpt.pos.0 = x;
        newpt.stepx = 0;
        if sign > 0 {
            newpt.pos.1 = y;
            newpt.stepy = 1;
            newpt.stepdir = STEP_UP;
        } else {
            newpt.pos.1 = y + 1;
            newpt.stepy = -1;
            newpt.stepdir = STEP_DOWN;
        }
        let idx = self.push(newpt);
        self.link(idx, join, false);
        idx
    }

    /// The linking dance both edge makers end with (scanedg.cpp:270-285 and
    /// 318-333): with no join the new point is a loop of its own, otherwise it
    /// is spliced in at whichever end of `join`'s loop it meets.
    fn link(&mut self, newpt: usize, join: Option<usize>, horizontal: bool) {
        let Some(join) = join else {
            self.edges[newpt].next = newpt;
            self.edges[newpt].prev = newpt;
            return;
        };
        let n = self.edges[newpt];
        let joins_at_prev = if horizontal {
            n.pos.0 + n.stepx == self.edges[join].pos.0 && n.pos.1 == self.edges[join].pos.1
        } else {
            n.pos.0 == self.edges[join].pos.0 && n.pos.1 + n.stepy == self.edges[join].pos.1
        };
        if joins_at_prev {
            let prev = self.edges[join].prev;
            self.edges[newpt].prev = prev;
            self.edges[prev].next = newpt;
            self.edges[newpt].next = join;
            self.edges[join].prev = newpt;
        } else {
            let next = self.edges[join].next;
            self.edges[newpt].next = next;
            self.edges[next].prev = newpt;
            self.edges[newpt].prev = join;
            self.edges[join].next = newpt;
        }
    }

    /// `join_edges` (scanedg.cpp:344): join two loops, and when that closes a
    /// loop hand it to `complete_edge`.
    fn join_edges(&mut self, edge1: Option<usize>, edge2: Option<usize>) {
        let (Some(mut e1), Some(mut e2)) = (edge1, edge2) else {
            return;
        };
        if self.edges[e1].pos.0 + self.edges[e1].stepx != self.edges[e2].pos.0
            || self.edges[e1].pos.1 + self.edges[e1].stepy != self.edges[e2].pos.1
        {
            std::mem::swap(&mut e1, &mut e2);
        }
        if self.edges[e1].next == e2 {
            // Already closed.
            self.complete_edge(e1);
        } else {
            let e2_prev = self.edges[e2].prev;
            let e1_next = self.edges[e1].next;
            self.edges[e2_prev].next = e1_next;
            self.edges[e1_next].prev = e2_prev;
            self.edges[e1].next = e2;
            self.edges[e2].prev = e1;
        }
    }

    /// `line_edges` (scanedg.cpp:164): one scanline's colour transitions.
    #[allow(clippy::too_many_lines)]
    fn line_edges(&mut self, x0: i32, y: i32, xext: i32, bwline: &[i32]) {
        let xmax = x0 + xext;
        let mut prevcolour = WHITE_PIX;
        let mut uppercolour = WHITE_PIX;
        let mut current: Option<usize> = None;
        let mut x = x0;
        while x < xmax {
            let colour = bwline[(x - x0) as usize];
            let above = self.prevline[x as usize];
            if let Some(pl) = above {
                uppercolour = flip_colour(uppercolour);
                if colour == prevcolour {
                    if colour == uppercolour {
                        // Finish a line.
                        self.join_edges(current, Some(pl));
                        current = None;
                    } else {
                        // A new horizontal edge.
                        current = Some(self.h_edge(uppercolour - colour, Some(pl), x, y));
                    }
                    self.prevline[x as usize] = None;
                } else {
                    if colour == uppercolour {
                        self.prevline[x as usize] =
                            Some(self.v_edge(colour - prevcolour, Some(pl), x, y));
                    } else if colour == WHITE_PIX {
                        self.join_edges(current, Some(pl));
                        current = Some(self.h_edge(uppercolour - colour, None, x, y));
                        let v = self.v_edge(colour - prevcolour, current, x, y);
                        self.prevline[x as usize] = Some(v);
                    } else {
                        let newcurrent = self.h_edge(uppercolour - colour, Some(pl), x, y);
                        let v = self.v_edge(colour - prevcolour, current, x, y);
                        self.prevline[x as usize] = Some(v);
                        current = Some(newcurrent);
                    }
                    prevcolour = colour;
                }
            } else {
                if colour != prevcolour {
                    let e = self.v_edge(colour - prevcolour, current, x, y);
                    self.prevline[x as usize] = Some(e);
                    current = Some(e);
                    prevcolour = colour;
                }
                if colour != uppercolour {
                    current = Some(self.h_edge(uppercolour - colour, current, x, y));
                } else {
                    current = None;
                }
            }
            x += 1;
        }
        // The tail (scanedg.cpp:225): the line ran out at the block's edge, so
        // whatever is still open is closed by a fake vertical edge.
        let above = self.prevline[xmax as usize];
        match (current, above) {
            (Some(cur), Some(pl)) => {
                self.join_edges(Some(cur), Some(pl));
                self.prevline[xmax as usize] = None;
            }
            (Some(cur), None) => {
                let e = self.v_edge(flip_colour(prevcolour) - prevcolour, Some(cur), xmax, y);
                self.prevline[xmax as usize] = Some(e);
            }
            (None, Some(pl)) => {
                let e = self.v_edge(flip_colour(prevcolour) - prevcolour, Some(pl), xmax, y);
                self.prevline[xmax as usize] = Some(e);
            }
            (None, None) => {}
        }
    }

    /// `complete_edge` (edgloop.cpp:38): certify the loop, and if it is an
    /// outline make one of it.
    fn complete_edge(&mut self, start: usize) {
        if self.check_path_legal(start) == PathLegal::Reject {
            return;
        }
        let (length, botleft, topright, realstart) = self.loop_bounding_box(start);
        let mut steps = Vec::with_capacity(length);
        let mut e = realstart;
        for _ in 0..length {
            steps.push(self.edges[e].stepdir);
            e = self.edges[e].next;
        }
        let bbox = GridBox {
            left: botleft.0,
            bottom: botleft.1,
            right: topright.0,
            top: topright.1,
        };
        let outline = COutline::new(self.edges[realstart].pos, bbox, steps);
        self.outlines.push(outline);
    }

    /// `check_path_legal` (edgloop.cpp:67): a loop is legal when it closes, is
    /// long enough, and its chain codes sum to a full turn either way — which
    /// also says whether the inside is black or white.
    fn check_path_legal(&self, start: usize) -> PathLegal {
        let mut length = 0usize;
        let mut chainsum = 0i32;
        let mut e = start;
        let mut lastchain = self.edges[self.edges[start].prev].stepdir;
        loop {
            length += 1;
            if self.edges[e].stepdir != lastchain {
                let mut chaindiff = i32::from(self.edges[e].stepdir) - i32::from(lastchain);
                if chaindiff > 2 {
                    chaindiff -= 4;
                } else if chaindiff < -2 {
                    chaindiff += 4;
                }
                chainsum += chaindiff;
                lastchain = self.edges[e].stepdir;
            }
            e = self.edges[e].next;
            if e == start || length >= K_MAX_OUTLINE_LENGTH {
                break;
            }
        }
        if (chainsum != 4 && chainsum != -4) || e != start || length < MINEDGELENGTH {
            return PathLegal::Reject;
        }
        if chainsum < 0 {
            PathLegal::WhiteInside
        } else {
            PathLegal::BlackInside
        }
    }

    /// `loop_bounding_box` (edgloop.cpp:117): the loop's box, its length, and
    /// the loop restarted at the top-left-most point.
    fn loop_bounding_box(&self, start: usize) -> (usize, (i32, i32), (i32, i32), usize) {
        let mut edgept = start;
        let mut realstart = start;
        let mut botleft = self.edges[edgept].pos;
        let mut topright = botleft;
        let mut leftmost = botleft.0;
        let mut length = 0usize;
        loop {
            edgept = self.edges[edgept].next;
            let p = self.edges[edgept].pos;
            if p.0 < botleft.0 {
                botleft.0 = p.0;
            } else if p.0 > topright.0 {
                topright.0 = p.0;
            }
            if p.1 < botleft.1 {
                botleft.1 = p.1;
            } else if p.1 > topright.1 {
                realstart = edgept;
                leftmost = p.0;
                topright.1 = p.1;
            } else if p.1 == topright.1 && p.0 < leftmost {
                leftmost = p.0;
                realstart = edgept;
            }
            length += 1;
            if edgept == start {
                break;
            }
        }
        (length, botleft, topright, realstart)
    }
}

/// `block_edges` (scanedg.cpp:61) over a whole page: walk the scanlines from the
/// top of the TBOX space downwards, growing crack edges, and return the loops
/// that closed as outlines. The page's outside counts as margin, which is what
/// the C++ does for the rows just off a block.
pub fn block_edges(pix: &PixBinary) -> Vec<COutline> {
    let (width, height) = (pix.width, pix.height);
    if width <= 0 || height <= 0 {
        return Vec::new();
    }
    let mut scanner = Scanner::new(width);
    let mut line = vec![WHITE_PIX; width as usize];
    // y runs in TBOX space, where the page's top is the largest y.
    let mut y = height - 1;
    while y >= -1 {
        if (0..height).contains(&y) {
            let image_row = height - 1 - y;
            for x in 0..width {
                line[x as usize] = (pix.get(x, image_row) as i32 & 1) ^ 1;
            }
        } else {
            line.iter_mut().for_each(|c| *c = WHITE_PIX);
        }
        scanner.line_edges(0, y, width, &line);
        y -= 1;
    }
    let outlines = scanner.outlines;
    nest_holes(outlines)
}

/// [`block_edges`] without the port's containment nesting: the loops in the
/// order the crack-edge scanner closed them, which is the order `block_edges`
/// hands them to `outlines_to_blobs` (edgblob.cpp:347-359). The C++ nests
/// them later, in `ConstructBlobsFromOutlines` (stepblob.cpp:188), by walking
/// its buckets, so a faithful blob enumeration needs the flat list.
pub fn block_edges_raw(pix: &PixBinary) -> Vec<COutline> {
    let (width, height) = (pix.width, pix.height);
    if width <= 0 || height <= 0 {
        return Vec::new();
    }
    let mut scanner = Scanner::new(width);
    let mut line = vec![WHITE_PIX; width as usize];
    let mut y = height - 1;
    while y >= -1 {
        if (0..height).contains(&y) {
            let image_row = height - 1 - y;
            for x in 0..width {
                line[x as usize] = (pix.get(x, image_row) as i32 & 1) ^ 1;
            }
        } else {
            line.iter_mut().for_each(|c| *c = WHITE_PIX);
        }
        scanner.line_edges(0, y, width, &line);
        y -= 1;
    }
    scanner.outlines
}

/// The C++ nests a blob's outline loops as a tree (the holes hanging off the
/// loop that encloses them). The port builds the tree by containment: the loops
/// that wind white-side-in are holes, and each hole belongs to the smallest
/// black-side loop that contains it.
fn nest_holes(outlines: Vec<COutline>) -> Vec<COutline> {
    let mut outers: Vec<COutline> = Vec::new();
    let mut holes: Vec<COutline> = Vec::new();
    for o in outlines {
        if o.area() >= 0 {
            outers.push(o);
        } else {
            holes.push(o);
        }
    }
    for hole in holes {
        let mut best: Option<usize> = None;
        for (i, outer) in outers.iter().enumerate() {
            if !contains(&outer.bbox, &hole.bbox) {
                continue;
            }
            if best.is_none() || area_of(&outers[best.unwrap()].bbox) > area_of(&outer.bbox) {
                best = Some(i);
            }
        }
        if let Some(i) = best {
            outers[i].children.push(hole);
        }
    }
    outers
}

fn contains(outer: &GridBox, inner: &GridBox) -> bool {
    outer.left <= inner.left
        && outer.right >= inner.right
        && outer.bottom <= inner.bottom
        && outer.top >= inner.top
}

fn area_of(b: &GridBox) -> i32 {
    b.width() * b.height()
}

/// Link the page's traced outlines into the blob arena: a blob's `cblob()` is
/// the outline whose loop encloses it, which is how the port stands in for the
/// C++'s `BLOBNBOX::cblob()` pointer without the blob owning one.
pub fn link_blob_outlines(
    blobs: &mut [crate::textord::colpartition::PartBlob],
    outlines: &[CBlob],
) {
    for blob in blobs.iter_mut() {
        blob.outline = outlines
            .iter()
            .position(|o| contains(&o.bounding_box(), &blob.bbox));
    }
}

/// The steps of the four straight sides, for tests and for callers that build a
/// box-like outline by hand.
pub fn rect_steps(width: i32, height: i32) -> Vec<i8> {
    let (w, h) = (width.max(0) as usize, height.max(0) as usize);
    let mut steps: Vec<i8> = Vec::with_capacity(2 * (w + h));
    steps.resize(w, STEP_LEFT);
    steps.resize(w + h, STEP_DOWN);
    steps.resize(2 * w + h, STEP_RIGHT);
    steps.resize(2 * (w + h), STEP_UP);
    steps
}

/// `C_OUTLINE::step` for the four directions the scanner makes.
pub fn step_of(code: i8) -> (i32, i32) {
    match code {
        STEP_LEFT => (-1, 0),
        STEP_DOWN => (0, -1),
        STEP_RIGHT => (1, 0),
        _ => (0, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled_square(size: i32) -> PixBinary {
        let mut pix = PixBinary::new(size + 4, size + 4);
        for y in 2..2 + size {
            for x in 2..2 + size {
                pix.set(x, y);
            }
        }
        pix
    }

    #[test]
    fn a_filled_square_has_one_outline_with_its_area_and_perimeter() {
        let pix = filled_square(5);
        let outlines = block_edges(&pix);
        assert_eq!(outlines.len(), 1, "one loop");
        let o = &outlines[0];
        assert_eq!(o.area().abs(), 25, "a 5x5 square encloses twenty-five");
        assert_eq!(o.perimeter(), 20, "four sides of five steps");
        assert_eq!(o.bbox.width(), 5);
        assert_eq!(o.bbox.height(), 5);
    }

    #[test]
    fn a_ring_has_a_hole_nested_under_its_outer_loop() {
        // A 7x7 square with a 3x3 hole in the middle.
        let mut pix = PixBinary::new(11, 11);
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
        let outlines = block_edges(&pix);
        assert_eq!(outlines.len(), 1, "the hole hangs off the outer loop");
        let outer = &outlines[0];
        assert_eq!(outer.children.len(), 1, "one hole");
        // The C++'s `C_OUTLINE::area` adds up the loops it encloses, so the
        // outer loop's own area is already the ring's ink; the hole winds the
        // other way and comes out negative.
        assert_eq!(outer.area(), 49 - 9, "the ring's ink");
        assert_eq!(outer.children[0].area(), -9, "the hole winds the other way");
        assert_eq!(outer.perimeter(), 28 + 12, "both loops' steps");
    }

    #[test]
    fn a_two_pixel_speck_has_its_outline() {
        let mut pix = PixBinary::new(6, 6);
        pix.set(2, 2);
        pix.set(3, 2);
        pix.set(2, 3);
        pix.set(3, 3);
        let outlines = block_edges(&pix);
        assert_eq!(outlines.len(), 1);
        assert_eq!(outlines[0].area().abs(), 4);
        assert_eq!(outlines[0].perimeter(), 8);
    }

    #[test]
    fn a_blank_page_has_no_outlines() {
        let pix = PixBinary::new(20, 20);
        assert!(block_edges(&pix).is_empty());
    }

    #[test]
    fn blobs_link_to_the_outline_that_encloses_them() {
        use crate::textord::colpartition::PartBlob;
        // Two specks far apart.
        let mut pix = PixBinary::new(40, 16);
        for y in 4..8 {
            for x in 4..8 {
                pix.set(x, y);
            }
        }
        for y in 4..8 {
            for x in 28..32 {
                pix.set(x, y);
            }
        }
        let outlines: Vec<CBlob> = block_edges(&pix)
            .into_iter()
            .map(|o| CBlob::new(vec![o]))
            .collect();
        assert_eq!(outlines.len(), 2, "two specks, two loops");
        // The blob boxes are shrunk by one, so the link is made by containment
        // rather than by the boxes being equal.
        let shrink = |b: &GridBox| GridBox {
            left: b.left + 1,
            bottom: b.bottom + 1,
            right: b.right - 1,
            top: b.top - 1,
        };
        let mut blobs = vec![
            PartBlob {
                bbox: shrink(&outlines[0].bounding_box()),
                ..Default::default()
            },
            PartBlob {
                bbox: shrink(&outlines[1].bounding_box()),
                ..Default::default()
            },
            PartBlob {
                bbox: GridBox {
                    left: 100,
                    bottom: 100,
                    right: 102,
                    top: 102,
                },
                ..Default::default()
            },
        ];
        link_blob_outlines(&mut blobs, &outlines);
        assert_eq!(blobs[0].outline, Some(0));
        assert_eq!(blobs[1].outline, Some(1));
        assert_eq!(blobs[2].outline, None, "nothing encloses it");
    }

    #[test]
    fn rect_steps_match_the_scanner_directions() {
        let steps = rect_steps(3, 4);
        assert_eq!(steps.len(), 14);
        assert_eq!(step_of(steps[0]), (-1, 0));
        assert_eq!(step_of(steps[3]), (0, -1));
        assert_eq!(step_of(steps[7]), (1, 0));
        assert_eq!(step_of(steps[11]), (0, 1));
    }
}
