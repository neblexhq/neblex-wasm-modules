// Port of the recognition-side slice of lstm/input.{h,cpp} + the
// NetworkIO::FromPixes/Copy2DImage + ComputeBlackWhite rasterizers
// (networkio.cpp:127-190).
//
// PSM 7/8/10 path in C++:
//   RecognizeLine → Input::PrepareLSTMInputs (ImageData::PreScale, 1-bpp
//   nearest scale to network height) → Input::PreparePixInput (depth 8
//   normalize; rescale ONLY if height mismatch, which PreScale already
//   fixed) → NetworkIO::FromPixes: per-image ComputeBlackWhite on the
//   middle row, contrast = (white-black)/2 (min 1), then Copy2DImage with
//   SetPixel((pixel-black)/contrast - 1), quantizing to int8 when the
//   network runs int mode; x beyond the image is Randomize(TRand noise).
//
// The gray-bilinear pixScaleGrayLI fallback of PreparePixInput is NOT
// reachable from this path (PreScale pins the height exactly), so a
// mismatch is a hard error here rather than a silently divergent scale.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use super::networkio::NetworkIO;
use super::static_shape::StaticShape;
use crate::ccutil::statistics::Stats;
use crate::ccutil::trand::TRand;
use crate::pix::gray::PixGray;

/// `ComputeBlackWhite` (networkio.cpp static): local minima/maxima along the
/// middle row estimate the black/white points; fallbacks are 0 and 255.
/// Returns (black, white) as floats — the STATS::ile interpolation values.
pub fn compute_black_white(pix: &PixGray) -> (f32, f32) {
    let width = pix.width;
    let height = pix.height;
    let mut mins = Stats::new(0, 255);
    let mut maxes = Stats::new(0, 255);
    if width >= 3 {
        let y = height / 2;
        let row = |x: i32| pix.data[(y * width + x.min(width - 1)) as usize] as i32;
        let mut prev = row(0);
        let mut curr = row(1);
        // The C++ walks while `x + 1 < width`, so the last x it looks at is
        // `width - 2`; running to `width - 1` samples the clamped end again and
        // invents an extremum, which shifts black and white and so the contrast.
        for x in 1..width - 1 {
            let next = row(x + 1);
            if (curr < prev && curr <= next) || (curr <= prev && curr < next) {
                mins.add(curr, 1);
            }
            if (curr > prev && curr >= next) || (curr >= prev && curr > next) {
                maxes.add(curr, 1);
            }
            prev = curr;
            curr = next;
        }
    }
    if mins.get_total() == 0 {
        mins.add(0, 1);
    }
    if maxes.get_total() == 0 {
        maxes.add(255, 1);
    }
    (mins.ile(0.25) as f32, maxes.ile(0.75) as f32)
}

/// `Input::PreparePixInput` + `NetworkIO::FromPixes` + `Copy2DImage`, for
/// the 1-channel 2-D input case (eng fast model: h=36, d=1, w=0=variable),
/// plus `Copy1DGreyImage` when the shape's height is 1 (the image height then
/// becomes the feature count). `pix` must already be the 8-bit gray line
/// image at network height.
pub fn prepare_pix_input(
    shape: &StaticShape,
    pix: &PixGray,
    int_mode: bool,
    randomizer: &mut TRand,
    input: &mut NetworkIO,
) {
    if shape.height != 1 {
        assert_eq!(shape.depth, 1, "color (depth 3) inputs not ported yet");
    } else {
        assert_eq!(
            shape.depth, pix.height,
            "1-D grey: the feature count is the image height"
        );
    }
    // `FromPixes` defaults an unset height to the image's height, and the
    // 1-D grey path keeps the shape's height of 1 (Copy1DGreyImage asserts
    // the image height is the feature count).
    let target_height = if shape.height == 0 {
        pix.height
    } else {
        shape.height
    };
    if shape.height != 1 && target_height != pix.height {
        // C++ would pixScale (gray bilinear + unsharp). Unreachable in the
        // recognition path because PrepareLSTMInputs already scaled to the
        // exact target height; anything else would silently diverge.
        panic!(
            "PreparePixInput: unexpected rescale {}→{} (PreScale must pin height)",
            pix.height, target_height
        );
    }
    let mut target_width = pix.width;
    if shape.width != 0 {
        target_width = shape.width;
    }
    // SetStride([(height, width)]) — height from the pix, width truncated to
    // target (C++ emplace_back(height, width) where height/width already
    // defaulted to the pix dims since shape w/h handled above).
    input.from_pixes(
        shape,
        &[(target_height, target_width)],
        pix,
        int_mode,
        randomizer,
    );
}

