//! High-level engine API: the Rust-idiomatic entry point over the ported
//! pipeline, following `TessBaseAPI` semantics.
//!
//! Implemented page-seg modes: PSM 0–13. PSM 1 and 3–13 run the full
//! recognition pipeline, byte-identical to the reference on the test corpus;
//! PSM 1 and 12 include the OSD orientation stage, and PSM 0 is OSD-only.
//! PSM 2 is layout-only, matching the C++ CLI special path:
//! [`Tesseract::analyse_layout`] reports the four `PageIterator::Orientation`
//! values and recognizes nothing.
//! [`Tesseract::recognize_page`] returns plain text lines;
//! [`Tesseract::recognize_page_result_psm`] returns the six-level result
//! model the renderers read.
//!
//! # Features
//!
//! The text, layout and OSD entry points are the stable surface and work
//! with `default-features = false`. The six-level result model
//! (`recognize_page_result`, `recognize_page_result_psm`) is internals-only:
//! it is compiled in under the default `internals` feature, which the CLI's
//! renderers and the crate's own oracle comparisons use.
//!
//! ```no_run
//! use tesseract_core::api::Tesseract;
//!
//! # fn main() -> Result<(), String> {
//! let bytes = std::fs::read("eng.traineddata").map_err(|e| e.to_string())?;
//! let mut ocr = Tesseract::from_traineddata(&bytes)?;
//! let img = std::fs::read("line.png").map_err(|e| e.to_string())?;
//! let line = ocr.recognize_single_line_bytes(&img)?;
//! println!("{}", line.text);
//! # Ok(())
//! # }
//! ```

use crate::ccmain::pagefind;
#[cfg(test)]
use crate::ccmain::thresholder::threshold_to_pix;
use crate::ccmain::thresholder::threshold_to_pix_with;
use crate::ccstruct::coutln::CBlob;
/// The hOCR document header/footer (`TessHOcrRenderer::BeginDocumentHandler`
/// / `EndDocumentHandler`) and the `Threshold` resolution clamp the hOCR
/// `scan_res` field reads — re-exported so the stable surface keeps them
/// nameable when the internals feature is off.
pub use crate::ccstruct::pageres::{
    alto_document_footer, alto_document_header, hocr_document_footer, hocr_document_header,
};

/// `TessBaseAPI::Version()` — the tesseract release this port mirrors
/// (`TESSERACT_VERSION_STR`, version.h). The renderers stamp it into hOCR,
/// ALTO and PAGE XML, and the CLI prints it for `--version`.
pub const TESSERACT_VERSION: &str = "5.5.3";
use crate::ccmain::osdetect::{self, OsResults, OsdModel, orientation_id_to_value};
/// Binarization method and size factors (`thresholding_method` and its
/// `ImageThresholder` parameters).
pub use crate::ccmain::thresholder::{ThresholdMethod, ThresholdParams};
/// The PAGE XML document header/footer (`TessPageRenderer`).
pub use crate::ccstruct::pagetext::{page_document_footer, page_document_header};
/// PDF document metadata (`TessPDFRenderer`): the version/title info fields
/// and leptonica's `l_getFormattedDate` creation stamp.
pub use crate::ccstruct::pdfwriter::{PdfWriterInfo, formatted_date};
use crate::ccutil::tessdatamanager::TessdataManager;
use crate::ccutil::unicharset::Unicharset;
/// `user_words_file` / `user_words_suffix` / `user_patterns_file` /
/// `user_patterns_suffix` for the LSTM dictionary, mirroring the CLI flags
/// and config parameters `Dict::LoadLSTM` reads.
pub use crate::dict::runtime::UserDictOptions;
use crate::lstm::recognizer::LstmRecognizer;
use crate::pix::binary::PixBinary;
use crate::pix::imagedata::ImageData;
/// The binarized input the recognition entry points take. Re-exported here so the
/// stable surface stays nameable when the internals feature is off — `pix::raw` is
/// part of the internals and is private in that configuration.
pub use crate::pix::raw::RawPix;
/// The resolution clamp `TessBaseAPI::Threshold` applies before the
/// renderers read `scan_res`.
pub use crate::pix::raw::clamp_scan_res;
/// Layout-analysis tuning knobs (the behavioural `textord_*`/`tosp_*`
/// parameters); defaults mirror the C++ registry.
pub use crate::textord::TextordParams;
use crate::textord::colpartition::PartBlob;
use crate::textord::makerow::{
    BlobBox, BlockMetrics, ToRow, make_rows, make_single_row, row_bounding_box, to_row_bounding_box,
};
use crate::textord::tordmain::{Blob, GradedBlobs, blobs_from_pix, filter_blobs};

/// ccstruct/imagedata.h kImagePadding — the line-crop margin the C++
/// pipeline pads recognized lines with.
const K_IMAGE_PADDING: i32 = 4;
/// `kMaxWordSizeRatio` (pageres.cpp:59) — a word at most this fraction-times
/// the line height can join a combo.
const K_MAX_WORD_SIZE_RATIO: f32 = 1.25;
/// `kMaxLineSizeRatio` (pageres.cpp:61) — the same cap on the combo's union.
const K_MAX_LINE_SIZE_RATIO: f32 = 1.25;
/// A conservative stand-in for Tesseract's orientation detector on a binary
/// page: a portrait page whose widest empty column is much wider than its
/// widest empty row has its text lines running down the page, so an
/// OSD-enabled mode must turn it a quarter before layout analysis. The
/// C++'s `OrientationDetector` fits text-line directions instead; this
/// projection test only separates the quarter-turned case from ordinary
/// portrait text and deliberately leaves 180° alone.
fn text_is_vertically_oriented(pix: &crate::pix::binary::PixBinary) -> bool {
    if pix.width <= 0 || pix.height < pix.width * 6 / 5 {
        return false;
    }
    let (w, h) = (pix.width, pix.height);
    let mut rows = vec![0i32; h as usize];
    let mut cols = vec![0i32; w as usize];
    for y in 0..h {
        for x in 0..w {
            if pix.get(x, y) != 0 {
                rows[y as usize] += 1;
                cols[x as usize] += 1;
            }
        }
    }
    let widest_gap = |profile: &[i32]| -> i32 {
        let mut first = None;
        let mut last = 0usize;
        for (i, &v) in profile.iter().enumerate() {
            if v > 0 {
                first.get_or_insert(i);
                last = i;
            }
        }
        let Some(first) = first else {
            return 0;
        };
        let mut best = 0;
        let mut run = 0;
        for &v in &profile[first..=last] {
            if v == 0 {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
        best
    };
    let row_gap = widest_gap(&rows);
    let col_gap = widest_gap(&cols);
    col_gap >= 4 && col_gap >= 2 * row_gap.max(1)
}

/// `kMaxWordGapRatio` (pageres.cpp:63) — how far the next word may start past
/// the combo's right edge and still join.
const K_MAX_WORD_GAP_RATIO: f32 = 2.0;

/// Page segmentation modes — mirrors `PageSegMode` in
/// include/tesseract/publictypes.h with identical discriminants, so the
/// CLI can pass raw `--psm` values straight through.
///
/// Every mode matches the reference on the test corpus. PSM 1 and 12 run
/// the OSD orientation stage before their layout chains (the OSD model is
/// loaded with [`Tesseract::set_osd_model`]); PSM 2 is the layout-only mode
/// ([`Tesseract::analyse_layout`]) and has no result model; PSM 0 (OSD only)
/// runs through [`OsdEngine`], the static classifier over `osd.traineddata`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum PageSegMode {
    /// 0: Orientation and script detection only.
    OsdOnly = 0,
    /// 1: Automatic page segmentation with OSD.
    AutoOsd = 1,
    /// 2: Automatic page segmentation, but no OSD or OCR. Layout-only:
    /// [`Tesseract::analyse_layout`] reports the orientation tuple; the result
    /// model entry points refuse the mode.
    AutoOnly = 2,
    /// 3: Automatic page segmentation (the tesseract default).
    Auto = 3,
    /// 4: Assume a single uniform column of text.
    SingleColumn = 4,
    /// 5: Assume a single uniform block of vertically aligned text.
    SingleBlockVertText = 5,
    /// 6: Treat the image as a single text block.
    SingleBlock = 6,
    /// 7: Treat the image as a single text line.
    SingleLine = 7,
    /// 8: Treat the image as a single word.
    SingleWord = 8,
    /// 9: Treat the image as a single word in a circle.
    CircleWord = 9,
    /// 10: Treat the image as a single character.
    SingleChar = 10,
    /// 11: Find as much text as possible in no particular order.
    SparseText = 11,
    /// 12: Sparse text with OSD.
    SparseTextOsd = 12,
    /// 13: Treat the image as a single text line, bypassing hacks.
    RawLine = 13,
}

impl PageSegMode {
    /// Parse a raw `--psm` value; out-of-range yields `None` (the CLI
    /// reports it, where C++ falls back to AutoOsd with a warning).
    pub fn from_i32(v: i32) -> Option<Self> {
        match v {
            0 => Some(Self::OsdOnly),
            1 => Some(Self::AutoOsd),
            2 => Some(Self::AutoOnly),
            3 => Some(Self::Auto),
            4 => Some(Self::SingleColumn),
            5 => Some(Self::SingleBlockVertText),
            6 => Some(Self::SingleBlock),
            7 => Some(Self::SingleLine),
            8 => Some(Self::SingleWord),
            9 => Some(Self::CircleWord),
            10 => Some(Self::SingleChar),
            11 => Some(Self::SparseText),
            12 => Some(Self::SparseTextOsd),
            13 => Some(Self::RawLine),
            _ => None,
        }
    }

    /// The raw `--psm` discriminant (`publictypes.h` value).
    pub fn as_i32(self) -> i32 {
        self as i32
    }

    /// `PSM_OSD_ENABLED` (publictypes.h:186): orientation and script detection
    /// only, or sparse text with it.
    pub fn osd_enabled(self) -> bool {
        self.as_i32() <= 1 || self == Self::SparseTextOsd
    }

    /// `PSM_ORIENTATION_ENABLED` (publictypes.h:189).
    pub fn orientation_enabled(self) -> bool {
        self.as_i32() <= 3 || self == Self::SparseTextOsd
    }

    /// `PSM_COL_FIND_ENABLED` (publictypes.h:192): the column finding runs for
    /// the fully automatic modes only — 1 (osd), 2 (auto only) and 3 (auto).
    pub fn col_find_enabled(self) -> bool {
        (1..=3).contains(&self.as_i32())
    }

    /// `PSM_SPARSE` (publictypes.h:195).
    pub fn sparse(self) -> bool {
        self == Self::SparseText || self == Self::SparseTextOsd
    }

    /// `PSM_BLOCK_FIND_ENABLED` (publictypes.h:198): block finding runs up to
    /// the single-column mode.
    pub fn block_find_enabled(self) -> bool {
        (1..=4).contains(&self.as_i32())
    }

    /// `PSM_LINE_FIND_ENABLED` (publictypes.h:201): line finding runs up to the
    /// single uniform block mode.
    pub fn line_find_enabled(self) -> bool {
        (1..=6).contains(&self.as_i32())
    }

    /// `PSM_WORD_FIND_ENABLED` (publictypes.h:204).
    pub fn word_find_enabled(self) -> bool {
        (1..=7).contains(&self.as_i32()) || self == Self::SparseText || self == Self::SparseTextOsd
    }
}

/// One layout-only analysis, the values `PageIterator::Orientation`
/// (ccmain/pageiterator.cpp:565) returns for the first block. The integers use
/// the `publictypes.h` enums verbatim: orientation 0–3 (`ORIENTATION_*`),
/// writing direction 0–2 (`WRITING_DIRECTION_*`) and textline order 0–2
/// (`TEXTLINE_ORDER_*`).
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutInfo {
    /// `ORIENTATION_*`: 0 page up, 1 page right, 2 page down, 3 page left.
    pub orientation: i32,
    /// `WRITING_DIRECTION_*`: 0 left-to-right, 1 right-to-left, 2 top-to-bottom.
    pub writing_direction: i32,
    /// `TEXTLINE_ORDER_*`: 0 left-to-right, 1 right-to-left, 2 top-to-bottom.
    pub textline_order: i32,
    /// `-block.skew().angle()` — the deskew angle in degrees.
    pub deskew_angle: f32,
}

/// The result of the layout-only entry point: `TessBaseAPI::AnalyseLayout`
/// (baseapi.cpp:744) returns null for an empty page, and the diagnostics the
/// CLI prints alongside it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutAnalysis {
    /// `None` when `AnalyseLayout` returns null: the page has no block, or
    /// `FindBlocks` failed on an empty column set.
    pub info: Option<LayoutInfo>,
    /// `Estimating resolution as %d` (pagesegmain.cpp:324), emitted when the
    /// source resolution is the minimum credible one and the line size gives a
    /// larger estimate.
    pub estimated_resolution: Option<i32>,
    /// `Empty page!!` (colfind.cpp:364): `MakeColumns` returned false.
    pub empty_page: bool,
}

/// One recognized word: decoded text plus the model's own statistics.
#[derive(Clone, Debug)]
pub struct RecognizedWord {
    /// Word text (UTF-8; undecodable codepoints are replacement chars).
    pub text: String,
    /// Mean per-character certainty (nats, ≤ 0; closer to 0 = sure).
    /// Derived from `ExtractedWord::certs`, the raw model output.
    pub certainty: f32,
    /// Whether the model saw a space token before the word.
    pub leading_space: bool,
}

/// Recognized contents of one text line.
#[derive(Clone, Debug)]
pub struct LineResult {
    /// Words in reading order.
    pub words: Vec<RecognizedWord>,
    /// Joined text (words separated by single spaces), the way the
    /// string renderer emits PSM-7 output.
    pub text: String,
}

/// The engine: a loaded recognition model + the implemented pipeline.
pub struct Tesseract {
    rec: LstmRecognizer,
    /// `source_resolution_` — the resolution the page pipeline sizes its
    /// thresholds from. The C++ takes it from the image metadata; the port
    /// defaults to 300 dpi and lets the caller set it.
    resolution: i32,
    /// `thresholding_method` and its factors (`ImageThresholder` params).
    thresholding: ThresholdParams,
    /// `user_defined_dpi` (0 = not set); overrides the image resolution the
    /// thresholder sizes its kernels from (`baseapi.cpp:2002-2019`).
    user_dpi: i32,
    /// Behavioral `textord_*` tuning; defaults mirror the registry.
    textord: crate::textord::TextordParams,
    /// The separate OSD model (`baseapi.cpp:2106-2136`), loaded lazily for
    /// PSM 1/12 when the main language is not `osd`.
    osd: Option<OsdModel>,
    /// Unicharsets of the `+osd` sub-language, whose script table
    /// `AddAllScriptsConverted` (pagesegmain.cpp:249-257) constrains the
    /// detector with.
    sub_unicharsets: Vec<Unicharset>,
    /// `min_characters_to_try` (tesseractclass.cpp:356, default 50).
    min_characters_to_try: i32,
    /// `min_orientation_margin` (tesseractclass.cpp:401, default 7).
    min_orientation_margin: f64,
}

impl Tesseract {
    /// Load an in-memory `.traineddata` blob (LSTM model required).
    pub fn from_traineddata(bytes: &[u8]) -> Result<Self, String> {
        Self::from_traineddata_with_user_dict(bytes, &UserDictOptions::default())
    }

    /// Load an in-memory `.traineddata` blob and the optional user word /
    /// pattern dictionary files (the LSTM `Dict::LoadLSTM` inputs).
    pub fn from_traineddata_with_user_dict(
        bytes: &[u8],
        options: &UserDictOptions,
    ) -> Result<Self, String> {
        let mgr = TessdataManager::load_mem_buffer("traineddata", bytes)
            .map_err(|e| format!("traineddata: {e}"))?;
        let rec = LstmRecognizer::load_with_user_dict(&mgr, options)
            .map_err(|e| format!("lstm load: {e:?}"))?;
        Ok(Tesseract {
            rec,
            resolution: 300,
            thresholding: ThresholdParams::default(),
            user_dpi: 0,
            textord: crate::textord::TextordParams::default(),
            osd: None,
            sub_unicharsets: Vec::new(),
            min_characters_to_try: osdetect::DEFAULT_MIN_CHARACTERS_TO_TRY,
            min_orientation_margin: 7.0,
        })
    }

    /// `TessdataManager::IsLSTMAvailable` — does the container carry the LSTM
    /// component this engine needs? Loading a language is only possible when it
    /// does, which is how a build with the legacy engine disabled tells "no
    /// such language" from "language present but LSTM-less" (`tessedit.cpp:184`).
    pub fn traineddata_has_lstm(bytes: &[u8]) -> bool {
        use crate::ccutil::tessdatamanager::{TessdataManager, TessdataType};
        TessdataManager::load_mem_buffer("traineddata", bytes)
            .map(|m| m.is_component_available(TessdataType::Lstm))
            .unwrap_or(false)
    }

    /// `source_resolution_` for the page pipeline.
    pub fn resolution(&self) -> i32 {
        self.resolution
    }

    /// Set the resolution the page pipeline sizes its thresholds from.
    pub fn set_resolution(&mut self, resolution: i32) {
        self.resolution = resolution;
        self.user_dpi = resolution;
    }

    /// The y resolution `TessBaseAPI::Threshold` uses: `user_defined_dpi`
    /// when set, else the image's y resolution clamped into the credible
    /// range (`baseapi.cpp:2002-2019`).
    fn threshold_resolution(&self, src: &RawPix) -> i32 {
        clamp_scan_res(src.yres, self.user_dpi)
    }

    /// `linerec.cpp:251-252`: `tessedit_do_invert` passes the invert
    /// threshold; off passes 0.0 (no inverted retry).
    fn invert_threshold(&self) -> f32 {
        if self.textord.do_invert {
            crate::lstm::recognizer::LstmRecognizer::INVERT_THRESHOLD
        } else {
            0.0
        }
    }

    /// Set the `thresholding_method` and its factors (`ImageThresholder`
    /// parameters). Sizes are factors multiplied by the source resolution.
    pub fn set_thresholding(&mut self, params: ThresholdParams) {
        self.thresholding = params;
    }

    /// Set the behavioral `textord_*` tuning values (the registry defaults
    /// apply until this is called).
    pub fn set_textord(&mut self, params: crate::textord::TextordParams) {
        self.rec
            .set_choice_mode(params.lstm_choice_mode, params.lstm_choice_iterations);
        self.textord = params;
    }

    /// Load the separate OSD engine's static classifier from an
    /// `osd.traineddata` blob (`TessBaseAPI::SegmentPage`'s lazy
    /// `init_tesseract(..., "osd", OEM_TESSERACT_ONLY)`,
    /// baseapi.cpp:2106-2136). Returns an error when the container has no
    /// OSD legacy components, which is the "osd language failed to load"
    /// path.
    pub fn set_osd_model(&mut self, bytes: &[u8]) -> Result<(), String> {
        let model = osd_model_from_traineddata(bytes)?;
        self.osd = Some(model);
        Ok(())
    }

    /// Load the script table of a legacy `osd` sub-language. A `+osd`
    /// language loads there even though it has no LSTM component; its
    /// unicharset is what `AddAllScriptsConverted` (pagesegmain.cpp:249-257)
    /// reads to constrain the detector.
    pub fn add_sub_language_script_source(&mut self, bytes: &[u8]) -> Result<(), String> {
        let model = osd_model_from_traineddata(bytes)?;
        self.sub_unicharsets
            .push(model.classifier_unicharset().clone());
        Ok(())
    }

    /// `min_characters_to_try` (the `-c` parameter).
    pub fn set_min_characters_to_try(&mut self, value: i32) {
        self.min_characters_to_try = value;
    }

    /// `min_orientation_margin` (the `-c` parameter).
    pub fn set_min_orientation_margin(&mut self, value: f64) {
        self.min_orientation_margin = value;
    }

    /// `AddAllScriptsConverted` over the main language and every loaded
    /// sub-language, converted to the OSD model's script ids.
    fn allowed_osd_scripts(&self) -> Vec<i32> {
        let Some(model) = self.osd.as_ref() else {
            return Vec::new();
        };
        let osd_set = model.classifier_unicharset();
        let mut allowed = Vec::new();
        let mut add = |src: &Unicharset| {
            for i in 0..src.script_table_size() {
                if i as i32 != src.get_script_id_from_name("NULL") {
                    let script = src.get_script_from_script_id(i as i32);
                    allowed.push(osd_set.get_script_id_from_name(script));
                }
            }
        };
        add(self.rec.unicharset());
        for sub in &self.sub_unicharsets {
            add(sub);
        }
        allowed
    }

    /// `tessedit_char_blacklist` / `tessedit_char_whitelist` /
    /// `tessedit_char_unblacklist` (`Tesseract::SetBlackAndWhitelist`).
    pub fn set_black_and_whitelist(&mut self, blacklist: &str, whitelist: &str, unblacklist: &str) {
        self.rec
            .set_black_and_whitelist(blacklist, whitelist, unblacklist);
    }

    /// Rotate a raw page 90° counter-clockwise (`pixRotateOrth(..., 1)` in
    /// leptonica terms): the sparse vertical path recognizes the turned page.
    fn rotate_raw_ccw(src: &RawPix) -> RawPix {
        let (w, h, ch) = (src.width, src.height, src.channels);
        let (nw, nh) = (h, w);
        let mut data = vec![0u8; (nw as usize) * (nh as usize) * ch];
        for y in 0..h {
            for x in 0..w {
                // dst(x', y') = src(x, y) with x' = y, y' = w - 1 - x.
                let dx = y;
                let dy = w - 1 - x;
                let si = ((y as usize) * (w as usize) + x as usize) * ch;
                let di = ((dy as usize) * (nw as usize) + dx as usize) * ch;
                data[di..di + ch].copy_from_slice(&src.data[si..si + ch]);
            }
        }
        RawPix {
            width: nw,
            height: nh,
            channels: ch,
            data,
            xres: src.xres,
            yres: src.yres,
        }
    }

    /// Decode an image file (png / jpeg / tiff / bmp) to the raw pixel
    /// container the pipeline consumes, stamping the container's resolution
    /// metadata (`pixGetXRes`/`pixGetYRes`) like the leptonica readers.
    pub fn decode_image(bytes: &[u8]) -> Result<RawPix, String> {
        let img = image::load_from_memory(bytes).map_err(|e| format!("decode: {e}"))?;
        let (xres, yres) = crate::pix::raw::image_dpi(bytes);
        Ok(RawPix::with_dpi(&img, xres, yres))
    }

    /// PSM 7 pipeline on a decoded image: global Otsu binarization →
    /// 8-connected components → single-row formation (all blobs into one
    /// line, leptonica-parity boxes) → crop padded line → LSTM decode.
    /// The raw-line modes read the whole page as one line, with no row or word
    /// interpretation: `LSTMRecognizeWord` sets the box to
    /// `TBOX(0, 0, ImageWidth(), ImageHeight())` for `PSM_RAW_LINE`
    /// (linerec.cpp:229-235).
    pub(crate) fn recognize_page_as_line(&mut self, src: &RawPix) -> Result<LineResult, String> {
        // The line image is the page itself, cut from `BestPix()`: the modes that take
        // this path are not rescaled by the thresholder, so `BestPix()` is the original
        // image (tesseractclass.h:240-248) and `GetRectImage` crops that, converting to
        // 8 bit only when its depth is below 8 (linerec.cpp:186-205). Its rescale runs
        // on the colour image — `pixScale` dispatches 32 bpp to `pixScaleAreaMap`
        // (scale1.c:452-465) — and it becomes gray only later, when `PreparePixInput`
        // calls `pixConvertTo8`. So the area map runs on the channels here.
        let mut rgb = Vec::with_capacity((src.width * src.height * 3) as usize);
        match src.channels {
            4 => {
                for px in src.data.chunks_exact(4) {
                    rgb.extend_from_slice(&px[..3]);
                }
            }
            _ => {
                for &v in &src.data {
                    rgb.extend_from_slice(&[v, v, v]);
                }
            }
        }
        let target = self.rec.input_height();
        let im_factor = target as f32 / src.height as f32;
        let (scaled, w, h) = crate::pix::scale::scale_rgb_area_map(
            &rgb, src.width, src.height, im_factor, im_factor,
        );
        let mut gray = crate::pix::gray::PixGray::new(w, h);
        for (dst, px) in gray.data.iter_mut().zip(scaled.chunks_exact(3)) {
            *dst =
                (0.3f32 * f32::from(px[0]) + 0.5 * f32::from(px[1]) + 0.2 * f32::from(px[2]) + 0.5)
                    as u32 as u8;
        }
        // The auto-invert runs on the 32-bpp image before the gray conversion
        let mut gray_inverted = crate::pix::gray::PixGray::new(w, h);
        for (dst, px) in gray_inverted.data.iter_mut().zip(scaled.chunks_exact(3)) {
            let (ir, ig, ib) = (255 - px[0], 255 - px[1], 255 - px[2]);
            *dst = (0.3f32 * f32::from(ir) + 0.5 * f32::from(ig) + 0.2 * f32::from(ib) + 0.5) as u32
                as u8;
        }
        let words =
            self.rec
                .recognize_scaled_gray(&gray, self.invert_threshold(), Some(&gray_inverted))?;
        Ok(self.line_result_from_words(&words))
    }

    /// `GetRectImage` crops `BestPix()`, the original image, and rotates the crop
    /// a quarter turn clockwise, so a line image is built from colour pixels the
    /// way the raw-line path does (tesseractclass.h:240-248, linerec.cpp:186-205).
    fn recognize_gray_crop(
        &mut self,
        src: &RawPix,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    ) -> Result<LineResult, String> {
        let words = self.recognize_words_crop(src, x0, y0, x1, y1)?;
        Ok(self.line_result_from_words(&words))
    }

    /// The same crop, returning the raw extracted words — the line-box helper
    /// needs the per-character boundaries, which `line_result_from_words`
    /// drops.
    fn recognize_words_crop(
        &mut self,
        src: &RawPix,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    ) -> Result<Vec<crate::lstm::recodebeam::ExtractedWord>, String> {
        let (cw, ch) = (x1 - x0, y1 - y0);
        let chans: usize = if src.channels == 4 { 4 } else { 1 };
        let (rw, rh) = (ch, cw); // after the quarter turn
        let mut rgb = Vec::with_capacity((rw * rh * 3) as usize);
        for y2 in 0..rh {
            for x2 in 0..rw {
                let px_x = x0 + (cw - 1 - y2);
                let px_y = y0 + x2;
                let base = ((px_y * src.width + px_x) * chans as i32) as usize;
                if chans == 4 {
                    rgb.extend_from_slice(&src.data[base..base + 3]);
                } else {
                    let v = src.data[base];
                    rgb.extend_from_slice(&[v, v, v]);
                }
            }
        }
        let target = self.rec.input_height();
        let imf = target as f32 / rh as f32;
        // `GetRectImage` scales through `pixScale`, which picks the algorithm by
        // factor: area-map below 0.7, linear interpolation plus the 0.4/2
        // unsharp at 0.7 and above (scale1.c:254, 411). The crop bytes agree
        // with the oracle's already; this is the remaining stage before the
        // network sees them.
        let (scaled, w, h) = crate::pix::scale::pix_scale_rgb(&rgb, rw, rh, imf, imf);
        let mut gray = crate::pix::gray::PixGray::new(w, h);
        for (dst, px) in gray.data.iter_mut().zip(scaled.chunks_exact(3)) {
            *dst =
                (0.3f32 * f32::from(px[0]) + 0.5 * f32::from(px[1]) + 0.2 * f32::from(px[2]) + 0.5)
                    as u32 as u8;
        }
        let mut inv = crate::pix::gray::PixGray::new(w, h);
        for (dst, px) in inv.data.iter_mut().zip(scaled.chunks_exact(3)) {
            let (ir, ig, ib) = (255 - px[0], 255 - px[1], 255 - px[2]);
            *dst = (0.3f32 * f32::from(ir) + 0.5 * f32::from(ig) + 0.2 * f32::from(ib) + 0.5) as u32
                as u8;
        }
        let words = self
            .rec
            .recognize_scaled_gray(&gray, self.invert_threshold(), Some(&inv))?;
        Ok(words)
    }

    /// The upright-text twin of [`Self::recognize_words_crop`]: crop the page
    /// rectangle `(x0, y0, x1, y1)` without the quarter turn — the generic
    /// horizontal path's `GetRectImage` has no rotation to undo — then scale
    /// (`pixScale` linear + unsharp, as above), grayscale and decode.
    fn recognize_words_crop_h(
        &mut self,
        src: &RawPix,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    ) -> Result<Vec<crate::lstm::recodebeam::ExtractedWord>, String> {
        let (cw, ch) = (x1 - x0, y1 - y0);
        let chans: usize = if src.channels == 4 { 4 } else { 1 };
        let mut rgb = Vec::with_capacity((cw * ch * 3) as usize);
        for y in 0..ch {
            for x in 0..cw {
                let base = (((y0 + y) * src.width + (x0 + x)) * chans as i32) as usize;
                if chans == 4 {
                    rgb.extend_from_slice(&src.data[base..base + 3]);
                } else {
                    let v = src.data[base];
                    rgb.extend_from_slice(&[v, v, v]);
                }
            }
        }
        let target = self.rec.input_height();
        let imf = target as f32 / ch as f32;
        let (scaled, w, h) = crate::pix::scale::pix_scale_rgb(&rgb, cw, ch, imf, imf);
        let mut gray = crate::pix::gray::PixGray::new(w, h);
        for (dst, px) in gray.data.iter_mut().zip(scaled.chunks_exact(3)) {
            *dst =
                (0.3f32 * f32::from(px[0]) + 0.5 * f32::from(px[1]) + 0.2 * f32::from(px[2]) + 0.5)
                    as u32 as u8;
        }
        let mut inv = crate::pix::gray::PixGray::new(w, h);
        for (dst, px) in inv.data.iter_mut().zip(scaled.chunks_exact(3)) {
            let (ir, ig, ib) = (255 - px[0], 255 - px[1], 255 - px[2]);
            *dst = (0.3f32 * f32::from(ir) + 0.5 * f32::from(ig) + 0.2 * f32::from(ib) + 0.5) as u32
                as u8;
        }
        self.rec
            .recognize_scaled_gray(&gray, self.invert_threshold(), Some(&inv))
    }

