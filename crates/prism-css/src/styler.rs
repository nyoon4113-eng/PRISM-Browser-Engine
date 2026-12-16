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
//! Waiting for every level costs time, so when the whole page is styled,
//! only the top of the page goes level by level. The subtrees below it
//! are small enough to hand out whole: they all go out as one last job,
//! and each beam styles its subtrees from top to bottom, with no waiting.
//!
//! Nothing below a `display: none` element is styled, since none of it
//! shows: its descendants have no style, and [`Styler::style_of`] gives
//! `None` for them. When it shows again, its whole subtree is styled.
//!
//! Workers only read. They put their results in a list, and the main
//! thread writes them into the page between levels, so no two threads
//! ever write the same thing.

use crate::bloom::{self, Bloom};
use crate::cascade::Cascade;
use crate::hints;
use crate::props::Prop;
use crate::sheet::{Decl, Declarations, Sheet};
use crate::style::{ComputedStyle, Env};
use prism_core::{
    Beam, Core, CoreClass, Kind, Policy, Priority, Router, Timings, Topology, balanced_groups,
};
use prism_core::{Fx, Map};
use prism_dom::{Dom, LAYOUT, NodeId, NodeKind, STYLE};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// PRISM's built-in style sheet: `display: block` for `div` and so on.
const UA_SHEET: &str = include_str!("ua.css");

/// How many recent elements each beam remembers for style sharing.
const SHARE_CANDIDATES: usize = 8;

/// How much sheet text the styler keeps read sheets for, across pages.
/// Past this, it forgets them all and starts again.
const SHEET_CACHE_BYTES: usize = 16 << 20;

/// The router's two kinds of job: one level's elements, and whole
/// subtrees.
const LEVEL: u16 = 0;
const SUBTREES: u16 = 1;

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
    /// What the workers of one job hand back.
    out: Mutex<Vec<Styled>>,
}

struct State {
    /// The page, moved in for the length of a pass.
    dom: Dom,
    /// The page's atoms for presentational hints, found anew each pass.
    hint_atoms: hints::Atoms,
    cascade: Cascade,
    /// The user-agent sheet, read once for the viewport width it was read
    /// at, since it never changes.
    ua: Option<(f32, Sheet)>,
    env: Env,
    /// Style records by number, with their hashes. The style column holds
    /// these numbers.
    records: Vec<(Arc<ComputedStyle>, u64)>,
    /// Record numbers by the hash of their style.
    numbers: Map<u64, u32>,
    /// Record numbers of the styles numbered this pass, by address. Most
    /// elements get a style object that others got too (from the cache or
    /// a sibling), so most need no comparison with the records. Each style
    /// is held, so its address is not reused while it is here.
    seen: Map<usize, (Arc<ComputedStyle>, u32)>,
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
    /// Elements whose whole subtree is styled in one go.
    subtrees: Vec<NodeId>,
    /// Runs of `subtrees` of about equal size, one per item of the job.
    groups: Vec<Range<u32>>,
    /// This pass's number, unique in the process. A lane's cache is only
    /// good for the pass that filled it.
    pass: u64,
    /// A hash of the page's `<style>` sheets, to see whether they changed.
    sheets: u64,
    /// Author sheets already read, by a hash of their text and the window
    /// width, so the next page of a site with the same CSS skips reading
    /// it. Each keeps a second hash and the length of its text, to check
    /// that a hit is real without keeping a copy of the text.
    parsed: Map<u64, ((u64, usize), Sheet)>,
    /// The bytes of sheet text read into `parsed`.
    parsed_bytes: usize,
    /// Whether to keep sheets in `parsed` at all; see
    /// [`Styler::keep_sheets`].
    keep_sheets: bool,
}

/// A recently styled element whose style a look-alike sibling may reuse.
struct Candidate {
    node: NodeId,
    style: Arc<ComputedStyle>,
    hash: u64,
    /// The results of the selectors it tried that look at siblings.
    tested: Vec<(u32, bool)>,
}

