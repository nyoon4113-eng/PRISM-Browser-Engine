// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The spectrum of ways a job can run, and how the router learns which is
//! fastest for each kind of job.
//!
//! A job runs in one of four [`Mode`]s: on the calling thread, on the
//! calling thread with SIMD (one instruction on several values at once),
//! as beams across every core, or as beams that each use SIMD. Beams pay
//! a fixed cost to wake the cores and wait for them, so they only win on
//! big jobs; SIMD needs the job's data packed in columns, so only some
//! kinds of job have a SIMD form. Which mode wins depends on the job's
//! size and on the computer, so the router does not decide ahead of time:
//! it times every job it runs and fits a straight line, time = fixed +
//! per item × items, for each kind and mode ([`Fit`]).

/// How a job runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    /// On the calling thread, one item at a time.
    #[default]
    One = 0,
    /// On the calling thread, with the kind's SIMD form.
    Simd = 1,
    /// Split into beams across every core.
    Beams = 2,
    /// Split into beams, each running the SIMD form.
    SimdBeams = 3,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Self::One, Self::Simd, Self::Beams, Self::SimdBeams];

    pub fn name(self) -> &'static str {
        ["one", "simd", "beams", "simd+beams"][self as usize]
    }

    /// Whether it runs the kind's SIMD form.
    pub fn simd(self) -> bool {
        matches!(self, Self::Simd | Self::SimdBeams)
    }

    /// Whether it runs across the cores.
    pub fn beams(self) -> bool {
        matches!(self, Self::Beams | Self::SimdBeams)
    }

    /// The same mode without SIMD, for kinds that have no SIMD form.
    pub fn plain(self) -> Mode {
        if self.beams() { Self::Beams } else { Self::One }
    }
}

/// How much each new timing counts against the ones before it: older
/// timings fade, so the fit follows the computer as it changes (a laptop
/// unplugged, another program busy).
const KEEP: f64 = 0.9;

/// How many timings a mode needs before its fit is trusted. The first
/// timing is often a warm-up (cold caches, threads starting), so the
/// second replaces it.
const TRUSTED: u32 = 2;

/// A straight line through a kind's timings in one mode, time = `fixed` +
/// `per_item` × items, with older timings fading.
///
/// It is fitted as time per item = `per_item` + `fixed` / items, so every
/// job counts the same whatever its size. A plain fit of time against
/// items would follow the big jobs and could miss a fixed cost that small
/// jobs pay, such as waking the cores, which is just what tells a small
/// job to stay on one thread.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Fit {
    /// The faded sums of 1, u, z, u² and uz, where u is 1 / items and z
    /// the time per item.
    n: f64,
    u: f64,
    z: f64,
    uu: f64,
    uz: f64,
    /// How many timings it has had, up to [`TRUSTED`].
    seen: u32,
}

impl Fit {
    /// Adds a timing: `items` items took `ns` nanoseconds.
    pub fn add(&mut self, items: f64, ns: f64) {
        if self.seen == 1 {
            *self = Fit {
                seen: 1,
                ..Fit::default()
            };
        }
        self.seen = (self.seen + 1).min(TRUSTED);
        let u = 1.0 / items.max(1.0);
        let z = ns * u;
        let fade = |s: &mut f64, v: f64| *s = *s * KEEP + v;
        fade(&mut self.n, 1.0);
        fade(&mut self.u, u);
        fade(&mut self.z, z);
        fade(&mut self.uu, u * u);
        fade(&mut self.uz, u * z);
    }

    /// The faded sums, for saving.
    pub fn sums(&self) -> [f64; 5] {
        [self.n, self.u, self.z, self.uu, self.uz]
    }

    /// A fit from saved sums; only trusted fits are saved, so it is
    /// trusted.
    pub fn from_sums([n, u, z, uu, uz]: [f64; 5]) -> Fit {
        Fit {
            n,
            u,
            z,
            uu,
            uz,
            seen: TRUSTED,
        }
    }

    /// Whether it has any timing yet.
    pub fn known(&self) -> bool {
        self.n > 0.0
    }

    /// How many timings it has had, counted up to [`TRUSTED`].
    pub fn seen(&self) -> u32 {
        self.seen
    }

