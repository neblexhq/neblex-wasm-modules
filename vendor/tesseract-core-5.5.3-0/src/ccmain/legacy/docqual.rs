// Port of ccmain/docqual.cpp — document/row/block quality rejection, the
// blob/outline metrics, and the UNLV tilde-crunch helpers.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::unicharset::Unicharset;
use crate::dict::runtime::{FREQ_DAWG_PERM, NUMBER_PERM, SYSTEM_DAWG_PERM, USER_DAWG_PERM};

use super::model::{
    AcceptableWordType, BlobShape, CrunchMode, DictProbe, GarbageLevel, K_BLN_BASELINE_OFFSET,
    K_BLN_X_HEIGHT, LegacyParams, PageRes, WerdResult, acceptable_word_string, safe_dict_word,
};

/// `Tesseract::word_blob_quality`: how many blobs in `box_word` match the
/// rebuild word. The C++ uses `BLN_BOX`'s matched-blob list; the port compares
/// the parallel boxes, which is the same count for the one-box-per-blob model.
pub fn word_blob_quality(word: &WerdResult) -> i32 {
    let Some(boxes) = &word.bln_boxes else {
        return 0;
    };
    if word.rebuild_blobs.is_empty() {
        return 0;
    }
    boxes
        .iter()
        .zip(word.rebuild_blobs.iter())
        .filter(|(b, blob)| **b == blob.bbox)
        .count() as i32
}

/// `Tesseract::word_outline_errs`: sum of outline-count deviations.
pub fn word_outline_errs(word: &WerdResult, unicharset: &Unicharset, params: &LegacyParams) -> i32 {
    let mut err = 0;
    let units = word.best_choice.units(unicharset);
    for (b, blob) in word.rebuild_blobs.iter().enumerate() {
        let c = units.get(b).and_then(|s| s.chars().next()).unwrap_or('\0');
        err += count_outline_errs(c, blob.num_outlines() as i32, params);
    }
    err
}

/// `Tesseract::word_char_quality`.
///
/// Tesseract 5.5.3 passes `*match_count`/`*accepted_match_count` through
/// `std::bind` by value, so its counters never escape the callback. The port
/// implements the documented counters (the ones `repeated_nonalphanum_wd`
/// and the preserve-good-word checks are written against).
pub fn word_char_quality(word: &WerdResult, match_count: &mut i32, accepted_match_count: &mut i32) {
    *match_count = 0;
    *accepted_match_count = 0;
    let Some(boxes) = &word.bln_boxes else {
        return;
    };
    if word.rebuild_blobs.is_empty() {
        return;
    }
    for (i, (b, blob)) in boxes.iter().zip(word.rebuild_blobs.iter()).enumerate() {
        if *b == blob.bbox {
            *match_count += 1;
            if i < word.reject_map.length() && word.reject_map[i].accepted() {
                *accepted_match_count += 1;
            }
        }
    }
}

/// `Tesseract::unrej_good_chs`.
///
/// The 5.5.3 source tests `rebuild_word->blobs.empty()` (an inverted guard
/// that makes the function unreachable); the port follows the comment and
/// `unrej_good_quality_words` and indeed unrejects matching chars.
pub fn unrej_good_chs(word: &mut WerdResult) {
    let Some(boxes) = &word.bln_boxes else {
        return;
    };
    if word.rebuild_blobs.is_empty() {
        return;
    }
    for (i, (b, blob)) in boxes.iter().zip(word.rebuild_blobs.iter()).enumerate() {
        if *b == blob.bbox
            && i < word.reject_map.length()
            && word.reject_map[i].accept_if_good_quality()
        {
            word.reject_map[i].setrej_quality_accept();
        }
    }
}

/// `Tesseract::count_outline_errs`.
pub fn count_outline_errs(c: char, outline_count: i32, params: &LegacyParams) -> i32 {
    if params.outlines_odd.contains(c) {
        0
    } else if params.outlines_2.contains(c) {
        (outline_count - 2).abs()
    } else {
        (outline_count - 1).abs()
    }
}

/// `Tesseract::quality_based_rejection`.
pub fn quality_based_rejection(
    page: &mut PageRes,
    good_quality_doc: bool,
    unicharset: &Unicharset,
    params: &LegacyParams,
    dict: &dyn DictProbe,
) {
    if params.tessedit_good_quality_unrej && good_quality_doc {
        unrej_good_quality_words(page, unicharset, params, dict);
    }
    doc_and_block_rejection(page, good_quality_doc, unicharset, params, dict);
    if params.unlv_tilde_crunching {
        tilde_crunch(page, unicharset, params, dict);
        tilde_delete(page, unicharset, params);
    }
}

/// `Tesseract::unrej_good_quality_words`.
pub fn unrej_good_quality_words(
    page: &mut PageRes,
    unicharset: &Unicharset,
    params: &LegacyParams,
    _dict: &dyn DictProbe,
) {
    for block in &mut page.blocks {
        for row in &mut block.rows {
            if params.bland_unrej {
                for word in &mut row.words {
                    for i in 0..word.reject_map.length() {
                        if word.reject_map[i].accept_if_good_quality() {
                            word.reject_map[i].setrej_quality_accept();
                        }
                    }
                }
            } else if row.char_count > 0
                && (row.rej_count as f32 / row.char_count as f32) <= params.quality_rowrej_pc
            {
                for word in &mut row.words {
                    if word.reject_map.quality_recoverable_rejects()
                        && (params.tessedit_unrej_any_wd
                            || acceptable_word_string(unicharset, &word.best_choice, params)
                                != AcceptableWordType::Unacceptable)
                    {
                        unrej_good_chs(word);
                    }
                }
            }
        }
    }
    page.recompute_stats();
}

