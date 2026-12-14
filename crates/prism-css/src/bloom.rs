// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A Bloom filter of the names on an element's ancestors.
//!
//! A rule like `nav a` only matches an `a` that has a `nav` above it.
//! Walking up the tree to check costs time for every `a` on the page. The
//! filter answers "might there be a `nav` above?" with a few bit tests. It
//! can say "maybe" when the answer is no, but never "no" when the answer
//! is yes, so a "no" lets PRISM skip the rule without walking. Firefox's
//! style engine (Stylo) uses the same trick.

/// What kind of name a hash is for, so `.nav` and `nav` hash differently.
pub(crate) const TAG: u8 = 0;
pub(crate) const ID: u8 = 1;
pub(crate) const CLASS: u8 = 2;
pub(crate) const ATTR: u8 = 3;

/// Hashes a name (FNV-1a). Tags and attribute names are compared without
/// case, so they are hashed in lower case.
pub(crate) fn hash(kind: u8, name: &str) -> u32 {
    let fold = kind == TAG || kind == ATTR;
    let mut h: u32 = 0x811c_9dc5 ^ u32::from(kind);
    for b in name.bytes() {
        let b = if fold { b.to_ascii_lowercase() } else { b };
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    h
}

/// 512 bits, one cache line. Each name sets three of them. A deep page
/// puts dozens of names on an element's ancestors. With 256 bits and two
/// per name, the filter filled up on a Wikipedia article and said "maybe"
/// to many rules that a walk up the tree then turned down; this size cuts
/// the work of styling that page by 13%.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Bloom([u64; 8]);

impl Bloom {
    fn bits(h: u32) -> [u32; 3] {
        [h & 511, (h >> 9) & 511, (h >> 18) & 511]
    }

    pub fn insert(&mut self, h: u32) {
        for bit in Self::bits(h) {
            self.0[(bit / 64) as usize] |= 1 << (bit % 64);
        }
    }

    /// False means the name is surely not there.
    pub fn may_contain(&self, h: u32) -> bool {
        Self::bits(h)
            .iter()
            .all(|bit| self.0[(bit / 64) as usize] & (1 << (bit % 64)) != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_put_in_are_always_found() {
        let mut bloom = Bloom::default();
        let names = ["nav", "main", "header", "footer", "section"];
        for name in names {
            bloom.insert(hash(TAG, name));
        }
        assert!(names.iter().all(|n| bloom.may_contain(hash(TAG, n))));
        assert!(bloom.may_contain(hash(TAG, "NAV")));
        // A class with the same text is a different name.
        assert_ne!(hash(TAG, "nav"), hash(CLASS, "nav"));
    }

    #[test]
    fn most_missing_names_are_rejected() {
        let mut bloom = Bloom::default();
        for i in 0..10 {
            bloom.insert(hash(CLASS, &format!("present{i}")));
        }
        let false_hits = (0..1000)
            .filter(|i| bloom.may_contain(hash(CLASS, &format!("absent{i}"))))
            .count();
        assert!(false_hits < 50, "{false_hits} false hits");
    }
}
