//! Neblex sandboxed module: repair mojibake and other broken text with the same results as the
//! Python ftfy library (6.3.1): text that was encoded in UTF-8 and read as Windows-1252, Latin-1,
//! MacRoman and other encodings ("CafÃ©" -> "Café", "donâ€™t" -> "don't"), even twice, HTML
//! entities, curly quotes, ligatures, full-width characters, terminal escapes, control characters
//! and line breaks, with the steps ftfy took. A Rust port of ftfy's fix_text and fix_and_explain;
//! its character tables are generated from ftfy and Python 3.12 (tools/gen_tables.py).
//! ftfy is Copyright 2023 Robyn Speer, Apache License 2.0 (LICENSE-ftfy); this port follows its code.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the options.

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

#[allow(dead_code)]
mod tables;
use tables::*;

#[no_mangle]
pub extern "C" fn alloc(len: i32) -> i32 {
    let mut buf: Vec<u8> = Vec::with_capacity(len.max(0) as usize);
    let ptr = buf.as_mut_ptr();
    core::mem::forget(buf);
    ptr as i32
}

#[no_mangle]
pub extern "C" fn invoke(ptr: i32, len: i32) -> i64 {
    let input = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let out = run(input);
    let out = serde_json::to_vec(&out).unwrap_or_else(|_| b"{\"ok\":false,\"error\":\"serialize\"}".to_vec()).leak();
    ((out.as_ptr() as i64) << 32) | (out.len() as i64)
}

