//! Port of ccstruct/quadratc.h and ccstruct/quspline.{h,cpp}: the quadratic
//! pieces a textline baseline is made of (`QUAD_COEFFS`) and the quadratic
//! spline that stacks them (`QSPLINE`).
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

/// `QUAD_COEFFS` (quadratc.h:27) — one quadratic piece, `a x² + b x + c`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QuadCoeffs {
    pub a: f64,
    pub b: f32,
    pub c: f32,
}

impl QuadCoeffs {
    /// `QUAD_COEFFS(xsq, x, constant)` (quadratc.h:30).
    pub fn new(a: f64, b: f32, c: f32) -> Self {
        QuadCoeffs { a, b, c }
    }

    /// `QUAD_COEFFS::y` (quadratc.h:38): the value at x, evaluated so the
    /// linear term loses no precision.
    pub fn y(&self, x: f32) -> f32 {
        ((self.a * f64::from(x) + f64::from(self.b)) * f64::from(x) + f64::from(self.c)) as f32
    }

    /// `QUAD_COEFFS::move` (quadratc.h:43): shift the piece by the vector.
    ///
    /// y - q = a(x-p)² + b(x-p) + c
    ///       = a x² + (b - 2ap)x + (c - bp + ap² + q)
    pub fn move_by(&mut self, p: i32, q: i32) {
        let old_b = self.b;
        let p = p as f32;
        self.b = old_b - 2.0 * (self.a as f32) * p;
        self.c = self.c - old_b * p + (self.a as f32) * p * p + q as f32;
    }
}

/// `QSPLINE` (quspline.h:36) — a quadratic spline over x, one quadratic piece
/// per segment.
#[derive(Clone, Debug, Default)]
pub struct Qspline {
    /// `segments` — the number of pieces.
    segments: i32,
    /// `xcoords` — the segment boundaries, `segments + 1` of them.
    xcoords: Vec<i32>,
    /// `quadratics` — the pieces.
    quadratics: Vec<QuadCoeffs>,
}

impl Qspline {
    pub fn new() -> Self {
        Qspline::default()
    }

    /// `QSPLINE::QSPLINE(count, xstarts, coeffs)` (quspline.cpp:43): build the
    /// spline from the old code's components — each piece taking three
    /// coefficients.
    pub fn from_parts(count: i32, xstarts: &[i32], coeffs: &[f64]) -> Self {
        let mut xcoords: Vec<i32> = Vec::with_capacity(count as usize + 1);
        let mut quadratics: Vec<QuadCoeffs> = Vec::with_capacity(count as usize);
        for index in 0..count as usize {
            xcoords.push(xstarts[index]);
            quadratics.push(QuadCoeffs::new(
                coeffs[index * 3],
                coeffs[index * 3 + 1] as f32,
                coeffs[index * 3 + 2] as f32,
            ));
        }
        // The right edge.
        xcoords.push(xstarts[count as usize]);
        Qspline {
            segments: count,
            xcoords,
            quadratics,
        }
    }

    /// Rebuild a spline from segment boundaries and pieces.
    fn from_segments(xcoords: Vec<i32>, quadratics: Vec<QuadCoeffs>) -> Qspline {
        Qspline {
            segments: quadratics.len() as i32,
            xcoords,
            quadratics,
        }
    }

    /// The `row_baseline` map after a 180-degree page turn for a **vertical**
    /// result model. The PAGE/PDF renderers evaluate `y(page_y - height)` to
    /// get the page x of a vertical line. Turning the page 180 maps
    /// `x_orig = width - 1 - x_rot` and `t_orig = -t_rot - height - 1`, so the
    /// old quadratic `a u² + b u + c` becomes
    /// `-a x² + (b - 2aK)x + (width - 1 - aK² + bK - c)` with `K = height + 1`.
    pub fn transform_180_vertical(&self, width: i32, height: i32) -> Qspline {
        if self.segments == 0 {
            return Qspline::new();
        }
        let k = f64::from(height) + 1.0;
        let w1 = f64::from(width) - 1.0;
        let n = self.segments as usize;
        let mut xcoords = Vec::with_capacity(n + 1);
        for j in 0..=n {
            xcoords.push(-self.xcoords[n - j] - (height + 1));
        }
        let mut quadratics = Vec::with_capacity(n);
        for q in self.quadratics.iter().rev() {
            let a = q.a;
            let b = f64::from(q.b);
            let c = f64::from(q.c);
            quadratics.push(QuadCoeffs::new(
                -a,
                (b - 2.0 * a * k) as f32,
                (w1 - a * k * k + b * k - c) as f32,
            ));
        }
        Qspline::from_segments(xcoords, quadratics)
    }

