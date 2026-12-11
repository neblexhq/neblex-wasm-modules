//! Neblex sandboxed module: split a person's or company's name into labeled parts (title, given
//! name, middle name or initial, surname, suffix, nickname, the second person of a couple,
//! company name, legal type and more) with the same results as the Python probablepeople
//! library (0.5.6). It runs probablepeople's own trained models (generic, person and company
//! .crfsuite files, MIT, embedded byte for byte) with a Rust port of probablepeople's tokenizer
//! and token features (including its name tables and the Double Metaphone codes it uses) and of
//! the CRFsuite Viterbi tagger, so every token gets the label the Python library gives it.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the options.

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::OnceLock;

mod metaphone;
pub use metaphone::double_metaphone;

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

// ---------- the CRFsuite models ----------

/// probablepeople's three models: `generic` (the default), `person` and `company`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Generic,
    Person,
    Company,
}

impl Kind {
    pub fn from_name(s: &str) -> Option<Kind> {
        match s {
            "generic" => Some(Kind::Generic),
            "person" => Some(Kind::Person),
            "company" => Some(Kind::Company),
            _ => None,
        }
    }
}

/// A small fast hash (FxHash) for the attribute names; they come from the module itself.
#[derive(Default)]
struct Fx(u64);

impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for c in chunks {
            self.add(u64::from_le_bytes(*c));
        }
        for &b in rest {
            self.add(b as u64);
        }
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

