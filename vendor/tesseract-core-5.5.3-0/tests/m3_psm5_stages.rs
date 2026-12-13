//! Stage-by-stage alignment of the port's `make_rows` with the C++ oracle (PSM 5).
//!
//! The oracle's side of this comes from `tools/gen-psm5-stages.sh`, which patches the
//! vendored `makerow.cpp` with `M3STG` probes, dumps the rows after every stage of
//! `make_rows` (pass 0, the parallel fit, the dropout removal, the expansion, then the
//! re-assignment passes 1-3) plus the blobs entering pass 0, restores the sources and
//! rebuilds. The port prints the same stages through `make_rows_with`.
//!
//! Every stage now matches line for line, from the entering blob set through the
//! reassignment passes. The blob enumeration is the part that is NOT a divergence:
//! `blobs_from_pix` builds the same 96 blobs, in the same sixteen page-x bands, that
//! the C++'s `block_edges`/`OL_BUCKETS` assembly builds, and `bucket_order` reproduces
//! the order the C++'s `std::sort` leaves them in.
//!
//! `psm5_blob_set_matches_the_oracle` pins the entering set and
//! `psm5_every_stage_matches_the_oracle` the stages after it. What still differs is
//! downstream of `make_rows`: the word cutting (`make_prop_words`, tospace.cpp) is not
//! ported, so two of the twelve PSM 5 line boxes come out of different word members.

use std::path::{Path, PathBuf};

use tesseract_core::api::RawPix;
use tesseract_core::ccmain::thresholder::threshold_to_pix;
use tesseract_core::textord::makerow::{BlobBox, BlockMetrics, ToRow, make_rows_with};
use tesseract_core::textord::tordmain::{
    Blob, GradedBlobs, blobs_from_pix, bucket_order, filter_blobs,
};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// One `M3STG` line: the stage tag, the row limits, and (for the entering blob set) the
/// sorted page-x values.
struct Stage {
    tag: String,
    rows: Vec<(f32, f32)>,
    blobs: Vec<i32>,
}

fn parse(text: &str) -> Vec<Stage> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("M3STG ") {
            continue;
        }
        let (tag, rest) = line["M3STG ".len()..].split_once(' ').expect("tag");
        if tag == "blobs" {
            out.push(Stage {
                tag: tag.to_string(),
                rows: Vec::new(),
                blobs: rest
                    .trim_start_matches(|c: char| c != ':')
                    .trim_start_matches(':')
                    .split_whitespace()
                    .map(|v| v.parse().expect("blob page x"))
                    .collect(),
            });
        } else {
            out.push(Stage {
                tag: tag.to_string(),
                rows: rest
                    .split('[')
                    .skip(1)
                    .map(|chunk| {
                        let pair = chunk.split(']').next().expect("row pair");
                        let (a, b) = pair.split_once(',').expect("min,max");
                        (a.parse().expect("min_y"), b.parse().expect("max_y"))
                    })
                    .collect(),
                blobs: Vec::new(),
            });
        }
    }
    out
}

/// The blobs and metrics both builds start from, in the turned frame.
fn port_inputs() -> (
    Vec<BlobBox>,
    Vec<BlobBox>,
    Vec<BlobBox>,
    Vec<BlobBox>,
    i32,
    BlockMetrics,
) {
    let img = image::open(repo_root().join("tests/images/phototest-2col.png")).expect("image");
    let raw = RawPix::from_dynamic(&img);
    let bin = threshold_to_pix(&raw);
    // `bucket_order` reproduces the order the C++'s `std::sort` leaves the blobs in
    // (the blob set itself matches: `blobs_from_pix` and the C++'s
    // `block_edges`/`OL_BUCKETS` assembly agree on all 96 of them).
    let mut g = GradedBlobs {
        blobs: bucket_order(&blobs_from_pix(&bin), &bin)
            .into_iter()
            .cloned()
            .collect(),
        ..Default::default()
    };
    filter_blobs(&mut g, &tesseract_core::textord::TextordParams::default());
    let m = BlockMetrics {
        line_size: g.line_size,
        line_spacing: g.line_spacing,
        max_blob_size: g.max_blob_size,
        baseline_offset: 0.0,
        key_row: 0,
        params: Default::default(),
    };
    // The block's rotation: each box turns anticlockwise90 about the block, which is what
    // leaves the page's x running along the row's y.
    let turn = |b: &BlobBox| BlobBox::new(b.y, bin.width - (b.x + b.w), b.h, b.w);
    let boxes = |v: &[Blob]| -> Vec<BlobBox> { v.iter().map(|b| turn(&b.bbox)).collect() };
    (
        boxes(&g.blobs),
        boxes(&g.large),
        boxes(&g.noise),
        boxes(&g.small),
        bin.width,
        m,
    )
}

