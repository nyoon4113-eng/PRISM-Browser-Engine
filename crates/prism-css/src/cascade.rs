// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cascade: which declaration wins when several set one property.
//!
//! The order, from weakest to strongest:
//!
//! 1. the user-agent sheet (PRISM's built-in defaults), then the
//!    element's presentational hints (`<td bgcolor>` and the like),
//! 2. author sheets (the page's `<style>` elements),
//! 3. the element's own `style=""` attribute,
//! 4. author `!important`, 5. `style=""` `!important`,
//! 6. user-agent `!important`.
//!
//! Within one level, a rule in a later `@layer` wins (rules in no layer
//! come last), except for `!important`, where earlier layers win. Then
//! the more specific selector wins, and between equal ones, the rule that
//! comes later.
//!
//! Rules are sorted into buckets by the most telling part of their last
//! compound: its id, else a class, else its tag, else an attribute name,
//! else `:root`; `:is(.a, b)` goes under both `.a` and `b`. An element
//! only looks at the buckets for its own id, classes, tag and attribute
//! names, plus the rules that have none of these. Most rules on a page
//! are never even looked at.

use crate::anim;
use crate::bloom::{self, Bloom};
use crate::props::{COUNT, Prop};
use crate::selector::{ELEMENT, Key, Selector};
use crate::shadow::Tree;
use crate::sheet::{Decl, Decls, Sheet};
use crate::values::Value;
use crate::vars::Var;
use prism_core::{Map, Set};
use prism_dom::{Dom, NodeId, NodeKind};
use std::sync::{Arc, OnceLock};

struct Entry {
    selector: Arc<Selector>,
    /// Read the first time the rule matches.
    decls: Arc<Decls>,
    author: bool,
    /// The rank of the rule's layer: later layers rank higher.
    layer: u16,
    /// Specificity in the high half, rule order in the low half, so one
    /// number sorts matches into cascade order.
    key: u64,
}

/// Rules sorted by the most telling part of their last compound.
#[derive(Default)]
struct Buckets {
    /// By id, class, tag and attribute name, in that order.
    names: [Map<Box<str>, Vec<Slot>>; 4],
    root: Vec<Slot>,
    other: Vec<Slot>,
}

/// A rule in a bucket, with what the Bloom filter needs right beside it:
/// most rules an element looks at fail that test, and this way it reads
/// one small, nearby record instead of the rule and then its selector.
#[derive(Clone, Copy)]
struct Slot {
    rule: u32,
    /// The selector's ancestor hashes; `len` of them count.
    hashes: [u32; 4],
    len: u8,
    /// Whether the selector looks at siblings or children.
    structural: bool,
}

impl Slot {
    fn of(rule: u32, selector: &Selector) -> Slot {
        let mut slot = Slot {
            rule,
            hashes: [0; 4],
            len: selector.ancestor_hashes.len() as u8,
            structural: selector.structural(),
        };
        slot.hashes[..usize::from(slot.len)].copy_from_slice(&selector.ancestor_hashes);
        slot
    }
}

/// Files rule `slot` into `b` under each key of `selector`'s last compound.
fn file(b: &mut Buckets, slot: Slot, selector: &Selector) {
    let mut keys = Vec::new();
    if !selector.compounds[0].keys(&mut keys) {
        b.other.push(slot);
    }
    for key in keys {
        let bucket = match key {
            Key::Id(name) => b.names[ID].entry(name).or_default(),
            Key::Class(name) => b.names[CLASS].entry(name).or_default(),
            Key::Tag(name) => b.names[TAG].entry(name).or_default(),
            Key::Attr(name) => b.names[ATTR].entry(name).or_default(),
            Key::Root => &mut b.root,
        };
        // `:is(.a x, .b x)` gives the key `x` twice.
        if bucket.last().is_none_or(|s| s.rule != slot.rule) {
            bucket.push(slot);
        }
    }
}

const ID: usize = 0;
const CLASS: usize = 1;
const TAG: usize = 2;
const ATTR: usize = 3;

/// Every rule of every sheet, sorted into buckets.
#[derive(Default)]
pub(crate) struct Cascade {
    entries: Vec<Entry>,
    /// The buckets for elements, for `::before` and for `::after`.
    buckets: [Buckets; 3],
    /// The `::before` and `::after` rules that set `content`, filed the
    /// same way. A pseudo-element has a box only if one of these matches,
    /// so most elements are turned away after looking at a few rules
    /// (pages often style every `::before`, without content). Filed the
    /// first time it is needed, as that reads the rules' declarations.
    content: OnceLock<[Buckets; 2]>,
    /// For each name (id, class, attribute) that some rule tests on an
    /// ancestor, or on an earlier sibling: those rules. Changing such a
    /// name on an element can change the style of elements below it, or
    /// after it.
    below_rules: Map<u32, Vec<u32>>,
    after_rules: Map<u32, Vec<u32>>,
    /// The names of both maps in a Bloom filter, which turns down most
    /// names of an element faster than a lookup in each map.
    outer: Bloom,
    /// Every name any rule tests, on any element.
    tested_names: Set<u32>,
    /// Whether some rule depends on where elements sit among siblings.
    pub structural: bool,
    /// The `@keyframes` rules by name; a later rule of a name wins.
    pub keyframes: Map<Box<str>, Arc<anim::Rule>>,
}

