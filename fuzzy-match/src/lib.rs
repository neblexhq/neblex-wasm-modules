//! Neblex sandboxed module: fuzzy string matching with the same scorers and scores (0 to 100) as the
//! RapidFuzz library: ratio, partial_ratio, token_sort_ratio, token_set_ratio, WRatio and others.
//! Find the best matches for a value in a list of choices (a vendor master, a product catalog, CRM
//! accounts), for one record or a whole list of records in one call, or score two values.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the options.

use serde_json::{json, Map, Value};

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
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(match_record).collect()),
        Ok(v) => match_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

// ---------- scorers ----------

/// The scorers, named as in RapidFuzz.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scorer {
    Ratio,
    PartialRatio,
    TokenSortRatio,
    TokenSetRatio,
    TokenRatio,
    PartialTokenSortRatio,
    PartialTokenSetRatio,
    PartialTokenRatio,
    WRatio,
    QRatio,
    Levenshtein,
    Jaro,
    JaroWinkler,
}

pub const ALL_SCORERS: [(&str, Scorer); 13] = [
    ("ratio", Scorer::Ratio),
    ("partial_ratio", Scorer::PartialRatio),
    ("token_sort_ratio", Scorer::TokenSortRatio),
    ("token_set_ratio", Scorer::TokenSetRatio),
    ("token_ratio", Scorer::TokenRatio),
    ("partial_token_sort_ratio", Scorer::PartialTokenSortRatio),
    ("partial_token_set_ratio", Scorer::PartialTokenSetRatio),
    ("partial_token_ratio", Scorer::PartialTokenRatio),
    ("WRatio", Scorer::WRatio),
    ("QRatio", Scorer::QRatio),
    ("levenshtein", Scorer::Levenshtein),
    ("jaro", Scorer::Jaro),
    ("jaro_winkler", Scorer::JaroWinkler),
];

/// Reads a scorer name the way people write it in Python: "WRatio", "fuzz.token_sort_ratio",
/// "Levenshtein.normalized_similarity", "JaroWinkler".
pub fn scorer_from_name(name: &str) -> Option<Scorer> {
    let mut n = name.trim().to_ascii_lowercase();
    for p in ["rapidfuzz.", "fuzz.", "distance.", "thefuzz."] {
        if let Some(rest) = n.strip_prefix(p) {
            n = rest.to_owned();
        }
    }
    for s in [".normalized_similarity", ".similarity"] {
        if let Some(rest) = n.strip_suffix(s) {
            n = rest.to_owned();
        }
    }
    let n: String = n.chars().filter(|c| *c != '_' && *c != '-' && *c != ' ').collect();
    Some(match n.as_str() {
        "ratio" | "indel" | "simpleratio" => Scorer::Ratio,
        "partialratio" => Scorer::PartialRatio,
        "tokensortratio" => Scorer::TokenSortRatio,
        "tokensetratio" => Scorer::TokenSetRatio,
        "tokenratio" => Scorer::TokenRatio,
        "partialtokensortratio" => Scorer::PartialTokenSortRatio,
        "partialtokensetratio" => Scorer::PartialTokenSetRatio,
        "partialtokenratio" => Scorer::PartialTokenRatio,
        "wratio" => Scorer::WRatio,
        "qratio" => Scorer::QRatio,
        "levenshtein" | "edit" => Scorer::Levenshtein,
        "jaro" => Scorer::Jaro,
        "jarowinkler" => Scorer::JaroWinkler,
        _ => return None,
    })
}

/// Score two (already processed) strings, 0 to 100.
pub fn score(scorer: Scorer, a: &str, b: &str) -> f64 {
    score_prep(scorer, &Prep::new(a), &Prep::new(b))
}

/// A string prepared once for many comparisons: its characters, its words sorted and joined, its
/// distinct words and the bit masks the LCS needs.
pub struct Prep {
    chars: Vec<char>,
    sorted: Vec<char>,
    words: Vec<String>,
    nwords: usize,
    pat: Pattern,
    spat: Pattern,
}

impl Prep {
    pub fn new(s: &str) -> Prep {
        let chars: Vec<char> = s.chars().collect();
        let mut words: Vec<String> = s.split_whitespace().map(str::to_owned).collect();
        let nwords = words.len();
        words.sort();
        let sorted: Vec<char> = words.join(" ").chars().collect();
        words.dedup();
        let pat = Pattern::new(&chars);
        let spat = Pattern::new(&sorted);
        Prep { chars, sorted, words, nwords, pat, spat }
    }
}

/// A string and, when known, its bit masks.
#[derive(Clone, Copy)]
struct S<'a> {
    c: &'a [char],
    p: Option<&'a Pattern>,
}

fn plain(c: &[char]) -> S<'_> {
    S { c, p: None }
}

