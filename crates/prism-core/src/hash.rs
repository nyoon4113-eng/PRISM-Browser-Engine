// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A fast hasher for PRISM's tables.
//!
//! Rust's default hasher (SipHash) is built to resist people who pick keys
//! to slow a table down, and it is slow on the many short keys PRISM
//! uses: class names, rule numbers, the values of a style, box numbers and
//! words. This one
//! (FxHash, from the Rust compiler and Firefox) mixes in eight bytes at a
//! time with one multiply.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Default, Clone, Copy)]
pub struct Fx(u64);

impl Fx {
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

impl Hasher for Fx {
    fn write(&mut self, bytes: &[u8]) {
        // Whole words go straight in; only the short tail is copied into a
        // zeroed word, which gives the same hash as copying every chunk.
        let mut words = bytes.chunks_exact(8);
        for chunk in &mut words {
            self.add(u64::from_le_bytes(chunk.try_into().expect("eight bytes")));
        }
        let tail = words.remainder();
        if !tail.is_empty() {
            let mut word = [0; 8];
            word[..tail.len()].copy_from_slice(tail);
            self.add(u64::from_le_bytes(word));
        }
    }

    fn write_u8(&mut self, n: u8) {
        self.add(n.into());
    }

    fn write_u32(&mut self, n: u32) {
        self.add(n.into());
    }

    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }

    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }

    fn finish(&self) -> u64 {
        // Tables pick buckets with the top bits, which the multiply mixes
        // least, so turn the best-mixed bits to the top.
        self.0.rotate_left(26)
    }
}

pub type Map<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;
pub type Set<K> = HashSet<K, BuildHasherDefault<Fx>>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, Hash};

    fn hash(value: impl Hash) -> u64 {
        BuildHasherDefault::<Fx>::default().hash_one(value)
    }

    #[test]
    fn equal_keys_hash_alike_and_others_differ() {
        assert_eq!(hash("menu-item"), hash("menu-item"));
        // Names longer than eight bytes, and ones that differ only in the
        // last, short chunk.
        let names = ["menu-item", "menu-iten", "a", "b", "ab", "", "nav", "nav-x"];
        let hashes: Set<u64> = names.iter().map(hash).collect();
        assert_eq!(hashes.len(), names.len());
        assert_ne!(hash(1u32), hash(2u32));
        assert_ne!(hash((1u32, 2u32)), hash((2u32, 1u32)));
    }
}
