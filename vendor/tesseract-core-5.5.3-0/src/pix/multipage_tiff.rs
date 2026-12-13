// Multi-page TIFF decoding for the leptonica replacement layer.
//
// leptonica's `pixReadFromTiffStream` (tiffio.c:481) reads one IFD at a time
// and normalises the samples to a `PIX`: 1/2/4/8/16-bpp gray, colormapped,
// gray+alpha and RGB(A). The port's `RawPix` only has 8-bpp gray and 32-bpp
// RGBA, so this module reproduces the visual result after leptonica's own
// `pixConvertTo8`/`TIFFReadRGBAImageOriented` steps:
//
//   * 1-bpp  -> 1 => 255 (after the WhiteIsZero inversion the `tiff` crate
//     already applied), matching `pixConvert1To8(NULL, pix, 255, 0)`;
//   * 2-bpp  -> 0/85/170/255 (`pixConvert2To8(pix, 0, 85, 170, 255, ...)`);
//   * 4-bpp  -> q << 4 | q (`pixConvert4To8`);
//   * 16-bpp -> most-significant byte (`pixConvert16To8(..., L_MS_BYTE)`);
//   * RGB keeps `TIFFReadRGBAImageOriented`'s 8-bpp colour, promoted to RGBA
//     the way `RawPix` represents colour;
//   * CMYK uses libtiff's `putRGBcontig8bitCMYKtile` formula.
//
// SPDX-License-Identifier: Apache-2.0

use std::io::Cursor;

use tiff::ColorType;
use tiff::decoder::ifd::Value;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::tags::Tag;

use super::raw::{LEPT_DEFAULT_DPI, RawPix};

/// The resolution leptonica's `getTiffStreamResolution` (tiffio.c:1717)
/// leaves on the pix. `TIFFGetFieldDefaulted` reports inch units when the tag
/// is absent; a missing pair of resolution tags leaves the pix at its default,
/// which the rest of the pipeline clamps to `LEPT_DEFAULT_DPI` anyway.
fn resolution(d: &mut Decoder<Cursor<&[u8]>>) -> (i32, i32) {
    let unit = d
        .find_tag(Tag::ResolutionUnit)
        .ok()
        .flatten()
        .and_then(as_u16)
        .unwrap_or(2);
    let x = d.find_tag(Tag::XResolution).ok().flatten().and_then(as_f64);
    let y = d.find_tag(Tag::YResolution).ok().flatten().and_then(as_f64);
    let (x, y) = match (x, y) {
        (None, None) => return (LEPT_DEFAULT_DPI, LEPT_DEFAULT_DPI),
        (None, Some(y)) => (y, y),
        (Some(x), None) => (x, x),
        (Some(x), Some(y)) => (x, y),
    };
    let to_dpi = |v: f64| {
        if unit == 3 {
            // RESUNIT_CENTIMETER: `(l_int32)(2.54 * fxres + 0.5)`.
            (2.54 * v + 0.5) as i32
        } else {
            (v + 0.5) as i32
        }
    };
    (to_dpi(x), to_dpi(y))
}

fn as_u16(v: Value) -> Option<u16> {
    match v {
        Value::Byte(n) => Some(u16::from(n)),
        Value::Short(n) => Some(n),
        Value::Unsigned(n) => Some(n as u16),
        Value::Signed(n) => Some(n as u16),
        _ => None,
    }
}

fn as_f64(v: Value) -> Option<f64> {
    match v {
        Value::Rational(n, d) if d != 0 => Some(f64::from(n) / f64::from(d)),
        Value::Float(n) => Some(f64::from(n)),
        Value::Double(n) => Some(n),
        Value::Short(n) => Some(f64::from(n)),
        Value::Unsigned(n) => Some(f64::from(n)),
        _ => None,
    }
}

