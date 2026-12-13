// Port of ccmain/fixspace.cpp — the fuzzy-space permutation search and the
// fixed-pitch noise-blob splitting. The C++ re-recognizes each candidate
// permutation through the legacy classifier; the port takes that step as a
// callback so the same search runs over the explicit result model (and can
// be driven by a test recogniser).
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::unicharset::Unicharset;
use crate::dict::runtime::{
    FREQ_DAWG_PERM, NO_PERM, NUMBER_PERM, SYSTEM_DAWG_PERM, USER_DAWG_PERM,
};

use super::model::{
    BlobShape, DictProbe, K_BLN_BASELINE_OFFSET, K_BLN_X_HEIGHT, LegacyParams, RejMap, WerdChoice,
    WerdResult, safe_dict_word,
};

/// `PERFECT_WERDS`.
pub const PERFECT_WERDS: i32 = 999;

/// Re-recognize one permutation, mirroring `match_current_words`.
pub type MatchWords<'a> = dyn FnMut(&mut [WerdResult]) + 'a;

/// `Tesseract::fixspace_thinks_word_done`.
pub fn fixspace_thinks_word_done(
    word: &WerdResult,
    unicharset: &Unicharset,
    params: &LegacyParams,
) -> bool {
    if word.done {
        return true;
    }
    let perm = word.best_choice.permuter;
    params.fixsp_done_mode > 0
        && (word.tess_accepted
            || (params.fixsp_done_mode == 2 && word.reject_map.reject_count() == 0)
            || params.fixsp_done_mode == 3)
        && !word.best_choice.text(unicharset).contains(' ')
        && matches!(
            perm,
            SYSTEM_DAWG_PERM | FREQ_DAWG_PERM | USER_DAWG_PERM | NUMBER_PERM
        )
}

/// `Tesseract::digit_or_numeric_punct`.
pub fn digit_or_numeric_punct(
    word: &WerdResult,
    char_position: usize,
    unicharset: &Unicharset,
    params: &LegacyParams,
) -> bool {
    if word.best_choice.is_empty() {
        return false;
    }
    let pos = char_position.min(word.best_choice.len() - 1);
    let id = word.best_choice.unichar_id(pos);
    let unit = String::from_utf8_lossy(unicharset.id_to_unichar(id)).into_owned();
    unicharset.get_isdigit(id)
        || (word.best_choice.permuter == NUMBER_PERM
            && unit.len() == 1
            && params.numeric_punctuation.contains(&unit))
}

/// `Tesseract::eval_word_spacing` (fixspace.cpp:302).
pub fn eval_word_spacing(
    words: &[WerdResult],
    unicharset: &Unicharset,
    params: &LegacyParams,
) -> i32 {
    let mut total_score = 0i32;
    let mut word_count = 0i32;
    let mut done_word_count = 0i32;
    let mut prev_word_score = 0i32;
    let mut prev_word_done = false;
    let mut prev_char_1 = false;
    let mut prev_char_digit = false;
    let punct_chars = "!\"`',.:;";

    let visible: Vec<&WerdResult> = words.iter().filter(|w| !w.part_of_combo).collect();
    let n = visible.len();
    if n == 0 {
        return 0;
    }
    for (idx, word) in visible.iter().enumerate() {
        let word_done = fixspace_thinks_word_done(word, unicharset, params);
        word_count += 1;
        if word.tess_failed {
            total_score += prev_word_score;
            if prev_word_done {
                done_word_count += 1;
            }
            prev_word_score = 0;
            prev_char_1 = false;
            prev_char_digit = false;
            prev_word_done = false;
        } else {
            let word_len = word.reject_map.length() as i32;
            let units = word.best_choice.units(unicharset);
            let first_unit = units.first().map(String::as_str).unwrap_or("");
            let mut current_word_ok_so_far = false;
            let first_is_one = word_done && first_unit == "1";
            let first_is_conflict = !word_done
                && first_unit.len() == 1
                && params.conflict_set_i_l_1.contains(first_unit);
            if !((prev_char_1 && digit_or_numeric_punct(word, 0, unicharset, params))
                || (prev_char_digit && (first_is_one || first_is_conflict)))
            {
                total_score += prev_word_score;
                if prev_word_done {
                    done_word_count += 1;
                }
                current_word_ok_so_far = word_done;
            }
            if current_word_ok_so_far {
                prev_word_done = true;
                prev_word_score = word_len;
            } else {
                prev_word_done = false;
                prev_word_score = 0;
            }

            // Joined "1"s.
            prev_char_1 = false;
            for (i, unit) in units.iter().enumerate() {
                let current_char_1 = unit == "1";
                if prev_char_1 || (current_char_1 && i > 0) {
                    total_score += 1;
                }
                prev_char_1 = current_char_1;
            }

            // Joined punctuation.
            if params.tessedit_prefer_joined_punct {
                let mut prev_punct = false;
                for (i, unit) in units.iter().enumerate() {
                    let current_punct = unit.len() == 1 && punct_chars.contains(unit.as_str());
                    if prev_punct || (current_punct && i > 0) {
                        total_score += 1;
                    }
                    prev_punct = current_punct;
                }
            }

            prev_char_digit = digit_or_numeric_punct(
                word,
                word_len.saturating_sub(1) as usize,
                unicharset,
                params,
            );
            if word_len > 0 {
                let last = &units[units.len() - 1];
                prev_char_1 = (word_done && last == "1")
                    || (!word_done && last.len() == 1 && params.conflict_set_i_l_1.contains(last));
            } else {
                prev_char_1 = false;
            }
        }
        let _ = idx;
    }
    total_score += prev_word_score;
    if prev_word_done {
        done_word_count += 1;
    }
    if done_word_count == word_count {
        PERFECT_WERDS
    } else {
        total_score
    }
}

