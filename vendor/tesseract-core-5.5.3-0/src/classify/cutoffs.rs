//! `pffmtable` loading (`classify/cutoffs.cpp:41-70`).
//!
//! The table holds the expected number of features per class. The class
//! pruner uses it as a non-constant bias (`AdjustForExpectedNumFeatures`).
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::serialis::{SerialError, TFile};
use crate::ccutil::unicharset::Unicharset;

use super::intproto::MAX_CUTOFF;

/// `MAX_NUM_CLASSES` (dict/matchdefs.h:31).
pub const MAX_NUM_CLASSES: usize = 32767;

/// `ReadNewCutoffs` (cutoffs.cpp:41). Returns the class-id indexed table,
/// initialised to `MAX_CUTOFF` and overwritten by each `Class Cutoff` line.
pub fn read_new_cutoffs(fp: &mut TFile, unicharset: &Unicharset) -> Result<Vec<u16>, SerialError> {
    let mut cutoffs = vec![MAX_CUTOFF; MAX_NUM_CLASSES];
    while let Some(line) = fp.fgets(100) {
        let text = String::from_utf8_lossy(&line);
        let mut tokens = text.split_whitespace();
        let class = match tokens.next() {
            Some(c) => c,
            None => continue,
        };
        let cutoff: i32 = match tokens.next().and_then(|c| c.parse().ok()) {
            Some(c) => c,
            None => break,
        };
        let class_id = if class == "NULL" {
            unicharset.unichar_to_id(b" ")
        } else {
            unicharset.unichar_to_id(class.as_bytes())
        };
        if class_id >= 0 && (class_id as usize) < cutoffs.len() {
            cutoffs[class_id as usize] = cutoff as u16;
        }
    }
    Ok(cutoffs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_means_space_and_missing_lines_keep_max() {
        let mut u = Unicharset::new();
        u.unichar_insert(b"A", false);
        let mut f = TFile::open_bytes(b"NULL 7\nA 42\n".to_vec());
        let c = read_new_cutoffs(&mut f, &u).unwrap();
        assert_eq!(c[u.unichar_to_id(b" ") as usize], 7);
        assert_eq!(c[u.unichar_to_id(b"A") as usize], 42);
        assert_eq!(c[2], MAX_CUTOFF);
    }
}