/// Number of IFDs in the TIFF. `ProcessPagesMultipageTiff` stops at the first
/// NULL pix; the caller uses the count to know whether another page follows
/// (leptonica's non-zero `offset`, which drives the `Page %d` log).
pub fn page_count(bytes: &[u8]) -> Result<usize, String> {
    let mut d = Decoder::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut n = 1usize;
    while d.more_images() {
        d.next_image().map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok(n)
}

/// Decode one 0-based page (`pixReadMemTiff` / `pixReadMemFromMultipageTiff`).
pub fn decode_page(bytes: &[u8], page: usize) -> Result<RawPix, String> {
    decode_page_meta(bytes, page).map(|(pix, _)| pix)
}

/// [`decode_page`] plus whether leptonica's pix is 1-bpp without a colormap —
/// the condition `selectDefaultPdfEncoding` turns into G4 for the PDF image.
pub fn decode_page_meta(bytes: &[u8], page: usize) -> Result<(RawPix, bool), String> {
    let mut d = Decoder::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if page > 0 {
        d.seek_to_image(page).map_err(|e| e.to_string())?;
    }
    let (w, h) = d.dimensions().map_err(|e| e.to_string())?;
    let color = d.colortype().map_err(|e| e.to_string())?;
    let bilevel =
        matches!(color, ColorType::Gray(1)) && d.find_tag(Tag::ColorMap).ok().flatten().is_none();
    let orientation = d
        .find_tag(Tag::Orientation)
        .ok()
        .flatten()
        .and_then(as_u16)
        .unwrap_or(1);
    let (xres, yres) = resolution(&mut d);
    let data = d.read_image().map_err(|e| e.to_string())?;
    let read_oriented = matches!(
        color,
        ColorType::RGB(_) | ColorType::RGBA(_) | ColorType::CMYK(_) | ColorType::CMYKA(_)
    ) || matches!(color, ColorType::GrayA(_) | ColorType::Multiband { .. });
    let mut raw = to_raw(data, w as usize, h as usize, color)?;
    raw.xres = xres;
    raw.yres = yres;
    if (1..=8).contains(&orientation) {
        raw = apply_orientation(raw, orientation as usize, read_oriented);
    }
    Ok((raw, bilevel))
}

fn to_raw(data: DecodingResult, w: usize, h: usize, color: ColorType) -> Result<RawPix, String> {
    let u8s = |d: DecodingResult| match d {
        DecodingResult::U8(v) => Ok(v),
        other => Err(format!("expected 8-bit samples, got {other:?}")),
    };
    let u16s = |d: DecodingResult| match d {
        DecodingResult::U16(v) => Ok(v),
        other => Err(format!("expected 16-bit samples, got {other:?}")),
    };
    let gray = |data: Vec<u8>| RawPix {
        width: w as i32,
        height: h as i32,
        channels: 1,
        data,
        xres: LEPT_DEFAULT_DPI,
        yres: LEPT_DEFAULT_DPI,
    };
    let rgba = |data: Vec<u8>| RawPix {
        width: w as i32,
        height: h as i32,
        channels: 4,
        data,
        xres: LEPT_DEFAULT_DPI,
        yres: LEPT_DEFAULT_DPI,
    };

    let check_len = |data: &[u8], want: usize, what: &str| {
        if data.len() < want {
            Err(format!("{what}: decoded {} bytes, need {want}", data.len()))
        } else {
            Ok(())
        }
    };

    match color {
        ColorType::Gray(bits @ (1 | 2 | 4)) => {
            let packed = u8s(data)?;
            let row_bytes = packed.len().checked_div(h).unwrap_or(0);
            Ok(gray(expand_subbits(&packed, w, h, bits, row_bytes)))
        }
        ColorType::Gray(8) => {
            let v = u8s(data)?;
            check_len(&v, w * h, "gray8")?;
            Ok(gray(v[..w * h].to_vec()))
        }
        ColorType::Gray(16) => {
            let v = u16s(data)?;
            check_len_u16(&v, w * h, "gray16")?;
            Ok(gray(v[..w * h].iter().map(|p| (p >> 8) as u8).collect()))
        }
        ColorType::RGB(8) => {
            let v = u8s(data)?;
            check_len(&v, w * h * 3, "rgb8")?;
            Ok(rgba(rgb_to_rgba(&v[..w * h * 3])))
        }
        ColorType::RGB(16) => {
            let v = u16s(data)?;
            check_len_u16(&v, w * h * 3, "rgb16")?;
            let bytes: Vec<u8> = v[..w * h * 3].iter().map(|p| (p >> 8) as u8).collect();
            Ok(rgba(rgb_to_rgba(&bytes)))
        }
        ColorType::RGBA(8) => {
            let v = u8s(data)?;
            check_len(&v, w * h * 4, "rgba8")?;
            Ok(rgba(v[..w * h * 4].to_vec()))
        }
        ColorType::RGBA(16) => {
            let v = u16s(data)?;
            check_len_u16(&v, w * h * 4, "rgba16")?;
            Ok(rgba(
                v[..w * h * 4].iter().map(|p| (p >> 8) as u8).collect(),
            ))
        }
        ColorType::GrayA(8) => {
            let v = u8s(data)?;
            check_len(&v, w * h * 2, "graya8")?;
            Ok(rgba(gray_alpha_to_rgba(&v[..w * h * 2])))
        }
        ColorType::Multiband {
            bit_depth: 8,
            num_samples: 2,
        } => {
            let v = u8s(data)?;
            check_len(&v, w * h * 2, "gray+alpha")?;
            Ok(rgba(gray_alpha_to_rgba(&v[..w * h * 2])))
        }
        ColorType::Multiband {
            bit_depth: 8,
            num_samples: 3,
        } => {
            let v = u8s(data)?;
            check_len(&v, w * h * 3, "3-band")?;
            Ok(rgba(rgb_to_rgba(&v[..w * h * 3])))
        }
        ColorType::CMYK(8) => {
            let v = u8s(data)?;
            check_len(&v, w * h * 4, "cmyk8")?;
            Ok(rgba(cmyk_to_rgba(&v[..w * h * 4], false)))
        }
        ColorType::CMYKA(8) => {
            let v = u8s(data)?;
            check_len(&v, w * h * 5, "cmyka8")?;
            Ok(rgba(cmyk_to_rgba(&v[..w * h * 5], true)))
        }
        ColorType::YCbCr(8) => {
            // The tiff crate expands YCbCr to RGB during decoding.
            let v = u8s(data)?;
            check_len(&v, w * h * 3, "ycbcr8")?;
            Ok(rgba(rgb_to_rgba(&v[..w * h * 3])))
        }
        other => Err(format!("unsupported TIFF colour type {other:?}")),
    }
}

fn check_len_u16(data: &[u16], want: usize, what: &str) -> Result<(), String> {
    if data.len() < want {
        Err(format!(
            "{what}: decoded {} samples, need {want}",
            data.len()
        ))
    } else {
        Ok(())
    }
}

/// Expand 1/2/4-bpp packed samples to 8-bit gray with leptonica's mapping.
/// `row_bytes` is the packed stride of the decoded buffer (`ceil(w*bits/8)`
/// for the `tiff` crate's Gray(n) output).
fn expand_subbits(data: &[u8], w: usize, h: usize, bits: u8, row_bytes: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    if row_bytes == 0 {
        return out;
    }
    for y in 0..h {
        let row = &data[y * row_bytes..((y + 1) * row_bytes).min(data.len())];
        for x in 0..w {
            let bit = x * bits as usize;
            let byte = row.get(bit / 8).copied().unwrap_or(0);
            let shift = 8 - bits as usize - (bit % 8);
            let q = (byte >> shift) & ((1u16 << bits) - 1) as u8;
            out[y * w + x] = match bits {
                1 => {
                    if q != 0 {
                        255
                    } else {
                        0
                    }
                }
                2 => [0, 85, 170, 255][q as usize],
                _ => q * 17, // 4-bpp: q << 4 | q
            };
        }
    }
    out
}

fn rgb_to_rgba(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 3 * 4);
    for px in data.chunks_exact(3) {
        out.extend_from_slice(&[px[0], px[1], px[2], 255]);
    }
    out
}

