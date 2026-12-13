//! M1 end-to-end: eng fast model recognizes the phototest line with the
//! exact oracle text (PSM 7 vertical slice). The crop rectangle is the
//! oracle's own line box (golden TSV level-4 row) padded by kImagePadding
//! (16) — reproducing textord's line-box detection is M2, so this test
//! pins everything from the crop onward.

use std::path::Path;

use tesseract_core::ccutil::tessdatamanager::TessdataManager;
use tesseract_core::lstm::recognizer::LstmRecognizer;
use tesseract_core::pix::binary::PixBinary;
use tesseract_core::pix::gray::PixGray;
use tesseract_core::pix::imagedata::ImageData;

/// ccstruct/imagedata.h kImagePadding.
const K_IMAGE_PADDING: i32 = 4;

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Crop a gray pix: (x0, y0, w, h) in leptonica top-down coords.
fn crop_gray(g: &PixGray, x0: i32, y0: i32, w: i32, h: i32) -> PixGray {
    let mut out = PixGray::new(w, h);
    for y in 0..h {
        for x in 0..w {
            out.data[(y * w + x) as usize] = g.data[((y0 + y) * g.width + (x0 + x)) as usize];
        }
    }
    out
}

#[test]
fn eng_fast_recognizes_phototest_line() {
    let trained = repo_root().join(".oracle/tessdata/eng.traineddata");
    let image = repo_root().join("tests/images/phototest.png");
    if !trained.exists() || !image.exists() {
        eprintln!("skip: run tools/build-oracle.sh first");
        return;
    }
    let bytes = std::fs::read(&trained).unwrap();
    let mgr = TessdataManager::load_mem_buffer("eng.traineddata", &bytes).unwrap();
    let mut rec = LstmRecognizer::load(&mgr).expect("load eng");

    let img = image::open(&image).unwrap();
    let full = PixGray::from_dynamic(&img);
    // Oracle PSM7 line box (TSV level 4): left=19 top=50 w=961 h=45, y from
    // the BOTTOM in tesseract coords → top-down y0 = 140-(50+45) = 45.
    // GetRectImage pads by kImagePadding on all sides, clipped to image.
    let (tb_left, tb_top_from_bottom, tb_w, tb_h) = (19i32, 50, 961, 45);
    let top_down_top = full.height - (tb_top_from_bottom + tb_h);
    let x0 = (tb_left - K_IMAGE_PADDING).max(0);
    let y0 = (top_down_top - K_IMAGE_PADDING).max(0);
    let x1 = (tb_left + tb_w + K_IMAGE_PADDING).min(full.width);
    let y1 = (top_down_top + tb_h + K_IMAGE_PADDING).min(full.height);
    let crop = crop_gray(&full, x0, y0, x1 - x0, y1 - y0);

    // Threshold to 1-bpp (black ink = bit 1): a fixed 128 threshold matches
    // the clean phototest scan; the Otsu thresholder arrives with M2.
    let mut bin = PixBinary::new(crop.width, crop.height);
    for y in 0..crop.height {
        for x in 0..crop.width {
            if crop.data[(y * crop.width + x) as usize] < 128 {
                bin.set(x, y);
            }
        }
    }
    bin.clear_unused_bits();

    let imagedata = ImageData::from_pix(bin);
    let words = rec.recognize_line(&imagedata).expect("recognize_line");

    // Reconstruct the text the way the renderer does: words joined by a
    // single space; leading spaces of the first word dropped.
    let mut text = String::new();
    for (i, w) in words.iter().enumerate() {
        let word: String = w
            .unichar_ids
            .iter()
            .map(|&id| {
                let repr = rec.unicharset().id_to_unichar(id);
                String::from_utf8_lossy(repr).into_owned()
            })
            .collect();
        if i > 0 {
            text.push(' ');
        }
        text.push_str(&word);
    }
    eprintln!("recognized: {text:?}");

    let golden =
        std::fs::read_to_string(repo_root().join("tests/golden/phototest-psm7.txt")).unwrap();
    let golden = golden.trim_end();
    assert_eq!(text, golden, "PSM7 end-to-end text must match the oracle");
}
