// Port of ccstruct/statistc.cpp STATS — a clipped histogram over an integer
// range supporting add(value,count) and the inverse-estimate ile(frac) that
// ComputeBlackWhite uses to pick black/white points from local extrema.
//
// Faithful to STATS::add / STATS::ile (fractile walk + linear interpolation
// inside the crossing bucket). Only the 0..=255 gray-range usage is needed.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

#[derive(Clone, Debug)]
pub struct Stats {
    range_min: i32,
    range_max: i32,
    buckets: Vec<i32>,
    total: i32,
}

impl Default for Stats {
    fn default() -> Self {
        Stats::new(0, 0)
    }
}

impl Stats {
    pub fn new(min_bucket_value: i32, max_bucket_value: i32) -> Self {
        let (mut lo, mut hi) = (min_bucket_value, max_bucket_value);
        if hi < lo {
            lo = 0;
            hi = 1;
        }
        Stats {
            range_min: lo,
            range_max: hi,
            buckets: vec![0; (hi - lo + 1) as usize],
            total: 0,
        }
    }

    #[inline]
    fn clip(&self, v: i32) -> i32 {
        v.clamp(self.range_min, self.range_max)
    }

    /// `add(value, count)` — values outside the range fold to the ends.
    pub fn add(&mut self, value: i32, count: i32) {
        let v = self.clip(value);
        self.buckets[(v - self.range_min) as usize] += count;
        self.total += count;
    }

    pub fn get_total(&self) -> i32 {
        self.total
    }

    /// `STATS::top_n_modes` (statistc.cpp:480): the `max_modes` highest *peaks*,
    /// as (mean of peak, total count of peak) pairs, largest count first.
    ///
    /// A "mode" here is not a single bucket: `GatherPeak` (statistc.cpp:457)
    /// grows outward from the seed bucket while the neighbouring pile is
    /// non-increasing and unused, so a broad hump is reported once with its
    /// weighted mean rather than as several separate buckets. `used` records
    /// which buckets a peak has already claimed. The upstream `TopNModes`
    /// unittest pins exactly this: the pile at 2 (12), 1 and 1 folds into the
    /// peak seeded at bucket 2 with total count 14 and mean 2+3/14.
    pub fn top_n_modes(&self, max_modes: usize) -> Vec<(f32, i32)> {
        if max_modes == 0 {
            return Vec::new();
        }
        let src_count = self.buckets.len();
        let mut used = vec![0i32; src_count];
        let mut modes: Vec<(f32, i32)> = Vec::new();
        // Total count of the smallest peak found so far.
        let mut least_count = 1i32;
        loop {
            // Find an unused mode.
            let mut max_count = 0i32;
            let mut max_index = 0usize;
            for (src_index, &bucket) in self.buckets.iter().enumerate() {
                let pile_count = bucket - used[src_index];
                if pile_count > max_count {
                    max_count = pile_count;
                    max_index = src_index;
                }
            }
            if max_count <= 0 {
                break;
            }
            // Copy the bucket count to used so it doesn't get found again.
            used[max_index] = max_count;
            // Get the entire peak.
            let mut total_value = (max_index as i32 * max_count) as f64;
            let mut total_count = max_count;
            let mut prev_pile = max_count;
            for offset in 1.. {
                let index = max_index + offset;
                if index >= src_count {
                    break;
                }
                if !Self::gather_peak(
                    index,
                    &self.buckets,
                    &mut used,
                    &mut prev_pile,
                    &mut total_count,
                    &mut total_value,
                ) {
                    break;
                }
            }
            prev_pile = self.buckets[max_index];
            for offset in 1.. {
                if offset > max_index {
                    break;
                }
                let index = max_index - offset;
                if !Self::gather_peak(
                    index,
                    &self.buckets,
                    &mut used,
                    &mut prev_pile,
                    &mut total_count,
                    &mut total_value,
                ) {
                    break;
                }
            }
            if total_count > least_count || modes.len() < max_modes {
                // We definitely want this mode, so if we have enough discard
                // the least.
                if modes.len() == max_modes {
                    modes.truncate(max_modes - 1);
                }
                let mut target_index = 0usize;
                // Linear search for the target insertion point.
                while target_index < modes.len() && modes[target_index].1 >= total_count {
                    target_index += 1;
                }
                // `static_cast<float>(total_value / total_count + rangemin_)`:
                // the addition is done in double and cast once, so a non-zero
                // range_min keeps the C++'s exact rounding.
                let peak_mean =
                    (total_value / f64::from(total_count) + f64::from(self.range_min)) as f32;
                modes.insert(target_index, (peak_mean, total_count));
                least_count = modes.last().unwrap().1;
            }
        }
        modes
    }

