//! Neblex sandboxed module: pull labeled values ("Invoice No: 4411", "Total Due $1,250.00") and
//! simple aligned tables out of document text, such as text from pdf-to-json or an email body.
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
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(extract_record).collect()),
        Ok(v) => extract_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Number,
    Amount,
    Date,
}

struct Field {
    name: String,
    labels: Vec<String>,
    kind: Kind,
}

fn fields(v: Option<&Value>) -> Result<Vec<Field>, String> {
    let m = v.and_then(Value::as_object).ok_or("_options.fields is required: { \"name\": [\"label\", ...] } or { \"name\": { \"labels\": [...], \"type\": \"amount\" } }")?;
    let mut out = Vec::new();
    for (name, spec) in m {
        let (labels, kind) = match spec {
            Value::Array(a) => (a.clone(), "text"),
            Value::String(s) => (vec![json!(s)], "text"),
            Value::Object(o) => (
                o.get("labels").and_then(Value::as_array).cloned().unwrap_or_default(),
                o.get("type").and_then(Value::as_str).unwrap_or("text"),
            ),
            _ => return Err(format!("field '{name}': expected a list of labels or an object")),
        };
        let labels: Vec<String> = labels.iter().filter_map(|l| l.as_str()).map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect();
        if labels.is_empty() {
            return Err(format!("field '{name}': no labels"));
        }
        let kind = match kind {
            "number" => Kind::Number,
            "amount" => Kind::Amount,
            "date" => Kind::Date,
            "text" => Kind::Text,
            other => return Err(format!("field '{name}': unknown type '{other}'")),
        };
        out.push(Field { name: name.clone(), labels, kind });
    }
    Ok(out)
}

/// Reads `_options.field` (default `text`) and adds `fields` (name -> value), `found` (where each
/// value came from), `missing` and, with `"tables": true`, `tables`.
fn extract_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = m.remove("_options").unwrap_or(Value::Null);
    let field = opt.get("field").and_then(Value::as_str).unwrap_or("text").to_owned();
    let date_order = opt.get("date_order").and_then(Value::as_str).unwrap_or("").to_owned();
    let Some(text) = m.get(&field).and_then(Value::as_str).map(str::to_owned) else {
        m.insert("ok".into(), json!(false));
        m.insert("error".into(), json!(format!("field '{field}' is missing or not text")));
        return Value::Object(m);
    };
    let specs = if opt.get("fields").is_some() { fields(opt.get("fields")) } else { Ok(Vec::new()) };
    let specs = match specs {
        Ok(s) => s,
        Err(e) => {
            m.insert("ok".into(), json!(false));
            m.insert("error".into(), json!(e));
            return Value::Object(m);
        }
    };
    if !opt.get("keep_source").and_then(Value::as_bool).unwrap_or(false) {
        m.remove(&field);
    }
    let lines: Vec<&str> = text.lines().collect();
    // Every configured label: a value stops where another "Label:" starts on the same line.
    let all_labels: Vec<String> = specs.iter().flat_map(|f| f.labels.iter().cloned()).collect();
    let mut values = Map::new();
    let mut found = Map::new();
    let mut missing = Vec::new();
    for f in &specs {
        match find_value(&lines, f, &all_labels, &date_order) {
            Some((line, label, raw)) => {
                let v = typed(&raw, f.kind, &date_order);
                found.insert(f.name.clone(), json!({ "label": label, "line": line + 1, "raw": raw }));
                if v.is_null() {
                    missing.push(f.name.clone());
                }
                values.insert(f.name.clone(), v);
            }
            None => {
                values.insert(f.name.clone(), Value::Null);
                missing.push(f.name.clone());
            }
        }
    }
    m.insert("fields".into(), Value::Object(values));
    m.insert("found".into(), Value::Object(found));
    m.insert("missing".into(), json!(missing));
    if opt.get("tables").and_then(Value::as_bool).unwrap_or(false) {
        m.insert("tables".into(), Value::Array(tables(&lines)));
    }
    m.insert("ok".into(), json!(true));
    Value::Object(m)
}

