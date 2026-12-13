// Port of leptonica conncomp.c's `pixConnCompBB` path: the 8-connected /
// 4-connected connected-component analysis used by textord's blob maker.
// Paul Heckbert's stack-based scanline seedfill, transcribed branch for
// branch including the leak-plug pushes and the unconditional bbox update
// inside pushFillsegBB (which happens even when the segment is NOT pushed).
//
// Components are returned in raster seed order (same as leptonica), each
// with its bounding box and the horizontal runs cleared during the fill
// (useful for reconstructing the component later without re-scanning).
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract/Leptonica, licensed under Apache-2.0 / BSD-2.

use super::binary::PixBinary;
use super::rect::Box;

/// One connected component: bounding box + cleared runs (y, x0, x1)
/// inclusive, in clear order.
#[derive(Clone, Debug)]
pub struct ConnectedComponent {
    pub bbox: Box,
    pub runs: Vec<(i32, i32, i32)>,
}

/// FILLSEG in conncomp.c.
#[derive(Clone, Copy)]
struct FillSeg {
    xleft: i32,
    xright: i32,
    y: i32,
    dy: i32,
}

#[derive(Clone, Copy)]
struct BBox {
    minx: i32,
    maxx: i32,
    miny: i32,
    maxy: i32,
}

impl BBox {
    fn new() -> Self {
        // C: minx = miny = 100000; maxx = maxy = 0 before the seed pushes.
        BBox {
            minx: 100000,
            maxx: 0,
            miny: 100000,
            maxy: 0,
        }
    }
}

/// `pushFillsegBB`: bbox update FIRST (unconditional), then the
/// y+dy∈[0,ymax] push guard.
fn push(
    stack: &mut Vec<FillSeg>,
    bbox: &mut BBox,
    xleft: i32,
    xright: i32,
    y: i32,
    dy: i32,
    ymax: i32,
) {
    bbox.minx = bbox.minx.min(xleft);
    bbox.maxx = bbox.maxx.max(xright);
    bbox.miny = bbox.miny.min(y);
    bbox.maxy = bbox.maxy.max(y);
    if y + dy >= 0 && y + dy <= ymax {
        stack.push(FillSeg {
            xleft,
            xright,
            y,
            dy,
        });
    }
}

/// `pixConnCompBB`: raster-order seed search + erase, connectivity 4 or 8.
pub fn pix_conn_comp(pix: &PixBinary, connectivity: i32) -> Vec<ConnectedComponent> {
    debug_assert!(connectivity == 4 || connectivity == 8);
    let mut work = pix.clone();
    // pixZero early-out (C returns an empty boxa).
    if work.count_black() == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (mut xstart, mut ystart) = (0i32, 0i32);
    while let Some((x, y)) = next_on_pixel_in_raster(&work, xstart, ystart) {
        let cc = if connectivity == 8 {
            seedfill8_bb(&mut work, x, y)
        } else {
            seedfill4_bb(&mut work, x, y)
        };
        out.push(cc);
        xstart = x;
        ystart = y;
    }
    out
}

/// `nextOnPixelInRaster` — first ON pixel at/after (xstart, ystart) in
/// raster order (the word-skip optimizations are pure performance).
fn next_on_pixel_in_raster(pix: &PixBinary, xstart: i32, ystart: i32) -> Option<(i32, i32)> {
    for y in ystart..pix.height {
        let xs = if y == ystart { xstart } else { 0 };
        for x in xs..pix.width {
            if pix.get(x, y) == 1 {
                return Some((x, y));
            }
        }
    }
    None
}

/// Clear the run starting at `from` going left while ON; returns the
/// x just below the cleared run (i.e. first OFF or -1) and records runs.
#[inline]
fn clear_left(pix: &mut PixBinary, from: i32, y: i32, runs: &mut Vec<(i32, i32, i32)>) -> i32 {
    let mut x = from;
    while x >= 0 && pix.get(x, y) == 1 {
        pix.clear(x, y);
        x -= 1;
    }
    if x < from {
        runs.push((y, x + 1, from));
    }
    x
}

