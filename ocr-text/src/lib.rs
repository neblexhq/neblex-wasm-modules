//! ocr-text: printed-text OCR with the Tesseract 5 LSTM engine (pure-Rust port),
//! for clean scans and documents. Same input/output shape as the `ocr` module.
use base64::Engine as _;
use serde_json::{Value, json};
use std::cell::RefCell;
use tesseract_core::api::{PageSegMode, Tesseract};

static MODEL: &[u8] = include_bytes!("../eng.traineddata");
const MAX_PIXELS: u64 = 40_000_000;

thread_local! {
    static ENGINE: RefCell<Option<Tesseract>> = const { RefCell::new(None) };
}

#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: i32) -> i32 {
    let mut buf: Vec<u8> = Vec::with_capacity(len.max(0) as usize);
    let ptr = buf.as_mut_ptr();
    core::mem::forget(buf);
    ptr as i32
}

#[unsafe(no_mangle)]
pub extern "C" fn invoke(ptr: i32, len: i32) -> i64 {
    let input = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let out = run_json(input);
    let out = serde_json::to_vec(&out)
        .unwrap_or_else(|_| b"{\"ok\":false,\"error\":\"serialize\"}".to_vec())
        .leak();
    ((out.as_ptr() as i64) << 32) | (out.len() as i64)
}

pub fn run_json(input: &[u8]) -> Value {
    match serde_json::from_slice::<Value>(input) {
        Ok(Value::Array(items)) => Value::Array(items.iter().map(run).collect()),
        Ok(v) => run(&v),
        Err(e) => json!({ "ok": false, "error": format!("input is not JSON: {e}") }),
    }
}

pub fn run(value: &Value) -> Value {
    let layout = value.get("layout").and_then(Value::as_str).unwrap_or("block");
    let psm = match layout {
        "block" => PageSegMode::SingleBlock,
        "auto" => PageSegMode::Auto,
        "line" => PageSegMode::SingleLine,
        other => {
            return json!({ "ok": false, "error": format!("unknown layout \"{other}\" (use \"block\", \"auto\" or \"line\")") });
        }
    };
    let Some((field, b64)) = find_image(value, String::new()) else {
        return json!({ "ok": false, "error": "no base64 image found in input (expected a PNG, JPEG or TIFF as base64 or a data:image URL)" });
    };
    if b64.trim_start().starts_with("UklGR") {
        return json!({ "ok": false, "source_field": field, "error": "WebP images are not supported; send PNG, JPEG or TIFF" });
    }
    let cleaned: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = match base64::engine::general_purpose::STANDARD.decode(cleaned) {
        Ok(b) => b,
        Err(e) => return json!({ "ok": false, "error": format!("invalid base64 in {field}: {e}") }),
    };
    // Check the size from the header before decoding, so an oversized image
    // is refused without allocating its pixels.
    if let Ok((w, h)) = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|_| ())
        .and_then(|r| r.into_dimensions().map_err(|_| ()))
    {
        if w as u64 * h as u64 > MAX_PIXELS {
            return json!({ "ok": false, "source_field": field, "error": format!("image is {w}x{h}; the limit is 40 megapixels") });
        }
    }
    let mut src = match Tesseract::decode_image(&bytes) {
        Ok(s) => s,
        Err(e) => return json!({ "ok": false, "source_field": field, "error": format!("could not decode image: {e}") }),
    };
    let (w, h) = (src.width.max(0) as u32, src.height.max(0) as u32);
    if w as u64 * h as u64 > MAX_PIXELS {
        return json!({ "ok": false, "source_field": field, "error": format!("image is {w}x{h}; the limit is 40 megapixels") });
    }
    despeckle(&mut src.data, src.width.max(0) as usize, src.height.max(0) as usize, src.channels as usize);
    invert_dark_bands(&mut src.data, src.width.max(0) as usize, src.height.max(0) as usize, src.channels as usize);
    let result = ENGINE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = Some(Tesseract::from_traineddata(MODEL).map_err(|e| format!("model: {e}"))?);
        }
        slot.as_mut().unwrap().recognize_page_result_psm(&src, psm)
    });
    let page = match result {
        Ok(p) => p,
        Err(e) => return json!({ "ok": false, "source_field": field, "error": e }),
    };
    let gap = word_gap(&page);
    let mut lines = Vec::new();
    let mut text = String::new();
    for block in &page.blocks {
        for para in &block.paras {
            for line in &para.lines {
                let words: Vec<_> = line.words.iter().filter(|w| !w.text.trim().is_empty()).collect();
                if words.is_empty() {
                    continue;
                }
                let line_text = join_words(&words, gap);
                let score = f64::from(words.iter().map(|w| w.conf).sum::<f32>()) / words.len() as f64 / 100.0;
                // The union of the word boxes: the line's own box can stop
                // short of words joined onto the row.
                let l = words.iter().map(|w| w.bbox.0).min().unwrap_or(line.bbox.0);
                let t = words.iter().map(|w| w.bbox.1).min().unwrap_or(line.bbox.1);
                let r = words.iter().map(|w| w.bbox.0 + w.bbox.2).max().unwrap_or(line.bbox.0 + line.bbox.2);
                let b = words.iter().map(|w| w.bbox.1 + w.bbox.3).max().unwrap_or(line.bbox.1 + line.bbox.3);
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&line_text);
                lines.push(json!({
                    "text": line_text,
                    "score": (score.clamp(0.0, 1.0) * 1000.0).round() / 1000.0,
                    "box": [l, t, r, b],
                }));
            }
        }
    }
    json!({
        "ok": true,
        "source_field": field,
        "width": w,
        "height": h,
        "layout": layout,
        "text": text,
        "lines": lines,
    })
}

