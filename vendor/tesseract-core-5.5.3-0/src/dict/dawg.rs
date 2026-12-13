// Port of dict/dawg.{h,cpp} — the SquishedDawg bit-packed edge array and
// its runtime queries. The in-memory Trie built from user word/pattern files
// lives in `trie.rs`; the offline wordlist -> dawg builder and its
// Trie -> SquishedDawg reduction are training tooling, not runtime.
//
// File format (read_squished_dawg):
//   i16 magic (=42)   [GenericVector<int16> size-prefixed in C++? No —
//                      SquishedDawg::read_squished_dawg DeSerializes the
//                      fields raw from the TFile, see body below]
//   u32 unicharset_size, u32 num_edges, then num_edges × u64 edge records.
//
// Edge record bit layout (Dawg::init):
//   flag_start_bit  = CeilLog2(unicharset_size)
//   next_node_start = flag_start_bit + NUM_FLAG_BITS(3)
//   letter_mask      = bits below flag_start_bit        (unichar id, shift 0)
//   next_node_mask   = bits from next_node_start up     (node ref)
//   flags            = MARKER(1) | DIRECTION(2) | WERD_END(4) at flag_start_bit
// An empty slot reads exactly next_node_mask (all high bits set, rest 0).
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::serialis::{SerialError, TFile};

pub const K_DAWG_MAGIC_NUMBER: i16 = 42;
pub const NO_EDGE: i64 = -1; // C++: (int64)0xffffffffffffffff

const NUM_FLAG_BITS: u32 = 3;
const MARKER_FLAG: u64 = 1;
const DIRECTION_FLAG: u64 = 2;
const WERD_END_FLAG: u64 = 4;

/// CeilLog2 from dawg.cpp: bit count of n (for n ≥ 1).
#[inline]
fn ceil_log2(n: u32) -> u32 {
    let mut bits = 0;
    let mut v = n;
    while v > 0 {
        v >>= 1;
        bits += 1;
    }
    bits
}

#[derive(Clone, Debug)]
pub struct SquishedDawg {
    edges: Vec<u64>,
    num_edges: u32,
    unicharset_size: i32,
    flag_start_bit: u32,
    next_node_start_bit: u32,
    letter_mask: u64,
    next_node_mask: u64,
    #[allow(dead_code)]
    flags_mask: u64,
    /// Cached num_forward_edges(0) — C++ sets it in Load.
    pub num_forward_edges_in_node0: i64,
    /// Dawg metadata assigned by Dict::LoadLSTM (dawg.h ctor args).
    pub dawg_type: super::runtime::DawgType,
    pub permuter: super::runtime::PermuterType,
    pub lang: String,
}

impl SquishedDawg {
    /// `Dawg::init` mask computation.
    fn init_masks(&mut self, unicharset_size: i32) {
        self.unicharset_size = unicharset_size;
        self.flag_start_bit = ceil_log2(unicharset_size as u32);
        self.next_node_start_bit = self.flag_start_bit + NUM_FLAG_BITS;
        self.letter_mask = !(u64::MAX << self.flag_start_bit);
        self.next_node_mask = u64::MAX << self.next_node_start_bit;
        self.flags_mask = !(self.letter_mask | self.next_node_mask);
    }

