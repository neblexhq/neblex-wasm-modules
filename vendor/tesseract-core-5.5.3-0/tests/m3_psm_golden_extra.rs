//! M3 end-to-end goldens for the page modes the PSM 3 golden does not cover.
//!
//! PSM 4 (a single uniform column of text), 5 (a single uniform block of
//! vertically aligned text), 12 (sparse text with OSD) and 13 (a raw line) are
//! each run against the oracle's own output on the two-column fixture.
//!
//! The goldens are `tests/fixtures/phototest-2col-psm{4,5,12,13}.txt` (the
//! oracle's text) and their `.tsv` files, produced by
//! `tesseract tests/images/phototest-2col.png out --psm N` and the same with
//! `-c tessedit_create_tsv=1`. Note that setting the TSV flag makes Tesseract
//! write only the TSV, so the text and the boxes come from two runs.
//!
//! All four modes pass:
//!
//!   * PSM 4: with `col_find_enabled` off the page takes the C++'s no-tab-stop
//!     branch, and the partitions merge into one line per row across both
//!     columns, as the oracle's own 566-wide level-4 boxes show.
//!   * PSM 5: the page is treated as vertical text
//!     (`PSM_SINGLE_BLOCK_VERT_TEXT`, publictypes.h:164) and reports tall
//!     narrow lines; the vertical route matches the oracle's twelve boxes.
//!   * PSM 12: the sparse chain's reading matches byte for byte.
//!   * PSM 13: the oracle reads "ES" from the page as a raw line, and the
//!     port's raw-line path matches it byte for byte.
//!
//! Only PSM 4 and 5 have their line boxes compared: they run the same page
//! pipeline the PSM 3 golden pins, differing only in the column-finding flag
//! (`PSM_COL_FIND_ENABLED` is 1..3, so 4 and 5 turn it off). PSM 12 runs the
//! sparse chain and PSM 13 makes a single row; their reading is compared
//! instead.

use std::path::{Path, PathBuf};

use tesseract_core::api::{PageSegMode, Tesseract};
use tesseract_core::ccmain::thresholder::threshold_to_pix;
use tesseract_core::pix::binary::PixBinary;
use tesseract_core::textord::makerow::to_row_bounding_box;
use tesseract_core::textord::tordmain::{GradedBlobs, blobs_from_pix, filter_blobs};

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

fn fixture(rel: &str) -> PathBuf {
    repo_root().join(rel)
}

