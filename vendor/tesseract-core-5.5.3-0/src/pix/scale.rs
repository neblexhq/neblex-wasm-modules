// Port of leptonica scale1.c pixScaleBinary (the 1-bpp path tesseract's
// ImageData::PreScale uses) and pixconv.c pixConvert1To8(NULL,pix,255,0).
//
// scaleBinaryLow is pure nearest-neighbour with half-pixel shift:
//   wd = (int)(scalex*ws + 0.5); hd = (int)(scaley*hs + 0.5)
//   wratio = (float)ws/wd; scol[j] = min((int)(wratio*j + 0.5), ws-1)
// (l_float32 — the ratios are computed in f32, reproduced here exactly).
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract/Leptonica, licensed under Apache-2.0.

use super::{PixBinary, PixGray};

/// `pixScaleBinary(pixs, scalex, scaley)` for 1-bpp images.
pub fn scale_binary(src: &PixBinary, scalex: f32, scaley: f32) -> PixBinary {
    let ws = src.width;
    let hs = src.height;
    let wd = (scalex * ws as f32 + 0.5) as i32;
    let hd = (scaley * hs as f32 + 0.5) as i32;
    let mut dst = PixBinary::new(wd, hd);
    let wratio = ws as f32 / wd.max(1) as f32;
    let hratio = hs as f32 / hd.max(1) as f32;
    let scol: Vec<i32> = (0..wd)
        .map(|j| ((wratio * j as f32 + 0.5) as i32).min(ws - 1))
        .collect();
    for i in 0..hd {
        let sy = ((hratio * i as f32 + 0.5) as i32).min(hs - 1);
        for j in 0..wd {
            if src.get(scol[j as usize], sy) == 1 {
                dst.set(j, i);
            }
        }
    }
    dst
}

