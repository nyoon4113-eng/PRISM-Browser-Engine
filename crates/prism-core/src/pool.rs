// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The work-stealing pool: one thread per core, four queues per thread.
//!
//! Every lane (core) owns four queues, one per [`Priority`]. A lane takes
//! work from its own queues first. When they are empty it steals half of
//! a busier lane's queue, so no core sits idle while another has a backlog.

use crate::beam::{Handler, Priority, Route};
use crate::cost::CostModel;
use crate::platform;
use crate::topology::{Core, CoreClass, Topology};
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use Priority::*;

/// How long a thread out of work waits for more before it sleeps.
const LINGER: Duration = Duration::from_micros(300);

/// How each class of lane picks work.
struct LaneRule {
    /// The order it checks the four queues in.
    order: [Priority; 4],
    /// Whether it steals from other lanes when its own queues are empty.
    steals: bool,
    /// Whether other lanes may steal from it.
    shared: bool,
}

/// One rule per [`CoreClass`], in the same order.
const LANE_RULES: [LaneRule; 3] = [
    // P-cores: visible work first.
    LaneRule {
        order: [Now, Soon, Background, Junk],
        steals: true,
        shared: true,
    },
    // E-cores: background work first, then help with visible work.
    LaneRule {
        order: [Background, Junk, Soon, Now],
        steals: true,
        shared: true,
    },
    // The GPU lane runs only beams routed to the GPU.
    LaneRule {
        order: [Now, Soon, Background, Junk],
        steals: false,
        shared: false,
    },
];

/// The class of core each queue's work is placed on first.
const HOME: [CoreClass; 4] = [
    CoreClass::Performance,
    CoreClass::Performance,
    CoreClass::Efficiency,
    CoreClass::Efficiency,
];

pub(crate) enum Ranges {
    Single(Range<u32>),
    Batch(Vec<Range<u32>>),
}

/// A beam ready to run: one range, or several merged tiny ones.
pub(crate) struct Task {
    pub job: u32,
    pub kind: u16,
    pub priority: Priority,
    pub route: Route,
    /// How many beams the job became (split) or how many were merged.
    pub parts: u16,
    pub ranges: Ranges,
    pub run: Handler,
}

/// What happened to one beam, for the visualizer and for tests.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    pub job: u32,
    pub kind: u16,
    pub priority: Priority,
    pub route: Route,
    /// The lane that ran it, or [`NO_LANE`] for skipped and delayed beams.
    pub lane: u16,
    /// Whether the lane stole it from another lane.
    pub stolen: bool,
    pub parts: u16,
    pub items: u32,
    /// When it started, in nanoseconds since the router was made.
    pub start_ns: u64,
    pub dur_ns: u64,
    /// Whether its handler panicked on any of its items.
    pub failed: bool,
}

/// The `lane` of a beam that did not run.
pub const NO_LANE: u16 = u16::MAX;

struct Lane {
    core: Core,
    /// Beams waiting in this lane's queues.
    queued: AtomicUsize,
    queues: [Mutex<VecDeque<Task>>; 4],
}

impl Lane {
    fn take(&self, p: Priority) -> Option<Task> {
        let task = lock(&self.queues[p as usize]).pop_front()?;
        self.queued.fetch_sub(1, AcqRel);
        Some(task)
    }
}

struct Shared {
    lanes: Vec<Lane>,
    /// Lane numbers by class, and every CPU lane.
    by_class: [Vec<usize>; 3],
    cpu: Vec<usize>,
    next: AtomicUsize,
    /// Beams queued or running.
    pending: AtomicUsize,
    failures: AtomicUsize,
    stop: AtomicBool,
    sleep: Mutex<()>,
    wake: Condvar,
    idle: Condvar,
    cost: Arc<CostModel>,
    trace: SyncSender<Event>,
    epoch: Instant,
}

