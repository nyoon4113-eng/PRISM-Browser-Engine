// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's layout stage: works out where every box on a styled page goes.
//!
//! [`Layout::layout`] builds the box tree from the page and its styles,
//! then runs three passes over it:
//!
//! 1. From the bottom up, how narrow and how wide each box can be.
//! 2. From the top down, each box's width.
//! 3. From the bottom up, where each box's children go and so its height.
//!
//! Subtrees never touch each other's results, so with beams the boxes with
//! big subtrees are done on the calling thread and the small subtrees
//! below them go out whole as jobs for prism-core's Beam Router, split
//! across cores like styling is. A last pass on one thread works out where
//! everything is on the page and places absolutely positioned boxes.

mod block;
mod find;
mod flex;
mod grid;
mod hit;
mod inline;
mod layout;
mod place;
mod style;
mod svg;
mod table;
mod text;
mod tree;
mod vertical;

pub use block::Floats;
pub use flex::FlexData;
pub use grid::{Area, GridData};
pub use inline::{Frag, FragKind, Line, Lines, Para, Seg};
pub use layout::{Extra, Out};
pub use style::{Align, BoxStyle, Display, Lp, Position, Size, VAlign};
pub use svg::shape_rect;
pub use table::{CellAt, TableData};
pub use text::{
    Break, Edge, Fixed, Font, FontNews, Glyph, Metrics, Piece, Run, Shaped, Shaper, ShaperFonts,
};
use tree::BLOCK_IN_INLINE;
pub use tree::{ABS, BoxData, Boxes, FLOAT, Kind, NONE, SKIPPED};

use layout::{Cx, View};
use prism_core::{
    Beam, Core, CoreClass, Kind as JobKind, Mode, Policy, Priority, Router, Timings, Topology,
    balanced_groups,
};
use prism_css::{Container, Prop, Styler, Value, kw};
use prism_dom::{Dom, NodeId};
use std::ops::Range;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

/// A laid-out page: its boxes and where each one went.
#[derive(Debug, Default)]
pub struct Page {
    pub boxes: Boxes,
    pub out: Vec<Out>,
    /// The window size it was laid out for.
    pub viewport: [f32; 2],
}

impl Page {
    /// The border box of `node`'s first box on the page: x, y, width,
    /// height. `None` if it has no box (`display: none`, `contents`).
    /// An inline box with blocks inside it covers those blocks too, as
    /// `getBoundingClientRect` does in browsers.
    pub fn rect(&self, node: NodeId) -> Option<[f32; 4]> {
        let b = self.boxes.of(node)?;
        let o = &self.out[b as usize];
        let own = [o.page[0], o.page[1], o.w, o.h];
        if self.boxes.get(b).kind != Kind::Inline {
            return Some(own);
        }
        let mut sum: Option<[f32; 4]> = None;
        self.blocks_in(b, &mut sum);
        Some(match sum {
            None => own,
            // The inline's own pieces count when they have width; the
            // empty ones left beside the blocks do not.
            Some(s) if o.w > 0.0 => union(s, own),
            Some(s) => s,
        })
    }

    /// Adds the blocks inside inline box `b` (and its inline boxes) to `sum`.
    fn blocks_in(&self, b: u32, sum: &mut Option<[f32; 4]>) {
        let mut c = self.boxes.get(b).first;
        while c != NONE {
            let d = self.boxes.get(c);
            if d.has(BLOCK_IN_INLINE) {
                let o = &self.out[c as usize];
                let r = [o.page[0], o.page[1], o.w, o.h];
                *sum = Some(sum.map_or(r, |s| union(s, r)));
            } else if d.kind == Kind::Inline {
                self.blocks_in(c, sum);
            }
            c = d.next;
        }
    }

    /// The results of `node`'s first box.
    pub fn out_of(&self, node: NodeId) -> Option<&Out> {
        Some(&self.out[self.boxes.of(node)? as usize])
    }

