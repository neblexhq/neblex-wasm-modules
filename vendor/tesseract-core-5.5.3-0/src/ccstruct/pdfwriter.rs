//! Port of `pdfrenderer.cpp` — the PDF renderer (`TessPDFRenderer`).
//!
//! The C++ writes a fixed skeleton of indirect objects and leans on the result
//! iterator for per-word baselines and font sizes; the port walks the
//! [`PageResult`] model. Upright left-to-right text is the common case; PSM 5
//! (top-to-bottom) uses the vertical word baselines the model records, so the
//! text layer keeps the oracle's rotated affine matrix. Right-to-left text is
//! not produced by the port's recognised scripts, so that branch collapses.
//!
//! Everything the C++ does not compress is byte-identical here. The
//! `FlateDecode` streams are not: leptonica's `zlibCompress` (zlibmem.c:91) is
//! one deflate stream fed in 32 KiB chunks with `Z_SYNC_FLUSH` between them,
//! and its exact bytes are a property of the zlib C implementation. The port
//! reproduces that chunking on flate2's pure-Rust backend, so the streams
//! *decompress* to identical bytes; a byte-for-byte match of the compressed
//! form would require linking C zlib, which would break the pure-Rust/wasm
//! constraint. Tests compare the decompressed streams plus the plain bytes.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use std::io::Write as _;

use crate::ccstruct::pageres::PageResult;
use crate::pix::raw::RawPix;

/// `kCharWidth` (pdfrenderer.cpp:184).
const K_CHAR_WIDTH: i32 = 2;
/// The glyphless font the C++ embeds from `pdf.ttf` or the `pdf_ttf` array
/// (pdfrenderer.cpp:661); both are the same 573 bytes.
const GLYPHLESS_TTF: &[u8] = include_bytes!("../../data/glyphless.ttf");
/// `LEPT_DEFAULT_DPI` is not used here: PDF requires a positive resolution.
const _UNUSED: () = ();

/// `selectDefaultPdfEncoding`'s G4 branch: CCITT T.6 (Group 4) for a 1-bpp
/// pix. The `fax` encoder's stream matches libtiff's `TIFFWriteScanline` G4
/// output for these pages, so the PDF image object is byte-identical.
fn g4_compress(image: &RawPix) -> Vec<u8> {
    use fax::encoder::Encoder;
    use fax::{Color, VecWriter};

    let width = image.width as u16;
    let mut encoder = Encoder::new(VecWriter::with_capacity(
        image.width as usize * image.height as usize,
    ));
    for y in 0..image.height as usize {
        let row = &image.data[y * image.width as usize..(y + 1) * image.width as usize];
        encoder
            .encode_line(
                row.iter()
                    .map(|&v| if v < 128 { Color::Black } else { Color::White }),
                width,
            )
            .expect("VecWriter is infallible");
    }
    encoder.finish().expect("VecWriter is infallible").finish()
}

/// leptonica `zlibCompress` (zlibmem.c:91): a single deflate stream fed in
/// `L_BUF_SIZE` (32 KiB) chunks, flushed with `Z_SYNC_FLUSH` while input
/// remains and `Z_FINISH` on the last chunk.
fn zlib_compress(data: &[u8]) -> Vec<u8> {
    const L_BUF_SIZE: usize = 32768;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    let mut pos = 0usize;
    while pos < data.len() {
        let end = (pos + L_BUF_SIZE).min(data.len());
        e.write_all(&data[pos..end]).unwrap();
        if end < data.len() {
            // `Write::flush` on a zlib stream is exactly `Z_SYNC_FLUSH`.
            e.flush().unwrap();
        }
        pos = end;
    }
    e.finish().unwrap()
}

/// `prec` (pdfrenderer.cpp:214): three decimals, with `-0` folded to `0`.
fn prec(x: f64) -> f64 {
    let a = (x * 1000.0).round() / 1000.0;
    if a == 0.0 { 0.0 } else { a }
}

/// The `std::stringstream` default float format at `precision(8)` — `%g` with
/// eight significant digits. Rust's `{}` already prints the shortest form that
/// round-trips, and `prec` caps the input at three decimals, so for the
/// magnitudes a page holds the two agree.
fn fmt_double(x: f64) -> String {
    let v = prec(x);
    if v == 0.0 {
        return "0".to_string();
    }
    format!("{v}")
}

/// `CodepointToUtf16be` (pdfrenderer.cpp:315): the codepoint as upper-case hex
/// UTF-16BE, or `None` for the surrogates and out-of-range values it drops.
fn codepoint_to_utf16be(code: u32) -> Option<String> {
    if (0xD7FF..0xE000).contains(&code) || code > 0x10FFFF {
        return None;
    }
    if code < 0x10000 {
        Some(format!("{code:04X}"))
    } else {
        let a = code - 0x010000;
        let high = (0x03FF & (a >> 10)) + 0xD800;
        let low = (0x03FF & a) + 0xDC00;
        Some(format!("{high:04X}{low:04X}"))
    }
}

/// `dist2` (pdfrenderer.cpp:223).
fn dist2(x1: i32, y1: i32, x2: i32, y2: i32) -> i64 {
    let dx = i64::from(x2 - x1);
    let dy = i64::from(y2 - y1);
    dx * dx + dy * dy
}

/// `ClipBaseline` (pdfrenderer.cpp:302): flatten tiny tilts so awkward viewers
/// keep the text selectable.
fn clip_baseline(ppi: i32, x1: i32, y1: i32, x2: i32, y2: i32) -> (i32, i32, i32, i32) {
    let (lx1, mut ly1, lx2, mut ly2) = (x1, y1, x2, y2);
    let rise = (y2 - y1).abs() * 72;
    let run = (x2 - x1).abs() * 72;
    if rise < 2 * ppi && 2 * ppi < run {
        let mid = (y1 + y2) / 2;
        ly1 = mid;
        ly2 = mid;
    }
    (lx1, ly1, lx2, ly2)
}

/// `GetWordBaseline` (pdfrenderer.cpp:235) for left-to-right text: project the
/// word origin onto the line baseline, and report the word's length in points.
/// `height` is the C++'s `int height` parameter, so the caller's point height
/// is truncated before it arrives (`(int)height` at the call site).
fn get_word_baseline(
    ppi: i32,
    height: i32,
    word: (i32, i32, i32, i32),
    line: (i32, i32, i32, i32),
) -> (f64, f64, f64) {
    let (word_x1, word_y1, word_x2, word_y2) = word;
    let (line_x1, line_y1, line_x2, line_y2) = line;
    let l2 = dist2(line_x1, line_y1, line_x2, line_y2);
    let (mut x, mut y) = (line_x1 as f64, line_y1 as f64);
    if l2 != 0 {
        let px = word_x1 as f64;
        let py = word_y1 as f64;
        let t = ((px - line_x2 as f64) * (line_x2 - line_x1) as f64
            + (py - line_y2 as f64) * (line_y2 - line_y1) as f64)
            / l2 as f64;
        x = line_x2 as f64 + t * (line_x2 - line_x1) as f64;
        y = line_y2 as f64 + t * (line_y2 - line_y1) as f64;
    }
    let word_length =
        (dist2(word_x1, word_y1, word_x2, word_y2) as f64).sqrt() * 72.0 / f64::from(ppi);
    let x0 = x * 72.0 / f64::from(ppi);
    // `height` is the truncated point height and `y` is the top-down page
    // coordinate the C++'s `PageIterator::Baseline` reports.
    let y0 = f64::from(height) - (y * 72.0 / f64::from(ppi));
    (x0, y0, word_length)
}

