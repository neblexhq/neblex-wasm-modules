//! The underline family's own decisions on a page that triggers it.
//!
//! `textord_show_final_rows` makes the reference implementation print what
//! `separate_underlines` decided: which blobs it took for underlines and which
//! it called too-large. On `tests/images/underline-probe.png` it takes one —
//!
//! ```text
//! Testing underline on blob at (20,134)->(228,137), base=145
//! Underlined blob at:Bounding box=(20,134)->(228,137)
//! ```
//!
//! — which `tests/fixtures/underline-probe-families.txt` records as
//! `underline 20 134 228 137`, in the TBOX (y up) coordinates the C++ prints:
//! the fixture's bar sits at image rows 63..66 of a 200-tall page.
//!
//! The chop cells `find_underlined_blobs` makes have no flag that prints them,
//! so they are not recorded here; the port's own tests cover that half.
//!
//! The port's rows come from its page pipeline, which is the only place it
//! builds the baselines `separate_underlines` reads, so this test runs that
//! pipeline over the fixture and then calls the pass the C++ calls from
//! `BaselineBlock::PrepareForSplineFitting`.

use std::path::{Path, PathBuf};

use tesseract_core::ccmain::pagefind::make_page_rows;
use tesseract_core::ccmain::thresholder::threshold_to_pix;
use tesseract_core::pix::binary::PixBinary;
use tesseract_core::textord::makerow::separate_underlines;
use tesseract_core::textord::tordmain::{GradedBlobs, blobs_from_pix, filter_blobs};

const PAGE_HEIGHT: i32 = 200; // tools/gen-underline-fixture.py writes a 400x200 page.

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(rel: &str) -> PathBuf {
    repo_root().join(rel)
}

/// The oracle's decisions: `underline l t r b` / `large l t r b`, image coords.
fn golden_families() -> Vec<(String, (i32, i32, i32, i32))> {
    let text = std::fs::read_to_string(fixture("tests/fixtures/underline-probe-families.txt"))
        .expect("the family golden is present");
    text.lines()
        .map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            assert_eq!(f.len(), 5, "a golden line is `kind l t r b`: {line}");
            (
                f[0].to_string(),
                (
                    f[1].parse().unwrap(),
                    f[2].parse().unwrap(),
                    f[3].parse().unwrap(),
                    f[4].parse().unwrap(),
                ),
            )
        })
        .collect()
}

/// The port's decisions for the fixture, as (kind, TBOX box), the convention the
/// C++ prints in.
fn our_families() -> Vec<(String, (i32, i32, i32, i32))> {
    let img = image::open(fixture("tests/images/underline-probe.png")).unwrap();
    let raw = tesseract_core::pix::raw::RawPix::from_dynamic(&img);
    let bin: PixBinary = threshold_to_pix(&raw);
    let resolution = 300;
    let page = tesseract_core::ccmain::pagefind::find_and_remove_rule_lines(&bin, resolution, true);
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
        0.75,
        false,
        true, // PSM_COL_FIND_ENABLED
    );
    make_page_rows(
        &mut blocks,
        &parts,
        PAGE_HEIGHT,
        &page_blobs,
        &tesseract_core::textord::TextordParams::default(),
    );

    let mut decisions = Vec::new();
    for tb in blocks.to_blocks.iter_mut() {
        // The page is level, so the C++'s gradient is zero and its rotation is
        // (1, 0) — the values BaselineBlock hands the pass.
        separate_underlines(
            tb,
            &parts,
            &page_blobs.outlines,
            0.0,
            (1.0, 0.0),
            &tesseract_core::textord::TextordParams::default(),
        );
        // The C++ prints `Bounding box=(left,bottom)->(right,top)`, which is TBOX
        // (y up), and the port's partition boxes are in that same convention.
        for &index in &tb.underlines {
            let b = parts[index].bbox;
            decisions.push(("underline".to_string(), (b.left, b.bottom, b.right, b.top)));
        }
        for &index in &tb.large_blobs {
            let b = parts[index].bbox;
            decisions.push(("large".to_string(), (b.left, b.bottom, b.right, b.top)));
        }
    }
    decisions.sort_unstable();
    decisions
}

/// The port's pass takes the same blob the oracle took, and no other. It took
/// the bar twice until the row boxes stopped being added a second time: the
/// cleanup chain was handed the block's whole blob list again instead of what
/// pass 0 had left over.
#[test]
fn the_port_takes_the_same_underline_as_the_oracle() {
    let golden = golden_families();
    assert_eq!(golden.len(), 1, "the oracle decided one blob: {golden:?}");
    assert_eq!(golden[0].0, "underline", "and it was an underline");
    let mut ours = our_families();
    ours.sort_unstable();
    assert_eq!(ours, golden, "the port decides what the oracle decides");
}
