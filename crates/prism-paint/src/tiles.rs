// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tiles: the page cut into squares that are drawn once and kept. Each
//! tile remembers a fingerprint of the items that touch it; a new display
//! list marks only the tiles whose fingerprint changed, and scrolling
//! changes nothing, so it paints only tiles that were never painted.

use crate::list::{DisplayList, ItemKind};
use prism_layout::NONE;

/// How wide and tall a tile is, in pixels.
pub const TILE: f32 = 256.0;

/// The page's tiles, in rows from the top-left.
#[derive(Debug, Default)]
pub struct Tiles {
    cols: u32,
    rows: u32,
    tiles: Vec<Tile>,
    /// How many times a tile was handed out to be painted, all told.
    pub paints: u64,
}

#[derive(Debug, Default, Clone)]
struct Tile {
    /// The fingerprint of what is drawn in it.
    print: u64,
    /// Its painted pixels show `print`.
    fresh: bool,
    /// The items that touch it, in paint order.
    items: Vec<u32>,
}

impl Tiles {
    pub fn new() -> Tiles {
        Tiles::default()
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Takes a new display list for the page. Gives how many painted tiles
    /// changed and must be painted again when they are next seen.
    pub fn update(&mut self, list: &DisplayList) -> usize {
        let cols = (list.size[0] / TILE).ceil().max(1.0) as u32;
        let rows = (list.size[1] / TILE).ceil().max(1.0) as u32;
        let seed = mix(SEED, u64::from(u32::from_ne_bytes(list.background)));
        let mut new = vec![
            Tile {
                print: seed,
                ..Tile::default()
            };
            (cols * rows) as usize
        ];
        let groups = group_prints(list);
        let mut lifted = list.lifted.iter().peekable();
        for (i, item) in list.items.iter().enumerate() {
            if lifted.next_if_eq(&&(i as u32)).is_some() {
                continue;
            }
            let Some([x, y, w, h]) = list.shown(item) else {
                continue;
            };
            let print = item_print(list, i, groups[item.group as usize]);
            let span = |a: f32, len: f32, n: u32| {
                let first = (a / TILE).floor().max(0.0) as u32;
                let last = (((a + len) / TILE).ceil() as u32).min(n);
                first..last
            };
            for row in span(y, h, rows) {
                for col in span(x, w, cols) {
                    let t = &mut new[(row * cols + col) as usize];
                    t.print = mix(t.print, print);
                    t.items.push(i as u32);
                }
            }
        }
        let mut changed = 0;
        if cols == self.cols {
            for (t, old) in new.iter_mut().zip(&self.tiles) {
                t.fresh = old.fresh && old.print == t.print;
                changed += usize::from(old.fresh && !t.fresh);
            }
        } else {
            changed = self.tiles.iter().filter(|t| t.fresh).count();
        }
        self.cols = cols;
        self.rows = rows;
        self.tiles = new;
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
            let tile = &mut self.tiles[t as usize];
            if !tile.fresh {
                tile.fresh = true;
                out.push(t);
            }
        }
        self.paints += out.len() as u64;
        out
    }

    /// Marks tile `t` as not painted, as when its pixels were thrown away
    /// to make room for others.
    pub fn forget(&mut self, t: u32) {
        if let Some(tile) = self.tiles.get_mut(t as usize) {
            tile.fresh = false;
        }
    }

    /// Where tile `t` is on the page: x, y, width, height.
    pub fn rect(&self, t: u32) -> [f32; 4] {
        let (row, col) = (t / self.cols, t % self.cols);
        [col as f32 * TILE, row as f32 * TILE, TILE, TILE]
    }

    /// The items to draw in tile `t`, in order.
    pub fn items(&self, t: u32) -> &[u32] {
        &self.tiles[t as usize].items
    }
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
