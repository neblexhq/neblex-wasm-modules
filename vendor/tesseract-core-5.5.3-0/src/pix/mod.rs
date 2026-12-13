//! Leptonica replacement layer.
//!
//! [`PixBinary`] stores 1-bpp images in the *same packed format as
//! leptonica Pix*: 32-bit words per row, MSB-first, white = 0, black = 1,
//! row stride `wpl = (w + 31) / 32`. That lets ported textord code keep
//! leptonica's word-level algorithms (pixRasterop, pixSubtract, seedfill)
//! essentially line-for-line.
//!
//! [`PixGray`] is a plain 8-bit gray buffer used at the I/O boundary;
//! quantization to `PixBinary` happens in the (ported) thresholder.
//!
//! The containers, core word ops, morphology (seedfill) and connected
//! components are all ported; [`conncomp`] reproduces leptonica's
//! 8-connected labeling with the same box ordering.

pub mod binary;
pub mod conncomp;
pub mod gray;
pub mod imagedata;
pub mod multipage_tiff;
pub mod pta;
pub mod raw;
pub mod rect;
pub mod scale;

pub use binary::PixBinary;
pub use gray::PixGray;
pub use pta::{Pta, PtaI};
pub use rect::{Box, Boxa};

/// Errors from image decoding / encoding (wraps the `image` crate).
#[derive(Debug)]
pub struct ImageError(pub String);

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "image error: {}", self.0)
    }
}
impl std::error::Error for ImageError {}

/// Decode any supported raster format (png/jpeg/tiff/bmp) into gray8.
/// Mirrors `pixRead` + `pixConvertTo8`: RGB is converted with leptonica's
/// luminance weights (0.299/0.587/0.114) rounded like `(299R+587G+114B)/1000`.
pub fn read_gray8(path: &str) -> Result<PixGray, ImageError> {
    let img = image::ImageReader::open(path)
        .map_err(|e| ImageError(e.to_string()))?
        .with_guessed_format()
        .map_err(|e| ImageError(e.to_string()))?
        .decode()
        .map_err(|e| ImageError(e.to_string()))?;
    Ok(PixGray::from_dynamic(&img))
}

/// Decode from memory (used by wasm / in-process callers).
pub fn read_gray8_from_memory(bytes: &[u8]) -> Result<PixGray, ImageError> {
    let img = image::load_from_memory(bytes).map_err(|e| ImageError(e.to_string()))?;
    Ok(PixGray::from_dynamic(&img))
}
