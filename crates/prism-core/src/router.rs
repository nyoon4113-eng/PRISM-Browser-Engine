// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Beam Router: decides, for every beam, where it runs or whether it runs.

use crate::beam::{Beam, CACHED, Handler, Kind, OFFSCREEN, Priority, Route};
use crate::cost::CostModel;
use crate::mode::{Fit, Mode};
use crate::pool::{Event, NO_LANE, Pool, Ranges, Task};
use crate::settings::Timings;
use crate::topology::{Core, CoreClass, Topology};
use std::ops::Range;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Instant;

/// How many trace events wait for a reader before new ones are dropped.
const TRACE_CAPACITY: usize = 1 << 16;

/// The sizes the router aims for. Calibrate tunes them for each computer
/// and keeps them in a small file; see [`Policy::saved`].
#[derive(Debug, Clone, Copy, PartialEq)]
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
    /// Stages that hand out whole subtrees (style, layout) cut the tree
    /// into pieces of at most 1/`subtree_share` of a lane's part of it.
    pub subtree_share: u32,
    /// They hand those pieces out in about this many groups per lane, so
    /// a lane that finishes early takes another group.
    pub groups_per_lane: u32,
    /// What it costs to wake the cores for a job and wait for them all,
    /// before any work: the router's guess at the fixed part of running a
    /// job as beams, until its timings show the real one.
    pub fork_ns: f64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            beam_ns: 200_000.0,
            merge_below_ns: 20_000.0,
            gpu_min_items: 4096,
            max_split: 1024,
            subtree_share: 8,
            groups_per_lane: 4,
            fork_ns: 20_000.0,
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

/// How much faster the SIMD form of a job is guessed to be before it has
/// been timed: hopeful, so it gets tried.
const SIMD_GUESS: f64 = 0.5;

/// Every this many jobs of a kind, the second-fastest mode runs instead
/// of the fastest if it was predicted to be close (within
/// [`RECHECK_WITHIN`] times), so a stale timing cannot lock a mode in.
const RECHECK: u32 = 32;
const RECHECK_WITHIN: f64 = 1.5;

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
    /// Each kind's timings in each mode, by `Mode as usize`.
    fits: Vec<[Fit; 4]>,
    /// How many jobs of each kind ran, and in each mode.
    jobs: Vec<u32>,
    modes: [u64; 4],
    force: Option<Mode>,
    next_job: u32,
    /// How many CPU lanes share split work.
    cpu_lanes: u32,
}