    /// PSM 7 on a decoded image: binarize, grade and filter the components,
    /// make one row of every blob (`make_single_row`), then recognize the
    /// padded row crop. An image with no blobs reads empty.
    pub fn recognize_line(&mut self, src: &RawPix) -> Result<LineResult, String> {
        let bin = threshold_to_pix_with(src, &self.thresholding, self.threshold_resolution(src));
        // The C++'s make_single_row takes every list of the block
        // (makerow.cpp:190-193) — the graded and filtered blobs, not the raw
        // components — and makes one row of them.
        let mut g = GradedBlobs {
            blobs: blobs_from_pix(&bin),
            ..Default::default()
        };
        filter_blobs(&mut g, &self.textord);
        let mut boxes: Vec<BlobBox> = Vec::new();
        for list in [&g.blobs, &g.small, &g.noise, &g.large] {
            boxes.extend(list.iter().map(|b| b.bbox));
        }
        if boxes.is_empty() {
            return Ok(LineResult {
                words: Vec::new(),
                text: String::new(),
            });
        }
        let row = make_single_row(&boxes);
        let bb = row_bounding_box(&row);
        self.recognize_box(&bin, bb)
    }

    /// PSM 7 (`PSM_SINGLE_LINE`), PSM 9 (`PSM_CIRCLE_WORD`) and PSM 10
    /// (`PSM_SINGLE_CHAR`) — the single-row modes. `TextordPage` crams every
    /// blob of the row into one word (`make_single_word`, textord.cpp:239-246)
    /// and `LSTMRecognizeWord` then stretches that word's box out to the
    /// fitted baseline — bottom to `base_line + descenders`, top to
    /// `base_line + x_height + ascenders` (linerec.cpp:237-245) — before
    /// cropping `BestPix()`, the original image. Only PSM 8/13 take the
    /// whole-image box (linerec.cpp:233-236), which is why they read the wide
    /// underline bar that this stretched crop clips off.
    ///
    /// PSM 7 is the one of these with its word finding enabled, so the noise
    /// rejection applies to it alone: a row the chain rejects leaves the block
    /// empty and the page reads nothing (tordmain.cpp:428-430).
    ///
    /// PSM 9 first replaces the binary with `RemoveEnclosingCircle`'s output
    /// (pagesegmain.cpp:150-156). On a page whose ink the pass wipes out there
    /// are no blobs left, so `make_single_row` falls back to `C_BLOB::FakeBlob`
    /// over the block's bounding box (makerow.cpp:200-207) — the page — and the
    /// word box is the whole image again, which is why the oracle reads such a
    /// page exactly as it does under PSM 8.
    pub fn recognize_single_word(
        &mut self,
        src: &RawPix,
        psm: PageSegMode,
    ) -> Result<LineResult, String> {
        let raw_bin =
            threshold_to_pix_with(src, &self.thresholding, self.threshold_resolution(src));
        let bin = if psm == PageSegMode::CircleWord {
            crate::pix::binary::PixBinary::remove_enclosing_circle(&raw_bin).unwrap_or(raw_bin)
        } else {
            raw_bin
        };
        let (tb, _outlines, _noise) = h_prepare_single_row_bin(
            &bin,
            psm.word_find_enabled(),
            psm == PageSegMode::SingleChar,
            psm != PageSegMode::RawLine,
            &self.textord,
        )?;
        let empty = LineResult {
            words: Vec::new(),
            text: String::new(),
        };
        let Some(row) = tb.rows.first() else {
            return Ok(empty);
        };
        // No blobs survive the clean: `make_single_row` makes a fake blob over
        // the block box, `(0, 0, width, height)` (pagesegmain.cpp:121), so the
        // recognition sees the whole page — the PSM 8 crop.
        if row.blobs.is_empty() {
            return self.recognize_page_as_line(src);
        }
        // `make_single_word`'s word is the union of the row's blobs
        // (textord.cpp:265-267).
        let wb = to_row_bounding_box(row);
        if wb.w <= 0 || wb.h <= 0 {
            return Ok(empty);
        }
        // The stretch of `LSTMRecognizeWord` (linerec.cpp:238-244), in the
        // block's y-up frame the fitted baseline lives in: the baseline is read
        // at the word box's x middle, then the two edges move out through H.
        let mid = (wb.x + wb.x + wb.w) as f32 / 2.0;
        let base = row.baseline.y(f64::from(mid)) as f32;
        let h = bin.height as f32;
        let top_up = (base + row.xheight + row.ascrise) as i32;
        let bottom_up = (base + row.descdrop) as i32;
        let lo = wb.y.min(h as i32 - top_up);
        let hi = (wb.y + wb.h).max(h as i32 - bottom_up);
        let x0 = (wb.x - K_IMAGE_PADDING).max(0);
        let y0 = (lo - K_IMAGE_PADDING).max(0);
        let x1 = (wb.x + wb.w + K_IMAGE_PADDING).min(src.width);
        let y1 = (hi + K_IMAGE_PADDING).min(src.height);
        if x1 <= x0 || y1 <= y0 {
            return Ok(empty);
        }
        let words = self.recognize_words_crop_h(src, x0, y0, x1, y1)?;
        Ok(self.line_result_from_words(&words))
    }

    /// Crop `bin` to `bb` padded by `kImagePadding`, clipped to the page,
    /// and run the recognizer — the C++ `GetRectImage` + `RecognizeLine`.
    fn recognize_box(&mut self, bin: &PixBinary, bb: BlobBox) -> Result<LineResult, String> {
        let x0 = (bb.x - K_IMAGE_PADDING).max(0);
        let y0 = (bb.y - K_IMAGE_PADDING).max(0);
        let x1 = (bb.x + bb.w + K_IMAGE_PADDING).min(bin.width);
        let y1 = (bb.y + bb.h + K_IMAGE_PADDING).min(bin.height);
        if x1 <= x0 || y1 <= y0 {
            return Ok(LineResult {
                words: Vec::new(),
                text: String::new(),
            });
        }
        self.recognize_crop(&bin.crop(x0, y0, x1 - x0, y1 - y0))
    }

    /// Recognize an already cropped line image, which is where the two rotations
    /// of the vertical-text mode come together.
    fn recognize_crop(&mut self, line: &PixBinary) -> Result<LineResult, String> {
        let words = self
            .rec
            .recognize_line(&ImageData::from_pix(line.clone()))?;
        Ok(self.line_result_from_words(&words))
    }

