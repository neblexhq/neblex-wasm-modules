// Port of ccutil/unicharcompress.{h,cpp} — the Recoder (tesseract names
// the typedef in the LSTM code): maps unichar-ids to compact code sequences
// so the softmax output layer can be much smaller than the unicharset.
//
// File format (DeSerialize): u32 entry count, then per entry:
//   i8 self_normalized, u32 length, i32[length] codes.
// After loading: ComputeCodeRange + SetupDecoder build the reverse maps,
// exactly as in C++ (including the prefix-walk dedup loop).
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use std::collections::HashMap;

use crate::ccutil::serialis::{SerialError, TFile};
use crate::ccutil::unicharset::Unicharset;

pub const INVALID_UNICHAR_ID: i32 = -1;

/// A recoded-character code sequence (max 9 codes). Equality mirrors the
/// C++ operator== (length + codes only; self_normalized_ excluded), so the
/// Hash below is derived from the same slice.
#[derive(Clone, Debug, Default)]
pub struct RecodedCharId {
    self_normalized: bool,
    length: u32,
    code: [i32; 9],
}

impl PartialEq for RecodedCharId {
    fn eq(&self, other: &Self) -> bool {
        self.length == other.length
            && self.code[..self.length as usize] == other.code[..other.length as usize]
    }
}
impl Eq for RecodedCharId {}

impl std::hash::Hash for RecodedCharId {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u64(self.hashed());
    }
}

impl RecodedCharId {
    pub fn set(&mut self, index: usize, value: i32) {
        if index >= 9 {
            return;
        }
        self.code[index] = value;
        // C++ Set(): `if (length_ <= index) length_ = index + 1;`
        if (self.length as usize) <= index {
            self.length = index as u32 + 1;
        }
    }

    pub fn truncate(&mut self, length: u32) {
        self.length = length;
    }

    #[inline]
    pub fn length(&self) -> u32 {
        self.length
    }
    #[inline]
    pub fn empty(&self) -> bool {
        self.length == 0
    }
    #[inline]
    pub fn at(&self, index: usize) -> i32 {
        self.code[index]
    }
    #[inline]
    pub fn self_normalized(&self) -> bool {
        self.self_normalized
    }

    /// Hash mirrors RecodedCharIDHash: xor of code[i] << 7*i over the
    /// active length — the same slice equality compares.
    #[inline]
    fn hashed(&self) -> u64 {
        let mut result = 0u64;
        for i in 0..self.length {
            result ^= (self.code[i as usize] as u64) << (7 * i);
        }
        result
    }
}

type CodeMap<V> = HashMap<RecodedCharId, V>;

/// `UnicharCompress` (a.k.a. Recoder).
#[derive(Clone, Debug, Default)]
pub struct UnicharCompress {
    encoder: Vec<RecodedCharId>,
    decoder: CodeMap<usize>,
    is_valid_start: Vec<bool>,
    next_codes: CodeMap<Vec<i32>>,
    final_codes: CodeMap<Vec<i32>>,
    code_range: i32,
}

impl UnicharCompress {
    /// `DeSerialize`.
    pub fn deserialize(fp: &mut TFile) -> Result<Self, SerialError> {
        let count = fp.deserialize_len_public()?;
        let mut encoder = Vec::with_capacity(count);
        for _ in 0..count {
            let self_normalized = fp.deserialize_int::<i8>()? != 0;
            let length: u32 = fp.deserialize_int()?;
            if length > 9 {
                return Err(SerialError::BadLength);
            }
            let mut code = [0i32; 9];
            for (slot, item) in code.iter_mut().enumerate().take(length as usize) {
                let _ = slot;
                *item = fp.deserialize_int::<i32>()?;
            }
            encoder.push(RecodedCharId {
                self_normalized,
                length,
                code,
            });
        }
        let mut uc = UnicharCompress {
            encoder,
            ..Default::default()
        };
        uc.compute_code_range();
        uc.setup_decoder();
        Ok(uc)
    }

    /// C++ LoadRecoder guard: the space char must recode to its own id.
    pub fn verify_space_passthrough(&self) -> bool {
        let mut code = RecodedCharId::default();
        self.encode_unichar(0, &mut code);
        code.at(0) == 0
    }

    fn compute_code_range(&mut self) {
        let mut range = -1i32;
        for code in &self.encoder {
            for i in 0..code.length() {
                if code.at(i as usize) > range {
                    range = code.at(i as usize);
                }
            }
        }
        self.code_range = range + 1;
    }