/// The page's usual gap between two words, as a share of the text height. Typewriter fonts
/// leave a whole character cell between words, as wide as a column gap in a proportional font,
/// so the column threshold has to follow the page. The lower third of the gaps is taken
/// because tables add many wide ones.
fn word_gap(page: &tesseract_core::ccstruct::pageres::PageResult) -> f32 {
    let mut gaps = Vec::new();
    for line in page.blocks.iter().flat_map(|b| &b.paras).flat_map(|p| &p.lines) {
        let words: Vec<_> = line.words.iter().filter(|w| !w.text.trim().is_empty()).collect();
        let h = text_height(&words);
        gaps.extend(words.windows(2).map(|w| (w[1].bbox.0 - w[0].bbox.0 - w[0].bbox.2) as f32 / h as f32).filter(|g| *g > 0.0));
    }
    gaps.sort_by(f32::total_cmp);
    gaps.get(gaps.len() / 3).copied().unwrap_or(0.0)
}

fn text_height(words: &[&tesseract_core::ccstruct::pageres::WordResult]) -> i32 {
    let mut heights: Vec<i32> = words.iter().map(|w| w.bbox.3).collect();
    heights.sort_unstable();
    heights.get(heights.len() / 2).copied().unwrap_or(1).max(1)
}

/// Words are joined with one space; a gap wider than both the line's text height and 1.8 usual
/// word gaps (a table column or a label/value gap) becomes two spaces, the column gap
/// `key-value-extractor` reads tables and label/value pairs from.
fn join_words(words: &[&tesseract_core::ccstruct::pageres::WordResult], gap: f32) -> String {
    let column = text_height(words) as f32 * (1.8 * gap).max(1.0);
    let mut out = String::new();
    let mut prev_right: Option<i32> = None;
    for w in words {
        if let Some(r) = prev_right {
            out.push_str(if (w.bbox.0 - r) as f32 > column { "  " } else { " " });
        }
        out.push_str(w.text.trim());
        prev_right = Some(w.bbox.0 + w.bbox.2);
    }
    out
}

