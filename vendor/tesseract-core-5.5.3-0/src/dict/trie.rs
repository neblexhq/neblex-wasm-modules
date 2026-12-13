// Port of dict/trie.{h,cpp}: the in-memory word/pattern trie that `Dict`
// builds from user word lists and user pattern lists (LoadLSTM).
//
// The C++ stores a compact bit-packed EDGE_RECORD and separate forward /
// backward edge vectors because it also reduces a Trie into a SquishedDawg
// and uses the backward links for that reduction. The LSTM runtime only
// needs the forward queries (`edge_char_of`, `next_node`, `end_of_word`,
// `pattern_loop_edge`), so this port keeps the same node/edge semantics in
// a plain `Vec` and encodes an edge reference as `(node << 32) | index`.
// The observable transition behaviour is identical.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::unicharset::{INVALID_UNICHAR_ID, Unicharset};

use super::runtime::{DawgType, PermuterType};

/// `Dawg::NO_EDGE`.
const NO_EDGE: i64 = -1;

/// One forward edge. `next_node == 0` is the root/leaf sentinel: a word ends
/// here (the C++ "link to node 0").
#[derive(Clone, Debug)]
pub struct TrieEdge {
    pub unichar_id: i32,
    pub next_node: i64,
    pub word_end: bool,
    /// `MARKER_FLAG`: the character may repeat (`\*` in a user pattern).
    pub repeats: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TrieNode {
    pub forward_edges: Vec<TrieEdge>,
}

/// `Trie::RTLReversePolicy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtlReversePolicy {
    DoNoReverse,
    ReverseIfHasRtl,
    ForceReverse,
}

/// `Trie` — a growing word/pattern dictionary.
#[derive(Clone, Debug)]
pub struct Trie {
    pub dawg_type: DawgType,
    pub permuter: PermuterType,
    pub lang: String,
    nodes: Vec<TrieNode>,
    alpha_pattern: i32,
    digit_pattern: i32,
    alphanum_pattern: i32,
    punc_pattern: i32,
    lower_pattern: i32,
    upper_pattern: i32,
    initialized_patterns: bool,
}

impl Trie {
    /// `Trie::Trie(type, lang, perm, unicharset_size, debug_level)`. Node 0
    /// always exists (root and word-end sentinel).
    pub fn new(dawg_type: DawgType, lang: &str, permuter: PermuterType) -> Self {
        Trie {
            dawg_type,
            permuter,
            lang: lang.to_string(),
            nodes: vec![TrieNode::default()],
            alpha_pattern: -1,
            digit_pattern: -1,
            alphanum_pattern: -1,
            punc_pattern: -1,
            lower_pattern: -1,
            upper_pattern: -1,
            initialized_patterns: false,
        }
    }

    pub fn num_nodes(&self) -> usize {
        self.nodes.len()
    }

    #[inline]
    fn make_edge_ref(node: usize, index: usize) -> i64 {
        ((node as i64) << 32) | index as i64
    }

    #[inline]
    fn deref_edge_ref(&self, edge_ref: i64) -> Option<(usize, usize)> {
        if edge_ref == NO_EDGE {
            return None;
        }
        let node = (edge_ref >> 32) as usize;
        let index = (edge_ref & 0xffff_ffff) as usize;
        if node >= self.nodes.len() || index >= self.nodes[node].forward_edges.len() {
            return None;
        }
        Some((node, index))
    }

    fn new_node(&mut self) -> usize {
        self.nodes.push(TrieNode::default());
        self.nodes.len() - 1
    }

    /// First forward edge out of `node` for `unichar_id`. Word-end is a
    /// wildcard when `word_end` is false, matching `edge_rec_match`.
    pub fn edge_char_of(&self, node: i64, unichar_id: i32, word_end: bool) -> i64 {
        if node < 0 || node as usize >= self.nodes.len() {
            return NO_EDGE;
        }
        for (i, edge) in self.nodes[node as usize].forward_edges.iter().enumerate() {
            if edge.unichar_id == unichar_id && (!word_end || edge.word_end) {
                return Self::make_edge_ref(node as usize, i);
            }
        }
        NO_EDGE
    }

    fn find_edge(&self, node: usize, unichar_id: i32) -> Option<usize> {
        self.nodes[node]
            .forward_edges
            .iter()
            .position(|e| e.unichar_id == unichar_id)
    }

