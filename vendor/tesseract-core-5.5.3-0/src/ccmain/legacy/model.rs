// The result model the legacy (Tesseract engine) post-processing passes
// operate on: WERD_CHOICE, WERD_RES, REJ/REJMAP and the PAGE_RES/ROW_RES/
// BLOCK_RES statistics.  The port's LSTM path keeps the lightweight
// `ExtractedWord`/`extracted` model; these types are the explicit bridge the
// legacy `reject.cpp`, `docqual.cpp` and `fixspace.cpp` ports need.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::unicharset::{INVALID_UNICHAR_ID, Unicharset};

use crate::dict::runtime::{DOC_DAWG_PERM, NO_PERM, PermuterType};

/// `kBlnXHeight` / `kBlnBaselineOffset` (normalis.h).
pub const K_BLN_X_HEIGHT: f32 = 64.0;
pub const K_BLN_BASELINE_OFFSET: f32 = 64.0;

/// `TBOX` — y-up, exactly like the C++ (bottom <= top).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TBox {
    pub left: i32,
    pub bottom: i32,
    pub right: i32,
    pub top: i32,
}

impl TBox {
    pub fn new(left: i32, bottom: i32, right: i32, top: i32) -> Self {
        TBox {
            left,
            bottom,
            right,
            top,
        }
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.top - self.bottom
    }
    pub fn x_overlap(&self, other: &TBox) -> bool {
        self.left < other.right && other.left < self.right
    }
    pub fn major_x_overlap(&self, other: &TBox) -> bool {
        let overlap = self.right.min(other.right) - self.left.max(other.left);
        overlap > 0 && overlap * 2 > self.width().min(other.width())
    }
    pub fn union(&self, other: &TBox) -> TBox {
        TBox {
            left: self.left.min(other.left),
            bottom: self.bottom.min(other.bottom),
            right: self.right.max(other.right),
            top: self.top.max(other.top),
        }
    }
}

/// `DENORM` scales.
#[derive(Clone, Copy, Debug)]
pub struct Denorm {
    pub x_scale: f32,
    pub y_scale: f32,
}

impl Default for Denorm {
    fn default() -> Self {
        Denorm {
            x_scale: 1.0,
            y_scale: 1.0,
        }
    }
}

/// A `TBLOB`: its box and the boxes of its outlines.
#[derive(Clone, Debug, Default)]
pub struct BlobShape {
    pub bbox: TBox,
    pub outlines: Vec<TBox>,
}

impl BlobShape {
    pub fn new(bbox: TBox) -> Self {
        BlobShape {
            bbox,
            outlines: vec![bbox],
        }
    }
    pub fn num_outlines(&self) -> usize {
        self.outlines.len()
    }
}

/// `WERD_CHOICE`: unichar ids plus the classifier statistics.
#[derive(Clone, Debug)]
pub struct WerdChoice {
    pub unichar_ids: Vec<i32>,
    pub certainties: Vec<f32>,
    pub rating: f32,
    pub certainty: f32,
    pub permuter: PermuterType,
    pub dangerous_ambig: bool,
}

impl WerdChoice {
    pub fn new(unichar_ids: Vec<i32>, certainties: Vec<f32>) -> Self {
        let certainty = certainties.iter().copied().fold(f32::MAX, f32::min);
        WerdChoice {
            unichar_ids,
            certainties,
            rating: 0.0,
            certainty,
            permuter: NO_PERM,
            dangerous_ambig: false,
        }
    }

    /// `WERD_CHOICE(const char*, const UNICHARSET&)` — every encodable
    /// unichar in `text`; returns `None` when the string is not encodable.
    pub fn from_text(text: &str, unicharset: &Unicharset) -> Option<Self> {
        let cleaned = unicharset.cleanup(text.as_bytes());
        let mut ids = Vec::new();
        if !unicharset.encode_string(&cleaned, false, &mut ids, None, None)
            || ids.contains(&INVALID_UNICHAR_ID)
        {
            return None;
        }
        let n = ids.len();
        Some(WerdChoice::new(ids, vec![0.0; n]))
    }

    pub fn len(&self) -> usize {
        self.unichar_ids.len()
    }
    pub fn is_empty(&self) -> bool {
        self.unichar_ids.is_empty()
    }
    pub fn unichar_id(&self, i: usize) -> i32 {
        self.unichar_ids[i]
    }
    pub fn certainty_at(&self, i: usize) -> f32 {
        self.certainties[i]
    }
    pub fn set_unichar_id(&mut self, i: usize, id: i32) {
        self.unichar_ids[i] = id;
    }
    pub fn text(&self, unicharset: &Unicharset) -> String {
        self.unichar_ids
            .iter()
            .map(|&id| String::from_utf8_lossy(unicharset.id_to_unichar(id)).into_owned())
            .collect()
    }
    pub fn units(&self, unicharset: &Unicharset) -> Vec<String> {
        self.unichar_ids
            .iter()
            .map(|&id| String::from_utf8_lossy(unicharset.id_to_unichar(id)).into_owned())
            .collect()
    }
    pub fn lengths(&self, unicharset: &Unicharset) -> Vec<usize> {
        self.unichar_ids
            .iter()
            .map(|&id| unicharset.id_to_unichar(id).len())
            .collect()
    }
    pub fn contains_non_1_digit(&self, unicharset: &Unicharset) -> bool {
        self.unichar_ids.iter().any(|&id| {
            let is_one = unicharset.eq(id, "1");
            unicharset.get_isdigit(id) && !is_one
        })
    }
    pub fn alpha_count(&self, unicharset: &Unicharset) -> i32 {
        self.unichar_ids
            .iter()
            .filter(|&&id| unicharset.get_isalpha(id))
            .count() as i32
    }
}

