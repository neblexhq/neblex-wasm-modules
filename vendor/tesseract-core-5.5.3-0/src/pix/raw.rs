// Port of the raw-pixel container semantics of a leptonica PIX for the
// depths the recognition path produces: 8 bpp gray (1 channel) and 32 bpp
// RGBA (4 channels — leptonica promotes 24 bpp to 32). 1-bpp images stay
// in `PixBinary` and never enter this type.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use image::DynamicImage;

use super::gray::PixGray;

/// A decoded image: interleaved pixels plus the resolution metadata the
/// pipeline reads. Gray images carry 1 channel (8 bpp), colour images 4
/// (32 bpp RGBA, R first) — leptonica promotes 24 bpp to 32. 1-bpp images
/// stay in the internal `PixBinary` type and never enter this container.
///
/// # Invariants
///
/// A caller constructing this struct directly must keep
/// `data.len() == width * height * channels` with `channels` 1 or 4 and
/// positive dimensions; [`crate::api::Tesseract::decode_image`] produces
/// valid values. The recognition entry points trust the container the way
/// the C++ trusts its `PIX` — a malformed one is a caller bug, not a
/// recoverable error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawPix {
    /// Image width in pixels.
    pub width: i32,
    /// Image height in pixels.
    pub height: i32,
    /// 1 = 8bpp gray, 4 = 32bpp RGBA (pixel-interleaved, R first).
    pub channels: usize,
    /// Row-major pixel bytes, `width * height * channels` long.
    pub data: Vec<u8>,
    /// `pixGetXRes`/`pixGetYRes` — the image's resolution in dpi the way
    /// leptonica reads it: converted from the container's metadata (PNG
    /// pHYs, JPEG JFIF density) as `(int)(0.5 + ppm * 0.0254)` for
    /// pixels-per-metre units, or the raw value for inch units, and **0**
    /// when the source carries none (leptonica's pix readers leave the field
    /// unset; the thresholder's `clamp_scan_res` supplies 70 for layout). The
    /// hOCR renderer's `scan_res` reports it through that clamp.
    pub xres: i32,
    /// Vertical resolution; read the same way as [`Self::xres`].
    pub yres: i32,
}

/// `LEPT_DEFAULT_DPI` (leptonica environ.h) — the working resolution for an
/// in-memory pix without metadata. A pix read from a file keeps 0 until the
/// thresholder clamps it.
pub const LEPT_DEFAULT_DPI: i32 = 70;

/// `kMinCredibleResolution` / `kMaxCredibleResolution`
/// (publictypes.h:36/38) — the range `TessBaseAPI::Threshold`
/// (baseapi.cpp:2004-2020) keeps the source resolution inside.
pub const K_MIN_CREDIBLE_RESOLUTION: i32 = 70;
pub const K_MAX_CREDIBLE_RESOLUTION: i32 = 2400;

/// `TessBaseAPI::Threshold`'s resolution clamp, which is what
/// `GetSourceYResolution` reports to the renderers afterwards: a non-zero
/// user dpi always wins, otherwise a y resolution outside
/// `K_MIN_CREDIBLE_RESOLUTION..=K_MAX_CREDIBLE_RESOLUTION` (70..=2400) is
/// replaced by the minimum (a missing 0 stays silent).
pub fn clamp_scan_res(yres: i32, user_dpi: i32) -> i32 {
    if user_dpi != 0 {
        user_dpi
    } else if !(K_MIN_CREDIBLE_RESOLUTION..=K_MAX_CREDIBLE_RESOLUTION).contains(&yres) {
        K_MIN_CREDIBLE_RESOLUTION
    } else {
        yres
    }
}

/// Pixels-per-metre to leptonica's integer dpi: `(int)(0.5 + x * 0.0254)`.
fn ppm_to_dpi(ppm: u32) -> i32 {
    (0.5 + f64::from(ppm) * 0.0254) as i32
}

