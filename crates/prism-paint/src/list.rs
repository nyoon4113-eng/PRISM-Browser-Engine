// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The display list: everything to draw on a page, in the order CSS says
//! to draw it (CSS 2.1 appendix E).

use crate::color::{Rgba, rgba};
use crate::decor::{self, Blend};
use crate::motion::{self, Matrix, Motion, union};
use crate::pictures::{Area, Pictures, image_source};
use prism_css::{Image, Styler, Value, kw};
use prism_dom::Dom;
use prism_layout::{
    ABS, BoxData, Extra, FLOAT, FragKind, Kind, Lines, NONE, Page, Para, Position, Shaped,
};
use std::cmp::Ordering;
use std::ops::Range;
use std::sync::Arc;

/// What to draw on a page, front to back in `items`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DisplayList {
    /// How big the page is: at least the window, more if it scrolls.
    pub size: [f32; 2],
    /// The color under everything: the root's or the body's background,
    /// or white.
    pub background: Rgba,
    /// Groups of items drawn together: clipped, see-through or fixed to
    /// the window. Group 0 is the whole page; parents come before their
    /// children.
    pub groups: Vec<Group>,
    pub items: Vec<Item>,
    /// The glyphs of every `Glyphs` item.
    pub glyphs: Vec<PlacedGlyph>,
    /// The items the compositor draws over the page's tiles, in order:
    /// fixed boxes, animated boxes, and what is painted after an animated
    /// box where it can reach. They are not in the tiles.
    pub lifted: Vec<u32>,
}

/// Items that are drawn together, as one layer.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The group it sits in; [`NONE`] for group 0.
    pub parent: u32,
    /// How see-through the whole group is, 0 to 1 (`opacity`).
    pub opacity: f32,
    /// Nothing is drawn outside this rectangle (x, y, width, height): the
    /// clips of all the group's parents, taken together.
    pub clip: Option<[f32; 4]>,
    /// The group stays put in the window when the page scrolls
    /// (`position: fixed`), so it is not in the page's tiles.
    pub fixed: bool,
    /// Moves what is in the group (`transform`), inside its parent's
    /// moves. Its clip is in the moved coordinates, and does not take in
    /// the clips of the groups around it.
    pub transform: Option<Matrix>,
    /// The animations of the group's box, which the compositor runs; its
    /// opacity and transform come from them.
    pub motion: Option<Arc<Motion>>,
    /// This group or one around it has [`Group::motion`]: its items are
    /// lifted out of the tiles.
    pub moving: bool,
}

/// One thing to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Where it is on the page: x, y, width, height. Nothing of it is drawn
    /// outside.
    pub rect: [f32; 4],
    pub group: u32,
    pub kind: ItemKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    /// Fill the rectangle with a color.
    Fill(Rgba),
    /// A border inside the rectangle.
    Border(Box<Border>),
    /// A rectangle with rounded corners (`border-radius`).
    Rounded(Box<Rounded>),
    /// A shadow under a box (`box-shadow`). The item's rectangle takes in
    /// the blur.
    Shadow(Box<Shadow>),
    /// A gradient filling the rectangle, with rounded corners.
    Gradient(Arc<Blend>),
    /// A shape from an `<svg>` picture, filled or stroked.
    Shape(Arc<crate::svg::Outline>),
    /// A decoded picture (a PNG or GIF from `url(...)`).
    Picture(Box<Placed>),
    /// Glyphs of one font: the shaper's key for the font, its size in
    /// pixels, and a range of [`DisplayList::glyphs`].
    Glyphs {
        font: u32,
        size: f32,
        color: Rgba,
        glyphs: Range<u32>,
    },
}

/// A glyph and where its baseline starts on the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedGlyph {
    pub id: u32,
    pub x: f32,
    pub y: f32,
}

/// A border: the widths, colors and styles (keyword numbers of
/// `border-top-style`) of the top, right, bottom and left.
#[derive(Debug, Clone, PartialEq)]
pub struct Border {
    pub widths: [f32; 4],
    pub colors: [Rgba; 4],
    pub styles: [u8; 4],
}

/// Rounded corners: the radii of the top-left, top-right, bottom-right and
/// bottom-left. The rectangle is filled with `fill`, and a border `border`
/// pixels wide in `border_color` runs around the inside of its edge.
#[derive(Debug, Clone, PartialEq)]
pub struct Rounded {
    pub fill: Rgba,
    pub radii: [f32; 4],
    pub border: f32,
    pub border_color: Rgba,
}

/// A shadow: the rounded rectangle `shape` in `color`, blurred by `blur`
/// pixels. Nothing is drawn inside `hole`, the box's own border box with
/// corners `hole_radii`: an outer shadow only shows outside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Shadow {
    pub color: Rgba,
    pub shape: [f32; 4],
    pub radii: [f32; 4],
    pub blur: f32,
    pub hole: [f32; 4],
    pub hole_radii: [f32; 4],
}

/// A picture and where it goes: its first copy fills `place` (x, y, width,
/// height), and copies repeat from it across and down where `repeat` says,
/// inside the item's rectangle.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub picture: Arc<prism_image::Picture>,
    /// Names the picture, and stays the same each time the page is
    /// painted, so the GPU stage can keep it uploaded.
    pub key: u64,
    pub place: [f32; 4],
    pub repeat: [bool; 2],
}

/// The name of a canvas's picture among the page's [`Pictures`].
pub fn canvas_name(node: prism_dom::NodeId) -> String {
    format!("canvas:{}", node.index())
}