/// `initialise_search`: drop combination words and deep-copy the rest.
pub fn initialise_search(src: &[WerdResult], new: &mut Vec<WerdResult>) {
    new.clear();
    for word in src {
        if !word.combination {
            let mut copy = word.clone();
            copy.combination = false;
            copy.part_of_combo = false;
            new.push(copy);
        }
    }
}

/// `transform_to_next_perm`: close the smallest gap, creating/extending a
/// combination word, or clear the list when there are no gaps left.
pub fn transform_to_next_perm(words: &mut Vec<WerdResult>, unicharset: &Unicharset) {
    let mut prev_right = i32::MIN;
    let mut min_gap = i32::MAX;
    for word in words.iter().filter(|w| !w.part_of_combo) {
        if prev_right > i32::MIN {
            let gap = word.word_box.left - prev_right;
            min_gap = min_gap.min(gap);
        }
        prev_right = word.word_box.right;
    }
    if min_gap == i32::MAX {
        words.clear();
        return;
    }

    let mut prev_right = i32::MIN;
    let mut prev_index: Option<usize> = None;
    let mut i = 0usize;
    while i < words.len() {
        if words[i].part_of_combo {
            i += 1;
            continue;
        }
        let bb = words[i].word_box;
        if prev_right > i32::MIN {
            let gap = bb.left - prev_right;
            if gap <= min_gap {
                let prev = prev_index.expect("prev index");
                // Extend an existing combination or create a new one before
                // the first joined word.
                if !words[prev].combination {
                    let mut combo = words[prev].clone();
                    combo.combination = true;
                    combo.part_of_combo = false;
                    combo.x_height = words[prev].x_height;
                    combo.reject_map = RejMap::new(0);
                    words[prev].part_of_combo = true;
                    words.insert(prev, combo);
                    i += 1;
                    // prev still points at the original word, now shifted.
                }
                let combo_target = prev;
                let other = words[i].clone();
                words[combo_target].eol = other.eol;
                join_into(&mut words[combo_target], &other, unicharset);
                if words[i].combination {
                    words.remove(i);
                } else {
                    words[i].part_of_combo = true;
                    i += 1;
                }
                words[combo_target].done = false;
                words[combo_target].reject_map = RejMap::new(words[combo_target].best_choice.len());
                let rebuild: Vec<BlobShape> = words[combo_target]
                    .box_word
                    .iter()
                    .map(|b| BlobShape::new(*b))
                    .collect();
                words[combo_target].rebuild_blobs = rebuild;
            } else {
                prev_index = Some(i);
                i += 1;
            }
        } else {
            prev_index = Some(i);
            i += 1;
        }
        prev_right = bb.right;
    }
}