    /// Whether it has had enough timings to go by (see [`TRUSTED`]).
    pub fn trusted(&self) -> bool {
        self.seen >= TRUSTED
    }

    /// The line's fixed cost and cost per item. While the timings were all
    /// of about one size, the fixed cost cannot be told apart from the
    /// rest, so `prior` is taken for it (no more than the average time).
    pub fn line(&self, prior: f64) -> Option<(f64, f64)> {
        if !self.known() {
            return None;
        }
        let (mu, mz) = (self.u / self.n, self.z / self.n);
        let var = self.uu / self.n - mu * mu;
        let cov = self.uz / self.n - mu * mz;
        // Sizes spread by at least a tenth of their average.
        if var > (0.1 * mu).powi(2) {
            let fixed = cov / var;
            let per_item = mz - fixed * mu;
            return Some(if fixed < 0.0 {
                (0.0, mz)
            } else if per_item < 0.0 {
                // All fixed cost: the line through zero in u.
                (self.uz / self.uu, 0.0)
            } else {
                (fixed, per_item)
            });
        }
        let fixed = prior.min(mz / mu);
        Some((fixed, (mz - fixed * mu).max(0.0)))
    }

    /// The time it predicts for `items` items.
    pub fn predict(&self, items: f64, prior: f64) -> Option<f64> {
        self.line(prior)
            .map(|(fixed, per_item)| fixed + per_item * items)
    }
}

#[cfg(test)]
mod tests {
    use super::{Fit, Mode};

    #[test]
    fn finds_the_fixed_cost_once_sizes_differ() {
        let mut fit = Fit::default();
        for items in [10.0, 100.0, 1000.0, 50.0, 500.0] {
            fit.add(items, 20_000.0 + 3.0 * items);
        }
        let (fixed, per_item) = fit.line(0.0).unwrap();
        assert!((fixed - 20_000.0).abs() < 1.0, "{fixed}");
        assert!((per_item - 3.0).abs() < 0.01, "{per_item}");
    }

    #[test]
    fn one_size_takes_the_prior_for_the_fixed_cost() {
        let mut fit = Fit::default();
        fit.add(100.0, 10_000.0);
        fit.add(100.0, 10_000.0);
        let near = |a: Option<(f64, f64)>, b: (f64, f64)| {
            let (a, b) = (a.unwrap(), b);
            (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
        };
        assert!(near(fit.line(4_000.0), (4_000.0, 60.0)));
        // A prior bigger than the whole time is capped by it.
        assert!(near(fit.line(50_000.0), (10_000.0, 0.0)));
        assert_eq!(Fit::default().predict(5.0, 0.0), None);
    }

    #[test]
    fn small_jobs_show_the_fixed_cost_big_jobs_hide() {
        // Waking the cores costs 20 µs; big jobs also run a little faster
        // per item, which a plain fit of time against items would take
        // for a smaller fixed cost.
        let mut fit = Fit::default();
        for items in [5.0, 20.0, 80.0] {
            fit.add(items, 20_000.0 + 50.0 * items);
        }
        for items in [2_000.0, 4_000.0] {
            fit.add(items, 20_000.0 + 40.0 * items);
        }
        let small = fit.predict(10.0, 0.0).unwrap();
        assert!(small > 15_000.0, "{small}");
    }

    #[test]
    fn a_slow_first_timing_is_a_warm_up() {
        let mut fit = Fit::default();
        fit.add(1.0, 3_000_000.0);
        assert!(fit.known() && !fit.trusted());
        fit.add(1.0, 2_000.0);
        assert!(fit.trusted());
        assert_eq!(fit.predict(1.0, 0.0), Some(2_000.0));
    }

    #[test]
    fn newer_timings_count_more() {
        let mut fit = Fit::default();
        for _ in 0..20 {
            fit.add(100.0, 10_000.0);
        }
        for _ in 0..20 {
            fit.add(100.0, 5_000.0);
        }
        let now = fit.predict(100.0, 0.0).unwrap();
        assert!(now < 6_000.0, "{now}");
    }

    #[test]
    fn modes_without_simd() {
        assert_eq!(Mode::SimdBeams.plain(), Mode::Beams);
        assert_eq!(Mode::Simd.plain(), Mode::One);
        assert!(Mode::SimdBeams.simd() && Mode::SimdBeams.beams());
    }
}
