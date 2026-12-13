//! libstdc++'s `std::sort`, transcribed.
//!
//! The C++ sorts its blob lists with `ELIST::sort`, which moves the elements into a
//! vector of pointers and calls `std::sort` on it (elst.h:1031-1059). The comparison it
//! passes, `blob_x_order` (makerow.cpp:2540-2550), returns 0 when two blobs share a
//! rotated left, and `std::sort` is not stable, so the order those ties come out in is
//! the algorithm's, not the input's. The port has to lay them out the same way to build
//! the same rows: the vertical fixture's 176 and 205 bands land in one row or two
//! depending on it, which is the difference between the oracle's twelve lines and the
//! port's thirteen.
//!
//! So this is libstdc++'s introsort transcribed — `__introsort_loop` with its depth
//! limit and median-of-three partitioning, `__final_insertion_sort`, and the
//! `__partial_sort` heap-sort fallback for when the limit runs out. `tests/` pins the
//! result against permutations generated with the real `std::sort`.

/// libstdc++'s `__lg`: `sizeof(n) * 8 - 1 - __builtin_clz(n)`, i.e. `floor(log2(n))`.
fn lg(n: usize) -> usize {
    (usize::BITS - 1 - n.leading_zeros()) as usize
}

/// Replaces `std::sort(first, last, [&](a, b) { return comparator(a, b) < 0; })` — the
/// shape `ELIST::sort` uses, so a strict weak "less" is all it takes.
pub fn sort_by<T, F>(v: &mut [T], mut less: F)
where
    F: FnMut(&T, &T) -> bool,
{
    let last = v.len();
    if last < 2 {
        return;
    }
    let depth_limit = 2 * lg(last);
    introsort_loop(v, 0, last, depth_limit, &mut less);
    final_insertion_sort(v, 0, last, &mut less);
}

fn introsort_loop<T, F>(v: &mut [T], first: usize, mut last: usize, mut depth: usize, less: &mut F)
where
    F: FnMut(&T, &T) -> bool,
{
    while last - first > 16 {
        if depth == 0 {
            // `__partial_sort(first, last, last, comp)`: a full heap sort.
            partial_sort(v, first, last, less);
            return;
        }
        depth -= 1;
        let cut = unguarded_partition_pivot(v, first, last, less);
        introsort_loop(v, cut, last, depth, less);
        last = cut;
    }
}

fn unguarded_partition_pivot<T, F>(v: &mut [T], first: usize, last: usize, less: &mut F) -> usize
where
    F: FnMut(&T, &T) -> bool,
{
    let mid = first + (last - first) / 2;
    move_median_to_first(v, first, first + 1, mid, last - 1, less);
    unguarded_partition(v, first + 1, last, first, less)
}

/// `__move_median_to_first`: median of `(a, b, c)` swapped into `result`.
fn move_median_to_first<T, F>(
    v: &mut [T],
    result: usize,
    a: usize,
    b: usize,
    c: usize,
    less: &mut F,
) where
    F: FnMut(&T, &T) -> bool,
{
    if less(&v[a], &v[b]) {
        if less(&v[b], &v[c]) {
            v.swap(result, b);
        } else if less(&v[a], &v[c]) {
            v.swap(result, c);
        } else {
            v.swap(result, a);
        }
    } else if less(&v[a], &v[c]) {
        v.swap(result, a);
    } else if less(&v[b], &v[c]) {
        v.swap(result, c);
    } else {
        v.swap(result, b);
    }
}

/// `__unguarded_partition` about the element at `pivot` (which stays put: the two
/// cursors start past it and never come back to it).
fn unguarded_partition<T, F>(
    v: &mut [T],
    mut first: usize,
    mut last: usize,
    pivot: usize,
    less: &mut F,
) -> usize
where
    F: FnMut(&T, &T) -> bool,
{
    loop {
        while less(&v[first], &v[pivot]) {
            first += 1;
        }
        last -= 1;
        while less(&v[pivot], &v[last]) {
            last -= 1;
        }
        if !(first < last) {
            return first;
        }
        v.swap(first, last);
        first += 1;
    }
}

