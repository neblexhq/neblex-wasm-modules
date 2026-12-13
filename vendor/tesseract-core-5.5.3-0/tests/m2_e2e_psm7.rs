//! M2 end-to-end (PSM 7 via the real line-detection pipeline): decode the
//! page PNG, binarize with the ported Otsu (bit-exact vs the oracle, see
//! m2_otsu_parity), extract connected components (bit-exact vs leptonica,
//! see m2_conncomp_parity), form the single row with make_single_row, crop
//! the row box padded by kImagePadding, and run the M1 recognizer. Text
//! must match the golden oracle output EXACTLY — and the detected row box
//! must equal the oracle's own line box.

use std::path::Path;

use tesseract_core::ccmain::thresholder::threshold_to_pix;
use tesseract_core::ccutil::tessdatamanager::TessdataManager;
use tesseract_core::lstm::recognizer::LstmRecognizer;
use tesseract_core::pix::conncomp::pix_conn_comp;
use tesseract_core::pix::imagedata::ImageData;
use tesseract_core::pix::raw::RawPix;
use tesseract_core::textord::makerow::{BlobBox, make_single_row, row_bounding_box};

/// ccstruct/imagedata.h kImagePadding.
const K_IMAGE_PADDING: i32 = 4;

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn psm7_line_detection_plus_recognition_matches_oracle() {
    let trained = repo_root().join(".oracle/tessdata/eng.traineddata");
    let image = repo_root().join("tests/images/phototest.png");
    if !trained.exists() || !image.exists() {
        eprintln!("skip: run tools/build-oracle.sh first");
        return;
    }
    let bytes = std::fs::read(&trained).unwrap();
    let mgr = TessdataManager::load_mem_buffer("eng.traineddata", &bytes).unwrap();
    let mut rec = LstmRecognizer::load(&mgr).expect("load eng");

    // 1. binarize (bit-exact vs the oracle page image)
    let img = image::open(&image).unwrap();
    let raw = RawPix::from_dynamic(&img);
    let bin = threshold_to_pix(&raw);

    // 2. connected components (leptonica-parity, see m2_conncomp_parity)
    let components = pix_conn_comp(&bin, 8);
    let blobs: Vec<BlobBox> = components
        .iter()
        .map(|c| BlobBox::new(c.bbox.x, c.bbox.y, c.bbox.w, c.bbox.h))
        .collect();

    // 3. line formation (make_single_row): one row, box = blob union
    let row = make_single_row(&blobs);
    let box_topdown = row_bounding_box(&row);
    // The oracle's own line box (golden TSV level 4): 19 50 961 45
    assert_eq!(
        (box_topdown.x, box_topdown.y, box_topdown.w, box_topdown.h),
        (19, 50, 961, 45),
        "detected line box must equal the oracle line box"
    );

    // 4. crop padded by kImagePadding, clipped to the page
    let x0 = (box_topdown.x - K_IMAGE_PADDING).max(0);
    let y0 = (box_topdown.y - K_IMAGE_PADDING).max(0);
    let x1 = (box_topdown.x + box_topdown.w + K_IMAGE_PADDING).min(bin.width);
    let y1 = (box_topdown.y + box_topdown.h + K_IMAGE_PADDING).min(bin.height);
    let line = bin.crop(x0, y0, x1 - x0, y1 - y0);
    eprintln!("line crop: {}x{}", line.width, line.height);

    // 5. recognize + render like the text renderer (words joined by " ")
    let words = rec
        .recognize_line(&ImageData::from_pix(line))
        .expect("recognize_line");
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
    assert_eq!(
        text, golden,
        "PSM 7 full-pipeline text must match the oracle"
    );
}
