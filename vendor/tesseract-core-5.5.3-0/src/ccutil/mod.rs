//! Ported from `src/ccutil/*` — foundational utilities.
//!
//! - [`serialis`] TFile byte stream with endianness auto-detection
//! - [`tessdatamanager`] .traineddata container parsing
//! - [`unicharset`] character set + properties (text format load/save)
//!
//! Implemented incrementally during M0: params registry and tprintf follow.

pub mod genericheap;
pub mod params_registry;
pub mod serialis;
pub mod statistics;
pub mod tessdatamanager;
pub mod trand;
pub mod unicharcompress;
pub mod unicharset;
