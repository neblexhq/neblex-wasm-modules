//! `oldbasel.cpp` — the "old" baseline fitter: per-row quadratic splines from
//! the blobs' bottom modes, with stepped-spline splitting, partition merging
//! and neighbour correlation. `textord_old_baselines` defaults on
//! (makerow.cpp:55), so `make_spline_rows` runs this before the
//! baseline-detect pass, which is what measures each row twice and gives the
//! oracle its two block averages.
//!
//! The C++'s switches all sit at their defaults and the port hardcodes them
//! the way it hardcodes `TEXTORD_FIX_XHEIGHT_BUG`:
//! `textord_really_old_xheight`/`textord_old_xheight` are false, so
//! `correlate_with_stats` is dead code and `correlate_lines` ends in
//! `compute_block_xheight`; `textord_ocropus_mode` is false, which only the
//! dead code reads.

use crate::ccstruct::detlinefit::DetLineFit;
use crate::ccstruct::quadlsq::Qlsq;
use crate::ccstruct::quspline::Qspline;
use crate::ccutil::statistics::Stats;
use crate::textord::baselinespline::box_next_pre_chopped;
use crate::textord::blobgrid::GridBox;
use crate::textord::makerow::ToRow;
use crate::textord::xheight::{compute_block_xheight, compute_row_xheight};

/// `textord_oldbl_split_splines` (oldbasel.cpp:40).
pub const OLD_BL_SPLIT_SPLINES: bool = true;
/// `textord_oldbl_merge_parts` (oldbasel.cpp:41).
pub const OLD_BL_MERGE_PARTS: bool = true;
/// `oldbl_holed_losscount` (oldbasel.cpp:46).
pub const OLD_BL_HOLED_LOSSCOUNT: i32 = 10;
/// `oldbl_dot_error_size` (oldbasel.cpp:47).
pub const OLD_BL_DOT_ERROR_SIZE: f64 = 1.26;
/// `textord_oldbl_jumplimit` (oldbasel.cpp:48).
pub const OLD_BL_JUMP_LIMIT: f64 = 0.15;

/// `TURNLIMIT` (oldbasel.cpp:54) — min size for turning point.
const TURNLIMIT: i32 = 1;
/// `MINASCRISE` (oldbasel.cpp:59) — min ascender/desc step.
const MIN_ASCRISE: f64 = 2.0;
/// `MAXHEIGHT` (oldbasel.cpp:61) — max blob height.
const MAXHEIGHT: i32 = 300;
/// `MAXOVERLAP` (oldbasel.cpp:62) — max 10% missed overlap.
const MAXOVERLAP: f64 = 0.1;
/// `MAXBADRUN` (oldbasel.cpp:63) — max non best for failed.
const MAXBADRUN: i32 = 2;
/// `MAXPARTS` (oldbasel.cpp:66).
const MAXPARTS: i32 = 6;
/// `SPLINESIZE` (oldbasel.cpp:67).
const SPLINESIZE: i32 = 23;

/// `Textord::make_old_baselines` (oldbasel.cpp:79): fit each row's baseline
/// the old way, retrying failed rows against the previous row's spline, then
/// correlate the block.
///
/// Both the C++ row array and the port's Vec are ordered top row first, so a
/// plain forward walk is the C++'s list walk.
#[allow(clippy::too_many_arguments)]
pub fn make_old_baselines(
    rows: &mut [ToRow],
    gradient: f32,
    line_size: i32,
    line_size_f: f32,
    page_height: i32,
    block_box: (i32, i32),
    rotation: (f32, f32),
    min_xheight: i32,
    params: &crate::textord::TextordParams,
) -> (f32, f32, f32) {
    let mut prev_baseline: Option<Qspline> = None; // nothing yet
    for row in rows.iter_mut() {
        find_textlines(
            row,
            line_size,
            page_height,
            block_box,
            2,
            None,
            rotation,
            min_xheight,
            params,
        );
        if row.xheight <= 0.0 {
            if let Some(prev) = prev_baseline.clone() {
                find_textlines(
                    row,
                    line_size,
                    page_height,
                    block_box,
                    2,
                    Some(&prev),
                    rotation,
                    min_xheight,
                    params,
                );
            }
        }
        if row.xheight > 0.0 {
            // Was a good one.
            prev_baseline = Some(row.baseline.clone());
        } else {
            prev_baseline = None;
        }
    }
    correlate_lines(
        rows,
        gradient,
        line_size,
        line_size_f,
        page_height,
        block_box,
        rotation,
        min_xheight,
        params,
    )
}

/// `Textord::correlate_lines` (oldbasel.cpp:116): fix rows with a bad spline
/// fit from their neighbours, then take the block's x-height — through
/// `compute_block_xheight`, since both `textord_really_old_xheight` and
/// `textord_old_xheight` default off.
#[allow(clippy::too_many_arguments)]
fn correlate_lines(
    rows: &mut [ToRow],
    gradient: f32,
    line_size: i32,
    line_size_f: f32,
    page_height: i32,
    block_box: (i32, i32),
    rotation: (f32, f32),
    min_xheight: i32,
    params: &crate::textord::TextordParams,
) -> (f32, f32, f32) {
    if rows.is_empty() {
        // Default value; none to do.
        return (line_size_f, 0.0, 0.0);
    }
    // Try to fix bad lines.
    correlate_neighbours(
        rows,
        line_size,
        page_height,
        block_box,
        rotation,
        min_xheight,
        params,
    );
    if params.really_old_xheight || params.old_xheight {
        (correlate_with_stats(rows, params) as f32, 0.0, 0.0)
    } else {
        compute_block_xheight(
            rows,
            line_size_f,
            rotation,
            gradient,
            params.single_height_mode,
            min_xheight,
            page_height,
            params,
        )
    }
}

