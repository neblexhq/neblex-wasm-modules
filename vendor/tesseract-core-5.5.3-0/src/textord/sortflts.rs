//! Port of textord/sortflts.{h,cpp} — the small list the baseline segmentation
//! keeps a sliding median window in.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

/// `SORTED_FLOATS` (sortflts.h:44) — a list of values kept in increasing
/// order, each tagged with the key it came from. The C++ keeps a sorted linked
/// list and reaches entries by position; the port keeps a vector of
/// (value, key) pairs in the same order.
#[derive(Clone, Debug, Default)]
pub struct SortedFloats {
    entries: Vec<(f32, i32)>,
}

impl SortedFloats {
    pub fn new() -> Self {
        SortedFloats::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `SORTED_FLOATS::add` (sortflts.cpp:28): insert the sample before the
    /// first entry that is not smaller than it.
    pub fn add(&mut self, value: f32, key: i32) {
        let pos = self
            .entries
            .iter()
            .position(|&(entry, _)| entry >= value)
            .unwrap_or(self.entries.len());
        self.entries.insert(pos, (value, key));
    }

    /// `SORTED_FLOATS::remove` (sortflts.cpp:51): drop the entry with the key.
    pub fn remove(&mut self, key: i32) {
        if let Some(pos) = self.entries.iter().position(|&(_, k)| k == key) {
            self.entries.remove(pos);
        }
    }

    /// `SORTED_FLOATS::operator[]` (sortflts.cpp:68): the value at the index.
    pub fn get(&self, index: usize) -> f32 {
        self.entries[index].0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_kept_in_increasing_order() {
        let mut sf = SortedFloats::new();
        sf.add(5.0, 0);
        sf.add(1.0, 1);
        sf.add(3.0, 2);
        assert_eq!(sf.len(), 3);
        assert_eq!(sf.get(0), 1.0);
        assert_eq!(sf.get(1), 3.0);
        assert_eq!(sf.get(2), 5.0);
    }

    #[test]
    fn removing_is_by_key() {
        let mut sf = SortedFloats::new();
        sf.add(2.0, 7);
        sf.add(1.0, 8);
        sf.remove(7);
        assert_eq!(sf.len(), 1);
        assert_eq!(sf.get(0), 1.0);
        // Removing a missing key is harmless.
        sf.remove(99);
        assert_eq!(sf.len(), 1);
    }
}