impl Fx {
    fn add(&mut self, w: u64) {
        self.0 = (self.0.rotate_left(5) ^ w).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

/// The trained model, read from the CRFsuite file format (crf1d_model.c, cqdb.c).
pub struct Model {
    labels: Vec<String>,
    attrs: HashMap<String, usize, BuildHasherDefault<Fx>>,
    /// For each attribute, its state features in file order: (label, weight).
    attr_features: Vec<Vec<(usize, f64)>>,
    /// Transition weights, trans[from * L + to].
    trans: Vec<f64>,
}

fn u32_at(b: &[u8], off: usize) -> Result<u32, String> {
    b.get(off..off + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| "model file is truncated".to_owned())
}

fn f64_at(b: &[u8], off: usize) -> Result<f64, String> {
    let s = b.get(off..off + 8).ok_or("model file is truncated")?;
    Ok(f64::from_le_bytes(s.try_into().unwrap()))
}

/// The strings of a CQDB string database, by id (its backward array).
fn cqdb_strings(b: &[u8], start: usize, count: usize) -> Result<Vec<String>, String> {
    if b.get(start..start + 4) != Some(b"CQDB") {
        return Err("model string table is not CQDB".into());
    }
    let bwd_size = u32_at(b, start + 16)? as usize;
    let bwd_offset = u32_at(b, start + 20)? as usize;
    let mut out = Vec::with_capacity(count);
    for id in 0..count {
        if id >= bwd_size || bwd_offset == 0 {
            return Err(format!("model string {id} has no entry"));
        }
        let rec = u32_at(b, start + bwd_offset + 4 * id)? as usize;
        // Record: id (u32), key size (u32, with the terminating NUL), key.
        let size = u32_at(b, start + rec + 4)? as usize;
        let key = b.get(start + rec + 8..start + rec + 8 + size.saturating_sub(1)).ok_or("model string is truncated")?;
        out.push(String::from_utf8_lossy(key).into_owned());
    }
    Ok(out)
}

impl Model {
    pub fn load(b: &[u8]) -> Result<Model, String> {
        if b.get(0..4) != Some(b"lCRF") || b.get(8..12) != Some(b"FOMC") {
            return Err("not a CRFsuite crf1d model".into());
        }
        let num_labels = u32_at(b, 20)? as usize;
        let num_attrs = u32_at(b, 24)? as usize;
        let off_features = u32_at(b, 28)? as usize;
        let off_labels = u32_at(b, 32)? as usize;
        let off_attrs = u32_at(b, 36)? as usize;
        let off_labelrefs = u32_at(b, 40)? as usize;
        let off_attrrefs = u32_at(b, 44)? as usize;
        let labels = cqdb_strings(b, off_labels, num_labels)?;
        let attr_names = cqdb_strings(b, off_attrs, num_attrs)?;
        // Feature #fid: type, src, dst (u32 each), weight (f64), after a 12-byte chunk header.
        let feature = |fid: usize| -> Result<(u32, usize, f64), String> {
            let p = off_features + 12 + 20 * fid;
            Ok((u32_at(b, p)?, u32_at(b, p + 8)? as usize, f64_at(b, p + 12)?))
        };
        let refs = |off: usize, id: usize| -> Result<Vec<usize>, String> {
            let p = u32_at(b, off + 12 + 4 * id)? as usize;
            let n = u32_at(b, p)? as usize;
            (0..n).map(|r| u32_at(b, p + 4 + 4 * r).map(|v| v as usize)).collect()
        };
        let mut trans = vec![0.0; num_labels * num_labels];
        for i in 0..num_labels {
            for fid in refs(off_labelrefs, i)? {
                let (_, dst, w) = feature(fid)?;
                if dst >= num_labels {
                    return Err("model transition points past the labels".into());
                }
                trans[i * num_labels + dst] = w;
            }
        }
        let mut attr_features = Vec::with_capacity(num_attrs);
        for a in 0..num_attrs {
            let mut fs = vec![];
            for fid in refs(off_attrrefs, a)? {
                let (_, dst, w) = feature(fid)?;
                if dst >= num_labels {
                    return Err("model feature points past the labels".into());
                }
                fs.push((dst, w));
            }
            attr_features.push(fs);
        }
        let attrs = attr_names.into_iter().enumerate().map(|(i, s)| (s, i)).collect();
        Ok(Model { labels, attrs, attr_features, trans })
    }

    /// The best label sequence for the items (CRFsuite crf1dt_state_score + crf1dc_viterbi:
    /// same summation order and the same tie-breaking, lowest label id first).
    pub fn viterbi(&self, items: &[Vec<(usize, f64)>]) -> Vec<usize> {
        let l = self.labels.len();
        let t_len = items.len();
        if t_len == 0 || l == 0 {
            return vec![];
        }
        let mut state = vec![0.0f64; t_len * l];
        for (t, item) in items.iter().enumerate() {
            for &(a, value) in item {
                for &(dst, w) in &self.attr_features[a] {
                    state[t * l + dst] += w * value;
                }
            }
        }
        let mut score = vec![0.0f64; t_len * l];
        let mut back = vec![0usize; t_len * l];
        score[..l].copy_from_slice(&state[..l]);
        for t in 1..t_len {
            for j in 0..l {
                let mut max_score = f64::MIN;
                let mut arg: Option<usize> = None;
                for i in 0..l {
                    let s = score[(t - 1) * l + i] + self.trans[i * l + j];
                    if max_score < s {
                        max_score = s;
                        arg = Some(i);
                    }
                }
                if let Some(i) = arg {
                    back[t * l + j] = i;
                }
                score[t * l + j] = max_score + state[t * l + j];
            }
        }
        let mut labels = vec![0usize; t_len];
        let mut max_score = f64::MIN;
        for i in 0..l {
            if max_score < score[(t_len - 1) * l + i] {
                max_score = score[(t_len - 1) * l + i];
                labels[t_len - 1] = i;
            }
        }
        for t in (1..t_len).rev() {
            labels[t - 1] = back[t * l + labels[t]];
        }
        labels
    }

    pub fn label(&self, i: usize) -> &str {
        &self.labels[i]
    }
}

pub fn model(kind: Kind) -> &'static Result<Model, String> {
    static G: OnceLock<Result<Model, String>> = OnceLock::new();
    static P: OnceLock<Result<Model, String>> = OnceLock::new();
    static C: OnceLock<Result<Model, String>> = OnceLock::new();
    match kind {
        Kind::Generic => G.get_or_init(|| Model::load(include_bytes!("../model/generic_learned_settings.crfsuite"))),
        Kind::Person => P.get_or_init(|| Model::load(include_bytes!("../model/person_learned_settings.crfsuite"))),
        Kind::Company => C.get_or_init(|| Model::load(include_bytes!("../model/company_learned_settings.crfsuite"))),
    }
}

// ---------- Python string semantics (tables generated from Python 3.12) ----------

mod unicode_tables {
    include!("unicode_tables.rs");
}

fn in_table(c: char, t: &[(u32, u32)]) -> bool {
    let c = c as u32;
    t.binary_search_by(|&(a, b)| {
        if b < c {
            std::cmp::Ordering::Less
        } else if a > c {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    })
    .is_ok()
}

/// Python regex `\w` for str patterns: `str.isalnum()` or underscore.
fn is_word(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || c == '_'
    } else {
        in_table(c, &unicode_tables::PY_WORD)
    }
}

/// Python `str.isspace()` for one character (regex `\s`).
fn is_space(c: char) -> bool {
    if c.is_ascii() {
        matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r' | '\x1c'..='\x1f')
    } else {
        in_table(c, &unicode_tables::PY_SPACE)
    }
}

/// Python `str.isalpha()`: non-empty and every character a letter.
fn py_isalpha(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| if c.is_ascii() { c.is_ascii_alphabetic() } else { in_table(c, &unicode_tables::PY_ALPHA) })
}

