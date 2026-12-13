//! The oracle's own baseline and x-height figures for the fixture.
//!
//! Tesseract's hOCR carries, on every `ocr_line`, the line's baseline and the
//! x-height figures the row was measured with:
//!
//! ```text
//! bbox 80 45 288 85; baseline 0 -5; x_size 46.290909;
//! x_descenders 11.290909; x_ascenders 8
//! ```
//!
//! `tests/fixtures/phototest-2col-psm3-baselines.txt` extracts those for the
//! twelve lines, from
//! `tesseract tests/images/phototest-2col.png out --psm 3 -c tessedit_create_hocr=1`.
//!
//! What is asserted here is the golden's provenance and the shape of the page's
//! baselines: the twelve line boxes are the ones the PSM 3 golden already pins,
//! and every baseline is level (slope 0), which is what lets the port's rows use
//! a flat spline. The x-height figures themselves are recorded for the numeric
//! comparison, which is not made yet: `x_size` here is larger than the 40-pixel
//! line box it belongs to, so its unit is not simply "pixels of x-height" and
//! the C++'s derivation has to be read before the numbers can be compared. The
//! same goes for `baseline`'s offset, which is relative to a different corner
//! than the port's TBOX intercept.
//!
//! The underline family's internals are not in this file either: the oracle's
//! `textord_show_final_rows` prints which blob it took for an underline, which
//! the port's `separate_underlines` can answer to, but the chop cells
//! `find_underlined_blobs` makes are not printed by any flag.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The two-column fixture is 800x620; the row boxes' y is the image row of their
/// top, so the measurements need the height to reach the baseline's frame.
const PAGE_HEIGHT: i32 = 620;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(rel: &str) -> PathBuf {
    repo_root().join(rel)
}

/// One line of the golden: its box, the baseline's slope and offset, and the
/// three x-height figures.
#[derive(Debug)]
struct Line {
    bbox: (i32, i32, i32, i32),
    slope: f64,
    offset: f64,
    x_size: f64,
    x_descenders: f64,
    x_ascenders: f64,
}

fn golden_lines() -> Vec<Line> {
    let text = std::fs::read_to_string(fixture("tests/fixtures/phototest-2col-psm3-baselines.txt"))
        .expect("the baseline golden is present");
    text.lines()
        .map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            // line l t r b baseline m c x_size S x_descenders D x_ascenders A
            assert_eq!(f.len(), 14, "a golden line has fourteen fields: {line}");
            let num = |s: &str| -> f64 { s.parse().unwrap_or_else(|e| panic!("{s}: {e}")) };
            Line {
                bbox: (
                    f[1].parse().unwrap(),
                    f[2].parse().unwrap(),
                    f[3].parse().unwrap(),
                    f[4].parse().unwrap(),
                ),
                slope: num(f[6]),
                offset: num(f[7]),
                x_size: num(f[9]),
                x_descenders: num(f[11]),
                x_ascenders: num(f[13]),
            }
        })
        .collect()
}

/// The oracle saw the twelve lines, and they are the same twelve boxes the PSM 3
/// golden holds — two independent oracle outputs agreeing on the page.
#[test]
fn the_baseline_golden_holds_the_same_twelve_lines() {
    let lines = golden_lines();
    assert_eq!(lines.len(), 12, "twelve text lines");

    let tsv = std::fs::read_to_string(fixture("tests/fixtures/phototest-2col-psm3.tsv"))
        .expect("the PSM 3 golden is present");
    let from_tsv: BTreeSet<(i32, i32, i32, i32)> = tsv
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 12 || f[0] != "4" {
                return None;
            }
            Some((
                f[6].parse().ok()?,
                f[7].parse().ok()?,
                // The TSV gives width and height; the hOCR gives corners.
                f[6].parse::<i32>().ok()? + f[8].parse::<i32>().ok()?,
                f[7].parse::<i32>().ok()? + f[9].parse::<i32>().ok()?,
            ))
        })
        .collect();
    let from_golden: BTreeSet<(i32, i32, i32, i32)> = lines.iter().map(|l| l.bbox).collect();
    assert_eq!(
        from_golden, from_tsv,
        "both oracle outputs see the same lines"
    );
}

/// A row's box in image coordinates with the three figures the oracle reports:
/// (box, xheight, ascrise, descdrop).
type RowXHeight = ((i32, i32, i32, i32), f32, f32, f32);