fn score_prep(scorer: Scorer, a: &Prep, b: &Prep) -> f64 {
    let (ca, cb) = (S { c: &a.chars, p: Some(&a.pat) }, S { c: &b.chars, p: Some(&b.pat) });
    let (sa, sb) = (S { c: &a.sorted, p: Some(&a.spat) }, S { c: &b.sorted, p: Some(&b.spat) });
    match scorer {
        Scorer::Ratio => ratio(ca, cb),
        Scorer::PartialRatio => partial_ratio(ca, cb),
        Scorer::TokenSortRatio => ratio(sa, sb),
        Scorer::TokenSetRatio => token_set_ratio(a, b),
        Scorer::TokenRatio => token_set_ratio(a, b).max(ratio(sa, sb)),
        Scorer::PartialTokenSortRatio => partial_ratio(sa, sb),
        Scorer::PartialTokenSetRatio => partial_token_set_ratio(a, b),
        Scorer::PartialTokenRatio => partial_token_ratio(a, b),
        Scorer::WRatio => wratio(a, b),
        Scorer::QRatio => {
            if a.chars.is_empty() || b.chars.is_empty() {
                0.0
            } else {
                ratio(ca, cb)
            }
        }
        Scorer::Levenshtein => levenshtein_similarity(&a.chars, &b.chars) * 100.0,
        Scorer::Jaro => jaro(&a.chars, &b.chars) * 100.0,
        Scorer::JaroWinkler => jaro_winkler(&a.chars, &b.chars) * 100.0,
    }
}

/// The highest score two strings could get from their lengths alone, so choices that can't reach
/// score_cutoff are skipped without scoring (the result is the same).
fn upper_bound(scorer: Scorer, a: &Prep, b: &Prep) -> f64 {
    let ratio_ub = |x: usize, y: usize| if x + y == 0 { 100.0 } else { 200.0 * x.min(y) as f64 / (x + y) as f64 };
    let (la, lb) = (a.chars.len(), b.chars.len());
    match scorer {
        Scorer::Ratio | Scorer::QRatio => ratio_ub(la, lb),
        Scorer::TokenSortRatio => ratio_ub(a.sorted.len(), b.sorted.len()),
        Scorer::WRatio if la > 0 && lb > 0 => {
            let len_ratio = la.max(lb) as f64 / la.min(lb) as f64;
            if len_ratio < 1.5 {
                100.0
            } else {
                let partial_scale = if len_ratio < 8.0 { 0.9 } else { 0.6 };
                ratio_ub(la, lb).max(100.0 * partial_scale)
            }
        }
        _ => 100.0,
    }
}

/// RapidFuzz's default_process: lowercase, every character that is not a letter or digit becomes
/// a space, then spaces are trimmed from both ends ("Acme, Inc." -> "acme  inc").
pub fn default_process(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_alphanumeric() {
            // One character in, one out, as RapidFuzz does ("İ" -> "i", not "i" plus a combining dot).
            out.push(c.to_lowercase().next().unwrap_or(c));
        } else {
            out.push(' ');
        }
    }
    out.trim_matches(|c: char| c.is_whitespace()).to_owned()
}

/// Bit masks of where each character occurs in a pattern string, for the bit-parallel LCS (Hyyrö).
/// Characters are kept sorted with their masks, so a lookup is a binary search over a few entries.
pub struct Pattern {
    words: usize,
    len: usize,
    keys: Vec<char>,
    masks: Vec<u64>,
}

impl Pattern {
    fn new(p: &[char]) -> Pattern {
        let words = p.len().div_ceil(64).max(1);
        let mut keys: Vec<char> = p.to_vec();
        keys.sort_unstable();
        keys.dedup();
        let mut masks = vec![0u64; keys.len() * words];
        for (i, c) in p.iter().enumerate() {
            let k = keys.binary_search(c).unwrap_or(0);
            masks[k * words + i / 64] |= 1u64 << (i % 64);
        }
        Pattern { words, len: p.len(), keys, masks }
    }

    fn get(&self, c: char) -> Option<&[u64]> {
        let k = self.keys.binary_search(&c).ok()?;
        Some(&self.masks[k * self.words..(k + 1) * self.words])
    }

    fn contains(&self, c: char) -> bool {
        self.keys.binary_search(&c).is_ok()
    }

    /// Length of the longest common subsequence of the pattern string and `t`.
    fn lcs(&self, t: &[char]) -> usize {
        if self.len == 0 {
            return 0;
        }
        if self.words == 1 {
            let mut v = u64::MAX;
            for &c in t {
                if let Some(m) = self.get(c) {
                    let u = v & m[0];
                    v = v.wrapping_add(u) | (v - u);
                }
            }
            let mask = if self.len == 64 { u64::MAX } else { (1u64 << self.len) - 1 };
            return (!v & mask).count_ones() as usize;
        }
        let mut v = vec![u64::MAX; self.words];
        for &c in t {
            let Some(m) = self.get(c) else { continue };
            let mut carry = 0u64;
            for w in 0..self.words {
                let u = v[w] & m[w];
                let (s1, c1) = v[w].overflowing_add(u);
                let (s2, c2) = s1.overflowing_add(carry);
                carry = u64::from(c1 || c2);
                v[w] = s2 | (v[w] - u);
            }
        }
        let mut zeros = 0usize;
        for (w, x) in v.iter().enumerate() {
            let bits = if w + 1 == self.words && !self.len.is_multiple_of(64) { self.len % 64 } else { 64 };
            let mask = if bits == 64 { u64::MAX } else { (1u64 << bits) - 1 };
            zeros += (!x & mask).count_ones() as usize;
        }
        zeros
    }
}

