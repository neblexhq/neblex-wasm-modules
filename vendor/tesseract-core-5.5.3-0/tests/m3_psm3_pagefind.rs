//! M3 page pipeline, stages one and two: the two-column fixture goes through
//! the rule-line removal, the connected components and the tab finder's opening
//! pass. This is the ground the PSM 3/4/5/11/13 modes stand on, and it records
//! what the ported stages actually find on a real page while the rest of the
//! chain is being wired.
//!
//! SPDX-License-Identifier: Apache-2.0

use tesseract_core::api::Tesseract;
use tesseract_core::ccmain::{pagefind, thresholder};
use tesseract_core::textord::colpartition::PartBlob;

fn two_column_page() -> tesseract_core::pix::binary::PixBinary {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/images/phototest-2col.png"
    );
    let bytes = std::fs::read(path).expect("the two-column fixture is present");
    let raw = Tesseract::decode_image(&bytes).expect("the fixture decodes");
    thresholder::threshold_to_pix(&raw)
}

#[test]
fn the_two_column_page_opens_the_page_pipeline() {
    let bin = two_column_page();
    let page = pagefind::find_and_remove_rule_lines(&bin, 300, true);
    let blobs = pagefind::find_components(
        &page.pix,
        &tesseract_core::textord::TextordParams::default(),
    );
    assert!(
        blobs.boxes.len() > 50,
        "a two-column text page has many components, got {}",
        blobs.boxes.len()
    );
    // The grading splits the components into the medium, large, noise and small
    // lists, and every component lands in exactly one of them.
    assert_eq!(
        blobs.normal_order.len()
            + blobs.large_order.len()
            + blobs.noise_order.len()
            + blobs.small_order.len(),
        blobs.boxes.len(),
        "every graded component is in exactly one order"
    );

    // The tab finder's opening pass runs over the components and produces the
    // tab vectors the column finding is built on.
    let boxes = blobs.boxes.clone();
    let mut parts: Vec<PartBlob> = boxes
        .iter()
        .map(|b| PartBlob {
            bbox: *b,
            ..Default::default()
        })
        .collect();
    let normal = blobs.normal_order.clone();
    assert!(!normal.is_empty());
    let tf = pagefind::find_page_tab_vectors(&page.pix, &mut parts, &page, &blobs, 40, 20, 0.2);
    // The vectors are the page's tab stops; a two-column page should give the
    // finder something to work with.
    assert!(
        !tf.tabfind.vectors.is_empty(),
        "the tab finder found no vectors on a two-column page"
    );
}