/// Removes fax speckle from a black-and-white image: dark dots of one or two pixels (a small period is three or more), and
/// single light pixels inside a stroke. Gray and color images are left alone, as are clean
/// black-and-white ones (fewer than 2 dots per 100,000 pixels), so thin marks stay.
fn despeckle(data: &mut [u8], w: usize, h: usize, ch: usize) {
    const MAX_DOT: usize = 2;
    if w < 3 || h < 3 || data.len() < w * h * ch {
        return;
    }
    let colors = ch.min(3);
    if data.chunks_exact(ch).take(w * h).any(|p| p[..colors].iter().any(|v| *v > 8 && *v < 247)) {
        return;
    }
    let mut dark: Vec<bool> = data.chunks_exact(ch).take(w * h).map(|p| p[0] < 128).collect();
    let mut seen = vec![false; w * h];
    let mut dots: Vec<usize> = Vec::new();
    let mut count = 0;
    let mut stack = Vec::new();
    let mut part = Vec::new();
    for start in 0..w * h {
        if !dark[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        part.clear();
        while let Some(i) = stack.pop() {
            part.push(i);
            let (x, y) = (i % w, i / w);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if dark[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        if part.len() <= MAX_DOT {
            dots.extend_from_slice(&part);
            count += 1;
        }
    }
    if count * 50_000 < w * h {
        return;
    }
    let mut set = |i: usize, v: u8| data[i * ch..i * ch + colors].iter_mut().for_each(|c| *c = v);
    for i in dots {
        dark[i] = false;
        set(i, 255);
    }
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            if !dark[i] && dark[i - 1] && dark[i + 1] && dark[i - w] && dark[i + w] {
                set(i, 0);
            }
        }
    }
}

/// Turns light text on a dark band (a shaded table header) into dark text on light, which the
/// engine reads; it skips such bands otherwise. A band is a connected area of dark 8x8 cells at
/// least a fifth of the page wide, at most a twelfth of its height, and mostly filled.
fn invert_dark_bands(data: &mut [u8], w: usize, h: usize, ch: usize) {
    const C: usize = 8;
    let (cw, rows) = (w / C, h / C);
    if cw < 10 || rows < 10 || data.len() < w * h * ch {
        return;
    }
    let colors = ch.min(3);
    let mut mean = vec![0u32; cw * rows];
    for y in 0..rows * C {
        for x in 0..cw * C {
            let i = (y * w + x) * ch;
            mean[y / C * cw + x / C] += data[i..i + colors].iter().map(|v| u32::from(*v)).sum::<u32>() / colors as u32;
        }
    }
    mean.iter_mut().for_each(|m| *m /= (C * C) as u32);
    let mut sorted = mean.clone();
    sorted.sort_unstable();
    let paper = sorted[sorted.len() * 3 / 4];
    let dark: Vec<bool> = mean.iter().map(|m| *m * 10 < paper * 7).collect();
    let mut seen = vec![false; dark.len()];
    for start in 0..dark.len() {
        if !dark[start] || seen[start] {
            continue;
        }
        let (mut x0, mut x1, mut y0, mut y1, mut n) = (cw, 0, rows, 0, 0);
        let mut stack = vec![start];
        seen[start] = true;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % cw, i / cw);
            (x0, x1, y0, y1, n) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y), n + 1);
            let mut visit = |j: usize| {
                if dark[j] && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 { visit(i - 1); }
            if x + 1 < cw { visit(i + 1); }
            if y > 0 { visit(i - cw); }
            if y + 1 < rows { visit(i + cw); }
        }
        let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
        if bw * 5 < cw || bh * 12 > rows || bh < 3 || n * 10 < bw * bh * 6 {
            continue;
        }
        for y in (y0 * C).saturating_sub(C / 2)..((y1 + 1) * C + C / 2).min(h) {
            // Each 8-pixel column of the row is inverted where the band is present, so a
            // slightly tilted band does not darken the paper next to it.
            for x in x0 * C..(x1 + 1) * C {
                let cy = (y / C).clamp(y0, y1);
                let cx = x / C;
                if !(cx.saturating_sub(2)..=(cx + 2).min(cw - 1)).any(|c| dark[cy * cw + c]) {
                    continue;
                }
                let i = (y * w + x) * ch;
                data[i..i + colors].iter_mut().for_each(|v| *v = 255 - *v);
            }
        }
    }
}

/// Depth-first search for the first string that is a base64 image.
fn find_image(v: &Value, path: String) -> Option<(String, String)> {
    match v {
        Value::String(s) => {
            let t = s.trim_start();
            if let Some(i) = t.find(";base64,").filter(|_| t.starts_with("data:image/")) {
                return Some((path, t[i + 8..].to_string()));
            }
            // PNG, JPEG, TIFF (little- and big-endian), and WebP so it can be
            // refused with a clear message.
            if ["iVBORw0KGgo", "/9j/", "SUkqA", "TU0AK", "UklGR"].iter().any(|p| t.starts_with(p)) {
                return Some((path, t.to_string()));
            }
            None
        }
        Value::Object(m) => m.iter().find_map(|(k, v)| {
            find_image(v, if path.is_empty() { k.clone() } else { format!("{path}.{k}") })
        }),
        Value::Array(a) => a.iter().enumerate().find_map(|(i, v)| find_image(v, format!("{path}[{i}]"))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_sample_invoice() {
        let out = run_json(include_bytes!("../test/sample.json"));
        assert_eq!(out["ok"], true, "{out}");
        assert_eq!(out["source_field"], "attachment.content");
        let text = out["text"].as_str().unwrap();
        // Table columns are joined with two spaces, so key-value-extractor can find them.
        assert!(text.contains("Northwind Supply Co.  Invoice INV-20417"), "{text}");
        assert!(text.contains("Hydraulic hose 3/8 in, 10 ft  12  38.90  466.80"), "{text}");
        assert!(text.contains("Total due (USD)  1,081.80"), "{text}");
    }

    #[test]
    fn no_image_is_an_error() {
        let out = run_json(br#"{"text": "no picture here"}"#);
        assert_eq!(out["ok"], false);
    }
}
