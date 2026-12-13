// Port of the recognition-path slice of ccstruct/imagedata.{h,cpp}:
// an ImageData wraps a 1-bpp line image and scales it for the network via
// PreScale (leptonica pixScaleBinary, nearest-neighbour with +0.5 shift).
//
// Only the pieces LSTM inference needs (GetPix/PreScale); box/rotation/
// truth fields belong to training and arrive with M8.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use super::binary::PixBinary;
use super::scale::scale_binary;

/// `ImageData` (recognition subset).
#[derive(Clone, Debug)]
pub struct ImageData {
    pix: PixBinary,
}

impl ImageData {
    pub fn from_pix(pix: PixBinary) -> Self {
        ImageData { pix }
    }

    pub fn get_pix(&self) -> &PixBinary {
        &self.pix
    }

    /// `PreScale(target_height, max_height, scale_factor)`. target_height==0
    /// picks min(h, max_height). Returns the scaled 1-bpp image and writes
    /// the image→target scale factor (C++: im_factor = float(target)/h).
    pub fn pre_scale(&self, target_height: i32, max_height: i32) -> (PixBinary, f32) {
        let hs = self.pix.height;
        let target = if target_height == 0 {
            hs.min(max_height)
        } else {
            target_height
        };
        let im_factor = target as f32 / hs as f32;
        let scaled = scale_binary(&self.pix, im_factor, im_factor);
        (scaled, im_factor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prescale_matches_target_height() {
        let mut p = PixBinary::new(100, 24);
        p.set(50, 12);
        let im = ImageData::from_pix(p);
        let (scaled, factor) = im.pre_scale(36, 48);
        assert_eq!(scaled.height, 36);
        assert_eq!(factor, 1.5);
        assert_eq!(scaled.width, 150);
    }

    #[test]
    fn prescale_target_zero_uses_min() {
        let im = ImageData::from_pix(PixBinary::new(10, 30));
        let (scaled, _) = im.pre_scale(0, 48);
        assert_eq!(scaled.height, 30); // min(30,48)=30, factor 1
    }
}
