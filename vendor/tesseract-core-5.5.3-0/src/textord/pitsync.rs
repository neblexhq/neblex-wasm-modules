//! Port of textord/pithsync.cpp and the FPSEGPT half of pitsync1.cpp: the
//! dynamic-programming search for the optimal fixed-pitch segmentation of a
//! word.
//!
//! With `pitsync_linear_version` at its default of 6 the entry point
//! `check_pitch_sync2` immediately forwards to `check_pitch_sync3`, so the
//! pre-v4 lattice in pithsync.cpp:357-470 is dead and not ported; the
//! `FPSEGPT` constructor from a previous segment list (pitsync1.cpp:48) only
//! serves that dead path and is dropped likewise.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::statistics::Stats;
use crate::textord::baselinespline::box_next;
use crate::textord::makerow::ToRow;

/// `pitsync_linear_version` (pitsync1.cpp:26).
pub const PITSYNC_LINEAR_VERSION: i32 = 6;
/// `pitsync_joined_edge` (pitsync1.cpp:27) — how far inside a big blob a
/// mid-cut may fall.
pub const PITSYNC_JOINED_EDGE: f64 = 0.75;
/// `pitsync_offset_freecut_fraction` (pitsync1.cpp:28) — unused on this path.
pub const PITSYNC_OFFSET_FREECUT_FRACTION: f64 = 0.25;
/// `textord_balance_factor` (topitch.cpp:50) — the ding rate for unbalanced
/// cells; above 0 the balance counts.
pub const TEXTORD_BALANCE_FACTOR: f64 = 1.0;
/// `textord_projection_scale` (topitch.cpp:49).
pub const TEXTORD_PROJECTION_SCALE: f64 = 0.200;
/// `textord_fast_pitch_test` (topitch.cpp:44) — off, so the phase restriction
/// never sends a cut to the cheap assign.
pub const TEXTORD_FAST_PITCH_TEST: bool = false;

/// `FPSEGPT` (pitsync1.h:34): one point of the chosen segmentation — a copy of
/// the winning `FPCUTPT`'s state. `terminal`/`faked`/`fake_count` are public in
/// the C++ too.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FpSegPt {
    pub faked: bool,
    pub terminal: bool,
    pub fake_count: i16,
    mid_cuts: i16,
    pub xpos: i32,
    mean_sum: f64,
    sq_sum: f64,
    cost: f64,
}

impl FpSegPt {
    /// `FPSEGPT::FPSEGPT(FPCUTPT *)` (pitsync1.cpp:8): duplicate the cut point.
    fn from_cut(cut: &FpCutPt) -> Self {
        FpSegPt {
            faked: cut.faked,
            terminal: cut.terminal,
            fake_count: cut.fake_count,
            mid_cuts: cut.mid_cuts,
            xpos: cut.xpos,
            mean_sum: cut.mean_sum,
            sq_sum: cut.sq_sum,
            cost: cut.cost,
        }
    }

    pub fn position(&self) -> i32 {
        self.xpos
    }

    pub fn squares(&self) -> f64 {
        self.sq_sum
    }

    pub fn sum(&self) -> f64 {
        self.mean_sum
    }

    pub fn cheap_cuts(&self) -> i16 {
        self.mid_cuts
    }
}

/// `FPCUTPT` (pithsync.h:30): one lattice point of the dp search. The C++'s
/// `pred` pointer becomes an index into the cut-point array.
#[derive(Clone, Copy, Debug, Default)]
struct FpCutPt {
    region_index: i16,
    mid_cuts: i16,
    xpos: i32,
    back_balance: u32,
    fwd_balance: u32,
    pred: i32,
    mean_sum: f64,
    sq_sum: f64,
    cost: f64,
    faked: bool,
    terminal: bool,
    fake_count: i16,
}

/// `half_pitch` and `lead_flag`, clamped as every FPCUTPT method clamps them.
fn lead_flag(pitch: i32) -> (i32, u32) {
    let half_pitch = (pitch / 2 - 1).clamp(0, 31);
    (half_pitch, 1u32 << half_pitch)
}

