// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM engine core: the Beam Router.
//!
//! Every unit of work in PRISM is a [`Beam`]. The [`Router`] asks five
//! questions about each one, cheapest first: can it be skipped, can it
//! wait, is it too small to run alone, should the GPU run it, or does a
//! CPU core run it? Work that runs is split into beams of a steady size
//! and spread over every core by a work-stealing pool with four priority
//! queues. A [`CostModel`] learns how long each kind of beam really takes.

mod beam;
mod cost;
mod hash;
mod platform;
mod pool;
mod router;
mod topology;

pub use beam::{Beam, CACHED, Handler, Kind, OFFSCREEN, Priority, Route};
pub use cost::CostModel;
pub use hash::{Fx, Map, Set};
pub use pool::{Event, NO_LANE};
pub use router::{Policy, Router, balanced_groups};
pub use topology::{Core, CoreClass, Topology};

/// Temporary: prints how long each phase took when PRISM_PHASES is set.
pub fn phase(what: &str, since: std::time::Instant) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("PRISM_PHASES").is_some()) {
        eprintln!("phase {what} {:.0} us", since.elapsed().as_secs_f64() * 1e6);
    }
}
