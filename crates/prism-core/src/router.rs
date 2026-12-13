// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Beam Router: decides, for every beam, where it runs or whether it runs.

use crate::beam::{Beam, CACHED, Kind, OFFSCREEN, Priority, Route};
use crate::cost::CostModel;
use crate::pool::{Event, NO_LANE, Pool, Ranges, Task};
use crate::topology::{Core, CoreClass, Topology};
use std::ops::Range;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Instant;

/// How many trace events wait for a reader before new ones are dropped.
const TRACE_CAPACITY: usize = 1 << 16;

/// The sizes the router aims for. Calibrate (Stage 2) will tune these.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    /// The cost one beam should have. Bigger jobs are split to this size.
    pub beam_ns: f64,
    /// Jobs cheaper than this are merged: a core would spend longer
    /// picking them up than running them.
    pub merge_below_ns: f64,
    /// GPU-capable jobs with at least this many items go to the GPU lane.
    pub gpu_min_items: u32,
    /// The most beams one job is split into.
    pub max_split: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            beam_ns: 200_000.0,
            merge_below_ns: 20_000.0,
            gpu_min_items: 4096,
            max_split: 1024,
        }
    }
}

/// What the rules can look at besides the beam itself.
struct Ask<'a> {
    cost_ns: f64,
    gpu: bool,
    policy: &'a Policy,
}

/// A route and the test a beam must pass to take it.
type Rule = (Route, fn(&Beam, &Ask) -> bool);

/// The router's questions, asked in order, cheapest first. The first rule
/// that holds picks the route; a beam that matches none runs on a CPU core.
const RULES: [Rule; 4] = [
    (Route::Skip, |b, _| b.len == 0 || b.has(CACHED)),
    (Route::Delay, |b, _| b.has(OFFSCREEN)),
    (Route::Merge, |_, a| a.cost_ns < a.policy.merge_below_ns),
    (Route::Gpu, |b, a| a.gpu && b.len >= a.policy.gpu_min_items),
];

/// Tiny beams of one kind waiting to be run together.
struct Merging {
    ranges: Vec<Range<u32>>,
    cost_ns: f64,
    priority: Priority,
}

/// Splits, merges, delays, skips and runs beams across every core.
pub struct Router {
    kinds: Vec<Kind>,
    policy: Policy,
    cost: Arc<CostModel>,
    pool: Pool,
    trace: SyncSender<Event>,
    events: Option<Receiver<Event>>,
    merging: Vec<Merging>,
    delayed: Vec<Beam>,
    routes: [u64; 5],
    next_job: u32,
    /// How many CPU lanes share split work.
    cpu_lanes: u32,
}

impl Router {
    /// A router for these kinds of work on this computer's cores.
    pub fn new(kinds: Vec<Kind>) -> Self {
        Self::with(kinds, Policy::default(), &Topology::detect())
    }

    pub fn with(kinds: Vec<Kind>, policy: Policy, topology: &Topology) -> Self {
        // A zero split limit means keep the job whole, never divide by zero.
        let policy = Policy {
            max_split: policy.max_split.max(1),
            ..policy
        };
        let cost = Arc::new(CostModel::new(kinds.iter().map(|k| k.guess_ns)));
        let (trace, events) = sync_channel(TRACE_CAPACITY);
        let empty = || Merging {
            ranges: Vec::new(),
            cost_ns: 0.0,
            priority: Priority::Junk,
        };
        let pool = Pool::new(topology, cost.clone(), trace.clone());
        let cpu_lanes = pool.cores().iter().filter(|c| c.class != CoreClass::Gpu);
        Self {
            cpu_lanes: cpu_lanes.count() as u32,
            merging: kinds.iter().map(|_| empty()).collect(),
            pool,
            kinds,
            policy,
            cost,
            trace,
            events: Some(events),
            delayed: Vec::new(),
            routes: [0; 5],
            next_job: 0,
        }
    }

    /// Picks a route for a beam without running it.
    pub fn decide(&self, beam: &Beam) -> Route {
        let ask = Ask {
            cost_ns: self.cost.predict(beam.kind, beam.len),
            gpu: self.kinds[beam.kind as usize].gpu,
            policy: &self.policy,
        };
        RULES
            .iter()
            .find(|(_, holds)| holds(beam, &ask))
            .map_or(Route::Cpu, |&(route, _)| route)
    }

    /// Routes a beam and, if it should run, queues it.
    pub fn submit(&mut self, beam: Beam) -> Route {
        let route = self.decide(&beam);
        self.routes[route as usize] += 1;
        match route {
            Route::Skip => self.note(&beam, route),
            Route::Delay => {
                self.delayed.push(beam);
                self.note(&beam, route);
            }
            Route::Merge => self.merge(beam),
            Route::Cpu | Route::Gpu => self.split(beam, route),
        }
        route
    }

    /// Discard offscreen work on navigation. Already dispatched work is unaffected.
    pub fn discard_delayed(&mut self) -> usize {
        let count = self.delayed.len();
        self.delayed = Vec::new();
        count
    }