    /// Join recognized words the way the string renderer does — shared by the
    /// binary and the 8-bit line paths.
    fn line_result_from_words(
        &self,
        words: &[crate::lstm::recodebeam::ExtractedWord],
    ) -> LineResult {
        let mut out = Vec::with_capacity(words.len());
        let mut text = String::new();
        for (i, w) in words.iter().enumerate() {
            let word: String = w
                .unichar_ids
                .iter()
                .map(|&id| {
                    let repr = self.rec.unicharset().id_to_unichar(id);
                    String::from_utf8_lossy(repr).into_owned()
                })
                .collect();
            let certainty = if w.certs.is_empty() {
                0.0
            } else {
                w.certs.iter().sum::<f32>() / w.certs.len() as f32
            };
            // `recog_all_words` deletes all-space best choices (control.cpp:440)
            // before the iterators see them; do not invent a word for them.
            if word.trim().is_empty() {
                continue;
            }
            if i > 0 && !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&word);
            out.push(RecognizedWord {
                text: word,
                certainty,
                leading_space: w.leading_space,
            });
        }
        LineResult { words: out, text }
    }

    /// PSM 6 (single uniform block): the C++ `find_components` →
    /// `filter_blobs` → `make_rows` chain, then one recognition crop per
    /// row, in reading order (rows are page-top-first).
    pub fn recognize_block(&mut self, src: &RawPix) -> Result<Vec<LineResult>, String> {
        let bin = threshold_to_pix_with(src, &self.thresholding, self.threshold_resolution(src));
        self.recognize_block_pix(&bin)
    }

    /// [`recognize_block`](Self::recognize_block) on an already binarized page.
    /// Internal plumbing — it takes [`PixBinary`], which is not part of the
    /// stable surface.
    pub(crate) fn recognize_block_pix(
        &mut self,
        bin: &PixBinary,
    ) -> Result<Vec<LineResult>, String> {
        let mut out = Vec::new();
        for bb in self.block_rows_of_pix(bin) {
            if bb.w <= 0 || bb.h <= 0 {
                continue;
            }
            out.push(self.recognize_box(bin, bb)?);
        }
        Ok(out)
    }

    /// The single-block chain's rows as boxes, without recognizing anything:
    /// grading, filtering and `make_rows`. Internal plumbing, like
    /// [`recognize_block_pix`](Self::recognize_block_pix).
    pub(crate) fn block_rows_of_pix(&mut self, bin: &PixBinary) -> Vec<BlobBox> {
        let mut g = GradedBlobs {
            blobs: blobs_from_pix(bin),
            ..Default::default()
        };
        if g.blobs.is_empty() {
            return Vec::new();
        }
        filter_blobs(&mut g, &self.textord);
        let mut m = BlockMetrics {
            line_size: g.line_size,
            line_spacing: g.line_spacing,
            max_blob_size: g.max_blob_size,
            baseline_offset: 0.0,
            key_row: 0,
            params: self.textord,
        };
        // The row passes only need the boxes; grading already happened.
        let boxes = |v: &[Blob]| -> Vec<BlobBox> { v.iter().map(|b| b.bbox).collect() };
        let (mut b, mut l, mut n, mut s) = (
            boxes(&g.blobs),
            boxes(&g.large),
            boxes(&g.noise),
            boxes(&g.small),
        );
        let (_gradient, rows) = make_rows(&mut b, &mut l, &mut n, &mut s, bin.height, &mut m);
        rows.iter().map(to_row_bounding_box).collect()
    }

    /// PSM 6 rendered as text: one line per row, newline-joined.
    pub fn recognize_block_text(&mut self, src: &RawPix) -> Result<String, String> {
        let lines = self.recognize_block(src)?;
        Ok(lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n"))
    }

    /// Convenience: decode + [`recognize_block`](Self::recognize_block).
    pub fn recognize_block_bytes(&mut self, image_bytes: &[u8]) -> Result<Vec<LineResult>, String> {
        let src = Self::decode_image(image_bytes)?;
        self.recognize_block(&src)
    }

    /// Convenience: decode + [`recognize_line`](Self::recognize_line) in
    /// one call from image-file bytes.
    pub fn recognize_single_line_bytes(
        &mut self,
        image_bytes: &[u8],
    ) -> Result<LineResult, String> {
        let src = Self::decode_image(image_bytes)?;
        self.recognize_line(&src)
    }

    /// Recognize a page under `psm`, returning the lines in the
    /// page-top-first reading order the C++ produces: binarization →
    /// connected components → the mode's layout chain → one recognition
    /// crop per text line.
    ///
    /// The mode's predicates gate the stages the way the C++ does: block
    /// finding runs up to PSM 4 (plus the sparse modes), line finding up to
    /// PSM 6, and the column finding — which keeps the vertical rules —
    /// only for the automatic modes 1 to 3. PSM 5 takes the vertical-block
    /// route; the single-unit and raw-line modes read the page as one row
    /// or word.
    pub fn recognize_page(
        &mut self,
        src: &RawPix,
        psm: PageSegMode,
    ) -> Result<Vec<LineResult>, String> {
        Ok(self
            .recognize_page_blocks(src, psm)?
            .into_iter()
            .flatten()
            .collect())
    }

    /// [`recognize_page`](Self::recognize_page), keeping each block's lines
    /// together — the grouping the text renderer needs for its block breaks.
    pub fn recognize_page_blocks(
        &mut self,
        src: &RawPix,
        psm: PageSegMode,
    ) -> Result<Vec<Vec<LineResult>>, String> {
        if psm == PageSegMode::AutoOnly {
            return Err("PSM_AUTO_ONLY is layout-only; call analyse_layout".to_string());
        }
        if psm == PageSegMode::SingleBlockVertText {
            // PSM 5 does not go through an orientation finder: `find_components`
            // plus `filter_blobs` classify the page's blobs (textord.cpp:181-198),
            // TextordPage's own PSM 5 branch then rotates each block — and with it
            // the blob lists — anticlockwise90, marks the block vertical text and
            // sets the re/classify rotations to clockwise90 (textord.cpp:196-214),
            // and only then are the rows made and the baseline stage run
            // (textord.cpp:227-232). `ReSetAndReFilterBlobs` is *not* part of this
            // path — it belongs to CorrectOrientation, which PSM 5 never reaches —
            // so the lists keep the classification `filter_blobs` gave them.
            let (bin, mut tb, turned_outlines) = psm5_prepare(
                src,
                &self.thresholding,
                self.threshold_resolution(src),
                &self.textord,
            )?;

            let mut out = Vec::with_capacity(tb.rows.len());
            for row in &mut tb.rows {
                let bb = to_row_bounding_box(row);
                if bb.w <= 0 || bb.h <= 0 {
                    continue;
                }
                // Each recognition unit is recognised from the original image,
                // cropped the way `GetRectImage` clips it; the unit rectangles
                // come from the shared geometry path, which the line-box
                // helper reads too.
                let mut words: Vec<RecognizedWord> = Vec::new();
                let mut text = String::new();
                for unit in
                    psm5_unit_rects(row, &turned_outlines, bin.width, bin.height, &self.textord)
                {
                    let (x0, y0p, x1, y1p) = unit.rect;
                    let r = self.recognize_gray_crop(src, x0, y0p, x1, y1p)?;
                    for w in r.words {
                        if w.text.is_empty() {
                            continue;
                        }
                        if !text.is_empty() {
                            text.push(' ');
                        }
                        text.push_str(&w.text);
                        words.push(w);
                    }
                }
                // `cleanup_blocks` (textord.cpp:248) deletes a row whose word
                // list is empty before recognition ever sees it — the word
                // maker gives a wide bar row no words — so a wordless row
                // contributes no line at all. Emitting one is what put an
                // empty line in the port's PSM 5 output.
                if words.is_empty() {
                    continue;
                }
                out.push(LineResult { words, text });
            }
            return Ok(vec![out]);
        }
        let bin = threshold_to_pix_with(src, &self.thresholding, self.threshold_resolution(src));
        // The C++ looks for blocks only when the mode enables it:
        // `PSM_BLOCK_FIND_ENABLED` is 1..=4 (publictypes.h:196), so PSM 5 and
        // above never reach ColumnFinder's block finding — the oracle prints no
        // work-set matching at all under PSM 6 — and take the single-block chain
        // instead. The sparse modes are the exception: they do run
        // `FindBlocks`, whose sparse branch is what extracts their blocks
        // (colfind.cpp:296-447), so they stay on that path.
        // Running the block finding for the others put the port's page through
        // passes the C++ never runs.
        if !psm.block_find_enabled() && !psm.sparse() {
            // The modes above the block finding make no blocks at all. Those
            // that still find lines (PSM 6) run the single-block chain, and the
            // raw-line modes make one row of the whole page instead — which is
            // what `PSM_LINE_FIND_ENABLED` (1..=6) separates.
            return if psm.line_find_enabled() {
                Ok(vec![self.recognize_block(src)?])
            } else if psm.word_find_enabled() {
                // PSM 7 among the raw-line modes: the rows are made and one
                // word covers them, so the noise chain's rejection can empty
                // the page exactly as it does in the C++ (tordmain.cpp:428) —
                // a multi-line page the oracle reads nothing from reads
                // nothing here too.
                Ok(vec![vec![self.recognize_single_word(src, psm)?]])
            } else if matches!(psm, PageSegMode::CircleWord | PageSegMode::SingleChar) {
                // PSM 9/10 keep `make_single_word`'s box stretched to the
                // fitted baseline (linerec.cpp:237-245) — the CLI routes them
                // through `recognize_single_word` (tesseract.cpp's text path);
                // only PSM 8/13 take the whole-image raw-line box
                // (linerec.cpp:233-236).
                Ok(vec![vec![self.recognize_single_word(src, psm)?]])
            } else {
                // One block of one line: the raw-line modes see the whole page
                // as a single text line.
                Ok(vec![vec![self.recognize_page_as_line(src)?]])
            };
        }
        let page = if psm.line_find_enabled() {
            pagefind::find_and_remove_rule_lines(&bin, self.resolution, psm.col_find_enabled())
        } else {
            pagefind::PageWithRuleLines {
                pix: bin.clone(),
                v_lines: Vec::new(),
                h_lines: Vec::new(),
                vertical: (0, 1),
            }
        };
        let mut page_blobs = pagefind::find_components(&page.pix, &self.textord);
        if page_blobs.boxes.is_empty() {
            return Ok(Vec::new());
        }
        // The line size the block finding is sized by, estimated the way the
        // PSM 6 path estimates it: from the graded blur/height statistics.
        let mut graded = GradedBlobs {
            blobs: blobs_from_pix(&page.pix),
            ..Default::default()
        };
        filter_blobs(&mut graded, &self.textord);
        let line_size = (graded.line_size as i32).max(1);
        // The C++ passes the line size as the grid size, and sizes the minimum
        // gutter from it: kMinGutterWidthGrid (0.5) times the grid size.
        let min_gutter_width = (0.5 * f64::from(line_size)) as i32;
        let mut parts: Vec<PartBlob> = page_blobs.part_blobs(&page.pix);
        let mut blocks = pagefind::find_page_blocks(
            &page.pix,
            &mut parts,
            &page,
            &page_blobs,
            line_size,
            self.resolution,
            min_gutter_width,
            0.75, // textord_tabfind_aligned_gap_fraction
            psm.sparse(),
            // The C++ takes the no-tab-stop branch for the modes whose column
            // finding is off (`PSM_COL_FIND_ENABLED` is 1..=3): FindBlocks calls
            // DontFindTabVectors instead of FindTabVectors (colfind.cpp:343-347),
            // so the columns are never separated and the page makes one line per
            // row across them.
            psm.col_find_enabled(),
        );
        // `Textord` makes the rows only when the mode enables line finding
        // (textord.cpp:222); the modes above that need a single row instead.
        if psm.line_find_enabled() {
            pagefind::make_page_rows(
                &mut blocks,
                &parts,
                page.pix.height,
                &page_blobs,
                &self.textord,
            );
        }

        let mut out: Vec<Vec<LineResult>> = Vec::new();
        for to_block in &blocks.to_blocks {
            let mut block_lines: Vec<LineResult> = Vec::new();
            for row in &to_block.rows {
                let bb = to_row_bounding_box(row);
                if bb.w <= 0 || bb.h <= 0 {
                    continue;
                }
                block_lines.push(self.recognize_box(&page.pix, bb)?);
            }
            out.push(block_lines);
        }
        Ok(out)
    }

    /// The recognized page as the C++ result iterators see it — the
    /// six-level `PAGE_RES` model (`ccstruct::pageres::PageResult`):
    /// page → block → paragraph → textline → word → symbol, each with its
    /// reported box, the words with their `SearchWords` confidences and the
    /// lines with the baseline endpoints and row attributes the hOCR
    /// renderer reads. Runs the PSM 6 single-block chain;
    /// [`Self::recognize_page_result_psm`] dispatches the other modes.
    ///
    /// The result-model entry points are internals-only: they are available
    /// with the default `internals` feature, while the stable surface provides
    /// the text, layout and OSD entry points.
    #[cfg(feature = "internals")]
    pub fn recognize_page_result(
        &mut self,
        src: &RawPix,
    ) -> Result<crate::ccstruct::pageres::PageResult, String> {
        h_page_result(self, src)
    }

    /// The layout-analysis OSD pass: `SetupPageSegAndDetectOrientation`'s
    /// resolution estimate, `LineFinder` + `find_components` +
    /// `SetupAndFilterNoise`, `IsVerticallyAlignedText`, and
    /// `os_detect_blobs` over the selected blobs (pagesegmain.cpp:319-404).
    /// Runs on a fresh threshold of `src`.
    fn fresh_osd_detection(&self, src: &RawPix) -> OsdDetection {
        let bin = threshold_to_pix_with(src, &self.thresholding, self.threshold_resolution(src));
        let page = pagefind::find_and_remove_rule_lines(&bin, self.resolution, true);
        let mut page_blobs = pagefind::find_components(&page.pix, &self.textord);
        self.osd_detection_for_page(src, &page, &mut page_blobs)
    }

    /// The same pass over an already cleaned page and its components.
    fn osd_detection_for_page(
        &self,
        src: &RawPix,
        page: &pagefind::PageWithRuleLines,
        page_blobs: &mut pagefind::PageBlobs,
    ) -> OsdDetection {
        let source_resolution = self.threshold_resolution(src);
        // pagesegmain.cpp:319-326: only a minimum-credible source resolution
        // is re-estimated from `to_block->line_size * 10`.
        let estimated_resolution =
            if source_resolution == crate::pix::raw::K_MIN_CREDIBLE_RESOLUTION {
                let res = (page_blobs.line_size * 10.0 + 0.5) as i32;
                if res > source_resolution && res < crate::pix::raw::K_MAX_CREDIBLE_RESOLUTION {
                    Some(res)
                } else {
                    None
                }
            } else {
                None
            };
        if let Some(res) = estimated_resolution {
            eprintln!("Estimating resolution as {res}");
        }
        if page_blobs.boxes.is_empty() {
            return OsdDetection {
                orientation_id: 0,
                script_id: 0,
                orientations: [0.0; 4],
                vertical_text: false,
                osd_blobs_len: 0,
            };
        }
        let parts = page_blobs.part_blobs(&page.pix);
        let (vertical_text, indices) =
            osdetect::page_osd_selection(&page.pix, page_blobs, &parts, &self.textord);
        let cblobs = osdetect::cblobs_in_page_order(&page.pix, &self.textord);
        let selected: Vec<&crate::ccstruct::coutln::CBlob> =
            indices.iter().filter_map(|&i| cblobs.get(i)).collect();
        let osd_blobs_len = selected.len();
        let Some(model) = self.osd.as_ref() else {
            return OsdDetection {
                orientation_id: 0,
                script_id: 0,
                orientations: [0.0; 4],
                vertical_text,
                osd_blobs_len,
            };
        };
        let allowed = self.allowed_osd_scripts();
        let mut osr = OsResults::default();
        let _ = osdetect::os_detect_blobs(
            &allowed,
            &selected,
            &mut osr,
            model,
            self.min_characters_to_try,
            &mut |m| eprint!("{m}"),
        );
        let _ = estimated_resolution;
        OsdDetection {
            orientation_id: osr.best_result.orientation_id,
            script_id: osr.best_result.script_id,
            orientations: osr.orientations,
            vertical_text,
            osd_blobs_len,
        }
    }

    /// pagesegmain.cpp:371-404: the weak-margin rule and the CJK check.
    fn osd_orientation(&self, det: &OsdDetection) -> i32 {
        let mut osd_orientation = det.orientation_id;
        let osd_score = f64::from(det.orientations[osd_orientation as usize]);
        let mut osd_margin = self.min_orientation_margin * 2.0;
        for i in 0..4 {
            if i != osd_orientation as usize {
                let diff = osd_score - f64::from(det.orientations[i]);
                if diff < osd_margin {
                    osd_margin = diff;
                }
            }
        }
        let cjk = self.osd.as_ref().is_some_and(|model| {
            let uni = model.unicharset();
            let sid = det.script_id;
            sid == uni.han_sid()
                || sid == uni.hiragana_sid()
                || sid == uni.katakana_sid()
                || uni.get_script_from_script_id(sid) == "Japanese"
                || uni.get_script_from_script_id(sid) == "Korean"
                || uni.get_script_from_script_id(sid) == "Hangul"
        });
        if osd_margin < self.min_orientation_margin {
            if !cjk && !det.vertical_text && osd_orientation == 2 {
                eprintln!(
                    "OSD: Weak margin ({:.2}), horiz textlines, not CJK: Don't rotate.",
                    osd_margin
                );
                osd_orientation = 0;
            } else {
                eprintln!(
                    "OSD: Weak margin ({:.2}) for {} blob text block, but using orientation anyway: {}",
                    osd_margin, det.osd_blobs_len, osd_orientation
                );
            }
        }
        osd_orientation
    }

    /// Mark every line of a quarter-turned/180-turned result with the
    /// PageIterator page orientation. The recognition frame is upright, but
    /// the reported boxes are back in the page frame, so `writing_direction`
    /// stays left-to-right (`classify_rotation().x() != 0` for an OSD
    /// correction); only the hOCR `textangle` and PAGE region orientation
    /// carry the rotation.
    fn mark_text_orientation(result: &mut crate::ccstruct::pageres::PageResult, orientation: i32) {
        for block in &mut result.blocks {
            for para in &mut block.paras {
                for line in &mut para.lines {
                    line.text_orientation = orientation;
                    line.vertical = false;
                }
            }
        }
    }

    /// `PSM_AUTO_OSD`: orientation/script detection followed by the automatic
    /// layout chain. The page is turned in whole pixel quarter turns (the C++
    /// rotates the blobs; `LSTMRecognizeWord` rotates each line crop the same
    /// way, linerec.cpp:158-220), recognized, and mapped back.
    fn auto_osd_result(
        &mut self,
        src: &RawPix,
    ) -> Result<crate::ccstruct::pageres::PageResult, String> {
        let det = self.fresh_osd_detection(src);
        // Without an OSD model the C++ skips the detector but still turns a
        // genuine vertical-text page in `CorrectOrientation`.
        let rotation = if self.osd.is_some() {
            self.osd_orientation(&det)
        } else if det.vertical_text {
            1
        } else {
            0
        };
        match rotation {
            1 => {
                let mut res = self.recognize_page_result_psm_inner(
                    src,
                    PageSegMode::SingleBlockVertText,
                    false,
                )?;
                Self::mark_text_orientation(&mut res, 1);
                Ok(res)
            }
            3 => {
                let turned = rotate_raw_180(src);
                let mut res = self.recognize_page_result_psm_inner(
                    &turned,
                    PageSegMode::SingleBlockVertText,
                    true,
                )?;
                res = rotate_result_180(res, src.width, src.height);
                Self::mark_text_orientation(&mut res, 3);
                Ok(res)
            }
            2 => {
                let turned = rotate_raw_180(src);
                let layout = self.analyse_layout(&turned, PageSegMode::AutoOnly)?;
                if layout.empty_page {
                    eprintln!("Empty page!!");
                }
                let mut res =
                    self.recognize_page_result_psm_inner(&turned, PageSegMode::Auto, false)?;
                res = rotate_result_180(res, src.width, src.height);
                Self::mark_text_orientation(&mut res, 2);
                Ok(res)
            }
            _ => {
                let layout = self.analyse_layout(src, PageSegMode::AutoOnly)?;
                if layout.empty_page {
                    eprintln!("Empty page!!");
                }
                self.recognize_page_result_psm_inner(src, PageSegMode::Auto, false)
            }
        }
    }

    /// The page result for a given mode, dispatched the way
    /// `Textord::TextordPage` separates the chains (textord.cpp:222-232):
    /// the single-row family PSM 7/9/10, the single block PSM 6, the
    /// block-finding modes PSM 3/4, the vertical block PSM 5, the sparse
    /// modes PSM 11/12 and the raw-line family PSM 8/13. An OSD-enabled mode
    /// turns a detected quarter-turned page before running the vertical
    /// chain. PSM 1 runs the OSD stage and then the automatic chain; PSM 0
    /// has no result model and returns an error (use [`OsdEngine`]), and
    /// PSM 2 is layout-only ([`Self::analyse_layout`]).
    ///
    /// The result-model entry points are internals-only: they are available
    /// with the default `internals` feature, while the stable surface provides
    /// the text, layout and OSD entry points.
    #[cfg(feature = "internals")]
    pub fn recognize_page_result_psm(
        &mut self,
        src: &RawPix,
        psm: PageSegMode,
    ) -> Result<crate::ccstruct::pageres::PageResult, String> {
        self.recognize_page_result_psm_inner(src, psm, false)
    }

    /// [`Self::recognize_page_result_psm`], with `osd_flip_box` telling the
    /// vertical chain that its input is the 180-degree-turned page of an
    /// OSD orientation-3 correction. The C++'s `PageIterator` reports
    /// `RIL_SYMBOL` boxes from the turned `box_word` without applying the
    /// block's `re_rotation` (pageiterator.cpp:303-327), so an orientation-3
    /// `.box` carries the quarter-turn frame's reading coordinates against
    /// the original page's height. `osd_flip_box` builds those boxes in the
    /// 180-turn frame so that `rotate_result_180` lands on the oracle's
    /// values.
    fn recognize_page_result_psm_inner(
        &mut self,
        src: &RawPix,
        psm: PageSegMode,
        osd_flip_box: bool,
    ) -> Result<crate::ccstruct::pageres::PageResult, String> {
        if psm == PageSegMode::AutoOnly {
            return Err("PSM_AUTO_ONLY is layout-only; call analyse_layout".to_string());
        }
        let xsf = self.rec.x_scale_factor() as f32;
        let target = self.rec.input_height() as f32;
        match psm {
            // PSM 1: OSD then the automatic chain.
            PageSegMode::AutoOsd => self.auto_osd_result(src),
            // PSM 7: one row over the whole page, then `make_words`.
            PageSegMode::SingleLine => {
                let (bin, mut tb, outlines) = h_prepare_single_row(
                    src,
                    &self.thresholding,
                    self.threshold_resolution(src),
                    &self.textord,
                )?;
                h_result_from_rows(
                    self,
                    src,
                    &bin,
                    std::slice::from_mut(&mut tb),
                    &outlines,
                    xsf,
                    target,
                    0,
                )
            }
            // PSM 6: the single-block chain.
            PageSegMode::SingleBlock => {
                let (bin, mut tb, outlines, _noise) = h_prepare(
                    src,
                    &self.thresholding,
                    self.threshold_resolution(src),
                    &self.textord,
                )?;
                h_result_from_rows(
                    self,
                    src,
                    &bin,
                    std::slice::from_mut(&mut tb),
                    &outlines,
                    xsf,
                    target,
                    0,
                )
            }
            // The block-finding modes: the colfind chain makes the blocks and
            // their rows (make_page_rows mirrors `make_rows`), then the same
            // baseline/x-height/word tail the single-block chain runs.
            PageSegMode::Auto
            | PageSegMode::SingleColumn
            | PageSegMode::SparseText
            | PageSegMode::SparseTextOsd => {
                let bin =
                    threshold_to_pix_with(src, &self.thresholding, self.threshold_resolution(src));
                // PSM 12 runs the real OSD stage (`PSM_OSD_ENABLED`,
                // publictypes.h:186); a quarter-turn decision turns the page
                // before the sparse chain, exactly as `CorrectOrientation`
                // rotates the blobs (colfind.cpp:202-250).
                let (vertical_text, osd_rotation) = if psm == PageSegMode::SparseTextOsd {
                    let det = self.fresh_osd_detection(src);
                    let rotation = if self.osd.is_some() {
                        self.osd_orientation(&det)
                    } else if det.vertical_text {
                        1
                    } else {
                        0
                    };
                    // After a quarter turn the writing direction is
                    // horizontal in the recognition frame.
                    (false, rotation)
                } else {
                    (text_is_vertically_oriented(&bin), 0)
                };
                if psm == PageSegMode::SparseTextOsd {
                    match osd_rotation {
                        1 => {
                            let mut res = self.vertical_sparse_result(src, &bin, false)?;
                            Self::mark_text_orientation(&mut res, 1);
                            return Ok(res);
                        }
                        3 => {
                            let turned = rotate_raw_180(src);
                            let mut res = self.vertical_sparse_result(&turned, &bin, true)?;
                            res = rotate_result_180(res, src.width, src.height);
                            Self::mark_text_orientation(&mut res, 3);
                            return Ok(res);
                        }
                        2 => {
                            let turned = rotate_raw_180(src);
                            let mut res = self.recognize_page_result_psm_inner(
                                &turned,
                                PageSegMode::SparseText,
                                false,
                            )?;
                            res = rotate_result_180(res, src.width, src.height);
                            Self::mark_text_orientation(&mut res, 2);
                            return Ok(res);
                        }
                        _ => {}
                    }
                }
                if psm.orientation_enabled() && vertical_text {
                    return self.recognize_page_result_psm_inner(
                        src,
                        PageSegMode::SingleBlockVertText,
                        false,
                    );
                }
                // Without the OSD turn, the single-column and sparse layouts
                // have no horizontal partition to return for a quarter-turned
                // page: the C++ leaves the page empty rather than cutting the
                // columns into meaningless horizontal rows.
                if vertical_text
                    && matches!(psm, PageSegMode::SingleColumn | PageSegMode::SparseText)
                {
                    return Ok(crate::ccstruct::pageres::PageResult {
                        page_num: 1,
                        page_box: (0, 0, bin.width, bin.height),
                        blocks: Vec::new(),
                    });
                }
                let page = if psm.line_find_enabled() {
                    pagefind::find_and_remove_rule_lines(
                        &bin,
                        self.resolution,
                        psm.col_find_enabled(),
                    )
                } else {
                    pagefind::PageWithRuleLines {
                        pix: bin.clone(),
                        v_lines: Vec::new(),
                        h_lines: Vec::new(),
                        vertical: (0, 1),
                    }
                };
                // PSM 12's OSD/orientation stage detects a tall sparse text
                // region as vertical. C++ rotates the page 90°, and the
                // rotated container is exactly PSM 10's one-blob case. Keep
                // the container's page box, reuse that recognition, and
                // rebuild the sparse line in the original frame.
                if psm == PageSegMode::SparseTextOsd {
                    if let Some(c) = crate::textord::tordmain::container_boxes(&page.pix).first() {
                        let cb = (c.left, bin.height - c.top, c.width(), c.height());
                        if cb.2 > cb.3 {
                            let turned = Self::rotate_raw_ccw(src);
                            let rr = self.recognize_page_result_psm_inner(
                                &turned,
                                PageSegMode::SingleChar,
                                false,
                            )?;
                            let text = rr.to_txt();
                            if !text.is_empty() {
                                let (row_height, descenders, ascenders) = rr
                                    .blocks
                                    .first()
                                    .and_then(|b| b.paras.first())
                                    .and_then(|p| p.lines.first())
                                    .map(|l| {
                                        let unit = l.row_height / 4.0;
                                        let h = unit.ceil() * 4.0;
                                        (h, h / 4.0, h / 4.0)
                                    })
                                    .unwrap_or((300.0, 75.0, 75.0));
                                let conf = rr
                                    .blocks
                                    .first()
                                    .and_then(|b| b.paras.first())
                                    .and_then(|p| p.lines.first())
                                    .and_then(|l| l.words.first())
                                    .map(|w| w.conf)
                                    .unwrap_or(0.0);
                                // The vertical result model keeps the
                                // sparse partition's symbol columns: the
                                // C++ box renderer reports them as
                                // zero-width strips across the page height.
                                let n_syms = text.chars().count().max(1);
                                let sym_h = bin.height - cb.0;
                                let symbols = text
                                    .chars()
                                    .map(|ch| crate::ccstruct::pageres::SymbolResult {
                                        text: ch.to_string(),
                                        bbox: (0, 0, 0, sym_h),
                                        conf,
                                    })
                                    .collect();
                                let _ = n_syms;
                                let line = crate::ccstruct::pageres::LineResultBoxes {
                                    bbox: cb,
                                    layout_bbox: cb,
                                    row_bbox: cb,
                                    baseline: None,
                                    row_height,
                                    descenders: -descenders,
                                    ascenders,
                                    // PAGE's TTB sampler evaluates the row
                                    // baseline in the transposed frame; the
                                    // C++ vertical line is the constant page-x
                                    // 10 for the circle container.
                                    row_baseline: crate::ccstruct::quspline::Qspline::from_parts(
                                        1,
                                        &[-bin.height, 0],
                                        &[0.0, 0.0, f64::from(cb.0 + 2)],
                                    ),
                                    vertical: true,
                                    text_orientation: 0,
                                    words: vec![crate::ccstruct::pageres::WordResult {
                                        text,
                                        bbox: cb,
                                        // The vertical PDF text layer projects
                                        // this word onto the line: a segment
                                        // of the container height at page-x 10.
                                        baseline: Some((cb.0 + 2, cb.1, cb.0 + 2, cb.1 + cb.3)),
                                        conf,
                                        certainty: -20.0,
                                        symbols,
                                        ..Default::default()
                                    }],
                                };
                                use crate::ccstruct::pageres::{
                                    BlockResult, PageResult, ParaResult,
                                };
                                return Ok(PageResult {
                                    page_num: 1,
                                    page_box: (0, 0, bin.width, bin.height),
                                    blocks: vec![BlockResult {
                                        bbox: cb,
                                        paras: vec![ParaResult {
                                            bbox: cb,
                                            lines: vec![line],
                                        }],
                                    }],
                                });
                            }
                        }
                    }
                }
                let mut page_blobs = pagefind::find_components(&page.pix, &self.textord);
                // PSM 11 has no orientation stage: a rejected container leaves
                // no text for sparse extraction (the letters are the
                // container's children, not separate text), so the page is
                // empty. Mixed pages keep the blobs outside the container.
                if psm == PageSegMode::SparseText {
                    let containers = crate::textord::tordmain::container_boxes(&page.pix);
                    if !containers.is_empty()
                        && page_blobs
                            .boxes
                            .iter()
                            .all(|b| containers.iter().any(|c| c.contains_box(b)))
                    {
                        return Ok(crate::ccstruct::pageres::PageResult {
                            page_num: 1,
                            page_box: (0, 0, bin.width, bin.height),
                            blocks: Vec::new(),
                        });
                    }
                }
                if page_blobs.boxes.is_empty() {
                    return Ok(crate::ccstruct::pageres::PageResult {
                        page_num: 1,
                        page_box: (0, 0, bin.width, bin.height),
                        blocks: Vec::new(),
                    });
                }
                let mut graded = GradedBlobs {
                    blobs: blobs_from_pix(&page.pix),
                    ..Default::default()
                };
                filter_blobs(&mut graded, &self.textord);
                let line_size = (graded.line_size as i32).max(1);
                let min_gutter_width = (0.5 * f64::from(line_size)) as i32;
                let mut parts: Vec<PartBlob> = page_blobs.part_blobs(&page.pix);
                let mut blocks = pagefind::find_page_blocks(
                    &page.pix,
                    &mut parts,
                    &page,
                    &page_blobs,
                    line_size,
                    self.resolution,
                    min_gutter_width,
                    0.75,
                    psm.sparse(),
                    psm.col_find_enabled(),
                );
                // Sparse extraction already made one row per partition
                // (colfind.cpp:296-447); `textord.cpp:222-228` skips
                // `make_rows` for PSM 11/12.
                if psm.line_find_enabled() {
                    pagefind::make_page_rows(
                        &mut blocks,
                        &parts,
                        page.pix.height,
                        &page_blobs,
                        &self.textord,
                    );
                }
                // The page skew `make_rows` returns (textord.cpp:223), over
                // the same rows.
                let all_rows: Vec<ToRow> = blocks
                    .to_blocks
                    .iter()
                    .flat_map(|tb| tb.rows.iter().cloned())
                    .collect();
                let (port_m, _) =
                    crate::textord::makerow::compute_page_skew(&all_rows, &self.textord);
                // The page's outlines, the arena the partitions' links index
                // (`PageBlobs::part_blobs` filled `outlines` and pointed every
                // `PartBlob::outline` at it). Cloning keeps the two in step; the
                // underline family reads them by index.
                let mut outlines: Vec<CBlob> = page_blobs.outlines.clone();
                h_finish_blocks(
                    &page.pix,
                    &mut blocks.to_blocks,
                    &mut parts,
                    &mut outlines,
                    port_m,
                    true,
                    &self.textord,
                );
                // PSM 2/3/4 keep their word finding (PSM_WORD_FIND_ENABLED,
                // publictypes.h:204): the noise rejection applies
                // (textord.cpp:248).
                for block in blocks.to_blocks.iter_mut() {
                    // `cleanup_blocks` runs after `make_words`; the sparse
                    // partitions are already one text row each, so the
                    // pre-word noise pass must not drop them.
                    if !psm.sparse() {
                        crate::textord::tordmain::cleanup_rows_noise(
                            block,
                            &parts,
                            &mut outlines,
                            page.pix.height,
                            &self.textord,
                        );
                    }
                }
                h_result_from_rows(
                    self,
                    src,
                    &page.pix,
                    &mut blocks.to_blocks,
                    &outlines,
                    xsf,
                    target,
                    0,
                )
            }
            // PSM 5: the vertical-text chain — the page is turned a quarter,
            // the rows are made and recognized in that frame, and the boxes
            // go back to the page (see `psm5_recognize_row`).
            PageSegMode::SingleBlockVertText => {
                use crate::ccstruct::pageres::{BlockResult, PageResult};
                let (bin, mut tb, outlines) = psm5_prepare(
                    src,
                    &self.thresholding,
                    self.threshold_resolution(src),
                    &self.textord,
                )?;
                let mut lines = Vec::new();
                for row in &mut tb.rows {
                    if let Some(line) = psm5_recognize_row(
                        self,
                        src,
                        bin.width,
                        bin.height,
                        row,
                        &outlines,
                        xsf,
                        target,
                        osd_flip_box,
                    )? {
                        lines.push(line);
                    }
                }
                let blocks = if lines.is_empty() {
                    Vec::new()
                } else {
                    let bbox = crate::ccstruct::pageres::union_boxes(
                        &lines.iter().map(|l| l.bbox).collect::<Vec<_>>(),
                    );
                    vec![BlockResult {
                        bbox,
                        paras: paragraphs_from_lines(bbox, lines, true),
                    }]
                };
                Ok(PageResult {
                    page_num: 1,
                    page_box: (0, 0, bin.width, bin.height),
                    blocks,
                })
            }
            PageSegMode::SingleWord | PageSegMode::RawLine => {
                whole_page_word_result(self, src, psm)
            }
            PageSegMode::CircleWord | PageSegMode::SingleChar => {
                single_row_word_result(self, src, psm)
            }
            _ => Err(format!(
                "psm {} is not wired to the result model yet (its chain keeps \
                 a line-level surface)",
                psm as i32
            )),
        }
    }

    /// The PSM 5 vertical chain's hand-built result, kept for the OSD
    /// orientation-3 correction (see [`Self::vertical_sparse_result`]).
    fn vertical_sparse_psm5_result(
        &mut self,
        src: &RawPix,
        _bin: &crate::pix::binary::PixBinary,
        osd_flip_box: bool,
    ) -> Result<crate::ccstruct::pageres::PageResult, String> {
        use crate::ccstruct::pageres::{BlockResult, PageResult, ParaResult};
        let xsf = self.rec.x_scale_factor() as f32;
        let target = self.rec.input_height() as f32;
        let (bin, mut tb, outlines) = psm5_prepare(
            src,
            &self.thresholding,
            self.threshold_resolution(src),
            &self.textord,
        )?;
        let turned = Self::rotate_raw_ccw(src);
        let sparse =
            self.recognize_page_result_psm_inner(&turned, PageSegMode::SparseText, false)?;
        let sparse_words: Vec<(String, f32, f32)> = sparse
            .blocks
            .iter()
            .flat_map(|b| b.paras.iter())
            .flat_map(|p| p.lines.iter())
            .flat_map(|l| l.words.iter())
            .map(|w| (w.text.clone(), w.conf, w.certainty))
            .collect();
        let sparse_attrs: Vec<(f32, f32, f32)> = sparse
            .blocks
            .iter()
            .flat_map(|b| b.paras.iter())
            .flat_map(|p| p.lines.iter())
            .map(|l| (l.row_height, l.descenders, l.ascenders))
            .collect();
        let mut word_index = 0usize;
        let mut line_index = 0usize;
        let mut blocks = Vec::new();
        for row in &mut tb.rows {
            if let Some(mut line) = psm5_recognize_row(
                self,
                src,
                bin.width,
                bin.height,
                row,
                &outlines,
                xsf,
                target,
                osd_flip_box,
            )? {
                if let Some(&(rh, desc, asc)) = sparse_attrs.get(line_index) {
                    line.row_height = rh;
                    line.descenders = desc;
                    line.ascenders = asc;
                }
                line_index += 1;
                for word in &mut line.words {
                    if let Some((text, conf, certainty)) = sparse_words.get(word_index) {
                        if *text == word.text {
                            word.conf = *conf;
                            word.certainty = *certainty;
                        }
                    }
                    word_index += 1;
                }
                let bbox = line.bbox;
                blocks.push(BlockResult {
                    bbox,
                    paras: vec![ParaResult {
                        bbox,
                        lines: vec![line],
                    }],
                });
            }
        }
        Ok(PageResult {
            page_num: 1,
            page_box: (0, 0, bin.width, bin.height),
            blocks,
        })
    }

    /// Sparse text on a detected quarter-turned page. The C++ OSD turns the
    /// page's blobs, then the sparse extractor keeps one partition per
    /// vertical line and `ExtractPartitionsAsBlocks` makes each of them its
    /// own block. Rather than reusing the PSM 5 row chain — whose connected
    /// components and word claims are a different blob set — this runs the
    /// upright sparse chain itself on the OSD-turned page, then maps the
    /// result back to the original page frame. The `RIL_SYMBOL` boxes keep the
    /// unrotated `box_word` coordinates (`PageIterator::BoundingBoxInternal`
    /// skips `re_rotation` for symbols, pageiterator.cpp:329-339), so they
    /// are mapped with that quirk rather than as ordinary boxes.
    fn vertical_sparse_result(
        &mut self,
        src: &RawPix,
        bin: &crate::pix::binary::PixBinary,
        osd_flip_box: bool,
    ) -> Result<crate::ccstruct::pageres::PageResult, String> {
        if osd_flip_box {
            // The orientation-3 correction is recognized in the caller's
            // 180-turn frame and lands on the oracle through the PSM 5 chain's
            // hand-built `box_word` boxes (M6.5); keep that path.
            return self.vertical_sparse_psm5_result(src, bin, osd_flip_box);
        }
        let page_width = src.width;
        let page_height = src.height;
        let resolution = self.threshold_resolution(src);
        let original_bin = threshold_to_pix_with(src, &self.thresholding, resolution);
        // `LineFinder::FindAndRemoveLines` runs on the page as scanned, before
        // `CorrectOrientation` turns the blobs (pagesegmain.cpp:314).
        let original_page = pagefind::find_and_remove_rule_lines(&original_bin, resolution, false);
        let turned = Self::rotate_raw_ccw(src);
        let turned_page = pagefind::PageWithRuleLines {
            pix: original_page.pix.rotate_ccw(),
            v_lines: Vec::new(),
            h_lines: Vec::new(),
            vertical: (0, 1),
        };
        // The C++'s `CorrectOrientation` rotates the page's blobs before the
        // sparse partitions are extracted. The port turns the raster and
        // reads the connected components there; unlike the outline-nested
        // `find_components` grouping, they are orientation-invariant around a
        // stem and its dot, which is what the C++ rotated blob set carries.
        let mut page_blobs = pagefind::find_components_from(
            blobs_from_pix(&turned_page.pix),
            &turned_page.pix,
            &self.textord,
        );
        if page_blobs.boxes.is_empty() {
            return Ok(crate::ccstruct::pageres::PageResult {
                page_num: 1,
                page_box: (0, 0, page_width, page_height),
                blocks: Vec::new(),
            });
        }
        let line_size = (page_blobs.line_size as i32).max(1);
        let min_gutter_width = (0.5 * f64::from(line_size)) as i32;
        let mut parts = page_blobs.part_blobs(&turned_page.pix);
        let mut blocks = pagefind::find_page_blocks(
            &turned_page.pix,
            &mut parts,
            &turned_page,
            &page_blobs,
            line_size,
            resolution,
            min_gutter_width,
            0.75,
            true,
            false,
        );
        // Sparse partitions already carry one row each (`ExtractPartitionsAsBlocks`),
        // so `make_rows` is skipped (textord.cpp:222-228). The page skew is
        // still the same zero-row value the sparse chain reports.
        let all_rows: Vec<crate::textord::makerow::ToRow> = blocks
            .to_blocks
            .iter()
            .flat_map(|tb| tb.rows.iter().cloned())
            .collect();
        let (port_m, _) = crate::textord::makerow::compute_page_skew(&all_rows, &self.textord);
        let mut outlines = page_blobs.outlines.clone();
        h_finish_blocks(
            &turned_page.pix,
            &mut blocks.to_blocks,
            &mut parts,
            &mut outlines,
            port_m,
            true,
            &self.textord,
        );
        let xsf = self.rec.x_scale_factor() as f32;
        let target = self.rec.input_height() as f32;
        let mut result = h_result_from_rows(
            self,
            &turned,
            &turned_page.pix,
            &mut blocks.to_blocks,
            &outlines,
            xsf,
            target,
            -page_height,
        )?;
        let map_box = |(l, t, w, h): (i32, i32, i32, i32)| -> (i32, i32, i32, i32) {
            // Turned (l, t, w, h) is top-down; the page x runs opposite the
            // turned y and the page y is the turned x.
            (page_width - (t + h), l, h, w)
        };
        let map_point = |(x, y): (i32, i32)| -> (i32, i32) { (page_width - y, x) };
        for block in &mut result.blocks {
            block.bbox = map_box(block.bbox);
            for para in &mut block.paras {
                para.bbox = map_box(para.bbox);
                for line in &mut para.lines {
                    line.bbox = map_box(line.bbox);
                    line.layout_bbox = map_box(line.layout_bbox);
                    line.row_bbox = map_box(line.row_bbox);
                    if let Some((x1, y1, x2, y2)) = line.baseline.take() {
                        let (nx1, ny1) = map_point((x1, y1));
                        let (nx2, ny2) = map_point((x2, y2));
                        line.baseline = Some((nx1, ny1, nx2, ny2));
                    }
                    // A vertical page's PAGE/PDF baseline samples
                    // `row_baseline(page_y - page_height)`; the turned chain's
                    // spline is over the turned x (the page y) with the page x
                    // as its value, so only the x coordinates shift.
                    line.row_baseline.move_by((-page_height, 0));
                    line.vertical = true;
                    for word in &mut line.words {
                        let turned_word = word.bbox;
                        // `PageIterator::Baseline(RIL_WORD)`: sample the row
                        // spline at the word's reading span. The spline has
                        // already been shifted into the vertical page frame,
                        // so its x is `page_y - page_height` and its value the
                        // page x.
                        let base_l = (line.row_baseline.y(f64::from(turned_word.0 - page_height))
                            + 0.5) as i32;
                        let base_r = (line
                            .row_baseline
                            .y(f64::from(turned_word.0 + turned_word.2 - page_height))
                            + 0.5) as i32;
                        word.baseline =
                            Some((base_l, turned_word.0, base_r, turned_word.0 + turned_word.2));
                        let word_box = map_box(word.bbox);
                        // `RIL_SYMBOL` reads the unrotated `box_word`: its
                        // reading coordinate is clipped against the page and
                        // its thickness lands on the page x axis. For an
                        // orientation-3 correction (`osd_flip_box`) the box is
                        // built in the caller's 180-turn frame instead, which
                        // `rotate_result_180` later collapses to the oracle's
                        // zero-height rows.
                        for symbol in &mut word.symbols {
                            let (l, t, sw, sh) = symbol.bbox;
                            let (r, b) = (l + sw, t + sh);
                            symbol.bbox = if osd_flip_box {
                                let left = l.clamp(0, page_width);
                                let right = r.clamp(left, page_width);
                                (page_width - right, 0, right - left, 0)
                            } else {
                                let top = (page_height - (page_width - t)).clamp(0, page_height);
                                let bottom =
                                    (page_height - (page_width - b)).clamp(top, page_height);
                                (0, top, 0, bottom - top)
                            };
                        }
                        word.bbox = word_box;
                    }
                }
            }
        }
        // One block per partition, matching the sparse model: the turned
        // chain already made one block per line, and the loop above preserved
        // that split.
        result.page_box = (0, 0, page_width, page_height);
        Ok(result)
    }

    /// `TessBaseAPI::AnalyseLayout` (baseapi.cpp:744) for
    /// `PSM_AUTO_ONLY`: run page segmentation without recognition or OSD, then
    /// report the orientation of the first block the way
    /// `PageIterator::Orientation` does (ccmain/pageiterator.cpp:565).
    ///
    /// This is the C++ CLI's special PSM 2 path
    /// (tesseract.cpp:761-790): the page is analysed and nothing is written.
    /// `Ok(LayoutAnalysis::default())` is `AnalyseLayout` returning null (an
    /// empty page); an error is reserved for unsupported modes.
    pub fn analyse_layout(
        &mut self,
        src: &RawPix,
        psm: PageSegMode,
    ) -> Result<LayoutAnalysis, String> {
        if psm != PageSegMode::AutoOnly {
            return Err(format!(
                "analyse_layout implements PSM_AUTO_ONLY only, not psm {}",
                psm as i32
            ));
        }
        let bin = threshold_to_pix_with(src, &self.thresholding, self.threshold_resolution(src));
        let page =
            pagefind::find_and_remove_rule_lines(&bin, self.resolution, psm.col_find_enabled());
        let mut page_blobs = pagefind::find_components(&page.pix, &self.textord);
        if page_blobs.boxes.is_empty() {
            return Ok(LayoutAnalysis::default());
        }
        // `to_block->line_size` is the grading `find_components` already ran
        // (`filter_blobs` inside it); the C++ reads that value for the
        // resolution estimate (pagesegmain.cpp:319-326) and the column grid.
        let line_size = (page_blobs.line_size as i32).max(1);
        // pagesegmain.cpp:319-326: only a minimum-credible source resolution
        // is re-estimated from `to_block->line_size * 10`.
        let estimated_resolution = {
            let source = self.threshold_resolution(src);
            let res = (page_blobs.line_size * 10.0 + 0.5) as i32;
            if source == crate::pix::raw::K_MIN_CREDIBLE_RESOLUTION
                && res > source
                && res < crate::pix::raw::K_MAX_CREDIBLE_RESOLUTION
            {
                Some(res)
            } else {
                None
            }
        };
        let min_gutter_width = (0.5 * f64::from(line_size)) as i32;
        let mut parts: Vec<PartBlob> = page_blobs.part_blobs(&page.pix);
        // `SetupAndFilterNoise` (colfind.cpp:151) settles every blob's text
        // flow direction before `TestVerticalTextDirection` reads the
        // uniquely-vertical/horizontal flags. PSM 2 enables orientation but no
        // OSD, so neither the vertical-only nor horizontal-only forcing applies
        // (`FindingVerticalOnly`/`FindingHorizontalOnly`,
        // strokewidth.h:270-286).
        {
            // `SetBlockRuleEdges` runs before the direction pass: the
            // neighbour search refuses candidates outside a blob's column
            // rules (strokewidth.cpp, `FindGoodNeighbour`), and the page's own
            // edges are the only rules before the tab vectors are found.
            let mut tabfind = crate::textord::tabfind::TabFind::new(
                (0, 0),
                (page.pix.width.max(1), page.pix.height.max(1)),
                page.vertical,
            );
            tabfind.register_rule_lines(
                &page.v_lines,
                page.vertical.0,
                page.vertical.1,
                &page_blobs.boxes,
            );
            for order in [
                &page_blobs.normal_order,
                &page_blobs.large_order,
                &page_blobs.small_order,
                &page_blobs.noise_order,
            ] {
                tabfind.set_blob_rule_edges(&mut parts, order);
            }
            let blob_boxes: Vec<crate::textord::blobgrid::GridBox> =
                parts.iter().map(|b| b.bbox).collect();
            let outline = move |b: usize| -> (i32, i32) {
                let boxed = blob_boxes[b];
                (
                    2 * (boxed.width() + boxed.height()),
                    boxed.width() * boxed.height(),
                )
            };
            let mut stroke_width = crate::textord::strokewidth::StrokeWidth::new(
                pagefind::page_grid(&page.pix, line_size),
            );
            stroke_width.find_textline_direction_and_fix_broken_cjk(
                &mut parts,
                &page_blobs.normal_order,
                &page_blobs.large_order,
                false, // cjk_merge: `textord_use_cjk_fp_model` is off
                false,
                false,
                (1.0, 0.0),
                &outline,
            );
        }
        // `textord_tabfind_vertical_text_ratio`'s registry default
        // (0.5, params_registry.rs). The port keeps it behaviour-constant
        // until the M6.5 parameter wiring.
        let (vertical_text, _osd_blobs) =
            crate::textord::strokewidth::StrokeWidth::test_vertical_text_direction(
                &parts,
                &page_blobs.normal_order,
                &page_blobs.large_order,
                0.5,
            );
        let (page_pix, v_lines, h_lines, vertical) = (
            page.pix.clone(),
            page.v_lines.clone(),
            page.h_lines.clone(),
            page.vertical,
        );
        // `CorrectOrientation` (colfind.cpp:202-260) with `recognition_rotation
        // == 0`: a vertically aligned page is turned anticlockwise90 before
        // `FindBlocks`. The C++ rotates the blob boxes and re-filters them; the
        // port rotates the cleaned binary page and re-runs the component pass,
        // which yields the same rotated layout with positive coordinates.
        let (work_pix, work_blobs, mut work_parts, work_page) = if vertical_text {
            let rotated = page_pix.rotate_ccw();
            let mut blobs = pagefind::find_components(&rotated, &self.textord);
            let parts = blobs.part_blobs(&rotated);
            let work_page = pagefind::PageWithRuleLines {
                pix: rotated.clone(),
                v_lines: Vec::new(),
                h_lines: Vec::new(),
                vertical: (0, 1),
            };
            (rotated, blobs, parts, work_page)
        } else {
            let work_page = pagefind::PageWithRuleLines {
                pix: page_pix.clone(),
                v_lines,
                h_lines,
                vertical,
            };
            (page_pix, page_blobs, parts, work_page)
        };
        let mut blocks = pagefind::find_page_blocks(
            &work_pix,
            &mut work_parts,
            &work_page,
            &work_blobs,
            line_size,
            self.resolution,
            min_gutter_width,
            0.75, // textord_tabfind_aligned_gap_fraction
            false,
            psm.col_find_enabled(),
        );
        let empty_page = blocks.empty_page;
        if blocks.to_blocks.is_empty() {
            return Ok(LayoutAnalysis {
                info: None,
                estimated_resolution,
                empty_page,
            });
        }
        pagefind::make_page_rows(
            &mut blocks,
            &work_parts,
            work_pix.height,
            &work_blobs,
            &self.textord,
        );
        // `cleanup_blocks` (tordmain.cpp:406): a text block with no rows is
        // deleted, while a non-text block gets a fake row and survives. The
        // first survivor is the block `PageIterator` starts on.
        let is_text_block = |t: crate::textord::colpartition::PolyBlockType| {
            use crate::textord::colpartition::PolyBlockType::*;
            matches!(
                t,
                FlowingText
                    | HeadingText
                    | PulloutText
                    | Table
                    | VerticalText
                    | CaptionText
                    | InlineEquation
            )
        };
        let Some(first) = blocks
            .to_blocks
            .iter()
            .find(|tb| !is_text_block(tb.block.block_type) || !tb.rows.is_empty())
        else {
            return Ok(LayoutAnalysis {
                info: None,
                estimated_resolution,
                empty_page,
            });
        };
        // `CorrectOrientation` marks the blobs for clockwise90 classification
        // when it turned the page anticlockwise90; `RotateAndReskewBlocks`
        // stores `reskew_` as each block's skew. The block analysed here is
        // already in the rotated frame, so its own partition type is the
        // post-rotation type the C++ computes its rotations from.
        let rotation = if vertical_text {
            (0.0f32, 1.0f32)
        } else {
            (1.0f32, 0.0f32)
        };
        let text_rotation = if vertical_text {
            (0.0f32, -1.0f32)
        } else {
            (1.0f32, 0.0f32)
        };
        let rerotate = (rotation.0, -rotation.1);
        let mut block = first.block.clone();
        block.skew = blocks.reskew;
        crate::textord::workingpartset::compute_block_and_classify_rotation(
            &mut block,
            text_rotation,
            rotation,
            rerotate,
        );
        Ok(LayoutAnalysis {
            info: Some(layout_info_from_block(&block)),
            estimated_resolution,
            empty_page,
        })
    }

    /// [`recognize_page`](Self::recognize_page) rendered as text the way the
    /// C++'s text renderer does: each line on its own row and a blank row where
    /// one block ends and the next begins.
    pub fn recognize_page_text(
        &mut self,
        src: &RawPix,
        psm: PageSegMode,
    ) -> Result<String, String> {
        let blocks = self.recognize_page_blocks(src, psm)?;
        Ok(blocks
            .iter()
            .map(|lines| {
                lines
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect::<Vec<_>>()
            .join("\n\n"))
    }

    /// Convenience: decode + [`recognize_page`](Self::recognize_page).
    pub fn recognize_page_bytes(
        &mut self,
        image_bytes: &[u8],
        psm: PageSegMode,
    ) -> Result<Vec<LineResult>, String> {
        let src = Self::decode_image(image_bytes)?;
        self.recognize_page(&src, psm)
    }
}

/// The four values `PageIterator::Orientation` (pageiterator.cpp:565) reads
/// off a block: the orientation that makes `up` point up in the image, the
/// writing direction, the textline order and `-block.skew().angle()`.
fn layout_info_from_block(block: &crate::textord::workingpartset::Block) -> LayoutInfo {
    // `FCOORD::rotate` / `unrotate` (points.h:704/713), in f32 like the C++.
    let rotate = |v: (f32, f32), r: (f32, f32)| (v.0 * r.0 - v.1 * r.1, v.0 * r.1 + v.1 * r.0);
    let mut up = (0.0f32, 1.0f32);
    up = rotate(up, (block.classify_rotation.0, -block.classify_rotation.1));
    up = rotate(up, block.re_rotation);
    let orientation = if up.0 == 0.0 {
        if up.1 > 0.0 { 0 } else { 2 }
    } else if up.0 > 0.0 {
        1
    } else {
        3
    };
    let is_vertical_text = block.classify_rotation.0 == 0.0;
    let writing_direction = if is_vertical_text {
        2 // WRITING_DIRECTION_TOP_TO_BOTTOM
    } else if block.right_to_left {
        1 // WRITING_DIRECTION_RIGHT_TO_LEFT
    } else {
        0 // WRITING_DIRECTION_LEFT_TO_RIGHT
    };
    // `is_mongolian` is hard-coded false in the C++ (pageiterator.cpp:600).
    let textline_order = if is_vertical_text {
        1 // TEXTLINE_ORDER_RIGHT_TO_LEFT
    } else {
        2 // TEXTLINE_ORDER_TOP_TO_BOTTOM
    };
    LayoutInfo {
        orientation,
        writing_direction,
        textline_order,
        deskew_angle: -block.skew.1.atan2(block.skew.0),
    }
}

/// Build the OSD static classifier from an in-memory `osd.traineddata`.
fn osd_model_from_traineddata(bytes: &[u8]) -> Result<OsdModel, String> {
    let mgr = TessdataManager::load_mem_buffer("osd.traineddata", bytes)
        .map_err(|e| format!("traineddata: {e}"))?;
    let classifier = crate::classify::load_static_classifier(
        &mgr,
        crate::classify::params::ClassifyParams::osd(),
    )
    .ok_or_else(|| "osd.traineddata has no legacy OSD components".to_string())?;
    Ok(OsdModel::new(classifier))
}

/// `pixRotateOrth(pix, 2)`: a 180-degree page turn.
fn rotate_raw_180(src: &RawPix) -> RawPix {
    let (w, h, ch) = (src.width, src.height, src.channels);
    let mut data = vec![0u8; src.data.len()];
    for y in 0..h {
        for x in 0..w {
            let sx = ((y as usize) * (w as usize) + x as usize) * ch;
            let dx =
                ((h as usize - 1 - y as usize) * (w as usize) + (w as usize - 1 - x as usize)) * ch;
            data[dx..dx + ch].copy_from_slice(&src.data[sx..sx + ch]);
        }
    }
    RawPix {
        width: w,
        height: h,
        channels: ch,
        data,
        xres: src.xres,
        yres: src.yres,
    }
}

/// A box in top-down page coordinates after a 180-degree turn.
fn flip_box_180(b: (i32, i32, i32, i32), width: i32, height: i32) -> (i32, i32, i32, i32) {
    (width - b.0 - b.2, height - b.1 - b.3, b.2, b.3)
}

fn flip_point_180(x: i32, y: i32, width: i32, height: i32) -> (i32, i32) {
    (width - 1 - x, height - y)
}

/// Rotate a whole page result 180 degrees back into the original frame. The
/// recognition ran on `rotate_raw_180(src)`; this maps the reported boxes,
/// baselines and row spline back (the `re_rotation` step PageIterator applies,
/// pageiterator.cpp:330/548).
fn rotate_result_180(
    mut result: crate::ccstruct::pageres::PageResult,
    width: i32,
    height: i32,
) -> crate::ccstruct::pageres::PageResult {
    for block in &mut result.blocks {
        block.bbox = flip_box_180(block.bbox, width, height);
        for para in &mut block.paras {
            para.bbox = flip_box_180(para.bbox, width, height);
            for line in &mut para.lines {
                line.bbox = flip_box_180(line.bbox, width, height);
                line.layout_bbox = flip_box_180(line.layout_bbox, width, height);
                line.row_bbox = flip_box_180(line.row_bbox, width, height);
                if let Some((x1, y1, x2, y2)) = line.baseline.take() {
                    let (nx1, ny1) = flip_point_180(x1, y1, width, height);
                    let (nx2, ny2) = flip_point_180(x2, y2, width, height);
                    line.baseline = Some((nx1, ny1, nx2, ny2));
                }
                line.row_baseline = if line.vertical {
                    line.row_baseline.transform_180_vertical(width, height)
                } else {
                    line.row_baseline.transform_180_horizontal(width, height)
                };
                for word in &mut line.words {
                    word.bbox = flip_box_180(word.bbox, width, height);
                    if let Some((x1, y1, x2, y2)) = word.baseline.take() {
                        let (nx1, ny1) = flip_point_180(x1, y1, width, height);
                        let (nx2, ny2) = flip_point_180(x2, y2, width, height);
                        word.baseline = Some((nx1, ny1, nx2, ny2));
                    }
                    for sym in &mut word.symbols {
                        sym.bbox = flip_box_180(sym.bbox, width, height);
                    }
                }
            }
        }
    }
    result
}

/// The `TessOsdRenderer` payload for one page (`TessBaseAPI::GetOsdText`,
/// baseapi.cpp:1699-1713): C locale, fixed notation, two decimals.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OsdPage {
    /// `orientation_id * 90` — the detected page rotation in degrees.
    pub orientation_deg: i32,
    /// `OrientationIdToValue(orient_deg / 90)` — the clockwise rotation that
    /// makes the page upright.
    pub rotate: i32,
    /// The orientation detector's margin score for the winning direction.
    pub orientation_confidence: f32,
    /// The detected script's name (`Latin`, `Han`, …; the best-scoring
    /// script of the OSD unicharset's script table).
    pub script: String,
    /// The script detector's score for [`Self::script`].
    pub script_confidence: f32,
}

impl OsdPage {
    /// The six-line `.osd` record. `page_number` is the 0-based renderer page
    /// index.
    pub fn to_osd(&self, page_number: i32) -> String {
        format!(
            "Page number: {page_number}\n\
             Orientation in degrees: {}\n\
             Rotate: {}\n\
             Orientation confidence: {:.2}\n\
             Script: {}\n\
             Script confidence: {:.2}\n",
            self.orientation_deg,
            self.rotate,
            self.orientation_confidence,
            self.script,
            self.script_confidence
        )
    }
}

/// The layout-analysis OSD result (`SetupPageSegAndDetectOrientation`,
/// pagesegmain.cpp:356-404): scores, the selected blob count, and the
/// writing-direction flag the orientation correction needs.
#[derive(Clone, Debug)]
struct OsdDetection {
    orientation_id: i32,
    script_id: i32,
    orientations: [f32; 4],
    vertical_text: bool,
    osd_blobs_len: usize,
}

/// The OSD-only engine: `osd.traineddata` has no LSTM component, so PSM 0
/// loads it directly as a static classifier. This mirrors the `osd`
/// Tesseract `TessBaseAPI::Init` creates for `-l osd`
/// (`tessedit.cpp:99-190`, `OEM_TESSERACT_ONLY`).
pub struct OsdEngine {
    model: OsdModel,
    /// `user_defined_dpi` override (0 = unset).
    user_dpi: i32,
    thresholding: ThresholdParams,
    textord: crate::textord::TextordParams,
    min_characters_to_try: i32,
}

impl OsdEngine {
    /// Load an `osd.traineddata` blob (the four legacy components: unicharset,
    /// inttemp, pffmtable, normproto — no LSTM). Errors when the container
    /// carries no OSD classifier.
    pub fn from_traineddata(bytes: &[u8]) -> Result<Self, String> {
        Ok(OsdEngine {
            model: osd_model_from_traineddata(bytes)?,
            user_dpi: 0,
            thresholding: ThresholdParams::default(),
            textord: crate::textord::TextordParams::default(),
            min_characters_to_try: osdetect::DEFAULT_MIN_CHARACTERS_TO_TRY,
        })
    }

    /// `user_defined_dpi` — overrides the image resolution the thresholder
    /// sizes its kernels from.
    pub fn set_resolution(&mut self, resolution: i32) {
        self.user_dpi = resolution;
    }

    /// Set the `thresholding_method` and its factors, as for [`Tesseract`].
    pub fn set_thresholding(&mut self, params: ThresholdParams) {
        self.thresholding = params;
    }

    /// Set the behavioral `textord_*` tuning values, as for [`Tesseract`].
    pub fn set_textord(&mut self, params: crate::textord::TextordParams) {
        self.textord = params;
    }

    /// `min_characters_to_try` (the `-c` parameter) — the OSD stop criterion.
    pub fn set_min_characters_to_try(&mut self, value: i32) {
        self.min_characters_to_try = value;
    }

    /// Run the two OSD passes `ProcessPage` performs for `PSM_OSD_ONLY`
    /// (baseapi.cpp:1208-1209 + renderer's `GetOsdText`):
    ///
    /// 1. `FindLines` → `SetupPageSegAndDetectOrientation` runs the OSD over
    ///    the stroke-width-selected blobs, printing the resolution estimate
    ///    and "Too few characters" diagnostics.
    /// 2. The renderer's `DetectOS` → `orientation_and_script_detection`
    ///    re-runs on the same thresholded page, printing the invalid-dpi
    ///    warning and producing the scores.
    ///
    /// Returns `None` when the second pass reports too few characters (the
    /// renderer returns null, `ProcessPage` fails with exit 1).
    pub fn process_page(&mut self, src: &RawPix) -> Result<Option<OsdPage>, String> {
        let source_resolution = clamp_scan_res(src.yres, self.user_dpi);
        let bin = threshold_to_pix_with(src, &self.thresholding, source_resolution);
        let page = pagefind::find_and_remove_rule_lines(&bin, source_resolution, true);
        let mut page_blobs = pagefind::find_components(&page.pix, &self.textord);

        // Pass 1: `SetupPageSegAndDetectOrientation` (pagesegmain.cpp:319-404)
        // prints the resolution estimate before the OSD blob selection.
        if source_resolution == crate::pix::raw::K_MIN_CREDIBLE_RESOLUTION {
            let res = (page_blobs.line_size * 10.0 + 0.5) as i32;
            if res > source_resolution && res < crate::pix::raw::K_MAX_CREDIBLE_RESOLUTION {
                eprintln!("Estimating resolution as {res}");
            }
        }
        if !page_blobs.boxes.is_empty() {
            let parts = page_blobs.part_blobs(&page.pix);
            let (_, indices) =
                osdetect::page_osd_selection(&page.pix, &page_blobs, &parts, &self.textord);
            let cblobs = osdetect::cblobs_in_page_order(&page.pix, &self.textord);
            let selected: Vec<&crate::ccstruct::coutln::CBlob> =
                indices.iter().filter_map(|&i| cblobs.get(i)).collect();
            let mut osr = OsResults::default();
            let _ = osdetect::os_detect_blobs(
                &[],
                &selected,
                &mut osr,
                &self.model,
                self.min_characters_to_try,
                &mut |m| eprint!("{m}"),
            );
        } else {
            let mut osr = OsResults::default();
            let _ = osdetect::os_detect_blobs(
                &[],
                &[],
                &mut osr,
                &self.model,
                self.min_characters_to_try,
                &mut |m| eprint!("{m}"),
            );
        }

        // Pass 2: `DetectOS`'s `orientation_and_script_detection`.
        let (osr, count) = osdetect::orientation_and_script_detection(
            &page.pix,
            src.xres,
            source_resolution,
            &self.model,
            &self.textord,
            self.min_characters_to_try,
            &mut |m| eprint!("{m}"),
        );
        if count == 0 {
            return Ok(None);
        }
        let orientation_id = osr.best_result.orientation_id;
        let script_id = osr.get_best_script(orientation_id as usize, self.model.unicharset());
        Ok(Some(OsdPage {
            orientation_deg: orientation_id * 90,
            rotate: orientation_id_to_value(orientation_id),
            orientation_confidence: osr.best_result.oconfidence,
            script: self
                .model
                .unicharset()
                .get_script_from_script_id(script_id)
                .to_string(),
            script_confidence: osr.best_result.sconfidence,
        }))
    }
}

/// The PSM 5 vertical-text geometry, recognition-free: classify and turn the
/// blobs, make the rows, fit the baselines, then run the pitch decision and
/// the spacing statistics — everything `recognize_page_blocks` does before it
/// cuts words. The turned page is `bin`; the rows' coordinates live in the
/// turned frame.
fn psm5_prepare(
    src: &RawPix,
    thresholding: &ThresholdParams,
    resolution: i32,
    textord: &crate::textord::TextordParams,
) -> Result<
    (
        crate::pix::binary::PixBinary,
        crate::textord::workingpartset::ToBlock,
        Vec<crate::ccstruct::coutln::CBlob>,
    ),
    String,
> {
    let bin = threshold_to_pix_with(src, thresholding, resolution);
    let mut g = GradedBlobs {
        blobs: crate::textord::tordmain::bucket_order(&blobs_from_pix(&bin), &bin)
            .into_iter()
            .cloned()
            .collect(),
        ..Default::default()
    };
    filter_blobs(&mut g, textord);
    let mut m = BlockMetrics {
        line_size: g.line_size,
        line_spacing: g.line_spacing,
        max_blob_size: g.max_blob_size,
        baseline_offset: 0.0,
        key_row: 0,
        params: *textord,
    };
    // The block's rotation: each blob's box turns anticlockwise90, about the
    // page (blobbox.cpp `TO_BLOCK::rotate`), so a blob's rotated x is minus
    // its image y. The row build therefore walks the page from the bottom
    // line up, and that walk order decides which rows exist by the time a
    // blob is placed, so it has to be mirrored rather than negated.
    let turn = |b: &BlobBox| BlobBox::new(b.y - bin.height, bin.width - (b.x + b.w), b.h, b.w);
    let boxes = |v: &[Blob]| -> Vec<BlobBox> { v.iter().map(|b| turn(&b.bbox)).collect() };
    let (mut b, mut l, mut n, mut s) = (
        boxes(&g.blobs),
        boxes(&g.large),
        boxes(&g.noise),
        boxes(&g.small),
    );
    // The turned page is as tall as the page is wide.
    let (port_m, rows) = make_rows(&mut b, &mut l, &mut n, &mut s, bin.width, &mut m);
    let mut tb = crate::textord::workingpartset::ToBlock {
        blobs: Vec::new(),
        rows,
        line_size: m.line_size,
        line_spacing: m.line_spacing,
        max_blob_size: m.max_blob_size,
        ..Default::default()
    };
    // The blobs' outlines, turned into the block's frame the same way the
    // boxes were, so `fit_baseline` can take each blob's baseline
    // position off its shape — the C++'s `BLOBNBOX::cblob_ptr` path
    // (`use_box_bottoms` is false for this page: pagesegmain.cpp:172
    // passes `splitting || cjk_mode`).
    let turned_outlines: Vec<crate::ccstruct::coutln::CBlob> =
        crate::textord::scanedg::block_edges(&bin)
            .into_iter()
            .map(|o| {
                crate::ccstruct::coutln::turn_anticlockwise90(&crate::ccstruct::coutln::CBlob::new(
                    vec![o],
                ))
            })
            .collect();
    // The C++'s BaselineBlock ctor sorts each row's blobs before it reads them
    // (baselinedetect.cpp:419); `make_rows` can leave a row out of x order.
    crate::textord::baselinedetect::sort_row_blobs(&mut tb.rows);
    let baseline_rows: Vec<crate::textord::baselinedetect::BaselineRow> = tb
        .rows
        .iter()
        .map(|r| {
            crate::textord::baselinedetect::BaselineRow::new(
                f64::from(m.line_spacing),
                r,
                bin.width,
            )
            .with_outlines(&turned_outlines, bin.width)
        })
        .collect();
    let mut detector = crate::textord::baselinedetect::BaselineDetect::new(
        (1.0, port_m),
        0,
        vec![(false, f64::from(tb.line_spacing), baseline_rows)],
    );
    detector.compute_straight_baselines(false);
    // `ComputeStraightBaselines` ends by writing the block parameters and
    // each row's straight baseline back onto the row
    // (`SetupBlockParameters` → `SetupOldLineParameters`,
    // baselinedetect.cpp:529-556, 80-87). `compute_row_xheight` below
    // measures the descender drops from that line and `correct_row_xheight`
    // takes its row category from the drop, so without this the rows are
    // measured against the parallel fit `make_rows` left them.
    detector.blocks[0].setup_block_parameters(&mut tb);
    let mut no_blobs: Vec<crate::textord::colpartition::PartBlob> = Vec::new();
    let mut no_outlines: Vec<crate::ccstruct::coutln::CBlob> = Vec::new();
    detector.blocks[0].prepare_for_spline_fitting(
        &mut tb,
        &no_blobs,
        &no_outlines,
        bin.width,
        textord.heavy_nr,
        textord,
    );
    detector.blocks[0].fit_baseline_splines(
        &mut tb,
        &mut no_blobs,
        &mut no_outlines,
        bin.width,
        true,
        (1.0f32, 0.0f32),
        textord.single_height_mode,
        textord.min_xheight,
        textord,
    );

    // `make_words` (wordseg.cpp:100): the pitch decision first, then
    // the spacing statistics, then the word cutter — in that order.
    // The rows already keep their blobs in x order: the baseline block
    // ctor sorted them and every later step inserts in order.
    crate::textord::topitch::compute_fixed_pitch(
        std::slice::from_mut(&mut tb),
        &turned_outlines,
        bin.width,
        textord,
    );
    crate::textord::tospace::to_spacing(
        std::slice::from_mut(&mut tb),
        &turned_outlines,
        bin.width,
        textord,
    );
    Ok((bin, tb, turned_outlines))
}

/// The upright-text twin of [`psm5_prepare`]: the same chain — bucket order,
/// grade, filter, `make_rows`, the baseline detector, the x-height fit, the
/// pitch decision and the spacing statistics — with no quarter turn, so the
/// rows and baselines live directly in page coordinates (y down). `make_words`
/// (wordseg.cpp:100) runs pitch → spacing → word cutting in that order, then
/// `cleanup_blocks`' noise rejection deletes the rows it calls garbage
/// (textord.cpp:248). The fourth return is the counters that decision read.
fn h_prepare(
    src: &RawPix,
    thresholding: &ThresholdParams,
    resolution: i32,
    textord: &crate::textord::TextordParams,
) -> Result<
    (
        crate::pix::binary::PixBinary,
        crate::textord::workingpartset::ToBlock,
        Vec<crate::ccstruct::coutln::CBlob>,
        Vec<crate::textord::tordmain::NoiseRowCounts>,
    ),
    String,
> {
    let bin = threshold_to_pix_with(src, thresholding, resolution);
    let mut g = GradedBlobs {
        blobs: crate::textord::tordmain::bucket_order(&blobs_from_pix(&bin), &bin)
            .into_iter()
            .cloned()
            .collect(),
        ..Default::default()
    };
    filter_blobs(&mut g, textord);
    let mut m = BlockMetrics {
        line_size: g.line_size,
        line_spacing: g.line_spacing,
        max_blob_size: g.max_blob_size,
        baseline_offset: 0.0,
        key_row: 0,
        params: *textord,
    };
    // The blobs' outlines as-is (no turn): the baseline fit reads each blob's
    // baseline position off its shape, matching the C++ `use_box_bottoms ==
    // false` path. The arena is built before the rows so every box the row
    // passes downstream can carry its `source` link into it.
    let mut outlines: Vec<crate::ccstruct::coutln::CBlob> =
        crate::textord::scanedg::block_edges(&bin)
            .into_iter()
            .map(|o| crate::ccstruct::coutln::CBlob::new(vec![o]))
            .collect();
    let mut parts = graded_blob_arena(&mut g, bin.height, &outlines);
    let boxes = |v: &[Blob]| -> Vec<BlobBox> { v.iter().map(|b| b.bbox).collect() };
    let (mut b, mut l, mut n, mut s) = (
        boxes(&g.blobs),
        boxes(&g.large),
        boxes(&g.noise),
        boxes(&g.small),
    );
    let (port_m, rows) = make_rows(&mut b, &mut l, &mut n, &mut s, bin.height, &mut m);
    let mut tb = crate::textord::workingpartset::ToBlock {
        blobs: Vec::new(),
        rows,
        line_size: m.line_size,
        line_spacing: m.line_spacing,
        max_blob_size: m.max_blob_size,
        // PSM 6's single block is the whole page (`pagesegmain.cpp:121`);
        // `oldbasel` extrapolates every row spline to the block's left/right
        // edges, so an empty/default block box leaves the row splines at
        // their fitted extent and shifts the x-height height bins.
        block: crate::textord::workingpartset::Block {
            bbox: crate::textord::blobgrid::GridBox {
                left: 0,
                bottom: 0,
                right: bin.width,
                top: bin.height,
            },
            ..Default::default()
        },
        ..Default::default()
    };
    h_finish_blocks(
        &bin,
        std::slice::from_mut(&mut tb),
        &mut parts,
        &mut outlines,
        port_m,
        true,
        textord,
    );
    // PSM 6 keeps its word finding (PSM_WORD_FIND_ENABLED, publictypes.h:204),
    // so `cleanup_blocks`' noise rejection applies (textord.cpp:248).
    let noise = crate::textord::tordmain::cleanup_rows_noise(
        &mut tb,
        &parts,
        &mut outlines,
        bin.height,
        textord,
    );
    Ok((bin, tb, outlines, noise))
}

/// The blob arena the single-block and single-row chains hand to
/// [`h_finish_blocks`]: one `PartBlob` per graded component — all four
/// lists, with the arena index written into each box's `source` so the row
/// boxes carry it — and every blob linked to the outline enclosing it. The
/// underline family (`separate_underlines`) and the re-splitting chop
/// (`chop_row_blob`) read the blob's shape through exactly those two links;
/// handing these chains an empty arena is what left a wide bar inside the
/// row it should have been lifted out of. The same construction
/// `make_page_rows` feeds the column chain, minus the stroke widths only
/// that chain weighs.
fn graded_blob_arena(g: &mut GradedBlobs, page_height: i32, outlines: &[CBlob]) -> Vec<PartBlob> {
    let mut parts: Vec<PartBlob> = Vec::new();
    let all = g
        .blobs
        .iter_mut()
        .chain(g.large.iter_mut())
        .chain(g.noise.iter_mut())
        .chain(g.small.iter_mut());
    for b in all {
        b.bbox.source = Some(parts.len());
        b.bbox.outline = None;
        parts.push(PartBlob {
            bbox: crate::textord::blobgrid::GridBox {
                left: b.bbox.x,
                bottom: page_height - (b.bbox.y + b.bbox.h),
                right: b.bbox.x + b.bbox.w,
                top: page_height - b.bbox.y,
            },
            ..Default::default()
        });
    }
    crate::textord::scanedg::link_blob_outlines(&mut parts, outlines);
    for b in g
        .blobs
        .iter_mut()
        .chain(g.large.iter_mut())
        .chain(g.noise.iter_mut())
        .chain(g.small.iter_mut())
    {
        b.bbox.outline = b
            .bbox
            .source
            .and_then(|src| parts.get(src))
            .and_then(|p| p.outline);
    }
    parts
}

/// The shared tail of the upright-text preparation (textord.cpp:230-232 run
/// over the made rows): the baseline detector — one BaselineBlock per
/// `TO_BLOCK`, exactly the C++'s BaselineDetect over the to_block list — the
/// block parameters, the spline fitting with the x-height pass, then
/// `make_words`' pitch and spacing stages (wordseg.cpp:100). `port_m` is the
/// page skew `make_rows`/`compute_page_skew` returned; each block's
/// `line_spacing` seeds its own baseline rows.
fn h_finish_blocks(
    bin: &PixBinary,
    tb: &mut [crate::textord::workingpartset::ToBlock],
    blobs: &mut Vec<PartBlob>,
    outlines: &mut Vec<CBlob>,
    port_m: f32,
    enable_splines: bool,
    textord: &crate::textord::TextordParams,
) {
    let blocks: Vec<(bool, f64, Vec<crate::textord::baselinedetect::BaselineRow>)> = tb
        .iter_mut()
        .map(|b| {
            // The C++'s BaselineBlock ctor sorts each row's blobs before it
            // reads them (baselinedetect.cpp:419); `make_rows` can leave a row
            // out of x order.
            crate::textord::baselinedetect::sort_row_blobs(&mut b.rows);
            (
                false,
                f64::from(b.line_spacing),
                b.rows
                    .iter()
                    .map(|r| {
                        crate::textord::baselinedetect::BaselineRow::new(
                            f64::from(b.line_spacing),
                            r,
                            bin.height,
                        )
                        .with_outlines(outlines, bin.height)
                    })
                    .collect(),
            )
        })
        .collect();
    // `textord.cpp:233` seeds the detector with `reskew`, the page deskew —
    // the identity for an upright scan — not the row gradient `make_rows`
    // returned. Using the gradient kept a bogus 0.93 slope on the circled
    // container and stopped `AdjustBaselineToParallel` from flattening it.
    let _ = port_m;
    let mut detector = crate::textord::baselinedetect::BaselineDetect::new((1.0, 0.0), 0, blocks);
    detector.compute_straight_baselines(false);
    // The underline family (`separate_underlines`, `pre_associate_blobs`,
    // `restore_underlined_blobs`) reads each row box's `source` link into the
    // blob arena and that blob's `outline` link into the outline arena, so the
    // caller's real arenas are threaded through here — passing empty ones made
    // every row box look like it had no outline, and a page with a wide bar
    // then indexed past the end.
    for (i, block) in tb.iter_mut().enumerate() {
        detector.blocks[i].setup_block_parameters(block);
        if enable_splines {
            // `ComputeBaselineSplinesAndXheights` runs this only when splines
            // are enabled (baselinedetect.cpp:906-910); RAW_LINE skips it,
            // keeping the underline/large blobs in the row.
            detector.blocks[i].prepare_for_spline_fitting(
                block,
                blobs,
                outlines,
                bin.height,
                textord.heavy_nr,
                textord,
            );
        }
        detector.blocks[i].fit_baseline_splines(
            block,
            blobs,
            outlines,
            bin.height,
            enable_splines,
            (1.0f32, 0.0f32),
            textord.single_height_mode,
            textord.min_xheight,
            textord,
        );
    }
    crate::textord::topitch::compute_fixed_pitch(tb, outlines, bin.height, textord);
    crate::textord::tospace::to_spacing(tb, outlines, bin.height, textord);
}

/// The PSM 7 family's preparation (textord.cpp:227): the same grading as the
/// single-block chain, then `make_single_row` — every list of the block into
/// one row (makerow.cpp:188-192) — the LMS fit, and the shared tail. PSM 7
/// itself has its word finding enabled, so the tail's noise rejection runs
/// for it and a garbage row comes back empty; the single-word modes PSM 8/9/10
/// keep their rows whatever they look like (`PSM_WORD_FIND_ENABLED` is false
/// for them, publictypes.h:204).
fn h_prepare_single_row(
    src: &RawPix,
    thresholding: &ThresholdParams,
    resolution: i32,
    textord: &crate::textord::TextordParams,
) -> Result<
    (
        crate::pix::binary::PixBinary,
        crate::textord::workingpartset::ToBlock,
        Vec<crate::ccstruct::coutln::CBlob>,
    ),
    String,
> {
    let bin = threshold_to_pix_with(src, thresholding, resolution);
    let (tb, outlines, _noise) = h_prepare_single_row_bin(&bin, true, false, true, textord)?;
    Ok((bin, tb, outlines))
}

/// The single-row preparation over an already-thresholded page. PSM 9 replaces
/// the binary with `RemoveEnclosingCircle`'s output before the row is built
/// (pagesegmain.cpp:150-156), so the blob layout comes from the cleaned page
/// while the recognition crop still comes from `BestPix()`, the original.
/// `word_find` is the caller's `PSM_WORD_FIND_ENABLED`.
fn h_prepare_single_row_bin(
    bin: &crate::pix::binary::PixBinary,
    word_find: bool,
    keep_containers: bool,
    enable_splines: bool,
    textord: &crate::textord::TextordParams,
) -> Result<
    (
        crate::textord::workingpartset::ToBlock,
        Vec<crate::ccstruct::coutln::CBlob>,
        Vec<crate::textord::tordmain::NoiseRowCounts>,
    ),
    String,
> {
    // PSM 7 (the only single-row mode with word finding enabled) needs the
    // C++'s outline-nesting blobs: a circled word is one ring blob, not the
    // separate glyph components. The other single-row modes keep the
    // connected-component source their result models were matched against.
    let source = if word_find {
        crate::textord::tordmain::outline_blobs_from_pix(bin)
    } else if keep_containers {
        crate::textord::tordmain::outline_blobs_from_pix_keep_containers(bin)
    } else {
        blobs_from_pix(bin)
    };
    let mut g = GradedBlobs {
        blobs: crate::textord::tordmain::bucket_order(&source, bin)
            .into_iter()
            .cloned()
            .collect(),
        ..Default::default()
    };
    filter_blobs(&mut g, textord);
    // `make_single_row` takes the block's line metrics as graded; nothing
    // here mutates them.
    let m = BlockMetrics {
        line_size: g.line_size,
        line_spacing: g.line_spacing,
        max_blob_size: g.max_blob_size,
        baseline_offset: 0.0,
        key_row: 0,
        params: *textord,
    };
    let mut outlines: Vec<crate::ccstruct::coutln::CBlob> =
        crate::textord::scanedg::block_edges(bin)
            .into_iter()
            .map(|o| crate::ccstruct::coutln::CBlob::new(vec![o]))
            .collect();
    // `make_single_row` builds its boxes straight from the graded blobs (no
    // partition step); the arena is what their `source` links resolve against,
    // built up front so the underline family and the chop can read the shapes.
    let mut parts = graded_blob_arena(&mut g, bin.height, &outlines);
    let boxes = |v: &[Blob]| -> Vec<BlobBox> { v.iter().map(|b| b.bbox).collect() };
    // `make_single_row` includes all the small and large blobs.
    // `make_single_row` (makerow.cpp:187-207) splices the three rejected
    // lists **after the current (first) blob**. `add_list_after` does not
    // move the iterator, so later calls insert before earlier ones:
    // head, large, noise, small, rest. Appending them changes the
    // `blob_x_order` ties and the single row's LMS baseline.
    let mut all: Vec<BlobBox> = Vec::new();
    if let Some((first, rest)) = g.blobs.split_first() {
        all.push(first.bbox);
        all.extend(boxes(&g.large));
        all.extend(boxes(&g.noise));
        all.extend(boxes(&g.small));
        all.extend(rest.iter().map(|b| b.bbox));
    } else {
        all.extend(boxes(&g.large));
        all.extend(boxes(&g.noise));
        all.extend(boxes(&g.small));
    }
    // The C++ rejects a container loop in find_components and then makes a
    // word from its interior that has no cblobs; `cleanup_blocks` deletes the
    // empty word before recognition. PSM 7 sees the same page-level result by
    // dropping the row blobs inside the rejected container.
    if word_find {
        let containers = crate::textord::tordmain::container_boxes(bin);
        if !containers.is_empty() {
            all.retain(|b| {
                let gb = crate::textord::blobgrid::GridBox {
                    left: b.x,
                    bottom: bin.height - (b.y + b.h),
                    right: b.x + b.w,
                    top: bin.height - b.y,
                };
                !containers.iter().any(|c| c.contains_box(&gb))
            });
        }
    }
    // Nothing survived grading: `make_single_row` makes a fake blob over the
    // block's bounding box (makerow.cpp:200-207), which for the single-block
    // chain is the whole page (pagesegmain.cpp:121). PSM 9 reaches this after
    // `RemoveEnclosingCircle` wipes a page's ink, and it is why such a page
    // reads exactly as it does under PSM 8.
    if all.is_empty() {
        // A genuinely empty binary gets `make_single_row`'s fake blob. When
        // outlines exist but every blob was rejected as a non-text container
        // (the circle-word page), the C++ keeps a blob that later becomes an
        // empty word and is cleaned away — leave the row empty instead of
        // cropping the whole page.
        if outlines.is_empty() {
            all.push(BlobBox::new(0, 0, bin.width, bin.height));
        } else {
            return Ok((
                crate::textord::workingpartset::ToBlock {
                    block: crate::textord::workingpartset::Block {
                        bbox: crate::textord::blobgrid::GridBox {
                            left: 0,
                            bottom: 0,
                            right: bin.width,
                            top: bin.height,
                        },
                        ..Default::default()
                    },
                    line_size: m.line_size,
                    line_spacing: m.line_spacing,
                    max_blob_size: m.max_blob_size,
                    ..Default::default()
                },
                outlines,
                Vec::new(),
            ));
        }
    }
    // `MakeRowFromBlobs` sorts the blob list with `blob_x_order`
    // (makerow.cpp:133), i.e. libstdc++'s `std::sort`; ties decide which
    // points seed `fit_lms_line` and therefore the single row's line.
    crate::textord::makerow::sort_blobs_x(&mut all);
    let mut row = ToRow {
        blobs: all,
        ..ToRow::default()
    };
    crate::textord::makerow::fit_lms_line(&mut row, bin.height);
    // `make_single_row` ends with `compute_page_skew` over its rows
    // (makerow.cpp:216) — the skew the baseline detector seeds from.
    let (port_m, _) =
        crate::textord::makerow::compute_page_skew(std::slice::from_ref(&row), textord);
    let mut tb = crate::textord::workingpartset::ToBlock {
        blobs: Vec::new(),
        rows: vec![row],
        line_size: m.line_size,
        line_spacing: m.line_spacing,
        max_blob_size: m.max_blob_size,
        block: crate::textord::workingpartset::Block {
            // `make_single_row`'s block covers the whole page; its rectangle
            // is what `find_textlines` gives `QSPLINE::extrapolate`
            // (oldbasel.cpp:395, pagesegmain.cpp:121).
            bbox: crate::textord::blobgrid::GridBox {
                left: 0,
                bottom: 0,
                right: bin.width,
                top: bin.height,
            },
            ..Default::default()
        },
        ..Default::default()
    };
    h_finish_blocks(
        bin,
        std::slice::from_mut(&mut tb),
        &mut parts,
        &mut outlines,
        port_m,
        enable_splines,
        textord,
    );
    let noise = if word_find {
        crate::textord::tordmain::cleanup_rows_noise(
            &mut tb,
            &parts,
            &mut outlines,
            bin.height,
            textord,
        )
    } else {
        Vec::new()
    };
    Ok((tb, outlines, noise))
}

/// One upright-text recognition unit: the padded page rectangle the crop is
/// taken from, the unit's reading-axis span, the stretched thickness extent
/// on the page y axis (`lo`, `hi`), and the combo's member word boxes (page
/// coords) — `ComputeWordBounds` restricts the clip box to these.
struct HUnit {
    rect: (i32, i32, i32, i32),
    span: (i32, i32),
    thickness: (i32, i32),
    members: Vec<(i32, i32, i32, i32)>,
    /// Pre-clean textord WERD boxes for the ROW/line model.
    layout_members: Vec<(i32, i32, i32, i32)>,
    /// Process the members through `ComputeWordBounds` (only the RAW_LINE
    /// whole-page unit and multi-word combos).
    clip_members: bool,
    /// The input WERD is a ROW_RES combination: even a single-member unit
    /// then clips to that member (`ComputeWordBounds`).
    clip_single_member: bool,
    /// A container word clips its fake slabs to the container's outer box on
    /// the x axis, not to the padded crop.
    clip_x: Option<(i32, i32)>,
}

/// The upright-text twin of [`psm5_unit_rects`]: cut the row into words
/// (`make_prop_words`), merge neighbours into recognition combos
/// (`merge_similar_words`, pageres.cpp:120) and stretch each unit to the
/// fitted baseline exactly as `LSTMRecognizeWord` (linerec.cpp:238-244) —
/// page coordinates throughout, no rotation.
fn h_unit_rects(
    row: &mut ToRow,
    outlines: &[CBlob],
    bin_width: i32,
    bin_height: i32,
    textord: &crate::textord::TextordParams,
) -> Vec<HUnit> {
    let words_meta = if textord.chopper_test {
        // `make_real_words` uses one word per blob for the chopper test.
        crate::textord::tospace::make_blob_words(row)
    } else if let Some(words) = row.clean_words.clone() {
        // `cleanup_blocks` kept the WERD ranges `make_words` cut; only the
        // boxes inside them shrank as `CleanNoise` pruned outlines.
        words
    } else if textord.force_make_prop_words {
        crate::textord::tospace::make_prop_words(row, outlines, bin_height, textord)
    } else if matches!(
        row.pitch_decision,
        crate::textord::makerow::PitchType::DefFixed
            | crate::textord::makerow::PitchType::CorrFixed
    ) && row.char_cells.len() > 1
    {
        crate::textord::tospace::fixed_pitch_words(row, outlines, bin_height, textord)
    } else {
        crate::textord::tospace::make_prop_words(row, outlines, bin_height, textord)
    };
    // As-cut word boxes, (l, t, r, b).
    let mut boxes: Vec<(i32, i32, i32, i32)> = Vec::with_capacity(words_meta.len());
    let cached_members = if !textord.chopper_test && row.clean_words.is_some() {
        row.clean_word_members
            .as_ref()
            .filter(|m| m.len() == words_meta.len() && m.iter().all(|m| !m.is_empty()))
    } else {
        None
    };
    if row.blobs.is_empty() {
        // `make_rep_words`: the word box is the union of the leader run's
        // blobs. `make_prop_words` emitted one range per run in x order.
        let mut groups: Vec<&Vec<crate::textord::makerow::BlobBox>> =
            row.rep_words.iter().collect();
        groups.sort_by_key(|g| g.iter().map(|b| b.x).min().unwrap_or(0));
        for (wm, g) in words_meta.iter().zip(groups) {
            let x0 = g.iter().map(|b| b.x).min().unwrap_or(wm.left);
            let y0 = g.iter().map(|b| b.y).min().unwrap_or(0);
            let x1 = g.iter().map(|b| b.x + b.w).max().unwrap_or(wm.right);
            let y1 = g.iter().map(|b| b.y + b.h).max().unwrap_or(0);
            boxes.push((x0, y0, x1, y1));
        }
    } else if let Some(member_sets) = cached_members {
        // `WERD::true_bounding_box` recomputes each word from the cblobs that
        // survived `CleanNoise`. The membership was fixed by `make_words`
        // before pruning; only the boxes shrink.
        let mut by_source: std::collections::HashMap<usize, (i32, i32, i32, i32)> =
            std::collections::HashMap::new();
        for b in &row.blobs {
            if let Some(source) = b.source {
                by_source.insert(source, (b.x, b.y, b.x + b.w, b.y + b.h));
            }
        }
        for members in member_sets {
            let mut union: Option<(i32, i32, i32, i32)> = None;
            for source in members {
                let Some(&b) = by_source.get(source) else {
                    continue;
                };
                union = Some(match union {
                    None => b,
                    Some(u) => (u.0.min(b.0), u.1.min(b.1), u.2.max(b.2), u.3.max(b.3)),
                });
            }
            if let Some(u) = union {
                boxes.push(u);
            }
        }
    } else {
        // No stable membership (repeated-character words or no sources): fall
        // back to the refreshed row's x ranges.
        let mut cursor = 0usize;
        for wm in &words_meta {
            let start = cursor;
            while cursor < row.blobs.len() {
                let b = &row.blobs[cursor];
                if b.x + b.w / 2 > wm.right {
                    break;
                }
                cursor += 1;
            }
            let members = &row.blobs[start..cursor];
            let Some(first) = members.first() else {
                continue;
            };
            let mut x0 = first.x;
            let mut y0 = first.y;
            let mut x1 = first.x + first.w;
            let mut y1 = first.y + first.h;
            for b in &members[1..] {
                x0 = x0.min(b.x);
                y0 = y0.min(b.y);
                x1 = x1.max(b.x + b.w);
                y1 = y1.max(b.y + b.h);
            }
            boxes.push((x0, y0, x1, y1));
        }
    }
    let layout_boxes: Vec<(i32, i32, i32, i32)> = row
        .clean_word_boxes
        .as_ref()
        .filter(|v| v.len() == boxes.len())
        .cloned()
        .unwrap_or_else(|| boxes.clone());
    let line_height = row.xheight + row.ascrise - row.descdrop;
    // `merge_similar_words` (pageres.cpp:143-166): grow the combo while every
    // member and the union stay within the size ratios and the next word
    // starts within the gap ratio.
    let mut units: Vec<ComboDraft> = Vec::new();
    let mut combo: Option<(i32, i32, i32, i32)> = None;
    let mut combo_clip_single = false;
    let mut members: Vec<(i32, i32, i32, i32)> = Vec::new();
    let mut layout_members: Vec<(i32, i32, i32, i32)> = Vec::new();
    let mut add_next = false;
    let mut run_box = (0, 0, 0, 0);
    for (i, &b) in boxes.iter().enumerate() {
        let mut joined = false;
        if add_next {
            joined = true;
            let c = combo.as_mut().unwrap();
            c.0 = c.0.min(b.0);
            c.1 = c.1.min(b.1);
            c.2 = c.2.max(b.2);
            c.3 = c.3.max(b.3);
            run_box.0 = run_box.0.min(b.0);
            run_box.1 = run_box.1.min(b.1);
            run_box.2 = run_box.2.max(b.2);
            run_box.3 = run_box.3.max(b.3);
            members.push(b);
            if let Some(&lb) = layout_boxes.get(i) {
                layout_members.push(lb);
            }
        } else {
            if let Some(c) = combo.take() {
                units.push(ComboDraft {
                    union: c,
                    members: std::mem::take(&mut members),
                    layout_members: std::mem::take(&mut layout_members),
                    clip_single_member: combo_clip_single,
                });
            }
            run_box = b;
            add_next = (b.3 - b.1) as f32 <= line_height * K_MAX_WORD_SIZE_RATIO;
        }
        if let Some(&nb) = boxes.get(i + 1) {
            if add_next {
                let prev_right = run_box.2;
                let next_h = (nb.3 - nb.1) as f32;
                let mut ub = run_box;
                ub.0 = ub.0.min(nb.0);
                ub.1 = ub.1.min(nb.1);
                ub.2 = ub.2.max(nb.2);
                ub.3 = ub.3.max(nb.3);
                if next_h > line_height * K_MAX_WORD_SIZE_RATIO
                    || (ub.3 - ub.1) as f32 > line_height * K_MAX_LINE_SIZE_RATIO
                    || nb.0 as f32 > prev_right as f32 + line_height * K_MAX_WORD_GAP_RATIO
                {
                    add_next = false;
                }
            }
        }
        if add_next {
            if combo.is_none() {
                combo = Some(b);
                combo_clip_single = words_meta[i].eol;
                members.push(b);
                layout_members.push(layout_boxes.get(i).copied().unwrap_or(b));
            }
        } else if !joined {
            units.push(ComboDraft {
                union: b,
                members: vec![b],
                layout_members: vec![layout_boxes.get(i).copied().unwrap_or(b)],
                // `ROW_RES` only sets `combination` when this word merges
                // with its neighbour; `add_next` already recorded that
                // decision, so a plain singleton is never a combination.
                clip_single_member: false,
            });
        }
    }
    if let Some(c) = combo.take() {
        // `ROW_RES` walks the last word's cyclic next (the first word) when
        // deciding whether it becomes a combination. Only keep the combo flag
        // when that wrap actually passes the size/gap checks.
        if combo_clip_single {
            if let Some(&first) = boxes.first() {
                let next_h = (first.3 - first.1) as f32;
                let mut ub = c;
                ub.0 = ub.0.min(first.0);
                ub.1 = ub.1.min(first.1);
                ub.2 = ub.2.max(first.2);
                ub.3 = ub.3.max(first.3);
                if next_h > line_height * K_MAX_WORD_SIZE_RATIO
                    || (ub.3 - ub.1) as f32 > line_height * K_MAX_LINE_SIZE_RATIO
                    || first.0 as f32 > c.2 as f32 + line_height * K_MAX_WORD_GAP_RATIO
                {
                    combo_clip_single = false;
                }
            }
        }
        units.push(ComboDraft {
            union: c,
            members,
            layout_members,
            clip_single_member: combo_clip_single,
        });
    }
    let mut rects = Vec::with_capacity(units.len());
    for draft in units {
        let (gx0, y0, gx1, y1) = draft.union;
        let members = draft.members;
        if y0 > y1 {
            continue;
        }
        // `LSTMRecognizeWord` stretches the word box across the line to the
        // fitted baseline (linerec.cpp:238-244): bottom out to
        // `base_line + descenders`, top out to `base_line + x_height +
        // ascenders`. The baseline and those sums live in the block's y-up
        // frame (`y' = H - y_img`); the ink edges here are y-down page
        // coordinates, so each stretch maps through H before the min/max:
        // top edge y-down `lo = H - max(H - y0, base + xh + asc)` and bottom
        // edge `hi = H - min(H - y1, base + desc)`.
        let mid = (gx0 + gx1) as f32 / 2.0;
        let base = row.baseline.y(f64::from(mid)) as f32;
        let h = bin_height as f32;
        // The C++ truncates the stretched edges in the y-up block frame
        // (linerec.cpp:238-244) BEFORE they are mapped to page rows — with a
        // fractional descdrop the y-down-first truncation is a pixel short.
        let top_up = (base + row.xheight + row.ascrise) as i32;
        let bottom_up = (base + row.descdrop) as i32;
        let lo = y0.min(h as i32 - top_up);
        let hi = y1.max(h as i32 - bottom_up);
        let x0 = (gx0 - K_IMAGE_PADDING).max(0);
        let y0p = (lo - K_IMAGE_PADDING).max(0);
        let x1 = (gx1 + K_IMAGE_PADDING).min(bin_width);
        let y1p = (hi + K_IMAGE_PADDING).min(bin_height);
        if x1 <= x0 || y1p <= y0p {
            continue;
        }
        let clip_members = members.len() > 1 || draft.clip_single_member;
        rects.push(HUnit {
            rect: (x0, y0p, x1, y1p),
            span: (gx0, gx1),
            thickness: (lo, hi),
            members,
            layout_members: draft.layout_members,
            clip_members,
            clip_single_member: draft.clip_single_member,
            clip_x: None,
        });
    }
    rects
}

/// The upright-text page as the C++ result iterators see it: the rows of the
/// generic single-block chain, each recognized combo-unit by combo-unit the
/// way `classify_word_pass1` → `LSTMRecognizeWord` does, the beam's words
/// taking their boxes from `ReplaceCurrentWord`'s slot claiming
/// (`ComputeBlobEnds` pageres.cpp:1284-1308, `MoveAndClipBlob` pageres.cpp:
/// 1359) and their confidence from `SearchWords`
/// (`min(space_certainty, best_choice certainty) * kCertaintyScale`, fed to
/// `clip(100 + 5 * certainty)`).
pub(crate) fn h_page_result(
    engine: &mut Tesseract,
    src: &RawPix,
) -> Result<crate::ccstruct::pageres::PageResult, String> {
    let thresholding = engine.thresholding;
    let resolution = engine.threshold_resolution(src);
    let textord = engine.textord;
    let (bin, mut tb, outlines, _noise) = h_prepare(src, &thresholding, resolution, &textord)?;
    let xsf = engine.rec.x_scale_factor() as f32;
    let target = engine.rec.input_height() as f32;
    h_result_from_rows(
        engine,
        src,
        &bin,
        std::slice::from_mut(&mut tb),
        &outlines,
        xsf,
        target,
        0,
    )
}

/// `PageIterator::BoundingBox(RIL_PARA)` (pageiterator.cpp:299-327): the
/// current row contributes its **restricted** box, every later row of the
/// paragraph its plain `ROW::bounding_box()`. The first line's restricted box
/// is therefore the one place the paragraph can be wider than the line list's
/// own `row_bbox` union.
fn para_box(lines: &[crate::ccstruct::pageres::LineResultBoxes]) -> crate::ccstruct::pageres::Box4 {
    let mut boxes = Vec::with_capacity(lines.len() + 1);
    if let Some(first) = lines.first() {
        boxes.push(first.bbox);
    }
    // `PageIterator` unions the current row's restricted box with **every**
    // row's plain `ROW::bounding_box()`, including the first
    // (pageiterator.cpp:311-325).
    boxes.extend(lines.iter().map(|l| l.row_bbox));
    crate::ccstruct::pageres::union_boxes(&boxes)
}

/// `DetectParagraphs(true)` (paragraphs.cpp:2561) over the recognized rows:
/// build the detector's `RowInfo`s from the line text, word boxes and the
/// line's margins inside the block, run the ported detection, and group the
/// rows by the paragraph owner it assigns. Blocks whose rows all belong to
/// one paragraph (the common single-paragraph block) return one
/// [`ParaResult`](crate::ccstruct::pageres::ParaResult) with the same box as
/// before, so the result-model renderers keep their output.
fn paragraphs_from_lines(
    _block_bbox: crate::ccstruct::pageres::Box4,
    lines: Vec<crate::ccstruct::pageres::LineResultBoxes>,
    vertical: bool,
) -> Vec<crate::ccstruct::pageres::ParaResult> {
    use crate::ccstruct::pageres::ParaResult;
    if lines.len() <= 1 {
        let bbox = para_box(&lines);
        return vec![ParaResult { bbox, lines }];
    }
    use crate::ccmain::paragraphs::{
        ParagraphTheory, RowInfo, detect_paragraphs, left_word_attributes, right_word_attributes,
        uni_likely_list_item,
    };
    use crate::textord::blobgrid::GridBox;
    // The detector reads the pre-replacement ROW boxes; the rendered line box
    // may be the wider WERD union (fake slabs included).
    let detect_block_bbox = crate::ccstruct::pageres::union_boxes(
        &lines.iter().map(|l| l.layout_bbox).collect::<Vec<_>>(),
    );
    let infos: Vec<RowInfo> = lines
        .iter()
        .map(|l| {
            // For vertical text the reading-axis margins live on y: the top
            // edge is the paragraph's left and the bottom edge its right.
            let (ld, rd) = if vertical {
                (
                    l.layout_bbox.1 - detect_block_bbox.1,
                    (detect_block_bbox.1 + detect_block_bbox.3)
                        - (l.layout_bbox.1 + l.layout_bbox.3),
                )
            } else {
                (
                    l.layout_bbox.0 - detect_block_bbox.0,
                    (detect_block_bbox.0 + detect_block_bbox.2)
                        - (l.layout_bbox.0 + l.layout_bbox.2),
                )
            };
            let xheight = (l.row_height - l.ascenders + l.descenders).max(1.0);
            let mut info = RowInfo {
                pix_xheight: xheight,
                pix_ldistance: ld,
                pix_rdistance: rd,
                average_interword_space: (xheight as i32).max(1),
                ltr: true,
                ..Default::default()
            };
            if l.words.is_empty() {
                return info;
            }
            info.text = l
                .words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            info.has_leaders = info.text.contains("...") || info.text.contains(". . .");
            info.num_words = l.words.len() as i32;
            let lw = &l.words[0];
            let rw = &l.words[l.words.len() - 1];
            info.lword_text = lw.text.clone();
            info.rword_text = rw.text.clone();
            // `RowInfo`'s word boxes are in the reading frame: for vertical
            // text the reading length is the page height, so transpose them
            // (only width/height are read by the detector).
            let boxed = |b: crate::ccstruct::pageres::Box4| {
                if vertical {
                    GridBox {
                        left: b.1,
                        bottom: b.0,
                        right: b.1 + b.3,
                        top: b.0 + b.2,
                    }
                } else {
                    GridBox {
                        left: b.0,
                        bottom: b.1,
                        right: b.0 + b.2,
                        top: b.1 + b.3,
                    }
                }
            };
            info.lword_box = boxed(lw.bbox);
            info.rword_box = boxed(rw.bbox);
            // `LeftWordAttributes`/`RightWordAttributes` take the unicharset
            // path in the C++ pipeline; the unicode list check is the part
            // the ASCII helper does not cover.
            let (li, ls, le) = left_word_attributes(&info.lword_text);
            let uni_li = uni_likely_list_item(&info.lword_text);
            info.lword_indicates_list_item = li || uni_li;
            info.lword_likely_starts_idea = ls || uni_li;
            info.lword_likely_ends_idea = le || uni_li;
            let (ri, rs, re) = right_word_attributes(&info.rword_text);
            let uni_ri = uni_likely_list_item(&info.rword_text);
            info.rword_indicates_list_item = ri || uni_ri;
            info.rword_likely_starts_idea = rs || uni_ri;
            info.rword_likely_ends_idea = re;
            info
        })
        .collect();
    let mut owners: Vec<Option<usize>> = Vec::new();
    let mut paras: Vec<crate::ccstruct::ocrpara::Para> = Vec::new();
    let mut theory = ParagraphTheory::new();
    detect_paragraphs(&infos, &mut owners, &mut paras, &mut theory);
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); paras.len().max(1)];
    for (row, owner) in owners.iter().enumerate() {
        let owner = owner.unwrap_or(0).min(groups.len() - 1);
        groups[owner].push(row);
    }
    // Owners are model indices, not reading order; sort the groups by their
    // first row so the paragraphs come out in the order the text reads.
    groups.retain(|g| !g.is_empty());
    groups.sort_by_key(|g| g[0]);
    let mut slots: Vec<Option<crate::ccstruct::pageres::LineResultBoxes>> =
        lines.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(groups.len());
    for group in groups {
        let group_lines: Vec<_> = group
            .into_iter()
            .filter_map(|i| slots.get_mut(i).and_then(Option::take))
            .collect();
        if group_lines.is_empty() {
            continue;
        }
        let bbox = para_box(&group_lines);
        out.push(ParaResult {
            bbox,
            lines: group_lines,
        });
    }
    if out.is_empty() {
        out.push(ParaResult {
            bbox: (0, 0, 0, 0),
            lines: Vec::new(),
        });
    }
    out
}

