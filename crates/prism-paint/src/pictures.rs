// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures named by `url(...)` in `background-image` and `mask-image`.
//!
//! PRISM loads nothing from the network here, so only `data:` URLs draw:
//! the small icons, arrows and checkmarks sites put straight into their
//! style sheets. PNG and GIF pictures are decoded by `prism-image` and
//! become [`ItemKind::Picture`] items; SVG pictures become outlines, like
//! an `<svg>` in the page.
//!
//! Each layer is sized (`background-size`), placed (`background-position`)
//! and repeated (`background-repeat`) as CSS Backgrounds 3 says, inside
//! the box's padding box for a background and its border box for a mask.
//!
//! A mask (`mask-image`) shows the box's background color only where the
//! mask picture is opaque. PRISM draws that as the mask picture itself,
//! colored with the background color: the same pixels for the one-color
//! icons sites make this way.

use crate::color::Rgba;
use crate::list::{Item, ItemKind, intersect};
use crate::svg::{Outline, Seg, attr, numbers};
use prism_css::{Color, ComputedStyle, Value};
use prism_dom::{Dom, NodeKind};
use prism_image::{Format, Picture};
use std::collections::HashMap;
use std::sync::Arc;

/// At most this many copies of a repeated SVG picture are drawn in one
/// box; more would make the display list too long to be worth it.
const MAX_COPIES: usize = 64;

/// A picture decoded from a `url()`.
#[derive(Clone)]
enum Loaded {
    Raster(Arc<Picture>),
    /// An SVG picture, drawn into a `size` box at (0, 0). `natural` says
    /// whether that is its own size (its `width` and `height`), not only
    /// its shape (its `viewBox`).
    Svg {
        outlines: Arc<Vec<Outline>>,
        size: [f32; 2],
        natural: bool,
    },
}

/// The pictures of one display list, each decoded once however many
/// boxes use it.
#[derive(Default)]
pub struct Pictures {
    loaded: HashMap<Box<str>, Option<Loaded>>,
}

/// Where a layer goes in its box, on the page.
pub struct Area {
    /// Where the layer is placed and sized: the padding box for a
    /// background, the border box for a mask.
    pub origin: [f32; 4],
    /// Where it may be drawn: the border box.
    pub clip: [f32; 4],
    /// The group its items are in.
    pub group: u32,
}

impl Pictures {
    /// Draws layer `layer` of a box's `background-image` (`tint` is
    /// `None`), or of its `mask-image` (`tint` is the background color),
    /// which is `url`.
    pub fn layer(
        &mut self,
        url: &str,
        css: &ComputedStyle,
        layer: usize,
        tint: Option<Rgba>,
        area: &Area,
        out: &mut Vec<Item>,
    ) {
        let Some(loaded) = self.load(url) else {
            return;
        };
        let group = area.group;
        let [position, size, repeat] = match tint {
            None => [
                css.background_position(),
                css.background_size(),
                css.background_repeat(),
            ],
            Some(_) => [css.mask_position(), css.mask_size(), css.mask_repeat()],
        }
        .map(|v| nth(v, layer));
        let (natural, ratio) = match &loaded {
            Loaded::Raster(p) => {
                let s = [p.width as f32, p.height as f32];
                (Some(s), Some(s[0] / s[1]))
            }
            Loaded::Svg { size, natural, .. } => {
                (natural.then_some(*size), Some(size[0] / size[1]))
            }
        };
        let [ox, oy, ow, oh] = area.origin;
        let [w, h] = resolve(size, natural, ratio, [ow, oh]);
        if !(w > 0.0 && h > 0.0) {
            return;
        }
        let at = match position {
            Value::List(xy) if xy.len() == 2 => [of(&xy[0], ow - w), of(&xy[1], oh - h)],
            _ => [0.0; 2],
        };
        let place = [ox + at[0], oy + at[1], w, h];
        let kind = match repeat {
            Value::Keyword(k) => [k / 4, k % 4].map(|k| k != 3),
            _ => [true; 2],
        };
        // A layer that does not repeat across (or down) is drawn only over
        // its one copy that way.
        let mut clip = area.clip;
        for axis in 0..2 {
            if !kind[axis] {
                let start = clip[axis].max(place[axis]);
                let end = (clip[axis] + clip[axis + 2]).min(place[axis] + place[axis + 2]);
                clip[axis] = start;
                clip[axis + 2] = end - start;
            }
        }
        if !(clip[2] > 0.0 && clip[3] > 0.0) {
            return;
        }
        match loaded {
            Loaded::Raster(picture) => {
                let (picture, key) = match tint {
                    Some(c) => (Arc::new(tinted(&picture, c)), key(url, c)),
                    None => (picture, key(url, [0; 4])),
                };
                out.push(Item {
                    rect: clip,
                    group,
                    kind: ItemKind::Picture {
                        picture,
                        key,
                        place,
                        repeat: kind,
                    },
                });
            }
            Loaded::Svg { outlines, size, .. } => {
                let copies = copies(place, kind, clip);
                if copies.len() > MAX_COPIES {
                    return;
                }
                let scale = [w / size[0], h / size[1]];
                for at in copies {
                    let rect = intersect(clip, [at[0], at[1], w, h]);
                    for o in outlines.iter() {
                        out.push(Item {
                            rect,
                            group,
                            kind: ItemKind::Shape(Arc::new(moved(o, at, scale, tint))),
                        });
                    }
                }
            }
        }
    }