/// `Textord::correlate_neighbours` (oldbasel.cpp:153): retry the rows whose
/// quadratic fit failed against their nearest decent neighbours, first at
/// degree 2, then degree 1, then flip the negative x-height back positive as
/// the make-do value.
fn correlate_neighbours(
    rows: &mut [ToRow],
    line_size: i32,
    page_height: i32,
    block_box: (i32, i32),
    rotation: (f32, f32),
    min_xheight: i32,
    params: &crate::textord::TextordParams,
) {
    let rowcount = rows.len();
    for rowindex in 0..rowcount {
        if rows[rowindex].xheight >= 0.0 {
            continue; // quadratic didn't fail
        }
        // Decent row above: step back over failed rows and non-overlapping
        // splines, starting two rows up.
        let mut otherrow = rowindex as i64 - 2;
        while otherrow >= 0
            && (rows[otherrow as usize].xheight < 0.0
                || !rows[rowindex]
                    .baseline
                    .overlaps(&rows[otherrow as usize].baseline, MAXOVERLAP))
        {
            otherrow -= 1;
        }
        let upperrow = otherrow;
        // Decent row below.
        let mut otherrow = rowindex + 1;
        while otherrow < rowcount
            && (rows[otherrow].xheight < 0.0
                || !rows[rowindex]
                    .baseline
                    .overlaps(&rows[otherrow].baseline, MAXOVERLAP))
        {
            otherrow += 1;
        }
        let lowerrow = otherrow;
        if upperrow >= 0 {
            let spline = rows[upperrow as usize].baseline.clone();
            find_textlines(
                &mut rows[rowindex],
                line_size,
                page_height,
                block_box,
                2,
                Some(&spline),
                rotation,
                min_xheight,
                params,
            );
        }
        if rows[rowindex].xheight < 0.0 && lowerrow < rowcount {
            let spline = rows[lowerrow].baseline.clone();
            find_textlines(
                &mut rows[rowindex],
                line_size,
                page_height,
                block_box,
                2,
                Some(&spline),
                rotation,
                min_xheight,
                params,
            );
        }
        if rows[rowindex].xheight < 0.0 {
            if upperrow >= 0 {
                let spline = rows[upperrow as usize].baseline.clone();
                find_textlines(
                    &mut rows[rowindex],
                    line_size,
                    page_height,
                    block_box,
                    1,
                    Some(&spline),
                    rotation,
                    min_xheight,
                    params,
                );
            } else if lowerrow < rowcount {
                let spline = rows[lowerrow].baseline.clone();
                find_textlines(
                    &mut rows[rowindex],
                    line_size,
                    page_height,
                    block_box,
                    1,
                    Some(&spline),
                    rotation,
                    min_xheight,
                    params,
                );
            }
        }
    }
    // Linear failed rows make do with their flipped (positive) x-height.
    for row in rows.iter_mut() {
        if row.xheight < 0.0 {
            row.xheight = -row.xheight;
        }
    }
}

/// `get_blob_coords` (oldbasel.cpp:415): fill the boxes of the row's blobs
/// (merged boxes for joined blobs), count the runs of lost (too small) blobs
/// to decide the line is holed, and return the first guess at the line height
/// from the heights' lower quartile.
fn get_blob_coords(
    row: &ToRow,
    lineheight: i32,
    page_height: i32,
    params: &crate::textord::TextordParams,
) -> (Vec<GridBox>, bool, i32) {
    if row.blobs.is_empty() {
        return (Vec::new(), false, 0); // none
    }
    let mut heightstat = Stats::new(0, MAXHEIGHT - 1);
    let mut blob_it = 0usize;
    let mut maxlosscount = 0i32;
    let mut losscount = 0i32;
    // The C++ writes each box into a fixed slot and lets the next box
    // overwrite a lost blob's slot, so the array ends up with `outcount`
    // merged boxes; the port mirrors that with a slot write + truncate.
    let mut blobcoords: Vec<GridBox> = vec![
        GridBox {
            left: 0,
            bottom: 0,
            right: 0,
            top: 0
        };
        row.blobs.len()
    ];
    let mut blobindex = 0usize;
    loop {
        let box_ = box_next_pre_chopped(&row.blobs, &mut blob_it, page_height);
        let cycled = blob_it == 0;
        blobcoords[blobindex] = box_;
        let height = box_.height();
        if f64::from(height) > f64::from(lineheight) * 0.25 {
            heightstat.add(height, 1);
        }
        if blobindex == 0 || f64::from(height) > f64::from(lineheight) * 0.25 || cycled {
            blobindex += 1; // no of merged blobs
            losscount = 0;
        } else {
            let width = box_.width();
            if f64::from(height) < f64::from(width) * params.oldbl_dot_error_size
                && f64::from(width) < f64::from(height) * params.oldbl_dot_error_size
            {
                // Counts as dot.
                blobindex += 1;
                losscount = 0;
            } else {
                losscount += 1; // lost it
                if losscount > maxlosscount {
                    // Remember max.
                    maxlosscount = losscount;
                }
            }
        }
        if cycled {
            break;
        }
    }

    let holed_line = maxlosscount > params.oldbl_holed_losscount;
    blobcoords.truncate(blobindex);
    let guess = if heightstat.get_total() > 1 {
        heightstat.ile(0.25) as i32 // guess x-height
    } else {
        blobcoords[0].height()
    };
    (blobcoords, holed_line, guess)
}

/// `Textord::find_textlines` (oldbasel.cpp:324): compute the baseline for the
/// given row — first approximation from the previous row's spline (or a
/// constrained straight line when the line is holed), then partition the
/// blobs, refit, split stepped splines, and measure the row.
#[allow(clippy::too_many_arguments)]
const X_HEIGHT_FRACTION: f32 = 0.7;
const DESCENDER_FRACTION: f32 = 0.5;
const MIN_ASC_FRACTION: f32 = 0.20;
const MIN_DESC_FRACTION: f32 = 0.25;
const MAXHEIGHTVARIANCE: f32 = 0.15;
const HEIGHTBUCKETS: i32 = 200;
const MODENUM: usize = 10;

/// `correlate_with_stats` (oldbasel.cpp:217): the old x-height path's block
/// statistics. Adjusts every row's x-height/ascender/descender from the block
/// averages and returns the block x-height.
fn correlate_with_stats(rows: &mut [ToRow], params: &crate::textord::TextordParams) -> i32 {
    let rowcount = rows.len() as i32;
    let mut lineheight = 0.0f32;
    let mut ascheight = 0.0f32;
    let mut fullheight = 0.0f32;
    let mut descheight = 0.0f32;
    let (mut xcount, mut fullcount, mut desccount) = (0i32, 0i32, 0i32);
    for row in rows.iter() {
        if row.ascrise > 0.0 {
            lineheight += row.xheight;
            ascheight += row.ascrise;
            xcount += 1;
        } else {
            fullheight += row.xheight;
            fullcount += 1;
        }
        if row.descdrop < 0.0 {
            descheight += row.descdrop;
            desccount += 1;
        }
    }
    if xcount > 0 && (!params.oldbl_corrfix || xcount >= fullcount) {
        lineheight /= xcount as f32;
        fullheight = lineheight + ascheight / xcount as f32;
        if fullheight < lineheight * (1.0 + MIN_ASC_FRACTION) {
            fullheight = lineheight * (1.0 + MIN_ASC_FRACTION);
        }
    } else {
        fullheight /= fullcount.max(1) as f32;
        lineheight = fullheight * X_HEIGHT_FRACTION;
    }
    if desccount > 0 && (!params.oldbl_corrfix || desccount >= rowcount / 2) {
        descheight /= desccount as f32;
    } else {
        descheight = -lineheight * DESCENDER_FRACTION;
    }
    let minascheight = lineheight * MIN_ASC_FRACTION;
    let mindescheight = -lineheight * MIN_DESC_FRACTION;
    for row in rows.iter_mut() {
        row.all_caps = false;
        if row.xheight != 0.0 && row.ascrise / row.xheight < MIN_ASC_FRACTION {
            if row.xheight >= lineheight * (1.0 - MAXHEIGHTVARIANCE)
                && row.xheight <= lineheight * (1.0 + MAXHEIGHTVARIANCE)
            {
                row.ascrise = fullheight - lineheight;
                row.xheight = lineheight;
            } else if row.xheight >= fullheight * (1.0 - MAXHEIGHTVARIANCE)
                && row.xheight <= fullheight * (1.0 + MAXHEIGHTVARIANCE)
            {
                row.ascrise = row.xheight - lineheight;
                row.xheight = lineheight;
                row.all_caps = true;
            } else {
                row.ascrise = (fullheight - lineheight) * row.xheight / fullheight;
                row.xheight -= row.ascrise;
                row.all_caps = true;
            }
            if row.ascrise < minascheight {
                row.ascrise = row.xheight * ((1.0 - X_HEIGHT_FRACTION) / X_HEIGHT_FRACTION);
            }
        }
        if row.descdrop > mindescheight {
            if row.xheight >= lineheight * (1.0 - MAXHEIGHTVARIANCE)
                && row.xheight <= lineheight * (1.0 + MAXHEIGHTVARIANCE)
            {
                row.descdrop = descheight;
            } else {
                row.descdrop = -row.xheight * DESCENDER_FRACTION;
            }
        }
    }
    lineheight as i32
}

