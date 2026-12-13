//! M3 end-to-end: PSM 6 (single uniform block) through the full ported
//! pipeline — Otsu binarization, connected components, blob grading
//! (`filter_blobs`), the `make_rows`/`cleanup_rows_making` row chain, then
//! one LSTM decode per row.
//!
//! Acceptance: the row union boxes equal the oracle's level-4 line boxes
//! (pinned in the makerow unit tests) and the recognized text matches the
//! oracle's PSM 6 output exactly, for both a single-line page and a
//! synthetic three-line page.

use std::path::Path;

use tesseract_core::api::Tesseract;
use tesseract_core::ccmain::thresholder::threshold_to_pix;
use tesseract_core::pix::raw::RawPix;
use tesseract_core::textord::makerow::{BlockMetrics, make_rows, to_row_bounding_box};
use tesseract_core::textord::tordmain::{GradedBlobs, blobs_from_pix, filter_blobs};

fn repo_root() -> std::path::PathBuf {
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

/// The row boxes the recognition path uses, straight from the makerow chain.
fn row_boxes(image: &Path) -> Vec<(i32, i32, i32, i32)> {
    let img = image::open(image).unwrap();
    let raw = RawPix::from_dynamic(&img);
    let bin = threshold_to_pix(&raw);
    let mut g = GradedBlobs {
        blobs: blobs_from_pix(&bin),
        ..Default::default()
    };
    filter_blobs(&mut g, &tesseract_core::textord::TextordParams::default());
    let mut m = BlockMetrics {
        line_size: g.line_size,
        line_spacing: g.line_spacing,
        max_blob_size: g.max_blob_size,
        baseline_offset: 0.0,
        key_row: 0,
        params: Default::default(),
    };
    let boxes = |v: &[tesseract_core::textord::tordmain::Blob]| -> Vec<_> {
        v.iter().map(|b| b.bbox).collect()
    };
    let (mut b, mut l, mut n, mut s) = (
        boxes(&g.blobs),
        boxes(&g.large),
        boxes(&g.noise),
        boxes(&g.small),
    );
    let (_grad, rows) = make_rows(&mut b, &mut l, &mut n, &mut s, bin.height, &mut m);
    rows.iter()
        .map(|r| {
            let bb = to_row_bounding_box(r);
            (bb.x, bb.y, bb.w, bb.h)
        })
        .collect()
}

/// Level-4 line boxes from an oracle TSV.
fn golden_line_boxes(name: &str) -> Vec<(i32, i32, i32, i32)> {
    std::fs::read_to_string(repo_root().join("tests/golden").join(name))
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("4\t"))
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (
                f[6].parse().unwrap(),
                f[7].parse().unwrap(),
                f[8].parse().unwrap(),
                f[9].parse().unwrap(),
            )
        })
        .collect()
}

fn golden_text(name: &str) -> String {
    std::fs::read_to_string(repo_root().join("tests/golden").join(name))
        .unwrap()
        .trim_end()
        .to_string()
}

#[test]
fn psm6_single_line_page_matches_oracle() {
    let Some(mut ocr) = load_engine() else {
        return;
    };
    let image = repo_root().join("tests/images/phototest.png");
    let raw = RawPix::from_dynamic(&image::open(&image).unwrap());
    let lines = ocr.recognize_block(&raw).expect("recognize_block");
    assert_eq!(lines.len(), 1, "one text line");
    let text: String = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(text, golden_text("phototest-psm6.txt"));
}

#[test]
fn psm6_three_line_page_matches_oracle() {
    let Some(mut ocr) = load_engine() else {
        return;
    };
    let image = repo_root().join("tests/images/phototest-3lines.png");
    // The rows the recognizer will crop must be the oracle's own lines.
    assert_eq!(
        row_boxes(&image),
        golden_line_boxes("phototest-3lines-psm6.tsv"),
        "row boxes must equal the oracle line boxes"
    );

    let raw = RawPix::from_dynamic(&image::open(&image).unwrap());
    let lines = ocr.recognize_block(&raw).expect("recognize_block");
    assert_eq!(lines.len(), 3, "three text lines");
    let text: String = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(text, golden_text("phototest-3lines-psm6.txt"));
}