impl Router {
    /// A router for these kinds of work on this computer's cores, with
    /// the settings Calibrate saved for it, if any.
    pub fn new(kinds: Vec<Kind>) -> Self {
        Self::with(kinds, Policy::saved(), &Topology::detect())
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
            fits: vec![[Fit::default(); 4]; kinds.len()],
            jobs: vec![0; kinds.len()],
            pool,
            kinds,
            policy,
            cost,
            trace,
            events: Some(events),
            delayed: Vec::new(),
            routes: [0; 5],
            modes: [0; 4],
            force: None,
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
            Route::Cpu | Route::Gpu => {
                let run = self.kinds[beam.kind as usize].run.clone();
                self.split(beam, route, run);
            }
        }
        route
    }

    /// What the router predicts each mode would take for a job: `beam`
    /// holds its items and `weight` how much work they are, in any unit
    /// that grows with the work (elements, boxes); jobs of one kind must
    /// use the same unit. Modes the job cannot run in are left out:
    /// SIMD without the kind's SIMD form, beams with one core.
    pub fn predict(&self, beam: &Beam, weight: u32) -> Vec<(Mode, f64)> {
        let k = beam.kind as usize;
        let w = f64::from(weight);
        let fits = &self.fits[k];
        let prior = |m: Mode| if m.beams() { self.policy.fork_ns } else { 0.0 };
        let timed = |m: Mode| fits[m as usize].predict(w, prior(m));
        // Until a mode has been timed, it is guessed from the others: one
        // thread from the cost of the job's items, SIMD as faster than
        // that, beams as that shared by the lanes, plus waking them.
        let one = timed(Mode::One).unwrap_or_else(|| self.cost.predict(beam.kind, beam.len));
        let simd = timed(Mode::Simd).unwrap_or(one * SIMD_GUESS);
        let lanes = f64::from(self.cpu_lanes);
        let guess = |m: Mode| match m {
            Mode::One => one,
            Mode::Simd => simd,
            Mode::Beams => self.policy.fork_ns + one / lanes,
            Mode::SimdBeams => self.policy.fork_ns + simd / lanes,
        };
        let has_simd = self.kinds[k].simd.is_some();
        Mode::ALL
            .into_iter()
            .filter(|m| has_simd || !m.simd())
            // A job of one item cannot be shared out.
            .filter(|m| (self.cpu_lanes > 1 && beam.len > 1) || !m.beams())
            .map(|m| (m, timed(m).unwrap_or_else(|| guess(m))))
            .collect()
    }

    /// Picks the mode to run a job in, for [`Router::run`] or for a
    /// caller that runs the job itself and then tells [`Router::learn`]
    /// how long it took: the mode predicted fastest (see
    /// [`Router::predict`]) or the forced one.
    ///
    /// Until a kind has run twice in every mode (the first run of a mode
    /// is a warm-up), a job that is not tiny (its fastest guess is above
    /// `fork_ns`) gets a mode not yet trusted; and every 32nd job gets the
    /// second-fastest mode when that was predicted to be close or is not
    /// yet trusted, so a mode that got faster is noticed.
    pub fn choose(&mut self, beam: &Beam, weight: u32) -> Mode {
        let k = beam.kind as usize;
        let mut modes = self.predict(beam, weight);
        modes.sort_by(|a, b| a.1.total_cmp(&b.1));
        self.jobs[k] = self.jobs[k].wrapping_add(1);
        let fits = &self.fits[k];
        // The untrusted mode timed least, so modes take turns warming up
        // and no mode is timed only on a warmer machine than the others.
        let untried = modes
            .iter()
            .filter(|m| !fits[m.0 as usize].trusted())
            .min_by_key(|m| fits[m.0 as usize].seen())
            .filter(|_| modes[0].1 >= self.policy.fork_ns);
        match (self.force, untried) {
            (Some(forced), _) => modes
                .iter()
                .map(|m| m.0)
                .find(|&m| m == forced || m == forced.plain())
                .unwrap_or(Mode::One),
            (None, Some(&(m, _))) => m,
            (None, None)
                if self.jobs[k].is_multiple_of(RECHECK)
                    && modes.len() > 1
                    && (modes[1].1 < modes[0].1 * RECHECK_WITHIN
                        || !fits[modes[1].0 as usize].trusted()) =>
            {
                modes[1].0
            }
            (None, None) => modes[0].0,
        }
    }

    /// Runs a job now in the mode [`Router::choose`] picks, and learns
    /// from how long it took: `beam` holds its items and `weight` how much
    /// work they are (see [`Router::predict`]). Returns once every item
    /// has run, and gives the mode it ran in.
    pub fn run(&mut self, beam: Beam, weight: u32) -> Mode {
        if beam.len == 0 {
            return Mode::One;
        }
        let mode = self.choose(&beam, weight);
        self.run_in(beam, weight, mode)
    }

    /// Runs a job now in `mode`, and learns from how long it took: for a
    /// job inside work whose mode the caller already chose, like the
    /// subtrees of a layout pass that runs as beams. A job of one item
    /// runs on this thread. Gives the mode it ran in.
    pub fn run_in(&mut self, beam: Beam, weight: u32, mode: Mode) -> Mode {
        if beam.len == 0 {
            return Mode::One;
        }
        let mode = if beam.len > 1 { mode } else { Mode::One };
        let kind = &self.kinds[beam.kind as usize];
        let handler = match (mode.simd(), &kind.simd) {
            (true, Some(simd)) => simd.clone(),
            _ => kind.run.clone(),
        };
        let started = Instant::now();
        if mode.beams() {
            self.routes[Route::Cpu as usize] += 1;
            self.split(beam, Route::Cpu, handler);
            self.pool.wait();
        } else {
            handler(beam.items());
        }
        let ns = started.elapsed().as_nanos() as f64;
        self.learn(beam.kind, mode, weight, ns);
        mode
    }

    /// Records that a job of `kind` weighing `weight` took `ns`
    /// nanoseconds in `mode`: for work the caller ran itself, like a
    /// whole layout pass on one thread.
    pub fn learn(&mut self, kind: u16, mode: Mode, weight: u32, ns: f64) {
        self.fits[kind as usize][mode as usize].add(f64::from(weight), ns);
        self.modes[mode as usize] += 1;
    }

    /// Starts from timings saved earlier, for the kinds and modes they
    /// hold, in place of what this router has timed so far.
    pub fn use_timings(&mut self, timings: &Timings) {
        for (kind, fits) in self.kinds.iter().zip(&mut self.fits) {
            for mode in Mode::ALL {
                if let Some(fit) = timings.get(kind.name, mode) {
                    fits[mode as usize] = *fit;
                }
            }
        }
    }

    /// Puts what this router has timed into `timings`, over what they held
    /// for the same kinds and modes; a mode timed only once (a warm-up)
    /// is left out.
    pub fn timings(&self, timings: &mut Timings) {
        for (kind, fits) in self.kinds.iter().zip(&self.fits) {
            for mode in Mode::ALL {
                let fit = fits[mode as usize];
                if fit.trusted() {
                    timings.set(kind.name, mode, fit);
                }
            }
        }
    }

    /// Runs every job in `mode` from now on, or with `None` in the mode
    /// predicted fastest again. For comparing modes (benchmarks,
    /// Calibrate). Kinds without a SIMD form run the mode without SIMD.
    pub fn force(&mut self, mode: Option<Mode>) {
        self.force = mode;
    }

    /// How many jobs ran in each mode so far, indexed by `Mode as usize`.
    pub fn mode_counts(&self) -> [u64; 4] {
        self.modes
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

    pub fn policy(&self) -> &Policy {
        &self.policy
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
            failed: false,
        };
        let _ = self.trace.try_send(event);
    }

    /// Cuts a job into beams of about `beam_ns` each and queues them.
    ///
    /// A small job still gets one beam per lane while each beam stays above
    /// `merge_below_ns`, so a short burst uses every core. With fewer than
    /// two beams per lane, and at least one each, the count is rounded up to a multiple of the lanes,
    /// so no lane is left running the last beam alone.
    fn split(&mut self, beam: Beam, route: Route, run: Handler) {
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
        let job = self.job();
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

/// Cuts a list of jobs of known sizes into about `count` runs of about the
/// same total size, keeping their order: how whole subtrees are handed out,
/// so each beam gets a fair share however uneven the subtrees are.
pub fn balanced_groups(
    sizes: impl IntoIterator<Item = u32> + Clone,
    count: usize,
) -> Vec<Range<u32>> {
    let total: u64 = sizes.clone().into_iter().map(u64::from).sum();
    let target = total.div_ceil(count.max(1) as u64).max(1);
    let mut groups = Vec::new();
    let (mut start, mut size, mut len) = (0u32, 0u64, 0u32);
    for s in sizes {
        size += u64::from(s);
        len += 1;
        if size >= target {
            groups.push(start..len);
            (start, size) = (len, 0);
        }
    }
    if start < len {
        groups.push(start..len);
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::balanced_groups;

    #[test]
    fn groups_cover_every_job_in_order_and_even_out_sizes() {
        let sizes = [50, 1, 1, 1, 1, 30, 10, 10, 10, 1, 1, 1, 1, 1, 1, 1];
        let groups = balanced_groups(sizes, 4);
        assert_eq!(groups.first().map(|g| g.start), Some(0));
        assert_eq!(groups.last().map(|g| g.end), Some(sizes.len() as u32));
        assert!(groups.windows(2).all(|w| w[0].end == w[1].start));
        // The big job sits alone; the small ones share.
        assert_eq!(groups[0], 0..1);
        assert!(groups.len() <= 5);
    }

    #[test]
    fn no_jobs_no_groups() {
        assert!(balanced_groups([], 4).is_empty());
    }
}
