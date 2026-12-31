// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures: `<img>`, and `url(...)` in `background-image` and
//! `mask-image`.
//!
//! Nothing is fetched here. `data:` URLs, the small icons, arrows and
//! checkmarks sites put straight into their style sheets, are read as they
//! are met; other pictures draw once they are given with
//! [`Pictures::add`], and are listed as missing until then. PNG and GIF pictures are decoded by `prism-image` and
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
use crate::list::{Item, ItemKind, Placed, intersect};
use crate::svg::{Outline, Seg, attr, numbers};
use prism_css::{Color, ComputedStyle, Styler, Value};
use prism_dom::{Dom, NodeId, NodeKind};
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
    /// Pictures the page would have drawn, that were not given yet.
    missing: Vec<String>,
    /// What keeps the pictures of canvases apart, which have no address: a
    /// new number each time one is drawn on.
    drawn: HashMap<Box<str>, u64>,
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

/// A picture that was read, ready for [`Pictures::put`]. Reading takes much
/// longer than anything else here, and may be done on any thread.
#[derive(Clone)]
pub struct Ready(Option<Loaded>);

impl Ready {
    /// About how many bytes of memory it takes.
    pub fn size_of(&self) -> usize {
        match &self.0 {
            Some(Loaded::Raster(p)) => p.pixels.len(),
            Some(Loaded::Svg { outlines, .. }) => 1024 * (outlines.len() + 1),
            None => 64,
        }
    }

    pub fn picture(picture: Picture) -> Ready {
        Ready(Some(Loaded::Raster(Arc::new(picture))))
    }

    /// The file of a picture: a PNG, GIF or SVG. One that is none of these
    /// is broken.
    pub fn file(bytes: &[u8], mime: &str, part: &str) -> Ready {
        Ready(read(bytes, mime, part))
    }

    /// One that did not come, so it is not asked for again.
    pub fn broken() -> Ready {
        Ready(None)
    }
}

impl Pictures {
    /// Gives a picture that was read already.
    pub fn put(&mut self, url: &str, picture: Ready) {
        self.loaded.insert(url.into(), picture.0);
    }

    /// Gives the decoded picture for `url`, as the page writes it.
    pub fn add(&mut self, url: &str, picture: Picture) {
        let loaded = Loaded::Raster(Arc::new(picture));
        self.loaded.insert(url.into(), Some(loaded));
    }

    /// Gives the picture of a canvas, new or again.
    pub fn draw(&mut self, name: &str, picture: Picture) {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.drawn.insert(name.into(), NEXT.fetch_add(1, Relaxed));
        self.add(name, picture);
    }

    /// The pixels of the picture at `url`, if it is here and has any.
    pub fn raster(&mut self, url: &str) -> Option<Arc<Picture>> {
        match self.load(url)? {
            Loaded::Raster(p) => Some(p),
            Loaded::Svg { .. } => None,
        }
    }

    /// The shapes of the SVG picture at `url`, and the size they have.
    pub fn shapes(&mut self, url: &str) -> Option<(Arc<Vec<Outline>>, [f32; 2])> {
        match self.load(url)? {
            Loaded::Svg { outlines, size, .. } => Some((outlines, size)),
            Loaded::Raster(_) => None,
        }
    }

    /// Gives the file fetched for `url`: a PNG, GIF or SVG. A file that is
    /// none of these is remembered as broken.
    pub fn add_file(&mut self, url: &str, bytes: &[u8], mime: &str) {
        self.loaded
            .insert(url.into(), read(bytes, mime, part_of(url)));
    }

    /// Whether `url` was given already, or is written out in the page.
    pub fn knows(&self, url: &str) -> bool {
        url.starts_with("data:") || self.loaded.contains_key(url)
    }

    /// The pictures drawing asked for since the last call that are not
    /// here.
    pub fn take_missing(&mut self) -> Vec<String> {
        std::mem::take(&mut self.missing)
    }

    /// The natural size of the picture at `url`, if it is here.
    pub fn size(&mut self, url: &str) -> Option<[f32; 2]> {
        Some(match self.load(url)? {
            Loaded::Raster(p) => [p.width as f32, p.height as f32],
            Loaded::Svg { size, .. } => size,
        })
    }

    /// Draws an `<img>`: the picture at `url` in the box `area`, sized as
    /// `object-fit` says and kept inside.
    pub fn image(
        &mut self,
        url: &str,
        css: &ComputedStyle,
        area: [f32; 4],
        group: u32,
        out: &mut Vec<Item>,
    ) {
        let Some(loaded) = self.load(url) else {
            return;
        };
        let [nw, nh] = match &loaded {
            Loaded::Raster(p) => [p.width as f32, p.height as f32],
            Loaded::Svg { size, .. } => *size,
        };
        let [x, y, w, h] = area;
        if !(w > 0.0 && h > 0.0 && nw > 0.0 && nh > 0.0) {
            return;
        }
        let (sx, sy) = (w / nw, h / nh);
        use prism_css::kw::object_fit as fit;
        let scale = match css.object_fit() {
            Value::Keyword(fit::CONTAIN) => [sx.min(sy); 2],
            Value::Keyword(fit::COVER) => [sx.max(sy); 2],
            Value::Keyword(fit::NONE) => [1.0; 2],
            Value::Keyword(fit::SCALE_DOWN) => [sx.min(sy).min(1.0); 2],
            _ => [sx, sy],
        };
        let (pw, ph) = (nw * scale[0], nh * scale[1]);
        let place = [x + (w - pw) / 2.0, y + (h - ph) / 2.0, pw, ph];
        let rect = intersect(area, place);
        match loaded {
            Loaded::Raster(picture) => out.push(Item {
                rect,
                group,
                kind: ItemKind::Picture(Box::new(Placed {
                    picture,
                    key: self
                        .drawn
                        .get(url)
                        .copied()
                        .unwrap_or_else(|| key(url, [0; 4])),
                    place,
                    repeat: [false; 2],
                })),
            }),
            Loaded::Svg { outlines, .. } => {
                for o in outlines.iter() {
                    out.push(Item {
                        rect,
                        group,
                        kind: ItemKind::Shape(Arc::new(moved(
                            o,
                            [place[0], place[1]],
                            scale,
                            None,
                        ))),
                    });
                }
            }
        }
    }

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
                    kind: ItemKind::Picture(Box::new(Placed {
                        picture,
                        key,
                        place,
                        repeat: kind,
                    })),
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
        if !url.starts_with("data:") {
            self.missing.push(url.to_owned());
            return None;
        }
        let loaded = decode(url);
        self.loaded.insert(url.into(), loaded.clone());
        loaded
    }
}