/// `REJ_FLAGS` (rejctmap.h) in declaration order.
pub const R_TESS_FAILURE: u32 = 0;
pub const R_SMALL_XHT: u32 = 1;
pub const R_EDGE_CHAR: u32 = 2;
pub const R_1IL_CONFLICT: u32 = 3;
pub const R_POSTNN_1IL: u32 = 4;
pub const R_REJ_CBLOB: u32 = 5;
pub const R_MM_REJECT: u32 = 6;
pub const R_BAD_REPETITION: u32 = 7;
pub const R_POOR_MATCH: u32 = 8;
pub const R_NOT_TESS_ACCEPTED: u32 = 9;
pub const R_CONTAINS_BLANKS: u32 = 10;
pub const R_BAD_PERMUTER: u32 = 11;
pub const R_HYPHEN: u32 = 12;
pub const R_DUBIOUS: u32 = 13;
pub const R_NO_ALPHANUMS: u32 = 14;
pub const R_MOSTLY_REJ: u32 = 15;
pub const R_XHT_FIXUP: u32 = 16;
pub const R_BAD_QUALITY: u32 = 17;
pub const R_DOC_REJ: u32 = 18;
pub const R_BLOCK_REJ: u32 = 19;
pub const R_ROW_REJ: u32 = 20;
pub const R_UNLV_REJ: u32 = 21;
pub const R_NN_ACCEPT: u32 = 22;
pub const R_HYPHEN_ACCEPT: u32 = 23;
pub const R_MM_ACCEPT: u32 = 24;
pub const R_QUALITY_ACCEPT: u32 = 25;
pub const R_MINIMAL_REJ_ACCEPT: u32 = 26;

pub const MAP_ACCEPT: char = '1';
pub const MAP_REJECT_PERM: char = '0';
pub const MAP_REJECT_TEMP: char = '2';
pub const MAP_REJECT_POTENTIAL: char = '3';

/// `REJ` — the temporal flag set per character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rej {
    flags: u32,
}

impl Rej {
    pub fn flag(&self, f: u32) -> bool {
        self.flags & (1 << f) != 0
    }
    pub fn set_flag(&mut self, f: u32) {
        self.flags |= 1 << f;
    }

    pub fn perm_rejected(&self) -> bool {
        self.flag(R_TESS_FAILURE)
            || self.flag(R_SMALL_XHT)
            || self.flag(R_EDGE_CHAR)
            || self.flag(R_1IL_CONFLICT)
            || self.flag(R_POSTNN_1IL)
            || self.flag(R_REJ_CBLOB)
            || self.flag(R_BAD_REPETITION)
            || self.flag(R_MM_REJECT)
    }

    fn rej_before_nn_accept(&self) -> bool {
        self.flag(R_POOR_MATCH)
            || self.flag(R_NOT_TESS_ACCEPTED)
            || self.flag(R_CONTAINS_BLANKS)
            || self.flag(R_BAD_PERMUTER)
    }
    fn rej_between_nn_and_mm(&self) -> bool {
        self.flag(R_HYPHEN)
            || self.flag(R_DUBIOUS)
            || self.flag(R_NO_ALPHANUMS)
            || self.flag(R_MOSTLY_REJ)
            || self.flag(R_XHT_FIXUP)
    }
    fn rej_between_mm_and_quality_accept(&self) -> bool {
        self.flag(R_BAD_QUALITY)
    }
    fn rej_between_quality_and_minimal_rej_accept(&self) -> bool {
        self.flag(R_DOC_REJ)
            || self.flag(R_BLOCK_REJ)
            || self.flag(R_ROW_REJ)
            || self.flag(R_UNLV_REJ)
    }
    fn rej_before_mm_accept(&self) -> bool {
        self.rej_between_nn_and_mm()
            || (self.rej_before_nn_accept()
                && !self.flag(R_NN_ACCEPT)
                && !self.flag(R_HYPHEN_ACCEPT))
    }
    fn rej_before_quality_accept(&self) -> bool {
        self.rej_between_mm_and_quality_accept()
            || (!self.flag(R_MM_ACCEPT) && self.rej_before_mm_accept())
    }

    pub fn rejected(&self) -> bool {
        if self.flag(R_MINIMAL_REJ_ACCEPT) {
            false
        } else {
            self.perm_rejected()
                || self.rej_between_quality_and_minimal_rej_accept()
                || (!self.flag(R_QUALITY_ACCEPT) && self.rej_before_quality_accept())
        }
    }