    /// `read_squished_dawg(TFile*)` — full C++ validation included.
    pub fn read(fp: &mut TFile) -> Result<Self, SerialError> {
        let magic: i16 = fp.deserialize_int()?;
        if magic != K_DAWG_MAGIC_NUMBER {
            return Err(SerialError::BadLength);
        }
        let unicharset_size: u32 = fp.deserialize_int()?;
        if unicharset_size == 0 || unicharset_size > i32::MAX as u32 {
            return Err(SerialError::BadLength);
        }
        let num_edges: u32 = fp.deserialize_int()?;
        if num_edges == 0 || num_edges > 50_000_000 {
            return Err(SerialError::BadLength);
        }
        if (num_edges as usize) > fp.remaining_bytes() / 8 {
            return Err(SerialError::BadLength);
        }
        let mut dawg = SquishedDawg {
            edges: Vec::with_capacity(num_edges as usize),
            num_edges,
            unicharset_size: 0,
            flag_start_bit: 0,
            next_node_start_bit: 0,
            letter_mask: 0,
            next_node_mask: 0,
            flags_mask: 0,
            num_forward_edges_in_node0: 0,
            // metadata assigned by Dict::LoadLSTM after read
            dawg_type: super::runtime::DawgType::Word,
            permuter: 0,
            lang: String::new(),
        };
        dawg.init_masks(unicharset_size as i32);
        for _ in 0..num_edges {
            dawg.edges.push(fp.deserialize_int::<u64>()?);
        }
        // Validate: skip empty slots; forward runs must terminate, nodes in
        // bounds; backward edges just bounds-checked (mirrors C++).
        let mut i = 0usize;
        while i < num_edges as usize {
            if dawg.edges[i] == dawg.next_node_mask {
                i += 1;
                continue;
            }
            if dawg.forward_edge(i as i64) {
                let mut terminated = false;
                let mut j = i;
                loop {
                    let nj = dawg.next_node_from(dawg.edges[j]) as i64;
                    if nj != 0 && nj >= num_edges as i64 {
                        return Err(SerialError::BadLength);
                    }
                    if dawg.last_edge(j as i64) {
                        terminated = true;
                        i = j; // outer loop advances past the terminator
                        break;
                    }
                    j += 1;
                    if j >= num_edges as usize {
                        break;
                    }
                }
                if !terminated {
                    return Err(SerialError::BadLength);
                }
            } else {
                let next = dawg.next_node_from(dawg.edges[i]) as i64;
                if next != 0 && next >= num_edges as i64 {
                    return Err(SerialError::BadLength);
                }
            }
            i += 1;
        }
        dawg.num_forward_edges_in_node0 = dawg.num_forward_edges(0);
        Ok(dawg)
    }

    /// Crate-internal empty stub for tests (all bit masks zero, no edges).
    #[cfg(test)]
    pub(crate) fn fake_stub(
        ty: super::runtime::DawgType,
        perm: super::runtime::PermuterType,
        lang: &str,
    ) -> Self {
        SquishedDawg {
            edges: Vec::new(),
            num_edges: 0,
            unicharset_size: 0,
            flag_start_bit: 0,
            next_node_start_bit: 0,
            letter_mask: 0,
            next_node_mask: 0,
            flags_mask: 0,
            num_forward_edges_in_node0: 0,
            dawg_type: ty,
            permuter: perm,
            lang: lang.into(),
        }
    }

    pub fn unicharset_size(&self) -> i32 {
        self.unicharset_size
    }
    pub fn num_edges(&self) -> u32 {
        self.num_edges
    }

    // ---- bit accessors (dawg.h inlines) -----------------------------------

    #[inline]
    pub fn next_node_from(&self, edge_rec: u64) -> u64 {
        (edge_rec & self.next_node_mask) >> self.next_node_start_bit
    }
    #[inline]
    pub fn unichar_id_from(&self, edge_rec: u64) -> i32 {
        (edge_rec & self.letter_mask) as i32
    }
    #[inline]
    pub fn end_of_word_from(&self, edge_rec: u64) -> bool {
        edge_rec & (WERD_END_FLAG << self.flag_start_bit) != 0
    }
    #[inline]
    fn direction_is_backward(&self, edge_rec: u64) -> bool {
        edge_rec & (DIRECTION_FLAG << self.flag_start_bit) != 0
    }
    #[inline]
    pub fn edge_occupied(&self, edge_ref: i64) -> bool {
        self.edges[edge_ref as usize] != self.next_node_mask
    }
    #[inline]
    pub fn last_edge(&self, edge_ref: i64) -> bool {
        self.edges[edge_ref as usize] & (MARKER_FLAG << self.flag_start_bit) != 0
    }
    #[inline]
    pub fn forward_edge(&self, edge_ref: i64) -> bool {
        self.edge_occupied(edge_ref) && !self.direction_is_backward(self.edges[edge_ref as usize])
    }

