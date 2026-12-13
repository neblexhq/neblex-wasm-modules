// Port of ccmain/thresholder.{h,cpp} + ccstruct/otsuthr.cpp, and the two
// tiled leptonica methods behind non-default `thresholding_method` values.
//
// `thresholding_method = 0` (Otsu, the default): baseapi calls
// `ImageThresholder::ThresholdToPix`, which runs the GLOBAL Otsu over the
// rectangle per channel (`OtsuThreshold`) then applies it pixel-wise
// (`ThresholdRectToPix`).
//
// `thresholding_method = 1` (LeptonicaOtsu): `pixOtsuAdaptiveThreshold` over
// the gray rectangle, with `numaSplitDistribution`'s histogram-minimum
// search and an optional box smoothing of the per-tile threshold array.
//
// `thresholding_method = 2` (Sauvola): `pixSauvolaBinarizeTiled`, i.e. tiled
// local mean/variance with `t = m * (1 - k * (1 - s / 128))` and mirrored
// tile borders.
//
// Double arithmetic mirrors C++ promotion order exactly (OtsuStats'
// inter-class variance is a strict-greater tie-break, so order matters).
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::pix::binary::PixBinary;
use crate::pix::gray::PixGray;
use crate::pix::raw::RawPix;

const K_HISTOGRAM_SIZE: usize = 256;