/// `old_first_xheight` (oldbasel.cpp:1337): the wiseowl x-height from the
/// blob heights above the baseline.
fn old_first_xheight(
    row: &mut ToRow,
    blobcoords: &[GridBox],
    initialheight: i32,
    baseline: &Qspline,
    jumplimit: f32,
    params: &crate::textord::TextordParams,
) {
    let blobcount = blobcoords.len();
    if blobcount == 0 {
        return;
    }
    let mut heightstat = Stats::new(0, HEIGHTBUCKETS - 1);
    let lineheight;
    if blobcount > 1 {
        for b in blobcoords {
            let xcentre = (b.left + b.right) / 2;
            let height = (b.top as f32 - baseline.y(f64::from(xcentre)) as f32 + 0.5) as i32;
            if height as f64 > initialheight as f64 * params.oldbl_xhfract
                && height > params.min_xheight
            {
                heightstat.add(height, 1);
            }
        }
        if heightstat.get_total() > 3 {
            let mut lh = heightstat.ile(0.25) as i32;
            if lh <= 0 {
                lh = heightstat.ile(0.5) as i32;
            }
            lineheight = lh;
        } else {
            lineheight = initialheight;
        }
    } else {
        let b = &blobcoords[0];
        lineheight =
            (b.top as f32 - baseline.y(f64::from((b.left + b.right) / 2)) as f32 + 0.5) as i32;
    }
    let (mut ascenders, mut asccount, mut xsum, mut xcount) = (0.0f32, 0i32, 0.0f32, 0i32);
    for b in blobcoords {
        let xcentre = (b.left + b.right) / 2;
        let diff = b.top as f32 - baseline.y(f64::from(xcentre)) as f32;
        if diff > lineheight as f32 + jumplimit {
            ascenders += diff;
            asccount += 1;
        } else if diff > lineheight as f32 - jumplimit {
            xsum += diff;
            xcount += 1;
        }
    }
    if xcount > 0 {
        xsum /= xcount as f32;
    } else {
        xsum = lineheight as f32;
    }
    row.xheight *= xsum;
    row.ascrise = if asccount > 0 {
        ascenders / asccount as f32 - xsum
    } else {
        0.0
    };
    if row.xheight == 0.0 {
        row.xheight = -1.0;
    }
}

/// `find_top_modes` (oldbasel.cpp:1548).
fn find_top_modes(
    stats: &Stats,
    statnum: i32,
    modelist: &mut [i32; MODENUM],
    modenum: usize,
    ocropus: bool,
) {
    let mode_factor = if ocropus { 32 } else { 12 };
    let mut last_i = 0i32;
    let mut last_max = i32::MAX;
    let mut total_max = 0i32;
    for slot in modelist.iter_mut().take(modenum) {
        let mut mode = 0i32;
        for i in 0..statnum {
            if stats.pile_count(i) > stats.pile_count(mode)
                && (stats.pile_count(i) < last_max
                    || (stats.pile_count(i) == last_max && i > last_i))
            {
                mode = i;
            }
        }
        last_i = mode;
        last_max = stats.pile_count(last_i);
        total_max += last_max;
        if last_max <= total_max / mode_factor {
            mode = 0;
        }
        *slot = mode;
    }
}

/// `pick_x_height` (oldbasel.cpp:1607).
fn pick_x_height(
    row: &mut ToRow,
    modelist: &[i32; MODENUM],
    lefts: &[i32; HEIGHTBUCKETS as usize],
    rights: &[i32; HEIGHTBUCKETS as usize],
    heightstat: &Stats,
    mode_threshold: i32,
    ocropus: bool,
) {
    let overlap_ok = |a: i32, b: i32| -> bool {
        if !ocropus {
            return true;
        }
        if a < 0 || b < 0 || a >= HEIGHTBUCKETS || b >= HEIGHTBUCKETS {
            return false;
        }
        rights[a as usize].min(rights[b as usize]) > lefts[a as usize].max(lefts[b as usize])
    };
    for x in 0..MODENUM {
        for y in 0..MODENUM {
            if modelist[x] != 0
                && modelist[y] != 0
                && heightstat.pile_count(modelist[x]) > mode_threshold
                && overlap_ok(modelist[x], modelist[y])
            {
                let ratio = modelist[y] as f32 / modelist[x] as f32;
                if 1.2 < ratio && ratio < 1.8 {
                    let mut best_x_height = modelist[x];
                    let mut num_in_best = heightstat.pile_count(modelist[x]);
                    loop {
                        let mut found = false;
                        for z in 0..MODENUM {
                            if modelist[z] == best_x_height + 1
                                && overlap_ok(modelist[x], modelist[y])
                            {
                                let ratio = modelist[y] as f32 / modelist[z] as f32;
                                if 1.2 < ratio
                                    && ratio < 1.8
                                    && heightstat.pile_count(modelist[z]) as f32
                                        > num_in_best as f32 * 0.5
                                {
                                    best_x_height += 1;
                                    found = true;
                                    break;
                                }
                            }
                        }
                        if !found {
                            break;
                        }
                    }
                    let mut best_asc = modelist[y];
                    num_in_best = heightstat.pile_count(modelist[y]);
                    loop {
                        let mut found = false;
                        for z in 0..MODENUM {
                            if modelist[z] > best_asc && overlap_ok(modelist[x], modelist[y]) {
                                let ratio = modelist[z] as f32 / best_x_height as f32;
                                if 1.2 < ratio
                                    && ratio < 1.8
                                    && heightstat.pile_count(modelist[z]) as f32
                                        > num_in_best as f32 * 0.5
                                {
                                    best_asc = modelist[z];
                                    found = true;
                                    break;
                                }
                            }
                        }
                        if !found {
                            break;
                        }
                    }
                    row.xheight = best_x_height as f32;
                    row.ascrise = (best_asc - best_x_height) as f32;
                    return;
                }
            }
        }
    }
    let mut best_x_height = modelist[0];
    let mut num_in_best = heightstat.pile_count(best_x_height);
    loop {
        let mut found = false;
        for &m in modelist.iter().skip(1) {
            if m == best_x_height + 1 && heightstat.pile_count(m) as f32 > num_in_best as f32 * 0.5
            {
                best_x_height += 1;
                num_in_best = heightstat.pile_count(best_x_height);
                found = true;
                break;
            }
        }
        if !found {
            break;
        }
    }
    row.ascrise = 0.0;
    row.xheight = best_x_height as f32;
    if row.xheight == 0.0 {
        row.xheight = -1.0;
    }
}

