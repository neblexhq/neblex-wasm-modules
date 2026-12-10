//! Neblex sandboxed module: split one-line US addresses into labeled parts (address number, street
//! name and type, directionals, unit, PO box, city, state, ZIP, recipient) with the same results as
//! the Python usaddress library (0.5.16). It runs usaddress's own trained model (usaddr.crfsuite,
//! MIT, embedded byte for byte) with a Rust port of usaddress's tokenizer and token features and of
//! the CRFsuite Viterbi tagger, so every token gets the label the Python library gives it.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the options.

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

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

// ---------- the CRFsuite model (usaddr.crfsuite) ----------

static MODEL_BYTES: &[u8] = include_bytes!("../model/usaddr.crfsuite");

/// The trained model, read from the CRFsuite file format (crf1d_model.c, cqdb.c).
pub struct Model {
    labels: Vec<String>,
    attrs: HashMap<String, usize>,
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
    pub fn viterbi(&self, items: &[Vec<(String, f64)>]) -> Vec<usize> {
        let l = self.labels.len();
        let t_len = items.len();
        if t_len == 0 || l == 0 {
            return vec![];
        }
        let mut state = vec![0.0f64; t_len * l];
        for (t, item) in items.iter().enumerate() {
            for (name, value) in item {
                let Some(&a) = self.attrs.get(name) else { continue };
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

fn model() -> &'static Result<Model, String> {
    static M: OnceLock<Result<Model, String>> = OnceLock::new();
    M.get_or_init(|| Model::load(MODEL_BYTES))
}

// ---------- Python string semantics used by usaddress ----------

/// Python 3 `\w` for str patterns: letters, digits, other numerics and underscore.
fn is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// Python `str.isspace()` for one character (regex `\s`).
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python `str.isdigit()` for one character: decimal digits and other digits (superscripts,
/// circled digits), but not fractions or Roman numerals.
fn is_py_digit(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_digit();
    }
    c.is_numeric()
        && !matches!(c, '\u{bc}'..='\u{be}' | '\u{2150}'..='\u{215f}' | '\u{2160}'..='\u{2188}' | '\u{2189}' | '\u{3007}' | '\u{3021}'..='\u{3029}' | '\u{3038}'..='\u{303a}')
        && !('\u{2155}'..='\u{215e}').contains(&c)
}

fn py_isdigit(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_py_digit)
}

// ---------- usaddress: tokenize, token features ----------

/// usaddress.tokenize: `\(*\b[^\s,;#&()]+[.,;)\n]*|[#&]` after turning `&amp;` and `&#38;` into `&`.
pub fn tokenize(s: &str) -> Vec<String> {
    let s = s.replace("&#38;", "&").replace("&amp;", "&");
    let c: Vec<char> = s.chars().collect();
    let body = |ch: char| !is_space(ch) && !matches!(ch, ',' | ';' | '#' | '&' | '(' | ')');
    let mut out = vec![];
    let mut p = 0;
    while p < c.len() {
        // First alternative.
        let mut r = p;
        while r < c.len() && c[r] == '(' {
            r += 1;
        }
        let before = r > 0 && is_word(c[r - 1]);
        let after = r < c.len() && is_word(c[r]);
        if before != after && r < c.len() && body(c[r]) {
            let mut e = r;
            while e < c.len() && body(c[e]) {
                e += 1;
            }
            while e < c.len() && matches!(c[e], '.' | ',' | ';' | ')' | '\n') {
                e += 1;
            }
            out.push(c[p..e].iter().collect());
            p = e;
            continue;
        }
        if c[p] == '#' || c[p] == '&' {
            out.push(c[p].to_string());
        }
        p += 1;
    }
    out
}

/// A feature value as python-crfsuite turns it into attributes: text becomes "key:text" = 1.0,
/// a boolean becomes "key" = 1.0 or 0.0.
enum Fv {
    Text(String),
    Bool(bool),
}

/// usaddress.tokenFeatures, in the same key order (python-crfsuite keeps dict order).
fn token_features(token: &str) -> Vec<(&'static str, Fv)> {
    let clean: String = if token == "&" || token == "#" || token == "½" {
        token.to_owned()
    } else {
        let t = token.trim_start_matches(|c: char| !is_word(c));
        t.trim_end_matches(|c: char| c != '.' && !is_word(c)).to_owned()
    };
    let abbrev: String = clean.to_lowercase().chars().filter(|&c| c != '.').collect();
    let abbrev_is_digit = py_isdigit(&abbrev);
    let digits = if py_isdigit(&clean) {
        "all_digits"
    } else if clean.chars().any(|c| c.is_ascii_digit()) {
        "some_digits"
    } else {
        "no_digits"
    };
    let tc: Vec<char> = token.chars().collect();
    // re.match(r".+[^.\w]", token): some character after the first is neither "." nor a word
    // character, with no newline before it (".+" stops at newlines).
    let mut endsinpunc = false;
    for i in 1..tc.len() {
        if tc[i - 1] == '\n' {
            break;
        }
        if tc[i] != '.' && !is_word(tc[i]) {
            endsinpunc = true;
            break;
        }
    }
    let rest: Vec<char> = abbrev.chars().skip(1).collect();
    vec![
        ("abbrev", Fv::Bool(clean.ends_with('.'))),
        ("digits", Fv::Text(digits.into())),
        ("word", if abbrev_is_digit { Fv::Bool(false) } else { Fv::Text(abbrev.clone()) }),
        (
            "trailing.zeros",
            if abbrev_is_digit {
                Fv::Text(abbrev[abbrev.trim_end_matches('0').len()..].to_owned())
            } else {
                Fv::Bool(false)
            },
        ),
        ("length", Fv::Text(format!("{}:{}", if abbrev_is_digit { "d" } else { "w" }, abbrev.chars().count()))),
        ("endsinpunc", if endsinpunc { Fv::Text(tc[tc.len() - 1].to_string()) } else { Fv::Bool(false) }),
        ("directional", Fv::Bool(DIRECTIONS.contains(&abbrev.as_str()))),
        ("street_name", Fv::Bool(STREET_NAMES.binary_search(&abbrev.as_str()).is_ok())),
        ("has.vowels", Fv::Bool(rest.iter().any(|c| "aeiou".contains(*c)))),
    ]
}

fn push_attrs(out: &mut Vec<(String, f64)>, prefix: &str, feats: &[(&'static str, Fv)]) {
    for (k, v) in feats {
        match v {
            Fv::Text(t) => out.push((format!("{prefix}{k}:{t}"), 1.0)),
            Fv::Bool(b) => out.push((format!("{prefix}{k}"), if *b { 1.0 } else { 0.0 })),
        }
    }
}

/// usaddress.tokens2features turned into python-crfsuite attributes, one list per token.
pub fn token_attrs(tokens: &[String]) -> Vec<Vec<(String, f64)>> {
    let feats: Vec<_> = tokens.iter().map(|t| token_features(t)).collect();
    let n = tokens.len();
    (0..n)
        .map(|t| {
            let mut a = vec![];
            push_attrs(&mut a, "", &feats[t]);
            if t > 0 {
                push_attrs(&mut a, "previous:", &feats[t - 1]);
                if t == 1 {
                    a.push(("previous:address.start".into(), 1.0));
                }
            }
            if t + 1 < n {
                push_attrs(&mut a, "next:", &feats[t + 1]);
                if t + 2 == n {
                    a.push(("next:address.end".into(), 1.0));
                }
            }
            if t == 0 {
                a.push(("address.start".into(), 1.0));
            }
            if t + 1 == n {
                a.push(("address.end".into(), 1.0));
            }
            a
        })
        .collect()
}

/// usaddress.parse: each token with its label.
pub fn parse(model: &Model, s: &str) -> Vec<(String, String)> {
    let tokens = tokenize(s);
    if tokens.is_empty() {
        return vec![];
    }
    let labels = model.viterbi(&token_attrs(&tokens));
    tokens.into_iter().zip(labels).map(|(t, l)| (t, model.label(l).to_owned())).collect()
}

/// usaddress.tag: labels joined into parts, plus the address type. Err(label) when a label
/// appears in two separate places (usaddress raises RepeatedLabelError).
/// Tagged parts (label, text) in address order, and the address type.
pub type Tagged = (Vec<(String, String)>, &'static str);

pub fn tag(parsed: &[(String, String)], mapping: &Map<String, Value>) -> Result<Tagged, String> {
    let mut parts: Vec<(String, Vec<&str>)> = vec![];
    let mut last: Option<String> = None;
    let mut intersection = false;
    let mut og_labels = vec![];
    for (token, label) in parsed {
        let mut label = label.clone();
        if label == "IntersectionSeparator" {
            intersection = true;
        }
        if label.contains("StreetName") && intersection {
            label = format!("Second{label}");
        }
        og_labels.push(label.clone());
        if let Some(m) = mapping.get(&label).and_then(|v| v.as_str()).filter(|m| !m.is_empty()) {
            label = m.to_owned();
        }
        if last.as_deref() == Some(label.as_str()) {
            parts.last_mut().unwrap().1.push(token);
        } else if !parts.iter().any(|(l, _)| *l == label) {
            parts.push((label.clone(), vec![token]));
        } else {
            return Err(label);
        }
        last = Some(label);
    }
    let has = |l: &str| og_labels.iter().any(|x| x == l);
    let kind = if has("AddressNumber") && !intersection {
        "Street Address"
    } else if intersection && !has("AddressNumber") {
        "Intersection"
    } else if has("USPSBoxID") {
        "PO Box"
    } else {
        "Ambiguous"
    };
    let parts = parts.into_iter().map(|(l, ts)| (l, ts.join(" ").trim_matches(|c| c == ' ' || c == ',' || c == ';').to_owned())).collect();
    Ok((parts, kind))
}

// ---------- records and options ----------

struct Options {
    field: String,
    into: String,
    list: Option<String>,
    mapping: Map<String, Value>,
    tokens: bool,
}

fn options(v: &Value) -> Result<Options, String> {
    let o = match v {
        Value::Null => Map::new(),
        Value::Object(o) => o.clone(),
        _ => return Err("_options must be an object".into()),
    };
    for k in o.keys() {
        if !matches!(k.as_str(), "field" | "into" | "list" | "tag_mapping" | "include_tokens") {
            return Err(format!("unknown option '{k}' (use field, into, list, tag_mapping, include_tokens)"));
        }
    }
    let text = |k: &str, d: &str| -> Result<String, String> {
        match o.get(k) {
            None | Some(Value::Null) => Ok(d.to_owned()),
            Some(Value::String(s)) if !s.is_empty() => Ok(s.clone()),
            _ => Err(format!("_options.{k} must be a non-empty string")),
        }
    };
    let mapping = match o.get("tag_mapping") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        _ => return Err("_options.tag_mapping must be an object of usaddress label to your field name".into()),
    };
    let tokens = match o.get("include_tokens") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        _ => return Err("_options.include_tokens must be true or false".into()),
    };
    Ok(Options {
        field: text("field", "address")?,
        into: text("into", "parsed_address")?,
        list: o.get("list").and_then(|v| v.as_str()).map(str::to_owned),
        mapping,
        tokens,
    })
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

/// The result for one address string.
fn parse_one(model: &Model, s: &str, opt: &Options) -> Value {
    let parsed = parse(model, s);
    let tokens = || Value::Array(parsed.iter().map(|(t, l)| json!({ "token": t, "label": l })).collect());
    let mut out = match tag(&parsed, &opt.mapping) {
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

fn parse_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = match options(&m.remove("_options").unwrap_or(Value::Null)) {
        Ok(o) => o,
        Err(e) => return fail(m, e),
    };
    let model = match model() {
        Ok(md) => md,
        Err(e) => return fail(m, format!("model: {e}")),
    };
    if let Some(list) = &opt.list {
        let Some(Value::Array(items)) = m.remove(list) else {
            return fail(m, format!("field '{list}' is not a list"));
        };
        let (mut ok, mut repeated, mut empty) = (0, 0, 0);
        let out: Vec<Value> = items
            .into_iter()
            .map(|item| {
                let (text, mut holder) = match item {
                    Value::Object(o) => (value_at(&o, &opt.field).and_then(as_text), Some(o)),
                    other => (as_text(&other), None),
                };
                let r = match &text {
                    Some(s) if !s.trim().is_empty() => parse_one(model, s, &opt),
                    _ => json!({ "parsed": false, "type": null, "parts": null, "error": "no address" }),
                };
                match (r["parsed"].as_bool(), r.get("repeated_label").is_some()) {
                    (Some(true), _) => ok += 1,
                    (_, true) => repeated += 1,
                    _ => empty += 1,
                }
                match holder.take() {
                    Some(mut o) => {
                        o.insert(opt.into.clone(), r);
                        Value::Object(o)
                    }
                    None => json!({ "address": text, opt.into.clone(): r }),
                }
            })
            .collect();
        m.insert(list.clone(), Value::Array(out));
        m.insert("address_parser_summary".into(), json!({ "parsed": ok, "repeated_label": repeated, "no_address": empty }));
        return Value::Object(m);
    }
    let Some(text) = value_at(&m, &opt.field).map(|v| as_text(v).unwrap_or_default()) else {
        return fail(m, format!("no \"{}\" field: put the one-line address there or set _options.field", opt.field));
    };
    let r = if text.trim().is_empty() {
        json!({ "parsed": false, "type": null, "parts": null, "error": "no address" })
    } else {
        parse_one(model, &text, &opt)
    };
    m.insert(opt.into.clone(), r);
    Value::Object(m)
}

// ---------- usaddress word lists ----------

const DIRECTIONS: [&str; 16] = [
    "n", "s", "e", "w", "ne", "nw", "se", "sw", "north", "south", "east", "west", "northeast", "northwest", "southeast", "southwest",
];

include!("street_names.rs");

#[cfg(test)]
mod tests;
