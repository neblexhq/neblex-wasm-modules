//! Neblex sandboxed module: check an AI answer against the texts it should be based on. Quotes,
//! amounts, percentages, numbers, dates, ids, links, e-mail addresses and names in the answer must
//! appear in the sources; each one is reported as supported, altered or unsupported, with the
//! passage that supports it, and the answer gets a verdict (pass, review, fail).
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the checks and options.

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
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(check_record).collect()),
        Ok(v) => check_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

const ALL_CHECKS: [&str; 9] = ["quotes", "amounts", "numbers", "dates", "ids", "phones", "links", "emails", "names"];

struct Options {
    answer: String,
    sources: String,
    text_field: String,
    id_field: String,
    checks: Vec<String>,
    ignore: Vec<String>,
    min_quote_words: usize,
    quote_threshold: f64,
    derived: bool,
}

fn options(v: &Value) -> Result<Options, String> {
    let s = |k: &str, d: &str| v.get(k).and_then(Value::as_str).unwrap_or(d).to_owned();
    let list = |k: &str| v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect::<Vec<_>>());
    let checks = list("checks").unwrap_or_else(|| ALL_CHECKS.iter().map(|c| c.to_string()).collect());
    for c in &checks {
        if !ALL_CHECKS.contains(&c.as_str()) {
            return Err(format!("unknown check \"{c}\" in _options.checks: use {}", ALL_CHECKS.join(", ")));
        }
    }
    Ok(Options {
        answer: s("answer_field", "answer"),
        sources: s("sources_field", "sources"),
        text_field: s("source_text_field", "text"),
        id_field: s("source_id_field", "id"),
        checks,
        ignore: list("ignore").unwrap_or_default().iter().map(|x| norm_str(x)).collect(),
        min_quote_words: v.get("min_quote_words").and_then(Value::as_u64).unwrap_or(4) as usize,
        quote_threshold: v.get("quote_threshold").and_then(Value::as_f64).unwrap_or(0.8),
        derived: v.get("derived").and_then(Value::as_bool).unwrap_or(true),
    })
}

/// Checks the answer in `answer` against the texts in `sources` (a string, a list of strings, or a
/// list of objects with `text` and `id`) and adds `claims`, counts, `score` and `verdict`.
/// Example: answer "Refunds take 5 business days" with a source saying "within 10 business days"
/// gives the claim 5 as unsupported, with "10 business days" as the closest passage, and verdict fail.
fn check_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = match options(&m.remove("_options").unwrap_or(Value::Null)) {
        Ok(o) => o,
        Err(e) => return fail(m, e),
    };
    let answer = match get_path(&m, &opt.answer) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) => String::new(),
        Some(_) => return fail(m, format!("\"{}\" must be text", opt.answer)),
        None => return fail(m, format!("no \"{}\" field: set _options.answer_field", opt.answer)),
    };
    let sources = match get_path(&m, &opt.sources) {
        Some(v) => match read_sources(v, &opt) {
            Ok(s) => s,
            Err(e) => return fail(m, e),
        },
        None => return fail(m, format!("no \"{}\" field: set _options.sources_field", opt.sources)),
    };
    let claims = check(&answer, &sources, &opt);
    let count = |st: &str| claims.iter().filter(|c| c.status == st).count();
    let (sup, der, alt, uns) = (count("supported"), count("derived"), count("altered"), count("unsupported"));
    let failing = claims.iter().any(|c| (c.status == "unsupported" && c.kind != "name") || (c.status == "altered" && c.kind == "quote"));
    let verdict = if failing {
        "fail"
    } else if alt + uns > 0 {
        "review"
    } else {
        "pass"
    };
    let n = claims.len();
    let score = if n == 0 { 1.0 } else { ((sup + der) as f64 / n as f64 * 1000.0).round() / 1000.0 };
    m.insert("claims".into(), Value::Array(claims.into_iter().map(Claim::to_json).collect()));
    m.insert("claim_count".into(), json!(n));
    m.insert("supported".into(), json!(sup + der));
    m.insert("altered".into(), json!(alt));
    m.insert("unsupported".into(), json!(uns));
    m.insert("score".into(), json!(score));
    m.insert("verdict".into(), json!(verdict));
    m.insert("ok".into(), json!(true));
    Value::Object(m)
}

fn fail(mut m: Map<String, Value>, e: String) -> Value {
    m.insert("ok".into(), json!(false));
    m.insert("error".into(), json!(e));
    Value::Object(m)
}

fn get_path<'a>(m: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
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

// ---------- sources ----------

struct Source {
    id: Value,
    text: Vec<char>,
    norm: String,
    norm_map: Vec<usize>, // byte of norm -> char of text
    words: Vec<(String, usize, usize)>, // normalized word, char start, char end
    nums: Vec<Num>,
    dates: Vec<Date>,
    digit_runs: Vec<(String, usize, usize)>, // phone numbers and long digit runs, digits only
}

fn read_sources(v: &Value, opt: &Options) -> Result<Vec<Source>, String> {
    let item = |x: &Value, i: usize| -> Option<(Value, String)> {
        match x {
            Value::String(s) => Some((json!(i), s.clone())),
            Value::Object(o) => {
                let t = [opt.text_field.as_str(), "text", "content", "chunk", "body", "passage"]
                    .iter()
                    .find_map(|k| o.get(*k).and_then(Value::as_str))?
                    .to_owned();
                let id = [opt.id_field.as_str(), "id", "source", "title", "url"].iter().find_map(|k| o.get(*k).cloned()).unwrap_or(json!(i));
                Some((id, t))
            }
            _ => None,
        }
    };
    let list: Vec<(Value, String)> = match v {
        Value::Array(a) => a.iter().enumerate().filter_map(|(i, x)| item(x, i)).collect(),
        Value::Null => Vec::new(),
        other => item(other, 0).into_iter().collect(),
    };
    Ok(list.into_iter().map(|(id, t)| index_source(id, &t)).collect())
}

fn index_source(id: Value, t: &str) -> Source {
    let text: Vec<char> = t.chars().collect();
    let (norm, norm_map) = normalize(&text);
    let words = words_of(&text);
    let nums = scan_numbers(&text, &vec![false; text.len()], true).into_iter().map(|(n, _, _)| n).collect();
    let dates = scan_dates(&text, &mut vec![false; text.len()]).into_iter().map(|(d, _, _)| d).collect();
    let mut digit_runs: Vec<(String, usize, usize)> = scan_phones(&text, &vec![false; text.len()]).into_iter().map(|(s, e)| (digits_only(&text[s..e]), s, e)).collect();
    let mut i = 0;
    while i < text.len() {
        if text[i].is_ascii_digit() {
            let s = i;
            while i < text.len() && text[i].is_ascii_digit() {
                i += 1;
            }
            if i - s >= 7 {
                digit_runs.push((text[s..i].iter().collect(), s, i));
            }
        } else {
            i += 1;
        }
    }
    Source { id, text, norm, norm_map, words, nums, dates, digit_runs }
}

/// Lower case, straight quotes, plain hyphens, one space for any whitespace; with a map from each
/// byte of the result back to the character it came from.
fn normalize(chars: &[char]) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(chars.len());
    let mut map = Vec::with_capacity(chars.len());
    let mut space = false;
    for (i, &c) in chars.iter().enumerate() {
        let c = fold(c);
        if c.is_whitespace() {
            if space || out.is_empty() {
                continue;
            }
            space = true;
            out.push(' ');
            map.push(i);
            continue;
        }
        space = false;
        for l in c.to_lowercase() {
            let mut buf = [0u8; 4];
            let n = l.encode_utf8(&mut buf).len();
            out.push(l);
            for _ in 0..n {
                map.push(i);
            }
        }
    }
    (out, map)
}