    pub fn accept_if_good_quality(&self) -> bool {
        self.rejected()
            && !self.perm_rejected()
            && self.flag(R_BAD_PERMUTER)
            && !self.flag(R_POOR_MATCH)
            && !self.flag(R_NOT_TESS_ACCEPTED)
            && !self.flag(R_CONTAINS_BLANKS)
            && !self.rej_between_nn_and_mm()
            && !self.rej_between_mm_and_quality_accept()
            && !self.rej_between_quality_and_minimal_rej_accept()
    }

    pub fn accepted(&self) -> bool {
        !self.rejected()
    }
    pub fn recoverable(&self) -> bool {
        self.rejected() && !self.perm_rejected()
    }
    pub fn display_char(&self) -> char {
        if self.perm_rejected() {
            MAP_REJECT_PERM
        } else if self.accept_if_good_quality() {
            MAP_REJECT_POTENTIAL
        } else if self.rejected() {
            MAP_REJECT_TEMP
        } else {
            MAP_ACCEPT
        }
    }
}

macro_rules! rej_setter {
    ($name:ident, $flag:ident) => {
        pub fn $name(&mut self) {
            self.set_flag($flag);
        }
    };
}

#[allow(non_snake_case)]
impl Rej {
    rej_setter!(setrej_tess_failure, R_TESS_FAILURE);
    rej_setter!(setrej_small_xht, R_SMALL_XHT);
    rej_setter!(setrej_edge_char, R_EDGE_CHAR);
    rej_setter!(setrej_1Il_conflict, R_1IL_CONFLICT);
    rej_setter!(setrej_postNN_1Il, R_POSTNN_1IL);
    rej_setter!(setrej_rej_cblob, R_REJ_CBLOB);
    rej_setter!(setrej_mm_reject, R_MM_REJECT);
    rej_setter!(setrej_bad_repetition, R_BAD_REPETITION);
    rej_setter!(setrej_poor_match, R_POOR_MATCH);
    rej_setter!(setrej_not_tess_accepted, R_NOT_TESS_ACCEPTED);
    rej_setter!(setrej_contains_blanks, R_CONTAINS_BLANKS);
    rej_setter!(setrej_bad_permuter, R_BAD_PERMUTER);
    rej_setter!(setrej_hyphen, R_HYPHEN);
    rej_setter!(setrej_dubious, R_DUBIOUS);
    rej_setter!(setrej_no_alphanums, R_NO_ALPHANUMS);
    rej_setter!(setrej_mostly_rej, R_MOSTLY_REJ);
    rej_setter!(setrej_xht_fixup, R_XHT_FIXUP);
    rej_setter!(setrej_bad_quality, R_BAD_QUALITY);
    rej_setter!(setrej_doc_rej, R_DOC_REJ);
    rej_setter!(setrej_block_rej, R_BLOCK_REJ);
    rej_setter!(setrej_row_rej, R_ROW_REJ);
    rej_setter!(setrej_unlv_rej, R_UNLV_REJ);
    rej_setter!(setrej_hyphen_accept, R_HYPHEN_ACCEPT);
    rej_setter!(setrej_nn_accept, R_NN_ACCEPT);
    rej_setter!(setrej_mm_accept, R_MM_ACCEPT);
    rej_setter!(setrej_quality_accept, R_QUALITY_ACCEPT);
    rej_setter!(setrej_minimal_rej_accept, R_MINIMAL_REJ_ACCEPT);
}

/// `REJMAP`.
#[derive(Clone, Debug, Default)]
pub struct RejMap {
    chars: Vec<Rej>,
}

impl RejMap {
    pub fn new(len: usize) -> Self {
        RejMap {
            chars: vec![Rej::default(); len],
        }
    }
    pub fn initialise(&mut self, len: usize) {
        self.chars = vec![Rej::default(); len];
    }
    pub fn length(&self) -> usize {
        self.chars.len()
    }
    pub fn accept_count(&self) -> usize {
        self.chars.iter().filter(|c| c.accepted()).count()
    }
    pub fn reject_count(&self) -> usize {
        self.length() - self.accept_count()
    }
    pub fn recoverable_rejects(&self) -> bool {
        self.chars.iter().any(|c| c.recoverable())
    }
    pub fn quality_recoverable_rejects(&self) -> bool {
        self.chars.iter().any(|c| c.accept_if_good_quality())
    }
    pub fn remove_pos(&mut self, pos: usize) {
        if pos < self.chars.len() {
            self.chars.remove(pos);
        }
    }
    pub fn display_string(&self) -> String {
        self.chars.iter().map(|c| c.display_char()).collect()
    }
}

impl std::ops::Index<usize> for RejMap {
    type Output = Rej;
    fn index(&self, i: usize) -> &Rej {
        &self.chars[i]
    }
}
impl std::ops::IndexMut<usize> for RejMap {
    fn index_mut(&mut self, i: usize) -> &mut Rej {
        &mut self.chars[i]
    }
}