/// The port's stages, in the same shape the oracle dump uses: `p0` from `make_rows_with`,
/// then the cleanup stages. The row limits are reported the way the oracle reports them,
/// which is the page x of the row's box.
fn port_stages() -> Vec<Stage> {
    let (mut b, mut l, mut n, mut s, page_height, mut m) = port_inputs();
    let mut stages: Vec<Stage> = Vec::new();
    let entering: Vec<i32> = {
        // Only the medium list is in `block->blobs` at pass 0; the large, noise and small
        // lists are handed back later, before passes 2 and 3.
        let mut v: Vec<i32> = b.iter().map(|bb| page_height - (bb.y + bb.h)).collect();
        v.sort_unstable();
        v
    };
    stages.push(Stage {
        tag: "blobs".to_string(),
        rows: Vec::new(),
        blobs: entering.clone(),
    });
    let mut record = |tag: &str, rows: &[ToRow]| {
        stages.push(Stage {
            tag: tag.to_string(),
            rows: row_limits(rows),
            blobs: Vec::new(),
        });
    };
    let _ = make_rows_with(
        &mut b,
        &mut l,
        &mut n,
        &mut s,
        page_height,
        &mut m,
        |tag, rows| record(tag, rows),
    );
    stages
}

/// A row's limits, exactly the `min_y()`/`max_y()` the oracle's probe prints.
/// The fixture is that probe's `%.2f` output (patch-makerow-stages.py), so the
/// port's values are held to the same two decimals: comparing at the oracle's
/// own reporting precision, not looser than it.
fn row_limits(rows: &[ToRow]) -> Vec<(f32, f32)> {
    rows.iter()
        .map(|r| {
            (
                (r.y_min * 100.0).round() / 100.0,
                (r.y_max * 100.0).round() / 100.0,
            )
        })
        .collect()
}

fn oracle_stages() -> Vec<Stage> {
    parse(&std::fs::read_to_string(fixture("psm5-stages.txt")).expect("psm5-stages.txt"))
}

#[test]
fn psm5_blob_set_matches_the_oracle() {
    let oracle = oracle_stages();
    let want = &oracle
        .iter()
        .find(|s| s.tag == "blobs")
        .expect("oracle blob set")
        .blobs;
    let port = port_stages();
    let got = &port
        .iter()
        .find(|s| s.tag == "blobs")
        .expect("port blob set")
        .blobs;
    assert_eq!(
        want.len(),
        got.len(),
        "the two builds must start from the same number of blobs"
    );
    assert_eq!(want, got, "blob page-x multisets differ");
}

#[test]
fn psm5_every_stage_matches_the_oracle() {
    let oracle = oracle_stages();
    let port = port_stages();
    let tags: Vec<&str> = oracle
        .iter()
        .map(|s| s.tag.as_str())
        .filter(|t| *t != "blobs")
        .collect();
    for tag in tags {
        let want = oracle.iter().find(|s| s.tag == tag).expect("oracle stage");
        let got = port.iter().find(|s| s.tag == tag).expect("port stage");
        assert_eq!(
            want.rows,
            got.rows,
            "stage {tag}: the row limits differ (oracle {want:?} against port {got:?})",
            want = want.rows,
            got = got.rows
        );
    }
}