fn word_is_preserved(
    word: &mut WerdResult,
    min_len: i32,
    dont_rej_good: bool,
    unicharset: &Unicharset,
    params: &LegacyParams,
) -> bool {
    if word.reject_map.length() as i32 >= min_len
        && dont_rej_good
        && acceptable_word_string(unicharset, &word.best_choice, params)
            != AcceptableWordType::Unacceptable
    {
        let (mut quality, mut accepted) = (0, 0);
        word_char_quality(word, &mut quality, &mut accepted);
        quality == word.reject_map.length() as i32
    } else {
        false
    }
}

/// `Tesseract::doc_and_block_rejection`.
pub fn doc_and_block_rejection(
    page: &mut PageRes,
    good_quality_doc: bool,
    unicharset: &Unicharset,
    params: &LegacyParams,
    _dict: &dyn DictProbe,
) {
    let page_rej = if page.char_count > 0 {
        page.rej_count as f64 * 100.0 / page.char_count as f64
    } else {
        0.0
    };
    if page_rej > params.tessedit_reject_doc_percent as f64 {
        reject_whole_page(page);
        return;
    }

    for bi in 0..page.blocks.len() {
        let block_rej = if page.blocks[bi].char_count > 0 {
            page.blocks[bi].rej_count as f64 * 100.0 / page.blocks[bi].char_count as f64
        } else {
            0.0
        };
        if block_rej > params.tessedit_reject_block_percent as f64 {
            let mut prev_word_rejected = false;
            let mut prev_ri = usize::MAX;
            for ri in 0..page.blocks[bi].rows.len() {
                // `page_res_it.prev_row() == page_res_it.row()`: don't carry
                // the rejection across a row boundary.
                if ri != prev_ri {
                    prev_ri = ri;
                    prev_word_rejected = false;
                }
                for wi in 0..page.blocks[bi].rows[ri].words.len() {
                    let word = &mut page.blocks[bi].rows[ri].words[wi];
                    let mut rej_word = if params.tessedit_preserve_blk_rej_perfect_wds {
                        word.reject_map.reject_count() > 0
                            || (word.reject_map.length() as i32)
                                < params.tessedit_preserve_min_wd_len
                    } else {
                        true
                    };
                    if rej_word
                        && word_is_preserved(
                            word,
                            params.tessedit_preserve_min_wd_len,
                            params.tessedit_dont_blkrej_good_wds,
                            unicharset,
                            params,
                        )
                    {
                        rej_word = false;
                    }
                    if rej_word {
                        if params.tessedit_use_reject_spaces
                            && prev_word_rejected
                            && word.word_space
                        {
                            word.reject_spaces = true;
                        }
                        word.reject_map.rej_word_block_rej();
                    }
                    prev_word_rejected = rej_word;
                }
            }
        } else {
            for ri in 0..page.blocks[bi].rows.len() {
                let (row_char, row_rej, whole) = {
                    let row = &page.blocks[bi].rows[ri];
                    (row.char_count, row.rej_count, row.whole_word_rej_count)
                };
                let row_rej_pc = if row_char > 0 {
                    row_rej as f64 * 100.0 / row_char as f64
                } else {
                    0.0
                };
                let whole_pc = if row_rej > 0 {
                    whole as f64 * 100.0 / row_rej as f64
                } else {
                    0.0
                };
                if row_rej_pc > params.tessedit_reject_row_percent as f64
                    && whole_pc < params.tessedit_whole_wd_rej_row_percent as f64
                {
                    let mut prev_word_rejected = false;
                    for wi in 0..page.blocks[bi].rows[ri].words.len() {
                        let word = &mut page.blocks[bi].rows[ri].words[wi];
                        let mut rej_word = if !params.tessedit_row_rej_good_docs && good_quality_doc
                        {
                            word.reject_map.reject_count() as f32
                                / word.reject_map.length().max(1) as f32
                                > params.tessedit_good_doc_still_rowrej_wd
                        } else if params.tessedit_preserve_row_rej_perfect_wds {
                            word.reject_map.reject_count() > 0
                                || (word.reject_map.length() as i32)
                                    < params.tessedit_preserve_min_wd_len
                        } else {
                            true
                        };
                        if rej_word
                            && word_is_preserved(
                                word,
                                params.tessedit_preserve_min_wd_len,
                                params.tessedit_dont_rowrej_good_wds,
                                unicharset,
                                params,
                            )
                        {
                            rej_word = false;
                        }
                        if rej_word {
                            if params.tessedit_use_reject_spaces
                                && prev_word_rejected
                                && word.word_space
                            {
                                word.reject_spaces = true;
                            }
                            word.reject_map.rej_word_row_rej();
                        }
                        prev_word_rejected = rej_word;
                    }
                }
            }
        }
    }
}

/// `reject_whole_page` (docqual.cpp:340).
pub fn reject_whole_page(page: &mut PageRes) {
    for block in &mut page.blocks {
        for row in &mut block.rows {
            for word in &mut row.words {
                word.reject_map.rej_word_doc_rej();
            }
        }
    }
    page.rejected = true;
}