/// The port's own x-height figures for the fixture's rows.
///
/// The oracle estimated this page's resolution as 441, so the pipeline runs at
/// that resolution here: the x-heights it derives scale with it, and the golden
/// holds the oracle's own numbers.
fn our_row_xheights() -> Vec<RowXHeight> {
    use tesseract_core::ccmain::thresholder::threshold_to_pix;
    use tesseract_core::pix::binary::PixBinary;
    use tesseract_core::textord::makerow::to_row_bounding_box;
    use tesseract_core::textord::tordmain::{GradedBlobs, blobs_from_pix, filter_blobs};
    use tesseract_core::textord::xheight::{compute_block_xheight, compute_row_xheight};

    let img = image::open(fixture("tests/images/phototest-2col.png")).unwrap();
    let raw = tesseract_core::pix::raw::RawPix::from_dynamic(&img);
    let bin: PixBinary = threshold_to_pix(&raw);
    let resolution = 441; // the oracle's own estimate for this page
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
    tesseract_core::ccmain::pagefind::make_page_rows(
        &mut blocks,
        &parts,
        page.pix.height,
        &page_blobs,
        &tesseract_core::textord::TextordParams::default(),
    );

    let rotation = (1.0f32, 0.0f32);
    let mut out = Vec::new();
    for tb in blocks.to_blocks.iter_mut() {
        let block_line_size = tb.line_size;
        // The C++ fits the pseudo-spline from the row's own line before it
        // measures the x-height (baselinedetect.cpp:585-594); a row's baseline
        // is otherwise empty and cannot be evaluated.
        let (left, right) = (tb.block.bbox.left, tb.block.bbox.right);
        for row in tb.rows.iter_mut() {
            row.baseline = tesseract_core::ccstruct::quspline::Qspline::from_parts(
                1,
                &[left, right],
                &[0.0, f64::from(row.line_m), f64::from(row.line_c)],
            );
            // The driver's own arguments (baselinedetect.rs:718-724): the row's
            // gradient is the row's line slope, not zero.
            compute_row_xheight(
                row,
                rotation,
                row.line_m,
                block_line_size as i32,
                false,
                tesseract_core::textord::xheight::TEXTORD_MIN_XHEIGHT,
                PAGE_HEIGHT,
                &tesseract_core::textord::TextordParams::default(),
            );
        }
        let _ = compute_block_xheight(
            &mut tb.rows,
            block_line_size,
            rotation,
            0.0, // the page is level, so the block gradient is zero
            false,
            tesseract_core::textord::xheight::TEXTORD_MIN_XHEIGHT,
            PAGE_HEIGHT,
            &tesseract_core::textord::TextordParams::default(),
        );
        for row in tb.rows.iter() {
            let b = to_row_bounding_box(row);
            out.push((
                (b.x, b.y, b.x + b.w, b.y + b.h),
                row.xheight,
                row.ascrise,
                row.descdrop,
            ));
        }
    }
    out.sort_by_key(|&(b, _, _, _)| b);
    out
}

/// The port's block averages — the (xheight, ascrise, descdrop) the block pass
/// ends with, one per block, measured at the oracle's own estimate of the page's
/// resolution (441).
fn our_block_values() -> Vec<(f32, f32, f32)> {
    use tesseract_core::ccmain::thresholder::threshold_to_pix;
    use tesseract_core::pix::binary::PixBinary;
    use tesseract_core::textord::tordmain::{GradedBlobs, blobs_from_pix, filter_blobs};
    use tesseract_core::textord::xheight::{compute_block_xheight, compute_row_xheight};

    let img = image::open(fixture("tests/images/phototest-2col.png")).unwrap();
    let raw = tesseract_core::pix::raw::RawPix::from_dynamic(&img);
    let bin: PixBinary = threshold_to_pix(&raw);
    let resolution = 441;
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
        true,
    );
    tesseract_core::ccmain::pagefind::make_page_rows(
        &mut blocks,
        &parts,
        page.pix.height,
        &page_blobs,
        &tesseract_core::textord::TextordParams::default(),
    );

    let rotation = (1.0f32, 0.0f32);
    let mut out = Vec::new();
    for tb in blocks.to_blocks.iter_mut() {
        let block_line_size = tb.line_size;
        let (left, right) = (tb.block.bbox.left, tb.block.bbox.right);
        for row in tb.rows.iter_mut() {
            row.baseline = tesseract_core::ccstruct::quspline::Qspline::from_parts(
                1,
                &[left, right],
                &[0.0, f64::from(row.line_m), f64::from(row.line_c)],
            );
            if row.xheight <= 0.0 {
                compute_row_xheight(
                    row,
                    rotation,
                    row.line_m,
                    block_line_size as i32,
                    false,
                    tesseract_core::textord::xheight::TEXTORD_MIN_XHEIGHT,
                    PAGE_HEIGHT,
                    &tesseract_core::textord::TextordParams::default(),
                );
            }
        }
        let triple = compute_block_xheight(
            &mut tb.rows,
            block_line_size,
            rotation,
            0.0,
            false,
            10,
            PAGE_HEIGHT,
            &tesseract_core::textord::TextordParams::default(),
        );
        out.push(triple);
    }
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

