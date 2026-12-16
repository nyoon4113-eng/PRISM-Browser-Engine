// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tiles: the page cut into squares that are drawn once and kept. Each
//! tile remembers a fingerprint of the items that touch it; a new display
//! list marks only the tiles whose fingerprint changed, and scrolling
//! changes nothing, so it paints only tiles that were never painted.
//!
//! Each item is fingerprinted and placed on the tiles on its own, so the
//! items are a router job that can run in any of its four modes. Its
//! results go into packed columns, one number per item, and each beam
//! writes only the run of items it was given, so lanes never write the
//! same memory. The tile numbers of a run are worked out together from
//! columns of the items' rectangles, eight at a time, which compilers turn
//! into SIMD instructions; that is the job's SIMD form.

use crate::color::Rgba;
use crate::list::{DisplayList, ItemKind};
use crate::svg::Seg;
use prism_core::{Beam, Kind, Policy, Priority, Router, Timings, Topology};
use prism_layout::NONE;
use std::ops::Range;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, RwLock};

/// How wide and tall a tile is, in pixels.
pub const TILE: f32 = 256.0;

/// The most tiles a page keeps, and the most side by side: 16,384 pixels
/// wide, and over three million tall at 1280 wide. Real pages fit; one
/// that sizes a box at 1e38 pixels would otherwise list more tiles than
/// memory holds.
const MOST_TILES: u32 = 1 << 16;
const MOST_COLS: u32 = 64;

/// The page's tiles, in rows from the top-left.
pub struct Tiles {
    cols: u32,
    rows: u32,
    /// Each tile's fingerprint of what is drawn in it.
    prints: Vec<u64>,
    /// Whether each tile's painted pixels show its fingerprint.
    fresh: Vec<bool>,
    /// The items that touch each tile, in paint order, packed: tile `t`'s
    /// are `items[starts[t]..starts[t + 1]]`.
    starts: Vec<u32>,
    items: Vec<u32>,
    /// How many times a tile was handed out to be painted, all told.
    pub paints: u64,
    work: Arc<RwLock<Work>>,
    router: Option<Router>,
}

/// What the item job reads, and the columns it writes.
#[derive(Default)]
struct Work {
    list: Arc<DisplayList>,
    /// Each group's fingerprint, with its parents'.
    groups: Vec<u64>,
    /// Items the compositor draws over the tiles.
    lifted: Vec<bool>,
    cols: u32,
    rows: u32,
    /// Each item's fingerprint.
    print: Vec<AtomicU64>,
    /// The tiles each item touches: columns `first_col..end_col` of rows
    /// `first_row..end_row`. Hidden and lifted items touch none.
    first_col: Vec<AtomicU32>,
    end_col: Vec<AtomicU32>,
    first_row: Vec<AtomicU32>,
    end_row: Vec<AtomicU32>,
}

impl Tiles {
    /// No tiles yet. With `beams`, a prism-core Router picks how the items
    /// of each new display list are worked through (one thread, SIMD,
    /// beams or SIMD in beams), starting from the settings and timings
    /// saved for this computer; without, this thread does them with SIMD.
    pub fn new(beams: bool) -> Tiles {
        let work = Arc::<RwLock<Work>>::default();
        let router = beams.then(|| {
            let (plain, simd) = (work.clone(), work.clone());
            let kind = Kind {
                name: "tiles",
                guess_ns: 300.0,
                gpu: false,
                run: Arc::new(move |items| read(&plain).run(items, false)),
                simd: Some(Arc::new(move |items| read(&simd).run(items, true))),
            };
            let mut router = Router::with(vec![kind], Policy::saved(), &Topology::detect());
            router.use_timings(&Timings::saved());
            router
        });
        Tiles {
            cols: 0,
            rows: 0,
            prints: Vec::new(),
            fresh: Vec::new(),
            starts: vec![0],
            items: Vec::new(),
            paints: 0,
            work,
            router,
        }
    }

    /// The router, when the items are worked through by one.
    pub fn router_mut(&mut self) -> Option<&mut Router> {
        self.router.as_mut()
    }

    pub fn len(&self) -> usize {
        self.prints.len()
    }

    pub fn is_empty(&self) -> bool {
        self.prints.is_empty()
    }

