//! Port of the `src/textord/*` layout analysis: blob grading and row
//! formation (makerow), column/partition finding (colfind/tabfind),
//! baselines and x-height, pitch and word segmentation, and the noise-row
//! cleanup chain.

/// The behavioral `textord_*` tuning values the ported stages expose.
///
/// The defaults are the C++ parameter-registry defaults, so a default
/// `TextordParams` reproduces the port's previous hard-coded constants.
/// Display/debug-only `textord_*` knobs are intentionally not represented:
/// the port has no debug windows, and they never change recognition.
#[derive(Clone, Copy, Debug)]
pub struct TextordParams {
    /// `textord_underline_width` (makerow.cpp:83) — underline width in line sizes.
    pub underline_width: f64,
    /// `textord_min_blob_height_fraction` (makerow.cpp:90).
    pub min_blob_height_fraction: f64,
    /// `textord_max_blob_overlaps` (makerow.cpp:73).
    pub max_blob_overlaps: i32,
    /// `textord_heavy_nr` (makerow.cpp:46) — vigorous noise removal.
    pub heavy_nr: bool,
    /// `textord_min_xheight` (makerow.h:62) — minimum credible x-height.
    pub min_xheight: i32,
    /// `textord_pitch_range` (tovars.cpp:30) — ± search around the initial pitch.
    pub pitch_range: i32,
    /// `tosp_ignore_big_gaps` / `tosp_ignore_very_big_gaps` (tospace.cpp).
    pub ignore_big_gaps: f64,
    pub ignore_very_big_gaps: f64,
    /// `tosp_gap_factor` and the kern-gap ratios (tospace.cpp).
    pub gap_factor: f64,
    pub kern_gap_factor1: f64,
    pub kern_gap_factor2: f64,
    pub kern_gap_factor3: f64,
    /// Punctuation/flip switches used by `make_a_word_break`.
    pub force_wordbreak_on_punct: bool,
    pub rule_9_test_punct: bool,
    pub all_flips_fuzzy: bool,
    pub flip_fuzz_sp_to_kn: bool,
    pub flip_fuzz_kn_to_sp: bool,

    /// `tosp_*` spacing statistics and word-break tuning.
    pub only_use_prop_rows: bool,
    pub use_pre_chopping: bool,
    pub block_use_cert_spaces: bool,
    pub row_use_cert_spaces: bool,
    pub narrow_blobs_not_cert: bool,
    pub row_use_cert_spaces1: bool,
    pub fuzzy_space_factor: f64,
    pub fuzzy_space_factor1: f64,
    pub fuzzy_space_factor2: f64,
    pub init_guess_kn_mult: f64,
    pub init_guess_xht_mult: f64,
    pub min_sane_kn_sp: f64,
    pub silly_kn_sp_gap: f64,
    pub max_sane_kn_thresh: f64,
    pub old_sp_kn_th_factor: f64,
    pub table_kn_sp_ratio: f64,
    pub table_xht_sp_ratio: f64,
    pub table_fuzzy_kn_sp_ratio: f64,
    pub fuzzy_limit_all: bool,
    pub fuzzy_sp_fraction: f64,
    pub fuzzy_kn_fraction: f64,
    pub enough_small_gaps: f64,
    pub recovery_isolated_row_stats: bool,
    pub large_kerning: f64,
    pub dont_fool_with_small_kerns: f64,
    pub only_use_xht_gaps: bool,
    pub enough_space_samples_for_median: i32,
    pub redo_kern_limit: i32,
    pub few_samples: i32,
    pub short_row: i32,
    pub old_to_method: bool,
    pub old_to_constrain_sp_kn: bool,
    pub old_to_bug_fix: bool,
    pub only_small_gaps_for_kern: bool,
    pub threshold_bias1: f64,
    pub threshold_bias2: f64,
    pub sanity_method: i32,
    pub use_xht_gaps: bool,
    pub stats_use_xht_gaps: bool,
    pub improve_thresh: bool,
    pub narrow_fraction: f64,
    pub narrow_aspect_ratio: f64,
    pub wide_fraction: f64,
    pub wide_aspect_ratio: f64,
    pub near_lh_edge: f64,
    pub chop_width: f64,
    pub underline_offset: f64,
    pub underline_threshold: f64,
    pub fp_chop_error: i32,
    pub max_noise_size: i32,
    pub noise_area_ratio: f64,
    pub initialx_ile: f64,
    pub initialasc_ile: f64,
    pub width_limit: f64,
    pub min_linesize: f64,
    pub excess_blobsize: f64,
    pub min_blobs_in_row: i32,
    pub skew_ile: f64,
    pub biased_skewcalc: bool,
    pub fix_makerow_bug: bool,
    pub interpolating_skew: bool,
    pub linespace_iqrlimit: f64,
    pub expansion_factor: f64,
    pub occupancy_threshold: f64,
    pub new_initial_xheight: bool,
    pub overlap_x: f64,
    pub skew_lag: f64,
    pub skewsmooth_offset: f64,
    pub skewsmooth_offset2: f64,
    pub xheight_mode_fraction: f64,
    pub ascheight_mode_fraction: f64,
    pub descheight_mode_fraction: f64,
    pub ascx_ratio_min: f64,
    pub ascx_ratio_max: f64,
    pub descx_ratio_min: f64,
    pub descx_ratio_max: f64,
    pub xheight_error_margin: f64,
    pub fix_xheight_bug: bool,

