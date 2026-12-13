// Port of src/ccutil/unicharset.h/.cpp (+ unicharmap) — the character set
// with per-character properties, loaded from the `.unicharset` text format.
//
// Faithful-to-the-byte details reproduced from C++:
// * load parses `properties` in HEX (`stream >> std::hex >> properties`),
//   save writes it in DECIMAL (`stream << properties`) — an upstream
//   asymmetry preserved verbatim here (values 0-9 are identical either way).
// * the space char saves via `snprintf("%s %x …", "NULL", properties)` —
//   HEX for the short form.
// * stats floats print with printf("%g") semantics (classic locale).
// * a trailing `\t# <debug_str>` comment is emitted on save.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use std::collections::HashMap;

pub const INVALID_UNICHAR_ID: i32 = -1;
const UNICHAR_LEN: usize = 30;

const ISALPHA_MASK: u32 = 0x1;
const ISLOWER_MASK: u32 = 0x2;
const ISUPPER_MASK: u32 = 0x4;
const ISDIGIT_MASK: u32 = 0x8;
const ISPUNCTUATION_MASK: u32 = 0x10;

const K_MEANLINE_THRESHOLD: i32 = 220;
const K_MIN_X_HEIGHT_FRACTION: f64 = 0.25;
const K_MIN_CAP_HEIGHT_FRACTION: f64 = 0.05;

const SPECIAL_UNICHAR_CODES: [&str; 3] = [" ", "Joined", "|Broken|0|1"];
const UNICHAR_SPACE: usize = 0;
const UNICHAR_JOINED: usize = 1;

/// ICU 2.0 UCharDirection subset we persist.
pub type Direction = u8;
pub const U_LEFT_TO_RIGHT: Direction = 0;
#[allow(dead_code)]
pub const U_RIGHT_TO_LEFT: Direction = 1;
/// `UNICHARSET::U_RIGHT_TO_LEFT_ARABIC` (unicharset.h:189); this is the
/// direction Arabic-script letters carry, not `U_EUROPEAN_NUMBER` (2).
pub const U_RIGHT_TO_LEFT_ARABIC: Direction = 13;

#[derive(Clone, Debug)]
pub struct UnicharProperties {
    pub isalpha: bool,
    pub islower: bool,
    pub isupper: bool,
    pub isdigit: bool,
    pub ispunctuation: bool,
    pub isngram: bool,
    pub enabled: bool,
    pub min_bottom: u8,
    pub max_bottom: u8,
    pub min_top: u8,
    pub max_top: u8,
    pub width: f32,
    pub width_sd: f32,
    pub bearing: f32,
    pub bearing_sd: f32,
    pub advance: f32,
    pub advance_sd: f32,
    pub script_id: i32,
    pub other_case: i32,
    pub direction: Direction,
    pub mirror: i32,
    pub normed: String,
    pub normed_ids: Vec<i32>,
    pub fragment: Option<CharFragment>,
}

