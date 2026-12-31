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

use crate::anim;
use crate::bloom::{self, Bloom};
use crate::props::{COUNT, Prop};
use crate::selector::{ELEMENT, Selector};
use crate::sheet::{Decl, Decls, Query, Sheet, UNLAYERED};
use crate::values::{Value, Wide};
use crate::vars::Custom;
use prism_core::{Map, Set};
use prism_dom::{Atom, Dom, NodeId, NodeKind};
use std::sync::Arc;

struct Entry {
    selector: Arc<Selector>,
    decls: Arc<Decls>,
    author: bool,
    /// Whether its last compound needs only the name it is sorted under,
    /// which every element that finds it there has.
    one_name: bool,
    /// Whether the selector looks at siblings or children.
    structural: bool,
    /// The rank of its `@layer`, with 255 for rules in no layer, then
    /// specificity, then rule order, so one number sorts matches into
    /// cascade order.
    key: u64,
    /// The `@container` condition the rule is under, if any.
    container: Option<Arc<Query>>,
    /// Its [`crate::sheet::Rule::layer`].
    layer: u32,
    /// Its sheet left the page.
    gone: bool,
}

/// A sheet of the page, and where its rules are among all of them.
struct Placed {
    sheet: Sheet,
    entries: std::ops::Range<usize>,
}

/// What the rules make of one name on the page (see [`Cascade::name`]).
#[derive(Clone, Copy)]
pub(crate) struct Name {
    /// Its hash, as [`bloom::hash`] gives it.
    pub hash: u32,
    /// Whether some rule tests it on an ancestor or an earlier sibling.
    pub outer: bool,
    /// For attributes: [`Cascade::tests_attr`].
    pub tested: bool,
}

/// The names looked at so far in one pass, by atom and kind. A page uses
/// the same few names on thousands of elements.
pub(crate) type Names = Map<u64, Name>;

/// The rank of rules outside every layer: above all layers.
const TOP: u8 = 255;

/// Rules sorted by the most telling part of their last compound.
#[derive(Default)]
struct Buckets {
    by_id: Map<Box<str>, Vec<u32>>,
    by_class: Map<Box<str>, Vec<u32>>,
    by_tag: Map<Box<str>, Vec<u32>>,
    other: Vec<u32>,
}

/// Every rule of every sheet, sorted into buckets.
#[derive(Default)]
pub(crate) struct Cascade {
    entries: Vec<Entry>,
    /// The sheets the rules are from, weakest first; the first is the
    /// user-agent sheet.
    sheets: Vec<Placed>,
    /// The rules, by the most telling part of their last compound. Rules
    /// for `::before` and `::after` boxes are in with the rest, so one
    /// look finds both kinds.
    buckets: Buckets,
    /// Whether some rule styles `::before` or `::after` boxes.
    pub has_pseudo: bool,
    /// For each name (id, class, attribute) that some rule tests on an
    /// ancestor, or on an earlier sibling: those rules. Changing such a
    /// name on an element can change the style of elements below it, or
    /// after it.
    below_rules: Map<u32, Vec<u32>>,
    after_rules: Map<u32, Vec<u32>>,
    /// The names of both maps in a Bloom filter, which turns down most
    /// names of an element faster than a lookup in each map.
    outer: Bloom,
    /// The rules that say how the shapes of a picture (SVG) are painted.
    painted: Vec<u32>,
    /// The rules that ask what the mouse or the keyboard does to elements.
    states: Vec<u32>,
    /// Every name any rule tests, on any element.
    tested_names: Set<u32>,
    /// Whether some rule depends on where elements sit among siblings.
    pub structural: bool,
    /// The `@keyframes` rules by name; a later rule of a name wins.
    pub keyframes: Map<Box<str>, Arc<anim::Rule>>,
    /// The fonts the sheets bring along.
    pub faces: Vec<Arc<crate::FontFace>>,
    /// The custom properties `@property` rules register.
    pub registered: crate::vars::Registered,
    /// Whether some rule is under `@container`, or some sheet uses
    /// container units: either way styles need the sizes of containers.
    pub has_container: bool,
}

