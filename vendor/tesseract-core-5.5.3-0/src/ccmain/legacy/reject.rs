// Port of ccmain/reject.cpp — the legacy word rejection passes.
//
// The C++ functions are `Tesseract` methods over WERD_RES/WERD_CHOICE. The
// port keeps the same logic as free functions over the explicit legacy result
// model, with the dictionary behind `DictProbe` so the real `Dict` can be
// used. `make_reject_map` is the entry point `match_word_pass_n` calls.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::unicharset::Unicharset;
use crate::dict::runtime::{
    DOC_DAWG_PERM, FREQ_DAWG_PERM, NUMBER_PERM, SYSTEM_DAWG_PERM, USER_DAWG_PERM,
};

use super::model::{
    AcceptableWordType, DictProbe, LegacyParams, WerdChoice, WerdResult, acceptable_word_string,
    first_alphanum_index, safe_dict_word,
};

/// `Tesseract::set_done` (reject.cpp:44).
pub fn set_done(
    word: &mut WerdResult,
    pass: i32,
    unicharset: &Unicharset,
    params: &LegacyParams,
    dict: &dyn DictProbe,
) {
    let text = word.best_choice.text(unicharset);
    word.done = word.tess_accepted && !text.contains(' ');
    let word_is_ambig = word.best_choice.dangerous_ambig;
    let word_from_dict = matches!(
        word.best_choice.permuter,
        SYSTEM_DAWG_PERM | FREQ_DAWG_PERM | USER_DAWG_PERM
    );
    if word.done
        && pass == 1
        && (!word_from_dict || word_is_ambig)
        && one_ell_conflict(word, false, unicharset, params, dict)
    {
        word.done = false;
    }
    if word.done && ((!word_from_dict && word.best_choice.permuter != NUMBER_PERM) || word_is_ambig)
    {
        word.done = false;
    }
}

/// `Tesseract::make_reject_map` (reject.cpp:74).
pub fn make_reject_map(
    word: &mut WerdResult,
    pass: i32,
    unicharset: &Unicharset,
    params: &LegacyParams,
    dict: &dyn DictProbe,
    image_width: i32,
    image_height: i32,
) {
    flip_0o(word, unicharset, params);
    set_done(word, pass, unicharset, params, dict);
    word.reject_map.initialise(word.best_choice.len());
    reject_blanks(word, unicharset);

    match params.tessedit_reject_mode {
        0 => {
            if !word.done {
                reject_poor_matches(word, unicharset);
            }
        }
        5 => {
            if super::model::K_BLN_X_HEIGHT / word.denorm.y_scale
                <= params.min_sane_x_ht_pixels as f32
            {
                word.reject_map.rej_word_small_xht();
            } else {
                one_ell_conflict(word, true, unicharset, params, dict);
                if params.rej_use_tess_accepted && !word.tess_accepted {
                    word.reject_map.rej_word_not_tess_accepted();
                }
                if params.rej_use_tess_blanks && word.best_choice.text(unicharset).contains(' ') {
                    word.reject_map.rej_word_contains_blanks();
                }
                if params.rej_use_good_perm {
                    let perm = word.best_choice.permuter;
                    let is_dict =
                        matches!(perm, SYSTEM_DAWG_PERM | FREQ_DAWG_PERM | USER_DAWG_PERM);
                    let sensible = !params.rej_use_sensible_wd
                        || acceptable_word_string(unicharset, &word.best_choice, params)
                            != AcceptableWordType::Unacceptable;
                    if is_dict && sensible {
                        // PASSED TEST
                    } else if perm == NUMBER_PERM {
                        if params.rej_alphas_in_number_perm {
                            for (i, &id) in word.best_choice.unichar_ids.iter().enumerate() {
                                if word.reject_map[i].accepted() && unicharset.get_isalpha(id) {
                                    word.reject_map[i].setrej_bad_permuter();
                                }
                            }
                        }
                    } else {
                        word.reject_map.rej_word_bad_permuter();
                    }
                }
            }
        }
        _ => {
            // `tessedit_reject_mode` is validated at parameter-parse time;
            // keep the C++ assertion as a debug diagnostic.
            debug_assert!(false, "BAD tessedit_reject_mode");
        }
    }

    if params.tessedit_image_border > -1 {
        reject_edge_blobs(word, params, image_width, image_height);
    }
    flip_hyphens(word, unicharset, params);
}

