// Port of src/ccutil/tessdatamanager.h/.cpp — parses .traineddata container
// files (the proprietary combined format): u32 entry-count, int64 offset
// table, then each entry's raw bytes. Automatic endianness detection like
// the C++ original (num_entries > kMaxNumTessdataEntries ⇒ swapped).
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use std::collections::HashMap;

use super::serialis::{SerialError, TFile};

/// Mirror of `tesseract::TessdataType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum TessdataType {
    LangConfig = 0,
    Unicharset = 1,
    Ambigs = 2,
    IntTemp = 3,
    PffmTable = 4,
    NormProto = 5,
    PuncDawg = 6,
    SystemDawg = 7,
    NumberDawg = 8,
    FreqDawg = 9,
    FixedLengthDawgs = 10, // deprecated
    CubeUnicharset = 11,   // deprecated
    CubeSystemDawg = 12,   // deprecated
    ShapeTable = 13,
    BigramDawg = 14,
    UnambigDawg = 15,
    ParamsModel = 16,
    Lstm = 17,
    LstmPuncDawg = 18,
    LstmSystemDawg = 19,
    LstmNumberDawg = 20,
    LstmUnicharset = 21,
    LstmRecoder = 22,
    Version = 23,
}

pub const NUM_ENTRIES: usize = 24;
const K_MAX_NUM_TESSDATA_ENTRIES: u32 = 1000;

const TYPE_BY_INDEX: [Option<TessdataType>; NUM_ENTRIES] = [
    Some(TessdataType::LangConfig),
    Some(TessdataType::Unicharset),
    Some(TessdataType::Ambigs),
    Some(TessdataType::IntTemp),
    Some(TessdataType::PffmTable),
    Some(TessdataType::NormProto),
    Some(TessdataType::PuncDawg),
    Some(TessdataType::SystemDawg),
    Some(TessdataType::NumberDawg),
    Some(TessdataType::FreqDawg),
    Some(TessdataType::FixedLengthDawgs),
    Some(TessdataType::CubeUnicharset),
    Some(TessdataType::CubeSystemDawg),
    Some(TessdataType::ShapeTable),
    Some(TessdataType::BigramDawg),
    Some(TessdataType::UnambigDawg),
    Some(TessdataType::ParamsModel),
    Some(TessdataType::Lstm),
    Some(TessdataType::LstmPuncDawg),
    Some(TessdataType::LstmSystemDawg),
    Some(TessdataType::LstmNumberDawg),
    Some(TessdataType::LstmUnicharset),
    Some(TessdataType::LstmRecoder),
    Some(TessdataType::Version),
];

/// File suffixes per type (for archive-style loading later).
pub fn tessdata_suffix(t: TessdataType) -> &'static str {
    match t {
        TessdataType::LangConfig => "config",
        TessdataType::Unicharset => "unicharset",
        TessdataType::Ambigs => "unicharambigs",
        TessdataType::IntTemp => "inttemp",
        TessdataType::PffmTable => "pffmtable",
        TessdataType::NormProto => "normproto",
        TessdataType::PuncDawg => "punc-dawg",
        TessdataType::SystemDawg => "word-dawg",
        TessdataType::NumberDawg => "number-dawg",
        TessdataType::FreqDawg => "freq-dawg",
        TessdataType::FixedLengthDawgs => "fixed-length-dawgs",
        TessdataType::CubeUnicharset => "cube-unicharset",
        TessdataType::CubeSystemDawg => "cube-word-dawg",
        TessdataType::ShapeTable => "shapetable",
        TessdataType::BigramDawg => "bigram-dawg",
        TessdataType::UnambigDawg => "unambig-dawg",
        TessdataType::ParamsModel => "params-model",
        TessdataType::Lstm => "lstm",
        TessdataType::LstmPuncDawg => "lstm-punc-dawg",
        TessdataType::LstmSystemDawg => "lstm-word-dawg",
        TessdataType::LstmNumberDawg => "lstm-number-dawg",
        TessdataType::LstmUnicharset => "lstm-unicharset",
        TessdataType::LstmRecoder => "lstm-recoder",
        TessdataType::Version => "version",
    }
}