/// `make_first_xheight` (oldbasel.cpp:1418): the old x-height from the top
/// modes of the blob heights.
fn make_first_xheight(
    row: &mut ToRow,
    blobcoords: &[GridBox],
    lineheight: i32,
    init_lineheight: i32,
    baseline: &Qspline,
    params: &crate::textord::TextordParams,
) {
    let blobcount = blobcoords.len();
    let mut heightstat = Stats::new(0, HEIGHTBUCKETS - 1);
    let mut lefts = [0i32; HEIGHTBUCKETS as usize];
    let mut rights = [0i32; HEIGHTBUCKETS as usize];
    let mut modelist = [0i32; MODENUM];
    let sign_bit = if row.xheight > 0.0 { 1.0 } else { -1.0 };
    let mut mode_count = 0i32;
    for b in blobcoords {
        let xcenter = (b.left + b.right) / 2;
        let base = baseline.y(f64::from(xcenter)) as f32;
        let bottomdiff = (base - b.bottom as f32).abs();
        let strength = if params.ocropus_mode && bottomdiff <= 2.0 {
            8
        } else {
            1
        };
        let height = (b.top as f32 - base + 0.5) as i32;
        if b.height() as f32 > init_lineheight as f32 * 0.25 {
            if height as f64 > lineheight as f64 * params.oldbl_xhfract
                && height > params.min_xheight
            {
                heightstat.add(height, strength);
                if height < HEIGHTBUCKETS {
                    if xcenter > rights[height as usize] {
                        rights[height as usize] = xcenter;
                    }
                    if xcenter > 0
                        && (lefts[height as usize] == 0 || xcenter < lefts[height as usize])
                    {
                        lefts[height as usize] = xcenter;
                    }
                }
            }
            mode_count += strength;
        }
    }
    let mut mode_threshold = (blobcount as f32 * 0.1) as i32;
    if params.oldbl_dot_error_size > 1.0 || params.oldbl_xhfix {
        mode_threshold = (mode_count as f32 * 0.1) as i32;
    }
    find_top_modes(
        &heightstat,
        HEIGHTBUCKETS,
        &mut modelist,
        MODENUM,
        params.ocropus_mode,
    );
    pick_x_height(
        row,
        &modelist,
        &lefts,
        &rights,
        &heightstat,
        mode_threshold,
        params.ocropus_mode,
    );
    if sign_bit < 0.0 {
        row.xheight = -row.xheight;
    }
}

#[allow(clippy::too_many_arguments)]
fn find_textlines(
    row: &mut ToRow,
    line_size: i32,
    page_height: i32,
    block_box: (i32, i32),
    degree: i32,
    spline: Option<&Qspline>,
    rotation: (f32, f32),
    min_xheight: i32,
    params: &crate::textord::TextordParams,
) {
    let (blobcoords, holed_line, lineheight) = get_blob_coords(row, line_size, page_height, params);
    let blobcount = blobcoords.len();
    if blobcount == 0 {
        // The C++ deletes empty rows before getting here.
        row.xheight = -1.0; // failed
        row.descdrop = 0.0;
        row.ascrise = 0.0;
        return;
    }
    // Limit for line change.
    let jumplimit = (f64::from(lineheight) * params.oldbl_jumplimit).max(MIN_ASCRISE) as f32;

    let mut xcoords = vec![0i32; blobcount];
    let mut ycoords = vec![0i32; blobcount];
    if holed_line {
        make_holed_baseline(&blobcoords, spline, &mut row.baseline, row.line_m);
    } else {
        make_first_baseline(
            &blobcoords,
            &mut xcoords,
            &mut ycoords,
            spline,
            &mut row.baseline,
            jumplimit,
            params,
        );
    }
    if blobcount > 1 {
        let mut partids = vec![0u8; blobcount];
        let mut partsizes = [0i32; MAXPARTS as usize];
        let mut ydiffs = vec![0f32; blobcount];
        let (bestpart, partcount) = partition_line(
            &blobcoords,
            &row.baseline,
            jumplimit,
            &mut partids,
            &mut partsizes,
            &mut ydiffs,
            params,
        );
        let pointcount =
            partition_coords(&blobcoords, &partids, bestpart, &mut xcoords, &mut ycoords);
        let mut xstarts = vec![0i32; (SPLINESIZE + 1) as usize];
        let mut segments = segment_spline(&xcoords, &ycoords, degree, pointcount, &mut xstarts);
        if !holed_line {
            loop {
                row.baseline =
                    Qspline::fit_points(&xstarts, segments, &xcoords, &ycoords, pointcount, degree);
                if !params.oldbl_split_splines
                    || !split_stepped_spline(
                        &row.baseline,
                        jumplimit / 2.0,
                        &xcoords,
                        &mut xstarts,
                        &mut segments,
                        params.spline_medianwin,
                    )
                {
                    break;
                }
            }
        }
        find_lesser_parts(row, &blobcoords, &partids, &partsizes, partcount, bestpart);
    } else {
        row.xheight = -1.0; // failed
        row.descdrop = 0.0;
        row.ascrise = 0.0;
    }
    row.baseline
        .extrapolate(f64::from(row.line_m), block_box.0, block_box.1);
    if params.really_old_xheight || params.old_xheight {
        let baseline = row.baseline.clone();
        if params.really_old_xheight {
            old_first_xheight(row, &blobcoords, lineheight, &baseline, jumplimit, params);
        } else {
            make_first_xheight(row, &blobcoords, lineheight, line_size, &baseline, params);
        }
    } else {
        compute_row_xheight(
            row,
            rotation,
            row.line_m,
            line_size,
            params.single_height_mode,
            min_xheight,
            page_height,
            params,
        );
    }
}

