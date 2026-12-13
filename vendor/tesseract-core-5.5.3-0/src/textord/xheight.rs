//! Port of the x-height estimation in textord/makerow.cpp: the mode search
//! over the blob heights and the x-height/ascender decision it makes, which
//! the baseline spline pass drives.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::statistics::Stats;

/// makerow.cpp:98 — the biggest piles the mode search keeps.
pub const MAX_HEIGHT_MODES: i32 = 12;
/// makerow.cpp:70.
pub const TEXTORD_MIN_XHEIGHT: i32 = 10;
/// makerow.cpp:84 — the fraction of a blob's height below which it counts as
/// floating (a mark, not a letter).
pub const TEXTORD_MIN_BLOB_HEIGHT_FRACTION: f64 = 0.75;
/// makerow.cpp:86/87 — the pile heights needed to make an x-height or an
/// ascender height.
pub const TEXTORD_XHEIGHT_MODE_FRACTION: f64 = 0.4;
pub const TEXTORD_ASCHEIGHT_MODE_FRACTION: f64 = 0.08;
/// makerow.cpp:89-92 — the accepted ratios of the ascender (respectively
/// descender) height to the x-height.
pub const TEXTORD_ASCX_RATIO_MIN: f64 = 1.25;
pub const TEXTORD_ASCX_RATIO_MAX: f64 = 1.8;
pub const TEXTORD_DESCX_RATIO_MIN: f64 = 0.25;
pub const TEXTORD_DESCX_RATIO_MAX: f64 = 0.6;

/// `compute_height_modes` (makerow.cpp:1624): the `maxmodes` biggest piles in
/// the height range, kept in the order they are found and thinned by replacing
/// the smallest when a bigger pile comes along.
pub fn compute_height_modes(
    heights: &Stats,
    min_height: i32,
    max_height: i32,
    modes: &mut [i32],
    maxmodes: i32,
) -> i32 {
    let src_count = max_height + 1 - min_height;
    let mut dest_count = 0i32;
    let mut least_count = i32::MAX;
    let mut least_index = -1i32;
    for src_index in 0..src_count {
        let pile_count = heights.pile_count(min_height + src_index);
        if pile_count == 0 {
            continue;
        }
        if dest_count < maxmodes {
            if pile_count < least_count {
                // Find the smallest in the array.
                least_count = pile_count;
                least_index = dest_count;
            }
            modes[dest_count as usize] = min_height + src_index;
            dest_count += 1;
        } else if pile_count >= least_count {
            // Shuffle the smallest out and put the new one on the end.
            while least_index < maxmodes - 1 {
                modes[least_index as usize] = modes[least_index as usize + 1];
                least_index += 1;
            }
            modes[maxmodes as usize - 1] = min_height + src_index;
            if pile_count == least_count {
                // The new one is the smallest.
                least_index = maxmodes - 1;
            } else {
                least_count = heights.pile_count(modes[0]);
                least_index = 0;
                for dest in 1..maxmodes {
                    let count = heights.pile_count(modes[dest as usize]);
                    if count < least_count {
                        least_count = count;
                        least_index = dest;
                    }
                }
            }
        }
    }
    dest_count
}

