// The legacy post-processing driver: the order `control.cpp`'s
// `recog_all_words` uses — pass 1 `make_reject_map` per word, then the
// rejection passes over the page, then `fix_fuzzy_spaces`.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::unicharset::Unicharset;
use crate::dict::runtime::{FREQ_DAWG_PERM, SYSTEM_DAWG_PERM, USER_DAWG_PERM};

use super::docqual::{
    quality_based_rejection, word_blob_quality, word_char_quality, word_outline_errs,
};
use super::fixspace::{MatchWords, fix_fuzzy_spaces};
use super::model::{DictProbe, LegacyParams, PageRes, WerdResult};
use super::reject::make_reject_map;

/// `quality_rej_pc`-style document statistics gathered by
/// `rejection_passes` (control.cpp:603-681).
#[derive(Clone, Copy, Debug, Default)]
pub struct PageQuality {
    pub char_count: i32,
    pub rej_count: i32,
    pub dict_words: i32,
    pub doc_blob_quality: i32,
    pub doc_outline_errs: i32,
    pub doc_char_quality: i32,
    pub good_char_count: i32,
    pub doc_good_char_quality: i32,
}

/// The legacy pass driver over the explicit result model.
pub struct LegacyPasses<'a> {
    pub params: &'a LegacyParams,
    pub dict: &'a dyn DictProbe,
    pub unicharset: &'a Unicharset,
    pub image_width: i32,
    pub image_height: i32,
}

impl<'a> LegacyPasses<'a> {
    /// `match_word_pass_n`'s `make_reject_map`.
    pub fn reject_word(&self, word: &mut WerdResult, pass: i32) {
        make_reject_map(
            word,
            pass,
            self.unicharset,
            self.params,
            self.dict,
            self.image_width,
            self.image_height,
        );
    }

    /// `Tesseract::rejection_passes` passes 5/6 (control.cpp:603).
    pub fn rejection_passes(&self, page: &mut PageRes) -> PageQuality {
        // `tessedit_test_adaption` skips both pass 5 and pass 6 entirely.
        if self.params.tessedit_test_adaption {
            return PageQuality::default();
        }
        page.recompute_stats();
        let mut stats = PageQuality {
            char_count: page.char_count,
            rej_count: page.rej_count,
            ..Default::default()
        };
        for block in &mut page.blocks {
            for row in &mut block.rows {
                for word in &mut row.words {
                    let chars = word.reject_map.length() as i32;
                    let rejects = word.reject_map.reject_count() as i32;
                    let blob_quality = word_blob_quality(word);
                    stats.doc_blob_quality += blob_quality;
                    let outline_errs = word_outline_errs(word, self.unicharset, self.params);
                    stats.doc_outline_errs += outline_errs;
                    let (mut all_char_quality, mut accepted_all_char_quality) = (0, 0);
                    word_char_quality(word, &mut all_char_quality, &mut accepted_all_char_quality);
                    stats.doc_char_quality += all_char_quality;
                    let perm = word.best_choice.permuter;
                    if matches!(perm, SYSTEM_DAWG_PERM | FREQ_DAWG_PERM | USER_DAWG_PERM) {
                        stats.good_char_count += chars - rejects;
                        stats.doc_good_char_quality += accepted_all_char_quality;
                    }
                    if perm == USER_DAWG_PERM {
                        stats.dict_words += 1;
                    }
                    // pass 5's bad-quality rejection (control.cpp:665).
                    if self.params.tessedit_reject_bad_qual_wds
                        && blob_quality == 0
                        && outline_errs >= chars
                    {
                        word.reject_map.rej_word_bad_quality();
                    }
                }
            }
        }
        let cc = stats.char_count.max(1) as f32;
        let good_quality_doc = (stats.rej_count as f32 / cc) <= self.params.quality_rej_pc
            && (stats.doc_blob_quality as f32 / cc) >= self.params.quality_blob_pc
            && (stats.doc_outline_errs as f32 / cc) <= self.params.quality_outline_pc
            && (stats.doc_char_quality as f32 / cc) >= self.params.quality_char_pc;
        quality_based_rejection(
            page,
            good_quality_doc,
            self.unicharset,
            self.params,
            self.dict,
        );
        stats
    }

