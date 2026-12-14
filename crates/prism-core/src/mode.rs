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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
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

/// A straight line through a kind's timings in one mode, fitted by least
/// squares with older timings fading: time = `fixed` + `per_item` × items.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Fit {
    /// The faded sums of 1, x, y, x² and xy, x being items and y time.
    n: f64,
    x: f64,
    y: f64,
    xx: f64,
    xy: f64,
}

impl Fit {
    /// Adds a timing: `items` items took `ns` nanoseconds.
    pub fn add(&mut self, items: f64, ns: f64) {
        let fade = |s: &mut f64, v: f64| *s = *s * KEEP + v;
        fade(&mut self.n, 1.0);
        fade(&mut self.x, items);
        fade(&mut self.y, ns);
        fade(&mut self.xx, items * items);
        fade(&mut self.xy, items * ns);
    }

    /// Whether it has any timing yet.
    pub fn known(&self) -> bool {
        self.n > 0.0
    }

    /// The line's fixed cost and cost per item. While the timings were all
    /// of about one size, the fixed cost cannot be told apart from the
    /// rest, so `prior` is taken for it (no more than the average time).
    pub fn line(&self, prior: f64) -> Option<(f64, f64)> {
        if !self.known() {
            return None;
        }
        let (mx, my) = (self.x / self.n, self.y / self.n);
        let var = self.xx / self.n - mx * mx;
        let cov = self.xy / self.n - mx * my;
        // Sizes spread by at least a tenth of their average.
        if var > (0.1 * mx).powi(2) && cov > 0.0 {
            let per_item = cov / var;
            let fixed = my - per_item * mx;
            if fixed >= 0.0 {
                return Some((fixed, per_item));
            }
            // A line through zero fits these best.
            return Some((0.0, self.xy / self.xx));
        }
        let fixed = prior.min(my);
        Some((fixed, if mx > 0.0 { (my - fixed) / mx } else { 0.0 }))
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
        assert_eq!(fit.line(4_000.0), Some((4_000.0, 60.0)));
        // A prior bigger than the whole time is capped by it.
        assert_eq!(fit.line(50_000.0), Some((10_000.0, 0.0)));
        assert_eq!(Fit::default().predict(5.0, 0.0), None);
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