/// `compute_xheight_from_modes` (makerow.cpp:1475): look for the two most
/// frequent heights that look like an x-height and an x-height plus ascender,
/// falling back to the single most frequent height. The floating blob counts
/// are subtracted while the mode is chosen, since a mark's height is unlikely
/// to be the x-height, and restored afterwards because they still help the
/// descender search. Returns the x-height, the ascender rise and the count of
/// the chosen x-height.
pub fn compute_xheight_from_modes(
    heights: &mut Stats,
    floating_heights: &Stats,
    cap_only: bool,
    min_height: i32,
    max_height: i32,
    params: &crate::textord::TextordParams,
) -> (f32, f32, i32) {
    let mut blob_index = heights.mode();
    let blob_count = heights.pile_count(blob_index);
    if blob_count == 0 {
        return (0.0, 0.0, 0);
    }
    let mut modes = [0i32; MAX_HEIGHT_MODES as usize];
    let mut in_best_pile = false;
    let mut prev_size = i32::MIN;
    let mut best_count = 0;
    let mut mode_count = compute_height_modes(
        heights,
        min_height,
        max_height,
        &mut modes,
        MAX_HEIGHT_MODES,
    );
    if cap_only && mode_count > 1 {
        mode_count = 1;
    }
    let mut xheight = 0.0f32;
    let mut ascrise = 0.0f32;
    for x in 0..(mode_count - 1) {
        if modes[x as usize] != prev_size + 1 {
            in_best_pile = false; // Had an empty height.
        }
        let modes_x_count =
            heights.pile_count(modes[x as usize]) - floating_heights.pile_count(modes[x as usize]);
        if f64::from(modes_x_count) >= f64::from(blob_count) * params.xheight_mode_fraction
            && (in_best_pile || modes_x_count > best_count)
        {
            for asc in (x + 1)..mode_count {
                // C++ divides in `float` (`float ratio = ...`), so 18/10 is
                // 1.79999995 and passes the strict `< 1.8` upper bound. A
                // double ratio makes it exactly 1.8 and rejects the mode,
                // which shifted a whole block's x-height.
                let ratio = modes[asc as usize] as f32 / modes[x as usize] as f32;
                if params.ascx_ratio_min < f64::from(ratio)
                    && f64::from(ratio) < params.ascx_ratio_max
                    && f64::from(heights.pile_count(modes[asc as usize]))
                        >= f64::from(blob_count) * params.ascheight_mode_fraction
                {
                    if modes_x_count > best_count {
                        in_best_pile = true;
                        best_count = modes_x_count;
                    }
                    prev_size = modes[x as usize];
                    xheight = modes[x as usize] as f32;
                    ascrise = (modes[asc as usize] - modes[x as usize]) as f32;
                }
            }
        }
    }
    if xheight == 0.0 {
        // A single mode: take the floating blobs out before finding it, then
        // put them back.
        if floating_heights.get_total() > 0 {
            for x in min_height..max_height {
                heights.add(x, -floating_heights.pile_count(x));
            }
            blob_index = heights.mode();
            for x in min_height..max_height {
                heights.add(x, floating_heights.pile_count(x));
            }
        }
        xheight = blob_index as f32;
        ascrise = 0.0;
        best_count = heights.pile_count(blob_index);
    }
    (xheight, ascrise, best_count)
}

/// `ROW_CATEGORY` (makerow.h:67) — what the row's x-height evidence says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowCategory {
    /// The x-height could not be determined at all.
    Invalid,
    /// Ascenders were found, so the x-height is reliable.
    AscendersFound,
    /// Only descenders were found.
    DescendersFound,
    /// Neither ascenders nor descenders, so the row may be all caps.
    Unknown,
}

/// makerow.cpp:79/93.
pub const TEXTORD_MINXH: f64 = 0.25;
pub const TEXTORD_XHEIGHT_ERROR_MARGIN: f64 = 0.1;

/// `get_min_max_xheight` (makerow.h:86): the height range worth counting — a
/// quarter of the line size (never below the credible minimum) up to three
/// times the line size.
pub fn get_min_max_xheight(block_linesize: i32, min_xheight: i32, minxh: f64) -> (i32, i32) {
    let mut min_height = (f64::from(block_linesize) * minxh).floor() as i32;
    if min_height < min_xheight {
        min_height = min_xheight;
    }
    let max_height = (f64::from(block_linesize) * 3.0).ceil() as i32;
    (min_height, max_height)
}

/// `get_row_category` (makerow.h:94).
pub fn get_row_category(row: &crate::textord::makerow::ToRow) -> RowCategory {
    if row.xheight <= 0.0 {
        return RowCategory::Invalid;
    }
    if row.ascrise > 0.0 {
        RowCategory::AscendersFound
    } else if row.descdrop != 0.0 {
        RowCategory::DescendersFound
    } else {
        RowCategory::Unknown
    }
}

/// `within_error_margin` (makerow.h:102).
pub fn within_error_margin(test: f32, num: f32, margin: f64) -> bool {
    f64::from(test) >= f64::from(num) * (1.0 - margin)
        && f64::from(test) <= f64::from(num) * (1.0 + margin)
}