/// The resolution a leptonica reader would leave on the pix for these
/// encoded bytes: PNG pHYs and JPEG/Exif JFIF density are honoured, anything
/// else (or metadata-less) stays 0 like the C++ readers.
pub fn image_dpi(bytes: &[u8]) -> (i32, i32) {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        // Chunk walk: length, type, data, CRC.
        let mut i = 8usize;
        while i + 8 <= bytes.len() {
            let len =
                u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
            let ty = &bytes[i + 4..i + 8];
            let body = i + 8;
            if ty == b"pHYs" && body + 9 <= bytes.len() {
                let x = u32::from_be_bytes([
                    bytes[body],
                    bytes[body + 1],
                    bytes[body + 2],
                    bytes[body + 3],
                ]);
                let y = u32::from_be_bytes([
                    bytes[body + 4],
                    bytes[body + 5],
                    bytes[body + 6],
                    bytes[body + 7],
                ]);
                // Only unit 1 (metre) is a resolution; 0 (unknown) is skipped.
                if bytes[body + 8] == 1 {
                    return (ppm_to_dpi(x), ppm_to_dpi(y));
                }
                return (0, 0);
            }
            if ty == b"IDAT" || ty == b"IEND" {
                break; // No point continuing past the image data.
            }
            i = body + len + 4;
        }
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        // Segment walk for the JFIF APP0 density.
        let mut i = 2usize;
        while i + 4 <= bytes.len() && bytes[i] == 0xFF {
            let marker = bytes[i + 1];
            let seg_len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if marker == 0xE0 && i + 16 <= bytes.len() && &bytes[i + 4..i + 8] == b"JFIF" {
                let unit = bytes[i + 11];
                let x = u16::from_be_bytes([bytes[i + 12], bytes[i + 13]]) as u32;
                let y = u16::from_be_bytes([bytes[i + 14], bytes[i + 15]]) as u32;
                match unit {
                    1 => return (x as i32, y as i32), // dots per inch
                    2 => return (ppm_to_dpi(x), ppm_to_dpi(y)),
                    _ => return (0, 0),
                }
            }
            if marker == 0xDA || marker == 0xD9 {
                break; // SOS/EOI: stop before entropy data.
            }
            i += 2 + seg_len;
        }
    }
    // A pix leptonica reads without resolution metadata keeps xres/yres 0;
    // the thresholder's `clamp_scan_res` supplies the 70 dpi working value.
    (0, 0)
}

impl RawPix {
    /// `pixGetDepth(src) / 8` in C++ code (1 or 4 here).
    #[inline]
    pub fn num_channels(&self) -> usize {
        self.channels
    }

    /// `pixGetGrayPixel` / `getDataByte(linedata, x*num_channels+ch)`.
    #[inline]
    pub fn byte(&self, x: i32, y: i32, ch: usize) -> i32 {
        let idx = ((y * self.width + x) as usize) * self.channels + ch;
        self.data[idx] as i32
    }

    /// Decode a raster image the way leptonica's readers hand one to the
    /// thresholder: gray sources stay 8 bpp, everything color becomes
    /// 32 bpp RGBA (RGB gets opaque alpha, like pixConvert24To32 + PNG
    /// color-type-2 promotion). Luma-alpha drops its alpha channel; page
    /// inputs are L8/RGB/RGBA, so the rare PNG color type 4 (where
    /// leptonica composites onto white) does not arise.
    pub fn from_dynamic(img: &DynamicImage) -> Self {
        Self::with_dpi(img, LEPT_DEFAULT_DPI, LEPT_DEFAULT_DPI)
    }

    /// Like [`from_dynamic`](Self::from_dynamic) but stamps the container's
    /// resolution metadata onto the pix, the way the leptonica readers do.
    pub fn with_dpi(img: &DynamicImage, xres: i32, yres: i32) -> Self {
        match img {
            DynamicImage::ImageLuma8(l) => RawPix {
                width: l.width() as i32,
                height: l.height() as i32,
                channels: 1,
                data: l.as_raw().clone(),
                xres,
                yres,
            },
            DynamicImage::ImageLumaA8(l) => {
                let mut data = Vec::with_capacity((l.width() * l.height()) as usize);
                for px in l.pixels() {
                    data.push(px[0]);
                }
                RawPix {
                    width: l.width() as i32,
                    height: l.height() as i32,
                    channels: 1,
                    data,
                    xres,
                    yres,
                }
            }
            other => {
                let rgba = other.to_rgba8();
                RawPix {
                    width: rgba.width() as i32,
                    height: rgba.height() as i32,
                    channels: 4,
                    data: rgba.into_raw(),
                    xres,
                    yres,
                }
            }
        }
    }