pub fn run(input: &[u8]) -> Value {
    match serde_json::from_slice::<Value>(input) {
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(fix_record).collect()),
        Ok(v) => fix_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

// ---------- character classes ----------

fn in_ranges(c: char, r: &[(char, char)]) -> bool {
    r.binary_search_by(|&(lo, hi)| {
        if hi < c {
            std::cmp::Ordering::Less
        } else if lo > c {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    })
    .is_ok()
}

fn is_word(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || c == '_'
    } else {
        in_ranges(c, &PY_WORD)
    }
}

fn is_space(c: char) -> bool {
    in_ranges(c, &PY_SPACE)
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit() || (!c.is_ascii() && in_ranges(c, &PY_DIGIT))
}

const COMMON: u16 = 1 << 0;
const C1: u16 = 1 << 1;
const BAD: u16 = 1 << 2;
const LAW: u16 = 1 << 3;
const CURRENCY: u16 = 1 << 4;
const START_P: u16 = 1 << 5;
const END_P: u16 = 1 << 6;
const NUMERIC: u16 = 1 << 7;
const KAOMOJI: u16 = 1 << 8;
const UPPER_A: u16 = 1 << 9;
const LOWER_A: u16 = 1 << 10;
const UPPER_C: u16 = 1 << 11;
const LOWER_C: u16 = 1 << 12;
const BOX: u16 = 1 << 13;

fn cat(c: char) -> u16 {
    if (c as u32) < 0x80 {
        return 0;
    }
    CAT_BITS.binary_search_by(|&(k, _)| k.cmp(&c)).map(|i| CAT_BITS[i].1).unwrap_or(0)
}

// ---------- badness (ftfy.badness.is_bad) ----------

/// True when BADNESS_RE matches anywhere in the text: each alternative of the regex is tried at
/// every position.
pub fn is_bad(t: &[char]) -> bool {
    // Every alternative needs a non-ASCII character.
    if t.iter().all(|c| c.is_ascii()) {
        return false;
    }
    let cats: Vec<u16> = t.iter().map(|&c| cat(c)).collect();
    let at = |i: usize| -> Option<char> { t.get(i).copied() };
    let has = |i: usize, mask: u16| -> bool { cats.get(i).is_some_and(|&b| b & mask != 0) };
    let is = |i: usize, f: &dyn Fn(char) -> bool| -> bool { at(i).is_some_and(f) };
    let az = |c: char| c.is_ascii_lowercase();
    let aza = |c: char| c.is_ascii_alphabetic();
    for (i, &c) in t.iter().enumerate() {
        // An ASCII character only starts a match when a non-ASCII one follows (after an optional
        // space for "[a-z]\s?[ÃÂ] ").
        if c.is_ascii() {
            let next_non_ascii = |k: usize| t.get(k).is_some_and(|d| !d.is_ascii());
            if !(next_non_ascii(i + 1) || (c.is_ascii_lowercase() && at(i + 1).is_some_and(is_space) && next_non_ascii(i + 2))) {
                continue;
            }
        }
        let cb = cats[i];
        // [{c1}]
        if cb & C1 != 0 {
            return true;
        }
        // [bad lower_accented upper_accented box start end currency numeric law] [bad]
        if cb & (BAD | LOWER_A | UPPER_A | BOX | START_P | END_P | CURRENCY | NUMERIC | LAW) != 0 && has(i + 1, BAD) {
            return true;
        }
        // [a-zA-Z] [lower_common upper_common] [bad]
        if aza(c) && has(i + 1, LOWER_C | UPPER_C) && has(i + 2, BAD) {
            return true;
        }
        // [bad] [lower_accented upper_accented box start end currency numeric law]
        if cb & BAD != 0 && has(i + 1, LOWER_A | UPPER_A | BOX | START_P | END_P | CURRENCY | NUMERIC | LAW) {
            return true;
        }
        // [lower_accented lower_common box end currency numeric] [upper_accented]
        if cb & (LOWER_A | LOWER_C | BOX | END_P | CURRENCY | NUMERIC) != 0 && has(i + 1, UPPER_A) {
            return true;
        }
        // [box end currency numeric] [lower_accented]
        if cb & (BOX | END_P | CURRENCY | NUMERIC) != 0 && has(i + 1, LOWER_A) {
            return true;
        }
        // [lower_accented box end] [currency]
        if cb & (LOWER_A | BOX | END_P) != 0 && has(i + 1, CURRENCY) {
            return true;
        }
        // \s [upper_accented] [currency]
        if is_space(c) && has(i + 1, UPPER_A) && has(i + 2, CURRENCY) {
            return true;
        }
        // [upper_accented box] [numeric law]
        if cb & (UPPER_A | BOX) != 0 && has(i + 1, NUMERIC | LAW) {
            return true;
        }
        // [lower_accented upper_accented box currency end] [start] [numeric]
        if cb & (LOWER_A | UPPER_A | BOX | CURRENCY | END_P) != 0 && has(i + 1, START_P) && has(i + 2, NUMERIC) {
            return true;
        }
        // [lower_accented upper_accented currency numeric box law] [end] [start]
        if cb & (LOWER_A | UPPER_A | CURRENCY | NUMERIC | BOX | LAW) != 0 && has(i + 1, END_P) && has(i + 2, START_P) {
            return true;
        }
        // [currency numeric box] [start]
        if cb & (CURRENCY | NUMERIC | BOX) != 0 && has(i + 1, START_P) {
            return true;
        }
        // [a-z] [upper_accented] [start currency]
        if az(c) && has(i + 1, UPPER_A) && has(i + 2, START_P | CURRENCY) {
            return true;
        }
        // [box] [kaomoji]
        if cb & BOX != 0 && has(i + 1, KAOMOJI) {
            return true;
        }
        // [lower_accented upper_accented currency numeric start end law] [box]
        if cb & (LOWER_A | UPPER_A | CURRENCY | NUMERIC | START_P | END_P | LAW) != 0 && has(i + 1, BOX) {
            return true;
        }
        // [box] [end]
        if cb & BOX != 0 && has(i + 1, END_P) {
            return true;
        }
        // [lower_accented upper_accented] [start end] \w
        if cb & (LOWER_A | UPPER_A) != 0 && has(i + 1, START_P | END_P) && is(i + 2, &is_word) {
            return true;
        }
        // [Œœ][^A-Za-z]
        if (c == 'Œ' || c == 'œ') && is(i + 1, &|d: char| !d.is_ascii_alphabetic()) {
            return true;
        }
        // [upper_accented]°
        if cb & UPPER_A != 0 && at(i + 1) == Some('°') {
            return true;
        }
        // [ÂÃÎÐ][€œŠš¢£Ÿž\xa0\xad®©°·»{start}{end}–—´]
        if matches!(c, 'Â' | 'Ã' | 'Î' | 'Ð')
            && is(i + 1, &|d: char| {
                matches!(d, '€' | 'œ' | 'Š' | 'š' | '¢' | '£' | 'Ÿ' | 'ž' | '\u{a0}' | '\u{ad}' | '®' | '©' | '°' | '·' | '»' | '–' | '—' | '´')
                    || cat(d) & (START_P | END_P) != 0
            })
        {
            return true;
        }
        // × [²³]
        if c == '×' && matches!(at(i + 1), Some('²') | Some('³')) {
            return true;
        }
        // [ØÙ] [common currency bad numeric start ŸŠ®°µ»] [ØÙ] [same]
        let arab = |d: char| cat(d) & (COMMON | CURRENCY | BAD | NUMERIC | START_P) != 0 || matches!(d, 'Ÿ' | 'Š' | '®' | '°' | 'µ' | '»');
        if matches!(c, 'Ø' | 'Ù') && is(i + 1, &arab) && matches!(at(i + 2), Some('Ø') | Some('Ù')) && is(i + 3, &arab) {
            return true;
        }
        // à[²µ¹¼½¾]
        if c == 'à' && matches!(at(i + 1), Some('²' | 'µ' | '¹' | '¼' | '½' | '¾')) {
            return true;
        }
        // √[±∂†≠®™´≤≥¥µø]
        if c == '√' && matches!(at(i + 1), Some('±' | '∂' | '†' | '≠' | '®' | '™' | '´' | '≤' | '≥' | '¥' | 'µ' | 'ø')) {
            return true;
        }
        // ≈[°¢]
        if c == '≈' && matches!(at(i + 1), Some('°' | '¢')) {
            return true;
        }
        // ‚Ä[ìîïòôúùû†°¢π]
        if c == '‚' && at(i + 1) == Some('Ä') && matches!(at(i + 2), Some('ì' | 'î' | 'ï' | 'ò' | 'ô' | 'ú' | 'ù' | 'û' | '†' | '°' | '¢' | 'π')) {
            return true;
        }
        // ‚[âó][àä°ê]
        if c == '‚' && matches!(at(i + 1), Some('â' | 'ó')) && matches!(at(i + 2), Some('à' | 'ä' | '°' | 'ê')) {
            return true;
        }
        // вЂ
        if c == 'в' && at(i + 1) == Some('Ђ') {
            return true;
        }
        // [ВГРС][c1 bad start end currency °µ][ВГРС]
        let mid = |d: char| cat(d) & (C1 | BAD | START_P | END_P | CURRENCY) != 0 || d == '°' || d == 'µ';
        if matches!(c, 'В' | 'Г' | 'Р' | 'С') && is(i + 1, &mid) && matches!(at(i + 2), Some('В' | 'Г' | 'Р' | 'С')) {
            return true;
        }
        // ГўВЂВ.[A-Za-z ]
        if c == 'Г'
            && at(i + 1) == Some('ў')
            && at(i + 2) == Some('В')
            && at(i + 3) == Some('Ђ')
            && at(i + 4) == Some('В')
            && is(i + 5, &|d: char| d != '\n')
            && is(i + 6, &|d: char| d.is_ascii_alphabetic() || d == ' ')
        {
            return true;
        }
        // Ã[\xa0¡]
        if c == 'Ã' && matches!(at(i + 1), Some('\u{a0}' | '¡')) {
            return true;
        }
        // [a-z]\s?[ÃÂ][ ]
        if az(c) {
            if matches!(at(i + 1), Some('Ã' | 'Â')) && at(i + 2) == Some(' ') {
                return true;
            }
            if is(i + 1, &is_space) && matches!(at(i + 2), Some('Ã' | 'Â')) && at(i + 3) == Some(' ') {
                return true;
            }
        }
        // ^[ÃÂ][ ]
        if i == 0 && matches!(c, 'Ã' | 'Â') && at(1) == Some(' ') {
            return true;
        }
        // [a-z.,?!{end}] Â [ {start}{end}]
        if (az(c) || matches!(c, '.' | ',' | '?' | '!') || cb & END_P != 0)
            && at(i + 1) == Some('Â')
            && is(i + 2, &|d: char| d == ' ' || cat(d) & (START_P | END_P) != 0)
        {
            return true;
        }
        // β€[™\xa0Ά\xad®°]
        if c == 'β' && at(i + 1) == Some('€') && matches!(at(i + 2), Some('™' | '\u{a0}' | 'Ά' | '\u{ad}' | '®' | '°')) {
            return true;
        }
        // [ΒΓΞΟ][c1 bad start end currency °][ΒΓΞΟ]
        let gmid = |d: char| cat(d) & (C1 | BAD | START_P | END_P | CURRENCY) != 0 || d == '°';
        if matches!(c, 'Β' | 'Γ' | 'Ξ' | 'Ο') && is(i + 1, &gmid) && matches!(at(i + 2), Some('Β' | 'Γ' | 'Ξ' | 'Ο')) {
            return true;
        }
        // ā€
        if c == 'ā' && at(i + 1) == Some('€') {
            return true;
        }
    }
    false
}

// ---------- single-byte codecs ----------

/// For every non-ASCII character some codec can produce (from bytes 0x80-0xff, or 0x1a for the
/// sloppy codecs' U+FFFD), sorted: the byte it encodes to in each codec, 0 = not possible.
fn charmap_table() -> &'static Vec<(char, [u8; 10])> {
    static E: OnceLock<Vec<(char, [u8; 10])>> = OnceLock::new();
    E.get_or_init(|| {
        let mut m: HashMap<char, [u8; 10]> = HashMap::new();
        for (enc, dec) in CHARMAP_DECODE.iter().enumerate() {
            for b in (0x80..=0xffu8).chain([0x1a]) {
                let c = dec[b as usize];
                if !c.is_ascii() {
                    m.entry(c).or_insert([0; 10])[enc] = b;
                }
            }
        }
        let mut v: Vec<_> = m.into_iter().collect();
        v.sort_by_key(|e| e.0);
        v
    })
}