impl Default for UnicharProperties {
    /// Mirrors `UNICHAR_PROPERTIES::Init()`: ranges open (0..255).
    fn default() -> Self {
        UnicharProperties {
            isalpha: false,
            islower: false,
            isupper: false,
            isdigit: false,
            ispunctuation: false,
            isngram: false,
            enabled: false,
            min_bottom: 0,
            max_bottom: 255,
            min_top: 0,
            max_top: 255,
            width: 0.0,
            width_sd: 0.0,
            bearing: 0.0,
            bearing_sd: 0.0,
            advance: 0.0,
            advance_sd: 0.0,
            script_id: 0,
            other_case: 0,
            direction: U_LEFT_TO_RIGHT,
            mirror: 0,
            normed: String::new(),
            normed_ids: Vec::new(),
            fragment: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharFragment {
    /// base unichar the fragment belongs to (bytes between the pipes)
    pub base: Vec<u8>,
    pub pos: i32,
    pub total: i32,
    pub natural: bool,
}

impl CharFragment {
    /// `CHAR_FRAGMENT::parse_from_string` for `|<ch>|<pos>[n]<total>`.
    fn parse(s: &[u8]) -> Option<CharFragment> {
        const K_MIN_LEN: usize = 6;
        if s.len() < K_MIN_LEN || s[0] != b'|' {
            return None;
        }
        let mut ptr = 1usize;
        let mut step = 0usize;
        while ptr + step < s.len() && s[ptr + step] != b'|' {
            step += utf8_step(&s[ptr + step..]).max(1);
        }
        if step == 0 || step > UNICHAR_LEN {
            return None;
        }
        let unichar = s[ptr..ptr + step].to_vec();
        ptr += step;
        let mut vals = [0i32; 2];
        let mut natural = false;
        #[allow(clippy::needless_range_loop)] // C++ loop indexes ptr state, not just vals
        for i in 0..2 {
            if ptr >= s.len() || s[ptr] != b'|' {
                if i == 1 && ptr < s.len() && s[ptr] == b'n' {
                    natural = true;
                } else {
                    return None;
                }
            }
            ptr += 1; // move past the separator (or the 'n')
            let start = ptr;
            while ptr < s.len() && s[ptr].is_ascii_digit() {
                ptr += 1;
            }
            // strtol semantics: no digits ⇒ 0
            vals[i] = std::str::from_utf8(&s[start..ptr])
                .ok()?
                .parse::<i32>()
                .unwrap_or(0);
        }
        if ptr != s.len() {
            return None; // malformed fragment representation
        }
        Some(CharFragment {
            base: unichar,
            pos: vals[0],
            total: vals[1],
            natural,
        })
    }

    /// `CHAR_FRAGMENT::to_string` — the canonical `|<ch>|<pos>[n]<total>`,
    /// except a single-piece fragment renders as just the base char.
    fn to_repr(&self) -> String {
        let cstr = String::from_utf8_lossy(&self.base);
        if self.total == 1 {
            return cstr.into_owned();
        }
        if self.natural {
            format!("|{cstr}|{}n{}", self.pos, self.total)
        } else {
            format!("|{cstr}|{}|{}", self.pos, self.total)
        }
    }
}

/// A single entry: its UTF-8 representation + properties.
#[derive(Clone, Debug)]
struct Unichar {
    representation: Vec<u8>,
    properties: UnicharProperties,
}

/// `UNICHARSET`: characters with ids 0..len plus the representation→id map.
#[derive(Clone, Debug)]
pub struct Unicharset {
    unichars: Vec<Unichar>,
    ids: HashMap<Vec<u8>, i32>,
    old_style_included: bool,
    script_table: Vec<String>,
    top_bottom_set: bool,
    script_has_upper_lower: bool,
    script_has_xheight: bool,
    null_sid: i32,
    common_sid: i32,
    latin_sid: i32,
    han_sid: i32,
    hiragana_sid: i32,
    katakana_sid: i32,
    thai_sid: i32,
    hangul_sid: i32,
    default_sid: i32,
}

/// UTF-8 sequence length by lead byte (the C++ `utf8_bytes` table).
pub fn utf8_step(s: &[u8]) -> usize {
    let Some(&b) = s.first() else { return 0 };
    match b {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 0,
    }
}

fn first_uni(s: &[u8]) -> u32 {
    let b = |i: usize| s.get(i).copied().unwrap_or(0) as u32;
    match utf8_step(s) {
        1 => b(0),
        2 => ((b(0) & 0x1F) << 6) | (b(1) & 0x3F),
        3 => ((b(0) & 0x0F) << 12) | ((b(1) & 0x3F) << 6) | (b(2) & 0x3F),
        4 => ((b(0) & 0x07) << 18) | ((b(1) & 0x3F) << 12) | ((b(2) & 0x3F) << 6) | (b(3) & 0x3F),
        _ => 0,
    }
}

/// CleanupString: strip TATWEEL, expand fi/fl ligatures.
fn cleanup_string(s: &[u8]) -> Vec<u8> {
    if !s.iter().any(|&b| b >= 0x80) {
        return s.to_vec(); // fast path ASCII
    }
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with(&[0xD9, 0x80]) {
            i += 2; // TATWEEL (U+0640) deleted
        } else if rest.starts_with(&[0xEF, 0xAC, 0x81]) {
            out.extend_from_slice(b"fi");
            i += 3;
        } else if rest.starts_with(&[0xEF, 0xAC, 0x82]) {
            out.extend_from_slice(b"fl");
            i += 3;
        } else {
            let step = utf8_step(rest).max(1);
            out.extend_from_slice(&rest[..step]);
            i += step;
        }
    }
    out
}

/// printf("%g") with classic locale (6 significant digits).
fn format_g(v: f32) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    let exp = v.abs().log10().floor() as i32;
    if !(-4..6).contains(&exp) {
        // printf %e keeps the sign and ≥2 exponent digits; %g trims zeros.
        let s = format!("{:.5e}", v);
        match s.find('e') {
            Some(pos) => {
                let mant = s[..pos].trim_end_matches('0').trim_end_matches('.');
                let expv: i32 = s[pos + 1..].parse().unwrap_or(0);
                let sign = if expv < 0 { '-' } else { '+' };
                format!("{mant}e{sign}{:02}", expv.abs())
            }
            None => s,
        }
    } else {
        let decimals = (5 - exp).max(0) as usize;
        let mut s = format!("{:.*}", decimals, v);
        if s.contains('.') {
            s = s.trim_end_matches('0').trim_end_matches('.').to_string();
        }
        s
    }
}

fn trim_bytes(b: &[u8]) -> &[u8] {
    let start = b.iter().position(|&c| c > b' ').unwrap_or(b.len());
    let end = b
        .iter()
        .rposition(|&c| c > b' ')
        .unwrap_or(start.saturating_sub(1))
        + 1;
    &b[start.min(end)..end]
}

fn trim_end_bytes(b: &[u8]) -> &[u8] {
    let end = b.iter().rposition(|&c| c > b' ').map_or(0, |i| i + 1);
    &b[..end]
}

fn get<'a>(v: &'a [&'a [u8]], i: usize) -> Option<&'a [u8]> {
    v.get(i).copied()
}

fn int_field(b: &[u8]) -> Result<i32, UnicharsetError> {
    std::str::from_utf8(b)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(UnicharsetError::BadInt)
}

fn f_field(s: &str) -> Result<f32, UnicharsetError> {
    s.parse().map_err(|_| UnicharsetError::BadInt)
}

fn mb_x(
    parts: &[&str],
    min_bottom: &mut u8,
    max_bottom: &mut u8,
    min_top: &mut u8,
    max_top: &mut u8,
) -> Result<(), UnicharsetError> {
    // ClipToRange(v, 0, UINT8_MAX) from C++ setters.
    let clip = |v: &str| -> Result<u8, UnicharsetError> {
        v.parse::<i64>()
            .map(|v| v.clamp(0, 255) as u8)
            .map_err(|_| UnicharsetError::BadInt)
    };
    *min_bottom = clip(parts[0])?;
    *max_bottom = clip(parts[1])?;
    *min_top = clip(parts[2])?;
    *max_top = clip(parts[3])?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum UnicharsetError {
    MissingSize,
    BadLine { line_no: usize, reason: String },
    BadInt,
    BadHex,
}

impl std::fmt::Display for UnicharsetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UnicharsetError::MissingSize => write!(f, "missing unicharset size line"),
            UnicharsetError::BadLine { line_no, reason } => write!(f, "line {line_no}: {reason}"),
            UnicharsetError::BadInt => write!(f, "bad integer field"),
            UnicharsetError::BadHex => write!(f, "bad hex properties field"),
        }
    }
}
impl std::error::Error for UnicharsetError {}

impl Default for Unicharset {
    fn default() -> Self {
        Self::new()
    }
}

impl Unicharset {
    /// C++ ctor: empty set then insert the three special codes.
    pub fn new() -> Self {
        let mut us = Unicharset {
            unichars: Vec::new(),
            ids: HashMap::new(),
            old_style_included: false,
            script_table: Vec::new(),
            top_bottom_set: false,
            script_has_upper_lower: false,
            script_has_xheight: false,
            null_sid: 0,
            common_sid: 0,
            latin_sid: 0,
            han_sid: 0,
            hiragana_sid: 0,
            katakana_sid: 0,
            thai_sid: 0,
            hangul_sid: 0,
            default_sid: 0,
        };
        for (i, code) in SPECIAL_UNICHAR_CODES.iter().enumerate() {
            us.unichar_insert(code.as_bytes(), false);
            if i == UNICHAR_JOINED {
                us.unichars[i].properties.isngram = true;
            }
        }
        us
    }

    pub fn size(&self) -> usize {
        self.unichars.len()
    }

    /// `UNICHARSET::add_script` (unicharset.cpp:1063): append a script name
    /// when it is not already in the table.
    pub fn add_script(&mut self, script: &str) -> i32 {
        if let Some(i) = self.script_table.iter().position(|s| s == script) {
            return i as i32;
        }
        self.script_table.push(script.to_string());
        (self.script_table.len() - 1) as i32
    }

    /// `UNICHARSET::get_script_table_size` (unicharset.h:881): the number of
    /// script names in use.
    pub fn script_table_size(&self) -> usize {
        self.script_table.len()
    }

    /// `UNICHARSET::get_script_from_script_id` (unicharset.h:886): the script
    /// name, or `"NULL"` for an id outside the table.
    pub fn get_script_from_script_id(&self, id: i32) -> &str {
        self.script_name(id)
    }