/// `OtsuThreshold` (otsuthr.cpp): global Otsu over the rect, per channel.
/// Returns (thresholds, hi_values) — `hi_values[ch]` = -1 when the channel
/// was rejected; num_channels is src.channels.
pub fn otsu_threshold(
    src: &RawPix,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> (Vec<i32>, Vec<i32>) {
    let num_channels = src.num_channels();
    let mut thresholds = vec![-1i32; num_channels];
    let mut hi_values = vec![-1i32; num_channels];
    let mut best_hi_value = 1i32;
    let mut best_hi_index = 0usize;
    let mut any_good_hivalue = false;
    let mut best_hi_dist = 0.0f64;

    for ch in 0..num_channels {
        let mut histogram = [0i32; K_HISTOGRAM_SIZE];
        histogram_rect(src, ch, left, top, width, height, &mut histogram);
        // C++ OtsuStats returns best_t and fills H/best_omega_0 in one pass.
        let (best_t, h, best_omega_0) = otsu_stats_all(&histogram);
        if best_omega_0 == 0 || best_omega_0 == h {
            continue;
        }
        let hi_value = (best_omega_0 as f64) < (h as f64) * 0.5;
        thresholds[ch] = best_t;
        if (best_omega_0 as f64) > (h as f64) * 0.75 {
            any_good_hivalue = true;
            hi_values[ch] = 0;
        } else if (best_omega_0 as f64) < (h as f64) * 0.25 {
            any_good_hivalue = true;
            hi_values[ch] = 1;
        } else {
            let hi_dist = if hi_value {
                (h - best_omega_0) as f64
            } else {
                best_omega_0 as f64
            };
            if hi_dist > best_hi_dist {
                best_hi_dist = hi_dist;
                best_hi_value = hi_value as i32;
                best_hi_index = ch;
            }
        }
    }
    if !any_good_hivalue {
        hi_values[best_hi_index] = best_hi_value;
    }
    (thresholds, hi_values)
}

/// `HistogramRect`: count channel bytes over the rect.
fn histogram_rect(
    src: &RawPix,
    channel: usize,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    histogram: &mut [i32; K_HISTOGRAM_SIZE],
) {
    histogram.fill(0);
    let channel = channel.clamp(0, src.num_channels() - 1);
    let bottom = top + height;
    for y in top..bottom {
        for x in 0..width {
            let pixel = src.byte(x + left, y, channel);
            histogram[pixel as usize] += 1;
        }
    }
}

/// `OtsuStats` — returns (best_t, H, best_omega_0); best_t = -1 when no
/// valid split exists (empty or degenerate histogram), mirroring C++.
/// (The C++ function returns best_t and fills H/omega0 out-params.)
pub fn otsu_stats_all(histogram: &[i32; K_HISTOGRAM_SIZE]) -> (i32, i32, i32) {
    let mut h = 0i32;
    let mut mu_t_total = 0.0f64;
    for (i, &cnt) in histogram.iter().enumerate() {
        h += cnt;
        mu_t_total += (i as f64) * (cnt as f64);
    }

    let mut best_t = -1i32;
    let mut best_omega_0 = 0i32;
    let mut best_sig_sq_b = 0.0f64;
    let mut omega_0 = 0i32;
    let mut mu_t = 0.0f64;
    for t in 0..(K_HISTOGRAM_SIZE - 1) as i32 {
        omega_0 += histogram[t as usize];
        mu_t += (t as f64) * (histogram[t as usize] as f64);
        if omega_0 == 0 {
            continue;
        }
        let omega_1 = h - omega_0;
        if omega_1 == 0 {
            break;
        }
        let mu_0 = mu_t / (omega_0 as f64);
        let mu_1 = (mu_t_total - mu_t) / (omega_1 as f64);
        let mut sig_sq_b = mu_1 - mu_0;
        sig_sq_b *= sig_sq_b * (omega_0 as f64) * (omega_1 as f64);
        if best_t < 0 || sig_sq_b > best_sig_sq_b {
            best_sig_sq_b = sig_sq_b;
            best_t = t;
            best_omega_0 = omega_0;
        }
    }
    (best_t, h, best_omega_0)
}

/// `OtsuStats` public slice (H_out, omega0_out + return).
#[allow(dead_code)]
pub fn otsu_stats(histogram: &[i32; K_HISTOGRAM_SIZE]) -> (i32, i32) {
    let (_, h, omega0) = otsu_stats_all(histogram);
    (h, omega0)
}

/// `ThresholdRectToPix`: apply per-channel thresholds to a rect → 1-bpp
/// (ink = bit set), same bit layout as `PixBinary`.
#[allow(clippy::too_many_arguments)]
pub fn threshold_rect_to_pix(
    src: &RawPix,
    num_channels: usize,
    thresholds: &[i32],
    hi_values: &[i32],
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> PixBinary {
    let mut pix = PixBinary::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let mut white_result = true;
            for ch in 0..num_channels {
                let pixel = src.byte(x + left, y + top, ch);
                if hi_values[ch] >= 0 && (pixel > thresholds[ch]) == (hi_values[ch] == 0) {
                    white_result = false;
                    break;
                }
            }
            if !white_result {
                pix.set(x, y);
            }
        }
    }
    pix.clear_unused_bits();
    pix
}

/// `ImageThresholder::GetPixRectGrey` — 8-bit gray of the rect (may clone).
pub fn get_pix_rect_grey(src: &RawPix, left: i32, top: i32, width: i32, height: i32) -> PixGray {
    src.clip(left, top, width, height).to_gray()
}

/// `ImageThresholder::OtsuThresholdRectToPix` for the full image — returns
/// the 1-bpp thresholded image (ink set). This is the default-Pipeline
/// (`thresholding_method=Otsu`) binarization.
pub fn threshold_to_pix(src: &RawPix) -> PixBinary {
    let (thresholds, hi_values) = otsu_threshold(src, 0, 0, src.width, src.height);
    threshold_rect_to_pix(
        src,
        src.num_channels(),
        &thresholds,
        &hi_values,
        0,
        0,
        src.width,
        src.height,
    )
}

// ---- `thresholding_method` 1/2: tiled leptonica paths ---------------------

/// `ThresholdMethod` — the values of the `thresholding_method` parameter
/// (thresholder.h:30). Any unknown value falls back to global Otsu, which is
/// how the C++ `switch` default behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThresholdMethod {
    /// 0: global Otsu over the whole image (the default).
    Otsu,
    /// 1: leptonica's tiled Otsu (`pixOtsuAdaptiveThreshold`).
    LeptonicaOtsu,
    /// 2: tiled Sauvola (`pixSauvolaBinarizeTiled`).
    Sauvola,
}