/// Clear the run starting at `x` going right while ON; returns the first
/// OFF (or xmax+1) and records runs.
#[inline]
fn clear_right(
    pix: &mut PixBinary,
    x: &mut i32,
    y: i32,
    xmax: i32,
    runs: &mut Vec<(i32, i32, i32)>,
) {
    let lo = *x;
    while *x <= xmax && pix.get(*x, y) == 1 {
        pix.clear(*x, y);
        *x += 1;
    }
    if *x > lo {
        runs.push((y, lo, *x - 1));
    }
}

/// `pixSeedfill4BB` — erase the 4-connected component containing the ON
/// seed (x,y); returns its bbox + cleared runs.
fn seedfill4_bb(pix: &mut PixBinary, x: i32, y: i32) -> ConnectedComponent {
    let xmax = pix.width - 1;
    let ymax = pix.height - 1;
    let mut stack: Vec<FillSeg> = Vec::new();
    let mut bbox = BBox::new();
    // C init pushes (then overwrites the bbox with the seed):
    push(&mut stack, &mut bbox, x, x, y, 1, ymax);
    push(&mut stack, &mut bbox, x, x, y + 1, -1, ymax);
    bbox.minx = x;
    bbox.maxx = x;
    bbox.miny = y;
    bbox.maxy = y;

    let mut runs: Vec<(i32, i32, i32)> = Vec::new();
    while let Some(seg) = stack.pop() {
        let x1 = seg.xleft;
        let x2 = seg.xright;
        let y = seg.y + seg.dy; // popFillseg: now points to the new line
        let dy = seg.dy;

        // Left region: scan/clear from x1 downward.
        let mut xs; // C leaves xstart uninit until assigned; guard below.
        let mut x;
        let mut run_abc = true;
        x = clear_left(pix, x1, y, &mut runs);
        if x >= x1 {
            // pix at x1 was off and not cleared → goto skip.
            run_abc = false;
            xs = 0;
        } else {
            xs = x + 1;
            if xs < x1 - 1 {
                // leak on left?
                push(&mut stack, &mut bbox, xs, x1 - 1, y, -dy, ymax);
            }
            x = x1 + 1;
        }
        loop {
            if run_abc {
                clear_right(pix, &mut x, y, xmax, &mut runs);
                push(&mut stack, &mut bbox, xs, x - 1, y, dy, ymax);
                if x > x2 + 1 {
                    // leak on right?
                    push(&mut stack, &mut bbox, x2 + 1, x - 1, y, -dy, ymax);
                }
            }
            run_abc = true;
            // skip label:
            x += 1;
            while x <= x2 && x <= xmax && pix.get(x, y) == 0 {
                x += 1;
            }
            xs = x;
            if !(x <= x2 && x <= xmax) {
                break;
            }
        }
    }
    ConnectedComponent {
        bbox: Box::new(
            bbox.minx,
            bbox.miny,
            bbox.maxx - bbox.minx + 1,
            bbox.maxy - bbox.miny + 1,
        ),
        runs,
    }
}