    pub words_veto_power: i32,
    pub words_pitchsd_threshold: f64,
    pub words_def_fixed: f64,
    pub words_def_prop: f64,
    pub wordstats_smooth_factor: f64,
    pub words_maxspace: f64,
    pub words_default_maxspace: f64,
    pub words_default_minspace: f64,
    pub words_min_minspace: f64,
    pub words_default_nonspace: f64,
    pub words_default_prop_nonspace: f64,
    pub dotmatrix_gap: i32,
    pub pitch_rowsimilarity: f64,
    pub spacesize_ratioprop: f64,
    pub fpiqr_ratio: f64,
    pub max_pitch_iqr: f64,
    pub all_prop: bool,
    pub noise_sizefraction: i32,
    pub noise_sizelimit: f64,
    pub noise_translimit: i32,
    pub noise_normratio: f64,
    pub noise_syfract: f64,
    pub noise_sxfract: f64,
    pub noise_sncount: i32,
    pub noise_hfract: f64,
    pub oldbl_split_splines: bool,
    pub oldbl_merge_parts: bool,
    pub oldbl_holed_losscount: i32,
    pub oldbl_dot_error_size: f64,
    pub oldbl_jumplimit: f64,
    pub noise_rejwords: bool,
    pub noise_rejrows: bool,
    pub no_rejects: bool,
    pub old_baselines: bool,
    pub oldbl_paradef: bool,
    pub old_xheight: bool,
    pub really_old_xheight: bool,
    pub oldbl_corrfix: bool,
    pub oldbl_xhfix: bool,
    pub oldbl_xhfract: f64,
    pub ocropus_mode: bool,
    pub do_invert: bool,
    pub restore_underlines: bool,
    pub spline_minblobs: i32,
    pub spline_medianwin: i32,
    pub spline_shift_fraction: f64,
    pub minxh: f64,
    pub parallel_baselines: bool,
    pub straight_baselines: bool,
    pub single_height_mode: bool,
    pub lms_line_trials: i32,
    pub blshift_maxshift: f64,
    pub blshift_xfraction: f64,
    pub words_definite_spread: f64,
    pub words_initial_lower: f64,
    pub words_initial_upper: f64,
    pub words_minlarge: f64,
    pub block_words_initial_lower: f64,
    pub block_words_initial_upper: f64,
    pub words_default_fixed_space: f64,
    pub words_default_fixed_limit: f64,
    pub gapmap_use_ends: bool,
    pub gapmap_no_isolated_quanta: bool,
    pub gapmap_big_gaps: f64,
    pub projection_scale: f64,
    pub balance_factor: f64,
    pub pitsync_joined_edge: f64,
    pub flip_caution: f64,
    pub pass_wide_fuzz_sp_to_context: f64,
    pub rep_space: f64,
    pub disable_pitch_test: bool,
    pub fast_pitch_test: bool,
    pub force_make_prop_words: bool,
    pub chopper_test: bool,
    pub lstm_choice_mode: i32,
    pub lstm_choice_iterations: i32,
    pub lstm_rating_coefficient: f64,
}