/// `FPCUTPT::setup` (pithsync.cpp:38): start a path at `x` — free (offset 0)
/// or nearly free (the given offset), with no predecessor. The first point of
/// the array builds its forward balance from the projection directly.
#[allow(clippy::too_many_arguments)]
fn setup_cut(
    cutpts: &mut [FpCutPt],
    i: usize,
    array_origin: i32,
    projection: &Stats,
    zero_count: i32,
    pitch: i32,
    x: i32,
    offset: i32,
) {
    let (half_pitch, lead_flag) = lead_flag(pitch);
    let (back, fwd) = if x == array_origin {
        let mut fwd_balance = 0u32;
        for ind in 0..=half_pitch {
            fwd_balance >>= 1;
            if projection.pile_count(ind) > zero_count {
                fwd_balance |= lead_flag;
            }
        }
        (0u32, fwd_balance)
    } else {
        let prev = &cutpts[i - 1];
        let mask = lead_flag.wrapping_add(lead_flag.wrapping_sub(1));
        let mut back_balance = prev.back_balance << 1;
        back_balance &= mask;
        if projection.pile_count(x) > zero_count {
            back_balance |= 1;
        }
        let mut fwd_balance = prev.fwd_balance >> 1;
        if projection.pile_count(x + half_pitch) > zero_count {
            fwd_balance |= lead_flag;
        }
        (back_balance, fwd_balance)
    };
    let pt = &mut cutpts[i];
    pt.pred = -1;
    pt.mean_sum = 0.0;
    pt.sq_sum = f64::from(offset) * f64::from(offset);
    pt.cost = pt.sq_sum;
    pt.faked = false;
    pt.terminal = false;
    pt.fake_count = 0;
    pt.xpos = x;
    pt.region_index = 0;
    pt.mid_cuts = 0;
    pt.back_balance = back;
    pt.fwd_balance = fwd;
}

/// `FPCUTPT::assign` (pithsync.cpp:97): evaluate a cut at `x`, taking the best
/// predecessor within one pitch ± the tolerance. With the defaults the balance
/// counts through the pairwise ink test (`textord_balance_factor` 1.0,
/// `textord_fast_pitch_test` off).
#[allow(clippy::too_many_arguments)]
fn assign_cut(
    cutpts: &mut [FpCutPt],
    i: usize,
    array_origin: i32,
    x: i32,
    faking: bool,
    mid_cut: bool,
    offset: i32,
    projection: &Stats,
    projection_scale: f64,
    zero_count: i32,
    pitch: i32,
    pitch_error: i32,
    params: &crate::textord::TextordParams,
) {
    let (half_pitch, lead_flag) = lead_flag(pitch);
    let mask = lead_flag.wrapping_add(lead_flag.wrapping_sub(1));
    let (back, fwd) = {
        let prev = &cutpts[i - 1];
        let mut back_balance = prev.back_balance << 1;
        back_balance &= mask;
        if projection.pile_count(x) > zero_count {
            back_balance |= 1;
        }
        let mut fwd_balance = prev.fwd_balance >> 1;
        if projection.pile_count(x + half_pitch) > zero_count {
            fwd_balance |= lead_flag;
        }
        (back_balance, fwd_balance)
    };

    let mut cost = f32::MAX as f64; // FLT_MAX.
    let mut pred = -1i32;
    let mut mean_sum = 0.0;
    let mut sq_sum = 0.0;
    let mut fake_count = i16::MAX;
    let mut mid_cuts = 0i16;
    let mut region_index = 0i16;
    for index in (x - pitch - pitch_error)..=(x - pitch + pitch_error) {
        if index < array_origin {
            continue;
        }
        let segpt = &cutpts[(index - array_origin) as usize];
        let dist = x - segpt.xpos;
        if segpt.terminal || segpt.fake_count == i16::MAX {
            continue;
        }
        let mut balance_count: i32 = 0;
        if params.balance_factor > 0.0 {
            // textord_fast_pitch_test is off: the pairwise ink test.
            let mut balance_index = 0;
            while index + balance_index < x - balance_index {
                balance_count += i32::from(
                    (projection.pile_count(index + balance_index) <= zero_count)
                        ^ (projection.pile_count(x - balance_index) <= zero_count),
                );
                balance_index += 1;
            }
            balance_count =
                (f64::from(balance_count) * params.balance_factor / projection_scale) as i16 as i32;
        }
        let r_index = i32::from(segpt.region_index) + 1;
        let total = segpt.mean_sum + f64::from(dist);
        let balance_count = balance_count + offset;
        let sq_dist = f64::from(dist) * f64::from(dist)
            + segpt.sq_sum
            + f64::from(balance_count) * f64::from(balance_count);
        let mean = total / f64::from(r_index);
        let mut factor = mean - f64::from(pitch);
        factor *= factor;
        factor += sq_dist / f64::from(r_index) - mean * mean;
        if factor < cost && i32::from(segpt.fake_count) + i32::from(faking) <= i32::from(fake_count)
        {
            cost = factor; // Find the least cost.
            pred = index - array_origin; // Save the path.
            mean_sum = total;
            sq_sum = sq_dist;
            fake_count = segpt.fake_count + i16::from(faking);
            mid_cuts = segpt.mid_cuts + i16::from(mid_cut);
            region_index = r_index as i16;
        }
    }
    let pt = &mut cutpts[i];
    pt.back_balance = back;
    pt.fwd_balance = fwd;
    pt.xpos = x;
    pt.cost = cost;
    pt.pred = pred;
    pt.faked = faking;
    pt.terminal = false;
    pt.region_index = region_index;
    pt.fake_count = fake_count;
    pt.mean_sum = mean_sum;
    pt.sq_sum = sq_sum;
    pt.mid_cuts = mid_cuts;
}