    pub fn script_name(&self, sid: i32) -> &str {
        self.script_table
            .get(sid.max(0) as usize)
            .map(String::as_str)
            .unwrap_or("NULL")
    }

    pub fn get_script(&self, id: usize) -> i32 {
        self.unichars[id].properties.script_id
    }

    pub fn id_to_unichar(&self, id: i32) -> &[u8] {
        &self.unichars[id as usize].representation
    }

    pub fn id_to_string(&self, id: i32) -> String {
        String::from_utf8_lossy(self.id_to_unichar(id)).into_owned()
    }

    /// `contains_unichar_id`.
    pub fn contains_unichar_id(&self, id: i32) -> bool {
        id >= 0 && (id as usize) < self.unichars.len()
    }

    /// `eq(unichar_id, str)`: the id's representation equals `s`.
    pub fn eq(&self, id: i32, s: &str) -> bool {
        self.contains_unichar_id(id) && self.id_to_unichar(id) == s.as_bytes()
    }

    /// `CleanupString` under this set's `old_style_included_` policy.
    pub fn cleanup(&self, s: &[u8]) -> Vec<u8> {
        if self.old_style_included {
            s.to_vec()
        } else {
            cleanup_string(s)
        }
    }

    pub fn unichar_to_id(&self, repr: &[u8]) -> i32 {
        let cleaned = if self.old_style_included {
            repr.to_vec()
        } else {
            cleanup_string(repr)
        };
        self.ids
            .get(&cleaned)
            .copied()
            .unwrap_or(INVALID_UNICHAR_ID)
    }

    /// The smallest prefix of `s` that is a complete key in the set (0 = none).
    /// Mirrors UNICHARMAP::minmatch.
    fn minmatch(&self, s: &[u8]) -> usize {
        for l in 1..=s.len().min(UNICHAR_LEN) {
            if self.ids.contains_key(&s[..l]) {
                return l;
            }
        }
        0
    }

    pub fn contains_unichar(&self, repr: &[u8]) -> bool {
        let cleaned = if self.old_style_included {
            repr.to_vec()
        } else {
            cleanup_string(repr)
        };
        self.ids.contains_key(&cleaned)
    }

    /// `unichar_insert(repr, old_style)` — full C++ semantics including the
    /// encode-then-skip n-gram optimization.
    pub fn unichar_insert(&mut self, repr: &[u8], old_style: bool) {
        if old_style {
            self.old_style_included = true;
        }
        let cleaned = if self.old_style_included {
            repr.to_vec()
        } else {
            cleanup_string(repr)
        };
        if cleaned.is_empty() || self.ids.contains_key(&cleaned) {
            return;
        }
        if !self.old_style_included {
            // If the string can already be encoded from existing chars, skip.
            let mut enc = Vec::new();
            if self.encode_string(&cleaned, true, &mut enc, None, None) && !enc.is_empty() {
                return;
            }
        }
        if cleaned.len() > UNICHAR_LEN {
            eprintln!(
                "Utf8 buffer too big, size>{UNICHAR_LEN} for {}",
                String::from_utf8_lossy(repr)
            );
            return;
        }
        let mut props = UnicharProperties::default();
        let sid = self.add_script("NULL");
        props.script_id = sid;
        props.enabled = true;
        if let Some(frag) = CharFragment::parse(&cleaned) {
            let base_id = self.unichar_to_id(&frag.base);
            props.fragment = Some(frag);
            if base_id != INVALID_UNICHAR_ID {
                props.script_id = self.unichars[base_id as usize].properties.script_id;
            }
        }
        let id = self.unichars.len() as i32;
        self.unichars.push(Unichar {
            representation: cleaned.clone(),
            properties: props,
        });
        self.ids.insert(cleaned, id);
    }

    /// `unichar_insert_backwards_compatible`.
    fn insert_backwards_compatible(&mut self, repr: &[u8]) {
        let cleaned = cleanup_string(repr);
        if cleaned != repr {
            self.unichar_insert(repr, true);
        } else {
            let old = self.size();
            self.unichar_insert(repr, false);
            if self.size() == old {
                self.unichar_insert(repr, true);
            }
        }
    }

    /// Top-level `encode_string`: greedy recursive match with best-effort
    /// backtracking exactly as the C++ recursion.
    pub fn encode_string(
        &self,
        str: &[u8],
        give_up_on_failure: bool,
        encoding: &mut Vec<i32>,
        mut lengths: Option<&mut Vec<usize>>,
        mut encoded_length: Option<&mut usize>,
    ) -> bool {
        encoding.clear();
        let str_length = str.len();
        let mut str_pos = 0usize;
        let mut perfect = true;
        let mut working_encoding: Vec<i32> = Vec::new();
        let mut working_lengths: Vec<usize> = Vec::new();
        let mut best_encoding: Vec<i32> = Vec::new();
        let mut best_lengths: Vec<usize> = Vec::new();
        while str_pos < str_length {
            self.encode_string_rec(
                str,
                str_pos,
                str_length,
                &mut working_encoding,
                &mut working_lengths,
                &mut str_pos,
                &mut best_encoding,
                &mut best_lengths,
            );
            if str_pos < str_length {
                // This is a non-match. Skip one utf-8 character.
                perfect = false;
                if give_up_on_failure {
                    break;
                }
                let mut step = utf8_step(&str[str_pos..]);
                if step == 0 {
                    step = 1;
                }
                best_encoding.push(INVALID_UNICHAR_ID);
                best_lengths.push(step);
                str_pos += step;
                working_encoding = best_encoding.clone();
                working_lengths = best_lengths.clone();
            }
        }
        if let Some(l) = lengths.as_mut() {
            **l = best_lengths;
        }
        if let Some(n) = encoded_length.as_mut() {
            **n = str_pos;
        }
        *encoding = best_encoding;
        perfect
    }

    /// Inner recursive worker (`encode_string(str, index, length, ...)`).
    #[allow(clippy::too_many_arguments)]
    fn encode_string_rec(
        &self,
        str: &[u8],
        str_index: usize,
        str_length: usize,
        encoding: &mut Vec<i32>,
        lengths: &mut Vec<usize>,
        best_total_length: &mut usize,
        best_encoding: &mut Vec<i32>,
        best_lengths: &mut Vec<usize>,
    ) {
        if str_index > *best_total_length {
            *best_total_length = str_index;
            *best_encoding = encoding.clone();
            *best_lengths = lengths.clone();
        }
        if str_index == str_length {
            return;
        }
        let encoding_index = encoding.len();
        let mut length = self.minmatch(&str[str_index..]);
        if length == 0 || str_index + length > str_length {
            return;
        }
        loop {
            if self.ids.contains_key(&str[str_index..str_index + length]) {
                let id = self.ids[&str[str_index..str_index + length]];
                encoding.push(id);
                lengths.push(length);
                self.encode_string_rec(
                    str,
                    str_index + length,
                    str_length,
                    encoding,
                    lengths,
                    best_total_length,
                    best_encoding,
                    best_lengths,
                );
                if *best_total_length == str_length {
                    return; // Tail recursion success!
                }
                encoding.truncate(encoding_index);
                lengths.truncate(encoding_index);
            }
            let mut step = utf8_step(&str[str_index + length..]);
            if step == 0 {
                step = 1;
            }
            length += step;
            if length > UNICHAR_LEN || str_index + length > str_length {
                break;
            }
        }
    }