/// `reject_blanks` (reject.cpp:185).
pub fn reject_blanks(word: &mut WerdResult, unicharset: &Unicharset) {
    for (i, &id) in word.best_choice.unichar_ids.iter().enumerate() {
        if unicharset.eq(id, " ") {
            word.reject_map[i].setrej_tess_failure();
        }
    }
}

/// `Tesseract::reject_I_1_L` (reject.cpp:196).
pub fn reject_i_1_l(word: &mut WerdResult, unicharset: &Unicharset, params: &LegacyParams) {
    for (i, &id) in word.best_choice.unichar_ids.iter().enumerate() {
        let unit = String::from_utf8_lossy(unicharset.id_to_unichar(id)).into_owned();
        if unit.len() == 1 && params.conflict_set_i_l_1.contains(&unit) {
            word.reject_map[i].setrej_1Il_conflict();
        }
    }
}

/// `reject_poor_matches` (reject.cpp:208).
pub fn reject_poor_matches(word: &mut WerdResult, unicharset: &Unicharset) {
    let threshold = compute_reject_threshold(&word.best_choice);
    for (i, &id) in word.best_choice.unichar_ids.iter().enumerate() {
        if unicharset.eq(id, " ") {
            word.reject_map[i].setrej_tess_failure();
        } else if word.best_choice.certainty_at(i) < threshold {
            word.reject_map[i].setrej_poor_match();
        }
    }
}

/// `compute_reject_threshold` (reject.cpp:236): the largest gap in the
/// per-character certainties, midpointed.
pub fn compute_reject_threshold(word: &WerdChoice) -> f32 {
    let blob_count = word.len();
    if blob_count == 0 {
        return 0.0;
    }
    let mut ratings: Vec<f32> = (0..blob_count).map(|i| word.certainty_at(i)).collect();
    ratings.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut bestgap = 0.0f32;
    let mut gapstart = ratings[0] - 1.0;
    if blob_count >= 3 {
        for index in 0..blob_count - 1 {
            let gap = ratings[index + 1] - ratings[index];
            if gap > bestgap {
                bestgap = gap;
                gapstart = ratings[index];
            }
        }
    }
    gapstart + bestgap / 2.0
}

/// `Tesseract::reject_edge_blobs` (reject.cpp:266).
pub fn reject_edge_blobs(
    word: &mut WerdResult,
    params: &LegacyParams,
    image_width: i32,
    image_height: i32,
) {
    let border = params.tessedit_image_border;
    let wb = word.word_box;
    if wb.left < border
        || wb.bottom < border
        || wb.right + border > image_width - 1
        || wb.top + border > image_height - 1
    {
        let blobcount = word.box_word.len();
        for blobindex in 0..blobcount {
            let b = word.box_word[blobindex];
            if (b.left < border
                || b.bottom < border
                || b.right + border > image_width - 1
                || b.top + border > image_height - 1)
                && blobindex < word.reject_map.length()
            {
                word.reject_map[blobindex].setrej_edge_char();
            }
        }
    }
}

