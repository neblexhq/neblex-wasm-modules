//! Port of the `PAGE_RES` result model (pageres.h) — the six-level structure
//! the C++ result iterators walk and the output renderers read: page →
//! block → paragraph → textline → word → symbol, each with the bounding box
//! and confidence the renderers emit.

/// A page-axis box, `(left, top, width, height)` in leptonica top-down
/// coordinates — the form every renderer prints.
pub type Box4 = (i32, i32, i32, i32);

/// One recognized symbol: the character, its slot-claimed box and its own
/// certainty-derived confidence (`LTRResultIterator::Confidence(RIL_SYMBOL)`:
/// `clip(100 + 5 * cert, 0, 100)` — no `kCertaintyScale`).
#[derive(Clone, Debug)]
pub struct SymbolResult {
    pub text: String,
    pub bbox: Box4,
    pub conf: f32,
}

/// One recognized word: the beam's word text, its slot-claimed box
/// (`ReplaceCurrentWord` → `BoxWord`) and the `SearchWords`-scaled confidence
/// (`clip(100 + 5 * kCertaintyScale * min(space_cert, min_char_cert), 0, 100)`).
#[derive(Clone, Debug, Default)]
pub struct WordResult {
    pub text: String,
    pub bbox: Box4,
    /// `PageIterator::Baseline(RIL_WORD)`: the word's own baseline endpoints
    /// in page coordinates. Vertical (PSM 5) words keep their top-to-bottom
    /// baseline here; horizontal words leave it `None` and the PDF renderer
    /// derives it from the row spline.
    pub baseline: Option<(i32, i32, i32, i32)>,
    pub conf: f32,
    /// The `SearchWords` certainty before the 0..100 mapping:
    /// `min(space_certainty, best_choice certainty) * kCertaintyScale`
    /// (linerec.cpp:289). `LTRResultIterator::Confidence` averages this for
    /// the line and block levels, then applies `100 + 5 * mean`; averaging the
    /// already-clipped `conf` loses the negative tail the PSM 5 PAGE lines
    /// expose.
    pub certainty: f32,
    /// Per-character results in order; `bbox` is their union.
    pub symbols: Vec<SymbolResult>,
    /// `BlanksBeforeWord` — the hOCR choice maps offset by this.
    pub leading_space: bool,
    /// `CTC_symbol_choices` (mode 2): alternatives per character.
    pub ctc_choices: Vec<Vec<(String, f32)>>,
    /// `segmented_timesteps` (mode 1): per-character timestep choices.
    pub segmented_timesteps: Vec<Vec<Vec<(String, f32)>>>,
}

/// One text line: its box (`ROW::restricted_bounding_box` — the union of the
/// row's word-list WERD boxes, i.e. the as-cut member boxes when the line
/// recognized as a combo), the baseline endpoints and row attributes hOCR
/// reads, and the words.
#[derive(Clone, Debug)]
pub struct LineResultBoxes {
    pub bbox: Box4,
    /// The line box the paragraph detector sees before `ReplaceCurrentWord`
    /// widened the rendered WERD union with fake slabs.
    pub layout_bbox: Box4,
    /// `ROW::bounding_box()` — the row's full blob hull without the
    /// restricted-box dots filter. `PageIterator::BoundingBox(RIL_PARA)` unions
    /// this over the paragraph's rows (pageiterator.cpp:317-327), so it can be
    /// larger than the line's [`bbox`](Self::bbox).
    pub row_bbox: Box4,
    /// `PageIterator::Baseline`: the two endpoints `(x1, y1, x2, y2)` of the
    /// row's baseline in page coordinates, or `None` where the C++ fit fails.
    pub baseline: Option<(i32, i32, i32, i32)>,
    /// `PageIterator::RowAttributes`: `x_height + ascenders - descenders`,
    /// `descenders`, `ascenders`.
    pub row_height: f32,
    pub descenders: f32,
    pub ascenders: f32,
    /// The row's fitted baseline (`ROW::baseline`) in image coordinates —
    /// the PAGE renderer samples it at each word edge to collect the
    /// per-word baseline points (`AddBaselineToPTA`).
    pub row_baseline: crate::ccstruct::quspline::Qspline,
    /// The block is vertical text (`WritingDirection::TopToBottom`): the
    /// PAGE renderer's `ttb_flag`. The word polygons and baselines then come
    /// from the *word* boxes transposed into the reading frame
    /// (pagerenderer.cpp:907, 968), and the page-frame baseline of a line is
    /// near-vertical.
    pub vertical: bool,
    /// `PageIterator::Orientation`'s page-rotation enum (0 = up, 1 = right,
    /// 2 = down, 3 = left). The hOCR renderer prints `textangle
    /// 360 - orientation * 90` instead of baseline coordinates for a
    /// non-upright line (`AddBaselineCoordsTohOCR`, hocrrenderer.cpp:51-58);
    /// PAGE XML prints it in the region's `orientation {}`.
    pub text_orientation: i32,
    pub words: Vec<WordResult>,
}

/// One paragraph. The port's modes make one paragraph per block, so the box
/// equals the block's.
#[derive(Clone, Debug)]
pub struct ParaResult {
    pub bbox: Box4,
    pub lines: Vec<LineResultBoxes>,
}

/// One block: the box is the union of its lines' boxes
/// (`PageIterator::BoundingBox(RIL_BLOCK)`).
#[derive(Clone, Debug)]
pub struct BlockResult {
    pub bbox: Box4,
    pub paras: Vec<ParaResult>,
}

/// The whole recognized page — level 1 of the C++ iterator's hierarchy. The
/// page row's box is the `rect_` (`rect_left_`, `rect_top_`, width, height)
/// the C++ prints from, and `page_num` is the 1-based page id.
#[derive(Clone, Debug)]
pub struct PageResult {
    pub page_num: i32,
    pub page_box: Box4,
    pub blocks: Vec<BlockResult>,
}

/// Union of a non-empty list of boxes.
pub(crate) fn union_boxes(boxes: &[Box4]) -> Box4 {
    debug_assert!(!boxes.is_empty(), "union_boxes of no boxes");
    let (mut l, mut t, mut r, mut b) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &(x, y, w, h) in boxes {
        l = l.min(x);
        t = t.min(y);
        r = r.max(x + w);
        b = b.max(y + h);
    }
    (l, t, r - l, b - t)
}