    /// `num_forward_edges(node)`.
    pub fn num_forward_edges(&self, node: i64) -> i64 {
        let mut edge = node;
        let mut num = 0i64;
        if self.forward_edge(edge) {
            loop {
                num += 1;
                if self.last_edge(edge) {
                    break;
                }
                edge += 1;
                if edge >= self.num_edges as i64 {
                    break;
                }
            }
        }
        num
    }

    /// `edge_rec_match` (dawg.h).
    #[inline]
    fn edge_rec_match(
        &self,
        next_node: i64,
        word_end: bool,
        unichar_id: i32,
        curr_next_node: i64,
        curr_word_end: bool,
        curr_unichar_id: i32,
    ) -> bool {
        unichar_id == curr_unichar_id
            && (next_node == NO_EDGE || next_node == curr_next_node)
            && (!word_end || word_end == curr_word_end)
    }

    /// `given_greater_than_edge_rec`.
    fn given_gt_edge_rec(
        &self,
        next_node: i64,
        word_end: bool,
        unichar_id: i32,
        edge_rec: u64,
    ) -> i32 {
        let curr_id = self.unichar_id_from(edge_rec);
        let curr_next = self.next_node_from(edge_rec) as i64;
        let curr_we = self.end_of_word_from(edge_rec);
        if self.edge_rec_match(next_node, word_end, unichar_id, curr_next, curr_we, curr_id) {
            return 0;
        }
        if unichar_id > curr_id {
            return 1;
        }
        if unichar_id == curr_id {
            if next_node > curr_next {
                return 1;
            }
            if next_node == curr_next && word_end && !curr_we {
                return 1;
            }
        }
        -1
    }

    /// `edge_char_of(node, unichar_id, word_end)` — SquishedDawg impl:
    /// binary search inside node 0 (forward edges sorted), linear elsewhere.
    pub fn edge_char_of(&self, node: i64, unichar_id: i32, word_end: bool) -> i64 {
        let mut edge = node;
        if node == 0 {
            let mut start: i64 = 0;
            let mut end = self.num_forward_edges_in_node0 - 1;
            while start <= end {
                edge = (start + end) >> 1;
                let cmp = self.given_gt_edge_rec(
                    NO_EDGE,
                    word_end,
                    unichar_id,
                    self.edges[edge as usize],
                );
                if cmp == 0 {
                    return edge;
                } else if cmp == 1 {
                    start = edge + 1;
                } else {
                    end = edge - 1;
                }
            }
            return NO_EDGE;
        }
        if edge != NO_EDGE && self.edge_occupied(edge) {
            loop {
                let rec = self.edges[edge as usize];
                if self.unichar_id_from(rec) == unichar_id
                    && (!word_end || self.end_of_word_from(rec))
                {
                    return edge;
                }
                if self.last_edge(edge) {
                    break;
                }
                edge += 1;
                if edge >= self.num_edges as i64 {
                    break;
                }
            }
        }
        NO_EDGE
    }

    /// `end_of_word(edge_ref)` — WERD_END flag on the edge record.
    #[inline]
    pub fn end_of_word(&self, edge_ref: i64) -> bool {
        self.end_of_word_from(self.edges[edge_ref as usize])
    }

    /// `unichar_id(edge_ref)` — the edge's letter.
    #[inline]
    pub fn edge_letter(&self, edge_ref: i64) -> i32 {
        self.unichar_id_from(self.edges[edge_ref as usize])
    }

    /// `edge_next_node(edge_ref)` (convenience used by beam/traversal code).
    #[inline]
    pub fn edge_next_node(&self, edge_ref: i64) -> i64 {
        self.next_node_from(self.edges[edge_ref as usize]) as i64
    }

