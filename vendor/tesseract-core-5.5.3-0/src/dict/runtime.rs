// Port of the LSTM-beam-facing slice of dict/dict.{h,cpp}: Dict runtime
// state for dictionary probing (DawgPosition vectors, def_letter_is_okay,
// default_dawgs, successors), the user word/pattern tries built by
// `LoadLSTM`, and the pattern-class traversal. Document words and ambiguity
// handling are called only from the legacy engine's `match_word_pass_n`
// (`#ifndef DISABLED_LEGACY_ENGINE`), so they land with M8.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use super::dawg::Dawg;
use super::trie::{RtlReversePolicy, Trie};

/// `PermuterType` (ratngs.h) — ordered by preference; comparisons matter.
pub type PermuterType = i32;
pub const NO_PERM: PermuterType = 0;
#[allow(dead_code)]
pub const PUNC_PERM: PermuterType = 1;
pub const TOP_CHOICE_PERM: PermuterType = 2;
#[allow(dead_code)]
pub const LOWER_CASE_PERM: PermuterType = 3;
#[allow(dead_code)]
pub const UPPER_CASE_PERM: PermuterType = 4;
#[allow(dead_code)]
pub const NGRAM_PERM: PermuterType = 5;
pub const NUMBER_PERM: PermuterType = 6;
#[allow(dead_code)]
pub const USER_PATTERN_PERM: PermuterType = 7;
pub const SYSTEM_DAWG_PERM: PermuterType = 8;
#[allow(dead_code)]
pub const DOC_DAWG_PERM: PermuterType = 9;
#[allow(dead_code)]
pub const USER_DAWG_PERM: PermuterType = 10;
#[allow(dead_code)]
pub const FREQ_DAWG_PERM: PermuterType = 11;
#[allow(dead_code)]
pub const COMPOUND_PERM: PermuterType = 12;

/// `DawgType` (dawg.h).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum DawgType {
    Punctuation = 0,
    Word = 1,
    Number = 2,
    Pattern = 3,
}

/// `kDawgSuccessors[DAWG_TYPE_COUNT][DAWG_TYPE_COUNT]`.
const K_DAWG_SUCCESSORS: [[bool; 4]; 4] = [
    // for DAWG_TYPE_PUNCTUATION
    [false, true, true, false],
    // for DAWG_TYPE_WORD
    [true, false, false, false],
    // for DAWG_TYPE_NUMBER
    [true, false, false, false],
    // for DAWG_TYPE_PATTERN
    [false, false, false, false],
];

/// `Dawg::kPatternUnicharID`.
pub const K_PATTERN_UNICHAR_ID: i32 = 0;

/// `DawgPosition`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DawgPosition {
    pub dawg_ref: i64,
    pub punc_ref: i64,
    pub dawg_index: i8,
    pub punc_index: i8,
    /// Have we returned to the punc dawg at the end of the word?
    pub back_to_punc: bool,
}

pub const NO_EDGE: i64 = -1;

impl DawgPosition {
    pub fn new(
        dawg_index: i8,
        dawg_ref: i64,
        punc_index: i8,
        punc_ref: i64,
        back_to_punc: bool,
    ) -> Self {
        DawgPosition {
            dawg_ref,
            punc_ref,
            dawg_index,
            punc_index,
            back_to_punc,
        }
    }
}

/// `DawgPositionVector` with `add_unique`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DawgPositionVector {
    pub positions: Vec<DawgPosition>,
}

impl DawgPositionVector {
    pub fn add_unique(&mut self, new_pos: DawgPosition) -> bool {
        if self.positions.contains(&new_pos) {
            return false;
        }
        self.positions.push(new_pos);
        true
    }
    pub fn clear(&mut self) {
        self.positions.clear();
    }
    pub fn len(&self) -> usize {
        self.positions.len()
    }
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }
}