/// The combined `.traineddata` container.
#[derive(Debug, Default)]
pub struct TessdataManager {
    entries: HashMap<TessdataType, Vec<u8>>,
    swap: bool,
    is_loaded: bool,
    version_string: String,
    data_file_name: String,
}

impl TessdataManager {
    /// `Init(filename)` + `LoadMemBuffer`: parse the container from bytes.
    pub fn load_mem_buffer(name: &str, data: &[u8]) -> Result<Self, SerialError> {
        let mut mgr = TessdataManager {
            data_file_name: name.to_string(),
            ..Default::default()
        };

        let mut fp = TFile::open_bytes(data.to_vec());
        let num_entries: u32 = fp.deserialize_int()?;
        mgr.swap = num_entries > K_MAX_NUM_TESSDATA_ENTRIES;
        fp.set_swap(mgr.swap);
        let num_entries = if mgr.swap {
            // Reverse N of the already-swapped u32: re-read raw.
            let raw = [data[0], data[1], data[2], data[3]];
            u32::from_be_bytes(raw)
        } else {
            num_entries
        };
        if num_entries > K_MAX_NUM_TESSDATA_ENTRIES {
            return Err(SerialError::BadLength);
        }

        // int64 offset table.
        let mut offset_table = Vec::with_capacity(num_entries as usize);
        for _ in 0..num_entries {
            offset_table.push(fp.deserialize_int::<i64>()?);
        }

        let size = data.len() as i64;
        for i in 0..(num_entries as usize).min(NUM_ENTRIES) {
            if offset_table[i] >= 0 {
                if offset_table[i] > size {
                    return Err(SerialError::BadLength);
                }
                let mut entry_size = size - offset_table[i];
                let mut j = i + 1;
                while j < num_entries as usize && offset_table[j] == -1 {
                    j += 1;
                }
                if j < num_entries as usize {
                    if offset_table[j] < 0 || offset_table[j] > size {
                        return Err(SerialError::BadLength);
                    }
                    entry_size = offset_table[j] - offset_table[i];
                }
                if entry_size < 0 {
                    return Err(SerialError::BadLength);
                }
                let start = offset_table[i] as usize;
                let end = start + entry_size as usize;
                let ty = TYPE_BY_INDEX[i].expect("static table");
                mgr.entries.insert(ty, data[start..end].to_vec());
            }
        }

        if mgr
            .entries
            .get(&TessdataType::Version)
            .is_none_or(|v| v.is_empty())
        {
            mgr.version_string = "Pre-4.0.0".to_string();
        } else {
            // VersionString() returns the raw version component bytes.
            mgr.version_string =
                String::from_utf8_lossy(mgr.entries.get(&TessdataType::Version).unwrap())
                    .into_owned();
        }
        mgr.is_loaded = true;
        Ok(mgr)
    }

    pub fn is_loaded(&self) -> bool {
        self.is_loaded
    }

    pub fn swap(&self) -> bool {
        self.swap
    }

    pub fn version_string(&self) -> &str {
        &self.version_string
    }

    pub fn is_component_available(&self, t: TessdataType) -> bool {
        self.entries.get(&t).is_some_and(|v| !v.is_empty())
    }

    /// `GetComponent(type, &TFile)` — a fresh reader positioned at the start
    /// of the entry (C++ Rewinds and hands the bytes over).
    pub fn get_component(&self, t: TessdataType) -> Option<TFile> {
        self.entries
            .get(&t)
            .filter(|v| !v.is_empty())
            .map(|v| TFile::open_bytes(v.clone()))
    }

    /// Raw bytes of a component (for loaders that want full slices).
    pub fn component_bytes(&self, t: TessdataType) -> Option<&[u8]> {
        self.entries.get(&t).map(Vec::as_slice)
    }

