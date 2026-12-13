//! `DIR128` (ccstruct/mod128.h, ccstruct/mod128.cpp) — a direction in 128ths of
//! a turn, which the outline rotation works in.
//!
//! The C++ keeps a table of the unit vector for every 128th of a turn, scaled
//! by `DIRSCALE`, and quantises a vector by binary-searching for where its
//! *cross product* with the table changes sign. The port builds the table from
//! the same formula (the C++ hard-codes the same values) and searches the same
//! way.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

/// `MODULUS` (mod128.h:26): the range of directions.
pub const MODULUS: i32 = 128;
/// `DIRBITS` (mod128.h:27): the bits of a direction.
pub const DIRBITS: i32 = 7;
/// `DIRSCALE` (mod128.h:28): the length of the table's vectors.
pub const DIRSCALE: i32 = 1000;

/// `idirtab` (mod128.cpp:20): the unit vector for each 128th of a turn, as
/// `DIRSCALE` times the cosine and sine of the angle, truncated — which is what
/// the C++'s literal table holds (its first entries are 1000,0 / 998,49 /
/// 995,98 and its last is 998,-49).
pub fn dir_table() -> [(i32, i32); MODULUS as usize] {
    let mut table = [(0i32, 0i32); MODULUS as usize];
    for (i, entry) in table.iter_mut().enumerate() {
        let angle = 2.0 * std::f64::consts::PI * (i as f64) / f64::from(MODULUS);
        *entry = (
            (f64::from(DIRSCALE) * angle.cos()).trunc() as i32,
            (f64::from(DIRSCALE) * angle.sin()).trunc() as i32,
        );
    }
    table
}

/// `DIR128` (mod128.h:30): a direction held modulo `MODULUS`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dir128 {
    /// The C++'s `dir` — the direction itself.
    pub dir: i8,
}

impl Dir128 {
    /// `DIR128(int16_t value)` (mod128.h:34): assign with modulo arithmetic.
    pub fn from_i16(value: i16) -> Self {
        let mut value = i32::from(value) % MODULUS;
        if value < 0 {
            value += MODULUS;
        }
        Dir128 { dir: value as i8 }
    }

    /// `DIR128(const FCOORD fc)` (mod128.cpp:51): quantise a vector. The
    /// comparison is the C++'s `dirtab[current] * fc`, and `ICOORD::operator*`
    /// is the cross product (points.h:124), so it tests which side of each
    /// table vector the direction falls on.
    pub fn from_fcoord(x: f64, y: f64) -> Self {
        if y == 0.0 {
            return Dir128 {
                dir: if x >= 0.0 { 0 } else { (MODULUS / 2) as i8 },
            };
        }
        let table = dir_table();
        let (mut low, mut high) = (0i32, MODULUS);
        loop {
            let current = (high + low) / 2;
            let (xi, yi) = table[current as usize];
            let cross = f64::from(xi) * y - f64::from(yi) * x;
            if cross >= 0.0 {
                low = current;
            } else {
                high = current;
            }
            if high - low <= 1 {
                break;
            }
        }
        Dir128 { dir: low as i8 }
    }

    /// `DIR128::operator-` (mod128.h:53): the signed difference, wrapped into
    /// `[-MODULUS/2, MODULUS/2]`.
    pub fn wrapped_sub(self, other: Dir128) -> i16 {
        let mut result = i32::from(self.dir) - i32::from(other.dir);
        if result > MODULUS / 2 {
            result -= MODULUS;
        } else if result < -MODULUS / 2 {
            result += MODULUS;
        }
        result as i16
    }

    /// `DIR128::get_dir` (mod128.h:79).
    pub fn get_dir(self) -> i8 {
        self.dir
    }

    /// `C_OUTLINE::set_step(stepindex, DIR128)` (coutln.h:125): the chain code
    /// a direction packs into — the top `DIRBITS - 2` bits of the direction,
    /// which is what `step_coords` is indexed by.
    pub fn chain_code(self) -> i8 {
        self.dir >> (DIRBITS - 2)
    }

    /// `C_OUTLINE::step_dir` (coutln.h:139): the direction a chain code reads
    /// back as.
    pub fn from_chain_code(code: i8) -> Dir128 {
        Dir128::from_i16(i16::from(code) << (DIRBITS - 2))
    }
}

/// `DIR128::operator+` (mod128.h:66): the sum with modulo arithmetic.
impl std::ops::Add for Dir128 {
    type Output = Dir128;

    fn add(self, other: Dir128) -> Dir128 {
        Dir128::from_i16((i32::from(self.dir) + i32::from(other.dir)) as i16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_matches_the_cpp_literals() {
        let t = dir_table();
        // The values the C++ hard-codes at the start, the quarter turns and the
        // last entry.
        assert_eq!(t[0], (1000, 0));
        assert_eq!(t[1], (998, 49));
        assert_eq!(t[2], (995, 98));
        assert_eq!(t[3], (989, 146));
        assert_eq!(t[32], (0, 1000));
        assert_eq!(t[64], (-1000, 0));
        assert_eq!(t[96], (0, -1000));
        assert_eq!(t[127], (998, -49));
    }

    #[test]
    fn the_cardinal_vectors_quantise_to_their_quarter_turns() {
        assert_eq!(Dir128::from_fcoord(1.0, 0.0).get_dir(), 0, "right");
        assert_eq!(Dir128::from_fcoord(0.0, 1.0).get_dir(), 32, "up");
        assert_eq!(Dir128::from_fcoord(-1.0, 0.0).get_dir(), 64, "left");
        assert_eq!(Dir128::from_fcoord(0.0, -1.0).get_dir(), 96, "down");
    }

    /// The rotation relies on this: a direction taken from a step vector, turned
    /// by half a turn (`+= 64`) and read as a chain code, gives back the step
    /// that was walked. `step_coords` is {(-1,0), (0,-1), (1,0), (0,1)}.
    #[test]
    fn a_step_vector_maps_back_to_its_own_chain_code() {
        let steps = [(-1.0, 0.0), (0.0, -1.0), (1.0, 0.0), (0.0, 1.0)];
        for (code, (dx, dy)) in steps.iter().enumerate() {
            let dir = Dir128::from_fcoord(*dx, *dy);
            let turned = dir + Dir128::from_i16(64);
            assert_eq!(
                turned.chain_code() as usize,
                code,
                "the direction {dir:?} turns into the step {code}"
            );
        }
    }

    #[test]
    fn modular_arithmetic_wraps_both_ways() {
        assert_eq!(Dir128::from_i16(130).get_dir(), 2);
        assert_eq!(Dir128::from_i16(-2).get_dir(), 126);
        assert_eq!((Dir128::from_i16(64) + Dir128::from_i16(64)).get_dir(), 0);
        // The signed difference is wrapped to half a turn either way.
        assert_eq!(Dir128::from_i16(10).wrapped_sub(Dir128::from_i16(120)), 18);
        assert_eq!(Dir128::from_i16(120).wrapped_sub(Dir128::from_i16(10)), -18);
    }

    #[test]
    fn chain_codes_round_trip() {
        for code in 0..4i8 {
            let dir = Dir128::from_chain_code(code);
            assert_eq!(dir.get_dir(), code << (DIRBITS - 2));
            assert_eq!(dir.chain_code(), code);
        }
    }
}