    /// How tall the page is: the bottom of everything in it.
    pub fn height(&self) -> f32 {
        self.out
            .iter()
            .map(|o| o.page[1] + o.h)
            .fold(self.viewport[1], f32::max)
    }
}

/// The elements of `page` with a `container-type`, with their names and
/// content boxes.
fn containers(dom: &Dom, styler: &Styler, page: &Page) -> Vec<(NodeId, Container)> {
    let mut found = Vec::new();
    for (b, o) in page.out.iter().enumerate() {
        let Some(node) = page.boxes.get(b as u32).node else {
            continue;
        };
        if page.boxes.of(node) != Some(b as u32) {
            continue;
        }
        let Some(style) = styler.style_of(dom, node) else {
            continue;
        };
        let height = match style.get(Prop::ContainerType) {
            Value::Keyword(kw::container_type::SIZE) => o.content_h(),
            Value::Keyword(kw::container_type::INLINE_SIZE) => f32::NAN,
            _ => continue,
        };
        let name = match style.get(Prop::ContainerName) {
            Value::Ident(name) => Some(name.clone()),
            _ => None,
        };
        let size = [o.content_w(), height];
        found.push((node, Container { name, size }));
    }
    found
}

/// Adds to `shown` the elements with `content-visibility: auto` that
/// `page` sized as if empty but put within one and a half windows of the
/// window, the margin Chrome looks at; says whether it added any.
fn near_window(page: &Page, shown: &mut prism_core::Set<NodeId>) -> bool {
    let [w, h] = page.viewport;
    let mut added = false;
    for b in 0..page.boxes.len() as u32 {
        let d = page.boxes.get(b);
        if d.style.content_visibility != 1 || !d.has(tree::CONTAINED) {
            continue;
        }
        let Some(node) = d.node else {
            continue;
        };
        let Some([x, y, bw, bh]) = page.rect(node) else {
            continue;
        };
        let near = x <= 2.5 * w && x + bw >= -1.5 * w && y <= 2.5 * h && y + bh >= -1.5 * h;
        if near && shown.insert(node) {
            added = true;
        }
    }
    added
}

/// The smallest rectangle (x, y, width, height) holding both.
fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
    let r = (a[0] + a[2]).max(b[0] + b[2]);
    let bottom = (a[1] + a[3]).max(b[1] + b[3]);
    [x, y, r - x, bottom - y]
}

/// What a layout pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub boxes: usize,
    /// Boxes at the top of the tree, laid out on the calling thread.
    pub top: usize,
    /// Subtrees below them, each laid out whole on one core.
    pub subtrees: usize,
    /// How the pass ran: all on the calling thread, or as beams.
    pub mode: Mode,
}

/// The router's kinds of job: measuring whole subtrees, laying them out,
/// and the whole pass, which the router only picks a mode for.
const MEASURE: u16 = 0;
const FLOW: u16 = 1;
const PASS: u16 = 2;

/// Lays out pages, on one thread or on beams.
pub struct Layout {
    shared: Arc<Shared>,
    router: Option<Router>,
    shaper: Arc<dyn Shaper>,
    /// Images' natural sizes, by element, when the caller knows them.
    images: Images,
}

/// The natural width and height of images, by element: what layout knows
/// of a picture that it never loads itself.
pub type Images = std::collections::HashMap<NodeId, [f32; 2]>;

struct Shared {
    state: RwLock<State>,
    /// What workers hand back: each subtree's results, by its first box,
    /// and anything a worker changed outside its subtrees.
    done: Mutex<Vec<(u32, Vec<Out>)>>,
    stray: Mutex<Vec<(u32, Out)>>,
}

#[derive(Default)]
struct State {
    page: Page,
    shaper: Option<Arc<dyn Shaper>>,
    /// The subtrees going out whole: the box at the top of each, and the
    /// run of box numbers that holds the rest.
    subtrees: Vec<(u32, Range<u32>)>,
    /// Runs of `subtrees`, one per group.
    groups: Vec<Range<u32>>,
}