/// `FPCUTPT::assign_cheap` (pithsync.cpp:199): the single-predecessor variant,
/// which scores the balance by the popcount of the XOR'd shift registers and
/// takes the one candidate unconditionally.
#[allow(clippy::too_many_arguments)]
fn assign_cheap_cut(
    cutpts: &mut [FpCutPt],
    i: usize,
    array_origin: i32,
    x: i32,
    faking: bool,
    mid_cut: bool,
    offset: i32,
    projection: &Stats,
    projection_scale: f64,
    zero_count: i32,
    pitch: i32,
    params: &crate::textord::TextordParams,
) {
    let (half_pitch, lead_flag) = lead_flag(pitch);
    let mask = lead_flag.wrapping_add(lead_flag.wrapping_sub(1));
    let (back, fwd) = {
        let prev = &cutpts[i - 1];
        let mut back_balance = prev.back_balance << 1;
        back_balance &= mask;
        if projection.pile_count(x) > zero_count {
            back_balance |= 1;
        }
        let mut fwd_balance = prev.fwd_balance >> 1;
        if projection.pile_count(x + half_pitch) > zero_count {
            fwd_balance |= lead_flag;
        }
        (back_balance, fwd_balance)
    };
    let mut cost = f32::MAX as f64;
    let mut pred = -1i32;
    let mut mean_sum = 0.0;
    let mut sq_sum = 0.0;
    let mut fake_count = i16::MAX;
    let mut mid_cuts = 0i16;
    let mut region_index = 0i16;
    let index = x - pitch;
    if index >= array_origin {
        let segpt = &cutpts[(index - array_origin) as usize];
        let dist = x - segpt.xpos;
        if !segpt.terminal && segpt.fake_count < i16::MAX {
            let mut balance_count: i32 = 0;
            if params.balance_factor > 0.0 {
                let mut flag = back ^ segpt.fwd_balance;
                while flag != 0 {
                    balance_count += 1;
                    flag &= flag - 1;
                }
                balance_count = (f64::from(balance_count) * params.balance_factor
                    / projection_scale) as i16 as i32;
            }
            let r_index = i32::from(segpt.region_index) + 1;
            let total = segpt.mean_sum + f64::from(dist);
            let balance_count = balance_count + offset;
            let sq_dist = f64::from(dist) * f64::from(dist)
                + segpt.sq_sum
                + f64::from(balance_count) * f64::from(balance_count);
            let mean = total / f64::from(r_index);
            let mut factor = mean - f64::from(pitch);
            factor *= factor;
            factor += sq_dist / f64::from(r_index) - mean * mean;
            cost = factor;
            pred = index - array_origin;
            mean_sum = total;
            sq_sum = sq_dist;
            fake_count = segpt.fake_count + i16::from(faking);
            mid_cuts = segpt.mid_cuts + i16::from(mid_cut);
            region_index = r_index as i16;
        }
    }
    let pt = &mut cutpts[i];
    pt.back_balance = back;
    pt.fwd_balance = fwd;
    pt.xpos = x;
    pt.cost = cost;
    pt.pred = pred;
    pt.faked = faking;
    pt.terminal = false;
    pt.region_index = region_index;
    pt.fake_count = fake_count;
    pt.mean_sum = mean_sum;
    pt.sq_sum = sq_sum;
    pt.mid_cuts = mid_cuts;
}

/// The outcome of `check_pitch_sync3`: the sync score, the occupied-cell
/// count, and the chosen segmentation points in left-to-right order.
#[derive(Clone, Debug)]
pub struct SyncResult {
    pub score: f64,
    pub occupation: i32,
    pub seg_list: Vec<FpSegPt>,
}

/// `check_pitch_sync3` (pithsync.cpp:481): construct the lattice of possible
/// segmentation points and return the optimal path with its goodness.
///
/// `zero_count` is the projection level that reads as blank (0 from every
/// `pitch * pitsync_joined_edge` as the C++ truncates it to `int16_t`
/// (pithsync.cpp:522).
fn joined_zero_offset(pitch: i32, params: &crate::textord::TextordParams) -> i32 {
    (f64::from(pitch) * params.pitsync_joined_edge) as i16 as i32
}

