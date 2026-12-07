//! Neblex sandboxed module: check what a file really is (from its bytes, not its name) and flag
//! risky content before a flow stores, forwards or opens it: disguised programs, double extensions,
//! Office macros, PDF actions, encrypted or nested archives and archive bombs.
//! It checks structure only. It is not an antivirus and does not recognise known malware.
//! Contract: a core WebAssembly module with no imports that exports `memory`,
//! `alloc(i32)->i32` and `invoke(ptr,len)->i64` returning (out_ptr << 32) | out_len.
//! Input and output are JSON. See README.md for the checks and options.

use base64::Engine;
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

// ---------- input ----------

struct Options {
    field: String,
    allow: Option<Vec<String>>,
    max_bytes: Option<u64>,
}

fn options(v: &Value) -> Options {
    Options {
        field: v.get("field").and_then(Value::as_str).unwrap_or("file").to_owned(),
        allow: v.get("allowed_types").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_ascii_lowercase())).collect()),
        max_bytes: v.get("max_size_mb").and_then(Value::as_f64).map(|mb| (mb * 1024.0 * 1024.0) as u64),
    }
}

fn str_of<'a>(m: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| m.get(*k).and_then(Value::as_str))
}

fn strip_data_url(s: &str) -> (&str, Option<&str>) {
    match s.strip_prefix("data:") {
        Some(rest) => match rest.split_once(";base64,") {
            Some((mime, b)) => (b, Some(mime)),
            None => (s, None),
        },
        None => (s, None),
    }
}

/// Reads `file` (or `_options.field`): either a file object `{name, content, content_type}` or a base64
/// string with the name in `name`/`filename`. Adds `detected`, `claimed`, `findings`, `verdict`
/// (allow, review or block) and `size`, and drops the file content from the output.
/// Example: a file named `invoice.pdf` whose bytes start with `MZ` gives detected `exe` and verdict `block`.
fn check_record(record: Value) -> Value {
    let Value::Object(mut m) = record else {
        return json!({ "ok": false, "error": "each input item must be a JSON object" });
    };
    let opt = options(&m.remove("_options").unwrap_or(Value::Null));
    let (b64, mut name, mut ctype) = match m.get(&opt.field) {
        Some(Value::Object(f)) => (
            str_of(f, &["content", "data", "base64", "content_base64", "contentBase64"]).map(str::to_owned),
            str_of(f, &["name", "filename", "file_name", "fileName"]).map(str::to_owned),
            str_of(f, &["content_type", "contentType", "mime_type", "mimeType", "mime", "type"]).map(str::to_owned),
        ),
        Some(Value::String(s)) => (Some(s.clone()), None, None),
        _ => (None, None, None),
    };
    if name.is_none() {
        name = str_of(&m, &["name", "filename", "file_name", "fileName"]).map(str::to_owned);
    }
    if ctype.is_none() {
        ctype = str_of(&m, &["content_type", "contentType", "mime_type", "mimeType"]).map(str::to_owned);
    }
    let Some(b64) = b64 else {
        return json!({ "ok": false, "error": format!("no file found: expected '{}' to be a base64 string or an object with 'content'", opt.field) });
    };
    let (b64, data_mime) = strip_data_url(&b64);
    if ctype.is_none() {
        ctype = data_mime.map(str::to_owned);
    }
    let cleaned: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = match base64::engine::general_purpose::STANDARD.decode(&cleaned).or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(cleaned.trim_end_matches('='))) {
        Ok(b) => b,
        Err(e) => return json!({ "ok": false, "error": format!("invalid base64 in '{}': {e}", opt.field) }),
    };
    // Keep the file object's other keys (name, type) but drop the content.
    match m.get_mut(&opt.field) {
        Some(Value::Object(f)) => {
            for k in ["content", "data", "base64", "content_base64", "contentBase64"] {
                f.remove(k);
            }
        }
        _ => {
            m.remove(&opt.field);
        }
    }
    let r = check(&bytes, name.as_deref(), ctype.as_deref(), &opt);
    for (k, v) in r {
        m.insert(k, v);
    }
    m.insert("ok".into(), json!(true));
    Value::Object(m)
}

// ---------- findings ----------

struct Finding {
    kind: &'static str,
    severity: u8,
    detail: String,
}

fn f(kind: &'static str, severity: u8, detail: impl Into<String>) -> Finding {
    Finding { kind, severity, detail: detail.into() }
}

fn check(b: &[u8], name: Option<&str>, ctype: Option<&str>, opt: &Options) -> Map<String, Value> {
    let mut out = Map::new();
    let mut findings: Vec<Finding> = Vec::new();
    let det = detect(b);
    let ext = name.and_then(extension);
    out.insert("size".into(), json!(b.len()));
    out.insert("detected".into(), json!({ "type": det.0, "mime": det.1, "description": det.2 }));
    out.insert("claimed".into(), json!({ "name": name, "extension": ext, "content_type": ctype }));

    if b.is_empty() {
        findings.push(f("empty_file", 2, "the file has no content"));
    }
    if let Some(n) = name {
        name_checks(n, &mut findings);
    }
    // Does the content match the name and the declared type?
    let executable = EXECUTABLE_TYPES.contains(&det.0);
    if let Some(e) = &ext {
        let fits = ext_fits(e, det.0);
        if !fits {
            let sev = if executable && !EXECUTABLE_EXTS.contains(&e.as_str()) { 3 } else if det.0 == "unknown" || det.0 == "text" { 1 } else { 2 };
            let msg = if sev == 3 { format!("named .{e} but the content is {}", det.2) } else { format!("named .{e} but the content is {}", det.2) };
            findings.push(f("type_mismatch", sev, msg));
        }
    }
    if let Some(ct) = ctype {
        let ct = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if !ct.is_empty() && ct != "application/octet-stream" && !mime_fits(&ct, det.0, det.1) {
            findings.push(f("content_type_mismatch", if executable { 3 } else { 1 }, format!("declared {ct} but the content is {}", det.2)));
        }
    }
    if executable {
        findings.push(f("executable", 3, format!("{} can run code when opened", det.2)));
    }
    match det.0 {
        "pdf" => pdf_checks(b, &mut findings),
        "zip" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "jar" | "apk" | "epub" | "vsdx" => zip_checks(b, det.0, &mut findings),
        "ole" | "doc" | "xls" | "ppt" | "msg" | "msi" => ole_checks(b, det.0, &mut findings),
        "rtf" => rtf_checks(b, &mut findings),
        "html" | "svg" | "xml" => markup_checks(b, det.0, &mut findings),
        "7z" | "rar" | "gzip" | "bzip2" | "xz" | "tar" | "cab" => findings.push(f("archive_not_inspected", 1, format!("{} contents are not inspected by this module; unpack and check each file", det.2))),
        _ => {}
    }
    if let Some(max) = opt.max_bytes {
        if b.len() as u64 > max {
            findings.push(f("too_large", 3, format!("{} bytes is over the {max}-byte limit", b.len())));
        }
    }
    if let Some(allow) = &opt.allow {
        if !allow.iter().any(|a| a == det.0) {
            findings.push(f("type_not_allowed", 3, format!("{} is not in allowed_types", det.0)));
        }
    }
    let worst = findings.iter().map(|x| x.severity).max().unwrap_or(0);
    out.insert("verdict".into(), json!(match worst { 3 => "block", 2 => "review", _ => "allow" }));
    out.insert(
        "findings".into(),
        Value::Array(findings.iter().map(|x| json!({ "kind": x.kind, "severity": SEV[x.severity as usize], "detail": x.detail })).collect()),
    );
    out
}