/// `Tesseract::tilde_crunch` (docqual.cpp:355).
pub fn tilde_crunch(
    page: &mut PageRes,
    unicharset: &Unicharset,
    params: &LegacyParams,
    dict: &dyn DictProbe,
) {
    let mut prev_potential_index: Option<(usize, usize, usize)> = None;
    let mut found_terrible_word = false;
    for bi in 0..page.blocks.len() {
        for ri in 0..page.blocks[bi].rows.len() {
            for wi in 0..page.blocks[bi].rows[ri].words.len() {
                let mut set_keep = false;
                let mut is_terrible = false;
                let mut is_potential = false;
                let accept_count;
                {
                    let word = &mut page.blocks[bi].rows[ri].words[wi];
                    if params.crunch_early_convert_bad_unlv_chs {
                        convert_bad_unlv_chs(word, unicharset);
                    }
                    if params.crunch_early_merge_tess_fails {
                        merge_tess_fails(word, unicharset);
                    }
                    accept_count = word.reject_map.accept_count();
                    if accept_count == 0 {
                        let ok_dict_word = safe_dict_word(&word.best_choice, unicharset, dict) > 0;
                        let level = garbage_word(word, ok_dict_word, unicharset, params);
                        if level != GarbageLevel::NeverCrunch
                            && terrible_word_crunch(word, level, unicharset, params)
                        {
                            set_keep = true;
                            is_terrible = true;
                        } else if level != GarbageLevel::NeverCrunch
                            && potential_word_crunch(word, level, ok_dict_word, unicharset, params)
                        {
                            is_potential = true;
                        }
                    }
                }
                if accept_count != 0 {
                    found_terrible_word = false;
                    prev_potential_index = None;
                } else if is_terrible {
                    page.blocks[bi].rows[ri].words[wi].unlv_crunch_mode = CrunchMode::KeepSpace;
                    if let Some((pb, pr, pw)) = prev_potential_index {
                        mark_range(page, pb, pr, pw, bi, ri, wi);
                    }
                    prev_potential_index = None;
                    found_terrible_word = true;
                } else if is_potential {
                    if found_terrible_word {
                        page.blocks[bi].rows[ri].words[wi].unlv_crunch_mode = CrunchMode::KeepSpace;
                    } else if prev_potential_index.is_none() {
                        prev_potential_index = Some((bi, ri, wi));
                    }
                } else {
                    found_terrible_word = false;
                    prev_potential_index = None;
                }
                let _ = set_keep;
            }
        }
    }
}

fn mark_range(
    page: &mut PageRes,
    from_b: usize,
    from_r: usize,
    from_w: usize,
    to_b: usize,
    to_r: usize,
    to_w: usize,
) {
    for bi in from_b..=to_b {
        let r0 = if bi == from_b { from_r } else { 0 };
        let r1 = if bi == to_b {
            to_r
        } else {
            page.blocks[bi].rows.len().saturating_sub(1)
        };
        for ri in r0..=r1 {
            let w0 = if bi == from_b && ri == from_r {
                from_w
            } else {
                0
            };
            let w1 = if bi == to_b && ri == to_r {
                to_w
            } else {
                page.blocks[bi].rows[ri].words.len().saturating_sub(1)
            };
            for wi in w0..=w1 {
                page.blocks[bi].rows[ri].words[wi].unlv_crunch_mode = CrunchMode::KeepSpace;
            }
        }
    }
}

/// `Tesseract::terrible_word_crunch`.
pub fn terrible_word_crunch(
    word: &WerdResult,
    garbage_level: GarbageLevel,
    unicharset: &Unicharset,
    params: &LegacyParams,
) -> bool {
    let text = word.best_choice.text(unicharset);
    let empty_or_spaces = text.is_empty() || text.chars().all(|c| c == ' ');
    let mut crunch_mode = 0;
    if empty_or_spaces {
        crunch_mode = 1;
    } else {
        let mut adjusted_len = word.reject_map.length() as f32;
        if adjusted_len > params.crunch_rating_max as f32 {
            adjusted_len = params.crunch_rating_max as f32;
        }
        let rating_per_ch = word.best_choice.rating / adjusted_len.max(1.0);
        if rating_per_ch > params.crunch_terrible_rating {
            crunch_mode = 2;
        } else if params.crunch_terrible_garbage && garbage_level == GarbageLevel::Terrible {
            crunch_mode = 3;
        } else if word.best_choice.certainty < params.crunch_poor_garbage_cert
            && garbage_level != GarbageLevel::Ok
        {
            crunch_mode = 4;
        } else if rating_per_ch > params.crunch_poor_garbage_rate
            && garbage_level != GarbageLevel::Ok
        {
            crunch_mode = 5;
        }
    }
    crunch_mode > 0
}

/// `Tesseract::potential_word_crunch`.
pub fn potential_word_crunch(
    word: &WerdResult,
    garbage_level: GarbageLevel,
    ok_dict_word: bool,
    unicharset: &Unicharset,
    params: &LegacyParams,
) -> bool {
    let word_crunchable = !params.crunch_leave_accept_strings
        || word.reject_map.length() < 3
        || (acceptable_word_string(unicharset, &word.best_choice, params)
            == AcceptableWordType::Unacceptable
            && !ok_dict_word);
    let mut adjusted_len = word.reject_map.length();
    if adjusted_len > 10 {
        adjusted_len = 10;
    }
    let rating_per_ch = word.best_choice.rating / adjusted_len.max(1) as f32;
    let mut poor = 0;
    if rating_per_ch > params.crunch_pot_poor_rate {
        poor += 1;
    }
    if word_crunchable && word.best_choice.certainty < params.crunch_pot_poor_cert {
        poor += 1;
    }
    if garbage_level != GarbageLevel::Ok {
        poor += 1;
    }
    poor >= params.crunch_pot_indicators
}

/// `Tesseract::tilde_delete`.
pub fn tilde_delete(page: &mut PageRes, unicharset: &Unicharset, params: &LegacyParams) {
    let mut deleting_from_bol = false;
    let mut marked_delete: Option<(usize, usize, usize)> = None;
    for bi in 0..page.blocks.len() {
        for ri in 0..page.blocks[bi].rows.len() {
            for wi in 0..page.blocks[bi].rows[ri].words.len() {
                let (mode, bol, eol) = {
                    let word = &mut page.blocks[bi].rows[ri].words[wi];
                    let mut delete_mode = 0;
                    let mode = word_deletable(word, &mut delete_mode, unicharset, params);
                    (mode, word.bol, word.eol)
                };
                if mode != CrunchMode::None {
                    if bol || deleting_from_bol {
                        page.blocks[bi].rows[ri].words[wi].unlv_crunch_mode = mode;
                        deleting_from_bol = true;
                    } else if eol {
                        if let Some((mb, mr, mw)) = marked_delete {
                            for b in mb..=bi {
                                let r0 = if b == mb { mr } else { 0 };
                                let r1 = if b == bi {
                                    ri
                                } else {
                                    page.blocks[b].rows.len().saturating_sub(1)
                                };
                                for r in r0..=r1 {
                                    let w0 = if b == mb && r == mr { mw } else { 0 };
                                    let w1 = if b == bi && r == ri {
                                        wi
                                    } else {
                                        page.blocks[b].rows[r].words.len().saturating_sub(1)
                                    };
                                    for w in w0..=w1 {
                                        let mut dm = 0;
                                        let m = word_deletable(
                                            &page.blocks[b].rows[r].words[w],
                                            &mut dm,
                                            unicharset,
                                            params,
                                        );
                                        page.blocks[b].rows[r].words[w].unlv_crunch_mode = m;
                                    }
                                }
                            }
                        }
                        page.blocks[bi].rows[ri].words[wi].unlv_crunch_mode = mode;
                        deleting_from_bol = false;
                        marked_delete = None;
                    } else if marked_delete.is_none() {
                        marked_delete = Some((bi, ri, wi));
                    }
                } else {
                    deleting_from_bol = false;
                    marked_delete = None;
                }
                if !params.crunch_early_merge_tess_fails {
                    merge_tess_fails(&mut page.blocks[bi].rows[ri].words[wi], unicharset);
                }
            }
        }
    }
}