    /// The `row_baseline` map after a 180-degree page turn for a
    /// **horizontal** result model. The renderer reads its value as a y-up
    /// coordinate, and the turn maps `x_orig = width - 1 - x_rot`,
    /// `y_up_orig = height - 1 - y_up_rot`.
    pub fn transform_180_horizontal(&self, width: i32, height: i32) -> Qspline {
        if self.segments == 0 {
            return Qspline::new();
        }
        let k = f64::from(width) - 1.0;
        let h1 = f64::from(height) - 1.0;
        let n = self.segments as usize;
        let mut xcoords = Vec::with_capacity(n + 1);
        for j in 0..=n {
            xcoords.push((width - 1) - self.xcoords[n - j]);
        }
        let mut quadratics = Vec::with_capacity(n);
        for q in self.quadratics.iter().rev() {
            let a = q.a;
            let b = f64::from(q.b);
            let c = f64::from(q.c);
            quadratics.push(QuadCoeffs::new(
                -a,
                (2.0 * a * k + b) as f32,
                (h1 - a * k * k - b * k - c) as f32,
            ));
        }
        Qspline::from_segments(xcoords, quadratics)
    }

    pub fn segments(&self) -> i32 {
        self.segments
    }

    pub fn xcoords(&self) -> &[i32] {
        &self.xcoords
    }

    pub fn quadratics(&self) -> &[QuadCoeffs] {
        &self.quadratics
    }

    /// `QSPLINE::QSPLINE(xstarts, segcount, xpts, ypts, pointcount, degree)`
    /// (quspline.cpp:70): fit each segment to the points that fall in it,
    /// interpolating the segment edges so neighbouring pieces meet, and each
    /// piece taking a quadratic limited to `degree`.
    pub fn fit_points(
        xstarts: &[i32],
        segcount: i32,
        xpts: &[i32],
        ypts: &[i32],
        pointcount: i32,
        degree: i32,
    ) -> Self {
        use crate::ccstruct::quadlsq::Qlsq;
        let segcount = segcount as usize;
        let mut xcoords: Vec<i32> = Vec::with_capacity(segcount + 1);
        xcoords.extend_from_slice(&xstarts[0..=segcount]);
        let mut ptcounts: Vec<i32> = vec![0; segcount + 1];
        let mut quadratics: Vec<QuadCoeffs> = Vec::with_capacity(segcount);
        // Distribute the points over the segments.
        ptcounts[0] = 0;
        let mut segment = 0usize;
        for &x in xpts.iter().take(pointcount as usize) {
            while segment < segcount && x >= xstarts[segment] {
                segment += 1;
                ptcounts[segment] = ptcounts[segment - 1];
            }
            ptcounts[segment] += 1;
        }
        while segment < segcount {
            segment += 1;
            ptcounts[segment] = ptcounts[segment - 1];
        }
        // The C++ interpolates the segment-edge y with **integer** arithmetic
        // (`ypts[i-1] + dy * dx / dx`), truncating the slope term before it
        // reaches QLSQ. A floating-point interpolation shifts the fitted
        // baseline by up to a pixel on short rows.
        let interp = |xpts: &[i32], ypts: &[i32], edge: i32, index: usize| -> f64 {
            let dy = ypts[index] - ypts[index - 1];
            let dx = xpts[index] - xpts[index - 1];
            f64::from(ypts[index - 1] + dy * (edge - xpts[index - 1]) / dx)
        };
        for segment in 0..segcount {
            let mut qlsq = Qlsq::new();
            let mut pointindex = ptcounts[segment] as usize;
            // The first blob: interpolate to the segment's left edge.
            if pointindex > 0
                && xpts[pointindex] != xpts[pointindex - 1]
                && xpts[pointindex] != xstarts[segment]
            {
                qlsq.add(
                    f64::from(xstarts[segment]),
                    interp(xpts, ypts, xstarts[segment], pointindex),
                );
            }
            while pointindex < ptcounts[segment + 1] as usize {
                qlsq.add(f64::from(xpts[pointindex]), f64::from(ypts[pointindex]));
                pointindex += 1;
            }
            if pointindex > 0
                && pointindex < pointcount as usize
                && xpts[pointindex] != xstarts[segment + 1]
            {
                qlsq.add(
                    f64::from(xstarts[segment + 1]),
                    interp(xpts, ypts, xstarts[segment + 1], pointindex),
                );
            }
            qlsq.fit(degree);
            quadratics.push(QuadCoeffs::new(
                qlsq.get_a(),
                qlsq.get_b() as f32,
                qlsq.get_c() as f32,
            ));
        }
        Qspline {
            segments: segcount as i32,
            xcoords,
            quadratics,
        }
    }