    fn load(&mut self, url: &str) -> Option<Loaded> {
        if let Some(found) = self.loaded.get(url) {
            return found.clone();
        }
        let loaded = decode(url);
        self.loaded.insert(url.into(), loaded.clone());
        loaded
    }
}

/// Decodes a `data:` URL's picture.
fn decode(url: &str) -> Option<Loaded> {
    let data = prism_image::data::parse(url)?;
    match prism_image::sniff(&data.bytes, &data.mime)? {
        Format::Svg => svg(&String::from_utf8_lossy(&data.bytes)),
        _ => prism_image::decode(&data.bytes).map(|p| Loaded::Raster(Arc::new(p))),
    }
}

/// An SVG picture's outlines, drawn at its own size, or at its `viewBox`
/// size when it has none, or 300 by 150 pixels (CSS's default) when it
/// has neither.
fn svg(text: &str) -> Option<Loaded> {
    let dom = Dom::from_html(text);
    let node = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.kind(n) == NodeKind::Element && dom.name(n).eq_ignore_ascii_case("svg"))?;
    let length = |name| {
        let v = attr(&dom, node, name)?.trim().trim_end_matches("px");
        v.parse::<f32>().ok().filter(|v| *v > 0.0)
    };
    let view = attr(&dom, node, "viewBox")
        .map(numbers)
        .filter(|v| v.len() == 4 && v[2] > 0.0 && v[3] > 0.0);
    let (size, natural) = match (length("width"), length("height"), view) {
        (Some(w), Some(h), _) => ([w, h], true),
        (Some(w), None, Some(v)) => ([w, w * v[3] / v[2]], true),
        (None, Some(h), Some(v)) => ([h * v[2] / v[3], h], true),
        (_, _, Some(v)) => ([v[2], v[3]], false),
        _ => ([300.0, 150.0], false),
    };
    let black = Value::Color(Color::BLACK);
    let outlines = crate::svg::outlines(&dom, node, [0.0, 0.0, size[0], size[1]], &black, &black);
    Some(Loaded::Svg {
        outlines: Arc::new(outlines),
        size,
        natural,
    })
}

/// Item `i` of a list value, repeating the list as CSS says when there
/// are more layers than items.
fn nth(v: &Value, i: usize) -> &Value {
    match v {
        Value::List(l) if !l.is_empty() => &l[i % l.len()],
        v => v,
    }
}

/// A length or percentage of `whole`, in pixels.
fn of(v: &Value, whole: f32) -> f32 {
    match v {
        Value::Px(px) => *px,
        Value::Percent(p) => p / 100.0 * whole,
        Value::PxPercent(px, p) => px + p / 100.0 * whole,
        _ => 0.0,
    }
}