/// Python `str.isdigit()`: non-empty and every character a digit.
fn py_isdigit(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| if c.is_ascii() { c.is_ascii_digit() } else { in_table(c, &unicode_tables::PY_DIGIT) })
}

// ---------- probablepeople's name tables (ratios.py, gender.py) ----------

static NAMES: &[u8] = include_bytes!("../model/names.bin");

/// One front-coded table of names.bin (see tools/gen_tables.py).
struct NameTable {
    restarts: Vec<usize>,
    data: &'static [u8],
}

struct Names {
    values: Vec<f64>,
    ratios: NameTable,
    gender: NameTable,
}

fn names() -> &'static Names {
    static N: OnceLock<Names> = OnceLock::new();
    N.get_or_init(|| {
        let b = NAMES;
        let u32_at = |p: usize| u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]]) as usize;
        assert_eq!(&b[..4], b"PPNM");
        let nv = u32_at(4);
        let values = (0..nv).map(|i| f64::from_le_bytes(b[8 + 8 * i..16 + 8 * i].try_into().unwrap())).collect();
        let mut p = 8 + 8 * nv;
        let mut table = || {
            let nr = u32_at(p + 4);
            let restarts = (0..nr).map(|i| u32_at(p + 8 + 4 * i)).collect();
            p += 8 + 4 * nr;
            let len = u32_at(p);
            let data = &b[p + 4..p + 4 + len];
            p += 4 + len;
            NameTable { restarts, data }
        };
        let ratios = table();
        let gender = table();
        Names { values, ratios, gender }
    })
}

impl NameTable {
    /// Entry at `q`: (shared prefix length, suffix, value index, next offset).
    fn entry(&self, q: usize) -> (usize, &'static [u8], usize, usize) {
        let d = self.data;
        let (shared, sl, mut q) = if d[q] == 0xFF { (d[q + 1] as usize, d[q + 2] as usize, q + 3) } else { ((d[q] >> 4) as usize, (d[q] & 15) as usize, q + 1) };
        let suffix = &d[q..q + sl];
        q += sl;
        let vi = if d[q] & 0x80 != 0 {
            q += 2;
            ((d[q - 2] & 0x7F) as usize) << 8 | d[q - 1] as usize
        } else {
            q += 1;
            d[q - 1] as usize
        };
        (shared, suffix, vi, q)
    }