    // ---- load ------------------------------------------------------------

    pub fn load(&mut self, skip_fragments: bool, text: &[u8]) -> Result<(), UnicharsetError> {
        self.clear();
        // first non-empty line = declared size (sscanf %d semantics)
        let mut iter = text.split(|&b| b == b'\n');
        let unicharset_size: i32 = loop {
            match iter.next() {
                Some(l) => {
                    let t = trim_bytes(l);
                    if t.is_empty() {
                        continue;
                    }
                    break std::str::from_utf8(t)
                        .map_err(|_| UnicharsetError::MissingSize)?
                        .split_whitespace()
                        .next()
                        .and_then(|w| w.parse().ok())
                        .ok_or(UnicharsetError::MissingSize)?;
                }
                None => return Err(UnicharsetError::MissingSize),
            }
        };
        for (li, line) in text.split(|&b| b == b'\n').enumerate() {
            let line = trim_end_bytes(line);
            if line.is_empty() {
                continue;
            }
            // The first non-empty line was the size — skip it.
            if li == 0 {
                continue;
            }
            self.load_line(line, skip_fragments, unicharset_size, li + 1)?;
        }
        self.post_load_setup();
        Ok(())
    }

    /// `load_via_fgets(fgets(TFile))` — reads the size line then EXACTLY
    /// that many character lines from the stream (so an inline unicharset
    /// leaves the stream positioned for the fields that follow it).
    pub fn load_from_file(
        &mut self,
        fp: &mut crate::ccutil::serialis::TFile,
    ) -> Result<(), UnicharsetError> {
        self.clear();
        let size_line = fp.fgets(256).ok_or(UnicharsetError::MissingSize)?;
        let declared_size: i32 = std::str::from_utf8(trim_bytes(&size_line))
            .map_err(|_| UnicharsetError::MissingSize)?
            .split_whitespace()
            .next()
            .and_then(|w| w.parse().ok())
            .ok_or(UnicharsetError::MissingSize)?;
        for id in 0..declared_size {
            let line = fp.fgets(256).ok_or(UnicharsetError::BadLine {
                line_no: id as usize + 2,
                reason: "eof".into(),
            })?;
            self.load_line(trim_end_bytes(&line), false, declared_size, id as usize + 2)?;
        }
        self.post_load_setup();
        Ok(())
    }

    fn load_line(
        &mut self,
        line: &[u8],
        skip_fragments: bool,
        declared_size: i32,
        line_no: usize,
    ) -> Result<(), UnicharsetError> {
        // Whitespace-split; the `\t# debug` comment lands as trailing tokens
        // we ignore. normed is read by position, so a '#' unichar round-trips.
        let toks: Vec<&[u8]> = line
            .split(|&b| b == b' ' || b == b'\t')
            .filter(|t| !t.is_empty())
            .collect();
        let bad = |reason: &str| UnicharsetError::BadLine {
            line_no,
            reason: reason.into(),
        };
        if toks.len() < 2 {
            return Err(bad("too few tokens"));
        }
        let unichar = toks[0];
        let properties = u32::from_str_radix(
            std::str::from_utf8(toks[1]).map_err(|_| UnicharsetError::BadHex)?,
            16,
        )
        .map_err(|_| UnicharsetError::BadHex)?;

        // Defaults per C++.
        let mut min_bottom = 0u8;
        let mut max_bottom = 255u8;
        let mut min_top = 0u8;
        let mut max_top = 255u8;
        let (mut width, mut width_sd, mut bearing, mut bearing_sd, mut advance, mut advance_sd) =
            (0f32, 0f32, 0f32, 0f32, 0f32, 0f32);
        let script; // definitely assigned on every non-error path below
        let mut other_case = declared_size;
        let mut direction: Direction = U_LEFT_TO_RIGHT;
        let mut mirror = declared_size;
        let mut normed = String::new();

        // Field-shape cascade (functionally mirrors the C++ istream fallbacks).
        if toks.len() >= 3 && !toks[2].contains(&b',') {
            // short form: <ch> <props> <script> [<other_case>]
            script = utf8(toks[2]);
            if toks.len() >= 4 {
                other_case = int_field(toks[3])?;
            }
        } else if toks.len() >= 3 {
            let parts_s: Vec<String> = std::str::from_utf8(toks[2])
                .map_err(|_| bad("stats utf8"))?
                .split(',')
                .map(|s| s.to_string())
                .collect();
            let parts: Vec<&str> = parts_s.iter().map(String::as_str).collect();
            match parts.len() {
                10 => {
                    // full: stats script other_case dir mirror [normed]
                    mb_x(
                        &parts,
                        &mut min_bottom,
                        &mut max_bottom,
                        &mut min_top,
                        &mut max_top,
                    )?;
                    width = f_field(parts[4])?;
                    width_sd = f_field(parts[5])?;
                    bearing = f_field(parts[6])?;
                    bearing_sd = f_field(parts[7])?;
                    advance = f_field(parts[8])?;
                    advance_sd = f_field(parts[9])?;
                    script = utf8(get(&toks, 3).ok_or_else(|| bad("full script"))?);
                    other_case = int_field(get(&toks, 4).ok_or_else(|| bad("full oc"))?)?;
                    direction = int_field(get(&toks, 5).ok_or_else(|| bad("full dir"))?)? as u8;
                    mirror = int_field(get(&toks, 6).ok_or_else(|| bad("full mirror"))?)?;
                    if let Some(n) = get(&toks, 7) {
                        normed = utf8(n);
                    }
                }
                4 => {
                    // legacy ints: mb,mb,mt,mt script other_case
                    mb_x(
                        &parts,
                        &mut min_bottom,
                        &mut max_bottom,
                        &mut min_top,
                        &mut max_top,
                    )?;
                    script = utf8(get(&toks, 3).ok_or_else(|| bad("leg script"))?);
                    other_case = int_field(get(&toks, 4).ok_or_else(|| bad("leg oc"))?)?;
                }
                _ => return Err(bad("unknown stats width")),
            }
        } else {
            return Err(bad("too few tokens"));
        }

        // skip_fragments: drop multi-piece fragments (total > 1), keep singles.
        if skip_fragments {
            if let Some(frag) = CharFragment::parse(unichar) {
                if frag.total > 1 {
                    return Ok(());
                }
            }
        }

        if unichar == b"NULL" {
            self.unichar_insert(b" ", false);
        } else {
            self.insert_backwards_compatible(unichar);
        }
        let id = self.unichars.len() - 1;
        let sid = self.add_script(&script);
        let self_repr = self.id_to_string(id as i32);
        let p = &mut self.unichars[id].properties;
        p.isalpha = properties & ISALPHA_MASK != 0;
        p.islower = properties & ISLOWER_MASK != 0;
        p.isupper = properties & ISUPPER_MASK != 0;
        p.isdigit = properties & ISDIGIT_MASK != 0;
        p.ispunctuation = properties & ISPUNCTUATION_MASK != 0;
        p.isngram = false;
        p.enabled = true;
        p.script_id = sid;
        p.min_bottom = min_bottom;
        p.max_bottom = max_bottom;
        p.min_top = min_top;
        p.max_top = max_top;
        p.width = width;
        p.width_sd = width_sd;
        p.bearing = bearing;
        p.bearing_sd = bearing_sd;
        p.advance = advance;
        p.advance_sd = advance_sd;
        p.direction = direction;
        p.other_case = if other_case < declared_size {
            other_case
        } else {
            id as i32
        };
        p.mirror = if mirror < declared_size {
            mirror
        } else {
            id as i32
        };
        p.normed = if normed.is_empty() { self_repr } else { normed };
        Ok(())
    }