/// `pixConvert1To8(NULL, pix, 255, 0)`: bit 1 (black) → 0, bit 0 (white) → 255.
pub fn convert_1_to_8(src: &PixBinary) -> PixGray {
    let mut g = PixGray::new(src.width, src.height);
    for y in 0..src.height {
        for x in 0..src.width {
            let idx = (y * src.width + x) as usize;
            g.data[idx] = if src.get(x, y) == 1 { 0 } else { 255 };
        }
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bin2x2() -> PixBinary {
        let mut p = PixBinary::new(2, 2);
        p.set(0, 0); // black at (0,0) and (1,1)
        p.set(1, 1);
        p
    }

    #[test]
    fn scale_up_2x_nearest_matches_smap_table() {
        let scaled = scale_binary(&bin2x2(), 2.0, 2.0);
        assert_eq!((scaled.width, scaled.height), (4, 4));
        // srow = [0,1,1,1], scol = [0,1,1,1]: row0 from src row 0
        assert_eq!(
            (
                scaled.get(0, 0),
                scaled.get(1, 0),
                scaled.get(2, 0),
                scaled.get(3, 0)
            ),
            (1, 0, 0, 0)
        );
        assert_eq!(
            (
                scaled.get(0, 1),
                scaled.get(1, 1),
                scaled.get(2, 1),
                scaled.get(3, 1)
            ),
            (0, 1, 1, 1)
        );
        assert_eq!(scaled.get(1, 3), 1); // repeats src row1 pattern
    }

    #[test]
    fn scale_down_f32_ratios() {
        let src = {
            let mut p = PixBinary::new(10, 10);
            for y in 0..10 {
                p.set(0, y); // left column black
            }
            p
        };
        let s = scale_binary(&src, 0.5, 0.5);
        assert_eq!((s.width, s.height), (5, 5));
        // wratio=2.0: scol[j]=min(2j+0.5→2j, 9) → 0,2,4,6,8 — col0 black only
        assert_eq!(s.get(0, 0), 1);
        assert_eq!(s.get(1, 0), 0);
        assert_eq!(s.get(4, 4), 0);
    }

    #[test]
    fn convert_bit_polarity() {
        let g = convert_1_to_8(&bin2x2());
        assert_eq!(&g.data, &[0, 255, 255, 0]);
    }
}

/// `pixScaleAreaMap(pix, scalex, scaley)` for 8-bpp images — the path leptonica
/// takes for the line images tesseract rescales, because the factor is well below
/// 0.7 (`pixScale`, scale1.c:452-465). Each destination pixel averages the source
/// pixels its footprint covers, in 16x16 sub-pixel units (`scaleGrayAreaMapLow`,
/// scale1.c:3729).
pub fn scale_gray_area_map(src: &PixGray, scalex: f32, scaley: f32) -> PixGray {
    let (ws, hs) = (src.width, src.height);
    let wd = (scalex * ws as f32 + 0.5) as i32;
    let hd = (scaley * hs as f32 + 0.5) as i32;
    let mut dst = PixGray::new(wd.max(1), hd.max(1));
    dst.xres = src.xres;
    dst.yres = src.yres;
    // The destination coordinate is scaled by 16 to carry the sub-pixel fraction,
    // exactly as the C++ does with its l_float32 factors.
    let scx = 16.0f32 * ws as f32 / wd.max(1) as f32;
    let scy = 16.0f32 * hs as f32 / hd.max(1) as f32;
    let (wm2, hm2) = (ws - 2, hs - 2);
    let at = |x: i32, y: i32| -> i32 { i32::from(src.data[(y * ws + x) as usize]) };
    for i in 0..hd {
        // The C++ writes `yu = (l_int32)(scy * i)` and `yl = (l_int32)(scy * (i + 1.0))`:
        // the integer promotes to float in the first, while the `1.0` literal makes
        // the second a double expression. The two differ by a sub-pixel at some
        // boundaries, so both are mirrored here rather than normalised to one width.
        let yu = (scy * i as f32) as i32;
        let yl = (f64::from(scy) * (i as f64 + 1.0)) as i32;
        let (yup, yuf) = (yu >> 4, yu & 0x0f);
        let (ylp, ylf) = (yl >> 4, yl & 0x0f);
        let dely = ylp - yup;
        for j in 0..wd {
            let xu = (scx * j as f32) as i32;
            let xl = (f64::from(scx) * (j as f64 + 1.0)) as i32;
            let (xup, xuf) = (xu >> 4, xu & 0x0f);
            let (xlp, xlf) = (xl >> 4, xl & 0x0f);
            let delx = xlp - xup;
            // Near an edge the C++ takes the source pixel alone.
            if xlp > wm2 || ylp > hm2 {
                dst.data[(i * wd + j) as usize] = at(xup, yup) as u8;
                continue;
            }
            // The area varies with the quantisation, so it is summed rather than
            // assumed constant.
            let area = ((16 - xuf) + 16 * (delx - 1) + xlf) * ((16 - yuf) + 16 * (dely - 1) + ylf);
            let mut v = (16 - xuf) * (16 - yuf) * at(xup, yup)
                + xlf * (16 - yuf) * at(xlp, yup)
                + (16 - xuf) * ylf * at(xup, ylp)
                + xlf * ylf * at(xlp, ylp);
            for k in 1..dely {
                for m in 1..delx {
                    v += 256 * at(xup + m, yup + k);
                }
            }
            for k in 1..dely {
                v += (16 - xuf) * 16 * at(xup, yup + k);
                v += xlf * 16 * at(xlp, yup + k);
            }
            for m in 1..delx {
                v += 16 * (16 - yuf) * at(xup + m, yup);
                v += 16 * ylf * at(xup + m, ylp);
            }
            dst.data[(i * wd + j) as usize] = ((v + 128) / area) as u8;
        }
    }
    dst
}

#[cfg(test)]
mod gray_area_map_tests {
    use super::*;

    #[test]
    fn area_map_averages_a_block_down_to_one_pixel() {
        // A 4x4 block of 100s scaled by 0.25 lands on one pixel of 100.
        let mut src = PixGray::new(4, 4);
        for v in src.data.iter_mut() {
            *v = 100;
        }
        let dst = scale_gray_area_map(&src, 0.25, 0.25);
        assert_eq!((dst.width, dst.height), (1, 1));
        assert_eq!(dst.data[0], 100);
    }

    #[test]
    fn area_map_keeps_a_uniform_image_uniform() {
        let mut src = PixGray::new(40, 24);
        for v in src.data.iter_mut() {
            *v = 200;
        }
        let dst = scale_gray_area_map(&src, 0.1, 0.1);
        assert_eq!((dst.width, dst.height), (4, 2));
        assert!(dst.data.iter().all(|&v| v == 200), "{:?}", dst.data);
    }
}

/// `pixScaleAreaMap(pix, scalex, scaley)` for 32-bpp images — the path leptonica
/// takes for the colour line image tesseract rescales (`scaleColorAreaMapLow`,
/// scale1.c:3462). Same 16x16 sub-pixel footprint as the gray version, applied to
/// each channel; the result stays RGB.
pub fn scale_rgb_area_map(
    src: &[u8],
    ws: i32,
    hs: i32,
    scalex: f32,
    scaley: f32,
) -> (Vec<u8>, i32, i32) {
    let wd = (scalex * ws as f32 + 0.5) as i32;
    let hd = (scaley * hs as f32 + 0.5) as i32;
    let (wd, hd) = (wd.max(1), hd.max(1));
    let scx = 16.0f32 * ws as f32 / wd as f32;
    let scy = 16.0f32 * hs as f32 / hd as f32;
    let (wm2, hm2) = (ws - 2, hs - 2);
    let at = |x: i32, y: i32, c: usize| -> i32 { i32::from(src[((y * ws + x) as usize) * 3 + c]) };
    let mut dst = vec![0u8; (wd * hd * 3) as usize];
    for i in 0..hd {
        // Same float/double asymmetry as the gray path: see scale_gray_area_map.
        let yu = (scy * i as f32) as i32;
        let yl = (f64::from(scy) * (i as f64 + 1.0)) as i32;
        let (yup, yuf) = (yu >> 4, yu & 0x0f);
        let (ylp, ylf) = (yl >> 4, yl & 0x0f);
        let dely = ylp - yup;
        for j in 0..wd {
            let xu = (scx * j as f32) as i32;
            let xl = (f64::from(scx) * (j as f64 + 1.0)) as i32;
            let (xup, xuf) = (xu >> 4, xu & 0x0f);
            let (xlp, xlf) = (xl >> 4, xl & 0x0f);
            let delx = xlp - xup;
            if xlp > wm2 || ylp > hm2 {
                for c in 0..3 {
                    dst[((i * wd + j) as usize) * 3 + c] = at(xup, yup, c) as u8;
                }
                continue;
            }
            let area = ((16 - xuf) + 16 * (delx - 1) + xlf) * ((16 - yuf) + 16 * (dely - 1) + ylf);
            for c in 0..3 {
                let mut v = (16 - xuf) * (16 - yuf) * at(xup, yup, c)
                    + xlf * (16 - yuf) * at(xlp, yup, c)
                    + (16 - xuf) * ylf * at(xup, ylp, c)
                    + xlf * ylf * at(xlp, ylp, c);
                for k in 1..dely {
                    for m in 1..delx {
                        v += 256 * at(xup + m, yup + k, c);
                    }
                }
                for k in 1..dely {
                    v += (16 - xuf) * 16 * at(xup, yup + k, c);
                    v += xlf * 16 * at(xlp, yup + k, c);
                }
                for m in 1..delx {
                    v += 16 * (16 - yuf) * at(xup + m, yup, c);
                    v += 16 * ylf * at(xup + m, ylp, c);
                }
                dst[((i * wd + j) as usize) * 3 + c] = ((v + 128) / area) as u8;
            }
        }
    }
    (dst, wd, hd)
}

/// `pixScaleColorLI` (scale1.c:546) general case — `scaleColorLILow`
/// (scale1.c:2238): bilinear interpolation over 16x16 sub-pixels, with the
/// neighbour pixel repeated at the right and bottom edges and `+128 >> 8`
/// rounding per channel. The C++ packs the three channel sums into one word;
/// the arithmetic per channel is the same.
pub fn scale_rgb_li(src: &[u8], ws: i32, hs: i32, scalex: f32, scaley: f32) -> (Vec<u8>, i32, i32) {
    let wd = ((scalex * ws as f32 + 0.5) as i32).max(1);
    let hd = ((scaley * hs as f32 + 0.5) as i32).max(1);
    let scx = 16.0f32 * ws as f32 / wd as f32;
    let scy = 16.0f32 * hs as f32 / hd as f32;
    let (wm2, hm2) = (ws - 2, hs - 2);
    let at = |x: i32, y: i32, c: usize| -> i32 { i32::from(src[((y * ws + x) as usize) * 3 + c]) };
    let mut dst = vec![0u8; (wd * hd * 3) as usize];
    for i in 0..hd {
        let ypm = (scy * i as f32) as i32;
        let (yp, yf) = (ypm >> 4, ypm & 0x0f);
        for j in 0..wd {
            let xpm = (scx * j as f32) as i32;
            let (xp, xf) = (xpm >> 4, xpm & 0x0f);
            // pixels2 sits right of p1, pixels3 below it, pixels4 diagonal —
            // each clamped to a neighbour that exists at the edges, with the
            // C++'s exact branch conditions (`yp > hm2 && xp <= wm2` is the
            // bottom edge, `xp > wm2 && yp <= hm2` the right edge, and the
            // corner collapses everything onto p1).
            let (p2, p3, p4) = if xp > wm2 || yp > hm2 {
                if yp > hm2 && xp <= wm2 {
                    // Near the bottom: p3 and p4 collapse onto the last row.
                    ((xp + 1, yp), (xp, yp), (xp + 1, yp))
                } else if xp > wm2 && yp <= hm2 {
                    // Near the right: p2 and p4 collapse onto the last column.
                    ((xp, yp), (xp, yp + 1), (xp, yp + 1))
                } else {
                    // The corner: everything is p1.
                    ((xp, yp), (xp, yp), (xp, yp))
                }
            } else {
                ((xp + 1, yp), (xp, yp + 1), (xp + 1, yp + 1))
            };
            let area00 = (16 - xf) * (16 - yf);
            let area10 = xf * (16 - yf);
            let area01 = (16 - xf) * yf;
            let area11 = xf * yf;
            for c in 0..3 {
                let v = area00 * at(xp, yp, c)
                    + area10 * at(p2.0, p2.1, c)
                    + area01 * at(p3.0, p3.1, c)
                    + area11 * at(p4.0, p4.1, c);
                dst[((i * wd + j) as usize) * 3 + c] = ((v + 128) >> 8) as u8;
            }
        }
    }
    (dst, wd, hd)
}

/// `pixUnsharpMaskingGray2D` (enhance.c:1390) for halfwidth 1 and 2: the
/// low-pass runs separably — horizontal sums into a line store, then the
/// vertical sum of those over 25 (49) entries — and the sharpened pixel is
/// `I + fract * (I - L)`, rounded by +0.5 and clamped. The border pixels copy
/// through, so the destination starts as a copy of the source.
pub fn unsharp_gray_2d(src: &[u8], w: i32, h: i32, halfwidth: i32, fract: f32) -> Vec<u8> {
    let mut dst = src.to_vec();
    let hw = halfwidth;
    let side = 2 * hw + 1;
    // Horizontal low-pass sums (raw sums; the norm folds in at the end).
    let mut sums = vec![0.0f32; (w * h) as usize];
    for y in 0..h {
        for x in hw..(w - hw) {
            let mut s = 0.0f32;
            for dx in -hw..=hw {
                s += f32::from(src[(y * w + x + dx) as usize]);
            }
            sums[(y * w + x) as usize] = s;
        }
    }
    let norm = 1.0f32 / (side * side) as f32;
    for y in hw..(h - hw) {
        for x in hw..(w - hw) {
            let mut s = 0.0f32;
            for dy in -hw..=hw {
                s += sums[((y + dy) * w + x) as usize];
            }
            let low = norm * s;
            let i = f32::from(src[(y * w + x) as usize]);
            let ival = (i + fract * (i - low) + 0.5) as i32;
            dst[(y * w + x) as usize] = ival.clamp(0, 255) as u8;
        }
    }
    dst
}

/// `pixUnsharpMasking` (enhance.c:979) on 32-bpp data for the fast halfwidths
/// (1 and 2): the same 2D gray unsharp run per channel over the interleaved
/// buffer.
fn unsharp_rgb(src: &[u8], w: i32, h: i32, halfwidth: i32, fract: f32) -> Vec<u8> {
    let mut dst = src.to_vec();
    for c in 0..3 {
        let mut plane = vec![0u8; (w * h) as usize];
        for (p, chunk) in plane.iter_mut().zip(src.chunks_exact(3)) {
            *p = chunk[c];
        }
        let plane = unsharp_gray_2d(&plane, w, h, halfwidth, fract);
        for (chunk, &p) in dst.chunks_exact_mut(3).zip(plane.iter()) {
            chunk[c] = p;
        }
    }
    dst
}

/// `scaleAreaMapLow2` (scale1.c:161) on 32-bpp data: the 2x reduction averages
/// each destination pixel from its four source pixels with a `>> 2`, the
/// special case `pixScaleAreaMap` dispatches 0.5 to (scale1.c:1939).
fn scale_rgb_area_map_2(src: &[u8], ws: i32, hs: i32) -> (Vec<u8>, i32, i32) {
    let (wd, hd) = (ws / 2, hs / 2);
    let mut dst = vec![0u8; (wd * hd * 3) as usize];
    for i in 0..hd {
        for j in 0..wd {
            for c in 0..3 {
                let v = i32::from(src[((2 * i * ws + 2 * j) * 3 + c) as usize])
                    + i32::from(src[((2 * i * ws + 2 * j + 1) * 3 + c) as usize])
                    + i32::from(src[((((2 * i + 1) * ws) + 2 * j) * 3 + c) as usize])
                    + i32::from(src[((((2 * i + 1) * ws) + 2 * j + 1) * 3 + c) as usize]);
                dst[((i * wd + j) * 3 + c) as usize] = (v >> 2) as u8;
            }
        }
    }
    (dst, wd, hd)
}

/// `pixScale` (scale1.c:254) → `pixScaleGeneral` (scale1.c:411) for 32-bpp
/// images. The special cases come first, as the C++'s do: 1.0 is a plain copy
/// (scale1.c:433) and the area-map branch dispatches 0.5, 0.25, 0.125 and
/// 0.0625 to chained 2x averagers (scale1.c:1939-1956) before the general
/// area map. Below 0.7 the sharpening is the 0.2/1 unsharp above 0.2 — which
/// the far-below line factors of the raw-line path never reach. From 0.7 to
/// 1.4 it is linear interpolation followed by the 0.4/2 unsharp; at 1.4 and
/// above `pixScaleGeneral` keeps the plain interpolation (scale1.c:467).
pub fn pix_scale_rgb(
    src: &[u8],
    ws: i32,
    hs: i32,
    scalex: f32,
    scaley: f32,
) -> (Vec<u8>, i32, i32) {
    // scalex == 1.0 && scaley == 1.0: pixCopy, no sharpening.
    if scalex == 1.0 && scaley == 1.0 {
        return (src.to_vec(), ws, hs);
    }
    let maxscale = scalex.max(scaley);
    if maxscale < 0.7 {
        let (d, w, h) = if scalex == 0.5 && scaley == 0.5 {
            scale_rgb_area_map_2(src, ws, hs)
        } else if scalex == 0.25 && scaley == 0.25 {
            let (a, w1, h1) = scale_rgb_area_map_2(src, ws, hs);
            scale_rgb_area_map_2(&a, w1, h1)
        } else if scalex == 0.125 && scaley == 0.125 {
            let (a, w1, h1) = scale_rgb_area_map_2(src, ws, hs);
            let (b, w2, h2) = scale_rgb_area_map_2(&a, w1, h1);
            scale_rgb_area_map_2(&b, w2, h2)
        } else if scalex == 0.0625 && scaley == 0.0625 {
            let (a, w1, h1) = scale_rgb_area_map_2(src, ws, hs);
            let (b, w2, h2) = scale_rgb_area_map_2(&a, w1, h1);
            let (c, w3, h3) = scale_rgb_area_map_2(&b, w2, h2);
            scale_rgb_area_map_2(&c, w3, h3)
        } else {
            scale_rgb_area_map(src, ws, hs, scalex, scaley)
        };
        if maxscale > 0.2 {
            return (unsharp_rgb(&d, w, h, 1, 0.2), w, h);
        }
        (d, w, h)
    } else {
        let (d, w, h) = scale_rgb_li(src, ws, hs, scalex, scaley);
        // `pixScaleGeneral` (scale1.c:467) only sharpens when
        // `maxscale < 1.4`; above that the linear interpolation is used as-is.
        if maxscale < 1.4 {
            (unsharp_rgb(&d, w, h, 2, 0.4), w, h)
        } else {
            (d, w, h)
        }
    }
}

#[cfg(test)]
mod sharpening_gate_tests {
    use super::*;

    /// A checkerboard makes the unsharp pass change pixels, so the test can
    /// tell "sharpened" from "left as linear interpolation".
    fn checker(w: i32, h: i32) -> Vec<u8> {
        let mut v = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let p = if (x + y) % 2 == 0 { 20 } else { 235 };
                let i = ((y * w + x) * 3) as usize;
                v[i] = p;
                v[i + 1] = p;
                v[i + 2] = p;
            }
        }
        v
    }

    /// `pixScaleGeneral` (scale1.c:467) only applies the 0.4/2 unsharp while
    /// `maxscale < 1.4`; at 1.4 and above the linear interpolation stands.
    #[test]
    fn linear_scaling_stops_sharpening_at_1_4() {
        let src = checker(5, 5);
        // 1.6 is above the gate: the result is exactly the plain LI output.
        let (li, _, _) = scale_rgb_li(&src, 5, 5, 1.6, 1.6);
        let (out, _, _) = pix_scale_rgb(&src, 5, 5, 1.6, 1.6);
        assert_eq!(out, li, "1.6 must not be sharpened");
        // The gate is `< 1.4`, so the boundary itself is unsharpened.
        let (li, _, _) = scale_rgb_li(&src, 5, 5, 1.4, 1.4);
        let (out, _, _) = pix_scale_rgb(&src, 5, 5, 1.4, 1.4);
        assert_eq!(out, li, "1.4 is the unsharpened boundary");
        // Below it the 0.4/2 unsharp still runs and changes the pixels.
        let (li, _, _) = scale_rgb_li(&src, 5, 5, 1.3, 1.3);
        let (out, _, _) = pix_scale_rgb(&src, 5, 5, 1.3, 1.3);
        assert_ne!(out, li, "1.3 must still be sharpened");
    }
}
