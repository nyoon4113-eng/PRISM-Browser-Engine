// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cost model: how long one item of each kind takes, learned from runs.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// How far each measurement moves the estimate (1/8 of the way).
const LEARN_RATE: f64 = 0.125;

/// One estimate per kind, in nanoseconds per item.
///
/// Each kind starts at its guess. Every measured run pulls the estimate
/// part of the way towards what really happened, so routing improves
/// with use. Workers update it without locks; a lost update between two
/// workers only delays learning by one sample.
pub struct CostModel {
    ns_per_item: Vec<AtomicU64>,
}

impl CostModel {
    pub fn new(guesses: impl IntoIterator<Item = f64>) -> Self {
        let ns_per_item = guesses
            .into_iter()
            .map(|g| AtomicU64::new(g.to_bits()))
            .collect();
        Self { ns_per_item }
    }

    /// Estimated nanoseconds for one item of `kind`.
    pub fn per_item(&self, kind: u16) -> f64 {
        f64::from_bits(self.ns_per_item[kind as usize].load(Relaxed))
    }

    /// Estimated nanoseconds for `items` items of `kind`.
    pub fn predict(&self, kind: u16, items: u32) -> f64 {
        self.per_item(kind) * f64::from(items)
    }

    /// Records that `items` items of `kind` took `ns` nanoseconds.
    pub fn learn(&self, kind: u16, items: u32, ns: u64) {
        if items == 0 {
            return;
        }
        let old = self.per_item(kind);
        let seen = ns as f64 / f64::from(items);
        let new = old + (seen - old) * LEARN_RATE;
        self.ns_per_item[kind as usize].store(new.to_bits(), Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::CostModel;

    #[test]
    fn starts_at_the_guess() {
        let cost = CostModel::new([10.0, 2.5]);
        assert_eq!(cost.per_item(1), 2.5);
        assert_eq!(cost.predict(0, 4), 40.0);
    }

    #[test]
    fn learns_measured_run_times() {
        let cost = CostModel::new([1000.0]);
        for _ in 0..200 {
            cost.learn(0, 100, 10_000); // really 100 ns per item
        }
        assert!((cost.per_item(0) - 100.0).abs() < 1.0);
    }

    #[test]
    fn ignores_empty_runs() {
        let cost = CostModel::new([7.0]);
        cost.learn(0, 0, 1_000_000);
        assert_eq!(cost.per_item(0), 7.0);
    }
}