impl Shared {
    /// A worker's job: measures (`MEASURE`) or lays out (`FLOW`) the
    /// subtrees of the groups in `items`. A subtree's boxes were made one
    /// after another, so they hold one run of box numbers. A worker works
    /// on its own copy of that run, keeps aside what it changes outside it
    /// (the top box of an anonymous subtree), and reads the rest of the
    /// page as it was when the job started.
    fn run(&self, items: Range<u32>, kind: u16) {
        let st = self.state.read().expect("a layout worker panicked");
        let shaper = st.shaper.as_deref().expect("a shaper is set");
        let cx = Cx {
            boxes: &st.page.boxes,
            shaper,
            viewport: st.page.viewport,
        };
        let groups = &st.groups[items.start as usize..items.end as usize];
        let (mut done, mut stray) = (Vec::new(), Vec::new());
        for (root, run) in groups
            .iter()
            .flat_map(|g| &st.subtrees[g.start as usize..g.end as usize])
        {
            let mut mine = st.page.out[run.start as usize..run.end as usize].to_vec();
            let mut v = View::part(&st.page.out, run.start, &mut mine);
            if kind == MEASURE {
                layout::intrinsic_tree(&cx, &mut v, *root);
            } else {
                layout::layout_tree(&cx, &mut v, *root);
            }
            stray.extend(v.changes());
            done.push((run.start, mine));
        }
        drop(st);
        self.done
            .lock()
            .expect("a layout worker panicked")
            .extend(done);
        if !stray.is_empty() {
            self.stray
                .lock()
                .expect("a layout worker panicked")
                .extend(stray);
        }
    }
}

impl Layout {
    /// A layout engine. With `beams`, a prism-core Router picks whether
    /// each pass runs on the calling thread or lays subtrees out across
    /// cores; without, everything runs on the calling thread. Text is
    /// measured with the [`Fixed`] shaper until [`Layout::set_shaper`].
    /// The router starts from the settings and timings saved for this
    /// computer.
    pub fn new(beams: bool) -> Layout {
        let mut layout = Layout::with_policy(beams.then(Policy::saved));
        if let Some(router) = &mut layout.router {
            router.use_timings(&Timings::saved());
        }
        layout
    }

    /// A layout engine whose router uses `policy`; `None` runs on the
    /// calling thread. A subtree goes out whole once it holds at most
    /// 1/`subtree_share` of a lane's part of the page, as in styling.
    pub fn with_policy(policy: Option<Policy>) -> Layout {
        let shared = Arc::new(Shared {
            state: RwLock::default(),
            done: Mutex::default(),
            stray: Mutex::default(),
        });
        let router = policy.map(|policy| {
            let (measure, flow) = (shared.clone(), shared.clone());
            let kinds = vec![
                // In the order of MEASURE and FLOW.
                JobKind {
                    name: "layout measure",
                    guess_ns: 50_000.0,
                    gpu: false,
                    run: Arc::new(move |items| measure.run(items, MEASURE)),
                    simd: None,
                },
                JobKind {
                    name: "layout",
                    guess_ns: 100_000.0,
                    gpu: false,
                    run: Arc::new(move |items| flow.run(items, FLOW)),
                    simd: None,
                },
                JobKind {
                    name: "layout pass",
                    guess_ns: 700.0,
                    gpu: false,
                    // Run by Layout::layout itself, in the mode the router
                    // chooses; its items are the page's boxes.
                    run: Arc::new(|_| {}),
                    simd: None,
                },
            ];
            Router::with(kinds, policy, &Topology::detect())
        });
        Layout {
            shared,
            router,
            shaper: Arc::new(Fixed),
            images: Images::new(),
        }
    }

    /// The router, when layout runs as beams.
    pub fn router_mut(&mut self) -> Option<&mut Router> {
        self.router.as_mut()
    }

    /// Measures and shapes text with `shaper` from the next pass on.
    pub fn set_shaper(&mut self, shaper: Arc<dyn Shaper>) {
        self.shaper = shaper;
    }