/// `pixSeedfill8BB` — same for 8-connectivity (leak checks widened by one).
fn seedfill8_bb(pix: &mut PixBinary, x: i32, y: i32) -> ConnectedComponent {
    let xmax = pix.width - 1;
    let ymax = pix.height - 1;
    let mut stack: Vec<FillSeg> = Vec::new();
    let mut bbox = BBox::new();
    push(&mut stack, &mut bbox, x, x, y, 1, ymax);
    push(&mut stack, &mut bbox, x, x, y + 1, -1, ymax);
    bbox.minx = x;
    bbox.maxx = x;
    bbox.miny = y;
    bbox.maxy = y;

    let mut runs: Vec<(i32, i32, i32)> = Vec::new();
    while let Some(seg) = stack.pop() {
        let x1 = seg.xleft;
        let x2 = seg.xright;
        let y = seg.y + seg.dy;
        let dy = seg.dy;

        // Left region starts at x1 - 1 for 8-conn.
        let mut xs;
        let mut x;
        let mut run_abc = true;
        x = clear_left(pix, x1 - 1, y, &mut runs);
        if x >= x1 - 1 {
            run_abc = false;
            xs = 0;
        } else {
            xs = x + 1;
            if xs < x1 {
                // leak on left?
                push(&mut stack, &mut bbox, xs, x1 - 1, y, -dy, ymax);
            }
            x = x1;
        }
        loop {
            if run_abc {
                clear_right(pix, &mut x, y, xmax, &mut runs);
                push(&mut stack, &mut bbox, xs, x - 1, y, dy, ymax);
                if x > x2 {
                    // leak on right?
                    push(&mut stack, &mut bbox, x2 + 1, x - 1, y, -dy, ymax);
                }
            }
            run_abc = true;
            // skip label: scan up to x2 + 1 for 8-conn.
            x += 1;
            while x <= x2 + 1 && x <= xmax && pix.get(x, y) == 0 {
                x += 1;
            }
            xs = x;
            if !(x <= x2 + 1 && x <= xmax) {
                break;
            }
        }
    }
    ConnectedComponent {
        bbox: Box::new(
            bbox.minx,
            bbox.miny,
            bbox.maxx - bbox.minx + 1,
            bbox.maxy - bbox.miny + 1,
        ),
        runs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(runs: &[(i32, i32, i32, i32)]) -> PixBinary {
        // runs: (y, x0, x1)
        let mut w = 1;
        let mut h = 1;
        for &(y, _, x1, _) in runs {
            w = w.max(x1 + 1);
            h = h.max(y + 1);
        }
        let mut p = PixBinary::new(w, h);
        for &(y, x0, x1, _) in runs {
            for x in x0..=x1 {
                p.set(x, y);
            }
        }
        p.clear_unused_bits();
        p
    }

    fn bboxes(c: &[ConnectedComponent]) -> Vec<(i32, i32, i32, i32)> {
        c.iter()
            .map(|cc| (cc.bbox.x, cc.bbox.y, cc.bbox.w, cc.bbox.h))
            .collect()
    }

    #[test]
    fn single_dot() {
        let p = img(&[(3, 5, 5, 1)]);
        let cc = pix_conn_comp(&p, 8);
        assert_eq!(bboxes(&cc), vec![(5, 3, 1, 1)]);
    }

    #[test]
    fn empty_image() {
        let p = PixBinary::new(10, 10);
        assert_eq!(pix_conn_comp(&p, 8).len(), 0);
    }

    #[test]
    fn diagonals_join_only_in_8() {
        let p = img(&[(0, 0, 0, 1), (1, 1, 1, 1), (2, 2, 2, 1)]);
        assert_eq!(pix_conn_comp(&p, 8).len(), 1);
        assert_eq!(pix_conn_comp(&p, 4).len(), 3);
    }

    #[test]
    fn two_blocks_side_by_side() {
        let p = img(&[(0, 0, 2, 1), (1, 0, 2, 1), (0, 5, 7, 1), (1, 5, 7, 1)]);
        let cc = pix_conn_comp(&p, 8);
        assert_eq!(bboxes(&cc), vec![(0, 0, 3, 2), (5, 0, 3, 2)]);
    }

    #[test]
    fn leaky_hourglass_4conn() {
        //   XX..XX
        //   XX..XX
        //   ...XX.
        //   ..XX..
        //   XX..XX   ← pinch at rows 1-2 and 2-3
        //   XX..XX
        // 4-conn: the two bars connected diagonally through the pinch are
        // separate components; 8-conn: one.
        let p = img(&[
            (0, 0, 1, 1),
            (0, 4, 5, 1), //
            (1, 0, 1, 1),
            (1, 4, 5, 1), //
            (2, 2, 3, 1), //
            (3, 2, 3, 1), //
            (4, 0, 1, 1),
            (4, 4, 5, 1), //
            (5, 0, 1, 1),
            (5, 4, 5, 1),
        ]);
        assert_eq!(pix_conn_comp(&p, 8).len(), 1);
        // 4-conn splits into five components: four corner bars + the
        // middle block (diagonals through the pinch do not join).
        let cc4 = pix_conn_comp(&p, 4);
        assert_eq!(cc4.len(), 5);
    }

    #[test]
    fn runs_cover_every_ink_pixel() {
        let p = img(&[(0, 0, 9, 1), (2, 3, 12, 1), (5, 1, 4, 1)]);
        for conn in [4, 8] {
            let cc = pix_conn_comp(&p, conn);
            let mine: usize = cc
                .iter()
                .map(|c| {
                    c.runs
                        .iter()
                        .map(|&(_, a, b)| (b - a + 1) as usize)
                        .sum::<usize>()
                })
                .sum();
            assert_eq!(mine, p.count_black(), "conn {conn}");
        }
    }
}