impl Default for TextordParams {
    fn default() -> Self {
        TextordParams {
            underline_width: 2.0,
            min_blob_height_fraction: 0.75,
            max_blob_overlaps: 4,
            heavy_nr: false,
            min_xheight: 10,
            pitch_range: 2,
            ignore_big_gaps: -1.0,
            ignore_very_big_gaps: 3.5,
            gap_factor: 0.83,
            kern_gap_factor1: 2.0,
            kern_gap_factor2: 1.3,
            kern_gap_factor3: 2.5,
            force_wordbreak_on_punct: false,
            rule_9_test_punct: false,
            all_flips_fuzzy: false,
            flip_fuzz_sp_to_kn: true,
            flip_fuzz_kn_to_sp: true,

            only_use_prop_rows: true,
            use_pre_chopping: false,
            block_use_cert_spaces: true,
            row_use_cert_spaces: true,
            narrow_blobs_not_cert: true,
            row_use_cert_spaces1: true,
            fuzzy_space_factor: 0.6,
            fuzzy_space_factor1: 0.5,
            fuzzy_space_factor2: 0.72,
            init_guess_kn_mult: 2.2,
            init_guess_xht_mult: 0.28,
            min_sane_kn_sp: 1.5,
            silly_kn_sp_gap: 0.2,
            max_sane_kn_thresh: 5.0,
            old_sp_kn_th_factor: 2.0,
            table_kn_sp_ratio: 2.25,
            table_xht_sp_ratio: 0.33,
            table_fuzzy_kn_sp_ratio: 3.0,
            fuzzy_limit_all: true,
            fuzzy_sp_fraction: 0.5,
            fuzzy_kn_fraction: 0.5,
            enough_small_gaps: 0.65,
            recovery_isolated_row_stats: true,
            large_kerning: 0.19,
            dont_fool_with_small_kerns: -1.0,
            only_use_xht_gaps: false,
            enough_space_samples_for_median: 3,
            redo_kern_limit: 10,
            few_samples: 40,
            short_row: 20,
            old_to_method: false,
            old_to_constrain_sp_kn: false,
            old_to_bug_fix: false,
            only_small_gaps_for_kern: false,
            threshold_bias1: 0.0,
            threshold_bias2: 0.0,
            sanity_method: 1,
            use_xht_gaps: true,
            stats_use_xht_gaps: true,
            improve_thresh: false,
            narrow_fraction: 0.3,
            narrow_aspect_ratio: 0.48,
            wide_fraction: 0.52,
            wide_aspect_ratio: 0.0,
            near_lh_edge: 0.0,
            chop_width: 1.5,
            underline_offset: 0.1,
            underline_threshold: 0.5,
            fp_chop_error: 2,
            max_noise_size: 7,
            noise_area_ratio: 0.7,
            initialx_ile: 0.75,
            initialasc_ile: 0.9,
            width_limit: 8.0,
            min_linesize: 1.25,
            excess_blobsize: 1.3,
            min_blobs_in_row: 4,
            skew_ile: 0.5,
            biased_skewcalc: true,
            fix_makerow_bug: true,
            interpolating_skew: true,
            linespace_iqrlimit: 0.2,
            expansion_factor: 1.0,
            occupancy_threshold: 0.4,
            new_initial_xheight: true,
            overlap_x: 0.375,
            skew_lag: 0.02,
            skewsmooth_offset: 4.0,
            skewsmooth_offset2: 1.0,
            xheight_mode_fraction: 0.4,
            ascheight_mode_fraction: 0.08,
            descheight_mode_fraction: 0.08,
            ascx_ratio_min: 1.25,
            ascx_ratio_max: 1.8,
            descx_ratio_min: 0.25,
            descx_ratio_max: 0.6,
            xheight_error_margin: 0.1,
            fix_xheight_bug: true,

            words_veto_power: 5,
            words_pitchsd_threshold: 0.040,
            words_def_fixed: 0.016,
            words_def_prop: 0.090,
            wordstats_smooth_factor: 0.05,
            words_maxspace: 4.0,
            words_default_maxspace: 3.5,
            words_default_minspace: 0.6,
            words_min_minspace: 0.3,
            words_default_nonspace: 0.2,
            words_default_prop_nonspace: 0.25,
            dotmatrix_gap: 3,
            pitch_rowsimilarity: 0.08,
            spacesize_ratioprop: 2.0,
            fpiqr_ratio: 1.5,
            max_pitch_iqr: 0.20,
            all_prop: false,
            noise_sizefraction: 10,
            noise_sizelimit: 0.5,
            noise_translimit: 16,
            noise_normratio: 2.0,
            noise_syfract: 0.2,
            noise_sxfract: 0.4,
            noise_sncount: 1,
            noise_hfract: 0.015625,
            oldbl_split_splines: true,
            oldbl_merge_parts: true,
            oldbl_holed_losscount: 10,
            oldbl_dot_error_size: 1.26,
            oldbl_jumplimit: 0.15,
            noise_rejwords: true,
            noise_rejrows: true,
            no_rejects: false,
            old_baselines: true,
            oldbl_paradef: true,
            old_xheight: false,
            really_old_xheight: false,
            oldbl_corrfix: true,
            oldbl_xhfix: false,
            oldbl_xhfract: 0.4,
            ocropus_mode: false,
            do_invert: true,
            restore_underlines: true,
            spline_minblobs: 8,
            spline_medianwin: 6,
            spline_shift_fraction: 0.02,
            minxh: 0.25,
            parallel_baselines: true,
            straight_baselines: false,
            single_height_mode: false,
            lms_line_trials: 12,
            blshift_maxshift: 0.0,
            blshift_xfraction: 9.99,
            words_definite_spread: 0.30,
            words_initial_lower: 0.25,
            words_initial_upper: 0.15,
            words_minlarge: 0.75,
            block_words_initial_lower: 0.5,
            block_words_initial_upper: 0.15,
            words_default_fixed_space: 0.75,
            words_default_fixed_limit: 0.6,
            gapmap_use_ends: false,
            gapmap_no_isolated_quanta: false,
            gapmap_big_gaps: 1.75,
            projection_scale: 0.200,
            balance_factor: 1.0,
            pitsync_joined_edge: 0.75,
            flip_caution: 0.0,
            pass_wide_fuzz_sp_to_context: 0.75,
            rep_space: 1.6,
            disable_pitch_test: false,
            fast_pitch_test: false,
            force_make_prop_words: false,
            chopper_test: false,
            lstm_choice_mode: 0,
            lstm_choice_iterations: 5,
            lstm_rating_coefficient: 5.0,
        }
    }
}