/// The `--user-words` / `--user-patterns` inputs `Dict::LoadLSTM` reads
/// (`load_*_file` wins over `load_*_suffix`). The suffix form is resolved
/// against `language_data_path_prefix`, i.e. `<datapath>/<lang>.`.
#[derive(Clone, Debug, Default)]
pub struct UserDictOptions {
    /// `user_words_file` — explicit path to a user word list.
    pub user_words_file: String,
    /// `user_words_suffix` — word-list suffix, resolved against
    /// [`Self::language_data_path_prefix`].
    pub user_words_suffix: String,
    /// `user_patterns_file` — explicit path to a user pattern list.
    pub user_patterns_file: String,
    /// `user_patterns_suffix` — pattern-list suffix, resolved against
    /// [`Self::language_data_path_prefix`].
    pub user_patterns_suffix: String,
    /// `language_data_path_prefix` — `<datapath>/<lang>.`, the base the
    /// suffix forms resolve against.
    pub language_data_path_prefix: String,
}

/// The LSTM Dict state needed by the beam: loaded squished dawgs plus the
/// user word/pattern tries and the successor lists built by `Dict::FinishLoad`.
#[derive(Clone, Debug, Default)]
pub struct Dict {
    pub dawgs: Vec<Dawg>,
    /// successors_[i] = indices j with kDawgSuccessors[type_i][type_j] &&
    /// lang_j == lang_i (FinishLoad).
    successors: Vec<Vec<usize>>,
    punc_dawg_present: bool,
}

impl Dict {
    /// `Dict::FinishLoad` after the three LSTM squished DAWGs.
    pub fn load_lstm(dawgs: Vec<Dawg>) -> Self {
        let punc_dawg_present = dawgs.iter().any(|d| d.dawg_type() == DawgType::Punctuation);
        let mut dict = Dict {
            dawgs,
            successors: Vec::new(),
            punc_dawg_present,
        };
        dict.finish_load();
        dict
    }

    /// `Dict::LoadLSTM` including the optional user word/pattern tries from
    /// `user_words_file`/`user_words_suffix` and their pattern counterparts.
    /// A missing or unreadable file is a diagnostic and the dictionary loads
    /// without it, exactly as `LoadLSTM` does.
    pub fn load_lstm_with_user(
        dawgs: Vec<Dawg>,
        lang: &str,
        unicharset: &crate::ccutil::unicharset::Unicharset,
        options: &UserDictOptions,
    ) -> Self {
        let mut dict = Dict::load_lstm(dawgs);
        dict.add_user_dawgs(lang, unicharset, options);
        dict
    }

    fn add_user_dawgs(
        &mut self,
        lang: &str,
        unicharset: &crate::ccutil::unicharset::Unicharset,
        options: &UserDictOptions,
    ) {
        if !options.user_words_file.is_empty() || !options.user_words_suffix.is_empty() {
            let name = if !options.user_words_file.is_empty() {
                options.user_words_file.clone()
            } else {
                format!(
                    "{}{}",
                    options.language_data_path_prefix, options.user_words_suffix
                )
            };
            let mut trie = Trie::new(DawgType::Word, lang, USER_DAWG_PERM);
            if trie.read_and_add_word_list(&name, unicharset, RtlReversePolicy::ReverseIfHasRtl) {
                self.dawgs.push(Dawg::Trie(trie));
            } else {
                eprintln!("Error: failed to load {name}");
            }
        }

        if !options.user_patterns_file.is_empty() || !options.user_patterns_suffix.is_empty() {
            let name = if !options.user_patterns_file.is_empty() {
                options.user_patterns_file.clone()
            } else {
                format!(
                    "{}{}",
                    options.language_data_path_prefix, options.user_patterns_suffix
                )
            };
            let mut trie = Trie::new(DawgType::Pattern, lang, USER_PATTERN_PERM);
            trie.initialize_patterns(unicharset);
            if trie.read_pattern_list(&name, unicharset) {
                self.dawgs.push(Dawg::Trie(trie));
            } else {
                eprintln!("Error: failed to load {name}");
            }
        }

        self.finish_load();
    }

    /// `Dict::FinishLoad` returns false when nothing was loaded.
    pub fn has_dawgs(&self) -> bool {
        !self.dawgs.is_empty()
    }