fn charmap_bytes(c: char) -> Option<&'static [u8; 10]> {
    let t = charmap_table();
    t.binary_search_by_key(&c, |e| e.0).ok().map(|i| &t[i].1)
}

/// The codecs (bit i = CHARMAP_NAMES[i]) the text could have been decoded from
/// (chardata.possible_encoding): every character is in \x00-\x19, \x1b-\x7f or is what the codec
/// decodes bytes 0x80-0xff and 0x1a to.
fn possible_encodings(t: &[char]) -> u16 {
    let all = (1u16 << CHARMAP_NAMES.len()) - 1;
    let mut ok = all;
    for &c in t {
        if c.is_ascii() {
            if c == '\u{1a}' {
                // Only codecs that decode byte 0x1a as itself.
                ok &= (0..CHARMAP_NAMES.len()).filter(|&e| CHARMAP_DECODE[e][0x1a] == c).fold(0, |m, e| m | 1 << e);
            }
        } else {
            ok &= charmap_bytes(c).map(|b| b.iter().enumerate().filter(|(_, &v)| v != 0).fold(0, |m, (e, _)| m | 1 << e)).unwrap_or(0);
        }
        if ok == 0 {
            break;
        }
    }
    ok
}

fn possible_ascii(t: &[char]) -> bool {
    t.iter().all(|c| c.is_ascii())
}

fn charmap_encode(t: &[char], enc: usize) -> Vec<u8> {
    t.iter().map(|&c| if c.is_ascii() && c != '\u{1a}' { c as u8 } else if c.is_ascii() { 0x1a } else { charmap_bytes(c).unwrap()[enc] }).collect()
}

fn sloppy_1252() -> usize {
    1
}

// ---------- byte fixes ----------

/// A byte in [\x80-\x84\x86-\x9f\xa1-\xbf].
fn altered_cont(b: u8) -> bool {
    matches!(b, 0x80..=0x84 | 0x86..=0x9f | 0xa1..=0xbf)
}

/// ALTERED_UTF8_RE at position i: the length of the match.
fn altered_at(b: &[u8], i: usize) -> Option<usize> {
    let g = |k: usize| b.get(i + k).copied();
    let sp = |k: usize| g(k) == Some(b' ');
    let x = |k: usize| g(k).is_some_and(altered_cont);
    let c0 = g(0)?;
    if matches!(c0, 0xc2 | 0xc3 | 0xc5 | 0xce | 0xd0 | 0xd9) && sp(1) {
        return Some(2);
    }
    if matches!(c0, 0xe2 | 0xe3) && sp(1) && x(2) {
        return Some(3);
    }
    if (0xe0..=0xe3).contains(&c0) && x(1) && sp(2) {
        return Some(3);
    }
    if c0 == 0xf0 {
        let any = |k: usize| g(k).is_some_and(|v| (0x80..=0xbf).contains(&v));
        if sp(1) && any(2) && any(3) {
            return Some(4);
        }
        if any(1) && sp(2) && any(3) {
            return Some(4);
        }
        if any(1) && any(2) && sp(3) {
            return Some(4);
        }
    }
    None
}

fn altered_search(b: &[u8]) -> bool {
    (0..b.len()).any(|i| altered_at(b, i).is_some())
}