/// The value for a field. Lines are read top to bottom and longer labels are tried first, in two
/// passes: a value on the label's own line wins over one below the label, so a "Total" column
/// heading does not hide the "Total" line at the end. A candidate that cannot be read as the
/// field's type is kept only when nothing better turns up.
fn find_value(lines: &[&str], f: &Field, all_labels: &[String], date_order: &str) -> Option<(usize, String, String)> {
    let mut sorted: Vec<&String> = f.labels.iter().collect();
    sorted.sort_by_key(|l| std::cmp::Reverse(l.chars().count()));
    let mut unreadable = None;
    for below in [false, true] {
        for (n, line) in lines.iter().enumerate() {
            let lower = line.to_lowercase();
            // Lowercasing can change byte lengths (rare non-ASCII); fall back to an ASCII match.
            let lower = if lower.len() == line.len() { lower } else { line.to_ascii_lowercase() };
            for label in &sorted {
                for p in label_positions(&lower, label) {
                    let end = p + label.len();
                    if inside_longer_label(&lower, p, end, all_labels) {
                        continue;
                    }
                    let hit = if below { value_below(lines, n, p, end, all_labels) } else { (!in_label_row(line, p, all_labels)).then(|| value_beside(line, end, f.kind, all_labels)).flatten().map(|v| (n, v)) };
                    let Some((at, raw)) = hit else { continue };
                    if !typed(&raw, f.kind, date_order).is_null() {
                        return Some((at, (*label).clone(), raw));
                    }
                    unreadable.get_or_insert((at, (*label).clone(), raw));
                }
            }
        }
    }
    unreadable
}

/// Where a label starts in a line, on word boundaries.
fn label_positions(lower: &str, label: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = lower[from..].find(label).map(|p| p + from) {
        let end = p + label.len();
        let before_ok = !lower[..p].chars().next_back().is_some_and(char::is_alphanumeric);
        let after_ok = !lower[end..].chars().next().is_some_and(char::is_alphanumeric) || label.ends_with(|c: char| !c.is_alphanumeric());
        if before_ok && after_ok {
            out.push(p);
        }
        from = end;
    }
    out
}

/// "date" inside "Due Date" belongs to the longer label, not to the field that lists "date".
fn inside_longer_label(lower: &str, start: usize, end: usize, all_labels: &[String]) -> bool {
    all_labels.iter().filter(|l| l.len() > end - start).any(|l| label_positions(lower, l).iter().any(|p| *p <= start && p + l.len() >= end))
}

/// The value on the label's own line, up to the next column or the next label.
fn value_beside(line: &str, end: usize, kind: Kind, all_labels: &[String]) -> Option<String> {
    let mut rest = strip_separators(&line[end..]);
    if matches!(kind, Kind::Amount | Kind::Number) {
        // "Sales Tax (8.25%): 41.20" and "Tax 8.25% 41.20": the rate is not the amount.
        while let Some(r) = after_percent(rest) {
            rest = strip_separators(r);
        }
        // "Total  USD  1,250.00": the currency can sit in a column of its own.
        if first_cell(rest).len() <= 4 && !first_cell(rest).contains(|c: char| c.is_ascii_digit()) {
            let next = rest.trim_start()[first_cell(rest).len()..].trim_start();
            if next.starts_with(|c: char| c.is_ascii_digit()) {
                return Some(format!("{} {}", first_cell(rest), first_cell(next)).trim().to_owned());
            }
        }
    }
    let value = cut_at_label(&first_cell(rest), all_labels);
    (!value.is_empty() && !is_label(&value, all_labels)).then_some(value)
}

/// What follows a leading "(8.25%)" or "8.25%".
fn after_percent(s: &str) -> Option<&str> {
    let t = s.trim_start();
    let (body, close) = match t.strip_prefix('(') {
        Some(b) => (b, true),
        None => (t, false),
    };
    let digits = body.trim_start().trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | ','));
    if digits.len() == body.trim_start().len() {
        return None;
    }
    let rest = digits.trim_start().strip_prefix('%')?;
    Some(if close { rest.trim_start().strip_prefix(')').unwrap_or(rest) } else { rest })
}

/// The value under a label. In a row of labels ("Invoice No   Invoice Date   PO Number") it is
/// the cell in the same column of the next line; a label alone takes the next line's first cell.
fn value_below(lines: &[&str], n: usize, p: usize, end: usize, all_labels: &[String]) -> Option<(usize, String)> {
    let line = lines[n];
    let head = cells(line);
    let k = cells(&line[..p]).len();
    let (at, next) = lines.iter().enumerate().skip(n + 1).find(|(_, l)| !l.trim().is_empty())?;
    let row = cells(next);
    let labels = head.iter().filter(|c| is_label(c, all_labels)).count();
    let value = if head.len() > 1 && labels > 1 {
        // A row of labels: only trust the column when both lines have the same cells.
        (row.len() == head.len()).then(|| row.get(k).cloned()).flatten()?
    } else if k == 0 && strip_separators(&line[end..]).trim().is_empty() || k == 0 && head.len() > 1 && is_label(&head[0], all_labels) {
        row.first().cloned()?
    } else {
        return None;
    };
    let value = cut_at_label(&value, all_labels);
    (!value.is_empty() && !is_label(&value, all_labels)).then_some((at, value))
}