/// `Tesseract::one_ell_conflict` (reject.cpp:297).
pub fn one_ell_conflict(
    word: &mut WerdResult,
    update_map: bool,
    unicharset: &Unicharset,
    params: &LegacyParams,
    dict: &dyn DictProbe,
) -> bool {
    let text = word.best_choice.text(unicharset);
    if !text.chars().any(|c| params.conflict_set_i_l_1.contains(c)) {
        return false;
    }

    // No confirmed alphanumerics outside the conflict set?
    let mut non_conflict_set_char = false;
    for &id in &word.best_choice.unichar_ids {
        let unit = String::from_utf8_lossy(unicharset.id_to_unichar(id)).into_owned();
        let conflict = unit.len() == 1 && params.conflict_set_i_l_1.contains(&unit);
        if (unicharset.get_isalpha(id) || unicharset.get_isdigit(id)) && !conflict {
            non_conflict_set_char = true;
            break;
        }
    }
    if !non_conflict_set_char {
        if update_map {
            reject_i_1_l(word, unicharset, params);
        }
        return true;
    }

    let perm = word.best_choice.permuter;
    let dict_perm_type = perm == SYSTEM_DAWG_PERM
        || perm == USER_DAWG_PERM
        || (params.rej_trust_doc_dawg && perm == DOC_DAWG_PERM)
        || perm == FREQ_DAWG_PERM;
    let dict_word_type = dict.valid_word(&word.best_choice.unichar_ids, false, unicharset);
    let dict_word_ok =
        dict_word_type > 0 && (params.rej_trust_doc_dawg || dict_word_type != DOC_DAWG_PERM);

    if (params.rej_1il_use_dict_word && dict_word_ok)
        || (params.rej_1il_trust_permuter_type && dict_perm_type)
        || (dict_perm_type && dict_word_ok)
    {
        let idx = first_alphanum_index(unicharset, &word.best_choice);
        if idx < 0 {
            return false;
        }
        let idx = idx as usize;
        let first = unicharset
            .id_to_unichar(word.best_choice.unichar_id(idx))
            .to_vec();
        if first.len() == 1 && first[0] == b'I' {
            let l_id = unicharset.unichar_to_id(b"l");
            word.best_choice.set_unichar_id(idx, l_id);
            if safe_dict_word(&word.best_choice, unicharset, dict) > 0 {
                let i_id = unicharset.unichar_to_id(b"I");
                word.best_choice.set_unichar_id(idx, i_id);
                if update_map {
                    word.reject_map[idx].setrej_1Il_conflict();
                }
                return true;
            }
            let i_id = unicharset.unichar_to_id(b"I");
            word.best_choice.set_unichar_id(idx, i_id);
            return false;
        }
        if first.len() == 1 && first[0] == b'l' {
            let i_id = unicharset.unichar_to_id(b"I");
            word.best_choice.set_unichar_id(idx, i_id);
            if safe_dict_word(&word.best_choice, unicharset, dict) > 0 {
                let l_id = unicharset.unichar_to_id(b"l");
                word.best_choice.set_unichar_id(idx, l_id);
                if update_map {
                    word.reject_map[idx].setrej_1Il_conflict();
                }
                return true;
            }
            let l_id = unicharset.unichar_to_id(b"l");
            word.best_choice.set_unichar_id(idx, l_id);
            return false;
        }
        return false;
    }

    // NEW 1Il code: flip a leading I/l and see whether the dictionary
    // accepts the alternative.
    let idx = first_alphanum_index(unicharset, &word.best_choice);
    if idx < 0 {
        return false;
    }
    let idx = idx as usize;
    let first = unicharset
        .id_to_unichar(word.best_choice.unichar_id(idx))
        .to_vec();
    if first.len() == 1 && first[0] == b'l' {
        let i_id = unicharset.unichar_to_id(b"I");
        word.best_choice.set_unichar_id(idx, i_id);
        if safe_dict_word(&word.best_choice, unicharset, dict) > 0 {
            // The C++ returns with the dictionary-confirmed capitalisation
            // left in place (reject.cpp's new 1Il branch does not undo it).
            return false;
        }
        let l_id = unicharset.unichar_to_id(b"l");
        word.best_choice.set_unichar_id(idx, l_id);
    } else if first.len() == 1 && first[0] == b'I' {
        let l_id = unicharset.unichar_to_id(b"l");
        word.best_choice.set_unichar_id(idx, l_id);
        if safe_dict_word(&word.best_choice, unicharset, dict) > 0 {
            return false;
        }
        let i_id = unicharset.unichar_to_id(b"I");
        word.best_choice.set_unichar_id(idx, i_id);
    }

    if word.best_choice.contains_non_1_digit(unicharset) {
        let allow_1s = word.best_choice.alpha_count(unicharset) == 0
            || word.best_choice.permuter == NUMBER_PERM;
        let mut conflict = false;
        for (i, &id) in word.best_choice.unichar_ids.iter().enumerate() {
            let unit = String::from_utf8_lossy(unicharset.id_to_unichar(id)).into_owned();
            let is_one = unit == "1";
            if (!allow_1s || !is_one)
                && unit.len() == 1
                && params.conflict_set_i_l_1.contains(&unit)
            {
                if update_map {
                    word.reject_map[i].setrej_1Il_conflict();
                }
                conflict = true;
            }
        }
        return conflict;
    }

    let word_type = acceptable_word_string(unicharset, &word.best_choice, params);
    match word_type {
        AcceptableWordType::LowerCase | AcceptableWordType::InitialCap => {
            let idx = first_alphanum_index(unicharset, &word.best_choice) as usize;
            let unit =
                String::from_utf8_lossy(unicharset.id_to_unichar(word.best_choice.unichar_id(idx)))
                    .into_owned();
            if params.conflict_set_i_l_1.contains(&unit) {
                if update_map {
                    word.reject_map[idx].setrej_1Il_conflict();
                }
                true
            } else {
                false
            }
        }
        AcceptableWordType::UpperCase => false,
        _ => {
            if update_map {
                reject_i_1_l(word, unicharset, params);
            }
            true
        }
    }
}