impl DisplayList {
    /// Builds the display list of a laid-out page.
    pub fn build(dom: &Dom, page: &Page) -> DisplayList {
        DisplayList::build_with(dom, page, &mut Pictures::default(), None)
    }

    /// Builds it with the pictures fetched for the page. Those it needs that
    /// are not there are noted (see [`Pictures::take_missing`]). `styler` is
    /// asked how the page's sheets paint the shapes of its `<svg>`s.
    pub fn build_with(
        dom: &Dom,
        page: &Page,
        pictures: &mut Pictures,
        styler: Option<&Styler>,
    ) -> DisplayList {
        let mut b = Builder {
            page,
            dom,
            list: DisplayList {
                size: page.viewport,
                background: [255; 4],
                groups: vec![Group::default()],
                ..DisplayList::default()
            },
            canvas_from: NONE,
            lined: lined(page),
            pictures: std::mem::take(pictures),
            styler,
        };
        if page.boxes.is_empty() {
            *pictures = b.pictures;
            return b.list;
        }
        b.canvas(dom);
        let right = page.out.iter().map(|o| o.page[0] + o.w).fold(0.0, f32::max);
        b.list.size = [page.viewport[0].max(right), page.height()];
        // Room for every glyph at once: growing a list this long bit by
        // bit copies it over and over.
        let glyphs = page.out.iter().map(|o| match o.extra.as_deref() {
            Some(Extra::Lines(para, Some(_))) => para.shaped.glyphs.len(),
            _ => 0,
        });
        b.list.glyphs.reserve_exact(glyphs.sum());
        let mut layer = Layer::default();
        b.canvas_layers(&mut layer.own);
        b.root(0, &mut layer, 0);
        b.list.items = layer.flatten();
        b.list.lift();
        *pictures = b.pictures;
        b.list
    }

    /// Works out [`DisplayList::lifted`]: items in fixed or animated
    /// groups, and then each later item that overlaps where a lifted
    /// animated item can be, since it must still be drawn over it.
    fn lift(&mut self) {
        let groups = &self.groups;
        // Each animated group's reach: where its items can be.
        let mut reach: Vec<Option<[f32; 4]>> = vec![None; groups.len()];
        for item in &self.items {
            let g = &groups[item.group as usize];
            if g.moving {
                let r = &mut reach[item.group as usize];
                *r = Some(r.map_or(item.rect, |r| union(r, item.rect)));
            }
        }
        // Groups in animated ones report to the nearest animated one.
        for g in (0..groups.len()).rev() {
            if let (Some(r), None) = (reach[g], &groups[g].motion) {
                let up = groups[g].parent as usize;
                if up < groups.len() {
                    reach[up] = Some(reach[up].map_or(r, |u| union(u, r)));
                }
                reach[g] = None;
            }
        }
        for (g, r) in reach.iter_mut().enumerate() {
            if let (Some(rect), Some(m)) = (*r, &groups[g].motion) {
                *r = Some(m.reach(rect));
            }
        }
        let mut zones: Vec<[f32; 4]> = reach.into_iter().flatten().collect();
        let mut seen_moving = false;
        let mut lifted = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            let g = &groups[item.group as usize];
            let lift = g.fixed
                || g.moving
                || (seen_moving
                    && self.shown(item).is_some_and(|r| {
                        let over = zones.iter().any(|z| {
                            let o = intersect(*z, r);
                            o[2] > 0.0 && o[3] > 0.0
                        });
                        if over {
                            zones.push(r);
                        }
                        over
                    }));
            seen_moving |= g.moving;
            if lift {
                lifted.push(i as u32);
            }
        }
        self.lifted = lifted;
    }

    /// The list with its animations stopped where they are at `t`
    /// seconds: each animated group gets that moment's opacity and
    /// transform, and nothing is lifted for it any more.
    pub fn settled(&self, t: f32) -> DisplayList {
        let mut list = self.clone();
        for g in &mut list.groups {
            g.moving = false;
            if let Some(m) = g.motion.take() {
                let (opacity, matrix) = m.at(t);
                g.opacity = opacity;
                g.transform = Some(matrix);
            }
        }
        list.lift();
        list
    }

    /// Whether an animation can still change something after `t` seconds.
    pub fn running(&self, t: f32) -> bool {
        self.groups
            .iter()
            .any(|g| g.motion.as_ref().is_some_and(|m| m.running(t)))
    }

    /// The part of `item` that can show: its rectangle inside its group's
    /// clip. `None` if nothing of it shows.
    pub fn shown(&self, item: &Item) -> Option<[f32; 4]> {
        let r = match self.groups[item.group as usize].clip {
            Some(clip) => intersect(item.rect, clip),
            None => item.rect,
        };
        if r[2] <= 0.0 || r[3] <= 0.0 {
            return None;
        }
        // Moved by the transforms of its groups, innermost first.
        let mut r = r;
        let mut g = item.group;
        while g != NONE {
            let group = &self.groups[g as usize];
            if let Some(m) = group.transform {
                r = motion::bounds(m, r);
            }
            g = group.parent;
        }
        Some(r)
    }

    /// Where `item` can show in the window when the page is scrolled down
    /// `scroll` CSS pixels, `time` seconds into its animations: the part
    /// [`DisplayList::shown`] gives, moved as the painter moves it. Each
    /// animated group moves it as it is at `time`, a fixed group starts
    /// again from the window, and anything else scrolls with the page.
    pub fn on_screen(&self, item: &Item, scroll: f32, time: f32) -> Option<[f32; 4]> {
        let mut r = match self.groups[item.group as usize].clip {
            Some(clip) => intersect(item.rect, clip),
            None => item.rect,
        };
        if r[2] <= 0.0 || r[3] <= 0.0 {
            return None;
        }
        let mut g = item.group;
        while let Some(group) = self.groups.get(g as usize) {
            let matrix = match &group.motion {
                Some(m) => Some(m.at(time).1),
                None => group.transform,
            };
            if let Some(m) = matrix {
                r = motion::bounds(m, r);
            }
            let up = self.groups.get(group.parent as usize);
            if group.fixed && !up.is_some_and(|u| u.fixed) {
                return Some(r);
            }
            g = group.parent;
        }
        Some([r[0], r[1] - scroll, r[2], r[3]])
    }
}

