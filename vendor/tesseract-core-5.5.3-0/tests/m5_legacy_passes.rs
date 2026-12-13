//! M5: the legacy `reject.cpp` / `docqual.cpp` / `fixspace.cpp` passes,
//! driven over the explicit result model and wired to the real eng DAWGs.
//!
//! The LSTM build never calls these (the C++ gates them behind
//! `DISABLED_LEGACY_ENGINE`), so this is the module-level wiring: the same
//! `Dict` the LSTM beam loads answers `valid_word` for the reject heuristics,
//! and the driver runs the same pass order `recog_all_words` uses.

use std::path::PathBuf;

use tesseract_core::ccmain::legacy::{
    BlobShape, BlockRes, LegacyParams, LegacyPasses, PageRes, RejMap, RowRes, TBox, WerdChoice,
    WerdResult, fix_fuzzy_space_list, reject::make_reject_map,
};
use tesseract_core::ccutil::tessdatamanager::{TessdataManager, TessdataType};
use tesseract_core::ccutil::unicharset::Unicharset;
use tesseract_core::dict::dawg::Dawg;
use tesseract_core::dict::runtime::{
    DawgType, Dict, NUMBER_PERM, PUNC_PERM, SYSTEM_DAWG_PERM, USER_DAWG_PERM, USER_PATTERN_PERM,
    UserDictOptions,
};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load() -> Option<(Dict, Unicharset)> {
    let (dawgs, us) = load_dawgs()?;
    Some((Dict::load_lstm(dawgs), us))
}

fn load_dawgs() -> Option<(Vec<Dawg>, Unicharset)> {
    let trained = root().join(".oracle/tessdata/eng.traineddata");
    if !trained.exists() {
        eprintln!("skip: build oracle first");
        return None;
    }
    let bytes = std::fs::read(&trained).unwrap();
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
        let mut d = Dawg::Squished(tesseract_core::dict::SquishedDawg::read(&mut fp).unwrap());
        if let Dawg::Squished(ref mut s) = d {
            s.dawg_type = dtype;
            s.permuter = perm;
            s.lang = "eng".into();
        }
        dawgs.push(d);
    }
    let mut us = Unicharset::new();
    us.load(
        false,
        &std::fs::read(root().join("tests/fixtures/eng.lstm-unicharset")).unwrap(),
    )
    .unwrap();
    Some((dawgs, us))
}

fn word(text: &str, us: &Unicharset) -> WerdResult {
    WerdResult::new(WerdChoice::from_text(text, us).unwrap())
}

#[test]
fn the_real_eng_dawgs_answer_the_reject_heuristics() {
    let Some((dict, us)) = load() else { return };
    let the = WerdChoice::from_text("the", &us).unwrap();
    assert_eq!(
        dict.valid_word(&the.unichar_ids, false, &us),
        SYSTEM_DAWG_PERM
    );
    let garbage = WerdChoice::from_text("qzx", &us).unwrap();
    assert_eq!(
        dict.valid_word(&garbage.unichar_ids, false, &us),
        0,
        "qzx is not in the eng LSTM dawg"
    );
}

#[test]
fn reject_pass_rejects_a_bare_one_against_the_real_dictionary() {
    let Some((dict, us)) = load() else { return };
    let params = LegacyParams {
        tessedit_reject_mode: 5,
        ..Default::default()
    };
    let mut w = word("1", &us);
    make_reject_map(&mut w, 1, &us, &params, &dict, 100, 100);
    assert!(w.reject_map[0].perm_rejected());
}

#[test]
fn driver_rejects_a_page_over_the_document_limit() {
    let Some((dict, us)) = load() else { return };
    let params = LegacyParams::default();
    let passes = LegacyPasses {
        params: &params,
        dict: &dict,
        unicharset: &us,
        image_width: 200,
        image_height: 200,
    };
    let mut w = word("zqxj", &us);
    w.reject_map = RejMap::new(4);
    w.reject_map.rej_word_doc_rej();
    w.word_box = TBox::new(0, 0, 40, 40);
    w.rebuild_blobs = vec![BlobShape::new(TBox::new(0, 0, 40, 40))];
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
    page.recompute_stats();
    passes.rejection_passes(&mut page);
    assert!(page.rejected);
}

#[test]
fn user_word_and_pattern_tries_feed_the_real_dictionary() {
    let Some((dawgs, us)) = load_dawgs() else {
        return;
    };
    let mut ids = Vec::new();
    assert!(
        us.encode_string(b"blorptastic", false, &mut ids, None, None),
        "fixture word is encodable"
    );

    let words = UserDictOptions {
        user_words_file: root()
            .join("tests/fixtures/userdict-words.txt")
            .to_string_lossy()
            .into_owned(),
        ..Default::default()
    };
    let with_word = Dict::load_lstm_with_user(dawgs.clone(), "eng", &us, &words);
    assert_eq!(with_word.valid_word(&ids, false, &us), USER_DAWG_PERM);

    let patterns = UserDictOptions {
        user_patterns_file: root()
            .join("tests/fixtures/userdict-pattern.txt")
            .to_string_lossy()
            .into_owned(),
        ..Default::default()
    };
    let with_pattern = Dict::load_lstm_with_user(dawgs.clone(), "eng", &us, &patterns);
    assert_eq!(with_pattern.valid_word(&ids, false, &us), USER_PATTERN_PERM);

    let plain = Dict::load_lstm(dawgs);
    assert_eq!(plain.valid_word(&ids, false, &us), 0);
}

#[test]
fn fixspace_search_drives_a_permutation_through_the_real_dict() {
    let Some((dict, us)) = load() else { return };
    let params = LegacyParams::default();
    let mut a = word("the", &us);
    a.best_choice.permuter = 0;
    a.word_box = TBox::new(0, 0, 30, 30);
    let mut b = word("cat", &us);
    b.best_choice.permuter = 0;
    b.word_box = TBox::new(40, 0, 70, 30);
    let mut words = vec![a, b];
    let mut calls = 0;
    let mut recognizer = |ws: &mut [WerdResult]| {
        calls += 1;
        for w in ws {
            if w.combination {
                let text = w.best_choice.text(&us);
                let perm = dict.valid_word(&w.best_choice.unichar_ids, false, &us);
                if perm != 0 {
                    w.tess_accepted = true;
                    w.best_choice.permuter = perm;
                    assert_eq!(text, "thecat");
                }
            }
        }
    };
    fix_fuzzy_space_list(&mut words, &us, &params, &mut recognizer);
    assert!(calls > 0, "the permutation search ran");
}