macro_rules! rejmap_word_setter {
    ($name:ident, $rej:ident) => {
        pub fn $name(&mut self) {
            for c in &mut self.chars {
                if c.accepted() {
                    c.$rej();
                }
            }
        }
    };
}

impl RejMap {
    pub fn rej_word_small_xht(&mut self) {
        for c in &mut self.chars {
            c.setrej_small_xht();
        }
    }
    pub fn rej_word_tess_failure(&mut self) {
        for c in &mut self.chars {
            c.setrej_tess_failure();
        }
    }
    rejmap_word_setter!(rej_word_not_tess_accepted, setrej_not_tess_accepted);
    rejmap_word_setter!(rej_word_contains_blanks, setrej_contains_blanks);
    rejmap_word_setter!(rej_word_bad_permuter, setrej_bad_permuter);
    rejmap_word_setter!(rej_word_xht_fixup, setrej_xht_fixup);
    rejmap_word_setter!(rej_word_no_alphanums, setrej_no_alphanums);
    rejmap_word_setter!(rej_word_mostly_rej, setrej_mostly_rej);
    rejmap_word_setter!(rej_word_bad_quality, setrej_bad_quality);
    rejmap_word_setter!(rej_word_doc_rej, setrej_doc_rej);
    rejmap_word_setter!(rej_word_block_rej, setrej_block_rej);
    rejmap_word_setter!(rej_word_row_rej, setrej_row_rej);
}

/// `CRUNCH_MODE` (pageres.h).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CrunchMode {
    #[default]
    None,
    KeepSpace,
    LooseSpace,
    Delete,
}

/// `GARBAGE_LEVEL` (docqual.h).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GarbageLevel {
    #[default]
    NeverCrunch,
    Ok,
    Dodgy,
    Terrible,
}

/// `ACCEPTABLE_WERD_TYPE` (control.h).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AcceptableWordType {
    #[default]
    Unacceptable,
    LowerCase,
    UpperCase,
    InitialCap,
    LcAbbrev,
    UcAbbrev,
}

/// The legacy `WERD_RES` subset the three passes touch.
#[derive(Clone, Debug)]
pub struct WerdResult {
    pub best_choice: WerdChoice,
    pub reject_map: RejMap,
    pub tess_accepted: bool,
    pub tess_failed: bool,
    pub done: bool,
    pub combination: bool,
    pub part_of_combo: bool,
    pub reject_spaces: bool,
    pub unlv_crunch_mode: CrunchMode,
    pub x_height: f32,
    pub denorm: Denorm,
    pub word_box: TBox,
    pub word_space: bool,
    pub bol: bool,
    pub eol: bool,
    pub rep_char: bool,
    pub dont_chop: bool,
    pub fuzzy_non: bool,
    pub fuzzy_sp: bool,
    pub rebuild_blobs: Vec<BlobShape>,
    pub box_word: Vec<TBox>,
    pub bln_boxes: Option<Vec<TBox>>,
}

impl WerdResult {
    pub fn new(choice: WerdChoice) -> Self {
        let len = choice.len();
        WerdResult {
            best_choice: choice,
            reject_map: RejMap::new(len),
            tess_accepted: false,
            tess_failed: false,
            done: false,
            combination: false,
            part_of_combo: false,
            reject_spaces: false,
            unlv_crunch_mode: CrunchMode::None,
            x_height: 0.0,
            denorm: Denorm::default(),
            word_box: TBox::default(),
            word_space: false,
            bol: false,
            eol: false,
            rep_char: false,
            dont_chop: false,
            fuzzy_non: false,
            fuzzy_sp: false,
            rebuild_blobs: Vec::new(),
            box_word: Vec::new(),
            bln_boxes: None,
        }
    }

    /// Convenience for tests and drivers: one blob per character.
    pub fn with_boxes(mut self, word_box: TBox) -> Self {
        self.word_box = word_box;
        let n = self.best_choice.len();
        let w = if n == 0 {
            1
        } else {
            word_box.width().max(n as i32) / n as i32
        };
        self.box_word = (0..n)
            .map(|i| {
                TBox::new(
                    word_box.left + i as i32 * w,
                    word_box.bottom,
                    word_box.left + (i as i32 + 1) * w,
                    word_box.top,
                )
            })
            .collect();
        self.rebuild_blobs = self.box_word.iter().map(|b| BlobShape::new(*b)).collect();
        self
    }

    pub fn text(&self, unicharset: &Unicharset) -> String {
        self.best_choice.text(unicharset)
    }
}

/// `ROW_RES`.
#[derive(Clone, Debug, Default)]
pub struct RowRes {
    pub words: Vec<WerdResult>,
    pub char_count: i32,
    pub rej_count: i32,
    pub whole_word_rej_count: i32,
}

/// `BLOCK_RES`.
#[derive(Clone, Debug, Default)]
pub struct BlockRes {
    pub rows: Vec<RowRes>,
    pub char_count: i32,
    pub rej_count: i32,
    pub index: i32,
}