    /// The value index stored for `key`, if the table has it.
    fn get(&self, key: &[u8]) -> Option<usize> {
        // The last restart point whose (full) key is <= key.
        let (mut lo, mut hi) = (0usize, self.restarts.len());
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            let (_, k, _, _) = self.entry(self.restarts[mid]);
            if k <= key {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let end = self.restarts.get(lo + 1).copied().unwrap_or(self.data.len());
        let mut q = self.restarts[lo];
        let mut cur: Vec<u8> = vec![];
        while q < end {
            let (shared, suffix, vi, next) = self.entry(q);
            cur.truncate(shared);
            cur.extend_from_slice(suffix);
            if cur.as_slice() == key {
                return Some(vi);
            }
            if cur.as_slice() > key {
                return None;
            }
            q = next;
        }
        None
    }
}

/// `ratios.get(name)`: the share of people with this name who use it as a first name.
fn ratio(upper: &str) -> Option<f64> {
    let n = names();
    n.ratios.get(upper.as_bytes()).map(|i| n.values[i])
}

/// `gender_names.get(name)`.
fn gender(lower: &str) -> Option<f64> {
    let n = names();
    n.gender.get(lower.as_bytes()).map(|i| n.values[i])
}

// ---------- probablepeople: tokenize, token features ----------

/// probablepeople.tokenize: the matches of
/// `\bc/o\b | [("']*\b[^\s\/,;#&()]+\b[.,;:'")]* | [#&@/]` (case-insensitive), in order.
pub fn tokenize(s: &str) -> Vec<String> {
    let c: Vec<char> = s.chars().collect();
    let n = c.len();
    let w = |i: usize| i < n && is_word(c[i]);
    let boundary = |i: usize| (i > 0 && w(i - 1)) != w(i);
    let body = |ch: char| !is_space(ch) && !matches!(ch, '/' | ',' | ';' | '#' | '&' | '(' | ')');
    let mut out = vec![];
    let mut p = 0;
    'scan: while p < n {
        // c/o
        if boundary(p) && p + 3 <= n && matches!(c[p], 'c' | 'C') && c[p + 1] == '/' && matches!(c[p + 2], 'o' | 'O') && boundary(p + 3) {
            out.push(c[p..p + 3].iter().collect());
            p += 3;
            continue;
        }
        // [("']* \b [^\s/,;#&()]+ \b [.,;:'")]*, with the regex engine's backtracking order.
        let mut kmax = 0;
        while p + kmax < n && matches!(c[p + kmax], '(' | '"' | '\'') {
            kmax += 1;
        }
        for k in (0..=kmax).rev() {
            let s0 = p + k;
            if !boundary(s0) {
                continue;
            }
            let mut e = s0;
            while e < n && body(c[e]) {
                e += 1;
            }
            for e2 in (s0 + 1..=e).rev() {
                if boundary(e2) {
                    let mut t = e2;
                    while t < n && matches!(c[t], '.' | ',' | ';' | ':' | '\'' | '"' | ')') {
                        t += 1;
                    }
                    out.push(c[p..t].iter().collect());
                    p = t;
                    continue 'scan;
                }
            }
        }
        if matches!(c[p], '#' | '&' | '@' | '/') {
            out.push(c[p].to_string());
        }
        p += 1;
    }
    out
}

/// A feature value as python-crfsuite turns it into attributes: text becomes "key:text" = 1.0,
/// a number or boolean becomes "key" = value. (A nested dict, the next and previous token's
/// features, prefixes its keys with "key:"; see emit_attrs.)
#[derive(Clone, Debug)]
enum Fv {
    Text(String),
    Num(f64),
}

type Feats = Vec<(String, Fv)>;

fn b(v: bool) -> Fv {
    Fv::Num(if v { 1.0 } else { 0.0 })
}

/// Python `d[key] = value`: replaces in place (keeping the position) or appends.
fn set(f: &mut Feats, key: &str, v: Fv) {
    match f.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = v,
        None => f.push((key.to_owned(), v)),
    }
}

fn get_num(f: &Feats, key: &str) -> f64 {
    match f.iter().find(|(k, _)| k == key) {
        Some((_, Fv::Num(n))) => *n,
        _ => 0.0,
    }
}

const VOWELS_Y: &[char] = &['a', 'e', 'i', 'o', 'u', 'y'];