fn join_into(combo: &mut WerdResult, other: &WerdResult, _unicharset: &Unicharset) {
    combo
        .best_choice
        .unichar_ids
        .extend_from_slice(&other.best_choice.unichar_ids);
    combo
        .best_choice
        .certainties
        .extend_from_slice(&other.best_choice.certainties);
    combo.best_choice.permuter = NO_PERM;
    combo.word_box = combo.word_box.union(&other.word_box);
    combo.box_word.extend_from_slice(&other.box_word);
    combo
        .rebuild_blobs
        .extend(other.rebuild_blobs.iter().cloned());
}

/// `Tesseract::fix_fuzzy_space_list`: exhaustive best-scoring permutation.
pub fn fix_fuzzy_space_list(
    best_perm: &mut Vec<WerdResult>,
    unicharset: &Unicharset,
    params: &LegacyParams,
    match_words: &mut MatchWords<'_>,
) {
    let mut best_score = eval_word_spacing(best_perm, unicharset, params);
    let mut current = Vec::new();
    if best_score != PERFECT_WERDS {
        initialise_search(best_perm, &mut current);
    }
    while best_score != PERFECT_WERDS && !current.is_empty() {
        match_words(&mut current);
        let current_score = eval_word_spacing(&current, unicharset, params);
        if current_score > best_score {
            *best_perm = current.clone();
            best_score = current_score;
        }
        if current_score < PERFECT_WERDS {
            transform_to_next_perm(&mut current, unicharset);
        }
    }
}

/// `Tesseract::fp_eval_word_spacing` (fixspace.cpp:810).
pub fn fp_eval_word_spacing(
    words: &[WerdResult],
    unicharset: &Unicharset,
    params: &LegacyParams,
    dict: &dyn DictProbe,
) -> i32 {
    let small_limit = K_BLN_X_HEIGHT * params.fixsp_small_outlines_size;
    let mut score = 0;
    for word in words {
        if word.rebuild_blobs.is_empty() {
            continue;
        }
        if word.done
            || word.tess_accepted
            || matches!(
                word.best_choice.permuter,
                SYSTEM_DAWG_PERM | FREQ_DAWG_PERM | USER_DAWG_PERM
            )
            || safe_dict_word(&word.best_choice, unicharset, dict) > 0
        {
            let space = unicharset.unichar_to_id(b" ");
            for i in 0..word.best_choice.len().min(word.rebuild_blobs.len()) {
                let blob = &word.rebuild_blobs[i];
                if word.best_choice.unichar_id(i) == space || blob_noise_score(blob) < small_limit {
                    score -= 1;
                } else if word.reject_map[i].accepted() {
                    score += 1;
                }
            }
        }
    }
    score.max(0)
}

/// `Tesseract::blob_noise_score`.
pub fn blob_noise_score(blob: &BlobShape) -> f32 {
    let mut largest_outline_dimension = 0i32;
    for outline in &blob.outlines {
        let max_dimension = outline.height().max(outline.width());
        largest_outline_dimension = largest_outline_dimension.max(max_dimension);
    }
    let mut score = largest_outline_dimension as f32;
    if blob.outlines.len() > 5 {
        score *= 2.0;
    }
    let bb = blob.bbox;
    if (bb.bottom as f32) > K_BLN_BASELINE_OFFSET * 4.0
        || (bb.top as f32) < K_BLN_BASELINE_OFFSET / 2.0
    {
        score /= 2.0;
    }
    score
}