/// fixes.restore_byte_a0.
fn restore_byte_a0(b: &[u8]) -> Vec<u8> {
    // A_GRAVE_WORD_RE: b"\xc3 (?! |quele|quela|quilo|s )" -> b"\xc3\xa0 "
    let mut s = Vec::with_capacity(b.len() + 4);
    let mut i = 0;
    while i < b.len() {
        if b[i] == 0xc3 && b.get(i + 1) == Some(&b' ') {
            let rest = &b[i + 2..];
            let blocked = rest.starts_with(b" ") || rest.starts_with(b"quele") || rest.starts_with(b"quela") || rest.starts_with(b"quilo") || rest.starts_with(b"s ");
            if !blocked {
                s.extend_from_slice(b"\xc3\xa0 ");
                i += 2;
                continue;
            }
        }
        s.push(b[i]);
        i += 1;
    }
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if let Some(l) = altered_at(&s, i) {
            out.extend(s[i..i + l].iter().map(|&v| if v == b' ' { 0xa0 } else { v }));
            i += l;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

/// LOSSY_UTF8_RE at position i: the length of the match.
fn lossy_at(b: &[u8], i: usize) -> Option<usize> {
    let g = |k: usize| b.get(i + k).copied();
    let q = |k: usize| matches!(g(k), Some(0x1a) | Some(b'?'));
    let c = |k: usize| g(k).is_some_and(|v| v == 0x1a || (0x80..=0xbf).contains(&v));
    let qc = |k: usize| g(k).is_some_and(|v| v == 0x1a || v == b'?' || (0x80..=0xbf).contains(&v));
    let c0 = g(0)?;
    if (0xc2..=0xdf).contains(&c0) && g(1) == Some(0x1a) {
        return Some(2);
    }
    if (0xc2..=0xc3).contains(&c0) && g(1) == Some(b'?') {
        return Some(2);
    }
    if c0 == 0xed {
        let hi = g(1).is_some_and(|v| (0xa0..=0xaf).contains(&v));
        let lo = g(4).is_some_and(|v| (0xb0..=0xbf).contains(&v));
        if hi && q(2) && g(3) == Some(0xed) && lo && qc(5) {
            return Some(6);
        }
        if hi && qc(2) && g(3) == Some(0xed) && lo && q(5) {
            return Some(6);
        }
    }
    if (0xe0..=0xef).contains(&c0) {
        if q(1) && c(2) {
            return Some(3);
        }
        if c(1) && q(2) {
            return Some(3);
        }
    }
    if (0xf0..=0xf4).contains(&c0) {
        if q(1) && c(2) && c(3) {
            return Some(4);
        }
        if c(1) && q(2) && c(3) {
            return Some(4);
        }
        if c(1) && c(2) && q(3) {
            return Some(4);
        }
    }
    if c0 == 0x1a {
        return Some(1);
    }
    None
}

/// fixes.replace_lossy_sequences.
fn replace_lossy_sequences(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if let Some(l) = lossy_at(b, i) {
            out.extend_from_slice("\u{fffd}".as_bytes());
            i += l;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

/// bytes.decode("utf-8-variants"): UTF-8 that also accepts CESU-8 surrogate pairs and the Java
/// null (C0 80). None where Python raises UnicodeDecodeError.
fn decode_utf8_variants(b: &[u8]) -> Option<String> {
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    let n = b.len();
    // `$` in a bytes regex: the end, or just before a final newline.
    let dollar = |k: usize| k == n || (k + 1 == n && b[k] == b'\n');
    while i < n {
        if b[i] == 0xc0 && i + 1 < n && (b[i + 1] == 0x80 || dollar(i + 1)) {
            out.push('\0');
            i += 2;
            continue;
        }
        if b[i] == 0xed && n - i >= 6 {
            let in_r = |k: usize, lo: u8, hi: u8| (lo..=hi).contains(&b[i + k]);
            if in_r(1, 0xa0, 0xaf) && in_r(2, 0x80, 0xbf) && b[i + 3] == 0xed && in_r(4, 0xb0, 0xbf) && (in_r(5, 0x80, 0xbf) || dollar(i + 5)) {
                let cp = (((b[i + 1] & 0x0f) as u32) << 16) + (((b[i + 2] & 0x3f) as u32) << 10) + (((b[i + 4] & 0x0f) as u32) << 6) + (b[i + 5] & 0x3f) as u32 + 0x10000;
                out.push(char::from_u32(cp)?);
                i += 6;
                continue;
            }
        }
        // One ordinary UTF-8 character, strictly.
        let len = match b[i] {
            0x00..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return None,
        };
        let s = std::str::from_utf8(b.get(i..i + len)?).ok()?;
        out.push_str(s);
        i += len;
    }
    Some(out)
}

// ---------- the UTF-8 detector (UTF8_DETECTOR_RE) ----------

/// The end of a UTF8_DETECTOR_RE match starting at i, if one starts there.
fn utf8_detector_at(t: &[char], i: usize) -> Option<usize> {
    if i > 0 && in_ranges(t[i - 1], &CLUE_UTF8_CONTINUATION_STRICT) {
        return None;
    }
    let cont = |k: usize| t.get(k).is_some_and(|&c| in_ranges(c, &CLUE_UTF8_CONTINUATION));
    let mut j = i;
    while let Some(&c) = t.get(j) {
        if in_ranges(c, &CLUE_UTF8_FIRST_OF_2) && cont(j + 1) {
            j += 2;
        } else if in_ranges(c, &CLUE_UTF8_FIRST_OF_3) && cont(j + 1) && cont(j + 2) {
            j += 3;
        } else if in_ranges(c, &CLUE_UTF8_FIRST_OF_4) && cont(j + 1) && cont(j + 2) && cont(j + 3) {
            j += 4;
        } else {
            break;
        }
    }
    (j > i).then_some(j)
}

fn utf8_detector_search(t: &[char]) -> bool {
    (0..t.len()).any(|i| utf8_detector_at(t, i).is_some())
}

/// fixes.decode_inconsistent_utf8.
fn decode_inconsistent_utf8(t: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        if let Some(e) = utf8_detector_at(t, i) {
            let sub = &t[i..e];
            if sub.len() < t.len() && is_bad(sub) {
                out.extend(fix_encoding(sub));
            } else {
                out.extend_from_slice(sub);
            }
            i = e;
        } else {
            out.push(t[i]);
            i += 1;
        }
    }
    out
}

// ---------- text fixers ----------

/// fixes.unescape_html: `&#?[0-9A-Za-z]{1,24};` replaced by ftfy's entity table or, for numeric
/// references, by html.unescape when the whole reference is consumed.
fn unescape_html(t: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        if t[i] == '&' {
            let mut j = i + 1;
            if t.get(j) == Some(&'#') {
                j += 1;
            }
            let start = j;
            while j < t.len() && j - start < 24 && t[j].is_ascii_alphanumeric() {
                j += 1;
            }
            // The {1,24} run must be followed by ';' (backtracking can't help: ';' isn't alphanumeric).
            if j > start && t.get(j) == Some(&';') {
                let ent: String = t[i..=j].iter().collect();
                if let Ok(k) = HTML_ENTITIES.binary_search_by(|(name, _)| name.as_bytes().cmp(ent.as_bytes())) {
                    out.extend(HTML_ENTITIES[k].1.chars());
                } else if ent.starts_with("&#") {
                    match numeric_charref(&ent[2..ent.len() - 1]) {
                        Some(s) => out.extend(s.chars()),
                        None => out.extend(ent.chars()),
                    }
                } else {
                    out.extend(ent.chars());
                }
                i = j + 1;
                continue;
            }
        }
        out.push(t[i]);
        i += 1;
    }
    out
}

/// html.unescape of "&#<body>;" when the reference uses the whole body (otherwise ftfy keeps the
/// original text, because the result would still contain ';').
fn numeric_charref(body: &str) -> Option<String> {
    let (digits, radix) = match body.strip_prefix('x').or_else(|| body.strip_prefix('X')) {
        Some(h) => (h, 16),
        None => (body, 10),
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    // Python ints don't overflow; anything this long is past 0x10FFFF.
    let num = u64::from_str_radix(digits.trim_start_matches('0').get(..12).unwrap_or(digits.trim_start_matches('0')), radix).ok();
    let num = if digits.trim_start_matches('0').len() > 12 { u64::MAX } else { num.unwrap_or(0) };
    if let Ok(k) = INVALID_CHARREFS.binary_search_by(|&(n, _)| (n as u64).cmp(&num)) {
        return Some(INVALID_CHARREFS[k].1.to_string());
    }
    if (0xd800..=0xdfff).contains(&num) || num > 0x10ffff {
        return Some("\u{fffd}".into());
    }
    let c = char::from_u32(num as u32)?;
    if in_ranges(c, &INVALID_CODEPOINTS) {
        return Some(String::new());
    }
    Some(c.to_string())
}

/// fixes.remove_terminal_escapes: "\x1b[" (digits or ;)* letter.
fn remove_terminal_escapes(t: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        if t[i] == '\u{1b}' && t.get(i + 1) == Some(&'[') {
            let mut j = i + 2;
            while j < t.len() && (is_digit(t[j]) || t[j] == ';') {
                j += 1;
            }
            if t.get(j).is_some_and(|c| c.is_ascii_alphabetic()) {
                i = j + 1;
                continue;
            }
        }
        out.push(t[i]);
        i += 1;
    }
    out
}

fn translate(t: &[char], table: &[(char, &str)]) -> Vec<char> {
    let mut out = Vec::with_capacity(t.len());
    for &c in t {
        if c.is_ascii() {
            out.push(c);
            continue;
        }
        match table.binary_search_by(|&(k, _)| k.cmp(&c)) {
            Ok(k) => out.extend(table[k].1.chars()),
            Err(_) => out.push(c),
        }
    }
    out
}

fn fix_c1_controls(t: &[char]) -> Vec<char> {
    t.iter().map(|&c| if ('\u{80}'..='\u{9f}').contains(&c) { CHARMAP_DECODE[sloppy_1252()][c as usize] } else { c }).collect()
}

fn uncurl_quotes(t: &[char]) -> Vec<char> {
    t.iter()
        .map(|&c| match c {
            '\u{201c}'..='\u{201f}' => '"',
            '\u{2bc}' | '\u{2018}'..='\u{201b}' => '\'',
            _ => c,
        })
        .collect()
}

fn fix_line_breaks(t: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        match t[i] {
            '\r' => {
                out.push('\n');
                if t.get(i + 1) == Some(&'\n') {
                    i += 1;
                }
            }
            '\u{2028}' | '\u{2029}' | '\u{85}' => out.push('\n'),
            c => out.push(c),
        }
        i += 1;
    }
    out
}

fn remove_control_chars(t: &[char]) -> Vec<char> {
    t.iter().copied().filter(|&c| matches!(c, ' '..='~') || !in_ranges(c, &CONTROL_CHARS)).collect()
}

// ---------- NFC ----------

fn ccc(c: char) -> u8 {
    if (c as u32) < 0x300 {
        return 0;
    }
    CCC.binary_search_by(|&(k, _)| k.cmp(&c)).map(|i| CCC[i].1).unwrap_or(0)
}

const S_BASE: u32 = 0xac00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11a7;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = 588;
const S_COUNT: u32 = 11172;

fn compose_pair(a: char, b: char) -> Option<char> {
    let (au, bu) = (a as u32, b as u32);
    if (L_BASE..L_BASE + 19).contains(&au) && (V_BASE..V_BASE + 21).contains(&bu) {
        return char::from_u32(S_BASE + ((au - L_BASE) * 21 + (bu - V_BASE)) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&au) && (au - S_BASE).is_multiple_of(T_COUNT) && (T_BASE + 1..T_BASE + T_COUNT).contains(&bu) {
        return char::from_u32(au + (bu - T_BASE));
    }
    COMPOSE.binary_search_by(|&(x, y, _)| (x, y).cmp(&(a, b))).ok().map(|i| COMPOSE[i].2)
}

/// Characters that NFC can change or combine with (the "No" and "Maybe" of the NFC quick check,
/// plus every non-starter), as a bitmap over all code points.
fn nfc_unstable() -> &'static Vec<u64> {
    static B: OnceLock<Vec<u64>> = OnceLock::new();
    B.get_or_init(|| {
        let mut b = vec![0u64; 0x110000 / 64];
        let mut set = |c: char| b[c as usize / 64] |= 1 << (c as usize % 64);
        for &(c, k) in CCC.iter() {
            if k != 0 {
                set(c);
            }
        }
        for &(_, second, _) in COMPOSE.iter() {
            set(second);
        }
        for u in (V_BASE..V_BASE + 21).chain(T_BASE + 1..T_BASE + T_COUNT) {
            set(char::from_u32(u).unwrap());
        }
        for &(c, _) in DECOMP.iter() {
            if nfc_full(&[c]) != [c] {
                set(c);
            }
        }
        b
    })
}

/// unicodedata.normalize("NFC", ...), with Python's Unicode tables.
pub fn nfc(t: &[char]) -> Vec<char> {
    if t.iter().all(|&c| (c as u32) < 0x300) {
        return t.to_vec();
    }
    let b = nfc_unstable();
    if !t.iter().any(|&c| b[c as usize / 64] & (1 << (c as usize % 64)) != 0) {
        return t.to_vec();
    }
    nfc_full(t)
}

fn nfc_full(t: &[char]) -> Vec<char> {
    let mut d: Vec<char> = Vec::with_capacity(t.len());
    for &c in t {
        let u = c as u32;
        if (S_BASE..S_BASE + S_COUNT).contains(&u) {
            let s = u - S_BASE;
            d.push(char::from_u32(L_BASE + s / N_COUNT).unwrap());
            d.push(char::from_u32(V_BASE + (s % N_COUNT) / T_COUNT).unwrap());
            if !s.is_multiple_of(T_COUNT) {
                d.push(char::from_u32(T_BASE + s % T_COUNT).unwrap());
            }
        } else if let Ok(k) = DECOMP.binary_search_by(|&(k, _)| k.cmp(&c)) {
            d.extend(DECOMP[k].1.chars());
        } else {
            d.push(c);
        }
    }
    // Canonical ordering: stable sort of each run of non-starters by combining class.
    let mut i = 0;
    while i < d.len() {
        if ccc(d[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < d.len() && ccc(d[i]) != 0 {
            i += 1;
        }
        d[start..i].sort_by_key(|&c| ccc(c));
    }
    let mut out: Vec<char> = Vec::with_capacity(d.len());
    let mut starter: Option<usize> = None;
    let mut last: i32 = -1;
    for c in d {
        let cc = ccc(c) as i32;
        if let Some(si) = starter {
            let blocked = last != -1 && last >= cc;
            if !blocked && (last == -1 || cc != 0) {
                if let Some(comp) = compose_pair(out[si], c) {
                    out[si] = comp;
                    continue;
                }
            }
        }
        if cc == 0 {
            starter = Some(out.len());
            last = -1;
        } else {
            last = cc;
        }
        out.push(c);
    }
    out
}

// ---------- ftfy's fixing loop ----------

#[derive(Clone)]
pub struct Config {
    /// None = "auto".
    pub unescape_html: Option<bool>,
    pub remove_terminal_escapes: bool,
    pub fix_encoding: bool,
    pub fix_latin_ligatures: bool,
    pub fix_character_width: bool,
    pub uncurl_quotes: bool,
    pub fix_line_breaks: bool,
    pub remove_control_chars: bool,
    pub normalization: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            unescape_html: None,
            remove_terminal_escapes: true,
            fix_encoding: true,
            fix_latin_ligatures: true,
            fix_character_width: true,
            uncurl_quotes: true,
            fix_line_breaks: true,
            remove_control_chars: true,
            normalization: true,
        }
    }
}

pub type Step = (&'static str, &'static str);

/// ftfy._fix_encoding_one_step_and_explain (default settings for the encoding fixes).
fn fix_encoding_one_step(t: &[char]) -> (Vec<char>, Vec<Step>) {
    if t.is_empty() || possible_ascii(t) || !is_bad(t) {
        return (t.to_vec(), vec![]);
    }
    let mut possible = vec![];
    let encs = possible_encodings(t);
    for (enc, &name) in CHARMAP_NAMES.iter().enumerate() {
        if encs & (1 << enc) == 0 {
            continue;
        }
        possible.push(name);
        let mut bytes = charmap_encode(t, enc);
        let mut steps: Vec<Step> = vec![("encode", name)];
        if name != "macroman" && altered_search(&bytes) {
            let r = restore_byte_a0(&bytes);
            if r != bytes {
                steps.push(("transcode", "restore_byte_a0"));
                bytes = r;
            }
        }
        if name.starts_with("sloppy") {
            let r = replace_lossy_sequences(&bytes);
            if r != bytes {
                steps.push(("transcode", "replace_lossy_sequences"));
                bytes = r;
            }
        }
        let variants = bytes.contains(&0xed) || bytes.contains(&0xc0);
        let decoded = if variants { decode_utf8_variants(&bytes) } else { String::from_utf8(bytes).ok() };
        if let Some(s) = decoded {
            steps.push(("decode", if variants { "utf-8-variants" } else { "utf-8" }));
            return (s.chars().collect(), steps);
        }
    }
    if utf8_detector_search(t) {
        let fixed = decode_inconsistent_utf8(t);
        if fixed != t {
            return (fixed, vec![("apply", "decode_inconsistent_utf8")]);
        }
    }
    if possible.contains(&"latin-1") {
        // ftfy checks for "windows-1252", which is never in the list (it has "sloppy-windows-1252"),
        // so it always tries latin-1 -> strict windows-1252.
        let mut s = Vec::with_capacity(t.len());
        let mut ok = true;
        for &c in t {
            let b = c as u32;
            let d = if (0x80..=0x9f).contains(&b) { WINDOWS_1252_STRICT[b as usize] } else { b };
            if d == 0 && b != 0 {
                ok = false;
                break;
            }
            s.push(char::from_u32(d).unwrap());
        }
        if ok && s != t {
            return (s, vec![("encode", "latin-1"), ("decode", "windows-1252")]);
        }
    }
    if t.iter().any(|c| ('\u{80}'..='\u{9f}').contains(c)) {
        return (fix_c1_controls(t), vec![("transcode", "fix_c1_controls")]);
    }
    (t.to_vec(), vec![])
}

/// ftfy.fix_encoding_and_explain.
fn fix_encoding_and_explain(t: &[char]) -> (Vec<char>, Vec<Step>) {
    let mut text = t.to_vec();
    let mut plan = vec![];
    loop {
        let (next, steps) = fix_encoding_one_step(&text);
        plan.extend(steps);
        if next == text {
            return (next, plan);
        }
        text = next;
    }
}

/// ftfy.fix_encoding.
pub fn fix_encoding(t: &[char]) -> Vec<char> {
    fix_encoding_and_explain(t).0
}

/// ftfy.fix_and_explain for one segment.
pub fn fix_and_explain(t: &[char], config: &Config) -> (Vec<char>, Vec<Step>) {
    let mut cfg = config.clone();
    // Printable ASCII with no '&' has nothing for any fixer to change.
    if t.iter().all(|&c| matches!(c, ' '..='%' | '\''..='~' | '\n' | '\t')) {
        return (t.to_vec(), vec![]);
    }
    if cfg.unescape_html.is_none() && t.contains(&'<') {
        cfg.unescape_html = Some(false);
    }
    let mut text = t.to_vec();
    let mut steps: Vec<Step> = vec![];
    let in_table = |table: &[(char, &str)], c: char| !c.is_ascii() && table.binary_search_by(|&(k, _)| k.cmp(&c)).is_ok();
    loop {
        let orig = text.clone();
        // Each fixer runs only when the text has something it would change.
        let apply = |on: bool, name: &'static str, needed: &dyn Fn(&char) -> bool, f: &dyn Fn(&[char]) -> Vec<char>, text: &mut Vec<char>, steps: &mut Vec<Step>| {
            if on && text.iter().any(needed) {
                let fixed = f(text);
                if fixed != *text {
                    steps.push(("apply", name));
                }
                *text = fixed;
            }
        };
        apply(cfg.unescape_html != Some(false), "unescape_html", &|&c| c == '&', &unescape_html, &mut text, &mut steps);
        if cfg.fix_encoding {
            let (fixed, s) = fix_encoding_and_explain(&text);
            steps.extend(s);
            text = fixed;
        }
        apply(true, "fix_c1_controls", &|&c| ('\u{80}'..='\u{9f}').contains(&c), &fix_c1_controls, &mut text, &mut steps);
        apply(cfg.fix_latin_ligatures, "fix_latin_ligatures", &|&c| in_table(&LIGATURES, c), &|t| translate(t, &LIGATURES), &mut text, &mut steps);
        apply(cfg.fix_character_width, "fix_character_width", &|&c| in_table(&WIDTH_MAP, c), &|t| translate(t, &WIDTH_MAP), &mut text, &mut steps);
        apply(cfg.uncurl_quotes, "uncurl_quotes", &|&c| matches!(c, '\u{201c}'..='\u{201f}' | '\u{2bc}' | '\u{2018}'..='\u{201b}'), &uncurl_quotes, &mut text, &mut steps);
        apply(cfg.fix_line_breaks, "fix_line_breaks", &|&c| matches!(c, '\r' | '\u{2028}' | '\u{2029}' | '\u{85}'), &fix_line_breaks, &mut text, &mut steps);
        // fix_surrogates: JSON text can't hold lone surrogates, so there is nothing to fix.
        apply(cfg.remove_terminal_escapes, "remove_terminal_escapes", &|&c| c == '\u{1b}', &remove_terminal_escapes, &mut text, &mut steps);
        apply(cfg.remove_control_chars, "remove_control_chars", &|&c| !matches!(c, ' '..='~') && in_ranges(c, &CONTROL_CHARS), &remove_control_chars, &mut text, &mut steps);
        if cfg.normalization {
            let fixed = nfc(&text);
            if fixed != text {
                steps.push(("normalize", "NFC"));
            }
            text = fixed;
        }
        if text == orig {
            return (text, steps);
        }
    }
}