    /// Gives images these natural sizes from the next pass on; an image
    /// that is not listed has none (unless its `width` and `height` say).
    pub fn set_images(&mut self, images: Images) {
        self.images = images;
    }

    /// Lays out a styled page in a window `viewport` wide and high.
    ///
    /// As in Chrome, every box with `content-visibility: auto` starts off
    /// screen, sized as if empty; those that this layout puts near the
    /// window (within 1.5 times its size) are shown, and the page is laid
    /// out once more with them at their full size.
    pub fn layout(&mut self, dom: &Dom, styler: &Styler, viewport: [f32; 2]) -> (Page, Report) {
        let mut shown = prism_core::Set::default();
        let laid = self.pass(dom, styler, viewport, &shown);
        if !near_window(&laid.0, &mut shown) {
            return laid;
        }
        self.pass(dom, styler, viewport, &shown)
    }

    /// One layout of the page, with the `content-visibility: auto` boxes
    /// of elements outside `shown` sized as if empty.
    fn pass(
        &mut self,
        dom: &Dom,
        styler: &Styler,
        viewport: [f32; 2],
        shown: &prism_core::Set<NodeId>,
    ) -> (Page, Report) {
        let mut boxes = Boxes::build(dom, styler, &self.images);
        boxes.contain(shown);
        let n = boxes.len();
        let mut out = vec![Out::default(); n];
        out[0].w = viewport[0];
        out[0].avail_h = viewport[1];
        {
            let mut st = self.write();
            st.page = Page {
                boxes,
                out,
                viewport,
            };
            st.shaper = Some(self.shaper.clone());
        }
        let lanes = self.router.as_ref().map_or(1, |r| {
            let cpu = |c: &&Core| c.class != CoreClass::Gpu;
            r.lanes().iter().filter(cpu).count().max(1)
        });
        // The router picks whether the pass pays for beams: a small page
        // or a machine whose lanes are slow at layout runs on this thread.
        let pass = Beam::new(PASS, Priority::Now, 0..n as u32);
        let mode = match &mut self.router {
            Some(router) if lanes > 1 => router.choose(&pass, n as u32),
            _ => Mode::One,
        };
        let mut report = Report {
            boxes: n,
            mode,
            ..Report::default()
        };
        let started = Instant::now();
        if mode.beams() {
            self.run_beams(lanes, &mut report);
        } else {
            self.on_this_thread(|cx, v| {
                layout::intrinsic_tree(cx, v, 0);
                layout::layout_tree(cx, v, 0);
            });
        }
        if let Some(router) = &mut self.router {
            let ns = started.elapsed().as_nanos() as f64;
            router.learn(PASS, mode, n as u32, ns);
        }
        self.on_this_thread(place::place);
        let mut st = self.write();
        st.shaper = None;
        (std::mem::take(&mut st.page), report)
    }

    /// Lays out a page, and when its sheets have `@container` rules, gives
    /// the styler the sizes of the containers it found, restyles the page
    /// and lays it out again, until the sizes stay put (at most twice
    /// more). Chrome styles and lays out in turns the same way.
    pub fn layout_styled(
        &mut self,
        dom: &mut Dom,
        styler: &mut Styler,
        viewport: [f32; 2],
    ) -> (Page, Report) {
        let mut laid = self.layout(dom, styler, viewport);
        if !styler.has_container_rules() {
            return laid;
        }
        for _ in 0..2 {
            if !styler.set_containers(containers(dom, styler, &laid.0)) {
                break;
            }
            styler.restyle_all(dom);
            laid = self.layout(dom, styler, viewport);
        }
        laid
    }