    fn finish_load(&mut self) {
        self.successors.clear();
        for dawg in &self.dawgs {
            let mut lst = Vec::new();
            for (j, other) in self.dawgs.iter().enumerate() {
                if dawg.lang() == other.lang()
                    && K_DAWG_SUCCESSORS[dawg.dawg_type() as usize][other.dawg_type() as usize]
                {
                    lst.push(j);
                }
            }
            self.successors.push(lst);
        }
    }

    /// `Dict::IsSpaceDelimitedLang` — eng fast unicharset has no Han/Kana/Thai.
    pub fn is_space_delimited_lang(
        &self,
        unicharset: &crate::ccutil::unicharset::Unicharset,
    ) -> bool {
        unicharset.han_sid() <= 0 && unicharset.thai_sid() <= 0 && self.no_katakana(unicharset)
    }
    fn no_katakana(&self, us: &crate::ccutil::unicharset::Unicharset) -> bool {
        us.katakana_sid() <= 0
    }

    /// `GetStartingNode`.
    fn get_starting_node(dawg: &Dawg, edge_ref: i64) -> i64 {
        if edge_ref == NO_EDGE {
            return 0; // beginning to explore the dawg
        }
        let node = dawg.edge_next_node(edge_ref);
        if node == 0 {
            NO_EDGE // end of word
        } else {
            node
        }
    }

    /// `char_for_dawg`.
    fn char_for_dawg(
        &self,
        unicharset: &crate::ccutil::unicharset::Unicharset,
        ch: i32,
        dawg: &Dawg,
    ) -> i32 {
        match dawg.dawg_type() {
            DawgType::Number => {
                if unicharset.get_isdigit(ch) {
                    K_PATTERN_UNICHAR_ID
                } else {
                    ch
                }
            }
            _ => ch,
        }
    }

    /// `default_dawgs(suppress_patterns=false)`.
    pub fn default_dawgs(&self) -> DawgPositionVector {
        let mut vec = DawgPositionVector::default();
        let punc_dawg_available = self.punc_dawg_present
            && self
                .dawgs
                .iter()
                .find(|d| d.dawg_type() == DawgType::Punctuation)
                .is_some_and(|d| d.edge_char_of(0, K_PATTERN_UNICHAR_ID, true) != NO_EDGE);
        for (i, dawg) in self.dawgs.iter().enumerate() {
            let dawg_ty = dawg.dawg_type() as usize;
            let subsumed_by_punc = K_DAWG_SUCCESSORS[0][dawg_ty];
            if dawg.dawg_type() == DawgType::Punctuation {
                vec.positions
                    .push(DawgPosition::new(-1, NO_EDGE, i as i8, NO_EDGE, false));
            } else if !punc_dawg_available || !subsumed_by_punc {
                vec.positions
                    .push(DawgPosition::new(i as i8, NO_EDGE, -1, NO_EDGE, false));
            }
        }
        vec
    }

    /// `Dict::ProcessPatternEdges`: match the exact character and every
    /// character class it belongs to, including the self-loop on a repeated
    /// (`\*`) edge.
    #[allow(clippy::too_many_arguments)]
    fn process_pattern_edges(
        dawg: &Dawg,
        pos: DawgPosition,
        unichar_id: i32,
        word_end: bool,
        unicharset: &crate::ccutil::unicharset::Unicharset,
        curr_perm: &mut PermuterType,
        valid_end: &mut bool,
        updated_dawgs: &mut DawgPositionVector,
    ) {
        let node = Self::get_starting_node(dawg, pos.dawg_ref);
        let mut pattern_ids = vec![unichar_id];
        dawg.unichar_id_to_patterns(unichar_id, unicharset, &mut pattern_ids);
        for pattern_id in pattern_ids {
            for k in 0..2 {
                let edge = if k == 0 {
                    dawg.edge_char_of(node, pattern_id, word_end)
                } else {
                    dawg.pattern_loop_edge(pos.dawg_ref, pattern_id, word_end)
                };
                if edge == NO_EDGE {
                    continue;
                }
                if dawg.permuter() > *curr_perm {
                    *curr_perm = dawg.permuter();
                }
                if dawg.end_of_word(edge) {
                    *valid_end = true;
                }
                updated_dawgs.add_unique(DawgPosition::new(
                    pos.dawg_index,
                    edge,
                    pos.punc_index,
                    pos.punc_ref,
                    pos.back_to_punc,
                ));
            }
        }
    }

