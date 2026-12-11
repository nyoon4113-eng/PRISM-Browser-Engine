// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The styler: works out every element's style and writes it into the
//! Tiny DOM's style column.
//!
//! An element's style depends on its parent's, so the page is styled one
//! level at a time: the root, then its children, then theirs. All the
//! elements of one level are independent of each other, so each level is
//! one job for prism-core's Beam Router, which splits it into beams across
//! the cores.
//!
//! Workers only read. They put their results in a list, and the main
//! thread writes them into the page between levels, so no two threads
//! ever write the same thing.

use crate::bloom::{self, Bloom};
use crate::cascade::Cascade;
use crate::hasher::{Fx, Map};
use crate::props::Prop;
use crate::sheet::{Decl, Declarations, Sheet};
use crate::style::{ComputedStyle, Env};
use prism_core::{Beam, Kind, Priority, Route, Router};
use prism_dom::{Dom, LAYOUT, NodeId, NodeKind, STYLE};
use std::collections::BTreeMap;
use std::collections::hash_map::Entry;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::{Arc, Mutex, RwLock};

/// PRISM's built-in style sheet: `display: block` for `div` and so on.
const UA_SHEET: &str = include_str!("ua.css");

/// How many recent elements each beam remembers for style sharing.
const SHARE_CANDIDATES: usize = 8;

/// What a styling pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    /// Elements whose style was worked out.
    pub styled: usize,
    /// Of those, how many reused a sibling's style instead of matching
    /// rules (style sharing).
    pub shared: usize,
    /// Of those, how many ended up with a different style than before.
    pub changed: usize,
    /// Distinct style records the page uses so far.
    pub records: usize,
}

/// Works out styles for pages, on one thread or on beams.
pub struct Styler {
    shared: Arc<Shared>,
    /// `None` runs every level on the calling thread.
    router: Option<Router>,
}

/// What the workers can see.
struct Shared {
    state: RwLock<State>,
    out: Mutex<Vec<Styled>>,
}

struct State {
    /// The page, moved in for the length of a pass.
    dom: Dom,
    cascade: Cascade,
    env: Env,
    /// Style records by number. The style column holds these numbers.
    records: Vec<Arc<ComputedStyle>>,
    /// Record numbers by the hash of their style.
    numbers: Map<u64, u32>,
    /// Per node: the Bloom filter of names on it and its ancestors, which
    /// its children match against.
    filters: Vec<Bloom>,
    /// Per node: its [`Cascade::outer_names`] when it was last styled.
    outer: Vec<Box<[u64]>>,
    /// Per node: a fingerprint of its element children, to see whether
    /// they changed since it was last styled.
    kids: Vec<u64>,
    /// The elements of the level being styled.
    level: Vec<NodeId>,
    /// A hash of the page's `<style>` sheets, to see whether they changed.
    sheets: u64,
}

/// A recently styled element whose style a look-alike sibling may reuse.
struct Candidate {
    node: NodeId,
    style: Arc<ComputedStyle>,
    hash: u64,
    /// The results of the selectors it tried that look at siblings.
    tested: Vec<(u32, bool)>,
}

/// Styles a worker has computed, by parent record and matched rules.
/// Cousins (children of look-alike parents) that match the same rules
/// get the same style, so they skip computing it.
type Cache = Map<(u32, Vec<u32>), (Arc<ComputedStyle>, u64)>;

/// One worker result.
struct Styled {
    node: NodeId,
    style: Arc<ComputedStyle>,
    /// The style's hash, to find an equal record quickly.
    hash: u64,
    /// The Bloom filter its children will use.
    filter: Bloom,
    outer: Box<[u64]>,
    shared: bool,
}