impl Cascade {
    /// Goes over to these sheets. Those it has already stay as they are, so
    /// a page that adds one more to its many pays for that one only.
    pub fn change(&mut self, ua: Sheet, author: Vec<Sheet>) {
        let left: usize = self.entries.iter().filter(|e| e.gone).count();
        if self.sheets.is_empty() || left * 2 > self.entries.len() {
            *self = Cascade::default();
            // Attributes that give presentational hints change the style as
            // much as attributes that rules test.
            for name in crate::hints::NAMES {
                self.tested_names.insert(bloom::hash(bloom::ATTR, name));
            }
        }
        let mut old: Vec<Option<Placed>> = std::mem::take(&mut self.sheets)
            .into_iter()
            .map(Some)
            .collect();
        for (i, sheet) in std::iter::once(ua).chain(author).enumerate() {
            // The user-agent sheet stays the first.
            let mut among = old.iter_mut().skip(usize::from(i > 0));
            let same = among.find(|o| {
                o.as_ref()
                    .is_some_and(|o| Arc::ptr_eq(&o.sheet.rules, &sheet.rules))
            });
            let entries = match same.and_then(Option::take) {
                Some(had) => had.entries,
                None => self.add_sheet(&sheet, i > 0),
            };
            self.sheets.push(Placed { sheet, entries });
        }
        for gone in old.into_iter().flatten() {
            for e in &mut self.entries[gone.entries] {
                e.gone = true;
            }
        }
        self.put_in_order();
    }

    fn add_sheet(&mut self, sheet: &Sheet, author: bool) -> std::ops::Range<usize> {
        let from = self.entries.len();
        for rule in sheet.rules.iter() {
            for selector in rule.selectors.iter().filter(|s| !s.never) {
                self.add(selector.clone(), rule.decls.clone(), author);
                let e = self.entries.last_mut().expect("just added");
                e.container.clone_from(&rule.container);
                e.layer = rule.layer;
            }
        }
        from..self.entries.len()
    }

    /// Works out what depends on all the sheets and their order.
    fn put_in_order(&mut self) {
        self.keyframes.clear();
        self.faces.clear();
        self.registered = Default::default();
        self.has_container = false;
        let ranks = layer_ranks(self.sheets.iter().map(|s| &s.sheet.layers[..]));
        let mut order = 0u64;
        for (placed, ranks) in self.sheets.iter().zip(ranks) {
            let sheet = &placed.sheet;
            for rule in &sheet.keyframes {
                self.keyframes.insert(rule.name.clone(), rule.clone());
            }
            self.faces.extend(sheet.faces.iter().cloned());
            self.has_container |= sheet.container_units;
            for (name, initial, inherits) in sheet.properties.iter().cloned() {
                self.registered.insert(name, initial, inherits);
            }
            for e in &mut self.entries[placed.entries.clone()] {
                order += 1;
                let rank = match e.layer {
                    UNLAYERED => TOP,
                    l => ranks[l as usize],
                };
                e.key = u64::from(rank) << 56 | u64::from(e.selector.packed()) << 32 | order;
                self.has_container |= e.container.is_some();
            }
        }
    }

    fn add(&mut self, selector: Arc<Selector>, decls: Arc<Decls>, author: bool) {
        let n = self.entries.len() as u32;
        let subject = &selector.compounds[0];
        self.has_pseudo |= selector.pseudo != ELEMENT;
        let b = &mut self.buckets;
        let bucket = match (&subject.id, subject.classes.first(), &subject.tag) {
            (Some(id), ..) => b.by_id.entry(id.clone()).or_default(),
            (_, Some(class), _) => b.by_class.entry(class.clone()).or_default(),
            (_, _, Some(tag)) => b.by_tag.entry(tag.clone()).or_default(),
            _ => &mut b.other,
        };
        bucket.push(n);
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
        if author && selector.pseudo == ELEMENT && decls.paints() {
            self.painted.push(n);
        }
        if selector.has_state() {
            self.states.push(n);
        }
        let one_name = subject.one_name();
        let structural = selector.structural();
        self.structural |= structural;
        self.entries.push(Entry {
            selector,
            decls,
            author,
            one_name,
            structural,
            key: 0,
            container: None,
            layer: UNLAYERED,
            gone: false,
        });
    }

    /// What the rules say of how `el`, a shape of a picture, is painted:
    /// names and values as they are written, later ones win.
    pub fn painted(&self, el: NodeId, dom: &Dom) -> Vec<(&str, &str)> {
        let rules = self.painted.iter().map(|&n| &self.entries[n as usize]);
        let mut found: Vec<&Entry> = rules
            .filter(|e| !e.gone && e.selector.matches(el, dom))
            .collect();
        found.sort_by_key(|e| e.key);
        found.iter().flat_map(|e| e.decls.written()).collect()
    }

    /// Whether some rule looks at the state of an element like `el`.
    pub fn asks_state(&self, el: NodeId, dom: &Dom) -> bool {
        let mut rules = self.states.iter().map(|&n| &self.entries[n as usize]);
        rules.any(|e| !e.gone && e.selector.asks_state(el, dom))
    }

    /// The `@container` condition of rule `n`, if it has one.
    pub fn container_of(&self, n: u32) -> Option<&Query> {
        self.entries[n as usize].container.as_deref()
    }