/// `AffineMatrix` (pdfrenderer.cpp:274) for left-to-right text.
fn affine_matrix(line: (i32, i32, i32, i32)) -> (f64, f64, f64, f64) {
    let (line_x1, line_y1, line_x2, line_y2) = line;
    let theta = ((line_y1 - line_y2) as f64).atan2((line_x2 - line_x1) as f64);
    (theta.cos(), theta.sin(), -theta.sin(), theta.cos())
}

/// The reader's resolution, `GetSourceYResolution()`.
fn source_y_resolution(image: &RawPix) -> i32 {
    if image.yres > 0 { image.yres } else { 70 }
}

/// `TessPDFRenderer` — the object skeleton and the page text.
pub struct PdfBuilder {
    out: Vec<u8>,
    offsets: Vec<u64>,
    obj: i64,
    pages: Vec<i64>,
    textonly: bool,
}

impl Default for PdfBuilder {
    fn default() -> Self {
        PdfBuilder::new(false)
    }
}

impl PdfBuilder {
    /// `TessPDFRenderer::TessPDFRenderer` (pdfrenderer.cpp:194).
    pub fn new(textonly: bool) -> Self {
        PdfBuilder {
            out: Vec::new(),
            offsets: vec![0],
            obj: 0,
            pages: Vec::new(),
            textonly,
        }
    }

    /// `AppendPDFObjectDIY` (pdfrenderer.cpp:201).
    fn append_diy(&mut self, objectsize: u64) {
        let last = *self.offsets.last().unwrap();
        self.offsets.push(last + objectsize);
        self.obj += 1;
    }

    /// `AppendPDFObject` (pdfrenderer.cpp:206).
    fn append_object(&mut self, data: &[u8]) {
        self.append_diy(data.len() as u64);
        self.out.extend_from_slice(data);
    }

    fn append_object_str(&mut self, data: &str) {
        self.append_object(data.as_bytes());
    }

    fn append_data(&mut self, data: &[u8]) {
        self.out.extend_from_slice(data);
    }

    fn append_str(&mut self, s: &str) {
        self.out.extend_from_slice(s.as_bytes());
    }

    /// Current file position.
    fn pos(&self) -> u64 {
        *self.offsets.last().unwrap()
    }

    /// `BeginDocumentHandler` (pdfrenderer.cpp:503).
    pub fn begin_document(&mut self) {
        self.append_object_str("%PDF-1.5\n%\u{DE}\u{AD}\u{BE}\u{EB}\n");

        // CATALOG
        self.append_object_str("1 0 obj\n<<\n  /Type /Catalog\n  /Pages 2 0 R\n>>\nendobj\n");

        // Object #2 is reserved for /Pages and written at the end.
        self.append_object_str("");

        // TYPE0 FONT
        self.append_object_str(
            "3 0 obj\n<<\n  /BaseFont /GlyphLessFont\n  /DescendantFonts [ 4 0 R ]\n  \
             /Encoding /Identity-H\n  /Subtype /Type0\n  /ToUnicode 6 0 R\n  /Type /Font\n>>\n\
             endobj\n",
        );

        // CIDFONTTYPE2
        let cidfont = format!(
            "4 0 obj\n<<\n  /BaseFont /GlyphLessFont\n  /CIDToGIDMap 5 0 R\n  /CIDSystemInfo\n  \
             <<\n     /Ordering (Identity)\n     /Registry (Adobe)\n     /Supplement 0\n  >>\n  \
             /FontDescriptor 7 0 R\n  /Subtype /CIDFontType2\n  /Type /Font\n  /DW {}\n>>\n\
             endobj\n",
            1000 / K_CHAR_WIDTH
        );
        self.append_object_str(&cidfont);

        // CIDTOGIDMAP
        const K_CID_TO_GID_MAP_SIZE: usize = 2 * (1 << 16);
        let mut cidtogidmap = vec![0u8; K_CID_TO_GID_MAP_SIZE];
        for (i, b) in cidtogidmap.iter_mut().enumerate() {
            *b = if i % 2 != 0 { 1 } else { 0 };
        }
        let comp = zlib_compress(&cidtogidmap);
        // `/Length` and `/Filter` share one line (pdfrenderer.cpp:567-575).
        let head = format!(
            "5 0 obj\n<<\n  /Length {} /Filter /FlateDecode\n>>\nstream\n",
            comp.len()
        );
        self.append_str(&head);
        let mut objsize = head.len() as u64;
        self.append_data(&comp);
        objsize += comp.len() as u64;
        objsize += self.append_data_counted(b"endstream\n");
        objsize += self.append_data_counted(b"endobj\n");
        self.append_diy(objsize);

        // TOUNICODE
        let stream2 = "/CIDInit /ProcSet findresource begin\n\
                       12 dict begin\n\
                       begincmap\n\
                       /CIDSystemInfo\n\
                       <<\n  /Registry (Adobe)\n  /Ordering (UCS)\n  /Supplement 0\n>> def\n\
                       /CMapName /Adobe-Identify-UCS def\n\
                       /CMapType 2 def\n\
                       1 begincodespacerange\n\
                       <0000> <FFFF>\n\
                       endcodespacerange\n\
                       1 beginbfrange\n\
                       <0000> <FFFF> <0000>\n\
                       endbfrange\n\
                       endcmap\n\
                       CMapName currentdict /CMap defineresource pop\n\
                       end\n\
                       end\n";
        let tounicode = format!(
            "6 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n",
            stream2.len(),
            stream2
        );
        self.append_object_str(&tounicode);

        // FONT DESCRIPTOR
        let descriptor = format!(
            "7 0 obj\n<<\n  /Ascent 1000\n  /CapHeight 1000\n  /Descent -1\n  /Flags 5\n  \
             /FontBBox  [ 0 0 {} 1000 ]\n  /FontFile2 8 0 R\n  /FontName /GlyphLessFont\n  \
             /ItalicAngle 0\n  /StemV 80\n  /Type /FontDescriptor\n>>\nendobj\n",
            1000 / K_CHAR_WIDTH
        );
        self.append_object_str(&descriptor);

        // FONTFILE2
        let font = GLYPHLESS_TTF;
        let head = format!(
            "8 0 obj\n<<\n  /Length {}\n  /Length1 {}\n>>\nstream\n",
            font.len(),
            font.len()
        );
        self.append_str(&head);
        let mut objsize = head.len() as u64;
        self.append_data(font);
        objsize += font.len() as u64;
        objsize += self.append_data_counted(b"endstream\n");
        objsize += self.append_data_counted(b"endobj\n");
        self.append_diy(objsize);
    }