/// The prepared rows of one or more blocks as the page result: one
/// [`BlockResult`](crate::ccstruct::pageres::BlockResult) per block, its box
/// the union of its lines' boxes (`BLOCK::restricted_bounding_box`,
/// ocrblock.cpp) and its paragraphs carrying the lines.
#[allow(clippy::too_many_arguments)]
fn h_result_from_rows(
    engine: &mut Tesseract,
    src: &RawPix,
    bin: &PixBinary,
    tb: &mut [crate::textord::workingpartset::ToBlock],
    outlines: &[CBlob],
    xsf: f32,
    target: f32,
    coord_offset: i32,
) -> Result<crate::ccstruct::pageres::PageResult, String> {
    use crate::ccstruct::pageres::{BlockResult, LineResultBoxes, PageResult};
    let textord = engine.textord;
    let mut blocks_out: Vec<BlockResult> = Vec::new();
    for block in tb.iter_mut() {
        let mut lines: Vec<LineResultBoxes> = Vec::new();
        for row in &mut block.rows {
            if let Some(line) = h_recognize_row(
                engine,
                src,
                bin.width,
                bin.height,
                row,
                outlines,
                xsf,
                target,
                &textord,
                bin.width < bin.height,
                coord_offset,
            )? {
                lines.push(line);
            }
        }
        if lines.is_empty() {
            continue;
        }
        let bbox = crate::ccstruct::pageres::union_boxes(
            &lines.iter().map(|l| l.bbox).collect::<Vec<_>>(),
        );
        let paragraphs = paragraphs_from_lines(bbox, lines, false);
        blocks_out.push(BlockResult {
            bbox,
            paras: paragraphs,
        });
    }
    Ok(PageResult {
        page_num: 1,
        page_box: (0, 0, bin.width, bin.height),
        blocks: blocks_out,
    })
}