/// `Tesseract::convert_bad_unlv_chs`.
pub fn convert_bad_unlv_chs(word: &mut WerdResult, unicharset: &Unicharset) {
    let dash = unicharset.unichar_to_id(b"-");
    let space = unicharset.unichar_to_id(b" ");
    let tilde = unicharset.unichar_to_id(b"~");
    let pow = unicharset.unichar_to_id(b"^");
    for i in 0..word.reject_map.length() {
        let id = word.best_choice.unichar_id(i);
        if id == tilde {
            word.best_choice.set_unichar_id(i, dash);
            if word.reject_map[i].accepted() {
                word.reject_map[i].setrej_unlv_rej();
            }
        }
        if id == pow {
            word.best_choice.set_unichar_id(i, space);
            if word.reject_map[i].accepted() {
                word.reject_map[i].setrej_unlv_rej();
            }
        }
    }
}

/// `WERD_RES::merge_tess_fails` / `MergeAdjacentBlobs`: merge a pair of
/// adjacent spaces into the left one, removing the right char, reject entry,
/// box and blob. The C++ loop advances past a merge, so three spaces become
/// two in one call.
pub fn merge_tess_fails(word: &mut WerdResult, unicharset: &Unicharset) {
    let mut i = 0;
    while i + 1 < word.best_choice.len() {
        let both_spaces = unicharset.eq(word.best_choice.unichar_id(i), " ")
            && unicharset.eq(word.best_choice.unichar_id(i + 1), " ");
        if both_spaces {
            // `MergeAdjacentBlobs`: reject_map.remove_pos(i), then remove
            // unichar id i+1.
            if word.reject_map.length() == word.best_choice.len() {
                word.reject_map.remove_pos(i);
            }
            word.best_choice.unichar_ids.remove(i + 1);
            word.best_choice.certainties.remove(i + 1);
            if i + 1 < word.box_word.len() {
                word.box_word[i] = word.box_word[i].union(&word.box_word[i + 1]);
                word.box_word.remove(i + 1);
            }
            if i + 1 < word.rebuild_blobs.len() {
                let right = word.rebuild_blobs[i + 1].clone();
                word.rebuild_blobs[i].bbox = word.rebuild_blobs[i].bbox.union(&right.bbox);
                word.rebuild_blobs[i].outlines.extend(right.outlines);
                word.rebuild_blobs.remove(i + 1);
            }
            i += 1;
        } else {
            i += 1;
        }
    }
}