const MAX_DECODE_LENGTH: usize = 1_000_000;

/// ftfy.fix_text: line by line, with the steps of every line.
pub fn fix_text(s: &str, config: &Config) -> (String, Vec<Step>) {
    let t: Vec<char> = s.chars().collect();
    let mut cfg = config.clone();
    let mut out = String::with_capacity(s.len());
    let mut steps = vec![];
    let mut pos = 0;
    while pos < t.len() {
        let mut end = t[pos..].iter().position(|&c| c == '\n').map(|k| pos + k + 1).unwrap_or(t.len());
        if end - pos > MAX_DECODE_LENGTH {
            end = pos + MAX_DECODE_LENGTH;
        }
        let seg = &t[pos..end];
        if cfg.unescape_html.is_none() && seg.contains(&'<') {
            cfg.unescape_html = Some(false);
        }
        let (fixed, st) = fix_and_explain(seg, &cfg);
        out.extend(fixed);
        steps.extend(st);
        pos = end;
    }
    (out, steps)
}

// ---------- records and options ----------

struct Options {
    fields: Vec<String>,
    all: bool,
    into: String,
    list: Option<String>,
    explain: bool,
    config: Config,
}

fn options(v: &Value) -> Result<Options, String> {
    let o = match v {
        Value::Null => Map::new(),
        Value::Object(o) => o.clone(),
        _ => return Err("_options must be an object".into()),
    };
    let mut config = Config::default();
    let mut opt = Options { fields: vec!["text".into()], all: false, into: "text_fixes".into(), list: None, explain: true, config: Config::default() };
    for (k, v) in &o {
        let flag = |v: &Value| v.as_bool().ok_or_else(|| format!("_options.{k} must be true or false"));
        match k.as_str() {
            "fields" | "field" => match v {
                Value::String(s) if s == "*" => opt.all = true,
                Value::String(s) if !s.is_empty() => opt.fields = vec![s.clone()],
                Value::Array(a) if !a.is_empty() && a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())) => {
                    opt.fields = a.iter().map(|x| x.as_str().unwrap().to_owned()).collect();
                    opt.all = opt.fields.iter().any(|f| f == "*");
                }
                _ => return Err("_options.fields must be a field name, a list of field names, or \"*\" for every text field".into()),
            },
            "into" => opt.into = v.as_str().filter(|s| !s.is_empty()).ok_or("_options.into must be a non-empty string")?.to_owned(),
            "list" => opt.list = Some(v.as_str().ok_or("_options.list must be a field name")?.to_owned()),
            "explain" => opt.explain = flag(v)?,
            "unescape_html" => {
                config.unescape_html = match v {
                    Value::String(s) if s == "auto" => None,
                    Value::Bool(b) => Some(*b),
                    _ => return Err("_options.unescape_html must be \"auto\", true or false".into()),
                }
            }
            "fix_encoding" => config.fix_encoding = flag(v)?,
            "fix_latin_ligatures" => config.fix_latin_ligatures = flag(v)?,
            "fix_character_width" => config.fix_character_width = flag(v)?,
            "uncurl_quotes" => config.uncurl_quotes = flag(v)?,
            "fix_line_breaks" => config.fix_line_breaks = flag(v)?,
            "remove_terminal_escapes" => config.remove_terminal_escapes = flag(v)?,
            "remove_control_chars" => config.remove_control_chars = flag(v)?,
            "normalization" => {
                config.normalization = match v {
                    Value::String(s) if s == "NFC" => true,
                    Value::Null | Value::Bool(false) => false,
                    _ => return Err("_options.normalization must be \"NFC\" or null".into()),
                }
            }
            _ => return Err(format!("unknown option '{k}'")),
        }
    }
    opt.config = config;
    Ok(opt)
}

