// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Calibrate's search: tries router settings one at a time and keeps only
//! real gains.
//!
//! The caller times a fixed workload under a [`Policy`]; the search halves
//! and doubles each tunable field in turn, moves to any setting that is
//! clearly faster, and repeats until nothing helps. At the end the start
//! and the best are timed again, side by side, and the best is kept only
//! if it still wins. If `keep_going` says no (someone touched the mouse,
//! or the laptop was unplugged), the search stops and keeps the start.

use crate::router::Policy;
use crate::settings::FIELDS;

/// A setting must be at least this much faster (5%) to count as a gain,
/// so timing noise is never taken for one.
pub const MIN_GAIN: f64 = 0.05;

/// The most passes over the fields.
const ROUNDS: usize = 3;

/// What a search found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outcome {
    /// The settings to use: the best found, or the start if nothing won.
    pub policy: Policy,
    /// The workload's time under the start and under `policy`, from the
    /// final side-by-side timing.
    pub before: f64,
    pub after: f64,
    /// Whether `policy` differs from the start.
    pub changed: bool,
    /// Whether `keep_going` cut the search short.
    pub stopped: bool,
    /// How many settings were timed.
    pub tried: usize,
}

/// Searches from `start`. `time` gives the workload's time under a policy
/// (any unit, lower is better).
pub fn search(
    start: Policy,
    time: &mut dyn FnMut(&Policy) -> f64,
    keep_going: &mut dyn FnMut() -> bool,
) -> Outcome {
    let mut best = start;
    let mut best_time = time(&start);
    let mut tried = 1;
    let mut stopped = false;
    'rounds: for _ in 0..ROUNDS {
        let mut moved = false;
        for field in FIELDS.iter().filter(|f| f.tune.is_some()) {
            let (low, high) = field.tune.expect("filtered to tunable fields");
            for factor in [0.5, 2.0] {
                let value = ((field.get)(&best) * factor).clamp(low, high);
                let mut candidate = best;
                (field.set)(&mut candidate, value);
                if candidate == best {
                    continue;
                }
                if !keep_going() {
                    stopped = true;
                    break 'rounds;
                }
                let t = time(&candidate);
                tried += 1;
                if t < best_time * (1.0 - MIN_GAIN) {
                    (best, best_time, moved) = (candidate, t, true);
                    break;
                }
            }
        }
        if !moved {
            break;
        }
    }
    if stopped || best == start {
        return Outcome {
            policy: start,
            before: best_time,
            after: best_time,
            changed: false,
            stopped,
            tried,
        };
    }
    let (before, after) = (time(&start), time(&best));
    let wins = after < before * (1.0 - MIN_GAIN);
    Outcome {
        policy: if wins { best } else { start },
        before,
        after: if wins { after } else { before },
        changed: wins,
        stopped: false,
        tried: tried + 2,
    }
}

#[cfg(test)]
mod tests {
    use super::search;
    use crate::Policy;

    /// A made-up workload that is fastest with 50,000 ns beams and two
    /// groups per lane, and does not care about anything else.
    fn workload(p: &Policy) -> f64 {
        let beam = (p.beam_ns / 50_000.0).log2().abs();
        let groups = (f64::from(p.groups_per_lane) / 2.0).log2().abs();
        100.0 * (1.0 + beam + groups)
    }

    #[test]
    fn finds_faster_settings() {
        let out = search(Policy::default(), &mut workload, &mut || true);
        assert!(out.changed);
        assert_eq!(out.policy.beam_ns, 50_000.0);
        assert_eq!(out.policy.groups_per_lane, 2);
        assert_eq!(out.policy.subtree_share, Policy::default().subtree_share);
        assert!(out.after < out.before);
    }

    #[test]
    fn keeps_the_start_when_nothing_is_faster() {
        let out = search(Policy::default(), &mut |_| 10.0, &mut || true);
        assert!(!out.changed);
        assert_eq!(out.policy, Policy::default());
    }

    #[test]
    fn a_gain_that_does_not_hold_up_is_rolled_back() {
        // Faster while searching, the same when timed again at the end.
        let mut calls = 0;
        let mut flaky = |p: &Policy| {
            calls += 1;
            if calls > 1 && calls < 10 && *p != Policy::default() {
                50.0
            } else {
                100.0
            }
        };
        let out = search(Policy::default(), &mut flaky, &mut || true);
        assert!(!out.changed);
        assert_eq!(out.policy, Policy::default());
    }

    #[test]
    fn stops_and_keeps_the_start_when_told_to() {
        let mut checks = 0;
        let out = search(Policy::default(), &mut workload, &mut || {
            checks += 1;
            checks < 2
        });
        assert!(out.stopped && !out.changed);
        assert_eq!(out.policy, Policy::default());
    }
}