impl Cascade {
    /// Sorts the rules of `ua` (the user-agent sheet) and `author` sheets.
    pub fn new(ua: Sheet, author: Vec<Sheet>) -> Cascade {
        let mut c = Cascade::default();
        // Shadow trees' layers first, so they rank below the page's.
        let shadow = |s: &&Sheet| matches!(s.tree, Tree::Shadow(_));
        let inner = author.iter().filter(shadow);
        let outer = author.iter().filter(|s| !shadow(s));
        let ranks = layer_ranks(inner.chain(outer).flat_map(|s| &s.layers));
        let sheets = std::iter::once((ua, false)).chain(author.into_iter().map(|s| (s, true)));
        let mut order = 0u64;
        for (sheet, author) in sheets {
            for rule in sheet.keyframes {
                c.keyframes.insert(rule.name.clone(), rule);
            }
            for rule in sheet.rules {
                for selector in rule.selectors {
                    order += 1;
                    if !selector.never {
                        let layer = rule
                            .layer
                            .as_ref()
                            .and_then(|l| ranks.get(l))
                            .copied()
                            .unwrap_or(UNLAYERED);
                        c.add(selector, rule.decls.clone(), (author, layer), order);
                    }
                }
            }
        }
        c
    }

    fn add(
        &mut self,
        selector: Arc<Selector>,
        decls: Arc<Decls>,
        (author, layer): (bool, u16),
        order: u64,
    ) {
        let n = self.entries.len() as u32;
        let slot = Slot::of(n, &selector);
        let structural = slot.structural;
        file(
            &mut self.buckets[usize::from(selector.pseudo)],
            slot,
            &selector,
        );
        selector.outer_names(&mut |h, below, after| {
            for (reaches, map) in [
                (below, &mut self.below_rules),
                (after, &mut self.after_rules),
            ] {
                let rules = map.entry(h).or_default();
                if reaches && rules.last() != Some(&n) {
                    rules.push(n);
                }
            }
            self.outer.insert(h);
        });
        for compound in &selector.compounds {
            compound.attr_names(&mut |h| {
                self.tested_names.insert(h);
            });
        }
        self.structural |= structural;
        let key = u64::from(selector.specificity) << 32 | order;
        self.entries.push(Entry {
            selector,
            decls,
            author,
            layer,
            key,
        });
    }

    /// The rules that match `el`, in cascade order (later ones win).
    ///
    /// `tested` gets the result of every selector tried that looks at
    /// siblings or children. A look-alike sibling can share `el`'s style
    /// only if those selectors give it the same results (see [`retest`]).
    ///
    /// [`retest`]: Cascade::retest
    pub fn matched(
        &self,
        el: NodeId,
        dom: &Dom,
        ancestors: &Bloom,
        tested: &mut Vec<(u32, bool)>,
    ) -> Vec<u32> {
        self.matched_for(ELEMENT, el, dom, ancestors, tested)
    }

    /// Whether any rule styles pseudo-element `pseudo` (like `::before`).
    pub fn styles_pseudo(&self, pseudo: u8) -> bool {
        let b = &self.buckets[usize::from(pseudo)];
        !(b.names.iter().all(|m| m.is_empty()) && b.root.is_empty() && b.other.is_empty())
    }

    /// Whether `el`'s pseudo-element `pseudo` (`::before` or `::after`)
    /// may have a box: some rule for it that sets `content` matches.
    pub fn may_have_content(&self, pseudo: u8, el: NodeId, dom: &Dom, ancestors: &Bloom) -> bool {
        let content = self.content.get_or_init(|| {
            let mut content: [Buckets; 2] = Default::default();
            for (n, e) in self.entries.iter().enumerate() {
                let Some(b) = usize::from(e.selector.pseudo).checked_sub(1) else {
                    continue;
                };
                if e.decls.get().iter().any(|d| d.prop == Prop::Content) {
                    file(
                        &mut content[b],
                        Slot::of(n as u32, &e.selector),
                        &e.selector,
                    );
                }
            }
            content
        });
        let b = &content[usize::from(pseudo) - 1];
        !self
            .matched_in(b, el, dom, ancestors, &mut Vec::new())
            .is_empty()
    }

