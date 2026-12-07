//! Neblex sandboxed module: compare an original text with an edited version (for example a clause,
//! an email or an article an AI model rewrote) and show what changed: a list of changes with
//! context, an HTML redline with deletions struck through and insertions underlined, a plain-text
//! redline and a unified diff.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the options.

use serde_json::{json, Map, Value};
use similar::{capture_diff_slices, Algorithm, DiffOp, TextDiff};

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
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(compare_record).collect()),
        Ok(v) => compare_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Word,
    Char,
    Sentence,
    Line,
}

#[derive(Clone, Copy, PartialEq)]
enum Space {
    Exact,
    Normalize,
    Ignore,
}

struct Options {
    original: String,
    revised: String,
    unit: Unit,
    space: Space,
    ignore_case: bool,
    context: usize,
    context_lines: usize,
    max_tokens: usize,
}

fn options(v: &Value) -> Result<Options, String> {
    let s = |k: &str, d: &str| v.get(k).and_then(Value::as_str).unwrap_or(d).to_owned();
    let n = |k: &str, d: u64| v.get(k).and_then(Value::as_u64).unwrap_or(d) as usize;
    Ok(Options {
        original: s("original_field", "original"),
        revised: s("revised_field", "revised"),
        unit: match s("by", "word").as_str() {
            "word" | "words" => Unit::Word,
            "char" | "chars" | "character" | "characters" => Unit::Char,
            "sentence" | "sentences" => Unit::Sentence,
            "line" | "lines" => Unit::Line,
            other => return Err(format!("unknown _options.by \"{other}\": use word, char, sentence or line")),
        },
        space: match s("whitespace", "normalize").as_str() {
            "exact" => Space::Exact,
            "normalize" => Space::Normalize,
            "ignore" => Space::Ignore,
            other => return Err(format!("unknown _options.whitespace \"{other}\": use normalize, exact or ignore")),
        },
        ignore_case: v.get("ignore_case").and_then(Value::as_bool).unwrap_or(false),
        context: n("context_chars", 40),
        context_lines: n("context_lines", 3),
        max_tokens: n("max_tokens", 200_000),
    })
}

/// Compares `original` with `revised` (field names set by `_options.original_field` and
/// `_options.revised_field`, dotted paths work) and adds `redline`.
/// Example: "Payment is due within 30 days." -> "Payment is due within 45 days." gives one change,
/// "30" replaced by "45", and the HTML `Payment is due within <del>30</del><ins>45</ins> days.`
fn compare_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = match options(&m.remove("_options").unwrap_or(Value::Null)) {
        Ok(o) => o,
        Err(e) => return fail(m, e),
    };
    let original = match text_at(&m, &opt.original) {
        Some(t) => t,
        None => return fail(m, format!("no \"{}\" field: set _options.original_field", opt.original)),
    };
    let revised = match text_at(&m, &opt.revised) {
        Some(t) => t,
        None => return fail(m, format!("no \"{}\" field: set _options.revised_field", opt.revised)),
    };
    match redline(&original, &revised, &opt) {
        Ok(r) => {
            m.insert("redline".into(), r);
            m.insert("ok".into(), json!(true));
            Value::Object(m)
        }
        Err(e) => fail(m, e),
    }
}

fn fail(mut m: Map<String, Value>, e: String) -> Value {
    m.insert("ok".into(), json!(false));
    m.insert("error".into(), json!(e));
    Value::Object(m)
}

