//! Neblex sandboxed module: read dates and times written in almost any format ("March 5th, 2024
//! 5pm", "05/03/24", "Thu, 25 Sep 2003 10:49:41 -0300", "20240305T1730", "Invoice dated 3rd of
//! March 2024") with the same results as Python's python-dateutil (4.0.0) `dateutil.parser.parse`.
//! A Rust port of dateutil's parser: the `_timelex` tokenizer, the `parserinfo` word tables,
//! `_parse`, the `_ymd` day/month/year resolution, `_build_naive` and `_build_tzaware`, with
//! dateutil's quirks kept. Python's Unicode character classes come from Python 3.12
//! (tools/gen_tables.py).
//! dateutil is Copyright 2003-2011 Gustavo Niemeyer, 2012-2014 Tomi Pieviläinen, 2014-2016 Yaron
//! de Leeuw, 2015- Paul Ganssle and the dateutil contributors; BSD 3-Clause and Apache License 2.0
//! (LICENSE-dateutil). This port follows its code.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the options.

use serde_json::{json, Map, Value};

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
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(parse_record).collect()),
        Ok(v) => parse_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

// ---------- Python character classes ----------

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

/// str.isalpha
fn is_alpha(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphabetic()
    } else {
        in_ranges(c, &PY_ALPHA)
    }
}

/// str.isdigit
fn is_num(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_digit()
    } else {
        in_ranges(c, &PY_DIGIT)
    }
}

/// str.isspace
fn is_space(c: char) -> bool {
    if c.is_ascii() {
        matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | '\x1c'..='\x1f')
    } else {
        in_ranges(c, &PY_SPACE)
    }
}

/// The value of a decimal digit (what int(), float() and Decimal() accept), any script.
fn dec_digit(c: char) -> Option<u8> {
    if c.is_ascii_digit() {
        return Some(c as u8 - b'0');
    }
    if c.is_ascii() {
        return None;
    }
    let u = c as u32;
    let i = PY_DECIMAL_ZERO.partition_point(|&z| z <= u);
    if i == 0 {
        return None;
    }
    let z = PY_DECIMAL_ZERO[i - 1];
    (u - z < 10).then(|| (u - z) as u8)
}

fn nchars(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().count()
    }
}

/// s[a:b] by characters, as Python slices.
fn slice(s: &str, a: usize, b: Option<usize>) -> String {
    let it = s.chars().skip(a);
    match b {
        Some(b) => it.take(b.saturating_sub(a)).collect(),
        None => it.collect(),
    }
}

/// str.isdigit on a whole string.
fn py_isdigit(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_num)
}

// ---------- the tokenizer (_timelex) ----------

pub fn timelex(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().filter(|&c| c != '\0').collect();
    let mut pos = 0;
    let mut charstack: Option<char> = None;
    let mut tokens = Vec::new();
    let mut eof = false;
    loop {
        let mut seenletters = false;
        let mut token = String::new();
        let mut has = false;
        // 0 none, 1 'a', 2 '0', 3 'a.', 4 '0.'
        let mut state = 0u8;
        while !eof {
            let nc = if let Some(c) = charstack.take() {
                c
            } else if pos < chars.len() {
                pos += 1;
                chars[pos - 1]
            } else {
                eof = true;
                break;
            };
            match state {
                0 => {
                    token.push(nc);
                    has = true;
                    if is_alpha(nc) {
                        state = 1;
                    } else if is_num(nc) {
                        state = 2;
                    } else if is_space(nc) {
                        token = " ".into();
                        break;
                    } else {
                        break;
                    }
                }
                1 => {
                    seenletters = true;
                    if is_alpha(nc) {
                        token.push(nc);
                    } else if nc == '.' {
                        token.push(nc);
                        state = 3;
                    } else {
                        charstack = Some(nc);
                        break;
                    }
                }
                2 => {
                    if is_num(nc) {
                        token.push(nc);
                    } else if nc == '.' || (nc == ',' && nchars(&token) >= 2) {
                        token.push(nc);
                        state = 4;
                    } else {
                        charstack = Some(nc);
                        break;
                    }
                }
                3 => {
                    seenletters = true;
                    if nc == '.' || is_alpha(nc) {
                        token.push(nc);
                    } else if is_num(nc) && token.ends_with('.') {
                        token.push(nc);
                        state = 4;
                    } else {
                        charstack = Some(nc);
                        break;
                    }
                }
                _ => {
                    if nc == '.' || is_num(nc) {
                        token.push(nc);
                    } else if is_alpha(nc) && token.ends_with('.') {
                        token.push(nc);
                        state = 3;
                    } else {
                        charstack = Some(nc);
                        break;
                    }
                }
            }
        }
        if !has {
            break;
        }
        let mut stack = Vec::new();
        if (state == 3 || state == 4) && (seenletters || token.matches('.').count() > 1 || token.ends_with(['.', ','])) {
            // re.split("([.,])", token): pieces and the separators between them.
            let mut parts = Vec::new();
            let mut cur = String::new();
            for c in token.chars() {
                if c == '.' || c == ',' {
                    parts.push(std::mem::take(&mut cur));
                    parts.push(c.to_string());
                } else {
                    cur.push(c);
                }
            }
            parts.push(cur);
            let mut it = parts.into_iter();
            token = it.next().unwrap_or_default();
            stack.extend(it.filter(|t| !t.is_empty()));
        }
        if state == 4 && !token.contains('.') {
            token = token.replace(',', ".");
        }
        tokens.push(token);
        tokens.extend(stack);
    }
    tokens
}

// ---------- parserinfo ----------

fn lower_ascii(t: &str) -> Option<String> {
    // Only ASCII tokens can match the (ASCII) word tables: no other character lower-cases to a
    // letter used in them.
    t.is_ascii().then(|| t.to_ascii_lowercase())
}

fn lookup(t: &str, table: &[(&str, u8)]) -> Option<u8> {
    let l = lower_ascii(t)?;
    table.iter().find(|(w, _)| *w == l).map(|&(_, v)| v)
}

const JUMP: [&str; 18] = [" ", ".", ",", ";", "-", "/", "'", "at", "on", "and", "ad", "m", "t", "of", "st", "nd", "rd", "th"];
const WEEKDAYS: [(&str, u8); 14] = [
    ("mon", 0),
    ("monday", 0),
    ("tue", 1),
    ("tuesday", 1),
    ("wed", 2),
    ("wednesday", 2),
    ("thu", 3),
    ("thursday", 3),
    ("fri", 4),
    ("friday", 4),
    ("sat", 5),
    ("saturday", 5),
    ("sun", 6),
    ("sunday", 6),
];
const MONTHS: [(&str, u8); 24] = [
    ("jan", 1),
    ("january", 1),
    ("feb", 2),
    ("february", 2),
    ("mar", 3),
    ("march", 3),
    ("apr", 4),
    ("april", 4),
    ("may", 5),
    ("jun", 6),
    ("june", 6),
    ("jul", 7),
    ("july", 7),
    ("aug", 8),
    ("august", 8),
    ("sep", 9),
    ("sept", 9),
    ("september", 9),
    ("oct", 10),
    ("october", 10),
    ("nov", 11),
    ("november", 11),
    ("dec", 12),
    ("december", 12),
];
const HMS: [(&str, u8); 9] = [("h", 0), ("hour", 0), ("hours", 0), ("m", 1), ("minute", 1), ("minutes", 1), ("s", 2), ("second", 2), ("seconds", 2)];
const AMPM: [(&str, u8); 4] = [("am", 0), ("a", 0), ("pm", 1), ("p", 1)];
const UTCZONE: [&str; 4] = ["UTC", "GMT", "Z", "z"];