/// `PAGE_RES`.
#[derive(Clone, Debug, Default)]
pub struct PageRes {
    pub blocks: Vec<BlockRes>,
    pub char_count: i32,
    pub rej_count: i32,
    pub rejected: bool,
}

impl PageRes {
    /// `PAGE_RES_IT::rej_stat_word` across the page.
    pub fn recompute_stats(&mut self) {
        self.char_count = 0;
        self.rej_count = 0;
        for block in &mut self.blocks {
            block.char_count = 0;
            block.rej_count = 0;
            for row in &mut block.rows {
                row.char_count = 0;
                row.rej_count = 0;
                row.whole_word_rej_count = 0;
                for word in &row.words {
                    let len = word.reject_map.length() as i32;
                    let rej = word.reject_map.reject_count() as i32;
                    row.char_count += len;
                    row.rej_count += rej;
                    if len > 0 && rej == len {
                        row.whole_word_rej_count += rej;
                    }
                    block.char_count += len;
                    block.rej_count += rej;
                    self.char_count += len;
                    self.rej_count += rej;
                }
            }
        }
    }
}

/// The `Tesseract`/`Dict` parameters the legacy passes read. Defaults mirror
/// `tesseractclass.cpp`.
#[derive(Clone, Debug)]
pub struct LegacyParams {
    pub tessedit_reject_mode: i32,
    pub min_sane_x_ht_pixels: i32,
    pub rej_use_tess_accepted: bool,
    pub rej_use_tess_blanks: bool,
    pub rej_use_good_perm: bool,
    pub rej_use_sensible_wd: bool,
    pub rej_alphas_in_number_perm: bool,
    pub tessedit_image_border: i32,
    pub rej_trust_doc_dawg: bool,
    pub rej_1il_use_dict_word: bool,
    pub rej_1il_trust_permuter_type: bool,
    pub rej_whole_of_mostly_reject_word_fract: f32,
    pub tessedit_lower_flip_hyphen: f32,
    pub tessedit_upper_flip_hyphen: f32,
    pub tessedit_flip_0o: bool,
    pub conflict_set_i_l_1: String,
    pub ok_repeated_ch_non_alphanum_wds: String,
    pub numeric_punctuation: String,
    pub chs_leading_punct: String,
    pub chs_trailing_punct1: String,
    pub chs_trailing_punct2: String,
    pub quality_min_initial_alphas_reqd: i32,
    pub tessedit_good_quality_unrej: bool,
    pub quality_rej_pc: f32,
    pub quality_blob_pc: f32,
    pub quality_outline_pc: f32,
    pub quality_char_pc: f32,
    pub bland_unrej: bool,
    pub quality_rowrej_pc: f32,
    pub tessedit_unrej_any_wd: bool,
    pub tessedit_reject_bad_qual_wds: bool,
    pub tessedit_test_adaption: bool,
    pub tessedit_reject_doc_percent: f32,
    pub tessedit_reject_block_percent: f32,
    pub tessedit_reject_row_percent: f32,
    pub tessedit_whole_wd_rej_row_percent: f32,
    pub tessedit_preserve_blk_rej_perfect_wds: bool,
    pub tessedit_preserve_row_rej_perfect_wds: bool,
    pub tessedit_preserve_min_wd_len: i32,
    pub tessedit_dont_blkrej_good_wds: bool,
    pub tessedit_dont_rowrej_good_wds: bool,
    pub tessedit_use_reject_spaces: bool,
    pub tessedit_row_rej_good_docs: bool,
    pub tessedit_good_doc_still_rowrej_wd: f32,
    pub outlines_odd: String,
    pub outlines_2: String,
    pub unlv_tilde_crunching: bool,
    pub crunch_terrible_rating: f32,
    pub crunch_terrible_garbage: bool,
    pub crunch_poor_garbage_cert: f32,
    pub crunch_poor_garbage_rate: f32,
    pub crunch_pot_poor_rate: f32,
    pub crunch_pot_poor_cert: f32,
    pub crunch_del_rating: f32,
    pub crunch_del_cert: f32,
    pub crunch_del_min_ht: f32,
    pub crunch_del_max_ht: f32,
    pub crunch_del_min_width: f32,
    pub crunch_del_low_word: f32,
    pub crunch_del_high_word: f32,
    pub crunch_small_outlines_size: f32,
    pub crunch_rating_max: i32,
    pub crunch_pot_indicators: i32,
    pub crunch_include_numerals: bool,
    pub crunch_leave_ok_strings: bool,
    pub crunch_accept_ok: bool,
    pub crunch_long_repetitions: i32,
    pub crunch_leave_lc_strings: i32,
    pub crunch_leave_uc_strings: i32,
    pub crunch_leave_accept_strings: bool,
    pub crunch_early_convert_bad_unlv_chs: bool,
    pub crunch_early_merge_tess_fails: bool,
    pub tessedit_prefer_joined_punct: bool,
    pub tessedit_fix_fuzzy_spaces: bool,
    pub fixsp_done_mode: i32,
    pub fixsp_small_outlines_size: f32,
    pub fixsp_non_noise_limit: i32,
}