/// `correct_row_xheight` (makerow.cpp:1685): pull a row's x-height, ascender
/// rise and descender drop back towards the block's averages when the row's
/// own evidence is missing or ambiguous — an all-caps row is flagged and its
/// small-caps variant worked out.
pub fn correct_row_xheight(
    row: &mut crate::textord::makerow::ToRow,
    xheight: f32,
    ascrise: f32,
    descdrop: f32,
    params: &crate::textord::TextordParams,
) {
    let category = get_row_category(row);
    let normal_xheight = within_error_margin(row.xheight, xheight, params.xheight_error_margin);
    let cap_xheight =
        within_error_margin(row.xheight, xheight + ascrise, params.xheight_error_margin);
    match category {
        RowCategory::AscendersFound => {
            // Keep the row's own x-height but scale its descender drop.
            if row.descdrop >= 0.0 {
                row.descdrop = row.xheight * (descdrop / xheight);
            }
        }
        RowCategory::Invalid => {
            row.xheight = xheight;
            row.ascrise = ascrise;
            row.descdrop = descdrop;
        }
        // A row with descenders whose x-height is close to either the average
        // x-height or the cap height, or a row with neither whose x-height is
        // close to the average, takes the averages.
        RowCategory::DescendersFound if normal_xheight || cap_xheight => {
            row.xheight = xheight;
            row.ascrise = ascrise;
            row.descdrop = descdrop;
        }
        RowCategory::Unknown if normal_xheight => {
            row.xheight = xheight;
            row.ascrise = ascrise;
            row.descdrop = descdrop;
        }
        RowCategory::DescendersFound => {
            // Mostly lowercase, with the x-height computed correctly.
            row.ascrise = row.xheight * (ascrise / xheight);
        }
        RowCategory::Unknown => {
            // Otherwise the row is all caps or small caps.
            row.all_caps = true;
            if cap_xheight {
                row.xheight = xheight;
                row.ascrise = ascrise;
                row.descdrop = descdrop;
            } else {
                // Small caps, or caps with an odd x-height.
                row.ascrise = row.xheight * (ascrise / (xheight + ascrise));
                row.xheight -= row.ascrise;
                row.descdrop = row.xheight * (descdrop / xheight);
            }
        }
    }
}

/// makerow.cpp:88.
pub const TEXTORD_DESCHEIGHT_MODE_FRACTION: f64 = 0.08;
/// makerow.cpp:57 — take the baseline position from the spline.
pub const TEXTORD_FIX_XHEIGHT_BUG: bool = true;