/// `re.match(r'["(\']\w+[")\']', token)` (full = true) or `re.match(r'(["(\']\w+)|(\w+[")\'])', token)`.
fn bracketed(t: &[char], full: bool) -> bool {
    let open = !t.is_empty() && matches!(t[0], '"' | '(' | '\'');
    let start = usize::from(open);
    let mut e = start;
    while e < t.len() && is_word(t[e]) {
        e += 1;
    }
    let words = e > start;
    let close = e < t.len() && matches!(t[e], '"' | ')' | '\'');
    if full {
        open && words && close
    } else {
        (open && words) || (!open && words && close)
    }
}

/// probablepeople.tokenFeatures, in the same key order (python-crfsuite keeps dict order).
fn token_features(token: &str) -> Feats {
    let (clean, abbrev): (String, String) = if token == "&" {
        ("&".into(), "&".into())
    } else {
        let lower = token.to_lowercase();
        let t = lower.trim_start_matches(|c: char| !is_word(c));
        let t = t.trim_end_matches(|c: char| c != '.' && !is_word(c));
        (t.to_owned(), t.chars().filter(|&c| is_word(c)).collect())
    };
    let tc: Vec<char> = token.chars().collect();
    let ac: Vec<char> = abbrev.chars().collect();
    let n = ac.len();
    let (m1, m2) = double_metaphone(&abbrev);
    let upper = abbrev.to_uppercase();
    let ratio = ratio(&upper);
    let full = bracketed(&tc, true);
    let mut f: Feats = Vec::with_capacity(48);
    let mut put = |k: &str, v: Fv| f.push((k.to_owned(), v));
    put("nopunc", Fv::Text(abbrev.clone()));
    put("abbrev", b(clean.ends_with('.')));
    put("comma", b(token.ends_with(',')));
    put("hyphenated", b(clean.contains('-')));
    put("contracted", b(clean.contains('\'')));
    put("bracketed", b(bracketed(&tc, false) && !full));
    put("fullbracketed", b(full));
    put("length", Fv::Num(n as f64));
    put("initial", b(n == 1 && py_isalpha(&abbrev)));
    put("has.vowels", b(ac.iter().skip(1).any(|c| VOWELS_Y.contains(c))));
    put("just.letters", b(py_isalpha(&abbrev)));
    put("roman", b(ac.iter().all(|c| matches!(c, 'x' | 'v' | 'i'))));
    put("endswith.vowel", b(ac.last().is_some_and(|c| VOWELS_Y.contains(c))));
    put(
        "digits",
        Fv::Text(
            if py_isdigit(&abbrev) {
                "all_digits"
            } else if abbrev.chars().any(|c| c.is_ascii_digit()) {
                "some_digits"
            } else {
                "no_digits"
            }
            .into(),
        ),
    );
    put("metaphone1", Fv::Text(m1));
    put("metaphone2", Fv::Text(m2));
    let vowels = ac.iter().filter(|c| VOWELS_Y.contains(c)).count();
    put("more.vowels", if n > 1 { Fv::Num((vowels as f64 / n as f64).floor()) } else { b(false) });
    put("in.names", b(ratio.is_some()));
    put("prepositions", b(matches!(abbrev.as_str(), "for" | "to" | "of" | "on")));
    put("first.name", Fv::Num(ratio.unwrap_or(0.0)));
    put("gender_ratio", gender(&abbrev).map_or(b(false), Fv::Num));
    put("possessive", b(clean.ends_with("'s")));
    for i in 1..n {
        set(&mut f, &format!("prefix_{i}"), Fv::Text(ac[..i].iter().collect()));
        set(&mut f, &format!("suffix_{i}"), Fv::Text(ac[n - i..].iter().collect()));
        if i > 4 {
            break;
        }
    }
    for g in [3, 4] {
        for win in ac.windows(g) {
            set(&mut f, &win.iter().collect::<String>(), b(true));
        }
    }
    f
}