/// `Tesseract::dont_allow_1Il` (reject.cpp:510).
pub fn dont_allow_1il(word: &mut WerdResult, unicharset: &Unicharset, params: &LegacyParams) {
    let len = word.reject_map.length();
    let mut accepted_1il = false;
    for i in 0..len {
        if word.reject_map[i].accepted() {
            let unit =
                String::from_utf8_lossy(unicharset.id_to_unichar(word.best_choice.unichar_id(i)))
                    .into_owned();
            if unit.len() == 1 && params.conflict_set_i_l_1.contains(&unit) {
                accepted_1il = true;
            } else {
                let id = word.best_choice.unichar_id(i);
                if unicharset.get_isalpha(id) || unicharset.get_isdigit(id) {
                    return;
                }
            }
        }
    }
    if !accepted_1il {
        return;
    }
    for i in 0..len {
        let id = word.best_choice.unichar_id(i);
        let unit = String::from_utf8_lossy(unicharset.id_to_unichar(id)).into_owned();
        if unit.len() == 1
            && params.conflict_set_i_l_1.contains(&unit)
            && word.reject_map[i].accepted()
        {
            word.reject_map[i].setrej_postNN_1Il();
        }
    }
}

/// `Tesseract::count_alphanums`.
pub fn count_alphanums(word: &WerdResult, unicharset: &Unicharset) -> i32 {
    let mut count = 0;
    for i in 0..word.reject_map.length() {
        let id = word.best_choice.unichar_id(i);
        if word.reject_map[i].accepted()
            && (unicharset.get_isalpha(id) || unicharset.get_isdigit(id))
        {
            count += 1;
        }
    }
    count
}

/// `Tesseract::reject_mostly_rejects`.
pub fn reject_mostly_rejects(word: &mut WerdResult, params: &LegacyParams) {
    let len = word.reject_map.length();
    if len > 0
        && word.reject_map.reject_count() as f32 / len as f32
            >= params.rej_whole_of_mostly_reject_word_fract
    {
        word.reject_map.rej_word_mostly_rej();
    }
}

/// `Tesseract::repeated_nonalphanum_wd`.
pub fn repeated_nonalphanum_wd(
    word: &mut WerdResult,
    unicharset: &Unicharset,
    params: &LegacyParams,
) -> bool {
    if word.best_choice.len() <= 1 {
        return false;
    }
    let first = String::from_utf8_lossy(unicharset.id_to_unichar(word.best_choice.unichar_id(0)))
        .into_owned();
    if !params.ok_repeated_ch_non_alphanum_wds.contains(&first) {
        return false;
    }
    let uid = word.best_choice.unichar_id(0);
    if word.best_choice.unichar_ids[1..]
        .iter()
        .any(|&id| id != uid)
    {
        return false;
    }
    let (mut quality, mut accepted) = (0, 0);
    super::docqual::word_char_quality(word, &mut quality, &mut accepted);
    quality == word.best_choice.len() as i32 && quality == accepted
}

/// `Tesseract::flip_hyphens` (reject.cpp:600).
pub fn flip_hyphens(word: &mut WerdResult, unicharset: &Unicharset, params: &LegacyParams) {
    if params.tessedit_lower_flip_hyphen <= 1.0 {
        return;
    }
    let num_blobs = word.rebuild_blobs.len();
    let unichar_dash = unicharset.unichar_to_id(b"-");
    let mut prev_right = -9999;
    for i in 0..word.best_choice.len().min(num_blobs) {
        let out_box = word.rebuild_blobs[i].bbox;
        let next_left = if i + 1 == num_blobs {
            9999
        } else {
            word.rebuild_blobs[i + 1].bbox.left
        };
        if (out_box.width() as f32) > 8.0 * word.denorm.x_scale
            && out_box.left > prev_right
            && out_box.right < next_left
        {
            let aspect_ratio = out_box.width() as f32 / out_box.height().max(1) as f32;
            let id = word.best_choice.unichar_id(i);
            if unicharset.eq(id, ".") {
                if aspect_ratio >= params.tessedit_upper_flip_hyphen
                    && unichar_dash >= 0
                    && unicharset.contains_unichar_id(unichar_dash)
                    && unicharset.get_enabled(unichar_dash)
                {
                    word.best_choice.set_unichar_id(i, unichar_dash);
                    if word.reject_map[i].rejected() {
                        word.reject_map[i].setrej_hyphen_accept();
                    }
                }
                if aspect_ratio > params.tessedit_lower_flip_hyphen && word.reject_map[i].accepted()
                {
                    word.reject_map[i].setrej_hyphen();
                }
            } else if id == unichar_dash {
                if aspect_ratio >= params.tessedit_upper_flip_hyphen
                    && word.reject_map[i].rejected()
                {
                    word.reject_map[i].setrej_hyphen_accept();
                }
                if aspect_ratio <= params.tessedit_lower_flip_hyphen
                    && word.reject_map[i].accepted()
                {
                    word.reject_map[i].setrej_hyphen();
                }
            }
        }
        prev_right = out_box.right;
    }
}

