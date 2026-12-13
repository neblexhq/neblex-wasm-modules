//! Port of ccstruct/dppoint.{h,cpp} — the small dynamic-programming class the
//! leader detection uses to find an even cutting of a row of dashes.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

/// `DPPoint` (dppoint.h:44) — one candidate point of the path. `best_prev`
/// holds the index of the previous point in the best path, where the C++
/// stores a pointer.
#[derive(Clone, Debug)]
pub struct DPPoint {
    /// `local_cost_` — the cost of this point on its own.
    pub local_cost: i32,
    /// `total_cost_` — the cost of the best path up to here, excluding
    /// `local_cost` while the paths are being evaluated.
    pub total_cost: i32,
    /// `total_steps_` — the number of steps in the best path to here.
    pub total_steps: i32,
    /// `best_prev_` — the previous point of the best path, as an index.
    pub best_prev: Option<usize>,
    /// `n_` — the steps counted for the variance.
    n: i32,
    /// `sig_x_`/`sig_xsq_` — the sum and sum of squares of the step sizes.
    sig_x: i32,
    sig_xsq: i64,
}

impl Default for DPPoint {
    fn default() -> Self {
        DPPoint {
            local_cost: 0,
            total_cost: i32::MAX,
            total_steps: 1,
            best_prev: None,
            n: 0,
            sig_x: 0,
            sig_xsq: 0,
        }
    }
}

impl DPPoint {
    pub fn new() -> Self {
        DPPoint::default()
    }

    /// `AddLocalCost` (dppoint.h:81).
    pub fn add_local_cost(&mut self, new_cost: i32) {
        self.local_cost += new_cost;
    }

    pub fn total_cost(&self) -> i32 {
        self.total_cost
    }

    /// `Pathlength` (dppoint.h:75).
    pub fn pathlength(&self) -> i32 {
        self.total_steps
    }

    pub fn best_prev(&self) -> Option<usize> {
        self.best_prev
    }

    /// `UpdateIfBetter` (dppoint.cpp:87): keep the new path only when it beats
    /// the stored one.
    fn update_if_better(
        &mut self,
        cost: i64,
        steps: i32,
        prev: Option<usize>,
        n: i32,
        sig_x: i32,
        sig_xsq: i64,
    ) {
        if cost < i64::from(self.total_cost) {
            self.total_cost = cost as i32;
            self.total_steps = steps;
            self.best_prev = prev;
            self.n = n;
            self.sig_x = sig_x;
            self.sig_xsq = sig_xsq;
        }
    }

    /// `CostWithVariance` (dppoint.cpp:70): the step-count variance of the
    /// path plus the previous total, keeping it when it is better.
    pub fn cost_with_variance(points: &mut [DPPoint], i: usize, prev: Option<usize>) -> i64 {
        let Some(p) = prev else {
            points[i].update_if_better(0, 1, None, 0, 0, 0);
            return 0;
        };
        if p == i {
            points[i].update_if_better(0, 1, None, 0, 0, 0);
            return 0;
        }
        let delta = (i - p) as i32;
        let n = points[p].n + 1;
        let sig_x = points[p].sig_x + delta;
        let sig_xsq = points[p].sig_xsq + i64::from(delta) * i64::from(delta);
        let mut cost =
            (sig_xsq - i64::from(sig_x) * i64::from(sig_x) / i64::from(n)) / i64::from(n);
        cost += i64::from(points[p].total_cost);
        let steps = points[p].total_steps + 1;
        points[i].update_if_better(cost, steps, Some(p), n, sig_x, sig_xsq);
        cost
    }

    /// `Solve` (dppoint.cpp:31): solve the dynamic programming problem over
    /// `points`, where steps back are limited to `min_step..=max_step`.
    /// Returns the index of the tail of the best path, or None when the
    /// problem is degenerate.
    pub fn solve(min_step: i32, max_step: i32, points: &mut [DPPoint]) -> Option<usize> {
        let size = points.len() as i32;
        if size <= 0 || max_step < min_step || min_step >= size {
            return None; // Degenerate, but not necessarily an error.
        }
        debug_assert!(min_step > 0, "an infinite loop is possible otherwise");
        // Evaluate the total cost at each point.
        for i in 0..size as usize {
            let mut offset = min_step;
            while offset <= max_step {
                let prev = if offset <= i as i32 {
                    Some((i as i32 - offset) as usize)
                } else {
                    None
                };
                let new_cost = DPPoint::cost_with_variance(points, i, prev);
                if points[i].best_prev.is_some()
                    && offset > min_step * 2
                    && new_cost > i64::from(points[i].total_cost)
                {
                    break; // Only the first minimum when going over twice min.
                }
                offset += 1;
            }
            points[i].total_cost = points[i].total_cost.saturating_add(points[i].local_cost);
        }
        // Now find the end of the best path.
        let mut best_cost = points[points.len() - 1].total_cost;
        let mut best_end = points.len() - 1;
        let lowest = size - min_step;
        let mut end = size - 2;
        while end >= lowest {
            let cost = points[end as usize].total_cost;
            if cost < best_cost {
                best_cost = cost;
                best_end = end as usize;
            }
            end -= 1;
        }
        Some(best_end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solve_finds_the_lowest_cost_end() {
        // Three points whose middle is the cheap one.
        let mut points = vec![DPPoint::new(), DPPoint::new(), DPPoint::new()];
        points[0].add_local_cost(3);
        points[1].add_local_cost(0);
        points[2].add_local_cost(3);
        let end = DPPoint::solve(1, 2, &mut points).expect("a path exists");
        assert_eq!(end, 2);
        assert_eq!(points[2].total_cost(), 3, "3 local, 0 for the step");
        assert_eq!(points[2].best_prev(), Some(1));
        // The single free step to point 2 reset its variance state.
        assert_eq!(points[1].best_prev(), None);
        assert_eq!(points[1].pathlength(), 1);
    }

    #[test]
    fn degenerate_problems_have_no_path() {
        let mut points = vec![DPPoint::new(), DPPoint::new()];
        // min_step must be smaller than the number of points.
        assert_eq!(DPPoint::solve(2, 3, &mut points), None, "min_step >= size");
        assert_eq!(DPPoint::solve(2, 1, &mut points), None, "max < min");
        assert_eq!(DPPoint::solve(1, 2, &mut []), None, "empty");
    }

    #[test]
    fn steps_are_counted_for_the_variance() {
        let mut points = vec![DPPoint::new(), DPPoint::new(), DPPoint::new()];
        // Point 0 is free, so point 1 takes a single step from it.
        points[0].add_local_cost(0);
        points[1].add_local_cost(0);
        points[2].add_local_cost(10);
        let end = DPPoint::solve(1, 1, &mut points).expect("a path exists");
        // With a fixed step of one, the only path to point 1 comes from 0.
        assert_eq!(points[1].best_prev(), Some(0));
        assert_eq!(points[1].pathlength(), 2);
        let _ = end;
    }
}
