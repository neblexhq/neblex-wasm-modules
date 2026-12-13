//! M3 end-to-end golden for a page that really triggers the underline family.
//!
//! None of the older fixtures reach textord/underlin.cpp — running the oracle
//! with `textord_restore_underlines` on and off gives byte-identical output on
//! all of them — so this fixture exists to put the family on the end-to-end
//! path. `tests/images/underline-probe.png` is one real text line (pasted from
//! the two-column fixture) with a bar drawn three pixels under it, built by
//! `tools/gen-underline-fixture.py`.
//!
//! The oracle does separate the bar on this page: with `textord_show_final_rows`
//! on it prints
//!
//! ```text
//! Testing underline on blob at (20,134)->(228,137), base=145
//! Underlined blob at:Bounding box=(20,134)->(228,137)
//! ```
//!
//! and the same run on the fixture without the bar prints neither line. Note
//! that the `textord_restore_underlines` contrast is NOT the probe to use here:
//! that pass only puts back pieces whose middle band has ink, and this bar sits
//! below the line, so both settings legitimately agree.
//!
//! What is pinned below is that the port reads the page as the oracle does. If
//! the port mishandled the separation — treating the bar as a text line, say —
//! its text and boxes would differ.
//!
//! The goldens `tests/fixtures/phototest-underline-psm6.txt` and `.tsv` come
//! from `tesseract tests/images/underline-probe.png out --psm 6` and the same
//! with `-c tessedit_create_tsv=1`.

use std::path::{Path, PathBuf};

use tesseract_core::api::{PageSegMode, Tesseract};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(rel: &str) -> PathBuf {
    repo_root().join(rel)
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

/// The fixture's golden really does hold the underline separately: the bar has
/// no word box of its own, only the text line does.
#[test]
fn the_underline_fixture_keeps_the_bar_out_of_the_words() {
    let tsv = std::fs::read_to_string(fixture("tests/fixtures/phototest-underline-psm6.tsv"))
        .expect("the golden TSV is present");
    let words: Vec<(i32, i32, i32, i32)> = tsv
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 12 || f[0] != "5" {
                return None;
            }
            Some((
                f[6].parse().ok()?,
                f[7].parse().ok()?,
                f[8].parse().ok()?,
                f[9].parse().ok()?,
            ))
        })
        .collect();
    assert_eq!(words.len(), 2, "the two words of the line");
    // The bar sits at y=63 and is three tall; no word box reaches it.
    for (_, top, _, height) in &words {
        assert!(
            top + height <= 63,
            "a word box runs into the bar: {top}+{height}"
        );
    }
}

/// The renderer path must survive a page that reaches the underline family: it
/// used to hand `prepare_for_spline_fitting` empty blob/outline arenas, so every
/// row box's `source` link read past the end and the process aborted with a
/// 0-byte output file instead of a page.
#[test]
fn the_underline_page_renders_through_the_result_model() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let bytes = std::fs::read(fixture("tests/images/underline-probe.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let result = engine
        .recognize_page_result_psm(&raw, PageSegMode::Auto)
        .expect("PSM 3 renders the underline page");
    assert_eq!(result.blocks.len(), 1, "the page is one block");
    let tsv = result.to_tsv(true);
    let golden = std::fs::read_to_string(fixture("tests/fixtures/phototest-underline-psm3.tsv"))
        .expect("the psm 3 golden TSV is present");
    assert_eq!(tsv, golden, "the rendered TSV matches the oracle's");
}

#[test]
fn the_underline_page_reads_as_the_oracle_does() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let golden = std::fs::read_to_string(fixture("tests/fixtures/phototest-underline-psm6.txt"))
        .expect("the golden text is present");
    let bytes = std::fs::read(fixture("tests/images/underline-probe.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_page_text(&raw, PageSegMode::SingleBlock)
        .expect("PSM 6 runs");
    assert_eq!(
        text.trim_end_matches('\n'),
        golden.trim_end_matches('\n'),
        "the page with an underline reads as the oracle reads it"
    );
}

/// The *boxes* the result model reports on the underline page under PSM 6,
/// byte for byte against the oracle's TSV.
///
/// This was the last standing box gap of the underline family, and its root
/// cause was structural: the single-block and single-row chains built their
/// rows from blob boxes with no `source` link into an arena, so
/// `separate_underlines` skipped every blob (the bar stayed in the row) and
/// `chop_row_blob` could not re-split what `pre_associate_blobs` had merged
/// into the bar's 208-wide box — the port reported the block at 184, its last
/// word at 88, and dropped that word's last character (`quic`). Threading a
/// real blob arena (with each blob linked to its outline) through
/// `h_prepare`/`h_prepare_single_row_bin` lifts the bar out before the spline
/// pass, exactly where `PrepareForSplineFitting` does it in the C++
/// (baselinedetect.cpp:567), and the boxes answer to the oracle's.
///
/// Two oracle probes pinned the diagnosis before the fix (both recorded in
/// `docs/research-and-plan.md` §6.2): keeping the bar in the *oracle's* row
/// (`-c textord_underline_width=1000`) still reads `quick` — taller word
/// boxes, no lost character — so the bar alone was not sufficient cause; the
/// loss came from the merge-then-no-chop combination only the port had. And
/// `-c textord_force_make_prop_words=1` changes nothing, so the pitch
/// dispatch was never involved.
#[test]
fn the_underline_page_boxes_match_the_oracle() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let golden = std::fs::read_to_string(fixture("tests/fixtures/phototest-underline-psm6.tsv"))
        .expect("the golden TSV is present");
    let bytes = std::fs::read(fixture("tests/images/underline-probe.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let result = engine
        .recognize_page_result_psm(&raw, PageSegMode::SingleBlock)
        .expect("PSM 6 renders the underline page");
    assert_eq!(
        result.to_tsv(true),
        golden,
        "the rendered boxes match the oracle's"
    );
}

/// The single-row chain's own boxes on the same page: the bar must leave the
/// row exactly as it does in the single-block one, so PSM 7's TSV answers to
/// the oracle's byte for byte too (`tests/fixtures/phototest-underline-psm7.tsv`,
/// from `tesseract tests/images/underline-probe.png out --psm 7
/// -c tessedit_create_tsv=1`).
#[test]
fn the_underline_page_single_line_boxes_match_the_oracle() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let golden = std::fs::read_to_string(fixture("tests/fixtures/phototest-underline-psm7.tsv"))
        .expect("the psm 7 golden TSV is present");
    let bytes = std::fs::read(fixture("tests/images/underline-probe.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let result = engine
        .recognize_page_result_psm(&raw, PageSegMode::SingleLine)
        .expect("PSM 7 renders the underline page");
    assert_eq!(
        result.to_tsv(true),
        golden,
        "the single-row boxes match the oracle's"
    );
}