    /// `GatherPeak` (statistc.cpp:457): absorb the neighbouring bucket into the
    /// peak when it is unused, non-empty and no higher than the previous one.
    fn gather_peak(
        index: usize,
        src_buckets: &[i32],
        used_buckets: &mut [i32],
        prev_count: &mut i32,
        total_count: &mut i32,
        total_value: &mut f64,
    ) -> bool {
        let pile_count = src_buckets[index] - used_buckets[index];
        if pile_count <= *prev_count && pile_count > 0 {
            *total_count += pile_count;
            *total_value += (index as i32 * pile_count) as f64;
            used_buckets[index] = src_buckets[index];
            *prev_count = pile_count;
            true
        } else {
            false
        }
    }

    /// `pile_count(value)`: the count in the bucket for a value, clipped to the
    /// histogram's range as the C++ clips on every access.
    pub fn pile_count(&self, value: i32) -> i32 {
        self.buckets[(self.clip(value) - self.range_min) as usize]
    }

    /// `min_bucket`: smallest bucket with nonzero count.
    pub fn min_bucket(&self) -> i32 {
        for (i, &c) in self.buckets.iter().enumerate() {
            if c > 0 {
                return i as i32 + self.range_min;
            }
        }
        self.range_min
    }

    pub fn max_bucket(&self) -> i32 {
        for (i, &c) in self.buckets.iter().enumerate().rev() {
            if c > 0 {
                return i as i32 + self.range_min;
            }
        }
        self.range_max
    }

    /// `mean()`: sum(values*counts)/total (clipped values, like C++ add()).
    pub fn mean(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        let mut sum = 0f64;
        for (i, &c) in self.buckets.iter().enumerate() {
            sum += (i as i32 + self.range_min) as f64 * c as f64;
        }
        sum / self.total as f64
    }

    /// `variance()`/`sd()` as in STATS::variance (biased-by-1 population
    /// divided by total like C++: sum((v-mean)^2)/total, sqrt).
    pub fn variance(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        let mean = self.mean();
        let mut sum = 0f64;
        for (i, &c) in self.buckets.iter().enumerate() {
            let d = (i as i32 + self.range_min) as f64 - mean;
            sum += d * d * c as f64;
        }
        sum / self.total as f64
    }

    pub fn sd(&self) -> f64 {
        self.variance().sqrt()
    }

    /// `ile(frac)`: value such that `frac` of samples are below it. Walks the
    /// cumulative histogram until it passes the target, then interpolates
    /// inside the crossing bucket (rangemin + index - (sum-target)/count).
    pub fn ile(&self, frac: f64) -> f64 {
        if self.total == 0 {
            return self.range_min as f64;
        }
        let target = (frac * self.total as f64).clamp(1.0, self.total as f64);
        let mut sum = 0i32;
        let mut index = 0usize;
        while index <= (self.range_max - self.range_min) as usize && (sum as f64) < target {
            sum += self.buckets[index];
            index += 1;
        }
        if index > 0 {
            let prev_count = self.buckets[index - 1];
            debug_assert!(prev_count > 0);
            self.range_min as f64 + index as f64 - (sum as f64 - target) / prev_count as f64
        } else {
            self.range_min as f64
        }
    }

    /// `STATS::local_min` (statistc.cpp:268): is this point a local minimum —
    /// an empty pile, or no smaller pile beyond the equal-pile runs on either
    /// side.
    pub fn local_min(&self, x: i32) -> bool {
        let x = (x.clamp(self.range_min, self.range_max) - self.range_min) as usize;
        if self.buckets[x] == 0 {
            return true;
        }
        let here = self.buckets[x];
        let mut index = x as i32 - 1;
        while index >= 0 && self.buckets[index as usize] == here {
            index -= 1;
        }
        if index >= 0 && self.buckets[index as usize] < here {
            return false;
        }
        let mut index = x as i32 + 1;
        while index <= self.range_max - self.range_min && self.buckets[index as usize] == here {
            index += 1;
        }
        !(index <= self.range_max - self.range_min && self.buckets[index as usize] < here)
    }