    /// `unichar_ids_from_...` helper: all children (id, next, word_end) of a
    /// node, mirroring `Dawg::unichar_ids_of` semantics for forward edges.
    pub fn children(&self, node: i64) -> Vec<(i32, i64, bool)> {
        let mut out = Vec::new();
        if node == NO_EDGE || !self.edge_occupied(node) {
            return out;
        }
        let mut edge = node;
        loop {
            let rec = self.edges[edge as usize];
            out.push((
                self.unichar_id_from(rec),
                self.next_node_from(rec) as i64,
                self.end_of_word_from(rec),
            ));
            if self.last_edge(edge) {
                break;
            }
            edge += 1;
            if edge >= self.num_edges as i64 {
                break;
            }
        }
        out
    }
}

/// The two `Dawg` implementations the dictionary can hold: a loaded
/// `SquishedDawg` from the traineddata and an in-memory `Trie` built from a
/// user word/pattern list. The C++ stores both behind `Dawg*`; the enum
/// keeps the same dispatch without dynamic allocation.
#[derive(Clone, Debug)]
pub enum Dawg {
    Squished(SquishedDawg),
    Trie(super::trie::Trie),
}

impl Dawg {
    pub fn dawg_type(&self) -> super::runtime::DawgType {
        match self {
            Dawg::Squished(d) => d.dawg_type,
            Dawg::Trie(t) => t.dawg_type,
        }
    }

    pub fn permuter(&self) -> super::runtime::PermuterType {
        match self {
            Dawg::Squished(d) => d.permuter,
            Dawg::Trie(t) => t.permuter,
        }
    }

    pub fn lang(&self) -> &str {
        match self {
            Dawg::Squished(d) => &d.lang,
            Dawg::Trie(t) => &t.lang,
        }
    }

    pub fn edge_char_of(&self, node: i64, unichar_id: i32, word_end: bool) -> i64 {
        match self {
            Dawg::Squished(d) => d.edge_char_of(node, unichar_id, word_end),
            Dawg::Trie(t) => t.edge_char_of(node, unichar_id, word_end),
        }
    }

    pub fn edge_next_node(&self, edge_ref: i64) -> i64 {
        match self {
            Dawg::Squished(d) => d.edge_next_node(edge_ref),
            Dawg::Trie(t) => t.edge_next_node(edge_ref),
        }
    }

    pub fn end_of_word(&self, edge_ref: i64) -> bool {
        match self {
            Dawg::Squished(d) => d.end_of_word(edge_ref),
            Dawg::Trie(t) => t.end_of_word(edge_ref),
        }
    }

    pub fn edge_letter(&self, edge_ref: i64) -> i32 {
        match self {
            Dawg::Squished(d) => d.edge_letter(edge_ref),
            Dawg::Trie(t) => t.edge_letter(edge_ref),
        }
    }

    /// `Dawg::unichar_id_to_patterns`: only the pattern Trie has classes.
    pub fn unichar_id_to_patterns(
        &self,
        unichar_id: i32,
        unicharset: &crate::ccutil::unicharset::Unicharset,
        vec: &mut Vec<i32>,
    ) {
        match self {
            Dawg::Squished(_) => {}
            Dawg::Trie(t) => t.unichar_id_to_patterns(unichar_id, unicharset, vec),
        }
    }

