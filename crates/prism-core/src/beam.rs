// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A beam is one small unit of work, plus the labels the router reads.

use std::ops::Range;
use std::sync::Arc;

/// How urgent a beam is. The four queues, most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Priority {
    /// Visible on screen right now.
    Now = 0,
    /// About to become visible.
    Soon = 1,
    /// Not visible: decoding, prefetching, bookkeeping.
    Background = 2,
    /// Ads, trackers and other work nobody waits for.
    Junk = 3,
}

impl Priority {
    pub const ALL: [Priority; 4] = [Self::Now, Self::Soon, Self::Background, Self::Junk];

    pub fn name(self) -> &'static str {
        ["now", "soon", "background", "junk"][self as usize]
    }
}

/// Where a beam of work can be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Route {
    /// Not needed: its result is already known, or it has no items.
    Skip = 0,
    /// Not needed yet: held until [`crate::Router::release_delayed`].
    Delay = 1,
    /// Too small to be worth a core: combined with other tiny beams.
    Merge = 2,
    /// Run on a CPU core.
    Cpu = 3,
    /// Run on the GPU lane (a stub in Stage 1: it runs the CPU code).
    Gpu = 4,
}

impl Route {
    pub const ALL: [Route; 5] = [Self::Skip, Self::Delay, Self::Merge, Self::Cpu, Self::Gpu];

    pub fn name(self) -> &'static str {
        ["skip", "delay", "merge", "cpu", "gpu"][self as usize]
    }
}

/// The result of this beam is already known (for example from a past visit).
pub const CACHED: u8 = 1;
/// The beam's output is far off screen, so it can wait.
pub const OFFSCREEN: u8 = 2;

/// One job: `len` items of one kind, starting at item `start`.
/// The router may split a big beam into many, or merge tiny ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beam {
    pub kind: u16,
    pub priority: Priority,
    /// Bit set of [`CACHED`] and [`OFFSCREEN`].
    pub flags: u8,
    pub start: u32,
    pub len: u32,
}

impl Beam {
    pub fn new(kind: u16, priority: Priority, items: Range<u32>) -> Self {
        let len = items.end.saturating_sub(items.start);
        Self {
            kind,
            priority,
            flags: 0,
            start: items.start,
            len,
        }
    }

    pub fn with(mut self, flag: u8) -> Self {
        self.flags |= flag;
        self
    }

    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    pub fn items(&self) -> Range<u32> {
        self.start..self.start + self.len
    }
}

/// The code that does a kind of work, called with a range of item numbers.
pub type Handler = Arc<dyn Fn(Range<u32>) + Send + Sync>;

/// One kind of beam (style, layout, paint...). Its index is its beam `kind`.
pub struct Kind {
    pub name: &'static str,
    /// First guess of the cost of one item, before any run is measured.
    pub guess_ns: f64,
    /// Whether this work can run on the GPU.
    pub gpu: bool,
    pub run: Handler,
    /// The same work written for SIMD over data packed in columns, if
    /// the kind has such a form; see [`crate::Mode`].
    pub simd: Option<Handler>,
}