/// True when the label at `p` is a cell of its own next to another label cell: a row of labels,
/// whose values are on the next line.
fn in_label_row(line: &str, p: usize, all_labels: &[String]) -> bool {
    let head = cells(line);
    let k = cells(&line[..p]).len();
    let label = |i: usize| head.get(i).is_some_and(|c| is_label(c, all_labels));
    label(k) && (label(k + 1) || k > 0 && label(k - 1))
}

/// True when a cell holds nothing but a configured label.
fn is_label(cell: &str, all_labels: &[String]) -> bool {
    let c = cell.trim().trim_end_matches([':', '.', ' ']).to_lowercase();
    all_labels.iter().any(|l| c == l.trim_end_matches([':', '.', ' ']))
}

/// The columns of a line: parts separated by two or more spaces or a tab.
fn cells(l: &str) -> Vec<String> {
    l.split('\t').flat_map(|p| p.split("  ")).map(str::trim).filter(|c| !c.is_empty()).map(str::to_owned).collect()
}

/// Drops what usually sits between a label and its value: spaces, ":", "#", ".", "-", "=" and
/// the words "no", "nr", "number".
fn strip_separators(s: &str) -> &str {
    let mut t = s;
    loop {
        let before = t;
        t = t.trim_start_matches([' ', '\t', ':', '#', '.', '-', '=', '\u{a0}']);
        let low = t.to_ascii_lowercase();
        for w in ["number", "no", "nr"] {
            if low.starts_with(w) && !low[w.len()..].chars().next().is_some_and(char::is_alphanumeric) {
                t = &t[w.len()..];
                break;
            }
        }
        if t == before {
            return t;
        }
    }
}

/// Text up to a gap of two or more spaces or a tab (the next column in aligned layouts).
fn first_cell(s: &str) -> String {
    let s = s.trim();
    let end = s.find("  ").into_iter().chain(s.find('\t')).min().unwrap_or(s.len());
    s[..end].trim().to_owned()
}

/// Cuts a value where another configured label followed by ":" starts, on a word boundary:
/// "INV-2026-0142 Invoice Date: Dec 9, 2026" with the label "invoice date" gives "INV-2026-0142".
/// Without the colon the text stays, so a company called "Total Supply" is not cut at "total".
fn cut_at_label(value: &str, all_labels: &[String]) -> String {
    let lower = value.to_ascii_lowercase();
    let mut cut = value.len();
    for label in all_labels {
        if label.len() != label.to_ascii_lowercase().len() {
            continue;
        }
        let mut from = 0;
        while let Some(p) = lower[from..].find(label.as_str()).map(|p| p + from) {
            let end = p + label.len();
            from = end;
            if p == 0 || p >= cut || lower[..p].chars().next_back().is_some_and(char::is_alphanumeric) {
                continue;
            }
            let after = lower[end..].trim_start_matches([' ', '.', '#']);
            let after = ["number", "no", "nr"].iter().find_map(|w| after.strip_prefix(w).filter(|r| !r.starts_with(char::is_alphanumeric))).unwrap_or(after).trim_start_matches([' ', '.', '#']);
            if after.starts_with(':') && (label.ends_with(|c: char| !c.is_alphanumeric()) || !lower[end..].starts_with(char::is_alphanumeric)) {
                cut = p;
                break;
            }
        }
    }
    value[..cut].trim_end_matches([' ', ',', ';', '|', '/']).trim().to_owned()
}

fn typed(raw: &str, kind: Kind, date_order: &str) -> Value {
    match kind {
        Kind::Text => json!(raw),
        Kind::Number => number(raw).map(|n| json!(n)).unwrap_or(Value::Null),
        Kind::Amount => match number(raw) {
            Some(n) => match currency(raw) {
                Some(c) => json!({ "amount": n, "currency": c }),
                None => json!({ "amount": n, "currency": null }),
            },
            None => Value::Null,
        },
        Kind::Date => date(raw, date_order).map(|d| json!(d)).unwrap_or(Value::Null),
    }
}

