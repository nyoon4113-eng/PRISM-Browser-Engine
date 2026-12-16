// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The hash behind the named-reference table. `build.rs` uses the same
//! file to build a *perfect* hash: every name gets its own slot, so a
//! lookup is one hash and one comparison, never a search.
//!
//! How it works (the "hash and displace" method): a name's hash picks a
//! bucket and two numbers `f1` and `f2`. Each bucket stores two small
//! numbers `d1` and `d2`, chosen at build time so that every name in the
//! bucket lands in a free slot at `f1 + d1 * f2 + d2`.

/// Three numbers from one name: the bucket, `f1` and `f2`.
pub fn hash(key: &[u8], seed: u64) -> (u32, u32, u32) {
    // FNV-1a, then two rounds of SplitMix64 to spread the bits.
    let mut h = 0xcbf2_9ce4_8422_2325 ^ seed;
    for &b in key {
        h = (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    let a = mix(h);
    let b = mix(a);
    (a as u32, (a >> 32) as u32, b as u32)
}

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The slot for `f1` and `f2` in a table of `len` slots.
pub fn slot(f1: u32, f2: u32, (d1, d2): (u32, u32), len: usize) -> usize {
    (f1.wrapping_add(d1.wrapping_mul(f2)).wrapping_add(d2) as usize) % len
}