    /// `STATS::median()`: ile(0.5) with the empty-pile fix — when the
    /// crossing pile is empty (and total>1), take the midpoint of the
    /// nearest non-empty piles below/above.
    pub fn median(&self) -> f64 {
        let mut median = self.ile(0.5);
        if self.total > 1 {
            let pile = |v: i32| -> i32 {
                let i = (v - self.range_min) as usize;
                *self.buckets.get(i).unwrap_or(&0)
            };
            let mp = median.floor() as i32;
            if pile(mp) == 0 {
                let mut min_pile = mp;
                while pile(min_pile) == 0 {
                    min_pile -= 1;
                }
                let mut max_pile = mp;
                while pile(max_pile) == 0 {
                    max_pile += 1;
                }
                median = (min_pile + max_pile) as f64 / 2.0;
            }
        }
        median
    }

    /// `STATS::mode` (statistc.cpp:112): the most common bucket value.
    ///
    /// As in the C++, the sweep starts at the top bucket index and only
    /// replaces on a strictly greater count, so a tie against bucket 0 keeps
    /// bucket 0, and otherwise the highest tied index wins.
    pub fn mode(&self) -> i32 {
        if self.buckets.is_empty() {
            return self.range_min;
        }
        let mut max = self.buckets[0];
        let mut max_index = 0usize;
        let mut index = self.buckets.len() - 1;
        while index > 0 {
            if self.buckets[index] > max {
                max = self.buckets[index];
                max_index = index;
            }
            index -= 1;
        }
        max_index as i32 + self.range_min
    }

    /// `STATS::clear` (statistc.cpp:78): zero the buckets.
    pub fn clear(&mut self) {
        self.total = 0;
        self.buckets.fill(0);
    }

    /// `STATS::set_range` (statistc.cpp:59): set the bucket range, reallocating
    /// when its width changes, and clear. False when `max < min`.
    pub fn set_range(&mut self, min_bucket_value: i32, max_bucket_value: i32) -> bool {
        if max_bucket_value < min_bucket_value {
            return false;
        }
        if self.range_max - self.range_min != max_bucket_value - min_bucket_value {
            self.buckets = vec![0; (1 + max_bucket_value - min_bucket_value) as usize];
        }
        self.range_min = min_bucket_value;
        self.range_max = max_bucket_value;
        self.clear();
        true
    }

    /// `STATS::smooth` (statistc.cpp:301): a triangular smoothing filter, with
    /// `factor` the weight of the centre, which makes the modes more useful.
    pub fn smooth(&mut self, factor: i32) {
        if factor < 2 {
            return;
        }
        let mut result = Stats::new(self.range_min, self.range_max);
        let entrycount = 1 + self.range_max - self.range_min;
        for entry in 0..entrycount {
            let mut count = self.buckets[entry as usize] * factor;
            for offset in 1..factor {
                if entry - offset >= 0 {
                    count += self.buckets[(entry - offset) as usize] * (factor - offset);
                }
                if entry + offset < entrycount {
                    count += self.buckets[(entry + offset) as usize] * (factor - offset);
                }
            }
            result.add(entry + self.range_min, count);
        }
        self.total = result.total;
        self.buckets.copy_from_slice(&result.buckets);
    }