/// What comes after the `#` of an address.
fn part_of(url: &str) -> &str {
    url.rsplit_once('#').map_or("", |p| p.1)
}

/// Decodes a `data:` URL's picture.
fn decode(url: &str) -> Option<Loaded> {
    let data = prism_image::data::parse(url)?;
    read(&data.bytes, &data.mime, part_of(url))
}

/// Reads a PNG, GIF or SVG file.
fn read(bytes: &[u8], mime: &str, part: &str) -> Option<Loaded> {
    match prism_image::sniff(bytes, mime)? {
        Format::Svg => svg(&String::from_utf8_lossy(bytes), part),
        _ => prism_image::decode(bytes).map(|p| Loaded::Raster(Arc::new(p))),
    }
}

/// The address of the picture an `<img>` shows: that of the first
/// `<source>` before it in its `<picture>` that fits the window, else of
/// its own `srcset` or `src`.
pub fn image_source(dom: &Dom, img: NodeId, viewport: [f32; 2]) -> Option<String> {
    let picture = dom.parent(img).filter(|&p| dom.name(p) == "picture");
    let fits = |n: &NodeId| {
        let kind = dom.attr(*n, "type").unwrap_or("");
        // Kinds PRISM cannot read are passed over, as the page expects.
        dom.kind(*n) == NodeKind::Element
            && dom.name(*n) == "source"
            && !matches!(kind, "image/avif" | "image/jxl" | "image/heic")
            && dom
                .attr(*n, "media")
                .is_none_or(|m| prism_css::media_query_holds(m, viewport))
    };
    let mut sources = picture
        .into_iter()
        .flat_map(|p| dom.children(p))
        .take_while(|&n| n != img)
        .filter(fits);
    let set = |n| best_of(dom.attr(n, "srcset")?, viewport[0]);
    sources
        .find_map(set)
        .or_else(|| set(img))
        .or_else(|| dom.attr(img, "src").map(|s| s.trim().to_owned()))
        .filter(|s| !s.is_empty())
}

/// The picture to take from a `srcset`: the smallest one at least as wide
/// as the window, or the one for screens with one pixel per CSS pixel.
fn best_of(set: &str, width: f32) -> Option<String> {
    let mut best: Option<(f32, &str)> = None;
    let mut rest = set.trim_start();
    while !rest.is_empty() {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (url, after) = rest.split_at(end);
        // A comma right after the address ends it, with no size given.
        let (url, size, next) = match url.strip_suffix(',') {
            Some(url) => (url, "", after),
            None => {
                let (size, next) = after.split_once(',').unwrap_or((after, ""));
                (url, size.trim(), next)
            }
        };
        let have = match size.strip_suffix('w') {
            Some(w) => w.parse::<f32>().unwrap_or(0.0) / width,
            None => size
                .strip_suffix('x')
                .map_or(1.0, |x| x.parse().unwrap_or(1.0)),
        };
        // Enough beats too little; then the closest to enough.
        let better = best.is_none_or(|(b, _)| match (have >= 1.0, b >= 1.0) {
            (true, true) => have < b,
            (false, false) => have > b,
            (enough, _) => enough,
        });
        if better && !url.is_empty() {
            best = Some((have, url));
        }
        rest = next.trim_start();
    }
    best.map(|b| b.1.to_owned())
}

/// An SVG picture's outlines, drawn at its own size, or at its `viewBox`
/// size when it has none, or 300 by 150 pixels (CSS's default) when it
/// has neither.
///
/// `part` is what comes after `#` in its address: a picture may show only
/// the part that is named (`:target`).
fn svg(text: &str, part: &str) -> Option<Loaded> {
    let mut dom = Dom::from_html(text);
    let styler = text.contains("<style").then(|| {
        let mut styler = Styler::new(false);
        if let Some(n) = dom.element_by_id(part) {
            dom.set_states(vec![(n, prism_css::state::TARGET)]);
        }
        styler.style_page(&mut dom);
        styler
    });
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
    let outlines = crate::svg::outlines(
        (&dom, styler.as_ref()),
        node,
        [0.0, 0.0, size[0], size[1]],
        &black,
        &black,
    );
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
    for px in out.pixels.as_chunks_mut::<4>().0 {
        *px = [r, g, b, (u16::from(px[3]) * u16::from(a) / 255) as u8];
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
