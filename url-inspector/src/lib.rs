//! Neblex sandboxed module: pull the links out of an email, a ticket or a web page and flag the ones
//! that are built to mislead: lookalike domains, link text that names a different site, `user@host`
//! tricks, numeric IP hosts, shorteners, dangerous schemes and redirects.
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
        Ok(Value::Array(items)) => Value::Array(items.into_iter().map(inspect_record).collect()),
        Ok(v) => inspect_record(v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

const MAX_URLS: usize = 500;
const SEV: [&str; 4] = ["none", "low", "medium", "high"];

struct Options {
    fields: Vec<String>,
    html: Option<bool>,
    trusted: Vec<String>,
}

fn options(v: &Value) -> Options {
    let strs = |k: &str| v.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_ascii_lowercase())).collect::<Vec<_>>());
    Options {
        fields: v
            .get("fields")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .or_else(|| v.get("field").and_then(Value::as_str).map(|f| vec![f.to_owned()]))
            .unwrap_or_else(|| vec!["text".into()]),
        html: match v.get("format").and_then(Value::as_str) {
            Some("html") => Some(true),
            Some("text") => Some(false),
            _ => None,
        },
        trusted: strs("trusted_domains").unwrap_or_default(),
    }
}

/// Finds every URL in the fields named in `_options.fields` (default `text`; a field holding a single
/// URL works too) and adds `urls` (each with host, domain, findings and a defanged form), `url_count`
/// and `risk` (none, low, medium, high).
/// Example: `<a href="http://paypa1-login.example">https://paypal.com</a>` gives `link_text_mismatch` (high).
fn inspect_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = options(&m.remove("_options").unwrap_or(Value::Null));
    let mut found: Vec<(String, Option<String>, String)> = Vec::new(); // (url, link text, field)
    for field in &opt.fields {
        let Some(text) = m.get(field).and_then(Value::as_str).map(str::to_owned) else { continue };
        let html = opt.html.unwrap_or_else(|| looks_like_html(&text));
        let mut seen_in_html: Vec<String> = Vec::new();
        if html {
            for (u, t) in html_links(&text) {
                seen_in_html.push(u.clone());
                // Link text that is itself a URL is shown, not followed: don't list it on its own.
                if let Some(t) = &t {
                    seen_in_html.extend(text_urls(t));
                }
                found.push((u, t, field.clone()));
            }
        }
        let plain = if html { strip_tags(&text) } else { text.clone() };
        for u in text_urls(&plain) {
            if !seen_in_html.iter().any(|s| s == &u) {
                found.push((u, None, field.clone()));
            }
        }
    }
    let mut urls: Vec<Value> = Vec::new();
    let mut worst = 0u8;
    let mut keys: Vec<(String, Option<String>)> = Vec::new();
    for (u, text, field) in found {
        if keys.iter().any(|(k, t)| *k == u && *t == text) {
            continue;
        }
        keys.push((u.clone(), text.clone()));
        if urls.len() >= MAX_URLS {
            break;
        }
        let (v, sev) = inspect(&u, text.as_deref(), &field, &opt);
        worst = worst.max(sev);
        urls.push(v);
    }
    m.insert("url_count".into(), json!(urls.len()));
    m.insert("urls".into(), Value::Array(urls));
    m.insert("risk".into(), json!(SEV[worst as usize]));
    m.insert("ok".into(), json!(true));
    Value::Object(m)
}

fn looks_like_html(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    l.contains("<a ") || l.contains("href=") || l.contains("<html") || l.contains("<body") || l.contains("<div") || l.contains("<p>")
}

// ---------- extraction ----------

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&nbsp;", " ")
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(p) = lower[from..].find(name) {
        let at = from + p;
        let ok_before = at > 0 && lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = lower[at + name.len()..].trim_start();
        if ok_before && rest.starts_with('=') {
            let v = rest[1..].trim_start();
            let off = lower.len() - v.len();
            let raw = &tag[off..];
            let val = match raw.chars().next() {
                Some(q @ ('"' | '\'')) => raw[1..].split(q).next().unwrap_or(""),
                _ => raw.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or(""),
            };
            return Some(decode_entities(val.trim()));
        }
        from = at + name.len();
    }
    None
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(&out)
}

