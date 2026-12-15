// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Words stored once: every string of a page lives in one buffer.

use std::collections::HashMap;
use std::hash::{BuildHasher, BuildHasherDefault, Hasher, RandomState};

/// Strings up to this long are shared: tag names, class names and short
/// repeated text. Longer ones, like paragraphs, are rarely repeated, so
/// they are stored as they come and skip the lookup table.
const SHARE_MAX: usize = 64;

/// A word in [`Words`], referred to by number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Atom(u32);

impl Atom {
    /// The atom's number: atoms are numbered from 0 in the order their
    /// words were first stored.
    pub fn number(self) -> u32 {
        self.0
    }
}

/// One buffer holding every string of a page.
#[derive(Debug, Default)]
pub struct Words {
    buf: String,
    /// Where each atom's bytes sit in `buf`: start and length.
    spans: Vec<(u32, u32)>,
    /// Hash of a shared word to its atom.
    shared: HashMap<u64, Atom, BuildHasherDefault<Prehashed>>,
    hasher: RandomState,
}

/// The keys of `shared` are already hashes of the words, made with a
/// random key, so the map uses them as they are instead of hashing again.
#[derive(Debug, Default)]
struct Prehashed(u64);

impl Hasher for Prehashed {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = n;
    }
}

impl Words {
    /// Stores `word`, or finds it if a short word like it is stored already.
    pub fn add(&mut self, word: &str) -> Atom {
        if word.len() > SHARE_MAX {
            return self.push(word);
        }
        let hash = self.hasher.hash_one(word);
        if let Some(&atom) = self.shared.get(&hash)
            && self.get(atom) == word
        {
            return atom;
        }
        let atom = self.push(word);
        self.shared.insert(hash, atom);
        atom
    }

    /// The atom for a short word that is already stored.
    pub fn find(&self, word: &str) -> Option<Atom> {
        let atom = *self.shared.get(&self.hasher.hash_one(word))?;
        (self.get(atom) == word).then_some(atom)
    }

    #[inline]
    pub fn get(&self, atom: Atom) -> &str {
        let (start, len) = self.spans[atom.0 as usize];
        &self.buf[start as usize..(start + len) as usize]
    }

    /// How many words are stored.
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    fn push(&mut self, word: &str) -> Atom {
        let atom = Atom(self.spans.len() as u32);
        self.spans.push((self.buf.len() as u32, word.len() as u32));
        self.buf.push_str(word);
        atom
    }

    pub(crate) fn shrink(&mut self) {
        self.buf.shrink_to_fit();
        self.spans.shrink_to_fit();
        self.shared.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_words_are_stored_once() {
        let mut words = Words::default();
        let a = words.add("div");
        assert_eq!(words.add("div"), a);
        assert_ne!(words.add("span"), a);
        assert_eq!(words.find("span").map(|s| words.get(s)), Some("span"));
        assert_eq!(words.find("p"), None);
        assert_eq!(words.len(), 2);
    }

    #[test]
    fn long_text_is_stored_as_it_comes() {
        let mut words = Words::default();
        let long = "x".repeat(SHARE_MAX + 1);
        assert_ne!(words.add(&long), words.add(&long));
        assert_eq!(words.find(&long), None);
    }
}