fn non_o_upper(unicharset: &Unicharset, id: i32) -> bool {
    unicharset.get_isupper(id) && !unicharset.eq(id, "O")
}
fn non_0_digit(unicharset: &Unicharset, id: i32) -> bool {
    unicharset.get_isdigit(id) && !unicharset.eq(id, "0")
}

/// `Tesseract::flip_0O` (reject.cpp:651).
pub fn flip_0o(word: &mut WerdResult, unicharset: &Unicharset, params: &LegacyParams) {
    if !params.tessedit_flip_0o {
        return;
    }
    let num_blobs = word.rebuild_blobs.len();
    for i in 0..word.best_choice.len().min(num_blobs) {
        let id = word.best_choice.unichar_id(i);
        if unicharset.get_isupper(id) || unicharset.get_isdigit(id) {
            let out_box = word.rebuild_blobs[i].bbox;
            if (out_box.top as f32)
                < super::model::K_BLN_BASELINE_OFFSET + super::model::K_BLN_X_HEIGHT
                || (out_box.bottom as f32)
                    > super::model::K_BLN_BASELINE_OFFSET + super::model::K_BLN_X_HEIGHT / 4.0
            {
                return;
            }
        }
    }
    let unichar_0 = unicharset.unichar_to_id(b"0");
    let unichar_o = unicharset.unichar_to_id(b"O");
    if unichar_0 < 0
        || !unicharset.get_enabled(unichar_0)
        || unichar_o < 0
        || !unicharset.get_enabled(unichar_o)
    {
        return;
    }
    let len = word.best_choice.len();
    let mut i = 1;
    while i < len {
        let id = word.best_choice.unichar_id(i);
        if id == unichar_0 || id == unichar_o {
            // A0A
            if i + 1 < len
                && non_o_upper(unicharset, word.best_choice.unichar_id(i - 1))
                && non_o_upper(unicharset, word.best_choice.unichar_id(i + 1))
            {
                word.best_choice.set_unichar_id(i, unichar_o);
            }
            // A00A
            if non_o_upper(unicharset, word.best_choice.unichar_id(i - 1))
                && i + 2 < len
                && (word.best_choice.unichar_id(i + 1) == unichar_0
                    || word.best_choice.unichar_id(i + 1) == unichar_o)
                && i + 2 < len
                && non_o_upper(unicharset, word.best_choice.unichar_id(i + 2))
            {
                word.best_choice.set_unichar_id(i, unichar_o);
                i += 1;
            }
            // AA0<non digit or end>
            if i > 1
                && non_o_upper(unicharset, word.best_choice.unichar_id(i - 2))
                && non_o_upper(unicharset, word.best_choice.unichar_id(i - 1))
                && ((i + 1 < len
                    && !unicharset.get_isdigit(word.best_choice.unichar_id(i + 1))
                    && !unicharset.eq(word.best_choice.unichar_id(i + 1), "l")
                    && !unicharset.eq(word.best_choice.unichar_id(i + 1), "I"))
                    || i == len - 1)
            {
                word.best_choice.set_unichar_id(i, unichar_o);
            }
            // 9O9
            if non_0_digit(unicharset, word.best_choice.unichar_id(i - 1))
                && i + 1 < len
                && non_0_digit(unicharset, word.best_choice.unichar_id(i + 1))
            {
                word.best_choice.set_unichar_id(i, unichar_0);
            }
            // 9OOO
            if non_0_digit(unicharset, word.best_choice.unichar_id(i - 1))
                && i + 2 < len
                && (word.best_choice.unichar_id(i + 1) == unichar_0
                    || word.best_choice.unichar_id(i + 1) == unichar_o)
                && (word.best_choice.unichar_id(i + 2) == unichar_0
                    || word.best_choice.unichar_id(i + 2) == unichar_o)
            {
                word.best_choice.set_unichar_id(i, unichar_0);
                word.best_choice.set_unichar_id(i + 1, unichar_0);
                word.best_choice.set_unichar_id(i + 2, unichar_0);
                i += 2;
            }
            // 9OO<non upper>
            if non_0_digit(unicharset, word.best_choice.unichar_id(i - 1))
                && i + 2 < len
                && (word.best_choice.unichar_id(i + 1) == unichar_0
                    || word.best_choice.unichar_id(i + 1) == unichar_o)
                && !unicharset.get_isupper(word.best_choice.unichar_id(i + 2))
            {
                word.best_choice.set_unichar_id(i, unichar_0);
                word.best_choice.set_unichar_id(i + 1, unichar_0);
                i += 1;
            }
            // 9O<non upper>
            if non_0_digit(unicharset, word.best_choice.unichar_id(i - 1))
                && i + 1 < len
                && !unicharset.get_isupper(word.best_choice.unichar_id(i + 1))
            {
                word.best_choice.set_unichar_id(i, unichar_0);
            }
            // 9[.,]OOO..
            if i > 1
                && (unicharset.eq(word.best_choice.unichar_id(i - 1), ".")
                    || unicharset.eq(word.best_choice.unichar_id(i - 1), ","))
                && (unicharset.get_isdigit(word.best_choice.unichar_id(i - 2))
                    || word.best_choice.unichar_id(i - 2) == unichar_o)
            {
                if word.best_choice.unichar_id(i - 2) == unichar_o {
                    word.best_choice.set_unichar_id(i - 2, unichar_0);
                }
                while i < len
                    && (word.best_choice.unichar_id(i) == unichar_o
                        || word.best_choice.unichar_id(i) == unichar_0)
                {
                    word.best_choice.set_unichar_id(i, unichar_0);
                    i += 1;
                }
                i = i.saturating_sub(1);
            }
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccmain::legacy::model::{
        BlobShape, R_MOSTLY_REJ, RejMap, TBox, WerdChoice, WerdResult, WordSet,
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

    fn word(text: &str, u: &Unicharset) -> WerdResult {
        WerdResult::new(WerdChoice::from_text(text, u).unwrap())
    }

    #[test]
    fn reject_threshold_finds_the_largest_gap() {
        let mut w = WerdChoice::from_text("abc", &us()).unwrap();
        w.certainties = vec![-9.0, -8.9, -1.0];
        let t = compute_reject_threshold(&w);
        assert!((t - (-4.95)).abs() < 1e-5, "{t}");
    }

    #[test]
    fn reject_blanks_and_poor_matches_follow_the_threshold() {
        let u = us();
        let mut w = word("a b", &u);
        w.best_choice.certainties = vec![-0.1, -0.1, -9.0];
        reject_blanks(&mut w, &u);
        assert!(w.reject_map[1].perm_rejected());
        reject_poor_matches(&mut w, &u);
        assert!(w.reject_map[2].rejected());
        assert!(w.reject_map[0].accepted());
    }

    #[test]
    fn one_ell_conflict_rejects_a_bare_one_and_keeps_dict_words() {
        let u = us();
        let p = LegacyParams::default();
        let empty = WordSet::default();
        let mut w = word("1", &u);
        assert!(one_ell_conflict(&mut w, true, &u, &p, &empty));
        assert!(w.reject_map[0].perm_rejected());

        let dict = WordSet::new(&["Illinois"], &u, SYSTEM_DAWG_PERM);
        let mut w = word("Illinois", &u);
        w.best_choice.permuter = SYSTEM_DAWG_PERM;
        assert!(!one_ell_conflict(&mut w, true, &u, &p, &dict));
        assert!(w.reject_map[0].accepted());
    }

    #[test]
    fn flip_zero_o_follows_the_context_rules() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("A0A", &u);
        flip_0o(&mut w, &u, &p);
        assert_eq!(w.best_choice.text(&u), "AOA");

        let mut w = word("9O9", &u);
        flip_0o(&mut w, &u, &p);
        assert_eq!(w.best_choice.text(&u), "909");
    }

    #[test]
    fn flip_hyphens_uses_the_aspect_ratio() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("-", &u);
        w.denorm.x_scale = 1.0;
        // width 20, height 5 => aspect 4 >= upper 1.8
        w.rebuild_blobs = vec![BlobShape::new(TBox::new(0, 0, 20, 5))];
        w.reject_map[0].setrej_poor_match();
        flip_hyphens(&mut w, &u, &p);
        assert!(w.reject_map[0].accepted());
    }

    #[test]
    fn edge_blobs_are_rejected_only_near_the_border() {
        let u = us();
        let p = LegacyParams {
            tessedit_image_border: 2,
            ..Default::default()
        };
        let mut w = word("ab", &u);
        w.word_box = TBox::new(0, 5, 20, 20);
        w.box_word = vec![TBox::new(0, 5, 8, 20), TBox::new(9, 5, 18, 20)];
        reject_edge_blobs(&mut w, &p, 100, 100);
        assert!(w.reject_map[0].rejected());
        assert!(w.reject_map[1].accepted());
    }

    #[test]
    fn dont_allow_1il_rejects_a_lone_accepted_conflict_char() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("1", &u);
        w.reject_map = RejMap::new(1);
        w.reject_map[0].setrej_nn_accept();
        assert!(w.reject_map[0].accepted());
        dont_allow_1il(&mut w, &u, &p);
        assert!(w.reject_map[0].rejected());
    }

    #[test]
    fn repeated_nonalphanum_word_needs_perfect_char_quality() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("---", &u);
        w.reject_map = RejMap::new(3);
        let boxes = vec![
            crate::ccmain::legacy::model::TBox::new(0, 0, 10, 10),
            crate::ccmain::legacy::model::TBox::new(10, 0, 20, 10),
            crate::ccmain::legacy::model::TBox::new(20, 0, 30, 10),
        ];
        w.box_word = boxes.clone();
        w.rebuild_blobs = boxes
            .iter()
            .map(|b| crate::ccmain::legacy::model::BlobShape::new(*b))
            .collect();
        w.bln_boxes = Some(boxes);
        assert!(repeated_nonalphanum_wd(&mut w, &u, &p));
        w.bln_boxes = None;
        assert!(!repeated_nonalphanum_wd(&mut w, &u, &p));
    }

    #[test]
    fn count_alphanums_ignores_rejected_and_punctuation() {
        let u = us();
        let mut w = word("a-b", &u);
        w.reject_map = RejMap::new(3);
        assert_eq!(count_alphanums(&w, &u), 2);
        w.reject_map[0].setrej_poor_match();
        assert_eq!(count_alphanums(&w, &u), 1);
    }

    #[test]
    fn reject_mostly_rejects_uses_the_fraction_limit() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("abc", &u);
        w.reject_map = RejMap::new(3);
        w.reject_map[0].setrej_poor_match();
        w.reject_map[1].setrej_poor_match();
        reject_mostly_rejects(&mut w, &p);
        assert!(w.reject_map[2].accepted(), "2/3 is below 0.85");

        let p = LegacyParams {
            rej_whole_of_mostly_reject_word_fract: 0.5,
            ..Default::default()
        };
        reject_mostly_rejects(&mut w, &p);
        assert_eq!(w.reject_map.reject_count(), 3);
        assert!(w.reject_map[2].flag(R_MOSTLY_REJ));
    }

    #[test]
    fn one_ell_conflict_prefers_the_other_case_when_the_dict_has_it() {
        let u = us();
        let p = LegacyParams::default();
        let dict = WordSet::new(&["Illinois"], &u, SYSTEM_DAWG_PERM);
        let mut w = word("lllinois", &u);
        w.best_choice.permuter = SYSTEM_DAWG_PERM;
        assert!(one_ell_conflict(&mut w, true, &u, &p, &dict));
        assert_eq!(w.best_choice.text(&u), "lllinois");
        assert!(w.reject_map[0].perm_rejected());

        // The matching case is accepted.
        let mut w = word("Illinois", &u);
        w.best_choice.permuter = SYSTEM_DAWG_PERM;
        assert!(!one_ell_conflict(&mut w, true, &u, &p, &dict));
    }

    #[test]
    fn one_ell_conflict_handles_digit_words() {
        let u = us();
        let p = LegacyParams::default();
        let empty = WordSet::default();

        // Only conflict chars: the whole word is rejected.
        let mut w = word("111", &u);
        assert!(one_ell_conflict(&mut w, true, &u, &p, &empty));
        assert_eq!(w.reject_map.reject_count(), 3);

        // A non-1 digit, but no alphas and not NUMBER_PERM: allow the 1s.
        let mut w = word("123", &u);
        assert!(!one_ell_conflict(&mut w, true, &u, &p, &empty));

        // An alpha alongside a non-1 digit: reject the 1.
        let mut w = word("1a2", &u);
        assert!(one_ell_conflict(&mut w, true, &u, &p, &empty));
        assert!(w.reject_map[0].perm_rejected());
        assert!(w.reject_map[2].accepted());
    }

    #[test]
    fn one_ell_conflict_uses_the_word_shape_when_the_permuter_is_unknown() {
        let u = us();
        let p = LegacyParams::default();

        // A leading l whose capitalised form is a dict word is trusted.
        let dict = WordSet::new(&["Idea"], &u, SYSTEM_DAWG_PERM);
        let mut w = word("ldea", &u);
        assert!(!one_ell_conflict(&mut w, true, &u, &p, &dict));
        // C++ leaves the dictionary-confirmed capitalisation in place.
        assert_eq!(w.best_choice.text(&u), "Idea");

        // All-lower-case: the leading l is a conflict.
        let empty = WordSet::default();
        let mut w = word("lamp", &u);
        assert!(one_ell_conflict(&mut w, true, &u, &p, &empty));
        assert!(w.reject_map[0].perm_rejected());

        // Upper case is trusted.
        let mut w = word("LAMP", &u);
        assert!(!one_ell_conflict(&mut w, true, &u, &p, &empty));
    }

    #[test]
    fn one_ell_conflict_rejects_punctuated_mixed_words() {
        let u = us();
        let p = LegacyParams::default();
        let empty = WordSet::default();
        let mut w = word("I|x", &u);
        assert!(one_ell_conflict(&mut w, true, &u, &p, &empty));
        assert!(w.reject_map[0].perm_rejected());
    }

    #[test]
    fn set_done_rejects_ambiguous_and_non_dictionary_words() {
        let u = us();
        let p = LegacyParams::default();
        let empty = WordSet::default();

        let mut w = word("hello", &u);
        w.tess_accepted = true;
        w.best_choice.permuter = SYSTEM_DAWG_PERM;
        set_done(&mut w, 1, &u, &p, &empty);
        assert!(w.done);

        w.best_choice.dangerous_ambig = true;
        set_done(&mut w, 1, &u, &p, &empty);
        assert!(!w.done);

        let mut w = word("hello", &u);
        w.tess_accepted = true;
        w.best_choice.permuter = NO_PERM;
        set_done(&mut w, 1, &u, &p, &empty);
        assert!(!w.done);
    }

    #[test]
    fn flip_zero_o_handles_the_longer_context_rules() {
        let u = us();
        let p = LegacyParams::default();
        let flip = |s: &str| {
            let mut w = word(s, &u);
            flip_0o(&mut w, &u, &p);
            w.best_choice.text(&u)
        };
        assert_eq!(flip("A0A"), "AOA");
        assert_eq!(flip("A00A"), "AO0A");
        assert_eq!(flip("9O9"), "909");
        assert_eq!(flip("9OOO"), "9000");
        assert_eq!(flip("9OOa"), "900a");
        assert_eq!(flip("9Oa"), "90a");
        assert_eq!(flip("9.000"), "9.000");
    }

    #[test]
    fn flip_zero_o_bails_out_when_baseline_is_off() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word("A0A", &u);
        // top above kBlnBaselineOffset + kBlnXHeight = 128
        w.rebuild_blobs = vec![BlobShape::new(TBox::new(0, 90, 10, 130))];
        flip_0o(&mut w, &u, &p);
        assert_eq!(w.best_choice.text(&u), "A0A");
    }

    #[test]
    fn flip_hyphens_turns_a_wide_period_into_a_dash() {
        let u = us();
        let p = LegacyParams::default();
        let mut w = word(".", &u);
        w.denorm.x_scale = 1.0;
        w.rebuild_blobs = vec![BlobShape::new(TBox::new(0, 0, 20, 5))];
        w.reject_map[0].setrej_poor_match();
        flip_hyphens(&mut w, &u, &p);
        assert_eq!(w.best_choice.text(&u), "-");
        // The wide blob is accepted as a hyphen, then the `> lower` rule
        // immediately marks it a suspected hyphen, as the C++ does.
        assert!(w.reject_map[0].flag(crate::ccmain::legacy::model::R_HYPHEN));
    }

    #[test]
    fn make_reject_map_mode_zero_rejects_poor_matches() {
        let u = us();
        let p = LegacyParams::default();
        let dict = WordSet::default();
        let mut w = word("abc", &u);
        w.best_choice.certainties = vec![-9.0, -0.2, -0.1];
        w.reject_map = RejMap::new(3);
        make_reject_map(&mut w, 1, &u, &p, &dict, 100, 100);
        assert!(w.reject_map[0].rejected());
        assert!(w.reject_map[1].accepted());
    }
}
