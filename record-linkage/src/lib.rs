//! Neblex sandboxed module: find records that describe the same person, company or product, within
//! one list (deduplication) or across two lists (linkage), with Fellegi-Sunter match weights.
//! Each field is compared at several levels (exact, close, similar, different) with exact, Jaro-Winkler,
//! edit distance, Soft TF-IDF, Soundex or numeric comparisons. How much each level counts is learned
//! from the data: u from random pairs, m and the match rate with expectation maximisation (EM).
//! Every pair gets a probability, a class (match, review, non_match) and a per-field weight breakdown.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the options.

use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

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
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(link_record).collect()),
        Ok(v) => link_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

// ---------- string similarity ----------

/// Jaro-Winkler similarity, 0 to 1 (prefix scale 0.1, up to 4 characters, applied above 0.7).
pub fn jaro_winkler(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let window = (a.len().max(b.len()) / 2).saturating_sub(1);
    let mut am = vec![false; a.len()];
    let mut bm = vec![false; b.len()];
    let mut matches = 0usize;
    for i in 0..a.len() {
        let lo = i.saturating_sub(window);
        let hi = (i + window + 1).min(b.len());
        for j in lo..hi {
            if !bm[j] && a[i] == b[j] {
                am[i] = true;
                bm[j] = true;
                matches += 1;
                break;
            }
        }
    }
    if matches == 0 {
        return 0.0;
    }
    let mut t = 0usize;
    let mut k = 0usize;
    for i in 0..a.len() {
        if am[i] {
            while !bm[k] {
                k += 1;
            }
            if a[i] != b[k] {
                t += 1;
            }
            k += 1;
        }
    }
    let m = matches as f64;
    let jaro = (m / a.len() as f64 + m / b.len() as f64 + (m - (t / 2) as f64) / m) / 3.0;
    if jaro <= 0.7 {
        return jaro;
    }
    let prefix = a.iter().zip(&b).take(4).take_while(|(x, y)| x == y).count() as f64;
    jaro + prefix * 0.1 * (1.0 - jaro)
}

/// 1 minus the Levenshtein distance divided by the longer length, 0 to 1.
pub fn edit_similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let n = a.len().max(b.len());
    if n == 0 {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    1.0 - prev[b.len()] as f64 / n as f64
}

/// American Soundex code ("Robert" -> "R163").
pub fn soundex(s: &str) -> String {
    let letters: Vec<char> = s.chars().filter(|c| c.is_ascii_alphabetic()).map(|c| c.to_ascii_uppercase()).collect();
    let Some(&first) = letters.first() else { return String::new() };
    let code = |c: char| match c {
        'B' | 'F' | 'P' | 'V' => '1',
        'C' | 'G' | 'J' | 'K' | 'Q' | 'S' | 'X' | 'Z' => '2',
        'D' | 'T' => '3',
        'L' => '4',
        'M' | 'N' => '5',
        'R' => '6',
        'H' | 'W' => 'h',
        _ => '0',
    };
    let mut out = String::from(first);
    let mut last = code(first);
    for &c in &letters[1..] {
        let d = code(c);
        if d == 'h' {
            continue; // H and W don't separate equal codes
        }
        if d != '0' && d != last {
            out.push(d);
            if out.len() == 4 {
                break;
            }
        }
        last = d;
    }
    while out.len() < 4 {
        out.push('0');
    }
    out
}

fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            'ß' => 's',
            c => c,
        };
        out.push(if c.is_alphanumeric() || c == '@' { c } else { ' ' });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Words dropped with `"ignore_words": ["legal_suffixes"]`, so "Acme Widgets LLC" and "ACME Widgets" compare equal.
const LEGAL_SUFFIXES: [&str; 26] = [
    "inc", "incorporated", "corp", "corporation", "co", "company", "llc", "ltd", "limited", "plc", "gmbh", "ag", "sa", "sas", "sarl", "bv", "nv", "srl", "spa", "pty",
    "lp", "llp", "pllc", "kg", "ab", "oy",
];

/// Token weights for Soft TF-IDF: inverse document frequency over all values of one field.
struct Idf {
    df: HashMap<String, usize>,
    n: usize,
}

impl Idf {
    fn new<'a>(values: impl Iterator<Item = &'a str>) -> Self {
        let mut df: HashMap<String, usize> = HashMap::new();
        let mut n = 0;
        for v in values {
            n += 1;
            let toks: HashSet<&str> = v.split(' ').filter(|t| !t.is_empty()).collect();
            for t in toks {
                *df.entry(t.to_owned()).or_insert(0) += 1;
            }
        }
        Idf { df, n: n.max(1) }
    }
    /// Unit-length vector of log(tf + 1) * log(N / df) weights.
    fn vector(&self, s: &str) -> Vec<(String, f64)> {
        let mut tf: Vec<(String, usize)> = Vec::new();
        for t in s.split(' ').filter(|t| !t.is_empty()) {
            match tf.iter_mut().find(|(x, _)| x == t) {
                Some(e) => e.1 += 1,
                None => tf.push((t.to_owned(), 1)),
            }
        }
        let mut v: Vec<(String, f64)> = tf
            .into_iter()
            .map(|(t, c)| {
                let df = *self.df.get(&t).unwrap_or(&1) as f64;
                // +1 keeps a token found in every value from weighing zero.
                let w = ((c as f64) + 1.0).ln() * ((self.n as f64 + 1.0) / df).ln();
                (t, w)
            })
            .collect();
        let norm = v.iter().map(|(_, w)| w * w).sum::<f64>().sqrt();
        if norm > 0.0 {
            for e in &mut v {
                e.1 /= norm;
            }
        }
        v
    }
}