/// The overlap of two rectangles; its size is 0 or less if they do not
/// meet.
pub fn intersect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x = a[0].max(b[0]);
    let y = a[1].max(b[1]);
    let w = (a[0] + a[2]).min(b[0] + b[2]) - x;
    let h = (a[1] + a[3]).min(b[1] + b[3]) - y;
    [x, y, w, h]
}

/// What paints in a stacking context, in steps: the root's background,
/// then contexts below 0, blocks, floats, what is in lines, positioned
/// boxes and contexts at 0, and contexts above 0.
#[derive(Default)]
struct Layer {
    own: Vec<Item>,
    below: Vec<(i32, Vec<Item>)>,
    blocks: Vec<Item>,
    floats: Vec<Item>,
    inlines: Vec<Item>,
    zero: Vec<Vec<Item>>,
    above: Vec<(i32, Vec<Item>)>,
}

impl Layer {
    fn flatten(mut self) -> Vec<Item> {
        // Stable sorts keep page order between equal z-indexes.
        self.below.sort_by_key(|l| l.0);
        self.above.sort_by_key(|l| l.0);
        let mut out = self.own;
        out.extend(self.below.into_iter().flat_map(|l| l.1));
        out.extend(self.blocks);
        out.extend(self.floats);
        out.extend(self.inlines);
        out.extend(self.zero.into_iter().flatten());
        out.extend(self.above.into_iter().flat_map(|l| l.1));
        out
    }
}

/// How a box takes part in painting.
#[derive(Clone, Copy)]
enum Role {
    /// It makes a stacking context with this z-index.
    Context(i32),
    /// Positioned, with `z-index: auto`: painted whole, after the flow.
    Positioned,
    /// Floats and inline-blocks are painted whole, as if they made a
    /// stacking context, but any real ones inside belong to the parent's.
    Float,
    Atomic,
    /// Painted in steps with its parent.
    Flow,
}

struct Builder<'a> {
    page: &'a Page,
    dom: &'a Dom,
    list: DisplayList,
    /// The box whose background became the canvas's, so it is not painted
    /// again.
    canvas_from: u32,
    /// For each box, the nearest of it and the boxes above that may draw a
    /// line under, over or through its text, or [`NONE`].
    lined: Vec<u32>,
    pictures: Pictures,
    /// Knows how the sheets paint the shapes of pictures.
    styler: Option<&'a Styler>,
}