/// `Tesseract::garbage_word` (docqual.cpp:610).
pub fn garbage_word(
    word: &WerdResult,
    ok_dict_word: bool,
    unicharset: &Unicharset,
    params: &LegacyParams,
) -> GarbageLevel {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Junk,
        FirstUpper,
        FirstLower,
        FirstNum,
        SubsequentUpper,
        SubsequentLower,
        SubsequentNum,
    }
    let ids = &word.best_choice.unichar_ids;
    let units = word.best_choice.units(unicharset);
    let text = word.best_choice.text(unicharset);
    let mut state = State::Junk;
    let mut len = 0;
    let mut isolated_digits = 0;
    let mut isolated_alphas = 0;
    let mut bad_char_count = 0;
    let mut tess_rejs = 0;
    let mut last_char = -1;
    let mut alpha_repetition_count = 0;
    let mut longest_alpha_repetition_count = 0;
    let mut longest_lower_run_len = 0;
    let mut lower_string_count = 0;
    let mut longest_upper_run_len = 0;
    let mut upper_string_count = 0;
    let mut total_alpha_count = 0;
    let mut total_digit_count = 0;

    for (idx, &id) in ids.iter().enumerate() {
        len += 1;
        if unicharset.get_isupper(id) {
            total_alpha_count += 1;
            match state {
                State::SubsequentUpper | State::FirstUpper => {
                    state = State::SubsequentUpper;
                    upper_string_count += 1;
                    longest_upper_run_len = longest_upper_run_len.max(upper_string_count);
                    if last_char == id {
                        alpha_repetition_count += 1;
                        longest_alpha_repetition_count =
                            longest_alpha_repetition_count.max(alpha_repetition_count);
                    } else {
                        last_char = id;
                        alpha_repetition_count = 1;
                    }
                }
                State::FirstNum => {
                    isolated_digits += 1;
                    state = State::FirstUpper;
                    last_char = id;
                    alpha_repetition_count = 1;
                    upper_string_count = 1;
                }
                _ => {
                    state = State::FirstUpper;
                    last_char = id;
                    alpha_repetition_count = 1;
                    upper_string_count = 1;
                }
            }
        } else if unicharset.get_islower(id) {
            total_alpha_count += 1;
            match state {
                State::SubsequentLower | State::FirstLower => {
                    state = State::SubsequentLower;
                    lower_string_count += 1;
                    longest_lower_run_len = longest_lower_run_len.max(lower_string_count);
                    if last_char == id {
                        alpha_repetition_count += 1;
                        longest_alpha_repetition_count =
                            longest_alpha_repetition_count.max(alpha_repetition_count);
                    } else {
                        last_char = id;
                        alpha_repetition_count = 1;
                    }
                }
                State::FirstNum => {
                    isolated_digits += 1;
                    state = State::FirstLower;
                    last_char = id;
                    alpha_repetition_count = 1;
                    lower_string_count = 1;
                }
                _ => {
                    state = State::FirstLower;
                    last_char = id;
                    alpha_repetition_count = 1;
                    lower_string_count = 1;
                }
            }
        } else if unicharset.get_isdigit(id) {
            total_digit_count += 1;
            match state {
                State::FirstNum => state = State::SubsequentNum,
                State::SubsequentNum => {}
                State::FirstUpper | State::FirstLower => {
                    isolated_alphas += 1;
                    state = State::FirstNum;
                }
                _ => state = State::FirstNum,
            }
        } else {
            if units.get(idx).map(|s| s.as_str()) == Some(" ") {
                tess_rejs += 1;
            } else {
                bad_char_count += 1;
            }
            match state {
                State::FirstNum => isolated_digits += 1,
                State::FirstUpper | State::FirstLower => isolated_alphas += 1,
                _ => {}
            }
            state = State::Junk;
        }
    }

    match state {
        State::FirstNum => isolated_digits += 1,
        State::FirstUpper | State::FirstLower => isolated_alphas += 1,
        _ => {}
    }

    if params.crunch_include_numerals {
        total_alpha_count += total_digit_count - isolated_digits;
    }

    if params.crunch_leave_ok_strings
        && len >= 4
        && 2 * (total_alpha_count - isolated_alphas) > len
        && longest_alpha_repetition_count < params.crunch_long_repetitions
        && ((params.crunch_accept_ok
            && acceptable_word_string(unicharset, &word.best_choice, params)
                != AcceptableWordType::Unacceptable)
            || longest_lower_run_len > params.crunch_leave_lc_strings
            || longest_upper_run_len > params.crunch_leave_uc_strings)
    {
        return GarbageLevel::NeverCrunch;
    }

    let perm = word.best_choice.permuter;
    if word.reject_map.length() > 1
        && !text.contains(' ')
        && (matches!(
            perm,
            SYSTEM_DAWG_PERM | FREQ_DAWG_PERM | USER_DAWG_PERM | NUMBER_PERM
        ) || acceptable_word_string(unicharset, &word.best_choice, params)
            != AcceptableWordType::Unacceptable
            || ok_dict_word)
    {
        return GarbageLevel::Ok;
    }

    let ok_chars = len - bad_char_count - isolated_digits - isolated_alphas - tess_rejs;
    if bad_char_count == 0
        && tess_rejs == 0
        && (len > isolated_digits + isolated_alphas || len <= 2)
    {
        return GarbageLevel::Ok;
    }
    if tess_rejs > ok_chars || (tess_rejs > 0 && (bad_char_count + tess_rejs) * 2 > len) {
        return GarbageLevel::Terrible;
    }
    if len > 4 {
        let dodgy_chars = 2 * tess_rejs + bad_char_count + isolated_digits + isolated_alphas;
        if dodgy_chars > 5 || (dodgy_chars as f32 / len as f32) > 0.5 {
            return GarbageLevel::Dodgy;
        }
        return GarbageLevel::Ok;
    }
    let dodgy_chars = 2 * tess_rejs + bad_char_count;
    if (len == 4 && dodgy_chars > 2) || (len == 3 && dodgy_chars > 2) || dodgy_chars >= len {
        GarbageLevel::Dodgy
    } else {
        GarbageLevel::Ok
    }
}

/// `Tesseract::word_deletable`.
pub fn word_deletable(
    word: &WerdResult,
    delete_mode: &mut i32,
    unicharset: &Unicharset,
    params: &LegacyParams,
) -> CrunchMode {
    let word_len = word.reject_map.length() as i32;
    if word.unlv_crunch_mode == CrunchMode::None {
        *delete_mode = 0;
        return CrunchMode::None;
    }
    if word_len == 0 {
        *delete_mode = 1;
        return CrunchMode::Delete;
    }
    let bb = word
        .rebuild_blobs
        .iter()
        .map(|b| b.bbox)
        .reduce(|a, b| a.union(&b))
        .unwrap_or_default();
    if !word.rebuild_blobs.is_empty() {
        if (bb.height() as f32) < params.crunch_del_min_ht * K_BLN_X_HEIGHT {
            *delete_mode = 4;
            return CrunchMode::Delete;
        }
        if noise_outlines(&word.rebuild_blobs, params) {
            *delete_mode = 5;
            return CrunchMode::Delete;
        }
    }
    if failure_count(word, unicharset) as f32 * 1.5 > word_len as f32 {
        *delete_mode = 2;
        return CrunchMode::LooseSpace;
    }
    if word.best_choice.certainty < params.crunch_del_cert {
        *delete_mode = 7;
        return CrunchMode::LooseSpace;
    }
    let rating_per_ch = word.best_choice.rating / word_len as f32;
    if rating_per_ch > params.crunch_del_rating {
        *delete_mode = 8;
        return CrunchMode::LooseSpace;
    }
    if (bb.top as f32) < K_BLN_BASELINE_OFFSET - params.crunch_del_low_word * K_BLN_X_HEIGHT {
        *delete_mode = 9;
        return CrunchMode::LooseSpace;
    }
    if (bb.bottom as f32) > K_BLN_BASELINE_OFFSET + params.crunch_del_high_word * K_BLN_X_HEIGHT {
        *delete_mode = 10;
        return CrunchMode::LooseSpace;
    }
    if (bb.height() as f32) > params.crunch_del_max_ht * K_BLN_X_HEIGHT {
        *delete_mode = 11;
        return CrunchMode::LooseSpace;
    }
    if (bb.width() as f32) < params.crunch_del_min_width * K_BLN_X_HEIGHT {
        *delete_mode = 3;
        return CrunchMode::LooseSpace;
    }
    *delete_mode = 0;
    CrunchMode::None
}

