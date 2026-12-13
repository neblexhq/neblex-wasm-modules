//! The legacy (Tesseract engine) post-processing result model and the three
//! passes Tesseract runs after legacy recognition:
//!
//! - [`reject`] — `ccmain/reject.cpp`: the reject map, `make_reject_map`,
//!   the 1Il heuristics and the contextual 0/O and hyphen flips.
//! - [`docqual`] — `ccmain/docqual.cpp`: blob/outline quality, page/block/row
//!   rejection, and the UNLV tilde-crunch helpers.
//! - [`fixspace`] — `ccmain/fixspace.cpp`: fuzzy-space permutation search and
//!   fixed-pitch noise-blob splitting.
//!
//! The port's LSTM engine compiles these passes out, exactly as the C++'s
//! `DISABLED_LEGACY_ENGINE` build does. The model here is the explicit
//! `WERD_RES`/`REJMAP`/`PAGE_RES` subset so the passes are implemented and
//! tested rather than deferred behind the M8 legacy classifier.

pub mod docqual;
pub mod driver;
pub mod fixspace;
pub mod model;
pub mod reject;

pub use docqual::{
    convert_bad_unlv_chs, count_outline_errs, doc_and_block_rejection, failure_count, garbage_word,
    merge_tess_fails, noise_outlines, potential_word_crunch, quality_based_rejection,
    reject_whole_page, terrible_word_crunch, tilde_crunch, tilde_delete, unrej_good_chs,
    unrej_good_quality_words, word_blob_quality, word_char_quality, word_deletable,
    word_outline_errs,
};
pub use driver::{LegacyPasses, PageQuality};
pub use fixspace::{
    MatchWords, PERFECT_WERDS, blob_noise_score, break_noisiest_blob_word, digit_or_numeric_punct,
    eval_word_spacing, fix_fuzzy_space_list, fix_fuzzy_spaces, fix_noisy_space_list,
    fix_sp_fp_word, fixspace_thinks_word_done, fp_eval_word_spacing, initialise_search,
    transform_to_next_perm, worst_noise_blob,
};
pub use model::{
    AcceptableWordType, BlobShape, BlockRes, CrunchMode, Denorm, DictProbe, GarbageLevel,
    LegacyParams, PageRes, Rej, RejMap, RowRes, TBox, WerdChoice, WerdResult, WordSet,
    acceptable_word_string, first_alphanum_index, first_alphanum_offset, safe_dict_word,
};
pub use reject::{
    compute_reject_threshold, count_alphanums, dont_allow_1il, flip_0o, flip_hyphens,
    make_reject_map, one_ell_conflict, reject_blanks, reject_edge_blobs, reject_i_1_l,
    reject_mostly_rejects, reject_poor_matches, repeated_nonalphanum_wd, set_done,
};