/// The text at a dotted path: strings as they are, numbers and booleans as text, null as "".
/// None when the field is missing.
fn text_at(m: &Map<String, Value>, path: &str) -> Option<String> {
    let mut parts = path.split('.');
    let mut cur = m.get(parts.next()?)?;
    for p in parts {
        cur = match cur {
            Value::Object(o) => o.get(p)?,
            Value::Array(a) => a.get(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(match cur {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    })
}

// ---------- tokens ----------

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Word,
    Space,
    Punct,
}

struct Token {
    start: usize, // char offset
    end: usize,
    kind: Kind,
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Splits text into tokens. Words keep inner apostrophes and hyphens ("don't", "e-mail") and numbers
/// keep their separators ("1,234.50"); runs of whitespace are one token; any other character is one.
fn tokenize(chars: &[char], unit: Unit) -> Vec<Token> {
    let mut out = Vec::new();
    let n = chars.len();
    let mut i = 0;
    match unit {
        Unit::Char => {
            while i < n {
                let kind = if chars[i].is_whitespace() { Kind::Space } else if is_word_char(chars[i]) { Kind::Word } else { Kind::Punct };
                out.push(Token { start: i, end: i + 1, kind });
                i += 1;
            }
        }
        Unit::Word => {
            while i < n {
                let c = chars[i];
                let start = i;
                let kind = if c.is_whitespace() {
                    while i < n && chars[i].is_whitespace() {
                        i += 1;
                    }
                    Kind::Space
                } else if is_word_char(c) {
                    while i < n {
                        if is_word_char(chars[i]) {
                            i += 1;
                        } else if i + 1 < n
                            && is_word_char(chars[i + 1])
                            && (matches!(chars[i], '\'' | '\u{2019}' | '-')
                                || (matches!(chars[i], '.' | ',') && chars[i - 1].is_ascii_digit() && chars[i + 1].is_ascii_digit()))
                        {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    Kind::Word
                } else {
                    i += 1;
                    Kind::Punct
                };
                out.push(Token { start, end: i, kind });
            }
        }
        Unit::Sentence | Unit::Line => {
            while i < n {
                let start = i;
                if chars[i].is_whitespace() {
                    while i < n && chars[i].is_whitespace() && !(unit == Unit::Line && i > start && chars[i - 1] == '\n') {
                        i += 1;
                        if unit == Unit::Line && chars[i - 1] == '\n' {
                            break;
                        }
                    }
                    out.push(Token { start, end: i, kind: Kind::Space });
                    continue;
                }
                while i < n {
                    let c = chars[i];
                    i += 1;
                    if c == '\n' {
                        i -= 1;
                        break;
                    }
                    if unit == Unit::Sentence && matches!(c, '.' | '!' | '?' | '\u{3002}') {
                        // keep closing quotes and brackets with the sentence
                        while i < n && matches!(chars[i], '"' | '\'' | ')' | ']' | '\u{201D}' | '\u{2019}') {
                            i += 1;
                        }
                        if i >= n || chars[i].is_whitespace() {
                            break;
                        }
                    }
                }
                // trailing spaces (not newlines) belong to the next whitespace token
                let mut end = i;
                while end > start && chars[end - 1].is_whitespace() && chars[end - 1] != '\n' {
                    end -= 1;
                }
                out.push(Token { start, end, kind: Kind::Word });
                i = end;
            }
        }
    }
    out
}

/// What a token is compared as.
fn key(chars: &[char], t: &Token, opt: &Options, unit: Unit) -> String {
    let s: String = chars[t.start..t.end].iter().collect();
    if t.kind == Kind::Space {
        return match opt.space {
            Space::Exact => s,
            Space::Ignore => " ".into(),
            Space::Normalize => match s.matches('\n').count() {
                0 => " ".into(),
                1 => "\n".into(),
                _ => "\n\n".into(),
            },
        };
    }
    let s = if matches!(unit, Unit::Sentence | Unit::Line) && opt.space != Space::Exact {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        s
    };
    if opt.ignore_case {
        s.to_lowercase()
    } else {
        s
    }
}

// ---------- diff ----------

#[derive(Clone)]
enum Seg {
    Equal(usize, usize),                // a token range
    Change(usize, usize, usize, usize), // a token range (may be empty), b token range (may be empty)
}

fn redline(original: &str, revised: &str, opt: &Options) -> Result<Value, String> {
    let a: Vec<char> = original.chars().collect();
    let b: Vec<char> = revised.chars().collect();
    // The diff's work grows with the length of the texts times the number of differences, so a
    // full rewrite of a long text is compared by sentence, then by line, then as one replacement.
    let mut unit = opt.unit;
    let mut warnings: Vec<String> = Vec::new();
    let (ta, tb, ops) = loop {
        let ta = tokenize(&a, unit);
        let tb = tokenize(&b, unit);
        if ta.len() > opt.max_tokens || tb.len() > opt.max_tokens {
            return Err(format!(
                "the texts have {} and {} tokens, over _options.max_tokens ({}); compare by sentence or line, or raise the limit",
                ta.len(),
                tb.len(),
                opt.max_tokens
            ));
        }
        let ka: Vec<String> = ta.iter().map(|t| key(&a, t, opt, unit)).collect();
        let kb: Vec<String> = tb.iter().map(|t| key(&b, t, opt, unit)).collect();
        if within_budget(&ka, &kb) {
            break (ta, tb, capture_diff_slices(Algorithm::Myers, &ka, &kb));
        }
        let next = match unit {
            Unit::Word | Unit::Char => Some(Unit::Sentence),
            Unit::Sentence => Some(Unit::Line),
            Unit::Line => None,
        };
        match next {
            Some(n) => {
                warnings.push(format!("the texts differ too much to compare by {} in one call; compared by {}", unit_name(unit), unit_name(n)));
                unit = n;
            }
            None => {
                warnings.push("the texts differ too much to compare line by line; shown as one replacement".into());
                let op = DiffOp::Replace { old_index: 0, old_len: ta.len(), new_index: 0, new_len: tb.len() };
                break (ta, tb, vec![op]);
            }
        }
    };

    // Raw segments, then changes separated only by whitespace (or punctuation inside a run of
    // changed words) are joined, so "the quick brown" -> "a slow red" is one change, not three.
    let mut segs: Vec<Seg> = Vec::new();
    for op in ops {
        let (a0, a1, b0, b1, eq) = match op {
            DiffOp::Equal { old_index, new_index, len } => (old_index, old_index + len, new_index, new_index + len, true),
            DiffOp::Delete { old_index, old_len, new_index } => (old_index, old_index + old_len, new_index, new_index, false),
            DiffOp::Insert { old_index, new_index, new_len } => (old_index, old_index, new_index, new_index + new_len, false),
            DiffOp::Replace { old_index, old_len, new_index, new_len } => (old_index, old_index + old_len, new_index, new_index + new_len, false),
        };
        if eq {
            segs.push(Seg::Equal(a0, a1));
        } else if let Some(Seg::Change(_, pa1, _, pb1)) = segs.last_mut() {
            *pa1 = a1;
            *pb1 = b1;
        } else {
            segs.push(Seg::Change(a0, a1, b0, b1));
        }
    }
    let filler = |s: &Seg| -> bool {
        let Seg::Equal(a0, a1) = *s else { return false };
        a1 > a0 && a1 - a0 <= 2 && ta[a0..a1].iter().all(|t| t.kind == Kind::Space)
    };
    let mut merged: Vec<Seg> = Vec::new();
    let mut i = 0;
    while i < segs.len() {
        let s = segs[i].clone();
        if filler(&s) {
            if let (Some(Seg::Change(..)), Some(Seg::Change(_, na1, _, nb1))) = (merged.last(), segs.get(i + 1)) {
                let (na1, nb1) = (*na1, *nb1);
                if let Some(Seg::Change(_, pa1, _, pb1)) = merged.last_mut() {
                    *pa1 = na1;
                    *pb1 = nb1;
                }
                i += 2;
                continue;
            }
        }
        merged.push(s);
        i += 1;
    }

    let text = |chars: &[char], toks: &[Token], t0: usize, t1: usize| -> String {
        if t0 >= t1 {
            return String::new();
        }
        chars[toks[t0].start..toks[t1 - 1].end].iter().collect()
    };
    let off = |toks: &[Token], t: usize, len: usize| -> usize { toks.get(t).map(|x| x.start).unwrap_or(len) };

    let mut changes: Vec<Value> = Vec::new();
    let mut html = String::new();
    let mut marked = String::new();
    let (mut ins_words, mut del_words) = (0usize, 0usize);
    let (mut n_ins, mut n_del, mut n_rep) = (0usize, 0usize, 0usize);
    let words = |toks: &[Token], t0: usize, t1: usize| toks[t0..t1].iter().filter(|t| t.kind == Kind::Word).count();
    for s in &merged {
        match *s {
            Seg::Equal(a0, a1) => {
                let t = text(&a, &ta, a0, a1);
                html.push_str(&escape(&t));
                marked.push_str(&t);
            }
            Seg::Change(a0, a1, b0, b1) => {
                let old = text(&a, &ta, a0, a1);
                let new = text(&b, &tb, b0, b1);
                // Whitespace-only changes: with `ignore` none count; with `normalize` only a changed
                // line or paragraph break inside the text counts, not one at the start or end.
                let at_edge = (a0 == 0 && b0 == 0) || (a1 == ta.len() && b1 == tb.len());
                if old.trim().is_empty() && new.trim().is_empty() && (opt.space == Space::Ignore || (opt.space == Space::Normalize && at_edge)) {
                    html.push_str(&escape(&old));
                    marked.push_str(&old);
                    continue;
                }
                let kind = if old.is_empty() {
                    n_ins += 1;
                    "insert"
                } else if new.is_empty() {
                    n_del += 1;
                    "delete"
                } else {
                    n_rep += 1;
                    "replace"
                };
                del_words += words(&ta, a0, a1);
                ins_words += words(&tb, b0, b1);
                if !old.is_empty() {
                    html.push_str("<del style=\"color:#b42318;background:#fee4e2;text-decoration:line-through\">");
                    html.push_str(&escape(&old));
                    html.push_str("</del>");
                    marked.push_str("[-");
                    marked.push_str(&old);
                    marked.push_str("-]");
                }
                if !new.is_empty() {
                    html.push_str("<ins style=\"color:#067647;background:#dcfae6;text-decoration:underline\">");
                    html.push_str(&escape(&new));
                    html.push_str("</ins>");
                    marked.push_str("{+");
                    marked.push_str(&new);
                    marked.push_str("+}");
                }
                let os = off(&ta, a0, a.len());
                let oe = if a1 > a0 { ta[a1 - 1].end } else { os };
                let ns = off(&tb, b0, b.len());
                let ne = if b1 > b0 { tb[b1 - 1].end } else { ns };
                let bs = os.saturating_sub(opt.context);
                let ae = (oe + opt.context).min(a.len());
                let before: String = a[bs..os].iter().collect();
                let after: String = a[oe..ae].iter().collect();
                let mut c = Map::new();
                c.insert("type".into(), json!(kind));
                c.insert("original".into(), json!(old));
                c.insert("revised".into(), json!(new));
                c.insert("original_start".into(), json!(os));
                c.insert("original_end".into(), json!(oe));
                c.insert("revised_start".into(), json!(ns));
                c.insert("revised_end".into(), json!(ne));
                c.insert("context_before".into(), json!(trim_context_start(&before, bs > 0)));
                c.insert("context_after".into(), json!(trim_context_end(&after, ae < a.len())));
                changes.push(Value::Object(c));
            }
        }
    }
    let html = html.replace("\r\n", "<br>").replace('\n', "<br>");

    let wa = ta.iter().filter(|t| t.kind == Kind::Word).count();
    let wb = tb.iter().filter(|t| t.kind == Kind::Word).count();
    let kept_a = wa - del_words.min(wa);
    let kept_b = wb - ins_words.min(wb);
    let similarity = if wa + wb == 0 { 1.0 } else { (kept_a + kept_b) as f64 / (wa + wb) as f64 };

    let lines = |t: &str| -> Vec<String> { t.lines().map(str::to_owned).collect() };
    let unified = if changes.is_empty() {
        String::new()
    } else if !within_budget(&lines(original), &lines(revised)) {
        warnings.push("the texts differ too much for a unified diff; unified is empty".into());
        String::new()
    } else {
        TextDiff::configure()
            .algorithm(Algorithm::Myers)
            .diff_lines(original, revised)
            .unified_diff()
            .context_radius(opt.context_lines)
            .header("original", "revised")
            .to_string()
    };

    Ok(json!({
        "changed": !changes.is_empty(),
        "similarity": (similarity * 10000.0).round() / 10000.0,
        "stats": {
            "unit": unit_name(unit),
            "original": wa,
            "revised": wb,
            "deleted": del_words,
            "inserted": ins_words,
            "changes": changes.len(),
            "replacements": n_rep,
            "insertions": n_ins,
            "deletions": n_del
        },
        "changes": changes,
        "html": html,
        "marked_text": marked,
        "unified": unified,
        "warnings": warnings
    }))
}

/// Context before a change: whitespace trimmed and, when it was cut short, started at a word.
fn unit_name(u: Unit) -> &'static str {
    match u {
        Unit::Word => "words",
        Unit::Char => "characters",
        Unit::Sentence => "sentences",
        Unit::Line => "lines",
    }
}

/// Myers' diff takes about (n + m) * d steps for d differences. The number of tokens found in one
/// text and not the other is a floor for d, so it tells in advance when a diff would take too long.
fn within_budget(a: &[String], b: &[String]) -> bool {
    const BUDGET: u64 = 400_000_000;
    let mut counts: std::collections::BTreeMap<&str, i64> = std::collections::BTreeMap::new();
    for k in a {
        *counts.entry(k.as_str()).or_insert(0) += 1;
    }
    for k in b {
        *counts.entry(k.as_str()).or_insert(0) -= 1;
    }
    let d: u64 = counts.values().map(|v| v.unsigned_abs()).sum();
    (a.len() + b.len()) as u64 * d <= BUDGET
}

fn trim_context_start(s: &str, cut: bool) -> String {
    let s = s.trim_start().trim_end();
    if cut {
        if let Some((i, _)) = s.char_indices().find(|(_, c)| c.is_whitespace()) {
            return s[i..].trim_start().to_owned();
        }
    }
    s.to_owned()
}

/// Context after a change: whitespace trimmed and, when it was cut short, ended at a word.
fn trim_context_end(s: &str, cut: bool) -> String {
    let s = s.trim_end();
    let s = s.trim_start();
    if cut {
        if let Some((i, _)) = s.char_indices().filter(|(_, c)| c.is_whitespace()).last() {
            return s[..i].trim_end().to_owned();
        }
    }
    s.to_owned()
}

fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(v: Value) -> Value {
        run(v.to_string().as_bytes())
    }
    fn rl(o: &str, r: &str) -> Value {
        go(json!({ "original": o, "revised": r }))["redline"].clone()
    }

    #[test]
    fn number_change_in_a_clause() {
        let r = rl("Payment is due within 30 days of the invoice date.", "Payment is due within 45 days of the invoice date.");
        assert_eq!(r["changes"].as_array().unwrap().len(), 1, "{r}");
        let c = &r["changes"][0];
        assert_eq!((c["type"].as_str(), c["original"].as_str(), c["revised"].as_str()), (Some("replace"), Some("30"), Some("45")));
        assert_eq!(c["original_start"], json!(22));
        assert_eq!(c["context_after"], json!("days of the invoice date."));
        assert!(r["html"].as_str().unwrap().contains("within <del style=\"color:#b42318;background:#fee4e2;text-decoration:line-through\">30</del><ins"), "{r}");
        assert_eq!(r["marked_text"], json!("Payment is due within [-30-]{+45+} days of the invoice date."));
    }

    #[test]
    fn identical_texts_have_no_changes() {
        let r = rl("Same text.\nTwo lines.", "Same text.\nTwo lines.");
        assert_eq!(r["changed"], json!(false));
        assert_eq!(r["similarity"], json!(1.0));
        assert_eq!(r["unified"], json!(""));
    }

    #[test]
    fn neighbouring_words_join_into_one_change() {
        let r = rl("The quick brown fox jumps.", "The slow red fox jumps.");
        assert_eq!(r["changes"].as_array().unwrap().len(), 1, "{r}");
        assert_eq!(r["changes"][0]["original"], json!("quick brown"));
        assert_eq!(r["changes"][0]["revised"], json!("slow red"));
    }

    #[test]
    fn insert_and_delete() {
        let r = rl("We will refund the order.", "We will not refund the order.");
        assert_eq!(r["changes"][0]["type"], json!("insert"));
        assert_eq!(r["changes"][0]["revised"], json!("not "), "{r}");
        let r = rl("Terms apply. Shipping is free.", "Terms apply.");
        assert_eq!(r["changes"][0]["type"], json!("delete"), "{r}");
        assert_eq!(r["stats"]["deleted"], json!(3));
    }

    #[test]
    fn whitespace_and_case_options() {
        let r = rl("Hello  world.\n", "Hello world.");
        assert_eq!(r["changed"], json!(false), "{r}");
        let r = go(json!({ "original": "Hello  world.", "revised": "Hello world.", "_options": { "whitespace": "exact" } }))["redline"].clone();
        assert_eq!(r["changed"], json!(true));
        let r = go(json!({ "original": "Acme Corp", "revised": "ACME corp", "_options": { "ignore_case": true } }))["redline"].clone();
        assert_eq!(r["changed"], json!(false));
        // a new paragraph is a change even with whitespace normalized
        let r = rl("One. Two.", "One.\n\nTwo.");
        assert_eq!(r["changed"], json!(true), "{r}");
    }

    #[test]
    fn numbers_and_contractions_stay_whole() {
        let r = rl("Total: $1,234.50 and we don't ship.", "Total: $1,284.50 and we do ship.");
        let ch = r["changes"].as_array().unwrap();
        assert_eq!(ch[0]["original"], json!("1,234.50"), "{r}");
        assert_eq!(ch[1]["original"], json!("don't"));
        assert_eq!(ch[1]["revised"], json!("do"));
    }

    #[test]
    fn sentence_and_line_modes() {
        let o = "Our SLA is 99.9%. Support runs 8am-8pm ET. Refunds take 5 days.";
        let r2 = "Our SLA is 99.9%. Support runs around the clock. Refunds take 5 days.";
        let r = go(json!({ "original": o, "revised": r2, "_options": { "by": "sentence" } }))["redline"].clone();
        assert_eq!(r["changes"].as_array().unwrap().len(), 1, "{r}");
        assert_eq!(r["changes"][0]["original"], json!("Support runs 8am-8pm ET."));
        assert_eq!(r["stats"]["unit"], json!("sentences"));
        let r = go(json!({ "original": "a\nb\nc\n", "revised": "a\nB\nc\n", "_options": { "by": "line" } }))["redline"].clone();
        assert_eq!(r["changes"][0]["original"], json!("b"), "{r}");
        assert!(r["unified"].as_str().unwrap().contains("-b\n+B"), "{r}");
    }

    #[test]
    fn html_is_escaped_and_newlines_kept() {
        let r = rl("a < b\nnext", "a <= b\nnext");
        let h = r["html"].as_str().unwrap();
        assert!(h.contains("&lt;") && h.contains("<br>") && !h.contains("a < b"), "{h}");
    }

    #[test]
    fn dotted_fields_errors_and_arrays() {
        let out = go(json!({ "doc": { "v1": "Net 30", "v2": "Net 60" }, "_options": { "original_field": "doc.v1", "revised_field": "doc.v2" } }));
        assert_eq!(out["redline"]["changes"][0]["revised"], json!("60"), "{out}");
        let out = go(json!({ "original": "x" }));
        assert_eq!(out["ok"], json!(false));
        assert!(out["error"].as_str().unwrap().contains("revised"));
        let out = go(json!({ "original": "x", "revised": "y", "_options": { "by": "paragraph" } }));
        assert_eq!(out["ok"], json!(false));
        let out = go(json!([{ "original": "a", "revised": "b" }, { "original": null, "revised": "new" }]));
        assert_eq!(out[1]["redline"]["changes"][0]["type"], json!("insert"), "{out}");
        assert!(go(json!("text"))["ok"] == json!(false));
    }

    #[test]
    fn unicode_offsets_are_characters() {
        let r = rl("Café crème — 5 €", "Café crème — 6 €");
        assert_eq!(r["changes"][0]["original_start"], json!(13), "{r}");
    }

    #[test]
    fn large_rewrite_is_fast_enough() {
        let o: String = (0..20000).map(|i| format!("word{} ", i % 997)).collect();
        let r: String = (0..20000).map(|i| format!("term{} ", i % 991)).collect();
        let out = rl(&o, &r);
        assert_eq!(out["changed"], json!(true));
        assert!(out["similarity"].as_f64().unwrap() < 0.1);
        assert!(!out["warnings"].as_array().unwrap().is_empty(), "{}", out["warnings"]);
        // a long text with a few edits is still compared word by word
        let edited = o.replacen("word5 ", "word5x ", 1).replacen("word900 ", "", 1);
        let out = rl(&o, &edited);
        assert_eq!(out["stats"]["unit"], json!("words"));
        assert_eq!(out["changes"].as_array().unwrap().len(), 2, "{}", out["changes"]);
        assert!(out["warnings"].as_array().unwrap().is_empty());
    }
}