pub(crate) struct Pool {
    shared: Arc<Shared>,
    cores: Vec<Core>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    pub fn new(topology: &Topology, cost: Arc<CostModel>, trace: SyncSender<Event>) -> Self {
        let gpu = Core {
            class: CoreClass::Gpu,
            index: 0,
            cpu_set: None,
        };
        // The pool owns its GPU lane. Always provide at least one CPU worker.
        let mut cores: Vec<Core> = topology
            .cores
            .iter()
            .copied()
            .filter(|core| core.class != CoreClass::Gpu)
            .collect();
        if cores.is_empty() {
            cores.push(Core {
                class: CoreClass::Performance,
                ..gpu
            });
        }
        cores.push(gpu);
        let mut by_class = [vec![], vec![], vec![]];
        for (i, core) in cores.iter().enumerate() {
            by_class[core.class as usize].push(i);
        }
        let cpu = [&by_class[0][..], &by_class[1]].concat();
        let lanes = cores.iter().map(|&core| Lane {
            core,
            queued: AtomicUsize::new(0),
            queues: Default::default(),
        });
        let shared = Arc::new(Shared {
            lanes: lanes.collect(),
            by_class,
            cpu,
            next: AtomicUsize::new(0),
            pending: AtomicUsize::new(0),
            failures: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            sleep: Mutex::new(()),
            wake: Condvar::new(),
            idle: Condvar::new(),
            cost,
            trace,
            epoch: Instant::now(),
        });
        let workers = if topology.threads { cores.len() } else { 0 };
        let threads = (0..workers).map(|me| {
            let shared = shared.clone();
            let thread = std::thread::Builder::new().name(format!("prism-lane-{me}"));
            thread
                .spawn(move || shared.work(me))
                .expect("failed to start a worker thread")
        });
        Self {
            threads: threads.collect(),
            cores,
            shared,
        }
    }

    pub fn cores(&self) -> &[Core] {
        &self.cores
    }

    pub fn epoch(&self) -> Instant {
        self.shared.epoch
    }

    pub fn now_ns(&self) -> u64 {
        self.shared.epoch.elapsed().as_nanos() as u64
    }

    /// Queues tasks on their home lanes and wakes the workers.
    pub fn push(&self, tasks: impl IntoIterator<Item = Task>) {
        let s = &self.shared;
        for task in tasks {
            let class = if task.route == Route::Gpu {
                CoreClass::Gpu
            } else {
                HOME[task.priority as usize]
            };
            let lanes = Some(&s.by_class[class as usize])
                .filter(|l| !l.is_empty())
                .unwrap_or(&s.cpu);
            let lane = &s.lanes[lanes[s.next.fetch_add(1, Relaxed) % lanes.len()]];
            s.pending.fetch_add(1, AcqRel);
            lane.queued.fetch_add(1, AcqRel);
            lock(&lane.queues[task.priority as usize]).push_back(task);
        }
        let _sleeping = lock(&s.sleep);
        s.wake.notify_all();
    }

    pub fn failures(&self) -> usize {
        self.shared.failures.load(Acquire)
    }