impl ThresholdMethod {
    /// Parse a `thresholding_method` value; unknown values fall back to
    /// global Otsu, the C++ `switch` default.
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::LeptonicaOtsu,
            2 => Self::Sauvola,
            _ => Self::Otsu,
        }
    }
}

/// The non-default thresholding parameters, read from the parameter
/// registry. The three size factors are multiplied by the image resolution at
/// threshold time (`thresholder.cpp:210-256`), so the struct stores factors,
/// not pixels.
#[derive(Clone, Copy, Debug)]
pub struct ThresholdParams {
    /// Which binarization runs (`thresholding_method`).
    pub method: ThresholdMethod,
    /// `thresholding_tile_size` — tile edge as a factor of the resolution.
    pub tile_size: f64,
    /// `thresholding_smooth_kernel_size` — smoothing kernel factor
    /// (0 = no smoothing).
    pub smooth_kernel_size: f64,
    /// `thresholding_score_fraction` — leptonica Otsu score fraction.
    pub score_fraction: f64,
    /// `thresholding_window_size` — Sauvola window factor.
    pub window_size: f64,
    /// `thresholding_kfactor` — Sauvola k factor.
    pub kfactor: f64,
}

impl Default for ThresholdParams {
    fn default() -> Self {
        ThresholdParams {
            method: ThresholdMethod::Otsu,
            tile_size: 0.33,
            smooth_kernel_size: 0.0,
            score_fraction: 0.1,
            window_size: 0.33,
            kfactor: 0.34,
        }
    }
}

/// `ImageThresholder::ThresholdRectToPix` dispatch for the selected method.
/// `yres` is the thresholder's source resolution.
pub fn threshold_to_pix_with(src: &RawPix, params: &ThresholdParams, yres: i32) -> PixBinary {
    match params.method {
        ThresholdMethod::Otsu => threshold_to_pix(src),
        ThresholdMethod::LeptonicaOtsu => leptonica_otsu_to_pix(src, params, yres),
        ThresholdMethod::Sauvola => sauvola_to_pix(src, params, yres),
    }
}

/// `pixOtsuAdaptiveThreshold` (leptonica binarize.c:157) on the gray page.
fn leptonica_otsu_to_pix(src: &RawPix, params: &ThresholdParams, yres: i32) -> PixBinary {
    let gray = src.to_gray();
    let (w, h) = (gray.width, gray.height);
    if w <= 0 || h <= 0 {
        return PixBinary::new(w.max(0), h.max(0));
    }
    let tile_size = ((params.tile_size * yres as f64) as i32).max(16);
    let smooth_size = (params.smooth_kernel_size.max(0.0) * yres as f64) as i32;
    let half_smooth = smooth_size / 2;
    let score = params.score_fraction as f32;

    let nx = (w / tile_size).max(1);
    let ny = (h / tile_size).max(1);
    let smooth_x = half_smooth.min((nx - 1) / 2);
    let smooth_y = half_smooth.min((ny - 1) / 2);

    let (tw, th) = (w / nx, h / ny);
    let mut thresholds = vec![0u8; (nx * ny) as usize];
    for i in 0..ny {
        for j in 0..nx {
            let (left, top, twidth, theight) = tile_rect(w, h, nx, ny, tw, th, j, i);
            let hist = gray_histogram(&gray, left, top, twidth, theight);
            thresholds[(i * nx + j) as usize] = split_distribution_threshold(&hist, score) as u8;
        }
    }

    let thresh_pix = if smooth_x > 0 || smooth_y > 0 {
        let mut src_th = PixGray::new(nx, ny);
        src_th.data.copy_from_slice(&thresholds);
        blockconv_gray(&src_th, smooth_x, smooth_y)
    } else {
        let mut src_th = PixGray::new(nx, ny);
        src_th.data.copy_from_slice(&thresholds);
        src_th
    };

    let mut out = PixBinary::new(w, h);
    for i in 0..ny {
        for j in 0..nx {
            let (left, top, twidth, theight) = tile_rect(w, h, nx, ny, tw, th, j, i);
            let thresh = thresh_pix.data[(i * nx + j) as usize] as i32;
            for y in top..top + theight {
                for x in left..left + twidth {
                    if (gray.data[(y * w + x) as usize] as i32) < thresh {
                        out.set(x, y);
                    }
                }
            }
        }
    }
    out.clear_unused_bits();
    out
}