/// probablepeople.tokens2features as python-crfsuite turns it into attributes: calls
/// `sink(token index, attribute, value)` for every attribute in the same order.
/// In Python each token's dict gets "seen.comma" (after a token ending in a comma), "previous"
/// and "next" (copies of the neighbours' dicts, taken before they got their own "previous" and
/// "next") and the rawstring.start / rawstring.end / singleton flags. A token whose 4-grams
/// include "next" already has a "next" key, so the nested dict takes that position, and the
/// neighbours' copies keep it as "next" = 1.0. The copies are not built here; the attributes are
/// written straight from each token's own features.
fn emit_attrs(tokens: &[String], mut sink: impl FnMut(usize, &str, f64)) {
    let base: Vec<Feats> = tokens.iter().map(|t| token_features(t)).collect();
    let n = base.len();
    let mut seen = vec![false; n];
    for k in 1..n {
        seen[k] = seen[k - 1] || get_num(&base[k - 1], "comma") != 0.0;
    }
    let mut buf = String::with_capacity(64);
    let mut one = |t: usize, prefix: &str, key: &str, v: &Fv| {
        buf.clear();
        buf.push_str(prefix);
        buf.push_str(key);
        match v {
            Fv::Text(x) => {
                buf.push(':');
                buf.push_str(x);
                sink(t, &buf, 1.0);
            }
            Fv::Num(x) => sink(t, &buf, *x),
        }
    };
    let on = b(true);
    // The copy of token k's dict that its neighbours get.
    let copy = |one: &mut dyn FnMut(usize, &str, &str, &Fv), t: usize, prefix: &str, k: usize| {
        for (key, v) in &base[k] {
            one(t, prefix, key, v);
        }
        if seen[k] {
            one(t, prefix, "seen.comma", &on);
        }
        if k == 0 {
            one(t, prefix, "rawstring.start", &on);
        }
        if k == n - 1 {
            one(t, prefix, "rawstring.end", &on);
        }
    };
    for t in 0..n {
        let mut next_done = false;
        for (key, v) in &base[t] {
            if key == "next" && t + 1 < n {
                copy(&mut one, t, "next:", t + 1);
                next_done = true;
            } else {
                one(t, "", key, v);
            }
        }
        if seen[t] {
            one(t, "", "seen.comma", &on);
        }
        if t > 0 {
            copy(&mut one, t, "previous:", t - 1);
        }
        if t + 1 < n && !next_done {
            copy(&mut one, t, "next:", t + 1);
        }
        if n == 1 {
            one(t, "", "singleton", &on);
        } else if t == 0 {
            one(t, "", "rawstring.start", &on);
        } else if t == n - 1 {
            one(t, "", "rawstring.end", &on);
        }
    }
}

/// The python-crfsuite attributes of every token, as (name, value) lists.
pub fn token_attrs(tokens: &[String]) -> Vec<Vec<(String, f64)>> {
    let mut out = vec![vec![]; tokens.len()];
    emit_attrs(tokens, |t, a, v| out[t].push((a.to_owned(), v)));
    out
}

/// probablepeople.parse: each token with its label.
pub fn parse(model: &Model, s: &str) -> Vec<(String, String)> {
    let tokens = tokenize(s);
    if tokens.is_empty() {
        return vec![];
    }
    // Attributes the model doesn't know are skipped, as CRFsuite does.
    let mut items: Vec<Vec<(usize, f64)>> = vec![Vec::with_capacity(160); tokens.len()];
    emit_attrs(&tokens, |t, a, v| {
        if let Some(&id) = model.attrs.get(a) {
            items[t].push((id, v));
        }
    });
    let labels = model.viterbi(&items);
    tokens.into_iter().zip(labels).map(|(t, l)| (t, model.label(l).to_owned())).collect()
}