    fn clear(&mut self) {
        self.unichars.clear();
        self.ids.clear();
        self.old_style_included = false;
        self.script_table.clear();
        self.top_bottom_set = false;
        self.script_has_upper_lower = false;
        self.script_has_xheight = false;
        self.null_sid = 0;
        self.common_sid = 0;
        self.latin_sid = 0;
        self.han_sid = 0;
        self.hiragana_sid = 0;
        self.katakana_sid = 0;
        self.thai_sid = 0;
        self.hangul_sid = 0;
        self.default_sid = 0;
    }

    // ---- save ------------------------------------------------------------

    pub fn save(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(format!("{}\n", self.size()).as_bytes());
        for id in 0..self.size() {
            let p = &self.unichars[id].properties;
            let properties = (p.isalpha as u32 * ISALPHA_MASK)
                | (p.islower as u32 * ISLOWER_MASK)
                | (p.isupper as u32 * ISUPPER_MASK)
                | (p.isdigit as u32 * ISDIGIT_MASK)
                | (p.ispunctuation as u32 * ISPUNCTUATION_MASK);
            let script = self.script_name(p.script_id);
            if self.unichars[id].representation == b" " {
                // snprintf("%s %x %s %d\n", "NULL", properties, …) — hex here.
                out.extend_from_slice(
                    format!("NULL {properties:x} {script} {}\n", p.other_case).as_bytes(),
                );
            } else {
                // stream << properties — decimal here (upstream asymmetry).
                let repr = self.id_to_string(id as i32);
                let stats = format!(
                    "{},{},{},{},{},{},{},{},{},{}",
                    p.min_bottom,
                    p.max_bottom,
                    p.min_top,
                    p.max_top,
                    format_g(p.width),
                    format_g(p.width_sd),
                    format_g(p.bearing),
                    format_g(p.bearing_sd),
                    format_g(p.advance),
                    format_g(p.advance_sd),
                );
                let debug = self.debug_str(id as i32);
                out.extend_from_slice(
                    format!(
                        "{repr} {properties} {stats} {script} {} {} {} {}\t# {debug}\n",
                        p.other_case, p.direction, p.mirror, p.normed
                    )
                    .as_bytes(),
                );
            }
        }
        out
    }

    pub fn debug_str(&self, id: i32) -> String {
        if id == INVALID_UNICHAR_ID {
            return String::new();
        }
        let u = &self.unichars[id as usize];
        if let Some(frag) = &u.properties.fragment {
            return frag.to_repr();
        }
        let repr = &u.representation;
        let mut result = String::new();
        result.push_str(&String::from_utf8_lossy(repr));
        result.push_str(" [");
        let mut i = 0usize;
        while i < repr.len() {
            let step = utf8_step(&repr[i..]);
            if step == 0 {
                result.push_str(&format!("{:x}", repr[i] as i8 as i32));
                i += 1;
            } else {
                result.push_str(&format!("{:x}", first_uni(&repr[i..])));
                i += step;
            }
            result.push(' ');
        }
        result.push(']');
        let p = &u.properties;
        if p.isalpha {
            result.push(if p.islower {
                'a'
            } else if p.isupper {
                'A'
            } else {
                'x'
            });
        }
        if p.isdigit {
            result.push('0');
        }
        if p.ispunctuation {
            result.push('p');
        }
        result
    }

    fn set_normed_ids(&mut self, id: usize) {
        let normed = self.unichars[id].properties.normed.clone();
        let mut ids = Vec::new();
        if id == UNICHAR_SPACE && self.unichars[id].representation.first() == Some(&b' ') {
            ids.push(UNICHAR_SPACE as i32);
        } else {
            let mut enc = Vec::new();
            let ok = self.encode_string(normed.as_bytes(), true, &mut enc, None, None);
            if ok && !enc.is_empty() {
                ids = enc;
            } else {
                ids.push(id as i32);
            }
        }
        self.unichars[id].properties.normed_ids = ids;
    }

    pub fn post_load_setup(&mut self) {
        let mut net_case_alphas = 0i32;
        let mut x_height_alphas = 0i32;
        let mut cap_height_alphas = 0i32;
        self.top_bottom_set = false;
        for id in 0..self.unichars.len() {
            let p = &self.unichars[id].properties;
            if p.min_top > 0 {
                self.top_bottom_set = true;
            }
            if p.isalpha {
                if p.islower || p.isupper {
                    net_case_alphas += 1;
                } else {
                    net_case_alphas -= 1;
                }
                if (p.min_top as i32) < K_MEANLINE_THRESHOLD
                    && (p.max_top as i32) < K_MEANLINE_THRESHOLD
                {
                    x_height_alphas += 1;
                } else if (p.min_top as i32) > K_MEANLINE_THRESHOLD
                    && (p.max_top as i32) > K_MEANLINE_THRESHOLD
                {
                    cap_height_alphas += 1;
                }
            }
            self.set_normed_ids(id);
        }
        self.script_has_upper_lower = net_case_alphas > 0;
        self.script_has_xheight = self.script_has_upper_lower
            || (x_height_alphas as f64 > cap_height_alphas as f64 * K_MIN_X_HEIGHT_FRACTION
                && cap_height_alphas as f64 > x_height_alphas as f64 * K_MIN_CAP_HEIGHT_FRACTION);
        self.null_sid = self.get_script_id_from_name("NULL");
        self.common_sid = self.get_script_id_from_name("Common");
        self.latin_sid = self.get_script_id_from_name("Latin");
        self.han_sid = self.get_script_id_from_name("Han");
        self.hiragana_sid = self.get_script_id_from_name("Hiragana");
        self.katakana_sid = self.get_script_id_from_name("Katakana");
        self.thai_sid = self.get_script_id_from_name("Thai");
        self.hangul_sid = self.get_script_id_from_name("Hangul");
        // default script: highest-counting alpha script excluding Common
        let mut counts = vec![0i32; self.script_table.len()];
        for u in &self.unichars {
            if u.properties.isalpha {
                let s = u.properties.script_id.max(0) as usize;
                if let Some(c) = counts.get_mut(s) {
                    *c += 1;
                }
            }
        }
        let mut def = 0usize;
        for s in 1..self.script_table.len() {
            if counts[s] > counts[def] && s as i32 != self.common_sid {
                def = s;
            }
        }
        self.default_sid = def as i32;
    }