    /// `QSPLINE::spline_index` (quspline.cpp:218): the largest boundary not
    /// greater than x.
    fn spline_index(&self, x: f64) -> i32 {
        let (mut bottom, mut top) = (0i32, self.segments);
        while top - bottom > 1 {
            let index = (top + bottom) / 2;
            if x >= f64::from(self.xcoords[index as usize]) {
                bottom = index;
            } else {
                top = index;
            }
        }
        bottom
    }

    /// `QSPLINE::y` (quspline.cpp:203): the value at x.
    pub fn y(&self, x: f64) -> f64 {
        let index = self.spline_index(x);
        f64::from(self.quadratics[index as usize].y(x as f32))
    }

    /// `QSPLINE::step` (quspline.cpp:180): the total of the step functions
    /// between the two coordinates, i.e. the sum of the discontinuities the
    /// pieces have at their joins in that range.
    pub fn step(&self, x1: f64, x2: f64) -> f64 {
        let mut index1 = self.spline_index(x1);
        let index2 = self.spline_index(x2);
        let mut total = 0.0;
        while index1 < index2 {
            let join = self.xcoords[index1 as usize + 1];
            total += f64::from(self.quadratics[index1 as usize + 1].y(join as f32));
            total -= f64::from(self.quadratics[index1 as usize].y(join as f32));
            index1 += 1;
        }
        total
    }

    /// `QSPLINE::move` (quspline.cpp:244): shift the whole spline by the vector.
    pub fn move_by(&mut self, vec: (i32, i32)) {
        for x in self.xcoords.iter_mut() {
            *x += vec.0;
        }
        for quad in self.quadratics.iter_mut() {
            quad.move_by(vec.0, vec.1);
        }
    }

    /// `QSPLINE::overlap` (quspline.cpp:264): true when the other spline
    /// covers this one's extent to within the given fraction.
    pub fn overlaps(&self, other: &Qspline, fraction: f64) -> bool {
        let left_limit = self.xcoords[1];
        let right_limit = self.xcoords[self.segments as usize - 1];
        let span = f64::from(right_limit - left_limit) * fraction;
        !(other.segments < 3
            || f64::from(other.xcoords[1]) > f64::from(left_limit) + span
            || f64::from(other.xcoords[other.segments as usize - 1])
                < f64::from(right_limit) - span)
    }