    /// Takes a new display list for the page. Gives how many painted tiles
    /// changed and must be painted again when they are next seen.
    pub fn update(&mut self, list: &Arc<DisplayList>) -> usize {
        // A page too big to keep is cut down to its top-left: its tiles
        // number at most MOST_TILES, and a NaN size counts as one tile.
        let side = |a: f32, most: u32| (a / TILE).ceil().max(1.0).min(most as f32) as u32;
        let cols = side(list.size[0], MOST_COLS);
        let rows = side(list.size[1], MOST_TILES / cols);
        let n = list.items.len();
        {
            let mut w = self.work.write().expect("a tile worker panicked");
            w.list = list.clone();
            w.groups = group_prints(list);
            w.lifted.clear();
            w.lifted.resize(n, false);
            for &i in &list.lifted {
                w.lifted[i as usize] = true;
            }
            (w.cols, w.rows) = (cols, rows);
            let fit = |c: &mut Vec<AtomicU32>| c.resize_with(n, AtomicU32::default);
            w.print.resize_with(n, AtomicU64::default);
            fit(&mut w.first_col);
            fit(&mut w.end_col);
            fit(&mut w.first_row);
            fit(&mut w.end_row);
        }
        match &mut self.router {
            Some(router) => {
                router.run(Beam::new(0, Priority::Now, 0..n as u32), n as u32);
            }
            // Without the router, on this thread in the SIMD form, which
            // is never slower there.
            None => read(&self.work).run(0..n as u32, true),
        }

        // Count each tile's items, then list them, in paint order.
        let w = read(&self.work);
        let tiles = (cols * rows) as usize;
        let at = |c: &[AtomicU32], i: usize| c[i].load(Relaxed);
        let spans = |i: usize| {
            let (c0, c1) = (at(&w.first_col, i), at(&w.end_col, i));
            (at(&w.first_row, i)..at(&w.end_row, i))
                .flat_map(move |row| (c0..c1).map(move |col| (row * cols + col) as usize))
        };
        let mut starts = std::mem::take(&mut self.starts);
        starts.clear();
        starts.resize(tiles + 1, 0);
        for i in 0..n {
            for t in spans(i) {
                starts[t + 1] += 1;
            }
        }
        for t in 0..tiles {
            starts[t + 1] += starts[t];
        }
        let mut next = starts[..tiles].to_vec();
        self.items.clear();
        self.items.resize(starts[tiles] as usize, 0);
        let seed = mix(SEED, u64::from(u32::from_ne_bytes(list.background)));
        let mut prints = vec![seed; tiles];
        for (i, print) in w.print.iter().enumerate().take(n) {
            let print = print.load(Relaxed);
            for t in spans(i) {
                prints[t] = mix(prints[t], print);
                self.items[next[t] as usize] = i as u32;
                next[t] += 1;
            }
        }
        drop(w);
        self.starts = starts;

        let mut changed = 0;
        let mut fresh = vec![false; tiles];
        if cols == self.cols {
            for ((f, new), (&was, old)) in fresh
                .iter_mut()
                .zip(&prints)
                .zip(self.fresh.iter().zip(&self.prints))
            {
                *f = was && old == new;
                changed += usize::from(was && !*f);
            }
        } else {
            changed = self.fresh.iter().filter(|&&f| f).count();
        }
        self.cols = cols;
        self.rows = rows;
        self.prints = prints;
        self.fresh = fresh;
        changed
    }

    /// The tiles that cover `view` (x, y, width, height on the page), row
    /// by row.
    pub fn in_view(&self, view: [f32; 4]) -> impl Iterator<Item = u32> + use<> {
        let first = |a: f32| (a / TILE).floor().max(0.0) as u32;
        let last = |a: f32, n: u32| ((a / TILE).ceil().max(0.0) as u32).min(n);
        let cols = self.cols;
        let (c0, c1) = (first(view[0]), last(view[0] + view[2], cols));
        (first(view[1])..last(view[1] + view[3], self.rows))
            .flat_map(move |row| (c0..c1).map(move |col| row * cols + col))
    }

    /// The tiles that cover `view` and are not painted yet, which now
    /// count as painted.
    pub fn to_paint(&mut self, view: [f32; 4]) -> Vec<u32> {
        let mut out = Vec::new();
        for t in self.in_view(view) {
            let fresh = &mut self.fresh[t as usize];
            if !*fresh {
                *fresh = true;
                out.push(t);
            }
        }
        self.paints += out.len() as u64;
        out
    }

    /// Marks tile `t` as not painted, as when its pixels were thrown away
    /// to make room for others.
    pub fn forget(&mut self, t: u32) {
        if let Some(fresh) = self.fresh.get_mut(t as usize) {
            *fresh = false;
        }
    }

    /// Where tile `t` is on the page: x, y, width, height.
    pub fn rect(&self, t: u32) -> [f32; 4] {
        let (row, col) = (t / self.cols, t % self.cols);
        [col as f32 * TILE, row as f32 * TILE, TILE, TILE]
    }

    /// The items to draw in tile `t`, in order.
    pub fn items(&self, t: u32) -> &[u32] {
        let t = t as usize;
        &self.items[self.starts[t] as usize..self.starts[t + 1] as usize]
    }

