//! Pure-Rust implementation of the Tesseract OCR engine, ported from
//! tesseract 5.5.3.
//!
//! The module layout mirrors the C++ source tree so each file can be ported
//! and diffed one-to-one against the reference (the modules below are
//! internals, public only under the `internals` feature):
//!
//! - `pix` — leptonica replacement: bitmaps, connected components, scaling
//! - `ccutil` — unicode, parameter registry, tessdata container
//! - `ccstruct` — shared geometry (boxes, blobs, outlines, splines)
//! - `lstm` — network deserialization, forward pass, CTC beam search
//! - `textord` — binarization helpers and page layout analysis
//! - `ccmain` — thresholder and recognition control
//! - `dict` — DAWG dictionary and user word/pattern tries
//! - [`api`] — the public engine API
//!
//! The output renderers (txt / hOCR / TSV / ALTO / PAGE / PDF / …) live in the
//! CLI crate: the C++ keeps them in `api/`, but they are file-level I/O and
//! belong with the `tesseract` binary (`crates/tesseract-cli`).
//!
//! # Status
//!
//! PSM 0–13 are wired: the full LSTM pipeline for 1 and 3–13, the layout-only
//! PSM 2 special path ([`api::Tesseract::analyse_layout`]), and OSD for PSM 0
//! and the orientation stage of PSM 1/12 (the `classify` OSD static-classifier
//! subset over `osd.traineddata`). Multi-page TIFF and image-list inputs are
//! supported by the CLI. The output is byte-identical to the reference on the
//! committed test corpus; the remaining deviations are recorded in
//! `docs/known-deviations.md`. The legacy recognition engine (OEM 0) is not
//! implemented.
//!
//! # Stability
//!
//! The stable surface is [`api`], and it is the semver contract:
//!
//! - the engine and its results: [`api::Tesseract`], [`api::OsdEngine`],
//!   [`api::OsdPage`], [`api::PageSegMode`], [`api::LineResult`],
//!   [`api::RecognizedWord`], [`api::LayoutInfo`], [`api::LayoutAnalysis`]
//!   and [`api::RawPix`];
//! - the parameter structs mirroring the C++ registry:
//!   [`api::ThresholdMethod`], [`api::ThresholdParams`],
//!   [`api::TextordParams`], [`api::UserDictOptions`];
//! - the renderer support helpers the CLI reads: [`api::TESSERACT_VERSION`],
//!   the hOCR/ALTO/PAGE document headers and footers, [`api::PdfWriterInfo`],
//!   [`api::formatted_date`] and [`api::clamp_scan_res`].
//!
//! The six-level result model entry points (`recognize_page_result`,
//! `recognize_page_result_psm`) are internals-only: they are compiled in
//! under the default `internals` feature. Every other module is the port's
//! internals — the C++ classes and free functions in Rust form. They are
//! public under that feature so the crate's own oracle comparisons can
//! drive them directly, hidden from the documentation, and may change in
//! any release. With `default-features = false` only the stable surface
//! remains; CI builds and lints that configuration.
//!
//! With `internals` off the ported modules become `pub(crate)` implementation
//! details. Most of their surface exists only for the internals API and the
//! oracle tests, so it is legitimately unreachable from the stable build; the
//! dead-code and unused-import allowances below are scoped to those modules
//! (and to `api`'s internals-only result pipeline) instead of being applied
//! crate-wide. The stable entry points themselves keep the normal lints.
#[cfg_attr(not(feature = "internals"), allow(dead_code))]
pub mod api;

#[cfg(feature = "internals")]
#[doc(hidden)]
pub mod ccmain;
#[cfg(not(feature = "internals"))]
#[allow(dead_code, unused_imports)]
pub(crate) mod ccmain;
#[cfg(feature = "internals")]
#[doc(hidden)]
pub mod ccstruct;
#[cfg(not(feature = "internals"))]
#[allow(dead_code, unused_imports)]
pub(crate) mod ccstruct;
#[cfg(feature = "internals")]
#[doc(hidden)]
pub mod ccutil;
#[cfg(not(feature = "internals"))]
#[allow(dead_code, unused_imports)]
pub(crate) mod ccutil;
#[cfg(feature = "internals")]
#[doc(hidden)]
pub mod classify;
#[cfg(not(feature = "internals"))]
#[allow(dead_code, unused_imports)]
pub(crate) mod classify;
#[cfg(feature = "internals")]
#[doc(hidden)]
pub mod dict;
#[cfg(not(feature = "internals"))]
#[allow(dead_code, unused_imports)]
pub(crate) mod dict;
#[cfg(feature = "internals")]
#[doc(hidden)]
pub mod lstm;
#[cfg(not(feature = "internals"))]
#[allow(dead_code, unused_imports)]
pub(crate) mod lstm;
#[cfg(feature = "internals")]
#[doc(hidden)]
pub mod pix;
#[cfg(not(feature = "internals"))]
#[allow(dead_code, unused_imports)]
pub(crate) mod pix;
#[cfg(feature = "internals")]
#[doc(hidden)]
pub mod textord;
#[cfg(not(feature = "internals"))]
#[allow(dead_code, unused_imports)]
pub(crate) mod textord;