fn fold(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201B}' | '\u{2032}' | '`' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{00AB}' | '\u{00BB}' | '\u{2033}' => '"',
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
        '\u{00A0}' | '\u{202F}' | '\u{2009}' => ' ',
        _ => c,
    }
}

fn norm_str(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    normalize(&c).0.trim().to_owned()
}

fn words_of(chars: &[char]) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_alphanumeric() {
            let s = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || (matches!(fold(chars[i]), '\'' | '-') && i + 1 < chars.len() && chars[i + 1].is_alphanumeric())) {
                i += 1;
            }
            let w: String = chars[s..i].iter().map(|&c| fold(c)).collect::<String>().to_lowercase();
            out.push((w, s, i));
        } else {
            i += 1;
        }
    }
    out
}

/// Finds `needle` (already normalized) in a source as a whole phrase; returns the char span.
fn find_phrase(src: &Source, needle: &str) -> Option<(usize, usize)> {
    if needle.is_empty() {
        return None;
    }
    let bytes = src.norm.as_bytes();
    let mut from = 0;
    while let Some(p) = src.norm[from..].find(needle) {
        let s = from + p;
        let e = s + needle.len();
        let before_ok = s == 0 || !src.norm[..s].chars().last().map(|c| c.is_alphanumeric()).unwrap_or(false);
        let after_ok = e >= bytes.len() || !src.norm[e..].chars().next().map(|c| c.is_alphanumeric()).unwrap_or(false);
        let first_ok = !needle.chars().next().map(|c| c.is_alphanumeric()).unwrap_or(false) || before_ok;
        let last_ok = !needle.chars().last().map(|c| c.is_alphanumeric()).unwrap_or(false) || after_ok;
        if first_ok && last_ok {
            return Some((src.norm_map[s], src.norm_map[e - 1] + 1));
        }
        from = s + needle.chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn excerpt(src: &Source, s: usize, e: usize) -> String {
    let t = &src.text;
    let mut a = s.saturating_sub(60);
    let mut b = (e + 60).min(t.len());
    if a > 0 {
        while a < s && !t[a - 1].is_whitespace() {
            a += 1;
        }
    }
    if b < t.len() {
        while b > e && !t[b].is_whitespace() {
            b -= 1;
        }
    }
    let mut out: String = t[a..b].iter().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    if a > 0 {
        out.insert_str(0, "...");
    }
    if b < t.len() {
        out.push_str("...");
    }
    out
}

// ---------- claims ----------

struct Claim {
    kind: &'static str,
    text: String,
    start: usize,
    end: usize,
    status: &'static str,
    source: Option<Value>,
    excerpt: Option<String>,
    similarity: Option<f64>,
    note: Option<String>,
}

impl Claim {
    fn new(kind: &'static str, chars: &[char], s: usize, e: usize) -> Claim {
        Claim { kind, text: chars[s..e].iter().collect(), start: s, end: e, status: "unsupported", source: None, excerpt: None, similarity: None, note: None }
    }
    fn found(&mut self, status: &'static str, src: &Source, s: usize, e: usize) {
        self.status = status;
        self.source = Some(src.id.clone());
        self.excerpt = Some(excerpt(src, s, e));
    }
    fn to_json(self) -> Value {
        let mut m = Map::new();
        m.insert("type".into(), json!(self.kind));
        m.insert("text".into(), json!(self.text));
        m.insert("start".into(), json!(self.start));
        m.insert("end".into(), json!(self.end));
        m.insert("status".into(), json!(self.status));
        if let Some(s) = self.source {
            m.insert("source".into(), s);
        }
        if let Some(x) = self.excerpt {
            m.insert("excerpt".into(), json!(x));
        }
        if let Some(x) = self.similarity {
            m.insert("similarity".into(), json!((x * 1000.0).round() / 1000.0));
        }
        if let Some(x) = self.note {
            m.insert("note".into(), json!(x));
        }
        Value::Object(m)
    }
}

fn check(answer: &str, sources: &[Source], opt: &Options) -> Vec<Claim> {
    let a: Vec<char> = answer.chars().collect();
    let mut taken = vec![false; a.len()];
    let on = |c: &str| opt.checks.iter().any(|x| x == c);
    let mut claims: Vec<Claim> = Vec::new();
    let take = |taken: &mut Vec<bool>, s: usize, e: usize| taken[s..e].iter_mut().for_each(|t| *t = true);

    // quotes first, so numbers and names inside a quote are checked as part of it
    for (s, e) in scan_quotes(&a, opt.min_quote_words) {
        take(&mut taken, s, e);
        if on("quotes") {
            let mut c = Claim::new("quote", &a, s, e);
            check_quote(&mut c, sources, opt);
            claims.push(c);
        }
    }
    for (kind, s, e) in scan_links(&a, &taken) {
        take(&mut taken, s, e);
        if (kind == "link" && on("links")) || (kind == "email" && on("emails")) {
            let mut c = Claim::new(kind, &a, s, e);
            check_link(&mut c, sources);
            claims.push(c);
        }
    }
    for (d, s, e) in scan_dates(&a, &mut taken.clone()) {
        if taken[s..e].iter().any(|t| *t) {
            continue;
        }
        take(&mut taken, s, e);
        if on("dates") {
            let mut c = Claim::new("date", &a, s, e);
            check_date(&mut c, &d, sources);
            claims.push(c);
        }
    }
    for (s, e) in scan_phones(&a, &taken) {
        take(&mut taken, s, e);
        if on("phones") {
            let mut c = Claim::new("phone", &a, s, e);
            let d = digits_only(&a[s..e]);
            for src in sources {
                // the same digits, or the end of a longer number (555-0142 in +1 907 555 0142)
                if let Some((_, x, y)) = src.digit_runs.iter().find(|r| r.0 == d || (d.len() >= 7 && r.0.ends_with(&d))) {
                    c.found("supported", src, *x, *y);
                    break;
                }
            }
            claims.push(c);
        }
    }
    for (s, e) in scan_ids(&a, &taken) {
        take(&mut taken, s, e);
        if on("ids") {
            let mut c = Claim::new("id", &a, s, e);
            let needle = norm_str(c.text.trim_start_matches('#'));
            for src in sources {
                if let Some((x, y)) = find_phrase(src, &needle) {
                    c.found("supported", src, x, y);
                    break;
                }
            }
            claims.push(c);
        }
    }
    for (n, s, e) in scan_numbers(&a, &taken, false) {
        take(&mut taken, s, e);
        let kind = if n.currency.is_some() { "amount" } else if n.percent { "percent" } else { "number" };
        if (kind == "number" && !on("numbers")) || (kind != "number" && !on("amounts")) {
            continue;
        }
        let mut c = Claim::new(kind, &a, s, e);
        check_number(&mut c, &n, sources, opt);
        claims.push(c);
    }
    if on("names") {
        for (s, e, alt) in scan_names(&a, &taken) {
            let mut c = Claim::new("name", &a, s, e);
            check_name(&mut c, sources);
            if c.status != "supported" {
                if let Some(s2) = alt {
                    c = Claim::new("name", &a, s2, e);
                    check_name(&mut c, sources);
                }
            }
            claims.push(c);
        }
    }
    claims.retain(|c| !opt.ignore.contains(&norm_str(&c.text)));
    claims.sort_by_key(|c| c.start);
    claims
}

// ---------- quotes ----------

fn scan_quotes(a: &[char], min_words: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < a.len() {
        let close = match a[i] {
            '"' => Some('"'),
            '\u{201C}' => Some('\u{201D}'),
            '\u{201E}' => Some('\u{201C}'),
            '\u{00AB}' => Some('\u{00BB}'),
            '\u{2018}' if i == 0 || !a[i - 1].is_alphanumeric() => Some('\u{2019}'),
            _ => None,
        };
        if let Some(cl) = close {
            // the closing mark: for ’ it must not be an apostrophe inside a word
            let mut j = i + 1;
            let mut end = None;
            while j < a.len() && j - i < 2000 {
                if a[j] == cl && !(cl == '\u{2019}' && j + 1 < a.len() && a[j + 1].is_alphanumeric()) {
                    end = Some(j);
                    break;
                }
                if a[j] == '\n' && j + 1 < a.len() && a[j + 1] == '\n' {
                    break;
                }
                j += 1;
            }
            if let Some(j) = end {
                let inner: String = a[i + 1..j].iter().collect();
                if inner.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count() >= min_words {
                    out.push((i + 1, j));
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn tokens(s: &str) -> Vec<String> {
    let c: Vec<char> = s.chars().collect();
    words_of(&c).into_iter().map(|w| w.0).collect()
}

fn check_quote(c: &mut Claim, sources: &[Source], opt: &Options) {
    let q = tokens(&c.text);
    if q.is_empty() {
        return;
    }
    // exact: the same words in the same order
    let needle = q.join(" ");
    let mut best: Option<(f64, usize, usize, usize)> = None; // sim, source, start word, end word
    for (si, src) in sources.iter().enumerate() {
        let w = &src.words;
        let n = q.len();
        if w.len() >= n {
            for i in 0..=w.len() - n {
                if w[i].0 == q[0] && (0..n).all(|k| w[i + k].0 == q[k]) {
                    let (s, e) = (w[i].1, w[i + n - 1].2);
                    c.found("supported", src, s, e);
                    c.similarity = Some(1.0);
                    return;
                }
            }
        }
        // near: the window of the same length (plus or minus a few words) with the fewest edits
        let starts: Vec<usize> = (0..w.len()).filter(|&i| q.iter().take(4).any(|t| *t == w[i].0)).collect();
        for &i0 in &starts {
            for back in 0..4usize.min(i0 + 1) {
                let i = i0 - back;
                for len in [n.saturating_sub(2).max(1), n, n + 2] {
                    if i + len > w.len() {
                        continue;
                    }
                    let win: Vec<&str> = w[i..i + len].iter().map(|x| x.0.as_str()).collect();
                    let d = edit_distance(&q, &win);
                    let sim = 1.0 - d as f64 / n.max(len) as f64;
                    if best.map(|b| sim > b.0).unwrap_or(true) {
                        best = Some((sim, si, i, i + len));
                    }
                }
            }
        }
        let _ = &needle;
    }
    if let Some((sim, si, i, j)) = best {
        let src = &sources[si];
        if sim >= opt.quote_threshold {
            c.found("altered", src, src.words[i].1, src.words[j - 1].2);
            c.note = Some("the source words it differently".into());
        } else if sim >= 0.5 {
            c.source = Some(src.id.clone());
            c.excerpt = Some(excerpt(src, src.words[i].1, src.words[j - 1].2));
            c.note = Some("not in the sources; the closest passage is given".into());
        }
        c.similarity = Some(sim.max(0.0));
    }
}

fn edit_distance(a: &[String], b: &[&str]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

// ---------- links and e-mail addresses ----------

fn scan_links(a: &[char], taken: &[bool]) -> Vec<(&'static str, usize, usize)> {
    let mut out = Vec::new();
    let s: String = a.iter().collect::<String>().to_lowercase();
    let lc: Vec<char> = s.chars().collect();
    let starts_with = |i: usize, p: &str| p.chars().enumerate().all(|(k, ch)| lc.get(i + k) == Some(&ch));
    let stop = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ')' | ']' | '}' | '`' | '\u{201D}' | '\u{2019}');
    let mut i = 0;
    while i < a.len() {
        if taken[i] {
            i += 1;
            continue;
        }
        let boundary = i == 0 || !a[i - 1].is_alphanumeric();
        if boundary && (starts_with(i, "http://") || starts_with(i, "https://") || starts_with(i, "www.")) {
            let mut j = i;
            while j < a.len() && !stop(a[j]) {
                j += 1;
            }
            while j > i && matches!(a[j - 1], '.' | ',' | ';' | ':' | '!' | '?') {
                j -= 1;
            }
            out.push(("link", i, j));
            i = j;
            continue;
        }
        if a[i] == '@' && i > 0 && a[i - 1].is_alphanumeric() {
            let mut s0 = i;
            while s0 > 0 && (a[s0 - 1].is_alphanumeric() || matches!(a[s0 - 1], '.' | '_' | '-' | '+')) {
                s0 -= 1;
            }
            let mut j = i + 1;
            while j < a.len() && (a[j].is_alphanumeric() || matches!(a[j], '.' | '-')) {
                j += 1;
            }
            while j > i && a[j - 1] == '.' {
                j -= 1;
            }
            let domain: String = a[i + 1..j].iter().collect();
            if domain.contains('.') && !taken[s0] {
                out.retain(|(_, x, y)| !(*x >= s0 && *y <= j));
                out.push(("email", s0, j));
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn check_link(c: &mut Claim, sources: &[Source]) {
    let t = c.text.to_lowercase();
    let t = t.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.").trim_end_matches('/');
    let needle = norm_str(t);
    for src in sources {
        if let Some(p) = src.norm.find(&needle) {
            let s = src.norm_map[p];
            c.found("supported", src, s, s + needle.chars().count());
            return;
        }
    }
    if c.kind == "link" {
        // the site is in the sources but not this page
        let host = needle.split('/').next().unwrap_or("").to_owned();
        if needle.contains('/') && sources.iter().any(|s| s.norm.contains(&host)) {
            c.note = Some(format!("{host} is in the sources, but not this address"));
        }
    }
}

// ---------- dates ----------

#[derive(Clone, Copy, PartialEq, Debug)]
struct Ymd {
    y: Option<i32>,
    m: u32,
    d: Option<u32>,
}

#[derive(Clone, Debug)]
struct Date {
    alts: Vec<Ymd>, // a numeric date like 03/04/2026 can be read two ways
}

const MONTHS: [(&str, u32); 24] = [
    ("january", 1), ("february", 2), ("march", 3), ("april", 4), ("may", 5), ("june", 6), ("july", 7), ("august", 8),
    ("september", 9), ("october", 10), ("november", 11), ("december", 12),
    ("jan", 1), ("feb", 2), ("mar", 3), ("apr", 4), ("jun", 6), ("jul", 7), ("aug", 8), ("sep", 9), ("sept", 9), ("oct", 10), ("nov", 11), ("dec", 12),
];

fn month_at(a: &[char], i: usize) -> Option<(u32, usize)> {
    if i > 0 && a[i - 1].is_alphabetic() {
        return None;
    }
    let mut j = i;
    while j < a.len() && a[j].is_ascii_alphabetic() {
        j += 1;
    }
    if j == i {
        return None;
    }
    let w: String = a[i..j].iter().collect::<String>().to_ascii_lowercase();
    let m = MONTHS.iter().find(|(n, _)| *n == w)?.1;
    if j < a.len() && a[j] == '.' && w.len() <= 4 {
        j += 1;
    }
    Some((m, j))
}

fn digits_at(a: &[char], i: usize, max: usize) -> Option<(u32, usize, usize)> {
    let mut j = i;
    while j < a.len() && a[j].is_ascii_digit() && j - i < max {
        j += 1;
    }
    if j == i || (j < a.len() && a[j].is_ascii_digit()) {
        return None;
    }
    let v: u32 = a[i..j].iter().collect::<String>().parse().ok()?;
    Some((v, j, j - i))
}

fn skip(a: &[char], mut i: usize, set: &str) -> usize {
    while i < a.len() && set.contains(a[i]) {
        i += 1;
    }
    i
}

fn ordinal(a: &[char], i: usize) -> usize {
    if i + 1 < a.len() {
        let s: String = a[i..i + 2].iter().collect::<String>().to_ascii_lowercase();
        if matches!(s.as_str(), "st" | "nd" | "rd" | "th") && !(i + 2 < a.len() && a[i + 2].is_alphanumeric()) {
            return i + 2;
        }
    }
    i
}

fn year(v: u32, len: usize) -> Option<i32> {
    match len {
        4 if (1900..=2100).contains(&v) => Some(v as i32),
        2 => Some(2000 + v as i32),
        _ => None,
    }
}

fn valid(y: Option<i32>, m: u32, d: Option<u32>) -> bool {
    (1..=12).contains(&m) && d.map(|d| (1..=31).contains(&d)).unwrap_or(true) && y.map(|y| (1900..=2100).contains(&y)).unwrap_or(true)
}

fn date_at(a: &[char], i: usize) -> Option<(Date, usize)> {
    if i > 0 && a[i - 1].is_alphanumeric() {
        return None;
    }
    if a[i].is_ascii_digit() {
        let (v1, j1, l1) = digits_at(a, i, 4)?;
        // ISO 2026-12-07 or 2026/12/07
        if l1 == 4 && j1 < a.len() && matches!(a[j1], '-' | '/') {
            let (m, j2, _) = digits_at(a, j1 + 1, 2)?;
            if j2 < a.len() && a[j2] == a[j1] {
                let (d, j3, _) = digits_at(a, j2 + 1, 2)?;
                let y = Some(v1 as i32);
                if valid(y, m, Some(d)) {
                    return Some((Date { alts: vec![Ymd { y, m, d: Some(d) }] }, j3));
                }
            }
            return None;
        }
        // 12/07/2026, 07.12.2026
        if l1 <= 2 && j1 < a.len() && matches!(a[j1], '/' | '.' | '-') {
            let sep = a[j1];
            if let Some((v2, j2, _)) = digits_at(a, j1 + 1, 2) {
                if j2 < a.len() && a[j2] == sep {
                    if let Some((v3, j3, l3)) = digits_at(a, j2 + 1, 4) {
                        let y = year(v3, l3)?;
                        let mut alts = Vec::new();
                        if valid(Some(y), v1, Some(v2)) {
                            alts.push(Ymd { y: Some(y), m: v1, d: Some(v2) });
                        }
                        if valid(Some(y), v2, Some(v1)) && v1 != v2 {
                            alts.push(Ymd { y: Some(y), m: v2, d: Some(v1) });
                        }
                        if !alts.is_empty() {
                            return Some((Date { alts }, j3));
                        }
                    }
                }
            }
        }
        // 7 December 2026, 7th of Dec
        if l1 <= 2 {
            let mut j = ordinal(a, j1);
            j = skip(a, j, " ");
            let lw: String = a[j..(j + 3).min(a.len())].iter().collect::<String>().to_ascii_lowercase();
            if lw == "of " {
                j += 3;
            }
            if let Some((m, j2)) = month_at(a, j) {
                let (y, end) = year_after(a, j2);
                if valid(y, m, Some(v1)) {
                    return Some((Date { alts: vec![Ymd { y, m, d: Some(v1) }] }, end));
                }
            }
        }
        return None;
    }
    // December 7, 2026 / Dec 7 / December 2026
    let (m, j) = month_at(a, i)?;
    let j2 = skip(a, j, " ");
    if j2 == j {
        return None;
    }
    let (v, j3, l) = digits_at(a, j2, 4)?;
    if l == 4 {
        let y = year(v, 4)?;
        return Some((Date { alts: vec![Ymd { y: Some(y), m, d: None }] }, j3));
    }
    let j4 = ordinal(a, j3);
    let (y, end) = year_after(a, j4);
    if valid(y, m, Some(v)) {
        return Some((Date { alts: vec![Ymd { y, m, d: Some(v) }] }, end));
    }
    None
}

fn year_after(a: &[char], j: usize) -> (Option<i32>, usize) {
    let k = skip(a, j, ",");
    let k2 = skip(a, k, " ");
    if k2 > j {
        if let Some((v, e, 4)) = digits_at(a, k2, 4) {
            if let Some(y) = year(v, 4) {
                return (Some(y), e);
            }
        }
    }
    (None, j)
}

fn scan_dates(a: &[char], taken: &mut Vec<bool>) -> Vec<(Date, usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < a.len() {
        if !taken[i] {
            if let Some((d, e)) = date_at(a, i) {
                out.push((d, i, e));
                i = e;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn same_date(x: &Ymd, s: &Ymd) -> bool {
    x.m == s.m && (x.y.is_none() || s.y.is_none() || x.y == s.y) && (x.d.is_none() || x.d == s.d)
}

fn check_date(c: &mut Claim, d: &Date, sources: &[Source]) {
    // the same day and month with a different year in the sources: the year is wrong
    let has_year = d.alts.iter().all(|x| x.y.is_some());
    if has_year {
        let exact = sources.iter().any(|src| src.dates.iter().any(|sd| d.alts.iter().any(|x| sd.alts.iter().any(|s| s.y.is_some() && same_date(x, s)))));
        if !exact {
            for src in sources {
                let mut t = vec![false; src.text.len()];
                for (sd, s, e) in scan_dates(&src.text, &mut t) {
                    if d.alts.iter().any(|x| sd.alts.iter().any(|y| y.y.is_some() && y.y != x.y && y.m == x.m && y.d == x.d)) {
                        c.source = Some(src.id.clone());
                        c.excerpt = Some(excerpt(src, s, e));
                        c.note = Some("the sources have this day in another year".into());
                        return;
                    }
                }
            }
        }
    }
    for src in sources {
        if src.dates.iter().any(|sd| d.alts.iter().any(|x| sd.alts.iter().any(|s| same_date(x, s)))) {
            // point the excerpt at the first matching date in the text
            let mut t = vec![false; src.text.len()];
            for (sd, s, e) in scan_dates(&src.text, &mut t) {
                if d.alts.iter().any(|x| sd.alts.iter().any(|y| same_date(x, y))) {
                    c.found("supported", src, s, e);
                    return;
                }
            }
        }
    }
}

// ---------- phone numbers ----------

fn digits_only(c: &[char]) -> String {
    c.iter().filter(|c| c.is_ascii_digit()).collect()
}

/// Phone numbers: digit groups joined by spaces, hyphens, dots or brackets, 7 to 15 digits in all,
/// with at least one separator (+1 907-555-0142, (415) 555 2671, 555-0142, 07400 123456).
fn scan_phones(a: &[char], taken: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < a.len() {
        let starts = (a[i] == '+' || a[i] == '(' || a[i].is_ascii_digit()) && (i == 0 || !(a[i - 1].is_alphanumeric() || matches!(a[i - 1], '.' | ',' | '$' | '-' | '/')));
        if taken[i] || !starts {
            i += 1;
            continue;
        }
        let s = i;
        let mut j = i;
        let (mut digits, mut groups, mut seps) = (0, 0, 0);
        let mut last_digit_end = i;
        while j < a.len() && !taken[j] {
            let c = a[j];
            if c.is_ascii_digit() {
                let g = j;
                while j < a.len() && a[j].is_ascii_digit() {
                    j += 1;
                }
                digits += j - g;
                groups += 1;
                last_digit_end = j;
                continue;
            }
            let sep = matches!(c, ' ' | '-' | '.' | '(' | ')') || (c == '+' && j == s);
            if sep && j + 1 < a.len() && (a[j + 1].is_ascii_digit() || a[j + 1] == '(' || (c == ')' && a[j + 1] == ' ')) {
                if c != '+' {
                    seps += 1;
                }
                j += 1;
                continue;
            }
            break;
        }
        let e = last_digit_end;
        let text: String = a[s..e].iter().collect();
        let looks_like_amount = text.contains('.') && groups == 2; // 1234.56
        let has_letters_after = e < a.len() && a[e].is_alphabetic();
        if (7..=15).contains(&digits) && groups >= 2 && seps >= 1 && !looks_like_amount && !has_letters_after && !text.contains(". ") {
            out.push((s, e));
            i = e;
        } else {
            i = j.max(i + 1);
        }
    }
    out
}

// ---------- ids ----------

/// Order numbers, ticket ids, SKUs: a word with letters and at least two digits, such as
/// SO-4411, INV-2026-0042 or PO12345, or # followed by digits.
fn scan_ids(a: &[char], taken: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    let part = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '/' | '#');
    while i < a.len() {
        if taken[i] || !(a[i].is_alphanumeric() || a[i] == '#') || (i > 0 && part(a[i - 1])) {
            i += 1;
            continue;
        }
        let s = i;
        while i < a.len() && (part(a[i]) || (a[i] == '.' && i + 1 < a.len() && a[i + 1].is_alphanumeric() && a[s].is_ascii_alphabetic())) && !taken[i] {
            i += 1;
        }
        while i > s && matches!(a[i - 1], '-' | '_' | '/' | '.') {
            i -= 1;
        }
        let w: String = a[s..i].iter().collect();
        let digits = w.chars().filter(|c| c.is_ascii_digit()).count();
        let letters = w.chars().filter(|c| c.is_alphabetic()).count();
        let first_alpha = w.chars().next().map(|c| c.is_alphabetic()).unwrap_or(false);
        let hash = w.starts_with('#') && digits >= 3 && letters == 0;
        // letters first (SO-4411, PO12345, A1B2C3) or digits joined to letters by a hyphen (2026-INV-7);
        // not a number with a unit (10kg, 5pm, 3rd) or a quarter/version (Q3, v2)
        let unit_like = !first_alpha && !w.contains('-');
        // versions (v2.4.1, V3) aren't ids
        let version = w.len() > 1 && matches!(&w[..1], "v" | "V") && w[1..].chars().all(|c| c.is_ascii_digit() || c == '.');
        if version {
            if i == s {
                i += 1;
            }
            continue;
        }
        if hash || (digits >= 2 && letters >= 1 && w.chars().count() >= 4 && !unit_like) {
            out.push((s, i));
        }
        if i == s {
            i += 1;
        }
    }
    out
}

// ---------- numbers ----------

#[derive(Clone, Debug)]
struct Num {
    value: f64,
    sig: u32,            // significant digits as written (for rounding)
    scaled: bool,        // 1.2 million, 3.4k
    approx: bool,        // about, around, roughly...
    percent: bool,
    currency: Option<String>,
    unit: Option<String>, // the word after the number: days, users, orders
    digits: Option<String>, // whole numbers as written, compared digit by digit (long ids lose precision as floats)
}

const SCALES: [(&str, f64); 10] = [
    ("thousand", 1e3), ("million", 1e6), ("billion", 1e9), ("trillion", 1e12), ("k", 1e3), ("m", 1e6), ("mn", 1e6), ("mm", 1e6), ("bn", 1e9), ("b", 1e9),
];
const CURRENCY_WORDS: [(&str, &str); 22] = [
    ("usd", "USD"), ("us$", "USD"), ("dollars", "USD"), ("dollar", "USD"), ("eur", "EUR"), ("euros", "EUR"), ("euro", "EUR"), ("gbp", "GBP"),
    ("pounds", "GBP"), ("cad", "CAD"), ("aud", "AUD"), ("chf", "CHF"), ("jpy", "JPY"), ("yen", "JPY"), ("inr", "INR"), ("rupees", "INR"),
    ("mxn", "MXN"), ("brl", "BRL"), ("sek", "SEK"), ("nok", "NOK"), ("dkk", "DKK"), ("cny", "CNY"),
];
const APPROX: &[&str] = &["about", "around", "approximately", "approx", "roughly", "nearly", "almost", "over", "under", "some", "circa", "~", "more than", "less than"];
const NUMBER_WORDS: [(&str, f64); 28] = [
    ("zero", 0.0), ("one", 1.0), ("two", 2.0), ("three", 3.0), ("four", 4.0), ("five", 5.0), ("six", 6.0), ("seven", 7.0), ("eight", 8.0), ("nine", 9.0),
    ("ten", 10.0), ("eleven", 11.0), ("twelve", 12.0), ("thirteen", 13.0), ("fourteen", 14.0), ("fifteen", 15.0), ("sixteen", 16.0), ("seventeen", 17.0),
    ("eighteen", 18.0), ("nineteen", 19.0), ("twenty", 20.0), ("thirty", 30.0), ("forty", 40.0), ("fifty", 50.0), ("sixty", 60.0), ("seventy", 70.0),
    ("eighty", 80.0), ("ninety", 90.0),
];

fn word_at(a: &[char], i: usize) -> Option<(String, usize)> {
    if i >= a.len() || !a[i].is_alphabetic() {
        return None;
    }
    let mut j = i;
    while j < a.len() && (a[j].is_alphabetic() || (a[j] == '$' && j > i)) {
        j += 1;
    }
    Some((a[i..j].iter().collect::<String>().to_lowercase(), j))
}

/// The word before position i (skipping spaces), lower case.
fn word_before(a: &[char], i: usize) -> String {
    let mut j = i;
    while j > 0 && a[j - 1] == ' ' {
        j -= 1;
    }
    let e = j;
    while j > 0 && (a[j - 1].is_alphabetic() || a[j - 1] == '~') {
        j -= 1;
    }
    a[j..e].iter().collect::<String>().to_lowercase()
}

fn line_start_before(a: &[char], i: usize) -> bool {
    let mut j = i;
    while j > 0 && matches!(a[j - 1], ' ' | '\t' | '-' | '*' | '>') {
        j -= 1;
    }
    j == 0 || a[j - 1] == '\n'
}

/// Numbers with their currency, percent sign, scale word and the word that follows. In sources
/// (`source`), number words (one to ninety) count too; in answers from two up, as "one" is rarely a count.
fn scan_numbers(a: &[char], taken: &[bool], source: bool) -> Vec<(Num, usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < a.len() {
        if taken[i] {
            i += 1;
            continue;
        }
        let c = a[i];
        // number words
        if c.is_alphabetic() && (i == 0 || !a[i - 1].is_alphanumeric()) {
            if let Some((w, j)) = word_at(a, i) {
                if let Some((_, v)) = NUMBER_WORDS.iter().find(|(n, _)| *n == w) {
                    if source || *v >= 2.0 {
                        let unit = next_word(a, j);
                        let approx = APPROX.contains(&word_before(a, i).as_str());
                        out.push((Num { value: *v, sig: 0, scaled: false, approx, percent: false, currency: None, unit, digits: Some(format!("{}", *v as i64)) }, i, j));
                    }
                }
                i = j;
                continue;
            }
        }
        if !c.is_ascii_digit() || (i > 0 && (a[i - 1].is_alphanumeric() || a[i - 1] == '_')) || (i > 0 && a[i - 1] == '.' && i > 1 && a[i - 2].is_ascii_digit()) {
            i += 1;
            continue;
        }
        let s = i;
        let mut j = i;
        let mut raw = String::new();
        while j < a.len() {
            let ch = a[j];
            if ch.is_ascii_digit() {
                raw.push(ch);
                j += 1;
            } else if matches!(ch, ',' | '.' | '\'' | '\u{202F}' | '\u{00A0}') && j + 1 < a.len() && a[j + 1].is_ascii_digit() {
                raw.push(if matches!(ch, '\'' | '\u{202F}' | '\u{00A0}') { ',' } else { ch });
                j += 1;
            } else {
                break;
            }
        }
        // times (14:30) and versions or addresses (1.2.3, 10.0.0.1): not numbers to check
        if j < a.len() && a[j] == ':' && j + 1 < a.len() && a[j + 1].is_ascii_digit() {
            while j < a.len() && (a[j].is_ascii_digit() || a[j] == ':') {
                j += 1;
            }
            i = j;
            continue;
        }
        let dots = raw.matches('.').count();
        let commas = raw.matches(',').count();
        let thousands_dots = dots >= 2 && raw.split('.').skip(1).all(|g| g.len() == 3);
        if dots >= 2 && !thousands_dots {
            i = j;
            continue;
        }
        // list markers ("1. ", "2) ") and citations ("[3]")
        if !source && j < a.len() && matches!(a[j], '.' | ')') && (j + 1 >= a.len() || a[j + 1] == ' ') && line_start_before(a, s) && raw.len() <= 2 {
            i = j + 1;
            continue;
        }
        if s > 0 && a[s - 1] == '[' && j < a.len() && a[j] == ']' {
            i = j + 1;
            continue;
        }
        let Some((value, sig)) = parse_number(&raw, dots, commas, thousands_dots) else {
            i = j;
            continue;
        };
        let whole = parse_whole(&raw, dots, commas, thousands_dots);
        let mut n = Num { value, sig, scaled: false, approx: false, percent: false, currency: None, unit: None, digits: whole };
        // negative
        let mut start = s;
        if s > 0 && matches!(a[s - 1], '-' | '\u{2212}') && (s == 1 || !a[s - 2].is_alphanumeric()) {
            n.value = -n.value;
            n.digits = n.digits.map(|d| format!("-{d}"));
            start = s - 1;
        }
        // currency before: $ € £ ¥ or a code
        let mut k = start;
        let mut sp = k;
        while sp > 0 && a[sp - 1] == ' ' {
            sp -= 1;
        }
        if sp > 0 && matches!(a[sp - 1], '$' | '\u{20AC}' | '\u{00A3}' | '\u{00A5}' | '\u{20B9}') {
            n.currency = Some(symbol_currency(a[sp - 1]).into());
            k = sp - 1;
            if k >= 2 && a[k - 2..k].iter().collect::<String>().to_ascii_uppercase() == "US" {
                k -= 2;
            }
        } else {
            let w = word_before(a, start);
            if let Some((_, code)) = CURRENCY_WORDS.iter().find(|(n, _)| *n == w && n.len() == 3) {
                n.currency = Some((*code).into());
                k = sp - w.chars().count();
            }
        }
        let approx_w = word_before(a, k);
        let before2 = {
            let p = k.saturating_sub(approx_w.chars().count()).saturating_sub(1);
            format!("{} {}", word_before(a, p), approx_w)
        };
        n.approx = APPROX.contains(&approx_w.as_str()) || APPROX.contains(&before2.trim()) || (k > 0 && a[k - 1] == '~');
        // directly attached: 3.4k, 12M, 5%, 3rd, 10kg
        let mut e = j;
        if e < a.len() && a[e] == '%' {
            n.percent = true;
            e += 1;
        } else if let Some((w, we)) = word_at(a, e) {
            if let Some((_, f)) = SCALES.iter().find(|(s, _)| *s == w) {
                n.value *= f;
                n.scaled = true;
                n.digits = None;
                e = we;
            } else if matches!(w.as_str(), "st" | "nd" | "rd" | "th") {
                e = we;
            } else {
                n.unit = Some(w);
                e = we;
            }
        }
        // after a space: scale word, percent, currency
        if !n.scaled && !n.percent && n.unit.is_none() {
            let e2 = skip(a, e, " ");
            if e2 < a.len() && a[e2] == '%' {
                n.percent = true;
                e = e2 + 1;
            } else if let Some((w, we)) = word_at(a, e2) {
                if let Some((_, f)) = SCALES.iter().find(|(s, _)| *s == w && s.len() > 2) {
                    n.value *= f;
                    n.scaled = true;
                    n.digits = None;
                    e = we;
                } else if w == "percent" || w == "pct" {
                    n.percent = true;
                    e = we;
                } else if w == "per" && word_at(a, skip(a, we, " ")).map(|x| x.0 == "cent").unwrap_or(false) {
                    n.percent = true;
                    e = word_at(a, skip(a, we, " ")).unwrap().1;
                }
            }
        }
        if n.currency.is_none() {
            let e2 = skip(a, e, " ");
            if e2 < a.len() && matches!(a[e2], '\u{20AC}' | '\u{00A3}' | '$') {
                n.currency = Some(symbol_currency(a[e2]).into());
                e = e2 + 1;
            } else if let Some((w, we)) = word_at(a, e2) {
                if let Some((_, code)) = CURRENCY_WORDS.iter().find(|(n, _)| *n == w) {
                    n.currency = Some((*code).into());
                    e = we;
                }
            }
        }
        if n.unit.is_none() {
            n.unit = next_word(a, e);
        }
        out.push((n, k.min(start), e));
        i = e.max(j);
    }
    out
}

fn symbol_currency(c: char) -> &'static str {
    match c {
        '$' => "USD",
        '\u{20AC}' => "EUR",
        '\u{00A3}' => "GBP",
        '\u{00A5}' => "JPY",
        _ => "INR",
    }
}

fn next_word(a: &[char], e: usize) -> Option<String> {
    let e2 = skip(a, e, " -");
    let (w, _) = word_at(a, e2)?;
    // days ~ day: one plural s comes off for comparing (business keeps its s)
    let w = if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") { w[..w.len() - 1].to_owned() } else { w };
    if w.is_empty() || matches!(w.as_str(), "and" | "or" | "to" | "the" | "a" | "of" | "in" | "on" | "for" | "per") {
        None
    } else {
        Some(w)
    }
}

/// Reads "1,234.50", "1.234,50", "1 234", "0.5" as a value and its significant digits.
fn parse_number(raw: &str, dots: usize, commas: usize, thousands_dots: bool) -> Option<(f64, u32)> {
    let s: String = if thousands_dots {
        // 1.234.567 or 1.234.567,89
        raw.replace('.', "").replace(',', ".")
    } else if dots == 1 && commas >= 1 {
        let (d, c) = (raw.find('.').unwrap(), raw.rfind(',').unwrap());
        if d > c {
            raw.replace(',', "")
        } else {
            raw.replace('.', "").replace(',', ".")
        }
    } else if commas >= 1 && dots == 0 {
        // 1,234 or 12,345,678 are thousands; 3,5 is a decimal comma
        if raw.split(',').skip(1).all(|g| g.len() == 3) {
            raw.replace(',', "")
        } else if commas == 1 {
            raw.replace(',', ".")
        } else {
            return None;
        }
    } else {
        raw.to_owned()
    };
    let v: f64 = s.parse().ok()?;
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    let trimmed = digits.trim_start_matches('0');
    let sig = if s.contains('.') { trimmed.len() } else { trimmed.trim_end_matches('0').len().max(1) } as u32;
    Some((v, sig))
}

fn round_sig(v: f64, sig: u32) -> f64 {
    if v == 0.0 || sig == 0 {
        return v;
    }
    let mag = v.abs().log10().floor() as i32;
    let f = 10f64.powi(sig as i32 - 1 - mag);
    (v * f).round() / f
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

/// Does source number s support answer number n?
fn num_supports(n: &Num, s: &Num) -> Option<&'static str> {
    // 99.9% from a fraction (recall 0.999)
    if n.percent && !s.percent && s.currency.is_none() && s.value > 0.0 && s.value < 1.0 {
        let v = s.value * 100.0;
        if close(n.value, v) || ((n.approx || n.scaled) && close(n.value, round_sig(v, n.sig))) {
            return Some("rounded");
        }
    }
    if n.percent && !(s.percent || s.unit.is_none()) {
        return None;
    }
    // 0.16 s from 157 ms, 26 MB from 26,000 KB
    if let (Some((da, fa)), Some((db, fb))) = (n.unit.as_deref().and_then(unit_factor), s.unit.as_deref().and_then(unit_factor)) {
        if da == db && fa != fb {
            let v = s.value * fb / fa;
            if close(n.value, v) || ((n.approx || n.scaled) && close(n.value, round_sig(v, n.sig))) {
                return currency_check(n, s).map(|_| "rounded");
            }
            return None;
        }
    }
    if let (Some(a), Some(b), false) = (&n.digits, &s.digits, n.approx) {
        if a.len() >= 10 || b.len() >= 10 {
            return if a == b { currency_check(n, s) } else { None };
        }
    }
    let same = close(n.value, s.value)
        || (n.scaled && close(n.value, round_sig(s.value, n.sig)))
        || (n.approx && close(n.value, round_sig(s.value, n.sig)));
    if !same {
        return None;
    }
    if !close(n.value, s.value) {
        return currency_check(n, s).map(|k| if k == "exact" { "rounded" } else { k });
    }
    currency_check(n, s)
}

/// Units that convert: time to seconds, data sizes to bytes.
fn unit_factor(u: &str) -> Option<(u8, f64)> {
    Some(match u {
        "ms" | "millisecond" | "msec" => (0, 0.001),
        "s" | "sec" | "secs" | "second" => (0, 1.0),
        "min" | "minute" | "mins" => (0, 60.0),
        "h" | "hr" | "hrs" | "hour" => (0, 3600.0),
        "kb" => (1, 1e3),
        "mb" => (1, 1e6),
        "gb" => (1, 1e9),
        "tb" => (1, 1e12),
        "kib" => (1, 1024.0),
        "mib" => (1, 1_048_576.0),
        "gib" => (1, 1_073_741_824.0),
        "byte" => (1, 1.0),
        _ => return None,
    })
}

fn currency_check(n: &Num, s: &Num) -> Option<&'static str> {
    match (&n.currency, &s.currency) {
        (Some(a), Some(b)) if a != b => Some("currency"),
        _ => Some("exact"),
    }
}

/// A whole number's digits without separators ("1,220,540" -> "1220540"); None with decimals.
fn parse_whole(raw: &str, dots: usize, commas: usize, thousands_dots: bool) -> Option<String> {
    let d: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let plain = dots == 0 && commas == 0;
    let grouped_commas = dots == 0 && commas >= 1 && raw.split(',').skip(1).all(|g| g.len() == 3);
    if plain || grouped_commas || (thousands_dots && commas == 0) {
        Some(d.trim_start_matches('0').to_owned()).map(|x| if x.is_empty() { "0".to_owned() } else { x })
    } else {
        None
    }
}

fn check_number(c: &mut Claim, n: &Num, sources: &[Source], opt: &Options) {
    let mut currency_mismatch: Option<String> = None;
    // a match whose following word agrees (5 days ~ 5 days) is preferred
    let mut best: Option<(u8, usize, usize)> = None;
    for (si, src) in sources.iter().enumerate() {
        for (k, s) in src.nums.iter().enumerate() {
            match num_supports(n, s) {
                Some("currency") => currency_mismatch = s.currency.clone(),
                Some(kind) => {
                    let score = 1 + u8::from(n.unit.is_some() && n.unit == s.unit) * 2 + u8::from(kind == "exact");
                    if best.map(|b| score > b.0).unwrap_or(true) {
                        best = Some((score, si, k));
                    }
                }
                None => {}
            }
        }
    }
    if let Some((_, si, k)) = best {
        let src = &sources[si];
        let (s, e) = locate_number(src, k);
        c.found("supported", src, s, e);
        let sn = &src.nums[k];
        if !close(n.value, sn.value) || (n.unit != sn.unit && sn.unit.as_deref().and_then(unit_factor).is_some()) {
            let unit = match (&sn.unit, sn.percent) {
                (Some(u), _) if unit_factor(u).is_some() => format!(" {u}"),
                _ => String::new(),
            };
            c.note = Some(format!("from {}{unit}", fmt(sn.value)));
        }
        return;
    }
    if let Some(cur) = currency_mismatch {
        c.note = Some(format!("the sources have this amount in {cur}"));
        return;
    }
    if opt.derived {
        if let Some((src, x, y, op)) = derive(n, sources) {
            c.status = "derived";
            c.source = Some(src.id.clone());
            c.note = Some(format!("{} {} {} = {}", fmt(x), op, fmt(y), fmt(n.value)));
            return;
        }
    }
    // closest: a number in the sources followed by the same word (30 days for "45 days")
    if let Some(u) = &n.unit {
        for src in sources {
            if let Some(k) = src.nums.iter().position(|s| s.unit.as_deref() == Some(u.as_str()) && s.percent == n.percent) {
                let (s, e) = locate_number(src, k);
                c.source = Some(src.id.clone());
                c.excerpt = Some(excerpt(src, s, e));
                c.note = Some(format!("the sources say \"{}\"", phrase_after(src, s, e)));
                return;
            }
        }
    }
}

/// A sum or difference of two numbers from one source, with the same currency or the same word
/// after them (two refunds of $740 = $1,480).
fn derive<'a>(n: &Num, sources: &'a [Source]) -> Option<(&'a Source, f64, f64, &'static str)> {
    if n.percent || n.currency.is_none() {
        return None;
    }
    for src in sources {
        let pool: Vec<&Num> = src
            .nums
            .iter()
            .filter(|s| !s.percent && n.currency.is_some() && s.currency == n.currency)
            .take(300)
            .collect();
        for (i, x) in pool.iter().enumerate() {
            for y in pool.iter().skip(i) {
                if close(x.value + y.value, n.value) {
                    return Some((src, x.value, y.value, "+"));
                }
                if close((x.value - y.value).abs(), n.value) && n.value != 0.0 {
                    let (a, b) = if x.value >= y.value { (x.value, y.value) } else { (y.value, x.value) };
                    return Some((src, a, b, "-"));
                }
            }
        }
    }
    None
}

fn fmt(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{}", (v * 10000.0).round() / 10000.0)
    }
}

/// The source text from a number to the end of the next two words: "10 business days".
fn phrase_after(src: &Source, s: usize, e: usize) -> String {
    let t = &src.text;
    let mut j = e;
    for _ in 0..2 {
        let k = skip(t, j, " ");
        if k >= t.len() || !t[k].is_alphabetic() {
            break;
        }
        j = k;
        while j < t.len() && t[j].is_alphabetic() {
            j += 1;
        }
    }
    t[s..j].iter().collect()
}

fn locate_number(src: &Source, k: usize) -> (usize, usize) {
    let found = scan_numbers(&src.text, &vec![false; src.text.len()], true);
    found.get(k).map(|(_, s, e)| (*s, *e)).unwrap_or((0, 0))
}

// ---------- names ----------

const NOT_NAMES: &[&str] = &[
    "i", "i'm", "i've", "i'll", "i'd", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "january", "february",
    "march", "april", "may", "june", "july", "august", "september", "october", "november", "december", "mr", "mrs", "ms", "dr", "ok",
    "okay", "hi", "hello", "dear", "thanks", "thank", "regards", "best", "sincerely", "yes", "no", "please", "note", "summary", "answer",
    "question", "source", "sources", "step", "total", "subject", "re", "fyi", "today", "tomorrow", "yesterday", "english", "internet", "web",
    "ai", "faq", "q", "a",
];
const FUNCTION_WORDS: &[&str] = &[
    "the", "a", "an", "this", "that", "these", "those", "our", "your", "their", "his", "her", "its", "my", "we", "you", "they", "he", "she",
    "it", "in", "on", "at", "for", "from", "to", "by", "with", "after", "before", "if", "when", "while", "yes", "no", "also", "however",
    "but", "and", "so", "then", "there", "here", "as", "all", "each", "every", "some", "any", "most", "many", "per", "based", "according",
    "since", "once",
];
const CONNECTORS: &[&str] = &["of", "de", "da", "van", "von", "der", "del", "la", "le", "&"];

fn cap_word(a: &[char], i: usize) -> Option<usize> {
    // Capitalized word: upper case letter then at least one lower case letter (not an acronym)
    if !a[i].is_uppercase() || (i > 0 && (a[i - 1].is_alphanumeric() || a[i - 1] == '\'')) {
        return None;
    }
    let mut j = i + 1;
    let mut lower = false;
    while j < a.len() && (a[j].is_alphabetic() || ((a[j] == '-' || fold(a[j]) == '\'') && j + 1 < a.len() && a[j + 1].is_alphabetic())) {
        lower |= a[j].is_lowercase();
        j += 1;
    }
    if !lower || (j < a.len() && a[j].is_ascii_digit()) {
        return None;
    }
    Some(j)
}

fn sentence_start(a: &[char], i: usize) -> bool {
    let mut j = i;
    while j > 0 && (a[j - 1].is_whitespace() || matches!(fold(a[j - 1]), '*' | '_' | '#' | '>' | '`' | '"' | '\'' | '(' | '[' | '-')) {
        if a[j - 1] == '\n' {
            return true;
        }
        j -= 1;
    }
    j == 0 || matches!(a[j - 1], '.' | '!' | '?' | ':' | ';' | '\n' | '|') || (a[j - 1].is_ascii_digit() && line_start_before(a, j - 1))
}

fn scan_names(a: &[char], taken: &[bool]) -> Vec<(usize, usize, Option<usize>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < a.len() {
        if taken[i] {
            i += 1;
            continue;
        }
        let Some(mut e) = cap_word(a, i) else {
            i += 1;
            continue;
        };
        let mut s = i;
        let mut words: Vec<(usize, usize)> = vec![(i, e)];
        // more capitalized words, with connectors (Bank of America, van der Berg)
        loop {
            let k = skip(a, e, " ");
            if k == e || k >= a.len() || k - e > 1 {
                break;
            }
            if let Some(e2) = cap_word(a, k) {
                words.push((k, e2));
                e = e2;
                continue;
            }
            if let Some((w, we)) = word_at(a, k) {
                if CONNECTORS.contains(&w.as_str()) {
                    let k2 = skip(a, we, " ");
                    if k2 > we && k2 < a.len() {
                        if let Some(e2) = cap_word(a, k2) {
                            words.push((k2, e2));
                            e = e2;
                            continue;
                        }
                    }
                }
            }
            break;
        }
        let lw = |w: &(usize, usize)| a[w.0..w.1].iter().map(|&c| fold(c)).collect::<String>().to_lowercase();
        // drop a first word that is only capitalized because it starts the sentence
        // The first word of a sentence is capitalized anyway: a single word there is skipped, and a
        // phrase there ("Dana Reyes" or "Choose Billing") is checked whole, then without that word.
        let mut alt = None;
        if sentence_start(a, s) {
            if words.len() == 1 || FUNCTION_WORDS.contains(&lw(&words[0]).as_str()) || NOT_NAMES.contains(&lw(&words[0]).as_str()) {
                words.remove(0);
                if words.is_empty() {
                    i = e;
                    continue;
                }
                s = words[0].0;
            } else {
                alt = Some(words[1].0);
            }
        }
        while let Some(last) = words.last() {
            if NOT_NAMES.contains(&lw(last).as_str()) {
                words.pop();
            } else {
                break;
            }
        }
        if words.is_empty() || (words.len() == 1 && NOT_NAMES.contains(&lw(&words[0]).as_str())) {
            i = e;
            continue;
        }
        let end = words.last().unwrap().1;
        // possessive: Dana's
        let mut end2 = end;
        if end2 >= 2 && fold(a[end2 - 2]) == '\'' && a[end2 - 1] == 's' {
            end2 -= 2;
        }
        if !taken[s..end2].iter().any(|t| *t) {
            out.push((s, end2, alt.filter(|x| *x < end2)));
        }
        i = e;
    }
    out
}

fn jaro_winkler(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let range = (a.len().max(b.len()) / 2).saturating_sub(1);
    let mut am = vec![false; a.len()];
    let mut bm = vec![false; b.len()];
    let mut m = 0;
    for i in 0..a.len() {
        let lo = i.saturating_sub(range);
        let hi = (i + range + 1).min(b.len());
        for j in lo..hi {
            if !bm[j] && a[i] == b[j] {
                am[i] = true;
                bm[j] = true;
                m += 1;
                break;
            }
        }
    }
    if m == 0 {
        return 0.0;
    }
    let (mut t, mut k) = (0, 0);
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
    let m = m as f64;
    let jaro = (m / a.len() as f64 + m / b.len() as f64 + (m - t as f64 / 2.0) / m) / 3.0;
    let prefix = a.iter().zip(b.iter()).take(4).take_while(|(x, y)| x == y).count() as f64;
    if jaro > 0.7 {
        jaro + prefix * 0.1 * (1.0 - jaro)
    } else {
        jaro
    }
}

fn check_name(c: &mut Claim, sources: &[Source]) {
    let toks: Vec<String> = tokens(&c.text).into_iter().filter(|t| !CONNECTORS.contains(&t.as_str())).collect();
    if toks.is_empty() {
        return;
    }
    let needle = norm_str(&c.text);
    for src in sources {
        if let Some((s, e)) = find_phrase(src, &needle) {
            c.found("supported", src, s, e);
            return;
        }
    }
    // the same words near each other in any order (Reyes, Dana), then spelled a little differently
    let n = toks.len();
    let mut best: Option<(f64, usize, usize, usize)> = None;
    for (si, src) in sources.iter().enumerate() {
        let w = &src.words;
        for i in 0..w.len() {
            if jaro_winkler(&w[i].0, &toks[0]) < 0.85 && !toks.iter().any(|t| *t == w[i].0) {
                continue;
            }
            let lo = i.saturating_sub(n + 1);
            let hi = (i + n + 2).min(w.len());
            let mut total = 0.0;
            for t in &toks {
                let best_t = w[lo..hi].iter().map(|x| if x.0 == *t { 1.0 } else { jaro_winkler(&x.0, t) }).fold(0.0, f64::max);
                total += best_t;
            }
            let sim = total / n as f64;
            if best.map(|b| sim > b.0).unwrap_or(true) {
                best = Some((sim, si, lo, hi));
            }
        }
    }
    if let Some((sim, si, lo, hi)) = best {
        let src = &sources[si];
        let (s, e) = (src.words[lo].1, src.words[hi - 1].2);
        if sim >= 0.999 {
            c.found("supported", src, s, e);
        } else if sim >= 0.9 {
            c.found("altered", src, s, e);
            c.similarity = Some(sim);
            c.note = Some("spelled differently in the sources".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(v: Value) -> Value {
        run(v.to_string().as_bytes())
    }
    fn claims(out: &Value) -> Vec<(String, String, String)> {
        out["claims"].as_array().unwrap().iter().map(|c| (c["type"].as_str().unwrap().to_owned(), c["text"].as_str().unwrap().to_owned(), c["status"].as_str().unwrap().to_owned())).collect()
    }
    fn status_of(out: &Value, text: &str) -> String {
        out["claims"].as_array().unwrap().iter().find(|c| c["text"] == json!(text)).map(|c| c["status"].as_str().unwrap().to_owned()).unwrap_or_else(|| format!("missing in {}", out["claims"]))
    }

    const POLICY: &str = "Refund policy (updated March 3, 2026). Refunds are issued to the original payment method within 10 business days. Orders over $500 need approval from a team lead. Contact billing@acme.example or see https://help.acme.example/refunds for details. Our support line is open 8am-8pm ET. Customer satisfaction was 92% in Q4.";

    #[test]
    fn correct_answer_passes() {
        let out = go(json!({
            "answer": "Refunds go back to the original payment method within 10 business days. Orders over $500 need a team lead's approval (policy updated 3 March 2026). Details: https://help.acme.example/refunds",
            "sources": [{ "id": "kb-12", "text": POLICY }]
        }));
        assert_eq!(out["verdict"], json!("pass"), "{}", out["claims"]);
        assert!(out["claim_count"].as_u64().unwrap() >= 4);
        assert_eq!(out["claims"][0]["source"], json!("kb-12"));
    }

    #[test]
    fn wrong_number_fails_with_closest_passage() {
        let out = go(json!({ "answer": "Refunds take 5 business days.", "sources": POLICY }));
        assert_eq!(out["verdict"], json!("fail"));
        let c = &out["claims"][0];
        assert_eq!((c["type"].as_str(), c["status"].as_str()), (Some("number"), Some("unsupported")));
        assert_eq!(c["note"], json!("the sources say \"10 business days\""), "{c}");
        assert!(c["excerpt"].as_str().unwrap().contains("within 10 business days"));
    }

    #[test]
    fn amounts_currency_and_rounding() {
        let src = "Q3 revenue was $1,234,567 and costs were EUR 480,000. Ticket volume: 12,480.";
        let out = go(json!({ "answer": "Revenue was about $1.2 million; costs were €480,000; there were 12,480 tickets.", "sources": src }));
        assert_eq!(out["verdict"], json!("pass"), "{}", out["claims"]);
        let out = go(json!({ "answer": "Costs were $480,000.", "sources": src }));
        assert_eq!(status_of(&out, "$480,000"), "unsupported");
        assert!(out["claims"][0]["note"].as_str().unwrap().contains("EUR"));
        // no rounding without a word that says so
        let out = go(json!({ "answer": "Revenue was $1,200,000.", "sources": src }));
        assert_eq!(out["verdict"], json!("fail"));
        let out = go(json!({ "answer": "Satisfaction reached 95% last quarter.", "sources": POLICY }));
        assert_eq!(status_of(&out, "95%"), "unsupported");
        let out = go(json!({ "answer": "Satisfaction was 92 percent.", "sources": POLICY }));
        assert_eq!(status_of(&out, "92 percent"), "supported");
    }

    #[test]
    fn derived_totals() {
        let src = "Two refunds were issued on order SO-4411: $740.00 on May 2 and $260.00 on May 9.";
        let out = go(json!({ "answer": "Order SO-4411 was refunded $1,000 in total.", "sources": src }));
        assert_eq!(status_of(&out, "$1,000"), "derived", "{}", out["claims"]);
        assert_eq!(out["verdict"], json!("pass"));
        let out = go(json!({ "answer": "Order SO-4411 was refunded $1,000 in total.", "sources": src, "_options": { "derived": false } }));
        assert_eq!(out["verdict"], json!("fail"));
    }

    #[test]
    fn dates_in_different_formats() {
        let out = go(json!({ "answer": "The policy changed on 2026-03-03.", "sources": POLICY }));
        assert_eq!(status_of(&out, "2026-03-03"), "supported");
        let out = go(json!({ "answer": "The policy changed on March 4, 2026.", "sources": POLICY }));
        assert_eq!(status_of(&out, "March 4, 2026"), "unsupported");
        let out = go(json!({ "answer": "Updated 03/03/2026, in March 2026.", "sources": POLICY }));
        assert_eq!(out["verdict"], json!("pass"), "{}", out["claims"]);
    }

    #[test]
    fn quotes_exact_altered_and_invented() {
        let out = go(json!({ "answer": "The policy says \"Orders over $500 need approval from a team lead.\"", "sources": POLICY }));
        assert_eq!(out["claims"][0]["status"], json!("supported"), "{}", out["claims"]);
        assert_eq!(out["claim_count"], json!(1), "numbers inside a quote are part of the quote");
        let out = go(json!({ "answer": "The policy says “Orders over $500 need approval from a manager.”", "sources": POLICY }));
        assert_eq!(out["claims"][0]["status"], json!("altered"), "{}", out["claims"]);
        assert_eq!(out["verdict"], json!("fail"));
        let out = go(json!({ "answer": "As the policy puts it, \"we refund every order instantly, no questions asked\".", "sources": POLICY }));
        assert_eq!(out["claims"][0]["status"], json!("unsupported"));
    }

    #[test]
    fn links_emails_and_ids() {
        let out = go(json!({ "answer": "Write to billing@acme.example. Order SO-4411 and ticket #88213 are open. See https://help.acme.example/returns.", "sources": [POLICY, "Order SO-4411 shipped."] }));
        assert_eq!(status_of(&out, "billing@acme.example"), "supported");
        assert_eq!(status_of(&out, "SO-4411"), "supported");
        assert_eq!(out["claims"].as_array().unwrap().iter().find(|c| c["text"] == json!("SO-4411")).unwrap()["source"], json!(1));
        assert_eq!(status_of(&out, "#88213"), "unsupported");
        let link = out["claims"].as_array().unwrap().iter().find(|c| c["type"] == json!("link")).unwrap();
        assert_eq!(link["status"], json!("unsupported"));
        assert!(link["note"].as_str().unwrap().contains("help.acme.example"));
    }

    #[test]
    fn names_supported_altered_and_invented() {
        let src = "Account owner: Reyes, Dana (Acme Widgets LLC). Escalations go to Omar Haddad.";
        let out = go(json!({ "answer": "Dana Reyes owns the Acme Widgets account; escalate to Omar Hadad or to Priya Nair.", "sources": src }));
        assert_eq!(status_of(&out, "Dana Reyes"), "supported", );
        assert_eq!(status_of(&out, "Acme Widgets"), "supported");
        assert_eq!(status_of(&out, "Omar Hadad"), "altered");
        assert_eq!(status_of(&out, "Priya Nair"), "unsupported");
        assert_eq!(out["verdict"], json!("review"), "an unknown name alone is a review, not a fail");
    }

    #[test]
    fn ordinary_words_are_not_claims() {
        let out = go(json!({ "answer": "Hi Dana,\n\nThanks for reaching out. I checked your account. The refund will arrive within ten business days.\n\n1. Open Settings\n2. Choose Billing\n\nBest regards,\nSupport", "sources": "Refunds take ten business days. Open Settings, then Billing. Account holder: Dana." }));
        assert_eq!(out["verdict"], json!("pass"), "{}", out["claims"]);
        let out = go(json!({ "answer": "Version 2.4.1 (v2.4.1) ships at 14:30 [1] from 10.0.0.1.", "sources": "Release notes." }));
        assert_eq!(out["claim_count"], json!(0), "{}", out["claims"]);
    }

    #[test]
    fn options_and_errors() {
        let out = go(json!({ "reply": "Neblex refunds within 10 business days.", "kb": [{ "doc": "A", "body": POLICY }], "_options": { "answer_field": "reply", "sources_field": "kb", "source_id_field": "doc", "ignore": ["Neblex"] } }));
        assert_eq!(out["verdict"], json!("pass"), "{}", out["claims"]);
        assert_eq!(out["claims"][0]["source"], json!("A"));
        let out = go(json!({ "answer": "Refunds take 5 days. Call Omar.", "sources": POLICY, "_options": { "checks": ["names"] } }));
        assert!(claims(&out).iter().all(|c| c.0 == "name"));
        assert_eq!(go(json!({ "sources": "x" }))["ok"], json!(false));
        assert_eq!(go(json!({ "answer": "x", "sources": "y", "_options": { "checks": ["vibes"] } }))["ok"], json!(false));
        let out = go(json!({ "answer": "Nothing to check here.", "sources": [] }));
        assert_eq!((out["verdict"].as_str(), out["claim_count"].as_u64()), (Some("pass"), Some(0)));
        let out = go(json!([{ "answer": "a", "sources": "b" }, 5]));
        assert_eq!(out[1]["ok"], json!(false));
    }

    #[test]
    fn long_ids_years_and_about() {
        let out = go(json!({ "answer": "Filed as 1220540421809182.", "sources": "Filed as Asana 1220540421809189." }));
        assert_eq!(out["verdict"], json!("fail"), "{}", out["claims"]);
        let out = go(json!({ "answer": "Built on 2033-10-07.", "sources": "Built on 2026-10-07; reviewed Oct 7." }));
        assert_eq!(out["verdict"], json!("fail"), "{}", out["claims"]);
        let out = go(json!({ "answer": "It used about 107% CPU.", "sources": "CPU was 100% for a minute." }));
        assert_eq!(out["verdict"], json!("fail"), "{}", out["claims"]);
        let out = go(json!({ "answer": "About 1,200 rows and over 100 users.", "sources": "1,234 rows; 127 users." }));
        assert_eq!(out["verdict"], json!("pass"), "{}", out["claims"]);
    }

    #[test]
    fn units_fractions_and_phones() {
        let src = "Batch: 1,000 numbers in one call took 157 ms. Recall 0.999, precision 0.998. Memory 26 MB. Call +1 907 555 0142 or (415) 555-2671.";
        let out = go(json!({ "answer": "1,000 numbers took about 0.16 s; recall was 99.9% and precision 99.8%; it used 26,000 KB. Call 555-0142 or 415-555-2671.", "sources": src }));
        assert_eq!(out["verdict"], json!("pass"), "{}", out["claims"]);
        assert!(claims(&out).iter().any(|c| c.0 == "phone" && c.1 == "555-0142"), "{}", out["claims"]);
        let out = go(json!({ "answer": "It took 0.16 s and recall was 98%. Call 555-0199.", "sources": src }));
        assert_eq!(out["unsupported"], json!(3), "{}", out["claims"]);
    }

    #[test]
    fn number_words_in_sources_support_digits() {
        let out = go(json!({ "answer": "You can add 3 users on the free plan.", "sources": "The free plan includes three users." }));
        assert_eq!(out["verdict"], json!("pass"), "{}", out["claims"]);
    }
}
