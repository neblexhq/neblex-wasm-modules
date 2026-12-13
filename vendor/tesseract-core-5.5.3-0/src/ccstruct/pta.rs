//! Port of the leptonica `Pta` primitives the PAGE renderer builds its
//! polygons from — `ptabasic.c` (`ptaCreate`, `ptaAddPt`, `ptaRemovePt`,
//! `ptaGetPt`, `ptaGetIPt`, `ptaCopy`), `ptafunc1.c` (`ptaJoin`, `ptaReverse`,
//! `ptaTranspose`, `ptaGetMinMax`) and `ptafunc2.c` (`ptaSort` by x) — plus
//! the polygon helpers `pagerenderer.cpp` defines on top of them.
//!
//! The C++ stores `l_float32` coordinates; every value the renderer inserts
//! comes from an integer bounding box, so the list keeps `f32` for fidelity
//! with `RecalcPolygonline`'s `static_cast<int>` reads and `ptaGetIPt`'s
//! `(l_int32)(x + 0.5)` rounding.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

/// `PTA` (ptabasic.h): a list of points.
#[derive(Clone, Debug, Default)]
pub struct Pta {
    xs: Vec<f32>,
    ys: Vec<f32>,
}

impl Pta {
    /// `ptaCreate(0)` (ptabasic.c:114).
    pub fn new() -> Self {
        Pta::default()
    }

    /// `ptaCopy` (ptabasic.c:213).
    pub fn copy(&self) -> Pta {
        self.clone()
    }

    /// `ptaGetCount` (ptabasic.c).
    pub fn count(&self) -> usize {
        self.xs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.xs.is_empty()
    }

    /// `ptaAddPt` (ptabasic.c:328).
    pub fn add(&mut self, x: f32, y: f32) {
        self.xs.push(x);
        self.ys.push(y);
    }

    /// `ptaAddPt` with the integer coordinates the renderer passes.
    pub fn add_i(&mut self, x: i32, y: i32) {
        self.add(x as f32, y as f32);
    }

    /// `ptaGetPt` (ptabasic.c:499).
    pub fn get(&self, i: usize) -> Option<(f32, f32)> {
        Some((*self.xs.get(i)?, *self.ys.get(i)?))
    }

    /// `ptaGetIPt` (ptabasic.c:527): the float point rounded by `+0.5` and
    /// truncated toward zero.
    pub fn get_i(&self, i: usize) -> Option<(i32, i32)> {
        let (x, y) = self.get(i)?;
        Some(((x + 0.5) as i32, (y + 0.5) as i32))
    }

    /// `ptaGetIPt` with the C++'s out-of-range behaviour: the indices are left
    /// untouched, so callers see their previous values. Returns `None` there.
    pub fn get_i_or(&self, i: usize, fallback: (i32, i32)) -> (i32, i32) {
        self.get_i(i).unwrap_or(fallback)
    }

    /// `ptaRemovePt` (ptabasic.c:447): drop the point and close the gap.
    pub fn remove(&mut self, i: usize) {
        if i < self.xs.len() {
            self.xs.remove(i);
            self.ys.remove(i);
        }
    }

    /// `ptaSetPt`'s y half, which the smoothing writes back in place.
    pub fn set_y(&mut self, i: usize, y: i32) {
        if let Some(slot) = self.ys.get_mut(i) {
            *slot = y as f32;
        }
    }

    /// `ptaGetMinMax` (ptafunc1.c:887). An empty list reports the C++'s
    /// `-1.0` defaults.
    pub fn min_max(&self) -> (f32, f32, f32, f32) {
        if self.xs.is_empty() {
            return (-1.0, -1.0, -1.0, -1.0);
        }
        let mut xmin = f32::INFINITY;
        let mut ymin = f32::INFINITY;
        let mut xmax = f32::NEG_INFINITY;
        let mut ymax = f32::NEG_INFINITY;
        for (&x, &y) in self.xs.iter().zip(&self.ys) {
            xmin = xmin.min(x);
            ymin = ymin.min(y);
            xmax = xmax.max(x);
            ymax = ymax.max(y);
        }
        (xmin, ymin, xmax, ymax)
    }

    /// `ptaJoin` (ptafunc1.c:166) with `istart = 0, iend = -1`: append all of
    /// `src`.
    pub fn join(&mut self, src: &Pta) {
        self.xs.extend_from_slice(&src.xs);
        self.ys.extend_from_slice(&src.ys);
    }

    /// `ptaReverse` (ptafunc1.c:252): a new list in reverse order. `type` 1
    /// (the integer read) is what the renderer asks for; both branches copy
    /// the same stored values here.
    pub fn reversed(&self) -> Pta {
        Pta {
            xs: self.xs.iter().rev().copied().collect(),
            ys: self.ys.iter().rev().copied().collect(),
        }
    }

    /// `ptaTranspose` (ptafunc1.c:286): swap x and y in a new list.
    pub fn transposed(&self) -> Pta {
        Pta {
            xs: self.ys.clone(),
            ys: self.xs.clone(),
        }
    }