/// The block averages the oracle prints with `textord_debug_xheights`, as the
/// fixture records them: three blocks, their x-height, ascender rise and
/// descender drop.
fn golden_block_values() -> Vec<(f32, f32, f32)> {
    let text = std::fs::read_to_string(fixture("tests/fixtures/phototest-2col-psm3-blocks.txt"))
        .expect("the block golden is present");
    let mut out: Vec<(f32, f32, f32)> = text
        .lines()
        .filter_map(|line| {
            let nums: Vec<f32> = line
                .split(|c: char| !c.is_ascii_digit() && c != '-' && c != '.')
                .filter(|t| !t.is_empty() && *t != "-")
                .filter_map(|t| t.parse::<f32>().ok())
                .collect();
            if nums.len() < 3 {
                return None;
            }
            out_entry(nums)
        })
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out.dedup();
    out
}

fn out_entry(nums: Vec<f32>) -> Option<(f32, f32, f32)> {
    Some((nums[0], nums[1], nums[2]))
}

/// The block averages answer to the oracle's: the same three blocks, measured
/// the same way. This is the comparison the per-line one could not make — the
/// oracle's figures are per block, and the port's rows take them from their own
/// block. An earlier revision of this test was `#[ignore]`d with the note that
/// the port gave every block (27.5, 8.5, -5.5); that is no longer the case.
#[test]
fn the_ports_block_averages_answer_to_the_oracles() {
    let golden = golden_block_values();
    assert_eq!(golden.len(), 3, "the oracle prints three block averages");
    let ours = our_block_values();
    assert_eq!(ours, golden, "the port's block averages match the oracle's");
}

/// The oracle's per-line x-height figures and the port's own, line for line.
///
/// The C++ writes the hOCR line's figures as
/// `x_size = x_height + ascenders - descenders`, `x_descenders = -descenders`
/// and `x_ascenders = ascenders` (`api/hocrrenderer.cpp:101-105`, from
/// `PageIterator::RowAttributes`, `ccmain/pageiterator.cpp:557-563`), with the
/// row's own `descenders` negative. So the port's positive figures answer to
/// them as: `ascrise` to `x_ascenders`, `descdrop` to `-x_descenders`, and
/// `xheight + ascrise - descdrop` to `x_size` (the port keeps the drop negative).
///
/// This is the PSM 3 fixture, whose rows the port measures correctly. The four
/// PSM 5 rows that do not are recorded in `m3_psm_golden_extra.rs` and in
/// `docs/research-and-plan.md` §5.
#[test]
fn the_ports_x_heights_answer_to_the_oracles() {
    let golden = golden_lines();
    let ours = our_row_xheights();
    assert_eq!(ours.len(), golden.len(), "a row per line: {ours:?}");

    // Match by box: the oracle's line boxes are the ones the PSM 3 golden pins.
    for line in &golden {
        let row = ours
            .iter()
            .find(|&&(b, _, _, _)| b == line.bbox)
            .unwrap_or_else(|| panic!("no row at the oracle's box {:?}: {ours:?}", line.bbox));
        let (_, xheight, ascrise, descdrop) = *row;
        // The port keeps descenders negative, as the C++ does, so the line's
        // measured height is the row's xheight plus its ascender rise minus its
        // (negative) descender drop.
        let size = xheight + ascrise - descdrop;
        assert!(
            (f64::from(ascrise) - line.x_ascenders).abs() < 1.0,
            "ascenders: port {ascrise} vs oracle {}",
            line.x_ascenders
        );
        assert!(
            (f64::from(descdrop) - (-line.x_descenders)).abs() < 1.0,
            "descenders: port {descdrop} vs oracle {}",
            -line.x_descenders
        );
        assert!(
            (f64::from(size) - line.x_size).abs() < 1.5,
            "the line's measured height: port {size} vs oracle {}",
            line.x_size
        );
    }
}

/// Every baseline on this page is level, which is why the port's rows can use a
/// flat spline; and the x-height figures are recorded per line for the numeric
/// comparison that is still to come.
#[test]
fn the_pages_baselines_are_level() {
    let lines = golden_lines();
    for line in &lines {
        assert_eq!(line.slope, 0.0, "a level baseline: {line:?}");
        assert!(
            line.offset <= 0.0,
            "the offset runs down from the box: {line:?}"
        );
        assert!(line.x_size > 0.0 && line.x_descenders > 0.0 && line.x_ascenders > 0.0);
    }
    // The page was measured in three x-heights, and every line ascends by eight.
    // These are the oracle's own figures, recorded for the numeric comparison
    // that still has to read the C++'s units.
    let sizes: BTreeSet<String> = lines.iter().map(|l| format!("{:.6}", l.x_size)).collect();
    let expected: BTreeSet<String> = ["40.400002", "43.345455", "46.290909"]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    assert_eq!(sizes, expected, "the three x-heights the oracle measured");
    assert!(
        lines.iter().all(|l| l.x_ascenders == 8.0),
        "every line ascends by eight"
    );
}
