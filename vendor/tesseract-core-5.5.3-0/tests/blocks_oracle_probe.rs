//! The partition-to-block result against the C++ oracle's own layout.
//!
//! `tools/probe-blocks.sh` runs Tesseract's public layout iterator over the same
//! fixture and prints each block with its type, each paragraph, and the counts;
//! the output is committed as `tests/fixtures/blocks-probe.txt`. This test
//! compares the port's blocks, which are what its colfind pass turns the
//! partitions into, with those boxes.
//!
//! One half is recorded but not asserted: the golden carries each block's
//! `PolyBlockType` (all `PT_FLOWING_TEXT`, 1, here) while the port's `Block`
//! holds only its box, outline, skew and medians — the partition type stays
//! inside `find_page_blocks` and is not handed out. The golden keeps the types
//! so the comparison can be added when the port exposes them.

use std::path::{Path, PathBuf};

use tesseract_core::ccmain::thresholder::threshold_to_pix;
use tesseract_core::pix::binary::PixBinary;
use tesseract_core::textord::tordmain::{GradedBlobs, blobs_from_pix, filter_blobs};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(rel: &str) -> PathBuf {
    repo_root().join(rel)
}

fn golden() -> String {
    std::fs::read_to_string(fixture("tests/fixtures/blocks-probe.txt"))
        .expect("run tools/probe-blocks.sh to write the golden")
}

/// The oracle's blocks, as (left, top, right, bottom) in image coordinates, in
/// the order the probe printed them, with the block type alongside.
fn golden_blocks(g: &str) -> Vec<((i32, i32, i32, i32), i32)> {
    g.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 7 || f[0] != "block" {
                return None;
            }
            Some((
                (
                    f[1].parse().ok()?,
                    f[2].parse().ok()?,
                    f[3].parse().ok()?,
                    f[4].parse().ok()?,
                ),
                f[6].parse().ok()?,
            ))
        })
        .collect()
}

/// The count the probe printed last: `counts blocks N paras M lines L`.
fn golden_count(g: &str, what: &str) -> i32 {
    let line = g
        .lines()
        .find(|l| l.starts_with("counts "))
        .expect("the golden has a counts line");
    let f: Vec<&str> = line.split_whitespace().collect();
    let at = f
        .iter()
        .position(|&w| w == what)
        .unwrap_or_else(|| panic!("the counts line has no {what}"));
    f[at + 1]
        .parse()
        .unwrap_or_else(|e| panic!("the {what} count is not a number: {e}"))
}

/// The port's blocks for the fixture, as image-coordinate boxes — the same
/// chain the API runs for the multi-block modes.
fn our_block_boxes() -> Vec<(i32, i32, i32, i32)> {
    let img = image::open(fixture("tests/images/phototest-2col.png")).unwrap();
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
    let blocks = tesseract_core::ccmain::pagefind::find_page_blocks(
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
    let height = page.pix.height;
    let mut boxes: Vec<(i32, i32, i32, i32)> = blocks
        .blocks
        .iter()
        .map(|b| {
            // The port's block boxes are TBOX (y up); the probe prints image
            // coordinates (y down).
            (
                b.bbox.left,
                height - b.bbox.top,
                b.bbox.right,
                height - b.bbox.bottom,
            )
        })
        .collect();
    boxes.sort_unstable();
    boxes
}

/// The golden is the oracle's own layout of this fixture: three blocks — the two
/// columns and the line under the right one — each flowing text, with the twelve
/// text lines the PSM 3 golden also counts.
#[test]
fn the_golden_is_the_oracles_layout() {
    let g = golden();
    let blocks = golden_blocks(&g);
    assert_eq!(blocks.len(), 3, "three blocks: {blocks:?}");
    assert!(
        blocks.iter().all(|&(_, ty)| ty == 1),
        "each block is PT_FLOWING_TEXT: {blocks:?}"
    );
    assert_eq!(golden_count(&g, "blocks"), 3);
    assert_eq!(golden_count(&g, "paras"), 3);
    assert_eq!(golden_count(&g, "lines"), 12, "the twelve text lines");
}

/// The port's colfind pass turns the partitions into the same blocks.
#[test]
fn the_ports_blocks_are_the_oracles_blocks() {
    let g = golden();
    let mut expected: Vec<(i32, i32, i32, i32)> =
        golden_blocks(&g).into_iter().map(|(b, _)| b).collect();
    expected.sort_unstable();
    assert_eq!(
        our_block_boxes(),
        expected,
        "the port's blocks match the oracle's"
    );
}