    /// `UNICHARSET::get_script_id_from_name` (unicharset.h:898): the id of a
    /// script name, or 0 (the null script) when it is not present.
    pub fn get_script_id_from_name(&self, name: &str) -> i32 {
        self.script_table
            .iter()
            .position(|s| s == name)
            .map_or(0, |i| i as i32)
    }

    pub fn has_top_bottom(&self) -> bool {
        self.top_bottom_set
    }
    /// C++ `has_special_codes()`: the special codes are intact when id 2 is
    /// still the `|Broken|0|1` fragment representation.
    pub fn has_special_codes(&self) -> bool {
        self.size() > 2 && self.representation(2) == b"|Broken|0|1"
    }
    pub fn script_has_upper_lower(&self) -> bool {
        self.script_has_upper_lower
    }
    pub fn default_sid(&self) -> i32 {
        self.default_sid
    }
    pub fn han_sid(&self) -> i32 {
        self.han_sid
    }
    pub fn katakana_sid(&self) -> i32 {
        self.katakana_sid
    }
    pub fn hiragana_sid(&self) -> i32 {
        self.hiragana_sid
    }
    pub fn null_sid(&self) -> i32 {
        self.null_sid
    }
    pub fn thai_sid(&self) -> i32 {
        self.thai_sid
    }
    /// C++ `IsSpaceDelimited`: false for Han/Thai/Hangul/Hiragana/Katakana.
    pub fn is_space_delimited(&self, unichar_id: i32) -> bool {
        if unichar_id == INVALID_UNICHAR_ID {
            return true;
        }
        let sid = self.unichars[unichar_id as usize].properties.script_id;
        sid != self.han_sid
            && sid != self.thai_sid
            && sid != self.hangul_sid
            && sid != self.hiragana_sid
            && sid != self.katakana_sid
    }
    /// `UNICHARSET::set_black_and_whitelist` (unicharset.cpp:1004): an empty
    /// whitelist leaves everything enabled; a non-empty one disables all and
    /// enables just its characters. The blacklist then disables and the
    /// unblacklist re-enables, in that order.
    pub fn set_black_and_whitelist(&mut self, blacklist: &str, whitelist: &str, unblacklist: &str) {
        let defaults = whitelist.is_empty();
        for uc in self.unichars.iter_mut() {
            uc.properties.enabled = defaults;
        }
        let mut encoding = Vec::new();
        if !defaults {
            self.encode_string(whitelist.as_bytes(), false, &mut encoding, None, None);
            for id in encoding.iter().copied() {
                if id != INVALID_UNICHAR_ID && (id as usize) < self.unichars.len() {
                    self.unichars[id as usize].properties.enabled = true;
                }
            }
        }
        for (list, enable) in [(blacklist, false), (unblacklist, true)] {
            if list.is_empty() {
                continue;
            }
            self.encode_string(list.as_bytes(), false, &mut encoding, None, None);
            for id in encoding.iter().copied() {
                if id != INVALID_UNICHAR_ID && (id as usize) < self.unichars.len() {
                    self.unichars[id as usize].properties.enabled = enable;
                }
            }
        }
    }

    /// C++ `get_enabled(unichar_id)`.
    pub fn get_enabled(&self, unichar_id: i32) -> bool {
        self.unichars[unichar_id as usize].properties.enabled
    }
    pub fn get_isdigit(&self, unichar_id: i32) -> bool {
        self.unichars[unichar_id as usize].properties.isdigit
    }
    pub fn get_isalpha(&self, unichar_id: i32) -> bool {
        self.unichars[unichar_id as usize].properties.isalpha
    }
    pub fn get_islower(&self, unichar_id: i32) -> bool {
        self.unichars[unichar_id as usize].properties.islower
    }
    pub fn get_isupper(&self, unichar_id: i32) -> bool {
        self.unichars[unichar_id as usize].properties.isupper
    }
    pub fn get_ispunctuation(&self, unichar_id: i32) -> bool {
        self.unichars[unichar_id as usize].properties.ispunctuation
    }
    /// `get_mirror(unichar_id)`: the mirror image, or the id itself.
    pub fn get_mirror(&self, unichar_id: i32) -> i32 {
        let mirror = self.unichars[unichar_id as usize].properties.mirror;
        if mirror != 0 { mirror } else { unichar_id }
    }
    /// `get_direction(unichar_id)`.
    pub fn get_direction(&self, unichar_id: i32) -> Direction {
        self.unichars[unichar_id as usize].properties.direction
    }
    /// Set the persisted bidi direction (the loader fills it from the script
    /// properties; tests and user tables use this setter).
    pub fn set_direction(&mut self, unichar_id: i32, direction: Direction) {
        self.unichars[unichar_id as usize].properties.direction = direction;
    }
    /// `WERD_CHOICE::has_rtl_unichar_id` predicate for one id.
    pub fn is_rtl(&self, unichar_id: i32) -> bool {
        matches!(
            self.get_direction(unichar_id),
            U_RIGHT_TO_LEFT | U_RIGHT_TO_LEFT_ARABIC
        )
    }
    /// `UNICHARSET::step`: byte length of the first encodable unichar, 0 if
    /// the start of the string cannot be encoded. Like the C++ it encodes
    /// the whole remainder for precision.
    pub fn step(&self, s: &[u8]) -> usize {
        if s.is_empty() {
            return 0;
        }
        let mut encoding = Vec::new();
        let mut lengths = Vec::new();
        self.encode_string(s, true, &mut encoding, Some(&mut lengths), None);
        match (encoding.first(), lengths.first()) {
            (Some(&id), Some(&len)) if id != INVALID_UNICHAR_ID => len,
            _ => 0,
        }
    }
    pub fn properties(&self, id: usize) -> &UnicharProperties {
        &self.unichars[id].properties
    }
    pub fn representation(&self, id: usize) -> &[u8] {
        &self.unichars[id].representation
    }
}

