//! 8-bit gray image container (`Pix` with depth 8) used at the I/O edge.

use image::{DynamicImage, Luma};

use super::ImageError;

#[derive(Clone, PartialEq, Eq)]
pub struct PixGray {
    pub width: i32,
    pub height: i32,
    /// x-resolution (dpi); 0 = unknown (leptonica convention).
    pub xres: i32,
    pub yres: i32,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for PixGray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "PixGray {}x{} res {}x{}",
            self.width, self.height, self.xres, self.yres
        )
    }
}

impl PixGray {
    pub fn new(width: i32, height: i32) -> Self {
        PixGray {
            width,
            height,
            xres: 0,
            yres: 0,
            data: vec![0; (width * height) as usize],
        }
    }

    /// RGB→gray exactly as leptonica `convertRGBToGray`:
    /// `(l_uint32)(0.3f*R + 0.5f*G + 0.2f*B + 0.5)` (f32 weights, round half up).
    pub fn from_dynamic(img: &DynamicImage) -> Self {
        let width = img.width() as i32;
        let height = img.height() as i32;
        let mut data = Vec::with_capacity((width * height) as usize);
        match img {
            DynamicImage::ImageLuma8(l) => data.extend_from_slice(l.as_raw()),
            DynamicImage::ImageLumaA8(l) => {
                for px in l.pixels() {
                    data.push(px[0]);
                }
            }
            other => {
                let rgb = other.to_rgb8();
                for px in rgb.pixels() {
                    let (r, g, b) = (px[0], px[1], px[2]);
                    // plain left-to-right sum, matching C++ evaluation order
                    let v = 0.3f32 * r as f32 + 0.5 * g as f32 + 0.2 * b as f32 + 0.5;
                    data.push(v as u32 as u8);
                }
            }
        }
        PixGray {
            width,
            height,
            xres: 0,
            yres: 0,
            data,
        }
    }

    /// Encode as PNG (for debug renders and tests).
    pub fn write_png(&self, path: &str) -> Result<(), ImageError> {
        let img: image::ImageBuffer<Luma<u8>, Vec<u8>> = image::ImageBuffer::from_raw(
            self.width.max(0) as u32,
            self.height.max(0) as u32,
            self.data.clone(),
        )
        .ok_or_else(|| ImageError("bad dimensions".into()))?;
        img.save(path).map_err(|e| ImageError(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_weights_match_leptonica() {
        // (0.3*R + 0.5*G + 0.2*B + 0.5) truncated, per convertRGBToGray:
        // 0.3*255 + 0.5*128 + 0.2*0 + 0.5 = 76.5 + 64 + 0.5 = 141.0 → 141
        use image::{DynamicImage, ImageBuffer, Rgb};
        let img = DynamicImage::ImageRgb8(ImageBuffer::from_pixel(1, 1, Rgb([255, 128, 0])));
        let g = PixGray::from_dynamic(&img);
        assert_eq!(g.data[0], 141);
    }

    #[test]
    fn roundtrip_png() {
        let mut p = PixGray::new(4, 3);
        for (i, v) in p.data.iter_mut().enumerate() {
            *v = (i * 7) as u8;
        }
        let dir = std::env::temp_dir().join("pixgray_test.png");
        p.write_png(dir.to_str().unwrap()).unwrap();
        let back = super::super::read_gray8(dir.to_str().unwrap()).unwrap();
        assert_eq!(back.data, p.data);
        std::fs::remove_file(dir).ok();
    }
}