/// Tagged parts (label, text) in name order, and the name type.
pub type Tagged = (Vec<(String, String)>, &'static str);

const INTERRUPTING: [&str; 7] = [
    "CorporationNameOrganization",
    "CorporationNameBranchType",
    "CorporationNameBranchIdentifier",
    "ProxiedCorporationNameOrganization",
    "OtherCorporationNameOrganization",
    "OtherCorporationNameBranchType",
    "OtherCorporationNameBranchIdentifier",
];

/// probablepeople.tag: labels joined into parts, plus the name type (Person, Corporation or
/// Household). Err(label) when a label appears in two separate places (probablepeople raises
/// RepeatedLabelError).
pub fn tag(parsed: &[(String, String)]) -> Result<Tagged, String> {
    let mut parts: Vec<(String, Vec<&str>)> = vec![];
    let mut prev: Option<String> = None;
    let (mut and, mut aka, mut proxy) = (false, false, false);
    for (token, label) in parsed {
        let mut label = label.clone();
        let seen = |l: &str, parts: &[(String, Vec<&str>)]| parts.iter().any(|(x, _)| x == l);
        if label == "And" {
            and = true;
        } else if label == "AKA" {
            aka = true;
        } else if label == "ProxyFor" {
            proxy = true;
        } else if and && seen(&label, &parts) {
            label = format!("Second{label}");
        } else if aka && seen(&label, &parts) {
            label = format!("Other{label}");
        } else if proxy && seen(&label, &parts) {
            label = format!("Proxied{label}");
        }
        match parts.iter_mut().find(|(l, _)| *l == label) {
            None => parts.push((label.clone(), vec![token])),
            Some((_, ts)) => {
                let prev_interrupts = prev.as_deref().is_some_and(|p| INTERRUPTING.contains(&p));
                if prev.as_deref() == Some(label.as_str()) || prev_interrupts || INTERRUPTING.contains(&label.as_str()) {
                    ts.push(token);
                } else {
                    return Err(label);
                }
            }
        }
        prev = Some(label);
    }
    let kind = if parts.iter().any(|(l, _)| l == "CorporationName" || l == "ShortForm") {
        "Corporation"
    } else if and {
        "Household"
    } else {
        "Person"
    };
    let parts = parts.into_iter().map(|(l, ts)| (l, ts.join(" ").trim_matches(|c| c == ' ' || c == ',' || c == ';').to_owned())).collect();
    Ok((parts, kind))
}

// ---------- records and options ----------

struct Options {
    fields: Vec<String>,
    into: String,
    list: Option<String>,
    kind: Kind,
    tokens: bool,
}

fn options(v: &Value) -> Result<Options, String> {
    let o = match v {
        Value::Null => Map::new(),
        Value::Object(o) => o.clone(),
        _ => return Err("_options must be an object".into()),
    };
    for k in o.keys() {
        if !matches!(k.as_str(), "field" | "fields" | "into" | "list" | "type" | "include_tokens") {
            return Err(format!("unknown option '{k}' (use field or fields, into, type, list, include_tokens)"));
        }
    }
    if o.contains_key("field") && o.contains_key("fields") {
        return Err("use _options.field or _options.fields, not both".into());
    }
    let fields = match o.get("fields").or_else(|| o.get("field")) {
        None | Some(Value::Null) => vec!["name".to_owned()],
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        Some(Value::Array(a)) if !a.is_empty() && a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())) => a.iter().map(|x| x.as_str().unwrap().to_owned()).collect(),
        _ => return Err("_options.fields must be a field name or a list of field names".into()),
    };
    let into = match o.get("into") {
        None | Some(Value::Null) => "parsed_name".to_owned(),
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        _ => return Err("_options.into must be a non-empty string".into()),
    };
    let kind = match o.get("type") {
        None | Some(Value::Null) => Kind::Generic,
        Some(Value::String(s)) => Kind::from_name(s).ok_or("_options.type must be \"generic\", \"person\" or \"company\"")?,
        _ => return Err("_options.type must be \"generic\", \"person\" or \"company\"".into()),
    };
    let tokens = match o.get("include_tokens") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        _ => return Err("_options.include_tokens must be true or false".into()),
    };
    let list = match o.get("list") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => return Err("_options.list must be the name of a list field".into()),
    };
    Ok(Options { fields, into, list, kind, tokens })
}

fn fail(mut m: Map<String, Value>, e: String) -> Value {
    m.insert("ok".into(), json!(false));
    m.insert("error".into(), json!(e));
    Value::Object(m)
}