    /// `Dict::def_letter_is_okay` — the full transition function.
    /// Returns the updated permuter (and fills `updated_dawgs`/`valid_end`).
    pub fn def_letter_is_okay(
        &self,
        active_dawgs: &DawgPositionVector,
        unicharset: &crate::ccutil::unicharset::Unicharset,
        unichar_id: i32,
        word_end: bool,
        prev_permuter: PermuterType,
        updated_dawgs: &mut DawgPositionVector,
    ) -> (PermuterType, bool) {
        // kPattern/INVALID rejection.
        if unichar_id == K_PATTERN_UNICHAR_ID || unichar_id == -1 {
            return (NO_PERM, false);
        }
        let mut curr_perm = NO_PERM;
        let mut valid_end = false;
        updated_dawgs.clear();

        for a in 0..active_dawgs.len() {
            let pos = active_dawgs.positions[a];
            let punc_dawg: Option<&Dawg> = if pos.punc_index >= 0 {
                self.dawgs.get(pos.punc_index as usize)
            } else {
                None
            };
            let dawg: Option<&Dawg> = if pos.dawg_index >= 0 {
                self.dawgs.get(pos.dawg_index as usize)
            } else {
                None
            };
            if dawg.is_none() && punc_dawg.is_none() {
                continue; // "shouldn't happen" in C++
            }
            if dawg.is_none() {
                // We're in the punctuation dawg; a core dawg hasn't been chosen.
                let punc = punc_dawg.unwrap();
                let punc_node = Self::get_starting_node(punc, pos.punc_ref);
                let punc_transition_edge =
                    punc.edge_char_of(punc_node, K_PATTERN_UNICHAR_ID, word_end);
                if punc_transition_edge != NO_EDGE {
                    for &sdawg_index in &self.successors[pos.punc_index as usize] {
                        let sdawg = &self.dawgs[sdawg_index];
                        let ch = self.char_for_dawg(unicharset, unichar_id, sdawg);
                        let dawg_edge = sdawg.edge_char_of(0, ch, word_end);
                        if dawg_edge != NO_EDGE {
                            updated_dawgs.add_unique(DawgPosition::new(
                                sdawg_index as i8,
                                dawg_edge,
                                pos.punc_index,
                                punc_transition_edge,
                                false,
                            ));
                            if sdawg.permuter() > curr_perm {
                                curr_perm = sdawg.permuter();
                            }
                            if sdawg.end_of_word(dawg_edge)
                                && punc.end_of_word(punc_transition_edge)
                            {
                                valid_end = true;
                            }
                        }
                    }
                }
                let punc_edge = punc.edge_char_of(punc_node, unichar_id, word_end);
                if punc_edge != NO_EDGE {
                    updated_dawgs.add_unique(DawgPosition::new(
                        -1,
                        NO_EDGE,
                        pos.punc_index,
                        punc_edge,
                        false,
                    ));
                    if PUNC_PERM > curr_perm {
                        curr_perm = PUNC_PERM;
                    }
                    if punc.end_of_word(punc_edge) {
                        valid_end = true;
                    }
                }
                continue;
            }

            let dawg = dawg.unwrap();
            if let Some(punc) = punc_dawg {
                if dawg.end_of_word(pos.dawg_ref) {
                    // Main word can end here: continue on the punc ref.
                    let punc_node = Self::get_starting_node(punc, pos.punc_ref);
                    let punc_edge = if punc_node == NO_EDGE {
                        NO_EDGE
                    } else {
                        punc.edge_char_of(punc_node, unichar_id, word_end)
                    };
                    if punc_edge != NO_EDGE {
                        updated_dawgs.add_unique(DawgPosition::new(
                            pos.dawg_index,
                            pos.dawg_ref,
                            pos.punc_index,
                            punc_edge,
                            true,
                        ));
                        if dawg.permuter() > curr_perm {
                            curr_perm = dawg.permuter();
                        }
                        if punc.end_of_word(punc_edge) {
                            valid_end = true;
                        }
                    }
                }
            }

            if pos.back_to_punc {
                continue;
            }
            if dawg.dawg_type() == DawgType::Pattern {
                // Pattern dawgs match the exact unichar plus every character
                // class it belongs to, and self-loop on `\*` edges
                // (`Dict::ProcessPatternEdges`).
                Self::process_pattern_edges(
                    dawg,
                    pos,
                    unichar_id,
                    word_end,
                    unicharset,
                    &mut curr_perm,
                    &mut valid_end,
                    updated_dawgs,
                );
                continue;
            }

            let node = Self::get_starting_node(dawg, pos.dawg_ref);
            let edge = if node == NO_EDGE {
                NO_EDGE
            } else {
                dawg.edge_char_of(
                    node,
                    self.char_for_dawg(unicharset, unichar_id, dawg),
                    word_end,
                )
            };
            if edge != NO_EDGE {
                if word_end && punc_dawg.is_some_and(|p| !p.end_of_word(pos.punc_ref)) {
                    continue; // punctuation constraint unsatisfied
                }
                if dawg.permuter() > curr_perm {
                    curr_perm = dawg.permuter();
                }
                if dawg.end_of_word(edge) && punc_dawg.is_none_or(|p| p.end_of_word(pos.punc_ref)) {
                    valid_end = true;
                }
                updated_dawgs.add_unique(DawgPosition::new(
                    pos.dawg_index,
                    edge,
                    pos.punc_index,
                    pos.punc_ref,
                    false,
                ));
            }
        }

        // permuter update rule from the C++ tail.
        let mut permuter = prev_permuter;
        if permuter == NO_PERM
            || curr_perm == NO_PERM
            || (curr_perm != PUNC_PERM && permuter != COMPOUND_PERM)
        {
            permuter = curr_perm;
        }
        (permuter, valid_end)
    }