/// `Tesseract::failure_count`: count spaces in the word.
pub fn failure_count(word: &WerdResult, unicharset: &Unicharset) -> i32 {
    word.best_choice
        .unichar_ids
        .iter()
        .filter(|&&id| unicharset.eq(id, " "))
        .count() as i32
}

/// `Tesseract::noise_outlines`: every outline is smaller than the limit.
pub fn noise_outlines(blobs: &[BlobShape], params: &LegacyParams) -> bool {
    let small_limit = K_BLN_X_HEIGHT * params.crunch_small_outlines_size;
    let mut outline_count = 0;
    let mut small = 0;
    for blob in blobs {
        for outline in &blob.outlines {
            outline_count += 1;
            let max_dimension = outline.height().max(outline.width()) as f32;
            if max_dimension < small_limit {
                small += 1;
            }
        }
    }
    small >= outline_count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccmain::legacy::model::{
        BlobShape, LegacyParams, RejMap, TBox, WerdChoice, WerdResult,
    };
    use crate::dict::runtime::SYSTEM_DAWG_PERM;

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

    fn word(text: &str, u: &Unicharset) -> WerdResult {
        WerdResult::new(WerdChoice::from_text(text, u).unwrap())
    }

    #[test]
    fn outline_errors_use_the_expected_counts() {
        let p = LegacyParams::default();
        assert_eq!(count_outline_errs('a', 1, &p), 0);
        assert_eq!(count_outline_errs('a', 3, &p), 2);
        assert_eq!(count_outline_errs('i', 2, &p), 0);
        assert_eq!(count_outline_errs('%', 7, &p), 0);
    }

    #[test]
    fn blob_quality_counts_matching_boxes() {
        let u = us();
        let mut w = word("ab", &u);
        let b0 = TBox::new(0, 0, 5, 5);
        let b1 = TBox::new(5, 0, 10, 5);
        w.rebuild_blobs = vec![BlobShape::new(b0), BlobShape::new(b1)];
        w.bln_boxes = Some(vec![b0, b1]);
        assert_eq!(word_blob_quality(&w), 2);
        w.bln_boxes = Some(vec![b0, TBox::new(5, 0, 9, 5)]);
        assert_eq!(word_blob_quality(&w), 1);
    }

    #[test]
    fn garbage_word_levels_match_the_cpp_state_machine() {
        let u = us();
        let p = LegacyParams::default();
        let clean = word("hello", &u);
        assert_eq!(
            garbage_word(&clean, false, &u, &p),
            GarbageLevel::NeverCrunch
        );
        let junk = word("|", &u);
        assert_ne!(
            garbage_word(&junk, false, &u, &p),
            GarbageLevel::NeverCrunch
        );
        let mut sensible = word("hello", &u);
        sensible.best_choice.permuter = SYSTEM_DAWG_PERM;
        assert_eq!(
            garbage_word(&sensible, false, &u, &p),
            GarbageLevel::NeverCrunch
        );
    }

    #[test]
    fn word_deletable_uses_the_mode_order() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("abc", &u);
        w.rebuild_blobs = vec![BlobShape::new(TBox::new(0, 0, 200, 50))];
        w.unlv_crunch_mode = CrunchMode::KeepSpace;
        let mut mode = 0;
        assert_eq!(word_deletable(&w, &mut mode, &u, &p), CrunchMode::None);
        w.unlv_crunch_mode = CrunchMode::Delete;
        w.best_choice.certainty = -50.0;
        let m = word_deletable(&w, &mut mode, &u, &p);
        assert_eq!(m, CrunchMode::LooseSpace);
        assert_eq!(mode, 7);
    }

    #[test]
    fn block_rejection_rejects_every_word_in_a_bad_block() {
        let u = us();
        let p = LegacyParams {
            tessedit_reject_doc_percent: 90.0,
            ..Default::default()
        };
        let mut page = PageRes::default();
        let mut w = word("abc", &u);
        w.reject_map = RejMap::new(3);
        w.reject_map[0].setrej_poor_match();
        w.reject_map[1].setrej_poor_match();
        page.blocks.push(crate::ccmain::legacy::model::BlockRes {
            rows: vec![crate::ccmain::legacy::model::RowRes {
                words: vec![w],
                ..Default::default()
            }],
            ..Default::default()
        });
        page.recompute_stats();
        let dict = crate::ccmain::legacy::model::WordSet::default();
        doc_and_block_rejection(&mut page, false, &u, &p, &dict);
        assert_eq!(page.blocks[0].rows[0].words[0].reject_map.reject_count(), 3);
    }

    #[test]
    fn block_reject_spaces_do_not_cross_a_row_boundary() {
        let u = us();
        let p = LegacyParams {
            tessedit_reject_doc_percent: 100.0,
            tessedit_reject_block_percent: 10.0,
            ..Default::default()
        };
        let mut bad = word("a", &u);
        bad.reject_map = RejMap::new(1);
        bad.reject_map[0].setrej_poor_match();
        let mut row2_first = word("b", &u);
        row2_first.reject_map = RejMap::new(1);
        row2_first.reject_map[0].setrej_poor_match();
        row2_first.word_space = true;
        let mut row2_second = word("c", &u);
        row2_second.reject_map = RejMap::new(1);
        row2_second.reject_map[0].setrej_poor_match();
        row2_second.word_space = true;
        let mut page = PageRes {
            blocks: vec![crate::ccmain::legacy::model::BlockRes {
                rows: vec![
                    crate::ccmain::legacy::model::RowRes {
                        words: vec![bad],
                        ..Default::default()
                    },
                    crate::ccmain::legacy::model::RowRes {
                        words: vec![row2_first, row2_second],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        page.recompute_stats();
        let dict = crate::ccmain::legacy::model::WordSet::default();
        doc_and_block_rejection(&mut page, false, &u, &p, &dict);
        assert!(!page.blocks[0].rows[1].words[0].reject_spaces);
        assert!(page.blocks[0].rows[1].words[1].reject_spaces);
    }

    #[test]
    fn convert_bad_unlv_chars_marks_the_change() {
        let u = us();
        let mut w = word("~ ", &u);
        w.reject_map = RejMap::new(2);
        convert_bad_unlv_chs(&mut w, &u);
        assert_eq!(w.best_choice.text(&u), "- ");
        assert!(w.reject_map[0].rejected());
        assert!(w.reject_map[1].accepted());
    }

    #[test]
    fn tilde_crunch_marks_a_terrible_word() {
        let u = us();
        let p = LegacyParams::default();
        let dict = crate::ccmain::legacy::model::WordSet::default();
        let mut w = word("abc", &u);
        w.reject_map = RejMap::new(3);
        for i in 0..3 {
            w.reject_map[i].setrej_poor_match();
        }
        w.best_choice.certainty = -50.0;
        w.best_choice.rating = 500.0;
        let mut page = PageRes {
            blocks: vec![crate::ccmain::legacy::model::BlockRes {
                rows: vec![crate::ccmain::legacy::model::RowRes {
                    words: vec![w],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        tilde_crunch(&mut page, &u, &p, &dict);
        assert_eq!(
            page.blocks[0].rows[0].words[0].unlv_crunch_mode,
            CrunchMode::KeepSpace
        );
    }

    #[test]
    fn word_char_quality_counts_matched_and_accepted_chars() {
        let u = us();
        let mut w = word("ab", &u);
        let b0 = TBox::new(0, 0, 5, 5);
        let b1 = TBox::new(5, 0, 10, 5);
        w.rebuild_blobs = vec![BlobShape::new(b0), BlobShape::new(b1)];
        w.bln_boxes = Some(vec![b0, b1]);
        w.reject_map = RejMap::new(2);
        w.reject_map[1].setrej_poor_match();
        let (mut matched, mut accepted) = (0, 0);
        word_char_quality(&w, &mut matched, &mut accepted);
        assert_eq!((matched, accepted), (2, 1));
    }

    #[test]
    fn word_outline_errs_sums_the_deviation_from_the_expected_count() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("aa", &u);
        let mut b0 = BlobShape::new(TBox::new(0, 0, 5, 5));
        b0.outlines = vec![TBox::new(0, 0, 5, 5)];
        let mut b1 = BlobShape::new(TBox::new(5, 0, 10, 5));
        b1.outlines = vec![TBox::new(5, 0, 10, 5); 3];
        w.rebuild_blobs = vec![b0, b1];
        assert_eq!(word_outline_errs(&w, &u, &p), 2);
    }

    #[test]
    fn unrej_good_chs_accepts_a_potential_reject() {
        let u = us();
        let mut w = word("ab", &u);
        let b0 = TBox::new(0, 0, 5, 5);
        let b1 = TBox::new(5, 0, 10, 5);
        w.rebuild_blobs = vec![BlobShape::new(b0), BlobShape::new(b1)];
        w.bln_boxes = Some(vec![b0, b1]);
        w.reject_map = RejMap::new(2);
        w.reject_map[0].setrej_bad_permuter();
        w.reject_map[1].setrej_bad_permuter();
        assert!(w.reject_map.quality_recoverable_rejects());
        unrej_good_chs(&mut w);
        assert_eq!(w.reject_map.accept_count(), 2);
    }

    #[test]
    fn unrej_good_quality_words_unrejects_in_a_clean_row() {
        let u = us();
        let p = LegacyParams::default();
        let dict = super::super::model::WordSet::default();
        let mut w = word("ab", &u);
        let b0 = TBox::new(0, 0, 5, 5);
        let b1 = TBox::new(5, 0, 10, 5);
        w.rebuild_blobs = vec![BlobShape::new(b0), BlobShape::new(b1)];
        w.bln_boxes = Some(vec![b0, b1]);
        w.reject_map = RejMap::new(2);
        w.reject_map[0].setrej_bad_permuter();
        let mut page = PageRes {
            blocks: vec![crate::ccmain::legacy::model::BlockRes {
                rows: vec![crate::ccmain::legacy::model::RowRes {
                    words: vec![w],
                    char_count: 2,
                    rej_count: 1,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        unrej_good_quality_words(&mut page, &u, &p, &dict);
        assert_eq!(page.blocks[0].rows[0].words[0].reject_map.accept_count(), 2);
        assert_eq!(page.char_count, 2);
        assert_eq!(page.rej_count, 0);
    }

    #[test]
    fn quality_based_rejection_runs_unrej_then_chunk_rejection() {
        let u = us();
        let p = LegacyParams::default();
        let dict = super::super::model::WordSet::default();
        let mut w = word("ab", &u);
        let b0 = TBox::new(0, 0, 5, 5);
        let b1 = TBox::new(5, 0, 10, 5);
        w.rebuild_blobs = vec![BlobShape::new(b0), BlobShape::new(b1)];
        w.bln_boxes = Some(vec![b0, b1]);
        w.reject_map = RejMap::new(2);
        w.reject_map[0].setrej_bad_permuter();
        let mut page = PageRes {
            blocks: vec![crate::ccmain::legacy::model::BlockRes {
                rows: vec![crate::ccmain::legacy::model::RowRes {
                    words: vec![w],
                    char_count: 2,
                    rej_count: 1,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        quality_based_rejection(&mut page, true, &u, &p, &dict);
        assert_eq!(page.blocks[0].rows[0].words[0].reject_map.accept_count(), 2);
        assert!(!page.rejected);
    }

    #[test]
    fn word_deletable_uses_height_noise_and_width() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("abc", &u);
        w.reject_map = RejMap::new(3);
        w.unlv_crunch_mode = CrunchMode::KeepSpace;

        // height 10 < 0.7 * 64.
        w.rebuild_blobs = vec![BlobShape::new(TBox::new(0, 0, 100, 10))];
        let mut mode = 0;
        assert_eq!(word_deletable(&w, &mut mode, &u, &p), CrunchMode::Delete);
        assert_eq!(mode, 4);

        // Tall enough, but every outline is small: noise.
        w.rebuild_blobs = vec![{
            let mut b = BlobShape::new(TBox::new(0, 0, 100, 50));
            b.outlines = vec![TBox::new(0, 0, 5, 5); 3];
            b
        }];
        assert_eq!(word_deletable(&w, &mut mode, &u, &p), CrunchMode::Delete);
        assert_eq!(mode, 5);

        // Solid outline, but the word is narrower than 3 xht.
        w.rebuild_blobs = vec![{
            let mut b = BlobShape::new(TBox::new(0, 20, 10, 70));
            b.outlines = vec![TBox::new(0, 20, 10, 70)];
            b
        }];
        assert_eq!(
            word_deletable(&w, &mut mode, &u, &p),
            CrunchMode::LooseSpace
        );
        assert_eq!(mode, 3);
    }

    #[test]
    fn tilde_delete_handles_bol_and_a_marked_eol_run() {
        let u = us();
        let p = LegacyParams::default();
        let mk = |text: &str, bol: bool, eol: bool| {
            let mut w = word(text, &u);
            w.unlv_crunch_mode = CrunchMode::KeepSpace;
            w.rebuild_blobs = vec![BlobShape::new(TBox::new(0, 0, 100, 10))];
            w.bol = bol;
            w.eol = eol;
            w
        };
        let mut page = PageRes {
            blocks: vec![crate::ccmain::legacy::model::BlockRes {
                rows: vec![crate::ccmain::legacy::model::RowRes {
                    words: vec![
                        mk("aa", true, false),
                        mk("bb", false, false),
                        mk("cc", false, true),
                    ],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        tilde_delete(&mut page, &u, &p);
        let words = &page.blocks[0].rows[0].words;
        assert_eq!(words[0].unlv_crunch_mode, CrunchMode::Delete);
        assert_eq!(words[1].unlv_crunch_mode, CrunchMode::Delete);
        assert_eq!(words[2].unlv_crunch_mode, CrunchMode::Delete);
    }

    #[test]
    fn merge_tess_fails_collapses_double_spaces() {
        let u = us();
        let mut w = word("a  b", &u);
        w.reject_map = RejMap::new(4);
        merge_tess_fails(&mut w, &u);
        assert_eq!(w.best_choice.text(&u), "a b");
        assert_eq!(w.reject_map.length(), 3);
        assert_eq!(w.best_choice.certainties.len(), 3);

        // The C++ loop advances after a merge, so three spaces become two.
        let mut w = word("a   b", &u);
        w.reject_map = RejMap::new(5);
        merge_tess_fails(&mut w, &u);
        assert_eq!(w.best_choice.text(&u), "a  b");
        assert_eq!(w.reject_map.length(), 4);
    }

    #[test]
    fn terrible_and_potential_crunch_boundaries() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("abc", &u);
        w.reject_map = RejMap::new(3);
        w.best_choice.rating = 300.0;
        assert!(terrible_word_crunch(&w, GarbageLevel::Ok, &u, &p));

        w.best_choice.rating = 0.0;
        w.best_choice.certainty = 0.0;
        let empty = WerdResult::new(WerdChoice::new(Vec::new(), Vec::new()));
        assert!(terrible_word_crunch(&empty, GarbageLevel::Ok, &u, &p));

        w.best_choice.certainty = -20.0;
        assert!(terrible_word_crunch(&w, GarbageLevel::Dodgy, &u, &p));
        assert!(!terrible_word_crunch(&w, GarbageLevel::Ok, &u, &p));

        w.best_choice.rating = 200.0;
        w.best_choice.certainty = 0.0;
        assert!(potential_word_crunch(
            &w,
            GarbageLevel::Dodgy,
            false,
            &u,
            &p
        ));
        w.best_choice.rating = 1.0;
        assert!(!potential_word_crunch(&w, GarbageLevel::Ok, false, &u, &p));
    }

    #[test]
    fn garbage_word_marks_punctuation_only_words_dodgy() {
        let u = us();
        let p = LegacyParams::default();
        let w = word("|", &u);
        assert_eq!(garbage_word(&w, false, &u, &p), GarbageLevel::Dodgy);
        let w = word("ab", &u);
        assert_eq!(garbage_word(&w, false, &u, &p), GarbageLevel::Ok);
    }

    #[test]
    fn noise_outlines_needs_every_outline_small() {
        let p = LegacyParams::default();
        let mut blob = BlobShape::new(TBox::new(0, 0, 100, 50));
        blob.outlines = vec![TBox::new(0, 0, 1, 1); 2];
        assert!(noise_outlines(&[blob.clone()], &p));
        blob.outlines.push(TBox::new(0, 0, 80, 50));
        assert!(!noise_outlines(&[blob], &p));
    }

    #[test]
    fn failure_count_counts_spaces() {
        let u = us();
        let w = word("a b  c", &u);
        assert_eq!(failure_count(&w, &u), 3);
    }

    #[test]
    fn page_rejection_rejects_the_whole_page_over_the_limit() {
        let u = us();
        let p = LegacyParams {
            tessedit_reject_doc_percent: 50.0,
            ..Default::default()
        };
        let mut page = PageRes::default();
        let mut w = word("abc", &u);
        w.reject_map = RejMap::new(3);
        w.reject_map.rej_word_doc_rej();
        page.blocks.push(crate::ccmain::legacy::model::BlockRes {
            rows: vec![crate::ccmain::legacy::model::RowRes {
                words: vec![w],
                ..Default::default()
            }],
            ..Default::default()
        });
        page.recompute_stats();
        let dict = crate::ccmain::legacy::model::WordSet::default();
        doc_and_block_rejection(&mut page, false, &u, &p, &dict);
        assert!(page.rejected);
        assert!(
            page.blocks[0].rows[0].words[0]
                .reject_map
                .display_string()
                .chars()
                .all(|c| c != '1')
        );
    }
}