/// A layer's width and height from its `background-size` (`auto`,
/// `cover`, `contain`, or a width and height that may each be `auto`),
/// for a picture of `natural` size and width-over-height `ratio`, placed
/// in an `area` box.
fn resolve(v: &Value, natural: Option<[f32; 2]>, ratio: Option<f32>, area: [f32; 2]) -> [f32; 2] {
    let fit = |cover: bool| {
        let Some(r) = ratio else { return area };
        let tall = area[0] / r;
        match (tall > area[1]) == cover {
            true => [area[0], tall],
            false => [area[1] * r, area[1]],
        }
    };
    let given = match v {
        Value::Keyword(1) => return fit(true),
        Value::Keyword(2) => return fit(false),
        Value::List(wh) if wh.len() == 2 => [0, 1].map(|i| match &wh[i] {
            Value::Keyword(_) => None,
            v => Some(of(v, area[i])),
        }),
        _ => [None; 2],
    };
    match (given, natural, ratio) {
        ([Some(w), Some(h)], _, _) => [w, h],
        ([Some(w), None], _, Some(r)) => [w, w / r],
        ([None, Some(h)], _, Some(r)) => [h * r, h],
        ([Some(w), None], n, None) => [w, n.map_or(area[1], |n| n[1])],
        ([None, Some(h)], n, None) => [n.map_or(area[0], |n| n[0]), h],
        ([None, None], Some(n), _) => n,
        ([None, None], None, _) => fit(false),
    }
}

/// The top-left corners of the copies of a picture placed at `place`
/// that show inside `clip`, repeating across and down where `repeat`
/// says.
fn copies(place: [f32; 4], repeat: [bool; 2], clip: [f32; 4]) -> Vec<[f32; 2]> {
    let range = |axis: usize| {
        let (at, step) = (place[axis], place[axis + 2]);
        if !repeat[axis] {
            return vec![at];
        }
        let first = at - ((at - clip[axis]) / step).ceil() * step;
        let end = clip[axis] + clip[axis + 2];
        let count = ((end - first) / step).ceil().max(0.0) as usize;
        (0..count.min(MAX_COPIES + 1))
            .map(|i| first + i as f32 * step)
            .collect()
    };
    let (xs, ys) = (range(0), range(1));
    ys.iter()
        .flat_map(|&y| xs.iter().map(move |&x| [x, y]))
        .take(MAX_COPIES + 1)
        .collect()
}

/// An outline drawn at (0, 0) moved to `at` and scaled by `scale`, and
/// colored with `tint` for a mask.
fn moved(o: &Outline, at: [f32; 2], scale: [f32; 2], tint: Option<Rgba>) -> Outline {
    let p = |[x, y]: [f32; 2]| [at[0] + x * scale[0], at[1] + y * scale[1]];
    let segs = o
        .segs
        .iter()
        .map(|s| match *s {
            Seg::Move(a) => Seg::Move(p(a)),
            Seg::Line(a) => Seg::Line(p(a)),
            Seg::Quad(a, b) => Seg::Quad(p(a), p(b)),
            Seg::Cubic(a, b, c) => Seg::Cubic(p(a), p(b), p(c)),
            Seg::Close => Seg::Close,
        })
        .collect();
    let color = match tint {
        Some([r, g, b, a]) => [r, g, b, (u16::from(a) * u16::from(o.color[3]) / 255) as u8],
        None => o.color,
    };
    Outline {
        segs,
        stroke: o.stroke * (scale[0] * scale[1]).sqrt(),
        color,
        ..*o
    }
}

/// A picture in one color: `tint`, as see-through as the picture is.
fn tinted(p: &Picture, [r, g, b, a]: Rgba) -> Picture {
    let mut out = p.clone();
    for px in out.pixels.chunks_exact_mut(4) {
        let alpha = (u16::from(px[3]) * u16::from(a) / 255) as u8;
        px.copy_from_slice(&[r, g, b, alpha]);
    }
    out
}

/// A name for a picture that stays the same each time the page is
/// painted, so its tiles are not drawn again: a hash of its URL and tint.
fn key(url: &str, tint: Rgba) -> u64 {
    url.bytes().chain(tint).fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}