    /// `Dict::valid_word_permuter` (dict.h:435).
    pub fn valid_word_permuter(perm: PermuterType, numbers_ok: bool) -> bool {
        matches!(
            perm,
            SYSTEM_DAWG_PERM
                | FREQ_DAWG_PERM
                | DOC_DAWG_PERM
                | USER_DAWG_PERM
                | USER_PATTERN_PERM
                | COMPOUND_PERM
        ) || (numbers_ok && perm == NUMBER_PERM)
    }

    /// `Dict::valid_word` (dict.cpp:802): walk the word through the active
    /// dawgs and return the final permuter, or `NO_PERM`.
    pub fn valid_word(
        &self,
        ids: &[i32],
        numbers_ok: bool,
        unicharset: &crate::ccutil::unicharset::Unicharset,
    ) -> PermuterType {
        if ids.is_empty() {
            return NO_PERM;
        }
        let mut active = self.default_dawgs();
        let mut permuter = NO_PERM;
        let last_index = ids.len() - 1;
        for (i, &id) in ids.iter().enumerate() {
            let mut updated = DawgPositionVector::default();
            let (p, _) = self.def_letter_is_okay(
                &active,
                unicharset,
                id,
                i == last_index,
                permuter,
                &mut updated,
            );
            permuter = p;
            if permuter == NO_PERM {
                break;
            }
            active = updated;
        }
        if Self::valid_word_permuter(permuter, numbers_ok) {
            permuter
        } else {
            NO_PERM
        }
    }

    /// `Dict::case_ok` (context.cpp:45).
    pub fn case_ok(&self, ids: &[i32], unicharset: &crate::ccutil::unicharset::Unicharset) -> bool {
        const CASE_STATE_TABLE: [[i32; 4]; 6] = [
            [0, 1, 5, 4],
            [0, 3, 2, 4],
            [0, -1, 2, -1],
            [0, 3, -1, 4],
            [0, -1, -1, 4],
            [5, -1, 2, -1],
        ];
        let mut state = 0usize;
        for &id in ids {
            let next = if unicharset.get_isupper(id) {
                CASE_STATE_TABLE[state][1]
            } else if unicharset.get_islower(id) {
                CASE_STATE_TABLE[state][2]
            } else if unicharset.get_isdigit(id) {
                CASE_STATE_TABLE[state][3]
            } else {
                CASE_STATE_TABLE[state][0]
            };
            if next == -1 {
                return false;
            }
            state = next as usize;
        }
        state != 5
    }

