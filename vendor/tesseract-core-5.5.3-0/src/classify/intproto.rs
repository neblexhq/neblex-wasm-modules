//! Integer templates (`classify/intproto.h`) and the `ReadIntTemplates`
//! deserializer (`classify/intproto.cpp:630-858`).
//!
//! Only the subset needed by the OSD static classifier is modelled: the class
//! pruners, the per-class proto sets/proto lengths/config lengths, and the
//! feature quantisation helpers. The trailing font tables of inttemp v4/v5 are
//! kept as raw bytes — matching never consults them when there is no shape
//! table.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::serialis::{SerialError, TFile};
use crate::ccutil::trand::clip_to_range;

/// `PROTOS_PER_PROTO_SET` (intproto.h:48).
pub const PROTOS_PER_PROTO_SET: usize = 64;
/// `MAX_PROTO_SETS`/`MAX_NUM_PROTO_SETS` (intproto.h:49-50).
pub const MAX_NUM_PROTO_SETS: usize = 8;
/// `MAX_NUM_PROTOS` (intproto.h:47).
pub const MAX_NUM_PROTOS: usize = 512;
/// `NUM_PP_PARAMS` (intproto.h:51).
pub const NUM_PP_PARAMS: usize = 3;
/// `NUM_PP_BUCKETS` (intproto.h:52).
pub const NUM_PP_BUCKETS: usize = 64;
/// `NUM_CP_BUCKETS` (intproto.h:53).
pub const NUM_CP_BUCKETS: usize = 24;
/// `CLASSES_PER_CP` (intproto.h:54).
pub const CLASSES_PER_CP: usize = 32;
/// `NUM_BITS_PER_CLASS` (intproto.h:55).
pub const NUM_BITS_PER_CLASS: usize = 2;
/// `CLASS_PRUNER_CLASS_MASK` (intproto.h:56).
pub const CLASS_PRUNER_CLASS_MASK: u32 = (1 << NUM_BITS_PER_CLASS) - 1;
/// `MAX_NUM_CONFIGS` (intproto.h:46).
pub const MAX_NUM_CONFIGS: usize = 64;
/// `MAX_PROTO_INDEX` (intproto.h:44).
pub const MAX_PROTO_INDEX: usize = 24;
/// `WERDS_PER_PP_VECTOR` = (64 + 31)/32 (intproto.h:64).
pub const WERDS_PER_PP_VECTOR: usize = 2;
/// `WERDS_PER_CP_VECTOR` = (32*2)/32 (intproto.h:61-63).
pub const WERDS_PER_CP_VECTOR: usize = 2;
/// Words per class config vector for the current format.
pub const WERDS_PER_CONFIG_VEC: usize = 2;
/// Old (version 2) format.
const OLD_MAX_NUM_CONFIGS: usize = 32;
const OLD_WERDS_PER_CONFIG_VEC: usize = 1;
/// `MAX_CUTOFF` (cutoffs.cpp:31).
pub const MAX_CUTOFF: u16 = 1000;

/// `INT_PROTO_STRUCT` (intproto.h:79): one quantised prototype.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntProto {
    pub a: i8,
    pub b: u8,
    pub c: i8,
    pub angle: u8,
    /// `Configs[WERDS_PER_CONFIG_VEC]`.
    pub configs: [u32; WERDS_PER_CONFIG_VEC],
}

/// `PROTO_SET_STRUCT` (intproto.h:87): `PROTO_PRUNER` + 64 prototypes.
#[derive(Clone, Debug, Default)]
pub struct ProtoSet {
    /// `ProtoPruner[NUM_PP_PARAMS][NUM_PP_BUCKETS][WERDS_PER_PP_VECTOR]`.
    pub proto_pruner: Vec<u32>,
    pub protos: Vec<IntProto>,
}

