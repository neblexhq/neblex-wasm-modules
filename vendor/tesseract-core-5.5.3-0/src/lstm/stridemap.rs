// Port of src/lstm/stridemap.h/.cpp — maps flexible (batch, height, width)
// coordinates to a linear timestep index with per-image strides, so
// different-sized images share one activation array.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

pub const FD_BATCH: usize = 0;
pub const FD_HEIGHT: usize = 1;
pub const FD_WIDTH: usize = 2;
pub const FD_DIMSIZE: usize = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StrideMap {
    shape: [i32; FD_DIMSIZE],
    t_increments: [i32; FD_DIMSIZE],
    heights: Vec<i32>,
    widths: Vec<i32>,
}

impl StrideMap {
    /// `SetStride`: shape = (num_images, max_h, max_w).
    pub fn set_stride(&mut self, h_w_pairs: &[(i32, i32)]) {
        let mut max_height = 0;
        let mut max_width = 0;
        self.heights.clear();
        self.widths.clear();
        for &(height, width) in h_w_pairs {
            self.heights.push(height);
            self.widths.push(width);
            if height > max_height {
                max_height = height;
            }
            if width > max_width {
                max_width = width;
            }
        }
        self.shape[FD_BATCH] = self.heights.len() as i32;
        self.shape[FD_HEIGHT] = max_height;
        self.shape[FD_WIDTH] = max_width;
        self.compute_t_increments();
    }

    fn compute_t_increments(&mut self) {
        self.t_increments[FD_DIMSIZE - 1] = 1;
        for d in (0..FD_DIMSIZE - 1).rev() {
            self.t_increments[d] = self.t_increments[d + 1] * self.shape[d + 1];
        }
    }

    pub fn size(&self, dim: usize) -> i32 {
        self.shape[dim]
    }

    pub fn scale_xy(&mut self, x_factor: i32, y_factor: i32) {
        for h in self.heights.iter_mut() {
            *h /= y_factor;
        }
        for w in self.widths.iter_mut() {
            *w /= x_factor;
        }
        self.shape[FD_HEIGHT] /= y_factor;
        self.shape[FD_WIDTH] /= x_factor;
        self.compute_t_increments();
    }

    pub fn reduce_width_to_1(&mut self) {
        self.widths.iter_mut().for_each(|w| *w = 1);
        self.shape[FD_WIDTH] = 1;
        self.compute_t_increments();
    }

    pub fn transpose_xy(&mut self) {
        self.shape.swap(FD_HEIGHT, FD_WIDTH);
        std::mem::swap(&mut self.heights, &mut self.widths);
        self.compute_t_increments();
    }

    /// `MaxIndexOfDim` for a given batch index (shared by Index).
    fn max_index_of(&self, dim: usize, batch: i32) -> i32 {
        let max_index = self.shape[dim] - 1;
        if dim == FD_BATCH {
            return max_index;
        }
        let arr = if dim == FD_HEIGHT {
            &self.heights
        } else {
            &self.widths
        };
        let b = batch.max(0) as usize;
        if b >= arr.len() || arr[b] > max_index {
            max_index
        } else {
            arr[b] - 1
        }
    }
}

/// `StrideMap::Index` — an (b, y, x) cursor with cached linear index t.
#[derive(Clone, Copy, Debug)]
pub struct Index<'a> {
    map: &'a StrideMap,
    pub t: i32,
    indices: [i32; FD_DIMSIZE],
}

impl<'a> Index<'a> {
    pub fn new(map: &'a StrideMap) -> Self {
        Index {
            map,
            t: 0,
            indices: [0; FD_DIMSIZE],
        }
    }

    /// `Index(map, batch, y, x)`.
    pub fn at(map: &'a StrideMap, batch: i32, y: i32, x: i32) -> Self {
        let mut idx = Index {
            map,
            t: 0,
            indices: [batch, y, x],
        };
        idx.set_t_from_indices();
        idx
    }

    fn set_t_from_indices(&mut self) {
        self.t = 0;
        for d in 0..FD_DIMSIZE {
            self.t += self.indices[d] * self.map.t_increments[d];
        }
    }

    pub fn index(&self, dim: usize) -> i32 {
        self.indices[dim]
    }

    /// `t()` accessor mirroring the C++ method.
    #[inline]
    pub fn t(&self) -> i32 {
        self.t
    }

    pub fn max_index_of_dim(&self, dim: usize) -> i32 {
        self.map.max_index_of(dim, self.indices[FD_BATCH])
    }

    pub fn is_last(&self, dim: usize) -> bool {
        self.max_index_of_dim(dim) == self.indices[dim]
    }

    pub fn is_valid(&self) -> bool {
        self.indices.iter().all(|&i| i >= 0)
            && (0..FD_DIMSIZE).all(|d| self.indices[d] <= self.max_index_of_dim(d))
    }

    /// `AddOffset`: returns validity after the move.
    pub fn add_offset(&mut self, offset: i32, dim: usize) -> bool {
        self.indices[dim] += offset;
        self.set_t_from_indices();
        self.is_valid()
    }