/// `<a href>` links with their visible text, plus `src`, `action` and `formaction` targets.
fn html_links(s: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let lower = s.to_ascii_lowercase();
    let mut i = 0;
    while let Some(p) = lower[i..].find('<') {
        let start = i + p;
        let Some(e) = lower[start..].find('>') else { break };
        let tag = &s[start..start + e + 1];
        let tl = &lower[start..start + e + 1];
        i = start + e + 1;
        if tl.starts_with("<a ") || tl.starts_with("<a\n") || tl.starts_with("<area ") {
            if let Some(h) = attr(tag, "href") {
                let close = lower[i..].find("</a").map(|c| i + c).unwrap_or(i);
                let text = strip_tags(&s[i..close]);
                let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if !h.is_empty() && !h.starts_with('#') && !h.to_ascii_lowercase().starts_with("mailto:") && !h.to_ascii_lowercase().starts_with("tel:") {
                    out.push((h, if text.is_empty() { None } else { Some(text) }));
                }
            }
        } else {
            for a in ["action", "formaction"] {
                if let Some(h) = attr(tag, a) {
                    if h.contains("://") || h.to_ascii_lowercase().starts_with("javascript:") {
                        out.push((h, None));
                    }
                }
            }
            if tl.starts_with("<iframe") || tl.starts_with("<script") || tl.starts_with("<embed") {
                if let Some(h) = attr(tag, "src") {
                    if h.contains("://") {
                        out.push((h, None));
                    }
                }
            }
        }
    }
    out
}

/// Turns defanged indicators back into URLs: `hxxp://`, `[.]`, `(.)`, `[dot]`, `[:]`, `[://]`.
fn refang(s: &str) -> String {
    let mut t = s.to_owned();
    for (a, b) in [("[.]", "."), ("(.)", "."), ("{.}", "."), ("[dot]", "."), ("(dot)", "."), ("[:]", ":"), ("[://]", "://"), ("[/]", "/")] {
        t = t.replace(a, b);
    }
    for (a, b) in [("hxxps://", "https://"), ("hxxp://", "http://"), ("hXXps://", "https://"), ("hXXp://", "http://"), ("HXXPS://", "https://"), ("HXXP://", "http://"), ("fxp://", "ftp://")] {
        t = t.replace(a, b);
    }
    t
}

fn text_urls(s: &str) -> Vec<String> {
    let s = refang(s);
    let chars: Vec<char> = s.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let starts = |i: usize, p: &str| p.chars().enumerate().all(|(k, c)| lower.get(i + k) == Some(&c));
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let boundary = i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '.' || chars[i - 1] == '/');
        let scheme = ["https://", "http://", "ftp://", "file://", "javascript:", "data:text/html"].iter().find(|p| starts(i, p));
        let www = boundary && starts(i, "www.");
        if boundary && (scheme.is_some() || www) {
            let mut e = i;
            while e < chars.len() && !chars[e].is_whitespace() && !matches!(chars[e], '<' | '>' | '"' | '\'' | '`' | '|') {
                e += 1;
            }
            // Trailing punctuation belongs to the sentence; a closing bracket only if it has no opener.
            while e > i {
                let c = chars[e - 1];
                let opens = chars[i..e].iter().filter(|x| **x == '(').count();
                let closes = chars[i..e].iter().filter(|x| **x == ')').count();
                if matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ']' | '}' | '*' | '_') || c == ')' && closes > opens {
                    e -= 1;
                } else {
                    break;
                }
            }
            let u: String = chars[i..e].iter().collect();
            if u.len() > 8 {
                out.push(if www { format!("http://{u}") } else { u });
            }
            i = e.max(i + 1);
            continue;
        }
        i += 1;
    }
    out
}

// ---------- parsing ----------

struct Parsed {
    scheme: String,
    userinfo: Option<String>,
    host: String,
    port: Option<String>,
    query: String,
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (b.get(i + 1).and_then(|c| (*c as char).to_digit(16)), b.get(i + 2).and_then(|c| (*c as char).to_digit(16))) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse(u: &str) -> Option<Parsed> {
    let (scheme, rest) = u.split_once(':')?;
    let scheme = scheme.to_ascii_lowercase();
    let rest = rest.trim_start_matches(['/', '\\']);
    if !rest.is_empty() && !u[scheme.len() + 1..].starts_with("//") && !u[scheme.len() + 1..].starts_with("\\\\") {
        // javascript:, data:, mailto: and the like have no host.
        return Some(Parsed { scheme, userinfo: None, host: String::new(), port: None, query: String::new() });
    }
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let tail = &rest[end..];
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((a, b)) => (Some(a.to_owned()), b),
        None => (None, authority),
    };
    let (host, port) = if hostport.starts_with('[') {
        match hostport.find(']') {
            Some(p) => (hostport[..=p].to_owned(), hostport[p + 1..].strip_prefix(':').map(str::to_owned)),
            None => (hostport.to_owned(), None),
        }
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h.to_owned(), if p.is_empty() { None } else { Some(p.to_owned()) }),
            _ => (hostport.to_owned(), None),
        }
    };
    let query = tail.split_once('?').map(|(_, q)| q.split('#').next().unwrap_or("").to_owned()).unwrap_or_default();
    Some(Parsed { scheme, userinfo, host: host.trim_end_matches('.').to_owned(), port, query })
}