impl NetworkIO {
    /// `NetworkIO::FromPixes` (single image, depth 1, 2-D copy path) +
    /// `Copy2DImage`: rasterize gray pixels through ComputeBlackWhite /
    /// SetPixel, padding x beyond the image with Randomize noise exactly
    /// like C++ when target_width exceeds the image width.
    // The name mirrors the C++ `NetworkIO::FromPixes`; with `internals` off
    // the module is crate-private, so clippy starts checking the convention on
    // this port-faithful name. Keep the name and allow the lint.
    #[allow(clippy::wrong_self_convention)]
    pub fn from_pixes(
        &mut self,
        shape: &StaticShape,
        h_w_pairs: &[(i32, i32)],
        pix: &PixGray,
        int_mode: bool,
        randomizer: &mut TRand,
    ) {
        use crate::lstm::stridemap::StrideMap;
        let mut map = StrideMap::default();
        map.set_stride(h_w_pairs);
        self.resize_to_map(int_mode, map, shape.depth);
        let (black, white) = compute_black_white(pix);
        let mut contrast = (white - black) / 2.0f32;
        if contrast <= 0.0f32 {
            contrast = 1.0f32;
        }
        let width = pix.width;
        let height = pix.height;
        let target_height = h_w_pairs[0].0;
        let target_width = h_w_pairs[0].1;
        let num_features = self.num_features() as usize;
        if shape.height == 1 {
            // `Copy1DGreyImage` (networkio.cpp:264): the image height is the
            // feature count and each x is one timestep; the image is a 1-D
            // set of vertical pixel strips.
            assert_eq!(
                height, num_features as i32,
                "1-D grey: pix height must equal the feature count"
            );
            let w = width.min(target_width);
            for x in 0..w {
                for y in 0..height {
                    let pixel = pix.data[(y * width + x) as usize] as i32;
                    self.set_pixel(x as usize, y as usize, pixel, black, contrast);
                }
            }
            for x in w..target_width {
                self.randomize(x as usize, 0, num_features, randomizer);
            }
            return;
        }
        // C++ Copy2DImage: each pixel occupies its OWN timestep t
        // (t increments per x): t = y*target_width + x, feature 0. Columns
        // beyond the image (and entire rows beyond its height) are filled
        // with Randomize noise, one timestep per column.
        for y in 0..target_height {
            let base = (y * target_width) as usize;
            let w = width.min(target_width);
            let mut start = 0usize;
            if y < height {
                for x in 0..w as usize {
                    let pixel = pix.data[(y * width + x as i32) as usize] as i32;
                    self.set_pixel(base + x, 0, pixel, black, contrast);
                }
                start = w as usize;
            }
            for x in start..target_width as usize {
                self.randomize(base + x, 0, num_features, randomizer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lstm::static_shape::StaticShape;

    fn gray_line(vals: &[u8]) -> PixGray {
        let mut g = PixGray::new(vals.len() as i32, 4);
        for row in 0..4 {
            g.data[row * vals.len()..(row + 1) * vals.len()].copy_from_slice(vals);
        }
        g
    }

    #[test]
    fn black_white_extrema() {
        // middle row 1,0,1,0,...: minima at 0s, maxima at 1s? values 0/255.
        let g = gray_line(&[255, 0, 0, 0, 255, 255, 255, 0, 255]);
        let (b, w) = compute_black_white(&g);
        assert!(b < w, "black {b} >= white {w}");
        assert!(
            (0.0..1.0).contains(&b),
            "black should sit at/near 0, got {b}"
        );
        assert!(
            (w - 255.0).abs() < 1.0,
            "white should sit at/near 255, got {w}"
        );
    }

    #[test]
    fn black_white_fallback_on_flat_row() {
        // Flat rows: no strict local extrema; C++ falls back to add(0,1) /
        // add(255,1), and ile's walk returns bucket-crossing values 1.0 and
        // 256.0 (rangemin + index - (sum-target)/count).
        let g = gray_line(&[7; 5]);
        let (b, w) = compute_black_white(&g);
        assert_eq!(b, 1.0);
        assert_eq!(w, 256.0);
    }

    #[test]
    fn set_pixel_quantizes_black_white_to_extremes() {
        let shape = StaticShape {
            batch: 1,
            height: 4,
            width: 0,
            depth: 1,
            loss: Default::default(),
        };
        // high-contrast line: white background, black text column
        let mut g = PixGray::new(5, 4);
        g.data.iter_mut().for_each(|v| *v = 255);
        for y in 0..4 {
            g.data[y * 5 + 2] = 0;
        }
        let mut rand = TRand::default();
        let mut nio = NetworkIO::default();
        prepare_pix_input(&shape, &g, true, &mut rand, &mut nio);
        // black=1.0 white=255.75 contrast=127.375:
        // black pixel: (0-1)/c - 1 = -1.0078 → *128 → clip -127
        // white pixel: 254/127.375 - 1 = 0.994 → *128 = 127.2 → 127
        assert_eq!(nio.i_row(2), &[-127]); // (y0,x2): black column
        assert_eq!(nio.i_row(0), &[127]); // (y0,x0): white
        assert_eq!(nio.width(), 20); // 4 rows × 5 cols of timesteps
    }

    /// `FromPixes` with `shape.height == 0` keeps the image's own height
    /// instead of producing a zero-row input.
    #[test]
    fn unset_shape_height_uses_the_pix_height() {
        let shape = StaticShape {
            batch: 1,
            height: 0,
            width: 0,
            depth: 1,
            loss: Default::default(),
        };
        let g = gray_line(&[255; 5]);
        let mut nio = NetworkIO::default();
        let mut rand = TRand::default();
        prepare_pix_input(&shape, &g, false, &mut rand, &mut nio);
        assert_eq!(nio.width(), 4 * 5, "4 rows × 5 columns of timesteps");
    }

    /// `Copy1DGreyImage`: shape.height == 1 packs each image column into one
    /// timestep, with the image height becoming the feature count.
    #[test]
    fn one_d_grey_packs_vertical_strips() {
        let shape = StaticShape {
            batch: 1,
            height: 1,
            width: 0,
            depth: 3,
            loss: Default::default(),
        };
        let mut g = PixGray::new(4, 3);
        for x in 0..4 {
            for y in 0..3 {
                g.data[(y * 4 + x) as usize] = (x * 10 + y) as u8;
            }
        }
        let mut nio = NetworkIO::default();
        let mut rand = TRand::default();
        prepare_pix_input(&shape, &g, false, &mut rand, &mut nio);
        assert_eq!(nio.num_features(), 3);
        assert_eq!(nio.width(), 4, "one timestep per image column");
        // The three features of a column are its three vertical pixels.
        let (black, white) = compute_black_white(&g);
        let contrast = ((white - black) / 2.0).max(1.0);
        for x in 0..4usize {
            let row = nio.f_row(x);
            for (y, got) in row.iter().take(3).enumerate() {
                let want = ((x * 10 + y) as f32 - black) / contrast - 1.0;
                assert!((got - want).abs() < 1e-6, "x{x} y{y}");
            }
        }
    }

    #[test]
    fn pads_with_randomize_when_shape_wider() {
        let shape = StaticShape {
            batch: 1,
            height: 4,
            width: 0,
            depth: 1,
            loss: Default::default(),
        };
        let g = gray_line(&[255; 4]); // 4×4 flat white
        let mut nio = NetworkIO::default();
        let mut rand = TRand::default();
        // stride map (h=4, w=6): cols 4..5 of every row are noise, and
        // each pixel gets its own timestep ⇒ width = 4*6 = 24.
        nio.from_pixes(&shape, &[(4, 6)], &g, false, &mut rand);
        assert_eq!(nio.width(), 24);
        // (y0,x0) is the image's white pixel, not noise:
        assert!(
            (nio.f_row(0)[0] - 0.992).abs() < 0.01,
            "white={}",
            nio.f_row(0)[0]
        );
        // (y0,x4) is randomized padding: within [-1,1] but ≠ the white value.
        assert!(nio.f_row(4)[0].abs() <= 1.0);
    }
}