impl Builder<'_> {
    /// The canvas takes the root element's background, or the body's if
    /// the root has none (CSS 2.1 14.2).
    fn canvas(&mut self, dom: &Dom) {
        let boxes = &self.page.boxes;
        let Some(root) = boxes.children(0).next() else {
            return;
        };
        let name = |b: u32| boxes.get(b).node.map(|n| dom.name(n));
        let mut from = root;
        let none = |b: u32| {
            let css = &boxes.get(b).style.css;
            background(self.page, b)[3] == 0
                && (css.is_plain() || !pictured(css.background_image()))
        };
        if none(root)
            && name(root) == Some("html")
            && let Some(body) = boxes.children(root).find(|&c| name(c) == Some("body"))
        {
            from = body;
        }
        let color = background(self.page, from);
        if color[3] > 0 {
            self.list.background = color;
        }
        self.canvas_from = from;
    }

    /// The canvas's background pictures: placed in the root element's box,
    /// and drawn over the whole page.
    fn canvas_layers(&mut self, out: &mut Vec<Item>) {
        let page = self.page;
        if self.canvas_from == NONE || page.boxes.get(self.canvas_from).style.css.is_plain() {
            return;
        }
        let Some(root) = page.boxes.children(0).next() else {
            return;
        };
        let o = &page.out[root as usize];
        let area = Area {
            origin: [o.page[0], o.page[1], o.w, o.h],
            clip: [0.0, 0.0, self.list.size[0], self.list.size[1]],
            group: 0,
        };
        let css = &page.boxes.get(self.canvas_from).style.css;
        let Value::List(list) = css.background_image() else {
            return;
        };
        for (i, v) in list.iter().enumerate().rev() {
            let Value::Image(image) = v else { continue };
            match &**image {
                Image::Url(url) => self.pictures.layer(url, css, i, None, &area, out),
                Image::Gradient(g) => {
                    // It starts again below each time it ends.
                    let [x, mut y, w, h] = area.origin;
                    let step = h.max(self.list.size[1] / 64.0);
                    y -= (y / step).ceil() * step;
                    while y < self.list.size[1] && w > 0.0 && h > 0.0 {
                        let rect = [x, y, w, h];
                        if let Some(kind) = decor::gradient(g, rect, [0.0; 4]) {
                            out.push(Item {
                                rect,
                                group: 0,
                                kind,
                            });
                        }
                        y += step;
                    }
                }
            }
        }
    }

    /// Whether `b` is a box layout put around some of its parent's content.
    /// It holds the parent's style for its text to take, but the parent
    /// itself already shows that style's background, opacity and transform.
    fn wraps(&self, b: u32) -> bool {
        let boxes = &self.page.boxes;
        let d = boxes.get(b);
        d.node.is_none()
            && d.parent != NONE
            && Arc::ptr_eq(&d.style.css, &boxes.get(d.parent).style.css)
    }

    fn role(&self, b: u32) -> Role {
        let boxes = &self.page.boxes;
        let d = boxes.get(b);
        if matches!(d.kind, Kind::Text | Kind::Break | Kind::Marker) || b == 0 || self.wraps(b) {
            return Role::Flow;
        }
        let css = &d.style.css;
        let z = match css.z_index() {
            Value::Number(n) => Some(*n as i32),
            _ => None,
        };
        let position = d.style.position;
        let item = d.parent != NONE && matches!(boxes.get(d.parent).kind, Kind::Flex | Kind::Grid);
        if opacity(css.opacity()) < 1.0
            || position == Position::Fixed
            || *css.clip_path() != Value::Keyword(0)
            || (d.kind != Kind::Inline && (css.has_transform() || animated(css)))
            || (z.is_some() && (position != Position::Static || item))
        {
            Role::Context(z.unwrap_or(0))
        } else if position != Position::Static {
            Role::Positioned
        } else if d.has(FLOAT) {
            Role::Float
        } else if d.is_inline_level() && d.kind != Kind::Inline {
            Role::Atomic
        } else {
            Role::Flow
        }
    }

    /// Adds `group` to the list, in its parent, and gives its number.
    /// Its clip takes in its parent's, unless it moves.
    fn group(&mut self, mut group: Group) -> u32 {
        let up = &self.list.groups[group.parent as usize];
        let moves = group.transform.is_some() || group.motion.is_some();
        if !moves {
            group.clip = match (up.clip, group.clip) {
                (Some(a), Some(b)) => Some(intersect(a, b)),
                (a, b) => a.or(b),
            };
        }
        group.fixed |= up.fixed;
        group.moving = up.moving || group.motion.is_some();
        self.list.groups.push(group);
        self.list.groups.len() as u32 - 1
    }

    /// The transform and animations of box `b`, as a group's.
    fn motion(&self, b: u32) -> (Option<Matrix>, Option<Arc<Motion>>) {
        let d = self.page.boxes.get(b);
        let css = &d.style.css;
        let funcs = css.all_transform_funcs();
        if d.kind == Kind::Inline || (funcs.is_empty() && !animated(css)) {
            return (None, None);
        }
        let o = &self.page.out[b as usize];
        let rect = [o.page[0], o.page[1], o.w, o.h];
        let origin = origin(css, rect);
        let animations = css.animations();
        if animations.is_empty() {
            return (Some(motion::transform_matrix(&funcs, rect, origin)), None);
        }
        let motion = Motion {
            rect,
            origin,
            opacity: opacity(css.opacity()),
            transform: funcs.to_vec(),
            animations,
        };
        (None, Some(Arc::new(motion)))
    }

    /// What a rectangular `clip-path` leaves of box `b`. Other shapes do not
    /// clip yet.
    fn clip_path(&self, b: u32) -> Option<[f32; 4]> {
        let d = self.page.boxes.get(b);
        let sides = prism_css::clip_inset(d.style.css.clip_path())?;
        if d.kind == Kind::Inline {
            return None;
        }
        let o = &self.page.out[b as usize];
        let at = |i: usize| along(&sides[i], if i.is_multiple_of(2) { o.h } else { o.w });
        let [top, right, bottom, left] = [at(0), at(1), at(2), at(3)];
        Some([
            o.page[0] + left,
            o.page[1] + top,
            (o.w - left - right).max(0.0),
            (o.h - top - bottom).max(0.0),
        ])
    }

    /// Paints `b` as the root of `layer`: its background and border first,
    /// then what is inside it.
    fn root(&mut self, b: u32, layer: &mut Layer, group: u32) {
        self.decorate(b, group, &mut layer.own);
        self.inside(b, layer, group);
    }

    /// Paints what is inside `b`: its lines, then its children.
    fn inside(&mut self, b: u32, layer: &mut Layer, group: u32) {
        let page = self.page;
        let d = page.boxes.get(b);
        let o = &page.out[b as usize];
        let clips = d.style.clips || d.style.contains_paint;
        let group = if clips && d.kind != Kind::Inline {
            let clip = [
                o.page[0] + o.border[3],
                o.page[1] + o.border[0],
                o.w - o.border[1] - o.border[3],
                o.h - o.border[0] - o.border[2],
            ];
            self.group(Group {
                parent: group,
                clip: Some(clip),
                ..Group::default()
            })
        } else {
            group
        };
        if let Some(Extra::Lines(para, Some(lines))) = o.extra.as_deref() {
            self.lines(b, para, lines, group, &mut layer.inlines);
        }
        for c in page.boxes.children(b) {
            // Text is drawn with its paragraph's lines; a closed details'
            // contents are not drawn.
            let cd = page.boxes.get(c);
            if !matches!(cd.kind, Kind::Text | Kind::Break) && !cd.has(prism_layout::SKIPPED) {
                self.child(c, layer, group);
            }
        }
    }

    fn child(&mut self, c: u32, layer: &mut Layer, group: u32) {
        match self.role(c) {
            Role::Context(z) => {
                let d = self.page.boxes.get(c);
                let alpha = opacity(d.style.css.opacity());
                let fixed = d.style.position == Position::Fixed;
                let (transform, motion) = self.motion(c);
                let clip = self.clip_path(c);
                let plain = alpha >= 1.0 && !fixed && clip.is_none();
                let group = match !plain || transform.is_some() || motion.is_some() {
                    true => self.group(Group {
                        parent: group,
                        opacity: alpha,
                        fixed,
                        transform,
                        motion,
                        clip,
                        ..Group::default()
                    }),
                    false => group,
                };
                let mut sub = Layer::default();
                self.root(c, &mut sub, group);
                let items = sub.flatten();
                match z.cmp(&0) {
                    Ordering::Less => layer.below.push((z, items)),
                    Ordering::Equal => layer.zero.push(items),
                    Ordering::Greater => layer.above.push((z, items)),
                }
            }
            role @ (Role::Positioned | Role::Float | Role::Atomic) => {
                let mut sub = Layer::default();
                self.root(c, &mut sub, group);
                layer.below.append(&mut sub.below);
                layer.above.append(&mut sub.above);
                let zero = std::mem::take(&mut sub.zero);
                let items = sub.flatten();
                match role {
                    Role::Positioned => layer.zero.push(items),
                    Role::Float => layer.floats.extend(items),
                    _ => layer.inlines.extend(items),
                }
                layer.zero.extend(zero);
            }
            Role::Flow => match self.page.boxes.get(c).kind {
                Kind::Text | Kind::Break => {}
                // Their backgrounds and text come with their paragraph's
                // fragments.
                Kind::Inline | Kind::Marker => self.inside(c, layer, group),
                _ => {
                    self.decorate(c, group, &mut layer.blocks);
                    self.inside(c, layer, group);
                }
            },
        }
    }

    /// The background and border of a box that is not in lines.
    fn decorate(&mut self, b: u32, group: u32, out: &mut Vec<Item>) {
        let d = self.page.boxes.get(b);
        if b == 0 || d.kind == Kind::Inline || self.wraps(b) || !visible(&d.style.css) {
            return;
        }
        let o = &self.page.out[b as usize];
        let rect = [o.page[0], o.page[1], o.w, o.h];
        if d.style.css.is_plain() {
            // Most boxes: a color and a border at most.
            if b != self.canvas_from {
                let color = rgba(d.style.css.background_color());
                if color[3] > 0 {
                    let kind = ItemKind::Fill(color);
                    out.push(Item { rect, group, kind });
                }
            }
            self.border(b, rect, o.border, group, out);
            self.picture(b, rect, group, out);
            return;
        }
        let radii = radii(&d.style.css, o.w, o.h);
        let round = radii.iter().any(|&r| r > 0.0);
        for (covers, kind) in decor::shadows(&d.style.css, rect, radii) {
            out.push(Item {
                rect: covers,
                group,
                kind,
            });
        }
        if b != self.canvas_from {
            let color = background(self.page, b);
            if color[3] > 0 {
                let kind = match round {
                    true => ItemKind::Rounded(Box::new(Rounded {
                        fill: color,
                        radii,
                        border: 0.0,
                        border_color: [0; 4],
                    })),
                    false => ItemKind::Fill(color),
                };
                out.push(Item { rect, group, kind });
            }
            self.layers(b, rect, radii, group, out);
        }
        let inside = decor::inside(&d.style.css, rect, o.border, radii);
        out.extend(
            inside
                .into_iter()
                .map(|(rect, kind)| Item { rect, group, kind }),
        );
        let start = out.len();
        self.border(b, rect, o.border, group, out);
        self.picture(b, rect, group, out);
        // One that has no line on some side is a box in the line's color with
        // a smaller one on it, if it has a color of its own to cover that.
        if let Some(ItemKind::Border(line)) = out.get(start).map(|i| &i.kind)
            && round
            && b != self.canvas_from
            && decor::is_flat(&d.style.css)
        {
            let Border {
                widths,
                colors,
                styles,
            } = **line;
            let fill = background(self.page, b);
            let lines: Vec<usize> = (0..4).filter(|&i| widths[i] > 0.0).collect();
            let same = |&i: &usize| {
                colors[i] == colors[lines[0]]
                    && colors[i][3] == 255
                    && styles[i] == kw::border_top_style::SOLID
            };
            let even = widths.iter().all(|&w| w == widths[0]);
            if !even && fill[3] == 255 && !lines.is_empty() && lines.iter().all(same) {
                let whole = |fill, radii| {
                    ItemKind::Rounded(Box::new(Rounded {
                        fill,
                        radii,
                        border: 0.0,
                        border_color: [0; 4],
                    }))
                };
                // Each corner lies between two sides.
                let less = |i: usize| radii[i] - widths[i].max(widths[(i + 3) % 4]);
                let inner = std::array::from_fn(|i| less(i).max(0.0));
                out[start] = Item {
                    rect,
                    group,
                    kind: whole(colors[lines[0]], radii),
                };
                let kind = whole(fill, inner);
                let [top, right, bottom, left] = widths;
                let [x, y, w, h] = rect;
                let rect = [x + left, y + top, w - left - right, h - top - bottom];
                out.insert(start + 1, Item { rect, group, kind });
            }
        }
        // A rounded box's border follows its corners when it is the same
        // solid line all round; other borders keep square corners for now.
        if let Some(item) = out.get_mut(start)
            && round
            && let ItemKind::Border(line) = &item.kind
            && let Border {
                widths,
                colors,
                styles,
            } = **line
            && widths.iter().all(|&w| w == widths[0])
            && colors.iter().all(|&c| c == colors[0])
            && styles.iter().all(|&s| s == kw::border_top_style::SOLID)
        {
            item.kind = ItemKind::Rounded(Box::new(Rounded {
                fill: [0; 4],
                radii,
                border: widths[0],
                border_color: colors[0],
            }));
        }
    }

    /// The `background-image` layers of a box, bottom one first, or the
    /// `mask-image` layers its background color shows through.
    fn layers(&mut self, b: u32, rect: [f32; 4], radii: [f32; 4], group: u32, out: &mut Vec<Item>) {
        let page = self.page;
        let css = &page.boxes.get(b).style.css;
        let e = page.out[b as usize].border;
        let padding = [
            rect[0] + e[3],
            rect[1] + e[0],
            rect[2] - e[1] - e[3],
            rect[3] - e[0] - e[2],
        ];
        let mut area = Area {
            origin: padding,
            clip: rect,
            group,
        };
        let (list, tint) = match masked(css) {
            false => (css.background_image(), None),
            true => {
                let color = rgba(css.background_color());
                area.origin = rect;
                (css.mask_image(), Some(color).filter(|c| c[3] > 0))
            }
        };
        let Value::List(list) = list else { return };
        if masked(css) && tint.is_none() {
            return;
        }
        // The first layer is drawn on top, so it comes last.
        for (i, v) in list.iter().enumerate().rev() {
            let Value::Image(image) = v else { continue };
            match &**image {
                Image::Gradient(g) if tint.is_none() => {
                    if let Some(kind) = decor::gradient(g, rect, radii) {
                        out.push(Item { rect, group, kind });
                    }
                }
                Image::Url(url) => self.pictures.layer(url, css, i, tint, &area, out),
                Image::Gradient(_) => {}
            }
        }
    }

    /// An `<img>`'s picture, or the shapes of an `<svg>`, inside the box's
    /// padding and border.
    fn picture(&mut self, b: u32, rect: [f32; 4], group: u32, out: &mut Vec<Item>) {
        let d = self.page.boxes.get(b);
        let Some(node) = d.node.filter(|_| d.kind == Kind::Replaced) else {
            return;
        };
        let img = self.dom.name(node) == "img";
        let canvas = self.dom.name(node) == "canvas";
        if !img && !canvas && !self.dom.name(node).eq_ignore_ascii_case("svg") {
            return;
        }
        let o = &self.page.out[b as usize];
        let [p, e] = [o.padding, o.border];
        let content = [
            rect[0] + p[3] + e[3],
            rect[1] + p[0] + e[0],
            rect[2] - p[1] - p[3] - e[1] - e[3],
            rect[3] - p[0] - p[2] - e[0] - e[2],
        ];
        let css = &d.style.css;
        if canvas {
            let name = canvas_name(node);
            // One nothing was drawn on is clear.
            if self.pictures.knows(&name) {
                self.pictures.image(&name, css, content, group, out);
            }
            return;
        }
        if img {
            if let Some(url) = image_source(self.dom, node, self.page.viewport) {
                self.pictures.image(&url, css, content, group, out);
            }
            return;
        }
        for outline in crate::svg::outlines(
            (self.dom, self.styler),
            node,
            content,
            css.color(),
            css.fill(),
        ) {
            out.push(Item {
                rect,
                group,
                kind: ItemKind::Shape(Arc::new(outline)),
            });
        }
    }

    fn border(&self, b: u32, rect: [f32; 4], widths: [f32; 4], group: u32, out: &mut Vec<Item>) {
        if widths.iter().all(|&w| w <= 0.0) {
            return;
        }
        let c = &self.page.boxes.get(b).style.css;
        let colors = [
            c.border_top_color(),
            c.border_right_color(),
            c.border_bottom_color(),
            c.border_left_color(),
        ]
        .map(rgba);
        let styles = [
            c.border_top_style(),
            c.border_right_style(),
            c.border_bottom_style(),
            c.border_left_style(),
        ]
        .map(keyword);
        out.push(Item {
            rect,
            group,
            kind: ItemKind::Border(Box::new(Border {
                widths,
                colors,
                styles,
            })),
        });
    }

    /// Paints the fragments of the lines of `owner`: inline boxes'
    /// backgrounds and borders, and text with its decorations.
    fn lines(&mut self, owner: u32, para: &Para, lines: &Lines, group: u32, out: &mut Vec<Item>) {
        for f in &lines.frags {
            match f.kind {
                FragKind::Inline { b, first, last } => {
                    let d = self.page.boxes.get(b);
                    if !visible(&d.style.css) {
                        continue;
                    }
                    let [x, y] = self.origin(b, owner);
                    let rect = [x + f.x, y + f.y, f.w, f.h];
                    let color = background(self.page, b);
                    if color[3] > 0 {
                        out.push(Item {
                            rect,
                            group,
                            kind: ItemKind::Fill(color),
                        });
                    }
                    // A box broken across lines has its start border only
                    // on its first piece and its end border on its last.
                    let mut widths = d.style.border;
                    let (start, end) = if d.style.rtl { (1, 3) } else { (3, 1) };
                    if !first {
                        widths[start] = 0.0;
                    }
                    if !last {
                        widths[end] = 0.0;
                    }
                    self.border(b, rect, widths, group, out);
                }
                FragKind::Text { b, ref glyphs } => {
                    let d = self.page.boxes.get(b);
                    if !visible(&d.style.css) {
                        continue;
                    }
                    let [x, y] = self.origin(b, owner);
                    let text = Text {
                        x: x + f.x,
                        top: y + f.y,
                        h: f.h,
                        baseline: y + f.baseline,
                        size: d.style.font.size,
                        color: rgba(d.style.css.color()),
                        group,
                    };
                    let w = self.glyphs(&para.shaped, glyphs.clone(), &text, out);
                    self.decorations(b, &text, w, out);
                }
            }
        }
    }

    /// Where `b`'s fragments count from on the page: the top-left of its
    /// paragraph's block, moved by any relative offsets between the two.
    fn origin(&self, b: u32, owner: u32) -> [f32; 2] {
        let o = &self.page.out[b as usize];
        if o.lp == owner && b != owner {
            [o.page[0] - o.x, o.page[1] - o.y]
        } else {
            self.page.out[owner as usize].page
        }
    }

    /// Adds the glyphs of a text fragment, one item for each font; gives
    /// how wide they are.
    fn glyphs(&mut self, shaped: &Shaped, range: Range<u32>, t: &Text, out: &mut Vec<Item>) -> f32 {
        let mut pen = t.x;
        let mut run_x = pen;
        let mut start = self.list.glyphs.len() as u32;
        let mut font = None;
        // Room for letters that reach past their advance, like italics.
        let pad = t.size * 0.5;
        let mut flush =
            |list: &mut DisplayList, font: Option<u32>, start: u32, x0: f32, x1: f32| {
                let end = list.glyphs.len() as u32;
                if let Some(font) = font
                    && end > start
                    && t.color[3] > 0
                {
                    out.push(Item {
                        rect: [x0 - pad, t.top - pad, x1 - x0 + 2.0 * pad, t.h + 2.0 * pad],
                        group: t.group,
                        kind: ItemKind::Glyphs {
                            font,
                            size: t.size,
                            color: t.color,
                            glyphs: start..end,
                        },
                    });
                }
            };
        for g in &shaped.glyphs[range.start as usize..range.end as usize] {
            let key = shaped.fonts.get(g.font as usize).copied().unwrap_or(0);
            if font != Some(key) {
                flush(&mut self.list, font, start, run_x, pen);
                font = Some(key);
                start = self.list.glyphs.len() as u32;
                run_x = pen;
            }
            self.list.glyphs.push(PlacedGlyph {
                id: g.id,
                x: pen + g.x_offset,
                y: t.baseline + g.y_offset,
            });
            pen += g.advance;
        }
        flush(&mut self.list, font, start, run_x, pen);
        pen - t.x
    }

    /// Underlines, overlines and lines through: from the text's own box and
    /// the boxes it is in, up to an out-of-flow or inline-block box, which
    /// do not pass theirs on (CSS Text Decoration 3, 2.1).
    fn decorations(&self, b: u32, t: &Text, w: f32, out: &mut Vec<Item>) {
        use kw::text_decoration_line::{LINE_THROUGH, OVERLINE, UNDERLINE};
        let boxes = &self.page.boxes;
        let mut up = self.lined[b as usize];
        let mut seen = std::ptr::null();
        while up != NONE && up != 0 {
            let d = boxes.get(up);
            let css = &d.style.css;
            if !std::ptr::eq(Arc::as_ptr(css), seen) {
                seen = Arc::as_ptr(css);
                let lines = keyword(css.text_decoration_line());
                if lines != 0 {
                    let color = rgba(css.text_decoration_color());
                    let thick = match css.text_decoration_thickness() {
                        Value::Px(px) => *px,
                        _ => (t.size / 16.0).max(1.0),
                    };
                    let ys = [
                        (UNDERLINE, t.baseline + t.size * 0.1),
                        (OVERLINE, t.top),
                        (LINE_THROUGH, t.baseline - t.size * 0.3 - thick / 2.0),
                    ];
                    for (flag, y) in ys {
                        if lines & flag != 0 && color[3] > 0 {
                            out.push(Item {
                                rect: [t.x, y, w, thick],
                                group: t.group,
                                kind: ItemKind::Fill(color),
                            });
                        }
                    }
                }
            }
            if keeps_lines(d) {
                break;
            }
            up = d.parent;
        }
    }
}