/// Computed styles, by a hash of the parent style and the matched rules.
/// Cousins (children of look-alike parents) that match the same rules get
/// the same style, so they skip computing it. Each lane keeps its own for
/// one pass, across all the jobs it runs: no locks, and no copying. An old
/// pass's cache stays until the lane's next pass, which drops it.
#[derive(Default)]
struct Cache {
    hits: Map<u64, Cached>,
    /// Each distinct style the lane computed, by its hash. A new style
    /// equal to one of these is dropped for it, so equal styles are one
    /// object and later checks compare pointers, not every value.
    styles: Map<u64, Arc<ComputedStyle>>,
}

thread_local! {
    /// This thread's cache, and the pass it belongs to.
    static LANE_CACHE: RefCell<(u64, Cache)> = RefCell::default();
}

/// Numbers passes, so a lane can tell its cache is from an old one.
static PASSES: AtomicU64 = AtomicU64::new(1);

struct Cached {
    /// The parent style, matched rules, `style=""` text and hints, to
    /// check that a hit is real.
    parent: Arc<ComputedStyle>,
    matched: Vec<u32>,
    inline: Box<str>,
    hints: Box<str>,
    style: Arc<ComputedStyle>,
    hash: u64,
}

/// What one beam keeps while it styles.
#[derive(Default)]
struct Worker {
    out: Vec<Styled>,
    recent: Vec<Candidate>,
    cache: Cache,
    /// Reused for each element's results of sibling rules.
    tested: Vec<(u32, bool)>,
}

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
    /// A styler. With `beams`, a prism-core Router picks how each level
    /// runs, starting from the settings and timings saved for this
    /// computer; without, everything runs on the calling thread.
    pub fn new(beams: bool) -> Styler {
        let mut styler = Styler::with_policy(beams.then(Policy::saved));
        if let Some(router) = &mut styler.router {
            router.use_timings(&Timings::saved());
        }
        styler
    }

    /// A styler whose router uses `policy`; `None` runs on the calling
    /// thread. With beams, a subtree is handed out whole once it holds at
    /// most 1/`subtree_share` of a lane's part of the page: smaller pieces
    /// keep the lanes evenly busy, bigger ones mean fewer levels.
    pub fn with_policy(policy: Option<Policy>) -> Styler {
        let env = Env {
            root_font_size: 16.0,
            viewport: (1280.0, 800.0),
            keyframes: Arc::default(),
        };
        let shared = Arc::new(Shared {
            state: RwLock::new(State {
                dom: Dom::new(),
                hint_atoms: hints::Atoms::default(),
                cascade: Cascade::default(),
                ua: None,
                env,
                records: Vec::new(),
                numbers: Map::default(),
                seen: Map::default(),
                filters: Vec::new(),
                outer: Vec::new(),
                kids: Vec::new(),
                level: Vec::new(),
                subtrees: Vec::new(),
                groups: Vec::new(),
                pass: 0,
                sheets: 0,
                parsed: Map::default(),
                parsed_bytes: 0,
                keep_sheets: false,
            }),
            out: Mutex::default(),
        });
        let router = policy.map(|policy| {
            let (levels, subtrees) = (shared.clone(), shared.clone());
            let kinds = vec![
                // In the order of LEVEL and SUBTREES.
                Kind {
                    name: "style",
                    guess_ns: 2_000.0,
                    gpu: false,
                    run: Arc::new(move |items| levels.run(items, false)),
                    simd: None,
                },
                Kind {
                    name: "style subtrees",
                    guess_ns: 100_000.0,
                    gpu: false,
                    run: Arc::new(move |items| subtrees.run(items, true)),
                    simd: None,
                },
            ];
            Router::with(kinds, policy, &Topology::detect())
        });
        Styler { shared, router }
    }

    /// The router, when styling runs as beams.
    pub fn router_mut(&mut self) -> Option<&mut Router> {
        self.router.as_mut()
    }

    /// Keeps the sheets this styler reads, so that a later page with the
    /// same CSS (the next page of a site) skips reading it. Off at first:
    /// a styler that styles one page saves nothing by it and would hold
    /// the sheets for nothing.
    pub fn keep_sheets(&mut self, on: bool) {
        let mut st = self.write();
        st.keep_sheets = on;
        if !on {
            st.parsed.clear();
            st.parsed_bytes = 0;
        }
    }

    /// Reads the page's `<style>` elements and styles every element. With
    /// [`Styler::keep_sheets`] on, a sheet this styler read before, on this
    /// page or an earlier one, at the same window width, is not read again.
    pub fn style_page(&mut self, dom: &mut Dom) -> Report {
        let width = self.read().env.viewport.0;
        let texts = sheet_texts(dom, width);
        let sheets = self.write().read_sheets(&texts, width);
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
            let ua = match &st.ua {
                Some((w, ua)) if *w == width => ua.clone(),
                _ => {
                    let ua = Sheet::parse(UA_SHEET, width);
                    st.ua = Some((width, ua.clone()));
                    ua
                }
            };
            st.cascade = Cascade::new(ua, author);
            st.env.keyframes = Arc::new(std::mem::take(&mut st.cascade.keyframes));
            st.env.root_font_size = 16.0;
            st.resize(dom.node_count());
            let initial = Arc::new(ComputedStyle::initial(&st.env));
            let n = st.number(&initial, hash_of(&initial));
            dom.set_style(Dom::ROOT, n);
            st.filters[0] = Bloom::default();
            elements(dom, Dom::ROOT).map(|el| (el, true)).collect()
        };
        let lanes = self.router.as_ref().map_or(1, |r| {
            let cpu = |c: &&Core| c.class != CoreClass::Gpu;
            r.lanes().iter().filter(cpu).count().max(1)
        });
        let sizes = subtree_sizes(dom);
        let budget = match &self.router {
            Some(r) if lanes > 1 => {
                let share = lanes as u32 * r.policy().subtree_share.max(1);
                (sizes[Dom::ROOT.index()] / share).max(1)
            }
            _ => u32::MAX,
        };
        let whole = move |el: NodeId, dom: &Dom| {
            let size = sizes[el.index()];
            let under_root = dom
                .parent(el)
                .is_some_and(|p| dom.kind(p) != NodeKind::Document);
            (under_root && size <= budget).then_some(size)
        };
        self.run_levels(dom, seeds, &whole)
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
                // A table's `cellpadding` and `border` are hints for its cells.
                if dom.name(n) == "table" {
                    let cells = dom
                        .descendants(n)
                        .filter(|&c| matches!(dom.name(c), "td" | "th"));
                    seeds.extend(cells.map(|c| (c, false)));
                }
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
        self.run_levels(dom, seeds, &|_, _| None)
    }

    /// The computed style of a node, once the page has been styled, as
    /// `getComputedStyle` gives it. Nodes inside a `display: none` element
    /// are not styled with the page, so theirs is worked out now (and not
    /// kept), from the nearest styled ancestor down.
    pub fn style_of(&self, dom: &Dom, node: NodeId) -> Option<Arc<ComputedStyle>> {
        let st = self.read();
        if let Some(n) = dom.style(node) {
            return Some(st.records[n as usize].0.clone());
        }
        // Text takes its element's style.
        let node = match dom.kind(node) {
            NodeKind::Element => node,
            NodeKind::Text => dom.parent(node)?,
            _ => return None,
        };
        let mut chain = vec![node];
        let top = loop {
            let up = dom.parent(*chain.last()?)?;
            if let Some(n) = dom.style(up) {
                break (up, n);
            }
            if dom.kind(up) != NodeKind::Element {
                return None;
            }
            chain.push(up);
        };
        let (mut style, mut hash) = st.records[top.1 as usize].clone();
        let mut filter = *st.filters.get(top.0.index())?;
        let atoms = hints::Atoms::new(dom);
        let (mut cache, mut tested) = (Cache::default(), Vec::new());
        for &el in chain.iter().rev() {
            if el.index() >= st.filters.len() {
                return None;
            }
            (style, hash) = st.style_one(
                (dom, &atoms),
                el,
                (&style, hash),
                &filter,
                &mut cache,
                &mut tested,
            );
            filter = filter_of(&filter, el, dom);
        }
        Some(style)
    }

    /// The style record with this number, as stored in the style column.
    pub fn record(&self, number: u32) -> Arc<ComputedStyle> {
        self.read().records[number as usize].0.clone()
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
    /// A seed marked `true` has its whole subtree restyled; if `whole`
    /// gives its size, in one go, after the levels.
    fn run_levels(
        &mut self,
        dom: &mut Dom,
        seeds: Vec<(NodeId, bool)>,
        whole: &dyn Fn(NodeId, &Dom) -> Option<u32>,
    ) -> Report {
        let mut report = Report::default();
        let mut by_depth: BTreeMap<usize, Map<NodeId, bool>> = BTreeMap::new();
        for (node, force) in seeds {
            let depth = std::iter::successors(dom.parent(node), |&p| dom.parent(p)).count();
            *by_depth.entry(depth).or_default().entry(node).or_default() |= force;
        }
        {
            let mut st = self.write();
            st.pass = PASSES.fetch_add(1, Ordering::Relaxed);
            std::mem::swap(&mut st.dom, dom);
            st.hint_atoms = hints::Atoms::new(&st.dom);
        }
        // Subtrees to style whole, once all the levels above them are done.
        let mut subtrees = Vec::new();
        while let Some((depth, todo)) = by_depth.pop_first() {
            let mut level: Vec<(NodeId, bool)> = todo.into_iter().collect();
            level.sort_unstable();
            let forced: Map<NodeId, bool> = level.iter().copied().collect();
            {
                let mut st = self.write();
                let mut single = Vec::new();
                for &(n, _) in &level {
                    if !st.shown_parent(n) {
                        continue;
                    }
                    match whole(n, &st.dom).filter(|_| forced[&n]) {
                        Some(size) => subtrees.push((n, size)),
                        None => single.push(n),
                    }
                }
                st.level = single;
            }
            let weight = self.read().level.len() as u32;
            let styled = self.run_job(LEVEL, weight);
            let mut st = self.write();
            let mut next: Map<NodeId, bool> = Map::default();
            for done in styled {
                let node = done.node;
                let hidden = done.style.hides_subtree();
                let reach = st.apply(done, &mut report);
                if hidden {
                    continue;
                }
                let force = forced[&node] || reach == Reach::All;
                for child in elements(&st.dom, node) {
                    let borrows = || {
                        st.dom
                            .style(child)
                            .is_some_and(|n| st.records[n as usize].0.borrows_parent)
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
        if !subtrees.is_empty() {
            let count = self.router.as_ref().map_or(1, |r| {
                r.lanes().len() * r.policy().groups_per_lane.max(1) as usize
            });
            let weight = subtrees.iter().map(|s| s.1).sum::<u32>();
            let groups = balanced_groups(subtrees.iter().map(|s| s.1), count);
            {
                let mut st = self.write();
                st.subtrees = subtrees.into_iter().map(|s| s.0).collect();
                st.groups = groups;
            }
            let styled = self.run_job(SUBTREES, weight);
            let mut st = self.write();
            for done in styled {
                st.apply(done, &mut report);
            }
        }
        let mut st = self.write();
        st.seen.clear();
        std::mem::swap(&mut st.dom, dom);
        report.records = st.records.len();
        report
    }

    /// Styles the level's elements, or with [`SUBTREES`] its subtrees, in
    /// the mode the router picks for a job of `weight` elements, and gives
    /// the results.
    fn run_job(&mut self, kind: u16, weight: u32) -> Vec<Styled> {
        let len = {
            let st = self.read();
            if kind == SUBTREES {
                st.groups.len() as u32
            } else {
                st.level.len() as u32
            }
        };
        match &mut self.router {
            Some(router) => {
                router.run(Beam::new(kind, Priority::Now, 0..len), weight);
            }
            None => self.shared.run(0..len, kind == SUBTREES),
        }
        std::mem::take(&mut *self.shared.out.lock().expect("a style worker panicked"))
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
    /// A worker's job: style the level's elements in `items`, or with
    /// `whole`, the whole subtrees of the groups in `items`.
    fn run(&self, items: Range<u32>, whole: bool) {
        let st = self.state.read().expect("the styler panicked");
        let list = if whole {
            let groups = &st.groups[items.start as usize..items.end as usize];
            let (start, end) = (groups[0].start, groups[groups.len() - 1].end);
            &st.subtrees[start as usize..end as usize]
        } else {
            &st.level[items.start as usize..items.end as usize]
        };
        let mut w = Worker::default();
        LANE_CACHE.with_borrow_mut(|(pass, cache)| {
            if *pass == st.pass {
                w.cache = std::mem::take(cache);
            }
        });
        for &el in list {
            let parent = st.dom.parent(el).expect("styled elements are in the page");
            let n = st.dom.style(parent).expect("parents are styled first");
            let (style, hash) = &st.records[n as usize];
            w.style(&st, el, (style, *hash), &st.filters[parent.index()]);
            if whole {
                w.style_below(&st, w.out.len() - 1);
            }
        }
        self.out
            .lock()
            .expect("a style worker panicked")
            .extend(w.out);
        LANE_CACHE.set((st.pass, w.cache));
    }
}

impl Worker {
    /// Styles `el`, given its parent's style (with its hash) and Bloom
    /// filter.
    fn style(
        &mut self,
        st: &State,
        el: NodeId,
        parent: (&Arc<ComputedStyle>, u64),
        ancestors: &Bloom,
    ) {
        let filter = filter_of(ancestors, el, &st.dom);
        let outer = st.cascade.outer_names(el, &st.dom);
        let share = |c: &&Candidate| st.can_share(c, el, ancestors);
        let (style, hash, shared) = match self.recent.iter().find(share) {
            Some(c) => (c.style.clone(), c.hash, true),
            None => {
                let (style, hash) = st.style_one(
                    (&st.dom, &st.hint_atoms),
                    el,
                    parent,
                    ancestors,
                    &mut self.cache,
                    &mut self.tested,
                );
                if self.recent.len() == SHARE_CANDIDATES {
                    self.recent.remove(0);
                }
                self.recent.push(Candidate {
                    node: el,
                    style: style.clone(),
                    hash,
                    tested: self.tested.clone(),
                });
                (style, hash, false)
            }
        };
        self.out.push(Styled {
            node: el,
            style,
            hash,
            filter,
            outer,
            shared,
        });
    }

    /// Styles everything below the element of result `top`, parents
    /// before children.
    fn style_below(&mut self, st: &State, top: usize) {
        // Siblings share styles only with each other, so each family
        // starts a fresh list; the caller's list is kept for later.
        let recent = std::mem::take(&mut self.recent);
        let mut todo = vec![top];
        while let Some(i) = todo.pop() {
            let (node, style, hash, filter) = {
                let done = &self.out[i];
                (done.node, done.style.clone(), done.hash, done.filter)
            };
            if style.hides_subtree() {
                continue;
            }
            self.recent.clear();
            let first = self.out.len();
            for child in elements(&st.dom, node) {
                self.style(st, child, (&style, hash), &filter);
            }
            todo.extend(first..self.out.len());
        }
        self.recent = recent;
    }
}

impl State {
    /// Each sheet in `texts`, read at `width`: from the ones kept from
    /// earlier pages when the text is the same, otherwise read now and kept.
    fn read_sheets(&mut self, texts: &[String], width: f32) -> Vec<Sheet> {
        let mut sheets = Vec::with_capacity(texts.len());
        for text in texts {
            let key = hash_of(&(text, width.to_bits()));
            let check = (check_hash(text), text.len());
            if let Some((kept, sheet)) = self.parsed.get(&key)
                && *kept == check
            {
                sheets.push(sheet.clone());
                continue;
            }
            let sheet = Sheet::parse(text, width);
            if !self.keep_sheets {
                sheets.push(sheet);
                continue;
            }
            if self.parsed_bytes + text.len() > SHEET_CACHE_BYTES {
                self.parsed.clear();
                self.parsed_bytes = 0;
            }
            if text.len() <= SHEET_CACHE_BYTES {
                self.parsed_bytes += text.len();
                self.parsed.insert(key, (check, sheet.clone()));
            }
            sheets.push(sheet);
        }
        sheets
    }

    /// Whether `el`'s parent is styled and shows its children. Below
    /// `display: none` nothing is styled, as in other engines.
    fn shown_parent(&self, el: NodeId) -> bool {
        let Some(parent) = self.dom.parent(el) else {
            return false;
        };
        self.dom
            .style(parent)
            .is_some_and(|n| !self.records[n as usize].0.hides_subtree())
    }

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
    fn can_share(&self, c: &Candidate, el: NodeId, ancestors: &Bloom) -> bool {
        let dom = &self.dom;
        let parent = dom.parent(el).expect("styled elements are in the page");
        let tested = |n: NodeId| {
            dom.attrs(n)
                .filter(|(name, _)| self.cascade.tests_attr(name))
        };
        dom.parent(c.node) == Some(parent)
            && dom.name(c.node) == dom.name(el)
            && tested(c.node).eq(tested(el))
            && self.cascade.retest(&c.tested, el, dom, ancestors)
    }

    /// Matches and computes one element's style, and gives its hash.
    /// Puts the results of the selectors tried that look at siblings or
    /// children in `tested`, which it clears first (one list is reused,
    /// so it does not grow anew for every element).
    fn style_one(
        &self,
        (dom, atoms): (&Dom, &hints::Atoms),
        el: NodeId,
        (parent_style, parent_hash): (&Arc<ComputedStyle>, u64),
        ancestors: &Bloom,
        cache: &mut Cache,
        tested: &mut Vec<(u32, bool)>,
    ) -> (Arc<ComputedStyle>, u64) {
        let parent = dom.parent(el).expect("styled elements are in the page");
        let root = dom.kind(parent) == NodeKind::Document;
        tested.clear();
        let matched = self.cascade.matched(el, dom, ancestors, tested);
        let hints = hints::of(dom, el, atoms);
        let hint_decls = match hints.as_str() {
            "" => Declarations(Vec::new()),
            text => Declarations::parse(text),
        };
        let compute = |matched: &[u32], inline: &[Decl]| {
            let (declared, customs) = self.cascade.values(matched, &hint_decls.0, inline);
            let style = Arc::new(ComputedStyle::compute(
                &declared,
                &customs,
                parent_style,
                root,
                &self.env,
            ));
            let hash = hash_of(&style);
            (style, hash)
        };
        // The cache does not tell the root from other elements, and there
        // is only one root anyway.
        if root {
            let inline = dom.attr(el, "style").map(Declarations::parse);
            return compute(&matched, inline.as_ref().map_or(&[], |d| &d.0));
        }
        // Pages repeat `style=""` texts as much as classes, so they are part
        // of the key too.
        let text = dom.attr(el, "style").unwrap_or("");
        let key = hash_of(&(parent_hash, &matched, text, &hints));
        let hit = |c: &&Cached| {
            equal(&c.parent, parent_style)
                && c.matched == matched
                && *c.inline == *text
                && *c.hints == *hints
        };
        if let Some(c) = cache.hits.get(&key).filter(hit) {
            return (c.style.clone(), c.hash);
        }
        let (mut style, hash) = match text {
            "" => compute(&matched, &[]),
            _ => compute(&matched, &Declarations::parse(text).0),
        };
        match cache.styles.get(&hash) {
            Some(same) if **same == *style => style = same.clone(),
            Some(_) => {}
            None => drop(cache.styles.insert(hash, style.clone())),
        }
        // On the rare clash of two keys, the first stays.
        cache.hits.entry(key).or_insert_with(|| Cached {
            parent: parent_style.clone(),
            matched,
            inline: text.into(),
            hints: hints.as_str().into(),
            style: style.clone(),
            hash,
        });
        (style, hash)
    }

    /// After an edit to `el`'s tag, id or classes, brings the Bloom
    /// filters below it up to date, so restyled elements down there see
    /// the new names.
    fn refresh_filters(&mut self, el: NodeId, dom: &Dom) {
        let refreshed = |filters: &[Bloom], n: NodeId| {
            let parent = dom.parent(n).expect("styled elements are in the page");
            filter_of(&filters[parent.index()], n, dom)
        };
        if refreshed(&self.filters, el) == self.filters[el.index()] {
            return;
        }
        for n in std::iter::once(el).chain(dom.descendants(el)) {
            if dom.kind(n) == NodeKind::Element {
                self.filters[n.index()] = refreshed(&self.filters, n);
            }
        }
    }

    /// Gives a style its record number, reusing the number of an equal one.
    fn number(&mut self, style: &Arc<ComputedStyle>, hash: u64) -> u32 {
        let at = Arc::as_ptr(style) as usize;
        if let Some(&(_, n)) = self.seen.get(&at) {
            return n;
        }
        let n = match self.numbers.get(&hash) {
            Some(&n) if equal(&self.records[n as usize].0, style) => n,
            _ => {
                let n = self.records.len() as u32;
                self.records.push((style.clone(), hash));
                self.numbers.entry(hash).or_insert(n);
                n
            }
        };
        self.seen.insert(at, (style.clone(), n));
        n
    }

    /// Writes one result into the page, and says how far it reaches.
    fn apply(&mut self, done: Styled, report: &mut Report) -> Reach {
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
        self.outer[el.index()] = done.outer;
        self.kids[el.index()] = kids;
        report.styled += 1;
        report.shared += usize::from(done.shared);
        report.changed += usize::from(old != Some(n));
        let parent = self
            .dom
            .parent(el)
            .expect("styled elements are in the page");
        if done.style.hides_subtree() {
            // Nothing below is styled, so no style kept from before
            // stays behind to be mistaken for a current one.
            if old != Some(n) {
                let below: Vec<NodeId> = self.dom.descendants(el).collect();
                for node in below {
                    self.dom.clear_style(node);
                }
            }
            return Reach::None;
        }
        let font_size = done.style.font_size_px();
        if self.dom.kind(parent) == NodeKind::Document && font_size != self.env.root_font_size {
            // `rem` everywhere now means something else.
            self.env.root_font_size = font_size;
            return Reach::All;
        }
        let old = match old {
            None => return Reach::All,
            Some(old) if old == n => return Reach::None,
            Some(old) => &self.records[old as usize].0,
        };
        if old.hides_subtree() {
            // Shown again: nothing below has a style yet.
            return Reach::All;
        }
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
fn filter_of(parent: &Bloom, el: NodeId, dom: &Dom) -> Bloom {
    let mut filter = *parent;
    filter.insert(bloom::hash(bloom::TAG, dom.name(el)));
    if let Some(id) = dom.id(el) {
        filter.insert(bloom::hash(bloom::ID, id));
    }
    for class in dom.classes(el) {
        filter.insert(bloom::hash(bloom::CLASS, class));
    }
    filter
}

/// Whether two styles are the same, checking the pointers first.
fn equal(a: &Arc<ComputedStyle>, b: &Arc<ComputedStyle>) -> bool {
    Arc::ptr_eq(a, b) || a == b
}

/// How many elements each node's subtree holds, the node included, by
/// node index.
fn subtree_sizes(dom: &Dom) -> Vec<u32> {
    let mut sizes = vec![0; dom.node_count()];
    let order: Vec<NodeId> = dom.descendants(Dom::ROOT).collect();
    for &n in order.iter().rev() {
        sizes[n.index()] += u32::from(dom.kind(n) == NodeKind::Element);
        if let Some(p) = dom.parent(n) {
            sizes[p.index()] += sizes[n.index()];
        }
    }
    sizes
}

/// A second hash of a sheet's text, made another way than [`hash_of`], so
/// that a kept sheet is known to be for the same text without keeping a
/// copy of the text.
fn check_hash(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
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