/// Soft TF-IDF (Cohen, Ravikumar and Fienberg 2003): TF-IDF cosine where tokens also count when they
/// are close under Jaro-Winkler (at least `theta`), so rare words weigh more and typos still match.
pub fn soft_tfidf(a: &[(String, f64)], b: &[(String, f64)], theta: f64) -> f64 {
    let mut sim = 0.0;
    for (w, va) in a {
        let mut best = 0.0;
        let mut bw = 0.0;
        for (x, vb) in b {
            let s = if w == x { 1.0 } else { jaro_winkler(w, x) };
            if s > best {
                best = s;
                bw = *vb;
            }
        }
        if best >= theta {
            sim += va * bw * best;
        }
    }
    sim.min(1.0)
}

// ---------- options ----------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Method {
    Exact,
    JaroWinkler,
    Edit,
    SoftTfidf,
    Soundex,
    Numeric,
}

struct FieldCfg {
    name: String,
    path: String,
    ignore: Vec<String>,
    method: Method,
    thresholds: Vec<f64>,
    m: Option<Vec<f64>>,
    u: Option<Vec<f64>>,
}

impl FieldCfg {
    /// Levels from 0 (different) up to the last (exact).
    fn levels(&self) -> usize {
        match self.method {
            Method::Exact => 2,
            Method::Soundex => 3,
            _ => self.thresholds.len() + 2,
        }
    }
    fn level_names(&self) -> Vec<String> {
        let mut v = vec!["different".to_owned()];
        match self.method {
            Method::Exact => {}
            Method::Soundex => v.push("sounds alike".into()),
            Method::Numeric => {
                for t in self.thresholds.iter().rev() {
                    v.push(format!("within {}%", trim_num(t * 100.0)));
                }
            }
            _ => {
                for t in self.thresholds.iter().rev() {
                    v.push(format!("similarity >= {}", trim_num(*t)));
                }
            }
        }
        v.push("exact".into());
        v
    }
}

fn trim_num(x: f64) -> String {
    let s = format!("{x:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

struct Opts {
    id_field: Option<String>,
    fields: Vec<FieldCfg>,
    blocking: Vec<Vec<(String, String)>>,
    estimate: bool,
    prior: Option<f64>,
    match_threshold: f64,
    review_threshold: f64,
    max_pairs: usize,
    max_returned: usize,
    return_all: bool,
    theta: f64,
}

fn method(s: &str) -> Result<Method, String> {
    Ok(match s {
        "exact" => Method::Exact,
        "jaro_winkler" | "jaro-winkler" | "jw" => Method::JaroWinkler,
        "edit" | "levenshtein" | "edit_distance" => Method::Edit,
        "soft_tfidf" | "soft-tfidf" | "tfidf" => Method::SoftTfidf,
        "soundex" => Method::Soundex,
        "numeric" | "number" => Method::Numeric,
        other => return Err(format!("unknown method '{other}': use exact, jaro_winkler, edit, soft_tfidf, soundex or numeric")),
    })
}

fn f64s(v: Option<&Value>) -> Option<Vec<f64>> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect())
}