/// `make_first_baseline` (oldbasel.cpp:481): make the first estimate at a
/// baseline — either by shifting a supplied previous spline, or (behind the
/// default switch) leaving the row's existing baseline from
/// `make_baseline_spline` in place.
fn make_first_baseline(
    blobcoords: &[GridBox],
    xcoords: &mut [i32],
    ycoords: &mut [i32],
    spline: Option<&Qspline>,
    baseline: &mut Qspline,
    jumplimit: f32,
    params: &crate::textord::TextordParams,
) {
    // Left/right edge of the line.
    let leftedge = blobcoords[0].left;
    let rightedge = blobcoords[blobcoords.len() - 1].right;
    let span = MAXOVERLAP * f64::from(rightedge - leftedge);
    if let Some(s) = spline {
        if s.segments() >= 3
            && f64::from(s.xcoords()[1]) <= f64::from(leftedge) + span
            && f64::from(s.xcoords()[s.segments() as usize - 1]) >= f64::from(rightedge) - span
        {
            *baseline = s.clone(); // copy it
            let shift_y =
                (blobcoords[0].bottom as f32 - s.y(f64::from(blobcoords[0].right)) as f32) as i16;
            baseline.move_by((0, i32::from(shift_y)));
        }
    }
    if params.oldbl_paradef {
        return; // use default
    }
    let blobcount = blobcoords.len();
    let mut xstarts = vec![0i32; (SPLINESIZE + 1) as usize];
    xstarts[0] = blobcoords[0].left - 1;
    for (i, b) in blobcoords.iter().enumerate() {
        xcoords[i] = (b.left + b.right) / 2;
        ycoords[i] = b.bottom;
    }
    xstarts[1] = blobcoords[blobcount - 1].right + 1;
    let segments = 1;
    *baseline = Qspline::fit_points(
        &xstarts[..2],
        segments,
        xcoords,
        ycoords,
        blobcount as i32,
        1,
    );
    if blobcount < 3 {
        return;
    }
    let mut xturns = vec![0i32; SPLINESIZE as usize];
    let mut yturns = vec![0f32; SPLINESIZE as usize];
    let mut y1: f32;
    let mut y2 = 0.0f32;
    let mut y3 = 0.0f32;
    let (mut maxmax, mut minmin) = (0.0f32, 0.0f32);
    let mut ycount = 0i32;
    let mut segment = 0i32;
    let mut x2 = 0i32;
    let mut thisy = ycoords[0] as f32 - baseline.y(f64::from(xcoords[0])) as f32;
    let mut nexty = ycoords[1] as f32 - baseline.y(f64::from(xcoords[1])) as f32;
    let mut prevy = 0.0f32;
    for blobindex in 2..blobcount {
        prevy = thisy;
        thisy = nexty;
        nexty = ycoords[blobindex] as f32 - baseline.y(f64::from(xcoords[blobindex])) as f32;
        if (thisy - prevy).abs() < jumplimit && (thisy - nexty).abs() < jumplimit {
            y1 = y2;
            y2 = y3;
            y3 = thisy;
            ycount += 1;
            if ycount >= 3
                && ((y1 < y2 && y2 >= y3) || (y1 > y2 && y2 <= y3))
                && segment < SPLINESIZE - 2
            {
                xturns[segment as usize] = x2;
                yturns[segment as usize] = y2;
                segment += 1;
            }
            if ycount == 1 {
                maxmax = y3;
                minmin = y3;
            } else {
                if y3 > maxmax {
                    maxmax = y3;
                }
                if y3 < minmin {
                    minmin = y3;
                }
            }
            x2 = blobcoords[blobindex - 1].right;
        }
    }
    let jumplimit = jumplimit * 1.2;
    if maxmax - minmin > jumplimit {
        ycount = segment;
        segment = 1;
        for blobindex in 0..ycount as usize {
            let yt = yturns[blobindex];
            if yt > minmin + jumplimit || yt < maxmax - jumplimit {
                if segment == 1 || yt > prevy + jumplimit || yt < prevy - jumplimit {
                    xstarts[segment as usize] = xturns[blobindex];
                    segment += 1;
                    prevy = yt;
                } else if (prevy > minmin + jumplimit && yt > prevy)
                    || (prevy < maxmax - jumplimit && yt < prevy)
                {
                    xstarts[(segment - 1) as usize] = xturns[blobindex];
                    prevy = yt;
                }
            }
        }
        xstarts[segment as usize] = blobcoords[blobcount - 1].right + 1;
        *baseline = Qspline::fit_points(
            &xstarts[..=segment as usize],
            segment,
            xcoords,
            ycoords,
            blobcount as i32,
            1,
        );
    }
}

/// `make_holed_baseline` (oldbasel.cpp:618): the line lost too many blobs to
/// trust the curve, so fit a gradient-constrained straight line instead — or
/// shift the previous row's spline onto it when it covers the row.
fn make_holed_baseline(
    blobcoords: &[GridBox],
    spline: Option<&Qspline>,
    baseline: &mut Qspline,
    gradient: f32,
) {
    // Left/right edge of the line.
    let leftedge = blobcoords[0].left;
    let rightedge = blobcoords[blobcoords.len() - 1].right;
    let mut lms = DetLineFit::default(); // straight baseline
    for b in blobcoords {
        lms.add(((b.left + b.right) / 2, b.bottom));
    }
    let (c, _error) = lms.constrained_fit_gradient(f64::from(gradient));
    let xstarts = [leftedge, rightedge];
    let coeffs = [0.0, f64::from(gradient), f64::from(c)];
    *baseline = Qspline::from_parts(1, &xstarts, &coeffs);
    let span = MAXOVERLAP * f64::from(rightedge - leftedge);
    if let Some(s) = spline {
        if s.segments() >= 3
            && f64::from(s.xcoords()[1]) <= f64::from(leftedge) + span
            && f64::from(s.xcoords()[s.segments() as usize - 1]) >= f64::from(rightedge) - span
        {
            *baseline = s.clone(); // copy it
            let x = f64::from(leftedge + rightedge) / 2.0;
            let shift_y = (gradient * (x as f32) + c - s.y(x) as f32) as i16;
            baseline.move_by((0, i32::from(shift_y)));
        }
    }
}