// ---------- punycode (RFC 3492) ----------

fn punycode_decode(input: &str) -> Option<String> {
    let (base, ext) = match input.rfind('-') {
        Some(p) => (&input[..p], &input[p + 1..]),
        None => ("", input),
    };
    let mut out: Vec<char> = base.chars().collect();
    let (mut n, mut i, mut bias) = (128u32, 0u32, 72u32);
    let mut it = ext.bytes().peekable();
    while it.peek().is_some() {
        let old_i = i;
        let mut w = 1u32;
        let mut k = 36u32;
        loop {
            let c = it.next()?;
            let d = match c {
                b'a'..=b'z' => c - b'a',
                b'A'..=b'Z' => c - b'A',
                b'0'..=b'9' => c - b'0' + 26,
                _ => return None,
            } as u32;
            i = i.checked_add(d.checked_mul(w)?)?;
            let t = if k <= bias { 1 } else if k >= bias + 26 { 26 } else { k - bias };
            if d < t {
                break;
            }
            w = w.checked_mul(36 - t)?;
            k += 36;
        }
        let len = out.len() as u32 + 1;
        let mut delta = if old_i == 0 { (i - old_i) / 700 } else { (i - old_i) / 2 };
        delta += delta / len;
        let mut kk = 0;
        while delta > 455 {
            delta /= 35;
            kk += 36;
        }
        bias = kk + (36 * delta) / (delta + 38);
        n = n.checked_add(i / len)?;
        i %= len;
        out.insert(i as usize, char::from_u32(n)?);
        i += 1;
    }
    Some(out.into_iter().collect())
}