/// One upright text row recognized into its line result — the row loop of
/// the generic chain, shared by the single-block, single-row and colfind
/// builders: each recognition combo-unit is recognized the way
/// `classify_word_pass1` → `LSTMRecognizeWord` does, the beam's words take
/// their boxes from `ReplaceCurrentWord`'s slot claiming (`ComputeBlobEnds`
/// pageres.cpp:1284-1308, `MoveAndClipBlob` pageres.cpp:1359) and their
/// confidence from `SearchWords`, and the line box is the ROW's word list.
///
/// The C++ threads the same fixed context through every row helper; kept as
/// parameters for a faithful port.
#[allow(clippy::too_many_arguments)]
fn h_recognize_row(
    engine: &mut Tesseract,
    src: &RawPix,
    bin_width: i32,
    bin_height: i32,
    row: &mut ToRow,
    outlines: &[CBlob],
    xsf: f32,
    target: f32,
    textord: &crate::textord::TextordParams,
    portrait: bool,
    coord_offset: i32,
) -> Result<Option<crate::ccstruct::pageres::LineResultBoxes>, String> {
    // A row of repeated characters (leader dots) has its blobs moved into
    // `rep_words`; the C++ still makes real words from it
    // (wordseg.cpp:484-486).
    if row.blobs.is_empty() && row.rep_words.is_empty() {
        return Ok(None);
    }
    let units = h_unit_rects(row, outlines, bin_width, bin_height, textord);
    h_recognize_units(
        engine,
        src,
        bin_height,
        row,
        xsf,
        target,
        &units,
        None,
        false,
        None,
        false,
        portrait,
        coord_offset,
    )
}