    /// The rules for `el`'s pseudo-element `pseudo` (or for `el` itself,
    /// with [`ELEMENT`]) that match, in cascade order.
    pub fn matched_for(
        &self,
        pseudo: u8,
        el: NodeId,
        dom: &Dom,
        ancestors: &Bloom,
        tested: &mut Vec<(u32, bool)>,
    ) -> Vec<u32> {
        self.matched_in(
            &self.buckets[usize::from(pseudo)],
            el,
            dom,
            ancestors,
            tested,
        )
    }

    fn matched_in(
        &self,
        b: &Buckets,
        el: NodeId,
        dom: &Dom,
        ancestors: &Bloom,
        tested: &mut Vec<(u32, bool)>,
    ) -> Vec<u32> {
        let mut found: Vec<u32> = Vec::new();
        let mut look = |list: Option<&Vec<Slot>>| {
            for slot in list.into_iter().flatten() {
                let hashes = &slot.hashes[..usize::from(slot.len)];
                let hit = hashes.iter().all(|&h| ancestors.may_contain(h))
                    && self.entries[slot.rule as usize].selector.matches(el, dom);
                if slot.structural {
                    tested.push((slot.rule, hit));
                }
                if hit {
                    found.push(slot.rule);
                }
            }
        };
        let mut key = |kind: usize, name: &str| look(b.names[kind].get(name));
        if let Some(id) = dom.id(el) {
            key(ID, id);
        }
        let mut seen: Vec<&str> = Vec::new();
        for class in dom.classes(el) {
            if !seen.contains(&class) {
                seen.push(class);
                key(CLASS, class);
            }
        }
        key(TAG, dom.name(el));
        for (name, _) in dom.attrs(el) {
            match name.bytes().any(|c| c.is_ascii_uppercase()) {
                true => key(ATTR, &name.to_ascii_lowercase()),
                false => key(ATTR, name),
            }
        }
        if dom
            .parent(el)
            .is_some_and(|p| dom.kind(p) == NodeKind::Document)
        {
            look(Some(&b.root));
        }
        look(Some(&b.other));
        found.sort_unstable_by_key(|&n| self.entries[n as usize].key);
        // A rule under two keys of the element, like `:is(.a, .b)` on an
        // element with both classes, is found twice.
        found.dedup();
        found
    }

