//! Neblex sandboxed module: find API keys, tokens, private keys and passwords in text, logs and
//! config files before they reach a ticket, a chat channel, a data table or an AI model.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the secret types and options.

use serde_json::{json, Value};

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
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(scan_record).collect()),
        Ok(v) => scan_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

const MAX_FINDINGS: usize = 200;

struct Options {
    fields: Vec<String>,
    redact: bool,
    types: Option<Vec<String>>,
    high_entropy: bool,
}

fn options(v: &Value) -> Options {
    let strs = |k: &str| v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect::<Vec<_>>());
    Options {
        fields: strs("fields").or_else(|| v.get("field").and_then(Value::as_str).map(|f| vec![f.to_owned()])).unwrap_or_else(|| vec!["text".into()]),
        redact: v.get("mode").and_then(Value::as_str) == Some("redact"),
        types: strs("types"),
        high_entropy: v.get("high_entropy").and_then(Value::as_bool).unwrap_or(false),
    }
}

struct Hit {
    kind: &'static str,
    confidence: &'static str,
    start: usize,
    end: usize,
}

/// Scans each field in `_options.fields` (default `text`) and adds `secrets` (kind, field, start, end,
/// confidence and a masked `preview`), `secret_count` and `has_secrets`. With `mode: "redact"` each secret
/// is replaced in place by `[REDACTED_<KIND>]`. The full secret is never returned.
/// Example: `{"text":"pwd=Wint3r!2026"}` gives one `labelled_secret` at 4..15, preview `Wint…26`.
fn scan_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = options(&m.remove("_options").unwrap_or(Value::Null));
    let mut list = Vec::new();
    let mut total = 0;
    for field in &opt.fields {
        let Some(text) = m.get(field).and_then(Value::as_str).map(str::to_owned) else { continue };
        let chars: Vec<char> = text.chars().collect();
        let mut hits = scan(&chars, opt.high_entropy);
        if let Some(t) = &opt.types {
            hits.retain(|h| t.iter().any(|x| x == h.kind));
        }
        for h in &hits {
            total += 1;
            if list.len() < MAX_FINDINGS {
                list.push(json!({
                    "field": field, "kind": h.kind, "confidence": h.confidence,
                    "start": h.start, "end": h.end, "preview": preview(&chars[h.start..h.end]),
                }));
            }
        }
        if opt.redact && !hits.is_empty() {
            let mut out = String::new();
            let mut at = 0;
            for h in &hits {
                out.extend(&chars[at..h.start]);
                out.push_str(&format!("[REDACTED_{}]", h.kind.to_uppercase()));
                at = h.end;
            }
            out.extend(&chars[at..]);
            m.insert(field.clone(), json!(out));
        }
    }
    m.insert("secret_count".into(), json!(total));
    m.insert("has_secrets".into(), json!(total > 0));
    if total > MAX_FINDINGS {
        m.insert("secrets_truncated".into(), json!(true));
    }
    m.insert("secrets".into(), Value::Array(list));
    m.insert("ok".into(), json!(true));
    Value::Object(m)
}

/// The first 4 and last 2 characters, so a person can tell which key leaked without seeing it.
fn preview(s: &[char]) -> String {
    if s.len() <= 10 {
        return "…".into();
    }
    let head: String = s[..4].iter().collect();
    let tail: String = s[s.len() - 2..].iter().collect();
    format!("{head}…{tail}")
}