    fn append_data_counted(&mut self, data: &[u8]) -> u64 {
        self.out.extend_from_slice(data);
        data.len() as u64
    }

    /// `GetPDFTextObjects` (pdfrenderer.cpp:331): the page's content stream.
    // `old_fontsize`/`new_block` are declared once outside the C++ block loop
    // and re-initialised at the top of each block (pdfrenderer.cpp:337-338,
    // 375-376), so their initialisers are dead on the first iteration; the
    // port keeps the C++ shape.
    #[allow(unused_assignments)]
    pub fn text_objects(&self, page: &PageResult, ppi: i32, width: f64, height: f64) -> String {
        let mut pdf = String::new();
        let mut old_x = 0.0f64;
        let mut old_y = 0.0f64;
        // Both are reset at the start of every block (pdfrenderer.cpp:375-376),
        // so their outer values only matter until the first block.
        let mut old_fontsize = 0i32;
        let mut new_block = true;
        let mut a = 1.0f64;
        let mut b = 0.0f64;
        let mut c = 0.0f64;
        let mut d = 1.0f64;

        pdf.push_str(&format!(
            "q {} 0 0 {} 0 0 cm",
            fmt_double(width),
            fmt_double(height)
        ));
        if !self.textonly {
            pdf.push_str(" /Im1 Do");
        }
        pdf.push_str(" Q\n");

        let mut line = (0i32, 0i32, 0i32, 0i32);
        // `GetPDFTextObjects` appends the trailing space when the iterator has
        // moved to another word anywhere on the page (pdfrenderer.cpp:477),
        // not just within the current block.
        let total_words: usize = page
            .blocks
            .iter()
            .map(|b| {
                b.paras
                    .iter()
                    .map(|p| p.lines.iter().map(|l| l.words.len()).sum::<usize>())
                    .sum::<usize>()
            })
            .sum();
        let mut emitted_words = 0usize;
        for block in &page.blocks {
            pdf.push_str("BT\n3 Tr");
            old_fontsize = 0;
            new_block = true;
            let lines: Vec<_> = block.paras.iter().flat_map(|p| p.lines.iter()).collect();
            // Words of the block, in reading order — the C++ walks RIL_WORD
            // across the whole block, so a word's trailing space depends on
            // whether another word follows anywhere in the block.
            let mut words: Vec<&crate::ccstruct::pageres::WordResult> = Vec::new();
            for l in &lines {
                words.extend(l.words.iter());
            }
            for word in words.iter() {
                let owner = lines
                    .iter()
                    .find(|l| l.words.iter().any(|w| std::ptr::eq(w, *word)))
                    .unwrap();
                if let Some((x1, y1, x2, y2)) = owner.baseline {
                    line = clip_baseline(ppi, x1, y1, x2, y2);
                } else if owner.vertical || owner.text_orientation != 0 {
                    // Sparse vertical text has no line baseline (hOCR omits
                    // it), but its row spline gives the constant page-x. Feed
                    // PDF that vertical line so its text matrix is vertical.
                    let x = (owner.row_baseline.y(0.0) + 0.5) as i32;
                    line = clip_baseline(ppi, x, 0, x, page.page_box.3);
                }
                let (wl, wt, ww, wh) = word.bbox;
                let _ = (wt, wh);
                // `PageIterator::Baseline` is top-down; the model's row spline
                // is y-up, so flip through the image height in pixels.
                let h_px = page.page_box.3;
                let word_base = if let Some(baseline) = word.baseline {
                    // PSM 5's vertical words and the OSD-turned lines record
                    // their own baseline endpoints; PageIterator::Baseline
                    // returns those, not a row-spline sample.
                    baseline
                } else if owner.vertical || owner.text_orientation != 0 {
                    (wl, h_px, wl + ww, h_px)
                } else {
                    (
                        wl,
                        h_px - (owner.row_baseline.y(f64::from(wl)) + 0.5) as i32,
                        wl + ww,
                        h_px - (owner.row_baseline.y(f64::from(wl + ww)) + 0.5) as i32,
                    )
                };
                let (x, y, word_length) = get_word_baseline(ppi, height as i32, word_base, line);

                if new_block {
                    let (ma, mb, mc, md) = affine_matrix(line);
                    a = ma;
                    b = mb;
                    c = mc;
                    d = md;
                    pdf.push_str(&format!(
                        " {} {} {} {} {} {} Tm ",
                        fmt_double(a),
                        fmt_double(b),
                        fmt_double(c),
                        fmt_double(d),
                        fmt_double(x),
                        fmt_double(y)
                    ));
                    new_block = false;
                } else {
                    let dx = x - old_x;
                    let dy = y - old_y;
                    pdf.push_str(&format!(
                        " {} {} Td ",
                        fmt_double(dx * a + dy * b),
                        fmt_double(dx * c + dy * d)
                    ));
                }
                old_x = x;
                old_y = y;

                let row_height = owner.row_height;
                let mut fontsize = (f64::from(row_height) * 72.0 / f64::from(ppi) + 0.5) as i32;
                if fontsize <= 0 {
                    fontsize = 8;
                }
                if fontsize != old_fontsize {
                    pdf.push_str(&format!("/f-0-0 {fontsize} Tf "));
                    old_fontsize = fontsize;
                }

                let last_word_in_block = emitted_words + 1 == total_words;
                emitted_words += 1;
                let mut pdf_word = String::new();
                let mut pdf_word_len = 0usize;
                for sym in &word.symbols {
                    for ch in sym.text.chars() {
                        if let Some(utf16) = codepoint_to_utf16be(ch as u32) {
                            pdf_word.push_str(&utf16);
                            pdf_word_len += 1;
                        }
                    }
                }
                if !last_word_in_block {
                    pdf_word.push_str("0020");
                }
                if word_length > 0.0 && pdf_word_len > 0 {
                    let h_stretch = f64::from(K_CHAR_WIDTH)
                        * prec(100.0 * word_length / (f64::from(fontsize) * pdf_word_len as f64));
                    pdf.push_str(&format!("{h_stretch} Tz [ <{pdf_word}> ] TJ"));
                }
                let last_word_in_line = owner
                    .words
                    .iter()
                    .position(|w| std::ptr::eq(w, *word))
                    .is_some_and(|idx| idx + 1 == owner.words.len());
                if last_word_in_line {
                    pdf.push_str(" \n");
                }
            }
            pdf.push_str("ET\n");
        }
        pdf
    }

    /// `AddImageHandler` (pdfrenderer.cpp:827): the Page, Contents and Image
    /// objects.
    pub fn add_page(&mut self, page: &PageResult, image: &RawPix, input_name: &str) {
        self.add_page_at(
            page,
            image,
            input_name,
            source_y_resolution(image),
            None,
            false,
        );
    }