impl Styler {
    /// A styler. With `beams`, each level is split into beams by a
    /// prism-core Router; without, everything runs on the calling thread.
    pub fn new(beams: bool) -> Styler {
        let env = Env {
            root_font_size: 16.0,
            viewport: (1280.0, 800.0),
        };
        let shared = Arc::new(Shared {
            state: RwLock::new(State {
                dom: Dom::new(),
                cascade: Cascade::default(),
                env,
                records: Vec::new(),
                numbers: Map::default(),
                filters: Vec::new(),
                outer: Vec::new(),
                kids: Vec::new(),
                level: Vec::new(),
                sheets: 0,
            }),
            out: Mutex::default(),
        });
        let router = beams.then(|| {
            let worker = shared.clone();
            Router::new(vec![Kind {
                name: "style",
                guess_ns: 2_000.0,
                gpu: false,
                run: Arc::new(move |items| worker.run(items)),
            }])
        });
        Styler { shared, router }
    }

    /// Reads the page's `<style>` elements and styles every element.
    pub fn style_page(&mut self, dom: &mut Dom) -> Report {
        let width = self.read().env.viewport.0;
        let texts = sheet_texts(dom, width);
        let sheets = texts.iter().map(|t| Sheet::parse(t, width)).collect();
        let report = self.style_with(dom, sheets);
        self.write().sheets = hash_of(&texts);
        report
    }

    /// Styles every element with these author sheets instead of the page's
    /// own `<style>` elements.
    pub fn style_with(&mut self, dom: &mut Dom, author: Vec<Sheet>) -> Report {
        let seeds = {
            let mut st = self.write();
            let width = st.env.viewport.0;
            st.cascade = Cascade::new(Sheet::parse(UA_SHEET, width), author);
            st.env.root_font_size = 16.0;
            st.resize(dom.node_count());
            let initial = Arc::new(ComputedStyle::initial(&st.env));
            let n = st.number(&initial, hash_of(&initial));
            dom.set_style(Dom::ROOT, n);
            st.filters[0] = Bloom::default();
            elements(dom, Dom::ROOT).map(|el| (el, true)).collect()
        };
        self.run_levels(dom, seeds)
    }

    /// Restyles only what changed since the page's change flags were last
    /// cleared: elements flagged [`STYLE`], and the elements those changes
    /// reach. Leaves the flags for the later stages to see and clear.
    pub fn restyle(&mut self, dom: &mut Dom) -> Report {
        let mut stale = Vec::new();
        let mut sheet_changed = false;
        dom.for_each_stale(STYLE | LAYOUT, |n| {
            let style_el = |n: NodeId| dom.kind(n) == NodeKind::Element && dom.name(n) == "style";
            sheet_changed |= style_el(n) || dom.parent(n).is_some_and(style_el);
            if dom.dirty(n) & STYLE != 0 {
                stale.push(n);
            }
        });
        // A new sheet means new rules for every element. An edit that
        // leaves the sheets as they were (like a class on `<style>`) does not.
        if sheet_changed {
            let st = self.read();
            if hash_of(&sheet_texts(dom, st.env.viewport.0)) != st.sheets {
                drop(st);
                return self.style_page(dom);
            }
        }
        let seeds = {
            let mut st = self.write();
            st.resize(dom.node_count());
            let mut seeds = Vec::new();
            for &n in &stale {
                if dom.kind(n) == NodeKind::Document {
                    seeds.extend(elements(dom, n).map(|el| (el, true)));
                    continue;
                }
                if dom.kind(n) != NodeKind::Element {
                    continue;
                }
                let parent_stale = dom.parent(n).is_some_and(|p| dom.dirty(p) & STYLE != 0);
                let moved = dom.style(n).is_none() || parent_stale;
                seeds.push((n, moved));
                let names = st.cascade.outer_names(n, dom);
                let reached = st.cascade.reached(n, dom, &st.outer[n.index()], &names);
                if names != st.outer[n.index()] {
                    st.refresh_filters(n, dom);
                }
                seeds.extend(reached.into_iter().map(|el| (el, false)));
                // Rules like `:first-child` need the children again only
                // if the list of children changed.
                if st.cascade.structural && kids_print(dom, n) != st.kids[n.index()] {
                    seeds.extend(elements(dom, n).map(|el| (el, false)));
                }
            }
            seeds
        };
        self.run_levels(dom, seeds)
    }