/// caller); `start`/`end` narrow the allowed cut phase when the fast pitch
/// test restricted them (both 0 on the port's path). The mid-cut heuristic
/// places a free cut in long blank runs near a projection local minimum;
/// elsewhere a cut inside ink costs the ink it splits (`faked`).
#[allow(clippy::too_many_arguments)]
pub fn check_pitch_sync3(
    projection: &Stats,
    projection_left: i32,
    projection_right: i32,
    zero_count: i32,
    mut pitch: i32,
    mut pitch_error: i32,
    projection_scale: f64,
    start: i32,
    mut end: i32,
    params: &crate::textord::TextordParams,
) -> SyncResult {
    end = (end - start) % pitch;
    if pitch < 3 {
        pitch = 3; // Nothing ludicrous.
    }
    if (pitch - 3) / 2 < pitch_error {
        pitch_error = (pitch - 3) / 2;
    }
    // The minimum distance to a zero run that makes a mid-cut worth trying.
    let zero_offset = joined_zero_offset(pitch, params);
    let mut left_edge = projection_left;
    while projection.pile_count(left_edge) == 0 && left_edge < projection_right {
        left_edge += 1;
    }
    let mut right_edge = projection_right;
    while projection.pile_count(right_edge) == 0 && right_edge > left_edge {
        right_edge -= 1;
    }
    assert!(right_edge >= left_edge, "the projection has no ink");
    let array_origin = left_edge - pitch;
    let array_len = (right_edge - left_edge + pitch * 2 + 1) as usize;
    let mut cutpts = vec![FpCutPt::default(); array_len];
    // Local-min results, a ring over the pitch-error window.
    let mut mins = vec![false; pitch_error as usize * 2 + 1];

    let mut x = array_origin;
    while x < left_edge {
        // Free cuts.
        setup_cut(
            &mut cutpts,
            (x - array_origin) as usize,
            array_origin,
            projection,
            zero_count,
            pitch,
            x,
            0,
        );
        x += 1;
    }
    let mut prev_zero = left_edge - 1;
    for offset in 0..=pitch_error {
        // Not quite free.
        setup_cut(
            &mut cutpts,
            (x - array_origin) as usize,
            array_origin,
            projection,
            zero_count,
            pitch,
            x,
            offset,
        );
        x += 1;
    }

    let mut minindex = 0usize;
    for offset in -pitch_error..pitch_error {
        mins[minindex] = projection.local_min(x + offset);
        minindex += 1;
    }
    let mut next_zero = x + zero_offset + 1;
    let mut offset = next_zero - 1;
    while offset >= x {
        if projection.pile_count(offset) <= zero_count {
            next_zero = offset;
            break;
        }
        offset -= 1;
    }
    while x < right_edge - pitch_error {
        mins[minindex] = projection.local_min(x + pitch_error);
        minindex += 1;
        if minindex > pitch_error as usize * 2 {
            minindex = 0;
        }
        let mut faking = false;
        let mut mid_cut = false;
        // The C++ reuses one `offset` across the scans and reads its
        // out-of-range final value (pitch_error + 1) to pick the branch, so
        // these are while loops over that variable rather than for loops.
        let mut offset = 0i32;
        if projection.pile_count(x) <= zero_count {
            prev_zero = x;
        } else {
            offset = 1;
            while offset <= pitch_error {
                if projection.pile_count(x + offset) <= zero_count
                    || projection.pile_count(x - offset) <= zero_count
                {
                    break;
                }
                offset += 1;
            }
        }
        if offset > pitch_error {
            if x - prev_zero > zero_offset && next_zero - x > zero_offset {
                offset = 0;
                while offset <= pitch_error {
                    let mut test_index = minindex as i32 + pitch_error + offset;
                    if test_index > pitch_error * 2 {
                        test_index -= pitch_error * 2 + 1;
                    }
                    if mins[test_index as usize] {
                        break;
                    }
                    test_index = minindex as i32 + pitch_error - offset;
                    if test_index > pitch_error * 2 {
                        test_index -= pitch_error * 2 + 1;
                    }
                    if mins[test_index as usize] {
                        break;
                    }
                    offset += 1;
                }
            }
            if offset > pitch_error {
                offset = projection.pile_count(x);
                faking = true;
            } else {
                let projection_offset =
                    (projection.pile_count(x) as f64 / projection_scale) as i16 as i32;
                if projection_offset > offset {
                    offset = projection_offset;
                }
                mid_cut = true;
            }
        }
        // The phase restriction only binds under the fast pitch test, which is
        // off; the branch itself is ported whole.
        if (start == 0 && end == 0)
            || !TEXTORD_FAST_PITCH_TEST
            || (x - projection_left - start) % pitch <= end
        {
            assign_cut(
                &mut cutpts,
                (x - array_origin) as usize,
                array_origin,
                x,
                faking,
                mid_cut,
                offset,
                projection,
                projection_scale,
                zero_count,
                pitch,
                pitch_error,
                params,
            );
        } else {
            assign_cheap_cut(
                &mut cutpts,
                (x - array_origin) as usize,
                array_origin,
                x,
                faking,
                mid_cut,
                offset,
                projection,
                projection_scale,
                zero_count,
                pitch,
                params,
            );
        }
        x += 1;
        if next_zero < x || next_zero == x + zero_offset {
            next_zero = x + zero_offset + 1;
        }
        if projection.pile_count(x + zero_offset) <= zero_count {
            next_zero = x + zero_offset;
        }
    }

    let mut best_fake = i16::MAX;
    let mut best_cost = i32::MAX as f64;
    let mut best_count = i16::MAX;
    let mut best_left_x = 0i32;
    let mut best_right_x = 0i32;
    while x < right_edge + pitch {
        let offset = if x < right_edge { right_edge - x } else { 0 };
        assign_cut(
            &mut cutpts,
            (x - array_origin) as usize,
            array_origin,
            x,
            false,
            false,
            offset,
            projection,
            projection_scale,
            zero_count,
            pitch,
            pitch_error,
            params,
        );
        cutpts[(x - array_origin) as usize].terminal = true;
        let here = &cutpts[(x - array_origin) as usize];
        if i32::from(here.region_index) + i32::from(here.fake_count)
            <= i32::from(best_count) + i32::from(best_fake)
        {
            if here.fake_count < best_fake
                || (here.fake_count == best_fake && here.cost < best_cost)
            {
                best_fake = here.fake_count;
                best_cost = here.cost;
                best_left_x = x;
                best_right_x = x;
                best_count = here.region_index;
            } else if here.fake_count == best_fake
                && x == best_right_x + 1
                && here.cost == best_cost
            {
                // Exactly equal.
                best_right_x = x;
            }
        }
        x += 1;
    }
    assert!(best_fake < i16::MAX, "no terminal path reached");

    // Walk the best path back, collecting it oldest first.
    let mut best_end = &cutpts[((best_left_x + best_right_x) / 2 - array_origin) as usize];
    let mut occupation = -1i32;
    let mut seg_list = Vec::new();
    loop {
        // The window left of this cut: ink within it means the cell is used.
        let mut sx = best_end.xpos - pitch + pitch_error;
        while sx < best_end.xpos - pitch_error && projection.pile_count(sx) == 0 {
            sx += 1;
        }
        if sx < best_end.xpos - pitch_error {
            occupation += 1;
        }
        seg_list.push(FpSegPt::from_cut(best_end));
        if best_end.pred < 0 {
            break;
        }
        best_end = &cutpts[best_end.pred as usize];
    }
    seg_list.reverse();
    // The C++ keeps the list oldest-first and reads the last (newest) point.
    let last = *seg_list.last().unwrap();
    let mut mean_sum = last.sum();
    mean_sum = mean_sum * mean_sum / f64::from(best_count);
    SyncResult {
        score: last.squares() - mean_sum,
        occupation,
        seg_list,
    }
}

