//! `RemoveEnclosingCircle` (ccmain/pagesegmain.cpp:61) against leptonica's own
//! output.
//!
//! `tests/golden/rmcircle-input.raw` is the port's own threshold of
//! `tests/images/circle-word-probe.png`, and `rmcircle-input-cleaned.raw` is
//! what **leptonica 1.87.0** produces from those exact bytes — captured by
//! `tools/probe/rmandcircle.c`, which links the same routine out of
//! `.oracle/prefix`. The port must reproduce it pixel for pixel, which is the
//! only way to be sure the erosion loop's knife-edge counts match.
//!
//! The raw layout is the codec-free one the probe uses: `int32 width`,
//! `int32 height`, then `height` rows of `width/32` `u32` words (MSB first).

use tesseract_core::pix::binary::PixBinary;

fn read_raw(path: &str) -> PixBinary {
    let buf = std::fs::read(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let width = i32::from_le_bytes(buf[0..4].try_into().unwrap());
    let height = i32::from_le_bytes(buf[4..8].try_into().unwrap());
    let wpl = ((width + 31) / 32) as usize;
    let mut data = Vec::with_capacity(wpl * height as usize);
    for i in 0..wpl * height as usize {
        let off = 8 + i * 4;
        data.push(u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()));
    }
    PixBinary {
        width,
        height,
        wpl,
        data,
    }
}

fn golden(name: &str) -> String {
    format!("{}/tests/golden/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// The ported routine reproduces leptonica's `RemoveEnclosingCircle` byte for
/// byte on a real circle-word page: the enclosing ring is stripped and the
/// enclosed text survives, exactly as the oracle's pass leaves it.
#[test]
fn remove_enclosing_circle_matches_leptonica() {
    let input = read_raw(&golden("rmcircle-input.raw"));
    let want = read_raw(&golden("rmcircle-input-cleaned.raw"));
    let got = PixBinary::remove_enclosing_circle(&input)
        .expect("the fixture has an enclosing ring, so the pass returns an image");
    assert_eq!((got.width, got.height), (want.width, want.height));
    assert_eq!(
        got.data, want.data,
        "the cleaned image is leptonica's, pixel for pixel"
    );
    assert!(
        got.count_black() < input.count_black(),
        "the ring is gone: {} -> {}",
        input.count_black(),
        got.count_black()
    );
}

/// A page with no enclosing circle leaves the helper returning `nullptr` — the
/// C++ then keeps the original image. `underline-probe.png` is exactly that
/// case (its only wide shape is the underline bar, which is not a ring), and
/// leptonica's own probe on the port's threshold of it returns NULL.
#[test]
fn a_circle_free_page_is_left_alone() {
    let bytes = std::fs::read(format!(
        "{}/../../tests/images/underline-probe.png",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("the fixture");
    let raw = tesseract_core::api::Tesseract::decode_image(&bytes).expect("decode");
    let bin = tesseract_core::ccmain::thresholder::threshold_to_pix(&raw);
    assert!(
        PixBinary::remove_enclosing_circle(&bin).is_none(),
        "no ring means nullptr, and the caller keeps the image"
    );
}