    /// True when a punc dawg was loaded (mirrors punc_dawg_ != nullptr).
    pub fn set_punc_dawg_present(&mut self, v: bool) {
        self.punc_dawg_present = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccutil::tessdatamanager::{TessdataManager, TessdataType};
    use crate::dict::dawg::SquishedDawg;

    fn fake_dawg(ty: DawgType, perm: PermuterType) -> Dawg {
        Dawg::Squished(SquishedDawg::fake_stub(ty, perm, "eng"))
    }

    #[test]
    fn successors_table() {
        let dict = Dict {
            dawgs: vec![
                fake_dawg(DawgType::Punctuation, PUNC_PERM),
                fake_dawg(DawgType::Word, SYSTEM_DAWG_PERM),
                fake_dawg(DawgType::Number, NUMBER_PERM),
            ],
            successors: Vec::new(),
            punc_dawg_present: true,
        };
        // rebuild successors the same way finish_load does
        let mut d2 = dict;
        d2.finish_load();
        assert_eq!(d2.successors[0], vec![1, 2]); // punc → word, number
        assert_eq!(d2.successors[1], vec![0]); // word → punc
        assert_eq!(d2.successors[2], vec![0]);
    }

    #[test]
    fn default_dawgs_punc_subsumes_word_and_number() {
        let mut dict = Dict {
            dawgs: vec![
                fake_dawg(DawgType::Punctuation, PUNC_PERM),
                fake_dawg(DawgType::Word, SYSTEM_DAWG_PERM),
                fake_dawg(DawgType::Number, NUMBER_PERM),
            ],
            successors: Vec::new(),
            punc_dawg_present: true,
        };
        dict.finish_load();
        // punc_dawg_available requires edge_char_of(0,kPatternUnicharID,true)
        // != NO_EDGE; our fake has zero edges → NO_EDGE → not available ⇒
        // all three dawgs enter as starts.
        let vec = dict.default_dawgs();
        assert_eq!(vec.len(), 3);
    }

    /// Load the real eng LSTM dawgs and probe a dictionary word transition.
    #[test]
    fn def_letter_is_okay_on_real_eng_dawgs() {
        let trained = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../.oracle/tessdata/eng.traineddata"
        );
        let Ok(bytes) = std::fs::read(trained) else {
            eprintln!("skip: build oracle first");
            return;
        };
        let mgr = TessdataManager::load_mem_buffer("eng.traineddata", &bytes).unwrap();
        let mut dawgs = Vec::new();
        for (ty, dtype, perm) in [
            (TessdataType::LstmPuncDawg, DawgType::Punctuation, PUNC_PERM),
            (
                TessdataType::LstmSystemDawg,
                DawgType::Word,
                SYSTEM_DAWG_PERM,
            ),
            (TessdataType::LstmNumberDawg, DawgType::Number, NUMBER_PERM),
        ] {
            let mut fp = mgr.get_component(ty).unwrap();
            fp.set_swap(mgr.swap());
            let mut d = SquishedDawg::read(&mut fp).unwrap();
            d.dawg_type = dtype;
            d.permuter = perm;
            d.lang = "eng".into();
            dawgs.push(Dawg::Squished(d));
        }
        let dict = Dict::load_lstm(dawgs);
        assert!(dict.punc_dawg_present);

        // Build the fixture unicharset to probe against (ids are arbitrary;
        // use the real eng unicharset so ids match the DAWG letters).
        let uni_bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/eng.lstm-unicharset"
        ))
        .unwrap();
        let mut us = crate::ccutil::unicharset::Unicharset::new();
        us.load(false, &uni_bytes).unwrap();

        // The system dawg must accept at least the root transitions of some
        // common English letters: probe every enabled id from the default
        // start state and require at least a handful succeed.
        let active = dict.default_dawgs();
        let mut ok_count = 0;
        for id in 3..us.size() as i32 {
            let mut updated = DawgPositionVector::default();
            let (perm, _ve) =
                dict.def_letter_is_okay(&active, &us, id, false, NO_PERM, &mut updated);
            if perm != NO_PERM && !updated.is_empty() {
                ok_count += 1;
            }
        }
        assert!(
            ok_count > 10,
            "expected many single-letter transitions, got {ok_count}"
        );

        let ids = |s: &str| {
            let mut out = Vec::new();
            assert!(us.encode_string(s.as_bytes(), false, &mut out, None, None));
            out
        };
        assert_eq!(dict.valid_word(&ids("the"), false, &us), SYSTEM_DAWG_PERM);
        assert_eq!(dict.valid_word(&ids("qzx"), false, &us), NO_PERM);
        assert_eq!(
            dict.valid_word(&ids("123"), false, &us),
            NO_PERM,
            "numbers are only valid with numbers_ok"
        );
        assert_eq!(dict.valid_word(&ids("123"), true, &us), NUMBER_PERM);
    }

    #[test]
    fn case_ok_matches_the_cpp_state_table() {
        let uni_bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/eng.lstm-unicharset"
        ))
        .unwrap();
        let mut us = crate::ccutil::unicharset::Unicharset::new();
        us.load(false, &uni_bytes).unwrap();
        let ids = |s: &str| {
            let mut out = Vec::new();
            assert!(us.encode_string(s.as_bytes(), false, &mut out, None, None));
            out
        };
        let dict = Dict::default();
        for ok in ["hello", "Hello", "HELLO", "A1", "123", "H", "hello-world"] {
            assert!(dict.case_ok(&ids(ok), &us), "{ok}");
        }
        for bad in ["hELLO", "a", "hELLo", "HELLo"] {
            assert!(!dict.case_ok(&ids(bad), &us), "{bad}");
        }
    }

    #[test]
    fn a_user_word_trie_feeds_valid_word() {
        use crate::dict::trie::{RtlReversePolicy, Trie};
        let uni_bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/eng.lstm-unicharset"
        ))
        .unwrap();
        let mut us = crate::ccutil::unicharset::Unicharset::new();
        us.load(false, &uni_bytes).unwrap();
        let mut trie = Trie::new(DawgType::Word, "eng", USER_DAWG_PERM);
        assert!(trie.add_word_list_from_text(
            b"blorptastic\n",
            &us,
            RtlReversePolicy::ReverseIfHasRtl
        ));
        let mut dict = Dict {
            dawgs: vec![Dawg::Trie(trie)],
            successors: Vec::new(),
            punc_dawg_present: false,
        };
        dict.finish_load();
        let ids = |s: &str| {
            let mut out = Vec::new();
            assert!(us.encode_string(s.as_bytes(), false, &mut out, None, None));
            out
        };
        assert_eq!(
            dict.valid_word(&ids("blorptastic"), false, &us),
            USER_DAWG_PERM
        );
        assert_eq!(dict.valid_word(&ids("blots"), false, &us), NO_PERM);
    }

    #[test]
    fn a_user_pattern_trie_feeds_valid_word() {
        use crate::dict::trie::Trie;
        let uni_bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/eng.lstm-unicharset"
        ))
        .unwrap();
        let mut us = crate::ccutil::unicharset::Unicharset::new();
        us.load(false, &uni_bytes).unwrap();
        let mut trie = Trie::new(DawgType::Pattern, "eng", USER_PATTERN_PERM);
        trie.initialize_patterns(&us);
        assert!(trie.add_pattern_list_from_text(b"blorptasti\\c\n", &us));
        let mut dict = Dict {
            dawgs: vec![Dawg::Trie(trie)],
            successors: Vec::new(),
            punc_dawg_present: false,
        };
        dict.finish_load();
        let ids = |s: &str| {
            let mut out = Vec::new();
            assert!(us.encode_string(s.as_bytes(), false, &mut out, None, None));
            out
        };
        assert_eq!(
            dict.valid_word(&ids("blorptastic"), false, &us),
            USER_PATTERN_PERM
        );
        assert_eq!(dict.valid_word(&ids("blorptasti"), false, &us), NO_PERM);
        assert_eq!(dict.valid_word(&ids("blorptasti1"), false, &us), NO_PERM);
    }
}