    /// `next_node(edge_ref)`.
    pub fn next_node(&self, edge_ref: i64) -> i64 {
        self.deref_edge_ref(edge_ref)
            .map(|(n, i)| self.nodes[n].forward_edges[i].next_node)
            .unwrap_or(NO_EDGE)
    }

    /// `edge_next_node` alias used by `Dict::GetStartingNode`.
    pub fn edge_next_node(&self, edge_ref: i64) -> i64 {
        self.next_node(edge_ref)
    }

    /// `end_of_word(edge_ref)`.
    pub fn end_of_word(&self, edge_ref: i64) -> bool {
        self.deref_edge_ref(edge_ref)
            .map(|(n, i)| self.nodes[n].forward_edges[i].word_end)
            .unwrap_or(false)
    }

    /// `edge_letter(edge_ref)`.
    pub fn edge_letter(&self, edge_ref: i64) -> i32 {
        self.deref_edge_ref(edge_ref)
            .map(|(n, i)| self.nodes[n].forward_edges[i].unichar_id)
            .unwrap_or(INVALID_UNICHAR_ID)
    }

    /// `pattern_loop_edge`: a repeated (`\*`) edge can consume itself again.
    pub fn pattern_loop_edge(&self, edge_ref: i64, unichar_id: i32, word_end: bool) -> i64 {
        match self.deref_edge_ref(edge_ref) {
            Some((n, i)) => {
                let edge = &self.nodes[n].forward_edges[i];
                if edge.repeats && edge.unichar_id == unichar_id && edge.word_end == word_end {
                    edge_ref
                } else {
                    NO_EDGE
                }
            }
            None => NO_EDGE,
        }
    }

    /// Adds one word. `repetitions[i]` marks the `i`-th character as
    /// repeatable; `None` is `add_word_to_dawg(word)`.
    pub fn add_word_to_dawg(&mut self, word: &[i32], repetitions: Option<&[bool]>) -> bool {
        if word.is_empty() {
            return false;
        }
        if let Some(reps) = repetitions {
            if reps.len() != word.len() {
                return false;
            }
        }
        if word.iter().any(|&id| id < 0) {
            return false;
        }

        let mut last_node = 0usize;
        let mut still_finding_chars = true;
        let mut word_end = false;
        for (i, &unichar_id) in word.iter().enumerate().take(word.len() - 1) {
            let marker = repetitions.is_some_and(|r| r[i]);
            if still_finding_chars {
                if let Some(eidx) = self.find_edge(last_node, unichar_id) {
                    if self.nodes[last_node].forward_edges[eidx].next_node == 0 {
                        // The existing word stops here; the new one is longer.
                        word_end = true;
                        still_finding_chars = false;
                        self.nodes[last_node].forward_edges.remove(eidx);
                    } else {
                        if marker {
                            self.nodes[last_node].forward_edges[eidx].repeats = true;
                        }
                        last_node = self.nodes[last_node].forward_edges[eidx].next_node as usize;
                    }
                } else {
                    still_finding_chars = false;
                }
            }
            if !still_finding_chars {
                let next_node = self.new_node();
                self.nodes[last_node].forward_edges.push(TrieEdge {
                    unichar_id,
                    next_node: next_node as i64,
                    word_end,
                    repeats: marker,
                });
                word_end = false;
                last_node = next_node;
            }
        }

        let last_index = word.len() - 1;
        let unichar_id = word[last_index];
        let marker = repetitions.is_some_and(|r| r[last_index]);
        if still_finding_chars {
            if let Some(eidx) = self.find_edge(last_node, unichar_id) {
                self.nodes[last_node].forward_edges[eidx].word_end = true;
                if marker {
                    self.nodes[last_node].forward_edges[eidx].repeats = true;
                }
                return true;
            }
        }
        self.nodes[last_node].forward_edges.push(TrieEdge {
            unichar_id,
            next_node: 0,
            word_end: true,
            repeats: marker,
        });
        true
    }

    /// `Dawg::prefix_in_dawg` (dawg.cpp:42). With `requires_complete` this is
    /// exactly `word_in_dawg`; without it a proper prefix of a word matches.
    pub fn prefix_in_dawg(&self, word: &[i32], requires_complete: bool) -> bool {
        if word.is_empty() {
            return !requires_complete;
        }
        let mut node = 0i64;
        let end_index = word.len() - 1;
        for &unichar_id in &word[..end_index] {
            let edge = self.edge_char_of(node, unichar_id, false);
            if edge == NO_EDGE {
                return false;
            }
            node = self.next_node(edge);
            if node == 0 {
                // All words following this edge terminate; no longer word.
                return false;
            }
        }
        self.edge_char_of(node, word[end_index], requires_complete) != NO_EDGE
    }