impl Default for LegacyParams {
    fn default() -> Self {
        LegacyParams {
            tessedit_reject_mode: 0,
            min_sane_x_ht_pixels: 8,
            rej_use_tess_accepted: true,
            rej_use_tess_blanks: true,
            rej_use_good_perm: true,
            rej_use_sensible_wd: false,
            rej_alphas_in_number_perm: false,
            tessedit_image_border: 2,
            rej_trust_doc_dawg: false,
            rej_1il_use_dict_word: false,
            rej_1il_trust_permuter_type: true,
            rej_whole_of_mostly_reject_word_fract: 0.85,
            tessedit_lower_flip_hyphen: 1.5,
            tessedit_upper_flip_hyphen: 1.8,
            tessedit_flip_0o: true,
            conflict_set_i_l_1: "Il1[]".into(),
            ok_repeated_ch_non_alphanum_wds: "-?*\u{075}".into(),
            numeric_punctuation: ".,".into(),
            chs_leading_punct: "('`\"".into(),
            chs_trailing_punct1: ").,;:?!".into(),
            chs_trailing_punct2: ")'`\"".into(),
            quality_min_initial_alphas_reqd: 2,
            tessedit_good_quality_unrej: true,
            quality_rej_pc: 0.08,
            quality_blob_pc: 0.0,
            quality_outline_pc: 1.0,
            quality_char_pc: 0.95,
            bland_unrej: false,
            quality_rowrej_pc: 1.1,
            tessedit_unrej_any_wd: false,
            tessedit_reject_bad_qual_wds: true,
            tessedit_test_adaption: false,
            tessedit_reject_doc_percent: 65.0,
            tessedit_reject_block_percent: 45.0,
            tessedit_reject_row_percent: 40.0,
            tessedit_whole_wd_rej_row_percent: 70.0,
            tessedit_preserve_blk_rej_perfect_wds: true,
            tessedit_preserve_row_rej_perfect_wds: true,
            tessedit_preserve_min_wd_len: 2,
            tessedit_dont_blkrej_good_wds: false,
            tessedit_dont_rowrej_good_wds: false,
            tessedit_use_reject_spaces: true,
            tessedit_row_rej_good_docs: true,
            tessedit_good_doc_still_rowrej_wd: 1.1,
            outlines_odd: "%| ".into(),
            outlines_2: "ij!?%\":;".into(),
            unlv_tilde_crunching: false,
            crunch_terrible_rating: 80.0,
            crunch_terrible_garbage: true,
            crunch_poor_garbage_cert: -9.0,
            crunch_poor_garbage_rate: 60.0,
            crunch_pot_poor_rate: 40.0,
            crunch_pot_poor_cert: -8.0,
            crunch_del_rating: 60.0,
            crunch_del_cert: -10.0,
            crunch_del_min_ht: 0.7,
            crunch_del_max_ht: 3.0,
            crunch_del_min_width: 3.0,
            crunch_del_low_word: 0.5,
            crunch_del_high_word: 1.5,
            crunch_small_outlines_size: 0.6,
            crunch_rating_max: 10,
            crunch_pot_indicators: 1,
            crunch_include_numerals: false,
            crunch_leave_ok_strings: true,
            crunch_accept_ok: true,
            crunch_long_repetitions: 3,
            crunch_leave_lc_strings: 4,
            crunch_leave_uc_strings: 4,
            crunch_leave_accept_strings: false,
            crunch_early_convert_bad_unlv_chs: false,
            crunch_early_merge_tess_fails: true,
            tessedit_prefer_joined_punct: false,
            tessedit_fix_fuzzy_spaces: true,
            fixsp_done_mode: 1,
            fixsp_small_outlines_size: 0.28,
            fixsp_non_noise_limit: 1,
        }
    }
}

/// The dictionary lookup the legacy passes use (`Tesseract::dict_word`).
pub trait DictProbe {
    fn valid_word(&self, ids: &[i32], numbers_ok: bool, unicharset: &Unicharset) -> PermuterType;
}

impl DictProbe for crate::dict::runtime::Dict {
    fn valid_word(&self, ids: &[i32], numbers_ok: bool, unicharset: &Unicharset) -> PermuterType {
        crate::dict::runtime::Dict::valid_word(self, ids, numbers_ok, unicharset)
    }
}

/// A dictionary lookup that only knows a set of literal words (tests and
/// callers without a loaded dawg set).
#[derive(Clone, Debug, Default)]
pub struct WordSet {
    words: Vec<Vec<i32>>,
    pub permuter: PermuterType,
}

impl WordSet {
    pub fn new(words: &[&str], unicharset: &Unicharset, permuter: PermuterType) -> Self {
        let mut set = WordSet {
            words: Vec::new(),
            permuter,
        };
        for w in words {
            if let Some(choice) = WerdChoice::from_text(w, unicharset) {
                set.words.push(choice.unichar_ids);
            }
        }
        set
    }
}

impl DictProbe for WordSet {
    fn valid_word(&self, ids: &[i32], _numbers_ok: bool, _unicharset: &Unicharset) -> PermuterType {
        if self.words.iter().any(|w| w == ids) {
            self.permuter
        } else {
            NO_PERM
        }
    }
}