/// `partition_line` (oldbasel.cpp:672): partition the blobs into groups of
/// continuous y position — walking forward from the best-behaved blob and then
/// back to the start, merging suspect partitions into the biggest. Returns
/// `(biggestpart, numparts)`.
fn partition_line(
    blobcoords: &[GridBox],
    spline: &Qspline,
    jumplimit: f32,
    partids: &mut [u8],
    partsizes: &mut [i32; MAXPARTS as usize],
    ydiffs: &mut [f32],
    params: &crate::textord::TextordParams,
) -> (i32, i32) {
    for size in partsizes.iter_mut() {
        *size = 0; // zero them all
    }

    let startx = get_ydiffs(blobcoords, spline, ydiffs);
    let mut numparts = 1i32; // 1 partition
    let mut bestpart = -1i32; // first point
    let mut drift = 0.0f32;
    let mut last_delta = 0.0f32;
    // The reference diff of each part lives in the caller's frame and
    // survives BOTH walks; only the drift and the last delta restart.
    let mut partdiffs = [0.0f32; MAXPARTS as usize];
    for blobindex in startx..blobcoords.len() {
        // Do each blob in row.
        let diff = ydiffs[blobindex];
        bestpart = choose_partition_with(
            diff,
            &mut partdiffs,
            jumplimit,
            bestpart,
            &mut drift,
            &mut last_delta,
            &mut numparts,
        );
        // Record partition.
        partids[blobindex] = bestpart as u8;
        partsizes[bestpart as usize] += 1;
    }

    bestpart = -1; // first point
    drift = 0.0;
    last_delta = 0.0;
    partsizes[0] -= 1; // doing 1st pt again
    for blobindex in (0..=startx).rev() {
        // Do each blob in row.
        let diff = ydiffs[blobindex];
        bestpart = choose_partition_with(
            diff,
            &mut partdiffs,
            jumplimit,
            bestpart,
            &mut drift,
            &mut last_delta,
            &mut numparts,
        );
        // Record partition.
        partids[blobindex] = bestpart as u8;
        partsizes[bestpart as usize] += 1;
    }

    let mut biggestpart = 0i32;
    for part in 1..numparts {
        if partsizes[part as usize] >= partsizes[biggestpart as usize] {
            biggestpart = part; // new biggest
        }
    }
    if params.oldbl_merge_parts {
        merge_oldbl_parts(blobcoords, partids, partsizes, biggestpart, jumplimit);
    }
    (biggestpart, numparts)
}

/// `merge_oldbl_parts` (oldbasel.cpp:748): for any adjacent run of blobs in a
/// different part, put them in the main part when they fit closely to
/// neighbours in the main part.
fn merge_oldbl_parts(
    blobcoords: &[GridBox],
    partids: &mut [u8],
    partsizes: &mut [i32; MAXPARTS as usize],
    biggestpart: i32,
    jumplimit: f32,
) {
    let blobcount = blobcoords.len();
    let mut prevpart = biggestpart;
    let mut runlength = 0i32;
    let mut startx = 0usize;
    for blobindex in 0..blobcount {
        if partids[blobindex] as i32 != prevpart {
            if prevpart != biggestpart && runlength > MAXBADRUN {
                // Fit a line to the suspect run.
                let mut stats = Qlsq::new();
                for b in &blobcoords[startx..blobindex] {
                    stats.add(f64::from((b.left + b.right) / 2), f64::from(b.bottom));
                }
                stats.fit(1);
                let m = stats.get_b();
                let c = stats.get_c();
                let mut found_one = false;
                let mut close_one = false;
                let mut test_blob = 1usize;
                while !found_one && (startx >= test_blob || blobindex + test_blob <= blobcount) {
                    if startx >= test_blob && partids[startx - test_blob] as i32 == biggestpart {
                        found_one = true;
                        let coord_x = (blobcoords[startx - test_blob].left
                            + blobcoords[startx - test_blob].right)
                            / 2;
                        let diff = m * f64::from(coord_x) + c
                            - f64::from(blobcoords[startx - test_blob].bottom);
                        if diff < f64::from(jumplimit) && -diff < f64::from(jumplimit) {
                            close_one = true;
                        }
                    }
                    if blobindex + test_blob <= blobcount
                        && partids[blobindex + test_blob - 1] as i32 == biggestpart
                    {
                        found_one = true;
                        let coord_x = (blobcoords[blobindex + test_blob - 1].left
                            + blobcoords[blobindex + test_blob - 1].right)
                            / 2;
                        let diff = m * f64::from(coord_x) + c
                            - f64::from(blobcoords[blobindex + test_blob - 1].bottom);
                        if diff < f64::from(jumplimit) && -diff < f64::from(jumplimit) {
                            close_one = true;
                        }
                    }
                    test_blob += 1;
                }
                if close_one {
                    // Switch sides.
                    partsizes[prevpart as usize] -= runlength;
                    for pid in &mut partids[startx..blobindex] {
                        *pid = biggestpart as u8;
                    }
                }
            }
            prevpart = partids[blobindex] as i32;
            runlength = 1;
            startx = blobindex;
        } else {
            runlength += 1;
        }
    }
}

/// `get_ydiffs` (oldbasel.cpp:859): the differences between the blobs and the
/// spline, accumulating the spline's step functions between blob centres. The
/// return value is the index of the blob in the middle of the best-behaved
/// region.
fn get_ydiffs(blobcoords: &[GridBox], spline: &Qspline, ydiffs: &mut [f32]) -> usize {
    let mut diffsum = 0.0f32;
    let mut bestindex = 0usize;
    let mut bestsum = f32::MAX;
    let mut drift = 0.0f32;
    let mut lastx = blobcoords[0].left;
    for (blobindex, b) in blobcoords.iter().enumerate() {
        // Centre of blob.
        let xcentre = (b.left + b.right) >> 1;
        // Step functions in spline.
        drift += spline.step(f64::from(lastx), f64::from(xcentre)) as f32;
        lastx = xcentre;
        let mut diff = b.bottom as f32;
        diff -= spline.y(f64::from(xcentre)) as f32;
        diff += drift;
        ydiffs[blobindex] = diff; // store difference
        if blobindex > 2 {
            // Remove old one.
            diffsum -= ydiffs[blobindex - 3].abs();
        }
        diffsum += diff.abs(); // add new one
        if blobindex >= 2 && diffsum < bestsum {
            bestsum = diffsum; // find min sum
            bestindex = blobindex - 1; // middle of set
        }
    }
    bestindex
}

/// `choose_partition` (oldbasel.cpp:909): choose a partition for the point and
/// return the index, opening a new partition past the jump limit while spare
/// parts remain. `partdiffs` is the caller's persistent per-part reference
/// diff.
fn choose_partition_with(
    diff: f32,
    partdiffs: &mut [f32; MAXPARTS as usize],
    jumplimit: f32,
    lastpart: i32,
    drift: &mut f32,
    lastdelta: &mut f32,
    partcount: &mut i32,
) -> i32 {
    let mut lastpart = lastpart;
    if lastpart < 0 {
        partdiffs[0] = diff;
        lastpart = 0; // first point
        *drift = 0.0;
        *lastdelta = 0.0;
    }
    // Adjusted diff from part.
    let mut delta = diff - partdiffs[lastpart as usize] - *drift;
    let bestpart;
    if delta.abs() > jumplimit / 2.0 {
        // Delta on part 0.
        let mut bestdelta = diff - partdiffs[0] - *drift;
        let mut part = 0i32; // 0 best so far
        for partition in 1..*partcount {
            delta = diff - partdiffs[partition as usize] - *drift;
            if delta.abs() < bestdelta.abs() {
                bestdelta = delta;
                part = partition; // part with nearest jump
            }
        }
        delta = bestdelta;
        if bestdelta.abs() > jumplimit && *partcount < MAXPARTS {
            // Too far away and spare part left.
            bestpart = *partcount;
            *partcount += 1; // best was new one
            partdiffs[bestpart as usize] = diff - *drift; // start new one
            delta = 0.0;
        } else {
            bestpart = part;
        }
    } else {
        bestpart = lastpart; // best was last one
    }

    if bestpart == lastpart
        && ((delta - *lastdelta).abs() < jumplimit / 2.0 || delta.abs() < jumplimit / 2.0)
    {
        // Smooth the drift.
        *drift = (3.0 * *drift + delta) / 3.0;
    }
    *lastdelta = delta;
    bestpart
}