    /// `Dawg::word_in_dawg`: `prefix_in_dawg(word, true)`.
    pub fn word_in_dawg(&self, word: &[i32]) -> bool {
        self.prefix_in_dawg(word, true)
    }

    /// `initialize_patterns`: allocate the six character-class ids. The C++
    /// inserts fresh unichars into the shared unicharset; the port keeps
    /// them out of it (they never reach the recognizer) by numbering them
    /// after the current last id.
    pub fn initialize_patterns(&mut self, unicharset: &Unicharset) {
        let base = unicharset.size() as i32;
        self.alpha_pattern = base;
        self.digit_pattern = base + 1;
        self.alphanum_pattern = base + 2;
        self.punc_pattern = base + 3;
        self.lower_pattern = base + 4;
        self.upper_pattern = base + 5;
        self.initialized_patterns = true;
    }

    /// `unichar_id_to_patterns`.
    pub fn unichar_id_to_patterns(
        &self,
        unichar_id: i32,
        unicharset: &Unicharset,
        vec: &mut Vec<i32>,
    ) {
        let is_alpha = unicharset.get_isalpha(unichar_id);
        if is_alpha {
            vec.push(self.alpha_pattern);
            vec.push(self.alphanum_pattern);
            if unicharset.get_islower(unichar_id) {
                vec.push(self.lower_pattern);
            } else if unicharset.get_isupper(unichar_id) {
                vec.push(self.upper_pattern);
            }
        }
        if unicharset.get_isdigit(unichar_id) {
            vec.push(self.digit_pattern);
            if !is_alpha {
                vec.push(self.alphanum_pattern);
            }
        }
        if unicharset.get_ispunctuation(unichar_id) {
            vec.push(self.punc_pattern);
        }
    }

    fn character_class_to_pattern(&self, ch: u8) -> i32 {
        match ch {
            b'c' => self.alpha_pattern,
            b'd' => self.digit_pattern,
            b'n' => self.alphanum_pattern,
            b'p' => self.punc_pattern,
            b'a' => self.lower_pattern,
            b'A' => self.upper_pattern,
            _ => INVALID_UNICHAR_ID,
        }
    }

    /// `read_and_add_word_list` from an in-memory file image.
    pub fn add_word_list_from_text(
        &mut self,
        text: &[u8],
        unicharset: &Unicharset,
        reverse: RtlReversePolicy,
    ) -> bool {
        let mut words: Vec<Vec<u8>> = split_lines(text);
        // `read_and_add_word_list` sorts longest-first so prefixes are added
        // after the words that extend them.
        words.sort_by_key(|w| std::cmp::Reverse(w.len()));
        for raw in words {
            let cleaned = unicharset.cleanup(&raw);
            let mut ids = Vec::new();
            let perfect = unicharset.encode_string(&cleaned, false, &mut ids, None, None);
            if !perfect || ids.is_empty() || ids.contains(&INVALID_UNICHAR_ID) {
                continue;
            }
            if (reverse == RtlReversePolicy::ReverseIfHasRtl
                && ids.iter().any(|&id| unicharset.is_rtl(id)))
                || reverse == RtlReversePolicy::ForceReverse
            {
                reverse_and_mirror(&mut ids, unicharset);
            }
            if !self.word_in_dawg(&ids) {
                self.add_word_to_dawg(&ids, None);
                if !self.word_in_dawg(&ids) {
                    eprintln!(
                        "Error: word '{}' not in DAWG after adding it",
                        String::from_utf8_lossy(&raw)
                    );
                    return false;
                }
            }
        }
        true
    }

    /// `read_and_add_word_list(const char* filename, ...)`.
    pub fn read_and_add_word_list(
        &mut self,
        filename: &str,
        unicharset: &Unicharset,
        reverse: RtlReversePolicy,
    ) -> bool {
        let Ok(text) = std::fs::read(filename) else {
            return false;
        };
        self.add_word_list_from_text(&text, unicharset, reverse)
    }