    /// [`PdfBuilder::add_page`] with the renderer's per-page context: the
    /// `Threshold` resolution, leptonica's inlined PNG IDAT stream, and whether
    /// the source raster is 1-bpp (a TIFF page), which selects the G4 encoder
    /// the way `selectDefaultPdfEncoding` does.
    pub fn add_page_with_png(
        &mut self,
        page: &PageResult,
        image: &RawPix,
        input_name: &str,
        ppi: i32,
        png_idat: Option<&[u8]>,
        bilevel: bool,
    ) {
        self.add_page_at(page, image, input_name, ppi, png_idat, bilevel);
    }

    /// The bytes written so far, without `EndDocument`'s trailer. The C++
    /// leaves a partial file behind when a later page fails, because the
    /// renderer already appended the header and earlier pages.
    pub fn into_partial(self) -> Vec<u8> {
        self.out
    }

    fn add_page_at(
        &mut self,
        page: &PageResult,
        image: &RawPix,
        input_name: &str,
        ppi: i32,
        png_idat: Option<&[u8]>,
        bilevel: bool,
    ) {
        let width = f64::from(image.width) * 72.0 / f64::from(ppi);
        let height = f64::from(image.height) * 72.0 / f64::from(ppi);
        let _ = input_name;

        let xobject = if !self.textonly {
            format!("/XObject << /Im1 {} 0 R >>\n", self.obj + 2)
        } else {
            String::new()
        };

        // PAGE. `xobject` keeps its trailing newline (pdfrenderer.cpp:841), so
        // the `/ProcSet` line carries its own four-space indent in every case.
        let page_obj = format!(
            "{} 0 obj\n<<\n  /Type /Page\n  /Parent 2 0 R\n  /MediaBox [0 0 {:.2} {:.2}]\n  \
             /Contents {} 0 R\n  /Resources\n  <<\n    {}    /ProcSet [ /PDF /Text /ImageB \
             /ImageI /ImageC ]\n    /Font << /f-0-0 3 0 R >>\n  >>\n>>\nendobj\n",
            self.obj,
            width,
            height,
            self.obj + 1,
            xobject
        );
        self.pages.push(self.obj);
        self.append_object_str(&page_obj);

        // CONTENTS
        let pdftext = self.text_objects(page, ppi, width, height);
        let comp = zlib_compress(pdftext.as_bytes());
        let head = format!(
            "{} 0 obj\n<<\n  /Length {} /Filter /FlateDecode\n>>\nstream\n",
            self.obj,
            comp.len()
        );
        self.append_str(&head);
        let mut objsize = head.len() as u64;
        self.append_data(&comp);
        objsize += comp.len() as u64;
        objsize += self.append_data_counted(b"endstream\n");
        objsize += self.append_data_counted(b"endobj\n");
        self.append_diy(objsize);

        if !self.textonly {
            let obj = self.image_object(image, ppi, png_idat, bilevel);
            let size = obj.len() as u64;
            self.append_data(&obj);
            self.append_diy(size);
        }
    }

    /// `imageToPDFObj` (pdfrenderer.cpp:687). leptonica's
    /// `l_generateCIDataForPdf` inlines a PNG's IDAT; for anything else
    /// `selectDefaultPdfEncoding` picks G4 for a 1-bpp pix and JPEG for
    /// 8/32-bpp pix. The port reproduces the G4 branch byte for byte (the
    /// `fax` encoder's T.6 stream matches libtiff's here) and falls back to
    /// Flate for the JPEG branch (see known-deviations.md).
    fn image_object(
        &self,
        image: &RawPix,
        _ppi: i32,
        png_idat: Option<&[u8]>,
        bilevel: bool,
    ) -> Vec<u8> {
        if bilevel && png_idat.is_none() {
            let comp = g4_compress(image);
            let b1 = format!(
                "{} 0 obj\n<<\n  /Length {}\n  /Subtype /Image\n",
                self.obj,
                comp.len()
            );
            let b2 = format!(
                "  /ColorSpace /DeviceGray\n  /Width {}\n  /Height {}\n  \
                 /BitsPerComponent 1\n  /Filter /CCITTFaxDecode\n  /DecodeParms\n  <<\n    \
                 /Predictor 1\n    /Colors 1\n    /K -1\n    /Columns {}\n    \
                 /BitsPerComponent 1\n  >>\n>>\nstream\n",
                image.width, image.height, image.width
            );
            let mut out = Vec::new();
            out.extend_from_slice(b1.as_bytes());
            out.extend_from_slice(b2.as_bytes());
            out.extend_from_slice(&comp);
            out.extend_from_slice(b"endstream\nendobj\n");
            return out;
        }

        // leptonica hands the PDF writer a 3-component RGB pix: a PNG with an
        // alpha channel is read as 32bpp RGBA but stored as RGB here
        // (`/Colors 3`, cid->spp), which the golden confirms.
        let (spp, data): (usize, Vec<u8>) = if image.channels == 4 {
            (
                3,
                image
                    .data
                    .chunks_exact(4)
                    .flat_map(|p| [p[0], p[1], p[2]])
                    .collect(),
            )
        } else {
            (image.channels, image.data.clone())
        };
        let colorspace = match spp {
            3 => "  /ColorSpace /DeviceRGB\n".to_string(),
            _ => "  /ColorSpace /DeviceGray\n".to_string(),
        };
        let (predictor, comp) = match png_idat {
            // `l_generateFlateDataPdf` (pdfio2.c:727) hands the raster PNG's
            // concatenated IDAT chunks straight through for an 8-bpp,
            // non-interlaced, alpha-free PNG.
            Some(idat) => (14, idat.to_vec()),
            None => (1, zlib_compress(&data)),
        };
        let bps = 8;
        let b1 = format!(
            "{} 0 obj\n<<\n  /Length {}\n  /Subtype /Image\n",
            self.obj,
            comp.len()
        );
        let b2 = format!(
            "  /Width {}\n  /Height {}\n  /BitsPerComponent {}\n  /Filter /FlateDecode\n  \
             /DecodeParms\n  <<\n    /Predictor {}\n    /Colors {}\n    /Columns {}\n    \
             /BitsPerComponent {}\n  >>\n>>\nstream\n",
            image.width, image.height, bps, predictor, spp, image.width, bps
        );
        let mut out = Vec::new();
        out.extend_from_slice(b1.as_bytes());
        out.extend_from_slice(colorspace.as_bytes());
        out.extend_from_slice(b2.as_bytes());
        out.extend_from_slice(&comp);
        out.extend_from_slice(b"endstream\nendobj\n");
        out
    }