/// C++ `HOcrEscape` (baseapi.cpp:2327): the five HTML-significant characters
/// become entities, everything else passes through byte-wise.
/// `hocr_str.precision(8)` with the default float format: eight significant
/// digits, trailing zeros stripped.
fn hocr_conf(v: f32) -> String {
    let text = format!("{v:.7e}");
    let (mantissa, exp) = text.split_once('e').unwrap_or((&text, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(|c| c.is_ascii_digit()).collect();
    let mut digits = digits;
    if exp >= 0 {
        let int_len = exp as usize + 1;
        if digits.len() <= int_len {
            digits.extend(std::iter::repeat_n('0', int_len - digits.len()));
            return if negative {
                format!("-{digits}")
            } else {
                digits
            };
        }
        let (int, frac) = digits.split_at(int_len);
        let frac = frac.trim_end_matches('0');
        let out = if frac.is_empty() {
            int.to_string()
        } else {
            format!("{int}.{frac}")
        };
        return if negative { format!("-{out}") } else { out };
    }
    let zeros = (-exp - 1) as usize;
    let frac = format!("{}{}", "0".repeat(zeros), digits);
    let frac = frac.trim_end_matches('0');
    let out = if frac.is_empty() {
        "0".to_string()
    } else {
        format!("0.{frac}")
    };
    if negative { format!("-{out}") } else { out }
}

pub(crate) fn hocr_escape(text: &str) -> String {
    let mut s = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '&' => s.push_str("&amp;"),
            '"' => s.push_str("&quot;"),
            '\'' => s.push_str("&#39;"),
            _ => s.push(c),
        }
    }
    s
}

/// `std::stringstream` with `imbue(classic)` and `precision(8)` — printf
/// `%g` with 8 significant digits: fixed notation for the magnitudes hOCR
/// emits (coefficients and pixel heights), trailing zeros stripped. A float
/// is first widened to its exact double, as `operator<<(float)` promotes.
fn hocr_num(x: f64) -> String {
    if x == 0.0 {
        // `std::round(-0.4)` keeps the sign; `%g` prints that as "-0".
        return if x.is_sign_negative() {
            "-0".into()
        } else {
            "0".into()
        };
    }
    let exp = x.abs().log10().floor() as i32;
    if (-4..8).contains(&exp) {
        let dec = (7 - exp).max(0) as usize;
        let s = format!("{x:.dec$}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        // Scientific fallback (never reached by pixel-range values).
        format!("{x:.7e}")
    }
}

/// `round(p * 1000.0) / 1000.0` streamed through the same 8-digit `%g` — the
/// baseline coefficients, computed and printed as doubles. `f64::round` is
/// the C++ `std::round` (half away from zero).
fn hocr_coeff(p: f64) -> String {
    hocr_num((p * 1000.0).round() / 1000.0)
}

/// `AddBoxTohOCR` (hocrrenderer.cpp:89): `title="bbox left top right bottom`
/// through the closing text. For a text line the baseline coefficients of
/// `AddBaselineCoordsTohOCR` and the row attributes follow: the endpoints
/// move to the frame whose origin is the line box's bottom-left, the slope
/// and intercept are printed as `round(· * 1000) / 1000`, and `x_size`,
/// `x_descenders` (sign-flipped) and `x_ascenders` stream as 8-digit `%g`.
/// The port's pipeline only ever produces upright blocks, so the
/// `textangle` branch never fires.
fn hocr_bbox(bbox: Box4, line: Option<&LineResultBoxes>) -> String {
    let (l, t, w, h) = bbox;
    let (r, b) = (l + w, t + h);
    let mut s = format!("bbox {l} {t} {r} {b}");
    if let Some(line) = line {
        if line.text_orientation != 0 {
            // `AddBaselineCoordsTohOCR` prints only the rotation for a
            // non-upright textline (hocrrenderer.cpp:54-58).
            s.push_str(&format!("; textangle {}", 360 - line.text_orientation * 90));
        } else if let Some((x1, y1, x2, y2)) = line.baseline {
            // "the bottom left of the bounding box is the origin".
            let (x1, x2, y1, y2) = (x1 - l, x2 - l, y1 - b, y2 - b);
            if x1 != x2 {
                let p1 = f64::from(y2 - y1) / f64::from(x2 - x1);
                let p0 = f64::from(y1) - p1 * f64::from(x1);
                s.push_str(&format!("; baseline {} {}", hocr_coeff(p1), hocr_coeff(p0)));
            }
        }
        s.push_str(&format!(
            "; x_size {}; x_descenders {}; x_ascenders {}",
            hocr_num(f64::from(line.row_height)),
            hocr_num(f64::from(-line.descenders)),
            hocr_num(f64::from(line.ascenders)),
        ));
    }
    s
}

/// `TessHOcrRenderer::BeginDocumentHandler` (hocrrenderer.cpp:480) once per
/// document: the XML declaration, the XHTML head whose `<title>` is the
/// `BeginDocument(document_title)` string (empty by default), the system and
/// capability meta rows, and the opened `<body>`. `TESSERACT_VERSION_STR`
/// carries the ported version.
pub fn hocr_document_header(title: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Transitional//EN\"\n\
         \x20   \"http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd\">\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"en\" lang=\"en\">\n\
         \x20<head>\n\
         \x20\x20<title>{title}</title>\n\
         \x20\x20<meta http-equiv=\"Content-Type\" content=\"text/html;charset=utf-8\"/>\n\
         \x20\x20<meta name='ocr-system' content='tesseract 5.5.3' />\n\
         \x20\x20<meta name='ocr-capabilities' content='ocr_page ocr_carea ocr_par\
         \x20ocr_line ocrx_word ocrp_dir ocrp_lang ocrp_wconf'/>\n\
         \x20</head>\n\
         \x20<body>\n"
    )
}

/// `TessHOcrRenderer::EndDocumentHandler` (hocrrenderer.cpp:507).
pub fn hocr_document_footer() -> String {
    " </body>\n</html>\n".to_string()
}

/// `TessAltoRenderer`'s document opening — the XML declaration, the ns-v3
/// root (altorenderer.cpp:82-108), written on the first page because it
/// needs `GetInputName()` for `<fileName>` (empty string when the API got no
/// name, baseapi.cpp:203) and `TessBaseAPI::Version()` for
/// `<softwareVersion>` — `TESSERACT_VERSION_STR`, which the port stamps as
/// the version it mirrors.
pub fn alto_document_header(input_name: &str, version: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <alto xmlns=\"http://www.loc.gov/standards/alto/ns-v3#\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
         xsi:schemaLocation=\"http://www.loc.gov/standards/alto/ns-v3# \
         http://www.loc.gov/alto/v3/alto-3-0.xsd\">\n\
         \t<Description>\n\
         \t\t<MeasurementUnit>pixel</MeasurementUnit>\n\
         \t\t<sourceImageInformation>\n\
         \t\t\t<fileName>{input_name}</fileName>\n\
         \t\t</sourceImageInformation>\n\
         \t\t<OCRProcessing ID=\"OCR_0\">\n\
         \t\t\t<ocrProcessingStep>\n\
         \t\t\t\t<processingSoftware>\n\
         \t\t\t\t\t<softwareName>Tesseract</softwareName>\n\
         \t\t\t\t\t<softwareVersion>{version}</softwareVersion>\n\
         \t\t\t\t</processingSoftware>\n\
         \t\t\t</ocrProcessingStep>\n\
         \t\t</OCRProcessing>\n\
         \t</Description>\n\
         \t<Layout>\n"
    )
}

/// `TessAltoRenderer::EndDocumentHandler` (altorenderer.cpp:125).
pub fn alto_document_footer() -> String {
    "\t</Layout>\n</alto>\n".to_string()
}

