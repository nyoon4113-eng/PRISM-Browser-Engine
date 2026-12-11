// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cascade: which declaration wins when several set one property.
//!
//! The order, from weakest to strongest:
//!
//! 1. the user-agent sheet (PRISM's built-in defaults),
//! 2. author sheets (the page's `<style>` elements),
//! 3. the element's own `style=""` attribute,
//! 4. author `!important`, 5. `style=""` `!important`,
//! 6. user-agent `!important`.
//!
//! Within one level, the more specific selector wins, and between equal
//! ones, the rule that comes later.
//!
//! Rules are sorted into buckets by the most telling part of their last
//! compound: its id, else a class, else its tag. An element only looks at
//! the buckets for its own id, classes and tag, plus the rules that have
//! none of these. Most rules on a page are never even looked at.

use crate::bloom::{self, Bloom};
use crate::props::COUNT;
use crate::selector::Selector;
use crate::sheet::{Decl, Sheet};
use crate::values::Value;
use prism_dom::{Dom, NodeId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

struct Entry {
    selector: Selector,
    decls: Arc<[Decl]>,
    author: bool,
    /// Whether the selector looks at siblings or children.
    structural: bool,
    /// Specificity in the high half, rule order in the low half, so one
    /// number sorts matches into cascade order.
    key: u64,
}

/// Every rule of every sheet, sorted into buckets.
#[derive(Default)]
pub(crate) struct Cascade {
    entries: Vec<Entry>,
    by_id: HashMap<Box<str>, Vec<u32>>,
    by_class: HashMap<Box<str>, Vec<u32>>,
    by_tag: HashMap<Box<str>, Vec<u32>>,
    other: Vec<u32>,
    /// Names (ids, classes, attributes) that some rule tests on an
    /// ancestor, or on an earlier sibling. Changing one of these on an
    /// element can change the style of elements below it or after it.
    ancestor_names: HashSet<u32>,
    sibling_names: HashSet<u32>,
    /// Every name any rule tests, on any element.
    tested_names: HashSet<u32>,
    /// Whether some rule depends on where elements sit among siblings.
    pub structural: bool,
}

impl Cascade {
    /// Sorts the rules of `ua` (the user-agent sheet) and `author` sheets.
    pub fn new(ua: Sheet, author: Vec<Sheet>) -> Cascade {
        let mut c = Cascade::default();
        let sheets = std::iter::once((ua, false)).chain(author.into_iter().map(|s| (s, true)));
        let mut order = 0u64;
        for (sheet, author) in sheets {
            for rule in sheet.rules {
                for selector in rule.selectors {
                    order += 1;
                    if !selector.never {
                        c.add(selector, rule.decls.clone(), author, order);
                    }
                }
            }
        }
        c
    }

    fn add(&mut self, selector: Selector, decls: Arc<[Decl]>, author: bool, order: u64) {
        let n = self.entries.len() as u32;
        let subject = &selector.compounds[0];
        let bucket = match (&subject.id, subject.classes.first(), &subject.tag) {
            (Some(id), ..) => self.by_id.entry(id.clone()).or_default(),
            (_, Some(class), _) => self.by_class.entry(class.clone()).or_default(),
            (_, _, Some(tag)) => self.by_tag.entry(tag.clone()).or_default(),
            _ => &mut self.other,
        };
        bucket.push(n);
        selector.outer_names(|h, sibling| {
            match sibling {
                true => &mut self.sibling_names,
                false => &mut self.ancestor_names,
            }
            .insert(h);
        });
        for compound in &selector.compounds {
            compound.attr_names(&mut |h| {
                self.tested_names.insert(h);
            });
        }
        let structural = selector.structural();
        self.structural |= structural;
        let key = u64::from(selector.specificity) << 32 | order;
        self.entries.push(Entry {
            selector,
            decls,
            author,
            structural,
            key,
        });
    }

    /// The winning value of every property for `el`, or `None` where no
    /// rule sets it. `inline` holds its `style=""` declarations.
    ///
    /// `tested` gets the result of every selector tried that looks at
    /// siblings or children. A look-alike sibling can share `el`'s style
    /// only if those selectors give it the same results (see [`retest`]).
    ///
    /// [`retest`]: Cascade::retest
    pub fn declared<'a>(
        &'a self,
        el: NodeId,
        dom: &Dom,
        ancestors: &Bloom,
        inline: &'a [Decl],
        tested: &mut Vec<(u32, bool)>,
    ) -> [Option<&'a Value>; COUNT] {
        let mut found: Vec<u32> = Vec::new();
        let mut look = |list: Option<&Vec<u32>>| {
            for &n in list.into_iter().flatten() {
                let e = &self.entries[n as usize];
                let hit = e.selector.matches_with(el, dom, ancestors);
                if e.structural {
                    tested.push((n, hit));
                }
                if hit {
                    found.push(n);
                }
            }
        };
        if let Some(id) = dom.attr(el, "id") {
            look(self.by_id.get(id));
        }
        let classes = dom.attr(el, "class").unwrap_or("");
        let mut seen: Vec<&str> = Vec::new();
        for class in classes.split_ascii_whitespace() {
            if !seen.contains(&class) {
                seen.push(class);
                look(self.by_class.get(class));
            }
        }
        look(self.by_tag.get(dom.name(el)));
        look(Some(&self.other));
        found.sort_unstable_by_key(|&n| self.entries[n as usize].key);

        let mut values: [Option<&Value>; COUNT] = [None; COUNT];
        let mut levels = [0u8; COUNT];
        let mut put = |decl: &'a Decl, level: u8| {
            let p = decl.prop as usize;
            if level >= levels[p] {
                levels[p] = level;
                values[p] = Some(&decl.value);
            }
        };
        for &n in &found {
            let e = &self.entries[n as usize];
            for decl in e.decls.iter() {
                put(decl, level(e.author, false, decl.important));
            }
        }
        for decl in inline {
            put(decl, level(true, true, decl.important));
        }
        values
    }

    /// Whether the selectors in `tested` give `el` the same results.
    pub fn retest(&self, tested: &[(u32, bool)], el: NodeId, dom: &Dom, ancestors: &Bloom) -> bool {
        tested.iter().all(|&(n, hit)| {
            self.entries[n as usize]
                .selector
                .matches_with(el, dom, ancestors)
                == hit
        })
    }

    /// Whether some rule tests the attribute `name`. Elements that differ
    /// only in attributes no rule tests always get the same style.
    pub fn tests_attr(&self, name: &str) -> bool {
        matches!(name, "id" | "class" | "style")
            || self.tested_names.contains(&bloom::hash(bloom::ATTR, name))
    }

    /// Two short fingerprints of `el`'s names (with attribute values):
    /// one of the names rules test on ancestors, one of the names they
    /// test on earlier siblings. If a fingerprint stays the same after an
    /// edit, no element below `el` (or after it) can match differently.
    pub fn outer_names(&self, el: NodeId, dom: &Dom) -> [u64; 2] {
        let mut prints = [0u64; 2];
        let mut add = |h: u32, value: &str| {
            let print = (u64::from(h) << 32 | u64::from(bloom::hash(bloom::ATTR, value)))
                .wrapping_mul(0x9e37_79b9_7f4a_7c15);
            for (sum, names) in prints
                .iter_mut()
                .zip([&self.ancestor_names, &self.sibling_names])
            {
                if names.contains(&h) {
                    *sum = sum.wrapping_add(print);
                }
            }
        };
        for (name, value) in dom.attrs(el) {
            add(bloom::hash(bloom::ATTR, name), value);
            match name {
                "id" => add(bloom::hash(bloom::ID, value), ""),
                "class" => value
                    .split_ascii_whitespace()
                    .for_each(|c| add(bloom::hash(bloom::CLASS, c), "")),
                _ => {}
            }
        }
        prints
    }
}

/// The cascade level of a declaration, from 1 (weakest) to 6.
fn level(author: bool, inline: bool, important: bool) -> u8 {
    match (important, author, inline) {
        (false, false, _) => 1,
        (false, true, false) => 2,
        (false, true, true) => 3,
        (true, true, false) => 4,
        (true, true, true) => 5,
        (true, false, _) => 6,
    }
}
