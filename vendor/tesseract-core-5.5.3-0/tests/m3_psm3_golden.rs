//! M3 end-to-end golden: PSM 3 (fully automatic page segmentation) against the
//! oracle on the two-column fixture.
//!
//! Acceptance, both halves of the milestone:
//!   * the recognized text equals the oracle's PSM 3 text byte for byte, block
//!     breaks included, and
//!   * the port's text lines sit at the oracle's own level-4 boxes.
//!
//! The goldens are `tests/fixtures/phototest-2col-psm3.txt` (the oracle's text)
//! and `phototest-2col-psm3.tsv` (its TSV), both produced by
//! `tesseract tests/images/phototest-2col.png out --psm 3 -c tessedit_create_tsv=1`.
//!
//! The oracle estimates this page's resolution as 441 while the port's default
//! is 300; the thresholds the two derive are close enough that the text and the
//! boxes agree, which is what the goldens pin.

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

/// The oracle's level-4 (text line) boxes, as (left, top, width, height) in
/// image coordinates.
fn golden_line_boxes() -> Vec<(i32, i32, i32, i32)> {
    let tsv = std::fs::read_to_string(fixture("tests/fixtures/phototest-2col-psm3.tsv"))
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

/// The port's text lines for the page, as image-coordinate boxes — the same
/// chain the API runs for the multi-block modes.
fn our_line_boxes() -> Vec<(i32, i32, i32, i32)> {
    let img = image::open(fixture("tests/images/phototest-2col.png")).unwrap();
    let raw = tesseract_core::pix::raw::RawPix::from_dynamic(&img);
    let bin: PixBinary = threshold_to_pix(&raw);
    let resolution = 300;
    let page = tesseract_core::ccmain::pagefind::find_and_remove_rule_lines(
        &bin, resolution, true, // PSM 3 enables the column finding
    );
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
        true, // PSM_COL_FIND_ENABLED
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
    boxes
}

#[test]
fn the_two_column_page_matches_the_oracle_text() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let golden = std::fs::read_to_string(fixture("tests/fixtures/phototest-2col-psm3.txt"))
        .expect("the golden text is present");
    let bytes = std::fs::read(fixture("tests/images/phototest-2col.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_page_text(&raw, PageSegMode::Auto)
        .expect("PSM 3 runs");
    assert_eq!(text.trim_end_matches('\n'), golden.trim_end_matches('\n'));
}

#[test]
fn the_two_column_page_matches_the_oracle_sparse_text() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let golden = std::fs::read_to_string(fixture("tests/fixtures/phototest-2col-psm11.txt"))
        .expect("the sparse golden is present");
    let bytes = std::fs::read(fixture("tests/images/phototest-2col.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let text = engine
        .recognize_page_text(&raw, PageSegMode::SparseText)
        .expect("PSM 11 runs");
    assert_eq!(text.trim_end_matches('\n'), golden.trim_end_matches('\n'));
}

/// The single-line page is exactly one sparse block. This is the regression
/// guard for `ExtractPartitionsAsBlocks`: it used to walk the partition arena,
/// so every partition a merge had absorbed came back as another identical
/// block and one text line was reported four times.
#[test]
fn the_single_line_page_is_one_sparse_block() {
    let Some(mut engine) = load_engine() else {
        return;
    };
    let bytes = std::fs::read(fixture("tests/images/phototest.png")).unwrap();
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    let blocks = engine
        .recognize_page_blocks(&raw, PageSegMode::SparseText)
        .expect("PSM 11 runs");
    assert_eq!(
        blocks.len(),
        1,
        "the oracle reports one text line, so there is one block: {blocks:?}"
    );
    assert_eq!(
        blocks[0].len(),
        1,
        "and that block holds the one line: {:?}",
        blocks[0]
    );
    let text = engine
        .recognize_page_text(&raw, PageSegMode::SparseText)
        .expect("PSM 11 runs");
    assert_eq!(
        text.trim_end_matches('\n'),
        "The quick brown fox jumps over the lazy dog.",
        "the line is neither repeated nor otherwise altered"
    );
}

#[test]
fn the_two_column_page_lines_sit_at_the_oracle_boxes() {
    let golden = golden_line_boxes();
    let ours = our_line_boxes();
    assert_eq!(
        golden.len(),
        12,
        "the oracle sees twelve text lines on this page"
    );
    assert_eq!(ours, golden, "the port's text lines match the oracle's");
}