    /// Odometer increment (width fastest). False when the iteration ends.
    pub fn increment(&mut self) -> bool {
        for d in (0..FD_DIMSIZE).rev() {
            if !self.is_last(d) {
                self.t += self.map.t_increments[d];
                self.indices[d] += 1;
                return true;
            }
            self.t -= self.map.t_increments[d] * self.indices[d];
            self.indices[d] = 0;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t_ordering_matches_cpp_layout() {
        // Two images (h,w): (2,3) and (2,2) → shape [2,2,3], increments [6,3,1].
        let mut m = StrideMap::default();
        m.set_stride(&[(2, 3), (2, 2)]);
        assert_eq!(m.size(FD_BATCH), 2);
        assert_eq!(m.size(FD_HEIGHT), 2);
        assert_eq!(m.size(FD_WIDTH), 3);
        let mut it = Index::new(&m);
        let mut seq = Vec::new();
        loop {
            seq.push((
                it.index(FD_BATCH),
                it.index(FD_HEIGHT),
                it.index(FD_WIDTH),
                it.t,
            ));
            if !it.increment() {
                break;
            }
        }
        // batch-major, then height, then width; batch 1's x=2 slots are
        // never visited (that image's width is 2) — the odometer skips t=8,11.
        assert_eq!(seq[0], (0, 0, 0, 0));
        assert_eq!(seq[2], (0, 0, 2, 2));
        assert_eq!(seq[3], (0, 1, 0, 3));
        assert_eq!(seq[6], (1, 0, 0, 6));
        assert_eq!(seq[8], (1, 1, 0, 9));
        assert_eq!(seq.len(), 10);
        // max index per batch differs: batch 1 width max = 1 (w=2)
        let i1 = Index::at(&m, 1, 0, 0);
        assert_eq!(i1.max_index_of_dim(FD_WIDTH), 1);
        let i0 = Index::at(&m, 0, 0, 0);
        assert_eq!(i0.max_index_of_dim(FD_WIDTH), 2);
    }

    #[test]
    fn add_offset_validity() {
        let mut m = StrideMap::default();
        m.set_stride(&[(2, 2)]);
        let mut i = Index::at(&m, 0, 0, 1);
        assert!(!i.add_offset(1, FD_WIDTH)); // x=2 invalid
        assert!(!i.is_valid());
        let mut j = Index::at(&m, 0, 0, 1);
        assert!(j.add_offset(1, FD_HEIGHT)); // y=1 x=1 valid
    }

    #[test]
    fn transforms() {
        let mut m = StrideMap::default();
        m.set_stride(&[(4, 6)]);
        m.scale_xy(2, 2);
        assert_eq!((m.size(FD_HEIGHT), m.size(FD_WIDTH)), (2, 3));
        m.transpose_xy();
        assert_eq!((m.size(FD_HEIGHT), m.size(FD_WIDTH)), (3, 2));
        m.reduce_width_to_1();
        assert_eq!(m.size(FD_WIDTH), 1);
    }

    // ---------------------------------------------------------------------
    // Upstream `unittest/stridemap_test.cc` (`StridemapTest`). The C++ guards
    // both cases behind `INCLUDE_TENSORFLOW` (its `xla::Array2D`), so upstream
    // *skips* them; the observable expectations are still valuable, so they are
    // ported here against plain arrays.
    //
    // The fixture is a batch of four images whose cells hold increasing values:
    // (3,4) from 0, (4,5) from 12, (4,4) from 32, (3,5) from 48.
    // ---------------------------------------------------------------------

    /// (height, width, first value) of the fixture images.
    const ARRAYS: [(i32, i32, i32); 4] = [(3, 4, 0), (4, 5, 12), (4, 4, 32), (3, 5, 48)];

    /// `SetupArray(y, x, start)` — row-major increasing values.
    fn array_value(batch: i32, y: i32, x: i32) -> i32 {
        let (_, w, start) = ARRAYS[batch as usize];
        start + y * w + x
    }

    fn fixture_map() -> StrideMap {
        let mut m = StrideMap::default();
        m.set_stride(&ARRAYS.map(|(h, w, _)| (h, w)));
        m
    }

    /// `TEST_F(StridemapTest, Indexing)` — the iteration walks every cell of
    /// every image exactly once, in order, and the `IsLast`/`AddOffset`
    /// predicates agree with the per-image bounds.
    #[test]
    fn upstream_indexing() {
        let stride_map = fixture_map();
        let mut index = Index::new(&stride_map);
        let mut pos = 0i32;
        loop {
            assert!(index.t() >= pos, "t must not fall behind the visit order");
            assert_eq!(
                array_value(
                    index.index(FD_BATCH),
                    index.index(FD_HEIGHT),
                    index.index(FD_WIDTH)
                ),
                pos
            );
            let b = index.index(FD_BATCH);
            assert_eq!(index.is_last(FD_BATCH), b == ARRAYS.len() as i32 - 1);
            assert_eq!(
                index.is_last(FD_HEIGHT),
                index.index(FD_HEIGHT) == ARRAYS[b as usize].0 - 1
            );
            assert_eq!(
                index.is_last(FD_WIDTH),
                index.index(FD_WIDTH) == ARRAYS[b as usize].1 - 1
            );
            assert!(index.is_valid());
            pos += 1;
            if !index.increment() {
                break;
            }
        }
        assert_eq!(pos, 63, "all four images fully visited");
    }

    /// The bounds predicates the sweep relies on: an offset that leaves the
    /// image is rejected, so callers stop at the edge. The port has no
    /// `InitToLast`/`Decrement` (the upstream `Indexing` case ends with them),
    /// so the last cell is built with `Index::at` instead.
    #[test]
    fn upstream_indexing_offsets_stop_at_the_edge() {
        let stride_map = fixture_map();
        // The very last cell of the fixture: batch 3 (3,5 starting at 48).
        let index = Index::at(&stride_map, 3, 2, 4);
        assert!(index.is_valid());
        assert_eq!(index.index(FD_BATCH), 3);
        assert_eq!(index.index(FD_HEIGHT), 2);
        assert_eq!(index.index(FD_WIDTH), 4);
        assert_eq!(array_value(3, 2, 4), 62, "the 63rd visited value");
        assert!(index.is_last(FD_BATCH) && index.is_last(FD_HEIGHT) && index.is_last(FD_WIDTH));

        let mut copy = index;
        assert!(!copy.add_offset(1, FD_WIDTH), "past the right edge");
        let mut copy = index;
        assert!(!copy.add_offset(1, FD_HEIGHT), "past the bottom edge");
        let mut copy = index;
        assert!(!copy.add_offset(10, FD_WIDTH));
        let mut copy = index;
        assert!(!copy.add_offset(-10, FD_HEIGHT));
        // Stepping back inside the same image stays valid.
        let mut copy = index;
        assert!(copy.add_offset(-1, FD_WIDTH));
        assert_eq!(copy.index(FD_WIDTH), 3);
        // But moving to another *batch* is not necessarily valid: batch 2 is
        // (4, 4), so x = 4 is past its right edge even though it is inside
        // batch 3's (3, 5). The upstream `Indexing` case says the same.
        let mut copy = index;
        assert!(
            !copy.add_offset(-1, FD_BATCH),
            "batch 2 is narrower, so the carried x is out of range"
        );
        let mut copy = index;
        assert!(
            copy.add_offset(-1, FD_HEIGHT),
            "y = 1 is inside every image"
        );
        assert_eq!(copy.index(FD_HEIGHT), 1);
    }

    /// `TEST_F(StridemapTest, Scaling)` — after a scale the iteration visits the
    /// surviving cells in the order the upstream vectors spell out.
    #[test]
    fn upstream_scaling() {
        let stride_map = fixture_map();

        // Scale x by 2, keeping y the same.
        let values_x2: [i32; 28] = [
            0, 1, 4, 5, 8, 9, 12, 13, 17, 18, 22, 23, 27, 28, 32, 33, 36, 37, 40, 41, 44, 45, 48,
            49, 53, 54, 58, 59,
        ];
        let mut test_map = stride_map.clone();
        test_map.scale_xy(2, 1);
        assert_indexed_values(&test_map, &values_x2);

        // Scale y by 2, keeping x the same.
        let values_y2: [i32; 27] = [
            0, 1, 2, 3, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 32, 33, 34, 35, 36, 37, 38, 39, 48,
            49, 50, 51, 52,
        ];
        let mut test_map = stride_map.clone();
        test_map.scale_xy(1, 2);
        assert_indexed_values(&test_map, &values_y2);

        // Scale x and y by 2.
        let values_xy2: [i32; 12] = [0, 1, 12, 13, 17, 18, 32, 33, 36, 37, 48, 49];
        let mut test_map = stride_map.clone();
        test_map.scale_xy(2, 2);
        assert_indexed_values(&test_map, &values_xy2);

        // Reduce width to 1.
        let values_x_to_1: [i32; 14] = [0, 4, 8, 12, 17, 22, 27, 32, 36, 40, 44, 48, 53, 58];
        let mut test_map = stride_map;
        test_map.reduce_width_to_1();
        assert_indexed_values(&test_map, &values_x_to_1);
    }

    /// Iterate `map` and check that each visited cell reads the expected
    /// fixture value, in order.
    fn assert_indexed_values(map: &StrideMap, expected: &[i32]) {
        let mut index = Index::new(map);
        for (pos, &want) in expected.iter().enumerate() {
            assert!(
                index.is_valid(),
                "iteration ended after {pos} of {}",
                expected.len()
            );
            assert_eq!(
                array_value(
                    index.index(FD_BATCH),
                    index.index(FD_HEIGHT),
                    index.index(FD_WIDTH)
                ),
                want,
                "value at pos {pos}"
            );
            if pos + 1 < expected.len() {
                assert!(index.increment(), "iteration stopped early at {pos}");
            }
        }
        assert!(!index.increment(), "iteration produced extra cells");
    }
}