/// `check_pitch_sync2` (pithsync.cpp:291): clamp the pitch and tolerance, find
/// the projection's ink edges, and — with `pitsync_linear_version` at its
/// default of 6 — hand the search straight to `check_pitch_sync3`. The blob
/// boxes the C++ walks before the jump only serve the dead pre-v4 lattice and
/// the debug print, so the port takes none.
#[allow(clippy::too_many_arguments)]
pub fn check_pitch_sync2(
    projection: &Stats,
    projection_left: i32,
    projection_right: i32,
    mut pitch: i32,
    mut pitch_error: i32,
    projection_scale: f64,
    start: i32,
    end: i32,
    params: &crate::textord::TextordParams,
) -> SyncResult {
    let zero_count = 0i32;
    if pitch < 3 {
        pitch = 3; // Nothing ludicrous.
    }
    if (pitch - 3) / 2 < pitch_error {
        pitch_error = (pitch - 3) / 2;
    }
    let mut left_edge = projection_left;
    while projection.pile_count(left_edge) == 0 && left_edge < projection_right {
        left_edge += 1;
    }
    let mut right_edge = projection_right;
    while projection.pile_count(right_edge) == 0 && right_edge > left_edge {
        right_edge -= 1;
    }
    assert!(right_edge >= left_edge, "the projection has no ink");
    if PITSYNC_LINEAR_VERSION >= 4 {
        return check_pitch_sync3(
            projection,
            projection_left,
            projection_right,
            zero_count,
            pitch,
            pitch_error,
            projection_scale,
            start,
            end,
            params,
        );
    }
    unreachable!("pitsync_linear_version below 4 is not ported");
}