fn jump(t: &str) -> bool {
    lower_ascii(t).is_some_and(|l| JUMP.contains(&l.as_str()))
}
fn weekday(t: &str) -> Option<u8> {
    lookup(t, &WEEKDAYS)
}
fn month(t: &str) -> Option<u8> {
    lookup(t, &MONTHS)
}
fn hms(t: &str) -> Option<u8> {
    lookup(t, &HMS)
}
fn ampm(t: &str) -> Option<u8> {
    lookup(t, &AMPM)
}
fn pertain(t: &str) -> bool {
    lower_ascii(t).is_some_and(|l| l == "of")
}
fn utczone(t: &str) -> bool {
    lower_ascii(t).is_some_and(|l| matches!(l.as_str(), "utc" | "gmt" | "z"))
}
/// parserinfo.tzoffset: the name is looked up as written among the lower-cased UTC names.
fn tzoffset_of(name: &str) -> Option<i128> {
    matches!(name, "utc" | "gmt" | "z").then_some(0)
}

// ---------- Python numbers ----------

/// Saturation value for integers too large to matter (beyond any C long).
const SAT: i128 = 1_000_000_000_000_000_000_000_000_000_000;
const INT_MAX: i128 = i32::MAX as i128;
const LONG_MAX: i128 = i64::MAX as i128;

/// A non-negative Python int: its value (saturated) and its decimal digits.
#[derive(Clone, Debug, PartialEq)]
pub struct PInt {
    v: i128,
    s: String,
}

impl PInt {
    fn from_ascii(d: &str) -> PInt {
        let t = d.trim_start_matches('0');
        let s = if t.is_empty() { "0".to_string() } else { t.to_string() };
        let mut v: i128 = 0;
        for b in s.bytes() {
            v = v.saturating_mul(10).saturating_add((b - b'0') as i128).min(SAT);
        }
        PInt { v, s }
    }
    fn small(v: i128) -> PInt {
        PInt { v, s: v.to_string() }
    }
    fn mod400(&self) -> u32 {
        self.s.bytes().fold(0u32, |m, b| (m * 10 + (b - b'0') as u32) % 400)
    }
}

/// int(s) for a token: decimal digits of any script, nothing else.
fn py_int(s: &str) -> Result<PInt, E> {
    if s.is_empty() {
        return Err(E::Val);
    }
    let mut d = String::with_capacity(s.len());
    for c in s.chars() {
        d.push((b'0' + dec_digit(c).ok_or(E::Val)?) as char);
    }
    Ok(PInt::from_ascii(&d))
}

/// A finite non-negative decimal number as Decimal(token) reads it.
#[derive(Clone, Debug)]
pub struct Dec {
    ip: PInt,
    fp: String,
}

/// Decimal(token) for the tokens the parser sees: digits with at most one '.'. None when Decimal
/// would fail or give an infinity or NaN.
fn to_decimal(s: &str) -> Option<Dec> {
    let (mut ip, mut fp, mut dot, mut n) = (String::new(), String::new(), false, 0);
    for c in s.chars() {
        if c == '.' {
            if dot {
                return None;
            }
            dot = true;
        } else {
            let d = dec_digit(c)?;
            n += 1;
            if dot { &mut fp } else { &mut ip }.push((b'0' + d) as char);
        }
    }
    (n > 0).then(|| Dec { ip: PInt::from_ascii(&ip), fp })
}

enum FloatKind {
    Num,
    NanInf,
    No,
}

/// float(token): a number, an infinity or NaN, or not a float.
fn float_kind(s: &str) -> FloatKind {
    if to_decimal(s).is_some() {
        FloatKind::Num
    } else if lower_ascii(s).is_some_and(|l| matches!(l.as_str(), "nan" | "inf" | "infinity")) {
        FloatKind::NanInf
    } else {
        FloatKind::No
    }
}

impl Dec {
    fn frac_nonzero(&self) -> bool {
        self.fp.bytes().any(|b| b != b'0')
    }
    /// Compare with a small integer.
    fn cmp_int(&self, n: i128) -> std::cmp::Ordering {
        self.ip.v.cmp(&n).then(if self.frac_nonzero() { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal })
    }
    /// int(Decimal): truncation.
    fn int(&self) -> PInt {
        self.ip.clone()
    }
    /// Decimal `value % 1` (28-digit context): the fraction, rounded to 28 significant digits;
    /// DivisionImpossible when the integer part has more than 28 digits.
    fn mod1(&self) -> Result<Num, E> {
        if self.ip.s.len() > 28 {
            return Err(E::InvalidOp);
        }
        Ok(Num { d: self.fp.clone(), point: self.fp.len() }.round28())
    }
}

/// A non-negative decimal number: the digits `d` with `point` of them after the decimal point.
pub struct Num {
    d: String,
    point: usize,
}

impl Num {
    fn nonzero(&self) -> bool {
        self.d.bytes().any(|b| b != b'0')
    }

    fn int_part(&self) -> i128 {
        let n = self.d.len();
        let ip = if n > self.point { &self.d[..n - self.point] } else { "" };
        ip.bytes().fold(0i128, |v, b| v.saturating_mul(10).saturating_add((b - b'0') as i128).min(SAT))
    }

    /// Round half-even to 28 significant digits, as Python's default decimal context.
    fn round28(self) -> Num {
        let lead = self.d.bytes().take_while(|&b| b == b'0').count();
        let sig = &self.d.as_bytes()[lead..];
        if sig.len() <= 28 {
            return self;
        }
        let drop = sig.len() - 28;
        let rest = &sig[28..];
        let tail_nonzero = rest[1..].iter().any(|&b| b != b'0');
        let mut kd: Vec<u8> = sig[..28].iter().map(|b| b - b'0').collect();
        if rest[0] > b'5' || (rest[0] == b'5' && (tail_nonzero || kd[27] % 2 == 1)) {
            let mut k = kd.len();
            loop {
                if k == 0 {
                    kd.insert(0, 1);
                    break;
                }
                k -= 1;
                if kd[k] == 9 {
                    kd[k] = 0;
                } else {
                    kd[k] += 1;
                    break;
                }
            }
        }
        let mut d: String = kd.iter().map(|&b| (b + b'0') as char).collect();
        let point = if drop <= self.point {
            self.point - drop
        } else {
            d.push_str(&"0".repeat(drop - self.point));
            0
        };
        Num { d, point }
    }

