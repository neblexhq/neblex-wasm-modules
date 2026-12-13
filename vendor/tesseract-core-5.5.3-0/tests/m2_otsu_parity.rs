//! M2 acceptance for the thresholder: the ported global-Otsu pipeline
//! (image crate decode → RawPix RGBA → threshold_to_pix) must reproduce
//! the oracle's own binarization of phototest.png BIT-EXACTLY.
//!
//! The fixture tests/fixtures/phototest-binary.tif was exported by the
//! self-built oracle with `-c tessedit_write_images=true` (GetThresholdedImage
//! → G4 TIFF, PhotometricInterpretation=WhiteIsZero), i.e. it is the page
//! image the C++ recognition path actually consumed.

use std::path::Path;

use tesseract_core::ccmain::thresholder::threshold_to_pix;
use tesseract_core::pix::raw::RawPix;

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn phototest_binarization_matches_oracle_bitwise() {
    let png = repo_root().join("tests/images/phototest.png");
    let tif = repo_root().join("tests/fixtures/phototest-binary.tif");
    if !tif.exists() {
        eprintln!("skip: run tools/build-oracle.sh + export the fixture first");
        return;
    }
    let img = image::open(&png).unwrap();
    let raw = RawPix::from_dynamic(&img);
    let bin = threshold_to_pix(&raw);

    // Decode the oracle 1-bpp G4 TIFF. WhiteIsZero photometric: sample 0
    // = white paper, 1 = black ink; the image crate expands to 8-bit with
    // the photometric applied (0→255? verify via the ink count).
    let oracle = image::open(&tif).unwrap().to_luma8();
    assert_eq!(
        (bin.width, bin.height),
        (oracle.width() as i32, oracle.height() as i32),
        "page size"
    );
    // The image crate decodes WhiteIsZero into 8-bit luma where the TIFF
    // sample values pass through: 0 = ink here (verified: ink counts agree
    // and the ==0 reading matches every pixel).
    let oracle_ink: usize = oracle.as_raw().iter().filter(|&&p| p == 0).count();
    let mine_ink = bin.count_black();
    eprintln!("oracle ink (sample==0): {oracle_ink}   mine ink: {mine_ink}");

    let mut mismatches = 0usize;
    let mut first = None;
    for y in 0..bin.height {
        for x in 0..bin.width {
            let theirs = oracle.get_pixel(x as u32, y as u32)[0] == 0;
            let mine = bin.get(x, y) == 1;
            if theirs != mine {
                mismatches += 1;
                first.get_or_insert((x, y, mine, theirs));
            }
        }
    }
    if mismatches > 0 {
        let (x, y, mine, theirs) = first.unwrap();
        panic!(
            "{mismatches} pixel mismatches (first at {x},{y}: mine={mine} theirs={theirs}); \
             ink counts oracle={oracle_ink} mine={mine_ink}"
        );
    }
}