    /// The one color tile `t` is, when its last item is an opaque fill
    /// that covers it whole and is drawn as it is: in no see-through,
    /// moved or fixed group, and inside its groups' clips. Nothing under
    /// that fill shows, so the tile needs only filling, not drawing.
    pub fn solid(&self, t: u32) -> Option<Rgba> {
        let &last = self.items(t).last()?;
        let w = read(&self.work);
        let list = &*w.list;
        let item = list.items.get(last as usize)?;
        let ItemKind::Fill(color) = item.kind else {
            return None;
        };
        let [x, y, width, height] = self.rect(t);
        let covers = |r: [f32; 4]| {
            r[0] <= x && r[1] <= y && r[0] + r[2] >= x + width && r[1] + r[3] >= y + height
        };
        if color[3] != 255 || !covers(item.rect) {
            return None;
        }
        let mut g = item.group;
        while let Some(group) = list.groups.get(g as usize) {
            let plain = group.opacity >= 1.0
                && group.transform.is_none()
                && group.motion.is_none()
                && !group.fixed
                && group.clip.is_none_or(covers);
            if !plain {
                return None;
            }
            g = group.parent;
        }
        Some(color)
    }
}

fn read(work: &RwLock<Work>) -> std::sync::RwLockReadGuard<'_, Work> {
    work.read().expect("a tile worker panicked")
}

/// How many items the SIMD form works out together.
const WIDE: usize = 8;

impl Work {
    /// Fingerprints `items` and works out the tiles each touches, with the
    /// SIMD form if `simd`.
    fn run(&self, items: Range<u32>, simd: bool) {
        let list = &*self.list;
        let len = items.len();
        // This run's rectangles, as columns; hidden items are empty.
        let mut rect = [
            vec![0.0f32; len],
            vec![0.0; len],
            vec![0.0; len],
            vec![0.0; len],
        ];
        for (k, i) in items.clone().enumerate() {
            let i = i as usize;
            let item = &list.items[i];
            let shown = (!self.lifted[i]).then(|| list.shown(item)).flatten();
            if let Some(r) = shown {
                for (c, v) in rect.iter_mut().zip(r) {
                    c[k] = v;
                }
                let group = self.groups[item.group as usize];
                self.print[i].store(item_print(list, i, group), Relaxed);
            }
        }
        let [x, y, w, h] = &rect;
        let start = items.start as usize;
        let store = |c: &[AtomicU32], at: usize, v: &[u32]| {
            for (slot, &v) in c[at..at + v.len()].iter().zip(v) {
                slot.store(v, Relaxed);
            }
        };
        if simd {
            let mut k = 0;
            while k < len {
                let m = WIDE.min(len - k);
                let (c0, c1) = spans_wide(&x[k..k + m], &w[k..k + m], self.cols);
                let (r0, r1) = spans_wide(&y[k..k + m], &h[k..k + m], self.rows);
                store(&self.first_col, start + k, &c0[..m]);
                store(&self.end_col, start + k, &c1[..m]);
                store(&self.first_row, start + k, &r0[..m]);
                store(&self.end_row, start + k, &r1[..m]);
                k += m;
            }
        } else {
            for k in 0..len {
                let (c0, c1) = span(x[k], w[k], self.cols);
                let (r0, r1) = span(y[k], h[k], self.rows);
                store(&self.first_col, start + k, &[c0]);
                store(&self.end_col, start + k, &[c1]);
                store(&self.first_row, start + k, &[r0]);
                store(&self.end_row, start + k, &[r1]);
            }
        }
    }
}

/// The tiles from `a` to `a + len` along one side, of `n`: first and end.
fn span(a: f32, len: f32, n: u32) -> (u32, u32) {
    let first = (a / TILE).floor().max(0.0) as u32;
    let end = (((a + len) / TILE).ceil() as u32).min(n);
    (first, end)
}

/// [`span`] for up to [`WIDE`] sides at once. Written without calls or
/// branches over fixed-size arrays, so it compiles to SIMD instructions:
/// dividing by 256 is multiplying by 1/256, exactly; floor and ceiling
/// come from truncating, which SSE2 has and floor and ceiling do not.
fn spans_wide(a: &[f32], len: &[f32], n: u32) -> ([u32; WIDE], [u32; WIDE]) {
    let (mut av, mut lv) = ([0.0f32; WIDE], [0.0f32; WIDE]);
    av[..a.len()].copy_from_slice(a);
    lv[..len.len()].copy_from_slice(len);
    let (mut first, mut end) = ([0u32; WIDE], [0u32; WIDE]);
    let n = n.min(i32::MAX as u32) as i32;
    for k in 0..WIDE {
        // Below zero, truncating rounds up where floor rounds down, but
        // both give zero once kept at zero or more.
        first[k] = ((av[k] * (1.0 / TILE)) as i32).max(0) as u32;
        let q = (av[k] + lv[k]) * (1.0 / TILE);
        let t = q as i32;
        // Saturating: a huge q truncates to i32::MAX already.
        end[k] = t.saturating_add(i32::from((t as f32) < q)).clamp(0, n) as u32;
    }
    (first, end)
}