    /// The rules that match `el`, in cascade order (later ones win).
    /// Matching rules for its `::before` and `::after` boxes go in
    /// `pseudos`, in no order.
    ///
    /// `tested` gets the result of every selector tried that looks at
    /// siblings or children, but for those `ancestors` rules out. A look-alike sibling can share `el`'s style
    /// only if those selectors give it the same results (see [`retest`]).
    ///
    /// [`retest`]: Cascade::retest
    pub fn matched(
        &self,
        el: NodeId,
        dom: &Dom,
        ancestors: &Bloom,
        tested: &mut Vec<(u32, bool)>,
        pseudos: &mut Vec<u32>,
    ) -> Vec<u32> {
        let b = &self.buckets;
        let mut found: Vec<u32> = Vec::new();
        let mut look = |list: Option<&Vec<u32>>| {
            for &n in list.into_iter().flatten() {
                let e = &self.entries[n as usize];
                // A sibling has the same ancestors, so a rule they turn down
                // needs no noting in `tested`.
                if e.gone || !e.selector.may_match_below(ancestors) {
                    continue;
                }
                let hit = match e.one_name {
                    true => e.selector.matches_named(el, dom),
                    false => e.selector.matches(el, dom),
                };
                if e.structural {
                    tested.push((n, hit));
                }
                match (hit, e.selector.pseudo) {
                    (false, _) => {}
                    (true, ELEMENT) => found.push(n),
                    (true, _) => pseudos.push(n),
                }
            }
        };
        if let Some(id) = dom.id(el) {
            look(b.by_id.get(id));
        }
        let mut seen: Vec<&str> = Vec::new();
        for class in dom.classes(el) {
            if !seen.contains(&class) {
                seen.push(class);
                look(b.by_class.get(class));
            }
        }
        look(b.by_tag.get(dom.name(el)));
        look(Some(&b.other));
        found.sort_unstable_by_key(|&n| self.entries[n as usize].key);
        found
    }

