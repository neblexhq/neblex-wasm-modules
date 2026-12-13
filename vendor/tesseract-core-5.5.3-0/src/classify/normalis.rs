//! `DENORM` (ccstruct/normalis.h/.cpp), restricted to the OSD path.
//!
//! OSD normalizes a blob with `block=nullptr`, `predecessor=nullptr` and no
//! section maps (osdetect.cpp:343), and the feature extractor then builds two
//! more local denorms on top of `blob.denorm()` (intfx.cpp:137-153). The block
//! rotation and non-linear maps are therefore not reachable here; the affine
//! `LocalNormTransform`/`LocalNormBlob` pair is all that runs.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::trand::int_cast_rounded;

use super::blobs::{FCoord, TBlob};

/// `kBlnXHeight` (normalis.h:35).
pub const K_BLN_X_HEIGHT: i32 = 128;
/// `kBlnBaselineOffset` (normalis.h:36).
pub const K_BLN_BASELINE_OFFSET: i32 = 64;
/// `kBlnCellHeight` (normalis.h:34).
pub const K_BLN_CELL_HEIGHT: i32 = 256;

/// `DENORM` (normalis.h:44). `rotation` is the deep-copied FCOORD.
#[derive(Clone, Debug, Default)]
pub struct Denorm {
    pub rotation: Option<FCoord>,
    pub predecessor: Option<Box<Denorm>>,
    pub x_origin: f32,
    pub y_origin: f32,
    pub x_scale: f32,
    pub y_scale: f32,
    pub final_xshift: f32,
    pub final_yshift: f32,
}

impl Denorm {
    /// `DENORM::SetupNormalization` (normalis.cpp:98) with `block=nullptr`
    /// and no section maps.
    #[allow(clippy::too_many_arguments)] // one argument per C++ parameter
    pub fn setup(
        rotation: Option<FCoord>,
        predecessor: Option<&Denorm>,
        x_origin: f32,
        y_origin: f32,
        x_scale: f32,
        y_scale: f32,
        final_xshift: f32,
        final_yshift: f32,
    ) -> Self {
        Denorm {
            rotation,
            predecessor: predecessor.map(|p| Box::new(p.clone())),
            x_origin,
            y_origin,
            x_scale,
            y_scale,
            final_xshift,
            final_yshift,
        }
    }

    /// `DENORM::LocalNormTransform(FCOORD)` (normalis.cpp:316).
    pub fn local_norm_transform(&self, pt: FCoord) -> FCoord {
        let mut translated = FCoord::new(pt.x - self.x_origin, pt.y - self.y_origin);
        translated.x *= self.x_scale;
        translated.y *= self.y_scale;
        if let Some(rot) = self.rotation {
            translated.rotate(rot);
        }
        FCoord::new(
            translated.x + self.final_xshift,
            translated.y + self.final_yshift,
        )
    }

    /// `DENORM::LocalNormTransform(TPOINT)` (normalis.cpp:309): round the
    /// float result back to integers.
    pub fn local_norm_transform_point(&self, x: i32, y: i32) -> (i32, i32) {
        let r = self.local_norm_transform(FCoord::new(x as f32, y as f32));
        (
            int_cast_rounded(f64::from(r.x)),
            int_cast_rounded(f64::from(r.y)),
        )
    }

    /// `DENORM::RootDenorm` (normalis.h:246).
    pub fn root_denorm(&self) -> &Denorm {
        match &self.predecessor {
            Some(p) => p.root_denorm(),
            None => self,
        }
    }

    /// `DENORM::NormTransform` (normalis.cpp:346). `first_norm` stops the
    /// predecessor walk; the block rotation is never present in this port.
    pub fn norm_transform(&self, first_norm: &Denorm, pt: FCoord) -> FCoord {
        let src = if std::ptr::eq(first_norm, self) {
            pt
        } else {
            match &self.predecessor {
                Some(p) => p.norm_transform(first_norm, pt),
                None => pt,
            }
        };
        self.local_norm_transform(src)
    }

    /// `DENORM::LocalDenormTransform(FCOORD)` (normalis.cpp:369).
    pub fn local_denorm_transform(&self, pt: FCoord) -> FCoord {
        let mut rotated = FCoord::new(pt.x - self.final_xshift, pt.y - self.final_yshift);
        if let Some(rot) = self.rotation {
            rotated.rotate(FCoord::new(rot.x, -rot.y));
        }
        FCoord::new(
            rotated.x / self.x_scale + self.x_origin,
            rotated.y / self.y_scale + self.y_origin,
        )
    }

    /// `DENORM::DenormTransform(nullptr, ...)` (normalis.cpp:379): invert this
    /// transform and every predecessor.
    pub fn denorm_transform_all(&self, pt: FCoord) -> FCoord {
        let o = self.local_denorm_transform(pt);
        match &self.predecessor {
            Some(p) => p.denorm_transform_all(o),
            None => o,
        }
    }

    /// `DENORM::DenormTransform(FCOORD)` (normalis.cpp:379).
    pub fn denorm_transform(&self, last_denorm: &Denorm, pt: FCoord) -> FCoord {
        let mut original = self.local_denorm_transform(pt);
        if !std::ptr::eq(last_denorm, self) {
            if let Some(p) = &self.predecessor {
                original = p.denorm_transform(last_denorm, original);
            }
        }
        original
    }

    /// `DENORM::LocalNormBlob` (normalis.cpp:420): the integer Move/Scale/
    /// Rotate sequence, which is what `TBLOB::Normalize` actually uses.
    pub fn local_norm_blob(&self, blob: &mut TBlob) {
        blob.move_by(
            -int_cast_rounded(f64::from(self.x_origin)),
            -int_cast_rounded(f64::from(self.y_origin)),
        );
        if self.y_scale != 1.0f32 {
            blob.scale(self.y_scale);
        }
        if let Some(rot) = self.rotation {
            blob.rotate(rot);
        }
        blob.move_by(
            int_cast_rounded(f64::from(self.final_xshift)),
            int_cast_rounded(f64::from(self.final_yshift)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_norm_matches_translate_scale_shift() {
        let d = Denorm::setup(None, None, 10.0, 20.0, 2.0, 3.0, 128.0, 64.0);
        let p = d.local_norm_transform(FCoord::new(11.0, 21.0));
        assert_eq!(p, FCoord::new(130.0, 67.0));
        let q = d.local_denorm_transform(p);
        assert!((q.x - 11.0).abs() < 1e-4 && (q.y - 21.0).abs() < 1e-4);
    }

    #[test]
    fn rotation_is_applied_after_scaling() {
        // Quarter turn: (x,y) -> (-y,x) after scaling.
        let d = Denorm::setup(
            Some(FCoord::new(0.0, 1.0)),
            None,
            0.0,
            0.0,
            1.0,
            1.0,
            0.0,
            0.0,
        );
        let p = d.local_norm_transform(FCoord::new(3.0, 4.0));
        assert_eq!(p, FCoord::new(-4.0, 3.0));
    }

    #[test]
    fn predecessor_chain_inverts() {
        let base = Denorm::setup(None, None, 5.0, 7.0, 2.0, 2.0, 0.0, 0.0);
        let child = Denorm::setup(None, Some(&base), 3.0, 4.0, 0.5, 0.5, 10.0, 20.0);
        let src = FCoord::new(9.0, 11.0);
        let fwd = child.norm_transform(child.root_denorm(), src);
        let back = child.denorm_transform(child.root_denorm(), fwd);
        assert!((back.x - src.x).abs() < 1e-3 && (back.y - src.y).abs() < 1e-3);
    }
}