/// The base rectangle of tile `(i, j)` for `pixTilingCreate(..., nx, ny, 0,
/// 0)`: all tiles but the last share `w/nx` (`h/ny`), the last absorbs the
/// remainder. With zero overlap `pixTilingGetTile` returns exactly this rect.
#[allow(clippy::too_many_arguments)]
fn tile_rect(
    w: i32,
    h: i32,
    nx: i32,
    ny: i32,
    tw: i32,
    th: i32,
    j: i32,
    i: i32,
) -> (i32, i32, i32, i32) {
    let left = j * tw;
    let top = i * th;
    let width = if nx == 1 {
        w
    } else if j == nx - 1 {
        w - tw * (nx - 1)
    } else {
        tw
    };
    let height = if ny == 1 {
        h
    } else if i == ny - 1 {
        h - th * (ny - 1)
    } else {
        th
    };
    (left, top, width, height)
}

/// `HistogramRect` over a gray tile: 256 bins of `u8` values.
fn gray_histogram(gray: &PixGray, left: i32, top: i32, width: i32, height: i32) -> [i32; 256] {
    let mut hist = [0i32; 256];
    for y in top..top + height {
        for x in left..left + width {
            hist[gray.data[(y * gray.width + x) as usize] as usize] += 1;
        }
    }
    hist
}

/// `numaSplitDistribution` (leptonica numafunc2.c:1974) over a 256-bin
/// histogram, all arithmetic in `f32` like the `NUMA`/`l_float32` source.
fn split_distribution_threshold(hist: &[i32; 256], scorefract: f32) -> i32 {
    let n = 256usize;
    let mut sum = 0.0f32;
    for &v in hist.iter() {
        sum += v as f32;
    }
    if sum <= 0.0 {
        return 1;
    }
    let norm = 4.0f32 / ((n as f32 - 1.0) * (n as f32 - 1.0));
    let mut moment = 0.0f32;
    for (i, &v) in hist.iter().enumerate() {
        moment += i as f32 * v as f32;
    }
    let mut ave2prev = moment / sum;
    let mut ave1prev = 0.0f32;
    let mut num1prev = 0.0f32;
    let mut num2prev = sum;
    let mut maxindex = n / 2;
    let mut maxscore = 0.0f32;
    let mut scores = vec![0.0f32; n];
    for i in 0..n {
        let val = hist[i] as f32;
        let num1 = num1prev + val;
        let ave1 = if num1 == 0.0 {
            ave1prev
        } else {
            (num1prev * ave1prev + i as f32 * val) / num1
        };
        let num2 = num2prev - val;
        let ave2 = if num2 == 0.0 {
            ave2prev
        } else {
            (num2prev * ave2prev - i as f32 * val) / num2
        };
        let fract1 = num1 / sum;
        let diff = ave2 - ave1;
        let score = norm * (fract1 * (1.0 - fract1)) * diff * diff;
        scores[i] = score;
        if score > maxscore {
            maxscore = score;
            maxindex = i;
        }
        num1prev = num1;
        num2prev = num2;
        ave1prev = ave1;
        ave2prev = ave2;
    }

    let minscore = (1.0f32 - scorefract) * maxscore;
    let mut i = maxindex as i32 - 1;
    while i >= 0 {
        if scores[i as usize] < minscore {
            break;
        }
        i -= 1;
    }
    let minrange = (i + 1) as usize;
    let mut i = maxindex as i32 + 1;
    while (i as usize) < n {
        if scores[i as usize] < minscore {
            break;
        }
        i += 1;
    }
    let maxrange = if i as usize >= n {
        n - 1
    } else {
        (i - 1) as usize
    };

    let mut minval = hist[minrange];
    let mut bestsplit = minrange;
    for (k, &count) in hist
        .iter()
        .enumerate()
        .take(maxrange + 1)
        .skip(minrange + 1)
    {
        if count < minval {
            minval = count;
            bestsplit = k;
        }
    }
    ((bestsplit + 1) as i32).min(255)
}