    /// Runs the delayed beams now, for example once the page scrolls near them.
    pub fn release_delayed(&mut self) -> usize {
        let delayed = std::mem::take(&mut self.delayed);
        for beam in &delayed {
            self.submit(Beam {
                flags: beam.flags & !OFFSCREEN,
                ..*beam
            });
        }
        delayed.len()
    }

    /// Queues every partly filled merge, so no tiny beam waits forever.
    pub fn flush(&mut self) {
        for kind in 0..self.kinds.len() {
            self.flush_merge(kind);
        }
    }

    /// Flushes, then blocks until every queued beam has run.
    pub fn wait(&mut self) {
        self.flush();
        self.pool.wait();
    }

    /// Cumulative handler panics, including individual merged ranges.
    pub fn failed_ranges(&self) -> usize {
        self.pool.failures()
    }

    /// How many beams took each route so far, indexed by `Route as usize`.
    pub fn route_counts(&self) -> [u64; 5] {
        self.routes
    }

    /// The lanes beams run on: one per core, then the GPU lane.
    pub fn lanes(&self) -> &[Core] {
        self.pool.cores()
    }

    pub fn kinds(&self) -> &[Kind] {
        &self.kinds
    }

    pub fn cost_model(&self) -> Arc<CostModel> {
        self.cost.clone()
    }

    /// When the router was made: event times count from here.
    pub fn epoch(&self) -> Instant {
        self.pool.epoch()
    }

    /// The stream of [`Event`]s, one per beam. Can be taken once.
    pub fn take_events(&mut self) -> Option<Receiver<Event>> {
        self.events.take()
    }

    fn job(&mut self) -> u32 {
        self.next_job = self.next_job.wrapping_add(1);
        self.next_job
    }

    /// Records a beam that did not run, so the visualizer can show it.
    fn note(&mut self, beam: &Beam, route: Route) {
        let (job, kind, priority, items, parts) =
            (self.job(), beam.kind, beam.priority, beam.len, 1);
        let start_ns = self.pool.now_ns();
        let event = Event {
            job,
            kind,
            priority,
            route,
            lane: NO_LANE,
            stolen: false,
            parts,
            items,
            start_ns,
            dur_ns: 0,
        };
        let _ = self.trace.try_send(event);
    }

    /// Cuts a job into beams of about `beam_ns` each and queues them.
    ///
    /// A small job still gets one beam per lane while each beam stays above
    /// `merge_below_ns`, so a short burst uses every core. With fewer than
    /// two beams per lane, and at least one each, the count is rounded up to a multiple of the lanes,
    /// so no lane is left running the last beam alone.
    fn split(&mut self, beam: Beam, route: Route) {
        let cost = self.cost.predict(beam.kind, beam.len);
        let lanes = if route == Route::Gpu {
            1
        } else {
            self.cpu_lanes
        };
        let by_size = (cost / self.policy.beam_ns).ceil() as u32;
        let by_lanes = lanes.min((cost / self.policy.merge_below_ns) as u32);
        let mut wanted = by_size.max(by_lanes);
        if (lanes..2 * lanes).contains(&wanted) {
            wanted = wanted.next_multiple_of(lanes);
        }
        let size = beam
            .len
            .div_ceil(wanted.clamp(1, self.policy.max_split.min(beam.len)));
        let parts = beam.len.div_ceil(size);
        let (job, run) = (self.job(), self.kinds[beam.kind as usize].run.clone());
        let end = beam.start + beam.len;
        let tasks = (0..parts).map(|i| {
            let start = beam.start + i * size;
            let range = start..end.min(start.saturating_add(size));
            Task {
                job,
                kind: beam.kind,
                priority: beam.priority,
                route,
                parts: parts.min(u32::from(u16::MAX)) as u16,
                ranges: Ranges::Single(range),
                run: run.clone(),
            }
        });
        self.pool.push(tasks);
    }

    fn merge(&mut self, beam: Beam) {
        // Never promote background ranges by mixing them into urgent batches.
        let index = beam.kind as usize;
        let pending = &self.merging[index];
        if !pending.ranges.is_empty() && pending.priority != beam.priority {
            self.flush_merge(index);
        }
        let m = &mut self.merging[index];
        m.ranges.push(beam.items());
        m.cost_ns += self.cost.predict(beam.kind, beam.len);
        m.priority = beam.priority;
        // A zero or tiny cost estimate must not grow a batch without limit.
        let full = m.ranges.len() >= self.policy.max_split as usize;
        if m.cost_ns >= self.policy.beam_ns || full {
            self.flush_merge(beam.kind as usize);
        }
    }

    fn flush_merge(&mut self, kind: usize) {
        let m = &mut self.merging[kind];
        if m.ranges.is_empty() {
            return;
        }
        let ranges = std::mem::take(&mut m.ranges);
        let priority = std::mem::replace(&mut m.priority, Priority::Junk);
        m.cost_ns = 0.0;
        let parts = ranges.len().min(usize::from(u16::MAX)) as u16;
        let (job, run) = (self.job(), self.kinds[kind].run.clone());
        self.pool.push([Task {
            job,
            kind: kind as u16,
            priority,
            route: Route::Merge,
            parts,
            ranges: Ranges::Batch(ranges),
            run,
        }]);
    }
}