    /// The winning value of every property, or `None` where no rule sets
    /// it, given the rules that match (from [`matched`]), the element's
    /// presentational hints and its `style=""` declarations.
    ///
    /// [`matched`]: Cascade::matched
    pub fn values<'a>(
        &'a self,
        matched: &[u32],
        hints: &'a [Decl],
        inline: &'a [Decl],
    ) -> [Option<&'a Value>; COUNT] {
        let mut values: [Option<&Value>; COUNT] = [None; COUNT];
        let mut levels = [0u32; COUNT];
        let mut put = |decl: &'a Decl, level: u32| {
            let p = decl.prop as usize;
            if level >= levels[p] {
                levels[p] = level;
                values[p] = Some(&decl.value);
            }
        };
        for &n in matched {
            let e = &self.entries[n as usize];
            for decl in e.decls.get() {
                put(decl, level(e.author, false, decl.important, e.layer));
            }
        }
        // Hints beat the user-agent sheet, being on its level but later.
        for decl in hints {
            put(decl, level(false, false, false, UNLAYERED));
        }
        for decl in inline {
            put(decl, level(true, true, decl.important, UNLAYERED));
        }
        values
    }

    /// The custom properties set on an element, weakest first, so a later
    /// one of a name wins. Same arguments as [`values`].
    ///
    /// [`values`]: Cascade::values
    pub fn vars<'a>(&'a self, matched: &[u32], inline: &'a [Var]) -> Vec<&'a Var> {
        let mut found: Vec<(u32, &Var)> = Vec::new();
        for &n in matched {
            let e = &self.entries[n as usize];
            found.extend(
                e.decls
                    .vars()
                    .iter()
                    .map(|v| (level(e.author, false, v.important, e.layer), v)),
            );
        }
        found.extend(
            inline
                .iter()
                .map(|v| (level(true, true, v.important, UNLAYERED), v)),
        );
        // Stable, so rules of one level stay in cascade order.
        found.sort_by_key(|f| f.0);
        found.into_iter().map(|f| f.1).collect()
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

    /// The names of `el` (with attribute values) that rules test on
    /// ancestors or earlier siblings, as sorted prints. [`reached`] takes
    /// two of these to find what an edit can change.
    ///
    /// [`reached`]: Cascade::reached
    pub fn outer_names(&self, el: NodeId, dom: &Dom) -> Box<[u64]> {
        let mut prints = Vec::new();
        let mut add = |h: u32, value: &str| {
            if self.outer.may_contain(h)
                && (self.below_rules.contains_key(&h) || self.after_rules.contains_key(&h))
            {
                prints.push(u64::from(h) << 32 | u64::from(bloom::hash(bloom::ATTR, value)));
            }
        };
        for (name, value) in dom.attrs(el) {
            add(bloom::hash(bloom::ATTR, name), value);
        }
        if let Some(id) = dom.id(el) {
            add(bloom::hash(bloom::ID, id), "");
        }
        for class in dom.classes(el) {
            add(bloom::hash(bloom::CLASS, class), "");
        }
        prints.sort_unstable();
        prints.dedup();
        prints.into()
    }

    /// The elements that may match differently after `el`'s outer names
    /// went from `old` to `new` (see [`outer_names`]). For each rule that
    /// tests a changed name on an ancestor or a sibling, these are the
    /// elements below `el` (or after it, and below those) that have the
    /// names the rule's last part needs. This is how Firefox's Stylo
    /// keeps a class edit on `<body>` from restyling the whole page.
    ///
    /// [`outer_names`]: Cascade::outer_names
    pub fn reached(&self, el: NodeId, dom: &Dom, old: &[u64], new: &[u64]) -> Vec<NodeId> {
        let gone = old.iter().filter(|p| new.binary_search(p).is_err());
        let came = new.iter().filter(|p| old.binary_search(p).is_err());
        let mut below = Vec::new();
        let mut after = Vec::new();
        for h in gone.chain(came).map(|p| (p >> 32) as u32) {
            below.extend(self.below_rules.get(&h).into_iter().flatten());
            after.extend(self.after_rules.get(&h).into_iter().flatten());
        }
        let fits = |rules: &mut Vec<u32>, n: NodeId| {
            dom.kind(n) == NodeKind::Element
                && rules
                    .iter()
                    .any(|&r| self.entries[r as usize].selector.compounds[0].names_match(n, dom))
        };
        let mut found = Vec::new();
        for (rules, roots) in [
            (&mut below, vec![el]),
            (
                &mut after,
                std::iter::successors(dom.next_sibling(el), |&s| dom.next_sibling(s)).collect(),
            ),
        ] {
            rules.sort_unstable();
            rules.dedup();
            if rules.is_empty() {
                continue;
            }
            for root in roots {
                let subtree = std::iter::once(root).filter(|&r| r != el);
                found.extend(
                    subtree
                        .chain(dom.descendants(root))
                        .filter(|&n| fits(rules, n)),
                );
            }
        }
        found
    }
}

/// The rank of rules in no layer: above every layer.
const UNLAYERED: u16 = u16::MAX;

/// Ranks layers by their full dotted names, in the order they were first
/// named. A layer's own rules rank above the layers inside it, as if
/// they were in one more layer named last.
fn layer_ranks<'a>(names: impl Iterator<Item = &'a Arc<str>>) -> Map<Arc<str>, u16> {
    // The place of each layer among its siblings, by first mention.
    let mut place: Map<&str, u16> = Map::default();
    let mut children: Map<&str, u16> = Map::default();
    let mut all = Vec::new();
    for name in names {
        let ends = name.match_indices('.').map(|(i, _)| i).chain([name.len()]);
        for end in ends {
            let (parent, path) = (
                name[..end].rsplit_once('.').map_or("", |p| p.0),
                &name[..end],
            );
            if !place.contains_key(path) {
                let n = children.entry(parent).or_default();
                place.insert(path, *n);
                *n += 1;
            }
        }
        all.push(name);
    }
    let key = |name: &str| {
        let ends = name.match_indices('.').map(|(i, _)| i).chain([name.len()]);
        let mut k: Vec<u16> = ends.map(|end| place[&name[..end]]).collect();
        k.push(u16::MAX);
        k
    };
    all.sort_by_cached_key(|n| key(n));
    all.dedup();
    let top = usize::from(UNLAYERED - 1);
    all.into_iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), i.min(top) as u16))
        .collect()
}

/// Where a declaration stands in the cascade: its level (see the top of
/// this file, 1 weakest to 6) in the high bits, its layer's rank in the low ones. For
/// `!important` the layer order turns around.
fn level(author: bool, inline: bool, important: bool, layer: u16) -> u32 {
    let layer = if important { UNLAYERED - layer } else { layer };
    let level: u32 = match (important, author, inline) {
        (false, false, _) => 1,
        (false, true, false) => 2,
        (false, true, true) => 3,
        (true, true, false) => 4,
        (true, true, true) => 5,
        (true, false, _) => 6,
    };
    level << 16 | u32::from(layer)
}