    /// `read_pattern_list` from an in-memory file image.
    pub fn add_pattern_list_from_text(&mut self, text: &[u8], unicharset: &Unicharset) -> bool {
        if !self.initialized_patterns {
            eprintln!("please call initialize_patterns() before read_pattern_list()");
            return false;
        }
        for raw in split_lines(text) {
            let mut word: Vec<i32> = Vec::new();
            let mut repetitions: Vec<bool> = Vec::new();
            let mut pos = 0usize;
            let mut step = unicharset.step(&raw[pos..]);
            let mut failed = false;
            while step > 0 {
                let unichar_id = if step == 1 && raw[pos] == b'\\' {
                    pos += 1;
                    if pos >= raw.len() {
                        failed = true;
                        break;
                    }
                    if raw[pos] == b'\\' {
                        unicharset.unichar_to_id(&raw[pos..pos + 1])
                    } else {
                        self.character_class_to_pattern(raw[pos])
                    }
                } else {
                    unicharset.unichar_to_id(&raw[pos..pos + step])
                };
                if unichar_id == INVALID_UNICHAR_ID {
                    failed = true;
                    break;
                }
                word.push(unichar_id);
                repetitions.push(false);
                pos += step;
                if pos >= raw.len() {
                    break;
                }
                step = unicharset.step(&raw[pos..]);
                if step == 1 && raw[pos] == b'\\' && raw.get(pos + 1) == Some(&b'*') {
                    if let Some(last) = repetitions.last_mut() {
                        *last = true;
                    }
                    pos += 2;
                    if pos >= raw.len() {
                        break;
                    }
                    step = unicharset.step(&raw[pos..]);
                }
            }
            if failed {
                eprintln!("Invalid user pattern {}", String::from_utf8_lossy(&raw));
                continue;
            }
            if word.is_empty() {
                continue;
            }
            if !self.word_in_dawg(&word) {
                self.add_word_to_dawg(&word, Some(&repetitions));
                if !self.word_in_dawg(&word) {
                    eprintln!(
                        "Error: failed to insert pattern '{}'",
                        String::from_utf8_lossy(&raw)
                    );
                }
            }
        }
        true
    }

    /// `read_pattern_list(const char* filename, ...)`.
    pub fn read_pattern_list(&mut self, filename: &str, unicharset: &Unicharset) -> bool {
        let Ok(text) = std::fs::read(filename) else {
            eprintln!("Error opening pattern file {filename}");
            return false;
        };
        self.add_pattern_list_from_text(&text, unicharset)
    }
}

/// `WERD_CHOICE::reverse_and_mirror_unichar_ids`.
fn reverse_and_mirror(ids: &mut [i32], unicharset: &Unicharset) {
    let len = ids.len();
    for i in 0..len / 2 {
        let tmp = ids[i];
        ids[i] = unicharset.get_mirror(ids[len - 1 - i]);
        ids[len - 1 - i] = unicharset.get_mirror(tmp);
    }
    if len % 2 != 0 {
        ids[len / 2] = unicharset.get_mirror(ids[len / 2]);
    }
}