    /// int(60 * self) in the 28-digit context.
    fn times60_int(&self) -> i128 {
        let mut out: Vec<u8> = Vec::with_capacity(self.d.len() + 2);
        let mut carry = 0u32;
        for b in self.d.bytes().rev() {
            let v = (b - b'0') as u32 * 6 + carry;
            out.push((v % 10) as u8);
            carry = v / 10;
        }
        while carry > 0 {
            out.push((carry % 10) as u8);
            carry /= 10;
        }
        let mut d: String = out.iter().rev().map(|&b| (b + b'0') as char).collect();
        d.push('0');
        Num { d, point: self.point }.round28().int_part()
    }
}

/// One of the exceptions dateutil.parser.parse raises, with Python's message.
#[derive(Debug, Clone, PartialEq)]
pub struct PyErr {
    pub kind: &'static str,
    pub message: String,
}

fn perr(kind: &'static str, message: impl Into<String>) -> PyErr {
    PyErr { kind, message: message.into() }
}

/// Errors inside `_parse`: ValueError and IndexError make it return None; the others escape.
#[derive(Debug)]
enum E {
    Val,
    InvalidOp,
}

// ---------- year, month, day (_ymd) ----------

#[derive(Default, Clone)]
struct Ymd {
    v: Vec<PInt>,
    century_specified: bool,
    dstridx: Option<usize>,
    mstridx: Option<usize>,
    ystridx: Option<usize>,
}