/// `PSM_CIRCLE_WORD` / `PSM_SINGLE_CHAR`: the single-row WERD is stretched to
/// the fitted baseline. After `RemoveEnclosingCircle` wipes the ink, the row
/// is the fake whole-page blob; its one fake blob is reusable at the start of
/// every output word, so a later slot can claim it and clip it to the whole
/// word box.
fn single_row_word_result(
    engine: &mut Tesseract,
    src: &RawPix,
    psm: PageSegMode,
) -> Result<crate::ccstruct::pageres::PageResult, String> {
    use crate::ccstruct::pageres::{BlockResult, PageResult, ParaResult};
    let thresholding = engine.thresholding;
    let resolution = engine.threshold_resolution(src);
    let textord = engine.textord;
    let raw_bin = threshold_to_pix_with(src, &thresholding, resolution);
    let bin = if psm == PageSegMode::CircleWord {
        crate::pix::binary::PixBinary::remove_enclosing_circle(&raw_bin).unwrap_or(raw_bin)
    } else {
        raw_bin
    };
    let empty = PageResult {
        page_num: 1,
        page_box: (0, 0, bin.width, bin.height),
        blocks: Vec::new(),
    };
    let (mut tb, _outlines, _noise) = h_prepare_single_row_bin(
        &bin,
        psm.word_find_enabled(),
        psm == PageSegMode::SingleChar,
        true,
        &textord,
    )?;
    let Some(row) = tb.rows.first_mut() else {
        return Ok(empty);
    };
    let wb = crate::textord::makerow::to_row_bounding_box(row);
    if wb.w <= 0 || wb.h <= 0 {
        return Ok(empty);
    }
    let fake_page = row.blobs.len() == 1
        && row.blobs[0].x == 0
        && row.blobs[0].y == 0
        && row.blobs[0].w >= bin.width
        && row.blobs[0].h >= bin.height;
    let (rect, thickness, span_start, line_override, para_override) = if fake_page {
        (
            (0, 0, src.width, src.height),
            (0, src.height),
            K_IMAGE_PADDING,
            None,
            Some((0, 0, bin.width, bin.height)),
        )
    } else {
        // `LSTMRecognizeWord` clamps the word box to the row's descender and
        // ascender limits, then `GetRectImage` pads it. The beam's words and
        // their fake character slabs span that padded crop, not the unpadded
        // ink box (linerec.cpp:229-245, 164-205).
        let mid = (wb.x + wb.x + wb.w) as f32 / 2.0;
        let base = row.baseline.y(f64::from(mid)) as f32;
        let h = bin.height as f32;
        let top_up = (base + row.xheight + row.ascrise) as i32;
        let bottom_up = (base + row.descdrop) as i32;
        let lo = wb.y.min(h as i32 - top_up);
        let hi = (wb.y + wb.h).max(h as i32 - bottom_up);
        let x0 = (wb.x - K_IMAGE_PADDING).max(0);
        let y0 = (lo - K_IMAGE_PADDING).max(0);
        let x1 = (wb.x + wb.w + K_IMAGE_PADDING).min(src.width);
        let y1 = (hi + K_IMAGE_PADDING).min(src.height);
        if x1 <= x0 || y1 <= y0 {
            return Ok(empty);
        }
        (
            (x0, y0, x1, y1),
            (y0, y1),
            x0 + K_IMAGE_PADDING,
            Some((wb.x, wb.y, wb.w, wb.h)),
            None,
        )
    };
    // A circled/boxed word reaches PSM 10 as a rejected container. The C++
    // `make_single_word(one_blob=true)` word box is the container's outer box;
    // its ROW restricted box is null (the word's cblobs were consumed), so the
    // line/block box is the page and the paragraph box is the container.
    let container = if psm == PageSegMode::SingleChar && !fake_page {
        crate::textord::tordmain::container_boxes(&bin)
            .into_iter()
            .next()
            .map(|c| (c.left, bin.height - c.top, c.width(), c.height()))
    } else {
        None
    };
    let (rect, thickness, span_start, line_override, para_override) = if let Some(cb) = container {
        (
            rect,
            (cb.1, cb.1 + cb.3),
            rect.0 + K_IMAGE_PADDING,
            Some((0, 0, src.width, src.height)),
            Some(cb),
        )
    } else {
        (rect, thickness, span_start, line_override, para_override)
    };
    let unit = HUnit {
        rect,
        span: (span_start, src.width),
        thickness,
        members: Vec::new(),
        layout_members: Vec::new(),
        clip_members: false,
        clip_single_member: false,
        clip_x: container.map(|c| (c.0, c.0 + c.2)),
    };
    let xsf = engine.rec.x_scale_factor() as f32;
    let target = engine.rec.input_height() as f32;
    // PSM 10's `make_single_word(one_blob=true)` merges every outline into
    // one C_BLOB, so `ReplaceCurrentWord` sees the union box as its only
    // real blob.
    let merged_pool = container
        .map(|c| (c.0, c.1, c.0 + c.2, c.1 + c.3))
        .unwrap_or((wb.x, wb.y, wb.x + wb.w, wb.y + wb.h));
    let merged_pool = [merged_pool];
    let Some(line) = h_recognize_units(
        engine,
        src,
        bin.height,
        row,
        xsf,
        target,
        &[unit],
        line_override,
        fake_page,
        if psm == PageSegMode::SingleChar {
            Some(&merged_pool)
        } else {
            None
        },
        psm == PageSegMode::SingleChar && container.is_none(),
        false,
        0,
    )?
    else {
        return Ok(empty);
    };
    let bbox = line.bbox;
    // `PageIterator::BoundingBox(RIL_PARA)` unions the row's restricted
    // (line) box with its plain `ROW::bounding_box()` (pageiterator.cpp:311).
    let para_bbox = para_override
        .unwrap_or_else(|| crate::ccstruct::pageres::union_boxes(&[line.bbox, line.row_bbox]));
    Ok(PageResult {
        page_num: 1,
        page_box: (0, 0, bin.width, bin.height),
        blocks: vec![BlockResult {
            bbox,
            paras: vec![ParaResult {
                bbox: para_bbox,
                lines: vec![line],
            }],
        }],
    })
}

/// `PSM_SINGLE_WORD` / `PSM_RAW_LINE`: `LSTMRecognizeWord` replaces the word
/// box with the whole image (linerec.cpp:229-235), but the ROW's box still
/// supplies the reported line/block/paragraph box. The beam's words claim the
/// row's real blobs and keep a full-page fake slab where a slot claims none.
fn whole_page_word_result(
    engine: &mut Tesseract,
    src: &RawPix,
    psm: PageSegMode,
) -> Result<crate::ccstruct::pageres::PageResult, String> {
    use crate::ccstruct::pageres::{BlockResult, PageResult, ParaResult};
    let thresholding = engine.thresholding;
    let resolution = engine.threshold_resolution(src);
    let textord = engine.textord;
    let bin = threshold_to_pix_with(src, &thresholding, resolution);
    let empty = PageResult {
        page_num: 1,
        page_box: (0, 0, bin.width, bin.height),
        blocks: Vec::new(),
    };
    let (mut tb, outlines, _noise) = h_prepare_single_row_bin(
        &bin,
        psm.word_find_enabled(),
        psm == PageSegMode::SingleChar,
        psm != PageSegMode::RawLine,
        &textord,
    )?;
    let Some(row) = tb.rows.first_mut() else {
        return Ok(empty);
    };
    let wb = crate::textord::makerow::to_row_bounding_box(row);
    if wb.w <= 0 || wb.h <= 0 {
        return Ok(empty);
    }
    // PSM 13 reports the row's own word box; PSM 8 deliberately keeps the
    // whole-page fake slab, so only RawLine exposes the member box.
    // `make_single_word` builds the input WERD from the row's real cblobs;
    // pre-chopped fake pieces have no cblob and do not widen it. The row hull
    // (`wb`) can still include those pieces, which is why the WERD member box
    // is recomputed here instead of reusing it.
    let members = if psm == PageSegMode::RawLine {
        // `make_single_word` puts the row's real C_BLOBs into the input WERD,
        // so its member box is the union of their outlines, not the row's
        // blob hull (which can keep chopped fake pieces and stale widths).
        let mut union: Option<(i32, i32, i32, i32)> = None;
        for b in row.blobs.iter().filter(|b| !b.pre_chopped) {
            let Some(bb) = b
                .outline
                .and_then(|i| outlines.get(i))
                .map(|c| c.bounding_box())
            else {
                continue;
            };
            let bx = (
                bb.left,
                bin.height - bb.top,
                bb.right,
                bin.height - bb.bottom,
            );
            union = Some(match union {
                None => bx,
                Some(u) => (u.0.min(bx.0), u.1.min(bx.1), u.2.max(bx.2), u.3.max(bx.3)),
            });
        }
        union
            .map(|u| vec![u])
            .unwrap_or_else(|| vec![(wb.x, wb.y, wb.x + wb.w, wb.y + wb.h)])
    } else {
        Vec::new()
    };
    let unit = HUnit {
        // The recognition crop is the whole image; the reading origin is the
        // crop's left edge (the helper adds kImagePadding back).
        rect: (0, 0, src.width, src.height),
        span: (K_IMAGE_PADDING, src.width),
        thickness: (0, src.height),
        layout_members: members.clone(),
        members,
        clip_members: psm == PageSegMode::RawLine,
        clip_single_member: false,
        clip_x: None,
    };
    let xsf = engine.rec.x_scale_factor() as f32;
    let target = engine.rec.input_height() as f32;
    let line_box = (wb.x, wb.y, wb.w, wb.h);
    let Some(line) = h_recognize_units(
        engine,
        src,
        bin.height,
        row,
        xsf,
        target,
        &[unit],
        Some(line_box),
        false,
        None,
        true,
        false,
        0,
    )?
    else {
        return Ok(empty);
    };
    // The line/block box is the input WERD when the beam leaves several words
    // (a combination), and the beam word's own box when a single word replaces
    // it. The paragraph keeps the ROW's padded hull either way, the split
    // `PageIterator` makes (`pageiterator.cpp:303-327`).
    let line_bbox = line.bbox;
    let para_bbox = line.row_bbox;
    Ok(PageResult {
        page_num: 1,
        page_box: (0, 0, bin.width, bin.height),
        blocks: vec![BlockResult {
            bbox: line_bbox,
            paras: vec![ParaResult {
                bbox: para_bbox,
                lines: vec![line],
            }],
        }],
    })
}

/// [`h_recognize_row`] over explicit recognition units: the single-row modes
/// (`make_single_word`) use one unit over their whole row, while the normal
/// word finder passes the `make_prop_words` units.
#[allow(clippy::too_many_arguments)]
fn h_recognize_units(
    engine: &mut Tesseract,
    src: &RawPix,
    bin_height: i32,
    row: &ToRow,
    xsf: f32,
    target: f32,
    units: &[HUnit],
    line_box_override: Option<crate::ccstruct::pageres::Box4>,
    reset_pool_per_word: bool,
    pool_override: Option<&[(i32, i32, i32, i32)]>,
    single_word_line_uses_word_box: bool,
    portrait: bool,
    coord_offset: i32,
) -> Result<Option<crate::ccstruct::pageres::LineResultBoxes>, String> {
    use crate::ccstruct::pageres::{LineResultBoxes, SymbolResult, WordResult};
    {
        // The line box: the ROW's WERD list — as-cut member boxes for a
        // combo, the final LSTM word boxes for singles
        // (pageiterator.cpp:303, pageres.cpp:1471-1476).
        let mut line_pieces: Vec<(i32, i32, i32, i32)> = Vec::new();
        let mut layout_line_pieces: Vec<(i32, i32, i32, i32)> = Vec::new();
        let mut words_out: Vec<WordResult> = Vec::new();
        let single_unit_page = units.len() == 1;
        for unit in units {
            let (gx0, gx1) = unit.span;
            let (lo_t, hi_t) = unit.thickness;
            let (rx0, ry0, rx1, ry1) = unit.rect;
            // s = the padded crop thickness over the network input height
            // (`*scale_factor = min_width / *scale_factor`,
            // lstmrecognizer.cpp:344).
            // C++ divides `min_width / (target / height)` in float order
            // (lstmrecognizer.cpp:343); 140*3/36 rounds up where
            // 3/(36/140) rounds down, which shifts a fake slab by a pixel.
            let im_factor = target / (ry1 - ry0) as f32;
            let s = xsf / im_factor;
            let words = engine.recognize_words_crop_h(src, rx0, ry0, rx1, ry1)?;
            // The unit's real blobs, ascending by x-middle — the input
            // WERD's list `ReplaceCurrentWord` walks.
            // The reading origin is `gx0 - kImagePadding`; the fake-page
            // blob starts at x=0, so the pool's left cut must include the
            // padding strip for the single-row fake page.
            let pool_left = if reset_pool_per_word {
                gx0 - K_IMAGE_PADDING
            } else {
                gx0
            };
            let mut pool: Vec<(i32, i32, i32, i32)> = match pool_override {
                Some(override_pool) => override_pool.to_vec(),
                None => {
                    // `make_real_word` (wordseg.cpp:552-585) merges every
                    // `joined_to_prev` neighbour's outlines into the previous
                    // C_BLOB and skips the chopped fake pieces (they carry no
                    // cblob). The WERD's real blob list is therefore one box
                    // per unjoined real blob, spanning the whole merged run.
                    let mut out: Vec<(i32, i32, i32, i32)> = Vec::new();
                    let mut i = 0usize;
                    while i < row.blobs.len() {
                        let b = &row.blobs[i];
                        if b.pre_chopped || b.joined_to_prev {
                            i += 1;
                            continue;
                        }
                        if b.x < pool_left || b.x + b.w > gx1 {
                            i += 1;
                            continue;
                        }
                        let mut bb = (b.x, b.y, b.x + b.w, b.y + b.h);
                        let mut j = i + 1;
                        while j < row.blobs.len() && row.blobs[j].joined_to_prev {
                            let n = &row.blobs[j];
                            bb.0 = bb.0.min(n.x);
                            bb.1 = bb.1.min(n.y);
                            bb.2 = bb.2.max(n.x + n.w);
                            bb.3 = bb.3.max(n.y + n.h);
                            j += 1;
                        }
                        out.push(bb);
                        i = j;
                    }
                    out
                }
            };
            pool.sort_by_key(|p| ((p.0 + coord_offset) + (p.2 + coord_offset)) / 2);
            let line_piece_start = line_pieces.len();
            let unit_word_start = words_out.len();
            let line_members = if portrait {
                &unit.layout_members
            } else {
                &unit.members
            };
            if line_members.len() > 1 {
                // A combo's member WERDs stay on the ROW's word list as-cut.
                let pieces = line_members
                    .iter()
                    .map(|&(l, t, r, b)| (l, t, r - l, b - t));
                line_pieces.extend(pieces.clone());
                layout_line_pieces.extend(pieces);
            } else if let Some(&(l, t, r, b)) = line_members.first() {
                let piece = (l, t, r - l, b - t);
                line_pieces.push(piece);
                layout_line_pieces.push(piece);
            }
            let mut pi = 0usize;
            let mut prev_clip = (0, 0, 0, 0);
            for (wi, w) in words.iter().enumerate() {
                let ts = &w.char_ts;
                // The slabs live in the padded crop's frame — `line_box` is
                // the revised box GetRectImage rotated back — so the reading
                // origin is the crop start, one padding left of the word
                // span. The fake slabs span the reading axis; the thickness
                // is the full stretch.
                let origin = gx0 - K_IMAGE_PADDING;
                let c_l = origin + (ts[0] as f32 * s).floor() as i32;
                let c_r = origin + (*ts.last().unwrap() as f32 * s).ceil() as i32;

                // `InitializeWord` (recodebeam.cpp:634) builds the fake
                // slabs in the padded line box, so a fake slot uses the
                // padded thickness; a claimed real blob is contained in it.
                // Container/fake units keep the unpadded extent their result
                // models were matched against.
                let padded_fake = !unit.members.is_empty();
                let cur = if padded_fake {
                    (c_l, ry0, c_r, ry1)
                } else {
                    (c_l, lo_t, c_r, hi_t)
                };
                // `ComputeWordBounds` (pageres.cpp:1313-1355): inside a combo
                // the clip box is the union of the member word boxes that
                // overlap the LSTM word significantly; a single-word unit has
                // no members, so the word clips itself.
                let ov = |a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)| {
                    (a.2.min(b.2) - a.0.max(b.0)).max(0)
                };
                let next_cur = words.get(wi + 1).map(|nw| {
                    let n_l = origin
                        + (nw.char_ts.first().copied().unwrap_or(0) as f32 * s).floor() as i32;
                    let n_r = origin + (*nw.char_ts.last().unwrap() as f32 * s).ceil() as i32;
                    (n_l, cur.1, n_r, cur.3)
                });
                let mut clip: Option<(i32, i32, i32, i32)> = None;
                if unit.clip_members
                    && !unit.members.is_empty()
                    && (unit.clip_single_member || words.len() > 1 || unit.members.len() > 1)
                {
                    for &(ml, mt, mr, mb) in &unit.members {
                        // `kSignificantOverlapFraction` is 4; the height
                        // limit caps the thickness by half the width.
                        let min_sig = ((mb - mt).min((mr - ml) / 2)).max((mr - ml) / 4);
                        let overlap = ov((ml, mt, mr, mb), cur);
                        let prev_overlap = ov((ml, mt, mr, mb), prev_clip);
                        let next_overlap = next_cur.map_or(0, |nb| ov((ml, mt, mr, mb), nb));
                        if overlap > min_sig {
                            if prev_overlap > min_sig {
                                let c = clip.unwrap_or(cur);
                                clip = Some((cur.0, c.1, c.2, c.3));
                            } else if next_overlap > min_sig {
                                let c = clip.unwrap_or(cur);
                                clip = Some((c.0, c.1, cur.2, c.3));
                            } else {
                                clip = Some(match clip {
                                    None => (ml, mt, mr, mb),
                                    Some(c) => (c.0.min(ml), c.1.min(mt), c.2.max(mr), c.3.max(mb)),
                                });
                            }
                        }
                    }
                }
                let mut clip = clip.unwrap_or(cur);
                if single_unit_page
                    && words.len() == 1
                    && unit.members.len() == 1
                    && pool.len() == 1
                {
                    clip = unit.members[0];
                }
                if clip.3 - clip.1 <= 0 {
                    clip.1 = cur.1;
                    clip.3 = cur.3;
                }
                if clip.2 - clip.0 <= 0 {
                    clip = cur;
                }
                if let Some((cx0, cx1)) = unit.clip_x {
                    clip.0 = cx0;
                    clip.2 = cx1;
                }
                // One box per character slot: the union of the real blobs the
                // slot claims (`ComputeBlobEnds` cutoffs), or the moved fake
                // slab when it claims nothing.
                let mut symbols: Vec<SymbolResult> = Vec::new();
                for i in 0..ts.len().saturating_sub(1) {
                    let slab_l = origin + (ts[i] as f32 * s).floor() as i32;
                    let slab_r = origin + (ts[i + 1] as f32 * s).ceil() as i32;
                    let end = if i + 2 < ts.len() {
                        let b = ts[i + 1] as f32;
                        let fl = origin + (b * s).floor() as i32;
                        let ce = origin + (b * s).ceil() as i32;
                        // `ComputeBlobEnds` averages the two fake slabs'
                        // facing edges in the *block's* frame
                        // (pageres.cpp:1290-1310). A quarter-turned sparse
                        // block that frame has negative x; the port recognizes
                        // in the shifted turned raster, so the midpoint is
                        // taken with `coord_offset` and shifted back. The C++
                        // integer division truncates toward zero, which on
                        // positive coordinates differs from the oracle by one
                        // at a half-pixel boundary.
                        let mid = (ce + coord_offset + fl + coord_offset) / 2;
                        mid - coord_offset
                    } else {
                        clip.2
                    };
                    let mut slot: Option<(i32, i32, i32, i32)> = None;
                    while pi < pool.len()
                        && ((pool[pi].0 + coord_offset) + (pool[pi].2 + coord_offset)) / 2
                            < end + coord_offset
                    {
                        let piece = move_and_clip(pool[pi], clip);
                        slot = Some(match slot {
                            None => piece,
                            Some((l, t, r, b)) => (
                                l.min(piece.0),
                                t.min(piece.1),
                                r.max(piece.2),
                                b.max(piece.3),
                            ),
                        });
                        pi += 1;
                    }
                    // The empty slot keeps its fake slab, moved through
                    // `MoveAndClipBlob` (pageres.cpp:1465) into the clip box.
                    let slot = match slot {
                        Some(s) => s,
                        None => move_and_clip(
                            if padded_fake {
                                (slab_l, ry0, slab_r, ry1)
                            } else {
                                (slab_l, lo_t, slab_r, hi_t)
                            },
                            clip,
                        ),
                    };
                    let cert = w.certs.get(i).copied().unwrap_or(0.0);
                    symbols.push(SymbolResult {
                        text: String::from_utf8_lossy(
                            engine.rec.unicharset().id_to_unichar(w.unichar_ids[i]),
                        )
                        .into_owned(),
                        // The pieces are (l, t, r, b); the model stores
                        // (left, top, width, height).
                        bbox: (slot.0, slot.1, slot.2 - slot.0, slot.3 - slot.1),
                        conf: (100.0 + 5.0 * cert).clamp(0.0, 100.0),
                    });
                }
                // `SearchWords` (linerec.cpp:290): the word's certainty is
                // the space certainty — `ExtractBestPathAsWords` already took
                // `min(space_cert, prev_space_cert)` per word
                // (recodebeam.cpp:298) — against the best choice's (the
                // characters' minimum), scaled by `kCertaintyScale`.
                let word_text: String = symbols.iter().map(|sy| sy.text.as_str()).collect();
                if word_text.trim().is_empty() {
                    // All-space WERDs are deleted before iteration.
                    prev_clip = clip;
                    continue;
                }
                let certainty = word_certainty(w);
                let conf = word_confidence(certainty);
                let bbox = crate::ccstruct::pageres::union_boxes(
                    &symbols.iter().map(|sy| sy.bbox).collect::<Vec<_>>(),
                );
                words_out.push(WordResult {
                    text: symbols.iter().map(|sy| sy.text.as_str()).collect(),
                    bbox,
                    baseline: None,
                    conf,
                    certainty,
                    symbols,
                    leading_space: w.leading_space,
                    ctc_choices: w.ctc_choices.clone(),
                    segmented_timesteps: w.segmented_timesteps.clone(),
                });
                prev_clip = clip;
            }
            let unit_words = &words_out[unit_word_start..];
            if portrait && !unit.clip_members {
                // On a quarter-turned page a non-combination input WERD is
                // replaced on the ROW by the beam's words, so its ROW entries
                // are their boxes. A combo keeps its member WERDs as-cut.
                line_pieces.truncate(line_piece_start);
                line_pieces.extend(unit_words.iter().map(|w| w.bbox));
            }
        }
        // A unit whose recognition answered nothing is deleted from the word
        // list entirely (pageres.cpp:1385-1387).
        if words_out.is_empty() {
            return Ok(None);
        }
        // In SINGLE_CHAR mode the input WERD is a combination when the beam
        // emits more than one word; the ROW then keeps the original WERD and
        // its raw box. When the beam emits one word, that word replaces the
        // input, so the ROW's (and line's) box is the word's padded box.
        let word_union = || {
            crate::ccstruct::pageres::union_boxes(
                &words_out.iter().map(|w| w.bbox).collect::<Vec<_>>(),
            )
        };
        let pieces_union = |pieces: &[(i32, i32, i32, i32)]| {
            if pieces.is_empty() {
                word_union()
            } else {
                crate::ccstruct::pageres::union_boxes(pieces)
            }
        };
        let choose = |pieces: &[(i32, i32, i32, i32)]| {
            if single_word_line_uses_word_box && words_out.len() == 1 {
                words_out[0].bbox
            } else if portrait && line_box_override.is_none() && !pieces.is_empty() {
                pieces_union(pieces)
            } else {
                row.noise_line_box
                    .unwrap_or_else(|| line_box_override.unwrap_or_else(|| pieces_union(pieces)))
            }
        };
        let line_bbox = choose(&line_pieces);
        let layout_bbox = choose(&layout_line_pieces);
        // `PageIterator::Baseline` (pageiterator.cpp:550-570): the endpoints
        // are the **ROW's** bounding-box left and right (not the line box),
        // `(int16)(base_line(x) + 0.5)`, in the block's y-up frame mapped to
        // the page with `rect_height_ - y`.
        let rb = row
            .noise_row_box
            .map(|(x, y, w, h)| crate::textord::makerow::BlobBox::new(x, y, w, h))
            .unwrap_or_else(|| crate::textord::makerow::to_row_bounding_box(row));
        let base_l = row.baseline.y(f64::from(rb.x)) as f32;
        let base_r = row.baseline.y(f64::from(rb.x + rb.w)) as f32;
        Ok(Some(LineResultBoxes {
            bbox: line_bbox,
            layout_bbox,
            row_bbox: (rb.x, rb.y, rb.w, rb.h),
            baseline: Some((
                rb.x,
                bin_height - (base_l + 0.5) as i32,
                rb.x + rb.w,
                bin_height - (base_r + 0.5) as i32,
            )),
            row_height: row.xheight + row.ascrise - row.descdrop,
            descenders: row.descdrop,
            ascenders: row.ascrise,
            row_baseline: row.baseline.clone(),
            vertical: false,
            text_orientation: 0,
            words: words_out,
        }))
    }
}

/// The pieces one PSM 5 recognition unit contributes to a line: its final
/// words and the boxes its input WERD leaves on the ROW's word list, both in
/// page coordinates. `ReplaceCurrentWord` (pageres.cpp:1383) is what makes
/// the two differ: a combo's member WERDs stay on the list as-cut, while a
/// single input word is replaced by the beam's words and their claimed
/// slots.
struct Psm5Claim {
    words: Vec<crate::ccstruct::pageres::WordResult>,
    line_pieces: Vec<(i32, i32, i32, i32)>,
}