const SEV: [&str; 4] = ["", "low", "medium", "high"];

// ---------- names ----------

fn extension(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name).trim_end_matches([' ', '.']);
    let (_, e) = base.rsplit_once('.')?;
    if e.is_empty() || e.len() > 10 {
        return None;
    }
    Some(e.to_ascii_lowercase())
}

const EXECUTABLE_EXTS: [&str; 34] = [
    "exe", "dll", "scr", "com", "pif", "cpl", "msi", "msp", "bat", "cmd", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "lnk", "jar", "sh", "app", "elf",
    "so", "dylib", "reg", "inf", "chm", "iso", "img", "vhd", "vhdx", "one",
];
const DOC_EXTS: [&str; 22] = ["pdf", "doc", "docx", "xls", "xlsx", "xlsm", "ppt", "pptx", "txt", "csv", "jpg", "jpeg", "png", "gif", "rtf", "odt", "zip", "html", "htm", "xml", "json", "eml"];

fn name_checks(n: &str, out: &mut Vec<Finding>) {
    if n.chars().any(|c| matches!(c as u32, 0x202A..=0x202E | 0x2066..=0x2069 | 0x200E | 0x200F)) {
        out.push(f("bidi_in_name", 3, "the file name contains a right-to-left control character that can disguise its real extension"));
    }
    let base = n.rsplit(['/', '\\']).next().unwrap_or(n);
    let parts: Vec<String> = base.split('.').map(|p| p.trim().to_ascii_lowercase()).collect();
    if parts.len() >= 3 {
        let last = &parts[parts.len() - 1];
        let prev = &parts[parts.len() - 2];
        if EXECUTABLE_EXTS.contains(&last.as_str()) && DOC_EXTS.contains(&prev.as_str()) {
            out.push(f("double_extension", 3, format!("named like a .{prev} but ends in .{last}")));
        }
    }
    if base.contains("     ") || base != base.trim_end() {
        out.push(f("padded_name", 2, "the file name has runs of spaces that can push the real extension out of view"));
    }
}

// ---------- detection ----------

const EXECUTABLE_TYPES: [&str; 8] = ["exe", "elf", "macho", "lnk", "msi", "chm", "script", "hta"];

fn starts(b: &[u8], p: &[u8]) -> bool {
    b.len() >= p.len() && &b[..p.len()] == p
}
fn at(b: &[u8], off: usize, p: &[u8]) -> bool {
    b.len() >= off + p.len() && &b[off..off + p.len()] == p
}
fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w == n)
}
fn find_ci(h: &[u8], n: &[u8]) -> bool {
    h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}
fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// (type, mime, description) from the bytes.
fn detect(b: &[u8]) -> (&'static str, &'static str, &'static str) {
    if starts(b, b"MZ") && b.len() > 0x40 {
        return ("exe", "application/vnd.microsoft.portable-executable", "a Windows program (PE)");
    }
    if starts(b, b"\x7fELF") {
        return ("elf", "application/x-elf", "a Linux program (ELF)");
    }
    if starts(b, &[0xCF, 0xFA, 0xED, 0xFE]) || starts(b, &[0xCE, 0xFA, 0xED, 0xFE]) || starts(b, &[0xFE, 0xED, 0xFA, 0xCF]) {
        return ("macho", "application/x-mach-binary", "a macOS program (Mach-O)");
    }
    if starts(b, &[0xCA, 0xFE, 0xBA, 0xBE]) {
        // Universal Mach-O and Java class files share this signature; a small count means Mach-O.
        return if b.len() > 8 && b[7] < 20 { ("macho", "application/x-mach-binary", "a macOS program (Mach-O)") } else { ("class", "application/java-vm", "a Java class file") };
    }
    if starts(b, &[0x4C, 0, 0, 0, 0x01, 0x14, 0x02, 0]) {
        return ("lnk", "application/x-ms-shortcut", "a Windows shortcut (.lnk)");
    }
    if starts(b, b"ITSF") {
        return ("chm", "application/vnd.ms-htmlhelp", "a compiled help file (CHM)");
    }
    if starts(b, b"%PDF-") {
        return ("pdf", "application/pdf", "a PDF document");
    }
    if starts(b, &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return ("png", "image/png", "a PNG image");
    }
    if starts(b, &[0xFF, 0xD8, 0xFF]) {
        return ("jpeg", "image/jpeg", "a JPEG image");
    }
    if starts(b, b"GIF87a") || starts(b, b"GIF89a") {
        return ("gif", "image/gif", "a GIF image");
    }
    if starts(b, b"RIFF") && at(b, 8, b"WEBP") {
        return ("webp", "image/webp", "a WebP image");
    }
    if starts(b, b"RIFF") && at(b, 8, b"WAVE") {
        return ("wav", "audio/wav", "a WAV audio file");
    }
    if starts(b, b"RIFF") && at(b, 8, b"AVI ") {
        return ("avi", "video/x-msvideo", "an AVI video");
    }
    if starts(b, b"II*\0") || starts(b, b"MM\0*") {
        return ("tiff", "image/tiff", "a TIFF image");
    }
    if starts(b, b"BM") && b.len() > 26 && u32::from_le_bytes([b[2], b[3], b[4], b[5]]) as usize == b.len() {
        return ("bmp", "image/bmp", "a BMP image");
    }
    if at(b, 4, b"ftyp") {
        let brand = &b[8..b.len().min(12)];
        return if brand.starts_with(b"heic") || brand.starts_with(b"heix") || brand.starts_with(b"mif1") {
            ("heic", "image/heic", "a HEIC image")
        } else if brand.starts_with(b"qt") {
            ("mov", "video/quicktime", "a QuickTime video")
        } else if brand.starts_with(b"M4A") {
            ("m4a", "audio/mp4", "an M4A audio file")
        } else {
            ("mp4", "video/mp4", "an MP4 video")
        };
    }
    if starts(b, b"ID3") || starts(b, &[0xFF, 0xFB]) || starts(b, &[0xFF, 0xF3]) {
        return ("mp3", "audio/mpeg", "an MP3 audio file");
    }
    if starts(b, b"PK\x03\x04") || starts(b, b"PK\x05\x06") {
        return zip_kind(b);
    }
    if starts(b, &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return ole_kind(b);
    }
    if starts(b, &[0x1F, 0x8B]) {
        return ("gzip", "application/gzip", "a gzip archive");
    }
    if starts(b, &[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return ("7z", "application/x-7z-compressed", "a 7-Zip archive");
    }
    if starts(b, b"Rar!\x1a\x07") {
        return ("rar", "application/vnd.rar", "a RAR archive");
    }
    if starts(b, b"BZh") {
        return ("bzip2", "application/x-bzip2", "a bzip2 archive");
    }
    if starts(b, &[0xFD, b'7', b'z', b'X', b'Z', 0]) {
        return ("xz", "application/x-xz", "an xz archive");
    }
    if starts(b, b"MSCF") {
        return ("cab", "application/vnd.ms-cab-compressed", "a Windows cabinet archive");
    }
    if at(b, 257, b"ustar") {
        return ("tar", "application/x-tar", "a tar archive");
    }
    if at(b, 0x8001, b"CD001") || at(b, 0x8801, b"CD001") || at(b, 0x9001, b"CD001") {
        return ("iso", "application/x-iso9660-image", "a disk image (ISO)");
    }
    if starts(b, b"conectix") || find(&b[b.len().saturating_sub(512)..], b"conectix").is_some() {
        return ("vhd", "application/x-vhd", "a virtual disk (VHD)");
    }
    if starts(b, b"vhdxfile") {
        return ("vhd", "application/x-vhdx", "a virtual disk (VHDX)");
    }
    if starts(b, &[0xE4, 0x52, 0x5C, 0x7B, 0x8C, 0xD8, 0xA7, 0x4D]) {
        return ("one", "application/onenote", "a OneNote file");
    }
    if starts(b, b"\0asm") {
        return ("wasm", "application/wasm", "a WebAssembly module");
    }
    if starts(b, b"SQLite format 3\0") {
        return ("sqlite", "application/vnd.sqlite3", "a SQLite database");
    }
    if starts(b, b"PAR1") {
        return ("parquet", "application/vnd.apache.parquet", "a Parquet file");
    }
    if starts(b, b"{\\rtf") {
        return ("rtf", "application/rtf", "an RTF document");
    }
    // A PDF header a little way in (readers accept up to 1 KB of junk first) after no other signature matched.
    if find(&b[..b.len().min(1024)], b"%PDF-").is_some() {
        return ("pdf", "application/pdf", "a PDF document");
    }
    text_kind(b)
}

fn zip_kind(b: &[u8]) -> (&'static str, &'static str, &'static str) {
    let names: Vec<String> = zip_entries(b).map(|z| z.into_iter().map(|e| e.name).collect()).unwrap_or_default();
    let has = |p: &str| names.iter().any(|n| n.starts_with(p));
    if has("[Content_Types].xml") || has("_rels/") {
        if has("word/") {
            return ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "a Word document");
        }
        if has("xl/") {
            return ("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "an Excel workbook");
        }
        if has("ppt/") {
            return ("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation", "a PowerPoint presentation");
        }
        if has("visio/") {
            return ("vsdx", "application/vnd.ms-visio.drawing", "a Visio drawing");
        }
    }
    if let Some(mt) = zip_first_stored(b, "mimetype") {
        let mt = String::from_utf8_lossy(&mt).to_string();
        if mt.contains("opendocument.text") {
            return ("odt", "application/vnd.oasis.opendocument.text", "an OpenDocument text file");
        }
        if mt.contains("opendocument.spreadsheet") {
            return ("ods", "application/vnd.oasis.opendocument.spreadsheet", "an OpenDocument spreadsheet");
        }
        if mt.contains("opendocument.presentation") {
            return ("odp", "application/vnd.oasis.opendocument.presentation", "an OpenDocument presentation");
        }
        if mt.contains("epub") {
            return ("epub", "application/epub+zip", "an EPUB book");
        }
    }
    if has("AndroidManifest.xml") {
        return ("apk", "application/vnd.android.package-archive", "an Android app (APK)");
    }
    if has("META-INF/MANIFEST.MF") {
        return ("jar", "application/java-archive", "a Java archive (JAR)");
    }
    ("zip", "application/zip", "a ZIP archive")
}

fn ole_kind(b: &[u8]) -> (&'static str, &'static str, &'static str) {
    if find(b, &utf16("WordDocument")).is_some() {
        ("doc", "application/msword", "a Word 97-2003 document")
    } else if find(b, &utf16("Workbook")).is_some() || find(b, &utf16("Book")).is_some() {
        ("xls", "application/vnd.ms-excel", "an Excel 97-2003 workbook")
    } else if find(b, &utf16("PowerPoint Document")).is_some() {
        ("ppt", "application/vnd.ms-powerpoint", "a PowerPoint 97-2003 presentation")
    } else if find(b, &utf16("__substg1.0_")).is_some() {
        ("msg", "application/vnd.ms-outlook", "an Outlook message")
    } else if find(b, &[0x40, 0x48, 0x3F, 0x3B, 0xF2, 0x43, 0x38, 0x44]).is_some() || find(b, &utf16("SummaryInformation")).is_some() && find(b, b"Windows Installer").is_some() {
        ("msi", "application/x-msi", "a Windows installer (MSI)")
    } else {
        ("ole", "application/x-ole-storage", "an OLE compound file (old Office format)")
    }
}

fn text_kind(b: &[u8]) -> (&'static str, &'static str, &'static str) {
    let head = &b[..b.len().min(4096)];
    let s = String::from_utf8_lossy(head);
    let t = s.trim_start_matches('\u{feff}').trim_start();
    let lower = t.to_ascii_lowercase();
    let printable = head.iter().filter(|c| **c >= 0x20 || matches!(**c, b'\n' | b'\r' | b'\t')).count();
    if b.is_empty() || printable * 100 < head.len() * 95 || std::str::from_utf8(&b[..b.len().min(4096)]).is_err() && head.len() == b.len() {
        return if b.is_empty() { ("empty", "application/octet-stream", "an empty file") } else { ("unknown", "application/octet-stream", "unrecognised binary data") };
    }
    if lower.starts_with("<hta:") || find_ci(head, b"<hta:application") {
        return ("hta", "application/hta", "an HTML application (HTA)");
    }
    if lower.starts_with("#!") || lower.starts_with("@echo off") || lower.starts_with("powershell") || lower.starts_with("<#") && lower.contains("#>") || lower.starts_with("on error resume next") || lower.starts_with("wscript.") || lower.starts_with("set objshell") || lower.starts_with("createobject(") {
        return ("script", "text/x-script", "a script");
    }
    if lower.starts_with("<svg") || lower.starts_with("<?xml") && lower.contains("<svg") {
        return ("svg", "image/svg+xml", "an SVG image");
    }
    if lower.starts_with("<!doctype html") || lower.starts_with("<html") || lower.contains("<html") || lower.contains("<body") || lower.contains("<script") {
        return ("html", "text/html", "an HTML page");
    }
    if lower.starts_with("<?xml") || lower.starts_with('<') && lower.contains("</") {
        return ("xml", "application/xml", "an XML document");
    }
    if (t.starts_with('{') || t.starts_with('[')) && serde_json::from_slice::<Value>(b).is_ok() {
        return ("json", "application/json", "a JSON document");
    }
    if lower.starts_with("begin:vcalendar") {
        return ("ics", "text/calendar", "a calendar file (iCalendar)");
    }
    if lower.starts_with("begin:vcard") {
        return ("vcf", "text/vcard", "a contact card (vCard)");
    }
    if t.starts_with("ISA") || t.starts_with("UNA") || t.starts_with("UNB") {
        return ("edi", "application/edi-x12", "an EDI message");
    }
    let first_lines: Vec<&str> = t.lines().take(10).collect();
    if first_lines.iter().filter(|l| ["from:", "to:", "subject:", "received:", "mime-version:", "message-id:", "date:", "return-path:"].iter().any(|h| l.to_ascii_lowercase().starts_with(h))).count() >= 3 {
        return ("eml", "message/rfc822", "an email message");
    }
    let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).take(20).collect();
    if lines.len() >= 2 {
        for sep in [',', ';', '\t', '|'] {
            let n = lines[0].matches(sep).count();
            if n >= 1 && lines.iter().all(|l| l.matches(sep).count() == n) {
                return ("csv", "text/csv", "a delimited text file (CSV)");
            }
        }
    }
    ("text", "text/plain", "plain text")
}