/// `pixBlockconvGray` + `blockconvLow` (leptonica convolve.c) for an 8-bpp
/// threshold array: normalized box sum with leptonica's boundary
/// re-normalization.
fn blockconv_gray(src: &PixGray, wc: i32, hc: i32) -> PixGray {
    let (w, h) = (src.width, src.height);
    let mut wc = wc;
    let mut hc = hc;
    if wc <= 0 || hc <= 0 {
        return src.clone();
    }
    if w < 2 * wc + 1 || h < 2 * hc + 1 {
        wc = wc.min((w - 1) / 2);
        hc = hc.min((h - 1) / 2);
    }
    if wc == 0 || hc == 0 {
        return src.clone();
    }

    // Accumulator a(i,j) = v(i,j) + a(i-1,j) + a(i,j-1) - a(i-1,j-1).
    let mut acc = vec![0i64; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let v = src.data[(y * w + x) as usize] as i64;
            let up = if y > 0 {
                acc[((y - 1) * w + x) as usize]
            } else {
                0
            };
            let left = if x > 0 {
                acc[(y * w + x - 1) as usize]
            } else {
                0
            };
            let diag = if y > 0 && x > 0 {
                acc[((y - 1) * w + x - 1) as usize]
            } else {
                0
            };
            acc[(y * w + x) as usize] = v + up + left - diag;
        }
    }

    let fwc = (2 * wc + 1) as f32;
    let fhc = (2 * hc + 1) as f32;
    let norm = 1.0f32 / (fwc * fhc);
    let wmwc = w - wc;
    let hmhc = h - hc;
    let mut out = PixGray::new(w, h);
    for i in 0..h {
        let imin = (i - 1 - hc).max(0);
        let imax = (i + hc).min(h - 1);
        for j in 0..w {
            let jmin = (j - 1 - wc).max(0);
            let jmax = (j + wc).min(w - 1);
            let val = acc[(imax * w + jmax) as usize] - acc[(imax * w + jmin) as usize]
                + acc[(imin * w + jmin) as usize]
                - acc[(imin * w + jmax) as usize];
            out.data[(i * w + j) as usize] = (norm * val as f32 + 0.5) as u32 as u8;
        }
    }

    let fix = |out: &mut PixGray, i: i32, j: i32, normh: f32| {
        let wn = if j <= wc {
            (wc + j).max(1)
        } else if j >= wmwc {
            wc + w - j
        } else {
            1
        };
        let normw = if j <= wc || j >= wmwc {
            fwc / wn as f32
        } else {
            1.0
        };
        let v = out.data[(i * w + j) as usize] as f32;
        out.data[(i * w + j) as usize] = (v * normh * normw).min(255.0) as u8;
    };
    for i in 0..=hc {
        let hn = (hc + i).max(1);
        let normh = fhc / hn as f32;
        for j in 0..=wc {
            fix(&mut out, i, j, normh);
        }
        for j in wc + 1..wmwc {
            fix(&mut out, i, j, normh);
        }
        for j in wmwc..w {
            fix(&mut out, i, j, normh);
        }
    }
    for i in hmhc..h {
        let hn = hc + h - i;
        let normh = fhc / hn as f32;
        for j in 0..=wc {
            fix(&mut out, i, j, normh);
        }
        for j in wc + 1..wmwc {
            fix(&mut out, i, j, normh);
        }
        for j in wmwc..w {
            fix(&mut out, i, j, normh);
        }
    }
    for i in hc + 1..hmhc {
        for j in 0..=wc {
            fix(&mut out, i, j, 1.0);
        }
        for j in wmwc..w {
            fix(&mut out, i, j, 1.0);
        }
    }
    out
}