/// Whether a box does not get the lines of the boxes above it.
fn keeps_lines(d: &BoxData) -> bool {
    d.has(ABS | FLOAT) || d.is_inline_level() && !matches!(d.kind, Kind::Inline | Kind::Text)
}

/// [`Builder::lined`], worked out once from the top down, so that each piece
/// of text need not look through all the boxes above it.
fn lined(page: &Page) -> Vec<u32> {
    let mut lined: Vec<u32> = Vec::with_capacity(page.boxes.len());
    for b in 0..page.boxes.len() as u32 {
        let d = page.boxes.get(b);
        lined.push(if b == 0 {
            NONE
        } else if keyword(d.style.css.text_decoration_line()) != 0 {
            b
        } else if keeps_lines(d) || d.parent == NONE {
            NONE
        } else {
            // A parent that comes later is not worked out yet: look there.
            lined.get(d.parent as usize).copied().unwrap_or(d.parent)
        });
    }
    lined
}

/// A text fragment being painted.
struct Text {
    x: f32,
    top: f32,
    h: f32,
    baseline: f32,
    size: f32,
    color: Rgba,
    group: u32,
}

fn background(page: &Page, b: u32) -> Rgba {
    let css = &page.boxes.get(b).style.css;
    match !css.is_plain() && masked(css) {
        true => [0; 4],
        false => rgba(css.background_color()),
    }
}