impl PageResult {
    /// The text the `TessTextRenderer` appends — `GetUTF8Text` byte for byte:
    /// each line's words joined with single spaces, lines inside a paragraph
    /// by one newline, and paragraphs (within or across blocks) by a blank
    /// row.
    pub fn to_txt(&self) -> String {
        // `GetUTF8Text` walks RIL_PARA (baseapi.cpp:1307-1337), so paragraphs
        // are separated by a blank line even inside one block.
        self.blocks
            .iter()
            .flat_map(|b| b.paras.iter())
            .map(|p| {
                p.lines
                    .iter()
                    .map(|l| {
                        l.words
                            .iter()
                            .map(|w| w.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// `TessBaseAPI::GetBoxText` (baseapi.cpp:1497) rendered through
    /// `TessBoxTextRenderer` (renderer.cpp:213): one line per symbol of every
    /// word in reading order, `"%s %d %d %d %d %d\n"` with the symbol text,
    /// the box's left, the y-up bottom (`image_height − y-down bottom`), the
    /// right, the y-up top (`image_height − y-down top`) and the 0-based
    /// `imagenum()` page number. A rejected symbol's text is a space — the
    /// C++ replaces it byte-wise with `kTesseractReject` (`'~'`,
    /// baseapi.cpp:103) so the box file stays parseable.
    pub fn to_box(&self) -> String {
        // The model stores the 1-based id the TSV renderer wants; the box
        // renderer is handed `imagenum()`, the 0-based document index.
        let page_num = self.page_num - 1;
        let image_height = self.page_box.3;
        let mut s = String::new();
        for block in &self.blocks {
            for para in &block.paras {
                for line in &para.lines {
                    for word in &line.words {
                        for symbol in &word.symbols {
                            let (left, top, width, height) = symbol.bbox;
                            let text: String = symbol
                                .text
                                .chars()
                                .map(|c| if c == ' ' { '~' } else { c })
                                .collect();
                            s.push_str(&format!(
                                "{text} {left} {} {} {} {page_num}\n",
                                image_height - (top + height),
                                left + width,
                                image_height - top,
                            ));
                        }
                    }
                }
            }
        }
        s
    }

    /// `TessBaseAPI::GetLSTMBoxText` (lstmboxrenderer.cpp:41) through
    /// `TessLSTMBoxRenderer`: one row per symbol, but every row carries the
    /// *textline's* box (`BoundingBox(RIL_TEXTLINE)`), widened at the right by
    /// 5 and flipped to y-up (`AddBoxToLSTM`). A word's last symbol is followed
    /// by a word-end row (`"  " + left`), a textline's last symbol by a
    /// textline-end row (`"\t " + left`), and the page gets a final end row.
    /// `page_num` is `imagenum()`, the 0-based document index.
    pub fn to_lstmbox(&self) -> String {
        let page_num = self.page_num - 1;
        let image_height = self.page_box.3;
        // `AddBoxToLSTM`: `image_height - bottom`, `right + 5`,
        // `image_height - top`, the page number, each space-prefixed.
        let add_box = |s: &mut String, box4: (i32, i32, i32, i32)| {
            let (_, top, right, bottom) = box4;
            s.push_str(&format!(
                " {} {} {} {}",
                image_height - bottom,
                right + 5,
                image_height - top,
                page_num
            ));
        };
        let mut s = String::new();
        let mut first = true;
        // The previous symbol's line box: the close rows print it, since the
        // C++ sets `left/top/right/bottom` after emitting them.
        let mut prev = (0, 0, 0, 0);
        for block in &self.blocks {
            for para in &block.paras {
                for line in &para.lines {
                    let (ll, lt, lw, lh) = line.bbox;
                    let line_box = (ll, lt, ll + lw, lt + lh);
                    for (wi, word) in line.words.iter().enumerate() {
                        for (si, symbol) in word.symbols.iter().enumerate() {
                            if !first {
                                // `IsAtBeginningOf(RIL_TEXTLINE)` wins over
                                // `IsAtBeginningOf(RIL_WORD)`: the first symbol
                                // of a line closes the line, any other first
                                // symbol of a word closes the word.
                                if si == 0 && wi == 0 {
                                    s.push_str(&format!("\t {}", prev.0));
                                    add_box(&mut s, prev);
                                    s.push('\n');
                                } else if si == 0 {
                                    s.push_str(&format!("  {}", prev.0));
                                    add_box(&mut s, prev);
                                    s.push('\n');
                                }
                            }
                            first = false;
                            s.push_str(&symbol.text);
                            s.push_str(&format!(" {}", line_box.0));
                            add_box(&mut s, line_box);
                            s.push('\n');
                            prev = line_box;
                        }
                    }
                }
            }
        }
        if !first {
            // `// end of PAGE` — only reached on a non-empty page.
            s.push_str(&format!("\t {}", prev.0));
            add_box(&mut s, prev);
            s.push('\n');
        }
        s
    }

    /// `TessBaseAPI::GetWordStrBoxText` (wordstrboxrenderer.cpp:40) through
    /// `TessWordStrBoxRenderer`: one `WordStr` row per textline holding that
    /// line's box in y-up form (`left`, `H − bottom`, `right`, `H − top`, the
    /// 0-based page number) followed by ` #`, then every word's text and a
    /// trailing space. Each line after the first is preceded by a close row for
    /// the *previous* line (`"\n\t " + right + 1 …`), and one last close row
    /// closes the final line.
    pub fn to_wordstrbox(&self) -> String {
        let page_num = self.page_num - 1;
        let image_height = self.page_box.3;
        // `"\n\t " + (right + 1) + " " + (H − bottom) + " " + (right + 5) +
        // " " + (H − top) + " " + page`.
        let close_row = |s: &mut String, box4: (i32, i32, i32, i32)| {
            let (_, top, right, bottom) = box4;
            s.push_str(&format!(
                "\n\t {} {} {} {} {}\n",
                right + 1,
                image_height - bottom,
                right + 5,
                image_height - top,
                page_num
            ));
        };
        let mut s = String::new();
        let mut first_line = true;
        let mut prev = (0, 0, 0, 0);
        for block in &self.blocks {
            for para in &block.paras {
                for line in &para.lines {
                    if line.words.is_empty() {
                        continue;
                    }
                    let (ll, lt, lw, lh) = line.bbox;
                    let line_box = (ll, lt, ll + lw, lt + lh);
                    if first_line {
                        first_line = false;
                    } else {
                        close_row(&mut s, prev);
                    }
                    let (left, top, right, bottom) = line_box;
                    s.push_str(&format!(
                        "WordStr {left} {} {right} {} {page_num} #",
                        image_height - bottom,
                        image_height - top
                    ));
                    for word in &line.words {
                        s.push_str(&word.text);
                        s.push(' ');
                    }
                    prev = line_box;
                }
            }
        }
        // `if (left != 0 && top != 0 && right != 0 && bottom != 0)` — the raw
        // C++ box, so a line touching the origin on any edge suppresses it.
        if !first_line && prev.0 != 0 && prev.1 != 0 && prev.2 != 0 && prev.3 != 0 {
            close_row(&mut s, prev);
        }
        s
    }

    /// `TessBaseAPI::GetUNLVText` (baseapi.cpp:1546) through
    /// `TessUnlvRenderer`: the plain text in reading order, one space between
    /// the words of a textline and a newline at each textline's end (the `W_EOL`
    /// word), then one final newline. UNLV is **Latin-1**, not UTF-8: each
    /// unichar is emitted as one byte, the seven typographic characters the
    /// C++ maps through `kUniChs`/`kLatinChs` (baseapi.cpp:1537-1539) are
    /// transliterated first, and anything above U+00FF becomes
    /// `kUNLVReject` (`'~'`). A space or an in-word reject also prints `'~'`;
    /// a rejected symbol would print `kUNLVSuspect` (`'^'`), but the port's
    /// model carries no reject map. The `unlv_crunch_mode` branch is
    /// unreachable here: it is only ever set by the legacy
    /// `unlv_tilde_crunching` pipeline, which the port does not run.
    pub fn to_unlv(&self) -> Vec<u8> {
        // `kUniChs` -> `kLatinChs` (baseapi.cpp:1537-1539).
        const K_UNI_CHS: [u32; 7] = [0x20ac, 0x201c, 0x201d, 0x2018, 0x2019, 0x2022, 0x2014];
        const K_LATIN_CHS: [u8; 7] = [0xa2, b'"', b'"', b'\'', b'\'', 0xb7, b'-'];
        let mut s = Vec::new();
        // `last_char_was_newline` decides the inter-word space and whether a
        // textline's `W_EOL` newline is emitted.
        let mut last_char_was_newline = true;
        for block in &self.blocks {
            for para in &block.paras {
                for line in &para.lines {
                    for word in &line.words {
                        // `if (i < length && wordstr[offset] != 0)` — an empty
                        // word writes nothing at all, not even its separator.
                        if word.text.is_empty() {
                            continue;
                        }
                        if !last_char_was_newline {
                            s.push(b' ');
                        } else {
                            last_char_was_newline = false;
                        }
                        for c in word.text.chars() {
                            if c == ' ' || c == '~' {
                                s.push(b'~');
                                continue;
                            }
                            let mut uni_ch = c as u32;
                            if let Some(i) = K_UNI_CHS.iter().position(|&u| u == uni_ch) {
                                uni_ch = u32::from(K_LATIN_CHS[i]);
                            }
                            if uni_ch <= 0xff {
                                s.push(uni_ch as u8);
                            } else {
                                s.push(b'~');
                            }
                        }
                    }
                    // The textline's last word carries `W_EOL`.
                    if !last_char_was_newline {
                        s.push(b'\n');
                        last_char_was_newline = true;
                    }
                }
            }
        }
        s.push(b'\n');
        s
    }

    /// The page body `TessHOcrRenderer::AddImageHandler` appends —
    /// `TessBaseAPI::GetHOCRText` (hocrrenderer.cpp:132) byte for byte.
    /// `input_name` is `SetInputName`'s string (the CLI's raw image
    /// argument; `None` prints `unknown`), `lang` the loaded language emitted
    /// as the paragraph's `lang=`, and `scan_res` `GetSourceYResolution`.
    /// The document header/footer come from
    /// [`hocr_document_header`]/[`hocr_document_footer`] once per document.
    ///
    /// Structure: `ocr_page` > `ocr_carea` block > `ocr_par` > `ocr_line` >
    /// `ocrx_word` with 1-based `page_id` in every `id=` and per-document
    /// counters (`bcnt`/`pcnt`/`lcnt`/`wcnt`, starting at 1, bumped at close).
    /// Only upright blocks exist in the port's pipeline, so the
    /// `textangle` branch of `AddBaselineCoordsTohOCR` never fires; the
    /// line title carries the `baseline p1 p0` coefficients fitted from the
    /// baseline endpoints relative to the line box's bottom-left, then the
    /// row attributes (`x_size`, `-x_descenders`, `x_ascenders`). Words print
    /// the `(int)`-truncated confidence; `font_info`/`hocr_char_boxes` and
    /// the LSTM-choice modes stay off, as the CLI's hocr config sets.
    pub fn to_hocr(
        &self,
        input_name: Option<&str>,
        lang: &str,
        scan_res: i32,
        char_boxes: bool,
        choice_mode: i32,
        rating_coefficient: f64,
    ) -> String {
        // `int page_id = page_number + 1;` — the model stores the 1-based id.
        let page_id = self.page_num;
        let page_number = self.page_num - 1;
        let mut s = String::new();
        let (pl, pt, pw, ph) = self.page_box;
        s.push_str("  <div class='ocr_page' id='page_");
        s.push_str(&page_id.to_string());
        s.push_str("' title='image \"");
        match input_name {
            Some(name) if !name.is_empty() => s.push_str(&hocr_escape(name)),
            _ => s.push_str("unknown"),
        }
        s.push_str(&format!(
            "\"; bbox {pl} {pt} {pw} {ph}; ppageno {page_number}; scan_res {scan_res} {scan_res}'>\n"
        ));
        let mut bcnt = 1;
        let mut pcnt = 1;
        let mut lcnt = 1;
        let mut wcnt = 1;
        let mut scnt = 1usize;
        for block in &self.blocks {
            // `if (res_it->Empty(RIL_WORD)) … continue` — empty containers
            // never open, and their counters stay untouched.
            if !block
                .paras
                .iter()
                .any(|p| p.lines.iter().any(|l| !l.words.is_empty()))
            {
                continue;
            }
            s.push_str(&format!(
                "   <div class='ocr_carea' id='block_{page_id}_{bcnt}' title=\"{}\">",
                hocr_bbox(block.bbox, None)
            ));
            for para in &block.paras {
                if !para.lines.iter().any(|l| !l.words.is_empty()) {
                    continue;
                }
                s.push_str(&format!(
                    "\n    <p class='ocr_par' id='par_{page_id}_{pcnt}' lang='{lang}' title=\"{}\">",
                    hocr_bbox(para.bbox, None)
                ));
                for line in &para.lines {
                    if line.words.is_empty() {
                        continue;
                    }
                    s.push_str(&format!(
                        "\n     <span class='ocr_line' id='line_{page_id}_{lcnt}' title=\"{}\">",
                        hocr_bbox(line.bbox, Some(line))
                    ));
                    for word in &line.words {
                        let (l, t, w, h) = word.bbox;
                        s.push_str(&format!(
                            "\n      <span class='ocrx_word' id='word_{page_id}_{wcnt}' \
                             title='bbox {l} {t} {} {}; x_wconf {}'>",
                            l + w,
                            t + h,
                            // `static_cast<int>` — truncation toward zero.
                            word.conf as i32,
                        ));
                        let mut ccnt = 1usize;
                        let mut tcnt = 1usize;
                        let lead = usize::from(word.leading_space);
                        if char_boxes {
                            for (si, symbol) in word.symbols.iter().enumerate() {
                                let (l, t, w, h) = symbol.bbox;
                                s.push_str(&format!(
                                    "\n       <span class='ocrx_cinfo' \
                                     title='x_bboxes {l} {t} {} {}; x_conf {}'>",
                                    l + w,
                                    t + h,
                                    hocr_conf(symbol.conf)
                                ));
                                s.push_str(&hocr_escape(&symbol.text));
                                s.push_str("</span>");
                                // Mode 1 with char boxes emits the lattice
                                // timesteps after the chosen character.
                                if choice_mode == 1 {
                                    if let Some(seg) = word.segmented_timesteps.get(si + lead) {
                                        if !seg.is_empty() {
                                            s.push_str(&format!(
                                                "\n        <span class='ocr_symbol' \
                                                 id='symbol_{page_id}_{wcnt}_{scnt}'>"
                                            ));
                                            for timestep in seg {
                                                s.push_str(&format!(
                                                    "\n         <span class='ocrx_cinfo' \
                                                     id='timestep{page_id}_{wcnt}_{tcnt}'>"
                                                ));
                                                for (text, conf) in timestep {
                                                    s.push_str(&format!(
                                                        "\n          <span \
                                                         class='ocrx_cinfo' \
                                                         id='choice_{page_id}_{wcnt}_{ccnt}' \
                                                         title='x_confs {}'>{}</span>",
                                                        (*conf * 100.0) as i32,
                                                        hocr_escape(text)
                                                    ));
                                                    ccnt += 1;
                                                }
                                                s.push_str("</span>");
                                                tcnt += 1;
                                            }
                                            s.push_str("\n        </span>");
                                            scnt += 1;
                                        }
                                    }
                                } else if choice_mode == 2 {
                                    let choices: Vec<&(String, f32)> = word
                                        .ctc_choices
                                        .get(si + lead)
                                        .map(|c| {
                                            c.iter()
                                                .filter(|(text, _)| text.as_str() != " ")
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    if !choices.is_empty() {
                                        s.push_str(&format!(
                                            "\n        <span class='ocrx_cinfo' \
                                             id='lstm_choices_{page_id}_{wcnt}_{tcnt}'>"
                                        ));
                                        for (text, rating) in choices {
                                            let conf = (100.0
                                                - rating_coefficient * f64::from(*rating))
                                            .clamp(0.0, 100.0);
                                            s.push_str(&format!(
                                                "\n         <span class='ocrx_cinfo' \
                                                 id='choice_{page_id}_{wcnt}_{ccnt}' \
                                                 title='x_confs {}'>{}</span>",
                                                hocr_conf(conf as f32),
                                                hocr_escape(text)
                                            ));
                                            ccnt += 1;
                                        }
                                        s.push_str("\n        </span>");
                                        tcnt += 1;
                                    }
                                }
                            }
                            s.push_str("\n      ");
                        } else {
                            for symbol in &word.symbols {
                                s.push_str(&hocr_escape(&symbol.text));
                            }
                            if choice_mode == 1 {
                                for seg in &word.segmented_timesteps {
                                    if seg.is_empty() {
                                        continue;
                                    }
                                    s.push_str(&format!(
                                        "\n       <span class='ocr_symbol' \
                                         id='symbol_{page_id}_{wcnt}_{scnt}'>"
                                    ));
                                    for timestep in seg {
                                        s.push_str(&format!(
                                            "\n        <span class='ocrx_cinfo' \
                                             id='timestep{page_id}_{wcnt}_{tcnt}'>"
                                        ));
                                        for (text, conf) in timestep {
                                            s.push_str(&format!(
                                                "\n         <span class='ocrx_cinfo' \
                                                 id='choice_{page_id}_{wcnt}_{ccnt}' \
                                                 title='x_confs {}'>{}</span>",
                                                (*conf * 100.0) as i32,
                                                hocr_escape(text)
                                            ));
                                            ccnt += 1;
                                        }
                                        s.push_str("</span>");
                                        tcnt += 1;
                                    }
                                    s.push_str("</span>");
                                    scnt += 1;
                                }
                            } else if choice_mode == 2 {
                                for choices in &word.ctc_choices {
                                    if choices.is_empty() {
                                        tcnt += 1;
                                        continue;
                                    }
                                    s.push_str(&format!(
                                        "\n       <span class='ocrx_cinfo' \
                                         id='lstm_choices_{page_id}_{wcnt}_{tcnt}'>"
                                    ));
                                    for (text, rating) in choices {
                                        let conf = (100.0
                                            - rating_coefficient * f64::from(*rating))
                                        .clamp(0.0, 100.0);
                                        s.push_str(&format!(
                                            "\n        <span class='ocrx_cinfo' \
                                             id='choice_{page_id}_{wcnt}_{ccnt}' \
                                             title='x_confs {}'>{}</span>",
                                            hocr_conf(conf as f32),
                                            hocr_escape(text)
                                        ));
                                        ccnt += 1;
                                    }
                                    s.push_str("</span>");
                                    tcnt += 1;
                                }
                            }
                        }
                        if !char_boxes && choice_mode > 0 {
                            s.push_str("\n      ");
                        }
                        s.push_str("</span>");
                        wcnt += 1;
                    }
                    s.push_str("\n     </span>");
                    lcnt += 1;
                }
                s.push_str("\n    </p>\n");
                pcnt += 1;
            }
            s.push_str("   </div>\n");
            bcnt += 1;
        }
        s.push_str("  </div>\n");
        s
    }

    /// The page body `TessAltoRenderer::AddImageHandler` appends —
    /// `TessBaseAPI::GetAltoText` (altorenderer.cpp:147) byte for byte, tabs
    /// and all. `page_number` there is `imagenum()` — 0-based — which is
    /// `page_num - 1` in this model; it lands in `PHYSICAL_IMG_NR`, the page
    /// `ID` and (from the second page on) every `GetID` prefix. The
    /// ComposedBlock/TextBlock/TextLine tree mirrors the block/paragraph/line
    /// walk with per-page counters starting at 0, `AddBoxToAlto` emits the
    /// HPOS/VPOS/WIDTH/HEIGHT attributes, each word is a self-closed
    /// `String` whose `WC` is `"0."` plus the `(int)`-truncated word
    /// confidence, `CONTENT` is the symbol text through `HOcrEscape`, and
    /// between words a `<SP>` records the gap from the previous word's right
    /// edge to the next word's left. Image/line/noise block kinds have no
    /// counterpart in the port's pipeline, so only `ComposedBlock` opens.
    pub fn to_alto(&self) -> String {
        let page_number = self.page_num - 1;
        let get_id = |prefix: &str, counter: i32| -> String {
            // IDs carry the page number only past the first page, so the
            // first page's stay stable across the change that added it.
            if page_number == 0 {
                format!("{prefix}_{counter}")
            } else {
                format!("{prefix}_{page_number}_{counter}")
            }
        };
        let add_box = |s: &mut String, bbox: &Box4, word: Option<f32>| {
            let (l, t, w, h) = *bbox;
            s.push_str(&format!(
                " HPOS=\"{l}\" VPOS=\"{t}\" WIDTH=\"{w}\" HEIGHT=\"{h}\""
            ));
            match word {
                // `int wc = it->Confidence(RIL_WORD)` — truncated toward
                // zero, printed after a literal "0.".
                Some(conf) => s.push_str(&format!(" WC=\"0.{}\"", conf as i32)),
                None => s.push('>'),
            }
        };
        let (pw, ph) = (self.page_box.2, self.page_box.3);
        let mut s = format!(
            "\t\t<Page WIDTH=\"{pw}\" HEIGHT=\"{ph}\" PHYSICAL_IMG_NR=\"{page_number}\" \
             ID=\"page_{page_number}\">\n\
             \t\t\t<PrintSpace HPOS=\"0\" VPOS=\"0\" WIDTH=\"{pw}\" HEIGHT=\"{ph}\">\n"
        );
        let mut lcnt = 0;
        let mut tcnt = 0;
        let mut bcnt = 0;
        let mut wcnt = 0;
        for block in &self.blocks {
            let paras: Vec<&ParaResult> = block
                .paras
                .iter()
                .filter(|p| p.lines.iter().any(|l| !l.words.is_empty()))
                .collect();
            if paras.is_empty() {
                continue;
            }
            s.push_str("\t\t\t\t<ComposedBlock ID=\"");
            s.push_str(&get_id("cblock", bcnt));
            s.push('"');
            add_box(&mut s, &block.bbox, None);
            s.push('\n');
            for para in paras {
                let lines: Vec<&LineResultBoxes> =
                    para.lines.iter().filter(|l| !l.words.is_empty()).collect();
                s.push_str("\t\t\t\t\t<TextBlock ID=\"");
                s.push_str(&get_id("block", tcnt));
                s.push('"');
                add_box(&mut s, &para.bbox, None);
                s.push('\n');
                for line in lines {
                    s.push_str("\t\t\t\t\t\t<TextLine ID=\"");
                    s.push_str(&get_id("line", lcnt));
                    s.push('"');
                    add_box(&mut s, &line.bbox, None);
                    s.push('\n');
                    for (wi, word) in line.words.iter().enumerate() {
                        s.push_str("\t\t\t\t\t\t\t<String ID=\"");
                        s.push_str(&get_id("string", wcnt));
                        s.push('"');
                        add_box(&mut s, &word.bbox, Some(word.conf));
                        s.push_str(" CONTENT=\"");
                        for symbol in &word.symbols {
                            s.push_str(&hocr_escape(&symbol.text));
                        }
                        s.push_str("\"/>");
                        wcnt += 1;
                        if wi + 1 == line.words.len() {
                            s.push_str("\n\t\t\t\t\t\t</TextLine>\n");
                            lcnt += 1;
                        } else {
                            // `<SP>` sits after the current word's edge and
                            // measures the gap to the next word's left.
                            let (l, t, w, _) = word.bbox;
                            let right = l + w;
                            let gap = line.words[wi + 1].bbox.0 - right;
                            s.push_str(&format!(
                                "<SP WIDTH=\"{gap}\" VPOS=\"{t}\" HPOS=\"{right}\"/>\n"
                            ));
                        }
                    }
                }
                s.push_str("\t\t\t\t\t</TextBlock>\n");
                tcnt += 1;
            }
            s.push_str("\t\t\t\t</ComposedBlock>\n");
            bcnt += 1;
        }
        s.push_str("\t\t\t</PrintSpace>\n\t\t</Page>\n");
        s
    }

    /// The TSV `TessTsvRenderer` appends — `TessBaseAPI::GetTSVText`
    /// (baseapi.cpp:1353) byte for byte: the header row once, a level row for
    /// the page, and for every block/paragraph/line that has words a
    /// structure row whose confidence is `-1` and whose text is empty (the
    /// row ends `"\t-1\t\n"`), then one row per word with the confidence
    /// `std::to_string` prints (6 decimals). `with_header` mirrors the C++
    /// renderer chain: the header comes from `BeginDocumentHandler` once per
    /// document, the rows from `AddImageHandler` once per page.
    pub fn to_tsv(&self, with_header: bool) -> String {
        let mut s = String::new();
        if with_header {
            s.push_str(
                "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\t\
                 left\ttop\twidth\theight\tconf\ttext\n",
            );
        }
        // `int page_id = page_number + 1;` — the model stores the 1-based id.
        let page_num = self.page_num;
        let (l, t, w, h) = self.page_box;
        s.push_str(&format!(
            "1\t{page_num}\t0\t0\t0\t0\t{l}\t{t}\t{w}\t{h}\t-1\t\n"
        ));
        let mut block_num = 0;
        for b in &self.blocks {
            if b.paras.iter().all(|p| p.lines.is_empty()) {
                continue;
            }
            block_num += 1;
            // `IsAtBeginningOf(RIL_BLOCK)`: block_num++, the rest reset.
            let (mut par_num, mut line_num, mut word_num) = (0, 0, 0);
            let bb = b.bbox;
            s.push_str(&format!(
                "2\t{page_num}\t{block_num}\t{par_num}\t{line_num}\t{word_num}\t{}\t-1\t\n",
                tsv_box(bb)
            ));
            for p in &b.paras {
                if p.lines.is_empty() {
                    continue;
                }
                par_num += 1;
                line_num = 0;
                word_num = 0;
                let pb = p.bbox;
                s.push_str(&format!(
                    "3\t{page_num}\t{block_num}\t{par_num}\t{line_num}\t{word_num}\t{}\t-1\t\n",
                    tsv_box(pb)
                ));
                for line in &p.lines {
                    if line.words.is_empty() {
                        continue;
                    }
                    line_num += 1;
                    word_num = 0;
                    let lb = line.bbox;
                    s.push_str(&format!(
                        "4\t{page_num}\t{block_num}\t{par_num}\t{line_num}\t{word_num}\t{}\t-1\t\n",
                        tsv_box(lb)
                    ));
                    for word in &line.words {
                        word_num += 1;
                        let (l, t, w, h) = word.bbox;
                        s.push_str(&format!(
                            "5\t{page_num}\t{block_num}\t{par_num}\t{line_num}\t{word_num}\t\
                             {l}\t{t}\t{w}\t{h}\t{:.6}\t{}\n",
                            word.conf, word.text
                        ));
                    }
                }
            }
        }
        s
    }
}

/// The `left\ttop\twidth\theight` columns `AddBoxToTSV` appends.
fn tsv_box(b: Box4) -> String {
    format!("{}\t{}\t{}\t{}", b.0, b.1, b.2, b.3)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One block/para/line/word/symbol page, shaped like the phototest PSM 6
    /// recognition: the word "The" at (19,50)-(99,95) with three symbols.
    fn one_word_page() -> PageResult {
        let symbols = vec![
            SymbolResult {
                text: "T".into(),
                bbox: (19, 50, 28, 40),
                conf: 96.0,
            },
            SymbolResult {
                text: "h".into(),
                bbox: (50, 50, 21, 35),
                conf: 95.0,
            },
            SymbolResult {
                text: "e".into(),
                bbox: (76, 50, 23, 32),
                conf: 94.0,
            },
        ];
        let word = WordResult {
            text: "The".into(),
            bbox: (19, 50, 80, 45),
            baseline: None,
            conf: 96.0,
            certainty: -0.8,
            symbols,
            ..Default::default()
        };
        let line = LineResultBoxes {
            bbox: (19, 50, 80, 45),
            layout_bbox: (19, 50, 80, 45),
            row_bbox: (19, 50, 80, 45),
            baseline: Some((19, 85, 99, 85)),
            row_height: 40.0,
            descenders: 0.0,
            ascenders: 0.0,
            row_baseline: crate::ccstruct::quspline::Qspline::new(),
            vertical: false,
            text_orientation: 0,
            words: vec![word],
        };
        let para = ParaResult {
            bbox: (19, 50, 80, 45),
            lines: vec![line],
        };
        let block = BlockResult {
            bbox: (19, 50, 80, 45),
            paras: vec![para],
        };
        PageResult {
            page_num: 1,
            page_box: (0, 0, 1100, 140),
            blocks: vec![block],
        }
    }

    #[test]
    fn union_boxes_spans_every_member() {
        let u = union_boxes(&[(10, 20, 5, 5), (30, 5, 10, 40)]);
        assert_eq!(u, (10, 5, 30, 40));
        // Height/width are inclusive of the far edges.
        assert_eq!(union_boxes(&[(0, 0, 10, 10)]), (0, 0, 10, 10));
    }

    /// `HOcrEscape` (baseapi.cpp:2327): the five HTML-significant characters,
    /// with everything else passing through.
    #[test]
    #[allow(clippy::excessive_precision)]
    fn hocr_conf_uses_eight_significant_digits() {
        assert_eq!(hocr_conf(99.557617), "99.557617");
        assert_eq!(hocr_conf(100.0), "100");
        assert_eq!(hocr_conf(0.5), "0.5");
        assert_eq!(hocr_conf(0.000123456), "0.000123456");
    }

    #[test]
    fn hocr_escape_maps_the_significant_characters() {
        assert_eq!(
            hocr_escape("<a> & \"b\" 'c'"),
            "&lt;a&gt; &amp; &quot;b&quot; &#39;c&#39;"
        );
        assert_eq!(hocr_escape("plain"), "plain");
    }

    /// `hocr_num` is 8-significant-digit `%g`: trailing zeros trimmed, and a
    /// negative zero preserved as "-0" (the C++ `std::round` keeps the sign).
    #[test]
    fn hocr_num_is_eight_significant_digits() {
        assert_eq!(hocr_num(0.0), "0");
        assert_eq!(hocr_num(-0.0), "-0");
        assert_eq!(hocr_num(46.290909), "46.290909");
        assert_eq!(hocr_num(40.0), "40");
        // The size fields in the golden show the trimming.
        assert_eq!(hocr_num(11.290909), "11.290909");
    }

    /// `hocr_coeff` rounds to three decimals first, then prints.
    #[test]
    fn hocr_coeff_rounds_to_three_decimals() {
        assert_eq!(hocr_coeff(1.23456), "1.235");
        assert_eq!(hocr_coeff(-0.4), "-0.4");
        assert_eq!(hocr_coeff(0.0), "0");
    }

    /// `AddBoxTohOCR` (hocrrenderer.cpp:89): the plain bbox without a line, and
    /// the baseline/attribute tail with one.
    #[test]
    fn hocr_bbox_prints_the_line_tail() {
        assert_eq!(hocr_bbox((1, 2, 3, 4), None), "bbox 1 2 4 6");
        let line = LineResultBoxes {
            bbox: (10, 20, 30, 40),
            layout_bbox: (10, 20, 30, 40),
            row_bbox: (10, 20, 30, 40),
            baseline: Some((10, 60, 40, 60)),
            row_height: 46.290_91,
            descenders: 11.290909,
            ascenders: 8.0,
            row_baseline: crate::ccstruct::quspline::Qspline::new(),
            vertical: false,
            text_orientation: 0,
            words: Vec::new(),
        };
        let s = hocr_bbox((10, 20, 30, 40), Some(&line));
        // A flat baseline has slope 0 and, from the box bottom-left, 0 intercept.
        assert!(s.contains("; baseline 0 0"), "{s}");
        assert!(
            s.contains("; x_size 46.290909; x_descenders -11.290909; x_ascenders 8"),
            "{s}"
        );
    }

    #[test]
    fn hocr_document_header_and_footer() {
        let head = hocr_document_header("");
        assert!(head.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
        assert!(head.contains("<title></title>"));
        assert!(head.contains("tesseract 5.5.3"));
        assert!(head.contains("ocr_page ocr_carea"));
        assert!(head.ends_with(" <body>\n"));
        assert_eq!(hocr_document_footer(), " </body>\n</html>\n");
        // The title is the document title the API was given.
        assert!(hocr_document_header("doc").contains("<title>doc</title>"));
    }

    #[test]
    fn alto_document_header_and_footer() {
        let head = alto_document_header("img.png", "5.5.3");
        assert!(head.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
        assert!(head.contains("<fileName>img.png</fileName>"));
        assert!(head.contains("<softwareName>Tesseract</softwareName>"));
        assert!(head.contains("<softwareVersion>5.5.3</softwareVersion>"));
        assert!(head.ends_with("\t<Layout>\n"));
        assert_eq!(alto_document_footer(), "\t</Layout>\n</alto>\n");
    }

    /// `GetUTF8Text` at page level: lines joined per block, blocks separated by
    /// a blank line.
    #[test]
    fn to_txt_joins_lines_and_blocks() {
        assert_eq!(one_word_page().to_txt(), "The");
        let mut page = one_word_page();
        let mut second = page.blocks[0].clone();
        second.paras[0].lines[0].words[0].text = "quick".into();
        page.blocks.push(second);
        assert_eq!(page.to_txt(), "The\n\nquick");

        // A second paragraph in the same block gets the same blank line.
        let mut with_para = one_word_page();
        let mut second_para = with_para.blocks[0].paras[0].clone();
        second_para.lines[0].words[0].text = "Next".into();
        with_para.blocks[0].paras.push(second_para);
        assert_eq!(with_para.to_txt(), "The\n\nNext");
    }

    /// `GetBoxText` (baseapi.cpp:1497): one row per symbol, y-up, 0-based page.
    #[test]
    fn to_box_flips_to_y_up_and_numbers_from_zero() {
        let s = one_word_page().to_box();
        // symbol "T" at (19,50,28,40): bottom = 140-90 = 50, right = 47, top = 90.
        assert_eq!(s.lines().next().unwrap(), "T 19 50 47 90 0");
        let rows: Vec<&str> = s.lines().collect();
        assert_eq!(rows.len(), 3, "one row per symbol");
        assert_eq!(rows[1], "h 50 55 71 90 0");
        assert_eq!(rows[2], "e 76 58 99 90 0");
    }

    /// A rejected symbol's text is a space, which the box file turns into
    /// `kTesseractReject` (`~`, baseapi.cpp:103) so rows stay parseable.
    #[test]
    fn to_box_maps_a_rejected_symbol_to_tilde() {
        let mut page = one_word_page();
        page.blocks[0].paras[0].lines[0].words[0].symbols[0].text = " ".into();
        let s = page.to_box();
        assert!(s.starts_with("~ 19 50 47 90 0"), "{s}");
    }

    /// `GetLSTMBoxText`: every symbol row carries the *line* box widened by 5
    /// on the right, and close rows bracket words/lines/the page.
    #[test]
    fn to_lstmbox_uses_the_line_box_and_close_rows() {
        let s = one_word_page().to_lstmbox();
        let rows: Vec<&str> = s.lines().collect();
        // line box (19,50,99,95) → "19", bottom 45, right+5 104, top 90, page 0.
        assert_eq!(rows[0], "T 19 45 104 90 0");
        assert_eq!(rows[1], "h 19 45 104 90 0");
        assert_eq!(rows[2], "e 19 45 104 90 0");
        // The final row closes the page with the last line box.
        assert_eq!(rows[3], "\t 19 45 104 90 0");
        assert_eq!(rows.len(), 4, "three symbols plus the page-end row");
    }

    /// `GetWordStrBoxText`: a `WordStr` row per textline with the y-up box and
    /// the words, then a close row for the previous line.
    #[test]
    fn to_wordstrbox_writes_lines_and_closes_them() {
        let s = one_word_page().to_wordstrbox();
        // Line box (19,50,99,95): left 19, H−bottom 45, right 99, H−top 90.
        assert!(s.starts_with("WordStr 19 45 99 90 0 #The \n"), "{s}");
        // close_row: right+1 100, H−bottom 45, right+5 104, H−top 90, page 0.
        assert!(s.contains("\n\t 100 45 104 90 0\n"), "{s}");
    }

    /// `GetUNLVText`: inter-word spaces become `~`, and each textline ends with
    /// a newline; the page closes with one more.
    #[test]
    fn to_unlv_tildes_spaces_and_newlines_lines() {
        let mut page = one_word_page();
        page.blocks[0].paras[0].lines[0].words[0].text = "a b".into();
        assert_eq!(page.to_unlv(), b"a~b\n\n".to_vec());
    }

    /// `GetUNLVText` is Latin-1: `£` stays one byte, the typographic
    /// characters go through `kUniChs`/`kLatinChs`, and a character above
    /// U+00FF becomes `'~'` (baseapi.cpp:1537-1619).
    #[test]
    fn to_unlv_emits_latin1_and_transliterates_the_typographic_chars() {
        let mut page = one_word_page();
        // £, em dash -> '-', euro -> '¢', CJK -> reject.
        page.blocks[0].paras[0].lines[0].words[0].text = "£—€中".into();
        assert_eq!(page.to_unlv(), vec![0xa3, b'-', 0xa2, b'~', b'\n', b'\n']);
    }

    /// `to_hocr` opens the page/block/par/html nesting and prints the word
    /// confidence truncated toward zero.
    #[test]
    fn to_hocr_nests_and_truncates_confidence() {
        let s = one_word_page().to_hocr(Some("img.png"), "eng", 300, false, 0, 5.0);
        assert!(s.contains("id='page_1'"), "{s}");
        assert!(s.contains("ppageno 0; scan_res 300 300"), "{s}");
        assert!(s.contains("<div class='ocr_carea' id='block_1_1'"), "{s}");
        assert!(
            s.contains("<p class='ocr_par' id='par_1_1' lang='eng'"),
            "{s}"
        );
        assert!(s.contains("<span class='ocr_line' id='line_1_1'"), "{s}");
        assert!(s.contains("id='word_1_1'"), "{s}");
        // 96.0 truncates to 96.
        assert!(s.contains("x_wconf 96'>The</span>"), "{s}");
        assert!(s.ends_with("  </div>\n"));
    }

    /// A page with no name prints `unknown`, as the C++ does for an unnamed API.
    #[test]
    fn to_hocr_marks_an_unnamed_page_unknown() {
        let s = one_word_page().to_hocr(None, "eng", 300, false, 0, 5.0);
        assert!(s.contains("image \"unknown\""), "{s}");
        let s = one_word_page().to_hocr(Some(""), "eng", 300, false, 0, 5.0);
        assert!(s.contains("image \"unknown\""), "{s}");
    }

    /// `to_alto` prints the nested structures with 0-based ids on the first
    /// page and the `CONTENT` from the symbols.
    #[test]
    fn to_alto_nests_and_quotes_the_content() {
        let s = one_word_page().to_alto();
        assert!(
            s.contains("<Page WIDTH=\"1100\" HEIGHT=\"140\" PHYSICAL_IMG_NR=\"0\""),
            "{s}"
        );
        // Counting starts at zero, as the C++ `AddBox` counters do.
        assert!(s.contains("<ComposedBlock ID=\"cblock_0\""), "{s}");
        assert!(s.contains("<TextBlock ID=\"block_0\""), "{s}");
        assert!(s.contains("<TextLine ID=\"line_0\""), "{s}");
        assert!(s.contains("<String ID=\"string_0\""), "{s}");
        assert!(s.contains("CONTENT=\"The\"/>"), "{s}");
        // The word confidence prints after a literal "0." as the truncation.
        assert!(s.contains("WC=\"0.96\""), "{s}");
    }

    /// `to_tsv` prints the header once, then the page/block/par/line/word rows
    /// at levels 1..5 with the 1-based page and 1-based block numbering.
    #[test]
    fn to_tsv_writes_the_levels() {
        let with_header = one_word_page().to_tsv(true);
        assert!(with_header.starts_with("level\tpage_num\tblock_num\t"));
        let rows: Vec<&str> = with_header.lines().collect();
        assert_eq!(rows[1], "1\t1\t0\t0\t0\t0\t0\t0\t1100\t140\t-1\t");
        assert_eq!(rows[2], "2\t1\t1\t0\t0\t0\t19\t50\t80\t45\t-1\t");
        assert!(rows[3].starts_with("3\t1\t1\t1\t0\t0\t"), "{:?}", rows[3]);
        assert!(rows[4].starts_with("4\t1\t1\t1\t1\t0\t"), "{:?}", rows[4]);
        // The word row carries the text and the confidence with 6 decimals.
        assert!(
            rows[5].starts_with("5\t1\t1\t1\t1\t1\t19\t50\t80\t45\t96.000000\tThe"),
            "{:?}",
            rows[5]
        );
        // Without the header the rows start at the page row.
        assert!(
            one_word_page()
                .to_tsv(false)
                .starts_with("1\t1\t0\t0\t0\t0\t")
        );
    }
}
