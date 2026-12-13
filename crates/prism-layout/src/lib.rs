// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PRISM's layout stage: works out where every box on a styled page goes.
//!
//! [`Layout::layout`] builds the box tree from the page and its styles,
//! then runs three passes over it, one level of the tree at a time:
//!
//! 1. From the bottom up, how narrow and how wide each box can be.
//! 2. From the top down, each box's width.
//! 3. From the bottom up, where each box's children go and so its height.
//!
//! The boxes of one level never touch each other's results, so with beams
//! each level is one job for prism-core's Beam Router, split across cores
//! like styling is. Small subtrees go out whole as one job. A last pass on
//! one thread works out where everything is on the page and places
//! absolutely positioned boxes.

mod block;
mod flex;
mod grid;
mod inline;
mod layout;
mod place;
mod style;
mod table;
mod text;
mod tree;

pub use block::Floats;
pub use flex::FlexData;
pub use grid::{Area, GridData};
pub use inline::{Frag, FragKind, Line, Lines, Para, Seg};
pub use layout::{Extra, Out};
pub use style::{Align, BoxStyle, Display, Lp, Position, Size, VAlign};
pub use table::{CellAt, TableData};
pub use text::{Break, Fixed, Font, Glyph, Metrics, Piece, Run, Shaped, Shaper};
pub use tree::{ABS, BoxData, Boxes, FLOAT, Kind, NONE};

use layout::{Cx, View};
use prism_core::{Beam, Core, CoreClass, Kind as JobKind, Priority, Route, Router};
use prism_css::Styler;
use prism_dom::{Dom, NodeId};
use std::ops::Range;
use std::sync::{Arc, Mutex, RwLock};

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
    pub fn rect(&self, node: NodeId) -> Option<[f32; 4]> {
        let o = &self.out[self.boxes.of(node)? as usize];
        Some([o.page[0], o.page[1], o.w, o.h])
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

/// What a layout pass did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub boxes: usize,
    /// Levels of the box tree that were split into jobs.
    pub levels: usize,
    /// Subtrees laid out whole as single jobs.
    pub subtrees: usize,
}

/// The router's two kinds of job: one step for a level's boxes, and whole
/// subtrees.
const LEVEL: u16 = 0;
const SUBTREES: u16 = 1;

/// With beams, a subtree goes out whole once it holds at most
/// 1/`SUBTREE_SHARE` of a lane's part of the page, as in styling.
const SUBTREE_SHARE: usize = 8;

/// The step the workers are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Intrinsic,
    Size,
    Finish,
}

/// Lays out pages, on one thread or on beams.
pub struct Layout {
    shared: Arc<Shared>,
    router: Option<Router>,
    shaper: Arc<dyn Shaper>,
}

struct Shared {
    state: RwLock<State>,
    /// What one job's workers hand back: changed results by box.
    out: Mutex<Vec<(u32, Out)>>,
}

#[derive(Default)]
struct State {
    page: Page,
    shaper: Option<Arc<dyn Shaper>>,
    step: Option<Step>,
    level: Vec<u32>,
    subtrees: Vec<u32>,
}

impl Shared {
    /// A worker's job: one step for the level's boxes in `items`, or with
    /// `whole`, the subtrees in `items`.
    fn run(&self, items: Range<u32>, whole: bool) {
        let st = self.state.read().expect("a layout worker panicked");
        let shaper = st.shaper.as_deref().expect("a shaper is set");
        let cx = Cx {
            boxes: &st.page.boxes,
            shaper,
            viewport: st.page.viewport,
        };
        let mut v = View::new(&st.page.out);
        let list = if whole { &st.subtrees } else { &st.level };
        let step = st.step.expect("a step is set");
        step_boxes(
            &cx,
            &mut v,
            step,
            &list[items.start as usize..items.end as usize],
            whole,
        );
        let changed = v.changes();
        drop(st);
        self.out
            .lock()
            .expect("a layout worker panicked")
            .extend(changed);
    }
}

/// Runs `step` for each box of `list`, or each subtree when `whole`.
fn step_boxes(cx: &Cx, v: &mut View, step: Step, list: &[u32], whole: bool) {
    for &b in list {
        match (step, whole) {
            (Step::Intrinsic, false) => layout::intrinsic(cx, v, b),
            (Step::Intrinsic, true) => layout::intrinsic_tree(cx, v, b),
            (Step::Size, false) => layout::size_children(cx, v, b),
            (Step::Size, true) => layout::layout_tree(cx, v, b),
            (Step::Finish, _) => layout::finish(cx, v, b),
        }
    }
}

impl Layout {
    /// A layout engine. With `beams`, each level is split into beams by a
    /// prism-core Router; without, everything runs on the calling thread.
    /// Text is measured with the [`Fixed`] shaper until [`Layout::set_shaper`].
    pub fn new(beams: bool) -> Layout {
        let shared = Arc::new(Shared {
            state: RwLock::default(),
            out: Mutex::default(),
        });
        let router = beams.then(|| {
            let (levels, subtrees) = (shared.clone(), shared.clone());
            Router::new(vec![
                // In the order of LEVEL and SUBTREES.
                JobKind {
                    name: "layout",
                    guess_ns: 3_000.0,
                    gpu: false,
                    run: Arc::new(move |items| levels.run(items, false)),
                },
                JobKind {
                    name: "layout subtrees",
                    guess_ns: 30_000.0,
                    gpu: false,
                    run: Arc::new(move |items| subtrees.run(items, true)),
                },
            ])
        });
        Layout {
            shared,
            router,
            shaper: Arc::new(Fixed),
        }
    }