/// The oracle's level-4 (text line) boxes for one mode, as (left, top, width,
/// height) in image coordinates.
fn golden_line_boxes(psm: i32) -> Vec<(i32, i32, i32, i32)> {
    let tsv = std::fs::read_to_string(fixture(&format!(
        "tests/fixtures/phototest-2col-psm{psm}.tsv"
    )))
    .expect("the golden TSV is present");
    let mut boxes: Vec<(i32, i32, i32, i32)> = tsv
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 12 || f[0] != "4" {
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
    boxes.sort_unstable();
    boxes
}

/// The port's text lines for the page — the same chain the API runs for the
/// page modes, with the column finding on or off as the mode asks.
fn our_line_boxes(col_find: bool) -> Option<Vec<(i32, i32, i32, i32)>> {
    our_line_boxes_mode(col_find, false)
}

/// `vertical` mirrors the API's PSM 5 route: the page is turned so its vertical
/// lines read horizontally, the rows are made that way, and each line is mapped
/// back onto the page. `None` when the oracle tree (the engine's traineddata)
/// is absent, so callers can skip rather than fail.
fn our_line_boxes_mode(col_find: bool, vertical: bool) -> Option<Vec<(i32, i32, i32, i32)>> {
    let img = image::open(fixture("tests/images/phototest-2col.png")).unwrap();
    let raw = tesseract_core::pix::raw::RawPix::from_dynamic(&img);
    let bin: PixBinary = threshold_to_pix(&raw);
    let resolution = 300;
    if vertical {
        // The C++'s TSV line boxes are unions of its recognition word boxes —
        // `PageIterator::BoundingBox(RIL_TEXTLINE)` reads the ROW's word list —
        // and the final words own the row's real blobs plus an empty slot's
        // fake slab, which only recognition knows. The helper runs the port's
        // simulating path.
        let mut engine = load_engine()?;
        return Some(tesseract_core::api::psm5_line_boxes(&mut engine, &raw).unwrap());
    }
    let page =
        tesseract_core::ccmain::pagefind::find_and_remove_rule_lines(&bin, resolution, col_find);
    let mut page_blobs = tesseract_core::ccmain::pagefind::find_components(
        &page.pix,
        &tesseract_core::textord::TextordParams::default(),
    );
    let mut graded = GradedBlobs {
        blobs: blobs_from_pix(&page.pix),
        ..Default::default()
    };
    filter_blobs(
        &mut graded,
        &tesseract_core::textord::TextordParams::default(),
    );
    let line_size = (graded.line_size as i32).max(1);
    let min_gutter_width = (0.5 * f64::from(line_size)) as i32;
    let mut parts = page_blobs.part_blobs(&page.pix);
    let mut blocks = tesseract_core::ccmain::pagefind::find_page_blocks(
        &page.pix,
        &mut parts,
        &page,
        &page_blobs,
        line_size,
        resolution,
        min_gutter_width,
        0.75, // textord_tabfind_aligned_gap_fraction
        false,
        col_find, // PSM_COL_FIND_ENABLED
    );
    tesseract_core::ccmain::pagefind::make_page_rows(
        &mut blocks,
        &parts,
        page.pix.height,
        &page_blobs,
        &tesseract_core::textord::TextordParams::default(),
    );
    let mut boxes: Vec<(i32, i32, i32, i32)> = blocks
        .to_blocks
        .iter()
        .flat_map(|tb| tb.rows.iter())
        .map(|row| {
            let b = to_row_bounding_box(row);
            (b.x, b.y, b.w, b.h)
        })
        .filter(|&(_, _, w, h)| w > 0 && h > 0)
        .collect();
    boxes.sort_unstable();
    Some(boxes)
}

/// Run one mode and compare the text with the oracle's, byte for byte.
fn check_text(psm: PageSegMode) {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let golden = std::fs::read_to_string(fixture(&format!(
        "tests/fixtures/phototest-2col-psm{}.txt",
        psm.as_i32()
    )))
    .expect("the golden text is present");
    let bytes = std::fs::read(fixture("tests/images/phototest-2col.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_page_text(&raw, psm)
        .expect("the mode runs");
    assert_eq!(
        text.trim_end_matches('\n'),
        golden.trim_end_matches('\n'),
        "PSM {} text against the oracle",
        psm.as_i32()
    );
}

#[test]
fn psm4_matches_the_oracle_text() {
    check_text(PageSegMode::SingleColumn);
}

#[test]
fn psm5_matches_the_oracle_text() {
    check_text(PageSegMode::SingleBlockVertText);
}

/// PSM 7 (SINGLE_LINE) on a *multi-line* page: the oracle reads nothing — with
/// `-c textord_noise_rejrows=0` it becomes `- ~ ~ -`, so the row is thrown
/// away by the noise rejection the `cleanup_blocks` chain applies
/// (tordmain.cpp:406-455): its dc/nc counters call the crammed row garbage
/// (`dc=64, nc=0` on this fixture, `dc=28, nc=0` on the two-column page,
/// against `dc=3, nc=35` accepted on the true single-line page — the port's
/// counters answer all three, pinned in `api.rs`'s
/// `single_row_noise_counts_answer_the_oracles`).
///
/// The port's chain counts the row's pre-associate chains the way the C++
/// word makers leave them in the word lists (`make_prop_words` for PSM 7
/// folds joined blobs' outlines into one cblob and drops the chop's fakes,
/// tospace.cpp:934-947), prunes the outlines smaller than 1/64 of each
/// word's height first (`clean_small_noise_from_words`, which on a
/// page-tall garbage word is what erases every i-dot), and deletes the row
/// the verdict rejects — before recognition, so the page reads empty exactly
/// as the oracle's does.
#[test]
fn psm7_on_a_multi_line_page_matches_the_oracle_empty_text() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let bytes = std::fs::read(fixture("tests/images/phototest-3lines.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_page_text(&raw, PageSegMode::SingleLine)
        .expect("PSM 7 runs");
    assert_eq!(
        text.trim_end_matches('\n'),
        "",
        "the oracle reports no text: the row is rejected as noise"
    );
}

#[test]
fn psm12_matches_the_oracle_text() {
    check_text(PageSegMode::SparseTextOsd);
}

#[test]
fn psm13_matches_the_oracle_text() {
    check_text(PageSegMode::RawLine);
}

/// PSM 10 (SINGLE_CHAR) crams every *outline* of the single row into one blob
/// (`make_single_word(one_blob = true)`, textord.cpp:244) and then recognizes
/// the stretched word box (linerec.cpp:237-245). The oracle reads `ae` on this
/// page and the port's `recognize_single_word` matches it.
#[test]
fn psm10_matches_the_oracle_text_on_a_multi_line_page() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let bytes = std::fs::read(fixture("tests/images/phototest-2col.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_single_word(&raw, PageSegMode::SingleChar)
        .expect("the single-row chain runs");
    assert_eq!(
        text.text.trim_end_matches('\n'),
        "ae",
        "the oracle reads the single char `ae` from this page"
    );
}

/// The three-line page, the same chain: the oracle reads `emcee`.
#[test]
fn psm10_matches_the_oracle_on_the_three_line_page() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let bytes = std::fs::read(fixture("tests/images/phototest-3lines.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_single_word(&raw, PageSegMode::SingleChar)
        .expect("the single-row chain runs");
    assert_eq!(text.text.trim_end_matches('\n'), "emcee");
}

/// The stable page-text entry point routes PSM 9/10 through the same
/// single-word chain the CLI uses (`recognize_page_blocks`'s CircleWord /
/// SingleChar branch); it used to take the raw-line whole-image box and
/// read different text (the resolved divergence in known-deviations.md).
/// These pin the fixed routing to the oracle-measured values without
/// needing the linked oracle.
#[test]
fn psm10_page_text_reads_the_single_word_chain() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    for (image, want) in [
        (
            "phototest.png",
            "The quick brown fox jumps over the lazy dog.",
        ),
        ("phototest-2col.png", "ae"),
        ("phototest-3lines.png", "emcee"),
    ] {
        let bytes = std::fs::read(fixture(&format!("tests/images/{image}"))).unwrap();
        let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
        let text = engine
            .recognize_page_text(&raw, PageSegMode::SingleChar)
            .expect("PSM 10 runs");
        assert_eq!(
            text.trim_end_matches('\n'),
            want,
            "recognize_page_text PSM 10 on {image}"
        );
    }
}

#[test]
fn psm9_page_text_reads_the_single_word_chain() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let bytes = std::fs::read(fixture("tests/images/underline-probe.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_page_text(&raw, PageSegMode::CircleWord)
        .expect("PSM 9 runs");
    // The oracle reads `The quick` here; the old raw-line branch read `_`.
    assert_eq!(text.trim_end_matches('\n'), "The quick");
}

#[test]
fn psm4_lines_sit_at_the_oracle_boxes() {
    let Some(boxes) = our_line_boxes(false) else {
        return;
    };
    let golden = golden_line_boxes(4);
    assert_eq!(golden.len(), 6, "the oracle sees six lines under PSM 4");
    assert_eq!(boxes, golden, "the port's PSM 4 lines match the oracle's");
}

#[test]
fn psm5_lines_sit_at_the_oracle_boxes() {
    let Some(boxes) = our_line_boxes_mode(false, true) else {
        return;
    };
    let golden = golden_line_boxes(5);
    assert_eq!(golden.len(), 12, "the oracle sees twelve lines under PSM 5");
    assert_eq!(boxes, golden, "the port's PSM 5 lines match the oracle's");
}

/// The port's own PSM 5 line boxes, pinned so a regression is visible without the
/// oracle. The enumeration they come out of is the C++'s: `blobs_from_pix` walks
/// connected components, while the oracle builds its blobs through `block_edges` and
/// `OL_BUCKETS` (edgblob.cpp:347-459), and `std::sort`'s order for blobs that share a
/// rotated x follows from that enumeration. `bucket_order` reproduces it, which is why
/// the two page-x bands the oracle merges into one row merge here too.
#[test]
fn psm5_lines_are_deterministic() {
    // The simulating path's unions (`psm5_line_boxes`); pinned so a
    // regression is visible. They are the oracle's line boxes: the combo
    // member WERDs stay on the ROW's word list as-cut and the single-word
    // units are replaced by the recognition words they own.
    let expected = vec![
        (80, 45, 28, 485),
        (111, 45, 21, 485),
        (137, 53, 23, 477),
        (176, 53, 50, 482),
        (232, 45, 32, 485),
        (267, 45, 21, 485),
        (440, 45, 22, 485),
        (467, 53, 38, 477),
        (507, 54, 34, 476),
        (535, 49, 35, 481),
        (582, 45, 38, 485),
        (611, 50, 39, 480),
    ];
    let Some(boxes) = our_line_boxes_mode(false, true) else {
        // The boxes come from the simulating path, which needs the engine's
        // traineddata; there is nothing to pin without the oracle tree.
        return;
    };
    assert_eq!(boxes, expected, "the port's PSM 5 lines stay put");
}

/// PSM 9 (CIRCLE_WORD) matches the oracle on every fixture. On
/// `underline-probe.png` the oracle reads `The quick` and the port now does
/// too: the mode keeps `make_single_word`'s box and stretches it to the fitted
/// baseline (linerec.cpp:237-245), which clips off the wide bar below the
/// descenders.
///
/// `RemoveEnclosingCircle` (pagesegmain.cpp:150-157) is a separate first step
/// and on this fixture returns `nullptr`, so no cleaning happens — the port's
/// own transcription, checked against leptonica 1.87.0
/// (`tests/m3_rmcircle_golden.rs`), reproduces that. The mode's three other
/// fixtures are the ones where the pass *does* wipe the page's ink: no blobs
/// survive, `make_single_row` makes a fake blob over the whole page
/// (makerow.cpp:200-207), and the result is the PSM 8 reading — which is what
/// the oracle prints.
#[test]
fn psm9_reads_the_underline_page_as_the_oracle_does() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let bytes = std::fs::read(fixture("tests/images/underline-probe.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_single_word(&raw, PageSegMode::CircleWord)
        .expect("the single-row chain runs");
    assert_eq!(
        text.text.trim_end_matches('\n'),
        "The quick",
        "the oracle reads the words, not the bar"
    );
}

/// The mode on the plain pages: `RemoveEnclosingCircle` wipes their ink, the
/// row falls back to the fake blob, and the reading is the PSM 8 one.
#[test]
fn psm9_matches_the_oracle_on_the_plain_pages() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    for (name, want) in [
        ("phototest", "‘Te quick brown fox jumps overthe lazy dog,"),
        ("phototest-2col", "ES"),
        ("phototest-3lines", "een"),
    ] {
        let bytes =
            std::fs::read(fixture(&format!("tests/images/{name}.png"))).expect("the fixture");
        let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
        let text = engine
            .recognize_single_word(&raw, PageSegMode::CircleWord)
            .expect("the single-row chain runs");
        assert_eq!(text.text.trim_end_matches('\n'), want, "on {name}");
    }
}