/// `pixSauvolaBinarizeTiled` (leptonica binarize.c:478) on the gray page.
fn sauvola_to_pix(src: &RawPix, params: &ThresholdParams, yres: i32) -> PixBinary {
    let gray = src.to_gray();
    let (w, h) = (gray.width, gray.height);
    // `thresholder.cpp:210`: small pages fall through to LeptonicaOtsu.
    if !(w > 6 && h > 6) {
        return leptonica_otsu_to_pix(src, params, yres);
    }
    let mut window_size = (params.window_size * yres as f64) as i32;
    window_size = window_size.max(7);
    window_size = window_size.min(if w < h { w - 3 } else { h - 3 });
    let half = window_size / 2;

    let mut nx = 1.max((w + 125) / 250);
    let mut ny = 1.max((h + 125) / 250);
    if w / nx < half + 2 {
        nx = w / (half + 2);
    }
    if h / ny < half + 2 {
        ny = h / (half + 2);
    }
    if nx <= 0 {
        nx = 1;
    }
    if ny <= 0 {
        ny = 1;
    }
    let kfactor = params.kfactor.max(0.0) as f32;
    sauvola_binarize_tiled(&gray, half, kfactor, nx, ny)
}

/// Tiled Sauvola. Each tile is the base rectangle plus a `half+1` mirrored
/// border; the window statistics are evaluated inside that border and the
/// result is painted back without overlap stripping.
fn sauvola_binarize_tiled(gray: &PixGray, whsize: i32, factor: f32, nx: i32, ny: i32) -> PixBinary {
    let (w, h) = (gray.width, gray.height);
    let mut nx = nx;
    let mut ny = ny;
    if w / nx < whsize + 2 {
        nx = w / (whsize + 2);
    }
    if h / ny < whsize + 2 {
        ny = h / (whsize + 2);
    }
    if nx <= 1 && ny <= 1 {
        return sauvola_tile(gray, 0, 0, w, h, whsize, factor);
    }
    let (tw, th) = (w / nx, h / ny);
    let mut out = PixBinary::new(w, h);
    for i in 0..ny {
        for j in 0..nx {
            let (left, top, twidth, theight) = tile_rect(w, h, nx, ny, tw, th, j, i);
            let tile = sauvola_tile(gray, left, top, twidth, theight, whsize, factor);
            for y in 0..theight {
                for x in 0..twidth {
                    if tile.get(x, y) != 0 {
                        out.set(left + x, top + y);
                    }
                }
            }
        }
    }
    out.clear_unused_bits();
    out
}