    /// Measures and shapes text with `shaper` from the next pass on.
    pub fn set_shaper(&mut self, shaper: Arc<dyn Shaper>) {
        self.shaper = shaper;
    }

    /// Lays out a styled page in a window `viewport` wide and high.
    pub fn layout(&mut self, dom: &Dom, styler: &Styler, viewport: [f32; 2]) -> (Page, Report) {
        let boxes = Boxes::build(dom, styler);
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
        let mut report = Report {
            boxes: n,
            ..Report::default()
        };
        if lanes == 1 {
            let mut st = self.write();
            let st = &mut *st;
            let shaper = st.shaper.clone().expect("a shaper is set");
            let cx = Cx {
                boxes: &st.page.boxes,
                shaper: &*shaper,
                viewport,
            };
            let mut v = View::Own(&mut st.page.out);
            layout::intrinsic_tree(&cx, &mut v, 0);
            layout::layout_tree(&cx, &mut v, 0);
            place::place(&cx, &mut v);
        } else {
            self.run_levels(lanes, &mut report);
        }
        let mut st = self.write();
        st.shaper = None;
        (std::mem::take(&mut st.page), report)
    }

    /// The passes level by level, on beams.
    fn run_levels(&mut self, lanes: usize, report: &mut Report) {
        // Levels for step 1 (absolute boxes included) and for steps 2 and
        // 3 (absolute boxes are placed last), each with the subtrees that
        // go out whole.
        let (measure, flow) = {
            let st = self.read();
            let cx = Cx {
                boxes: &st.page.boxes,
                shaper: st.shaper.as_deref().expect("a shaper is set"),
                viewport: st.page.viewport,
            };
            (plan(&cx, true, lanes), plan(&cx, false, lanes))
        };
        report.levels = flow.len();
        report.subtrees = flow.iter().map(|l| l.1.len()).sum();
        for (level, whole) in measure.iter().rev() {
            self.step(Step::Intrinsic, level, whole);
        }
        for (level, whole) in &flow {
            self.step(Step::Size, level, whole);
        }
        for (level, _) in flow.iter().rev() {
            self.step(Step::Finish, level, &[]);
        }
        let mut st = self.write();
        let st = &mut *st;
        let shaper = st.shaper.clone().expect("a shaper is set");
        let cx = Cx {
            boxes: &st.page.boxes,
            shaper: &*shaper,
            viewport: st.page.viewport,
        };
        place::place(&cx, &mut View::Own(&mut st.page.out));
    }

    /// Runs one step for a level's boxes and its whole subtrees, and
    /// takes in the results.
    fn step(&mut self, step: Step, level: &[u32], whole: &[u32]) {
        {
            let mut st = self.write();
            st.step = Some(step);
            st.level = level.to_vec();
            st.subtrees = whole.to_vec();
        }
        for (kind, len) in [(LEVEL, level.len()), (SUBTREES, whole.len())] {
            if len == 0 {
                continue;
            }
            let beam = Beam::new(kind, Priority::Now, 0..len as u32);
            match &mut self.router {
                Some(router) if router.decide(&beam) != Route::Merge => {
                    router.submit(beam);
                    router.wait();
                }
                // Kept on this thread: results are written in place.
                _ => {
                    let mut st = self.write();
                    let st = &mut *st;
                    let cx = Cx {
                        boxes: &st.page.boxes,
                        shaper: st.shaper.as_deref().expect("a shaper is set"),
                        viewport: st.page.viewport,
                    };
                    let whole = kind == SUBTREES;
                    let list = if whole { &st.subtrees } else { &st.level };
                    let step = st.step.expect("a step is set");
                    step_boxes(&cx, &mut View::Own(&mut st.page.out), step, list, whole);
                }
            }
        }
        let changed =
            std::mem::take(&mut *self.shared.out.lock().expect("a layout worker panicked"));
        let mut st = self.write();
        for (b, o) in changed {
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

/// The levels of the tree of boxes as layout walks it (with or without
/// absolute boxes), each split into boxes stepped one at a time and
/// subtrees small enough to go out whole.
fn plan(cx: &Cx, abs: bool, lanes: usize) -> Vec<(Vec<u32>, Vec<u32>)> {
    let n = cx.boxes.len();
    // Subtree sizes, children before parents.
    let mut order = Vec::with_capacity(n);
    let mut stack = vec![0u32];
    let mut kids = Vec::new();
    let mut kids_of: Vec<Vec<u32>> = vec![Vec::new(); n];
    while let Some(b) = stack.pop() {
        order.push(b);
        kids.clear();
        cx.kids(b, abs, &mut kids);
        kids_of[b as usize] = kids.clone();
        stack.extend(kids.iter().copied());
    }
    let mut size = vec![1u32; n];
    for &b in order.iter().rev() {
        for &k in &kids_of[b as usize] {
            size[b as usize] += size[k as usize];
        }
    }
    let budget = (size[0] as usize / (lanes * SUBTREE_SHARE)).max(1) as u32;
    let mut levels = Vec::new();
    let mut now = vec![0u32];
    while !now.is_empty() {
        let (mut one, mut whole, mut next) = (Vec::new(), Vec::new(), Vec::new());
        for b in now {
            if b != 0 && size[b as usize] <= budget && !kids_of[b as usize].is_empty() {
                whole.push(b);
            } else {
                one.push(b);
                next.extend(kids_of[b as usize].iter().copied());
            }
        }
        levels.push((one, whole));
        now = next;
    }
    levels
}