/// `Tesseract::safe_dict_word` (reject.cpp:591): the document dawg does not
/// count as a "safe" dictionary word.
pub fn safe_dict_word(
    word: &WerdChoice,
    unicharset: &Unicharset,
    dict: &dyn DictProbe,
) -> PermuterType {
    let t = dict.valid_word(&word.unichar_ids, false, unicharset);
    if t == DOC_DAWG_PERM { NO_PERM } else { t }
}

/// `acceptable_word_string` (control.cpp) ported over a `WERD_CHOICE`.
pub fn acceptable_word_string(
    unicharset: &Unicharset,
    word: &WerdChoice,
    params: &LegacyParams,
) -> AcceptableWordType {
    let units = word.units(unicharset);
    let ids = &word.unichar_ids;
    if units.len() > 20 {
        return AcceptableWordType::Unacceptable;
    }
    let n = units.len();
    let is = |i: usize, f: fn(&Unicharset, i32) -> bool| -> bool { i < n && f(unicharset, ids[i]) };
    let mut i = 0usize;
    let mut upper_count = 0;
    let mut word_type = AcceptableWordType::Unacceptable;

    // Single leading punctuation char.
    if i < n && units[i].len() == 1 && params.chs_leading_punct.contains(&units[i]) {
        i += 1;
    }
    let leading_punct_count = i;

    // Initial caps.
    while is(i, Unicharset::get_isupper) {
        i += 1;
        upper_count += 1;
    }
    if upper_count > 1 {
        word_type = AcceptableWordType::UpperCase;
    } else {
        while is(i, Unicharset::get_islower) {
            i += 1;
        }
        if (i - leading_punct_count) < params.quality_min_initial_alphas_reqd as usize {
            return check_abbreviation(unicharset, word, word_type);
        }
        // One hyphen in a lower-case word.
        if i < n && units[i] == "-" {
            let h = i;
            i += 1;
            if i < n {
                while is(i, Unicharset::get_islower) {
                    i += 1;
                }
                if i < h + 3 {
                    return check_abbreviation(unicharset, word, word_type);
                }
            }
        } else if i < n && units[i] == "'" && i + 1 < n && units[i + 1] == "s" {
            i += 2;
        }
        word_type = if upper_count > 0 {
            AcceptableWordType::InitialCap
        } else {
            AcceptableWordType::LowerCase
        };
    }

    // Up to two constrained trailing punctuation chars.
    if i < n && units[i].len() == 1 && params.chs_trailing_punct1.contains(&units[i]) {
        i += 1;
    }
    if i < n
        && units[i].len() == 1
        && i > 0
        && units[i - 1] != units[i]
        && params.chs_trailing_punct2.contains(&units[i])
    {
        i += 1;
    }
    if i < n {
        word_type = AcceptableWordType::Unacceptable;
    }
    check_abbreviation(unicharset, word, word_type)
}

fn check_abbreviation(
    unicharset: &Unicharset,
    word: &WerdChoice,
    word_type: AcceptableWordType,
) -> AcceptableWordType {
    if word_type != AcceptableWordType::Unacceptable {
        return word_type;
    }
    let units = word.units(unicharset);
    let ids = &word.unichar_ids;
    let n = units.len();
    let mut offset = 0usize;
    let mut ty = word_type;
    let is_upper = n > 0 && unicharset.get_isupper(ids[0]);
    let is_lower = n > 0 && unicharset.get_islower(ids[0]);
    if is_upper {
        ty = AcceptableWordType::UcAbbrev;
        while offset < n
            && unicharset.get_isupper(ids[offset])
            && offset + 1 < n
            && units[offset + 1] == "."
        {
            offset += 2;
        }
    } else if is_lower {
        ty = AcceptableWordType::LcAbbrev;
        while offset < n
            && unicharset.get_islower(ids[offset])
            && offset + 1 < n
            && units[offset + 1] == "."
        {
            offset += 2;
        }
    }
    if offset != n {
        ty = AcceptableWordType::Unacceptable;
    }
    ty
}

/// `first_alphanum_index`.
pub fn first_alphanum_index(unicharset: &Unicharset, word: &WerdChoice) -> i32 {
    for (i, &id) in word.unichar_ids.iter().enumerate() {
        if unicharset.get_isalpha(id) || unicharset.get_isdigit(id) {
            return i as i32;
        }
    }
    -1
}