/// Whether the box shows only through a `mask-image`, like the icons many
/// sites draw as a colored square cut to an SVG's shape. Its background
/// color is drawn as the mask's pictures, in `pictures`; a plain square
/// of color is further from the page than nothing.
fn masked(css: &prism_css::ComputedStyle) -> bool {
    pictured(css.mask_image())
}

/// Whether a list of pictures has any but `none`.
fn pictured(list: &Value) -> bool {
    matches!(list, Value::List(l) if l.iter().any(|v| matches!(v, Value::Image(_))))
}

/// The radii of a box's corners in pixels, shrunk together when
/// neighbouring corners would overlap, as CSS says.
fn radii(css: &prism_css::ComputedStyle, w: f32, h: f32) -> [f32; 4] {
    let r = [
        css.border_top_left_radius(),
        css.border_top_right_radius(),
        css.border_bottom_right_radius(),
        css.border_bottom_left_radius(),
    ]
    .map(|v| match v {
        Value::Px(px) => *px,
        Value::Percent(p) => p / 100.0 * w.min(h),
        Value::PxPercent(px, p) => px + p / 100.0 * w.min(h),
        _ => 0.0,
    });
    let fit = [
        w / (r[0] + r[1]),
        h / (r[1] + r[2]),
        w / (r[2] + r[3]),
        h / (r[3] + r[0]),
    ];
    let f = fit
        .into_iter()
        .filter(|f| f.is_finite())
        .fold(1.0, f32::min);
    r.map(|x| x * f)
}