    /// `Dawg::pattern_loop_edge`: base Dawg returns `NO_EDGE`.
    pub fn pattern_loop_edge(&self, edge_ref: i64, unichar_id: i32, word_end: bool) -> i64 {
        match self {
            Dawg::Squished(_) => NO_EDGE,
            Dawg::Trie(t) => t.pattern_loop_edge(edge_ref, unichar_id, word_end),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_fake_dawg(usz: u32, edges: &[u64]) -> Vec<u8> {
        let mut raw = Vec::new();
        raw.extend_from_slice(&K_DAWG_MAGIC_NUMBER.to_le_bytes());
        raw.extend_from_slice(&usz.to_le_bytes());
        raw.extend_from_slice(&(edges.len() as u32).to_le_bytes());
        for e in edges {
            raw.extend_from_slice(&e.to_le_bytes());
        }
        raw
    }

    fn masks(usz: u32) -> (u32, u32, u64, u64) {
        let fsb = ceil_log2(usz);
        let nnsb = fsb + 3;
        (fsb, nnsb, !(u64::MAX << fsb), u64::MAX << nnsb)
    }

    /// A 3-node trie: root --a--> n1 --b(end)--> n4 ; root --c(end)--> n5.
    /// usz=4 ⇒ flag_start_bit=3, next_node starts at bit 6.
    #[test]
    fn read_and_query_small_dawg() {
        let usz = 4u32;
        let (fsb, nnsb, lm, nm) = masks(usz);
        assert_eq!((fsb, nnsb), (3, 6));
        let mk = |letter: u64, next: u64, marker: bool, dir_bwd: bool, word_end: bool| -> u64 {
            let mut v = (letter & lm) | (next << nnsb);
            if marker {
                v |= 1 << fsb;
            }
            if dir_bwd {
                v |= 2 << fsb;
            }
            if word_end {
                v |= 4 << fsb;
            }
            v
        };
        // Node refs point at the start index of the target node's own edge
        // run; node 0's run occupies edges 0..1.
        let edges = vec![
            mk(1, 2, false, false, false), // a→n1 (node1 run starts at edge 2)
            mk(3, 5, true, false, true),   // c→n5 (last edge of node0 run, eow)
            mk(2, 4, true, false, true),   // b→n4 (node1's only edge, eow)
            nm,                            // empty: leaf node 4 (word "ab")
            nm,                            // empty slot
            nm,                            // empty: leaf node 5 (word "c")
        ];
        let raw = build_fake_dawg(usz, &edges);
        let mut fp = TFile::open_bytes(raw);
        let d = SquishedDawg::read(&mut fp).unwrap();
        assert_eq!(d.num_forward_edges_in_node0, 2);
        assert_eq!(d.edge_char_of(0, 1, false), 0); // a found
        assert_eq!(d.edge_char_of(0, 3, true), 1); // c with word_end
        assert_eq!(d.edge_char_of(0, 3, false), 1); // c ignores eow when word_end=false
        assert_eq!(d.edge_char_of(0, 2, false), NO_EDGE); // b not at root
        let n1 = d.edge_next_node(d.edge_char_of(0, 1, false));
        assert_eq!(n1, 2);
        assert_eq!(d.edge_char_of(n1, 2, true), 2); // b with eow
        let kids = d.children(n1);
        assert_eq!(kids, vec![(2, 4, true)]);
    }

    #[test]
    fn rejects_bad_magic() {
        let mut raw = build_fake_dawg(4, &[0]);
        raw[0] = 7;
        let mut fp = TFile::open_bytes(raw);
        assert!(SquishedDawg::read(&mut fp).is_err());
    }

    #[test]
    fn rejects_out_of_bounds_next_node() {
        let usz = 4u32;
        let (fsb, _, lm, _) = masks(usz);
        let e = (1u64 & lm) | (99u64 << (fsb + 3)) | (1 << fsb); // next=99, marker
        let raw = build_fake_dawg(usz, &[e]);
        let mut fp = TFile::open_bytes(raw);
        assert!(SquishedDawg::read(&mut fp).is_err());
    }

    #[test]
    fn empty_slot_and_zero_next_ok() {
        let usz = 4u32;
        let (fsb, _, lm, nm) = masks(usz);
        // edge with next_node==0 is legal (leaf pointing at node 0? C++ only
        // bounds-checks nonzero next); plus one empty slot.
        let e = (2u64 & lm) | (1 << fsb) | (4 << fsb); // last, word end, next=0
        let raw = build_fake_dawg(usz, &[e, nm]);
        let mut fp = TFile::open_bytes(raw);
        let d = SquishedDawg::read(&mut fp).unwrap();
        assert_eq!(d.edge_char_of(0, 2, true), 0);
    }
}
