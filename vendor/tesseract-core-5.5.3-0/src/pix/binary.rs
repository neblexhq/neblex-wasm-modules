//! 1-bpp binary image in leptonica's exact packed layout:
//! each row is `wpl = (width + 31) / 32` 32-bit words, MSB-first,
//! black = 1, white = 0. Word-level ops map 1:1 onto the C++
//! `pixGetPixel` / `pixSetPixel` / `pixRasterop` / `pixSubtract` patterns.

use super::PixGray;

#[derive(Clone, PartialEq, Eq)]
pub struct PixBinary {
    pub width: i32,
    pub height: i32,
    /// words per line (leptonica `pixGetWpl`)
    pub wpl: usize,
    pub data: Vec<u32>,
}

impl std::fmt::Debug for PixBinary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "PixBinary {}x{} wpl={}",
            self.width, self.height, self.wpl
        )
    }
}

#[inline]
pub fn words_per_line(width: i32) -> usize {
    ((width + 31) >> 5) as usize
}

impl PixBinary {
    pub fn new(width: i32, height: i32) -> Self {
        let wpl = words_per_line(width);
        PixBinary {
            width,
            height,
            wpl,
            data: vec![0; wpl * height.max(0) as usize],
        }
    }

    #[inline]
    fn word_index(&self, x: i32, y: i32) -> usize {
        (y as usize) * self.wpl + (x >> 5) as usize
    }