    /// The computed style of a node, once it has been styled.
    pub fn style_of(&self, dom: &Dom, node: NodeId) -> Option<Arc<ComputedStyle>> {
        Some(self.read().records[dom.style(node)? as usize].clone())
    }

    /// The style record with this number, as stored in the style column.
    pub fn record(&self, number: u32) -> Arc<ComputedStyle> {
        self.read().records[number as usize].clone()
    }

    /// Sets the window size, for `vw`, `vh` and `@media`. Takes effect
    /// at the next [`Styler::style_page`].
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.write().env.viewport = (width, height);
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.shared.state.read().expect("a style worker panicked")
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        self.shared.state.write().expect("a style worker panicked")
    }

    /// Styles `seeds` level by level, and whatever their changes reach.
    /// A seed marked `true` has its whole subtree restyled.
    fn run_levels(&mut self, dom: &mut Dom, seeds: Vec<(NodeId, bool)>) -> Report {
        let mut report = Report::default();
        let mut by_depth: BTreeMap<usize, Map<NodeId, bool>> = BTreeMap::new();
        for (node, force) in seeds {
            let depth = std::iter::successors(dom.parent(node), |&p| dom.parent(p)).count();
            *by_depth.entry(depth).or_default().entry(node).or_default() |= force;
        }
        std::mem::swap(&mut self.write().dom, dom);
        while let Some((depth, todo)) = by_depth.pop_first() {
            let mut level: Vec<(NodeId, bool)> = todo.into_iter().collect();
            level.sort_unstable();
            let forced: Map<NodeId, bool> = level.iter().copied().collect();
            self.write().level = level.iter().map(|l| l.0).collect();
            let len = level.len() as u32;
            let beam = Beam::new(0, Priority::Now, 0..len);
            match &mut self.router {
                // A level too small to be worth another core (the router
                // would merge it) runs right here.
                Some(router) if router.decide(&beam) != Route::Merge => {
                    router.submit(beam);
                    router.wait();
                }
                _ => self.shared.run(0..len),
            }
            let results =
                std::mem::take(&mut *self.shared.out.lock().expect("a style worker panicked"));
            let mut st = self.write();
            let mut next: Map<NodeId, bool> = Map::default();
            for done in results {
                let reach = st.apply(&done, &mut report);
                let force = forced[&done.node] || reach == Reach::All;
                for child in elements(&st.dom, done.node) {
                    let borrows = || {
                        st.dom
                            .style(child)
                            .is_some_and(|n| st.records[n as usize].borrows_parent)
                    };
                    if force || reach == Reach::Children || (reach == Reach::Borrowers && borrows())
                    {
                        *next.entry(child).or_default() |= force;
                    }
                }
            }
            if !next.is_empty() {
                let below = by_depth.entry(depth + 1).or_default();
                for (node, force) in next {
                    *below.entry(node).or_default() |= force;
                }
            }
        }
        let mut st = self.write();
        std::mem::swap(&mut st.dom, dom);
        report.records = st.records.len();
        report
    }
}

/// How far a change to one element's style reaches below it.
#[derive(PartialEq, Eq)]
enum Reach {
    None,
    /// Children that took a not-inherited value with `inherit`.
    Borrowers,
    Children,
    /// The whole subtree.
    All,
}

impl Shared {
    /// A worker's job: style the level's elements in `items`.
    fn run(&self, items: Range<u32>) {
        let st = self.state.read().expect("the styler panicked");
        let mut out = Vec::with_capacity(items.len());
        let mut recent: Vec<Candidate> = Vec::new();
        let mut cache = Cache::default();
        let mut tested = Vec::new();
        for &el in &st.level[items.start as usize..items.end as usize] {
            let (filter, outer) = st.names(el);
            if let Some(c) = recent.iter().find(|c| st.can_share(c, el)) {
                out.push(Styled {
                    node: el,
                    style: c.style.clone(),
                    hash: c.hash,
                    filter,
                    outer,
                    shared: true,
                });
                continue;
            }
            let (style, hash) = st.style_one(el, &mut cache, &mut tested);
            if recent.len() == SHARE_CANDIDATES {
                recent.remove(0);
            }
            recent.push(Candidate {
                node: el,
                style: style.clone(),
                hash,
                tested: tested.clone(),
            });
            out.push(Styled {
                node: el,
                style,
                hash,
                filter,
                outer,
                shared: false,
            });
        }
        self.out
            .lock()
            .expect("a style worker panicked")
            .extend(out);
    }
}