fn lcs_len(a: S, b: S) -> usize {
    if a.c.is_empty() || b.c.is_empty() {
        return 0;
    }
    match (a.p, b.p) {
        (Some(p), _) => p.lcs(b.c),
        (None, Some(p)) => p.lcs(a.c),
        (None, None) => {
            let (p, t) = if a.c.len() <= b.c.len() { (a.c, b.c) } else { (b.c, a.c) };
            Pattern::new(p).lcs(t)
        }
    }
}

/// Normalized Indel similarity times 100: 200 * LCS / (len a + len b). Two empty strings score 100.
fn ratio(a: S, b: S) -> f64 {
    let total = a.c.len() + b.c.len();
    if total == 0 {
        return 100.0;
    }
    let dist = total - 2 * lcs_len(a, b);
    100.0 * (1.0 - dist as f64 / total as f64)
}

/// Best ratio of the shorter string against every same-length window of the longer one (and the
/// partial windows at both ends), as in RapidFuzz.
fn partial_ratio(a: S, b: S) -> f64 {
    if a.c.is_empty() && b.c.is_empty() {
        return 100.0;
    }
    let (s, l) = if a.c.len() <= b.c.len() { (a, b) } else { (b, a) };
    let mut best = partial_ratio_impl(s, l.c);
    if best < 100.0 && a.c.len() == b.c.len() {
        best = best.max(partial_ratio_impl(l, s.c));
    }
    best
}

fn partial_ratio_impl(s: S, l: &[char]) -> f64 {
    let n = s.c.len();
    let m = l.len();
    if n == 0 {
        return 0.0;
    }
    let owned;
    let pm = match s.p {
        Some(p) => p,
        None => {
            owned = Pattern::new(s.c);
            &owned
        }
    };
    let mut best = 0.0f64;
    let mut consider = |window: &[char]| -> bool {
        let total = n + window.len();
        let r = 100.0 * (1.0 - (total - 2 * pm.lcs(window)) as f64 / total as f64);
        if r > best {
            best = r;
        }
        best >= 100.0
    };
    for i in 1..n.min(m + 1) {
        if pm.contains(l[i - 1]) && consider(&l[..i]) {
            return 100.0;
        }
    }
    for i in 0..m.saturating_sub(n) {
        if pm.contains(l[i + n - 1]) && consider(&l[i..i + n]) {
            return 100.0;
        }
    }
    for i in m.saturating_sub(n)..m {
        if pm.contains(l[i]) && consider(&l[i..]) {
            return 100.0;
        }
    }
    best
}

fn join_words(words: &[&String]) -> Vec<char> {
    let v: Vec<&str> = words.iter().map(|w| w.as_str()).collect();
    v.join(" ").chars().collect()
}

struct TokenSets<'a> {
    sect: Vec<&'a String>,
    diff_ab: Vec<&'a String>,
    diff_ba: Vec<&'a String>,
}