    /// `EndDocumentHandler` (pdfrenderer.cpp:922): the reserved /Pages object,
    /// the /Info object, the xref table and the trailer.
    pub fn end_document(&mut self, version: &str, title: &str, datestr: &str) -> Vec<u8> {
        const K_PAGES_OBJECT_NUMBER: usize = 2;
        self.offsets[K_PAGES_OBJECT_NUMBER] = self.pos();
        let mut pages = format!("{K_PAGES_OBJECT_NUMBER} 0 obj\n<<\n  /Type /Pages\n  /Kids [ ");
        for p in &self.pages {
            pages.push_str(&format!("{p} 0 R "));
        }
        pages.push_str(&format!("]\n  /Count {}\n>>\nendobj\n", self.pages.len()));
        let pages_objsize = pages.len() as u64;
        self.append_str(&pages);
        *self.offsets.last_mut().unwrap() += pages_objsize;

        // INFO
        let mut utf16_title = String::from("FEFF");
        for ch in title.chars() {
            if let Some(u) = codepoint_to_utf16be(ch as u32) {
                utf16_title.push_str(&u);
            }
        }
        let info = format!(
            "{} 0 obj\n<<\n  /Producer (Tesseract {})\n  /CreationDate (D:{})\n  /Title <{}>\n>>\n\
             endobj\n",
            self.obj, version, datestr, utf16_title
        );
        self.append_object_str(&info);

        let mut tail = String::new();
        tail.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", self.obj));
        for i in 1..self.obj as usize {
            tail.push_str(&format!("{:010} 00000 n \n", self.offsets[i]));
        }
        tail.push_str(&format!(
            "trailer\n<<\n  /Size {}\n  /Root 1 0 R\n  /Info {} 0 R\n>>\nstartxref\n{}\n%%EOF\n",
            self.obj,
            self.obj - 1,
            self.offsets.last().unwrap()
        ));
        self.append_str(&tail);

        std::mem::take(&mut self.out)
    }
}

/// The document-level values `TessPDFRenderer` reads from the API and its
/// parameters: `Version()`, `GetTitle()` and the `l_getFormattedDate()` stamp.
pub struct PdfWriterInfo<'a> {
    /// `TessBaseAPI::Version()` — the tesseract release stamped into the
    /// producer field.
    pub version: &'a str,
    /// `GetTitle()` — the document title (the input file name).
    pub title: &'a str,
    /// The `l_getFormattedDate` creation stamp, caller-supplied (see
    /// [`formatted_date`]).
    pub datestr: &'a str,
    /// `textonly_pdf` — omit the image object entirely.
    pub textonly: bool,
    /// `GetSourceYResolution()`: the caller's user/DPI-clamped resolution.
    /// A non-positive value falls back to the image's yres.
    pub resolution: i32,
    /// leptonica inlines an RGB PNG's original IDAT stream (predictor 14)
    /// instead of transcoding; `None` takes the transcoded Flate path.
    pub png_idat: Option<&'a [u8]>,
}

impl PageResult {
    /// `TessBaseAPI::ProcessPage`'s PDF output: the complete file for one page.
    /// `datestr` is leptonica's `l_getFormattedDate()` stamp
    /// (`YYYYMMDDHHMMSS+HH'MM'`), which the caller supplies because local time
    /// is not available to a pure-Rust, wasm-portable writer.
    pub fn to_pdf(
        &self,
        image: &RawPix,
        input_name: &str,
        version: &str,
        title: &str,
        datestr: &str,
        textonly: bool,
    ) -> Vec<u8> {
        self.to_pdf_at(
            image,
            input_name,
            version,
            title,
            datestr,
            textonly,
            source_y_resolution(image),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn to_pdf_at(
        &self,
        image: &RawPix,
        input_name: &str,
        version: &str,
        title: &str,
        datestr: &str,
        textonly: bool,
        ppi: i32,
        png_idat: Option<&[u8]>,
    ) -> Vec<u8> {
        let mut b = PdfBuilder::new(textonly);
        b.begin_document();
        b.add_page_at(self, image, input_name, ppi, png_idat, false);
        b.end_document(version, title, datestr)
    }

    /// [`PageResult::to_pdf`] with the renderer's document context bundled.
    pub fn to_pdf_with(
        &self,
        image: &RawPix,
        input_name: &str,
        info: &PdfWriterInfo<'_>,
    ) -> Vec<u8> {
        let ppi = if info.resolution > 0 {
            info.resolution
        } else {
            source_y_resolution(image)
        };
        self.to_pdf_at(
            image,
            input_name,
            info.version,
            info.title,
            info.datestr,
            info.textonly,
            ppi,
            info.png_idat,
        )
    }
}

/// leptonica `l_getFormattedDate` (utils1.c:1398) for a UTC instant:
/// `YYYYMMDDHHMMSS` + the offset as `+HH'MM'`.
pub fn formatted_date(secs_since_epoch: i64, gmt_offset_secs: i32) -> String {
    let local = secs_since_epoch + i64::from(gmt_offset_secs);
    let days = local.div_euclid(86_400);
    let rem = local.rem_euclid(86_400);
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    let sign = if gmt_offset_secs < 0 { '-' } else { '+' };
    let abs = gmt_offset_secs.unsigned_abs();
    let (oh, om) = (abs / 3600, (abs % 3600) / 60);
    format!("{y:04}{m:02}{d:02}{hh:02}{mm:02}{ss:02}{sign}{oh:02}'{om:02}'")
}

/// The IDAT payload `l_generateFlateDataPdf` would inline for this PNG, or
/// `None` when leptonica transcodes instead (interlaced, 1-bpp, or alpha).
pub fn png_idat_for_pdf(bytes: &[u8], width: i32, height: i32) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut i = 8usize;
    let (mut w, mut h, mut bps, mut color, mut interlace) = (0i32, 0i32, 0u8, 0u8, 0u8);
    let mut idat: Option<Vec<u8>> = None;
    while i + 8 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
        let kind = &bytes[i + 4..i + 8];
        let start = i + 8;
        let end = start.checked_add(len)?;
        if end + 4 > bytes.len() {
            return None;
        }
        match kind {
            b"IHDR" if len >= 13 => {
                w = i32::from_be_bytes([
                    bytes[start],
                    bytes[start + 1],
                    bytes[start + 2],
                    bytes[start + 3],
                ]);
                h = i32::from_be_bytes([
                    bytes[start + 4],
                    bytes[start + 5],
                    bytes[start + 6],
                    bytes[start + 7],
                ]);
                bps = bytes[start + 8];
                color = bytes[start + 9];
                interlace = bytes[start + 12];
            }
            b"IDAT" => idat
                .get_or_insert_with(Vec::new)
                .extend_from_slice(&bytes[start..end]),
            b"IEND" => break,
            _ => {}
        }
        i = end + 4;
    }
    // leptonica inlines 8-bpp gray (colour type 0) and true-colour RGB
    // (type 2); palette, alpha and 1-bpp are transcoded.
    if bps != 8 || (color != 0 && color != 2) || interlace != 0 || w != width || h != height {
        return None;
    }
    idat
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccstruct::pageres::{BlockResult, PageResult, ParaResult};
    use std::io::Read;

    fn inflate(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(bytes)
            .read_to_end(&mut out)
            .unwrap();
        out
    }

    fn pix(w: i32, h: i32, channels: usize, yres: i32) -> RawPix {
        RawPix {
            width: w,
            height: h,
            channels,
            data: vec![0u8; (w * h) as usize * channels],
            xres: yres,
            yres,
        }
    }