/// `partition_coords` (oldbasel.cpp:976): the x,y coordinates of all points in
/// the biggest partition. Returns the number of points found.
fn partition_coords(
    blobcoords: &[GridBox],
    partids: &[u8],
    bestpart: i32,
    xcoords: &mut [i32],
    ycoords: &mut [i32],
) -> i32 {
    let mut pointcount = 0usize;
    for (blobindex, b) in blobcoords.iter().enumerate() {
        if partids[blobindex] as i32 == bestpart {
            // Centre of blob.
            xcoords[pointcount] = (b.left + b.right) >> 1;
            ycoords[pointcount] = b.bottom;
            pointcount += 1;
        }
    }
    pointcount as i32
}

/// `segment_spline` (oldbasel.cpp:1005): segment the row at midpoints between
/// maxima and minima of the x,y pairs, filling `xstarts`. Returns the number
/// of segments.
fn segment_spline(
    xcoords: &[i32],
    ycoords: &[i32],
    degree: i32,
    mut pointcount: i32,
    xstarts: &mut [i32],
) -> i32 {
    xstarts[0] = xcoords[0] - 1; // leftmost defined pt
    let max_x = xcoords[pointcount as usize - 1] + 1;
    if degree < 2 {
        pointcount = 0;
    }
    let mut turnpoints = [0i32; SPLINESIZE as usize];
    let mut turncount = 0i32; // no turning points yet
    if pointcount > 3 {
        let mut ptindex = 1usize;
        let mut lastmax = 0usize;
        let mut lastmin = 0usize; // start with first one
        while ptindex < (pointcount - 1) as usize && turncount < SPLINESIZE - 1 {
            // Minimum.
            if ycoords[ptindex - 1] > ycoords[ptindex] && ycoords[ptindex] <= ycoords[ptindex + 1] {
                if ycoords[ptindex] < ycoords[lastmax] - TURNLIMIT {
                    if turncount == 0 || turnpoints[turncount as usize - 1] != lastmax as i32 {
                        // New max point.
                        turnpoints[turncount as usize] = lastmax as i32;
                        turncount += 1;
                    }
                    lastmin = ptindex; // latest minimum
                } else if ycoords[ptindex] < ycoords[lastmin] {
                    lastmin = ptindex; // lower minimum
                }
            }

            // Maximum.
            if ycoords[ptindex - 1] < ycoords[ptindex] && ycoords[ptindex] >= ycoords[ptindex + 1] {
                if ycoords[ptindex] > ycoords[lastmin] + TURNLIMIT {
                    if turncount == 0 || turnpoints[turncount as usize - 1] != lastmin as i32 {
                        // New min point.
                        turnpoints[turncount as usize] = lastmin as i32;
                        turncount += 1;
                    }
                    lastmax = ptindex; // latest maximum
                } else if ycoords[ptindex] > ycoords[lastmax] {
                    lastmax = ptindex; // higher maximum
                }
            }
            ptindex += 1;
        }
        // Possible global min/max at the end.
        if ycoords[ptindex] < ycoords[lastmax] - TURNLIMIT
            && (turncount == 0 || turnpoints[turncount as usize - 1] != lastmax as i32)
        {
            if turncount < SPLINESIZE - 1 {
                turnpoints[turncount as usize] = lastmax as i32;
                turncount += 1;
            }
            if turncount < SPLINESIZE - 1 {
                turnpoints[turncount as usize] = ptindex as i32;
                turncount += 1;
            }
        } else if ycoords[ptindex] > ycoords[lastmin] + TURNLIMIT
            && (turncount == 0 || turnpoints[turncount as usize - 1] != lastmin as i32)
        {
            if turncount < SPLINESIZE - 1 {
                turnpoints[turncount as usize] = lastmin as i32;
                turncount += 1;
            }
            if turncount < SPLINESIZE - 1 {
                turnpoints[turncount as usize] = ptindex as i32;
                turncount += 1;
            }
        } else if turncount > 0
            && turnpoints[turncount as usize - 1] == lastmin as i32
            && turncount < SPLINESIZE - 1
        {
            if ycoords[ptindex] > ycoords[lastmax] {
                turnpoints[turncount as usize] = ptindex as i32;
            } else {
                turnpoints[turncount as usize] = lastmax as i32;
            }
            turncount += 1;
        } else if turncount > 0
            && turnpoints[turncount as usize - 1] == lastmax as i32
            && turncount < SPLINESIZE - 1
        {
            if ycoords[ptindex] < ycoords[lastmin] {
                turnpoints[turncount as usize] = ptindex as i32;
            } else {
                turnpoints[turncount as usize] = lastmin as i32;
            }
            turncount += 1;
        }
    }

    let mut segment = 1i32;
    while segment < turncount {
        // Centre y coord.
        let centre_y = (ycoords[turnpoints[segment as usize - 1] as usize]
            + ycoords[turnpoints[segment as usize] as usize])
            / 2;

        // Fix so that it works with both rising and falling sections.
        let mut ptindex = turnpoints[segment as usize - 1] as usize + 1;
        if ycoords[turnpoints[segment as usize - 1] as usize]
            < ycoords[turnpoints[segment as usize] as usize]
        {
            // Find rising y centre.
            while ptindex < turnpoints[segment as usize] as usize
                && ycoords[ptindex + 1] <= centre_y
            {
                ptindex += 1;
            }
        } else {
            // Find falling y centre.
            while ptindex < turnpoints[segment as usize] as usize
                && ycoords[ptindex + 1] >= centre_y
            {
                ptindex += 1;
            }
        }

        // Centre x.
        xstarts[segment as usize] = (xcoords[ptindex - 1]
            + xcoords[ptindex]
            + xcoords[turnpoints[segment as usize - 1] as usize]
            + xcoords[turnpoints[segment as usize] as usize]
            + 2)
            / 4;
        segment += 1;
    }

    xstarts[segment as usize] = max_x;
    segment // no of splines
}