/// Shared, only-in-a and only-in-b words (each sorted), from the sorted distinct word lists.
fn token_sets<'a>(a: &'a Prep, b: &'a Prep) -> Option<TokenSets<'a>> {
    if a.nwords == 0 || b.nwords == 0 {
        return None;
    }
    let (mut i, mut j) = (0, 0);
    let mut t = TokenSets { sect: Vec::new(), diff_ab: Vec::new(), diff_ba: Vec::new() };
    while i < a.words.len() && j < b.words.len() {
        match a.words[i].cmp(&b.words[j]) {
            std::cmp::Ordering::Equal => {
                t.sect.push(&a.words[i]);
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => {
                t.diff_ab.push(&a.words[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                t.diff_ba.push(&b.words[j]);
                j += 1;
            }
        }
    }
    t.diff_ab.extend(&a.words[i..]);
    t.diff_ba.extend(&b.words[j..]);
    Some(t)
}

fn norm_sim(lensum: usize, dist: usize) -> f64 {
    if lensum == 0 {
        100.0
    } else {
        100.0 - 100.0 * dist as f64 / lensum as f64
    }
}

fn token_set_ratio(a: &Prep, b: &Prep) -> f64 {
    let Some(t) = token_sets(a, b) else { return 0.0 };
    if !t.sect.is_empty() && (t.diff_ab.is_empty() || t.diff_ba.is_empty()) {
        return 100.0;
    }
    let ab = join_words(&t.diff_ab);
    let ba = join_words(&t.diff_ba);
    let sect_len = t.sect.iter().map(|w| w.chars().count()).sum::<usize>() + t.sect.len().saturating_sub(1);
    let sep = usize::from(sect_len != 0);
    let sect_ab_len = sect_len + sep + ab.len();
    let sect_ba_len = sect_len + sep + ba.len();
    let dist = ab.len() + ba.len() - 2 * lcs_len(plain(&ab), plain(&ba));
    let mut result = norm_sim(sect_ab_len + sect_ba_len, dist);
    if t.sect.is_empty() {
        return result;
    }
    result = result.max(norm_sim(sect_len + sect_ab_len, sep + ab.len()));
    result.max(norm_sim(sect_len + sect_ba_len, sep + ba.len()))
}

fn partial_token_set_ratio(a: &Prep, b: &Prep) -> f64 {
    let Some(t) = token_sets(a, b) else { return 0.0 };
    if !t.sect.is_empty() {
        return 100.0;
    }
    partial_ratio(plain(&join_words(&t.diff_ab)), plain(&join_words(&t.diff_ba)))
}

fn partial_token_ratio(a: &Prep, b: &Prep) -> f64 {
    if a.chars.is_empty() && b.chars.is_empty() {
        return 100.0; // RapidFuzz returns 100 here, though token_set_ratio("", "") is 0
    }
    let Some(t) = token_sets(a, b) else { return 0.0 };
    if !t.sect.is_empty() {
        return 100.0;
    }
    let result = partial_ratio(S { c: &a.sorted, p: Some(&a.spat) }, S { c: &b.sorted, p: Some(&b.spat) });
    if a.nwords == t.diff_ab.len() && b.nwords == t.diff_ba.len() {
        return result;
    }
    result.max(partial_ratio(plain(&join_words(&t.diff_ab)), plain(&join_words(&t.diff_ba))))
}

/// RapidFuzz's weighted ratio: picks the best of ratio, token and partial scorers by how different
/// the lengths are.
fn wratio(a: &Prep, b: &Prep) -> f64 {
    const UNBASE_SCALE: f64 = 0.95;
    if a.chars.is_empty() || b.chars.is_empty() {
        return 0.0;
    }
    let (ca, cb) = (S { c: &a.chars, p: Some(&a.pat) }, S { c: &b.chars, p: Some(&b.pat) });
    let (la, lb) = (a.chars.len() as f64, b.chars.len() as f64);
    let len_ratio = la.max(lb) / la.min(lb);
    let end = ratio(ca, cb);
    if len_ratio < 1.5 {
        let sorted = ratio(S { c: &a.sorted, p: Some(&a.spat) }, S { c: &b.sorted, p: Some(&b.spat) });
        return end.max(token_set_ratio(a, b).max(sorted) * UNBASE_SCALE);
    }
    let partial_scale = if len_ratio < 8.0 { 0.9 } else { 0.6 };
    let end = end.max(partial_ratio(ca, cb) * partial_scale);
    end.max(partial_token_ratio(a, b) * UNBASE_SCALE * partial_scale)
}

/// 1 minus the Levenshtein distance divided by the longer length, 0 to 1.
fn levenshtein_similarity(a: &[char], b: &[char]) -> f64 {
    let n = a.len().max(b.len());
    if n == 0 {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    1.0 - prev[b.len()] as f64 / n as f64
}

/// Jaro similarity, 0 to 1.
fn jaro(a: &[char], b: &[char]) -> f64 {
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
    (m / a.len() as f64 + m / b.len() as f64 + (m - (t / 2) as f64) / m) / 3.0
}

/// Jaro-Winkler similarity, 0 to 1 (prefix weight 0.1, up to 4 characters, applied above 0.7).
fn jaro_winkler(a: &[char], b: &[char]) -> f64 {
    let j = jaro(a, b);
    if j <= 0.7 {
        return j;
    }
    let prefix = a.iter().zip(b).take(4).take_while(|(x, y)| x == y).count() as f64;
    j + prefix * 0.1 * (1.0 - j)
}

// ---------- records ----------

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Extract,
    Score,
}

struct Options {
    mode: Option<Mode>,
    query: String,
    choices: String,
    choice_key: Option<String>,
    a: String,
    b: String,
    scorer: Scorer,
    all_scorers: bool,
    process: bool,
    limit: usize,
    cutoff: f64,
    into: String,
    list: Option<String>,
    keep_choice: bool,
}

fn options(v: &Value) -> Result<Options, String> {
    let empty = Map::new();
    let o = match v {
        Value::Object(o) => o,
        Value::Null => &empty,
        _ => return Err("_options must be an object".into()),
    };
    let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
    let mode = match s("mode").as_deref() {
        None => None,
        Some("extract") | Some("match") => Some(Mode::Extract),
        Some("score") | Some("compare") => Some(Mode::Score),
        Some(m) => return Err(format!("unknown mode '{m}': use extract or score")),
    };
    let scorer_name = s("scorer").unwrap_or_else(|| "WRatio".into());
    let all_scorers = scorer_name.eq_ignore_ascii_case("all");
    let scorer = if all_scorers {
        Scorer::WRatio
    } else {
        scorer_from_name(&scorer_name).ok_or_else(|| {
            let names: Vec<&str> = ALL_SCORERS.iter().map(|(n, _)| *n).collect();
            format!("unknown scorer '{scorer_name}': use one of {} or all", names.join(", "))
        })?
    };
    let process = match o.get("processor") {
        None => true,
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) => false,
        Some(Value::String(p)) => match p.to_ascii_lowercase().as_str() {
            "default" | "default_process" | "utils.default_process" => true,
            "none" | "" => false,
            _ => return Err(format!("unknown processor '{p}': use default or none")),
        },
        Some(_) => return Err("processor must be \"default\" or \"none\"".into()),
    };
    let limit = match o.get("limit") {
        None => 5,
        Some(Value::Null) => 0,
        Some(v) => v.as_u64().ok_or("limit must be a whole number (0 = all)")? as usize,
    };
    let cutoff = match o.get("score_cutoff") {
        None | Some(Value::Null) => 0.0,
        Some(v) => v.as_f64().ok_or("score_cutoff must be a number from 0 to 100")?,
    };
    Ok(Options {
        mode,
        query: s("query_field").unwrap_or_else(|| "query".into()),
        choices: s("choices_field").unwrap_or_else(|| "choices".into()),
        choice_key: s("choice_key"),
        a: s("a_field").unwrap_or_else(|| "a".into()),
        b: s("b_field").unwrap_or_else(|| "b".into()),
        scorer,
        all_scorers,
        process,
        limit,
        cutoff,
        into: s("into").unwrap_or_default(),
        list: s("list"),
        keep_choice: o.get("include_choice_record").and_then(Value::as_bool).unwrap_or(true),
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

/// Text of a value: strings as they are, numbers and booleans as text; None for null, lists and
/// objects (they can't be matched).
fn as_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// One prepared choice: its position (index, or key for an object of choices), the text to match
/// (processed) and the original value.
struct Choice {
    key: Value,
    text: Prep,
    shown: Value,
    record: Option<Value>,
}

fn prepare_choices(v: &Value, opt: &Options) -> Result<Vec<Choice>, String> {
    let entries: Vec<(Value, &Value)> = match v {
        Value::Array(a) => a.iter().enumerate().map(|(i, c)| (json!(i), c)).collect(),
        Value::Object(o) => o.iter().map(|(k, c)| (json!(k), c)).collect(),
        _ => return Err(format!("field '{}' must be a list (or an object) of choices", opt.choices)),
    };
    let mut out = Vec::with_capacity(entries.len());
    for (key, c) in entries {
        let (text, record) = match c {
            Value::Object(o) => {
                let Some(k) = &opt.choice_key else {
                    return Err("the choices are objects: set _options.choice_key to the field to match".into());
                };
                (value_at(o, k).and_then(as_text), Some(c.clone()))
            }
            other => (as_text(other), None),
        };
        let Some(text) = text else { continue };
        let processed = if opt.process { default_process(&text) } else { text.clone() };
        out.push(Choice { key, text: Prep::new(&processed), shown: json!(text), record });
    }
    Ok(out)
}

fn round4(x: f64) -> f64 {
    (x * 10000.0).round() / 10000.0
}

/// Matches one query against the choices: like RapidFuzz process.extract, best first, ties in
/// choice order, scores below score_cutoff left out, at most `limit` (0 = all).
fn extract(query: &str, choices: &[Choice], opt: &Options) -> Value {
    let q = Prep::new(&if opt.process { default_process(query) } else { query.to_owned() });
    let mut scored: Vec<(f64, usize)> = choices
        .iter()
        .enumerate()
        .filter(|(_, c)| opt.cutoff <= 0.0 || upper_bound(opt.scorer, &q, &c.text) >= opt.cutoff)
        .map(|(i, c)| (score_prep(opt.scorer, &q, &c.text), i))
        .filter(|(s, _)| *s >= opt.cutoff)
        .collect();
    scored.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal).then(x.1.cmp(&y.1)));
    let margin = match (scored.first(), scored.get(1)) {
        (Some(a), Some(b)) => json!(round4(a.0 - b.0)),
        (Some(_), None) => Value::Null,
        _ => Value::Null,
    };
    if opt.limit > 0 {
        scored.truncate(opt.limit);
    }
    let matches: Vec<Value> = scored
        .iter()
        .map(|(s, i)| {
            let c = &choices[*i];
            let mut m = Map::new();
            m.insert("choice".into(), c.shown.clone());
            m.insert("score".into(), json!(s));
            m.insert(if c.key.is_string() { "key" } else { "index" }.into(), c.key.clone());
            if opt.keep_choice {
                if let Some(r) = &c.record {
                    m.insert("record".into(), r.clone());
                }
            }
            Value::Object(m)
        })
        .collect();
    json!({
        "query": query,
        "matched": !matches.is_empty(),
        "best": matches.first().cloned().unwrap_or(Value::Null),
        "margin": margin,
        "matches": matches,
        "scorer": scorer_name(opt),
    })
}

fn scorer_name(opt: &Options) -> &'static str {
    ALL_SCORERS.iter().find(|(_, s)| *s == opt.scorer).map(|(n, _)| *n).unwrap_or("WRatio")
}

fn score_pair(a: &str, b: &str, opt: &Options) -> Value {
    let (pa, pb) = if opt.process { (default_process(a), default_process(b)) } else { (a.to_owned(), b.to_owned()) };
    let (ca, cb) = (Prep::new(&pa), Prep::new(&pb));
    if opt.all_scorers {
        let mut m = Map::new();
        for (n, s) in ALL_SCORERS {
            m.insert(n.into(), json!(score_prep(s, &ca, &cb)));
        }
        return Value::Object(m);
    }
    let s = score_prep(opt.scorer, &ca, &cb);
    let mut out = json!({ "scorer": scorer_name(opt), "score": s });
    if opt.cutoff > 0.0 {
        out["matched"] = json!(s >= opt.cutoff);
    }
    out
}

/// Finds the best matches for `query` in `choices` (extract mode) or scores `a` against `b`
/// (score mode). With `_options.list`, the named field holds many records (or strings) that are
/// all matched against the same choices in one call.
fn match_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = match options(&m.remove("_options").unwrap_or(Value::Null)) {
        Ok(o) => o,
        Err(e) => return fail(m, e),
    };
    // A field mapped from a missing value arrives as null: that counts as no choices.
    let has_choices = value_at(&m, &opt.choices).is_some_and(|v| !v.is_null());
    let mode = opt.mode.unwrap_or(if has_choices { Mode::Extract } else { Mode::Score });
    if mode == Mode::Score {
        let into = if opt.into.is_empty() { "fuzzy_score".to_owned() } else { opt.into.clone() };
        if let Some(list) = &opt.list {
            let Some(Value::Array(items)) = m.remove(list) else {
                return fail(m, format!("field '{list}' is not a list"));
            };
            let out: Vec<Value> = items
                .into_iter()
                .map(|item| match item {
                    Value::Object(mut o) => {
                        let a = value_at(&o, &opt.a).and_then(as_text).unwrap_or_default();
                        let b = value_at(&o, &opt.b).and_then(as_text).unwrap_or_default();
                        o.insert(into.clone(), score_pair(&a, &b, &opt));
                        Value::Object(o)
                    }
                    other => json!({ "ok": false, "error": "each list item must be an object with the two values", "item": other }),
                })
                .collect();
            m.insert(list.clone(), Value::Array(out));
            return Value::Object(m);
        }
        let Some(a) = value_at(&m, &opt.a).map(|v| as_text(v).unwrap_or_default()) else {
            return fail(m, format!("no \"{}\" field: give a query and choices, or two values to score (set _options.a_field)", opt.a));
        };
        let Some(b) = value_at(&m, &opt.b).map(|v| as_text(v).unwrap_or_default()) else {
            return fail(m, format!("no \"{}\" field: set _options.b_field", opt.b));
        };
        let s = score_pair(&a, &b, &opt);
        m.insert(into, s);
        return Value::Object(m);
    }
    let into = if opt.into.is_empty() { "fuzzy_match".to_owned() } else { opt.into.clone() };
    let Some(cv) = value_at(&m, &opt.choices) else {
        return fail(m, format!("no \"{}\" field: set _options.choices_field", opt.choices));
    };
    let choices = match prepare_choices(cv, &opt) {
        Ok(c) => c,
        Err(e) => return fail(m, e),
    };
    // The choice list can be large: don't send it back.
    if !opt.choices.contains('.') {
        m.remove(&opt.choices);
    }
    if let Some(list) = &opt.list {
        let Some(Value::Array(items)) = m.remove(list) else {
            return fail(m, format!("field '{list}' is not a list"));
        };
        let mut matched = 0usize;
        let out: Vec<Value> = items
            .into_iter()
            .map(|item| {
                let r = match item {
                    Value::Object(mut o) => match value_at(&o, &opt.query).and_then(as_text) {
                        Some(q) => {
                            let r = extract(&q, &choices, &opt);
                            o.insert(into.clone(), r);
                            Value::Object(o)
                        }
                        None => {
                            o.insert(into.clone(), json!({ "matched": false, "best": null, "matches": [], "reason": "no query" }));
                            Value::Object(o)
                        }
                    },
                    other => match as_text(&other) {
                        Some(q) => extract(&q, &choices, &opt),
                        None => json!({ "query": other, "matched": false, "best": null, "matches": [], "reason": "no query" }),
                    },
                };
                let hit = r.get(&into).unwrap_or(&r).get("matched") == Some(&json!(true));
                matched += usize::from(hit);
                r
            })
            .collect();
        let total = out.len();
        m.insert(list.clone(), Value::Array(out));
        m.insert("fuzzy_summary".into(), json!({ "queries": total, "matched": matched, "unmatched": total - matched, "choices": choices.len() }));
        return Value::Object(m);
    }
    let Some(q) = value_at(&m, &opt.query).map(|v| as_text(v).unwrap_or_default()) else {
        return fail(m, format!("no \"{}\" field: set _options.query_field", opt.query));
    };
    let r = extract(&q, &choices, &opt);
    m.insert(into, r);
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(v: Value) -> Value {
        run(v.to_string().as_bytes())
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// Reference scores from Python RapidFuzz 3, written by test/reference.py into test/reference.json.
    #[test]
    fn rapidfuzz_parity() {
        let data: Value = serde_json::from_str(include_str!("../test/reference.json")).unwrap();
        let mut checked = 0;
        let mut bad = Vec::new();
        for case in data["cases"].as_array().unwrap() {
            let a = case["a"].as_str().unwrap();
            let b = case["b"].as_str().unwrap();
            for (name, want) in case["scores"].as_object().unwrap() {
                let s = scorer_from_name(name).unwrap_or_else(|| panic!("scorer {name}"));
                let got = score(s, a, b);
                if !close(got, want.as_f64().unwrap()) {
                    bad.push(format!("{name}({a:?}, {b:?}) = {got}, RapidFuzz {want}"));
                }
                checked += 1;
            }
        }
        for case in data["processed"].as_array().unwrap() {
            let got = default_process(case["in"].as_str().unwrap());
            if got != case["out"].as_str().unwrap() {
                bad.push(format!("default_process({}) = {got:?}, RapidFuzz {}", case["in"], case["out"]));
            }
            checked += 1;
        }
        for case in data["extract"].as_array().unwrap() {
            let r = go(case["input"].clone());
            let got: Vec<(Value, f64)> = r["fuzzy_match"]["matches"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| (m["choice"].clone(), m["score"].as_f64().unwrap()))
                .collect();
            let want: Vec<(Value, f64)> = case["expected"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| (m[0].clone(), m[1].as_f64().unwrap()))
                .collect();
            let same = got.len() == want.len() && got.iter().zip(&want).all(|(g, w)| g.0 == w.0 && close(g.1, w.1));
            if !same {
                bad.push(format!("extract {}: got {got:?}, RapidFuzz {want:?}", case["input"]));
            }
            checked += 1;
        }
        assert!(bad.is_empty(), "{} of {checked} differ:\n{}", bad.len(), bad.join("\n"));
        assert!(checked > 500, "only {checked} checks");
    }

    #[test]
    fn vendor_master_lookup() {
        let r = go(json!({
            "vendor_name": "ACME Corp.",
            "vendors": [
                { "id": "V-100", "name": "Acme Corporation" },
                { "id": "V-200", "name": "Apex Manufacturing" },
                { "id": "V-300", "name": "Acme Tools Ltd" },
                { "id": "V-400", "name": null }
            ],
            "_options": { "query_field": "vendor_name", "choices_field": "vendors", "choice_key": "name", "score_cutoff": 80, "limit": 2 }
        }));
        let f = &r["fuzzy_match"];
        assert_eq!(f["best"]["record"]["id"], json!("V-100"), "{r}");
        assert_eq!(f["matched"], json!(true));
        assert!(r.get("vendors").is_none(), "choices are not echoed");
        assert_eq!(r["vendor_name"], json!("ACME Corp."));
    }

    #[test]
    fn must_not_match() {
        // Nothing reaches the cutoff: no best match, matched false.
        let r = go(json!({
            "query": "Globex International",
            "choices": ["Acme Corporation", "Initech LLC", "Umbrella Health"],
            "_options": { "score_cutoff": 80 }
        }));
        assert_eq!(r["fuzzy_match"]["matched"], json!(false), "{r}");
        assert_eq!(r["fuzzy_match"]["best"], Value::Null);
        assert_eq!(r["fuzzy_match"]["matches"], json!([]));
        // Different product codes are not close under Levenshtein.
        let s = score(Scorer::Levenshtein, "SKU-10442", "SKU-88017");
        assert!(s < 60.0, "{s}");
    }

    #[test]
    fn batch_list() {
        let r = go(json!({
            "invoices": [
                { "id": 1, "supplier": "acme corporation" },
                { "id": 2, "supplier": "Initech, L.L.C." },
                { "id": 3, "supplier": "Totally Unknown Co" },
                { "id": 4 },
                "Umbrela Health"
            ],
            "choices": { "S1": "Acme Corporation", "S2": "Initech LLC", "S3": "Umbrella Health" },
            "_options": { "list": "invoices", "query_field": "supplier", "score_cutoff": 85, "limit": 1 }
        }));
        let inv = &r["invoices"];
        assert_eq!(inv[0]["fuzzy_match"]["best"]["key"], json!("S1"), "{r}");
        assert_eq!(inv[0]["id"], json!(1));
        assert_eq!(inv[1]["fuzzy_match"]["best"]["key"], json!("S2"), "{r}");
        assert_eq!(inv[2]["fuzzy_match"]["matched"], json!(false), "{r}");
        assert_eq!(inv[3]["fuzzy_match"]["reason"], json!("no query"));
        assert_eq!(inv[4]["best"]["key"], json!("S3"), "{r}");
        assert_eq!(r["fuzzy_summary"], json!({ "queries": 5, "matched": 3, "unmatched": 2, "choices": 3 }));
    }

    #[test]
    fn score_mode() {
        let r = go(json!({ "a": "John Smith", "b": "Smith, John", "_options": { "scorer": "token_sort_ratio" } }));
        assert_eq!(r["fuzzy_score"]["score"], json!(100.0), "{r}");
        let r = go(json!({ "a": "John Smith", "b": "Smith, John", "_options": { "scorer": "all" } }));
        assert_eq!(r["fuzzy_score"].as_object().unwrap().len(), ALL_SCORERS.len());
        assert_eq!(r["fuzzy_score"]["token_set_ratio"], json!(100.0));
        let r = go(json!({ "pairs": [{ "a": "Jon", "b": "John" }, 5], "_options": { "mode": "score", "list": "pairs", "scorer": "ratio" } }));
        assert!(close(r["pairs"][0]["fuzzy_score"]["score"].as_f64().unwrap(), 2.0 * 3.0 / 7.0 * 100.0), "{r}");
        assert_eq!(r["pairs"][1]["ok"], json!(false));
        // An empty (null) choices field, as a flow sends for an unmapped value, means score mode.
        let r = go(json!({ "a": "Acme", "b": "ACME Inc", "choices": null, "_options": { "scorer": "token_set_ratio" } }));
        assert_eq!(r["fuzzy_score"]["score"], json!(100.0), "{r}");
    }

    #[test]
    fn processor_none_keeps_case() {
        let r = go(json!({ "a": "ACME", "b": "acme", "_options": { "scorer": "ratio", "processor": "none" } }));
        assert_eq!(r["fuzzy_score"]["score"], json!(0.0), "{r}");
        let r = go(json!({ "a": "ACME", "b": "acme", "_options": { "scorer": "ratio" } }));
        assert_eq!(r["fuzzy_score"]["score"], json!(100.0), "{r}");
    }

    #[test]
    fn errors() {
        assert_eq!(go(json!({ "query": "x", "choices": "nope" }))["ok"], json!(false));
        assert_eq!(go(json!({ "query": "x", "choices": [{ "name": "x" }] }))["ok"], json!(false));
        assert_eq!(go(json!({ "query": "x", "choices": ["x"], "_options": { "scorer": "nope" } }))["ok"], json!(false));
        assert_eq!(go(json!({ "query": "x", "choices": ["x"], "_options": { "limit": -1 } }))["ok"], json!(false));
        assert_eq!(go(json!({ "nothing": 1 }))["ok"], json!(false));
        assert_eq!(go(json!("text"))["ok"], json!(false));
        assert_eq!(run(b"{bad")["ok"], json!(false));
        assert_eq!(scorer_from_name("fuzz.WRatio"), Some(Scorer::WRatio));
        assert_eq!(scorer_from_name("Levenshtein.normalized_similarity"), Some(Scorer::Levenshtein));
        assert_eq!(scorer_from_name("JaroWinkler"), Some(Scorer::JaroWinkler));
    }

    #[test]
    fn long_strings_bitparallel() {
        // More than 64 characters exercises the multi-word LCS.
        let a: String = "the quick brown fox jumps over the lazy dog ".repeat(4);
        let b: String = "the quick brown fax jumped over a lazy dog ".repeat(4);
        let ca: Vec<char> = a.chars().collect();
        let cb: Vec<char> = b.chars().collect();
        // Plain DP for comparison.
        let mut dp = vec![vec![0usize; cb.len() + 1]; ca.len() + 1];
        for i in 1..=ca.len() {
            for j in 1..=cb.len() {
                dp[i][j] = if ca[i - 1] == cb[j - 1] { dp[i - 1][j - 1] + 1 } else { dp[i - 1][j].max(dp[i][j - 1]) };
            }
        }
        assert_eq!(lcs_len(plain(&ca), plain(&cb)), dp[ca.len()][cb.len()]);
        assert_eq!(Pattern::new(&cb).lcs(&ca), dp[ca.len()][cb.len()]);
    }
}
