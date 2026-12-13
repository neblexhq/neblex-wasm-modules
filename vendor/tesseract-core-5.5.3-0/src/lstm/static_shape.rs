// Port of src/lstm/static_shape.h — the 5-int tensor shape descriptor the
// Input layer serializes.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::serialis::{SerialError, TFile};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LossType {
    #[default]
    None,
    Ctc,
    Softmax,
    Logistic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaticShape {
    pub batch: i32,
    pub height: i32,
    pub width: i32,
    pub depth: i32,
    pub loss: LossType,
}

impl StaticShape {
    /// `DeSerialize`: batch, height, width, depth, loss as int32s.
    pub fn deserialize(fp: &mut TFile) -> Result<Self, SerialError> {
        let batch = fp.deserialize_int::<i32>()?;
        let height = fp.deserialize_int::<i32>()?;
        let width = fp.deserialize_int::<i32>()?;
        let depth = fp.deserialize_int::<i32>()?;
        let tmp = fp.deserialize_int::<i32>()?;
        let loss = match tmp {
            1 => LossType::Ctc,
            2 => LossType::Softmax,
            3 => LossType::Logistic,
            _ => LossType::None,
        };
        Ok(StaticShape {
            batch,
            height,
            width,
            depth,
            loss,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_five_int32s() {
        let mut raw = Vec::new();
        for v in [1i32, 36, 0, 1, 0] {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        let mut fp = TFile::open_bytes(raw);
        let s = StaticShape::deserialize(&mut fp).unwrap();
        assert_eq!(
            s,
            StaticShape {
                batch: 1,
                height: 36,
                width: 0,
                depth: 1,
                loss: LossType::None
            }
        );
    }
}