/// `compute_pitch_sd2` (topitch.cpp:1421): segment the whole row at once.
/// Returns the sync score (`sqrt(word_sync / occupation)`, or ten pitches when
/// nothing was occupied), the occupation count, the last cut's cheap-cut
/// count, and the cut positions oldest first — the order the C++ list ends up
/// in after its backwards walk.
#[allow(clippy::too_many_arguments)]
pub fn compute_pitch_sd2(
    row: &ToRow,
    page_height: i32,
    projection: &Stats,
    projection_left: i32,
    projection_right: i32,
    initial_pitch: f32,
    start: i32,
    end: i32,
    params: &crate::textord::TextordParams,
) -> (f64, i32, i16, Vec<i32>) {
    if row.blobs.is_empty() {
        return (f64::from(initial_pitch) * 10.0, 0, 0, Vec::new());
    }
    // The C++ counts the row's blobs with a circular box_next walk; the count
    // only feeds the dead pre-v4 path and the debug print, so it is computed
    // and dropped here.
    let mut cursor = 0usize;
    let mut blob_count = 0i32;
    loop {
        let _ = box_next(&row.blobs, &mut cursor, page_height);
        blob_count += 1;
        if cursor == 0 {
            break;
        }
    }
    let _ = blob_count;
    let result = check_pitch_sync2(
        projection,
        projection_left,
        projection_right,
        i32::from(initial_pitch as i16), // static_cast<int16_t>
        2,
        f64::from(row.xheight) * params.projection_scale,
        start,
        end,
        params,
    );
    let last = result.seg_list.len() - 1;
    let mut mid_cuts = 0i16;
    let row_cells: Vec<i32> = result
        .seg_list
        .iter()
        .enumerate()
        .map(|(i, seg)| {
            if i == last {
                mid_cuts = seg.cheap_cuts();
            }
            seg.position()
        })
        .collect();
    let score = if result.occupation > 0 {
        (result.score / f64::from(result.occupation)).sqrt()
    } else {
        f64::from(initial_pitch) * 10.0
    };
    (score, result.occupation, mid_cuts, row_cells)
}

/// `compute_pitch_sd` (topitch.cpp:1264): the dispatcher — with
/// `pitsync_linear_version & 3` above 1 the row is segmented at once by
/// `compute_pitch_sd2`, and the space sd is the occupation count, as the C++
/// assigns it. The `space_size` parameter only feeds the dead pre-v4 word
/// loop, so the port drops it.
#[allow(clippy::too_many_arguments)]
pub fn compute_pitch_sd(
    row: &ToRow,
    page_height: i32,
    projection: &Stats,
    projection_left: i32,
    projection_right: i32,
    initial_pitch: f32,
    start: i32,
    end: i32,
    params: &crate::textord::TextordParams,
) -> (f64, f32, i16, Vec<i32>) {
    let (word_sync, occupation, mid_cuts, cells) = compute_pitch_sd2(
        row,
        page_height,
        projection,
        projection_left,
        projection_right,
        initial_pitch,
        start,
        end,
        params,
    );
    (word_sync, occupation as f32, mid_cuts, cells)
}

/// `tune_row_pitch` (topitch.cpp:1072): search ± `textord_pitch_range` around
/// the initial pitch for the fit with the least sync score, stopping a
/// direction once it turns worse than the initial fit. Returns the best
/// score, the best pitch, its space sd and cheap cuts, and its cut positions.
///
/// `tune_row_pitch2` (topitch.cpp:1171): the fast variant — accumulate the
/// projection modulo each candidate pitch and take the phase with the least
/// mass before the single sync-score fit.
#[allow(clippy::too_many_arguments)]
fn tune_row_pitch2(
    row: &ToRow,
    page_height: i32,
    projection: &Stats,
    projection_left: i32,
    projection_right: i32,
    initial_pitch: f32,
    pitch_range: i32,
    params: &crate::textord::TextordParams,
) -> (f64, f32, f32, i16, Vec<i32>) {
    let mut best_sp_sd = initial_pitch;
    let mut best_pitch = initial_pitch as i32;
    if params.disable_pitch_test || best_pitch <= pitch_range {
        return (
            f64::from(initial_pitch),
            initial_pitch,
            best_sp_sd,
            0,
            Vec::new(),
        );
    }
    let deltas: Vec<i32> = (-pitch_range..=pitch_range).collect();
    let mut sum_proj: Vec<Stats> = deltas
        .iter()
        .map(|d| Stats::new(0, (best_pitch + d).max(0)))
        .collect();
    for pixel in projection_left..=projection_right {
        for (idx, d) in deltas.iter().enumerate() {
            let p = best_pitch + d;
            if p > 0 {
                let phase = (pixel - projection_left) % p;
                sum_proj[idx].add(phase, projection.pile_count(pixel));
            }
        }
    }
    let mut best_count = sum_proj[pitch_range as usize].pile_count(0);
    let mut best_delta = 0i32;
    let mut best_pixel = 0i32;
    for (idx, d) in deltas.iter().enumerate() {
        for pixel in 0..(best_pitch + d) {
            let count = sum_proj[idx].pile_count(pixel);
            if count < best_count {
                best_count = count;
                best_delta = *d;
                best_pixel = pixel;
            }
        }
    }
    best_pitch += best_delta;
    let initial_pitch = best_pitch as f32;
    let mut best_count = best_count + 1;
    best_count += best_count;
    let mut start = best_pixel - 2;
    let proj = &sum_proj[(pitch_range + best_delta) as usize];
    while start > best_pixel - best_pitch && proj.pile_count(start % best_pitch) <= best_count {
        start -= 1;
    }
    let mut end = best_pixel + 2;
    while end < best_pixel + best_pitch && proj.pile_count(end % best_pitch) <= best_count {
        end += 1;
    }
    let (best_sd, sp_sd, mid_cuts, cells) = compute_pitch_sd(
        row,
        page_height,
        projection,
        projection_left,
        projection_right,
        initial_pitch,
        start,
        end,
        params,
    );
    best_sp_sd = sp_sd;
    (best_sd, initial_pitch, best_sp_sd, mid_cuts, cells)
}