    /// `tessedit_fix_fuzzy_spaces` (control.cpp:388-392).
    pub fn fix_fuzzy_spaces(&self, page: &mut PageRes, match_words: &mut MatchWords<'_>) {
        if self.params.tessedit_fix_fuzzy_spaces {
            fix_fuzzy_spaces(page, self.unicharset, self.params, self.dict, match_words);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccmain::legacy::model::{BlockRes, RejMap, RowRes, WerdChoice, WordSet};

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
    fn driver_runs_reject_then_rejection_passes() {
        let u = us();
        let p = LegacyParams::default();
        let dict = WordSet::default();
        let passes = LegacyPasses {
            params: &p,
            dict: &dict,
            unicharset: &u,
            image_width: 100,
            image_height: 100,
        };
        let mut w = word("abc", &u);
        w.best_choice.certainties = vec![-9.0, -0.2, -0.1];
        passes.reject_word(&mut w, 1);
        assert!(w.reject_map[0].rejected());

        let mut page = PageRes {
            blocks: vec![BlockRes {
                rows: vec![RowRes {
                    words: vec![w],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let quality = passes.rejection_passes(&mut page);
        assert_eq!(quality.char_count, 3);
        assert!(quality.rej_count > 0);
    }

    #[test]
    fn rejection_passes_rejects_words_with_no_blob_quality() {
        let u = us();
        let p = LegacyParams::default();
        let dict = WordSet::default();
        let passes = LegacyPasses {
            params: &p,
            dict: &dict,
            unicharset: &u,
            image_width: 100,
            image_height: 100,
        };
        let mut w = word("ab", &u);
        w.reject_map = RejMap::new(2);
        // Two outlines per alpha blob, so outline_errs == chars, and no
        // bln_boxes means blob_quality == 0.
        w.rebuild_blobs = vec![
            crate::ccmain::legacy::model::BlobShape::new(crate::ccmain::legacy::model::TBox::new(
                0, 0, 5, 5,
            )),
            crate::ccmain::legacy::model::BlobShape::new(crate::ccmain::legacy::model::TBox::new(
                5, 0, 10, 5,
            )),
        ];
        for b in &mut w.rebuild_blobs {
            b.outlines
                .push(crate::ccmain::legacy::model::TBox::new(0, 0, 1, 1));
        }
        let mut page = PageRes {
            blocks: vec![BlockRes {
                rows: vec![RowRes {
                    words: vec![w],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        passes.rejection_passes(&mut page);
        assert!(
            page.blocks[0].rows[0].words[0]
                .reject_map
                .display_string()
                .chars()
                .all(|c| c != '1')
        );
        assert_eq!(page.blocks[0].rows[0].words[0].reject_map.reject_count(), 2);
    }

    #[test]
    fn test_adaption_skips_both_rejection_passes() {
        let u = us();
        let p = LegacyParams {
            tessedit_test_adaption: true,
            ..Default::default()
        };
        let dict = WordSet::default();
        let passes = LegacyPasses {
            params: &p,
            dict: &dict,
            unicharset: &u,
            image_width: 100,
            image_height: 100,
        };
        let mut w = word("ab", &u);
        w.reject_map = RejMap::new(2);
        let mut page = PageRes {
            blocks: vec![BlockRes {
                rows: vec![RowRes {
                    words: vec![w],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let q = passes.rejection_passes(&mut page);
        assert_eq!(q.char_count, 0);
        assert_eq!(page.blocks[0].rows[0].words[0].reject_map.accept_count(), 2);
    }

    #[test]
    fn driver_keeps_a_clean_page() {
        let u = us();
        let p = LegacyParams::default();
        let dict = WordSet::default();
        let passes = LegacyPasses {
            params: &p,
            dict: &dict,
            unicharset: &u,
            image_width: 100,
            image_height: 100,
        };
        let mut w = word("abc", &u);
        w.reject_map = RejMap::new(3);
        w.tess_accepted = true;
        let mut page = PageRes {
            blocks: vec![BlockRes {
                rows: vec![RowRes {
                    words: vec![w],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        passes.rejection_passes(&mut page);
        assert!(page.blocks[0].rows[0].words[0].reject_map.accept_count() == 3);
    }
}
