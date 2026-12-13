//! M2 acceptance for the connected-components port: `pix_conn_comp` on the
//! oracle-binarized phototest page must return EXACTLY the component
//! bounding boxes (count, raster order, geometry) that leptonica's own
//! `pixConnComp(pix, NULL, 4|8)` reports.
//!
//! Fixtures:
//!   phototest-binary.tif — oracle `tessedit_write_images` output (0=ink)
//!   phototest-cc4.txt / phototest-cc8.txt — probe dumps of leptonica 1.87

use std::path::Path;

use tesseract_core::pix::binary::PixBinary;
use tesseract_core::pix::conncomp::pix_conn_comp;

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_fixture_page() -> PixBinary {
    let tif = repo_root().join("tests/fixtures/phototest-binary.tif");
    let img = image::open(&tif).unwrap().to_luma8();
    let mut p = PixBinary::new(img.width() as i32, img.height() as i32);
    for y in 0..img.height() as i32 {
        for x in 0..img.width() as i32 {
            if img.get_pixel(x as u32, y as u32)[0] == 0 {
                p.set(x, y);
            }
        }
    }
    p.clear_unused_bits();
    p
}

fn expected(name: &str) -> Vec<(i32, i32, i32, i32)> {
    let text = std::fs::read_to_string(repo_root().join("tests/fixtures").join(name)).unwrap();
    let mut lines = text.lines();
    let count: usize = lines
        .next()
        .unwrap()
        .trim_start_matches("count=")
        .parse()
        .unwrap();
    let mut out = Vec::with_capacity(count);
    for line in lines {
        let v: Vec<i32> = line
            .split_whitespace()
            .map(|t| t.parse().unwrap())
            .collect();
        out.push((v[0], v[1], v[2], v[3]));
    }
    assert_eq!(out.len(), count);
    out
}

#[test]
fn conncomp8_matches_leptonica() {
    let page = load_fixture_page();
    let got: Vec<(i32, i32, i32, i32)> = pix_conn_comp(&page, 8)
        .iter()
        .map(|c| (c.bbox.x, c.bbox.y, c.bbox.w, c.bbox.h))
        .collect();
    assert_eq!(got, expected("phototest-cc8.txt"));
}

#[test]
fn conncomp4_matches_leptonica() {
    let page = load_fixture_page();
    let got: Vec<(i32, i32, i32, i32)> = pix_conn_comp(&page, 4)
        .iter()
        .map(|c| (c.bbox.x, c.bbox.y, c.bbox.w, c.bbox.h))
        .collect();
    assert_eq!(got, expected("phototest-cc4.txt"));
}
