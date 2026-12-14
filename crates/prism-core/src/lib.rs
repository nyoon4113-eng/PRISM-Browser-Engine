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
//! queues. A [`CostModel`] learns how long each kind of beam really takes,
//! and Calibrate ([`search`]) tunes the router's [`Policy`] to the computer.

mod beam;
mod calibrate;
mod cost;
mod hash;
mod mode;
mod platform;
mod pool;
mod router;
mod settings;
mod topology;

pub use beam::{Beam, CACHED, Handler, Kind, OFFSCREEN, Priority, Route};
pub use calibrate::{MIN_GAIN, Outcome, search};
pub use cost::CostModel;
pub use hash::{Fx, Map, Set};
pub use mode::{Fit, Mode};
pub use platform::{Power, power};
pub use pool::{Event, NO_LANE};
pub use router::{Policy, Router, balanced_groups};
pub use settings::{FIELDS, Field, Timings};
pub use topology::{Core, CoreClass, Topology};