/// `INT_CLASS_STRUCT` (intproto.h:97).
#[derive(Clone, Debug, Default)]
pub struct IntClass {
    pub num_protos: u16,
    pub num_proto_sets: u8,
    pub num_configs: u8,
    pub proto_sets: Vec<ProtoSet>,
    pub proto_lengths: Vec<u8>,
    pub config_lengths: Vec<u16>,
    pub font_set_id: i32,
}

/// `INT_TEMPLATES_STRUCT` (intproto.h:108).
#[derive(Clone, Debug, Default)]
pub struct IntTemplates {
    pub num_classes: u32,
    pub num_class_pruners: u32,
    pub classes: Vec<Option<IntClass>>,
    /// One `CLASS_PRUNER_STRUCT` per pruner set, each a flat
    /// `NUM_CP_BUCKETS^3 * WERDS_PER_CP_VECTOR` word array.
    pub class_pruners: Vec<Vec<u32>>,
    /// Unparsed font info/sets after the classes (inttemp v4+). Kept so the
    /// loader's end offset is observable by tests.
    pub trailing: Vec<u8>,
}

/// Words in one `CLASS_PRUNER_STRUCT`.
pub const CLASS_PRUNER_WORDS: usize =
    NUM_CP_BUCKETS * NUM_CP_BUCKETS * NUM_CP_BUCKETS * WERDS_PER_CP_VECTOR;
/// Words in one `PROTO_PRUNER`.
pub const PROTO_PRUNER_WORDS: usize = NUM_PP_PARAMS * NUM_PP_BUCKETS * WERDS_PER_PP_VECTOR;
/// Bytes consumed by one `PROTO_SET_STRUCT` on disk.
pub const PROTO_SET_BYTES: usize =
    PROTO_PRUNER_WORDS * 4 + PROTOS_PER_PROTO_SET * (1 + 1 + 1 + 1 + WERDS_PER_CONFIG_VEC * 4);

/// `MaxNumIntProtosIn` (intproto.h:147).
pub fn max_num_int_protos_in(class: &IntClass) -> usize {
    class.num_proto_sets as usize * PROTOS_PER_PROTO_SET
}