fn gray_alpha_to_rgba(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 * 4);
    for px in data.chunks_exact(2) {
        out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
    }
    out
}

/// libtiff `putRGBcontig8bitCMYKtile` (tif_getimage.c:1980).
fn cmyk_to_rgba(data: &[u8], alpha: bool) -> Vec<u8> {
    let stride = if alpha { 5 } else { 4 };
    let mut out = Vec::with_capacity(data.len() / stride * 4);
    for px in data.chunks_exact(stride) {
        let k = 255u16 - u16::from(px[3]);
        let r = (k * (255 - u16::from(px[0]))) / 255;
        let g = (k * (255 - u16::from(px[1]))) / 255;
        let b = (k * (255 - u16::from(px[2]))) / 255;
        let a = if alpha { px[4] } else { 255 };
        out.extend_from_slice(&[r as u8, g as u8, b as u8, a]);
    }
    out
}

/// leptonica's orientation tables (tiffio.c:190/205). `read_oriented` selects
/// the partial table used after `TIFFReadRGBAImageOriented`.
fn apply_orientation(pix: RawPix, orientation: usize, read_oriented: bool) -> RawPix {
    // (vflip, hflip, rotate) for orientation tags 1..=8.
    const FULL: [(bool, bool, i32); 8] = [
        (false, false, 0),
        (false, true, 0),
        (true, true, 0),
        (true, false, 0),
        (false, true, -1),
        (false, false, 1),
        (false, true, 1),
        (false, false, -1),
    ];
    const PARTIAL: [(bool, bool, i32); 8] = [
        (false, false, 0),
        (false, false, 0),
        (false, false, 0),
        (false, false, 0),
        (false, true, -1),
        (false, true, 1),
        (true, false, 1),
        (false, true, -1),
    ];
    let (vflip, hflip, rotate) = if read_oriented {
        PARTIAL[orientation - 1]
    } else {
        FULL[orientation - 1]
    };
    let mut p = pix;
    if vflip {
        p = flip_tb(&p);
    }
    if hflip {
        p = flip_lr(&p);
    }
    if rotate != 0 {
        p = rotate90(&p, rotate);
    }
    p
}