fn ext_fits(ext: &str, t: &str) -> bool {
    let ok: &[&str] = match ext {
        "pdf" => &["pdf"],
        "png" => &["png"],
        "jpg" | "jpeg" | "jfif" | "jpe" => &["jpeg"],
        "gif" => &["gif"],
        "webp" => &["webp"],
        "bmp" => &["bmp"],
        "tif" | "tiff" => &["tiff"],
        "heic" | "heif" => &["heic"],
        "mp4" | "m4v" => &["mp4", "mov"],
        "mov" => &["mov", "mp4"],
        "m4a" => &["m4a", "mp4"],
        "mp3" => &["mp3"],
        "wav" => &["wav"],
        "avi" => &["avi"],
        "zip" => &["zip", "jar", "docx", "xlsx", "pptx", "epub", "apk", "odt", "ods", "odp"],
        "docx" | "docm" | "dotx" | "dotm" => &["docx"],
        "xlsx" | "xlsm" | "xltx" | "xltm" | "xlsb" => &["xlsx"],
        "pptx" | "pptm" | "potx" | "ppsx" => &["pptx"],
        "vsdx" => &["vsdx"],
        "odt" => &["odt"],
        "ods" => &["ods"],
        "odp" => &["odp"],
        "epub" => &["epub"],
        "jar" => &["jar", "zip"],
        "apk" => &["apk", "jar", "zip"],
        "doc" | "dot" => &["doc", "ole", "rtf"],
        "xls" | "xlt" => &["xls", "ole"],
        "ppt" | "pps" => &["ppt", "ole"],
        "msg" => &["msg", "ole"],
        "msi" => &["msi", "ole"],
        "rtf" => &["rtf"],
        "gz" | "tgz" => &["gzip"],
        "7z" => &["7z"],
        "rar" => &["rar"],
        "bz2" => &["bzip2"],
        "xz" => &["xz"],
        "tar" => &["tar"],
        "cab" => &["cab"],
        "iso" | "img" => &["iso"],
        "vhd" | "vhdx" => &["vhd"],
        "one" => &["one"],
        "wasm" => &["wasm"],
        "sqlite" | "db" | "sqlite3" => &["sqlite"],
        "parquet" => &["parquet"],
        "exe" | "dll" | "scr" | "sys" | "com" | "cpl" | "pif" => &["exe"],
        "lnk" => &["lnk"],
        "chm" => &["chm"],
        "html" | "htm" | "xhtml" => &["html", "xml", "text"],
        "hta" => &["hta", "html"],
        "svg" => &["svg", "xml"],
        "xml" | "xsd" | "xsl" | "xslt" | "rss" | "wsdl" => &["xml", "svg", "html"],
        "json" | "geojson" => &["json", "text"],
        "csv" | "tsv" => &["csv", "text"],
        "txt" | "log" | "md" | "ini" | "cfg" | "conf" | "yaml" | "yml" | "toml" => &["text", "csv", "json", "xml", "edi", "eml", "html", "script"],
        "ics" => &["ics", "text"],
        "vcf" => &["vcf", "text"],
        "eml" => &["eml", "text"],
        "edi" | "x12" | "edifact" | "850" | "810" | "856" => &["edi", "text"],
        "sh" | "bash" | "ps1" | "psm1" | "bat" | "cmd" | "vbs" | "vbe" | "js" | "jse" | "wsf" | "py" | "rb" | "pl" => &["script", "text"],
        _ => return true, // an extension we don't know says nothing either way
    };
    ok.contains(&t)
}