/// `ReadIntTemplates` (intproto.cpp:630).
///
/// Versions < 2 need the old class-index → class-id remapping; osd.traineddata
/// is version 4, so that path is rejected explicitly rather than guessed.
pub fn read_int_templates(fp: &mut TFile) -> Result<IntTemplates, SerialError> {
    let _unicharset_size: u32 = fp.deserialize_int()?;
    let mut version_id: i32 = fp.deserialize_int()?;
    let num_class_pruners: u32 = fp.deserialize_int()?;
    let num_classes: u32 = if version_id < 0 {
        version_id = -version_id;
        fp.deserialize_int()?
    } else {
        version_id as u32
    };
    if version_id < 2 {
        // The old format stores an index table and converts the class pruners
        // bit-by-bit (intproto.cpp:674-756). No shipped osd model uses it.
        return Err(SerialError::BadLength);
    }
    let max_num_configs = if version_id < 3 {
        OLD_MAX_NUM_CONFIGS
    } else {
        MAX_NUM_CONFIGS
    };
    let werds_per_config_vec = if version_id < 3 {
        OLD_WERDS_PER_CONFIG_VEC
    } else {
        WERDS_PER_CONFIG_VEC
    };

    let mut templates = IntTemplates {
        num_classes,
        num_class_pruners,
        classes: vec![None; num_classes as usize],
        class_pruners: Vec::with_capacity(num_class_pruners as usize),
        trailing: Vec::new(),
    };

    for _ in 0..num_class_pruners {
        let mut words = vec![0u32; CLASS_PRUNER_WORDS];
        for w in &mut words {
            *w = fp.deserialize_int()?;
        }
        templates.class_pruners.push(words);
    }

    for i in 0..num_classes as usize {
        let num_protos: u16 = fp.deserialize_int()?;
        let num_proto_sets: u8 = fp.deserialize_int()?;
        let num_configs: u8 = fp.deserialize_int()?;
        let num_configs_on_disk = if version_id < 4 {
            max_num_configs
        } else {
            num_configs as usize
        };
        let mut config_lengths = vec![0u16; num_configs_on_disk];
        for c in &mut config_lengths {
            *c = fp.deserialize_int()?;
        }
        let mut class = IntClass {
            num_protos,
            num_proto_sets,
            num_configs,
            proto_sets: Vec::with_capacity(num_proto_sets as usize),
            proto_lengths: Vec::new(),
            config_lengths,
            font_set_id: -1,
        };
        let max_protos = max_num_int_protos_in(&class);
        if max_protos > 0 {
            class.proto_lengths = vec![0u8; max_protos];
            for l in &mut class.proto_lengths {
                *l = fp.deserialize_int()?;
            }
        }
        for _ in 0..num_proto_sets {
            let mut proto_pruner = vec![0u32; PROTO_PRUNER_WORDS];
            for w in &mut proto_pruner {
                *w = fp.deserialize_int()?;
            }
            let mut protos = Vec::with_capacity(PROTOS_PER_PROTO_SET);
            for _ in 0..PROTOS_PER_PROTO_SET {
                let a: i8 = fp.deserialize_int()?;
                let b: u8 = fp.deserialize_int()?;
                let c: i8 = fp.deserialize_int()?;
                let angle: u8 = fp.deserialize_int()?;
                let mut configs = [0u32; WERDS_PER_CONFIG_VEC];
                for word in configs.iter_mut().take(werds_per_config_vec) {
                    *word = fp.deserialize_int()?;
                }
                protos.push(IntProto {
                    a,
                    b,
                    c,
                    angle,
                    configs,
                });
            }
            class.proto_sets.push(ProtoSet {
                proto_pruner,
                protos,
            });
        }
        if version_id < 4 {
            class.font_set_id = -1;
        } else {
            class.font_set_id = fp.deserialize_int()?;
        }
        templates.classes[i] = Some(class);
    }

    if version_id >= 4 {
        // The fontinfo/fontset tables follow; record their raw bytes. Matching
        // without a shape table never reads them (adaptmatch.cpp:1113-1165).
        let mut trailing = Vec::new();
        while fp.remaining_bytes() > 0 {
            trailing.push(fp.deserialize_int::<u8>()?);
        }
        templates.trailing = trailing;
    }

    Ok(templates)
}

/// `MapParam` (intproto.cpp:107): `floor((param + offset) * num_buckets)` with
/// the C++ float arithmetic before the double `floor`.
#[inline]
fn map_param(param: f32, offset: f32, num_buckets: i32) -> f64 {
    f64::from((param + offset) * num_buckets as f32).floor()
}

/// `Bucket8For` (intproto.cpp:387).
pub fn bucket8_for(param: f32, offset: f32, num_buckets: i32) -> u8 {
    let bucket = int_cast_rounded_map(param, offset, num_buckets);
    clip_to_range(bucket, 0, num_buckets - 1) as u8
}

/// `Bucket16For` (intproto.cpp:391).
pub fn bucket16_for(param: f32, offset: f32, num_buckets: i32) -> u16 {
    let bucket = int_cast_rounded_map(param, offset, num_buckets);
    clip_to_range(bucket, 0, num_buckets - 1) as u16
}

/// `CircBucketFor` (intproto.cpp:401).
pub fn circ_bucket_for(param: f32, offset: f32, num_buckets: i32) -> u8 {
    let bucket = int_cast_rounded_map(param, offset, num_buckets);
    (bucket.rem_euclid(num_buckets)) as u8
}

/// The C++ `IntCastRounded(double)` applied to the `floor` result. Kept
/// separate so the float/double boundary is explicit.
#[inline]
fn int_cast_rounded_map(param: f32, offset: f32, num_buckets: i32) -> i32 {
    // floor() already produced an integer double, but IntCastRounded adds 0.5
    // and truncates; for an integral value that is a no-op.
    map_param(param, offset, num_buckets) as i32
}