    /// `pixConvertTo8(pix, FALSE)` on an 8/32 bpp source: gray passes
    /// through; 32 bpp uses `pixConvert32To8` → `convertRGBToGray`:
    /// `(l_uint32)(0.3f*R + 0.5f*G + 0.2f*B + 0.5)` with plain
    /// left-to-right f32 evaluation order (matches C++ associativity).
    pub fn to_gray(&self) -> PixGray {
        let mut g = PixGray::new(self.width, self.height);
        match self.channels {
            1 => g.data.copy_from_slice(&self.data),
            4 => {
                for (dst, px) in g.data.iter_mut().zip(self.data.chunks_exact(4)) {
                    let (r, gr, b) = (px[0] as f32, px[1] as f32, px[2] as f32);
                    let v = 0.3f32 * r + 0.5 * gr + 0.2 * b + 0.5;
                    *dst = v as u32 as u8;
                }
            }
            _ => unreachable!("RawPix channels are 1 or 4"),
        }
        g
    }

    /// `pixClipRectangle` on an in-bounds rect (the thresholder always
    /// clips the rect to the image first).
    pub fn clip(&self, x0: i32, y0: i32, w: i32, h: i32) -> RawPix {
        let mut out = RawPix {
            width: w,
            height: h,
            channels: self.channels,
            data: vec![0; (w * h) as usize * self.channels],
            xres: self.xres,
            yres: self.yres,
        };
        let ch = self.channels as i32;
        for y in 0..h {
            let srow = ((y0 + y) * self.width + x0) as usize * ch as usize;
            let drow = (y * w) as usize * ch as usize;
            let n = (w * ch) as usize;
            out.data[drow..drow + n].copy_from_slice(&self.data[srow..srow + n]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gray_passthrough_and_rgba_promotion() {
        let mut g = PixGray::new(2, 1);
        g.data = vec![10, 200];
        let img =
            DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, g.data.clone()).unwrap());
        let raw = RawPix::from_dynamic(&img);
        assert_eq!(raw.channels, 1);
        assert_eq!(raw.to_gray().data, vec![10, 200]);

        // white RGB pixel: 0.3*255+0.5*255+0.2*255+0.5 = 255.5 → 255
        let rgba = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 255]));
        let raw = RawPix::from_dynamic(&DynamicImage::ImageRgba8(rgba));
        assert_eq!(raw.channels, 4);
        assert_eq!(raw.to_gray().data, vec![255]);
    }

    #[test]
    fn gray_formula_matches_convert_rgb_to_gray() {
        // black: 0 + 0.5 → 0
        let rgba = image::RgbaImage::from_pixel(2, 1, image::Rgba([0, 0, 0, 255]));
        let raw = RawPix::from_dynamic(&DynamicImage::ImageRgba8(rgba));
        assert_eq!(raw.to_gray().data, vec![0, 0]);
    }

    #[test]
    fn clip_crops_rows() {
        let rgba = image::RgbaImage::from_raw(
            2,
            2,
            vec![
                1, 1, 1, 9, 2, 2, 2, 9, //
                3, 3, 3, 9, 4, 4, 4, 9,
            ],
        )
        .unwrap();
        let raw = RawPix::from_dynamic(&DynamicImage::ImageRgba8(rgba));
        let c = raw.clip(1, 0, 1, 2);
        assert_eq!(c.width, 1);
        assert_eq!(c.height, 2);
        assert_eq!(c.byte(0, 0, 0), 2);
        assert_eq!(c.byte(0, 1, 0), 4);
    }
}