fn unicode_host(host: &str) -> String {
    host.split('.')
        .map(|l| {
            if l.len() > 4 && l[..4].eq_ignore_ascii_case("xn--") {
                punycode_decode(&l[4..].to_ascii_lowercase()).unwrap_or_else(|| l.to_owned())
            } else {
                l.to_lowercase()
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

// ---------- lookalikes ----------

fn latin_lookalike(c: char) -> Option<char> {
    Some(match c {
        'а' => 'a', 'в' => 'b', 'е' => 'e', 'о' => 'o', 'р' => 'p', 'с' => 'c', 'у' => 'y', 'х' => 'x', 'і' => 'i', 'ј' => 'j', 'ѕ' => 's', 'һ' => 'h',
        'ԁ' => 'd', 'ԛ' => 'q', 'ԝ' => 'w', 'ү' => 'y', 'ӏ' => 'l', 'ɡ' => 'g', 'ο' => 'o', 'α' => 'a', 'ν' => 'v', 'ρ' => 'p', 'ι' => 'i', 'κ' => 'k', 'υ' => 'u',
        'ạ' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a', 'ė' | 'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ẹ' => 'e', 'ì' | 'í' | 'î' | 'ï' | 'ı' | 'ị' => 'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ọ' | 'ō' => 'o', 'ù' | 'ú' | 'û' | 'ü' | 'ụ' | 'ū' => 'u', 'ç' | 'ć' | 'č' => 'c', 'ñ' | 'ń' => 'n', 'ś' | 'š' => 's',
        'ý' | 'ÿ' => 'y', 'ž' | 'ż' | 'ź' => 'z', 'ł' => 'l', 'đ' | 'ď' => 'd', 'ğ' => 'g', 'ř' => 'r', 'ť' => 't',
        _ => return None,
    })
}

#[derive(PartialEq, Clone, Copy)]
enum Script {
    Ascii,
    LatinExt,
    Cyrillic,
    Greek,
    Other,
}

fn script(c: char) -> Script {
    let u = c as u32;
    if c.is_ascii() {
        Script::Ascii
    } else if (0xC0..=0x24F).contains(&u) || (0x1E00..=0x1EFF).contains(&u) {
        Script::LatinExt
    } else if (0x400..=0x52F).contains(&u) {
        Script::Cyrillic
    } else if (0x370..=0x3FF).contains(&u) {
        Script::Greek
    } else {
        Script::Other
    }
}

/// The ASCII reading of a label when it uses lookalike letters, if it is a homograph:
/// Latin mixed with Cyrillic or Greek, or a whole label of lookalikes under an ASCII top-level domain.
fn homograph(label: &str, tld_ascii: bool) -> Option<String> {
    let cs: Vec<char> = label.chars().collect();
    let has_ascii = cs.iter().any(|c| c.is_ascii_alphabetic());
    let has_cg = cs.iter().any(|c| matches!(script(*c), Script::Cyrillic | Script::Greek));
    let all_look = cs.iter().all(|c| c.is_ascii() || latin_lookalike(*c).is_some()) && cs.iter().any(|c| !c.is_ascii());
    let skeleton: String = cs.iter().map(|c| latin_lookalike(*c).unwrap_or(*c)).collect();
    if (has_ascii && has_cg) || (tld_ascii && has_cg && all_look) {
        return Some(skeleton);
    }
    None
}

// ---------- domains ----------

const SECOND_LEVEL: [&str; 30] = [
    "co.uk", "org.uk", "ac.uk", "gov.uk", "me.uk", "ltd.uk", "plc.uk", "com.au", "net.au", "org.au", "co.nz", "co.jp", "ne.jp", "or.jp", "com.br", "com.mx", "co.in", "co.za",
    "com.cn", "com.tw", "com.hk", "com.sg", "co.kr", "com.ar", "com.tr", "co.il", "com.my", "com.ph", "github.io", "herokuapp.com",
];

fn registrable(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() <= 2 {
        return host.to_owned();
    }
    let last2 = labels[labels.len() - 2..].join(".");
    if SECOND_LEVEL.contains(&last2.as_str()) {
        labels[labels.len() - 3..].join(".")
    } else {
        last2
    }
}

const SHORTENERS: [&str; 24] = [
    "bit.ly", "tinyurl.com", "t.co", "goo.gl", "ow.ly", "is.gd", "buff.ly", "rebrand.ly", "cutt.ly", "shorturl.at", "tiny.cc", "rb.gy", "t.ly", "bl.ink", "s.id", "v.gd",
    "shorte.st", "adf.ly", "lnkd.in", "trib.al", "qrco.de", "short.io", "tinyurl.is", "bitly.com",
];
const RISKY_TLDS: [&str; 14] = ["zip", "mov", "top", "xyz", "click", "country", "gq", "tk", "ml", "cf", "ga", "work", "loan", "rest"];
const REDIRECT_KEYS: [&str; 14] = ["url", "u", "redirect", "redirect_uri", "redirect_url", "next", "continue", "return", "returnurl", "return_url", "dest", "destination", "target", "goto"];

fn ipv4_literal(h: &str) -> Option<bool> {
    // Some(true): obfuscated (one big number, hex or octal parts); Some(false): dotted decimal.
    let parts: Vec<&str> = h.split('.').collect();
    let num = |p: &str| -> Option<(u64, bool)> {
        if let Some(x) = p.strip_prefix("0x").or_else(|| p.strip_prefix("0X")) {
            u64::from_str_radix(x, 16).ok().map(|v| (v, true))
        } else if p.len() > 1 && p.starts_with('0') && p.chars().all(|c| c.is_digit(8)) {
            u64::from_str_radix(p, 8).ok().map(|v| (v, true))
        } else if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
            p.parse().ok().map(|v| (v, false))
        } else {
            None
        }
    };
    let vals: Vec<(u64, bool)> = parts.iter().map(|p| num(p)).collect::<Option<_>>()?;
    match vals.len() {
        4 => Some(vals.iter().any(|v| v.1)),
        1..=3 => Some(true),
        _ => None,
    }
}

fn defang(u: &str) -> String {
    let d = u.replacen("https://", "hxxps://", 1).replacen("http://", "hxxp://", 1).replacen("ftp://", "fxp://", 1);
    match d.split_once("://") {
        Some((s, rest)) => {
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            format!("{s}://{}{}", rest[..end].replace('.', "[.]"), &rest[end..])
        }
        None => d.replace('.', "[.]"),
    }
}

/// The domain a piece of link text claims to point to ("paypal.com", "https://www.paypal.com/x").
fn claimed_domain(text: &str) -> Option<String> {
    let t = text.trim().trim_end_matches(['.', ',', ')']).to_ascii_lowercase();
    if t.contains(' ') {
        return None;
    }
    let host = match t.split_once("://") {
        Some((_, r)) => r.split(['/', '?', '#', ':']).next().unwrap_or(""),
        None if t.starts_with("www.") || t.split('/').next().is_some_and(|h| h.contains('.') && h.rsplit('.').next().is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))) => {
            t.split(['/', '?', '#', ':']).next().unwrap_or("")
        }
        _ => return None,
    };
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    Some(registrable(host))
}

fn inspect(u: &str, link_text: Option<&str>, field: &str, opt: &Options) -> (Value, u8) {
    let mut findings: Vec<(&str, u8, String)> = Vec::new();
    let mut v = Map::new();
    v.insert("url".into(), json!(u));
    v.insert("field".into(), json!(field));
    if let Some(t) = link_text {
        v.insert("link_text".into(), json!(t));
    }
    let lower = u.trim().to_ascii_lowercase();
    let Some(p) = parse(u.trim()) else {
        v.insert("findings".into(), json!([]));
        return (Value::Object(v), 0);
    };
    v.insert("scheme".into(), json!(p.scheme));
    if matches!(p.scheme.as_str(), "javascript" | "vbscript" | "data") {
        let sev = if p.scheme == "data" && !lower.starts_with("data:text/html") && !lower.contains("script") { 1 } else { 3 };
        findings.push(("dangerous_scheme", sev, format!("{}: links run code or show content made by the sender", p.scheme)));
    }
    if p.scheme == "file" || u.starts_with("\\\\") {
        findings.push(("file_link", 2, "opens a file on a network share (can leak Windows credentials)".into()));
    }
    let host_raw = pct_decode(&p.host);
    if host_raw != p.host {
        findings.push(("encoded_host", 2, "the host name is percent-encoded".into()));
    }
    let host_uni = unicode_host(&host_raw);
    if !p.host.is_empty() {
        v.insert("host".into(), json!(host_uni));
        let domain = registrable(&host_uni);
        v.insert("domain".into(), json!(domain));
        if let Some(port) = &p.port {
            v.insert("port".into(), json!(port));
            if !matches!(port.as_str(), "80" | "443" | "8080" | "8443") {
                findings.push(("unusual_port", 1, format!("uses port {port}")));
            }
        }
        let trusted = opt.trusted.iter().any(|t| host_uni == *t || host_uni.ends_with(&format!(".{t}")));
        if trusted {
            v.insert("trusted".into(), json!(true));
        }
        let labels: Vec<&str> = host_uni.split('.').collect();
        let tld = labels.last().copied().unwrap_or("");
        let tld_ascii = tld.is_ascii();
        // Lookalike domains.
        if host_raw.to_ascii_lowercase().contains("xn--") || !host_raw.is_ascii() {
            let mut hit = None;
            for l in &labels {
                if let Some(sk) = homograph(l, tld_ascii) {
                    hit = Some(sk);
                }
            }
            match hit {
                Some(_) => {
                    let skeleton: String = labels.iter().map(|l| l.chars().map(|c| latin_lookalike(c).unwrap_or(c)).collect::<String>()).collect::<Vec<_>>().join(".");
                    findings.push(("lookalike_domain", 3, format!("{host_uni} uses letters from another alphabet and reads as {skeleton}")));
                }
                None => findings.push(("international_domain", 1, format!("international domain name {host_uni}"))),
            }
        }
        if host_uni.starts_with('[') {
            findings.push(("ip_host", 2, "links to an IPv6 address instead of a domain".into()));
        } else if let Some(obf) = ipv4_literal(&host_uni) {
            if obf {
                findings.push(("obfuscated_ip_host", 3, "links to an IP address written as a number, in hex or in octal".into()));
            } else {
                findings.push(("ip_host", 2, "links to an IP address instead of a domain".into()));
            }
        }
        if let Some(ui) = &p.userinfo {
            let ui_dec = pct_decode(ui).to_ascii_lowercase();
            if ui_dec.contains('.') && !ui_dec.contains(':') {
                findings.push(("userinfo_trick", 3, format!("starts with \"{ui_dec}@\", but the link goes to {host_uni}")));
            } else {
                findings.push(("credentials_in_url", 2, "contains a user name or password".into()));
            }
        }
        // A well-known domain placed as a subdomain: paypal.com.account-check.example
        if labels.len() >= 4 && !trusted {
            let sub = &labels[..labels.len() - domain.split('.').count()];
            if sub.windows(2).any(|w| matches!(w[1], "com" | "net" | "org" | "co" | "gov" | "edu" | "io")) {
                findings.push(("domain_in_subdomain", 2, format!("{} looks like a domain, but the site is {domain}", sub.join("."))));
            }
        }
        if labels.len() >= 6 {
            findings.push(("many_subdomains", 1, format!("{} levels of subdomains", labels.len() - 2)));
        }
        if SHORTENERS.contains(&domain.as_str()) || SHORTENERS.contains(&host_uni.as_str()) {
            findings.push(("shortener", 1, "a link shortener hides where the link goes".into()));
        }
        if RISKY_TLDS.contains(&tld) {
            findings.push(("risky_tld", 1, format!(".{tld} is a top-level domain often used for throwaway sites")));
        }
        // Link text that names one site while the link goes to another.
        if let Some(t) = link_text {
            if let Some(claimed) = claimed_domain(t) {
                if claimed != domain && !trusted {
                    findings.push(("link_text_mismatch", 3, format!("the text shows {claimed} but the link goes to {domain}")));
                }
            }
        }
        // Redirects to another URL in the query string.
        for pair in p.query.split('&') {
            if let Some((k, val)) = pair.split_once('=') {
                let val = pct_decode(&pct_decode(val));
                let vl = val.to_ascii_lowercase();
                if REDIRECT_KEYS.contains(&k.to_ascii_lowercase().as_str()) && (vl.starts_with("http://") || vl.starts_with("https://") || vl.starts_with("//")) {
                    let target = parse(&val).map(|t| registrable(&unicode_host(&t.host))).unwrap_or_default();
                    if !target.is_empty() && target != domain {
                        findings.push(("redirect", 1, format!("redirects to {target}")));
                        v.insert("redirect_to".into(), json!(val));
                    }
                }
            }
        }
        if u.len() > 2000 {
            findings.push(("very_long", 1, format!("{} characters long", u.len())));
        }
        if !matches!(p.scheme.as_str(), "https" | "http" | "ftp" | "file") {
            findings.push(("unusual_scheme", 1, format!("{}: link", p.scheme)));
        }
    }
    v.insert("defanged".into(), json!(defang(u)));
    let worst = findings.iter().map(|f| f.1).max().unwrap_or(0);
    v.insert("risk".into(), json!(SEV[worst as usize]));
    v.insert("findings".into(), Value::Array(findings.iter().map(|(k, s, d)| json!({ "kind": k, "severity": SEV[*s as usize], "detail": d })).collect()));
    (Value::Object(v), worst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(v: Value) -> Value {
        run(serde_json::to_vec(&v).unwrap().as_slice())
    }
    fn kinds(u: &Value) -> Vec<String> {
        u["findings"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn ordinary_links_are_clean() {
        let out = go(json!({ "text": "See https://neblex.com/docs/flows?tab=steps#top and www.example.co.uk/about. Docs (https://en.wikipedia.org/wiki/Rust_(programming_language))." }));
        assert_eq!(out["url_count"], json!(3), "{out}");
        assert_eq!(out["risk"], json!("none"), "{out}");
        assert_eq!(out["urls"][1]["domain"], json!("example.co.uk"));
        assert_eq!(out["urls"][2]["url"], json!("https://en.wikipedia.org/wiki/Rust_(programming_language)"));
    }

    #[test]
    fn link_text_mismatch_in_html() {
        let html = r#"<p>Your account is locked. <a href="https://secure-login.example-verify.top/paypal">https://www.paypal.com/signin</a></p><a href="https://neblex.com/pricing">neblex.com</a> <a href="https://neblex.com">Read more</a>"#;
        let out = go(json!({ "body": html, "_options": { "field": "body" } }));
        assert_eq!(out["url_count"], json!(3), "{out}");
        let u = &out["urls"][0];
        assert_eq!(kinds(u), vec!["risky_tld", "link_text_mismatch"]);
        assert_eq!(u["findings"][1]["detail"], json!("the text shows paypal.com but the link goes to example-verify.top"));
        assert_eq!(out["urls"][1]["risk"], json!("none"));
        assert_eq!(out["urls"][2]["link_text"], json!("Read more"));
        assert_eq!(out["risk"], json!("high"));
    }

    #[test]
    fn punycode_homograph() {
        // xn--80ak6aa92e.com is "аррӏе.com" in Cyrillic.
        let out = go(json!({ "text": "Update your ID at https://xn--80ak6aa92e.com/login now" }));
        let u = &out["urls"][0];
        assert_eq!(u["host"], json!("аррӏе.com"));
        assert_eq!(kinds(u), vec!["lookalike_domain"]);
        assert_eq!(u["findings"][0]["detail"], json!("аррӏе.com uses letters from another alphabet and reads as apple.com"));
        // A real international domain is only noted.
        let ok = go(json!({ "text": "https://xn--mnchen-3ya.de/" }));
        assert_eq!(ok["urls"][0]["host"], json!("münchen.de"));
        assert_eq!(kinds(&ok["urls"][0]), vec!["international_domain"]);
        assert_eq!(ok["risk"], json!("low"));
    }

    #[test]
    fn userinfo_ip_and_subdomain_tricks() {
        let out = go(json!({ "text": "a https://www.paypal.com@203.0.113.9/login b http://3405803785/x c https://paypal.com.account-check.example.net/ d http://0xCB.0.113.9/" }));
        let k: Vec<Vec<String>> = out["urls"].as_array().unwrap().iter().map(kinds).collect();
        assert_eq!(k[0], vec!["ip_host", "userinfo_trick"]);
        assert_eq!(k[1], vec!["obfuscated_ip_host"]);
        assert_eq!(k[2], vec!["domain_in_subdomain"]);
        assert_eq!(k[3], vec!["obfuscated_ip_host"]);
        assert_eq!(out["urls"][2]["findings"][0]["detail"], json!("paypal.com.account-check looks like a domain, but the site is example.net"));
    }

    #[test]
    fn schemes_shorteners_redirects() {
        let html = r#"<a href="javascript:fetch('//x')">Click</a> <a href="https://bit.ly/3xYz">invoice</a> <a href="https://www.google.com/url?q=x&url=https%3A%2F%2Fevil.example%2Fpay">pay</a> <form action="https://collect.example/steal"></form>"#;
        let out = go(json!({ "text": html }));
        let k: Vec<Vec<String>> = out["urls"].as_array().unwrap().iter().map(kinds).collect();
        assert_eq!(k, vec![vec!["dangerous_scheme"], vec!["shortener"], vec!["redirect"], vec![]], "{out}");
        assert_eq!(out["urls"][2]["redirect_to"], json!("https://evil.example/pay"));
        assert_eq!(out["urls"][3]["url"], json!("https://collect.example/steal"));
    }

    #[test]
    fn refang_and_defang() {
        let out = go(json!({ "text": "IOC: hxxps://evil[.]example[.]com/payload.exe seen today" }));
        assert_eq!(out["urls"][0]["url"], json!("https://evil.example.com/payload.exe"));
        assert_eq!(out["urls"][0]["defanged"], json!("hxxps://evil[.]example[.]com/payload.exe"));
    }

    #[test]
    fn trusted_domains_skip_mismatch() {
        let html = r#"<a href="https://click.mail.neblex.com/t/123">neblex.com</a>"#;
        let out = go(json!({ "text": html, "_options": { "trusted_domains": ["neblex.com"] } }));
        assert_eq!(out["urls"][0]["trusted"], json!(true));
        assert_eq!(out["risk"], json!("none"));
    }

    #[test]
    fn punycode_decoder() {
        assert_eq!(punycode_decode("mnchen-3ya").as_deref(), Some("münchen"));
        assert_eq!(punycode_decode("80ak6aa92e").as_deref(), Some("аррӏе"));
        assert_eq!(punycode_decode("bcher-kva").as_deref(), Some("bücher"));
    }

    #[test]
    fn inputs_and_errors() {
        let out = go(json!([{ "url": "http://192.168.1.10:8888/admin", "_options": { "field": "url" } }, { "text": "no links here." }, 3]));
        assert_eq!(kinds(&out[0]["urls"][0]), vec!["unusual_port", "ip_host"]);
        assert_eq!(out[1]["url_count"], json!(0));
        assert_eq!(out[1]["risk"], json!("none"));
        assert_eq!(out[2]["ok"], json!(false));
    }
}