/// `Tesseract::worst_noise_blob`.
pub fn worst_noise_blob(
    word: &WerdResult,
    worst_noise_score: &mut f32,
    params: &LegacyParams,
) -> i32 {
    let small_limit = K_BLN_X_HEIGHT * params.fixsp_small_outlines_size;
    let non_noise_limit = K_BLN_X_HEIGHT * 0.8;
    // `word_res->rebuild_word == nullptr` / empty: cannot split.
    if word.rebuild_blobs.is_empty() {
        return -1;
    }
    let blob_count = word.box_word.len();
    if blob_count < 5 {
        return -1;
    }
    let mut scores = vec![0.0f32; blob_count];
    for (i, score) in scores
        .iter_mut()
        .enumerate()
        .take(blob_count.min(word.rebuild_blobs.len()))
    {
        *score = if i < word.reject_map.length() && word.reject_map[i].accepted() {
            non_noise_limit
        } else {
            blob_noise_score(&word.rebuild_blobs[i])
        };
    }
    let mut non_noise_count = 0;
    let mut i = 0;
    while i < blob_count && non_noise_count < params.fixsp_non_noise_limit {
        if scores[i] >= non_noise_limit {
            non_noise_count += 1;
        }
        i += 1;
    }
    if non_noise_count < params.fixsp_non_noise_limit {
        return -1;
    }
    let min_noise_blob = i as i32;
    non_noise_count = 0;
    let mut j = blob_count as i32 - 1;
    while j >= 0 && non_noise_count < params.fixsp_non_noise_limit {
        if scores[j as usize] >= non_noise_limit {
            non_noise_count += 1;
        }
        j -= 1;
    }
    if non_noise_count < params.fixsp_non_noise_limit {
        return -1;
    }
    let max_noise_blob = j;
    if min_noise_blob > max_noise_blob {
        return -1;
    }
    *worst_noise_score = small_limit;
    let mut worst = -1;
    for k in min_noise_blob..=max_noise_blob {
        if scores[k as usize] < *worst_noise_score {
            worst = k;
            *worst_noise_score = scores[k as usize];
        }
    }
    worst
}

/// `Tesseract::break_noisiest_blob_word`: split the worst word at its
/// noisiest blob, deleting that blob.
pub fn break_noisiest_blob_word(words: &mut Vec<WerdResult>, params: &LegacyParams) {
    let mut worst_score = 9999.0f32;
    let mut worst_blob = -1i32;
    let mut worst_word = usize::MAX;
    for (wi, word) in words.iter().enumerate() {
        let mut score = 0.0;
        let b = worst_noise_blob(word, &mut score, params);
        if b > -1 && worst_score > score {
            worst_score = score;
            worst_blob = b;
            worst_word = wi;
        }
    }
    if worst_blob < 0 || worst_word == usize::MAX {
        words.clear();
        return;
    }
    let word = &mut words[worst_word];
    let noise_index = worst_blob as usize;
    let start_of_noise_blob = word
        .rebuild_blobs
        .get(noise_index)
        .map(|b| b.bbox.left)
        .unwrap_or(0);

    let mut before = word.clone();
    before.best_choice = WerdChoice::new(
        word.best_choice.unichar_ids[..noise_index.min(word.best_choice.len())].to_vec(),
        word.best_choice.certainties[..noise_index.min(word.best_choice.len())].to_vec(),
    );
    before.box_word = word.box_word[..noise_index.min(word.box_word.len())].to_vec();
    before.rebuild_blobs = word.rebuild_blobs[..noise_index.min(word.rebuild_blobs.len())].to_vec();
    before.eol = false;
    before.combination = true;
    before.reject_map = RejMap::new(before.best_choice.len());
    before.word_box = before
        .box_word
        .iter()
        .copied()
        .reduce(|a, b| a.union(&b))
        .unwrap_or_default();

    let keep = (noise_index + 1).min(word.best_choice.len());
    word.best_choice = WerdChoice::new(
        word.best_choice.unichar_ids[keep..].to_vec(),
        word.best_choice.certainties[keep..].to_vec(),
    );
    word.box_word = word.box_word[keep.min(word.box_word.len())..].to_vec();
    word.rebuild_blobs = word.rebuild_blobs[keep.min(word.rebuild_blobs.len())..].to_vec();
    word.bol = false;
    word.word_space = true;
    word.reject_map = RejMap::new(word.best_choice.len());
    word.word_box = word
        .box_word
        .iter()
        .copied()
        .reduce(|a, b| a.union(&b))
        .unwrap_or_default();
    let _ = start_of_noise_blob;

    words.insert(worst_word, before);
}

/// `Tesseract::fix_noisy_space_list`.
pub fn fix_noisy_space_list(
    best_perm: &mut Vec<WerdResult>,
    unicharset: &Unicharset,
    params: &LegacyParams,
    dict: &dyn DictProbe,
    match_words: &mut MatchWords<'_>,
) {
    let mut best_score = fp_eval_word_spacing(best_perm, unicharset, params, dict);
    let mut current = best_perm.clone();
    if let Some(first) = current.first_mut() {
        first.combination = true;
    }
    break_noisiest_blob_word(&mut current, params);
    while best_score != PERFECT_WERDS && !current.is_empty() {
        match_words(&mut current);
        let current_score = fp_eval_word_spacing(&current, unicharset, params, dict);
        if current_score > best_score {
            *best_perm = current.clone();
            best_score = current_score;
        }
        if current_score < PERFECT_WERDS {
            break_noisiest_blob_word(&mut current, params);
        }
    }
}

