// Port of ccutil/genericheap.h — the hole-pushing binary heap used by the
// recode beam search. C++ orders by `Pair::operator<` (KDPairInc: key <
// key), keeps a MIN-heap, and Push/Pop/Reshuffle move a "hole" via SiftUp/
// SiftDown. Semantics reproduced exactly, including PopWorst/IndexOfWorst
// (linear scan of the last level's left-to-right ordering).
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

/// KDPairInc-like ordering: compare by key only.
pub trait HeapPair: Clone {
    fn heap_less(&self, other: &Self) -> bool;
}

#[derive(Clone, Debug)]
pub struct GenericHeap<P: HeapPair> {
    heap: Vec<P>,
}

impl<P: HeapPair> Default for GenericHeap<P> {
    fn default() -> Self {
        GenericHeap { heap: Vec::new() }
    }
}

impl<P: HeapPair> GenericHeap<P> {
    pub fn size(&self) -> usize {
        self.heap.len()
    }
    pub fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }
    pub fn clear(&mut self) {
        self.heap.clear();
    }
    /// `heap()` accessor — C++ code iterates and mutates entries in place.
    pub fn heap_mut(&mut self) -> &mut Vec<P> {
        &mut self.heap
    }
    pub fn heap(&self) -> &Vec<P> {
        &self.heap
    }
    #[inline]
    pub fn get(&self, index: usize) -> &P {
        &self.heap[index]
    }
    /// `PeekTop` — the minimum key.
    pub fn peek_top(&self) -> &P {
        &self.heap[0]
    }

    #[inline]
    fn parent_node(index: usize) -> usize {
        // C++ `(index + 1) / 2 - 1` (only ever called for index > 0).
        index.div_ceil(2) - 1
    }
    #[inline]
    fn left_child(index: usize) -> usize {
        index * 2 + 1
    }

    /// SiftUp: hole at hole_index moves up while `pair < heap[parent]`.
    fn sift_up(&mut self, mut hole_index: usize, pair: &P) -> usize {
        while hole_index > 0 {
            let parent = Self::parent_node(hole_index);
            if pair.heap_less(&self.heap[parent]) {
                let moved = self.heap[parent].clone();
                self.heap[hole_index] = moved;
                hole_index = parent;
            } else {
                break;
            }
        }
        hole_index
    }

    /// SiftDown: hole moves down, taking the smaller child.
    fn sift_down(&mut self, mut hole_index: usize, pair: &P) -> usize {
        let heap_size = self.heap.len();
        loop {
            let mut child = Self::left_child(hole_index);
            if child >= heap_size {
                break;
            }
            if child + 1 < heap_size && self.heap[child + 1].heap_less(&self.heap[child]) {
                child += 1;
            }
            if self.heap[child].heap_less(pair) {
                let moved = self.heap[child].clone();
                self.heap[hole_index] = moved;
                hole_index = child;
            } else {
                break;
            }
        }
        hole_index
    }

    /// `Push` — C++ appends the copy then sifts the hole up.
    pub fn push(&mut self, entry: &P) {
        let hole_index = self.heap.len();
        self.heap.push(entry.clone());
        let dest = self.sift_up(hole_index, entry);
        self.heap[dest] = entry.clone();
    }

    /// `Pop` — removes the min (top), sifting the last element down.
    pub fn pop(&mut self) -> Option<P> {
        let new_size = self.heap.len().checked_sub(1)?;
        let top = self.heap[0].clone();
        if new_size > 0 {
            let hole_pair = self.heap[new_size].clone();
            self.heap.truncate(new_size);
            let dest = self.sift_down(0, &hole_pair);
            self.heap[dest] = hole_pair;
        } else {
            self.heap.truncate(new_size);
        }
        Some(top)
    }

    /// `IndexOfWorst` — worst is the max among the leaf-most candidates;
    /// C++ scans backward from the last index to the parent of the last.
    fn index_of_worst(&self) -> usize {
        let heap_size = self.heap.len();
        debug_assert!(heap_size > 0);
        let mut worst_index = heap_size - 1;
        let end_parent = Self::parent_node(worst_index);
        let mut i = worst_index as i64 - 1;
        while i > end_parent as i64 {
            if self.heap[worst_index].heap_less(&self.heap[i as usize]) {
                worst_index = i as usize;
            }
            i -= 1;
        }
        worst_index
    }

    /// `PopWorst` — removes the maximum (min-heap's worst), sifting up.
    pub fn pop_worst(&mut self) -> Option<P> {
        let worst_index = self.index_of_worst();
        let worst = self.heap[worst_index].clone();
        let heap_size = self.heap.len() - 1;
        if heap_size > 0 {
            let hole_pair = self.heap[heap_size].clone();
            let dest = self.sift_up(worst_index, &hole_pair);
            self.heap[dest] = hole_pair;
        }
        self.heap.truncate(heap_size);
        Some(worst)
    }

    /// `Reshuffle(&pair)` — C++ takes the address delta into the vector; we
    /// use the index instead. SiftDown then SiftUp from that hole.
    pub fn reshuffle(&mut self, index: usize) {
        let hole_pair = self.heap[index].clone();
        let mut idx = self.sift_down(index, &hole_pair);
        idx = self.sift_up(idx, &hole_pair);
        self.heap[idx] = hole_pair;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Pair(f64, i32);
    impl HeapPair for Pair {
        fn heap_less(&self, other: &Self) -> bool {
            self.0 < other.0
        }
    }

    #[test]
    fn heap_orders_by_key_ascending() {
        let mut h = GenericHeap::default();
        for (k, d) in [(3.0, 3), (1.0, 1), (2.0, 2), (0.5, 0)] {
            h.push(&Pair(k, d));
        }
        assert_eq!(h.peek_top().1, 0);
        let popped: Vec<i32> = std::iter::from_fn(|| h.pop()).map(|p| p.1).collect();
        assert_eq!(popped, vec![0, 1, 2, 3]);
    }

    #[test]
    fn pop_worst_removes_max() {
        let mut h = GenericHeap::default();
        for k in [5.0, 1.0, 4.0, 2.0, 3.0] {
            h.push(&Pair(k, k as i32));
        }
        let w = h.pop_worst().unwrap();
        assert_eq!(w.0, 5.0);
        assert_eq!(h.size(), 4);
        assert_eq!(h.peek_top().0, 1.0);
    }

    #[test]
    fn reshuffle_fixes_updated_key() {
        let mut h = GenericHeap::default();
        for k in [1.0, 2.0, 3.0, 4.0] {
            h.push(&Pair(k, k as i32));
        }
        // degrade the top key to the worst value, then reshuffle
        h.heap_mut()[0] = Pair(9.0, 9);
        h.reshuffle(0);
        assert_eq!(h.peek_top().0, 2.0);
        let sorted: Vec<f64> = std::iter::from_fn(|| h.pop()).map(|p| p.0).collect();
        assert_eq!(sorted, vec![2.0, 3.0, 4.0, 9.0]);
    }

    #[test]
    fn matches_cpp_heap_shape() {
        // Same push order as the UpdateHeapIfMatched path uses: duplicates
        // updated via reshuffle must keep heap property.
        let mut h = GenericHeap::default();
        for k in [2.0, 8.0, 5.0, 3.0, 7.0, 1.0] {
            h.push(&Pair(k, 0));
        }
        assert_eq!(h.size(), 6);
        // exhaustive sorted extraction
        let v: Vec<f64> = std::iter::from_fn(|| h.pop()).map(|p| p.0).collect();
        assert_eq!(v, vec![1.0, 2.0, 3.0, 5.0, 7.0, 8.0]);
    }

    // ---------------------------------------------------------------------
    // Upstream `unittest/heap_test.cc` (`HeapTest`), ported. The C++'s
    // `IntKDPair` is this module's `Pair`; `DoublePtr` has no port equivalent
    // (its `RevalueTest` exists only to test `DoublePtr`, which the port
    // replaces with plain indices), so `Reshuffle` is covered directly.
    // ---------------------------------------------------------------------

    const TEST_DATA: [i32; 10] = [8, 1, 2, -4, 7, 9, 65536, 4, 9, 0];

    /// The C++'s `IntKDPair` orders on an integer key, so the port's `Pair`
    /// carries the key in its `f64` slot to reuse `heap_less`.
    fn int_pair(key: i32, data: i32) -> Pair {
        Pair(f64::from(key), data)
    }

    fn push_test_data(h: &mut GenericHeap<Pair>) -> Vec<Pair> {
        let mut v = Vec::new();
        for (i, &key) in TEST_DATA.iter().enumerate() {
            let pair = int_pair(key, i as i32);
            h.push(&pair);
            v.push(pair);
        }
        v
    }

    /// `HeapTest::VerifyHeapVectorMatch` — popping the heap yields the vector's
    /// sorted order, and equal keys may arrive in any order.
    fn verify_heap_vector_match(h: &mut GenericHeap<Pair>, v: &mut [Pair]) {
        assert!(!h.is_empty());
        assert_eq!(h.size(), v.len());
        v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        assert!(v[0].0 < v.last().unwrap().0);
        let mut i = 0usize;
        while i < v.len() {
            assert_eq!(v[i].0, h.peek_top().0);
            if i + 1 < v.len() && v[i + 1].0 == v[i].0 {
                while i + 1 < v.len() && v[i + 1].0 == v[i].0 {
                    h.pop();
                    i += 1;
                    assert!(!h.is_empty());
                    assert_eq!(v[i].0, h.peek_top().0);
                }
            } else {
                // Indices must match when the key is unique.
                assert_eq!(v[i].1, h.peek_top().1);
            }
            assert!(!h.is_empty());
            assert!(h.pop().is_some());
            i += 1;
        }
        assert!(h.is_empty());
    }

    /// `TEST_F(HeapTest, SortTest)`.
    #[test]
    fn upstream_sort_test() {
        let mut h = GenericHeap::default();
        assert!(h.is_empty());
        let mut v = Vec::new();
        assert_eq!(h.size(), v.len());
        v = push_test_data(&mut h);
        verify_heap_vector_match(&mut h, &mut v);
    }

    /// `TEST_F(HeapTest, MixedTest)` — pop some, push more, still sorted.
    #[test]
    fn upstream_mixed_test() {
        let mut h = GenericHeap::default();
        let mut v = push_test_data(&mut h);
        v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        for _ in 0..5 {
            h.pop();
            v.remove(0);
        }
        v.extend(push_test_data(&mut h));
        verify_heap_vector_match(&mut h, &mut v);
    }

    /// `TEST_F(HeapTest, PopWorstTest)` — the worst element is the maximum key,
    /// and the heap still matches the sorted remainder.
    #[test]
    fn upstream_pop_worst_test() {
        let mut h = GenericHeap::default();
        let mut v = push_test_data(&mut h);
        let worst = h.pop_worst().unwrap();
        assert_eq!(worst.0, 65536.0);
        assert_eq!(worst.1, 6);
        v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        v.truncate(v.len() - 1);
        verify_heap_vector_match(&mut h, &mut v);
    }
}