impl State {
    fn resize(&mut self, nodes: usize) {
        self.filters.resize(nodes, Bloom::default());
        self.outer.resize(nodes, Box::default());
        self.kids.resize(nodes, 0);
    }

    /// Style sharing: `el` can take a recent element's style if both have
    /// the same parent and tag, and the same values for every attribute a
    /// rule could test (`id`, `class`, `style` and those named in
    /// attribute selectors). Then every rule matches both the same way,
    /// except rules that look at siblings or children, so those few are
    /// tried again on `el`.
    fn can_share(&self, c: &Candidate, el: NodeId) -> bool {
        let dom = &self.dom;
        let parent = dom.parent(el).expect("styled elements are in the page");
        let tested = |n: NodeId| {
            dom.attrs(n)
                .filter(|(name, _)| self.cascade.tests_attr(name))
        };
        dom.parent(c.node) == Some(parent)
            && dom.name(c.node) == dom.name(el)
            && tested(c.node).eq(tested(el))
            && self
                .cascade
                .retest(&c.tested, el, dom, &self.filters[parent.index()])
    }

    /// Matches and computes one element's style, and gives its hash.
    /// Puts the results of the selectors tried that look at siblings or
    /// children in `tested`, which it clears first (one list is reused,
    /// so it does not grow anew for every element).
    fn style_one(
        &self,
        el: NodeId,
        cache: &mut Cache,
        tested: &mut Vec<(u32, bool)>,
    ) -> (Arc<ComputedStyle>, u64) {
        let dom = &self.dom;
        let parent = dom.parent(el).expect("styled elements are in the page");
        let parent_n = dom.style(parent).expect("parents are styled first");
        let root = dom.kind(parent) == NodeKind::Document;
        tested.clear();
        let ancestors = &self.filters[parent.index()];
        let matched = self.cascade.matched(el, dom, ancestors, tested);
        let compute = |matched: &[u32], inline: &[Decl]| {
            let declared = self.cascade.values(matched, inline);
            let parent_style = &self.records[parent_n as usize];
            let style = Arc::new(ComputedStyle::compute(
                &declared,
                parent_style,
                root,
                &self.env,
            ));
            let hash = hash_of(&style);
            (style, hash)
        };
        let (style, hash) = match dom.attr(el, "style") {
            Some(text) => compute(&matched, &Declarations::parse(text).0),
            // The cache does not tell the root from other elements, and
            // there is only one root anyway.
            None if root => compute(&matched, &[]),
            None => match cache.entry((parent_n, matched)) {
                Entry::Occupied(e) => e.get().clone(),
                Entry::Vacant(e) => {
                    let done = compute(&e.key().1, &[]);
                    e.insert(done).clone()
                }
            },
        };
        (style, hash)
    }

    /// The Bloom filter `el`'s children use, and its outer names.
    fn names(&self, el: NodeId) -> (Bloom, Box<[u64]>) {
        let filter = filter_of(&self.filters, el, &self.dom);
        (filter, self.cascade.outer_names(el, &self.dom))
    }

    /// After an edit to `el`'s tag, id or classes, brings the Bloom
    /// filters below it up to date, so restyled elements down there see
    /// the new names.
    fn refresh_filters(&mut self, el: NodeId, dom: &Dom) {
        if filter_of(&self.filters, el, dom) == self.filters[el.index()] {
            return;
        }
        for n in std::iter::once(el).chain(dom.descendants(el)) {
            if dom.kind(n) == NodeKind::Element {
                self.filters[n.index()] = filter_of(&self.filters, n, dom);
            }
        }
    }

