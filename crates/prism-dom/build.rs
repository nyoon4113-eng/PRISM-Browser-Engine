// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Turns `src/entities.txt` into a perfect-hash table at compile time.
//! See `src/phf.rs` for how the table works.

#[path = "src/phf.rs"]
mod phf;

use std::fmt::Write;

fn main() {
    println!("cargo::rerun-if-changed=src/entities.txt");
    println!("cargo::rerun-if-changed=src/phf.rs");
    let text = std::fs::read_to_string("src/entities.txt").expect("src/entities.txt");
    let entries: Vec<(&str, Vec<u32>)> = text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let mut parts = l.split(' ');
            let name = parts.next().expect("a name");
            let points = parts
                .map(|p| u32::from_str_radix(p, 16).expect("hex"))
                .collect();
            (name, points)
        })
        .collect();
    let (seed, disp, slots) = (0..)
        .find_map(|seed| build(&entries, seed))
        .expect("some seed works");
    let mut out = String::new();
    writeln!(out, "const SEED: u64 = {seed};").unwrap();
    writeln!(out, "static DISP: [(u32, u32); {}] = {disp:?};", disp.len()).unwrap();
    writeln!(out, "static NAMES: [&str; {}] = [", slots.len()).unwrap();
    for &i in &slots {
        writeln!(out, "    {:?},", entries[i].0).unwrap();
    }
    writeln!(out, "];").unwrap();
    writeln!(out, "static CHARS: [(char, char); {}] = [", slots.len()).unwrap();
    for &i in &slots {
        let p = &entries[i].1;
        let c = |n: u32| char::from_u32(n).expect("a character");
        writeln!(
            out,
            "    ({:?}, {:?}),",
            c(p[0]),
            p.get(1).map_or('\0', |&n| c(n))
        )
        .unwrap();
    }
    writeln!(out, "];").unwrap();
    let dir = std::env::var("OUT_DIR").expect("OUT_DIR");
    std::fs::write(format!("{dir}/entities.rs"), out).expect("write the table");
}

/// The seed, each bucket's displacements, and the entry in each slot.
type Table = (u64, Vec<(u32, u32)>, Vec<usize>);

/// Tries to place every name with this seed: the displacements, and
/// which entry sits in each slot.
fn build(entries: &[(&str, Vec<u32>)], seed: u64) -> Option<Table> {
    let len = entries.len();
    let buckets = len.div_ceil(4);
    let hashes: Vec<_> = entries
        .iter()
        .map(|(n, _)| phf::hash(n.as_bytes(), seed))
        .collect();
    let mut members = vec![Vec::new(); buckets];
    for (i, h) in hashes.iter().enumerate() {
        members[h.0 as usize % buckets].push(i);
    }
    // The fullest buckets go first, while most slots are free.
    let mut order: Vec<usize> = (0..buckets).collect();
    order.sort_by_key(|&b| std::cmp::Reverse(members[b].len()));
    let mut slots = vec![usize::MAX; len];
    let mut disp = vec![(0, 0); buckets];
    let mut taken = Vec::new();
    for b in order {
        let found = (0..len as u32)
            .flat_map(|d1| (0..64).map(move |d2| (d1, d2)))
            .find(|&d| {
                taken.clear();
                members[b].iter().all(|&i| {
                    let s = phf::slot(hashes[i].1, hashes[i].2, d, len);
                    let free = slots[s] == usize::MAX && !taken.contains(&s);
                    taken.push(s);
                    free
                })
            })?;
        disp[b] = found;
        for &i in &members[b] {
            slots[phf::slot(hashes[i].1, hashes[i].2, found, len)] = i;
        }
    }
    Some((seed, disp, slots))
}