/// The first number in the text: "$1,250.00" -> 1250.0, "1.234,56 EUR" -> 1234.56, "(500)" -> -500.0.
/// The last separator is the decimal mark when 1 or 2 digits follow it.
pub fn number(raw: &str) -> Option<f64> {
    let chars: Vec<char> = raw.chars().collect();
    let start = chars.iter().position(|c| c.is_ascii_digit())?;
    let mut end = start;
    while end < chars.len() && (chars[end].is_ascii_digit() || ((matches!(chars[end], ',' | '.' | ' ' | '\'')) && chars.get(end + 1).is_some_and(char::is_ascii_digit))) {
        end += 1;
    }
    let t: String = chars[start..end].iter().filter(|c| !matches!(c, ' ' | '\'')).collect();
    let neg = chars[..start].iter().rev().take(3).any(|c| *c == '-' || *c == '(') || chars.get(end) == Some(&'-');
    let last = t.rfind([',', '.']);
    let (int, frac) = match last {
        Some(p) if (1..=2).contains(&(t.len() - p - 1)) => (&t[..p], &t[p + 1..]),
        _ => (&t[..], ""),
    };
    let int: String = int.chars().filter(char::is_ascii_digit).collect();
    let v: f64 = format!("{}.{}", if int.is_empty() { "0" } else { &int }, if frac.is_empty() { "0" } else { frac }).parse().ok()?;
    Some(if neg { -v } else { v })
}

fn currency(raw: &str) -> Option<&'static str> {
    let up = raw.to_uppercase();
    for code in ["USD", "EUR", "GBP", "CAD", "AUD", "CHF", "JPY", "MXN", "BRL", "INR", "SEK", "NOK", "DKK", "PLN"] {
        if up.split(|c: char| !c.is_ascii_alphabetic()).any(|w| w == code) {
            return Some(code);
        }
    }
    for (sym, code) in [("€", "EUR"), ("£", "GBP"), ("¥", "JPY"), ("₹", "INR"), ("$", "USD")] {
        if raw.contains(sym) {
            return Some(code);
        }
    }
    None
}

/// ISO dates, month-name dates and numeric dates (with `date_order` "mdy" or "dmy" when ambiguous).
pub fn date(raw: &str, order: &str) -> Option<String> {
    let valid = |y: u32, m: u32, d: u32| {
        let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        (1..=12).contains(&m) && d >= 1 && d <= days[m as usize - 1]
    };
    let fmt = |y: u32, m: u32, d: u32| valid(y, m, d).then(|| format!("{y:04}-{m:02}-{d:02}"));
    let tokens: Vec<String> = raw.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).map(str::to_lowercase).collect();
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let month = |t: &str| (t.len() >= 3 && t.chars().all(|c| c.is_ascii_alphabetic())).then(|| MONTHS.iter().position(|m| t.starts_with(m))).flatten().map(|i| i as u32 + 1);
    let num = |t: &str| t.trim_end_matches(|c: char| c.is_ascii_alphabetic()).parse::<u32>().ok().filter(|_| t.starts_with(|c: char| c.is_ascii_digit()));
    for w in tokens.windows(3) {
        let (a, b, c) = (&w[0], &w[1], &w[2]);
        if a.len() == 4 && a.chars().all(|c| c.is_ascii_digit()) {
            if let (Some(y), Some(m), Some(d)) = (num(a), num(b), num(c)) {
                return fmt(y, m, d);
            }
        }
        if let (Some(m), Some(d), Some(y)) = (month(a), num(b), num(c)) {
            if c.len() == 4 {
                return fmt(y, m, d);
            }
        }
        if let (Some(d), Some(m), Some(y)) = (num(a), month(b), num(c)) {
            if c.len() == 4 {
                return fmt(y, m, d);
            }
        }
        if let (Some(x), Some(z), Some(y)) = (num(a), num(b), num(c)) {
            if c.len() == 4 && a.len() <= 2 && b.len() <= 2 {
                let (md, dm) = (valid(y, x, z), valid(y, z, x));
                return match (md, dm, order) {
                    (true, false, _) | (true, true, "mdy") => fmt(y, x, z),
                    (false, true, _) | (true, true, "dmy") => fmt(y, z, x),
                    (true, true, _) if x == z => fmt(y, x, z),
                    _ => None,
                };
            }
        }
    }
    None
}