fn final_insertion_sort<T, F>(v: &mut [T], first: usize, last: usize, less: &mut F)
where
    F: FnMut(&T, &T) -> bool,
{
    if last - first > 16 {
        insertion_sort(v, first, first + 16, less);
        for i in first + 16..last {
            unguarded_linear_insert(v, i, less);
        }
    } else {
        insertion_sort(v, first, last, less);
    }
}

/// `__insertion_sort`: the guarded form — the first element of the range is the sentinel.
fn insertion_sort<T, F>(v: &mut [T], first: usize, last: usize, less: &mut F)
where
    F: FnMut(&T, &T) -> bool,
{
    for i in first + 1..last {
        if less(&v[i], &v[first]) {
            // `val = move(*i); move_backward(first, i, i + 1); *first = move(val)`
            v[first..=i].rotate_right(1);
        } else {
            unguarded_linear_insert(v, i, less);
        }
    }
}

/// `__unguarded_linear_insert`: bubble the element at `i` left while it is less than its
/// predecessor. (`--next` never runs off the front: the guarded pass left a sentinel.)
fn unguarded_linear_insert<T, F>(v: &mut [T], mut i: usize, less: &mut F)
where
    F: FnMut(&T, &T) -> bool,
{
    while i > 0 && less(&v[i], &v[i - 1]) {
        v.swap(i, i - 1);
        i -= 1;
    }
}

/// `__partial_sort(first, last, last, comp)`: `__make_heap` then `__sort_heap`.
fn partial_sort<T, F>(v: &mut [T], first: usize, last: usize, less: &mut F)
where
    F: FnMut(&T, &T) -> bool,
{
    let len = last - first;
    if len < 2 {
        return;
    }
    make_heap(v, first, len, less);
    let mut last = last;
    while last - first > 1 {
        last -= 1;
        pop_heap(v, first, last, less);
    }
}

fn make_heap<T, F>(v: &mut [T], first: usize, len: usize, less: &mut F)
where
    F: FnMut(&T, &T) -> bool,
{
    let mut parent = (len - 2) / 2;
    loop {
        adjust_heap(v, first, parent, len, less);
        if parent == 0 {
            return;
        }
        parent -= 1;
    }
}

/// `__adjust_heap`, shuffling values down the hole and then pushing `value` back up.
fn adjust_heap<T, F>(v: &mut [T], first: usize, hole: usize, len: usize, less: &mut F)
where
    F: FnMut(&T, &T) -> bool,
{
    let top = hole;
    let mut hole = hole;
    let mut second = hole;
    while second < (len - 1) / 2 {
        second = 2 * (second + 1);
        if less(&v[first + second], &v[first + second - 1]) {
            second -= 1;
        }
        v.swap(first + hole, first + second);
        hole = second;
    }
    if len % 2 == 0 && second == (len - 2) / 2 {
        second = 2 * (second + 1);
        v.swap(first + hole, first + second - 1);
        hole = second - 1;
    }
    // `__push_heap(first, hole, top, move(value))` — with the value already in place this
    // is the same sift-up the swaps above perform.
    while hole > top {
        let parent = (hole - 1) / 2;
        if !less(&v[first + parent], &v[first + hole]) {
            break;
        }
        v.swap(first + hole, first + parent);
        hole = parent;
    }
}

/// `__pop_heap`: move the root to the end and sift the old last element down.
fn pop_heap<T, F>(v: &mut [T], first: usize, last: usize, less: &mut F)
where
    F: FnMut(&T, &T) -> bool,
{
    // libstdc++ `__sort_heap` decrements `last` and then calls
    // `__pop_heap(first, last, last)`: the root moves to `*last` and the heap
    // that remains is `[first, last)`. The caller has already decremented, so
    // the result slot is `last` itself; using `last - 1` here left a heap of
    // length 0 on the final step, whose `len - 1` wrapped and indexed past the
    // slice.
    v.swap(first, last);
    adjust_heap(v, first, 0, last - first, less);
}

#[cfg(test)]
mod heap_tests {
    #[test]
    fn heap_fallback_sorts_every_length() {
        let mut seed = 12345u64;
        for len in 0..200usize {
            let mut v: Vec<i32> = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    ((seed >> 33) % 50) as i32
                })
                .collect();
            let mut want = v.clone();
            want.sort();
            super::partial_sort(&mut v, 0, len, &mut |a: &i32, b: &i32| a < b);
            assert_eq!(v, want, "len {len}");
        }
    }
}