    /// Blocks until every queued beam has run. With no worker threads,
    /// runs them here, on the calling thread, best priority first.
    pub fn wait(&self) {
        let s = &self.shared;
        if self.threads.is_empty() {
            while let Some((me, task)) = (0..s.lanes.len()).find_map(|me| {
                let rule = &LANE_RULES[s.lanes[me].core.class as usize];
                s.find(me, rule).map(|(task, _)| (me, task))
            }) {
                s.run(me, task, false);
            }
            return;
        }
        let mut guard = lock(&s.sleep);
        while s.pending.load(Acquire) > 0 {
            guard = s.idle.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.stop.store(true, Release);
        drop(lock(&self.shared.sleep));
        self.shared.wake.notify_all();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

impl Shared {
    /// The loop each worker thread runs.
    fn work(&self, me: usize) {
        let core = self.lanes[me].core;
        // Pin to every core of this lane's class, not just its own, so one
        // busy core can't starve the lane.
        let sets: Vec<u32> = self
            .lanes
            .iter()
            .filter(|l| l.core.class == core.class)
            .filter_map(|l| l.core.cpu_set)
            .collect();
        if !sets.is_empty() {
            platform::pin(&sets);
        }
        let rule = &LANE_RULES[core.class as usize];
        let mut eco = false;
        loop {
            if let Some((task, stolen)) = self.find(me, rule) {
                // Low-priority work runs with EcoQoS; switch only on change.
                let low = task.priority >= Background;
                if low != eco {
                    platform::set_eco(low);
                    eco = low;
                }
                self.run(me, task, stolen);
                continue;
            }
            // Only lanes that steal linger: the GPU lane would spin on a
            // core the CPU lanes need, waiting for work it can't take.
            if rule.steals && self.linger(|| self.has_work(me, rule)) {
                continue;
            }
            let guard = lock(&self.sleep);
            if self.stop.load(Acquire) {
                return;
            }
            if !self.has_work(me, rule) {
                drop(self.wake.wait(guard));
            }
        }
    }

    /// Stays awake for a moment until `ready` holds, giving the core to
    /// other threads meanwhile. Says whether it held. Jobs often come in
    /// quick runs (like the levels of a page), and a sleeping thread takes
    /// far longer to wake, above all in a virtual machine.
    fn linger(&self, ready: impl Fn() -> bool) -> bool {
        let until = Instant::now() + LINGER;
        while Instant::now() < until && !self.stop.load(Acquire) {
            if ready() {
                return true;
            }
            std::thread::yield_now();
        }
        ready()
    }

    /// Lanes this lane may steal from, nearest first.
    fn victims(&self, me: usize) -> impl Iterator<Item = &Lane> {
        let n = self.lanes.len();
        (1..n)
            .map(move |d| &self.lanes[(me + d) % n])
            .filter(|v| LANE_RULES[v.core.class as usize].shared)
    }

    fn has_work(&self, me: usize, rule: &LaneRule) -> bool {
        let busy = |lane: &Lane| lane.queued.load(Acquire) > 0;
        busy(&self.lanes[me]) || (rule.steals && self.victims(me).any(busy))
    }

    /// The next beam for lane `me`, and whether it was stolen.
    fn find(&self, me: usize, rule: &LaneRule) -> Option<(Task, bool)> {
        for p in rule.order {
            if let Some(task) = self.lanes[me].take(p) {
                return Some((task, false));
            }
            if rule.steals
                && let Some(task) = self.victims(me).find_map(|v| self.steal(v, me, p))
            {
                return Some((task, true));
            }
        }
        None
    }

    /// Takes the back half of `victim`'s queue `p`: runs one, keeps the rest.
    fn steal(&self, victim: &Lane, me: usize, p: Priority) -> Option<Task> {
        // A hint only: has_work rechecks before sleeping.
        if victim.queued.load(Relaxed) == 0 {
            return None;
        }
        let mut queue = lock(&victim.queues[p as usize]);
        // Bound transfer work under the source lock, even on large bursts.
        let half = queue.len().div_ceil(2).min(32);
        if half == 0 {
            return None;
        }
        if half == 1 {
            let task = queue.pop_back();
            victim.queued.fetch_sub(1, AcqRel);
            return task;
        }
        let keep = queue.len() - half;
        let mut taken = queue.split_off(keep);
        drop(queue);
        victim.queued.fetch_sub(half, AcqRel);
        let first = taken.pop_front();
        let mine = &self.lanes[me];
        mine.queued.fetch_add(taken.len(), AcqRel);
        lock(&mine.queues[p as usize]).extend(taken);
        first
    }

    fn run(&self, me: usize, task: Task, stolen: bool) {
        let ranges = match &task.ranges {
            Ranges::Single(range) => std::slice::from_ref(range),
            Ranges::Batch(batch) => batch.as_slice(),
        };
        let start = Instant::now();
        let mut failed = false;
        for range in ranges {
            // Isolate each invocation so later merged ranges still run.
            let invoke = || (task.run)(range.clone());
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(invoke)).is_err() {
                self.failures.fetch_add(1, Relaxed);
                failed = true;
            }
        }
        let dur_ns = start.elapsed().as_nanos() as u64;
        let items = ranges
            .iter()
            .fold(0u32, |n, r| n.saturating_add(r.end - r.start));
        // A crashed beam's time says nothing about its cost, but it is
        // still shown, so a crash is easy to find in the visualizer.
        if !failed {
            self.cost.learn(task.kind, items, dur_ns);
        }
        let _ = self.trace.try_send(Event {
            job: task.job,
            kind: task.kind,
            priority: task.priority,
            route: task.route,
            lane: me as u16,
            stolen,
            parts: task.parts,
            items,
            start_ns: start.duration_since(self.epoch).as_nanos() as u64,
            dur_ns,
            failed,
        });
        if self.pending.fetch_sub(1, AcqRel) == 1 {
            let _sleeping = lock(&self.sleep);
            self.idle.notify_all();
        }
    }
}

/// Locks a mutex, carrying on if a beam panicked while holding it.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