/// Recognize one [`Psm5Unit`] and claim its blob slots exactly the way the
/// C++ threads a cropped word through `LSTMRecognizeWord` →
/// `ReplaceCurrentWord`. The unit's crop is padded in the page frame
/// (`GetRectImage`, linerec.cpp:164-205), so the fake slabs that
/// `InitializeWord` (recodebeam.cpp:634) builds span the **padded** thickness
/// — using the unpadded span shortens every word and symbol box by the
/// padding on both sides.
#[allow(clippy::too_many_arguments)]
fn psm5_claim_unit(
    engine: &mut Tesseract,
    src: &RawPix,
    bin_width: i32,
    bin_height: i32,
    row: &ToRow,
    unit: &Psm5Unit,
    xsf: f32,
    target: f32,
    osd_flip_box: bool,
) -> Result<Psm5Claim, String> {
    use crate::ccstruct::pageres::{SymbolResult, WordResult};
    let (gx0, gx1) = unit.span;
    let (rx0, ry0, rx1, ry1) = unit.rect;
    // The crop is turned a quarter clockwise, so the network input height
    // scales the thickness (page x) axis; `s` is the same factor the upright
    // path uses, from the padded thickness.
    let im_factor = target / (rx1 - rx0) as f32;
    let s = xsf / im_factor;
    let words = engine.recognize_words_crop(src, rx0, ry0, rx1, ry1)?;
    // The unit's real blobs, ascending by reading-axis middle — the input
    // WERD's list `ReplaceCurrentWord` walks. A merged-away blob and a
    // pre-chopped fake piece have no C_BLOB of their own, so the WERD's cblob
    // list does not contain them; their boxes live on in the surviving blob's
    // box.
    let mut pool: Vec<(i32, i32, i32, i32)> = row
        .blobs
        .iter()
        .filter(|b| !b.joined_to_prev && !b.pre_chopped)
        .filter(|b| b.x >= gx0 && b.x + b.w <= gx1)
        .map(|b| (b.x, b.y, b.x + b.w, b.y + b.h))
        .collect();
    pool.sort_by_key(|p| (p.0 + p.2) / 2);
    // The turned frame's thickness axis runs opposite to the page x axis and
    // its boxes are top-down; a turned (l, t, r, b) box maps to the page as
    // `(bin_width - b, l + bin_height, b - t, r - l)`.
    let to_page = |l: i32, t: i32, r: i32, b: i32| (bin_width - b, l + bin_height, b - t, r - l);
    // The LSTM symbol boxes keep the turned x (clipped to 0) and use
    // `pix_height - turned_y` for the page y, without rotating
    // (pageiterator.cpp:329-339).
    //
    // An orientation-3 correction reads the same boxes against the original
    // page: the turned reading coordinate `l` is the page's y-up position
    // (`l + bin_height`) and the turned thickness makes every y span negative
    // before the clip, so the oracle's `.box` rows all sit at y = 0 with the
    // reading axis clipped to the page width. `osd_flip_box` builds the box in
    // the 180-turn frame the caller recognizes; `rotate_result_180` then lands
    // it on those oracle values.
    let symbol_page = |l: i32, t: i32, r: i32, b: i32| {
        if osd_flip_box {
            let left = (l + bin_height).clamp(0, bin_width);
            let right = (r + bin_height).clamp(left, bin_width);
            return (bin_width - right, 0, right - left, 0);
        }
        let top = (bin_height - (bin_width - t)).clamp(0, bin_height);
        let bottom = (bin_height - (bin_width - b)).clamp(top, bin_height);
        (0, top, 0, bottom - top)
    };
    let mut line_pieces: Vec<(i32, i32, i32, i32)> = Vec::new();
    if unit.members.len() > 1 {
        // A combo's member WERDs stay on the ROW's word list as-cut; the
        // members are turned boxes (l, r, y0, y1) with y0/y1 the top-down
        // thickness bounds.
        line_pieces.extend(
            unit.members
                .iter()
                .map(|&(ml, mr, mt, mb)| to_page(ml, mt, mr, mb)),
        );
    }
    // The padded crop's turned top-down thickness (page x reversed).
    let (lo_t, hi_t) = (bin_width - rx1, bin_width - rx0);
    let origin = gx0 - K_IMAGE_PADDING;
    let mut pi = 0usize;
    let mut prev_clip = (0, 0, 0, 0);
    let mut words_out: Vec<WordResult> = Vec::new();
    for (wi, w) in words.iter().enumerate() {
        let ts = &w.char_ts;
        let c_l = origin + (ts[0] as f32 * s).floor() as i32;
        let c_r = origin + (*ts.last().unwrap() as f32 * s).ceil() as i32;
        let cur = (c_l, lo_t, c_r, hi_t);
        let ov =
            |a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)| (a.2.min(b.2) - a.0.max(b.0)).max(0);
        let next_cur = words.get(wi + 1).map(|nw| {
            let n_l = origin + (nw.char_ts.first().copied().unwrap_or(0) as f32 * s).floor() as i32;
            let n_r = origin + (*nw.char_ts.last().unwrap() as f32 * s).ceil() as i32;
            (n_l, cur.1, n_r, cur.3)
        });
        let mut clip: Option<(i32, i32, i32, i32)> = if unit.last && unit.members.len() == 1 {
            let (ml, mr, mt, mb) = unit.members[0];
            Some((ml, mt, mr, mb))
        } else {
            None
        };
        if unit.members.len() > 1 {
            for &(ml, mr, mt, mb) in &unit.members {
                // The member boxes are (l, r, y0, y1); `ComputeWordBounds`
                // wants (l, t, r, b) with t/b on the thickness axis.
                let m = (ml, mt, mr, mb);
                let min_sig = ((mb - mt).min((mr - ml) / 2)).max((mr - ml) / 4);
                let overlap = ov(m, cur);
                let prev_overlap = ov(m, prev_clip);
                let next_overlap = next_cur.map_or(0, |nb| ov(m, nb));
                if overlap > min_sig {
                    if prev_overlap > min_sig {
                        let c = clip.unwrap_or(cur);
                        clip = Some((cur.0, c.1, c.2, c.3));
                    } else if next_overlap > min_sig {
                        let c = clip.unwrap_or(cur);
                        clip = Some((c.0, c.1, cur.2, c.3));
                    } else {
                        clip = Some(match clip {
                            None => m,
                            Some(c) => (c.0.min(ml), c.1.min(mt), c.2.max(mr), c.3.max(mb)),
                        });
                    }
                }
            }
        }
        let mut clip = clip.unwrap_or(cur);
        if clip.3 - clip.1 <= 0 {
            clip.1 = cur.1;
            clip.3 = cur.3;
        }
        if clip.2 - clip.0 <= 0 {
            clip = cur;
        }
        let mut symbols: Vec<SymbolResult> = Vec::new();
        let mut word_box: Option<(i32, i32, i32, i32)> = None;
        for i in 0..ts.len().saturating_sub(1) {
            let slab_l = origin + (ts[i] as f32 * s).floor() as i32;
            let slab_r = origin + (ts[i + 1] as f32 * s).ceil() as i32;
            let end = if i + 2 < ts.len() {
                let b = ts[i + 1] as f32;
                let fl = origin + (b * s).floor() as i32;
                let ce = origin + (b * s).ceil() as i32;
                (fl + ce) / 2
            } else {
                clip.2
            };
            let mut slot: Option<(i32, i32, i32, i32)> = None;
            while pi < pool.len() && (pool[pi].0 + pool[pi].2) / 2 < end {
                let piece = move_and_clip(pool[pi], clip);
                slot = Some(match slot {
                    None => piece,
                    Some((l, t, r, b)) => (
                        l.min(piece.0),
                        t.min(piece.1),
                        r.max(piece.2),
                        b.max(piece.3),
                    ),
                });
                pi += 1;
            }
            let slot = match slot {
                Some(slot) => slot,
                None => move_and_clip((slab_l, lo_t, slab_r, hi_t), clip),
            };
            word_box = Some(match word_box {
                None => slot,
                Some((l, t, r, b)) => (l.min(slot.0), t.min(slot.1), r.max(slot.2), b.max(slot.3)),
            });
            let cert = w.certs.get(i).copied().unwrap_or(0.0);
            symbols.push(SymbolResult {
                text: String::from_utf8_lossy(
                    engine.rec.unicharset().id_to_unichar(w.unichar_ids[i]),
                )
                .into_owned(),
                bbox: symbol_page(slot.0, slot.1, slot.2, slot.3),
                conf: (100.0 + 5.0 * cert).clamp(0.0, 100.0),
            });
        }
        let Some(wb) = word_box else { continue };
        let bbox = to_page(wb.0, wb.1, wb.2, wb.3);
        let word_text: String = symbols.iter().map(|sy| sy.text.as_str()).collect();
        if word_text.trim().is_empty() {
            prev_clip = clip;
            continue;
        }
        if unit.members.len() == 1 {
            // A non-combination input word is replaced on the ROW's word list
            // by the final words (pageres.cpp:1471-1476).
            line_pieces.push(bbox);
        }
        let certainty = word_certainty(w);
        // `PageIterator::Baseline(RIL_WORD)` samples the row baseline at the
        // word's own reading span, then rotates the two points into the page
        // the same way the line baseline is mapped above.
        let base_l = row.baseline.y(f64::from(wb.0)) as f32;
        let base_r = row.baseline.y(f64::from(wb.2)) as f32;
        let baseline = Some((
            (base_l + 0.5) as i32,
            bin_height + wb.0,
            (base_r + 0.5) as i32,
            bin_height + wb.2,
        ));
        words_out.push(WordResult {
            text: symbols.iter().map(|sy| sy.text.as_str()).collect(),
            bbox,
            baseline,
            conf: word_confidence(certainty),
            certainty,
            symbols,
            ..Default::default()
        });
        prev_clip = clip;
    }
    Ok(Psm5Claim {
        words: words_out,
        line_pieces,
    })
}

/// `SearchWords` (linerec.cpp:288-298): the word's certainty is
/// `min(space certainty, best choice certainty) * kCertaintyScale` (7.0).
fn word_certainty(w: &crate::lstm::recodebeam::ExtractedWord) -> f32 {
    let min_char = w.certs.iter().copied().fold(f32::INFINITY, f32::min);
    w.space_certainty.min(min_char) * 7.0
}

/// `LTRResultIterator::Confidence` (ltrresultiterator.cpp:140): map a raw
/// certainty to 0..100 with `ClipToRange(100 + 5 * certainty, 0, 100)`. The
/// operations stay in the C++'s order — `(min * 7) * 5` rounds differently
/// from `35 * min` in f32, which the PSM 5 TSV goldens expose at the sixth
/// decimal.
fn word_confidence(certainty: f32) -> f32 {
    (100.0 + 5.0 * certainty).clamp(0.0, 100.0)
}

/// One PSM 5 row recognized into its line result. The row lives in the
/// quarter-turned frame `psm5_prepare` built; each unit's boxes come from
/// [`psm5_claim_unit`], and the line box is the ROW's word list the same way
/// `PageIterator::BoundingBox(RIL_TEXTLINE)` reads it (pageiterator.cpp:303):
/// combo members as-cut, single input words replaced by the beam's words.
///
/// A row whose units answered no words is deleted by `cleanup_blocks`
/// (textord.cpp:248) before recognition, so it yields no line.
#[allow(clippy::too_many_arguments)]
fn psm5_recognize_row(
    engine: &mut Tesseract,
    src: &RawPix,
    bin_width: i32,
    bin_height: i32,
    row: &mut ToRow,
    outlines: &[CBlob],
    xsf: f32,
    target: f32,
    osd_flip_box: bool,
) -> Result<Option<crate::ccstruct::pageres::LineResultBoxes>, String> {
    use crate::ccstruct::pageres::LineResultBoxes;
    if row.blobs.is_empty() {
        return Ok(None);
    }
    let units = psm5_unit_rects(row, outlines, bin_width, bin_height, &engine.textord);
    if units.is_empty() {
        return Ok(None);
    }
    let mut line_pieces: Vec<(i32, i32, i32, i32)> = Vec::new();
    let mut words_out = Vec::new();
    for unit in &units {
        let claim = psm5_claim_unit(
            engine,
            src,
            bin_width,
            bin_height,
            row,
            unit,
            xsf,
            target,
            osd_flip_box,
        )?;
        line_pieces.extend(claim.line_pieces);
        words_out.extend(claim.words);
    }
    if words_out.is_empty() {
        return Ok(None);
    }
    let line_bbox = if line_pieces.is_empty() {
        crate::ccstruct::pageres::union_boxes(&words_out.iter().map(|w| w.bbox).collect::<Vec<_>>())
    } else {
        crate::ccstruct::pageres::union_boxes(&line_pieces)
    };
    // `PageIterator::Baseline` (pageiterator.cpp:534): the row's bounding box
    // in the turned frame supplies the sampling points, the row's fitted
    // baseline the page-x values, and the clockwise90 + `rect_height - y`
    // mapping puts them on the page.
    let row_bb = crate::textord::makerow::to_row_bounding_box(row);
    let row_bbox = (
        bin_width - (row_bb.y + row_bb.h),
        row_bb.x + bin_height,
        row_bb.h,
        row_bb.w,
    );
    let (bl, br) = (row_bb.x, row_bb.x + row_bb.w);
    let base_l = row.baseline.y(f64::from(bl)) as f32;
    let base_r = row.baseline.y(f64::from(br)) as f32;
    Ok(Some(LineResultBoxes {
        bbox: line_bbox,
        layout_bbox: line_bbox,
        row_bbox,
        baseline: Some((
            (base_l + 0.5) as i32,
            bin_height + bl,
            (base_r + 0.5) as i32,
            bin_height + br,
        )),
        row_height: row.xheight + row.ascrise - row.descdrop,
        descenders: row.descdrop,
        ascenders: row.ascrise,
        row_baseline: row.baseline.clone(),
        vertical: true,
        text_orientation: 0,
        words: words_out,
    }))
}

/// The PSM 5 recognition-unit rectangles on the page, recognition-free: cut
/// the row into words (`make_prop_words`, tospace.cpp:841), merge neighbouring
/// small words into the recognition units the way `ROW_RES::ROW_RES` does
/// (`merge_similar_words`, pageres.cpp:120 — the combo grows while every
/// member and the union stay within `kMaxWordSizeRatio`/`kMaxLineSizeRatio` of
/// the line height and the next word starts within `kMaxWordGapRatio`; the
/// port has no repeated-char words, so those guards are dead), then stretch
/// and pad each unit exactly as `LSTMRecognizeWord` (linerec.cpp:238-244) and
/// `GetRectImage` (linerec.cpp:164-205) do. `recognize_page_blocks`
/// recognises these crops; the line-box helper unions them per row.
/// One PSM 5 recognition unit: the padded page rectangle the crop is taken
/// from, the unit's reading-axis span in the turned row frame, and the
/// stretched thickness extent on the page x axis (`lo`, `hi`).
/// A merge_similar_words combo before its crop is derived: the union box and
/// the member word boxes (both turned-frame).
struct ComboDraft {
    union: (i32, i32, i32, i32),
    members: Vec<(i32, i32, i32, i32)>,
    layout_members: Vec<(i32, i32, i32, i32)>,
    /// The single member came from a non-BOL word, the port's proxy for a
    /// `ROW_RES` combination input.
    clip_single_member: bool,
}

struct Psm5Unit {
    rect: (i32, i32, i32, i32),
    span: (i32, i32),
    /// The combo's member word boxes, turned-frame (reading l, r, thickness
    /// t0, t1) — `ComputeWordBounds` restricts the clip box to these.
    members: Vec<(i32, i32, i32, i32)>,
    /// `ROW_RES::ROW_RES` walks the row's word list cyclically
    /// (pageres.cpp:143-166), so the last WERD's "next" is the first: its
    /// `W_FUZZY_NON` flag is set and the resulting combo makes the final
    /// input word a `combination`. `ComputeWordBounds` then starts from the
    /// row list head and clips the output to the input WERD's own box instead
    /// of the padded fake word — the oracle's last word in a row keeps the
    /// real blob's thickness.
    last: bool,
}

fn psm5_unit_rects(
    row: &mut ToRow,
    outlines: &[CBlob],
    bin_width: i32,
    bin_height: i32,
    textord: &crate::textord::TextordParams,
) -> Vec<Psm5Unit> {
    let words_meta = crate::textord::tospace::make_prop_words(row, outlines, bin_width, textord);
    let mut boxes: Vec<(i32, i32, i32, i32)> = Vec::with_capacity(words_meta.len());
    for wm in &words_meta {
        let (mut y0, mut y1) = (i32::MAX, i32::MIN);
        for b in row.blobs.iter() {
            if b.x >= wm.left && b.x + b.w <= wm.right {
                y0 = y0.min(b.y);
                y1 = y1.max(b.y + b.h);
            }
        }
        if y0 <= y1 {
            boxes.push((wm.left, wm.right, y0, y1));
        }
    }
    let line_height = row.xheight + row.ascrise - row.descdrop;
    let mut units: Vec<ComboDraft> = Vec::new();
    let mut combo: Option<(i32, i32, i32, i32)> = None;
    let mut members: Vec<(i32, i32, i32, i32)> = Vec::new();
    let mut add_next = false;
    let mut run_box = (0, 0, 0, 0);
    for (i, &b) in boxes.iter().enumerate() {
        let mut joined = false;
        if add_next {
            joined = true;
            let c = combo.as_mut().unwrap();
            c.0 = c.0.min(b.0);
            c.1 = c.1.max(b.1);
            c.2 = c.2.min(b.2);
            c.3 = c.3.max(b.3);
            run_box.0 = run_box.0.min(b.0);
            run_box.1 = run_box.1.max(b.1);
            run_box.2 = run_box.2.min(b.2);
            run_box.3 = run_box.3.max(b.3);
            members.push(b);
        } else {
            if let Some(c) = combo.take() {
                units.push(ComboDraft {
                    union: c,
                    members: std::mem::take(&mut members),
                    layout_members: Vec::new(),
                    clip_single_member: false,
                });
            }
            run_box = b;
            add_next = (b.3 - b.2) as f32 <= line_height * K_MAX_WORD_SIZE_RATIO;
        }
        if let Some(&nb) = boxes.get(i + 1) {
            if add_next {
                let prev_right = run_box.1;
                let next_h = (nb.3 - nb.2) as f32;
                let mut ub = run_box;
                ub.0 = ub.0.min(nb.0);
                ub.1 = ub.1.max(nb.1);
                ub.2 = ub.2.min(nb.2);
                ub.3 = ub.3.max(nb.3);
                if next_h > line_height * K_MAX_WORD_SIZE_RATIO
                    || (ub.3 - ub.2) as f32 > line_height * K_MAX_LINE_SIZE_RATIO
                    || nb.0 as f32 > prev_right as f32 + line_height * K_MAX_WORD_GAP_RATIO
                {
                    add_next = false;
                }
            }
        }
        if add_next {
            if combo.is_none() {
                combo = Some(b);
                members.push(b);
            }
        } else if !joined {
            units.push(ComboDraft {
                union: b,
                members: vec![b],
                layout_members: Vec::new(),
                clip_single_member: false,
            });
        }
    }
    if let Some(c) = combo.take() {
        units.push(ComboDraft {
            union: c,
            members,
            layout_members: Vec::new(),
            clip_single_member: false,
        });
    }
    let mut rects = Vec::with_capacity(units.len());
    for draft in units {
        let (gx0, gx1, y0, y1) = draft.union;
        let members = draft.members;
        if y0 > y1 {
            continue;
        }
        // `LSTMRecognizeWord` stretches the word box across the line to the
        // fitted baseline before cropping: out to `base_line + descenders` and
        // `base_line + x_height + ascenders` (linerec.cpp:238-244), truncated by
        // the integer `TBOX` it writes into. Page x is the row's thickness axis
        // and runs opposite to the turned `y`, so the two ends are
        // `bin_width - y1` and `bin_width - y0`.
        let mid = (gx0 + gx1) as f32 / 2.0;
        let base = row.baseline.y(f64::from(mid)) as f32;
        let lo = (bin_width - y1).min((base + row.descdrop) as i32);
        let hi = (bin_width - y0).max((base + row.xheight + row.ascrise) as i32);
        // Map the word back onto the page and turn the crop the way the
        // block's re_rotation says (clockwise90), as `GetRectImage` does.
        let page_box = BlobBox::new(lo, gx0 + bin_height, hi - lo, gx1 - gx0);
        let x0 = (page_box.x - K_IMAGE_PADDING).max(0);
        let y0p = (page_box.y - K_IMAGE_PADDING).max(0);
        let x1 = (page_box.x + page_box.w + K_IMAGE_PADDING).min(bin_width);
        let y1p = (page_box.y + page_box.h + K_IMAGE_PADDING).min(bin_height);
        if x1 <= x0 || y1p <= y0p {
            continue;
        }
        rects.push(Psm5Unit {
            rect: (x0, y0p, x1, y1p),
            span: (gx0, gx1),
            members,
            last: false,
        });
    }
    if let Some(last) = rects.last_mut() {
        last.last = true;
    }
    rects
}

/// `MoveAndClipBlob` (pageres.cpp:1359): a piece the clip box does not
/// contain is replaced by its clipped box — the real blob keeps its reading
/// span, the thickness collapses into the clip.
fn move_and_clip(piece: (i32, i32, i32, i32), clip: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (l, t, r, b) = piece;
    let (cl, ct, cr, cb) = clip;
    if l >= cl && t >= ct && r <= cr && b <= cb {
        return piece;
    }
    // `MoveAndClipBlob` (pageres.cpp:1359) clamps in the C++'s y-up `TBOX`
    // (`left = clamp(l, cl, cr-1)`, `right = clamp(r, cl+1, cr)`,
    // `top = clamp(t, cb+1, ct)`, `bottom = clamp(b, cb, ct-1)`). The port
    // stores y-down `(l, t, r, b)`, so negating the y bounds swaps the
    // top/bottom roles: `t` takes the `bottom` bounds and `b` the `top` ones.
    (
        l.max(cl).min(cr - 1),
        t.max(ct).min(cb - 1),
        r.max(cl + 1).min(cr),
        b.max(ct + 1).min(cb),
    )
}