    /// `pixGetPixel`: black=1. Out of bounds returns 0 (white), like a
    /// read past the row edge within a padded word (caller must bounds-check
    /// against width; the word bits beyond width are kept 0 by clear_unused).
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u32 {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return 0;
        }
        (self.data[self.word_index(x, y)] >> (31 - (x & 31))) & 1
    }

    /// `pixSetPixel(pix, x, y, 1)` — sets black.
    #[inline]
    pub fn set(&mut self, x: i32, y: i32) {
        let i = self.word_index(x, y);
        self.data[i] |= 1u32 << (31 - (x & 31));
    }

    #[inline]
    pub fn clear(&mut self, x: i32, y: i32) {
        let i = self.word_index(x, y);
        self.data[i] &= !(1u32 << (31 - (x & 31)));
    }

    /// `pixOr` over the whole image (self |= other).
    pub fn or_assign(&mut self, other: &PixBinary) {
        for (a, b) in self.data.iter_mut().zip(&other.data) {
            *a |= *b;
        }
    }

    /// `pixDilateBrick` (Leptonica): a dilation by a w x h brick — every set pixel
    /// spreads over its neighbourhood, clipped to the image.
    pub fn dilate_brick(&self, w: i32, h: i32) -> PixBinary {
        let mut out = PixBinary::new(self.width, self.height);
        let (x0, x1) = (w / 2, w - 1 - w / 2);
        let (y0, y1) = (h / 2, h - 1 - h / 2);
        for y in 0..self.height {
            for x in 0..self.width {
                if self.get(x, y) == 0 {
                    continue;
                }
                for dy in -y0..=y1 {
                    for dx in -x0..=x1 {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx >= 0 && ny >= 0 && nx < out.width && ny < out.height {
                            out.set(nx, ny);
                        }
                    }
                }
            }
        }
        out
    }

    /// `pixSeedfillBinary` (Leptonica): the set pixels of `seed` grown over
    /// `mask` — the fill cannot leave the mask's set pixels.
    pub fn seedfill_binary(seed: &PixBinary, mask: &PixBinary, connectivity: i32) -> PixBinary {
        let mut out = PixBinary::new(mask.width, mask.height);
        let mut stack: Vec<(i32, i32)> = Vec::new();
        for y in 0..seed.height.min(mask.height) {
            for x in 0..seed.width.min(mask.width) {
                if seed.get(x, y) != 0 && mask.get(x, y) != 0 && out.get(x, y) == 0 {
                    out.set(x, y);
                    stack.push((x, y));
                }
            }
        }
        let neighbours: &[(i32, i32)] = if connectivity == 8 {
            &[
                (-1, -1),
                (0, -1),
                (1, -1),
                (-1, 0),
                (1, 0),
                (-1, 1),
                (0, 1),
                (1, 1),
            ]
        } else {
            &[(0, -1), (-1, 0), (1, 0), (0, 1)]
        };
        while let Some((x, y)) = stack.pop() {
            for &(dx, dy) in neighbours {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= mask.width || ny >= mask.height {
                    continue;
                }
                if mask.get(nx, ny) != 0 && out.get(nx, ny) == 0 {
                    out.set(nx, ny);
                    stack.push((nx, ny));
                }
            }
        }
        out
    }

    /// `pixErodeBrick` (Leptonica): an erosion by a w x h brick — a pixel stays
    /// set only when the whole brick around it is set, with the border treated
    /// as background.
    pub fn erode_brick(&self, w: i32, h: i32) -> PixBinary {
        let mut out = PixBinary::new(self.width, self.height);
        let (x0, x1) = (w / 2, w - 1 - w / 2);
        let (y0, y1) = (h / 2, h - 1 - h / 2);
        for y in 0..self.height {
            for x in 0..self.width {
                let mut all = true;
                'brick: for dy in -y0..=y1 {
                    for dx in -x0..=x1 {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx < 0 || ny < 0 || nx >= self.width || ny >= self.height {
                            all = false;
                            break 'brick;
                        }
                        if self.get(nx, ny) == 0 {
                            all = false;
                            break 'brick;
                        }
                    }
                }
                if all {
                    out.set(x, y);
                }
            }
        }
        out
    }

    /// `pixOpenBrick` (Leptonica): erode then dilate, which removes structures
    /// smaller than the brick.
    pub fn open_brick(&self, w: i32, h: i32) -> PixBinary {
        self.erode_brick(w, h).dilate_brick(w, h)
    }

    /// `pixSetOrClearBorder(pix, 1, 1, 1, 1, PIX_SET)`: set the one-pixel frame.
    pub fn set_border(&mut self) {
        if self.width <= 0 || self.height <= 0 {
            return;
        }
        for x in 0..self.width {
            self.set(x, 0);
            self.set(x, self.height - 1);
        }
        for y in 0..self.height {
            self.set(0, y);
            self.set(self.width - 1, y);
        }
    }

    /// `RemoveEnclosingCircle` (ccmain/pagesegmain.cpp:61), the `PSM_CIRCLE_WORD`
    /// pre-pass: strip the circle that encloses a single word. Seed-fill the
    /// background in from the frame, then erode that background and keep the
    /// erosion whose connected-component count drops below the running maximum —
    /// the point just before the word's strokes start fragmenting. `None` is the
    /// C++'s `nullptr`: no erosion ever beat the first, so the caller keeps the
    /// original image.
    pub fn remove_enclosing_circle(pixs: &PixBinary) -> Option<PixBinary> {
        /// `kMaxCircleErosions` (pagesegmain.cpp:54).
        const K_MAX_CIRCLE_EROSIONS: usize = 8;
        let pixsi = pixs.invert();
        // `pixCreateTemplate` + `pixSetOrClearBorder`: the frame as seed.
        let mut pixc = PixBinary::new(pixs.width, pixs.height);
        pixc.set_border();
        pixc = PixBinary::seedfill_binary(&pixc, &pixsi, 4);
        pixc = pixc.invert();
        let mut pixt = pixs.clone();
        pixt.and_assign(&pixc);
        let mut max_count = crate::pix::conncomp::pix_conn_comp(&pixt, 8).len() as i32;
        let mut min_count = i32::MAX;
        let mut pixout: Option<PixBinary> = None;
        for i in 1..K_MAX_CIRCLE_EROSIONS {
            pixc = pixc.erode_brick(3, 3);
            pixt = pixs.clone();
            pixt.and_assign(&pixc);
            let count = crate::pix::conncomp::pix_conn_comp(&pixt, 8).len() as i32;
            if i == 1 || count > max_count {
                max_count = count;
                min_count = count;
            } else if count < min_count {
                min_count = count;
                pixout = Some(pixt.clone());
            } else {
                break;
            }
        }
        pixout
    }

    /// `pixCloseBrick` (Leptonica): dilate then erode, which closes small holes
    /// and nicks.
    pub fn close_brick(&self, w: i32, h: i32) -> PixBinary {
        self.dilate_brick(w, h).erode_brick(w, h)
    }

    /// `pixZero` (Leptonica): no set pixel at all.
    /// Rotate 90 degrees counter-clockwise, which is the rotation the C++
    /// applies to a vertical-text page so its vertical lines read horizontally
    /// (`ColumnFinder::CorrectOrientation`, colfind.cpp:231-234). The source's
    /// pixel (x, y) lands at (y, width - 1 - x), and the dimensions swap.
    pub fn rotate_ccw(&self) -> PixBinary {
        let mut out = PixBinary::new(self.height, self.width);
        for y in 0..self.height {
            for x in 0..self.width {
                if self.get(x, y) != 0 {
                    out.set(y, self.width - 1 - x);
                }
            }
        }
        out
    }

    /// Rotate 90 degrees clockwise: the rotation the C++ marks on the blobs for
    /// classification when the page itself was rotated the other way
    /// (`text_rotation_`, colfind.cpp:233). The source's (x, y) lands at
    /// (height - 1 - y, x), and the dimensions swap.
    pub fn rotate_cw(&self) -> PixBinary {
        let mut out = PixBinary::new(self.height, self.width);
        for y in 0..self.height {
            for x in 0..self.width {
                if self.get(x, y) != 0 {
                    out.set(self.height - 1 - y, x);
                }
            }
        }
        out
    }

    pub fn is_zero(&self) -> bool {
        self.count_black() == 0
    }

    /// `pixDistanceFunction(pix, 4, 8, L_BOUNDARY_BG)` (Leptonica): the distance of
    /// every set pixel to the nearest background pixel, four-connected, with the
    /// image border counting as background.
    ///
    /// The stroke-width pass (textord/tordmain.cpp:66) reads the local maxima of
    /// this map to measure a blob's strokes.
    pub fn distance_function(&self) -> Vec<u8> {
        let (w, h) = (self.width, self.height);
        if w <= 0 || h <= 0 {
            return Vec::new();
        }
        let n = (w * h) as usize;
        let mut dist = vec![0i32; n];
        for y in 0..h {
            for x in 0..w {
                if self.get(x, y) != 0 {
                    // The border counts as background, so a set pixel touching it
                    // is one away.
                    let border = x == 0 || y == 0 || x == w - 1 || y == h - 1;
                    dist[(y * w + x) as usize] = if border { 1 } else { i32::MAX / 2 };
                }
            }
        }
        // Forward pass.
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if dist[i] == 0 {
                    continue;
                }
                let mut d = dist[i];
                if x > 0 {
                    d = d.min(dist[i - 1] + 1);
                }
                if y > 0 {
                    d = d.min(dist[i - w as usize] + 1);
                }
                dist[i] = d;
            }
        }
        // Backward pass.
        for y in (0..h).rev() {
            for x in (0..w).rev() {
                let i = (y * w + x) as usize;
                if dist[i] == 0 {
                    continue;
                }
                let mut d = dist[i];
                if x + 1 < w {
                    d = d.min(dist[i + 1] + 1);
                }
                if y + 1 < h {
                    d = d.min(dist[i + w as usize] + 1);
                }
                dist[i] = d;
            }
        }
        dist.iter()
            .map(|&d| d.clamp(0, i32::from(u8::MAX)) as u8)
            .collect()
    }

    /// `pixSubtract` (self = self & !other), as used throughout textord.
    pub fn subtract(&mut self, other: &PixBinary) {
        for (a, b) in self.data.iter_mut().zip(&other.data) {
            *a &= !*b;
        }
    }

    /// `pixAnd` over the whole image.
    pub fn and_assign(&mut self, other: &PixBinary) {
        for (a, b) in self.data.iter_mut().zip(&other.data) {
            *a &= *b;
        }
    }

    /// Clear the bits past `width` on the last word of every row so that
    /// word-wise ops (and/or/count) never see garbage (leptonica guarantees
    /// this by construction; we do it explicitly after bulk writes).
    pub fn clear_unused_bits(&mut self) {
        let pad = (self.width & 31) as u32;
        if pad == 0 || self.width <= 0 {
            return;
        }
        let mask = !0u32 << (32 - pad);
        for row in 0..self.height as usize {
            let i = row * self.wpl + self.wpl - 1;
            self.data[i] &= mask;
        }
    }

    /// Total black-pixel count (used by tests and density metrics).
    pub fn count_black(&self) -> usize {
        self.data.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// `pixConvertTo8(FALSE)` on a 1-bpp image: `pixConvert1To8(NULL, pixs,
    /// 255, 0)` — paper (bit 0) → 255, ink (bit 1) → 0.
    pub fn to_gray_paper255(&self) -> super::gray::PixGray {
        let mut g = super::gray::PixGray::new(self.width, self.height);
        for y in 0..self.height {
            for x in 0..self.width {
                g.data[(y * self.width + x) as usize] = if self.get(x, y) == 1 { 0 } else { 255 };
            }
        }
        g
    }

    /// `pixInvert(pixs, 0xFF)` on a 1-bpp image: swap black and white.
    pub fn invert(&self) -> PixBinary {
        let mut p = self.clone();
        for w in p.data.iter_mut() {
            *w = !*w;
        }
        p.clear_unused_bits();
        p
    }

    /// `pixClipRectangle` on an in-bounds rect (x0, y0, w, h) top-down.
    pub fn crop(&self, x0: i32, y0: i32, w: i32, h: i32) -> PixBinary {
        let mut p = PixBinary::new(w, h);
        for y in 0..h {
            for x in 0..w {
                if self.get(x0 + x, y0 + y) == 1 {
                    p.set(x, y);
                }
            }
        }
        p.clear_unused_bits();
        p
    }

    /// Simple whole-image threshold helper: black where `value >= threshold`.
    /// Only used by tests and as a stopgap until the real (direction-aware,
    /// Otsu/adaptive) logic is ported in M2 from tesseract's thresholder.
    pub fn from_gray_threshold(g: &PixGray, threshold: u8) -> Self {
        let mut p = PixBinary::new(g.width, g.height);
        if g.width <= 0 || g.height <= 0 {
            return p;
        }
        for y in 0..g.height {
            for x in 0..g.width {
                if g.data[(y * g.width + x) as usize] >= threshold {
                    p.set(x, y);
                }
            }
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_layout_msb_first() {
        let mut p = PixBinary::new(33, 1);
        assert_eq!(p.wpl, 2);
        p.set(0, 0);
        assert_eq!(p.data[0] >> 31, 1); // MSB = x0
        p.set(31, 0);
        assert_eq!(p.data[0] & 1, 1); // LSB = x31
        p.set(32, 0);
        assert_eq!(p.data[1] >> 31, 1); // x32 = next word MSB
        assert_eq!(p.get(32, 0), 1);
        assert_eq!(p.count_black(), 3);
    }

    #[test]
    fn unused_bits_stay_zero() {
        let mut p = PixBinary::new(3, 1);
        p.set(2, 0);
        p.clear_unused_bits();
        assert_eq!(p.data[0], 1 << 29); // x2 → bit 31-2 = 29
        // garbage only in the padding bits (positions 28..0 for width=3)
        p.data[0] |= 0x0000_001F;
        p.clear_unused_bits();
        assert_eq!(p.data[0], 1 << 29);
    }

    #[test]
    fn subtract_and_or() {
        let mut a = PixBinary::new(4, 1);
        let mut b = PixBinary::new(4, 1);
        a.set(0, 0);
        a.set(1, 0);
        b.set(1, 0);
        b.set(2, 0);
        let mut c = a.clone();
        c.subtract(&b);
        assert_eq!((c.get(0, 0), c.get(1, 0), c.get(2, 0)), (1, 0, 0));
        a.or_assign(&b);
        assert_eq!(a.count_black(), 3);
    }

    #[test]
    fn from_gray_threshold_flips_at_cutoff() {
        let mut g = PixGray::new(2, 2);
        g.data = vec![10, 90, 91, 250];
        let p = PixBinary::from_gray_threshold(&g, 90);
        assert_eq!(
            (p.get(0, 0), p.get(1, 0), p.get(0, 1), p.get(1, 1)),
            (0, 1, 1, 1)
        );
    }

    #[test]
    fn set_border_sets_only_the_frame() {
        let mut p = PixBinary::new(5, 4);
        p.set_border();
        assert_eq!(p.count_black(), 14, "4x5 frame without the shared corners");
        assert_eq!(p.get(0, 0), 1);
        assert_eq!(p.get(4, 3), 1);
        assert_eq!(p.get(2, 2), 0, "the interior is untouched");
    }

    /// `RemoveEnclosingCircle` on a synthetic ring around two strokes: the ring
    /// must be gone while the strokes survive. The ported routine was checked
    /// against leptonica 1.87.0's own output byte for byte (a C probe links the
    /// same algorithm from `.oracle/prefix`), so this pins the visible
    /// behaviour rather than re-deriving the counts.
    #[test]
    fn remove_enclosing_circle_drops_the_ring_and_keeps_the_strokes() {
        const W: i32 = 64;
        const H: i32 = 64;
        let mut pix = PixBinary::new(W, H);
        // A ring of radius ~20-21 around (32, 32), plus two vertical strokes.
        for y in 0..H {
            for x in 0..W {
                let d2 = (x - 32) * (x - 32) + (y - 32) * (y - 32);
                if (18 * 18..=21 * 21).contains(&d2) {
                    pix.set(x, y);
                }
            }
        }
        for y in 26..38 {
            pix.set(28, y);
            pix.set(36, y);
        }
        let before = pix.count_black();
        let cleaned = PixBinary::remove_enclosing_circle(&pix).expect("the ring is stripped");
        assert_eq!((cleaned.width, cleaned.height), (W, H));
        let after = cleaned.count_black();
        assert!(after < before, "the ring is removed: {before} -> {after}");
        // The ring's leftmost pixels (x < 14) are gone; the strokes at x=28/36
        // are not.
        let ring_left = (0..H).filter(|&y| cleaned.get(11, y) != 0).count();
        assert_eq!(ring_left, 0, "no ring pixel survives at x=11");
        let stroke_col = (26..38).filter(|&y| cleaned.get(28, y) != 0).count();
        assert!(stroke_col > 0, "the interior strokes survive");
    }
}