    /// The winning value of every property, or `None` where no rule sets
    /// it, given the rules that match (from [`matched`]), the element's
    /// presentational hints (which come before every author rule) and its
    /// `style=""` declarations.
    ///
    /// [`matched`]: Cascade::matched
    pub fn values<'a>(
        &'a self,
        matched: &[u32],
        hints: &'a [Decl],
        inline: &'a [Decl],
    ) -> ([Option<&'a Value>; COUNT], Vec<&'a Custom>) {
        let mut values: [Option<&Value>; COUNT] = [None; COUNT];
        let mut levels = [0u16; COUNT];
        let mut customs = Vec::new();
        let mut reverted = false;
        let mut put = |decl: &'a Decl, level: u16| {
            match &decl.value {
                Value::Custom(c) => {
                    customs.push((level, &**c));
                    return;
                }
                Value::Wide(Wide::Revert) => reverted = true,
                _ => {}
            }
            let p = decl.prop as usize;
            if level >= levels[p] {
                levels[p] = level;
                values[p] = Some(&decl.value);
            }
        };
        // Hints come before every author rule, those in layers too.
        for decl in hints {
            put(decl, level(true, false, false, 0));
        }
        for &n in matched {
            let e = &self.entries[n as usize];
            for decl in e.decls.get() {
                put(
                    decl,
                    level(e.author, false, decl.important, (e.key >> 56) as u8),
                );
            }
        }
        for decl in inline {
            put(decl, level(true, true, decl.important, TOP));
        }
        if reverted {
            self.revert(matched, &mut values, &levels);
        }
        // Weakest first, in order within a level, so the last one of a
        // name wins.
        customs.sort_by_key(|c| c.0);
        (values, customs.into_iter().map(|c| c.1).collect())
    }

    /// Puts the browser sheet's value where an author's `revert` won, or
    /// none where that sheet sets nothing (CSS Cascade 4, section 7.3.3).
    fn revert<'a>(&'a self, matched: &[u32], values: &mut [Option<&'a Value>], levels: &[u16]) {
        for p in 0..values.len() {
            // Levels 2 to 5 are the author's (see `level`).
            if values[p] != Some(&Value::Wide(Wide::Revert)) || !(2..6).contains(&(levels[p] >> 8))
            {
                continue;
            }
            values[p] = matched
                .iter()
                .map(|&n| &self.entries[n as usize])
                .filter(|e| !e.author)
                .flat_map(|e| e.decls.get())
                .rfind(|d| d.prop as usize == p && !d.important)
                .map(|d| &d.value);
        }
    }

    /// Which box rule `n` styles: [`ELEMENT`], or a pseudo-element's.
    pub fn pseudo_of(&self, n: u32) -> u8 {
        self.entries[n as usize].selector.pseudo
    }

    /// The cascade order of rule `n`.
    pub fn key(&self, n: u32) -> u64 {
        self.entries[n as usize].key
    }

    /// Whether one of the `matched` rules sets `prop`.
    pub fn sets(&self, matched: &[u32], prop: Prop) -> bool {
        matched.iter().any(|&n| {
            let decls = self.entries[n as usize].decls.get();
            decls.iter().any(|d| d.prop == prop)
        })
    }

    /// Whether the selectors in `tested` give `el` the same results.
    pub fn retest(&self, tested: &[(u32, bool)], el: NodeId, dom: &Dom) -> bool {
        tested
            .iter()
            .all(|&(n, hit)| self.entries[n as usize].selector.matches(el, dom) == hit)
    }

    /// Whether some rule tests the attribute `name`. Elements that differ
    /// only in attributes no rule tests always get the same style.
    fn tests_attr(&self, name: &str) -> bool {
        matches!(name, "id" | "class" | "style")
            || self.tested_names.contains(&bloom::hash(bloom::ATTR, name))
    }

    /// The names of `el` (with attribute values) that rules test on
    /// ancestors or earlier siblings, as sorted prints. [`reached`] takes
    /// two of these to find what an edit can change.
    ///
    /// [`reached`]: Cascade::reached
    pub fn outer_names(&self, el: NodeId, dom: &Dom, names: &mut Names) -> Box<[u64]> {
        let words = dom.words();
        let mut prints = Vec::new();
        let mut add = |name: Name, value: &str| {
            if name.outer {
                let value = bloom::hash(bloom::ATTR, value);
                prints.push(u64::from(name.hash) << 32 | u64::from(value));
            }
        };
        for &(name, value) in dom.attr_atoms(el) {
            add(self.name(bloom::ATTR, name, dom, names), words.get(value));
        }
        if let Some(id) = dom.id_atom(el) {
            add(self.name(bloom::ID, id, dom, names), "");
        }
        for &class in dom.class_atoms(el) {
            add(self.name(bloom::CLASS, class, dom, names), "");
        }
        let state = dom.state(el);
        if state != 0 {
            let hash = bloom::hash(bloom::ATTR, crate::selector::STATE);
            prints.push(u64::from(hash) << 32 | u64::from(state));
        }
        prints.sort_unstable();
        prints.dedup();
        prints.into()
    }

    /// What the rules make of the page's word `atom` as a name of `kind`,
    /// worked out once and kept in `names`.
    pub fn name(&self, kind: u8, atom: Atom, dom: &Dom, names: &mut Names) -> Name {
        let key = u64::from(atom.number()) << 2 | u64::from(kind);
        *names.entry(key).or_insert_with(|| {
            let word = dom.words().get(atom);
            let hash = bloom::hash(kind, word);
            Name {
                hash,
                outer: self.outer.may_contain(hash)
                    && (self.below_rules.contains_key(&hash)
                        || self.after_rules.contains_key(&hash)),
                tested: kind == bloom::ATTR && self.tests_attr(word),
            }
        })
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

/// The cascade level of a declaration: 1 (weakest) to 6 in the high
/// byte, and its layer's rank in the low one. `!important` turns the
/// layers' order around, so an earlier layer's wins (CSS Cascade 5,
/// section 6.4.3).
fn level(author: bool, inline: bool, important: bool, rank: u8) -> u16 {
    let base: u16 = match (important, author, inline) {
        (false, false, _) => 1,
        (false, true, false) => 2,
        (false, true, true) => 3,
        (true, true, false) => 4,
        (true, true, true) => 5,
        (true, false, _) => 6,
    };
    base << 8 | u16::from(if important { TOP - rank } else { rank })
}

/// Each sheet's layers' ranks, from 0 (weakest). Layers are ranked across
/// all the sheets by where each is first named, and a layer's own rules
/// come after those of the layers inside it, so `a.b` ranks below `a`
/// (CSS Cascade 5, section 6.4.2). Past 254 layers the rest share the top
/// rank.
fn layer_ranks<'a>(sheets: impl Iterator<Item = &'a [Box<str>]>) -> Vec<Vec<u8>> {
    let sheets: Vec<_> = sheets.collect();
    // Every name once, in order of first mention.
    let mut names: Vec<&str> = Vec::new();
    for name in sheets.iter().flat_map(|s| s.iter()) {
        if !names.contains(&&**name) {
            names.push(name);
        }
    }
    // Inner layers before the layer they are in; otherwise first named
    // first. A layer's place: its parent's children, in order, then it.
    fn visit<'n>(parent: Option<&str>, names: &[&'n str], out: &mut Vec<&'n str>) {
        for &name in names {
            let own_parent = name.rfind('.').map(|i| &name[..i]);
            if own_parent == parent {
                visit(Some(name), names, out);
                out.push(name);
            }
        }
    }
    let mut ordered = Vec::new();
    visit(None, &names, &mut ordered);
    sheets
        .iter()
        .map(|s| {
            s.iter()
                .map(|n| {
                    ordered
                        .iter()
                        .position(|o| *o == &**n)
                        .unwrap_or(0)
                        .min(254) as u8
                })
                .collect()
        })
        .collect()
}