fn mime_fits(ct: &str, t: &str, mime: &str) -> bool {
    if ct == mime || ct.starts_with("text/") && matches!(t, "text" | "csv" | "json" | "xml" | "html" | "ics" | "vcf" | "edi" | "eml" | "svg") {
        return true;
    }
    let fam = |m: &str| m.split('/').next().unwrap_or("").to_owned();
    match t {
        "jpeg" => ct == "image/jpg" || ct == "image/pjpeg",
        "zip" => ct.contains("zip"),
        "docx" | "xlsx" | "pptx" | "vsdx" => ct.contains("openxmlformats") || ct.contains("ms-") || ct.contains("zip"),
        "doc" | "xls" | "ppt" | "ole" | "msg" => ct.contains("ms") || ct.contains("office"),
        "xml" | "svg" => ct.contains("xml"),
        "json" => ct.contains("json"),
        "csv" => ct.contains("csv") || ct.contains("excel"),
        "eml" => ct.starts_with("message/"),
        "edi" => ct.contains("edi"),
        "mp4" | "mov" | "m4a" | "mp3" | "wav" | "avi" | "png" | "gif" | "webp" | "tiff" | "bmp" | "heic" => fam(ct) == fam(mime),
        _ => false,
    }
}

// ---------- ZIP ----------

struct Entry {
    name: String,
    flags: u16,
    method: u16,
    csize: u64,
    usize_: u64,
    offset: u64,
}

fn u16le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Reads the central directory (names, sizes, flags) without unpacking anything.
fn zip_entries(b: &[u8]) -> Option<Vec<Entry>> {
    if b.len() < 22 {
        return None;
    }
    let from = b.len().saturating_sub(65_557);
    let eocd = (from..=b.len() - 22).rev().find(|&i| at(b, i, b"PK\x05\x06"))?;
    let count = u16le(b, eocd + 10) as usize;
    let mut p = u32le(b, eocd + 16) as usize;
    let mut out = Vec::new();
    for _ in 0..count.min(20_000) {
        if p + 46 > b.len() || !at(b, p, b"PK\x01\x02") {
            break;
        }
        let nlen = u16le(b, p + 28) as usize;
        let xlen = u16le(b, p + 30) as usize;
        let clen = u16le(b, p + 32) as usize;
        let end = (p + 46 + nlen).min(b.len());
        out.push(Entry {
            name: String::from_utf8_lossy(&b[p + 46..end]).to_string(),
            flags: u16le(b, p + 8),
            method: u16le(b, p + 10),
            csize: u32le(b, p + 20) as u64,
            usize_: u32le(b, p + 24) as u64,
            offset: u32le(b, p + 42) as u64,
        });
        p += 46 + nlen + xlen + clen;
    }
    Some(out)
}

/// Unpacks one entry (stored or deflate) up to `limit` bytes.
fn zip_read(b: &[u8], e: &Entry, limit: usize) -> Option<Vec<u8>> {
    let o = e.offset as usize;
    if o + 30 > b.len() || !at(b, o, b"PK\x03\x04") || e.flags & 1 == 1 {
        return None;
    }
    let start = o + 30 + u16le(b, o + 26) as usize + u16le(b, o + 28) as usize;
    let end = (start + e.csize as usize).min(b.len());
    let data = b.get(start..end)?;
    match e.method {
        0 => Some(data[..data.len().min(limit)].to_vec()),
        8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, limit).ok().or_else(|| {
            // Too big: the first part is enough for scanning.
            let mut d = miniz_oxide::inflate::core::DecompressorOxide::new();
            let mut out = vec![0u8; limit];
            let (_, _, n) = miniz_oxide::inflate::core::decompress(&mut d, data, &mut out, 0, miniz_oxide::inflate::core::inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
            out.truncate(n);
            Some(out)
        }),
        _ => None,
    }
}

fn zip_first_stored(b: &[u8], name: &str) -> Option<Vec<u8>> {
    let e = zip_entries(b)?.into_iter().find(|e| e.name == name)?;
    zip_read(b, &e, 200)
}

const ARCHIVE_EXTS: [&str; 12] = ["zip", "7z", "rar", "gz", "tgz", "tar", "bz2", "xz", "cab", "iso", "img", "vhd"];