/// `pixSauvolaBinarize` for one tile: mirrored border, windowed mean and mean
/// square, Sauvola threshold, then `pixApplyLocalThreshold`.
fn sauvola_tile(
    gray: &PixGray,
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    whsize: i32,
    factor: f32,
) -> PixBinary {
    let border = whsize + 1;
    let win = 2 * whsize + 1;
    let (gw, gh) = (gray.width, gray.height);
    let pw = w + 2 * border;
    let ph = h + 2 * border;

    let mut patch = vec![0u8; (pw * ph) as usize];
    for py in 0..ph {
        let gy = mirror_index(y0 - border + py, gh);
        for px in 0..pw {
            let gx = mirror_index(x0 - border + px, gw);
            patch[(py * pw + px) as usize] = gray.data[(gy * gw + gx) as usize];
        }
    }

    // Integral images over the padded patch, 1-based so a(0, *) = a(*, 0) = 0.
    let aw = pw + 1;
    let ah = ph + 1;
    let mut acc = vec![0i64; (aw * ah) as usize];
    let mut acc_sq = vec![0f64; (aw * ah) as usize];
    for y in 0..ph {
        for x in 0..pw {
            let v = patch[(y * pw + x) as usize] as i64;
            let vf = v as f64;
            let o = ((y + 1) * aw + x + 1) as usize;
            let up = ((y) * aw + x + 1) as usize;
            let left = ((y + 1) * aw + x) as usize;
            let diag = (y * aw + x) as usize;
            acc[o] = v + acc[up] + acc[left] - acc[diag];
            acc_sq[o] = vf * vf + acc_sq[up] + acc_sq[left] - acc_sq[diag];
        }
    }

    let win_area = (win * win) as f32;
    let win_area64 = (win * win) as f64;
    let mut out = PixBinary::new(w, h);
    for i in 0..h {
        for j in 0..w {
            let r1 = i as usize;
            let r2 = (i + win) as usize;
            let c1 = j as usize;
            let c2 = (j + win) as usize;
            let sum = acc[r2 * aw as usize + c2]
                - acc[r2 * aw as usize + c1]
                - acc[r1 * aw as usize + c2]
                + acc[r1 * aw as usize + c1];
            let sum_sq = acc_sq[r2 * aw as usize + c2]
                - acc_sq[r2 * aw as usize + c1]
                - acc_sq[r1 * aw as usize + c2]
                + acc_sq[r1 * aw as usize + c1];
            let mv = (sum as f32 / win_area) as u32;
            let ms = (sum_sq / win_area64 + 0.5) as u32;
            let var = ms as i32 - (mv as i32) * (mv as i32);
            let sd = if var < 0 {
                f32::NAN
            } else {
                (var as f32).sqrt()
            };
            let thresh = (mv as f64 * (1.0 - factor as f64 * (1.0 - sd as f64 / 128.0))) as i32;
            let gx = (x0 + j) as usize;
            let gy = (y0 + i) as usize;
            if (gray.data[gy * gw as usize + gx] as i32) < thresh {
                out.set(j, i);
            }
        }
    }
    out.clear_unused_bits();
    out
}