/// `first_alphanum_offset` — the byte offset in the word string.
pub fn first_alphanum_offset(unicharset: &Unicharset, word: &WerdChoice) -> i32 {
    let units = word.units(unicharset);
    let mut offset = 0i32;
    for (i, &id) in word.unichar_ids.iter().enumerate() {
        if unicharset.get_isalpha(id) || unicharset.get_isdigit(id) {
            return offset;
        }
        offset += units[i].len() as i32;
    }
    -1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn us() -> Unicharset {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/eng.lstm-unicharset"
        ))
        .unwrap();
        let mut u = Unicharset::new();
        u.load(false, &bytes).unwrap();
        u
    }

    #[test]
    fn rej_temporal_order_is_the_cpp_one() {
        let mut r = Rej::default();
        assert!(r.accepted());
        r.setrej_not_tess_accepted();
        assert!(r.rejected());
        assert!(!r.perm_rejected());
        assert!(r.recoverable());
        r.setrej_nn_accept();
        assert!(r.accepted());
        let mut r2 = Rej::default();
        r2.setrej_poor_match();
        assert!(r2.rejected());
        r2.setrej_nn_accept();
        assert!(r2.accepted());
        let mut r = Rej::default();
        r.setrej_bad_quality();
        assert!(r.rejected());
        r.setrej_quality_accept();
        assert!(r.accepted());
        r.setrej_doc_rej();
        assert!(r.rejected());
        r.setrej_minimal_rej_accept();
        assert!(r.accepted());
        let mut r3 = Rej::default();
        r3.setrej_tess_failure();
        assert!(r3.rejected());
        assert!(r3.perm_rejected());
    }

    #[test]
    fn reject_map_counts_and_potential_flags() {
        let mut m = RejMap::new(3);
        m[0].setrej_bad_permuter();
        assert_eq!(m.reject_count(), 1);
        assert!(m.quality_recoverable_rejects());
        m[1].setrej_nn_accept();
        m[2].setrej_small_xht();
        assert_eq!(m.accept_count(), 1);
        assert_eq!(m.reject_count(), 2);
        assert_eq!(m.display_string(), "310");
    }

    #[test]
    fn acceptable_word_types_match_the_cpp_grammar() {
        let u = us();
        let p = LegacyParams::default();
        let ty = |s: &str| acceptable_word_string(&u, &WerdChoice::from_text(s, &u).unwrap(), &p);
        assert_eq!(ty("hello"), AcceptableWordType::LowerCase);
        assert_eq!(ty("Hello"), AcceptableWordType::InitialCap);
        assert_eq!(ty("HELLO"), AcceptableWordType::UpperCase);
        assert_eq!(ty("(hello)"), AcceptableWordType::LowerCase);
        assert_eq!(ty("hello-world"), AcceptableWordType::LowerCase);
        assert_eq!(ty("A.B.C."), AcceptableWordType::UcAbbrev);
        assert_eq!(ty("a.b.c."), AcceptableWordType::LcAbbrev);
        assert_eq!(ty("h3llo"), AcceptableWordType::Unacceptable);
        assert_eq!(ty("hello."), AcceptableWordType::LowerCase);
        // The first trailing punct consumes `)`, and `.` is not in the
        // second (constrained) trailing set.
        assert_eq!(ty("(hello)."), AcceptableWordType::Unacceptable);
        assert_eq!(ty("hello!"), AcceptableWordType::LowerCase);
        assert_eq!(ty("hello's"), AcceptableWordType::LowerCase);
        assert_eq!(ty("hello-world"), AcceptableWordType::LowerCase);
        assert_eq!(ty("hello1"), AcceptableWordType::Unacceptable);
        assert_eq!(ty("(hello))"), AcceptableWordType::Unacceptable);
        assert_eq!(ty("a"), AcceptableWordType::Unacceptable);
        assert_eq!(ty(""), AcceptableWordType::Unacceptable);
        assert_eq!(
            ty("abcdefghijklmnopqrstu"),
            AcceptableWordType::Unacceptable
        );
    }

    #[test]
    fn box_helpers_are_y_up_and_union() {
        let a = TBox::new(0, 0, 10, 10);
        let b = TBox::new(5, 5, 20, 30);
        assert_eq!(a.width(), 10);
        assert_eq!(b.height(), 25);
        assert!(a.x_overlap(&b));
        // Half-overlap is not "major" (the C++ uses a strict >).
        assert!(!a.major_x_overlap(&b));
        assert!(a.major_x_overlap(&TBox::new(2, 5, 20, 30)));
        assert_eq!(a.union(&b), TBox::new(0, 0, 20, 30));
        assert!(!a.x_overlap(&TBox::new(20, 0, 30, 10)));
    }

    #[test]
    fn denorm_and_word_set_default_to_a_null_probe() {
        let u = us();
        let dict = WordSet::default();
        let w = WerdChoice::from_text("hello", &u).unwrap();
        assert_eq!(dict.valid_word(&w.unichar_ids, false, &u), NO_PERM);
        assert_eq!(Denorm::default().x_scale, 1.0);
        assert_eq!(Denorm::default().y_scale, 1.0);
    }

    #[test]
    fn word_choice_helpers_round_trip() {
        let u = us();
        let w = WerdChoice::from_text("Il1", &u).unwrap();
        assert_eq!(w.len(), 3);
        assert_eq!(w.text(&u), "Il1");
        assert_eq!(first_alphanum_index(&u, &w), 0);
        assert_eq!(first_alphanum_offset(&u, &w), 0);
        assert!(!w.contains_non_1_digit(&u));
        assert_eq!(w.alpha_count(&u), 2);
    }
}