/// `fgets`-style line split: strips the trailing `\n` and an optional `\r`
/// (`chomp_string`), and caps each line at `CHARS_PER_LINE - 1` bytes.
fn split_lines(text: &[u8]) -> Vec<Vec<u8>> {
    const CHARS_PER_LINE: usize = 500;
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < text.len() {
        let newline = text[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|p| start + p);
        let line_end = newline.unwrap_or(text.len());
        // `fgets(line_str, sizeof(line_str), ...)` reads at most 499 bytes;
        // a longer physical line comes back in chunks.
        let chunk_end = line_end.min(start + CHARS_PER_LINE - 1);
        let mut line = &text[start..chunk_end];
        if line.last() == Some(&b'\r') {
            line = &line[..line.len() - 1];
        }
        out.push(line.to_vec());
        start = if chunk_end < line_end {
            chunk_end
        } else {
            line_end + 1
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccutil::unicharset::Unicharset;

    fn ascii_unicharset() -> Unicharset {
        // The real eng LSTM unicharset, so the character properties the
        // pattern classes read are the ones the oracle uses.
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/eng.lstm-unicharset"
        ))
        .expect("the committed eng unicharset fixture");
        let mut us = Unicharset::new();
        us.load(false, &bytes).unwrap();
        us
    }

    fn ids(us: &Unicharset, s: &str) -> Vec<i32> {
        let mut out = Vec::new();
        assert!(us.encode_string(s.as_bytes(), true, &mut out, None, None));
        out
    }

    /// Port of `unittest/dawg_test.cc` `DawgTest.TestMatching`.
    #[test]
    fn dawg_test_matching_space_apostrophe() {
        let us = ascii_unicharset();
        let mut trie = Trie::new(DawgType::Word, "basic_dawg", 10);
        let space_apos = ids(&us, " '");
        assert!(trie.add_word_to_dawg(&space_apos, None));

        let space = ids(&us, " ");
        // partial match ok, then good.
        assert!(trie.prefix_in_dawg(&space, false));
        // require complete match: not present.
        assert!(!trie.word_in_dawg(&space));
        assert!(!trie.prefix_in_dawg(&space, true));

        // partial or complete match ok for the full word.
        assert!(trie.prefix_in_dawg(&space_apos, false));
        assert!(trie.word_in_dawg(&space_apos));
        assert!(trie.prefix_in_dawg(&space_apos, true));

        // Empty input follows Dawg::prefix_in_dawg's convention.
        assert!(trie.prefix_in_dawg(&[], false));
        assert!(!trie.prefix_in_dawg(&[], true));
    }

    #[test]
    fn words_and_prefixes_are_found() {
        let us = ascii_unicharset();
        let mut trie = Trie::new(DawgType::Word, "eng", 10);
        assert!(trie.add_word_to_dawg(&ids(&us, "cat"), None));
        assert!(trie.add_word_to_dawg(&ids(&us, "cater"), None));
        assert!(trie.add_word_to_dawg(&ids(&us, "cats"), None));
        assert!(trie.word_in_dawg(&ids(&us, "cat")));
        assert!(trie.word_in_dawg(&ids(&us, "cater")));
        assert!(trie.word_in_dawg(&ids(&us, "cats")));
        assert!(!trie.word_in_dawg(&ids(&us, "ca")));
        assert!(!trie.word_in_dawg(&ids(&us, "caterpillar")));
    }

    #[test]
    fn prefix_added_before_the_longer_word() {
        let us = ascii_unicharset();
        let mut trie = Trie::new(DawgType::Word, "eng", 10);
        assert!(trie.add_word_to_dawg(&ids(&us, "cat"), None));
        assert!(trie.add_word_to_dawg(&ids(&us, "cater"), None));
        assert!(trie.word_in_dawg(&ids(&us, "cat")));
        assert!(trie.word_in_dawg(&ids(&us, "cater")));
    }

    /// `Trie::add_word_list` reverses a word containing a strongly RTL
    /// unichar (direction 1 or 13) under `ReverseIfHasRtl`. The RTL direction
    /// must not be confused with `U_EUROPEAN_NUMBER` (2).
    #[test]
    fn rtl_user_words_are_reversed() {
        use crate::ccutil::unicharset::{U_LEFT_TO_RIGHT, U_RIGHT_TO_LEFT_ARABIC};
        let mut us = Unicharset::new();
        us.unichar_insert("\u{0627}".as_bytes(), false); // alef
        us.unichar_insert("\u{0628}".as_bytes(), false); // beh
        let alef = us.unichar_to_id("\u{0627}".as_bytes());
        let beh = us.unichar_to_id("\u{0628}".as_bytes());
        for id in [alef, beh] {
            us.set_direction(id, U_RIGHT_TO_LEFT_ARABIC);
        }
        let mut trie = Trie::new(DawgType::Word, "ara", 10);
        assert!(trie.add_word_list_from_text(
            "\u{0627}\u{0628}".as_bytes(),
            &us,
            RtlReversePolicy::ReverseIfHasRtl
        ));
        assert!(trie.word_in_dawg(&[beh, alef]), "stored right-to-left");
        assert!(!trie.word_in_dawg(&[alef, beh]), "not stored left-to-right");

        // A European number is not an RTL character, so the word stays as is.
        us.set_direction(alef, U_LEFT_TO_RIGHT);
        us.set_direction(beh, 2);
        let mut trie = Trie::new(DawgType::Word, "ara", 10);
        assert!(trie.add_word_list_from_text(
            "\u{0627}\u{0628}".as_bytes(),
            &us,
            RtlReversePolicy::ReverseIfHasRtl
        ));
        assert!(trie.word_in_dawg(&[alef, beh]));
    }

    /// The trie queries agree with a brute-force set for every short string
    /// over a three-letter alphabet, including prefixes of longer words. This
    /// covers the insertion orderings and word-end edge cases the hand cases
    /// only spot-check.
    #[test]
    fn queries_match_a_brute_force_dictionary() {
        let us = ascii_unicharset();
        let words = ["a", "ab", "abc", "ba", "cab", "aa", "bcab"];
        let mut trie = Trie::new(DawgType::Word, "eng", 10);
        for w in words {
            assert!(trie.add_word_to_dawg(&ids(&us, w), None), "{w}");
        }
        let alphabet = ['a', 'b', 'c'];
        for len in 0..=4usize {
            let total = alphabet.len().pow(len as u32);
            for n in 0..total {
                let mut s = String::with_capacity(len);
                let mut v = n;
                for _ in 0..len {
                    s.push(alphabet[v % alphabet.len()]);
                    v /= alphabet.len();
                }
                let word_ids = ids(&us, &s);
                let exact = words.contains(&s.as_str());
                let prefix = s.is_empty() || words.iter().any(|w| w.starts_with(&s));
                assert_eq!(trie.word_in_dawg(&word_ids), exact, "word {s:?}");
                assert_eq!(
                    trie.prefix_in_dawg(&word_ids, false),
                    prefix,
                    "prefix {s:?}"
                );
                assert_eq!(
                    trie.prefix_in_dawg(&word_ids, true),
                    exact,
                    "complete {s:?}"
                );
            }
        }
    }

    #[test]
    fn word_list_file_order_does_not_matter() {
        let us = ascii_unicharset();
        let mut a = Trie::new(DawgType::Word, "eng", 10);
        assert!(a.add_word_list_from_text(
            b"cat\ncater\ncats\n",
            &us,
            RtlReversePolicy::DoNoReverse
        ));
        for w in ["cat", "cater", "cats"] {
            assert!(a.word_in_dawg(&ids(&us, w)), "{w}");
        }
        assert!(!a.word_in_dawg(&ids(&us, "caterpillar")));
    }

    #[test]
    fn pattern_classes_match_their_character_class() {
        let us = ascii_unicharset();
        let mut trie = Trie::new(DawgType::Pattern, "eng", 7);
        trie.initialize_patterns(&us);
        // "abc" followed by one digit.
        assert!(trie.add_pattern_list_from_text(b"abc\\d\n", &us));

        let digit = ids(&us, "7")[0];
        let mut digit_classes = vec![digit];
        trie.unichar_id_to_patterns(digit, &us, &mut digit_classes);
        // The vector starts with the exact char, then the classes.
        let digit_class = digit_classes[1]; // \d

        let mut word = ids(&us, "abc");
        word.push(digit_class);
        assert!(trie.word_in_dawg(&word));
        assert!(!trie.word_in_dawg(&ids(&us, "abcd")));
        assert!(!trie.word_in_dawg(&ids(&us, "ab1")));

        // The digit edge is below "abc", not at the root.
        assert_eq!(trie.edge_char_of(0, digit_class, false), NO_EDGE);
    }

    #[test]
    fn repeated_edge_is_a_self_loop() {
        let us = ascii_unicharset();
        let mut trie = Trie::new(DawgType::Pattern, "eng", 7);
        trie.initialize_patterns(&us);
        // One or more digits before a literal x: the digit edge is a
        // mid-word edge, so the C++ MARKER self-loop applies.
        assert!(trie.add_pattern_list_from_text(b"\\d\\*x\n", &us));

        let d = ids(&us, "5")[0];
        let mut classes = vec![d];
        trie.unichar_id_to_patterns(d, &us, &mut classes);
        let digit_class = classes[1];
        let edge = trie.edge_char_of(0, digit_class, false);
        assert_ne!(edge, NO_EDGE);
        assert_eq!(trie.pattern_loop_edge(edge, digit_class, false), edge);
        assert_eq!(trie.pattern_loop_edge(edge, digit_class, true), NO_EDGE);

        // The literal x ends the word.
        let x = ids(&us, "x")[0];
        let next = trie.next_node(edge);
        assert_ne!(trie.edge_char_of(next, x, true), NO_EDGE);
    }

    #[test]
    fn invalid_pattern_is_skipped_without_failing_the_list() {
        let us = ascii_unicharset();
        let mut trie = Trie::new(DawgType::Pattern, "eng", 7);
        trie.initialize_patterns(&us);
        assert!(trie.add_pattern_list_from_text(b"\\q\nabc\n", &us));
        assert!(trie.word_in_dawg(&ids(&us, "abc")));
    }
}