    /// `ptaSort(pts, L_SORT_BY_X, L_SORT_INCREASING, nullptr)`
    /// (ptafunc2.c:97) — a stable sort by x.
    pub fn sorted_by_x(&self) -> Pta {
        let mut order: Vec<usize> = (0..self.count()).collect();
        order.sort_by(|&a, &b| {
            self.xs[a]
                .partial_cmp(&self.xs[b])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Pta {
            xs: order.iter().map(|&i| self.xs[i]).collect(),
            ys: order.iter().map(|&i| self.ys[i]).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a list from integer points, as the renderer does.
    fn pta(points: &[(i32, i32)]) -> Pta {
        let mut p = Pta::new();
        for &(x, y) in points {
            p.add_i(x, y);
        }
        p
    }

    fn points(p: &Pta) -> Vec<(f32, f32)> {
        (0..p.count()).map(|i| p.get(i).unwrap()).collect()
    }

    #[test]
    fn add_and_get_round_trip() {
        let p = pta(&[(1, 2), (3, 4)]);
        assert_eq!(p.count(), 2);
        assert!(!p.is_empty());
        assert_eq!(p.get(0), Some((1.0, 2.0)));
        assert_eq!(p.get(1), Some((3.0, 4.0)));
        assert_eq!(p.get(2), None, "out of range reads as None");
    }

    /// `ptaGetIPt` (ptabasic.c:527) rounds with `+0.5` then truncates toward
    /// zero — a C cast, so a negative sum below zero rounds *up* to zero.
    #[test]
    fn get_i_rounds_like_pta_get_ipt() {
        let mut p = Pta::new();
        p.add(1.4, 1.5);
        p.add(-1.4, -1.5);
        p.add(2.5, 0.5);
        assert_eq!(p.get_i(0), Some((1, 2)));
        // -1.4 + 0.5 = -0.9, which truncates toward zero to 0 (not -1).
        assert_eq!(p.get_i(1), Some((0, -1)), "truncation goes toward zero");
        assert_eq!(p.get_i(2), Some((3, 1)));
        assert_eq!(p.get_i(9), None);
        // The renderer's fallback keeps the caller's previous values.
        assert_eq!(p.get_i_or(9, (7, 8)), (7, 8));
        assert_eq!(p.get_i_or(0, (7, 8)), (1, 2));
    }

    /// `ptaRemovePt` closes the gap so later indices shift down.
    #[test]
    fn remove_closes_the_gap() {
        let mut p = pta(&[(1, 1), (2, 2), (3, 3)]);
        p.remove(1);
        assert_eq!(points(&p), vec![(1.0, 1.0), (3.0, 3.0)]);
        // An out-of-range removal is a no-op.
        p.remove(9);
        assert_eq!(p.count(), 2);
    }

    #[test]
    fn set_y_writes_one_coordinate() {
        let mut p = pta(&[(1, 1), (2, 2)]);
        p.set_y(1, 9);
        assert_eq!(points(&p), vec![(1.0, 1.0), (2.0, 9.0)]);
        p.set_y(9, 9); // out of range is ignored
        assert_eq!(p.count(), 2);
    }

    /// `ptaGetMinMax` (ptafunc1.c:887), including the empty-list defaults.
    #[test]
    fn min_max_reports_the_extent() {
        assert_eq!(Pta::new().min_max(), (-1.0, -1.0, -1.0, -1.0));
        let p = pta(&[(5, 9), (1, 3), (7, 4)]);
        assert_eq!(p.min_max(), (1.0, 3.0, 7.0, 9.0));
    }

    #[test]
    fn join_appends_in_order() {
        let mut a = pta(&[(0, 0)]);
        let b = pta(&[(1, 1), (2, 2)]);
        a.join(&b);
        assert_eq!(points(&a), vec![(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)]);
    }

    #[test]
    fn reverse_and_transpose() {
        let p = pta(&[(1, 2), (3, 4)]);
        assert_eq!(points(&p.reversed()), vec![(3.0, 4.0), (1.0, 2.0)]);
        assert_eq!(points(&p.transposed()), vec![(2.0, 1.0), (4.0, 3.0)]);
        // The originals are untouched.
        assert_eq!(points(&p), vec![(1.0, 2.0), (3.0, 4.0)]);
    }

    #[test]
    fn copy_is_independent() {
        let p = pta(&[(1, 2)]);
        let mut c = p.copy();
        c.add_i(9, 9);
        assert_eq!(p.count(), 1);
        assert_eq!(c.count(), 2);
    }

    /// `ptaSort(L_SORT_BY_X, L_SORT_INCREASING)` orders by x and, being stable,
    /// keeps equal-x points in their original order — `SortBaseline` depends
    /// on that when it collapses equal-x runs.
    #[test]
    fn sorted_by_x_is_stable() {
        let p = pta(&[(3, 30), (1, 10), (3, 31), (1, 11)]);
        assert_eq!(
            points(&p.sorted_by_x()),
            vec![(1.0, 10.0), (1.0, 11.0), (3.0, 30.0), (3.0, 31.0)]
        );
    }
}