    /// `STATS::cluster` (statistc.cpp:334): one iteration of a clustering of the
    /// samples into at most `max_clusters` clusters.
    ///
    /// `clusters` is `max_clusters + 1` long, since cluster 0 records which
    /// samples have already been used. Returns the number of clusters now made.
    /// The C++ returns 0 (having leaked its centre array) when a cluster cannot
    /// take the range, which is what the early return here mirrors.
    pub fn cluster(
        &self,
        lower: f32,
        upper: f32,
        multiple: f32,
        max_clusters: i32,
        clusters: &mut [Stats],
    ) -> i32 {
        if max_clusters < 1 {
            return 0;
        }
        let mut centres = vec![0f32; max_clusters as usize + 1];
        let mut cluster_count = 1i32;
        // Seed from any clusters that already have data.
        while cluster_count <= max_clusters && clusters[cluster_count as usize].total > 0 {
            let cc = cluster_count as usize;
            centres[cc] = clusters[cc].ile(0.5) as f32;
            let new_centre = clusters[cc].mode();
            // Grow left while the pile count is non-increasing and near enough.
            let mut entry = new_centre - 1;
            while (centres[cc] - entry as f32) < lower
                && entry >= self.range_min
                && self.pile_count(entry) <= self.pile_count(entry + 1)
            {
                let count = self.pile_count(entry) - clusters[0].pile_count(entry);
                if count > 0 {
                    clusters[cc].add(entry, count);
                    clusters[0].add(entry, count);
                }
                entry -= 1;
            }
            // And right.
            let mut entry = new_centre + 1;
            while (entry as f32 - centres[cc]) < lower
                && entry <= self.range_max
                && self.pile_count(entry) <= self.pile_count(entry - 1)
            {
                let count = self.pile_count(entry) - clusters[0].pile_count(entry);
                if count > 0 {
                    clusters[cc].add(entry, count);
                    clusters[0].add(entry, count);
                }
                entry += 1;
            }
            cluster_count += 1;
        }
        cluster_count -= 1;

        if cluster_count == 0 {
            clusters[0].set_range(self.range_min, self.range_max);
        }
        loop {
            let mut new_cluster = false;
            let mut new_mode = 0i32;
            let mut new_centre = 0i32;
            // Find the residual mode furthest from every cluster centre.
            for entry in 0..=(self.range_max - self.range_min) {
                let count = self.buckets[entry as usize] - clusters[0].buckets[entry as usize];
                if count > 0 {
                    let mut min_dist = i32::MAX as f32;
                    let mut best_cluster = 0i32;
                    for cluster in 1..=cluster_count {
                        let mut dist = (entry + self.range_min) as f32 - centres[cluster as usize];
                        if dist < 0.0 {
                            dist = -dist;
                        }
                        if dist < min_dist {
                            min_dist = dist;
                            best_cluster = cluster;
                        }
                    }
                    let value = (entry + self.range_min) as f32;
                    if min_dist > upper
                        && (best_cluster == 0
                            || value > centres[best_cluster as usize] * multiple
                            || value < centres[best_cluster as usize] / multiple)
                        && count > new_mode
                    {
                        new_mode = count;
                        new_centre = entry + self.range_min;
                    }
                }
            }
            if new_mode > 0 && cluster_count < max_clusters {
                cluster_count += 1;
                new_cluster = true;
                let cc = cluster_count as usize;
                if !clusters[cc].set_range(self.range_min, self.range_max) {
                    return 0;
                }
                centres[cc] = new_centre as f32;
                clusters[cc].add(new_centre, new_mode);
                clusters[0].add(new_centre, new_mode);
                let mut entry = new_centre - 1;
                while (centres[cc] - entry as f32) < lower
                    && entry >= self.range_min
                    && self.pile_count(entry) <= self.pile_count(entry + 1)
                {
                    let count = self.pile_count(entry) - clusters[0].pile_count(entry);
                    if count > 0 {
                        clusters[cc].add(entry, count);
                        clusters[0].add(entry, count);
                    }
                    entry -= 1;
                }
                let mut entry = new_centre + 1;
                while (entry as f32 - centres[cc]) < lower
                    && entry <= self.range_max
                    && self.pile_count(entry) <= self.pile_count(entry - 1)
                {
                    let count = self.pile_count(entry) - clusters[0].pile_count(entry);
                    if count > 0 {
                        clusters[cc].add(entry, count);
                        clusters[0].add(entry, count);
                    }
                    entry += 1;
                }
                centres[cc] = clusters[cc].ile(0.5) as f32;
            }
            if !(new_cluster && cluster_count < max_clusters) {
                break;
            }
        }
        cluster_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ile_uniform_walk() {
        let mut s = Stats::new(0, 255);
        // 100 samples at value 40
        s.add(40, 100);
        // target for frac .5 = 50, crosses inside bucket 40 (count 100)
        // sum after index 41 is 100; return 0 + 41 - (100-50)/100 = 40.5
        assert!((s.ile(0.5) - 40.5).abs() < 1e-6, "{}", s.ile(0.5));
    }

    #[test]
    fn ile_clips_to_one() {
        let mut s = Stats::new(0, 255);
        s.add(200, 10);
        // frac 0 → target clamped to 1 → returns near 200
        assert!(s.ile(0.0) >= 199.0);
        assert_eq!(s.get_total(), 10);
    }

    #[test]
    fn add_clips_out_of_range() {
        let mut s = Stats::new(0, 255);
        s.add(-5, 3); // → bucket 0
        s.add(999, 2); // → bucket 255
        assert_eq!(s.total, 5);
    }

    #[test]
    fn empty_stats() {
        let s = Stats::new(0, 255);
        assert_eq!(s.ile(0.5), 0.0);
    }

    /// `local_min_finds_the_valleys` … keeps the port's own coverage.
    #[test]
    fn local_min_finds_the_valleys() {
        let mut s = Stats::new(0, 9);
        for (value, count) in [(1, 3), (3, 5), (5, 3), (9, 1)] {
            s.add(value, count);
        }
        assert!(s.local_min(0), "an empty pile is a min");
        assert!(s.local_min(2), "empty between piles");
        assert!(!s.local_min(3), "the peak is not");
        assert!(s.local_min(4), "the equal run at 4 reads as a min");
        assert!(!s.local_min(9), "a lone pile has a smaller neighbour");
        assert!(!s.local_min(50), "clipped to the same end pile");
    }

    // ---------------------------------------------------------------------
    // Upstream `unittest/stats_test.cc` (`STATSTest`), ported verbatim. Its
    // fixture adds `kTestData` at bucket = index over the range 0..15.
    // ---------------------------------------------------------------------

    const K_TEST_DATA: [i32; 16] = [2, 0, 12, 1, 1, 2, 10, 1, 0, 0, 0, 2, 0, 4, 1, 1];

    fn upstream_stats() -> Stats {
        let mut s = Stats::new(0, 15);
        for (i, &count) in K_TEST_DATA.iter().enumerate() {
            s.add(i as i32, count);
        }
        s
    }

    /// `TEST_F(STATSTest, BasicStats)` — total, mode and a single pile.
    #[test]
    fn upstream_basic_stats() {
        let stats = upstream_stats();
        assert_eq!(37, stats.get_total());
        assert_eq!(2, stats.mode());
        assert_eq!(12, stats.pile_count(2));
    }

    /// `TEST_F(STATSTest, InitStats)` — a fresh histogram over the default
    /// range reports nothing.
    #[test]
    fn upstream_init_stats() {
        let stats = Stats::new(0, 15);
        assert_eq!(0, stats.get_total());
        assert_eq!(0, stats.mode());
        assert_eq!(0, stats.pile_count(2));
    }

    /// `TEST_F(STATSTest, TopNModes)` — each "mode" is a whole peak: the mean
    /// is the count-weighted mean of the buckets it absorbed and the count is
    /// their total. This is the case that caught the port reporting raw
    /// buckets instead of aggregated peaks.
    #[test]
    fn upstream_top_n_modes() {
        let stats = upstream_stats();
        let modes = stats.top_n_modes(3);
        assert_eq!(3, modes.len());
        // Mode 0 is 12 1 1 = 14 total with a mean of 2 3/14.
        assert!(
            (modes[0].0 - (2.0 + 3.0 / 14.0)).abs() < 1e-6,
            "{:?}",
            modes[0]
        );
        assert_eq!(14, modes[0].1);
        // Mode 1 is 2 10 1 = 13 total with a mean of 5 12/13.
        assert!(
            (modes[1].0 - (5.0 + 12.0 / 13.0)).abs() < 1e-6,
            "{:?}",
            modes[1]
        );
        assert_eq!(13, modes[1].1);
        // Mode 2 is 4 1 1 = 6 total with a mean of 13.5.
        assert!((modes[2].0 - 13.5).abs() < 1e-6, "{:?}", modes[2]);
        assert_eq!(6, modes[2].1);
    }

    /// `TopNModes` reports at most `max_modes` peaks, largest count first, and
    /// a non-positive request yields none.
    #[test]
    fn top_n_modes_respects_the_limit() {
        let stats = upstream_stats();
        assert_eq!(1, stats.top_n_modes(1).len());
        assert_eq!(14, stats.top_n_modes(1)[0].1);
        assert!(stats.top_n_modes(0).is_empty());
    }

    /// A peak's buckets are claimed, so a broad hump is not reported again as
    /// a separate mode.
    #[test]
    fn top_n_modes_absorbs_the_whole_peak() {
        let mut s = Stats::new(0, 10);
        for (value, count) in [(4, 2), (5, 5), (6, 3)] {
            s.add(value, count);
        }
        let modes = s.top_n_modes(3);
        assert_eq!(1, modes.len(), "one hump, one peak: {modes:?}");
        assert_eq!(10, modes[0].1);
        // (4*2 + 5*5 + 6*3) / 10 = 51 / 10.
        assert!((modes[0].0 - 5.1).abs() < 1e-6, "{:?}", modes[0]);
    }
}