    /// The passes on beams. The top of the tree, where the boxes with big
    /// subtrees are, is done on this thread; the subtrees below it go out
    /// whole, so the cores meet only twice, the way Servo and Stylo hand
    /// whole subtrees to rayon instead of waiting at every level.
    fn run_beams(&mut self, lanes: usize, report: &mut Report) {
        // Step 1, bottom up: measure the subtrees, then the top.
        let (top, subtrees) = self.split_tree(true, lanes);
        self.subtrees(MEASURE, subtrees);
        self.on_this_thread(|cx, v| {
            for &b in top.iter().rev() {
                layout::intrinsic(cx, v, b);
            }
        });
        // Steps 2 and 3: widths down the top, then each subtree laid out
        // whole, then the top's heights from the bottom up. Absolute boxes
        // are left for placing.
        let (top, subtrees) = self.split_tree(false, lanes);
        report.top = top.len();
        report.subtrees = subtrees.len();
        self.on_this_thread(|cx, v| {
            for &b in &top {
                layout::size_children(cx, v, b);
            }
        });
        self.subtrees(FLOW, subtrees);
        self.on_this_thread(|cx, v| {
            for &b in top.iter().rev() {
                layout::finish(cx, v, b);
            }
        });
    }

    /// Runs `f` on this thread with the page's results to write in place.
    fn on_this_thread(&mut self, f: impl FnOnce(&Cx, &mut View)) {
        let mut st = self.write();
        let st = &mut *st;
        let shaper = st.shaper.clone().expect("a shaper is set");
        let cx = Cx {
            boxes: &st.page.boxes,
            shaper: &*shaper,
            viewport: st.page.viewport,
        };
        f(&cx, &mut View::Own(&mut st.page.out));
    }

    /// The top of the tree as layout walks it (with or without absolute
    /// boxes), parents before children, and the subtrees below it small
    /// enough to go out whole, each as its top box and run.
    fn split_tree(&self, abs: bool, lanes: usize) -> (Vec<u32>, Vec<(u32, Range<u32>)>) {
        let st = self.read();
        let boxes = &st.page.boxes;
        let cx = Cx {
            boxes,
            shaper: st.shaper.as_deref().expect("a shaper is set"),
            viewport: st.page.viewport,
        };
        let share = self
            .router
            .as_ref()
            .map_or(1, |r| r.policy().subtree_share.max(1));
        let budget = (boxes.len() / (lanes * share as usize)).max(1) as u32;
        let (mut top, mut subtrees, mut kids) = (vec![0u32], Vec::new(), Vec::new());
        let mut i = 0;
        while i < top.len() {
            kids.clear();
            cx.kids(top[i], abs, &mut kids);
            for &k in &kids {
                match boxes.span(k) {
                    Some(run) if run.end - run.start <= budget => subtrees.push((k, run)),
                    _ => top.push(k),
                }
            }
            i += 1;
        }
        (top, subtrees)
    }

    /// Hands `subtrees` to the router in groups of about equal size as
    /// one job of `kind`, waits, and takes in the results.
    fn subtrees(&mut self, kind: u16, subtrees: Vec<(u32, Range<u32>)>) {
        if subtrees.is_empty() {
            return;
        }
        let Some(router) = &mut self.router else {
            return;
        };
        let count = router.lanes().len().max(1) * router.policy().groups_per_lane.max(1) as usize;
        let groups = balanced_groups(subtrees.iter().map(|(_, r)| r.end - r.start), count);
        let beam = Beam::new(kind, Priority::Now, 0..groups.len() as u32);
        let weight = subtrees.iter().map(|(_, r)| r.end - r.start).sum();
        {
            let mut st = self.shared.state.write().expect("a layout worker panicked");
            st.subtrees = subtrees;
            st.groups = groups;
        }
        // The pass already chose beams; trying other modes here would
        // make the pass's own timing of beams wrong.
        router.run_in(beam, weight, Mode::Beams);
        let done = std::mem::take(&mut *self.shared.done.lock().expect("a layout worker panicked"));
        let stray =
            std::mem::take(&mut *self.shared.stray.lock().expect("a layout worker panicked"));
        let mut st = self.write();
        for (first, mut mine) in done {
            let s = first as usize;
            st.page.out[s..s + mine.len()].swap_with_slice(&mut mine);
        }
        for (b, o) in stray {
            st.page.out[b as usize] = o;
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.shared.state.read().expect("a layout worker panicked")
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        self.shared.state.write().expect("a layout worker panicked")
    }
}