/// `split_stepped_spline` (oldbasel.cpp:1136): re-segment the spline where
/// there is a big step function. Returns true if any were done.
fn split_stepped_spline(
    baseline: &Qspline,
    jumplimit: f32,
    xcoords: &[i32],
    xstarts: &mut [i32],
    segments: &mut i32,
    medianwin: i32,
) -> bool {
    let mut doneany = false;
    let mut startindex = 0usize;
    let medianwin = medianwin as usize;
    let mut segment = 1usize;
    while segment < (*segments - 1) as usize {
        let mut step = baseline.step(
            f64::from((xstarts[segment - 1] + xstarts[segment]) / 2),
            f64::from((xstarts[segment] + xstarts[segment + 1]) / 2),
        ) as f32;
        if step < 0.0 {
            step = -step;
        }
        if step > jumplimit {
            while xcoords[startindex] < xstarts[segment - 1] {
                startindex += 1;
            }
            let mut centreindex = startindex;
            while xcoords[centreindex] < xstarts[segment] {
                centreindex += 1;
            }
            let mut endindex = centreindex;
            while xcoords[endindex] < xstarts[segment + 1] {
                endindex += 1;
            }
            if *segments < SPLINESIZE && endindex - startindex >= medianwin * 3 {
                while centreindex - startindex < medianwin * 3 / 2 {
                    centreindex += 1;
                }
                while endindex - centreindex < medianwin * 3 / 2 {
                    centreindex -= 1;
                }
                let mut leftindex = (startindex + startindex + centreindex) / 3;
                let mut rightindex = (centreindex + endindex + endindex) / 3;
                let leftcoord =
                    (f64::from(xcoords[startindex]) * 2.0 + f64::from(xcoords[centreindex])) / 3.0;
                let rightcoord =
                    (f64::from(xcoords[centreindex]) + f64::from(xcoords[endindex]) * 2.0) / 3.0;
                while f64::from(xcoords[leftindex]) > leftcoord
                    && leftindex - startindex > medianwin
                {
                    leftindex -= 1;
                }
                while f64::from(xcoords[leftindex]) < leftcoord
                    && centreindex - leftindex > medianwin / 2
                {
                    leftindex += 1;
                }
                if f64::from(xcoords[leftindex]) - leftcoord
                    > leftcoord - f64::from(xcoords[leftindex - 1])
                {
                    leftindex -= 1;
                }
                while f64::from(xcoords[rightindex]) > rightcoord
                    && rightindex - centreindex > medianwin / 2
                {
                    rightindex -= 1;
                }
                while f64::from(xcoords[rightindex]) < rightcoord
                    && endindex - rightindex > medianwin
                {
                    rightindex += 1;
                }
                if f64::from(xcoords[rightindex]) - rightcoord
                    > rightcoord - f64::from(xcoords[rightindex - 1])
                {
                    rightindex -= 1;
                }
                insert_spline_point(
                    xstarts,
                    segment,
                    (xcoords[leftindex - 1] + xcoords[leftindex]) / 2,
                    (xcoords[rightindex - 1] + xcoords[rightindex]) / 2,
                    segments,
                );
                doneany = true;
            }
        }
        segment += 1;
    }
    doneany
}

/// `insert_spline_point` (oldbasel.cpp:1236): insert a new spline point and
/// shuffle up the others.
fn insert_spline_point(
    xstarts: &mut [i32],
    segment: usize,
    coord1: i32,
    coord2: i32,
    segments: &mut i32,
) {
    let mut index = *segments;
    while index > segment as i32 {
        xstarts[index as usize + 1] = xstarts[index as usize];
        index -= 1;
    }
    *segments += 1;
    xstarts[segment] = coord1;
    xstarts[segment + 1] = coord2;
}

/// `find_lesser_parts` (oldbasel.cpp:1259): average the step from the spline
/// for the other partitions and take the most popular ascender step as the
/// row's descender drop; a run of non-best blobs longer than `MAXBADRUN`
/// fails the row.
fn find_lesser_parts(
    row: &mut ToRow,
    blobcoords: &[GridBox],
    partids: &[u8],
    partsizes: &[i32; MAXPARTS as usize],
    partcount: i32,
    bestpart: i32,
) {
    let mut partsteps = [0.0f32; MAXPARTS as usize];
    let mut biggestrun = 0i32;
    let mut runlength = 0i32;
    for (blobindex, b) in blobcoords.iter().enumerate() {
        let xcentre = (b.left + b.right) >> 1;
        let part_id = i32::from(partids[blobindex]);
        if part_id != bestpart {
            runlength += 1; // run of non bests
            if runlength > biggestrun {
                biggestrun = runlength;
            }
            partsteps[part_id as usize] +=
                b.bottom as f32 - row.baseline.y(f64::from(xcentre)) as f32;
        } else {
            runlength = 0;
        }
    }
    if biggestrun > MAXBADRUN {
        row.xheight = -1.0; // failed
    } else {
        row.xheight = 1.0; // success
    }
    let mut poscount = 0i32;
    let mut negcount = 0i32;
    let mut bestneg = 0.0f32; // no step yet
    for partition in 0..partcount {
        if partition != bestpart {
            if partsizes[partition as usize] == 0 {
                partsteps[partition as usize] = 0.0;
            } else {
                partsteps[partition as usize] /= partsizes[partition as usize] as f32;
            }

            if partsteps[partition as usize] >= MIN_ASCRISE as f32
                && partsizes[partition as usize] > poscount
            {
                poscount = partsizes[partition as usize];
            }
            if partsteps[partition as usize] <= -MIN_ASCRISE as f32
                && partsizes[partition as usize] > negcount
            {
                bestneg = partsteps[partition as usize]; // ascender rise
                negcount = partsizes[partition as usize]; // 2nd most popular
            }
        }
    }
    row.descdrop = bestneg;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oldbl_paradef_builds_a_linear_baseline() {
        let coords = vec![
            crate::textord::blobgrid::GridBox {
                left: 0,
                bottom: 10,
                right: 8,
                top: 20,
            },
            crate::textord::blobgrid::GridBox {
                left: 10,
                bottom: 12,
                right: 18,
                top: 22,
            },
            crate::textord::blobgrid::GridBox {
                left: 20,
                bottom: 14,
                right: 28,
                top: 24,
            },
        ];
        let mut xc = vec![0i32; coords.len()];
        let mut yc = vec![0i32; coords.len()];
        let mut baseline = Qspline::new();
        let p = crate::textord::TextordParams {
            oldbl_paradef: false,
            ..crate::textord::TextordParams::default()
        };
        make_first_baseline(&coords, &mut xc, &mut yc, None, &mut baseline, 2.0, &p);
        assert!(baseline.segments() >= 1, "the non-default path fits");
        assert!(
            (baseline.y(4.0) - 10.0).abs() < 0.6,
            "linear through the feet"
        );

        let mut untouched = Qspline::new();
        let p = crate::textord::TextordParams::default();
        make_first_baseline(&coords, &mut xc, &mut yc, None, &mut untouched, 2.0, &p);
        assert_eq!(
            untouched.segments(),
            0,
            "paradef keeps the existing baseline"
        );
    }
}