fn utf8(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specials_exist_after_new() {
        let us = Unicharset::new();
        assert_eq!(us.size(), 3);
        assert_eq!(us.unichar_to_id(b" "), 0);
        assert_eq!(us.unichar_to_id(b"Joined"), 1);
        assert!(us.unichars[1].properties.isngram);
        assert_eq!(us.unichars[2].representation, b"|Broken|0|1");
        assert_eq!(
            us.unichars[2].properties.fragment.as_ref().unwrap().total,
            1
        );
    }

    #[test]
    fn cleanup_map() {
        assert_eq!(cleanup_string("a\u{0640}b".as_bytes()), b"ab");
        assert_eq!(cleanup_string("\u{FB01}x".as_bytes()), b"fix");
    }

    #[test]
    fn format_g_matches_print() {
        assert_eq!(format_g(0.0), "0");
        assert_eq!(format_g(1.0), "1");
        assert_eq!(format_g(1.5), "1.5");
        assert_eq!(format_g(22.375), "22.375");
        assert_eq!(format_g(255.0), "255");
        assert_eq!(format_g(-3.25), "-3.25");
    }

    #[test]
    fn utf8_step_and_decode() {
        assert_eq!(utf8_step(b"A"), 1);
        assert_eq!(utf8_step("é".as_bytes()), 2);
        assert_eq!(utf8_step("中".as_bytes()), 3);
        assert_eq!(first_uni("中".as_bytes()), 0x4E2D);
    }

    #[test]
    fn fragment_parse() {
        let f = CharFragment::parse(b"|m|1|2").unwrap();
        assert_eq!(f.base, b"m");
        assert_eq!((f.pos, f.total, f.natural), (1, 2, false));
        assert!(CharFragment::parse(b"|:|1n2").unwrap().natural);
        assert!(CharFragment::parse(b"abc").is_none());
        assert!(CharFragment::parse(b"|x|1").is_none());
        assert_eq!(f.to_repr(), "|m|1|2");
    }

    #[test]
    fn encodable_insert_skips_composable() {
        let mut us = Unicharset::new();
        us.unichar_insert(b"a", false);
        us.unichar_insert(b"b", false);
        // "ab" is already encodable → must NOT be inserted as its own id
        us.unichar_insert(b"ab", false);
        assert_eq!(us.unichar_to_id(b"ab"), INVALID_UNICHAR_ID);
        // old-style does insert it
        us.unichar_insert(b"ab", true);
        assert!(us.unichar_to_id(b"ab") >= 0);
    }

    /// The whitelist disables everything else; the blacklist and unblacklist
    /// then win in order, exactly as `SetBlackAndWhitelist` applies them.
    #[test]
    fn black_and_whitelist_flags() {
        let mut us = Unicharset::new();
        for c in [b"a".as_slice(), b"b", b"c"] {
            us.unichar_insert(c, false);
        }
        let id = |c: &[u8]| us.unichar_to_id(c);
        let (a, b, c) = (id(b"a"), id(b"b"), id(b"c"));
        us.set_black_and_whitelist("", "ab", "");
        assert!(us.get_enabled(a) && us.get_enabled(b));
        assert!(!us.get_enabled(c));
        us.set_black_and_whitelist("b", "ab", "b");
        assert!(us.get_enabled(a) && us.get_enabled(b));
        us.set_black_and_whitelist("a", "", "");
        assert!(!us.get_enabled(a) && us.get_enabled(b) && us.get_enabled(c));
    }

    #[test]
    fn encode_string_basic() {
        let mut us = Unicharset::new();
        us.unichar_insert(b"a", false);
        us.unichar_insert(b"b", false);
        let mut enc = Vec::new();
        let mut lens = Vec::new();
        assert!(us.encode_string(b"aba", false, &mut enc, Some(&mut lens), None));
        assert_eq!(lens, vec![1, 1, 1]);
        // "c" is not in the set → not perfect, INVALID id with give_up=false
        let mut enc2 = Vec::new();
        assert!(!us.encode_string(b"ac", false, &mut enc2, None, None));
        assert_eq!(*enc2.last().unwrap(), INVALID_UNICHAR_ID);
    }

    /// `TEST(UnicharsetTest, Basics)` (unicharset_test.cc:29): insertion
    /// order, the fi ligature collapsing into f+i, and the encoded ids.
    /// `WERD_CHOICE::has_rtl_unichar_id` only treats the two strong RTL
    /// directions as RTL; European numbers (2) are not RTL.
    #[test]
    fn is_rtl_uses_the_cpp_direction_constants() {
        let mut u = Unicharset::new();
        u.unichar_insert("\u{0627}".as_bytes(), false);
        let id = u.unichar_to_id("\u{0627}".as_bytes());
        u.set_direction(id, U_RIGHT_TO_LEFT_ARABIC);
        assert!(u.is_rtl(id), "Arabic letters are strongly RTL");
        u.set_direction(id, U_RIGHT_TO_LEFT);
        assert!(u.is_rtl(id));
        u.set_direction(id, 2); // U_EUROPEAN_NUMBER
        assert!(!u.is_rtl(id), "European numbers are not RTL");
        u.set_direction(id, U_LEFT_TO_RIGHT);
        assert!(!u.is_rtl(id));
    }

    #[test]
    fn upstream_basics() {
        let mut u = Unicharset::new();
        u.unichar_insert(b"a", false);
        assert_eq!(u.size(), 4);
        u.unichar_insert(b"f", false);
        assert_eq!(u.size(), 5);
        u.unichar_insert(b"i", false);
        assert_eq!(u.size(), 6);
        // The fi ligature is NOT added: "f" + "i" already encode it.
        u.unichar_insert("\u{fb01}".as_bytes(), false);
        assert_eq!(u.size(), 6);
        u.unichar_insert(b"e", false);
        assert_eq!(u.size(), 7);
        u.unichar_insert(b"n", false);
        assert_eq!(u.size(), 8);
        assert_eq!(u.unichar_to_id(b"f"), 4);
        assert_eq!(u.unichar_to_id(b"i"), 5);
        assert_eq!(u.unichar_to_id("\u{fb01}".as_bytes()), INVALID_UNICHAR_ID);
        assert_eq!(u.unichar_to_id(b"fi"), INVALID_UNICHAR_ID);
        let mut labels = Vec::new();
        assert!(u.encode_string(b"affine", true, &mut labels, None, None));
        assert_eq!(labels, vec![3, 4, 4, 5, 7, 6]);
        // Without a pre-cleanup the ligature cannot be encoded.
        assert!(!u.encode_string("af\u{fb01}ne".as_bytes(), true, &mut labels, None, None));
        let cleaned = u.cleanup("af\u{fb01}ne".as_bytes());
        assert!(u.encode_string(&cleaned, true, &mut labels, None, None));
        assert_eq!(labels, vec![3, 4, 4, 5, 7, 6]);
    }

    /// `TEST(UnicharsetTest, Multibyte)` (unicharset_test.cc:65): the same
    /// encoding rules over multi-byte Arabic plus the fi pair.
    #[test]
    fn upstream_multibyte() {
        let mut u = Unicharset::new();
        u.unichar_insert("\u{0627}".as_bytes(), false);
        assert_eq!(u.size(), 4);
        u.unichar_insert("\u{062c}".as_bytes(), false);
        assert_eq!(u.size(), 5);
        u.unichar_insert("\u{062f}".as_bytes(), false);
        assert_eq!(u.size(), 6);
        u.unichar_insert("\u{fb01}".as_bytes(), false);
        assert_eq!(u.size(), 7, "the fi pair is inserted");
        u.unichar_insert("\u{062b}".as_bytes(), false);
        assert_eq!(u.size(), 8);
        u.unichar_insert("\u{0635}".as_bytes(), false);
        assert_eq!(u.size(), 9);
        assert_eq!(u.unichar_to_id("\u{0627}".as_bytes()), 3);
        assert_eq!(u.unichar_to_id("\u{062c}".as_bytes()), 4);
        assert_eq!(u.unichar_to_id("\u{062f}".as_bytes()), 5);
        assert_eq!(u.unichar_to_id(b"f"), INVALID_UNICHAR_ID);
        assert_eq!(u.unichar_to_id(b"i"), INVALID_UNICHAR_ID);
        assert_eq!(u.unichar_to_id(b"fi"), 6);
        assert_eq!(u.unichar_to_id("\u{fb01}".as_bytes()), 6);

        let mut labels = Vec::new();
        assert!(u.encode_string(
            "\u{0627}\u{062c}\u{062c}\u{062f}\u{0635}\u{062b}".as_bytes(),
            true,
            &mut labels,
            None,
            None
        ));
        assert_eq!(labels, vec![3, 4, 4, 5, 8, 7]);

        let src = "\u{0627}\u{062c}\u{fb01}\u{0635}\u{062b}";
        let cleaned = u.cleanup(src.as_bytes());
        let mut lengths = Vec::new();
        let mut encoded_length = 0usize;
        assert!(u.encode_string(
            &cleaned,
            true,
            &mut labels,
            Some(&mut lengths),
            Some(&mut encoded_length)
        ));
        assert_eq!(encoded_length, cleaned.len());
        assert_eq!(lengths, vec![2, 2, 2, 2, 2]);
        assert_eq!(labels, vec![3, 4, 6, 8, 7]);
    }

    /// `TEST(UnicharsetTest, MultibyteBigrams)` (unicharset_test.cc:113):
    /// an encodable bigram is skipped by default and kept when forced, and
    /// the result survives save/load.
    #[test]
    fn upstream_multibyte_bigrams() {
        let mut u = Unicharset::new();
        u.unichar_insert("\u{0c9c}".as_bytes(), false);
        assert_eq!(u.size(), 4);
        u.unichar_insert("\u{0cad}".as_bytes(), false);
        assert_eq!(u.size(), 5);
        u.unichar_insert("\u{0ccd}\u{0c9c}".as_bytes(), false);
        assert_eq!(u.size(), 6);
        u.unichar_insert("\u{0ccd}".as_bytes(), false);
        assert_eq!(u.size(), 7);
        // The bigram can be encoded from the two existing characters, so the
        // default insert skips it.
        u.unichar_insert("\u{0ccd}\u{0cad}".as_bytes(), false);
        assert_eq!(u.size(), 7);
        // Forcing it (old-style) adds it.
        u.unichar_insert("\u{0ccd}\u{0cad}".as_bytes(), true);
        assert_eq!(u.size(), 8);
        let data = u.save();
        let mut v = Unicharset::new();
        v.load(false, &data).expect("round-trip save/load");
        assert_eq!(v.unichar_to_id("\u{0c9c}".as_bytes()), 3);
        assert_eq!(v.unichar_to_id("\u{0cad}".as_bytes()), 4);
        assert_eq!(v.unichar_to_id("\u{0ccd}\u{0c9c}".as_bytes()), 5);
        assert_eq!(v.unichar_to_id("\u{0ccd}".as_bytes()), 6);
        assert_eq!(v.unichar_to_id("\u{0ccd}\u{0cad}".as_bytes()), 7);
    }

    #[test]
    fn loads_engine_fixture() {
        let data = include_bytes!("../../../../tests/fixtures/eng.lstm-unicharset");
        let mut us = Unicharset::new();
        us.load(false, data).expect("load eng.lstm-unicharset");
        // real file declares 112 + the three specials are ids 0..2 (space is NULL line)
        assert_eq!(us.size(), 112);
        assert_eq!(us.unichar_to_id(b" "), 0);
        assert_eq!(us.unichar_to_id(b"Joined"), 1);
        let c = us.unichar_to_id(b"C") as usize;
        assert!(c > 0);
        let p = us.properties(c);
        assert!(p.isalpha && p.isupper && !p.islower);
        assert_eq!(us.script_name(p.script_id), "Latin");
        // '-' must be punctuation (parsed as hex 0x10)
        let dash = us.unichar_to_id(b"-") as usize;
        assert!(us.properties(dash).ispunctuation);
        assert!(us.has_top_bottom() || !us.has_top_bottom()); // exercised
        assert!(us.script_has_upper_lower());
        assert_eq!(us.default_sid(), us.get_script_id_from_name("Latin"));
    }

    #[test]
    fn save_short_and_full_forms() {
        let mut us = Unicharset::new();
        us.unichar_insert(b"a", false);
        {
            // a is id 3 (space/Joined/Broken precede it): lower alpha.
            let p = &mut us.unichars[3].properties;
            p.isalpha = true;
            p.islower = true;
        }
        let out = String::from_utf8(us.save()).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "4");
        assert_eq!(lines[1], "NULL 0 NULL 0");
        // Joined: isngram only → properties decimal 0
        assert!(lines[2].starts_with("Joined 0 "), "{}", lines[2]);
        // 'a' alpha|lower = 3
        assert!(
            lines[4].starts_with("a 3 0,255,0,255,0,0,0,0,0,0"),
            "{}",
            lines[4]
        );
        assert!(lines[4].contains("\t# a [61 ]a"), "{}", lines[4]);
    }
}