/// `fill_heights` (makerow.cpp:1413): fill the histograms with the heights of
/// the blobs that are legal x-height candidates, measured from the baseline and
/// counted as floating when they are too short in relation to their top.
#[allow(clippy::too_many_arguments)]
pub fn fill_heights(
    row: &crate::textord::makerow::ToRow,
    gradient: f32,
    min_height: i32,
    max_height: i32,
    heights: &mut Stats,
    floating_heights: &mut Stats,
    page_height: i32,
    params: &crate::textord::TextordParams,
) {
    if row.blobs.is_empty() {
        return;
    }
    let has_rep_chars = row.rep_chars_marked && row.num_repeated_sets > 0;
    let mut i = 0usize;
    let n = row.blobs.len();
    while i < n {
        let b = &row.blobs[i];
        if !b.joined_to_prev {
            let xcentre = (f64::from(b.x) + f64::from(b.x + b.w)) / 2.0;
            // The row's baseline and parallel_c are y up (fit_lms_line converts
            // with the page height) while the box's y is the image row of its
            // top, so the top is brought into the baseline's frame before it is
            // measured against it. Leaving it top down made every `top` negative
            // and no height ever reached the statistics.
            let top = (page_height - b.y) as f32;
            let height = b.h as f32;
            let top = if params.fix_xheight_bug {
                top - row.baseline.y(xcentre) as f32
            } else {
                top - (gradient * xcentre as f32 + row.parallel_c)
            };
            if top >= min_height as f32 && top <= max_height as f32 {
                heights.add((top + 0.5).floor() as i32, 1);
                if f64::from(height / top) < TEXTORD_MIN_BLOB_HEIGHT_FRACTION {
                    floating_heights.add((top + 0.5).floor() as i32, 1);
                }
            }
        }
        // Skip the runs of repeated characters, since they would skew the
        // height statistics.
        if has_rep_chars && b.repeated_set != 0 {
            let repeated_set = b.repeated_set;
            i += 1;
            while i < n && row.blobs[i].repeated_set == repeated_set {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
}

/// `compute_row_descdrop` (makerow.cpp:1571): the descender drop of the row,
/// taken from the mode of the blob bottoms below the baseline, but only when
/// the potential ascenders and descenders together reach the expected fraction
/// of the row's blobs.
pub fn compute_row_descdrop(
    row: &crate::textord::makerow::ToRow,
    gradient: f32,
    xheight_blob_count: i32,
    asc_heights: &Stats,
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> i32 {
    // Count the potential ascenders in the row.
    let mut i_min = asc_heights.min_bucket();
    if f64::from(i_min) / f64::from(row.xheight) < params.ascx_ratio_min {
        i_min = (f64::from(row.xheight) * params.ascx_ratio_min + 0.5).floor() as i32;
    }
    let mut i_max = asc_heights.max_bucket();
    if f64::from(i_max) / f64::from(row.xheight) > params.ascx_ratio_max {
        i_max = (f64::from(row.xheight) * params.ascx_ratio_max).floor() as i32;
    }
    let mut num_potential_asc = 0;
    for i in i_min..=i_max {
        num_potential_asc += asc_heights.pile_count(i);
    }
    let min_height = (f64::from(row.xheight) * params.descx_ratio_min + 0.5).floor() as i32;
    let max_height = (f64::from(row.xheight) * params.descx_ratio_max).floor() as i32;
    let mut heights = Stats::new(min_height, max_height);
    for b in &row.blobs {
        if b.joined_to_prev {
            continue;
        }
        let xcentre = (f64::from(b.x) + f64::from(b.x + b.w)) / 2.0;
        // The distance of the blob's bottom below the baseline. The box stores
        // the image row of its top, so its bottom is brought into the y-up frame
        // the baseline lives in before the distance is taken.
        let bottom = (page_height - (b.y + b.h)) as f32;
        let height = gradient * xcentre as f32 + row.parallel_c - bottom;
        if height >= min_height as f32 && height <= max_height as f32 {
            heights.add((height + 0.5).floor() as i32, 1);
        }
    }
    let blob_index = heights.mode();
    let mut blob_count = heights.pile_count(blob_index);
    let total_fraction = params.descheight_mode_fraction + params.ascheight_mode_fraction;
    if f64::from(blob_count + num_potential_asc) < f64::from(xheight_blob_count) * total_fraction {
        blob_count = 0;
    }
    if blob_count > 0 { -blob_index } else { 0 }
}

/// `Textord::compute_row_xheight` (makerow.cpp:1379): the row's x-height, its
/// ascender rise and the evidence behind them, from the modes of the blob
/// heights.
#[allow(clippy::too_many_arguments)]
pub fn compute_row_xheight(
    row: &mut crate::textord::makerow::ToRow,
    rotation: (f32, f32),
    gradient: f32,
    block_line_size: i32,
    single_height_mode: bool,
    min_xheight: i32,
    page_height: i32,
    params: &crate::textord::TextordParams,
) {
    // Leaders must be marked before the height statistics exclude them.
    if !row.rep_chars_marked {
        crate::textord::makerow::mark_repeated_chars(row);
    }
    let (min_height, max_height) = get_min_max_xheight(block_line_size, min_xheight, params.minxh);
    let mut heights = Stats::new(min_height, max_height);
    let mut floating_heights = Stats::new(min_height, max_height);
    fill_heights(
        row,
        gradient,
        min_height,
        max_height,
        &mut heights,
        &mut floating_heights,
        page_height,
        params,
    );
    row.ascrise = 0.0;
    row.xheight = 0.0;
    let (xheight, ascrise, evidence) = compute_xheight_from_modes(
        &mut heights,
        &floating_heights,
        single_height_mode && rotation.1 == 0.0,
        min_height,
        max_height,
        params,
    );
    row.xheight = xheight;
    row.ascrise = ascrise;
    row.xheight_evidence = evidence;
    row.descdrop = 0.0;
    if row.xheight > 0.0 {
        let heights_for_drop = heights.clone();
        let drop = compute_row_descdrop(
            row,
            gradient,
            row.xheight_evidence,
            &heights_for_drop,
            page_height,
            params,
        );
        row.descdrop = drop as f32;
    }
}

/// `CCStruct` (ccstruct/ccstruct.h:31-35) — the ascender, descender and x-height
/// fractions, and the ratio that makes a cap height from an x-height.
pub const K_DESCENDER_FRACTION: f64 = 0.25;
pub const K_XHEIGHT_FRACTION: f64 = 0.5;
pub const K_ASCENDER_FRACTION: f64 = 0.25;
pub const K_XHEIGHT_CAP_RATIO: f64 =
    K_XHEIGHT_FRACTION / (K_XHEIGHT_FRACTION + K_ASCENDER_FRACTION);

/// `Textord::compute_block_xheight` (makerow.cpp:1273): the block's x-height
/// from the rows that found ascenders or descenders, or from the two modes of
/// the cap heights when none did, then every row is corrected towards it.
#[allow(clippy::too_many_arguments)]
pub fn compute_block_xheight(
    rows: &mut [crate::textord::makerow::ToRow],
    block_line_size: f32,
    rotation: (f32, f32),
    gradient: f32,
    single_height_mode: bool,
    min_xheight: i32,
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> (f32, f32, f32) {
    let asc_frac_xheight = K_ASCENDER_FRACTION / K_XHEIGHT_FRACTION;
    let desc_frac_xheight = K_DESCENDER_FRACTION / K_XHEIGHT_FRACTION;
    if rows.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    // The C++ passes the float `block->line_size` to `get_min_max_xheight`
    // and `compute_row_xheight` (both `int`), so those histograms use the
    // truncated value; the default block x-height below keeps the fraction
    // (makerow.cpp:1285, 1300, 1348).
    let line_size = block_line_size as i32;
    let (min_height, max_height) = get_min_max_xheight(line_size, min_xheight, params.minxh);
    let mut row_asc_xheights = Stats::new(min_height, max_height);
    let mut row_asc_ascrise = Stats::new(
        (f64::from(min_height) * asc_frac_xheight) as i32,
        (f64::from(max_height) * asc_frac_xheight) as i32,
    );
    let min_desc_height = (f64::from(min_height) * desc_frac_xheight) as i32;
    let max_desc_height = (f64::from(max_height) * desc_frac_xheight) as i32;
    let mut row_asc_descdrop = Stats::new(min_desc_height, max_desc_height);
    let mut row_desc_xheights = Stats::new(min_height, max_height);
    let mut row_desc_descdrop = Stats::new(min_desc_height, max_desc_height);
    let mut row_cap_xheights = Stats::new(min_height, max_height);
    let mut row_cap_floating_xheights = Stats::new(min_height, max_height);
    for row in rows.iter_mut() {
        // Compute the row's x-height when it has none yet.
        if row.xheight <= 0.0 {
            compute_row_xheight(
                row,
                rotation,
                gradient,
                line_size,
                single_height_mode,
                min_xheight,
                page_height,
                params,
            );
        }
        match get_row_category(row) {
            RowCategory::AscendersFound => {
                row_asc_xheights.add(row.xheight as i32, row.xheight_evidence);
                row_asc_ascrise.add(row.ascrise as i32, row.xheight_evidence);
                row_asc_descdrop.add(-row.descdrop as i32, row.xheight_evidence);
            }
            RowCategory::DescendersFound => {
                row_desc_xheights.add(row.xheight as i32, row.xheight_evidence);
                row_desc_descdrop.add(-row.descdrop as i32, row.xheight_evidence);
            }
            RowCategory::Unknown => {
                fill_heights(
                    row,
                    gradient,
                    min_height,
                    max_height,
                    &mut row_cap_xheights,
                    &mut row_cap_floating_xheights,
                    page_height,
                    params,
                );
            }
            RowCategory::Invalid => {}
        }
    }
    // The best guess of the block's x-height.
    let mut xheight;
    let mut ascrise = 0.0f32;
    let mut descdrop = 0.0f32;
    if row_asc_xheights.get_total() > 0 {
        xheight = row_asc_xheights.median() as f32;
        ascrise = row_asc_ascrise.median() as f32;
        descdrop = -row_asc_descdrop.median() as f32;
    } else if row_desc_xheights.get_total() > 0 {
        xheight = row_desc_xheights.median() as f32;
        descdrop = -row_desc_descdrop.median() as f32;
    } else if row_cap_xheights.get_total() > 0 {
        // Every row was ascenderless and descenderless: look for the two modes
        // that could be the x-height and the cap height, and treat the block as
        // all caps when no ascender mode appears.
        let (x, a, _) = compute_xheight_from_modes(
            &mut row_cap_xheights,
            &row_cap_floating_xheights,
            single_height_mode && rotation.1 == 0.0,
            min_height,
            max_height,
            params,
        );
        xheight = x;
        ascrise = a;
        if ascrise == 0.0 {
            xheight = row_cap_xheights.median() as f32 * K_XHEIGHT_CAP_RATIO as f32;
        }
    } else {
        xheight = block_line_size * K_XHEIGHT_FRACTION as f32;
    }
    // Correct the values if necessary.
    let mut corrected_xheight = false;
    if xheight < min_xheight as f32 {
        xheight = min_xheight as f32;
        corrected_xheight = true;
    }
    if corrected_xheight || ascrise <= 0.0 {
        ascrise = xheight * asc_frac_xheight as f32;
    }
    if corrected_xheight || descdrop >= 0.0 {
        descdrop = -(xheight * desc_frac_xheight as f32);
    }
    for row in rows.iter_mut() {
        correct_row_xheight(row, xheight, ascrise, descdrop, params);
    }
    (xheight, ascrise, descdrop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::makerow::ToRow;

    #[test]
    fn the_xheight_range_is_a_quarter_to_three_times_the_line() {
        // A line size of 40: a quarter is 10, and three times is 120.
        assert_eq!(
            get_min_max_xheight(40, TEXTORD_MIN_XHEIGHT, TEXTORD_MINXH),
            (10, 120)
        );
        // A tiny line size still gets the credible minimum.
        assert_eq!(
            get_min_max_xheight(20, TEXTORD_MIN_XHEIGHT, TEXTORD_MINXH),
            (TEXTORD_MIN_XHEIGHT, 60)
        );
        // `textord_min_xheight` raises the floor; a non-default value is
        // honored rather than ignored.
        assert_eq!(get_min_max_xheight(20, 30, TEXTORD_MINXH), (30, 60));
    }

    #[test]
    fn xheight_mode_ratio_uses_the_cpp_float_boundary() {
        // C++ divides the modes as `float`, so 18/10 is 1.79999995 and passes
        // the strict `< 1.8` bound. A double ratio would reject it and pick
        // the 18/24 pair instead, changing the block x-height.
        let mut heights = Stats::new(0, 60);
        for h in [10, 18, 22, 24] {
            heights.add(h, 1);
        }
        let floating = Stats::new(0, 60);
        let (xh, asc, _) = compute_xheight_from_modes(
            &mut heights,
            &floating,
            false,
            0,
            60,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(xh, 10.0);
        assert_eq!(asc, 8.0);
    }

    #[test]
    fn the_row_category_follows_the_evidence() {
        let mut row = ToRow::default();
        assert_eq!(get_row_category(&row), RowCategory::Invalid);
        row.xheight = 10.0;
        assert_eq!(get_row_category(&row), RowCategory::Unknown);
        row.descdrop = -2.0;
        assert_eq!(get_row_category(&row), RowCategory::DescendersFound);
        row.ascrise = 5.0;
        assert_eq!(get_row_category(&row), RowCategory::AscendersFound);
    }

    #[test]
    fn an_invalid_row_takes_the_block_averages() {
        let mut row = ToRow::default();
        correct_row_xheight(
            &mut row,
            12.0,
            6.0,
            -3.0,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(row.xheight, 12.0);
        assert_eq!(row.ascrise, 6.0);
        assert_eq!(row.descdrop, -3.0);
        assert!(!row.all_caps);
    }

    #[test]
    fn a_caps_row_is_flagged_and_small_caps_worked_out() {
        // The row's own x-height is well above the block average and its cap
        // height, so it is an all-caps row with an odd x-height: the small-caps
        // path splits the height into an x-height and an ascender.
        let mut row = ToRow {
            xheight: 20.0,
            ..Default::default()
        };
        correct_row_xheight(
            &mut row,
            10.0,
            5.0,
            -2.0,
            &crate::textord::TextordParams::default(),
        );
        assert!(row.all_caps, "flagged all caps");
        assert!(row.xheight < 20.0, "the height was split");
        assert!(row.ascrise > 0.0, "an ascender part was taken out");
    }

    #[test]
    fn the_modes_keep_the_biggest_piles() {
        let mut heights = Stats::new(0, 40);
        heights.add(10, 5);
        heights.add(20, 9);
        heights.add(30, 3);
        heights.add(15, 1);
        let mut modes = [0i32; MAX_HEIGHT_MODES as usize];
        let count = compute_height_modes(&heights, 0, 40, &mut modes, MAX_HEIGHT_MODES);
        assert_eq!(count, 4);
        let mut found: Vec<i32> = modes[..count as usize].to_vec();
        found.sort_unstable();
        assert_eq!(found, vec![10, 15, 20, 30]);
    }

    #[test]
    fn a_single_mode_becomes_the_xheight() {
        // One clearly dominant height: no ascenders are found.
        let mut heights = Stats::new(0, 40);
        heights.add(12, 10);
        heights.add(25, 1);
        let floating = Stats::new(0, 40);
        let (xheight, ascrise, count) = compute_xheight_from_modes(
            &mut heights,
            &floating,
            false,
            0,
            40,
            &crate::textord::TextordParams::default(),
        );
        assert!((xheight - 12.0).abs() < 1e-6, "the mode");
        assert_eq!(ascrise, 0.0, "no ascender");
        assert_eq!(count, 10);
    }

    #[test]
    fn an_ascender_mode_sets_the_ascrise() {
        // The x-height pile at 10 and an ascender pile at 15 (ratio 1.5).
        let mut heights = Stats::new(0, 40);
        heights.add(10, 10);
        heights.add(15, 4);
        let floating = Stats::new(0, 40);
        let (xheight, ascrise, count) = compute_xheight_from_modes(
            &mut heights,
            &floating,
            false,
            0,
            40,
            &crate::textord::TextordParams::default(),
        );
        assert!((xheight - 10.0).abs() < 1e-6, "the x-height");
        assert!((ascrise - 5.0).abs() < 1e-6, "the ascender rise");
        assert_eq!(count, 10);
    }

    /// `textord_ascheight_mode_fraction` gates the ascender pile.
    #[test]
    fn ascheight_mode_fraction_is_read() {
        let mut heights = Stats::new(0, 40);
        heights.add(10, 10);
        heights.add(15, 4);
        let floating = Stats::new(0, 40);
        let p = crate::textord::TextordParams {
            ascheight_mode_fraction: 0.9,
            ..crate::textord::TextordParams::default()
        };
        let (xheight, ascrise, _) =
            compute_xheight_from_modes(&mut heights, &floating, false, 0, 40, &p);
        assert!((xheight - 10.0).abs() < 1e-6);
        assert_eq!(ascrise, 0.0, "the high fraction rejects the ascender pile");
    }

    #[test]
    fn cap_only_keeps_the_top_mode() {
        let mut heights = Stats::new(0, 40);
        heights.add(10, 10);
        heights.add(15, 4);
        let floating = Stats::new(0, 40);
        let (xheight, ascrise, _) = compute_xheight_from_modes(
            &mut heights,
            &floating,
            true,
            0,
            40,
            &crate::textord::TextordParams::default(),
        );
        // With only the top mode considered there is no pair to compare.
        assert!(xheight > 0.0);
        assert_eq!(ascrise, 0.0);
    }
}

/// Branches of the x-height helpers that had no test: the row categories, the
/// error margin, the arms of `correct_row_xheight`, and the credible minimum of
/// `get_min_max_xheight`.
#[cfg(test)]
mod branch_tests {
    use super::*;
    use crate::textord::makerow::{BlobBox, ToRow};

    fn row(xheight: f32, ascrise: f32, descdrop: f32) -> ToRow {
        ToRow {
            blobs: vec![BlobBox::new(0, 0, 4, 4)],
            xheight,
            ascrise,
            descdrop,
            ..Default::default()
        }
    }

    /// `get_row_category` (makerow.h:94) in all four of its answers.
    #[test]
    fn the_row_categories_cover_every_answer() {
        assert_eq!(get_row_category(&row(0.0, 3.0, 2.0)), RowCategory::Invalid);
        assert_eq!(
            get_row_category(&row(10.0, 3.0, 2.0)),
            RowCategory::AscendersFound
        );
        assert_eq!(
            get_row_category(&row(10.0, 0.0, 2.0)),
            RowCategory::DescendersFound
        );
        assert_eq!(get_row_category(&row(10.0, 0.0, 0.0)), RowCategory::Unknown);
        // A row with neither rise nor drop but with an x-height is unknown, and
        // the ascender answer wins over the descender one when both are there.
        assert_eq!(
            get_row_category(&row(10.0, 3.0, 0.0)),
            RowCategory::AscendersFound
        );
    }

    /// `within_error_margin` (makerow.h:102) includes both ends of the band.
    #[test]
    fn the_error_margin_includes_its_ends() {
        assert!(within_error_margin(10.0, 10.0, 0.1));
        assert!(within_error_margin(9.0, 10.0, 0.1), "the low end");
        assert!(within_error_margin(11.0, 10.0, 0.1), "the high end");
        assert!(!within_error_margin(8.9, 10.0, 0.1));
        assert!(!within_error_margin(11.1, 10.0, 0.1));
    }

    /// The credible minimum never falls below `textord_min_xheight`, and the
    /// maximum is three times the line size.
    #[test]
    fn a_small_line_size_clamps_the_minimum_xheight() {
        let (min, max) = get_min_max_xheight(20, TEXTORD_MIN_XHEIGHT, TEXTORD_MINXH);
        assert_eq!(
            min, TEXTORD_MIN_XHEIGHT,
            "clamped up to the credible minimum"
        );
        assert_eq!(max, 60, "three times the line size");
        let (big_min, _) = get_min_max_xheight(400, TEXTORD_MIN_XHEIGHT, TEXTORD_MINXH);
        assert!(
            big_min > TEXTORD_MIN_XHEIGHT,
            "and a large one is not clamped"
        );
    }

    /// An invalid row takes the block's averages outright.
    #[test]
    fn an_invalid_row_takes_the_averages() {
        let mut r = row(0.0, 0.0, 0.0);
        correct_row_xheight(
            &mut r,
            12.0,
            4.0,
            3.0,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(r.xheight, 12.0);
        assert_eq!(r.ascrise, 4.0);
        assert_eq!(r.descdrop, 3.0);
    }

    /// A row with ascenders keeps its own x-height but scales its descender
    /// drop, and does not touch a drop that is already negative.
    #[test]
    fn an_ascender_row_scales_its_descender_drop() {
        let mut r = row(10.0, 3.0, 2.0);
        correct_row_xheight(
            &mut r,
            5.0,
            4.0,
            6.0,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(r.xheight, 10.0, "its own x-height stands");
        assert_eq!(
            r.descdrop,
            10.0 * (6.0 / 5.0),
            "scaled by the block's ratio"
        );

        let mut negative = row(10.0, 3.0, -2.0);
        correct_row_xheight(
            &mut negative,
            5.0,
            4.0,
            6.0,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(negative.descdrop, -2.0, "a negative drop is left alone");
    }

    /// A row with descenders whose x-height is nowhere near the averages really
    /// is a lowercase row: only its ascender rise is scaled.
    #[test]
    fn a_mostly_lowercase_row_scales_its_ascender_rise() {
        let mut r = row(30.0, 0.0, 2.0);
        correct_row_xheight(
            &mut r,
            10.0,
            4.0,
            3.0,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(r.xheight, 30.0, "the x-height was computed correctly");
        assert_eq!(r.ascrise, 30.0 * (4.0 / 10.0), "and the rise is scaled");
        assert!(!r.all_caps);
    }

    /// A row whose x-height is close to the block's takes the averages instead.
    #[test]
    fn a_row_near_the_average_takes_it() {
        let mut near = row(10.0, 0.0, 2.0);
        correct_row_xheight(
            &mut near,
            10.0,
            4.0,
            3.0,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(near.xheight, 10.0);
        assert_eq!(near.ascrise, 4.0);
        assert_eq!(near.descdrop, 3.0);
    }

    /// A row with neither rise nor drop and no evidence for either is all caps,
    /// which the pass flags.
    #[test]
    fn an_unknown_row_is_flagged_all_caps() {
        let mut r = row(30.0, 0.0, 0.0);
        correct_row_xheight(
            &mut r,
            10.0,
            4.0,
            3.0,
            &crate::textord::TextordParams::default(),
        );
        assert!(r.all_caps, "it is flagged, not corrected");
    }

    /// The single-row modes have no row evidence, so the default block
    /// x-height is `line_size * kXHeightFraction`; the C++ keeps the float
    /// `block->line_size` here even though the histograms truncate it. PSM 10
    /// on `phototest-3lines` depends on the fraction (44.41964 → 22.20982).
    #[test]
    fn block_xheight_keeps_the_fractional_line_size() {
        let mut rows = vec![ToRow::default()];
        let (xheight, ascrise, descdrop) = compute_block_xheight(
            &mut rows,
            44.41964,
            (1.0, 0.0),
            0.0,
            false,
            TEXTORD_MIN_XHEIGHT,
            500,
            &crate::textord::TextordParams::default(),
        );
        assert!((xheight - 22.20982).abs() < 1e-4, "xheight={xheight}");
        assert!((ascrise - 11.104_91).abs() < 1e-4, "ascrise={ascrise}");
        assert!((descdrop + 11.104_91).abs() < 1e-4, "descdrop={descdrop}");
    }
}