enum YVal<'a> {
    Str(&'a str),
    Dec(&'a Dec),
    Int(u8),
}

type Triple = (Option<PInt>, Option<PInt>, Option<PInt>);

fn is_leap(m400: u32) -> bool {
    m400.is_multiple_of(4) && (!m400.is_multiple_of(100) || m400 == 0)
}

fn days_in_month(m400: u32, month: i128) -> i128 {
    match month {
        2 => {
            if is_leap(m400) {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Ymd {
    fn could_be_day(&self, value: &Dec) -> bool {
        use std::cmp::Ordering::*;
        if self.dstridx.is_some() {
            return false;
        }
        let max = match self.mstridx {
            None => 31,
            Some(mi) => {
                let month = self.v[mi].v;
                let m400 = self.ystridx.map(|yi| self.v[yi].mod400()).unwrap_or(0);
                days_in_month(m400, month)
            }
        };
        value.cmp_int(1) != Less && value.cmp_int(max) != Greater
    }

    fn append(&mut self, val: YVal, label: Option<char>) -> Result<(), E> {
        let mut label = label;
        let n = match val {
            YVal::Str(s) => {
                if py_isdigit(s) && nchars(s) > 2 {
                    self.century_specified = true;
                    label = Some('Y');
                }
                py_int(s)?
            }
            YVal::Dec(d) => {
                if d.cmp_int(100) == std::cmp::Ordering::Greater {
                    self.century_specified = true;
                    label = Some('Y');
                }
                d.int()
            }
            YVal::Int(m) => PInt::small(m as i128),
        };
        self.v.push(n);
        let idx = self.v.len() - 1;
        match label {
            Some('M') => {
                if self.mstridx.is_some() {
                    return Err(E::Val);
                }
                self.mstridx = Some(idx);
            }
            Some('D') => {
                if self.dstridx.is_some() {
                    return Err(E::Val);
                }
                self.dstridx = Some(idx);
            }
            Some('Y') => {
                if self.ystridx.is_some() {
                    return Err(E::Val);
                }
                self.ystridx = Some(idx);
            }
            _ => {}
        }
        Ok(())
    }

    fn resolve(&self, yearfirst: bool, dayfirst: bool) -> Result<Triple, E> {
        let s = &self.v;
        let len = s.len();
        let strids: Vec<(char, usize)> =
            [('y', self.ystridx), ('m', self.mstridx), ('d', self.dstridx)].into_iter().filter_map(|(k, v)| v.map(|v| (k, v))).collect();
        if (len == strids.len() && len > 0) || (len == 3 && strids.len() == 2) {
            let mut strids = strids;
            if len == 3 && strids.len() == 2 {
                let missing = (0..3).find(|x| !strids.iter().any(|&(_, v)| v == *x)).unwrap();
                let key = ['y', 'm', 'd'].into_iter().find(|k| !strids.iter().any(|&(kk, _)| kk == *k)).unwrap();
                strids.push((key, missing));
            }
            let get = |k: char| strids.iter().find(|&&(kk, _)| kk == k).map(|&(_, v)| s[v].clone());
            return Ok((get('y'), get('m'), get('d')));
        }
        let (mut year, mut month, mut day) = (None, None, None);
        let g = |i: usize| s[i].clone();
        let v = |i: usize| s[i].v;
        let mstridx = self.mstridx;
        if len > 3 {
            return Err(E::Val);
        } else if len == 1 || (mstridx.is_some() && len == 2) {
            let other;
            if let Some(mi) = mstridx {
                month = Some(g(mi));
                other = g((mi + len - 1) % len);
            } else {
                other = g(0);
            }
            if len > 1 || mstridx.is_none() {
                if other.v > 31 {
                    year = Some(other);
                } else {
                    day = Some(other);
                }
            }
        } else if len == 2 {
            if v(0) > 31 {
                year = Some(g(0));
                month = Some(g(1));
            } else if v(1) > 31 {
                month = Some(g(0));
                year = Some(g(1));
            } else if dayfirst && v(1) <= 12 {
                day = Some(g(0));
                month = Some(g(1));
            } else {
                month = Some(g(0));
                day = Some(g(1));
            }
        } else if len == 3 {
            let (a, b, c) = (g(0), g(1), g(2));
            match mstridx {
                Some(0) => {
                    if b.v > 31 {
                        (month, year, day) = (Some(a), Some(b), Some(c));
                    } else {
                        (month, day, year) = (Some(a), Some(b), Some(c));
                    }
                }
                Some(1) => {
                    if a.v > 31 || (yearfirst && c.v <= 31) {
                        (year, month, day) = (Some(a), Some(b), Some(c));
                    } else {
                        (day, month, year) = (Some(a), Some(b), Some(c));
                    }
                }
                Some(2) => {
                    if b.v > 31 {
                        (day, year, month) = (Some(a), Some(b), Some(c));
                    } else {
                        (year, day, month) = (Some(a), Some(b), Some(c));
                    }
                }
                _ => {
                    if a.v > 31 || self.ystridx == Some(0) || (yearfirst && b.v <= 12 && c.v <= 31) {
                        if dayfirst && c.v <= 12 {
                            (year, day, month) = (Some(a), Some(b), Some(c));
                        } else {
                            (year, month, day) = (Some(a), Some(b), Some(c));
                        }
                    } else if a.v > 12 || (dayfirst && b.v <= 12) {
                        (day, month, year) = (Some(a), Some(b), Some(c));
                    } else {
                        (month, day, year) = (Some(a), Some(b), Some(c));
                    }
                }
            }
        }
        Ok((year, month, day))
    }
}

// ---------- _parse ----------

#[derive(Default, Debug)]
struct Res {
    year: Option<PInt>,
    month: Option<PInt>,
    day: Option<PInt>,
    weekday: Option<u8>,
    hour: Option<i128>,
    minute: Option<i128>,
    second: Option<i128>,
    microsecond: Option<i128>,
    tzname: Option<String>,
    tzoffset: Option<i128>,
    ampm: Option<u8>,
    century_specified: bool,
}

impl Res {
    fn len(&self) -> usize {
        [
            self.year.is_some(),
            self.month.is_some(),
            self.day.is_some(),
            self.weekday.is_some(),
            self.hour.is_some(),
            self.minute.is_some(),
            self.second.is_some(),
            self.microsecond.is_some(),
            self.tzname.is_some(),
            self.tzoffset.is_some(),
            self.ampm.is_some(),
        ]
        .iter()
        .filter(|&&b| b)
        .count()
    }
}

fn tk(l: &[String], i: usize) -> Result<&str, E> {
    l.get(i).map(|s| s.as_str()).ok_or(E::Val)
}

fn could_be_tzname(hour: Option<i128>, tzname: &Option<String>, tzoffset: Option<i128>, token: &str) -> bool {
    hour.is_some()
        && tzname.is_none()
        && tzoffset.is_none()
        && nchars(token) <= 5
        && (token.chars().all(|c| c.is_ascii_uppercase()) || UTCZONE.contains(&token))
}

fn ampm_valid(hour: Option<i128>, ampm: Option<u8>, fuzzy: bool) -> Result<bool, E> {
    let mut valid = true;
    if fuzzy && ampm.is_some() {
        valid = false;
    }
    match hour {
        None => {
            if fuzzy {
                valid = false;
            } else {
                return Err(E::Val);
            }
        }
        Some(h) if !(0..=12).contains(&h) => {
            if fuzzy {
                valid = false;
            } else {
                return Err(E::Val);
            }
        }
        _ => {}
    }
    Ok(valid)
}

fn adjust_ampm(hour: i128, ampm: u8) -> i128 {
    if hour < 12 && ampm == 1 {
        hour + 12
    } else if hour == 12 && ampm == 0 {
        0
    } else {
        hour
    }
}

fn parse_min_sec(value: &Dec) -> Result<(i128, Option<i128>), E> {
    let minute = value.int().v;
    let rem = value.mod1()?;
    let second = rem.nonzero().then(|| rem.times60_int());
    Ok((minute, second))
}

fn parsems(value: &str) -> Result<(i128, i128), E> {
    if !value.contains('.') {
        return Ok((py_int(value)?.v, 0));
    }
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() != 2 {
        return Err(E::Val);
    }
    let i = py_int(parts[0])?.v;
    let mut f: String = parts[1].to_string();
    let n = nchars(&f);
    if n < 6 {
        f.push_str(&"0".repeat(6 - n));
    }
    Ok((i, py_int(&slice(&f, 0, Some(6)))?.v))
}

fn find_hms_idx(idx: usize, l: &[String], allow_jump: bool) -> Option<usize> {
    let len = l.len();
    if idx + 1 < len && hms(&l[idx + 1]).is_some() {
        Some(idx + 1)
    } else if allow_jump && idx + 2 < len && l[idx + 1] == " " && hms(&l[idx + 2]).is_some() {
        Some(idx + 2)
    } else if idx > 0 && hms(&l[idx - 1]).is_some() {
        Some(idx - 1)
    } else if 1 < idx && idx == len - 1 && l[idx - 1] == " " && hms(&l[idx - 2]).is_some() {
        Some(idx - 2)
    } else {
        None
    }
}

fn assign_hms(res: &mut Res, value_repr: &str, hms_v: u8) -> Result<(), E> {
    let value = to_decimal(value_repr).ok_or(E::Val)?;
    match hms_v {
        0 => {
            res.hour = Some(value.int().v);
            let rem = value.mod1()?;
            if rem.nonzero() {
                res.minute = Some(rem.times60_int());
            }
        }
        1 => {
            let (m, s) = parse_min_sec(&value)?;
            res.minute = Some(m);
            res.second = s;
        }
        2 => {
            let (s, us) = parsems(value_repr)?;
            res.second = Some(s);
            res.microsecond = Some(us);
        }
        _ => {}
    }
    Ok(())
}

fn parse_numeric_token(l: &[String], mut idx: usize, ymd: &mut Ymd, res: &mut Res, fuzzy: bool) -> Result<usize, E> {
    let value_repr = l[idx].as_str();
    let value = to_decimal(value_repr).ok_or(E::Val)?;
    let len_li = nchars(value_repr);
    let len_l = l.len();
    let s = value_repr;
    if ymd.v.len() == 3
        && (len_li == 2 || len_li == 4)
        && res.hour.is_none()
        && (idx + 1 >= len_l || (l[idx + 1] != ":" && hms(&l[idx + 1]).is_none()))
    {
        // 19990101T23[59]
        res.hour = Some(py_int(&slice(s, 0, Some(2)))?.v);
        if len_li == 4 {
            res.minute = Some(py_int(&slice(s, 2, None))?.v);
        }
    } else if len_li == 6 || (len_li > 6 && s.chars().position(|c| c == '.') == Some(6)) {
        // YYMMDD or HHMMSS[.ss]
        if ymd.v.is_empty() && !s.contains('.') {
            ymd.append(YVal::Str(&slice(s, 0, Some(2))), None)?;
            ymd.append(YVal::Str(&slice(s, 2, Some(4))), None)?;
            ymd.append(YVal::Str(&slice(s, 4, None)), None)?;
        } else {
            res.hour = Some(py_int(&slice(s, 0, Some(2)))?.v);
            res.minute = Some(py_int(&slice(s, 2, Some(4)))?.v);
            let (sec, us) = parsems(&slice(s, 4, None))?;
            res.second = Some(sec);
            res.microsecond = Some(us);
        }
    } else if len_li == 8 || len_li == 12 || len_li == 14 {
        // YYYYMMDD
        ymd.append(YVal::Str(&slice(s, 0, Some(4))), Some('Y'))?;
        ymd.append(YVal::Str(&slice(s, 4, Some(6))), None)?;
        ymd.append(YVal::Str(&slice(s, 6, Some(8))), None)?;
        if len_li > 8 {
            res.hour = Some(py_int(&slice(s, 8, Some(10)))?.v);
            res.minute = Some(py_int(&slice(s, 10, Some(12)))?.v);
            if len_li > 12 {
                res.second = Some(py_int(&slice(s, 12, None))?.v);
            }
        }
    } else if let Some(hms_idx) = find_hms_idx(idx, l, true) {
        // HH[ ]h or MM[ ]m or SS[.ss][ ]s
        let hv = if hms_idx > idx {
            let h = hms(&l[hms_idx]).unwrap();
            idx = hms_idx;
            h
        } else {
            hms(&l[hms_idx]).unwrap() + 1
        };
        assign_hms(res, value_repr, hv)?;
    } else if idx + 2 < len_l && l[idx + 1] == ":" {
        // HH:MM[:SS[.ss]]
        res.hour = Some(value.int().v);
        let v2 = to_decimal(&l[idx + 2]).ok_or(E::Val)?;
        let (m, sec) = parse_min_sec(&v2)?;
        res.minute = Some(m);
        res.second = sec;
        if idx + 4 < len_l && l[idx + 3] == ":" {
            let (sec, us) = parsems(&l[idx + 4])?;
            res.second = Some(sec);
            res.microsecond = Some(us);
            idx += 2;
        }
        idx += 2;
    } else if idx + 1 < len_l && matches!(l[idx + 1].as_str(), "-" | "/" | ".") {
        let sep = l[idx + 1].as_str();
        ymd.append(YVal::Str(value_repr), None)?;
        if idx + 2 < len_l && !jump(&l[idx + 2]) {
            if py_isdigit(&l[idx + 2]) {
                // 01-01[-01]
                ymd.append(YVal::Str(&l[idx + 2]), None)?;
            } else {
                // 01-Jan[-01]
                match month(&l[idx + 2]) {
                    Some(m) => ymd.append(YVal::Int(m), Some('M'))?,
                    None => return Err(E::Val),
                }
            }
            if idx + 3 < len_l && l[idx + 3] == sep {
                // We have three members
                let t4 = tk(l, idx + 4)?;
                match month(t4) {
                    Some(m) => ymd.append(YVal::Int(m), Some('M'))?,
                    None => ymd.append(YVal::Str(t4), None)?,
                }
                idx += 2;
            }
            idx += 1;
        }
        idx += 1;
    } else if idx + 1 >= len_l || jump(&l[idx + 1]) {
        if idx + 2 < len_l && ampm(&l[idx + 2]).is_some() {
            // 12 am
            res.hour = Some(adjust_ampm(value.int().v, ampm(&l[idx + 2]).unwrap()));
            idx += 1;
        } else {
            // Year, month or day
            ymd.append(YVal::Dec(&value), None)?;
        }
        idx += 1;
    } else if ampm(&l[idx + 1]).is_some() && value.cmp_int(0) != std::cmp::Ordering::Less && value.cmp_int(24) == std::cmp::Ordering::Less {
        // 12am
        res.hour = Some(adjust_ampm(value.int().v, ampm(&l[idx + 1]).unwrap()));
        idx += 1;
    } else if ymd.could_be_day(&value) {
        ymd.append(YVal::Dec(&value), None)?;
    } else if !fuzzy {
        return Err(E::Val);
    }
    Ok(idx)
}

struct Parsed {
    res: Res,
    ymd: Ymd,
    skipped: Vec<String>,
}

/// parser._parse: None when dateutil's _parse returns (None, None).
fn parse_tokens(timestr: &str, cfg: &Config) -> Result<Option<Parsed>, PyErr> {
    match parse_inner(timestr, cfg) {
        Ok(p) => Ok(Some(p)),
        Err(E::Val) => Ok(None),
        Err(E::InvalidOp) => Err(perr("InvalidOperation", "[<class 'decimal.DivisionImpossible'>]")),
    }
}

fn parse_inner(timestr: &str, cfg: &Config) -> Result<Parsed, E> {
    let fuzzy = cfg.fuzzy || cfg.fuzzy_with_tokens;
    let mut res = Res::default();
    let mut l = timelex(timestr);
    let mut skipped_idxs: Vec<usize> = Vec::new();
    let mut ymd = Ymd::default();
    let len_l = l.len();
    let mut i = 0;
    while i < len_l {
        match float_kind(&l[i]) {
            FloatKind::Num => {
                i = parse_numeric_token(&l, i, &mut ymd, &mut res, fuzzy)?;
            }
            // float() reads it but Decimal() refuses it: "Unknown numeric token".
            FloatKind::NanInf => return Err(E::Val),
            FloatKind::No => {
                let tok = l[i].clone();
                if let Some(w) = weekday(&tok) {
                    res.weekday = Some(w);
                } else if let Some(m) = month(&tok) {
                    ymd.append(YVal::Int(m), Some('M'))?;
                    if i + 1 < len_l {
                        if l[i + 1] == "-" || l[i + 1] == "/" {
                            // Jan-01[-99]
                            let sep = l[i + 1].clone();
                            ymd.append(YVal::Str(tk(&l, i + 2)?), None)?;
                            if i + 3 < len_l && l[i + 3] == sep {
                                // Jan-01-99
                                ymd.append(YVal::Str(tk(&l, i + 4)?), None)?;
                                i += 2;
                            }
                            i += 2;
                        } else if i + 4 < len_l && l[i + 1] == " " && l[i + 3] == " " && pertain(&l[i + 2]) {
                            // Jan of 01
                            if py_isdigit(&l[i + 4]) {
                                let value = py_int(&l[i + 4])?;
                                let year = convertyear(value, false, cfg.default.year);
                                ymd.append(YVal::Str(&year.s), Some('Y'))?;
                            }
                            i += 4;
                        }
                    }
                } else if let Some(a) = ampm(&tok) {
                    if ampm_valid(res.hour, res.ampm, fuzzy)? {
                        res.hour = Some(adjust_ampm(res.hour.unwrap(), a));
                        res.ampm = Some(a);
                    } else if fuzzy {
                        skipped_idxs.push(i);
                    }
                } else if could_be_tzname(res.hour, &res.tzname, res.tzoffset, &tok) {
                    res.tzoffset = tzoffset_of(&tok);
                    res.tzname = Some(tok.clone());
                    // GMT+3 means "my time +3 is GMT": flip the sign for the offset code below.
                    if i + 1 < len_l && (l[i + 1] == "+" || l[i + 1] == "-") {
                        l[i + 1] = if l[i + 1] == "+" { "-".into() } else { "+".into() };
                        res.tzoffset = None;
                        if utczone(&tok) {
                            res.tzname = None;
                        }
                    }
                } else if res.hour.is_some() && (tok == "+" || tok == "-") {
                    let signal: i128 = if tok == "+" { 1 } else { -1 };
                    let next = tk(&l, i + 1)?.to_string();
                    let len_li = nchars(&next);
                    let (h, m);
                    if len_li == 4 {
                        // -0300
                        h = py_int(&slice(&next, 0, Some(2)))?.v;
                        m = py_int(&slice(&next, 2, None))?.v;
                    } else if i + 2 < len_l && l[i + 2] == ":" {
                        // -03:00
                        h = py_int(&next)?.v;
                        m = py_int(tk(&l, i + 3)?)?.v;
                        i += 2;
                    } else if len_li <= 2 {
                        // -[0]3
                        h = py_int(&slice(&next, 0, Some(2)))?.v;
                        m = 0;
                    } else {
                        return Err(E::Val);
                    }
                    res.tzoffset = Some(signal * h.saturating_mul(3600).saturating_add(m.saturating_mul(60)).min(SAT));
                    // Look for a timezone name between parenthesis: -0300 (BRST)
                    if i + 5 < len_l
                        && jump(&l[i + 2])
                        && l[i + 3] == "("
                        && l[i + 5] == ")"
                        && 3 <= nchars(&l[i + 4])
                        && could_be_tzname(res.hour, &res.tzname, None, &l[i + 4])
                    {
                        res.tzname = Some(l[i + 4].clone());
                        i += 4;
                    }
                    i += 1;
                } else if !(jump(&tok) || fuzzy) {
                    return Err(E::Val);
                } else {
                    skipped_idxs.push(i);
                }
            }
        }
        i += 1;
    }
    let (year, month, day) = ymd.resolve(cfg.yearfirst, cfg.dayfirst)?;
    res.century_specified = ymd.century_specified;
    res.year = year;
    res.month = month;
    res.day = day;

    // parserinfo.validate
    if let Some(y) = res.year.take() {
        res.year = Some(convertyear(y, res.century_specified, cfg.default.year));
    }
    if (res.tzoffset == Some(0) && res.tzname.is_none()) || matches!(res.tzname.as_deref(), Some("Z") | Some("z")) {
        res.tzname = Some("UTC".into());
        res.tzoffset = Some(0);
    } else if res.tzoffset != Some(0) && res.tzname.as_deref().is_some_and(utczone) {
        res.tzoffset = Some(0);
    }

    let mut skipped: Vec<String> = Vec::new();
    if cfg.fuzzy_with_tokens {
        for (k, &idx) in skipped_idxs.iter().enumerate() {
            if k > 0 && idx - 1 == skipped_idxs[k - 1] {
                skipped.last_mut().unwrap().push_str(&l[idx]);
            } else {
                skipped.push(l[idx].clone());
            }
        }
    }
    Ok(Parsed { res, ymd, skipped })
}

/// parserinfo.convertyear: two-digit years land within 50 years of the reference year.
fn convertyear(year: PInt, century_specified: bool, ref_year: i32) -> PInt {
    if year.v < 100 && !century_specified {
        let this = ref_year as i128;
        let mut y = year.v + this / 100 * 100;
        if y >= this + 50 {
            y -= 100;
        } else if y < this - 50 {
            y += 100;
        }
        return PInt::small(y);
    }
    year
}

// ---------- building the datetime ----------

/// A naive date and time (dateutil's `default`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub microsecond: u32,
}

/// Days since 1970-01-01 (proleptic Gregorian).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Monday = 0, as datetime.weekday().
fn weekday_of(y: i64, m: u32, d: u32) -> i64 {
    (days_from_civil(y, m, d) + 3).rem_euclid(7)
}

/// The C-int conversion datetime.replace() applies to each argument (Python 3.12).
fn c_int(v: i128) -> Result<i32, PyErr> {
    if v > LONG_MAX {
        Err(perr("OverflowError", "Python int too large to convert to C long"))
    } else if v > INT_MAX {
        Err(perr("OverflowError", "signed integer is greater than maximum"))
    } else {
        Ok(v as i32)
    }
}

/// parser._build_naive. ValueErrors come back as their message (dateutil wraps them in
/// ParserError); OverflowErrors come back as errors.
fn build_naive(res: &Res, default: &DateTime) -> Result<Result<DateTime, String>, PyErr> {
    let mut day_v = res.day.as_ref().map(|d| d.v);
    if res.day.is_none() {
        let (cm400, cmonth) = (
            res.year.as_ref().map(|y| y.mod400()).unwrap_or((default.year.rem_euclid(400)) as u32),
            res.month.as_ref().map(|m| m.v).unwrap_or(default.month as i128),
        );
        if !(1..=12).contains(&cmonth) {
            let repr = res.month.as_ref().map(|m| m.s.clone()).unwrap_or(cmonth.to_string());
            return Ok(Err(format!("bad month number {repr}; must be 1-12")));
        }
        let ndays = days_in_month(cm400, cmonth);
        if default.day as i128 > ndays {
            day_v = Some(ndays);
        }
    }
    let year = match &res.year {
        Some(y) => c_int(y.v)?,
        None => default.year,
    };
    let month = match &res.month {
        Some(m) => c_int(m.v)?,
        None => default.month as i32,
    };
    let day = match day_v {
        Some(d) => c_int(d)?,
        None => default.day as i32,
    };
    let mut t = [default.hour as i32, default.minute as i32, default.second as i32, default.microsecond as i32];
    for (k, v) in [res.hour, res.minute, res.second, res.microsecond].into_iter().enumerate() {
        if let Some(v) = v {
            t[k] = c_int(v)?;
        }
    }
    if !(1..=9999).contains(&year) {
        return Ok(Err(format!("year {year} is out of range")));
    }
    if !(1..=12).contains(&month) {
        return Ok(Err("month must be in 1..12".into()));
    }
    if day < 1 || day as i128 > days_in_month(year.rem_euclid(400) as u32, month as i128) {
        return Ok(Err("day is out of range for month".into()));
    }
    for (k, (name, max)) in [("hour", 23), ("minute", 59), ("second", 59), ("microsecond", 999999)].into_iter().enumerate() {
        if !(0..=max).contains(&t[k]) {
            return Ok(Err(format!("{name} must be in 0..{max}")));
        }
    }
    let mut dt = DateTime {
        year,
        month: month as u32,
        day: day as u32,
        hour: t[0] as u32,
        minute: t[1] as u32,
        second: t[2] as u32,
        microsecond: t[3] as u32,
    };
    if let (Some(wd), None) = (res.weekday, &res.day) {
        // + relativedelta(weekday=wd): forward to the next such weekday (or stay).
        let cur = weekday_of(dt.year as i64, dt.month, dt.day);
        let jump = (7 - cur + wd as i64).rem_euclid(7);
        let (y, m, d) = civil_from_days(days_from_civil(dt.year as i64, dt.month, dt.day) + jump);
        if y > 9999 {
            return Err(perr("OverflowError", "date value out of range"));
        }
        dt.year = y as i32;
        dt.month = m;
        dt.day = d;
    }
    Ok(Ok(dt))
}

/// What dateutil.parser.parse returns, as data.
#[derive(Debug, Clone, PartialEq)]
pub struct DateResult {
    pub dt: DateTime,
    /// UTC offset in seconds when the result is time-zone aware.
    pub offset: Option<i64>,
    /// tzinfo.tzname() of an aware result.
    pub tzname: Option<String>,
    /// fuzzy_with_tokens: the parts of the text that were skipped.
    pub skipped: Option<Vec<String>>,
    /// The UnknownTimezoneWarning dateutil issues for a time zone name it doesn't know.
    pub warning: Option<String>,
    /// The day/month (and year) order was settled by dayfirst/yearfirst, not by the text.
    pub ambiguous: bool,
    /// Parts taken from the default: "year", "month", "day", "time".
    pub filled: Vec<&'static str>,
}

/// The parse options, as dateutil's.
#[derive(Clone, Debug)]
pub struct Config {
    pub dayfirst: bool,
    pub yearfirst: bool,
    pub fuzzy: bool,
    pub fuzzy_with_tokens: bool,
    pub ignoretz: bool,
    /// Fills the parts the text doesn't give; its year is the "current year" two-digit years are
    /// read against.
    pub default: DateTime,
    /// Time zone names and their offsets in seconds (None: the name gives a naive result).
    pub tzinfos: Vec<(String, Option<i64>)>,
}

pub const FALLBACK_DEFAULT: DateTime = DateTime { year: 2000, month: 1, day: 1, hour: 0, minute: 0, second: 0, microsecond: 0 };

impl Default for Config {
    fn default() -> Self {
        Config {
            dayfirst: false,
            yearfirst: false,
            fuzzy: false,
            fuzzy_with_tokens: false,
            ignoretz: false,
            default: FALLBACK_DEFAULT,
            tzinfos: vec![],
        }
    }
}

fn plausible(t: &Triple) -> bool {
    let m_ok = t.1.as_ref().is_none_or(|m| (1..=12).contains(&m.v));
    let d_ok = t.2.as_ref().is_none_or(|d| {
        let max = match &t.1 {
            Some(m) if (1..=12).contains(&m.v) => days_in_month(0, m.v),
            _ => 31,
        };
        (1..=max).contains(&d.v)
    });
    m_ok && d_ok
}

/// True when another dayfirst/yearfirst setting would read the numbers as a different valid date.
/// Dates that start with a year written with three or more digits (2024-03-05) count as
/// year-month-day.
fn is_ambiguous(ymd: &Ymd, cfg: &Config) -> bool {
    let Ok(chosen) = ymd.resolve(cfg.yearfirst, cfg.dayfirst) else { return false };
    for (df, yf) in [(false, false), (true, false), (false, true), (true, true)] {
        if df && ymd.ystridx == Some(0) {
            continue;
        }
        if let Ok(alt) = ymd.resolve(yf, df) {
            if alt != chosen && plausible(&alt) {
                return true;
            }
        }
    }
    false
}

/// dateutil.parser.parse(timestr, default=cfg.default, ...) with the machine's local time zone UTC.
pub fn parse_date(timestr: &str, cfg: &Config) -> Result<DateResult, PyErr> {
    let Some(p) = parse_tokens(timestr, cfg)? else {
        return Err(perr("ParserError", format!("Unknown string format: {timestr}")));
    };
    let res = &p.res;
    if res.len() == 0 {
        return Err(perr("ParserError", format!("String does not contain a date: {timestr}")));
    }
    let dt = match build_naive(res, &cfg.default)? {
        Ok(dt) => dt,
        Err(msg) => return Err(perr("ParserError", format!("{msg}: {timestr}"))),
    };
    let (mut offset, mut tzname, mut warning) = (None, None, None);
    if !cfg.ignoretz {
        let named = res.tzname.as_ref().and_then(|n| cfg.tzinfos.iter().find(|(k, _)| k == n));
        if let Some((name, off)) = named {
            if let Some(off) = off {
                offset = Some(*off);
                tzname = Some(name.clone());
            }
        } else if res.tzname.as_deref() == Some("UTC") {
            // time.tzname is ('UTC', 'UTC'): tzlocal().
            offset = Some(0);
            tzname = Some("UTC".into());
        } else if res.tzoffset == Some(0) {
            offset = Some(0);
            tzname = Some("UTC".into());
        } else if let Some(off) = res.tzoffset.filter(|&o| o != 0) {
            // tz.tzoffset(name, off) builds timedelta(seconds=off).
            let days = off.div_euclid(86400);
            if days > INT_MAX || days < i32::MIN as i128 {
                return Err(perr("OverflowError", "Python int too large to convert to C int"));
            }
            if days.abs() > 999_999_999 {
                return Err(perr("OverflowError", format!("days={days}; must have magnitude <= 999999999")));
            }
            if off.abs() >= 86400 {
                return Err(perr("ValueError", "offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24)."));
            }
            offset = Some(off as i64);
            tzname = res.tzname.clone();
        } else if let Some(name) = &res.tzname {
            warning = Some(format!(
                "tzname {name} identified but not understood.  Pass `tzinfos` argument in order to correctly return a timezone-aware datetime.  In a future version, this will raise an exception."
            ));
        }
    }
    let mut filled = vec![];
    if res.year.is_none() {
        filled.push("year");
    }
    if res.month.is_none() {
        filled.push("month");
    }
    if res.day.is_none() {
        filled.push("day");
    }
    if res.hour.is_none() && res.minute.is_none() && res.second.is_none() {
        filled.push("time");
    }
    Ok(DateResult {
        dt,
        offset,
        tzname,
        skipped: cfg.fuzzy_with_tokens.then(|| p.skipped.clone()),
        warning,
        ambiguous: is_ambiguous(&p.ymd, cfg),
        filled,
    })
}

// ---------- output formats ----------

pub fn fmt_date(dt: &DateTime) -> String {
    format!("{:04}-{:02}-{:02}", dt.year, dt.month, dt.day)
}

pub fn fmt_time(dt: &DateTime) -> String {
    let mut s = format!("{:02}:{:02}:{:02}", dt.hour, dt.minute, dt.second);
    if dt.microsecond != 0 {
        s.push_str(&format!(".{:06}", dt.microsecond));
    }
    s
}

/// Python's isoformat offset: +HH:MM, with :SS when there are seconds.
pub fn fmt_offset(off: i64) -> String {
    let sign = if off < 0 { '-' } else { '+' };
    let a = off.abs();
    let mut s = format!("{sign}{:02}:{:02}", a / 3600, a % 3600 / 60);
    if a % 60 != 0 {
        s.push_str(&format!(":{:02}", a % 60));
    }
    s
}

/// datetime.isoformat()
pub fn isoformat(r: &DateResult) -> String {
    let mut s = format!("{}T{}", fmt_date(&r.dt), fmt_time(&r.dt));
    if let Some(o) = r.offset {
        s.push_str(&fmt_offset(o));
    }
    s
}

fn result_json(r: &Result<DateResult, PyErr>) -> Value {
    result_into(r, Map::with_capacity(11))
}

/// The result fields, added to `o`.
fn result_into(r: &Result<DateResult, PyErr>, mut o: Map<String, Value>) -> Value {
    let opt_str = |v: Option<String>| v.map(Value::String).unwrap_or(Value::Null);
    match r {
        Ok(r) => {
            let (date, time) = (fmt_date(&r.dt), fmt_time(&r.dt));
            let offset = r.offset.map(fmt_offset);
            let mut iso = String::with_capacity(32);
            iso.push_str(&date);
            iso.push('T');
            iso.push_str(&time);
            if let Some(off) = &offset {
                iso.push_str(off);
            }
            o.insert("parsed".into(), Value::Bool(true));
            o.insert("iso".into(), Value::String(iso));
            o.insert("date".into(), Value::String(date));
            o.insert("time".into(), Value::String(time));
            o.insert("offset".into(), opt_str(offset));
            o.insert("offset_seconds".into(), r.offset.map(Value::from).unwrap_or(Value::Null));
            o.insert("tz".into(), opt_str(r.tzname.clone()));
            o.insert("ambiguous".into(), Value::Bool(r.ambiguous));
            o.insert("filled".into(), Value::Array(r.filled.iter().map(|&f| Value::from(f)).collect()));
            if let Some(s) = &r.skipped {
                o.insert("skipped".into(), Value::Array(s.iter().map(|t| Value::from(t.as_str())).collect()));
            }
            if let Some(w) = &r.warning {
                o.insert("warning".into(), Value::from(w.as_str()));
            }
        }
        Err(e) => {
            o.insert("parsed".into(), Value::Bool(false));
            o.insert("error".into(), Value::from(e.message.as_str()));
            o.insert("error_type".into(), Value::from(e.kind));
        }
    }
    Value::Object(o)
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Parse one JSON value: a string, or dateutil's TypeError for anything else.
fn parse_value(v: &Value, cfg: &Config) -> Value {
    match v {
        Value::String(s) => result_json(&parse_date(s, cfg)),
        other => result_json(&Err(perr("TypeError", format!("Parser must be a string or character stream, not {}", type_name(other))))),
    }
}

// ---------- records and options ----------

struct Options {
    fields: Vec<String>,
    all: bool,
    into: String,
    list: Option<String>,
    config: Config,
}

/// An ISO date or naive date-time: YYYY-MM-DD[(T| )HH:MM[:SS[.ffffff]]].
pub fn parse_default(s: &str) -> Option<DateTime> {
    let b = s.as_bytes();
    let num = |a: usize, n: usize| -> Option<u32> {
        let p = b.get(a..a + n)?;
        p.iter().all(u8::is_ascii_digit).then(|| p.iter().fold(0, |v, &d| v * 10 + (d - b'0') as u32))
    };
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let mut dt = DateTime { year: num(0, 4)? as i32, month: num(5, 2)?, day: num(8, 2)?, hour: 0, minute: 0, second: 0, microsecond: 0 };
    if b.len() > 10 {
        if !(b[10] == b'T' || b[10] == b' ') || b.len() < 16 || b[13] != b':' {
            return None;
        }
        dt.hour = num(11, 2)?;
        dt.minute = num(14, 2)?;
        let mut k = 16;
        if b.len() > k {
            if b[k] != b':' {
                return None;
            }
            dt.second = num(k + 1, 2)?;
            k += 3;
            if b.len() > k {
                let f = b.get(k + 1..)?;
                if b[k] != b'.' || f.is_empty() || f.len() > 6 || !f.iter().all(u8::is_ascii_digit) {
                    return None;
                }
                dt.microsecond = num(k + 1, f.len())? * 10u32.pow(6 - f.len() as u32);
            }
        }
    }
    let ok = (1..=9999).contains(&dt.year)
        && (1..=12).contains(&dt.month)
        && dt.day >= 1
        && dt.day as i128 <= days_in_month(dt.year.rem_euclid(400) as u32, dt.month as i128)
        && dt.hour <= 23
        && dt.minute <= 59
        && dt.second <= 59;
    ok.then_some(dt)
}

fn options(v: &Value) -> Result<Options, String> {
    let o = match v {
        Value::Null => Map::new(),
        Value::Object(o) => o.clone(),
        _ => return Err("_options must be an object".into()),
    };
    let mut opt = Options { fields: vec!["date".into()], all: false, into: "dates".into(), list: None, config: Config::default() };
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
            "dayfirst" => opt.config.dayfirst = flag(v)?,
            "yearfirst" => opt.config.yearfirst = flag(v)?,
            "fuzzy" => opt.config.fuzzy = flag(v)?,
            "fuzzy_with_tokens" => opt.config.fuzzy_with_tokens = flag(v)?,
            "ignoretz" => opt.config.ignoretz = flag(v)?,
            "default" => {
                opt.config.default = match v {
                    Value::Null => FALLBACK_DEFAULT,
                    Value::String(s) => parse_default(s).ok_or_else(|| {
                        format!("_options.default must be a date or a date and time without an offset, such as \"2024-01-31\" or \"2024-01-31T09:00:00\" (got \"{s}\")")
                    })?,
                    _ => return Err("_options.default must be a date or a date and time, such as \"2024-01-31T09:00:00\"".into()),
                }
            }
            "tzinfos" => {
                let Value::Object(m) = v else {
                    return Err("_options.tzinfos must be an object of time zone names and UTC offsets in seconds, such as {\"EST\": -18000}".into());
                };
                opt.config.tzinfos = m
                    .iter()
                    .map(|(name, off)| match off {
                        Value::Null => Ok((name.clone(), None)),
                        _ => off
                            .as_i64()
                            .filter(|o| o.abs() < 86400)
                            .map(|o| (name.clone(), Some(o)))
                            .ok_or_else(|| format!("_options.tzinfos.{name} must be a UTC offset in seconds between -86399 and 86399, or null")),
                    })
                    .collect::<Result<_, String>>()?;
            }
            _ => return Err(format!("unknown option '{k}'")),
        }
    }
    Ok(opt)
}

fn fail(mut m: Map<String, Value>, e: String) -> Value {
    m.insert("ok".into(), json!(false));
    m.insert("error".into(), json!(e));
    Value::Object(m)
}

fn get<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for p in path.split('.') {
        cur = match cur {
            Value::Object(o) => o.get(p)?,
            Value::Array(a) => a.get(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn parse_all(v: &Value, path: &str, cfg: &Config, out: &mut Map<String, Value>) {
    match v {
        Value::String(_) => {
            out.insert(path.to_string(), parse_value(v, cfg));
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                parse_all(x, &format!("{path}.{i}"), cfg, out);
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                parse_all(x, &p, cfg, out);
            }
        }
        _ => {}
    }
}

/// Parse the chosen fields of one object: field path -> result.
fn parse_object(o: &Value, opt: &Options) -> Map<String, Value> {
    let mut out = Map::new();
    if opt.all {
        parse_all(o, "", &opt.config, &mut out);
    } else {
        for f in &opt.fields {
            if let Some(v) = get(o, f) {
                out.insert(f.clone(), parse_value(v, &opt.config));
            }
        }
    }
    out
}

fn tally(r: &Value, sum: &mut [u64; 3]) {
    if r["parsed"] == json!(true) {
        sum[0] += 1;
        if r["ambiguous"] == json!(true) {
            sum[2] += 1;
        }
    } else {
        sum[1] += 1;
    }
}

fn parse_record(record: Value) -> Value {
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
        let mut sum = [0u64; 3];
        let out: Vec<Value> = items
            .into_iter()
            .map(|item| match item {
                Value::String(s) => {
                    let parsed = parse_date(&s, &opt.config);
                    let mut o = Map::with_capacity(12);
                    o.insert("text".into(), Value::String(s));
                    let r = result_into(&parsed, o);
                    tally(&r, &mut sum);
                    r
                }
                mut obj @ Value::Object(_) => {
                    let rep = parse_object(&obj, &opt);
                    for r in rep.values() {
                        tally(r, &mut sum);
                    }
                    obj[opt.into.as_str()] = Value::Object(rep);
                    obj
                }
                other => other,
            })
            .collect();
        m.insert(list.clone(), Value::Array(out));
        m.insert("date_parser_summary".into(), json!({ "parsed": sum[0], "failed": sum[1], "ambiguous": sum[2] }));
        return Value::Object(m);
    }
    let mut v = Value::Object(m);
    if !opt.all && opt.fields.iter().all(|f| get(&v, f).is_none()) {
        let Value::Object(m) = v else { unreachable!() };
        return fail(m, format!("no \"{}\" field: set _options.fields (or \"*\" for every text field)", opt.fields.join("\", \"")));
    }
    let rep = parse_object(&v, &opt);
    v[opt.into.as_str()] = Value::Object(rep);
    v
}

#[cfg(test)]
mod tests;