fn visible(css: &prism_css::ComputedStyle) -> bool {
    keyword(css.visibility()) == kw::visibility::VISIBLE
}

fn keyword(v: &Value) -> u8 {
    match v {
        Value::Keyword(k) => *k,
        _ => 0,
    }
}

/// A computed length or percentage of `whole`; half of it for anything else.
fn along(v: &Value, whole: f32) -> f32 {
    match v {
        Value::Px(n) => *n,
        Value::Percent(p) => p * whole / 100.0,
        Value::PxPercent(n, p) => n + p * whole / 100.0,
        _ => whole / 2.0,
    }
}

/// Where a box at `rect` on the page turns and stretches around: its
/// `transform-origin`.
fn origin(css: &prism_css::ComputedStyle, rect: [f32; 4]) -> [f32; 2] {
    match css.transform_origin() {
        Value::List(xy) if xy.len() >= 2 => [
            rect[0] + along(&xy[0], rect[2]),
            rect[1] + along(&xy[1], rect[3]),
        ],
        _ => [rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0],
    }
}

/// The border box of `node` as `getBoundingClientRect` gives it in a
/// browser (plus the scroll): its box on the page, moved by its own
/// `transform` and those of the boxes around it, as they stand when the
/// page's animations start. A shape inside an svg has the rectangle of its
/// outline. `None` if it has no box.
pub fn client_rect(dom: &Dom, page: &Page, node: prism_dom::NodeId) -> Option<[f32; 4]> {
    let shape = |css: &prism_css::ComputedStyle, view: [f32; 4]| {
        let origin = match css.default_transform_origin() {
            true => [view[0], view[1]],
            false => origin(css, view),
        };
        moved(css, view, origin)
    };
    let rect = page
        .rect(node)
        .or_else(|| prism_layout::shape_rect(dom, page, node, &shape))?;
    let mut m = motion::IDENTITY;
    let mut at = Some(node);
    while let Some(n) = at {
        if let Some(by) = page.boxes.of(n).and_then(|b| moves(page, b)) {
            m = motion::multiply(by, m);
        }
        at = dom.parent(n);
    }
    Some(motion::bounds(m, rect))
}