fn value_at<'a>(m: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let mut cur = m.get(parts.next()?)?;
    for p in parts {
        cur = match cur {
            Value::Object(o) => o.get(p)?,
            Value::Array(a) => a.get(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn as_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn no_name() -> Value {
    json!({ "parsed": false, "type": null, "parts": null, "error": "no name" })
}

/// The result for one name string.
fn parse_one(model: &Model, s: &str, opt: &Options) -> Value {
    if s.trim().is_empty() {
        return no_name();
    }
    let parsed = parse(model, s);
    if parsed.is_empty() {
        // Only characters the tokenizer skips (such as commas or brackets).
        return no_name();
    }
    let tokens = || Value::Array(parsed.iter().map(|(t, l)| json!({ "token": t, "label": l })).collect());
    let mut out = match tag(&parsed) {
        Ok((parts, kind)) => {
            let mut p = Map::new();
            for (l, v) in parts {
                p.insert(l, json!(v));
            }
            json!({ "parsed": true, "type": kind, "parts": p })
        }
        Err(label) => json!({
            "parsed": false, "type": null, "parts": null,
            "error": format!("the label {label} appears in two separate places, so the parts can't be joined; check the tokens"),
            "repeated_label": label,
        }),
    };
    if opt.tokens || out["parsed"] == json!(false) {
        out["tokens"] = tokens();
    }
    out
}

#[derive(Default)]
struct Counts {
    parsed: u64,
    repeated: u64,
    empty: u64,
}

impl Counts {
    fn add(&mut self, r: &Value) {
        match (r["parsed"].as_bool(), r.get("repeated_label").is_some()) {
            (Some(true), _) => self.parsed += 1,
            (_, true) => self.repeated += 1,
            _ => self.empty += 1,
        }
    }
}

/// The result for the chosen field(s) of one object: one result, or with several fields an
/// object of results by field. None when the object has none of the fields.
fn parse_fields(model: &Model, o: &Map<String, Value>, opt: &Options, counts: &mut Counts) -> Option<Value> {
    if opt.fields.iter().all(|f| value_at(o, f).is_none()) {
        return None;
    }
    let mut results = Map::new();
    for f in &opt.fields {
        let text = value_at(o, f).and_then(as_text).unwrap_or_default();
        let r = parse_one(model, &text, opt);
        counts.add(&r);
        results.insert(f.clone(), r);
    }
    Some(if opt.fields.len() == 1 { results.into_iter().next().unwrap().1 } else { Value::Object(results) })
}

fn parse_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = match options(&m.remove("_options").unwrap_or(Value::Null)) {
        Ok(o) => o,
        Err(e) => return fail(m, e),
    };
    let model = match model(opt.kind) {
        Ok(md) => md,
        Err(e) => return fail(m, format!("model: {e}")),
    };
    let mut counts = Counts::default();
    if let Some(list) = &opt.list {
        let Some(Value::Array(items)) = m.remove(list) else {
            return fail(m, format!("field '{list}' is not a list"));
        };
        let out: Vec<Value> = items
            .into_iter()
            .map(|item| match item {
                Value::Object(mut o) => {
                    let r = parse_fields(model, &o, &opt, &mut counts).unwrap_or_else(|| {
                        let r = no_name();
                        counts.add(&r);
                        r
                    });
                    o.insert(opt.into.clone(), r);
                    Value::Object(o)
                }
                other => {
                    let text = as_text(&other);
                    let r = parse_one(model, text.as_deref().unwrap_or(""), &opt);
                    counts.add(&r);
                    json!({ "name": text, opt.into.clone(): r })
                }
            })
            .collect();
        m.insert(list.clone(), Value::Array(out));
        m.insert("name_parser_summary".into(), json!({ "parsed": counts.parsed, "repeated_label": counts.repeated, "no_name": counts.empty }));
        return Value::Object(m);
    }
    match parse_fields(model, &m, &opt, &mut counts) {
        Some(r) => {
            m.insert(opt.into.clone(), r);
            Value::Object(m)
        }
        None => {
            let names = opt.fields.join("\", \"");
            fail(m, format!("no \"{names}\" field: put the name there or set _options.fields"))
        }
    }
}

#[cfg(test)]
mod tests;