fn is_b64url(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}
fn is_b64(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '='
}
fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn starts_at(s: &[char], i: usize, p: &str) -> bool {
    let p: Vec<char> = p.chars().collect();
    i + p.len() <= s.len() && s[i..i + p.len()] == p[..]
}
fn starts_at_ci(s: &[char], i: usize, p: &str) -> bool {
    let p: Vec<char> = p.chars().collect();
    i + p.len() <= s.len() && s[i..i + p.len()].iter().zip(&p).all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// Shannon entropy in bits per character.
fn entropy(s: &[char]) -> f64 {
    let mut counts: Vec<(char, usize)> = Vec::new();
    for c in s {
        match counts.iter_mut().find(|(x, _)| x == c) {
            Some(e) => e.1 += 1,
            None => counts.push((*c, 1)),
        }
    }
    let n = s.len() as f64;
    counts.iter().map(|(_, k)| {
        let p = *k as f64 / n;
        -p * p.log2()
    }).sum()
}

/// Example values and placeholders: `xxxx`, `****`, `<token>`, `${API_KEY}`, `{{secret}}`, `your_api_key`.
fn placeholder(v: &[char]) -> bool {
    let s: String = v.iter().collect::<String>().to_ascii_lowercase();
    let first = v.first().copied().unwrap_or(' ');
    if v.iter().all(|c| *c == first) || v.iter().filter(|c| **c == 'x' || **c == 'X' || **c == '*').count() * 2 >= v.len() {
        return true;
    }
    if s.starts_with('<') || s.starts_with("${") || s.starts_with("{{") || s.starts_with('%') || s.starts_with("$(") || s.starts_with('[') {
        return true;
    }
    ["your", "example", "placeholder", "changeme", "redacted", "dummy", "sample", "password", "secret", "token", "env.", "process.env", "getenv", "os.environ", "none", "null", "undefined", "true", "false"]
        .iter()
        .any(|w| s.starts_with(w) || s.ends_with(w) && s.len() < 16)
        || s.contains("example")
}

/// A prefix followed by a body of `ok` characters between `min` and `max` long.
fn prefixed(s: &[char], i: usize, prefixes: &[&str], ok: fn(char) -> bool, min: usize, max: usize) -> Option<usize> {
    if i > 0 && word_char(s[i - 1]) {
        return None;
    }
    for p in prefixes {
        if starts_at(s, i, p) {
            let b = i + p.chars().count();
            let mut e = b;
            while e < s.len() && ok(s[e]) && e - b < max {
                e += 1;
            }
            if e - b >= min && (e >= s.len() || !ok(s[e])) && !placeholder(&s[b..e]) {
                return Some(e);
            }
        }
    }
    None
}

const LABELS: [&str; 22] = [
    "client_secret", "client-secret", "clientsecret", "secret_key", "secret-key", "secretkey", "access_token", "access-token", "auth_token", "auth-token",
    "api_key", "api-key", "apikey", "private_key", "aws_secret_access_key", "password", "passwd", "pwd", "secret", "token", "passphrase", "credentials",
];

fn scan(s: &[char], high_entropy: bool) -> Vec<Hit> {
    let mut hits: Vec<Hit> = Vec::new();
    pass(s, &mut hits, false, false);
    pass(s, &mut hits, true, high_entropy);
    hits.sort_by_key(|h| h.start);
    hits
}

/// First pass: known formats. Second pass: labelled values and (optionally) high-entropy strings,
/// skipping anything the first pass found, so `token=ghp_...` is reported as a GitHub token.
fn pass(s: &[char], hits: &mut Vec<Hit>, generic: bool, high_entropy: bool) {
    let taken = |hits: &Vec<Hit>, i: usize| hits.iter().any(|h| i >= h.start && i < h.end);
    let mut i = 0;
    while i < s.len() {
        if taken(hits, i) {
            i += 1;
            continue;
        }
        let found: Option<(&'static str, &'static str, usize, usize)> = (|| {
            if generic {
                if let Some((a, b)) = labelled(s, i) {
                    if !hits.iter().any(|h| a < h.end && h.start < b) {
                        return Some(("labelled_secret", "medium", a, b));
                    }
                }
                if high_entropy {
                    if let Some(e) = entropy_token(s, i) {
                        return Some(("high_entropy_string", "low", i, e));
                    }
                }
                return None;
            }
            // Private key blocks: the whole block, header to footer.
            if starts_at(s, i, "-----BEGIN ") {
                let head: String = s[i..(i + 60).min(s.len())].iter().collect();
                if head.split("-----").nth(1).is_some_and(|h| h.contains("PRIVATE KEY")) {
                    let rest: String = s[i..].iter().collect();
                    let end = rest.find("-----END ").and_then(|e| rest[e + 9..].find("-----").map(|f| e + 9 + f + 5)).map(|b| rest[..b].chars().count()).unwrap_or(s.len() - i);
                    return Some(("private_key", "high", i, i + end));
                }
            }
            if let Some(e) = prefixed(s, i, &["AKIA", "ASIA", "ABIA", "ACCA"], |c| c.is_ascii_uppercase() || c.is_ascii_digit(), 16, 16) {
                return Some(("aws_access_key_id", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["github_pat_"], |c| c.is_ascii_alphanumeric() || c == '_', 60, 100) {
                return Some(("github_token", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["ghp_", "gho_", "ghu_", "ghs_", "ghr_"], |c| c.is_ascii_alphanumeric(), 36, 40) {
                return Some(("github_token", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["glpat-", "gldt-", "glrt-"], is_b64url, 20, 60) {
                return Some(("gitlab_token", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-", "xoxe-", "xapp-"], |c| c.is_ascii_alphanumeric() || c == '-', 20, 250) {
                return Some(("slack_token", "high", i, e));
            }
            if starts_at(s, i, "https://hooks.slack.com/services/") || starts_at(s, i, "https://hooks.slack.com/workflows/") {
                let mut e = i;
                while e < s.len() && !s[e].is_whitespace() && !matches!(s[e], '"' | '\'' | '<' | '>' | ')') {
                    e += 1;
                }
                if e - i > 45 {
                    return Some(("slack_webhook", "high", i, e));
                }
            }
            if starts_at(s, i, "https://") && (0..30).any(|k| starts_at(s, i + 8 + k, ".webhook.office.com/") || starts_at(s, i + 8 + k, "discord.com/api/webhooks/")) {
                let mut e = i;
                while e < s.len() && !s[e].is_whitespace() && !matches!(s[e], '"' | '\'' | '<' | '>' | ')') {
                    e += 1;
                }
                return Some(("webhook_url", "medium", i, e));
            }
            if let Some(e) = prefixed(s, i, &["sk_live_", "rk_live_"], |c| c.is_ascii_alphanumeric(), 16, 120) {
                return Some(("stripe_key", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["sk_test_", "rk_test_"], |c| c.is_ascii_alphanumeric(), 16, 120) {
                return Some(("stripe_test_key", "medium", i, e));
            }
            if let Some(e) = prefixed(s, i, &["whsec_"], |c| c.is_ascii_alphanumeric() || c == '+' || c == '/', 24, 80) {
                return Some(("webhook_signing_secret", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["AIza"], is_b64url, 35, 35) {
                return Some(("google_api_key", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["GOCSPX-"], is_b64url, 28, 28) {
                return Some(("google_oauth_client_secret", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["sk-ant-"], is_b64url, 40, 200) {
                return Some(("anthropic_api_key", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["sk-proj-", "sk-svcacct-", "sk-admin-"], is_b64url, 40, 250) {
                return Some(("openai_api_key", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["sk-"], |c| c.is_ascii_alphanumeric(), 48, 48) {
                return Some(("openai_api_key", "medium", i, e));
            }
            if let Some(e) = prefixed(s, i, &["npm_"], |c| c.is_ascii_alphanumeric(), 36, 36) {
                return Some(("npm_token", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["pypi-AgEIcHlwaS5vcmc"], is_b64url, 50, 300) {
                return Some(("pypi_token", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["shpat_", "shpss_", "shpca_", "shppa_"], |c| c.is_ascii_hexdigit(), 32, 32) {
                return Some(("shopify_token", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["dop_v1_", "doo_v1_"], |c| c.is_ascii_hexdigit(), 64, 64) {
                return Some(("digitalocean_token", "high", i, e));
            }
            if let Some(e) = prefixed(s, i, &["hf_"], |c| c.is_ascii_alphanumeric(), 34, 40) {
                return Some(("huggingface_token", "high", i, e));
            }
            if starts_at(s, i, "SG.") && (i == 0 || !word_char(s[i - 1])) {
                let mut e = i + 3;
                while e < s.len() && (is_b64url(s[e]) || s[e] == '.') {
                    e += 1;
                }
                let body: String = s[i + 3..e].iter().collect();
                let parts: Vec<&str> = body.split('.').collect();
                if parts.len() == 2 && parts[0].len() == 22 && parts[1].len() == 43 {
                    return Some(("sendgrid_api_key", "high", i, e));
                }
            }
            if let Some(e) = jwt(s, i) {
                return Some(("jwt", "medium", i, e));
            }
            if let Some((a, b)) = url_password(s, i) {
                return Some(("url_password", "high", a, b));
            }
            if let Some((a, b, kind)) = header_credential(s, i) {
                return Some((kind, "high", a, b));
            }
            None
        })();
        match found {
            Some((kind, conf, a, b)) => {
                hits.push(Hit { kind, confidence: conf, start: a, end: b });
                i = b.max(i + 1);
            }
            None => i += 1,
        }
    }
}

/// A JSON Web Token: three base64url parts whose header decodes to JSON with `alg`.
fn jwt(s: &[char], i: usize) -> Option<usize> {
    if !starts_at(s, i, "eyJ") || (i > 0 && is_b64url(s[i - 1])) {
        return None;
    }
    let mut e = i;
    let mut dots = 0;
    while e < s.len() && (is_b64url(s[e]) || s[e] == '.') {
        if s[e] == '.' {
            dots += 1;
        }
        e += 1;
    }
    let tok: String = s[i..e].iter().collect();
    let parts: Vec<&str> = tok.split('.').collect();
    if dots != 2 || parts.len() != 3 || parts[1].len() < 4 {
        return None;
    }
    let head = b64url_decode(parts[0])?;
    let head: Value = serde_json::from_slice(&head).ok()?;
    head.get("alg")?;
    Some(e)
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => continue,
            _ => return None,
        } as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

/// `scheme://user:password@host`: reports only the password.
fn url_password(s: &[char], i: usize) -> Option<(usize, usize)> {
    if !starts_at(s, i, "://") {
        return None;
    }
    let mut a = i + 3;
    let user_start = a;
    while a < s.len() && !matches!(s[a], ':' | '@' | '/' | ' ' | '\n' | '"' | '\'') {
        a += 1;
    }
    if a >= s.len() || s[a] != ':' || a == user_start {
        return None;
    }
    let p = a + 1;
    let mut b = p;
    while b < s.len() && !matches!(s[b], '@' | '/' | ' ' | '\n' | '"' | '\'' | '<' | '>') {
        b += 1;
    }
    if b >= s.len() || s[b] != '@' || b == p {
        return None;
    }
    // host:port has no @; user:password must be followed by @host.
    if placeholder(&s[p..b]) || s[p..b].iter().all(|c| c.is_ascii_digit()) && b - p <= 5 {
        return None;
    }
    Some((p, b))
}

/// `Authorization: Basic <base64>` and `Bearer <token>`: reports the credential.
fn header_credential(s: &[char], i: usize) -> Option<(usize, usize, &'static str)> {
    for (p, kind, min) in [("basic ", "basic_auth", 8usize), ("bearer ", "bearer_token", 20)] {
        if starts_at_ci(s, i, p) && (i == 0 || !s[i - 1].is_ascii_alphanumeric()) {
            let before: String = s[i.saturating_sub(30)..i].iter().collect::<String>().to_ascii_lowercase();
            if p == "basic " && !before.contains("authorization") {
                continue;
            }
            let a = i + p.len();
            let mut b = a;
            while b < s.len() && (is_b64(s[b]) || is_b64url(s[b]) || s[b] == '.' || s[b] == '~') {
                b += 1;
            }
            if b - a >= min && !placeholder(&s[a..b]) {
                return Some((a, b, kind));
            }
        }
    }
    None
}

/// `password = "..."`, `api_key: ...`, `Pwd=...;`: a secret-like label followed by a value. Reports the value.
fn labelled(s: &[char], i: usize) -> Option<(usize, usize)> {
    if i > 0 && (s[i - 1].is_ascii_alphanumeric()) {
        return None;
    }
    let label = LABELS.iter().find(|l| starts_at_ci(s, i, l))?;
    let mut a = i + label.len();
    // Allow a suffix such as `DB_PASSWORD` or `password_hash` only when it ends the label name.
    while a < s.len() && (s[a].is_ascii_alphanumeric() || s[a] == '_' || s[a] == '-') {
        a += 1;
    }
    let name: String = s[i..a].iter().collect::<String>().to_ascii_lowercase();
    if ["hash", "reset", "policy", "length", "expir", "field", "label", "hint", "_url", "_endpoint", "type", "manager", "count", "name"].iter().any(|w| name.contains(w)) {
        return None;
    }
    while a < s.len() && matches!(s[a], '"' | '\'' | ' ' | '\t') {
        a += 1;
    }
    if a >= s.len() || !matches!(s[a], ':' | '=') {
        return None;
    }
    a += 1;
    while a < s.len() && matches!(s[a], ' ' | '\t' | '"' | '\'' | '=') {
        a += 1;
    }
    let mut b = a;
    while b < s.len() && !s[b].is_whitespace() && !matches!(s[b], '"' | '\'' | ';' | ',' | '}' | ')' | '<' | '&') {
        b += 1;
    }
    // Sentence punctuation after the value ("password: required.") is not part of it.
    while b > a && matches!(s[b - 1], '.' | '!' | '?' | ':') {
        b -= 1;
    }
    let v = &s[a..b];
    if v.len() < 8 || placeholder(v) {
        return None;
    }
    // Plain words ("password: required", "token: expired") are not secrets: need a digit or symbol mix or high entropy.
    let classes = [v.iter().any(|c| c.is_ascii_lowercase()), v.iter().any(|c| c.is_ascii_uppercase()), v.iter().any(|c| c.is_ascii_digit()), v.iter().any(|c| !c.is_ascii_alphanumeric())]
        .iter()
        .filter(|x| **x)
        .count();
    if classes < 2 && entropy(v) < 3.5 {
        return None;
    }
    if v.iter().all(|c| c.is_ascii_alphabetic()) && v.len() < 16 {
        return None;
    }
    // Numbers and amounts ("tokens = **~$0.003**", "token: 1,250") are not secrets.
    if v.iter().filter(|c| c.is_ascii_alphanumeric()).all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((a, b))
}

/// Long base64 or hex-like strings with high entropy (off by default: hashes and ids also match).
fn entropy_token(s: &[char], i: usize) -> Option<usize> {
    if i > 0 && (is_b64(s[i - 1]) || is_b64url(s[i - 1])) {
        return None;
    }
    let mut e = i;
    while e < s.len() && (is_b64(s[e]) || is_b64url(s[e])) {
        e += 1;
    }
    let v = &s[i..e];
    if v.len() < 32 || v.len() > 200 {
        return None;
    }
    let hex = v.iter().all(|c| c.is_ascii_hexdigit());
    let mixed = v.iter().any(|c| c.is_ascii_digit()) && v.iter().any(|c| c.is_ascii_uppercase()) && v.iter().any(|c| c.is_ascii_lowercase());
    if !hex && !mixed {
        return None;
    }
    // Hex strings of hash lengths (MD5, SHA-1, SHA-256, SHA-512) are usually checksums.
    if hex && matches!(v.len(), 32 | 40 | 64 | 128) {
        return None;
    }
    let ent = entropy(v);
    if (hex && ent >= 3.5) || (!hex && ent >= 4.3) {
        return Some(e);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(v: Value) -> Value {
        run(serde_json::to_vec(&v).unwrap().as_slice())
    }
    fn kinds(out: &Value) -> Vec<String> {
        out["secrets"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap().to_owned()).collect()
    }
    // Test tokens are built at run time from pieces so that secret scanners on the source code
    // (GitHub push protection) don't mistake them for leaks. None of them is real.
    fn tok(prefix: &str, body: &str) -> String {
        format!("{prefix}{body}")
    }
    const B36: &str = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8";

    #[test]
    fn provider_tokens() {
        let text = format!(
            "aws {} gh {} slack {} stripe {} google {} npm {} anthropic {}",
            tok("AKIA", "Q7XM2PLK9RT4WZ3B"),
            tok("ghp_", B36),
            tok("xoxb-", "1234567890-0987654321-AbCdEfGhIjKlMnOp"),
            tok("sk_live_", "4eC39HqLyjWDarjtT1zdp7dc"),
            tok("AIza", "SyD-9tSrke72PouQMnMX-a7eZSW0jkFMBWY"),
            tok("npm_", B36),
            tok("sk-ant-", "api03-Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0FeDcBa-QwErTy")
        );
        let out = go(json!({ "text": text }));
        assert_eq!(kinds(&out), vec!["aws_access_key_id", "github_token", "slack_token", "stripe_key", "google_api_key", "npm_token", "anthropic_api_key"], "{out}");
        assert_eq!(out["secrets"][0]["preview"], json!("AKIA…3B"));
        assert_eq!(out["secrets"][0]["start"], json!(4));
        assert_eq!(out["has_secrets"], json!(true));
        // The full value is never in the output.
        assert!(!out["secrets"].to_string().contains(B36));
    }

    #[test]
    fn redact_mode() {
        let text = format!("token={} done", tok("ghp_", B36));
        let out = go(json!({ "text": text, "_options": { "mode": "redact" } }));
        assert_eq!(out["text"], json!("token=[REDACTED_GITHUB_TOKEN] done"));
    }

    #[test]
    fn private_key_block() {
        let text = "config:\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAvZ3k\nq9Jx==\n-----END RSA PRIVATE KEY-----\nnext";
        let out = go(json!({ "text": text, "_options": { "mode": "redact" } }));
        assert_eq!(kinds(&out), vec!["private_key"]);
        assert_eq!(out["text"], json!("config:\n[REDACTED_PRIVATE_KEY]\nnext"));
        // A public key or certificate is not a secret.
        let pubk = go(json!({ "text": "-----BEGIN PUBLIC KEY-----\nMIIBIjANBg\n-----END PUBLIC KEY-----" }));
        assert_eq!(pubk["secret_count"], json!(0));
    }

    #[test]
    fn urls_headers_and_labels() {
        let text = "DATABASE_URL=postgres://app:S3cr3t!Pass@db.internal:5432/prod\n\
                    curl -H 'Authorization: Bearer abcDEF123456ghiJKL789mno' https://api.example.com\n\
                    Authorization: Basic YWxhZGRpbjpvcGVuc2VzYW1l\n\
                    Server=tcp:sql1;Database=crm;User Id=svc;Password=Wint3r!2026;\n\
                    \"client_secret\": \"9f8e7d6c5b4a39281706f5e4d3c2b1a0\"";
        let out = go(json!({ "text": text, "_options": { "mode": "redact" } }));
        assert_eq!(kinds(&out), vec!["url_password", "bearer_token", "basic_auth", "labelled_secret", "labelled_secret"], "{out}");
        let t = out["text"].as_str().unwrap();
        assert!(t.contains("postgres://app:[REDACTED_URL_PASSWORD]@db.internal:5432/prod"), "{t}");
        assert!(t.contains("Password=[REDACTED_LABELLED_SECRET];"), "{t}");
    }

    #[test]
    fn jwt_is_found() {
        let jwt = tok("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9", ".eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c");
        let out = go(json!({ "text": format!("session {jwt}") }));
        assert_eq!(kinds(&out), vec!["jwt"]);
    }

    #[test]
    fn must_not_match() {
        let text = "Order AKIA123 shipped. AWS docs key AKIAIOSFODNN7EXAMPLE. password: required. Password reset link sent. token: expired. \
                    api_key = ${API_KEY} or <your-api-key> or xxxxxxxxxxxxxxxx or os.environ['TOKEN']. \
                    postgres://db.internal:5432/prod and https://example.com:8443/path. \
                    sha256 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08. \
                    The secret to good service is listening. ~800 tokens = **~$0.003**. password_policy: minimum12chars. \
                    ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx and Bearer of bad news.";
        let out = go(json!({ "text": text, "_options": { "high_entropy": true } }));
        assert_eq!(out["secret_count"], json!(0), "{out}");
        assert_eq!(out["has_secrets"], json!(false));
    }

    #[test]
    fn high_entropy_is_opt_in() {
        let text = "blob 7Hq2Lm9Zx4Kp8Wr3Tn6Yb1Vc5Jd0Fg2Ss8Qe4Ru";
        assert_eq!(go(json!({ "text": text }))["secret_count"], json!(0));
        let on = go(json!({ "text": text, "_options": { "high_entropy": true } }));
        assert_eq!(kinds(&on), vec!["high_entropy_string"], "{on}");
        assert_eq!(on["secrets"][0]["confidence"], json!("low"));
    }

    #[test]
    fn types_fields_arrays_errors() {
        let gh = tok("ghp_", B36);
        let out = go(json!([{ "a": format!("x {gh}"), "b": "pwd=Hunter2Hunter2!", "_options": { "fields": ["a", "b"], "types": ["labelled_secret"] } }, 7]));
        assert_eq!(kinds(&out[0]), vec!["labelled_secret"]);
        assert_eq!(out[0]["secrets"][0]["field"], json!("b"));
        assert_eq!(out[1]["ok"], json!(false));
        assert_eq!(run(b"{")["ok"], json!(false));
    }
}