fn zip_checks(b: &[u8], kind: &str, out: &mut Vec<Finding>) {
    let Some(entries) = zip_entries(b) else {
        out.push(f("damaged_archive", 2, "the ZIP directory could not be read"));
        return;
    };
    let office = matches!(kind, "docx" | "xlsx" | "pptx" | "vsdx");
    let total: u64 = entries.iter().map(|e| e.usize_).sum();
    let packed: u64 = entries.iter().map(|e| e.csize).sum::<u64>().max(1);
    let ratio = total / packed;
    if entries.iter().any(|e| e.usize_ == 0xFFFF_FFFF || e.csize == 0xFFFF_FFFF) {
        out.push(f("zip64", 1, "uses ZIP64 sizes; unpacked size not checked"));
    } else if total > 4 << 30 || ratio > 1000 && total > 100 << 20 {
        out.push(f("archive_bomb", 3, format!("unpacks to {total} bytes from {} ({ratio}x)", b.len())));
    } else if total > 1 << 30 || ratio > 100 && total > 50 << 20 {
        out.push(f("archive_bomb", 2, format!("unpacks to {total} bytes ({ratio}x)")));
    }
    if entries.iter().any(|e| e.flags & 1 == 1) {
        out.push(f("encrypted_archive", 2, "some entries are password-protected, so their contents can't be checked"));
    }
    let mut execs = Vec::new();
    let mut nested = Vec::new();
    for e in &entries {
        let n = e.name.replace('\\', "/");
        if n.starts_with('/') || n.split('/').any(|p| p == "..") || n.as_bytes().get(1) == Some(&b':') {
            out.push(f("path_traversal", 2, format!("entry '{n}' points outside the folder it is unpacked into")));
        }
        if let Some(x) = extension(&n) {
            if EXECUTABLE_EXTS.contains(&x.as_str()) && !(office && x == "js") {
                execs.push(n.clone());
            } else if ARCHIVE_EXTS.contains(&x.as_str()) {
                nested.push(n.clone());
            }
        }
        // Check the bytes of small stored entries too, so a renamed program inside is still found.
        if e.usize_ > 0 && e.usize_ < 50 << 20 {
            if let Some(head) = zip_read(b, e, 64) {
                if starts(&head, b"MZ") || starts(&head, b"\x7fELF") || starts(&head, &[0x4C, 0, 0, 0, 0x01, 0x14, 0x02, 0]) {
                    if !execs.contains(&n) {
                        execs.push(n.clone());
                    }
                }
            }
        }
    }
    if !execs.is_empty() {
        out.push(f("executable_in_archive", 3, format!("contains programs or scripts: {}", list(&execs))));
    }
    if !nested.is_empty() {
        out.push(f("nested_archive", 2, format!("contains other archives or disk images, which are not checked: {}", list(&nested))));
    }
    if office || matches!(kind, "odt" | "ods" | "odp") {
        let macros: Vec<String> = entries.iter().filter(|e| {
            let l = e.name.to_ascii_lowercase();
            l.ends_with("vbaproject.bin") || l.contains("macrosheets/") || l.starts_with("basic/") && l.ends_with(".xml") && !l.ends_with("script-lc.xml") && !l.ends_with("script-lb.xml")
        }).map(|e| e.name.clone()).collect();
        if !macros.is_empty() {
            out.push(f("macros", 3, format!("contains macros: {}", list(&macros))));
        }
        let embedded: Vec<String> = entries.iter().filter(|e| {
            let l = e.name.to_ascii_lowercase();
            l.contains("/embeddings/") || l.contains("/activex/") || l.ends_with(".bin") && l.contains("oleobject")
        }).map(|e| e.name.clone()).collect();
        if !embedded.is_empty() {
            out.push(f("embedded_objects", 2, format!("contains embedded objects or ActiveX controls: {}", list(&embedded))));
        }
        // Relationships that load something from outside the file when it opens.
        for e in entries.iter().filter(|e| e.name.ends_with(".rels")) {
            let Some(x) = zip_read(b, e, 1 << 20) else { continue };
            let s = String::from_utf8_lossy(&x);
            for rel in s.split("<Relationship ").skip(1) {
                let ty = rel.split("Type=\"").nth(1).and_then(|t| t.split('"').next()).unwrap_or("");
                let target = rel.split("Target=\"").nth(1).and_then(|t| t.split('"').next()).unwrap_or("");
                let external = rel.contains("TargetMode=\"External\"");
                let risky = ["attachedTemplate", "oleObject", "frame", "subDocument", "externalLinkPath", "package"].iter().any(|k| ty.ends_with(k));
                if external && risky {
                    out.push(f("external_template", 3, format!("loads {} from {target} when opened", ty.rsplit('/').next().unwrap_or(ty))));
                }
            }
        }
    }
}

fn list(v: &[String]) -> String {
    let mut s = v.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if v.len() > 5 {
        s.push_str(&format!(" and {} more", v.len() - 5));
    }
    s
}

// ---------- OLE (old Office), RTF, PDF, markup ----------

fn ole_checks(b: &[u8], _kind: &str, out: &mut Vec<Finding>) {
    if find(b, &utf16("_VBA_PROJECT")).is_some() || find(b, &utf16("VBA")).is_some() && find(b, &utf16("PROJECT")).is_some() || find(b, &utf16("Macros")).is_some() {
        out.push(f("macros", 3, "contains a VBA macro project"));
    }
    if find(b, &utf16("Ole10Native")).is_some() || find(b, &utf16("ObjectPool")).is_some() {
        out.push(f("embedded_objects", 2, "contains embedded objects"));
    }
    if find(b, &utf16("EncryptedPackage")).is_some() {
        out.push(f("encrypted_document", 2, "the document is password-protected, so its contents can't be checked"));
    }
}

fn rtf_checks(b: &[u8], out: &mut Vec<Finding>) {
    if find(b, b"\\objdata").is_some() || find(b, b"\\object").is_some() {
        let ole = find_ci(b, b"d0cf11e0") || find_ci(b, b"equation.3") || find_ci(b, b"package");
        out.push(f("embedded_objects", if ole { 3 } else { 2 }, "contains embedded OLE objects (a common way to attack old Office versions)"));
    }
}