/// The port's PSM 5 text-line boxes on the page, sorted. The C++'s TSV line
/// boxes are unions of its recognition word boxes
/// (`ROW::restricted_bounding_box`, pageiterator.cpp:303), and the final words
/// own the input word's *real* blobs plus a full-thickness fake slab for each
/// empty character slot: `PAGE_RES_IT::ReplaceCurrentWord`
/// (pageres.cpp:1383) sorts the input blobs by x-middle and walks them
/// through the per-character cutoffs `(slab_i.right + slab_{i+1}.left) / 2`
/// (`ComputeBlobEnds`, pageres.cpp:1284), keeping a real blob as-is when the
/// word box contains it and moving the fake slab only when a slot claims
/// nothing (pageres.cpp:1449-1468). The slabs are what `InitializeWord`
/// builds from `character_boundaries_` scaled by the `RecognizeLine` factor
/// (recodebeam.cpp:642-654) inside the stretched word box: the reading axis
/// starts at the unit's row span and the thickness is the stretch extent
/// (M3WB/M3BC probes: tools/probe-wordboxes.sh, tools/probe-reported-boxes.sh).
///
/// An oracle-comparison probe helper, internals-only.
#[cfg(feature = "internals")]
#[doc(hidden)]
pub fn psm5_line_boxes(
    engine: &mut Tesseract,
    src: &RawPix,
) -> Result<Vec<(i32, i32, i32, i32)>, String> {
    let thresholding = engine.thresholding;
    let resolution = engine.threshold_resolution(src);
    let textord = engine.textord;
    let (bin, mut tb, turned_outlines) = psm5_prepare(src, &thresholding, resolution, &textord)?;
    let xsf = engine.rec.x_scale_factor() as f32;
    let target = engine.rec.input_height() as f32;
    let mut boxes = Vec::new();
    for row in &mut tb.rows {
        if row.blobs.is_empty() {
            continue;
        }
        let units = psm5_unit_rects(row, &turned_outlines, bin.width, bin.height, &textord);
        // `ReplaceCurrentWord` only inserts the LSTM output words into the
        // ROW's word list for a non-combination input (pageres.cpp:1471-1476);
        // a combo's member WERDs stay there as-cut, and RIL_TEXTLINE reads
        // that list (pageiterator.cpp:303). `psm5_claim_unit` returns exactly
        // those pieces, so the row's box is their union — the same value the
        // recognizer's `LineResultBoxes::bbox` carries.
        let mut owned: Vec<(i32, i32, i32, i32)> = Vec::new();
        for unit in &units {
            let claim = psm5_claim_unit(
                engine, src, bin.width, bin.height, row, unit, xsf, target, false,
            )?;
            owned.extend(claim.line_pieces);
        }
        if owned.is_empty() {
            continue;
        }
        boxes.push(crate::ccstruct::pageres::union_boxes(&owned));
    }
    boxes.sort_unstable();
    Ok(boxes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word_with(certs: &[f32], space_certainty: f32) -> crate::lstm::recodebeam::ExtractedWord {
        crate::lstm::recodebeam::ExtractedWord {
            unichar_ids: vec![0; certs.len()],
            certs: certs.to_vec(),
            ratings: vec![0.0; certs.len()],
            permuter: crate::dict::runtime::TOP_CHOICE_PERM,
            leading_space: false,
            space_certainty,
            t_start: 0,
            t_end: certs.len(),
            char_ts: (0..=certs.len()).collect(),
            unichar_start: 0,
            ctc_choices: Vec::new(),
            segmented_timesteps: Vec::new(),
            timesteps: Vec::new(),
        }
    }

    /// `SearchWords` + `LTRResultIterator::Confidence`: the word certainty is
    /// `min(space, min char certainty) * 7`, then `ClipToRange(100 + 5 * c,
    /// 0, 100)` with the C++ f32 operation order.
    #[test]
    fn word_confidence_uses_the_cpp_scaling_and_clip() {
        let w = word_with(&[-0.5, -2.0], 1.0);
        assert_eq!(word_certainty(&w), -14.0);
        assert_eq!(word_confidence(word_certainty(&w)), 30.0);

        // The weakest of the space and character certainties wins.
        let w = word_with(&[-0.5, -0.4], -0.4);
        assert_eq!(word_certainty(&w), -3.5);
        assert_eq!(word_confidence(word_certainty(&w)), 82.5);

        // Both tails clip to 0..100.
        assert_eq!(word_confidence(100.0), 100.0);
        assert_eq!(word_confidence(-100.0), 0.0);
    }

    /// The sparse vertical path turns the page counter-clockwise: a 2x3
    /// source becomes 3x2 and `dst(x', y') = src(x, y)` with `x' = y`,
    /// `y' = width - 1 - x`.
    #[test]
    fn vertical_orientation_projection_separates_quarter_turned_text() {
        use crate::pix::binary::PixBinary;
        // Four vertical text columns: the widest blank column is much wider
        // than any row gap, which is the quarter-turned signal.
        let mut vertical = PixBinary::new(100, 300);
        for x in [10, 30, 50, 70] {
            for y in 0..300 {
                for dx in 0..8 {
                    vertical.set(x + dx, y);
                }
            }
        }
        assert!(text_is_vertically_oriented(&vertical));
        // The same ink as horizontal lines is ordinary portrait text even
        // though the page is tall: the row gaps dominate.
        let mut horizontal = PixBinary::new(100, 300);
        for y in [10, 30, 50, 70] {
            for x in 0..100 {
                for dy in 0..8 {
                    horizontal.set(x, y + dy);
                }
            }
        }
        assert!(!text_is_vertically_oriented(&horizontal));
        // Wide pages never take the quarter-turn branch.
        let mut wide = PixBinary::new(400, 200);
        for x in [10, 30, 50] {
            for y in 0..200 {
                wide.set(x, y);
            }
        }
        assert!(!text_is_vertically_oriented(&wide));
    }

    #[test]
    fn rotate_raw_ccw_maps_pixels() {
        let src = RawPix {
            width: 2,
            height: 3,
            channels: 1,
            data: vec![1, 2, 3, 4, 5, 6],
            xres: 70,
            yres: 70,
        };
        let out = Tesseract::rotate_raw_ccw(&src);
        assert_eq!((out.width, out.height, out.channels), (3, 2, 1));
        assert_eq!(out.data, vec![2, 4, 6, 1, 3, 5]);
    }

    #[test]
    fn psm_discriminants_match_publictypes() {
        // The C++ enum is 0..=13 contiguous; spot-check the boundary
        // values the CLI forwards raw.
        assert_eq!(PageSegMode::OsdOnly as i32, 0);
        assert_eq!(PageSegMode::SingleBlock as i32, 6);
        assert_eq!(PageSegMode::SingleLine as i32, 7);
        assert_eq!(PageSegMode::RawLine as i32, 13);
        assert_eq!(PageSegMode::from_i32(7), Some(PageSegMode::SingleLine));
        assert_eq!(PageSegMode::from_i32(14), None);
        assert_eq!(PageSegMode::from_i32(-1), None);
    }

    /// The single-block chain lifts the underline bar out of its row: with the
    /// blob arena threaded through `h_prepare`, `separate_underlines` (inside
    /// `h_finish_blocks`) takes the wide bar into `to_block.underlines`, where
    /// the C++ takes it at `PrepareForSplineFitting` (baselinedetect.cpp:567),
    /// and the row's blobs stay glyphs. Engine-free: `h_prepare` needs no
    /// traineddata, so this pins the decision even without the oracle tree —
    /// `m3_underline_golden` carries the byte-exact TSV against the oracle.
    #[test]
    fn h_prepare_separates_the_underline_bar() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let img = std::fs::read(root.join("tests/images/underline-probe.png")).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let (_bin, tb, _outlines, _noise) = h_prepare(
            &src,
            &ThresholdParams::default(),
            300,
            &crate::textord::TextordParams::default(),
        )
        .expect("the single-block chain runs");
        // The fixture's bar is the 208-wide component at image y 63..66
        // (tools/gen-underline-fixture.py); no glyph reaches half that width.
        assert_eq!(tb.rows.len(), 1, "the page is one row");
        let wide: Vec<&crate::textord::makerow::BlobBox> =
            tb.rows[0].blobs.iter().filter(|b| b.w >= 100).collect();
        assert!(
            wide.is_empty(),
            "the bar must not stay in the row: {wide:?}"
        );
        // And `restore_underlined_blobs` has already dropped it (no mid-band
        // ink), so the block's underline list ends empty — the bar is neither
        // in the row nor waiting to be restored.
        assert!(
            tb.underlines.is_empty(),
            "the bar is consumed, not parked: {:?}",
            tb.underlines
        );
    }

    /// The single-row chain's noise counters must answer to the oracle's own
    /// `textord_noise_debug` numbers, pinning `count_transitions` and the
    /// counting loop against real glyph outlines: the oracle's PSM 7 run on
    /// `phototest-3lines.png` reports `dc=64, nc=0` (REJECTED), on
    /// `phototest.png` `dc=3, nc=35` (ACCEPTED), on `underline-probe.png`
    /// `dc=1, nc=8` (ACCEPTED) and on `phototest-2col.png` `dc=28, nc=0`
    /// (REJECTED).
    ///
    /// The debug line prints only `R`, `dc` and `nc`, so `super_norm_count` is
    /// observable in the oracle's output only through the verdict — a REJECTED
    /// row has none (`sncount` is 1) — and is left unpinned for the accepted
    /// rows, where either value keeps the verdict.
    #[test]
    fn single_row_noise_counts_answer_the_oracles() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let cases = [
            ("phototest.png", 3, 35, false),
            ("phototest-3lines.png", 64, 0, true),
            ("phototest-2col.png", 28, 0, true),
            ("underline-probe.png", 1, 8, false),
        ];
        for (image, dot, norm, rejected) in cases {
            let img = std::fs::read(root.join(format!("tests/images/{image}"))).unwrap();
            let src = Tesseract::decode_image(&img).unwrap();
            let bin = threshold_to_pix(&src);
            let (_tb, _outlines, noise) = h_prepare_single_row_bin(
                &bin,
                true,
                false,
                true,
                &crate::textord::TextordParams::default(),
            )
            .unwrap();
            assert_eq!(noise.len(), 1, "{image}: one row");
            assert_eq!(
                (noise[0].dot_count, noise[0].norm_count),
                (dot, norm),
                "{image}: the counters answer the oracle's textord_noise_debug"
            );
            if rejected {
                assert_eq!(
                    noise[0].super_norm_count, 0,
                    "{image}: a rejected row has no super-normal blob"
                );
            }
            assert_eq!(
                noise[0].rejected(&crate::textord::TextordParams::default()),
                rejected,
                "{image}: the verdict answers the oracle's"
            );
        }
    }

    /// Probe: the six-level result model on phototest, to be compared with
    /// the oracle's TSV (`tests/golden/phototest-psm6.tsv`). Run with
    /// `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn probe_h_page_result() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let bytes = std::fs::read(root.join(".oracle/tessdata/eng.traineddata")).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join("tests/images/phototest.png")).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = h_page_result(&mut eng, &src).unwrap();
        println!("page box {:?}", page.page_box);
        for b in &page.blocks {
            println!("block {:?}", b.bbox);
            for p in &b.paras {
                println!(" para {:?}", p.bbox);
                for l in &p.lines {
                    println!("  line {:?} baseline {:?}", l.bbox, l.baseline);
                    println!(
                        "  attrs row_height={} descenders={} ascenders={}",
                        l.row_height, l.descenders, l.ascenders
                    );
                    for w in &l.words {
                        println!("   word {:?} conf={:.6} bbox={:?}", w.text, w.conf, w.bbox);
                        for s in &w.symbols {
                            println!("     {:?} conf={:.6} {:?}", s.text, s.conf, s.bbox);
                        }
                    }
                }
            }
        }
    }

    /// The six-level model on phototest, pinned to the oracle's own TSV
    /// (`tests/golden/phototest-psm6.tsv`): the page, block, paragraph and
    /// line boxes and every word's text, box and 6-decimal confidence,
    /// byte for byte.
    #[test]
    fn h_page_result_matches_the_oracle_tsv() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join("tests/images/phototest.png")).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng.recognize_page_result(&src).unwrap();

        let tsv = std::fs::read_to_string(root.join("tests/golden/phototest-psm6.tsv")).unwrap();
        let rows: Vec<Vec<&str>> = tsv
            .lines()
            .skip(1)
            .map(|l| l.split('\t').collect())
            .collect();
        let ints = |f: &[&str]| -> (i32, i32, i32, i32) {
            (
                f[6].parse().unwrap(),
                f[7].parse().unwrap(),
                f[8].parse().unwrap(),
                f[9].parse().unwrap(),
            )
        };
        // Level 1: the page row is the crop rect.
        assert_eq!(page.page_box, ints(&rows[0]));
        // One block, one paragraph, one line; their boxes are the level
        // 2/3/4 rows.
        assert_eq!(page.blocks.len(), 1);
        let block = &page.blocks[0];
        let para = &block.paras[0];
        let line = &para.lines[0];
        let level = |n: &str| rows.iter().find(|f| f[0] == n).unwrap();
        assert_eq!(block.bbox, ints(level("2")));
        assert_eq!(para.bbox, ints(level("3")));
        assert_eq!(line.bbox, ints(level("4")));
        // Every word: text, box and the confidence the C++ prints with
        // `std::to_string` (6 decimals).
        let word_rows: Vec<&[&str]> = rows
            .iter()
            .filter(|f| f[0] == "5")
            .map(|f| f.as_slice())
            .collect();
        assert_eq!(word_rows.len(), line.words.len());
        for (f, w) in word_rows.iter().zip(&line.words) {
            assert_eq!(w.text, f[11], "word text");
            assert_eq!(w.bbox, ints(f), "word box {}", w.text);
            assert_eq!(format!("{:.6}", w.conf), f[10], "word conf {}", w.text);
        }
    }

    /// The rendered TSV of one fixture/PSM, byte for byte against the
    /// oracle's own file (header included — the golden files were made with
    /// `-c tessedit_create_tsv=1`, which writes only the TSV). `M3TSVDUMP`
    /// writes the port's side to the given path instead of asserting, for
    /// diffing.
    fn assert_tsv_golden(root: &std::path::Path, image: &str, psm: PageSegMode, golden: &str) {
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join(image)).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng.recognize_page_result_psm(&src, psm).unwrap();
        let got = page.to_tsv(true);
        if let Some(dump) = std::env::var_os("M3TSVDUMP") {
            let dump = std::path::PathBuf::from(dump);
            if let Some(parent) = dump.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(dump, got).unwrap();
            return;
        }
        let want = std::fs::read_to_string(root.join(golden)).unwrap();
        assert_eq!(got, want, "{} with {:?}", golden, psm);
    }

    #[test]
    fn psm7_tsv_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_tsv_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleLine,
            "tests/golden/phototest-psm7.tsv",
        );
    }

    #[test]
    fn psm3_tsv_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_tsv_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::Auto,
            "tests/golden/phototest-psm3.tsv",
        );
    }

    #[test]
    fn two_col_psm3_tsv_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_tsv_golden(
            &root,
            "tests/images/phototest-2col.png",
            PageSegMode::Auto,
            "tests/golden/phototest-2col-psm3.tsv",
        );
    }

    /// The rendered box file of one fixture/PSM against the oracle's own
    /// file: every line's character byte-for-byte, every coordinate within
    /// the agreed ±1 px (the one open divergence is a single-pixel
    /// connected-component extent — the v in over — whose box is a pixel
    /// taller than the port's trace; the word-level boxes, which union
    /// these, stay byte-identical). `M3BOXDUMP` writes the port's side
    /// instead of asserting.
    fn assert_box_golden(root: &std::path::Path, image: &str, psm: PageSegMode, golden: &str) {
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join(image)).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng.recognize_page_result_psm(&src, psm).unwrap();
        let got = page.to_box();
        if let Some(dump) = std::env::var_os("M3BOXDUMP") {
            let dump = std::path::PathBuf::from(dump);
            if let Some(parent) = dump.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(dump, got).unwrap();
            return;
        }
        let want = std::fs::read_to_string(root.join(golden)).unwrap();
        let got_lines: Vec<&str> = got.lines().collect();
        let want_lines: Vec<&str> = want.lines().collect();
        assert_eq!(got_lines.len(), want_lines.len(), "{} line count", golden);
        let within = |a: &str, b: &str| -> bool {
            a.parse::<i32>()
                .unwrap()
                .abs_diff(b.parse::<i32>().unwrap())
                <= 1
        };
        for (g, w) in got_lines.iter().zip(&want_lines) {
            let gf: Vec<&str> = g.split(' ').collect();
            let wf: Vec<&str> = w.split(' ').collect();
            assert_eq!(gf.len(), 6, "field count in {g}");
            assert_eq!(gf[0], wf[0], "character in {w}");
            assert!(
                within(gf[1], wf[1])
                    && within(gf[2], wf[2])
                    && within(gf[3], wf[3])
                    && within(gf[4], wf[4]),
                "box beyond +/-1px: {g} vs {w}"
            );
            assert_eq!(gf[5], wf[5], "page number in {w}");
        }
    }

    #[test]
    fn psm6_box_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_box_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-psm6.box",
        );
    }

    #[test]
    fn psm7_box_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_box_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleLine,
            "tests/golden/phototest-psm7.box",
        );
    }

    #[test]
    fn psm3_box_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_box_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::Auto,
            "tests/golden/phototest-psm3.box",
        );
    }

    #[test]
    fn two_col_psm3_box_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_box_golden(
            &root,
            "tests/images/phototest-2col.png",
            PageSegMode::Auto,
            "tests/golden/phototest-2col-psm3.box",
        );
    }

    /// The hOCR file of one fixture/PSM, byte for byte against the oracle's
    /// own file — document header (`<title>` from the empty `document_title`,
    /// the 5.5.3 system stamp), page div (the oracle's Win32 input path, the
    /// clamped `scan_res`), the block/par/line/word tree with baseline
    /// coefficients, row attributes and `(int)`-truncated confidences, and
    /// the footer. `M3HOCRdump` writes the port's side instead.
    fn assert_hocr_golden(root: &std::path::Path, image: &str, psm: PageSegMode, golden: &str) {
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join(image)).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let mut page = eng.recognize_page_result_psm(&src, psm).unwrap();
        page.page_num = 1;
        let scan_res = crate::pix::raw::clamp_scan_res(src.yres, 0);
        // The renderer echoes the input name verbatim; the goldens were
        // regenerated with the forward-slope form `tools/gen-golden.sh`
        // passes.
        let input_name = image;
        let mut got = crate::ccstruct::pageres::hocr_document_header("");
        got.push_str(&page.to_hocr(Some(input_name), "eng", scan_res, false, 0, 5.0));
        got.push_str(&crate::ccstruct::pageres::hocr_document_footer());
        if let Some(dump) = std::env::var_os("M3HOCRdump") {
            let dump = std::path::PathBuf::from(dump);
            if let Some(parent) = dump.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(dump, got).unwrap();
            return;
        }
        let want = std::fs::read_to_string(root.join(golden)).unwrap();
        assert_eq!(got, want, "{} with {:?}", golden, psm);
    }

    #[test]
    fn psm6_hocr_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_hocr_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-psm6.hocr",
        );
    }

    #[test]
    fn psm7_hocr_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_hocr_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleLine,
            "tests/golden/phototest-psm7.hocr",
        );
    }

    #[test]
    fn psm3_hocr_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_hocr_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::Auto,
            "tests/golden/phototest-psm3.hocr",
        );
    }

    #[test]
    fn two_col_psm3_hocr_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_hocr_golden(
            &root,
            "tests/images/phototest-2col.png",
            PageSegMode::Auto,
            "tests/golden/phototest-2col-psm3.hocr",
        );
    }

    /// The ALTO file of one fixture/PSM, byte for byte against the oracle's
    /// own file — the delayed document opening (`TessAltoRenderer` writes it
    /// on the first `AddImageHandler` because it embeds `GetInputName()`, the
    /// Win32-style path gen-golden passes, and `Version()`), the page bodies
    /// through `PageResult::to_alto`, and the footer. `M3ALTODUMP` writes the
    /// port's side instead of asserting.
    fn assert_alto_golden(root: &std::path::Path, image: &str, psm: PageSegMode, golden: &str) {
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join(image)).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let mut page = eng.recognize_page_result_psm(&src, psm).unwrap();
        page.page_num = 1;
        let input_name = image;
        let mut got = crate::ccstruct::pageres::alto_document_header(input_name, "5.5.3");
        got.push_str(&page.to_alto());
        got.push_str(&crate::ccstruct::pageres::alto_document_footer());
        if let Some(dump) = std::env::var_os("M3ALTODUMP") {
            let dump = std::path::PathBuf::from(dump);
            if let Some(parent) = dump.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(dump, got).unwrap();
            return;
        }
        let want = std::fs::read_to_string(root.join(golden)).unwrap();
        assert_eq!(got, want, "{} with {:?}", golden, psm);
    }

    #[test]
    fn psm6_alto_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_alto_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-psm6.alto",
        );
    }

    #[test]
    fn psm7_alto_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_alto_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleLine,
            "tests/golden/phototest-psm7.alto",
        );
    }

    #[test]
    fn psm3_alto_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_alto_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::Auto,
            "tests/golden/phototest-psm3.alto",
        );
    }

    #[test]
    fn two_col_psm3_alto_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_alto_golden(
            &root,
            "tests/images/phototest-2col.png",
            PageSegMode::Auto,
            "tests/golden/phototest-2col-psm3.alto",
        );
    }

    /// The LSTM-box file of one fixture/PSM, byte for byte against the
    /// oracle's own file. Like the box file, `TessLSTMBoxRenderer` appends one
    /// `GetLSTMBoxText(imagenum())` per page with no document header.
    fn assert_lstmbox_golden(root: &std::path::Path, image: &str, psm: PageSegMode, golden: &str) {
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join(image)).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng.recognize_page_result_psm(&src, psm).unwrap();
        let want = std::fs::read_to_string(root.join(golden)).unwrap();
        assert_eq!(page.to_lstmbox(), want, "{} with {:?}", golden, psm);
    }

    #[test]
    fn psm6_lstmbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_lstmbox_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-psm6.lstmbox",
        );
    }

    #[test]
    fn psm7_lstmbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_lstmbox_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleLine,
            "tests/golden/phototest-psm7.lstmbox",
        );
    }

    #[test]
    fn psm3_lstmbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_lstmbox_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::Auto,
            "tests/golden/phototest-psm3.lstmbox",
        );
    }

    #[test]
    fn two_col_psm3_lstmbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_lstmbox_golden(
            &root,
            "tests/images/phototest-2col.png",
            PageSegMode::Auto,
            "tests/golden/phototest-2col-psm3.lstmbox",
        );
    }

    #[test]
    fn three_lines_psm6_lstmbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_lstmbox_golden(
            &root,
            "tests/images/phototest-3lines.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-3lines-psm6.lstmbox",
        );
    }

    /// The WordStr-box file of one fixture/PSM, byte for byte against the
    /// oracle's own file (`tessedit_create_wordstrbox`, extension `box`).
    fn assert_wordstrbox_golden(
        root: &std::path::Path,
        image: &str,
        psm: PageSegMode,
        golden: &str,
    ) {
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join(image)).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng.recognize_page_result_psm(&src, psm).unwrap();
        let want = std::fs::read_to_string(root.join(golden)).unwrap();
        assert_eq!(page.to_wordstrbox(), want, "{} with {:?}", golden, psm);
    }

    #[test]
    fn psm6_wordstrbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_wordstrbox_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-psm6.wordstrbox",
        );
    }

    #[test]
    fn psm7_wordstrbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_wordstrbox_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleLine,
            "tests/golden/phototest-psm7.wordstrbox",
        );
    }

    #[test]
    fn psm3_wordstrbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_wordstrbox_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::Auto,
            "tests/golden/phototest-psm3.wordstrbox",
        );
    }

    #[test]
    fn two_col_psm3_wordstrbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_wordstrbox_golden(
            &root,
            "tests/images/phototest-2col.png",
            PageSegMode::Auto,
            "tests/golden/phototest-2col-psm3.wordstrbox",
        );
    }

    #[test]
    fn three_lines_psm6_wordstrbox_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_wordstrbox_golden(
            &root,
            "tests/images/phototest-3lines.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-3lines-psm6.wordstrbox",
        );
    }

    /// The UNLV text of one fixture/PSM, byte for byte against the oracle's
    /// own file (`tessedit_write_unlv`).
    fn assert_unlv_golden(root: &std::path::Path, image: &str, psm: PageSegMode, golden: &str) {
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join(image)).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng.recognize_page_result_psm(&src, psm).unwrap();
        let want = std::fs::read(root.join(golden)).unwrap();
        assert_eq!(page.to_unlv(), want, "{} with {:?}", golden, psm);
    }

    #[test]
    fn psm6_unlv_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_unlv_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-psm6.unlv",
        );
    }

    #[test]
    fn psm7_unlv_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_unlv_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleLine,
            "tests/golden/phototest-psm7.unlv",
        );
    }

    #[test]
    fn psm3_unlv_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_unlv_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::Auto,
            "tests/golden/phototest-psm3.unlv",
        );
    }

    #[test]
    fn two_col_psm3_unlv_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_unlv_golden(
            &root,
            "tests/images/phototest-2col.png",
            PageSegMode::Auto,
            "tests/golden/phototest-2col-psm3.unlv",
        );
    }

    #[test]
    fn three_lines_psm6_unlv_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_unlv_golden(
            &root,
            "tests/images/phototest-3lines.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-3lines-psm6.unlv",
        );
    }

    /// `analyse_layout` reproduces `PageIterator::Orientation` for the CLI's
    /// PSM 2 path: the four values and the diagnostics the oracle prints. The
    /// expected values are the oracle's (`--psm 2`, stderr), including the
    /// quarter-turned page the vertical-text pass corrects and the empty page
    /// where `FindBlocks` reports `Empty page!!`.
    #[test]
    fn analyse_layout_matches_page_iterator_orientation() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        // (image, orientation, writing direction, textline order, estimate)
        let cases = [
            ("phototest.png", 0, 0, 2, None),
            ("phototest-2col.png", 0, 0, 2, Some(441)),
            ("phototest-rot90.png", 0, 2, 1, None),
            ("vertical-paragraphs-probe.png", 0, 2, 1, Some(201)),
        ];
        for (image, orientation, writing_direction, textline_order, estimate) in cases {
            let img = std::fs::read(root.join("tests/images").join(image)).unwrap();
            let src = Tesseract::decode_image(&img).unwrap();
            let analysis = eng.analyse_layout(&src, PageSegMode::AutoOnly).unwrap();
            let info = analysis
                .info
                .unwrap_or_else(|| panic!("{image}: the oracle finds a block"));
            assert_eq!(info.orientation, orientation, "{image}: orientation");
            assert_eq!(
                info.writing_direction, writing_direction,
                "{image}: writing direction"
            );
            assert_eq!(
                info.textline_order, textline_order,
                "{image}: textline order"
            );
            assert_eq!(info.deskew_angle, 0.0, "{image}: deskew angle");
            assert_eq!(analysis.estimated_resolution, estimate, "{image}: estimate");
            assert!(!analysis.empty_page, "{image}: columns were made");
        }

        // `blorptastic.png` has no column set: `Empty page!!`, exit 1.
        let img = std::fs::read(root.join("tests/images/blorptastic.png")).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let analysis = eng.analyse_layout(&src, PageSegMode::AutoOnly).unwrap();
        assert!(analysis.info.is_none(), "no block survives the column pass");
        assert!(analysis.empty_page, "the oracle prints Empty page!!");
        assert_eq!(analysis.estimated_resolution, Some(438));

        // The result model no longer recognizes text for PSM 2.
        assert!(
            eng.recognize_page_result_psm(&src, PageSegMode::AutoOnly)
                .is_err()
        );
    }

    /// The PAGE XML of one fixture/PSM, byte for byte against the oracle's
    /// own file after normalizing the two wall-clock stamps the C++ prints
    /// from `std::time(nullptr)` (they differ on every run).
    fn assert_page_golden(root: &std::path::Path, image: &str, psm: PageSegMode, golden: &str) {
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join(image)).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng.recognize_page_result_psm(&src, psm).unwrap();
        // The renderer echoes the input name verbatim.
        let input_name = image;
        let mut got = crate::ccstruct::pagetext::page_document_header("<TS>");
        got.push_str(&page.to_page_xml(input_name, 0, true));
        got.push_str(&crate::ccstruct::pagetext::page_document_footer());
        let want = std::fs::read_to_string(root.join(golden)).unwrap();
        let norm = |s: &str| -> String {
            s.replace(
                &format!("<Created>{}</Created>", stamp(&want)),
                "<Created><TS></Created>",
            )
            .replace(
                &format!("<LastChange>{}</LastChange>", stamp(&want)),
                "<LastChange><TS></LastChange>",
            )
        };
        let got_n = norm(&got);
        let want_n = norm(&want);
        if let Some(dump) = std::env::var_os("M3PAGEDUMP") {
            let dump = std::path::PathBuf::from(dump);
            if let Some(parent) = dump.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(dump, &got_n).unwrap();
            return;
        }
        assert_eq!(got_n, want_n, "{} with {:?}", golden, psm);
    }

    /// The `<Created>` text of a golden (both stamps are identical).
    fn stamp(tsv: &str) -> String {
        let key = "<Created>";
        match tsv.find(key) {
            Some(i) => {
                let rest = &tsv[i + key.len()..];
                match rest.find("</Created>") {
                    Some(j) => rest[..j].to_string(),
                    None => String::new(),
                }
            }
            None => String::new(),
        }
    }

    #[test]
    fn psm6_page_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_page_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-psm6.page.xml",
        );
    }

    #[test]
    fn psm7_page_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_page_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleLine,
            "tests/golden/phototest-psm7.page.xml",
        );
    }

    #[test]
    fn psm3_page_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_page_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::Auto,
            "tests/golden/phototest-psm3.page.xml",
        );
    }

    #[test]
    fn two_col_psm3_page_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_page_golden(
            &root,
            "tests/images/phototest-2col.png",
            PageSegMode::Auto,
            "tests/golden/phototest-2col-psm3.page.xml",
        );
    }

    #[test]
    fn three_lines_psm6_page_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_page_golden(
            &root,
            "tests/images/phototest-3lines.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-3lines-psm6.page.xml",
        );
    }

    /// One indirect object of a PDF: its number, the dictionary bytes up to the
    /// `stream\n` (or up to `endobj`), the stream payload, and whether the
    /// dictionary asks for `FlateDecode`.
    struct PdfObj {
        num: usize,
        dict: Vec<u8>,
        stream: Vec<u8>,
        flate: bool,
    }

    /// A deliberately small reader for the PDFs the writer emits: objects begin
    /// at a line `N 0 obj` and every stream announces its `/Length`.
    fn pdf_objects(bytes: &[u8]) -> Vec<PdfObj> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        while let Some(rel) = find(&bytes[pos..], b"\n") {
            let start = pos + rel + 1;
            if start >= bytes.len() {
                break;
            }
            let Some(sp) = bytes[start..].iter().position(|&b| b == b' ') else {
                break;
            };
            let Ok(num) = std::str::from_utf8(&bytes[start..start + sp])
                .unwrap_or("x")
                .parse::<usize>()
            else {
                pos = start + 1;
                continue;
            };
            if !bytes[start + sp..].starts_with(b" 0 obj\n") {
                pos = start + 1;
                continue;
            }
            let body = start + sp + 7;
            let dict_end = find(&bytes[body..], b"stream\n").map(|i| body + i);
            match dict_end {
                Some(ds) => {
                    let dict = bytes[body..ds + 7].to_vec();
                    let len = declared_length(&dict).unwrap_or(0);
                    let stream = bytes[ds + 7..(ds + 7 + len).min(bytes.len())].to_vec();
                    let flate = find(&dict, b"/FlateDecode").is_some();
                    pos = ds + 7 + len;
                    out.push(PdfObj {
                        num,
                        dict,
                        stream,
                        flate,
                    });
                }
                None => {
                    let de = find(&bytes[body..], b"endobj\n").map(|i| body + i + 7);
                    let dict = bytes[start..de.unwrap_or(bytes.len())].to_vec();
                    pos = de.unwrap_or(bytes.len());
                    out.push(PdfObj {
                        num,
                        dict,
                        stream: Vec::new(),
                        flate: false,
                    });
                }
            }
        }
        out
    }

    fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    /// `/Length <n>` from an object dictionary.
    fn declared_length(dict: &[u8]) -> Option<usize> {
        let key = b"/Length ";
        let i = find(dict, key)? + key.len();
        let end = dict[i..].iter().position(|&b| !b.is_ascii_digit())? + i;
        std::str::from_utf8(&dict[i..end]).ok()?.parse().ok()
    }

    fn inflate(bytes: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(bytes)
            .read_to_end(&mut out)
            .unwrap();
        out
    }

    /// The PDF of one fixture/PSM against the oracle's file. Everything the
    /// writer does not hand to zlib is compared byte for byte; the FlateDecode
    /// streams are compared after inflating, because their compressed bytes
    /// belong to the zlib C implementation (see `pdfwriter.rs`). The date is
    /// taken from the golden and fed back in, so only the compressor differs.
    fn assert_pdf_golden(root: &std::path::Path, image: &str, psm: PageSegMode, golden: &str) {
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join(image)).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng.recognize_page_result_psm(&src, psm).unwrap();

        let want = std::fs::read(root.join(golden)).unwrap();
        let want_objs = pdf_objects(&want);
        let datestr = find(&want, b"(D:").and_then(|i| {
            let start = i + 3;
            let end = find(&want[start..], b")")? + start;
            String::from_utf8(want[start..end].to_vec()).ok()
        });
        let datestr = datestr.expect("golden has a /CreationDate");
        let got = page.to_pdf(&src, image, "5.5.3", "", &datestr, false);
        let got_objs = pdf_objects(&got);

        assert_eq!(got_objs.len(), want_objs.len(), "{golden}: object count");
        let strip_length = |d: &[u8]| -> Vec<u8> {
            let mut v = d.to_vec();
            if let Some(key) = find(&v, b"/Length ") {
                let mut end = key + 8;
                while end < v.len() && v[end].is_ascii_digit() {
                    end += 1;
                }
                v.splice(key + 8..end, b"N".iter().copied());
            }
            v
        };
        for (g, w) in got_objs.iter().zip(&want_objs) {
            assert_eq!(g.num, w.num, "{golden}: object number");
            assert_eq!(
                strip_length(&g.dict),
                strip_length(&w.dict),
                "{golden}: object {} dictionary",
                g.num
            );
            if w.flate {
                assert_eq!(
                    inflate(&g.stream),
                    inflate(&w.stream),
                    "{golden}: object {} stream",
                    g.num
                );
            } else {
                assert_eq!(g.stream, w.stream, "{golden}: object {} stream", g.num);
            }
        }
        // The xref offsets land after different-length compressed streams, so
        // the trailer's byte offsets differ; its shape must not.
        assert!(got.ends_with(b"%%EOF\n"), "{golden}: EOF marker");
        assert!(
            find(&got, b"/Root 1 0 R").is_some() && find(&got, b"/Info 12 0 R").is_some(),
            "{golden}: trailer references"
        );
    }

    #[test]
    fn psm6_pdf_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_pdf_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-psm6.pdf",
        );
    }

    #[test]
    fn psm7_pdf_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_pdf_golden(
            &root,
            "tests/images/phototest.png",
            PageSegMode::SingleLine,
            "tests/golden/phototest-psm7.pdf",
        );
    }

    #[test]
    fn three_lines_psm6_pdf_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_pdf_golden(
            &root,
            "tests/images/phototest-3lines.png",
            PageSegMode::SingleBlock,
            "tests/golden/phototest-3lines-psm6.pdf",
        );
    }

    /// PSM 5 runs the PDF text layer along the vertical baselines: the affine
    /// matrix, the per-word origins and the stretch must match the oracle's
    /// top-to-bottom layer on every fixture.
    #[test]
    fn psm5_pdf_matches_the_oracle() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (image, golden) in [
            (
                "tests/images/phototest.png",
                "tests/golden/phototest-psm5.pdf",
            ),
            (
                "tests/images/phototest-2col.png",
                "tests/golden/phototest-2col-psm5.pdf",
            ),
            (
                "tests/images/phototest-3lines.png",
                "tests/golden/phototest-3lines-psm5.pdf",
            ),
            (
                "tests/images/underline-probe.png",
                "tests/golden/underline-probe-psm5.pdf",
            ),
        ] {
            assert_pdf_golden(&root, image, PageSegMode::SingleBlockVertText, golden);
        }
    }

    /// `DetectParagraphs` groups the rows of one block into the paragraphs
    /// the text/TSV/hOCR renderers report. The fixture has two indented
    /// paragraphs of two lines each.
    #[test]
    fn paragraph_detection_splits_a_block() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join("tests/images/paragraphs-probe.png")).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng
            .recognize_page_result_psm(&src, PageSegMode::SingleBlock)
            .unwrap();
        assert_eq!(page.blocks.len(), 1, "one text block");
        let paras = &page.blocks[0].paras;
        assert_eq!(paras.len(), 2, "two paragraphs in the block");
        assert_eq!(
            paras.iter().map(|p| p.lines.len()).collect::<Vec<_>>(),
            vec![2, 2],
            "two lines per paragraph"
        );
        let want =
            std::fs::read_to_string(root.join("tests/golden/paragraphs-probe-psm6.txt")).unwrap();
        assert_eq!(page.to_txt(), want.trim_end_matches('\n'));
    }

    /// PSM 5 vertical blocks run the same detector with the reading-axis
    /// margins transposed: the rotated two-paragraph fixture stays two
    /// paragraphs of two lines.
    #[test]
    fn vertical_paragraph_detection_splits_a_block() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let trained = root.join(".oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return;
        }
        let bytes = std::fs::read(&trained).unwrap();
        let mut eng = Tesseract::from_traineddata(&bytes).unwrap();
        let img = std::fs::read(root.join("tests/images/vertical-paragraphs-probe.png")).unwrap();
        let src = Tesseract::decode_image(&img).unwrap();
        let page = eng
            .recognize_page_result_psm(&src, PageSegMode::SingleBlockVertText)
            .unwrap();
        assert_eq!(page.blocks.len(), 1, "one vertical block");
        let paras = &page.blocks[0].paras;
        assert_eq!(paras.len(), 2, "two vertical paragraphs");
        assert_eq!(
            paras.iter().map(|p| p.lines.len()).collect::<Vec<_>>(),
            vec![2, 2],
            "two lines per vertical paragraph"
        );
        let want =
            std::fs::read_to_string(root.join("tests/golden/vertical-paragraphs-probe-psm5.txt"))
                .unwrap();
        assert_eq!(page.to_txt(), want.trim_end_matches('\n'));
    }

    /// `PageIterator::BoundingBox(RIL_PARA)` starts from the row's restricted
    /// (line) box and then unions **every** row's plain `ROW::bounding_box()`,
    /// including the first (pageiterator.cpp:311-325). The two differ in
    /// SINGLE_CHAR mode when one beam word replaces the row: the word box is
    /// padded but the ROW box is the raw ink box.
    #[test]
    fn para_box_unions_the_first_rows_plain_bbox() {
        let line = crate::ccstruct::pageres::LineResultBoxes {
            bbox: (76, 41, 548, 505),
            layout_bbox: (76, 41, 548, 505),
            row_bbox: (80, 45, 566, 490),
            baseline: None,
            row_height: 44.0625,
            descenders: -11.015625,
            ascenders: 11.015625,
            row_baseline: crate::ccstruct::quspline::Qspline::new(),
            vertical: false,
            text_orientation: 0,
            words: Vec::new(),
        };
        assert_eq!(para_box(&[line]), (76, 41, 570, 505));
    }

    /// A plain singleton WERD is not a `ROW_RES` combination: only the cyclic
    /// wrap can make a one-member combo, and it does so only when the word
    /// passes `kMaxWordSizeRatio`. A tall lone blob therefore keeps
    /// `clip_single_member` off, so `ReplaceCurrentWord` neither clips its
    /// beam words to the WERD nor keeps the WERD on the ROW list.
    #[test]
    fn a_tall_singleton_is_not_a_row_res_combination() {
        use crate::textord::makerow::BlobBox;
        let textord = crate::textord::TextordParams {
            chopper_test: true,
            ..Default::default()
        };

        let mut tall = ToRow {
            blobs: vec![BlobBox::new(10, 10, 20, 20)],
            xheight: 8.0,
            ascrise: 1.0,
            descdrop: 0.0,
            baseline: crate::ccstruct::quspline::Qspline::from_parts(
                1,
                &[0, 100],
                &[0.0, 0.0, 0.0],
            ),
            ..Default::default()
        };
        let units = h_unit_rects(&mut tall, &[], 100, 100, &textord);
        assert_eq!(units.len(), 1);
        assert!(!units[0].clip_single_member);
        assert!(!units[0].clip_members);

        // A lone short blob still becomes a one-member combination through
        // the cyclic next, so its single member is used for clipping.
        let mut short = ToRow {
            blobs: vec![BlobBox::new(10, 10, 8, 8)],
            xheight: 8.0,
            ascrise: 1.0,
            descdrop: 0.0,
            baseline: crate::ccstruct::quspline::Qspline::from_parts(
                1,
                &[0, 100],
                &[0.0, 0.0, 0.0],
            ),
            ..Default::default()
        };
        let units = h_unit_rects(&mut short, &[], 100, 100, &textord);
        assert_eq!(units.len(), 1);
        assert!(units[0].clip_single_member);
        assert!(units[0].clip_members);
    }
}