    /// A one-segment baseline at a constant y, the shape `LineResultBoxes`
    /// carries from a flat text line.
    fn flat_spline(y: f64) -> crate::ccstruct::quspline::Qspline {
        crate::ccstruct::quspline::Qspline::from_parts(1, &[0, 1100], &[0.0, 0.0, y])
    }

    /// The inflated payload of object `n`, located by its own header. The
    /// content and image streams are `FlateDecode`d, so a plain-text search of
    /// the file cannot see them.
    ///
    /// This works on the raw bytes: the file holds binary stream payloads, so
    /// searching a lossy UTF-8 view would shift every later offset.
    fn inflate_object(out: &[u8], n: usize) -> Vec<u8> {
        fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
            hay.windows(needle.len()).position(|w| w == needle)
        }
        let header = format!("\n{n} 0 obj\n");
        let start = find(out, header.as_bytes()).expect("object header") + header.len();
        let stream_kw = b"stream\n";
        let so = find(&out[start..], stream_kw).expect("stream") + start + stream_kw.len();
        let dict = &out[start..so];
        let len_kw = b"/Length ";
        let lo = find(dict, len_kw).expect("/Length") + len_kw.len();
        let mut hi = lo;
        while hi < dict.len() && dict[hi].is_ascii_digit() {
            hi += 1;
        }
        let len: usize = std::str::from_utf8(&dict[lo..hi]).unwrap().parse().unwrap();
        inflate(&out[so..so + len])
    }

    /// An empty page with the frame the PDF page size derives from.
    fn empty_page() -> PageResult {
        PageResult {
            page_num: 1,
            page_box: (0, 0, 1100, 140),
            blocks: Vec::new(),
        }
    }

    /// `prec` (pdfrenderer.cpp:214) rounds to three decimals and folds `-0`.
    #[test]
    fn prec_rounds_to_three_decimals() {
        assert_eq!(prec(1.23456), 1.235);
        assert_eq!(prec(-1.23456), -1.235);
        assert_eq!(prec(0.0001), 0.0);
        // `-0.0` must print as `0`, not `-0`.
        assert_eq!(prec(-0.0), 0.0);
        assert!(prec(-0.0001).is_sign_positive());
    }

    /// `fmt_double` short-circuits zero so the content stream never prints `-0`.
    #[test]
    fn fmt_double_prints_zero_plainly() {
        assert_eq!(fmt_double(0.0), "0");
        assert_eq!(fmt_double(-0.0), "0");
        assert_eq!(fmt_double(14.25), "14.25");
        assert_eq!(fmt_double(825.0), "825");
    }

    /// `CodepointToUtf16be` (pdfrenderer.cpp:315): upper-case hex, the astral
    /// surrogate pair, and `None` for the code points the C++ drops.
    #[test]
    fn codepoint_to_utf16be_covers_bmp_and_astral() {
        assert_eq!(codepoint_to_utf16be('T' as u32).as_deref(), Some("0054"));
        assert_eq!(codepoint_to_utf16be(' ' as u32).as_deref(), Some("0020"));
        // A surrogate code point is invalid input and is dropped.
        assert_eq!(codepoint_to_utf16be(0xD800), None);
        assert_eq!(codepoint_to_utf16be(0xDFFF), None);
        // Out of range is dropped.
        assert_eq!(codepoint_to_utf16be(0x110000), None);
        // U+1F600 → D83D DE00.
        assert_eq!(codepoint_to_utf16be(0x1F600).as_deref(), Some("D83DDE00"));
    }

    #[test]
    fn dist2_is_the_squared_distance() {
        assert_eq!(dist2(0, 0, 3, 4), 25);
        assert_eq!(dist2(10, 10, 10, 10), 0);
        // The operands are widened before squaring, so a large span cannot wrap.
        assert_eq!(dist2(0, 0, 100_000, 0), 10_000_000_000);
    }

    /// `ClipBaseline` (pdfrenderer.cpp:302) flattens a tilt that is less than
    /// `2 * ppi` of rise over a longer run, and leaves a steep line alone.
    #[test]
    fn clip_baseline_flattens_only_tiny_tilts() {
        let ppi = 70;
        // rise = 1 * 72 = 72 < 140, run = 500 * 72 > 140: flattened.
        assert_eq!(
            clip_baseline(ppi, 0, 100, 500, 101),
            (0, 100, 500, 100),
            "the pair collapses onto its midpoint"
        );
        // A steep line is untouched.
        assert_eq!(clip_baseline(ppi, 0, 0, 10, 200), (0, 0, 10, 200));
        // A flat line is already flat.
        assert_eq!(clip_baseline(ppi, 0, 50, 500, 50), (0, 50, 500, 50));
    }

    /// `GetWordBaseline` (pdfrenderer.cpp:235) projects the word origin onto the
    /// line and reports the word length in points at the given resolution.
    #[test]
    fn get_word_baseline_projects_onto_the_line() {
        // 72 ppi makes pixels and points equal.
        // A horizontal line at y = 100, word starting at x = 20: the projection
        // is the point itself, and y0 = height - y.
        let (x, y, len) = get_word_baseline(72, 140, (20, 100, 50, 100), (10, 100, 90, 100));
        assert!((x - 20.0).abs() < 1e-9, "x {x}");
        assert!((y - 40.0).abs() < 1e-9, "y {y}");
        assert!((len - 30.0).abs() < 1e-9, "len {len}");
    }

    /// The baseline-projection term: a word origin off the line is dropped onto
    /// it along the line's perpendicular.
    #[test]
    fn get_word_baseline_drops_the_origin_onto_the_line() {
        // Line from (0,0) to (100,0); a word origin at (40, 10) projects to
        // (40, 0), so x = 40 and y0 = height - 0.
        let (x, y, _) = get_word_baseline(72, 140, (40, 10, 60, 10), (0, 0, 100, 0));
        assert!((x - 40.0).abs() < 1e-9, "x {x}");
        assert!((y - 140.0).abs() < 1e-9, "y {y}");
    }

    /// A degenerate line (both ends equal) falls back to the line's start point
    /// rather than dividing by zero.
    #[test]
    fn get_word_baseline_handles_a_degenerate_line() {
        let (x, y, _) = get_word_baseline(72, 50, (5, 5, 9, 9), (7, 7, 7, 7));
        assert!((x - 7.0).abs() < 1e-9, "x {x}");
        assert!((y - 43.0).abs() < 1e-9, "y {y}");
    }

    /// `AffineMatrix` (pdfrenderer.cpp:274): a flat baseline yields the identity,
    /// and a rising line yields its rotation.
    #[test]
    fn affine_matrix_is_the_line_rotation() {
        let (a, b, c, d) = affine_matrix((0, 100, 100, 100));
        assert!((a - 1.0).abs() < 1e-9 && b.abs() < 1e-9, "identity");
        assert!(c.abs() < 1e-9 && (d - 1.0).abs() < 1e-9);
        // A 45-degree rise: cos = sin = √2/2.
        let (a, b, c, d) = affine_matrix((0, 0, 100, 100));
        let r = (0.5f64).sqrt();
        assert!((a - r).abs() < 1e-9 && (b + r).abs() < 1e-9, "45°: {a} {b}");
        assert!((c - r).abs() < 1e-9 && (d - r).abs() < 1e-9);
    }

    #[test]
    fn source_y_resolution_falls_back_to_seventy() {
        assert_eq!(source_y_resolution(&pix(10, 10, 1, 96)), 96);
        assert_eq!(source_y_resolution(&pix(10, 10, 1, 0)), 70);
        assert_eq!(source_y_resolution(&pix(10, 10, 1, -1)), 70);
    }

    /// `zlibCompress` (zlibmem.c:91) must produce a stream that inflates back to
    /// the input, for inputs below, at, and above the 32 KiB chunk boundary —
    /// the `Z_SYNC_FLUSH` seams are where a chunking mistake would show.
    #[test]
    fn zlib_compress_round_trips_across_the_chunk_boundary() {
        for len in [0usize, 1, 1000, 32767, 32768, 32769, 70_000] {
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let comp = zlib_compress(&data);
            assert_eq!(inflate(&comp), data, "round trip at length {len}");
        }
    }

    /// The CIDToGIDMap object is the alternating 0,1 map the C++ builds, and it
    /// survives the same compressor.
    #[test]
    fn cidtogidmap_is_the_alternating_map() {
        const SIZE: usize = 2 * (1 << 16);
        let mut map = vec![0u8; SIZE];
        for (i, b) in map.iter_mut().enumerate() {
            *b = if i % 2 != 0 { 1 } else { 0 };
        }
        let comp = zlib_compress(&map);
        assert_eq!(inflate(&comp), map);
    }

    /// leptonica `l_getFormattedDate` (utils1.c:1398): `YYYYMMDDHHMMSS` plus the
    /// offset as `+HH'MM'`, with the sign carried.
    #[test]
    fn formatted_date_matches_l_get_formatted_date() {
        assert_eq!(formatted_date(0, 0), "19700101000000+00'00'");
        assert_eq!(formatted_date(0, 8 * 3600), "19700101080000+08'00'");
        assert_eq!(formatted_date(0, -5 * 3600), "19691231190000-05'00'");
        assert_eq!(
            formatted_date(1_770_000_000, 8 * 3600),
            "20260202104000+08'00'"
        );
        assert_eq!(
            formatted_date(1_770_000_000, -7 * 3600),
            "20260201194000-07'00'"
        );
        // A half-hour offset prints its own minutes.
        assert_eq!(
            formatted_date(0, 5 * 3600 + 30 * 60),
            "19700101053000+05'30'"
        );
    }

    /// The skeleton `begin_document` writes: the PDF header, the fixed objects
    /// (catalog, type0 font, CID font, CMap, descriptor, font file) and the two
    /// reserved slots.
    #[test]
    fn begin_document_writes_the_fixed_objects() {
        let mut b = PdfBuilder::new(false);
        b.begin_document();
        let out = String::from_utf8_lossy(&b.out).into_owned();
        assert!(out.starts_with("%PDF-1.5\n%\u{DE}\u{AD}\u{BE}\u{EB}\n"));
        assert!(out.contains("1 0 obj\n<<\n  /Type /Catalog\n  /Pages 2 0 R\n>>\nendobj\n"));
        assert!(out.contains("3 0 obj") && out.contains("/BaseFont /GlyphLessFont"));
        assert!(out.contains("/Subtype /CIDFontType2"));
        assert!(out.contains("/DW 500"));
        assert!(out.contains("/CMapName /Adobe-Identify-UCS def"));
        assert!(out.contains("7 0 obj") && out.contains("/FontFile2 8 0 R"));
        // The embedded font is the C++'s own glyphless font.
        assert!(out.contains("8 0 obj"), "the font file object");
        // The `%PDF-1.5` banner is itself the first `AppendPDFObject`, so the
        // counter ends one past the eight numbered objects — the reason the
        // real xref table starts at 0 with a free entry.
        assert_eq!(b.obj, 9, "banner plus eight numbered objects");
    }

    /// Without `textonly` the page declares the image XObject and its resources;
    /// the two `q … cm` operands are the point size of the page.
    #[test]
    fn add_page_writes_the_page_and_contents() {
        let mut b = PdfBuilder::new(false);
        b.begin_document();
        // 1100x140 at 96 ppi → 825 x 105 points.
        b.add_page(&empty_page(), &pix(1100, 140, 1, 96), "img.png");
        let out = String::from_utf8_lossy(&b.out).into_owned();
        assert!(out.contains("/Type /Page"), "{out}");
        assert!(out.contains("/MediaBox [0 0 825.00 105.00]"), "{out}");
        assert!(out.contains("/XObject << /Im1 11 0 R >>"), "{out}");
        assert!(out.contains("/Font << /f-0-0 3 0 R >>"), "{out}");
        assert!(out.contains("/Subtype /Image"), "{out}");
        // The empty page's content stream is just the image placement. It is
        // FlateDecode'd, so it must be inflated before searching — object 10 is
        // the contents object (9 is the page, 11 the image).
        let contents = inflate_object(&b.out, 10);
        assert_eq!(
            String::from_utf8_lossy(&contents),
            "q 825 0 0 105 0 0 cm /Im1 Do Q\n"
        );
    }

    /// `textonly` drops both the placement and the image object.
    /// `PdfWriterInfo::resolution` is the caller's `GetSourceYResolution`:
    /// the MediaBox must use it rather than the image's own yres.
    #[test]
    fn pdf_uses_the_supplied_resolution() {
        let img = pix(1100, 140, 1, 70);
        let info = PdfWriterInfo {
            version: "5.5.3",
            title: "",
            datestr: "20260101000000+00'00'",
            textonly: true,
            resolution: 144,
            png_idat: None,
        };
        let out = empty_page().to_pdf_with(&img, "input.png", &info);
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains("/MediaBox [0 0 550.00 70.00]"),
            "1100x140 at 144 dpi is 550x70 points"
        );
    }

    #[test]
    fn textonly_omits_the_image() {
        let mut b = PdfBuilder::new(true);
        b.begin_document();
        b.add_page(&empty_page(), &pix(1100, 140, 1, 96), "img.png");
        let contents = inflate_object(&b.out, 10);
        assert_eq!(
            String::from_utf8_lossy(&contents),
            "q 825 0 0 105 0 0 cm Q\n",
            "no /Im1 Do"
        );
        let out = String::from_utf8_lossy(&b.out).into_owned();
        assert!(!out.contains("/XObject"), "{out}");
        assert!(!out.contains("/Subtype /Image"), "{out}");
    }

    /// PNG inlining: a true-colour (spp 3) 8-bpp non-interlaced PNG gives
    /// leptonica its original IDAT stream and `/Predictor 14`; alpha or other
    /// bit depths force the transcoded `/Predictor 1` path.
    #[test]
    fn png_idat_is_inlined_only_for_rgb_png() {
        fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
            let mut out = (data.len() as u32).to_be_bytes().to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            out.extend_from_slice(&[0, 0, 0, 0]); // CRC is not validated here
            out
        }
        fn png(color: u8) -> Vec<u8> {
            let mut ihdr = Vec::new();
            ihdr.extend_from_slice(&2u32.to_be_bytes());
            ihdr.extend_from_slice(&1u32.to_be_bytes());
            ihdr.extend_from_slice(&[8, color, 0, 0, 0]);
            let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
            out.extend(chunk(b"IHDR", &ihdr));
            out.extend(chunk(b"IDAT", b"zlib-data"));
            out.extend(chunk(b"IEND", b""));
            out
        }
        assert_eq!(png_idat_for_pdf(&png(2), 2, 1), Some(b"zlib-data".to_vec()));
        assert_eq!(png_idat_for_pdf(&png(6), 2, 1), None, "alpha is transcoded");
        assert_eq!(png_idat_for_pdf(&png(2), 3, 1), None, "size must match");
    }

    /// A 4-channel source is stored as RGB (`/Colors 3`) with the alpha dropped,
    /// matching the oracle's image object.
    #[test]
    fn image_object_stores_rgba_as_rgb() {
        let mut image = pix(2, 1, 4, 96);
        image.data = vec![10, 20, 30, 255, 40, 50, 60, 0];
        let b = PdfBuilder::new(false);
        let obj = b.image_object(&image, 96, None, false);
        let text = String::from_utf8_lossy(&obj).into_owned();
        assert!(text.contains("/ColorSpace /DeviceRGB"), "{text}");
        assert!(text.contains("/Colors 3"), "{text}");
        assert!(
            text.contains("/Width 2") && text.contains("/Height 1"),
            "{text}"
        );
        assert!(text.contains("/BitsPerComponent 8"), "{text}");
        assert!(text.contains("/Predictor 1"), "{text}");
        assert!(text.contains("/Filter /FlateDecode"), "{text}");
        // The payload is the RGB bytes with the alpha removed.
        let start = text.find("stream\n").unwrap() + "stream\n".len();
        let len: usize = text
            .split("/Length ")
            .nth(1)
            .unwrap()
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let payload = &obj[start..start + len];
        assert_eq!(inflate(payload), vec![10, 20, 30, 40, 50, 60]);
    }

    /// `end_document` fills the reserved /Pages object, writes /Info, the xref
    /// table whose offsets point at the real object starts, and the trailer.
    #[test]
    fn end_document_writes_pages_info_xref_and_trailer() {
        let mut b = PdfBuilder::new(false);
        b.begin_document();
        b.add_page(&empty_page(), &pix(1100, 140, 1, 96), "img.png");
        let pdf = b.end_document("5.5.3", "", "20260101000000+00'00'");
        let text = String::from_utf8_lossy(&pdf).into_owned();

        assert!(text.contains("2 0 obj\n<<\n  /Type /Pages\n  /Kids [ 9 0 R "));
        assert!(text.contains("/Count 1"));
        assert!(text.contains("/Producer (Tesseract 5.5.3)"));
        assert!(text.contains("/CreationDate (D:20260101000000+00'00')"));
        assert!(
            text.contains("/Title <FEFF>"),
            "an empty title is the BOM only"
        );
        assert!(text.contains("trailer\n<<\n  /Size 13\n  /Root 1 0 R\n  /Info 12 0 R\n>>"));
        assert!(text.ends_with("%%EOF\n"));

        // Every xref offset must land on the object's own header. This has to
        // run on the raw bytes: the file interleaves binary streams, and the
        // lossy UTF-8 view above replaces each invalid byte with a 3-byte
        // U+FFFD, so its indices do not match the recorded offsets.
        fn rf(hay: &[u8], needle: &[u8]) -> usize {
            hay.windows(needle.len())
                .rposition(|w| w == needle)
                .unwrap()
        }
        let xref_at = rf(&pdf, b"\nxref\n") + 1;
        let xref_end = rf(&pdf, b"trailer");
        let table = String::from_utf8_lossy(&pdf[xref_at..xref_end]).into_owned();
        let entries: Vec<&str> = table
            .lines()
            .skip(2)
            .take_while(|l| !l.starts_with("trailer"))
            .collect();
        assert_eq!(entries.len(), 13, "the free entry plus objects 1..=12");
        for (num, entry) in entries.iter().enumerate().skip(1) {
            let offset: usize = entry.split_whitespace().next().unwrap().parse().unwrap();
            // An xref offset points at the `N 0 obj` line, not at the newline
            // that precedes it.
            let expect = format!("{num} 0 obj\n");
            assert_eq!(
                &pdf[offset..offset + expect.len()],
                expect.as_bytes(),
                "object {num} xref offset"
            );
        }
    }

    /// A non-empty title is stored as UTF-16BE after the BOM.
    #[test]
    fn end_document_encodes_the_title_as_utf16be() {
        let mut b = PdfBuilder::new(false);
        b.begin_document();
        b.add_page(&empty_page(), &pix(10, 10, 1, 96), "img.png");
        let pdf = b.end_document("5.5.3", "Hi", "20260101000000+00'00'");
        let text = String::from_utf8_lossy(&pdf).into_owned();
        assert!(text.contains("/Title <FEFF00480069>"), "{text}");
    }

    /// The text object for a one-word page: the transform, the font size, the
    /// horizontal stretch and the UTF-16BE run.
    #[test]
    fn text_objects_place_a_word() {
        use crate::ccstruct::pageres::{LineResultBoxes, WordResult};
        let word = WordResult {
            text: "The".into(),
            baseline: None,
            bbox: (19, 50, 80, 45),
            conf: 96.0,
            certainty: -0.8,
            symbols: ["T", "h", "e"]
                .iter()
                .map(|s| crate::ccstruct::pageres::SymbolResult {
                    text: (*s).into(),
                    bbox: (0, 0, 1, 1),
                    conf: 96.0,
                })
                .collect(),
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
            row_baseline: flat_spline(85.0),
            vertical: false,
            text_orientation: 0,
            words: vec![word],
        };
        let page = PageResult {
            page_num: 1,
            page_box: (0, 0, 1100, 140),
            blocks: vec![BlockResult {
                bbox: (19, 50, 80, 45),
                paras: vec![ParaResult {
                    bbox: (19, 50, 80, 45),
                    lines: vec![line],
                }],
            }],
        };
        let b = PdfBuilder::new(false);
        let s = b.text_objects(&page, 96, 825.0, 105.0);
        assert!(s.starts_with("q 825 0 0 105 0 0 cm /Im1 Do Q\n"), "{s}");
        assert!(s.contains("BT\n3 Tr"), "invisible ink");
        assert!(s.contains(" Tm "), "the block's first word sets the matrix");
        // row_height 40 points at 96 ppi → 30 + 0.5 → 30.
        assert!(s.contains("/f-0-0 30 Tf"), "{s}");
        assert!(s.contains("[ <005400680065> ] TJ"), "{s}");
        assert!(s.ends_with("ET\n"));
    }
}