/// PDF names may hide letters as #xx (/J#61vaScript); decode them before matching.
fn pdf_norm(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'#' && i + 2 < b.len() && i > 0 && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            let h = |c: u8| (c as char).to_digit(16).unwrap() as u8;
            out.push(h(b[i + 1]) * 16 + h(b[i + 2]));
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

fn pdf_checks(b: &[u8], out: &mut Vec<Finding>) {
    // Scan the object text with stream contents left out (compressed data can contain "/JS" by chance),
    // plus the unpacked object streams, where these keys can also hide.
    let mut text: Vec<u8> = Vec::with_capacity(b.len() / 4);
    let mut budget: usize = 32 << 20;
    let mut i = 0;
    while let Some(p) = find(&b[i..], b"stream") {
        let kw = i + p;
        let after = kw + 6;
        if kw >= 3 && &b[kw - 3..kw] == b"end" {
            text.extend_from_slice(&b[i..after]);
            i = after;
            continue;
        }
        // Only a real stream keyword: followed by a line break and preceded by a dictionary.
        if !matches!(b.get(after), Some(b'\r') | Some(b'\n')) {
            text.extend_from_slice(&b[i..after]);
            i = after;
            continue;
        }
        text.extend_from_slice(&b[i..after]);
        let dict = &b[kw.saturating_sub(600)..kw];
        let dict = &dict[dict.iter().rposition(|c| *c == b'<').map(|x| x.saturating_sub(1)).unwrap_or(0)..];
        let dict = match find(&b[kw.saturating_sub(600)..kw], b"obj") {
            Some(o) => &b[kw.saturating_sub(600) + o..kw],
            None => dict,
        };
        let mut d = after;
        while d < b.len() && matches!(b[d], b'\r' | b'\n') {
            d += 1;
        }
        let Some(e) = find(&b[d..], b"endstream") else { break };
        if find(dict, b"/ObjStm").is_some() && find(dict, b"/FlateDecode").is_some() && budget > 0 {
            if let Ok(x) = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&b[d..d + e], budget.min(8 << 20)) {
                budget = budget.saturating_sub(x.len());
                text.push(b'\n');
                text.extend_from_slice(&x);
                text.push(b'\n');
            }
        }
        i = d + e;
    }
    text.extend_from_slice(&b[i.min(b.len())..]);
    let text = pdf_norm(&text);
    let has = |k: &[u8]| {
        let mut from = 0;
        while let Some(p) = find(&text[from..], k) {
            let after = text.get(from + p + k.len()).copied().unwrap_or(b' ');
            if !after.is_ascii_alphanumeric() {
                return true;
            }
            from += p + k.len();
        }
        false
    };
    if has(b"/JavaScript") || has(b"/JS") {
        out.push(f("pdf_javascript", 3, "contains JavaScript"));
    }
    if has(b"/Launch") {
        out.push(f("pdf_launch", 3, "contains a Launch action that can start a program"));
    }
    if has(b"/EmbeddedFile") || has(b"/EmbeddedFiles") {
        out.push(f("pdf_embedded_file", 2, "has files attached inside it"));
    }
    if has(b"/OpenAction") || has(b"/AA") {
        out.push(f("pdf_auto_action", 2, "runs an action when opened or when pages are viewed"));
    }
    if has(b"/RichMedia") || has(b"/XFA") {
        out.push(f("pdf_active_content", 2, "contains rich media or an XFA form"));
    }
    if has(b"/SubmitForm") || has(b"/GoToR") || has(b"/ImportData") {
        out.push(f("pdf_external_action", 2, "has actions that send data or open other files"));
    }
    if has(b"/Encrypt") {
        out.push(f("pdf_encrypted", 1, "is encrypted; hidden actions inside encrypted streams can't be checked"));
    }
    if !starts(b, b"%PDF-") {
        out.push(f("pdf_offset_header", 2, "the PDF header is not at the start of the file (a polyglot trick)"));
    }
}