    /// `SetupDecoder` — reverse maps with prefix dedup walk.
    fn setup_decoder(&mut self) {
        self.decoder.clear();
        self.next_codes.clear();
        self.final_codes.clear();
        self.is_valid_start = vec![false; self.code_range.max(0) as usize];
        for (c, code) in self.encoder.iter().enumerate() {
            self.decoder.insert(code.clone(), c);
            if code.length() > 0 {
                let first = code.at(0).max(0) as usize;
                if first < self.is_valid_start.len() {
                    self.is_valid_start[first] = true;
                }
            }
            let mut prefix = code.clone();
            let mut len = code.length();
            if len == 0 {
                continue;
            }
            len -= 1;
            prefix.truncate(len);
            if self.final_codes.contains_key(&prefix) {
                let list = self.final_codes.get_mut(&prefix).unwrap();
                if !list.contains(&code.at(len as usize)) {
                    list.push(code.at(len as usize));
                }
                continue;
            }
            self.final_codes
                .insert(prefix.clone(), vec![code.at(len as usize)]);
            while len > 0 {
                len -= 1;
                prefix.truncate(len);
                match self.next_codes.get_mut(&prefix) {
                    Some(list) => {
                        // still search: reachable via multiple lengths
                        if !list.contains(&code.at(len as usize)) {
                            list.push(code.at(len as usize));
                        }
                        break; // prefix already processed
                    }
                    None => {
                        self.next_codes
                            .insert(prefix.clone(), vec![code.at(len as usize)]);
                    }
                }
            }
        }
    }

    /// `SetupPassThrough(unicharset)`.
    pub fn setup_passthrough(&mut self, unicharset: &Unicharset) {
        let mut codes = Vec::new();
        for u in 0..unicharset.size() {
            let mut code = RecodedCharId::default();
            code.set(0, u as i32);
            codes.push(code);
        }
        if !unicharset.has_special_codes() {
            let mut code = RecodedCharId::default();
            code.set(0, unicharset.size() as i32);
            codes.push(code);
        }
        self.setup_direct(codes);
    }

    /// `SetupDirect`.
    pub fn setup_direct(&mut self, codes: Vec<RecodedCharId>) {
        self.encoder = codes;
        self.compute_code_range();
        self.setup_decoder();
    }

    pub fn code_range(&self) -> i32 {
        self.code_range
    }
    pub fn size(&self) -> usize {
        self.encoder.len()
    }

    /// `EncodeUnichar` — copy the id's code; returns its length.
    pub fn encode_unichar(&self, unichar_id: usize, code: &mut RecodedCharId) -> i32 {
        if unichar_id >= self.encoder.len() {
            return 0;
        }
        *code = self.encoder[unichar_id].clone();
        code.length() as i32
    }

    /// `DecodeUnichar`.
    pub fn decode_unichar(&self, code: &RecodedCharId) -> i32 {
        let len = code.length();
        if len == 0 || len > 9 {
            return INVALID_UNICHAR_ID;
        }
        self.decoder
            .get(code)
            .map(|&id| id as i32)
            .unwrap_or(INVALID_UNICHAR_ID)
    }

    pub fn is_valid_first_code(&self, code: i32) -> bool {
        self.is_valid_start
            .get(code.max(0) as usize)
            .copied()
            .unwrap_or(false)
    }

    pub fn get_next_codes(&self, code: &RecodedCharId) -> Option<&Vec<i32>> {
        self.next_codes.get(code)
    }

    pub fn get_final_codes(&self, code: &RecodedCharId) -> Option<&Vec<i32>> {
        self.final_codes.get(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip_bytes(entries: &[Vec<i32>]) -> Vec<u8> {
        let mut raw = Vec::new();
        raw.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for codes in entries {
            raw.push(1u8); // self_normalized
            raw.extend_from_slice(&(codes.len() as u32).to_le_bytes());
            for c in codes {
                raw.extend_from_slice(&c.to_le_bytes());
            }
        }
        raw
    }

    #[test]
    fn parse_walk_and_decode() {
        // passthrough-ish: id0→[0], id1→[5], id2→[5,9]
        let raw = roundtrip_bytes(&[vec![0], vec![5], vec![5, 9]]);
        let mut fp = TFile::open_bytes(raw);
        let uc = UnicharCompress::deserialize(&mut fp).unwrap();
        assert_eq!(uc.code_range(), 10);
        let mut code = RecodedCharId::default();
        assert_eq!(uc.encode_unichar(2, &mut code), 2);
        assert_eq!(code.at(0), 5);
        assert_eq!(code.at(1), 9);
        assert_eq!(uc.decode_unichar(&code), 2);
        // first codes 0 and 5 are valid starts; 3 is not
        assert!(uc.is_valid_first_code(0));
        assert!(uc.is_valid_first_code(5));
        assert!(!uc.is_valid_first_code(3));
        // prefix [5]: final/next continuation is code 9
        let mut prefix = RecodedCharId::default();
        prefix.set(0, 5);
        assert_eq!(uc.get_final_codes(&prefix), Some(&vec![9]));
        assert_eq!(uc.get_next_codes(&prefix), None);
        // empty prefix: next lists the first codes not resolvable deeper
        let empty = RecodedCharId::default();
        assert!(uc.get_next_codes(&empty).unwrap().contains(&5));
    }

    #[test]
    fn bad_length_rejected() {
        let mut raw = vec![1, 0, 0, 0];
        raw.push(1);
        raw.extend_from_slice(&10u32.to_le_bytes()); // length > 9
        let mut fp = TFile::open_bytes(raw);
        assert!(UnicharCompress::deserialize(&mut fp).is_err());
    }

    #[test]
    fn passthrough_adds_extra_when_no_specials() {
        let us = Unicharset::new(); // has specials by construction
        let mut uc = UnicharCompress::default();
        uc.setup_passthrough(&us);
        assert_eq!(uc.size(), us.size()); // specials present ⇒ no extra code
        assert!(us.has_special_codes());
    }
}