fn flip_lr(src: &RawPix) -> RawPix {
    let ch = src.channels;
    let mut data = vec![0u8; src.data.len()];
    for y in 0..src.height as usize {
        for x in 0..src.width as usize {
            let sx = (y * src.width as usize + x) * ch;
            let dx = (y * src.width as usize + (src.width as usize - 1 - x)) * ch;
            data[dx..dx + ch].copy_from_slice(&src.data[sx..sx + ch]);
        }
    }
    RawPix {
        data,
        ..src.clone()
    }
}

fn flip_tb(src: &RawPix) -> RawPix {
    let ch = src.channels;
    let row = src.width as usize * ch;
    let mut data = vec![0u8; src.data.len()];
    for y in 0..src.height as usize {
        let sy = y * row;
        let dy = (src.height as usize - 1 - y) * row;
        data[dy..dy + row].copy_from_slice(&src.data[sy..sy + row]);
    }
    RawPix {
        data,
        ..src.clone()
    }
}

/// `pixRotate90`: direction 1 = clockwise, -1 = counter-clockwise.
fn rotate90(src: &RawPix, direction: i32) -> RawPix {
    let ch = src.channels;
    let (w, h) = (src.width as usize, src.height as usize);
    let (nw, nh) = (h, w);
    let mut data = vec![0u8; src.data.len()];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = if direction > 0 {
                (h - 1 - y, x)
            } else {
                (y, w - 1 - x)
            };
            let si = (y * w + x) * ch;
            let di = (dy * nw + dx) * ch;
            data[di..di + ch].copy_from_slice(&src.data[si..si + ch]);
        }
    }
    RawPix {
        width: nw as i32,
        height: nh as i32,
        data,
        ..src.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/images")
            .join(name);
        std::fs::read(path).unwrap()
    }

    #[test]
    fn multipage_probe_has_three_pages() {
        let bytes = fixture("multipage-probe.tif");
        assert_eq!(page_count(&bytes).unwrap(), 3);
        let p0 = decode_page(&bytes, 0).unwrap();
        assert_eq!((p0.width, p0.height), (1100, 140));
        let p1 = decode_page(&bytes, 1).unwrap();
        assert_eq!((p1.width, p1.height), (1100, 500));
        assert_eq!(p1.channels, 1);
        let p2 = decode_page(&bytes, 2).unwrap();
        assert_eq!((p2.width, p2.height), (800, 620));
        assert_eq!(p2.channels, 4);
        assert_eq!((p2.xres, p2.yres), (96, 96));
        assert!(decode_page(&bytes, 3).is_err());
    }

    #[test]
    fn first_page_matches_the_image_crate_decoder() {
        let bytes = fixture("multipage-probe.tif");
        let tiff = decode_page(&bytes, 0).unwrap();
        let image = crate::api::Tesseract::decode_image(&bytes).unwrap();
        // The old path let `image` decode the first IFD; its pixels are the
        // same, but it read no TIFF resolution tags.
        assert_eq!(tiff.data, image.data);
        assert_eq!((tiff.width, tiff.height, tiff.channels), (1100, 140, 1));
        assert_eq!((tiff.xres, tiff.yres), (96, 96));
    }

    #[test]
    fn subbit_expansion_matches_leptonica_maps() {
        // 1 bpp: 0b1010_0000 -> 255 0 255 0 ...
        assert_eq!(expand_subbits(&[0xA0], 4, 1, 1, 1), vec![255, 0, 255, 0]);
        // 2 bpp: 0b00_01_10_11 -> 0 85 170 255
        assert_eq!(expand_subbits(&[0x1B], 4, 1, 2, 1), vec![0, 85, 170, 255]);
        // 4 bpp: nibbles 0x0, 0xF -> 0, 255
        assert_eq!(expand_subbits(&[0x0F], 2, 1, 4, 1), vec![0, 255]);
    }
}