fn opts(v: &Value) -> Result<Opts, String> {
    let Some(Value::Array(fs)) = v.get("fields") else {
        return Err("_options.fields is required: a list such as [{\"field\": \"name\", \"method\": \"jaro_winkler\"}]".into());
    };
    let mut fields = Vec::new();
    for f in fs {
        let mut ignore: Vec<String> = Vec::new();
        if let Some(Value::Array(a)) = f.get("ignore_words") {
            for w in a.iter().filter_map(Value::as_str) {
                if w == "legal_suffixes" {
                    ignore.extend(LEGAL_SUFFIXES.iter().map(|x| x.to_string()));
                } else {
                    ignore.push(normalize(w));
                }
            }
        }
        let (path, meth, th, m, u, name) = match f {
            Value::String(s) => (s.clone(), Method::JaroWinkler, None, None, None, s.clone()),
            Value::Object(o) => {
                let path = o.get("field").and_then(Value::as_str).ok_or("each entry in fields needs a \"field\"")?.to_owned();
                let meth = method(o.get("method").and_then(Value::as_str).unwrap_or("jaro_winkler"))?;
                let name = o.get("name").and_then(Value::as_str).unwrap_or(&path).to_owned();
                (path, meth, f64s(o.get("thresholds")), f64s(o.get("m")), f64s(o.get("u")), name)
            }
            _ => return Err("each entry in fields must be a field name or an object".into()),
        };
        let mut thresholds = th.unwrap_or_else(|| match meth {
            Method::Numeric => vec![0.01, 0.1],
            Method::Edit => vec![0.85, 0.7],
            Method::SoftTfidf => vec![0.8, 0.5],
            _ => vec![0.92, 0.8],
        });
        // Similarities from high to low; numeric tolerances from small to large.
        if meth == Method::Numeric {
            thresholds.sort_by(|a, b| a.partial_cmp(b).unwrap());
        } else {
            thresholds.sort_by(|a, b| b.partial_cmp(a).unwrap());
        }
        let cfg = FieldCfg { name, path, ignore, method: meth, thresholds, m, u };
        for (k, p) in [("m", &cfg.m), ("u", &cfg.u)] {
            if let Some(p) = p {
                if p.len() != cfg.levels() || p.iter().any(|x| !(*x > 0.0 && *x <= 1.0)) {
                    return Err(format!("{k} for '{}' needs {} probabilities above 0, one per level: {:?}", cfg.name, cfg.levels(), cfg.level_names()));
                }
            }
        }
        fields.push(cfg);
    }
    if fields.is_empty() {
        return Err("_options.fields is empty".into());
    }
    let blocking = match v.get("blocking") {
        Some(Value::Array(rules)) => rules
            .iter()
            .map(|r| {
                let keys: Vec<&Value> = match r {
                    Value::Array(a) => a.iter().collect(),
                    other => vec![other],
                };
                keys.iter()
                    .filter_map(|k| k.as_str())
                    .map(|k| match k.split_once(':') {
                        Some((f, t)) => (f.to_owned(), t.to_owned()),
                        None => (k.to_owned(), String::new()),
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|r| !r.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    let num = |k: &str, d: f64| v.get(k).and_then(Value::as_f64).unwrap_or(d);
    Ok(Opts {
        id_field: v.get("id_field").and_then(Value::as_str).map(str::to_owned),
        fields,
        blocking,
        estimate: v.get("estimate").and_then(Value::as_bool).unwrap_or(true),
        prior: v.get("prior").and_then(Value::as_f64),
        match_threshold: num("match_threshold", 0.95),
        review_threshold: num("review_threshold", 0.5),
        max_pairs: num("max_pairs", 2_000_000.0) as usize,
        max_returned: num("max_returned", 5000.0) as usize,
        return_all: v.get("return_all_pairs").and_then(Value::as_bool).unwrap_or(false),
        theta: num("token_threshold", 0.9),
    })
}

// ---------- data ----------

fn get_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |cur, k| cur.get(k))
}

fn text_of(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// One field of one record, prepared once for all comparisons.
#[derive(Clone)]
struct Cell {
    norm: String,
    num: Option<f64>,
    sdx: String,
    vec: Vec<(String, f64)>,
}

fn blocking_key(rec: &Value, rule: &[(String, String)]) -> Option<String> {
    let mut parts = Vec::new();
    for (f, t) in rule {
        let raw = text_of(get_path(rec, f))?;
        let n = normalize(&raw);
        let k = match t.as_str() {
            "" | "lower" => n,
            "soundex" => soundex(&n),
            "digits" => n.chars().filter(char::is_ascii_digit).collect(),
            "year" => raw.chars().filter(char::is_ascii_digit).take(4).collect(),
            "domain" => raw.rsplit('@').next().unwrap_or("").to_lowercase(),
            t if t.starts_with("first") => {
                let k: usize = t[5..].parse().unwrap_or(3);
                n.replace(' ', "").chars().take(k).collect()
            }
            t if t.starts_with("last") => {
                let k: usize = t[4..].parse().unwrap_or(3);
                let c: Vec<char> = n.replace(' ', "").chars().collect();
                c[c.len().saturating_sub(k)..].iter().collect()
            }
            "first_word" => n.split(' ').next().unwrap_or("").to_owned(),
            "last_word" => n.rsplit(' ').next().unwrap_or("").to_owned(),
            _ => n,
        };
        if k.is_empty() {
            return None;
        }
        parts.push(k);
    }
    Some(parts.join("\u{1f}"))
}

/// Comparison level (None when either value is missing) and similarity.
fn compare(f: &FieldCfg, a: &Option<Cell>, b: &Option<Cell>, theta: f64) -> (Option<usize>, f64) {
    let (Some(a), Some(b)) = (a, b) else { return (None, 0.0) };
    let top = f.levels() - 1;
    match f.method {
        Method::Exact => {
            let s = f64::from(u8::from(a.norm == b.norm));
            (Some(if s == 1.0 { 1 } else { 0 }), s)
        }
        Method::Soundex => {
            if a.norm == b.norm {
                (Some(2), 1.0)
            } else if !a.sdx.is_empty() && a.sdx == b.sdx {
                (Some(1), 0.5)
            } else {
                (Some(0), 0.0)
            }
        }
        Method::Numeric => {
            let (Some(x), Some(y)) = (a.num, b.num) else { return (None, 0.0) };
            if x == y {
                return (Some(top), 1.0);
            }
            let rel = (x - y).abs() / x.abs().max(y.abs()).max(f64::MIN_POSITIVE);
            for (i, t) in f.thresholds.iter().enumerate() {
                if rel <= *t {
                    return (Some(top - 1 - i), 1.0 - rel);
                }
            }
            (Some(0), 1.0 - rel.min(1.0))
        }
        _ => {
            if a.norm == b.norm {
                return (Some(top), 1.0);
            }
            let s = match f.method {
                Method::JaroWinkler => jaro_winkler(&a.norm, &b.norm),
                Method::Edit => edit_similarity(&a.norm, &b.norm),
                _ => soft_tfidf(&a.vec, &b.vec, theta),
            };
            for (i, t) in f.thresholds.iter().enumerate() {
                if s >= *t {
                    return (Some(top - 1 - i), s);
                }
            }
            (Some(0), s)
        }
    }
}

/// Default match probabilities per level, before estimation: most matches agree exactly.
fn default_m(k: usize) -> Vec<f64> {
    match k {
        2 => vec![0.1, 0.9],
        3 => vec![0.05, 0.15, 0.8],
        _ => {
            let mut v = vec![0.05];
            let mid = (0.3) / (k - 2) as f64;
            v.extend(std::iter::repeat_n(mid, k - 2));
            v.push(0.65);
            v
        }
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

// ---------- the run ----------

/// Reads `records` (deduplicate one list) or `left` and `right` (link two lists) with
/// `_options.fields` (how to compare), `blocking` (which pairs to compare) and thresholds.
/// Adds `pairs` (probability, class, per-field weights), `clusters`, `parameters` and `stats`.
fn link_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let o = match opts(&m.remove("_options").unwrap_or(Value::Null)) {
        Ok(o) => o,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    let take = |m: &mut Map<String, Value>, k: &str| match m.remove(k) {
        Some(Value::Array(a)) => Some(a),
        _ => None,
    };
    let (left, right, dedupe) = match (take(&mut m, "records"), take(&mut m, "left"), take(&mut m, "right")) {
        (Some(r), _, _) => (r, Vec::new(), true),
        (None, Some(l), Some(r)) => (l, r, false),
        _ => return json!({ "ok": false, "error": "expected a 'records' list (deduplicate) or 'left' and 'right' lists (link)" }),
    };
    match link(&left, &right, dedupe, &o) {
        Ok(out) => {
            for (k, v) in out {
                m.insert(k, v);
            }
            m.insert("ok".into(), json!(true));
            Value::Object(m)
        }
        Err(e) => {
            m.insert("ok".into(), json!(false));
            m.insert("error".into(), json!(e));
            Value::Object(m)
        }
    }
}

fn link(left: &[Value], right: &[Value], dedupe: bool, o: &Opts) -> Result<Map<String, Value>, String> {
    let all: Vec<&Value> = left.iter().chain(right.iter()).collect();
    let nl = left.len();
    let id_of = |i: usize| -> Value {
        let rec = all[i];
        if let Some(f) = &o.id_field {
            return get_path(rec, f).cloned().unwrap_or(Value::Null);
        }
        if let Some(id) = rec.get("id") {
            return id.clone();
        }
        json!(if i < nl { i } else { i - nl })
    };
    // Prepare every cell once.
    let mut cells: Vec<Vec<Option<Cell>>> = Vec::with_capacity(o.fields.len());
    for f in &o.fields {
        let raws: Vec<Option<String>> = all.iter().map(|r| text_of(get_path(r, &f.path))).collect();
        let norms: Vec<Option<String>> = raws
            .iter()
            .map(|r| {
                let n = normalize(r.as_deref()?);
                let n = if f.ignore.is_empty() { n } else { n.split(' ').filter(|w| !f.ignore.iter().any(|x| x == w)).collect::<Vec<_>>().join(" ") };
                Some(n).filter(|n| !n.is_empty())
            })
            .collect();
        let idf = (f.method == Method::SoftTfidf).then(|| Idf::new(norms.iter().flatten().map(String::as_str)));
        cells.push(
            raws.iter()
                .zip(&norms)
                .map(|(raw, n)| {
                    let n = n.clone()?;
                    let num = if f.method == Method::Numeric {
                        let r = raw.as_deref().unwrap_or("");
                        let cleaned: String = r.chars().filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-')).collect();
                        Some(cleaned.parse::<f64>().ok()?)
                    } else {
                        None
                    };
                    Some(Cell {
                        sdx: if f.method == Method::Soundex { soundex(&n) } else { String::new() },
                        vec: idf.as_ref().map(|i| i.vector(&n)).unwrap_or_default(),
                        num,
                        norm: n,
                    })
                })
                .collect(),
        );
    }
    let n = all.len();
    let total_pairs: u64 = if dedupe { (n as u64) * (n.saturating_sub(1) as u64) / 2 } else { (nl as u64) * (right.len() as u64) };
    // Candidate pairs: from blocking rules, or all pairs when small enough.
    let mut pairs: Vec<(u32, u32)> = Vec::new();
    let mut rule_pairs: Vec<Vec<usize>> = vec![Vec::new(); o.blocking.len()];
    if o.blocking.is_empty() {
        if total_pairs > o.max_pairs as u64 {
            return Err(format!("{total_pairs} pairs is more than max_pairs ({}): add blocking rules, for example [[\"last_name:soundex\"], [\"email\"]]", o.max_pairs));
        }
        if dedupe {
            for i in 0..n {
                for j in i + 1..n {
                    pairs.push((i as u32, j as u32));
                }
            }
        } else {
            for i in 0..nl {
                for j in nl..n {
                    pairs.push((i as u32, j as u32));
                }
            }
        }
    } else {
        let mut seen: HashMap<(u32, u32), usize> = HashMap::new();
        for (ri, rule) in o.blocking.iter().enumerate() {
            let mut groups: HashMap<String, Vec<u32>> = HashMap::new();
            for (i, rec) in all.iter().enumerate() {
                if let Some(k) = blocking_key(rec, rule) {
                    groups.entry(k).or_default().push(i as u32);
                }
            }
            for g in groups.values() {
                for (x, &a) in g.iter().enumerate() {
                    for &b in &g[x + 1..] {
                        let (a, b) = (a.min(b), a.max(b));
                        let cross = (a as usize) < nl && (b as usize) >= nl;
                        if dedupe || cross {
                            let idx = *seen.entry((a, b)).or_insert_with(|| {
                                pairs.push((a, b));
                                pairs.len() - 1
                            });
                            rule_pairs[ri].push(idx);
                            if pairs.len() > o.max_pairs {
                                return Err(format!("blocking gives more than max_pairs ({}) pairs: use narrower blocking keys", o.max_pairs));
                            }
                        }
                    }
                }
            }
        }
    }
    let nf = o.fields.len();
    let compare_pair = |a: usize, b: usize| -> Vec<(Option<usize>, f64)> { (0..nf).map(|f| compare(&o.fields[f], &cells[f][a], &cells[f][b], o.theta)).collect() };
    let gammas: Vec<Vec<(Option<usize>, f64)>> = pairs.iter().map(|&(a, b)| compare_pair(a as usize, b as usize)).collect();

    // u: level frequencies among random pairs (almost all of them non-matches).
    let mut warnings: Vec<String> = Vec::new();
    let mut u: Vec<Vec<f64>> = Vec::with_capacity(nf);
    let sample = total_pairs.min(20_000) as usize;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut counts: Vec<Vec<f64>> = o.fields.iter().map(|f| vec![1.0; f.levels()]).collect(); // +1 smoothing
    if sample > 0 && n >= 2 {
        let mut drawn = 0;
        let mut tries = 0;
        while drawn < sample && tries < sample * 4 {
            tries += 1;
            let (a, b) = if dedupe {
                let a = rng.below(n);
                let b = rng.below(n);
                if a == b {
                    continue;
                }
                (a, b)
            } else {
                (rng.below(nl), nl + rng.below(right.len()))
            };
            drawn += 1;
            for (f, cnt) in counts.iter_mut().enumerate() {
                if let (Some(l), _) = compare(&o.fields[f], &cells[f][a], &cells[f][b], o.theta) {
                    cnt[l] += 1.0;
                }
            }
        }
    }
    for (f, cfg) in o.fields.iter().enumerate() {
        u.push(match &cfg.u {
            Some(given) => given.clone(),
            None => {
                let s: f64 = counts[f].iter().sum();
                counts[f].iter().map(|c| c / s).collect()
            }
        });
    }
    let mut mp: Vec<Vec<f64>> = o.fields.iter().map(|f| f.m.clone().unwrap_or_else(|| default_m(f.levels()))).collect();

    // EM estimates m (where not given). Pairs found by a blocking rule always agree on that rule's
    // fields, so, as in Splink, each rule gets its own round that leaves those fields out, and the
    // estimates are averaged. Without blocking, all pairs are compared and one round uses every field.
    let ratio = |g: &[(Option<usize>, f64)], mp: &[Vec<f64>], skip: &[bool]| -> f64 {
        let mut lr = 0.0;
        for (f, (l, _)) in g.iter().enumerate() {
            if let (Some(l), false) = (l, skip[f]) {
                lr += (mp[f][*l] / u[f][*l]).ln();
            }
        }
        lr
    };
    let sessions: Vec<(Vec<usize>, Vec<bool>)> = if o.blocking.is_empty() {
        vec![((0..gammas.len()).collect(), vec![false; nf])]
    } else {
        o.blocking
            .iter()
            .zip(&rule_pairs)
            .map(|(rule, idx)| (idx.clone(), o.fields.iter().map(|f| rule.iter().any(|(k, _)| *k == f.path)).collect()))
            .collect()
    };
    let mut iterations = 0;
    let mut converged = true;
    if o.estimate && !gammas.is_empty() {
        let mut sums: Vec<Vec<f64>> = o.fields.iter().map(|f| vec![0.0; f.levels()]).collect();
        let mut rounds: Vec<usize> = vec![0; nf];
        for (idx, skip) in &sessions {
            if idx.len() < 2 || skip.iter().all(|x| *x) {
                continue;
            }
            let mut m_s = mp.clone();
            let mut lam: f64 = 0.1;
            let mut done = false;
            for it in 0..200 {
                iterations = iterations.max(it + 1);
                let mut sum_p = 0.0;
                let mut acc: Vec<Vec<f64>> = o.fields.iter().map(|f| vec![1e-3; f.levels()]).collect();
                for &i in idx {
                    let lr = (lam / (1.0 - lam)).ln() + ratio(&gammas[i], &m_s, skip);
                    let p = 1.0 / (1.0 + (-lr).exp());
                    sum_p += p;
                    for (f, (l, _)) in gammas[i].iter().enumerate() {
                        if let Some(l) = l {
                            acc[f][*l] += p;
                        }
                    }
                }
                let mut change: f64 = 0.0;
                for (f, cfg) in o.fields.iter().enumerate() {
                    if cfg.m.is_some() || skip[f] {
                        continue;
                    }
                    let s: f64 = acc[f].iter().sum();
                    for l in 0..cfg.levels() {
                        let v = acc[f][l] / s;
                        change = change.max((v - m_s[f][l]).abs());
                        m_s[f][l] = v;
                    }
                }
                let nl2 = (sum_p / idx.len() as f64).clamp(1e-6, 0.999);
                change = change.max((nl2 - lam).abs());
                lam = nl2;
                if change < 1e-6 {
                    done = true;
                    break;
                }
            }
            converged &= done;
            for (f, cfg) in o.fields.iter().enumerate() {
                if cfg.m.is_none() && !skip[f] {
                    rounds[f] += 1;
                    for l in 0..cfg.levels() {
                        sums[f][l] += m_s[f][l];
                    }
                }
            }
        }
        for (f, cfg) in o.fields.iter().enumerate() {
            if cfg.m.is_some() {
                continue;
            }
            if rounds[f] == 0 {
                warnings.push(format!("'{}' is in every blocking rule, so its m could not be estimated; defaults were used (set m for it, or add a blocking rule without it)", cfg.name));
                continue;
            }
            for l in 0..cfg.levels() {
                mp[f][l] = sums[f][l] / rounds[f] as f64;
            }
        }
        if !converged {
            warnings.push(format!("estimation did not settle in {iterations} rounds; results may be less reliable"));
        }
    }
    // The match rate: the chance that two records picked at random match. Pairs that were never
    // compared count as non-matches, so it is found from the compared pairs over all possible pairs.
    let none = vec![false; nf];
    let mut lambda = match o.prior {
        Some(p) => p.clamp(1e-9, 0.999),
        None => {
            let total = (total_pairs as f64).max(1.0);
            let mut lam = (gammas.len() as f64 / total * 0.1).clamp(1e-9, 0.5);
            for _ in 0..200 {
                let s: f64 = gammas.iter().map(|g| 1.0 / (1.0 + (-((lam / (1.0 - lam)).ln() + ratio(g, &mp, &none))).exp())).sum();
                let next = (s / total).clamp(1e-9, 0.999);
                if (next - lam).abs() < lam * 1e-6 {
                    lam = next;
                    break;
                }
                lam = next;
            }
            lam
        }
    };
    if !lambda.is_finite() {
        lambda = 1e-6;
    }
    for (f, cfg) in o.fields.iter().enumerate() {
        let top = cfg.levels() - 1;
        if mp[f][top] <= u[f][top] {
            warnings.push(format!("an exact match on '{}' did not come out as evidence of a match; check the field, or set m and u for it", cfg.name));
        }
    }

    // Score, classify and keep the pairs worth returning.
    let names: Vec<Vec<String>> = o.fields.iter().map(FieldCfg::level_names).collect();
    let prior_w = (lambda / (1.0 - lambda)).log2();
    let mut scored: Vec<(f64, f64, usize)> = Vec::new(); // (probability, weight, index)
    for (i, g) in gammas.iter().enumerate() {
        let mut w = prior_w;
        for (f, (l, _)) in g.iter().enumerate() {
            if let Some(l) = l {
                w += (mp[f][*l] / u[f][*l]).log2();
            }
        }
        let p = 1.0 / (1.0 + (-w * std::f64::consts::LN_2).exp());
        scored.push((p, w, i));
    }
    let class = |p: f64| if p >= o.match_threshold { "match" } else if p >= o.review_threshold { "review" } else { "non_match" };
    let n_match = scored.iter().filter(|s| s.0 >= o.match_threshold).count();
    let n_review = scored.iter().filter(|s| s.0 >= o.review_threshold && s.0 < o.match_threshold).count();
    let mut keep: Vec<&(f64, f64, usize)> = scored.iter().filter(|s| o.return_all || s.0 >= o.review_threshold).collect();
    keep.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.2.cmp(&b.2)));
    let truncated = keep.len() > o.max_returned;
    keep.truncate(o.max_returned);
    let round = |x: f64, d: i32| (x * 10f64.powi(d)).round() / 10f64.powi(d);
    let out_pairs: Vec<Value> = keep
        .iter()
        .map(|&&(p, w, i)| {
            let (a, b) = pairs[i];
            let mut fields = Map::new();
            for (f, (l, s)) in gammas[i].iter().enumerate() {
                let cfg = &o.fields[f];
                let v = match l {
                    Some(l) => json!({
                        "level": names[f][*l], "similarity": round(*s, 3), "weight": round((mp[f][*l] / u[f][*l]).log2(), 2),
                        "values": [text_of(get_path(all[a as usize], &cfg.path)), text_of(get_path(all[b as usize], &cfg.path))],
                    }),
                    None => json!({ "level": "missing", "weight": 0.0 }),
                };
                fields.insert(cfg.name.clone(), v);
            }
            let side = |x: u32| if dedupe || (x as usize) < nl { id_of(x as usize) } else { id_of(x as usize) };
            json!({
                "a": side(a), "b": side(b), "probability": round(p, 4), "match_weight": round(w, 2), "class": class(p), "fields": fields,
            })
        })
        .collect();

    // Clusters: records joined by match pairs (connected components).
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], x: usize) -> usize {
        let mut r = x;
        while p[r] != r {
            r = p[r];
        }
        let mut c = x;
        while p[c] != r {
            let next = p[c];
            p[c] = r;
            c = next;
        }
        r
    }
    for &(p, _, i) in &scored {
        if p >= o.match_threshold {
            let (a, b) = pairs[i];
            let (ra, rb) = (find(&mut parent, a as usize), find(&mut parent, b as usize));
            if ra != rb {
                parent[ra.max(rb)] = ra.min(rb);
            }
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut cl: Vec<Vec<usize>> = groups.into_values().filter(|g| g.len() > 1).collect();
    cl.sort_by_key(|g| g[0]);
    let clusters: Vec<Value> = cl
        .iter()
        .enumerate()
        .map(|(k, g)| {
            let mut c = json!({ "cluster": k + 1, "size": g.len() });
            if dedupe {
                c["ids"] = json!(g.iter().map(|&i| id_of(i)).collect::<Vec<_>>());
            } else {
                c["left_ids"] = json!(g.iter().filter(|&&i| i < nl).map(|&i| id_of(i)).collect::<Vec<_>>());
                c["right_ids"] = json!(g.iter().filter(|&&i| i >= nl).map(|&i| id_of(i)).collect::<Vec<_>>());
            }
            c
        })
        .collect();

    let params: Vec<Value> = o
        .fields
        .iter()
        .enumerate()
        .map(|(f, cfg)| {
            json!({
                "name": cfg.name, "field": cfg.path, "method": format!("{:?}", cfg.method).to_lowercase().replace("jarowinkler", "jaro_winkler").replace("softtfidf", "soft_tfidf"),
                "levels": names[f], "m": mp[f].iter().map(|x| round(*x, 5)).collect::<Vec<_>>(), "u": u[f].iter().map(|x| round(*x, 5)).collect::<Vec<_>>(),
                "weights": (0..cfg.levels()).map(|l| round((mp[f][l] / u[f][l]).log2(), 2)).collect::<Vec<_>>(),
            })
        })
        .collect();

    let mut out = Map::new();
    out.insert("pairs".into(), Value::Array(out_pairs));
    out.insert("clusters".into(), Value::Array(clusters));
    out.insert(
        "stats".into(),
        json!({
            "records": n, "possible_pairs": total_pairs, "compared_pairs": pairs.len(), "matches": n_match, "reviews": n_review,
            "pairs_truncated": truncated, "em_iterations": iterations, "converged": converged,
        }),
    );
    out.insert("parameters".into(), json!({ "match_rate": round(lambda, 6), "fields": params }));
    out.insert("warnings".into(), json!(warnings));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(v: Value) -> Value {
        run(serde_json::to_vec(&v).unwrap().as_slice())
    }

    #[test]
    fn similarity_functions() {
        assert!((jaro_winkler("martha", "marhta") - 0.9611).abs() < 1e-4);
        assert!((jaro_winkler("dwayne", "duane") - 0.84).abs() < 1e-4);
        assert!((jaro_winkler("dixon", "dicksonx") - 0.8133).abs() < 1e-4);
        assert_eq!(jaro_winkler("", ""), 1.0);
        assert_eq!(jaro_winkler("abc", ""), 0.0);
        assert!((edit_similarity("kitten", "sitting") - (1.0 - 3.0 / 7.0)).abs() < 1e-9);
        assert_eq!(soundex("Robert"), "R163");
        assert_eq!(soundex("Rupert"), "R163");
        assert_eq!(soundex("Ashcraft"), "A261");
        assert_eq!(soundex("Tymczak"), "T522");
        assert_eq!(soundex("Pfister"), "P236");
    }

    #[test]
    fn soft_tfidf_weighs_rare_words() {
        let corpus = ["international business machines corp", "intl business machines corporation", "business insider", "acme corp", "acme corporation", "globex corp", "initech corp"];
        let idf = Idf::new(corpus.iter().copied());
        let v = |s: &str| idf.vector(s);
        let ibm = soft_tfidf(&v(corpus[0]), &v(corpus[1]), 0.9);
        let insider = soft_tfidf(&v(corpus[0]), &v(corpus[2]), 0.9);
        let acme_globex = soft_tfidf(&v("acme corp"), &v("globex corp"), 0.9);
        // "intl" and "corp" are abbreviations, not typos: only business and machines count.
        assert!(ibm > 0.3 && ibm > 2.0 * insider, "ibm {ibm} insider {insider}");
        assert!(insider < 0.2, "insider {insider}");
        // Sharing only the common word "corp" counts for little.
        assert!(acme_globex < 0.2, "{acme_globex}");
        // A typo in a rare word still counts.
        let typo = soft_tfidf(&v("globex corp"), &v("globx corp"), 0.9);
        assert!(typo > 0.8, "{typo}");
    }

    /// A deterministic test list: 300 people, 60 of them entered a second time with typos.
    fn people() -> (Vec<Value>, Vec<(u32, u32)>) {
        let first = ["james", "mary", "john", "patricia", "robert", "jennifer", "michael", "linda", "william", "elizabeth", "david", "barbara", "richard", "susan", "joseph", "jessica", "thomas", "sarah", "charles", "karen", "dana", "omar", "priya", "chen", "fatima", "lucas", "sofia", "mateo", "aisha", "noah"];
        let last = ["smith", "johnson", "williams", "brown", "jones", "garcia", "miller", "davis", "rodriguez", "martinez", "hernandez", "lopez", "gonzalez", "wilson", "anderson", "thomas", "taylor", "moore", "jackson", "martin", "lee", "perez", "thompson", "white", "harris", "sanchez", "clark", "ramirez", "lewis", "robinson", "walker", "young", "allen", "king", "wright", "scott", "torres", "nguyen", "hill", "flores"];
        let cities = ["austin", "boston", "denver", "chicago", "seattle", "miami", "phoenix", "atlanta"];
        let mut rng = Rng(42);
        let mut recs = Vec::new();
        for i in 0..300 {
            let f = first[rng.below(first.len())];
            let l = last[rng.below(last.len())];
            let born = 1950 + rng.below(50);
            recs.push(json!({ "id": i, "first": f, "last": l, "dob": format!("{born}-{:02}-{:02}", 1 + rng.below(12), 1 + rng.below(28)), "city": cities[rng.below(cities.len())], "email": format!("{f}.{l}{}@example.com", rng.below(100)) }));
        }
        let mut truth = Vec::new();
        for k in 0..60 {
            let src = recs[k * 5].clone();
            let mut d = src.clone();
            let id = 300 + k;
            d["id"] = json!(id);
            let typo = |s: &str, r: &mut Rng| {
                let mut c: Vec<char> = s.chars().collect();
                let i = 1 + r.below(c.len() - 2);
                c.swap(i, i + 1);
                c.into_iter().collect::<String>()
            };
            match k % 4 {
                0 => d["first"] = json!(typo(src["first"].as_str().unwrap(), &mut rng)),
                1 => d["last"] = json!(typo(src["last"].as_str().unwrap(), &mut rng)),
                2 => d["email"] = Value::Null,
                _ => d["city"] = json!("springfield"),
            }
            recs.push(d);
            truth.push(((k * 5) as u32, id as u32));
        }
        (recs, truth)
    }

    #[test]
    fn deduplicates_with_em_and_blocking() {
        let (recs, truth) = people();
        let out = go(json!({
            "records": recs,
            "_options": {
                "fields": [
                    { "field": "first", "method": "jaro_winkler" },
                    { "field": "last", "method": "jaro_winkler" },
                    { "field": "dob", "method": "exact" },
                    { "field": "city", "method": "exact" },
                    { "field": "email", "method": "exact" }
                ],
                "blocking": [["dob"], ["last:soundex", "first:first1"], ["email"]]
            }
        }));
        assert_eq!(out["ok"], json!(true), "{}", out["error"]);
        let matched: HashSet<(u32, u32)> = out["pairs"].as_array().unwrap().iter().filter(|p| p["class"] == "match").map(|p| (p["a"].as_u64().unwrap() as u32, p["b"].as_u64().unwrap() as u32)).collect();
        let tp = truth.iter().filter(|t| matched.contains(t)).count();
        let recall = tp as f64 / truth.len() as f64;
        let precision = tp as f64 / matched.len().max(1) as f64;
        assert!(recall >= 0.95, "recall {recall} stats {}", out["stats"]);
        assert!(precision >= 0.95, "precision {precision} ({} matched) stats {}", matched.len(), out["stats"]);
        assert!(out["stats"]["compared_pairs"].as_u64().unwrap() < out["stats"]["possible_pairs"].as_u64().unwrap() / 10);
        assert_eq!(out["stats"]["converged"], json!(true));
        assert_eq!(out["warnings"], json!([]));
        // The estimated match rate is close to the real share of matches among compared pairs.
        let rate = out["parameters"]["match_rate"].as_f64().unwrap();
        let real = 60.0 / out["stats"]["possible_pairs"].as_f64().unwrap();
        assert!((rate / real - 1.0).abs() < 0.5, "rate {rate} real {real}");
        // Clusters of two, one per duplicate.
        assert_eq!(out["clusters"].as_array().unwrap().len(), matched.len());
        // Every pair explains itself.
        let p = &out["pairs"][0];
        assert!(p["fields"]["dob"]["weight"].as_f64().unwrap() > 3.0, "{p}");
        assert!(out.get("records").is_none());
    }

    #[test]
    fn links_two_lists_with_soft_tfidf() {
        let left = json!([
            { "id": "A1", "company": "International Business Machines Corp", "zip": "10504" },
            { "id": "A2", "company": "Acme Widgets LLC", "zip": "94107" },
            { "id": "A3", "company": "Globex Corporation", "zip": "60601" },
            { "id": "A4", "company": "Initech Inc", "zip": "73301" }
        ]);
        let right = json!([
            { "id": "B1", "company": "Intl Business Machines Corporation", "zip": "10504" },
            { "id": "B2", "company": "ACME Widgets", "zip": "94107" },
            { "id": "B3", "company": "Business Insider Inc", "zip": "10504" },
            { "id": "B4", "company": "Globex Corp.", "zip": "60601" },
            { "id": "B5", "company": "Umbrella Corp", "zip": "73301" }
        ]);
        let out = go(json!({
            "left": left, "right": right,
            "_options": {
                "fields": [
                    { "field": "company", "method": "soft_tfidf", "ignore_words": ["legal_suffixes"], "thresholds": [0.8, 0.5, 0.3], "m": [0.05, 0.1, 0.15, 0.2, 0.5], "u": [0.9, 0.05, 0.03, 0.015, 0.005] },
                    { "field": "zip", "method": "exact", "m": [0.1, 0.9], "u": [0.9, 0.1] }
                ],
                "estimate": false, "prior": 0.2
            }
        }));
        assert_eq!(out["ok"], json!(true), "{out}");
        let found: Vec<(String, String, String)> = out["pairs"].as_array().unwrap().iter().map(|p| (p["a"].as_str().unwrap().to_owned(), p["b"].as_str().unwrap().to_owned(), p["class"].as_str().unwrap().to_owned())).collect();
        for (a, b) in [("A2", "B2"), ("A3", "B4")] {
            assert!(found.iter().any(|(x, y, c)| x == a && y == b && c == "match"), "{a}-{b} in {found:?}");
        }
        // "International" vs "Intl" is an abbreviation, not a typo: a person should look at it.
        assert!(found.iter().any(|(x, y, c)| x == "A1" && y == "B1" && c == "review"), "{found:?}");
        assert!(!found.iter().any(|(x, y, c)| x == "A1" && y == "B3" && c == "match"), "{found:?}");
        assert!(!found.iter().any(|(x, y, _)| x == "A4" && y == "B5"), "{found:?}");
        assert_eq!(out["clusters"][0]["left_ids"], json!(["A2"]));
        assert_eq!(out["clusters"][0]["right_ids"], json!(["B2"]));
    }

    #[test]
    fn fixed_parameters_give_known_weights() {
        let out = go(json!({
            "records": [{ "id": 1, "name": "Ann Lee", "zip": "02139" }, { "id": 2, "name": "Ann Lee", "zip": null }, { "id": 3, "name": "Bob Stone", "zip": "02139" }],
            "_options": {
                "fields": [
                    { "field": "name", "method": "exact", "m": [0.1, 0.9], "u": [0.99, 0.01] },
                    { "field": "zip", "method": "exact", "m": [0.2, 0.8], "u": [0.8, 0.2] }
                ],
                "estimate": false, "prior": 0.01, "return_all_pairs": true
            }
        }));
        let p = out["pairs"].as_array().unwrap();
        assert_eq!(p.len(), 3);
        // 1-2: name exact (log2 90 = 6.49), zip missing (0), prior log2(1/99) = -6.63 -> -0.14.
        assert_eq!(p[0]["a"], json!(1));
        assert_eq!(p[0]["b"], json!(2));
        assert_eq!(p[0]["match_weight"], json!(-0.14));
        assert_eq!(p[0]["fields"]["zip"]["level"], json!("missing"));
        assert_eq!(p[0]["fields"]["name"]["weight"], json!(6.49));
        assert_eq!(p[0]["class"], json!("non_match"));
        assert_eq!(out["parameters"]["fields"][0]["levels"], json!(["different", "exact"]));
    }

    #[test]
    fn numeric_and_soundex_levels() {
        let f = FieldCfg { name: "amt".into(), path: "amt".into(), ignore: vec![], method: Method::Numeric, thresholds: vec![0.01, 0.1], m: None, u: None };
        let cell = |x: f64| Some(Cell { norm: x.to_string(), num: Some(x), sdx: String::new(), vec: vec![] });
        assert_eq!(compare(&f, &cell(100.0), &cell(100.0), 0.9).0, Some(3));
        assert_eq!(compare(&f, &cell(100.0), &cell(100.5), 0.9).0, Some(2));
        assert_eq!(compare(&f, &cell(100.0), &cell(95.0), 0.9).0, Some(1));
        assert_eq!(compare(&f, &cell(100.0), &cell(50.0), 0.9).0, Some(0));
        assert_eq!(f.level_names(), vec!["different", "within 10%", "within 1%", "exact"]);
        let s = FieldCfg { name: "n".into(), path: "n".into(), ignore: vec![], method: Method::Soundex, thresholds: vec![], m: None, u: None };
        let sc = |x: &str| Some(Cell { norm: x.into(), num: None, sdx: soundex(x), vec: vec![] });
        assert_eq!(compare(&s, &sc("robert"), &sc("rupert"), 0.9).0, Some(1));
        assert_eq!(compare(&s, &sc("robert"), &None, 0.9).0, None);
    }

    #[test]
    fn errors() {
        assert_eq!(go(json!({ "records": [] }))["ok"], json!(false));
        assert_eq!(go(json!({ "_options": { "fields": ["name"] } }))["ok"], json!(false));
        let e = go(json!({ "records": [{}, {}, {}], "_options": { "fields": ["name"], "max_pairs": 2 } }));
        assert!(e["error"].as_str().unwrap().contains("blocking"), "{e}");
        let e = go(json!({ "records": [{}], "_options": { "fields": [{ "field": "x", "method": "nope" }] } }));
        assert!(e["error"].as_str().unwrap().contains("unknown method"), "{e}");
        let e = go(json!({ "records": [{}], "_options": { "fields": [{ "field": "x", "method": "exact", "m": [0.5] }] } }));
        assert!(e["error"].as_str().unwrap().contains("2 probabilities"), "{e}");
        assert_eq!(run(b"[1]")[0]["ok"], json!(false));
        // Tiny inputs work.
        let one = go(json!({ "records": [{ "name": "a" }], "_options": { "fields": ["name"] } }));
        assert_eq!(one["ok"], json!(true), "{one}");
        assert_eq!(one["pairs"], json!([]));
    }
}