/// `INT_FEATURE_STRUCT` (intproto.h:120).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct IntFeature {
    pub x: u8,
    pub y: u8,
    pub theta: u8,
    pub cp_misses: i8,
}

impl IntFeature {
    /// `INT_FEATURE_STRUCT(const FCOORD &pos, uint8_t theta)`
    /// (intproto.cpp:199): `int16_t(pos + 0.5)` then clip to 0..255.
    pub fn from_pos(x: f32, y: f32, theta: u8) -> Self {
        let xi = (x + 0.5) as i16;
        let yi = (y + 0.5) as i16;
        IntFeature {
            x: clip_to_range(xi, 0, 255) as u8,
            y: clip_to_range(yi, 0, 255) as u8,
            theta,
            cp_misses: 0,
        }
    }

    /// `INT_FEATURE_STRUCT(int x, int y, int theta)` (intproto.cpp:205).
    pub fn from_ints(x: i32, y: i32, theta: i32) -> Self {
        IntFeature {
            x: clip_to_range(x, 0, 255) as u8,
            y: clip_to_range(y, 0, 255) as u8,
            theta: clip_to_range(theta, 0, 255) as u8,
            cp_misses: 0,
        }
    }
}

/// `FCOORD::binary_angle_plus_pi` (ccstruct/points.cpp:136): angle in 256ths
/// of a circle anticlockwise from (-1, 0).
pub fn binary_angle_plus_pi(radians: f64) -> u8 {
    let v = crate::ccutil::trand::int_cast_rounded(
        (radians + std::f64::consts::PI) * 128.0 / std::f64::consts::PI,
    );
    v.rem_euclid(256) as u8
}

/// `FCOORD::angle_from_direction` (points.cpp:141).
pub fn angle_from_direction(direction: u8) -> f64 {
    f64::from(direction) * std::f64::consts::PI / 128.0 - std::f64::consts::PI
}

/// `FCOORD::to_direction` for a float vector (points.cpp:123).
pub fn to_direction(x: f32, y: f32) -> u8 {
    binary_angle_plus_pi(f64::from(y.atan2(x)))
}

/// The `INT_CHAR_NORM_RANGE` look-up tables built by `InitIntegerFX`
/// (intfx.cpp:52-60). Kept for parity even though the polygonal path does not
/// need them.
pub fn feature_direction(theta: u8) -> (f32, f32) {
    let angle = f64::from(theta) * 2.0 * std::f64::consts::PI / 256.0 + std::f64::consts::PI;
    (angle.cos() as f32, angle.sin() as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantisation_matches_cpp_floor_and_round() {
        // (0.5 + 0.5) * 256 = 256 -> clipped to 255.
        assert_eq!(bucket8_for(0.5, 0.5, 256), 255);
        assert_eq!(bucket8_for(-0.5, 0.5, 256), 0);
        // Circular wraps into range.
        assert_eq!(circ_bucket_for(0.5, 0.5, 256), 0);
        assert_eq!(circ_bucket_for(0.499, 0.5, 256), 255);
    }

    #[test]
    fn int_feature_rounding_is_cpp_int16_truncation() {
        let f = IntFeature::from_pos(127.4, 127.6, 7);
        assert_eq!((f.x, f.y, f.theta), (127, 128, 7));
        let f = IntFeature::from_pos(-1.0, 300.0, 7);
        assert_eq!((f.x, f.y), (0, 255));
    }

    #[test]
    fn directions_match_cpp_cardinal_points() {
        // Direction 0 comes from (-1, 0) per binary_angle_plus_pi.
        assert_eq!(to_direction(-1.0, 0.0), 0);
        assert_eq!(to_direction(1.0, 0.0), 128);
        assert_eq!(to_direction(0.0, 1.0), 192);
        assert_eq!(to_direction(0.0, -1.0), 64);
    }
}