/// Aligned text tables: a header line followed by at least 2 rows with the same columns, separated
/// by 2+ spaces or tabs. Each row is matched to the header by position; a missing last cell is null.
/// Lines of "Label: value" pairs are not tables.
fn tables(lines: &[&str]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let head = cells(lines[i]);
        // A header is mostly words: not numbers, and not "Label: value" pairs.
        let labelled = |c: &Vec<String>| c.iter().any(|x| x.contains(": ") || x.ends_with(':'));
        if head.len() < 2 || labelled(&head) || head.iter().any(|h| h.chars().filter(char::is_ascii_digit).count() > h.len() / 2) {
            i += 1;
            continue;
        }
        let mut rows = Vec::new();
        let mut j = i + 1;
        while j < lines.len() {
            let c = cells(lines[j]);
            // Rows have the header's columns (the last may be empty).
            if c.len() + 1 < head.len() || c.len() > head.len() || labelled(&c) {
                break;
            }
            let mut row = Map::new();
            for (k, h) in head.iter().enumerate() {
                row.insert(h.clone(), c.get(k).map(|v| json!(v)).unwrap_or(Value::Null));
            }
            rows.push(Value::Object(row));
            j += 1;
        }
        if rows.len() >= 2 {
            out.push(json!({ "line": i + 1, "columns": head, "rows": rows }));
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const INVOICE: &str = "ACME SUPPLY CO.                      INVOICE\n\
Invoice No: INV-2026-0091            Invoice Date: Nov 3, 2026\n\
PO Number: 45-1180                   Due Date: 03/12/2026\n\
Bill To:\n\
Globex Corporation\n\
\n\
Item          Description          Qty    Unit Price    Amount\n\
WID-9         Widget, blue           2        500.00   1,000.00\n\
BLT-2         Bolt pack              5         50.00     250.00\n\
\n\
Subtotal:   1,250.00\n\
Total Due:  USD 1,250.00\n";

    fn opts() -> Value {
        json!({
            "fields": {
                "invoice_number": ["invoice no", "invoice number", "invoice #"],
                "invoice_date": { "labels": ["invoice date"], "type": "date" },
                "due_date": { "labels": ["due date"], "type": "date" },
                "po_number": ["po number", "purchase order", "po"],
                "bill_to": ["bill to"],
                "total": { "labels": ["total due", "amount due", "total"], "type": "amount" },
                "tax": { "labels": ["tax", "vat"], "type": "amount" }
            },
            "date_order": "dmy",
            "tables": true
        })
    }

    #[test]
    fn invoice_fields() {
        let out = run(serde_json::to_vec(&json!({ "text": INVOICE, "_options": opts() })).unwrap().as_slice());
        let f = &out["fields"];
        assert_eq!(f["invoice_number"], json!("INV-2026-0091"));
        assert_eq!(f["invoice_date"], json!("2026-11-03"));
        assert_eq!(f["due_date"], json!("2026-12-03"));
        assert_eq!(f["po_number"], json!("45-1180"));
        assert_eq!(f["bill_to"], json!("Globex Corporation"));
        assert_eq!(f["total"], json!({ "amount": 1250.0, "currency": "USD" }));
        assert_eq!(f["tax"], Value::Null);
        assert_eq!(out["missing"], json!(["tax"]));
        assert_eq!(out["found"]["total"]["line"], json!(12));
    }

    #[test]
    fn aligned_table() {
        let out = run(serde_json::to_vec(&json!({ "text": INVOICE, "_options": opts() })).unwrap().as_slice());
        let t = &out["tables"][0];
        assert_eq!(t["columns"], json!(["Item", "Description", "Qty", "Unit Price", "Amount"]));
        assert_eq!(t["rows"][1], json!({ "Item": "BLT-2", "Description": "Bolt pack", "Qty": "5", "Unit Price": "50.00", "Amount": "250.00" }));
        assert_eq!(out["tables"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn numbers_dates_and_labels() {
        assert_eq!(number("$1,250.00"), Some(1250.0));
        assert_eq!(number("1.234,56 EUR"), Some(1234.56));
        assert_eq!(number("(500.00)"), Some(-500.0));
        assert_eq!(number("1,234"), Some(1234.0));
        assert_eq!(date("2026-11-03", ""), Some("2026-11-03".into()));
        assert_eq!(date("3 March 2026", ""), Some("2026-03-03".into()));
        assert_eq!(date("04/03/2026", ""), None);
        assert_eq!(date("25/03/2026", ""), Some("2026-03-25".into()));
        // "total" must not match inside "subtotal", and "po" not inside "report".
        let out = run(br#"{"text": "Report 7\nSubtotal: 10.00\nTotal: 12.00", "_options": {"fields": {"total": {"labels": ["total"], "type": "number"}, "po": ["po"]}}}"#);
        assert_eq!(out["fields"]["total"], json!(12.0));
        assert_eq!(out["fields"]["po"], Value::Null);
    }

    #[test]
    fn columns_joined_by_one_space() {
        // PDF text often joins two columns with a single space instead of an aligned gap.
        let text = "INVOICE\nInvoice No: INV-2026-0142 Invoice Date: Dec 9, 2026\nPO Number: 45-2207 Due Date: Jan 8, 2027\nBill To:\nAcme Test Co.\nTotal Due: USD 1,250.00";
        let out = run(serde_json::to_vec(&json!({ "text": text, "_options": opts() })).unwrap().as_slice());
        let f = &out["fields"];
        assert_eq!(f["invoice_number"], json!("INV-2026-0142"));
        assert_eq!(f["invoice_date"], json!("2026-12-09"));
        assert_eq!(f["po_number"], json!("45-2207"));
        assert_eq!(f["due_date"], json!("2027-01-08"));
        assert_eq!(f["bill_to"], json!("Acme Test Co."));
        assert_eq!(out["found"]["invoice_number"]["raw"], json!("INV-2026-0142"));
        // A label word without a colon is part of the value.
        let out = run(br#"{"text": "Vendor: Total Supply Due Date Pending", "_options": {"fields": {"vendor": ["vendor"], "due": ["due date"]}}}"#);
        assert_eq!(out["fields"]["vendor"], json!("Total Supply Due Date Pending"));
        // "Invoice No.:" style labels cut too.
        assert_eq!(cut_at_label("A-1 Invoice No.: 7", &["invoice".into()]), "A-1");
    }

    #[test]
    fn real_invoice_layouts() {
        let o = json!({ "date_order": "mdy", "fields": {
            "number": ["invoice no", "invoice #"], "date": { "labels": ["invoice date", "date"], "type": "date" }, "due": { "labels": ["due date", "due"], "type": "date" },
            "po": ["purchase order"], "tax": { "labels": ["sales tax", "tax"], "type": "amount" }, "total": { "labels": ["total due", "total"], "type": "amount" } } });
        let read = |t: &str| run(serde_json::to_vec(&json!({ "text": t, "_options": o })).unwrap().as_slice())["fields"].clone();
        // Labels in a row with their values below, a "Total" column heading, and a tax rate.
        let f = read("INVOICE\nInvoice No  Invoice Date  Due Date  Purchase Order  Terms\nA-17  17-Feb-2026  19-Mar-2026  PO-9  Net 30\nItem  Qty  Total\nBolt  2  9.60\nNut  1  1.00\nSales Tax (5.5%):  0.58\nTotal:  11.18");
        assert_eq!(f["number"], json!("A-17"));
        assert_eq!(f["date"], json!("2026-02-17"));
        assert_eq!(f["due"], json!("2026-03-19"));
        assert_eq!(f["po"], json!("PO-9"));
        assert_eq!(f["tax"]["amount"], json!(0.58));
        assert_eq!(f["total"]["amount"], json!(11.18));
        // "date" in "Due Date" is not the invoice date; "Total Due" is not a due date.
        let f = read("Due Date: 03/19/2026\nTotal Due  USD  1,250.00\nTax 8.25% 41.20");
        assert_eq!(f["date"], Value::Null);
        assert_eq!(f["due"], json!("2026-03-19"));
        assert_eq!(f["total"], json!({ "amount": 1250.0, "currency": "USD" }));
        assert_eq!(f["tax"]["amount"], json!(41.2));
        // A row of labels whose values do not line up is left for review.
        assert_eq!(read("Invoice No  Invoice Date  Purchase Order\nA-17  17-Feb-2026")["number"], Value::Null);
    }

    #[test]
    fn errors() {
        assert_eq!(run(br#"{"text": "x", "_options": {"fields": {"a": {"labels": ["a"], "type": "money"}}}}"#)["ok"], json!(false));
        assert_eq!(run(br#"{"body": "x"}"#)["ok"], json!(false));
    }
}