fn fail(mut m: Map<String, Value>, e: String) -> Value {
    m.insert("ok".into(), json!(false));
    m.insert("error".into(), json!(e));
    Value::Object(m)
}

fn get_mut<'a>(v: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    let mut cur = v;
    for p in path.split('.') {
        cur = match cur {
            Value::Object(o) => o.get_mut(p)?,
            Value::Array(a) => a.get_mut(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// Fix one text value in place; record what changed.
fn fix_value(v: &mut Value, path: &str, opt: &Options, fixes: &mut Vec<Value>) {
    if let Value::String(s) = v {
        let (fixed, steps) = fix_text(s, &opt.config);
        if fixed != *s {
            let mut f = json!({ "field": path, "from": s.clone(), "to": fixed.clone() });
            if opt.explain {
                f["steps"] = Value::Array(steps.iter().map(|(a, p)| json!([a, p])).collect());
            }
            fixes.push(f);
            *s = fixed;
        }
    }
}

fn fix_all(v: &mut Value, path: &str, opt: &Options, fixes: &mut Vec<Value>) {
    match v {
        Value::String(_) => fix_value(v, path, opt, fixes),
        Value::Array(a) => {
            for (i, x) in a.iter_mut().enumerate() {
                fix_all(x, &format!("{path}.{i}"), opt, fixes);
            }
        }
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                fix_all(x, &p, opt, fixes);
            }
        }
        _ => {}
    }
}

/// Fix the chosen fields of one object; the report of what changed.
fn fix_object(o: &mut Value, opt: &Options) -> Value {
    let mut fixes = vec![];
    if opt.all {
        fix_all(o, "", opt, &mut fixes);
    } else {
        for f in &opt.fields {
            if let Some(v) = get_mut(o, f) {
                fix_value(v, f, opt, &mut fixes);
            }
        }
    }
    json!({ "changed": fixes.len(), "fixes": fixes })
}

fn fix_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = match options(&m.remove("_options").unwrap_or(Value::Null)) {
        Ok(o) => o,
        Err(e) => return fail(m, e),
    };
    if let Some(list) = &opt.list {
        let Some(Value::Array(items)) = m.remove(list) else {
            return fail(m, format!("field '{list}' is not a list"));
        };
        let (mut changed_items, mut changed_fields) = (0, 0);
        let out: Vec<Value> = items
            .into_iter()
            .map(|item| match item {
                Value::String(s) => {
                    let (fixed, steps) = fix_text(&s, &opt.config);
                    if fixed != s {
                        changed_items += 1;
                        changed_fields += 1;
                    }
                    let mut r = json!({ "text": fixed, "changed": fixed != s });
                    if opt.explain && fixed != s {
                        r["from"] = json!(s);
                        r["steps"] = Value::Array(steps.iter().map(|(a, p)| json!([a, p])).collect());
                    }
                    r
                }
                mut obj @ Value::Object(_) => {
                    let rep = fix_object(&mut obj, &opt);
                    let n = rep["changed"].as_u64().unwrap_or(0);
                    if n > 0 {
                        changed_items += 1;
                        changed_fields += n;
                    }
                    obj[opt.into.as_str()] = rep;
                    obj
                }
                other => other,
            })
            .collect();
        m.insert(list.clone(), Value::Array(out));
        m.insert("text_fixer_summary".into(), json!({ "items_changed": changed_items, "fields_changed": changed_fields }));
        return Value::Object(m);
    }
    let mut v = Value::Object(m);
    if !opt.all && opt.fields.iter().all(|f| get_mut(&mut v, f).is_none()) {
        let Value::Object(m) = v else { unreachable!() };
        return fail(m, format!("no \"{}\" field: set _options.fields (or \"*\" for every text field)", opt.fields.join("\", \"")));
    }
    let rep = fix_object(&mut v, &opt);
    v[opt.into.as_str()] = rep;
    v
}

#[cfg(test)]
mod tests;
