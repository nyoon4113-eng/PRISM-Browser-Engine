// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Which cores this computer has: fast P-cores and power-saving E-cores.

use crate::platform;

/// The kind of lane a worker thread runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreClass {
    /// A fast core, for work someone is waiting for.
    Performance = 0,
    /// A power-saving core, for background work.
    Efficiency = 1,
    /// The GPU lane (a stub in Stage 1).
    Gpu = 2,
}

impl CoreClass {
    pub fn name(self) -> &'static str {
        ["P", "E", "GPU"][self as usize]
    }
}

/// One lane the router can send beams to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Core {
    pub class: CoreClass,
    /// The logical processor number Windows shows in Task Manager.
    pub index: u32,
    /// The Windows CPU set id of this core, if known. Workers are pinned to
    /// all the CPU sets of their class.
    pub cpu_set: Option<u32>,
}

/// The cores the router spreads work over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topology {
    pub cores: Vec<Core>,
    /// Whether the router may start worker threads. Without them every
    /// beam runs on the thread that waits for it.
    pub threads: bool,
}

impl Topology {
    /// Reads the real cores. On Windows this finds P-cores and E-cores;
    /// elsewhere every core counts as a P-core.
    pub fn detect() -> Self {
        if !cfg!(feature = "threads") {
            return Self::one_thread();
        }
        let found = from_cpu_sets(&platform::cpu_sets());
        if found.cores.is_empty() {
            let n = std::thread::available_parallelism().map_or(1, |n| n.get());
            return Self::with_classes(&vec![CoreClass::Performance; n]);
        }
        found
    }

    /// A made-up computer with these cores, for tests and experiments.
    pub fn with_classes(classes: &[CoreClass]) -> Self {
        let cores = (0..).zip(classes).map(|(index, &class)| Core {
            class,
            index,
            cpu_set: None,
        });
        Self {
            cores: cores.collect(),
            threads: true,
        }
    }

    /// One core and no worker threads: every beam runs on the thread that
    /// waits for it. For hosts with no threads (like WebAssembly), or with
    /// a thread pool of their own.
    pub fn one_thread() -> Self {
        Self {
            threads: false,
            ..Self::with_classes(&[CoreClass::Performance])
        }
    }
}

/// Reads the list Windows' `GetSystemCpuSetInformation` fills in.
///
/// Each entry starts with its size and type. For a CPU set (type 0) the
/// entry holds, at these byte offsets: id (8), group (12), logical
/// processor (14) and efficiency class (18). A higher efficiency class
/// means a faster core; when all cores share one class, none is an E-core.
fn from_cpu_sets(bytes: &[u8]) -> Topology {
    let u32_at =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let mut sets = Vec::new();
    let mut at = 0;
    while at + 20 <= bytes.len() {
        let size = u32_at(at) as usize;
        if size == 0 {
            break;
        }
        if u32_at(at + 4) == 0 {
            let group = u32::from(u16::from_le_bytes([bytes[at + 12], bytes[at + 13]]));
            sets.push((
                u32_at(at + 8),
                group * 64 + u32::from(bytes[at + 14]),
                bytes[at + 18],
            ));
        }
        at += size;
    }
    let fastest = sets.iter().map(|s| s.2).max().unwrap_or(0);
    let class = |eff| {
        if eff == fastest {
            CoreClass::Performance
        } else {
            CoreClass::Efficiency
        }
    };
    let cores = sets.iter().map(|&(id, index, eff)| Core {
        class: class(eff),
        index,
        cpu_set: Some(id),
    });
    Topology {
        cores: cores.collect(),
        threads: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds one 32-byte CPU set entry the way Windows lays it out.
    fn entry(id: u32, processor: u8, efficiency: u8) -> Vec<u8> {
        let mut e = vec![0; 32];
        e[0..4].copy_from_slice(&32u32.to_le_bytes());
        e[8..12].copy_from_slice(&id.to_le_bytes());
        e[14] = processor;
        e[18] = efficiency;
        e
    }

    #[test]
    fn finds_p_and_e_cores() {
        let bytes = [entry(256, 0, 1), entry(257, 1, 1), entry(258, 2, 0)].concat();
        let t = from_cpu_sets(&bytes);
        let classes: Vec<_> = t.cores.iter().map(|c| c.class).collect();
        assert_eq!(
            classes,
            [
                CoreClass::Performance,
                CoreClass::Performance,
                CoreClass::Efficiency
            ]
        );
        assert_eq!(
            t.cores[2],
            Core {
                class: CoreClass::Efficiency,
                index: 2,
                cpu_set: Some(258)
            }
        );
    }

    #[test]
    fn same_class_everywhere_means_all_p_cores() {
        let t = from_cpu_sets(&[entry(1, 0, 0), entry(2, 1, 0)].concat());
        assert!(t.cores.iter().all(|c| c.class == CoreClass::Performance));
    }

    #[test]
    fn stops_at_a_broken_list() {
        assert!(from_cpu_sets(&[0; 40]).cores.is_empty());
        assert!(from_cpu_sets(&[0; 3]).cores.is_empty());
    }

    #[test]
    fn detect_finds_at_least_one_core() {
        assert!(!Topology::detect().cores.is_empty());
    }
}