/// The node that shows at (`x`, `y`) of the page, scrolled down by `scroll`,
/// with every box where its `transform` takes it.
pub fn node_at(page: &Page, x: f32, y: f32, scroll: f32) -> Option<prism_dom::NodeId> {
    page.node_at(x, y, scroll, &|b| moves(page, b))
}

/// The matrix of box `b`'s own transforms, if it has any.
fn moves(page: &Page, b: u32) -> Option<Matrix> {
    let d = page.boxes.get(b);
    let css = &d.style.css;
    if d.kind == Kind::Inline || !(css.has_transform() || animated(css)) {
        return None;
    }
    let o = &page.out[b as usize];
    let rect = [o.page[0], o.page[1], o.w, o.h];
    Some(moved(css, rect, origin(css, rect)))
}

/// The matrix of a style's transforms on a box, as its animations start.
fn moved(css: &prism_css::ComputedStyle, rect: [f32; 4], origin: [f32; 2]) -> Matrix {
    let motion = Motion {
        rect,
        origin,
        opacity: 1.0,
        transform: css.all_transform_funcs().to_vec(),
        animations: css.animations(),
    };
    motion.at(0.0).1
}

fn animated(css: &prism_css::ComputedStyle) -> bool {
    match css.animation_name() {
        Value::List(names) => names.iter().any(|n| matches!(n, Value::Frames(_))),
        _ => false,
    }
}

fn opacity(v: &Value) -> f32 {
    match v {
        Value::Number(n) => n.clamp(0.0, 1.0),
        _ => 1.0,
    }
}

impl Default for Group {
    fn default() -> Group {
        Group {
            parent: NONE,
            opacity: 1.0,
            clip: None,
            fixed: false,
            transform: None,
            motion: None,
            moving: false,
        }
    }
}