const SEED: u64 = 0xcbf2_9ce4_8422_2325;

/// Adds `x` to fingerprint `h`.
fn mix(h: u64, x: u64) -> u64 {
    (h.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95)
}

fn mix_f32s(h: u64, xs: &[f32]) -> u64 {
    xs.iter().fold(h, |h, x| mix(h, u64::from(x.to_bits())))
}

/// Each group's fingerprint, with its parents'.
fn group_prints(list: &DisplayList) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::with_capacity(list.groups.len());
    for g in &list.groups {
        let up = if g.parent == NONE {
            SEED
        } else {
            out[g.parent as usize]
        };
        let clip = g.clip.unwrap_or([f32::NAN; 4]);
        let h = mix_f32s(
            mix(up, u64::from(g.fixed)),
            &[g.opacity, clip[0], clip[1], clip[2], clip[3]],
        );
        out.push(match g.transform {
            Some(m) => mix_f32s(h, &m),
            None => h,
        });
    }
    out
}

/// The fingerprint of item `i`: everything that changes how it looks.
fn item_print(list: &DisplayList, i: usize, group: u64) -> u64 {
    let item = &list.items[i];
    let h = mix_f32s(group, &item.rect);
    match &item.kind {
        ItemKind::Fill(c) => mix(h, u64::from(u32::from_ne_bytes(*c))),
        ItemKind::Shadow {
            color,
            shape,
            radii,
            blur,
            hole,
            hole_radii,
        } => {
            let h = mix_f32s(
                mix_f32s(mix_f32s(mix_f32s(h, shape), radii), hole),
                hole_radii,
            );
            mix(mix_f32s(h, &[*blur]), u64::from(u32::from_ne_bytes(*color)))
        }
        ItemKind::Gradient { blend, radii } => {
            let h = mix_f32s(mix_f32s(mix_f32s(h, radii), &blend.from), &blend.to);
            let h = mix(h, blend.kind as u64 | u64::from(blend.repeating) << 2);
            blend.stops.iter().fold(h, |h, (at, c)| {
                mix(mix_f32s(h, &[*at]), u64::from(u32::from_ne_bytes(*c)))
            })
        }
        ItemKind::Rounded {
            fill,
            radii,
            border,
            border_color,
        } => {
            let h = mix_f32s(h, radii);
            let h = mix(h, u64::from(u32::from_ne_bytes(*fill)));
            mix(
                mix_f32s(h, &[*border]),
                u64::from(u32::from_ne_bytes(*border_color)),
            )
        }
        ItemKind::Border {
            widths,
            colors,
            styles,
        } => {
            let h = colors.iter().fold(mix_f32s(h, widths), |h, c| {
                mix(h, u64::from(u32::from_ne_bytes(*c)))
            });
            mix(h, u64::from(u32::from_ne_bytes(*styles)))
        }
        ItemKind::Picture {
            key, place, repeat, ..
        } => mix(
            mix_f32s(mix(h, *key), place),
            u64::from(repeat[0]) | u64::from(repeat[1]) << 1,
        ),
        ItemKind::Shape(shape) => {
            let h = mix(h, u64::from(u32::from_ne_bytes(shape.color)));
            let h = mix(
                mix_f32s(h, &[shape.stroke]),
                u64::from(shape.even_odd) | u64::from(shape.round) << 1,
            );
            shape.segs.iter().fold(h, |h, s| match *s {
                Seg::Move(a) => mix_f32s(mix(h, 1), &a),
                Seg::Line(a) => mix_f32s(mix(h, 2), &a),
                Seg::Quad(a, b) => mix_f32s(mix_f32s(mix(h, 3), &a), &b),
                Seg::Cubic(a, b, c) => mix_f32s(mix_f32s(mix_f32s(mix(h, 4), &a), &b), &c),
                Seg::Close => mix(h, 5),
            })
        }
        ItemKind::Glyphs {
            font,
            size,
            color,
            glyphs,
        } => {
            let h = mix(
                mix_f32s(mix(h, u64::from(*font)), &[*size]),
                u64::from(u32::from_ne_bytes(*color)),
            );
            list.glyphs[glyphs.start as usize..glyphs.end as usize]
                .iter()
                .fold(h, |h, g| mix_f32s(mix(h, u64::from(g.id)), &[g.x, g.y]))
        }
    }
}