    /// Gives a style its record number, reusing the number of an equal one.
    fn number(&mut self, style: &Arc<ComputedStyle>, hash: u64) -> u32 {
        if let Some(&n) = self.numbers.get(&hash) {
            let known = &self.records[n as usize];
            if Arc::ptr_eq(known, style) || known == style {
                return n;
            }
        }
        let n = self.records.len() as u32;
        self.records.push(style.clone());
        self.numbers.entry(hash).or_insert(n);
        n
    }

    /// Writes one result into the page, and says how far it reaches.
    fn apply(&mut self, done: &Styled, report: &mut Report) -> Reach {
        let el = done.node;
        let old = self.dom.style(el);
        let n = self.number(&done.style, done.hash);
        self.dom.set_style(el, n);
        let mut kids = KIDS_START;
        let mut child = self.dom.first_child(el);
        while let Some(c) = child {
            match self.dom.kind(c) {
                NodeKind::Text => self.dom.set_style(c, n),
                NodeKind::Element => kids = add_kid(kids, c),
                _ => {}
            }
            child = self.dom.next_sibling(c);
        }
        self.filters[el.index()] = done.filter;
        self.outer[el.index()] = done.outer.clone();
        self.kids[el.index()] = kids;
        report.styled += 1;
        report.shared += usize::from(done.shared);
        report.changed += usize::from(old != Some(n));
        let parent = self
            .dom
            .parent(el)
            .expect("styled elements are in the page");
        let font_size = done.style.font_size_px();
        if self.dom.kind(parent) == NodeKind::Document && font_size != self.env.root_font_size {
            // `rem` everywhere now means something else.
            self.env.root_font_size = font_size;
            return Reach::All;
        }
        let old = match old {
            None => return Reach::All,
            Some(old) if old == n => return Reach::None,
            Some(old) => &self.records[old as usize],
        };
        let differs = |inherited: bool| {
            Prop::ALL
                .iter()
                .any(|&p| p.inherited() == inherited && old.get(p) != done.style.get(p))
        };
        match () {
            _ if differs(true) => Reach::Children,
            _ if differs(false) => Reach::Borrowers,
            _ => Reach::None,
        }
    }
}

/// The Bloom filter of `el` and its ancestors' names, from its parent's.
fn filter_of(filters: &[Bloom], el: NodeId, dom: &Dom) -> Bloom {
    let parent = dom.parent(el).expect("styled elements are in the page");
    let mut filter = filters[parent.index()];
    filter.insert(bloom::hash(bloom::TAG, dom.name(el)));
    if let Some(id) = dom.attr(el, "id") {
        filter.insert(bloom::hash(bloom::ID, id));
    }
    for class in dom.attr(el, "class").unwrap_or("").split_ascii_whitespace() {
        filter.insert(bloom::hash(bloom::CLASS, class));
    }
    filter
}

fn hash_of(value: &impl Hash) -> u64 {
    let mut h = Fx::default();
    value.hash(&mut h);
    h.finish()
}

/// A fingerprint of `node`'s element children, in order (FNV-1a over
/// their ids).
fn kids_print(dom: &Dom, node: NodeId) -> u64 {
    elements(dom, node).fold(KIDS_START, add_kid)
}

const KIDS_START: u64 = 0xcbf2_9ce4_8422_2325;

fn add_kid(print: u64, kid: NodeId) -> u64 {
    (print ^ kid.index() as u64).wrapping_mul(0x0100_0000_01b3)
}

/// The element children of `node`.
fn elements(dom: &Dom, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    dom.children(node)
        .filter(move |&c| dom.kind(c) == NodeKind::Element)
}

/// The text of the page's `<style>` sheets, in page order. Sheets for
/// other media (like `media="print"`) and of other types are left out.
fn sheet_texts(dom: &Dom, width: f32) -> Vec<String> {
    dom.descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "style")
        .filter(|&n| {
            dom.attr(n, "type")
                .is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("text/css"))
        })
        .filter(|&n| {
            dom.attr(n, "media")
                .is_none_or(|m| crate::sheet::media_holds(m, width))
        })
        .map(|n| dom.children(n).map(|c| dom.name(c)).collect())
        .collect()
}