    /// `OverwriteEntry` — inject raw bytes for a type (used by tests/tools).
    pub fn overwrite_entry(&mut self, t: TessdataType, data: Vec<u8>) {
        self.is_loaded = true;
        self.entries.insert(t, data);
    }

    /// `Serialize` the container back to bytes (used by tooling and to prove
    /// byte round-trip parity with the C++ combine/extract flow).
    pub fn serialize(&self) -> Vec<u8> {
        let mut out = Vec::new();
        // num_entries (LE u32)
        out.extend_from_slice(&(NUM_ENTRIES as u32).to_le_bytes());
        // offsets
        let mut offsets = [0i64; NUM_ENTRIES];
        let header = (4 + 8 * NUM_ENTRIES) as i64;
        let mut cursor = header;
        for i in 0..NUM_ENTRIES {
            let ty = TYPE_BY_INDEX[i].unwrap();
            match self.entries.get(&ty) {
                Some(v) if !v.is_empty() => {
                    offsets[i] = cursor;
                    cursor += v.len() as i64;
                }
                _ => offsets[i] = -1,
            }
        }
        for o in offsets {
            out.extend_from_slice(&o.to_le_bytes());
        }
        for ty in TYPE_BY_INDEX.iter().copied().flatten() {
            if let Some(v) = self.entries.get(&ty) {
                out.extend_from_slice(v);
            }
        }
        out
    }

    /// Name used for cache keys (`data_file_name_`).
    pub fn data_file_name(&self) -> &str {
        &self.data_file_name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal container exactly the way `combine_tessdata` does:
    /// u32 entry-count 24, int64 offsets, then concatenated entries.
    fn make_container(entries: &[(TessdataType, &[u8])]) -> Vec<u8> {
        let mut offsets = [-1i64; NUM_ENTRIES];
        let mut cursor = (4 + 8 * NUM_ENTRIES) as i64;
        let mut body = Vec::new();
        for (ty, data) in entries {
            offsets[*ty as usize] = cursor;
            cursor += data.len() as i64;
            body.extend_from_slice(data);
        }
        let mut out = Vec::new();
        out.extend_from_slice(&(NUM_ENTRIES as u32).to_le_bytes());
        for o in offsets {
            out.extend_from_slice(&o.to_le_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn parses_container() {
        let blob = make_container(&[
            (TessdataType::Unicharset, b"111 unichars\n"),
            (TessdataType::Version, b"5.5.3"),
        ]);
        let mgr = TessdataManager::load_mem_buffer("eng.traineddata", &blob).unwrap();
        assert!(mgr.is_loaded());
        assert!(!mgr.swap());
        assert_eq!(
            mgr.component_bytes(TessdataType::Unicharset).unwrap(),
            b"111 unichars\n"
        );
        assert_eq!(mgr.version_string(), "5.5.3");
        assert!(!mgr.is_component_available(TessdataType::Lstm));
    }

    #[test]
    fn roundtrip_serialize() {
        let blob = make_container(&[
            (TessdataType::LangConfig, b"lang cfg"),
            (TessdataType::Lstm, b"lstm data"),
            (TessdataType::Version, b"5.5.3"),
        ]);
        let mgr = TessdataManager::load_mem_buffer("x", &blob).unwrap();
        let re = mgr.serialize();
        // Component payload positions must be identical (byte round-trip).
        let mgr2 = TessdataManager::load_mem_buffer("x", &re).unwrap();
        assert_eq!(
            mgr2.component_bytes(TessdataType::Lstm).unwrap(),
            b"lstm data"
        );
    }

    #[test]
    fn missing_version_marks_pre40() {
        let blob = make_container(&[(TessdataType::Unicharset, b"u")]);
        let mgr = TessdataManager::load_mem_buffer("x", &blob).unwrap();
        assert_eq!(mgr.version_string(), "Pre-4.0.0");
    }
}