/// Mirror an out-of-range index at an image edge with leptonica's
/// `pixAddMirroredBorder` convention: `-1 -> 0`, `n -> n-1`.
fn mirror_index(i: i32, n: i32) -> i32 {
    if i < 0 {
        -i - 1
    } else if i >= n {
        2 * n - 1 - i
    } else {
        i
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray_pix(data: Vec<u8>, w: i32, h: i32) -> RawPix {
        RawPix {
            width: w,
            height: h,
            channels: 1,
            data,
            xres: 70,
            yres: 70,
        }
    }

    #[test]
    fn otsu_stats_bimodal_finds_valley() {
        let mut hist = [0i32; 256];
        for _ in 0..100 {
            hist[20] += 1;
            hist[200] += 1;
        }
        let (t, h, omega0) = otsu_stats_all(&hist);
        // Strict-greater tie-break: the FIRST argmax wins → t == lower mode
        // value (every t in 20..200 yields the same variance).
        assert_eq!(t, 20);
        assert_eq!(h, 200);
        assert_eq!(omega0, 100);
    }

    #[test]
    fn otsu_stats_single_mode_degenerate() {
        let mut hist = [0i32; 256];
        hist[42] = 100;
        let (t, h, omega0) = otsu_stats_all(&hist);
        // omega_1 hits 0 at t=42 before any update → best_t stays -1 (C++
        // returns -1; OtsuThreshold then `continue`s on best_omega_0==0).
        assert_eq!(t, -1);
        assert_eq!(h, 100);
        assert_eq!(omega0, 0);
    }

    #[test]
    fn threshold_rect_to_pix_ink_below_threshold() {
        // 4x1: [10 250 250 250] — lower mode (ink) is the minority:
        // best_omega_0=1 < H*0.5 → hi_value=1 → ink for pixel <= threshold.
        let src = gray_pix(vec![10, 250, 250, 250], 4, 1);
        let (thresholds, hi_values) = otsu_threshold(&src, 0, 0, 4, 1);
        assert_eq!(hi_values[0], 1);
        let bin = threshold_rect_to_pix(&src, 1, &thresholds, &hi_values, 0, 0, 4, 1);
        assert_eq!(bin.get(0, 0), 1); // dark = ink
        assert_eq!(bin.get(1, 0), 0); // light = paper
    }

    #[test]
    fn threshold_to_pix_matches_hand_case() {
        // uniform image: every channel degenerate → thresholds stay -1 →
        // nothing ever satisfies `hi>=0` → all-white (matches C++ which
        // still leaves hi_values[0]=best_hi_value=1 set but threshold -1
        // makes `pixel > -1` true ≠ `(hi==0)` false → no ink). Verify:
        let src = gray_pix(vec![128; 8], 8, 1);
        let (thresholds, hi_values) = otsu_threshold(&src, 0, 0, 8, 1);
        let bin = threshold_rect_to_pix(&src, 1, &thresholds, &hi_values, 0, 0, 8, 1);
        assert_eq!(bin.count_black(), 0);
    }

    #[test]
    fn tile_rects_partition_the_page() {
        // `pixTilingCreate` gives every tile `w/nx` except the last, which
        // absorbs the remainder; the rects must tile the page with no gap.
        let (w, h, nx, ny) = (100, 50, 3, 2);
        let (tw, th) = (w / nx, h / ny);
        let mut covered = 0;
        for j in 0..nx {
            let (left, _, width, _) = tile_rect(w, h, nx, ny, tw, th, j, 0);
            assert_eq!(left + width, if j == nx - 1 { w } else { (j + 1) * tw });
            covered += width;
        }
        assert_eq!(covered, w);
        let (_, last_top, _, last_h) = tile_rect(w, h, nx, ny, tw, th, 0, ny - 1);
        assert_eq!(last_top + last_h, h);
    }

    #[test]
    fn split_distribution_finds_the_empty_valley() {
        // Two uniform piles with an empty gap: the histogram-minimum search
        // must land inside the gap (then +1 for the threshold convention).
        let mut hist = [0i32; 256];
        hist[0..=32].fill(100);
        hist[224..=255].fill(100);
        let t = split_distribution_threshold(&hist, 0.1);
        assert!((33..=224).contains(&t), "threshold {t} not in the valley");
    }

    #[test]
    fn mirrored_border_follows_leptonica_convention() {
        assert_eq!(mirror_index(-1, 10), 0);
        assert_eq!(mirror_index(-2, 10), 1);
        assert_eq!(mirror_index(10, 10), 9);
        assert_eq!(mirror_index(11, 10), 8);
        assert_eq!(mirror_index(5, 10), 5);
    }

    #[test]
    fn blockconv_preserves_a_constant_array_in_the_interior() {
        // leptonica re-normalizes the boundary separately, so only the
        // interior is the exact box average (rows 2..3, cols 2..4 here).
        let mut src = PixGray::new(5, 4);
        src.data.fill(77);
        let out = blockconv_gray(&src, 1, 1);
        assert_eq!(out.data[2 * 5 + 2], 77);
        assert_eq!(out.data[2 * 5 + 3], 77);
    }

    #[test]
    fn otsu_dispatch_matches_the_default_path() {
        let src = gray_pix(vec![10, 250, 250, 250], 4, 1);
        let params = ThresholdParams::default();
        assert_eq!(
            threshold_to_pix_with(&src, &params, 300),
            threshold_to_pix(&src)
        );
        let mut two = params;
        two.method = ThresholdMethod::LeptonicaOtsu;
        let bin = threshold_to_pix_with(&src, &two, 300);
        assert!(bin.count_black() > 0);
    }
}