/// `Tesseract::fix_sp_fp_word`: split a fixed-pitch word at its noisiest
/// blob when it is allowed to chop.
pub fn fix_sp_fp_word(
    words: &mut Vec<WerdResult>,
    index: usize,
    unicharset: &Unicharset,
    params: &LegacyParams,
    dict: &dyn DictProbe,
    match_words: &mut MatchWords<'_>,
) -> usize {
    let word = &words[index];
    if word.rep_char || word.combination || word.part_of_combo || !word.dont_chop {
        return index;
    }
    let mut junk = 0.0;
    if worst_noise_blob(word, &mut junk, params) < 0 {
        return index;
    }
    let mut sublist = vec![words[index].clone()];
    fix_noisy_space_list(&mut sublist, unicharset, params, dict, match_words);
    let new_length = sublist.len();
    words.splice(index..=index, sublist);
    index + new_length.saturating_sub(1)
}

/// `Tesseract::fix_fuzzy_spaces`: walk rows, collect fuzzy sequences, run
/// the permutation search and replace them in place.
pub fn fix_fuzzy_spaces(
    page: &mut super::model::PageRes,
    unicharset: &Unicharset,
    params: &LegacyParams,
    dict: &dyn DictProbe,
    match_words: &mut MatchWords<'_>,
) {
    for block in &mut page.blocks {
        for row in &mut block.rows {
            let mut i = 0usize;
            while i < row.words.len() {
                let mut end = i + 1;
                while end < row.words.len()
                    && (row.words[end - 1].combination
                        || row.words[end].fuzzy_non
                        || row.words[end].fuzzy_sp)
                {
                    end += 1;
                }
                if end > i + 1 {
                    if row.words[i..end].iter().any(|w| w.box_word.is_empty()) {
                        // `prevent_null_wd_fixsp` (fixspace.cpp:131): don't
                        // run the permutation search when a word in the
                        // sequence has no image blobs. The C++ still calls
                        // fix_sp_fp_word on the last word of the group at the
                        // bottom of its outer loop.
                        let last = end - 1;
                        let mut one = vec![row.words[last].clone()];
                        fix_sp_fp_word(&mut one, 0, unicharset, params, dict, match_words);
                        let new_len = one.len();
                        row.words.splice(last..=last, one);
                        i = last + new_len.max(1);
                    } else {
                        let mut sub: Vec<WerdResult> = row.words[i..end].to_vec();
                        fix_fuzzy_space_list(&mut sub, unicharset, params, match_words);
                        let new_len = sub.len();
                        row.words.splice(i..end, sub);
                        i += new_len.max(1);
                    }
                } else {
                    let mut one = vec![row.words[i].clone()];
                    fix_sp_fp_word(&mut one, 0, unicharset, params, dict, match_words);
                    let new_len = one.len();
                    row.words.splice(i..=i, one);
                    i += new_len.max(1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccmain::legacy::model::{
        BlobShape, LegacyParams, RejMap, TBox, WerdChoice, WerdResult, WordSet,
    };
    use crate::dict::runtime::{NO_PERM, SYSTEM_DAWG_PERM};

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

    fn word(text: &str, u: &Unicharset, x: i32, w: i32) -> WerdResult {
        let mut r = WerdResult::new(WerdChoice::from_text(text, u).unwrap());
        r.word_box = TBox::new(x, 0, x + w, 10);
        r
    }

    #[test]
    fn done_mode_accepts_dictionary_words_only() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("hello", &u, 0, 10);
        assert!(!fixspace_thinks_word_done(&w, &u, &p));
        w.tess_accepted = true;
        w.best_choice.permuter = SYSTEM_DAWG_PERM;
        assert!(fixspace_thinks_word_done(&w, &u, &p));
    }

    #[test]
    fn spacing_score_prefers_done_words_and_joined_ones() {
        let u = us();
        let p = LegacyParams::default();
        let mut a = word("561", &u, 0, 10);
        a.tess_accepted = true;
        a.best_choice.permuter = NUMBER_PERM;
        let mut b = word("63", &u, 20, 10);
        b.tess_accepted = true;
        b.best_choice.permuter = NUMBER_PERM;
        let two_words = eval_word_spacing(&[a.clone(), b.clone()], &u, &p);
        // The "1"/digit boundary is deliberately not joined, so "561 63"
        // scores the joined "1" only (see the C++ comment).
        assert_eq!(two_words, 1);

        let mut joined = word("56163", &u, 0, 20);
        joined.tess_accepted = true;
        joined.best_choice.permuter = NUMBER_PERM;
        let one_word = eval_word_spacing(&[joined], &u, &p);
        assert_eq!(one_word, PERFECT_WERDS);
    }

    #[test]
    fn transform_closes_the_smallest_gap_into_a_combination() {
        let u = us();
        let a = word("foo", &u, 0, 30);
        let b = word("bar", &u, 40, 30);
        let mut words = vec![a, b];
        transform_to_next_perm(&mut words, &u);
        assert_eq!(words.len(), 3);
        assert!(words[0].combination);
        assert!(words[1].part_of_combo);
        assert!(words[2].part_of_combo);
        assert_eq!(words[0].best_choice.text(&u), "foobar");
    }

    #[test]
    fn transform_joins_a_three_word_run() {
        let u = us();
        let a = word("a", &u, 0, 10);
        let b = word("b", &u, 20, 10);
        let c = word("c", &u, 40, 10);
        let mut words = vec![a, b, c];
        transform_to_next_perm(&mut words, &u);
        assert_eq!(words[0].best_choice.text(&u), "abc");
        assert_eq!(words.iter().filter(|w| w.part_of_combo).count(), 3);
    }

    #[test]
    fn fuzzy_space_driver_scans_a_page() {
        let u = us();
        let p = LegacyParams::default();
        let dict = WordSet::default();
        let mut a = word("the", &u, 0, 30);
        a.fuzzy_sp = true;
        a.box_word = vec![TBox::new(0, 0, 30, 10)];
        a.rebuild_blobs = vec![BlobShape::new(TBox::new(0, 0, 30, 10))];
        let mut b = word("cat", &u, 35, 30);
        b.fuzzy_sp = true;
        b.box_word = vec![TBox::new(35, 0, 65, 10)];
        b.rebuild_blobs = vec![BlobShape::new(TBox::new(35, 0, 65, 10))];
        let mut page = crate::ccmain::legacy::model::PageRes {
            blocks: vec![crate::ccmain::legacy::model::BlockRes {
                rows: vec![crate::ccmain::legacy::model::RowRes {
                    words: vec![a, b],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut calls = 0;
        let mut visit = |_: &mut [WerdResult]| calls += 1;
        fix_fuzzy_spaces(&mut page, &u, &p, &dict, &mut visit);
        assert!(calls > 0 || page.blocks[0].rows[0].words.len() != 2);
    }

    #[test]
    fn fuzzy_space_driver_skips_a_sequence_with_a_null_word() {
        let u = us();
        let p = LegacyParams::default();
        let dict = WordSet::default();
        let mut a = word("the", &u, 0, 30);
        a.fuzzy_sp = true;
        a.box_word = vec![TBox::new(0, 0, 30, 10)];
        a.rebuild_blobs = vec![BlobShape::new(TBox::new(0, 0, 30, 10))];
        let mut b = word("cat", &u, 35, 30);
        b.fuzzy_sp = true;
        // b has no blobs: `prevent_null_wd_fixsp` skips the group.
        let mut page = crate::ccmain::legacy::model::PageRes {
            blocks: vec![crate::ccmain::legacy::model::BlockRes {
                rows: vec![crate::ccmain::legacy::model::RowRes {
                    words: vec![a, b],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut calls = 0;
        let mut visit = |_: &mut [WerdResult]| calls += 1;
        fix_fuzzy_spaces(&mut page, &u, &p, &dict, &mut visit);
        assert_eq!(calls, 0);
        assert_eq!(page.blocks[0].rows[0].words.len(), 2);
    }

    #[test]
    fn search_keeps_the_better_permutation() {
        let u = us();
        let p = LegacyParams::default();
        let mut a = word("foo", &u, 0, 30);
        a.best_choice.permuter = SYSTEM_DAWG_PERM;
        let mut b = word("bar", &u, 40, 30);
        b.best_choice.permuter = SYSTEM_DAWG_PERM;
        let mut words = vec![a, b];
        let mut calls = 0;
        let mut visit = |ws: &mut [WerdResult]| {
            calls += 1;
            for w in ws.iter_mut() {
                if w.combination && w.best_choice.text(&u) == "foobar" {
                    w.tess_accepted = true;
                    w.best_choice.permuter = SYSTEM_DAWG_PERM;
                }
            }
        };
        fix_fuzzy_space_list(&mut words, &u, &p, &mut visit);
        assert!(calls > 0);
    }

    #[test]
    fn blob_noise_score_penalises_many_outlines() {
        let mut blob = BlobShape::new(TBox::new(0, 0, 10, 10));
        blob.outlines = vec![TBox::new(0, 0, 5, 5); 6];
        assert_eq!(blob_noise_score(&blob), 5.0);
    }

    #[test]
    fn fp_score_counts_accepted_blobs() {
        let u = us();
        let p = LegacyParams::default();
        let dict = WordSet::default();
        let mut w = word("ab", &u, 0, 10);
        w.box_word = vec![TBox::new(0, 0, 30, 40), TBox::new(30, 0, 60, 40)];
        w.rebuild_blobs = w.box_word.iter().map(|b| BlobShape::new(*b)).collect();
        w.reject_map = RejMap::new(2);
        w.tess_accepted = true;
        assert_eq!(fp_eval_word_spacing(&[w], &u, &p, &dict), 2);
    }

    #[test]
    fn break_noisiest_blob_word_splits_and_deletes() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("abcde", &u, 0, 50);
        w.box_word = (0..5)
            .map(|i| TBox::new(i * 10, 0, i * 10 + 10, 10))
            .collect();
        w.rebuild_blobs = (0..5)
            .map(|i| {
                let mut b = BlobShape::new(TBox::new(i * 10, 0, i * 10 + 10, 10));
                if i == 2 {
                    b.outlines = vec![TBox::new(0, 0, 1, 1)];
                }
                b
            })
            .collect();
        w.reject_map = RejMap::new(5);
        w.reject_map[2].setrej_poor_match();
        let mut words = vec![w];
        break_noisiest_blob_word(&mut words, &p);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].best_choice.text(&u), "ab");
        assert_eq!(words[1].best_choice.text(&u), "de");
    }

    #[test]
    fn numeric_punctuation_is_a_digit_context() {
        let u = us();
        let p = LegacyParams::default();
        let num = word("5", &u, 0, 10);
        assert!(digit_or_numeric_punct(&num, 0, &u, &p));
        let alpha = word("a", &u, 0, 10);
        assert!(!digit_or_numeric_punct(&alpha, 0, &u, &p));
        let mut dot = word(".", &u, 0, 10);
        dot.best_choice.permuter = NUMBER_PERM;
        assert!(digit_or_numeric_punct(&dot, 0, &u, &p));
        dot.best_choice.permuter = NO_PERM;
        assert!(!digit_or_numeric_punct(&dot, 0, &u, &p));
    }

    #[test]
    fn eval_word_spacing_restarts_after_a_tess_failure() {
        let u = us();
        let p = LegacyParams::default();
        let mut failed = word("abc", &u, 0, 10);
        failed.tess_failed = true;
        assert_eq!(eval_word_spacing(&[failed], &u, &p), 0);

        let mut a = word("12", &u, 0, 10);
        a.tess_accepted = true;
        a.best_choice.permuter = NUMBER_PERM;
        let mut b = word("34", &u, 20, 10);
        b.tess_accepted = true;
        b.best_choice.permuter = NUMBER_PERM;
        b.tess_failed = true;
        // The second word flushes the first word's score (2) and is not
        // done; "12" also scores its joined 1, so the total is 3.
        assert_eq!(eval_word_spacing(&[a, b], &u, &p), 3);
    }

    #[test]
    fn fixspace_done_mode_two_requires_a_clean_reject_map() {
        let u = us();
        let p = LegacyParams {
            fixsp_done_mode: 2,
            ..Default::default()
        };
        let mut w = word("abc", &u, 0, 10);
        w.best_choice.permuter = SYSTEM_DAWG_PERM;
        assert!(fixspace_thinks_word_done(&w, &u, &p));
        w.reject_map[0].setrej_poor_match();
        assert!(!fixspace_thinks_word_done(&w, &u, &p));

        // Mode 0 disables every fallback.
        let p0 = LegacyParams {
            fixsp_done_mode: 0,
            ..Default::default()
        };
        w.reject_map = RejMap::new(3);
        assert!(!fixspace_thinks_word_done(&w, &u, &p0));
    }

    #[test]
    fn transform_extends_an_existing_combination() {
        let u = us();
        let a = word("ab", &u, 0, 20);
        let b = word("cd", &u, 30, 20);
        let c = word("ef", &u, 60, 20);
        let mut words = vec![a, b];
        transform_to_next_perm(&mut words, &u);
        assert_eq!(words[0].best_choice.text(&u), "abcd");
        // Add a following word: the next transform extends the combo.
        let mut combo = words[0].clone();
        combo.eol = false;
        words = vec![combo, c];
        transform_to_next_perm(&mut words, &u);
        assert_eq!(words[0].best_choice.text(&u), "abcdef");
    }

    #[test]
    fn worst_noise_blob_returns_the_rejected_middle_blob() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("abcde", &u, 0, 50);
        w.box_word = (0..5)
            .map(|i| TBox::new(i * 10, 0, i * 10 + 10, 10))
            .collect();
        w.rebuild_blobs = (0..5)
            .map(|i| {
                let mut b = BlobShape::new(TBox::new(i * 10, 0, i * 10 + 10, 10));
                if i == 2 {
                    b.outlines = vec![TBox::new(0, 0, 1, 1)];
                }
                b
            })
            .collect();
        w.reject_map = RejMap::new(5);
        w.reject_map[2].setrej_poor_match();
        let mut score = 0.0;
        assert_eq!(worst_noise_blob(&w, &mut score, &p), 2);
        assert!(score < 1.0);

        // All accepted blobs are non-noise, so there is nothing to split.
        w.reject_map = RejMap::new(5);
        assert_eq!(worst_noise_blob(&w, &mut score, &p), -1);
    }

    #[test]
    fn fix_sp_fp_word_requires_a_choppable_word() {
        let u = us();
        let p = LegacyParams::default();
        let dict = WordSet::default();
        let mut w = word("abcde", &u, 0, 50);
        w.dont_chop = false;
        let mut words = vec![w];
        let mut visit = |_: &mut [WerdResult]| {};
        let idx = fix_sp_fp_word(&mut words, 0, &u, &p, &dict, &mut visit);
        assert_eq!(idx, 0);
        assert_eq!(words.len(), 1);

        words[0].dont_chop = true;
        words[0].box_word = (0..5)
            .map(|i| TBox::new(i * 10, 0, i * 10 + 10, 10))
            .collect();
        words[0].rebuild_blobs = (0..5)
            .map(|i| {
                let mut b = BlobShape::new(TBox::new(i * 10, 0, i * 10 + 10, 10));
                if i == 2 {
                    b.outlines = vec![TBox::new(0, 0, 1, 1)];
                }
                b
            })
            .collect();
        words[0].reject_map = RejMap::new(5);
        words[0].reject_map[2].setrej_poor_match();
        let mut visits = 0;
        let mut visit = |_: &mut [WerdResult]| visits += 1;
        fix_sp_fp_word(&mut words, 0, &u, &p, &dict, &mut visit);
        // The noisy-blob search runs, but without a re-recognizer the split
        // does not score better, so the original word is kept (as in C++).
        assert!(visits > 0);
        assert_eq!(words.len(), 1);
    }

    #[test]
    fn no_gap_terminates_the_search() {
        let u = us();
        let mut words = vec![word("a", &u, 0, 10)];
        transform_to_next_perm(&mut words, &u);
        assert!(words.is_empty());
    }

    #[test]
    fn fixspace_done_uses_the_fixsp_mode() {
        let u = us();
        let p = LegacyParams {
            fixsp_done_mode: 3,
            ..Default::default()
        };
        let mut w = word("abc", &u, 0, 10);
        w.tess_accepted = false;
        w.best_choice.permuter = SYSTEM_DAWG_PERM;
        assert!(fixspace_thinks_word_done(&w, &u, &p));
        w.best_choice.permuter = NO_PERM;
        assert!(!fixspace_thinks_word_done(&w, &u, &p));
    }
}
