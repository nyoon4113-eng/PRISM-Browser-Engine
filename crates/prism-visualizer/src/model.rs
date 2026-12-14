// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the window shows, built from the router's event stream.

use prism_core::{Event, NO_LANE, Route};
use std::collections::VecDeque;

/// How much history the timeline shows.
pub const WINDOW_NS: u64 = 2_000_000_000;
/// How many unfinished jobs are tracked at once.
const JOBS: usize = 64;

/// One job the page asked for, and what the router did with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: u32,
    pub kind: u16,
    pub route: Route,
    /// Beams the job was split into, or tiny jobs merged into one beam.
    pub parts: u16,
    pub beams_done: u16,
    pub items: u32,
    /// Bit `n` is set when lane `n` ran one of its beams.
    pub lanes: u64,
    pub stolen: u16,
    pub busy_ns: u64,
}

impl Job {
    pub fn lane_count(&self) -> u32 {
        self.lanes.count_ones()
    }
}

#[derive(Default)]
pub struct Model {
    /// Beams that ran in the last [`WINDOW_NS`], oldest first.
    pub beams: VecDeque<Event>,
    /// Jobs per route since the start, indexed by `Route as usize`.
    pub routes: [u64; 5],
    /// Jobs still collecting their beams, newest first.
    jobs: VecDeque<Job>,
    /// The latest finished job of each kind and route, sorted by kind.
    pub done: Vec<Job>,
}

impl Model {
    pub fn add(&mut self, e: Event) {
        let new_job = !self.jobs.iter().any(|j| j.id == e.job);
        if new_job {
            self.routes[e.route as usize] += 1;
            let job = Job {
                id: e.job,
                kind: e.kind,
                route: e.route,
                parts: e.parts,
                beams_done: 0,
                items: 0,
                lanes: 0,
                stolen: 0,
                busy_ns: 0,
            };
            self.jobs.push_front(job);
            self.jobs.truncate(JOBS);
        }
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == e.job) {
            job.items += e.items;
            if e.lane != NO_LANE {
                job.beams_done += 1;
                job.lanes |= 1 << (e.lane % 64);
                job.stolen += u16::from(e.stolen);
                job.busy_ns += e.dur_ns;
            }
            // Skipped and delayed jobs never run; a merge runs as one beam.
            if e.lane == NO_LANE || e.route == Route::Merge || job.beams_done >= job.parts {
                let job = job.clone();
                self.done
                    .retain(|d| (d.kind, d.route) != (job.kind, job.route));
                self.done.push(job);
                self.done.sort_by_key(|d| (d.kind, d.route as u8));
            }
        }
        if e.lane != NO_LANE {
            self.beams.push_back(e);
        }
    }

    /// Forgets beams that ended before the timeline's left edge.
    pub fn prune(&mut self, now_ns: u64) {
        let edge = now_ns.saturating_sub(WINDOW_NS);
        while self
            .beams
            .front()
            .is_some_and(|b| b.start_ns + b.dur_ns < edge)
        {
            self.beams.pop_front();
        }
    }

    /// Beams that started between `start_ns` and `end_ns`.
    pub fn between(&self, start_ns: u64, end_ns: u64) -> Vec<Event> {
        self.beams
            .iter()
            .filter(|b| (start_ns..end_ns).contains(&b.start_ns))
            .copied()
            .collect()
    }

    /// The share of the window each lane spent running beams, 0 to 1.
    pub fn busy(&self, lanes: usize, now_ns: u64) -> Vec<f32> {
        let edge = now_ns.saturating_sub(WINDOW_NS);
        let mut busy = vec![0u64; lanes];
        for b in &self.beams {
            let start = b.start_ns.max(edge);
            busy[usize::from(b.lane) % lanes] += (b.start_ns + b.dur_ns).saturating_sub(start);
        }
        let window = now_ns.clamp(1, WINDOW_NS) as f32;
        busy.iter()
            .map(|&ns| (ns as f32 / window).min(1.0))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prism_core::Priority;

    fn event(job: u32, route: Route, lane: u16, start_ns: u64, dur_ns: u64) -> Event {
        let (kind, priority, stolen, parts, items) = (0, Priority::Now, lane == 2, 2, 100);
        Event {
            job,
            kind,
            priority,
            route,
            lane,
            stolen,
            parts,
            items,
            start_ns,
            dur_ns,
            failed: false,
        }
    }

    #[test]
    fn groups_beams_into_jobs() {
        let mut m = Model::default();
        m.add(event(1, Route::Cpu, 0, 0, 10));
        assert!(m.done.is_empty(), "one of two beams is not a finished job");
        m.add(event(1, Route::Cpu, 2, 5, 10));
        m.add(event(2, Route::Skip, NO_LANE, 6, 0));
        assert_eq!(m.routes, [1, 0, 0, 1, 0]);
        assert_eq!(m.beams.len(), 2);
        let job = &m.done[1];
        assert_eq!(
            (job.route, job.items, job.lane_count(), job.stolen),
            (Route::Cpu, 200, 2, 1)
        );
        assert_eq!(m.done[0].route, Route::Skip);
    }

    #[test]
    fn keeps_the_latest_job_of_each_kind_and_recent_beams() {
        let mut m = Model::default();
        for job in 0..100 {
            m.add(event(job, Route::Merge, 0, u64::from(job) * WINDOW_NS, 10));
        }
        m.prune(99 * WINDOW_NS + 20);
        assert_eq!(m.jobs.len(), JOBS);
        assert_eq!(m.done.len(), 1);
        assert_eq!(m.done[0].id, 99);
        assert_eq!(m.beams.len(), 1);
    }

    #[test]
    fn measures_how_busy_each_lane_was() {
        let mut m = Model::default();
        m.add(event(1, Route::Cpu, 1, WINDOW_NS, WINDOW_NS / 2));
        assert_eq!(m.busy(2, 2 * WINDOW_NS), [0.0, 0.5]);
        assert_eq!(m.between(WINDOW_NS, WINDOW_NS + 1).len(), 1);
        assert!(m.between(0, WINDOW_NS).is_empty());
    }
}