/// `tune_row_pitch` (topitch.cpp:1072): search ± `textord_pitch_range` around
/// the initial pitch for the fit with the least sync score, stopping a
/// direction once it turns worse than the initial fit. Returns the best
/// score, the best pitch, its space sd and cheap cuts, and its cut positions.
#[allow(clippy::too_many_arguments)]
pub fn tune_row_pitch(
    row: &ToRow,
    page_height: i32,
    projection: &Stats,
    projection_left: i32,
    projection_right: i32,
    initial_pitch: f32,
    start: i32,
    end: i32,
    pitch_range: i32,
    params: &crate::textord::TextordParams,
) -> (f64, f32, f32, i16, Vec<i32>) {
    if params.fast_pitch_test {
        return tune_row_pitch2(
            row,
            page_height,
            projection,
            projection_left,
            projection_right,
            initial_pitch,
            pitch_range,
            params,
        );
    }
    if params.disable_pitch_test {
        return (
            f64::from(initial_pitch),
            initial_pitch,
            initial_pitch,
            0,
            Vec::new(),
        );
    }
    let (initial_sd, best_sp_sd, best_mid_cuts, best_cells) = compute_pitch_sd(
        row,
        page_height,
        projection,
        projection_left,
        projection_right,
        initial_pitch,
        start,
        end,
        params,
    );
    let mut best_sd = initial_sd;
    let mut best_pitch = initial_pitch;
    let mut best_sp_sd = best_sp_sd;
    let mut best_mid_cuts = best_mid_cuts;
    let mut best_cells = best_cells;
    for pitch_delta in 1..=pitch_range {
        let (pitch_sd, sp_sd, mid_cuts, test_cells) = compute_pitch_sd(
            row,
            page_height,
            projection,
            projection_left,
            projection_right,
            initial_pitch + pitch_delta as f32,
            start,
            end,
            params,
        );
        if pitch_sd < best_sd {
            best_sd = pitch_sd;
            best_mid_cuts = mid_cuts;
            best_sp_sd = sp_sd;
            best_pitch = initial_pitch + pitch_delta as f32;
            best_cells = test_cells;
        }
        if pitch_sd > initial_sd {
            break; // Getting worse.
        }
    }
    for pitch_delta in 1..=pitch_range {
        let (pitch_sd, sp_sd, mid_cuts, test_cells) = compute_pitch_sd(
            row,
            page_height,
            projection,
            projection_left,
            projection_right,
            initial_pitch - pitch_delta as f32,
            start,
            end,
            params,
        );
        if pitch_sd < best_sd {
            best_sd = pitch_sd;
            best_mid_cuts = mid_cuts;
            best_sp_sd = sp_sd;
            best_pitch = initial_pitch - pitch_delta as f32;
            best_cells = test_cells;
        }
        if pitch_sd > initial_sd {
            break;
        }
    }
    (best_sd, best_pitch, best_sp_sd, best_mid_cuts, best_cells)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textord::makerow::BlobBox;

    fn pitch_projection() -> Stats {
        // Four ink runs of eight columns with two blank between: pitch 10 over
        // the range 0..=39.
        let mut projection = Stats::new(0, 39);
        for base in [0, 10, 20, 30] {
            for x in base..base + 8 {
                projection.add(x, 10);
            }
        }
        projection
    }

    fn row() -> ToRow {
        ToRow {
            blobs: vec![BlobBox::new(0, 0, 38, 10)],
            xheight: 10.0,
            ..Default::default()
        }
    }

    /// The search recovers the exact pitch from a guess two low, and the cut
    /// positions sit one pitch apart starting at the row's left edge.
    #[test]
    fn tune_row_pitch_recovers_the_true_pitch() {
        let (score, best_pitch, _sp_sd, _mid_cuts, cells) = tune_row_pitch(
            &row(),
            40,
            &pitch_projection(),
            0,
            39,
            8.0,
            0,
            0,
            2,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(best_pitch, 10.0, "the true pitch wins over ±1, ±2");
        assert!(score.is_finite() && score >= 0.0);
        assert!(cells.len() >= 4, "one cut per cell plus the seed");
        for pair in cells.windows(2) {
            let step = pair[1] - pair[0];
            assert!((8..=12).contains(&step), "cuts one pitch apart");
        }
        assert!(cells[0] <= 2, "the first cut is at the row's left edge");
    }

    /// The pitch-sync tuning knobs are read from the params: dropping the
    /// balance penalty and changing the projection scale both move the score.
    #[test]
    fn tuning_knobs_change_the_sync_score() {
        // Deliberately uneven ink so the balance/edge terms are exercised.
        let mut rough = Stats::new(0, 39);
        for (base, len) in [(0, 5), (9, 6), (21, 4), (31, 7)] {
            for x in base..base + len {
                rough.add(x, 10);
            }
        }
        let default = crate::textord::TextordParams::default();
        let (base, _, _, _, base_cells) =
            tune_row_pitch(&row(), 40, &rough, 0, 39, 8.0, 0, 0, 2, &default);
        let no_balance = crate::textord::TextordParams {
            balance_factor: 0.0,
            ..Default::default()
        };
        let (unbalanced, _, _, _, _) =
            tune_row_pitch(&row(), 40, &rough, 0, 39, 8.0, 0, 0, 2, &no_balance);
        assert_ne!(base, unbalanced, "textord_balance_factor changes the cost");
        let scaled = crate::textord::TextordParams {
            projection_scale: 0.5,
            ..Default::default()
        };
        let (other, _, _, _, _) = tune_row_pitch(&row(), 40, &rough, 0, 39, 8.0, 0, 0, 2, &scaled);
        assert_ne!(base, other, "textord_projection_scale changes the cost");
        let _ = base_cells;
    }

    /// `pitsync_joined_edge` scales the free-cut band around zero runs.
    #[test]
    fn joined_edge_scales_the_zero_offset() {
        assert_eq!(
            joined_zero_offset(10, &crate::textord::TextordParams::default()),
            7
        );
        let eager = crate::textord::TextordParams {
            pitsync_joined_edge: 0.1,
            ..Default::default()
        };
        assert_eq!(joined_zero_offset(10, &eager), 1);
    }

    /// `textord_disable_pitch_test` keeps the initial pitch and emits no cells.
    #[test]
    fn disable_pitch_test_keeps_the_initial_pitch() {
        let p = crate::textord::TextordParams {
            disable_pitch_test: true,
            ..Default::default()
        };
        let (score, best, sp_sd, mid, cells) =
            tune_row_pitch(&row(), 40, &pitch_projection(), 0, 39, 8.0, 0, 0, 2, &p);
        assert_eq!(best, 8.0);
        assert_eq!(score, 8.0);
        assert_eq!(sp_sd, 8.0);
        assert_eq!(mid, 0);
        assert!(cells.is_empty());
    }

    /// The fast variant recovers the true pitch from the summed projection.
    #[test]
    fn fast_pitch_test_recovers_the_true_pitch() {
        let p = crate::textord::TextordParams {
            fast_pitch_test: true,
            ..Default::default()
        };
        let (score, best, _sp_sd, _mid, cells) =
            tune_row_pitch(&row(), 40, &pitch_projection(), 0, 39, 8.0, 0, 0, 2, &p);
        assert_eq!(best, 10.0, "the phase search lands on the true pitch");
        assert!(score.is_finite());
        assert!(!cells.is_empty());
    }

    /// `textord_pitch_range=0` pins the initial pitch; the default range 2
    /// still finds the true pitch two away.
    #[test]
    fn pitch_range_bounds_the_search() {
        let (_, best0, _, _, _) = tune_row_pitch(
            &row(),
            40,
            &pitch_projection(),
            0,
            39,
            8.0,
            0,
            0,
            0,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(best0, 8.0, "no search when the range is zero");
        let (_, best2, _, _, _) = tune_row_pitch(
            &row(),
            40,
            &pitch_projection(),
            0,
            39,
            8.0,
            0,
            0,
            2,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(best2, 10.0, "the default range reaches the true pitch");
    }

    /// An empty row scores ten pitches with nothing occupied.
    #[test]
    fn an_empty_row_scores_ten_pitches() {
        let empty = ToRow::default();
        let (score, occupation, mid_cuts, cells) = compute_pitch_sd2(
            &empty,
            40,
            &pitch_projection(),
            0,
            39,
            10.0,
            0,
            0,
            &crate::textord::TextordParams::default(),
        );
        assert_eq!(score, 100.0);
        assert_eq!(occupation, 0);
        assert_eq!(mid_cuts, 0);
        assert!(cells.is_empty());
    }
}