    /// `QSPLINE::extrapolate` (quspline.cpp:284): extend the spline linearly
    /// with the given gradient out to the new edges, adding a piece at each end
    /// that needs it.
    pub fn extrapolate(&mut self, gradient: f64, xmin: i32, xmax: i32) {
        let increment = i32::from(xmin < self.xcoords[0])
            + i32::from(xmax > self.xcoords[self.segments as usize]);
        if increment == 0 {
            return;
        }
        let mut xstarts: Vec<i32> = vec![0; self.segments as usize + 1 + increment as usize];
        let mut quads: Vec<QuadCoeffs> =
            vec![QuadCoeffs::default(); self.segments as usize + increment as usize];
        let mut dest_segment = 0usize;
        if xmin < self.xcoords[0] {
            xstarts[0] = xmin;
            quads[0] = QuadCoeffs::new(0.0, gradient as f32, 0.0);
            quads[0].c = (self.y(f64::from(self.xcoords[0]))
                - f64::from(quads[0].b) * f64::from(self.xcoords[0]))
                as f32;
            dest_segment = 1;
        }
        for segment in 0..self.segments as usize {
            xstarts[dest_segment] = self.xcoords[segment];
            quads[dest_segment] = self.quadratics[segment];
            dest_segment += 1;
        }
        xstarts[dest_segment] = self.xcoords[self.segments as usize];
        if xmax > self.xcoords[self.segments as usize] {
            quads[dest_segment] = QuadCoeffs::new(0.0, gradient as f32, 0.0);
            quads[dest_segment].c = (self.y(f64::from(self.xcoords[self.segments as usize]))
                - f64::from(quads[dest_segment].b)
                    * f64::from(self.xcoords[self.segments as usize]))
                as f32;
            dest_segment += 1;
            xstarts[dest_segment] = xmax + 1;
        }
        self.segments = dest_segment as i32;
        self.xcoords = xstarts;
        self.quadratics = quads;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_piece_evaluates_its_quadratic() {
        // y = 2x² + 3x + 1 at x = 2 is 15.
        let s = Qspline::from_parts(1, &[0, 10], &[2.0, 3.0, 1.0]);
        assert_eq!(s.segments(), 1);
        assert!((s.y(2.0) - 15.0).abs() < 1e-4);
        assert_eq!(s.xcoords(), &[0, 10]);
    }

    #[test]
    fn two_pieces_join_at_their_boundary() {
        // Piece 0 is flat at 5, piece 1 climbs.
        let s = Qspline::from_parts(2, &[0, 10, 20], &[0.0, 0.0, 5.0, 0.0, 1.0, 5.0]);
        assert!((s.y(5.0) - 5.0).abs() < 1e-4, "left piece");
        assert!((s.y(15.0) - 20.0).abs() < 1e-4, "right piece");
        // The pieces disagree at the boundary, so there is a step there.
        let step = s.step(0.0, 20.0);
        assert!(!(-1e-6..=1e-6).contains(&step), "a step at the join");
    }

    #[test]
    fn moving_the_spline_shifts_it() {
        let mut s = Qspline::from_parts(1, &[0, 10], &[1.0, 0.0, 0.0]);
        // y = x², so y(3) = 9.
        assert!((s.y(3.0) - 9.0).abs() < 1e-4);
        s.move_by((2, 5));
        // Now y(-2 + 2 + 3) shifted: the piece moved right 2 and up 5, so the
        // value at 5 is the old value at 3 plus 5.
        assert!((s.y(5.0) - 14.0).abs() < 1e-3);
        assert_eq!(s.xcoords(), &[2, 12]);
    }

    #[test]
    fn fit_points_truncates_the_segment_edge_interpolation() {
        // C++ interpolates the edge y with integer arithmetic. The edge at
        // x=3 between (0,0) and (10,5) is 5*3/10 = 1 (not 1.5), so the first
        // degree-1 piece through (0,0),(3,1) has slope 1/3.
        let s = Qspline::fit_points(&[0, 3, 11], 2, &[0, 10], &[0, 5], 2, 1);
        assert!(
            (s.y(2.5) - 2.5 / 3.0).abs() < 1e-5,
            "integer edge y: {}",
            s.y(2.5)
        );
    }

    #[test]
    fn extrapolation_adds_pieces_at_the_ends() {
        let mut s = Qspline::from_parts(1, &[10, 20], &[0.0, 1.0, 0.0]);
        assert!((s.y(15.0) - 15.0).abs() < 1e-4);
        s.extrapolate(1.0, 0, 30);
        assert_eq!(s.segments(), 3, "a piece was added at each end");
        // The left piece starts at the new edge and holds the gradient.
        assert_eq!(s.xcoords()[0], 0);
        assert!(
            (s.y(5.0) - 5.0).abs() < 1e-3,
            "linear extension on the left"
        );
    }

    #[test]
    fn overlap_compares_the_extents() {
        // The C++ rejects an overlap when the other spline has fewer than three
        // segments, so both sides here have three.
        let wide = Qspline::from_parts(3, &[0, 10, 20, 30], &[0.0; 9]);
        let inner = Qspline::from_parts(3, &[10, 15, 20, 25], &[0.0; 9]);
        // wide's own inner boundaries span 10..20, so half of that is 5 and the
        // inner spline reaches 15 and 20, which covers it.
        assert!(
            wide.overlaps(&inner, 0.5),
            "the wide spline covers the inner"
        );
        let tiny = Qspline::from_parts(3, &[12, 13, 14, 15], &[0.0; 9]);
        assert!(
            !wide.overlaps(&tiny, 0.1),
            "a tiny spline is not an overlap"
        );
    }
}