fn markup_checks(b: &[u8], kind: &str, out: &mut Vec<Finding>) {
    let script = find_ci(b, b"<script") || find_ci(b, b"javascript:") || find_ci(b, b" onload=") || find_ci(b, b" onerror=") || find_ci(b, b" onclick=") || find_ci(b, b" onmouseover=");
    if script {
        out.push(f("script", if kind == "svg" { 3 } else { 2 }, if kind == "svg" { "an image that contains script" } else { "contains script" }));
    }
    // HTML smuggling: a page that builds a file from embedded data and downloads it.
    let smuggling = (find_ci(b, b"atob(") || find_ci(b, b"base64")) && find_ci(b, b"new blob") && (find_ci(b, b".download") || find_ci(b, b"msSaveOrOpenBlob") || find_ci(b, b"createobjecturl"));
    if smuggling {
        out.push(f("html_smuggling", 3, "builds and downloads a file from data embedded in the page"));
    }
    if find_ci(b, b"<form") && find_ci(b, b"type=\"password\"") {
        out.push(f("password_form", 2, "contains a password form (a saved phishing page looks like this)"));
    }
    if find_ci(b, b"<!entity") && find_ci(b, b"system") {
        out.push(f("xml_external_entity", 3, "declares an external XML entity (XXE)"));
    }
    if find_ci(b, b"http-equiv=\"refresh\"") {
        out.push(f("auto_redirect", 1, "redirects to another page when opened"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(b: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(b)
    }
    fn go(name: &str, bytes: &[u8], opts: Value) -> Value {
        let v = json!({ "id": 7, "file": { "name": name, "content": b64(bytes) }, "_options": opts });
        run(serde_json::to_vec(&v).unwrap().as_slice())
    }
    fn kinds(out: &Value) -> Vec<String> {
        out["findings"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap().to_owned()).collect()
    }

    /// A ZIP of stored (uncompressed) entries.
    fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in entries {
            let off = out.len() as u32;
            let mut h = Vec::new();
            h.extend_from_slice(b"PK\x03\x04");
            h.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            h.extend_from_slice(&0u32.to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            h.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&h);
            out.extend_from_slice(data);
            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            cd.extend_from_slice(&off.to_le_bytes());
            cd.extend_from_slice(name.as_bytes());
        }
        let cd_off = out.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }
    fn exe() -> Vec<u8> {
        let mut v = b"MZ".to_vec();
        v.resize(200, 0);
        v
    }
    const PDF: &[u8] = b"%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [] /Count 0 >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF";

    #[test]
    fn clean_files_are_allowed() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        for (name, bytes, t) in [
            ("scan.pdf", PDF.to_vec(), "pdf"),
            ("photo.png", png.to_vec(), "png"),
            ("orders.csv", b"id,name\n1,Ann\n2,Bo\n".to_vec(), "csv"),
            ("data.json", b"{\"a\":1}".to_vec(), "json"),
            ("report.docx", zip(&[("[Content_Types].xml", b"<Types/>"), ("word/document.xml", b"<w:document/>")]), "docx"),
        ] {
            let out = go(name, &bytes, json!({}));
            assert_eq!(out["detected"]["type"], json!(t), "{name}: {out}");
            assert_eq!(out["verdict"], json!("allow"), "{name}: {out}");
            assert_eq!(out["findings"], json!([]), "{name}: {out}");
        }
    }

    #[test]
    fn disguised_program() {
        let out = go("invoice.pdf", &exe(), json!({}));
        assert_eq!(out["detected"]["type"], json!("exe"));
        assert_eq!(out["verdict"], json!("block"));
        assert_eq!(kinds(&out), vec!["type_mismatch", "executable"]);
        assert_eq!(out["findings"][0]["detail"], json!("named .pdf but the content is a Windows program (PE)"));
        // Content is removed, other fields kept.
        assert_eq!(out["file"], json!({ "name": "invoice.pdf" }));
        assert_eq!(out["id"], json!(7));
    }

    #[test]
    fn name_tricks() {
        let out = go("invoice.pdf.exe", &exe(), json!({}));
        assert!(kinds(&out).contains(&"double_extension".to_owned()), "{out}");
        let rtlo = go("photo\u{202E}gpj.exe", &exe(), json!({}));
        assert!(kinds(&rtlo).contains(&"bidi_in_name".to_owned()), "{rtlo}");
        // A dotted name with an ordinary last extension is fine.
        let ok = go("q3.v2.final.pdf", PDF, json!({}));
        assert_eq!(ok["verdict"], json!("allow"), "{ok}");
    }

    #[test]
    fn office_macros_and_external_template() {
        let docm = zip(&[("[Content_Types].xml", b"<Types/>"), ("word/document.xml", b"<w:document/>"), ("word/vbaProject.bin", b"\xd0\xcf\x11\xe0")]);
        let out = go("report.docx", &docm, json!({}));
        assert_eq!(kinds(&out), vec!["macros"]);
        assert_eq!(out["verdict"], json!("block"));
        let rels = br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="https://evil.example/t.dotm" TargetMode="External"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://neblex.com" TargetMode="External"/></Relationships>"#;
        let tpl = zip(&[("[Content_Types].xml", b"<Types/>"), ("word/document.xml", b"<w:document/>"), ("word/_rels/settings.xml.rels", rels)]);
        let out = go("cv.docx", &tpl, json!({}));
        assert_eq!(kinds(&out), vec!["external_template"], "{out}");
        assert_eq!(out["findings"][0]["detail"], json!("loads attachedTemplate from https://evil.example/t.dotm when opened"));
    }

    #[test]
    fn archive_contents() {
        let z = zip(&[("readme.txt", b"hi"), ("docs/invoice.pdf.js", b"WScript.Echo(1)"), ("inner.zip", b"PK\x05\x06"), ("../../etc/passwd", b"x"), ("photo.jpg", &exe())]);
        let out = go("bundle.zip", &z, json!({}));
        let k = kinds(&out);
        assert!(k.contains(&"executable_in_archive".to_owned()) && k.contains(&"nested_archive".to_owned()) && k.contains(&"path_traversal".to_owned()), "{out}");
        let ex = out["findings"].as_array().unwrap().iter().find(|f| f["kind"] == "executable_in_archive").unwrap();
        assert_eq!(ex["detail"], json!("contains programs or scripts: docs/invoice.pdf.js, photo.jpg"));
    }

    #[test]
    fn pdf_actions_including_hidden_names() {
        let js = b"%PDF-1.4\n1 0 obj << /Type /Catalog /OpenAction 2 0 R >> endobj\n2 0 obj << /S /J#61vaScript /JS (app.alert(1)) >> endobj\n%%EOF";
        let out = go("form.pdf", js, json!({}));
        assert_eq!(kinds(&out), vec!["pdf_javascript", "pdf_auto_action"], "{out}");
        assert_eq!(out["verdict"], json!("block"));
        // A JavaScript key inside a compressed object stream is found too.
        let inner = b"<< /S /Launch /F (cmd.exe) >>";
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(inner, 6);
        let mut p = b"%PDF-1.5\n3 0 obj << /Type /ObjStm /N 1 /First 4 /Filter /FlateDecode /Length 99 >>\nstream\n".to_vec();
        p.extend_from_slice(&packed);
        p.extend_from_slice(b"\nendstream\nendobj\n%%EOF");
        let out = go("a.pdf", &p, json!({}));
        assert_eq!(kinds(&out), vec!["pdf_launch"], "{out}");
    }

    #[test]
    fn pdf_stream_bytes_are_not_keys() {
        let mut p = b"%PDF-1.4\n4 0 obj << /Filter /DCTDecode /Length 12 >>\nstream\n\xa5\x8d}/JS\xacD\xf6\xf1#>\nendstream\nendobj\n%%EOF".to_vec();
        p.extend_from_slice(b"\n");
        let out = go("img.pdf", &p, json!({}));
        assert_eq!(out["findings"], json!([]), "{out}");
        let z = zip(&[("report.pdf", PDF)]);
        let out = go("docs.zip", &z, json!({}));
        assert_eq!(out["detected"]["type"], json!("zip"), "{out}");
        assert_eq!(out["verdict"], json!("allow"), "{out}");
    }

    #[test]
    fn svg_and_html() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" onload="fetch('//x')"><rect/></svg>"#;
        let out = go("logo.svg", svg, json!({}));
        assert_eq!(out["detected"]["type"], json!("svg"));
        assert_eq!(kinds(&out), vec!["script"]);
        assert_eq!(out["verdict"], json!("block"));
        let smug = br#"<html><body><script>var d=atob('TVqQ');var b=new Blob([d]);var a=document.createElement('a');a.href=URL.createObjectURL(b);a.download='x.iso';a.click();</script></body></html>"#;
        let out = go("statement.html", smug, json!({}));
        assert!(kinds(&out).contains(&"html_smuggling".to_owned()), "{out}");
    }

    #[test]
    fn allowed_types_and_size() {
        let out = go("notes.txt", b"hello there", json!({ "allowed_types": ["pdf", "png"], "max_size_mb": 0.000001 }));
        assert_eq!(kinds(&out), vec!["too_large", "type_not_allowed"]);
        assert_eq!(out["verdict"], json!("block"));
    }

    #[test]
    fn content_type_and_inputs() {
        let v = json!({ "attachment": format!("data:image/png;base64,{}", b64(PDF)), "filename": "x.png", "_options": { "field": "attachment" } });
        let out = run(serde_json::to_vec(&v).unwrap().as_slice());
        assert_eq!(out["claimed"]["content_type"], json!("image/png"));
        assert_eq!(kinds(&out), vec!["type_mismatch", "content_type_mismatch"], "{out}");
        assert!(out.get("attachment").is_none());
        assert_eq!(run(b"{\"file\":{\"name\":\"a\"}}")["ok"], json!(false));
        assert_eq!(run(b"{\"file\":\"%%%\"}")["ok"], json!(false));
        assert_eq!(run(b"[1]")[0]["ok"], json!(false));
    }

    #[test]
    fn unknown_extension_and_text_are_not_mismatches() {
        let out = go("export.dat", b"\x00\x01\x02binary", json!({}));
        assert_eq!(out["verdict"], json!("allow"), "{out}");
        let out = go("notes.txt", b"plain words here", json!({}));
        assert_eq!(out["detected"]["type"], json!("text"));
        assert_eq!(out["findings"], json!([]));
    }
}