pub mod alignedblob;
pub mod baselinedetect;
pub mod baselinespline;
pub mod blkocc;
pub mod blobgrid;
pub mod colfind;
pub mod colpartition;
pub mod colpartitiongrid;
pub mod colpartitionset;
pub mod fpchop;
pub mod gap_map;
pub mod imagefind;
pub mod lgsort;
pub mod linefind;
pub mod makerow;
pub mod noiserows;
pub mod oldbasel;
pub mod pitsync;
pub mod scanedg;
pub mod sortflts;
pub mod strokewidth;
pub mod tabfind;
pub mod tabvector;
pub mod textlineprojection;
pub mod topitch;
pub mod tordmain;
pub mod tospace;
pub mod underlin;
pub mod wordseg;
pub mod workingpartset;
pub mod xheight;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textord_defaults_match_the_ported_constants() {
        let p = TextordParams::default();
        assert_eq!(p.underline_width, blkocc::TEXTORD_UNDERLINE_WIDTH);
        assert_eq!(
            p.min_blob_height_fraction,
            blkocc::TEXTORD_MIN_BLOB_HEIGHT_FRACTION
        );
        assert_eq!(p.max_blob_overlaps, blkocc::TEXTORD_MAX_BLOB_OVERLAPS);
        assert!(!p.heavy_nr);
        assert_eq!(p.min_xheight, xheight::TEXTORD_MIN_XHEIGHT);
        assert_eq!(p.pitch_range, wordseg::TEXTORD_PITCH_RANGE);
        assert_eq!(p.ignore_big_gaps, tospace::TOSP_IGNORE_BIG_GAPS);
        assert_eq!(p.ignore_very_big_gaps, tospace::TOSP_IGNORE_VERY_BIG_GAPS);
        assert_eq!(p.gap_factor, tospace::TOSP_GAP_FACTOR);
        assert_eq!(p.kern_gap_factor1, tospace::TOSP_KERN_GAP_FACTOR1);
        assert_eq!(p.kern_gap_factor2, tospace::TOSP_KERN_GAP_FACTOR2);
        assert_eq!(p.kern_gap_factor3, tospace::TOSP_KERN_GAP_FACTOR3);
        assert!(!p.force_wordbreak_on_punct);
        assert!(!p.rule_9_test_punct);
        assert!(!p.all_flips_fuzzy);
        assert!(p.flip_fuzz_sp_to_kn);
        assert!(p.flip_fuzz_kn_to_sp);
        assert!(p.only_use_prop_rows);
        assert!(!p.use_pre_chopping);
        assert!(p.block_use_cert_spaces);
        assert!(p.row_use_cert_spaces);
        assert!(p.narrow_blobs_not_cert);
        assert!(p.row_use_cert_spaces1);
        assert_eq!(p.fuzzy_space_factor, tospace::TOSP_FUZZY_SPACE_FACTOR);
        assert_eq!(p.fuzzy_space_factor1, tospace::TOSP_FUZZY_SPACE_FACTOR1);
        assert_eq!(p.fuzzy_space_factor2, tospace::TOSP_FUZZY_SPACE_FACTOR2);
        assert_eq!(p.init_guess_kn_mult, tospace::TOSP_INIT_GUESS_KN_MULT);
        assert_eq!(p.init_guess_xht_mult, tospace::TOSP_INIT_GUESS_XHT_MULT);
        assert_eq!(p.min_sane_kn_sp, tospace::TOSP_MIN_SANE_KN_SP);
        assert_eq!(p.silly_kn_sp_gap, tospace::TOSP_SILLY_KN_SP_GAP);
        assert_eq!(p.max_sane_kn_thresh, tospace::TOSP_MAX_SANE_KN_THRESH);
        assert_eq!(p.old_sp_kn_th_factor, tospace::TOSP_OLD_SP_KN_TH_FACTOR);
        assert_eq!(p.table_kn_sp_ratio, tospace::TOSP_TABLE_KN_SP_RATIO);
        assert_eq!(p.table_xht_sp_ratio, tospace::TOSP_TABLE_XHT_SP_RATIO);
        assert_eq!(
            p.table_fuzzy_kn_sp_ratio,
            tospace::TOSP_TABLE_FUZZY_KN_SP_RATIO
        );
        assert!(p.fuzzy_limit_all);
        assert_eq!(p.fuzzy_sp_fraction, tospace::TOSP_FUZZY_SP_FRACTION);
        assert_eq!(p.fuzzy_kn_fraction, tospace::TOSP_FUZZY_KN_FRACTION);
        assert_eq!(p.enough_small_gaps, tospace::TOSP_ENOUGH_SMALL_GAPS);
        assert!(p.recovery_isolated_row_stats);
        assert_eq!(p.large_kerning, tospace::TOSP_LARGE_KERNING);
        assert_eq!(
            p.dont_fool_with_small_kerns,
            tospace::TOSP_DONT_FOOL_WITH_SMALL_KERNS
        );
        assert!(!p.only_use_xht_gaps);
        assert_eq!(
            p.enough_space_samples_for_median,
            tospace::TOSP_ENOUGH_SPACE_SAMPLES_FOR_MEDIAN
        );
        assert_eq!(p.redo_kern_limit, tospace::TOSP_REDO_KERN_LIMIT);
        assert_eq!(p.few_samples, tospace::TOSP_FEW_SAMPLES);
        assert_eq!(p.short_row, tospace::TOSP_SHORT_ROW);
        assert_eq!(p.chop_width, blkocc::TEXTORD_CHOP_WIDTH);
        assert_eq!(p.underline_offset, underlin::TEXTORD_UNDERLINE_OFFSET);
        assert_eq!(p.underline_threshold, blkocc::TEXTORD_UNDERLINE_THRESHOLD);
        assert_eq!(p.fp_chop_error, underlin::TEXTORD_FP_CHOP_ERROR);
        assert_eq!(p.max_noise_size, tordmain::TEXTORD_MAX_NOISE_SIZE);
        assert_eq!(p.noise_area_ratio, tordmain::TEXTORD_NOISE_AREA_RATIO);
        assert_eq!(p.initialx_ile, tordmain::TEXTORD_INITIALX_ILE);
        assert_eq!(p.initialasc_ile, tordmain::TEXTORD_INITIALASC_ILE);
        assert_eq!(p.width_limit, tordmain::TEXTORD_WIDTH_LIMIT);
        assert_eq!(p.min_linesize, tordmain::TEXTORD_MIN_LINESIZE);
        assert_eq!(p.excess_blobsize, tordmain::TEXTORD_EXCESS_BLOBSIZE);
        assert_eq!(p.min_blobs_in_row, makerow::TEXTORD_MIN_BLOBS_IN_ROW);
        assert_eq!(p.skew_ile, makerow::TEXTORD_SKEW_ILE);
        assert!(p.biased_skewcalc);
        assert!(p.fix_makerow_bug);
        assert!(p.interpolating_skew);
        assert_eq!(p.linespace_iqrlimit, makerow::TEXTORD_LINESPACE_IQR_LIMIT);
        assert_eq!(p.expansion_factor, makerow::TEXTORD_EXPANSION_FACTOR);
        assert_eq!(p.occupancy_threshold, makerow::TEXTORD_OCCUPANCY_THRESHOLD);
        assert!(p.new_initial_xheight);
        assert_eq!(p.overlap_x, makerow::TEXTORD_OVERLAP_X as f64);
        assert!((p.skew_lag - f64::from(makerow::TEXTORD_SKEW_LAG)).abs() < 1e-9);
        assert_eq!(
            p.skewsmooth_offset,
            makerow::TEXTORD_SKEWSMOOTH_OFFSET as f64
        );
        assert_eq!(
            p.skewsmooth_offset2,
            makerow::TEXTORD_SKEWSMOOTH_OFFSET2 as f64
        );
        assert_eq!(
            p.xheight_mode_fraction,
            xheight::TEXTORD_XHEIGHT_MODE_FRACTION
        );
        assert_eq!(
            p.ascheight_mode_fraction,
            xheight::TEXTORD_ASCHEIGHT_MODE_FRACTION
        );
        assert_eq!(
            p.descheight_mode_fraction,
            xheight::TEXTORD_DESCHEIGHT_MODE_FRACTION
        );
        assert_eq!(p.ascx_ratio_min, xheight::TEXTORD_ASCX_RATIO_MIN);
        assert_eq!(p.ascx_ratio_max, xheight::TEXTORD_ASCX_RATIO_MAX);
        assert_eq!(p.descx_ratio_min, xheight::TEXTORD_DESCX_RATIO_MIN);
        assert_eq!(p.descx_ratio_max, xheight::TEXTORD_DESCX_RATIO_MAX);
        assert_eq!(
            p.xheight_error_margin,
            xheight::TEXTORD_XHEIGHT_ERROR_MARGIN
        );
        assert!(p.fix_xheight_bug);
        assert_eq!(p.words_veto_power, wordseg::TEXTORD_WORDS_VETO_POWER);
        assert_eq!(
            p.words_pitchsd_threshold,
            wordseg::TEXTORD_WORDS_PITCHSD_THRESHOLD
        );
        assert_eq!(p.words_def_fixed, wordseg::TEXTORD_WORDS_DEF_FIXED);
        assert_eq!(p.words_def_prop, wordseg::TEXTORD_WORDS_DEF_PROP);
        assert_eq!(
            p.wordstats_smooth_factor,
            wordseg::TEXTORD_WORDSTATS_SMOOTH_FACTOR
        );
        assert_eq!(p.words_maxspace, wordseg::TEXTORD_WORDS_MAXSPACE);
        assert_eq!(
            p.words_default_maxspace,
            wordseg::TEXTORD_WORDS_DEFAULT_MAXSPACE
        );
        assert_eq!(
            p.words_default_minspace,
            wordseg::TEXTORD_WORDS_DEFAULT_MINSPACE
        );
        assert_eq!(p.words_min_minspace, wordseg::TEXTORD_WORDS_MIN_MINSPACE);
        assert_eq!(
            p.words_default_nonspace,
            wordseg::TEXTORD_WORDS_DEFAULT_NONSPACE
        );
        assert_eq!(
            p.words_default_prop_nonspace,
            wordseg::WORDS_DEFAULT_PROP_NONSPACE
        );
        assert_eq!(p.dotmatrix_gap, wordseg::TEXTORD_DOTMATRIX_GAP);
        assert_eq!(p.pitch_rowsimilarity, wordseg::TEXTORD_PITCH_ROWSIMILARITY);
        assert_eq!(p.spacesize_ratioprop, wordseg::TEXTORD_SPACESIZE_RATIOPROP);
        assert_eq!(p.fpiqr_ratio, wordseg::TEXTORD_FPIQR_RATIO);
        assert_eq!(p.max_pitch_iqr, wordseg::TEXTORD_MAX_PITCH_IQR);
        assert!(!p.all_prop);
        assert_eq!(p.noise_sizefraction, tordmain::TEXTORD_NOISE_SIZEFRACTION);
        assert_eq!(p.noise_sizelimit, tordmain::TEXTORD_NOISE_SIZELIMIT);
        assert_eq!(p.noise_translimit, tordmain::TEXTORD_NOISE_TRANSLIMIT);
        assert_eq!(p.noise_normratio, tordmain::TEXTORD_NOISE_NORMRATIO);
        assert_eq!(p.noise_syfract, tordmain::TEXTORD_NOISE_SYFRACT);
        assert_eq!(p.noise_sxfract, tordmain::TEXTORD_NOISE_SXFRACT);
        assert_eq!(p.noise_sncount, tordmain::TEXTORD_NOISE_SNCOUNT);
        assert_eq!(p.noise_hfract, tordmain::TEXTORD_NOISE_HFRACT);
        assert!(p.oldbl_split_splines);
        assert!(p.oldbl_merge_parts);
        assert_eq!(p.oldbl_holed_losscount, oldbasel::OLD_BL_HOLED_LOSSCOUNT);
        assert_eq!(p.oldbl_dot_error_size, oldbasel::OLD_BL_DOT_ERROR_SIZE);
        assert_eq!(p.oldbl_jumplimit, oldbasel::OLD_BL_JUMP_LIMIT);
        assert!(p.noise_rejwords);
        assert!(p.noise_rejrows);
        assert!(!p.no_rejects);
        assert!(p.old_baselines);
        assert!(p.oldbl_paradef);
        assert!(!p.old_xheight);
        assert!(!p.really_old_xheight);
        assert!(p.oldbl_corrfix);
        assert!(!p.oldbl_xhfix);
        assert_eq!(p.oldbl_xhfract, 0.4);
        assert!(!p.ocropus_mode);
        assert!(p.do_invert);
        assert!(p.restore_underlines);
        assert_eq!(p.spline_minblobs, 8);
        assert_eq!(p.spline_medianwin, 6);
        assert_eq!(p.spline_shift_fraction, 0.02);
        assert_eq!(p.minxh, 0.25);
        assert!(p.parallel_baselines);
        assert!(!p.straight_baselines);
        assert!(!p.single_height_mode);
        assert_eq!(p.lms_line_trials, 12);
        assert_eq!(p.blshift_maxshift, 0.0);
        assert_eq!(p.blshift_xfraction, 9.99);
        assert_eq!(p.words_definite_spread, 0.30);
        assert_eq!(p.words_initial_lower, 0.25);
        assert_eq!(p.words_initial_upper, 0.15);
        assert_eq!(p.words_minlarge, 0.75);
        assert_eq!(p.block_words_initial_lower, 0.5);
        assert_eq!(p.block_words_initial_upper, 0.15);
        assert_eq!(p.words_default_fixed_space, 0.75);
        assert_eq!(p.words_default_fixed_limit, 0.6);
        assert!(!p.gapmap_use_ends);
        assert!(!p.gapmap_no_isolated_quanta);
        assert_eq!(p.gapmap_big_gaps, 1.75);
        assert_eq!(p.projection_scale, 0.200);
        assert_eq!(p.balance_factor, 1.0);
        assert_eq!(p.pitsync_joined_edge, 0.75);
        assert_eq!(p.flip_caution, 0.0);
        assert_eq!(p.pass_wide_fuzz_sp_to_context, 0.75);
        assert_eq!(p.rep_space, 1.6);
        assert!(!p.disable_pitch_test);
        assert!(!p.fast_pitch_test);
        assert!(!p.force_make_prop_words);
        assert!(!p.chopper_test);
        assert_eq!(p.lstm_choice_mode, 0);
        assert_eq!(p.lstm_choice_iterations, 5);
        assert_eq!(p.lstm_rating_coefficient, 5.0);
    }
}
