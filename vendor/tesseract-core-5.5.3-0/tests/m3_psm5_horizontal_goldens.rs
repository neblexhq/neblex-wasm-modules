//! PSM 5 on horizontal pages: the oracle's text for the three fixtures that
//! used to diverge.
//!
//! PSM 5 treats every page as a single block of *vertical* text
//! (`PSM_SINGLE_BLOCK_VERT_TEXT`, publictypes.h:164), so the page is rotated a
//! quarter turn, the rows and baselines are made in that frame, and each
//! reading unit is recognized from the original image. The port used to emit
//! different recognition crops on these three pages because its baseline rows
//! ran in a frame shifted from the C++'s page frame (the displacement
//! histogram quantized a shifted value, rounding to a different bucket) and
//! because `make_rows` can leave a row's blob list out of x order — the C++
//! re-sorts it in the baseline block's constructor, which the port did not do.
//! A fourth difference, an empty line for the wide-bar row the word maker
//! gives no words, came from emitting a result for a row `cleanup_blocks`
//! deletes.
//!
//! The goldens are `tests/fixtures/<fixture>-psm5.txt`, produced by
//! `tesseract tests/images/<fixture>.png out --psm 5` with the oracle.
//! `phototest-2col-psm5.txt` is the vertical-text fixture from
//! `m3_psm_golden_extra.rs`; these three are the horizontal pages, where the
//! quarter turn and the degenerate rows expose the differences above.

use std::path::{Path, PathBuf};

use tesseract_core::api::{PageSegMode, Tesseract};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_engine() -> Option<Tesseract> {
    let trained = repo_root().join(".oracle/tessdata/eng.traineddata");
    if !trained.exists() {
        eprintln!("skip: run tools/build-oracle.sh first");
        return None;
    }
    let bytes = std::fs::read(&trained).unwrap();
    Some(Tesseract::from_traineddata(&bytes).expect("load eng"))
}

/// Recognize `tests/images/<stem>.png` under PSM 5 and compare with the
/// oracle's text.
fn check(stem: &str) {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let golden =
        std::fs::read_to_string(repo_root().join(format!("tests/fixtures/{stem}-psm5.txt")))
            .expect("the golden text is present");
    let bytes = std::fs::read(repo_root().join(format!("tests/images/{stem}.png"))).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_page_text(&raw, PageSegMode::SingleBlockVertText)
        .expect("the mode runs");
    assert_eq!(
        text.trim_end_matches('\n'),
        golden.trim_end_matches('\n'),
        "PSM 5 text on {stem} against the oracle",
    );
}

#[test]
fn psm5_matches_the_oracle_on_phototest() {
    check("phototest");
}

#[test]
fn psm5_matches_the_oracle_on_phototest_3lines() {
    check("phototest-3lines");
}

/// The underline page's wide bar is a row the word maker gives no words.
/// `cleanup_blocks` deletes such a row, so the oracle's output has no line for
/// it — the port used to emit an empty one.
#[test]
fn psm5_emits_no_line_for_a_wordless_row() {
    check("underline-probe");
}
