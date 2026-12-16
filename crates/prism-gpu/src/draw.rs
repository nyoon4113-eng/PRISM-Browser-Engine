// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Turning display list items into a vello scene: rectangles, borders and
//! glyphs, inside the layers of their clipped, see-through and moved
//! groups.

use prism_css::kw::border_top_style as style;
use prism_paint::{
    Blend, BlendKind, DisplayList, Group, ItemKind, Outline, PlacedGlyph, Rgba, Seg,
};
use prism_text::FontDb;
use std::collections::HashMap;
use std::sync::Arc;
use vello::Scene;
use vello::kurbo::{Affine, BezPath, Cap, Join, Point, Rect, RoundedRect, Shape, Stroke};
use vello::peniko::{Blob, Color, Extend, Fill, Font, Gradient, Image, ImageFormat, Mix};

/// Draws display list items into vello scenes. It keeps every font it has
/// loaded, since vello keeps a font's outlines on the GPU by the font's
/// identity.
pub struct Painter {
    fonts: Arc<FontDb>,
    loaded: HashMap<u32, Option<Font>>,
    /// Decoded pictures, by their display-list key, kept from one frame to
    /// the next so each is uploaded once.
    images: HashMap<u64, Image>,
    /// The groups whose layers are open, whether each opened one, and
    /// where each one's items are drawn.
    open: Vec<(u32, bool, Affine)>,
}

/// Where and when a [`Painter`] draws.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    /// From the page to the pixels drawn.
    pub to: Affine,
    /// How far down the page is scrolled, in CSS pixels. Fixed groups stay
    /// where they are.
    pub scroll: f32,
    /// Seconds into the page's animations.
    pub time: f32,
    /// The pixels being drawn. Text far outside them is left out.
    pub area: Rect,
}

impl Painter {
    /// A painter that finds the glyphs of the display list's font keys in
    /// `fonts`, the font list the text was shaped with.
    pub fn new(fonts: Arc<FontDb>) -> Painter {
        Painter {
            fonts,
            loaded: HashMap::new(),
            images: HashMap::new(),
            open: Vec::new(),
        }
    }

    /// Adds the items numbered `items` of `list` to `scene`, in order,
    /// drawn at `place`.
    pub fn draw(
        &mut self,
        scene: &mut Scene,
        list: &DisplayList,
        items: impl IntoIterator<Item = u32>,
        place: Place,
    ) {
        let page = place.to * Affine::translate((0.0, -f64::from(place.scroll)));
        for i in items {
            let item = &list.items[i as usize];
            self.enter(scene, list, item.group, place);
            let to = self.open.last().map_or(page, |o| o.2);
            let [x, y, w, h] = item.rect.map(f64::from);
            let rect = Rect::new(x, y, x + w, y + h);
            match &item.kind {
                ItemKind::Fill(c) => scene.fill(Fill::NonZero, to, color(*c), None, &rect),
                ItemKind::Border {
                    widths,
                    colors,
                    styles,
                } => border(scene, to, rect, widths, colors, styles),
                ItemKind::Rounded {
                    fill,
                    radii,
                    border,
                    border_color,
                } => rounded(scene, to, rect, *fill, radii, *border, *border_color),
                ItemKind::Shadow {
                    color: c,
                    shape,
                    radii,
                    blur,
                    hole,
                    hole_radii,
                } => {
                    scene.push_layer(Mix::Clip, 1.0, to, &outside(rect, hole, hole_radii));
                    let [x, y, w, h] = shape.map(f64::from);
                    let shape = Rect::new(x, y, x + w, y + h);
                    let radius = f64::from(radii.iter().copied().fold(0.0, f32::max));
                    match *blur > 0.0 {
                        // CSS blurs by a standard deviation of half the blur.
                        true => scene.draw_blurred_rounded_rect(
                            to,
                            shape,
                            color(*c),
                            radius,
                            f64::from(*blur) / 2.0,
                        ),
                        false => rounded(scene, to, shape, *c, radii, 0.0, [0; 4]),
                    }
                    scene.pop_layer();
                }
                ItemKind::Gradient { blend, radii } => gradient(scene, to, rect, blend, radii),
                ItemKind::Shape(shape) => outline(scene, to, shape),
                ItemKind::Picture {
                    picture,
                    key,
                    place,
                    repeat,
                } => {
                    let image = self.image(*key, picture);
                    let extend = |r: bool| if r { Extend::Repeat } else { Extend::Pad };
                    let image = image
                        .with_x_extend(extend(repeat[0]))
                        .with_y_extend(extend(repeat[1]));
                    // From the picture's pixels to its first copy's place.
                    let [px, py, pw, ph] = place.map(f64::from);
                    let brush = Affine::translate((px, py))
                        * Affine::scale_non_uniform(
                            pw / f64::from(picture.width),
                            ph / f64::from(picture.height),
                        );
                    scene.fill(Fill::NonZero, to, &image, Some(brush), &rect);
                }
                ItemKind::Glyphs {
                    font,
                    size,
                    color: c,
                    glyphs,
                } => {
                    let Some(font) = self.font(*font) else {
                        continue;
                    };
                    let placed = &list.glyphs[glyphs.start as usize..glyphs.end as usize];
                    // Only the glyphs within two letters of the area: vello
                    // makes room for every glyph it is given, and one long
                    // line, such as a wide <pre>, can need more than a GPU
                    // allows.
                    let reach = f64::from(*size) * to.determinant().abs().sqrt() * 2.0;
                    let near = place.area.inflate(reach, reach);
                    let near = |g: &&PlacedGlyph| {
                        near.contains(to * Point::new(f64::from(g.x), f64::from(g.y)))
                    };
                    scene
                        .draw_glyphs(font)
                        .font_size(*size)
                        .transform(to)
                        .brush(color(*c))
                        .draw(
                            Fill::NonZero,
                            placed.iter().filter(near).map(|g| vello::Glyph {
                                id: g.id,
                                x: g.x,
                                y: g.y,
                            }),
                        );
                }
            }
        }
        self.leave(scene, 0);
    }

    /// The picture named `key`, made ready for vello the first time it is
    /// drawn. Its pixels are shared, not copied, when it is drawn again.
    fn image(&mut self, key: u64, picture: &prism_image::Picture) -> Image {
        // Pages rarely use many pictures; start again if one does.
        if self.images.len() > 512 {
            self.images.clear();
        }
        let image = self.images.entry(key).or_insert_with(|| {
            let pixels = Blob::from(picture.pixels.clone());
            Image::new(pixels, ImageFormat::Rgba8, picture.width, picture.height)
        });
        image.clone()
    }

    /// Closes the open layers that are not around `group` and opens the
    /// ones that are, from the outside in.
    fn enter(&mut self, scene: &mut Scene, list: &DisplayList, group: u32, place: Place) {
        let mut chain = Vec::new();
        let mut g = group;
        while g != 0 {
            chain.push(g);
            g = list.groups[g as usize].parent;
        }
        chain.reverse();
        let same = self
            .open
            .iter()
            .zip(&chain)
            .take_while(|((a, ..), b)| a == *b)
            .count();
        self.leave(scene, same);
        for &g in &chain[same..] {
            let group = &list.groups[g as usize];
            let up = &list.groups[group.parent as usize];
            // A fixed group starts again from the window, unscrolled.
            let base = match (group.fixed && !up.fixed, self.open.last()) {
                (false, Some(o)) => o.2,
                (true, _) => place.to,
                (false, None) => place.to * Affine::translate((0.0, -f64::from(place.scroll))),
            };
            let (opacity, matrix) = match &group.motion {
                Some(m) => {
                    let (opacity, matrix) = m.at(place.time);
                    (opacity, Some(matrix))
                }
                None => (group.opacity, group.transform),
            };
            let to = match matrix {
                Some(m) => base * Affine::new(m.map(f64::from)),
                None => base,
            };
            let opened = layer(scene, group, opacity, to);
            self.open.push((g, opened, to));
        }
    }

    /// Closes open layers until `keep` are left.
    fn leave(&mut self, scene: &mut Scene, keep: usize) {
        while self.open.len() > keep {
            if let Some((_, true, _)) = self.open.pop() {
                scene.pop_layer();
            }
        }
    }

    fn font(&mut self, key: u32) -> Option<&Font> {
        let fonts = &self.fonts;
        self.loaded
            .entry(key)
            .or_insert_with(|| {
                let (data, index) = fonts.data(key)?;
                Some(Font::new(Blob::new(Arc::new(data)), index))
            })
            .as_ref()
    }
}

/// Opens the layer of a group, if it needs one: a clip, or see-through
/// drawing (`opacity` below 1). Gives whether it opened one.
fn layer(scene: &mut Scene, group: &Group, opacity: f32, to: Affine) -> bool {
    let clip = group.clip.map(|[x, y, w, h]| {
        let [x, y, w, h] = [x, y, w, h].map(f64::from);
        Rect::new(x, y, x + w, y + h)
    });
    if opacity < 1.0 {
        // A layer of everything, when it does not clip.
        let all = Rect::new(-1e9, -1e9, 1e9, 1e9);
        scene.push_layer(Mix::Normal, opacity, to, &clip.unwrap_or(all));
    } else if let Some(clip) = clip {
        scene.push_layer(Mix::Clip, 1.0, to, &clip);
    } else {
        return false;
    }
    true
}

fn color([r, g, b, a]: Rgba) -> Color {
    Color::from_rgba8(r, g, b, a)
}

/// Bands across a border's width, from the outside in (as fractions of
/// it), and how each band is shaded: `Some(true)` darkens its top and left
/// sides, `Some(false)` its bottom and right sides.
type Bands = &'static [(f64, f64, Option<bool>)];

/// How each border style with bands is drawn, by its keyword number.
const BANDS: [(u8, Bands); 6] = [
    (style::SOLID, &[(0.0, 1.0, None)]),
    (
        style::DOUBLE,
        &[(0.0, 1.0 / 3.0, None), (2.0 / 3.0, 1.0, None)],
    ),
    (
        style::GROOVE,
        &[(0.0, 0.5, Some(true)), (0.5, 1.0, Some(false))],
    ),
    (
        style::RIDGE,
        &[(0.0, 0.5, Some(false)), (0.5, 1.0, Some(true))],
    ),
    (style::INSET, &[(0.0, 1.0, Some(true))]),
    (style::OUTSET, &[(0.0, 1.0, Some(false))]),
];

/// Draws a border inside `rect`. Each side is the trapezoid between the
/// outer and inner edges, so the corners meet on the diagonal.
/// A gradient filling `rect`, with rounded corners.
fn gradient(scene: &mut Scene, to: Affine, rect: Rect, blend: &Blend, radii: &[f32; 4]) {
    let stops: Vec<(f32, Color)> = blend.stops.iter().map(|&(at, c)| (at, color(c))).collect();
    let extend = if blend.repeating {
        Extend::Repeat
    } else {
        Extend::Pad
    };
    let [a, b] = blend.from.map(f64::from);
    let [c, d] = blend.to.map(f64::from);
    let (brush, brush_to) = match blend.kind {
        // A unit circle, stretched to the ellipse and moved to the middle.
        BlendKind::Radial => (
            Gradient::new_radial((0.0, 0.0), 1.0),
            Some(Affine::translate((a, b)) * Affine::scale_non_uniform(c.max(1e-3), d.max(1e-3))),
        ),
        // A sweep starts pointing right; CSS starts pointing up, so turn
        // it back a quarter, then by the gradient's own start.
        BlendKind::Conic => (
            Gradient::new_sweep((0.0, 0.0), 0.0, (d * std::f64::consts::TAU) as f32),
            Some(Affine::translate((a, b)) * Affine::rotate((c - 90.0).to_radians())),
        ),
        BlendKind::Linear => (Gradient::new_linear((a, b), (c, d)), None),
    };
    let brush = brush.with_stops(&stops[..]).with_extend(extend);
    let [r0, r1, r2, r3] = radii.map(f64::from);
    let shape = RoundedRect::from_rect(rect, (r0, r1, r2, r3));
    scene.fill(Fill::NonZero, to, &brush, brush_to, &shape);
}

/// A rounded rectangle, filled, with its border drawn as the ring between
/// its edge and the same shape `border` pixels further in.
/// The area `rect` less the rounded box `hole`, as a path to clip to: an
/// outer shadow only shows outside its box. The clip fills by the
/// nonzero rule, so the hole is drawn turning the other way: built with
/// its corners swapped left for right, then mirrored.
fn outside(rect: Rect, hole: &[f32; 4], radii: &[f32; 4]) -> BezPath {
    let [x, y, w, h] = hole.map(f64::from);
    let [tl, tr, br, bl] = radii.map(f64::from);
    let mirrored = RoundedRect::new(x, y, x + w, y + h, (tr, tl, bl, br));
    let flip = Affine::new([-1.0, 0.0, 0.0, 1.0, 2.0 * x + w, 0.0]);
    let mut path = rect.inflate(1.0, 1.0).to_path(0.1);
    path.extend(flip * mirrored.to_path(0.1));
    path
}

fn rounded(
    scene: &mut Scene,
    to: Affine,
    rect: Rect,
    fill: Rgba,
    radii: &[f32; 4],
    border: f32,
    border_color: Rgba,
) {
    let [a, b, c, d] = radii.map(f64::from);
    let outer = RoundedRect::new(rect.x0, rect.y0, rect.x1, rect.y1, (a, b, c, d));
    if fill[3] > 0 {
        scene.fill(Fill::NonZero, to, color(fill), None, &outer);
    }
    let w = f64::from(border);
    if w > 0.0 && border_color[3] > 0 {
        let inside = rect.inset(-w);
        let less = |r: f64| (r - w).max(0.0);
        let inner = RoundedRect::from_rect(inside, (less(a), less(b), less(c), less(d)));
        let mut ring = outer.to_path(0.1);
        ring.extend(inner.path_elements(0.1));
        scene.fill(Fill::EvenOdd, to, color(border_color), None, &ring);
    }
}

fn border(
    scene: &mut Scene,
    to: Affine,
    rect: Rect,
    widths: &[f32; 4],
    colors: &[Rgba; 4],
    styles: &[u8; 4],
) {
    let [t, r, b, l] = widths.map(f64::from);
    let outer = [
        Point::new(rect.x0, rect.y0),
        Point::new(rect.x1, rect.y0),
        Point::new(rect.x1, rect.y1),
        Point::new(rect.x0, rect.y1),
    ];
    let inner = [
        Point::new(rect.x0 + l, rect.y0 + t),
        Point::new(rect.x1 - r, rect.y0 + t),
        Point::new(rect.x1 - r, rect.y1 - b),
        Point::new(rect.x0 + l, rect.y1 - b),
    ];
    for side in 0..4 {
        let (width, c, s) = (widths[side], colors[side], styles[side]);
        if width <= 0.0 || c[3] == 0 {
            continue;
        }
        let next = (side + 1) % 4;
        // The side's edges, `at` 0 being the outside and 1 the inside.
        let edge = |at: f64| {
            (
                outer[side].lerp(inner[side], at),
                outer[next].lerp(inner[next], at),
            )
        };
        let band = |from: f64, till: f64| {
            let ((a, b), (c, d)) = (edge(from), edge(till));
            polygon(&[a, b, d, c])
        };
        if s == style::DOTTED || s == style::DASHED {
            let w = f64::from(width);
            let (a, b) = edge(0.5);
            let mut line = BezPath::new();
            line.move_to(a);
            line.line_to(b);
            let stroke = match s == style::DOTTED {
                true => Stroke::new(w)
                    .with_caps(Cap::Round)
                    .with_dashes(0.0, [0.0, 2.0 * w]),
                false => Stroke::new(w).with_dashes(0.0, [3.0 * w, 2.0 * w]),
            };
            scene.push_layer(Mix::Clip, 1.0, to, &band(0.0, 1.0));
            scene.stroke(&stroke, to, color(c), None, &line);
            scene.pop_layer();
            continue;
        }
        let Some((_, bands)) = BANDS.iter().find(|(k, _)| *k == s) else {
            continue;
        };
        // A border too thin to split is drawn solid.
        let bands: Bands = match width < 3.0 {
            true => BANDS[0].1,
            false => bands,
        };
        let top_left = side == 0 || side == 3;
        for &(from, till, dark) in bands {
            let c = match dark == Some(top_left) {
                true => darker(c),
                false => c,
            };
            scene.fill(Fill::NonZero, to, color(c), None, &band(from, till));
        }
    }
}

fn polygon(points: &[Point]) -> BezPath {
    let mut path = BezPath::new();
    path.move_to(points[0]);
    for &p in &points[1..] {
        path.line_to(p);
    }
    path.close_path();
    path
}

/// The shaded side of a 3D-looking border: two thirds as bright.
fn darker([r, g, b, a]: Rgba) -> Rgba {
    let d = |c: u8| (u16::from(c) * 2 / 3) as u8;
    [d(r), d(g), d(b), a]
}

/// Fills or strokes a shape from an `<svg>` picture.
fn outline(scene: &mut Scene, to: Affine, shape: &Outline) {
    // A path must start with a move; one that does not draws nothing.
    if !matches!(shape.segs.first(), Some(Seg::Move(_))) {
        return;
    }
    let p = |[x, y]: [f32; 2]| Point::new(f64::from(x), f64::from(y));
    let mut path = BezPath::new();
    for seg in &shape.segs {
        match *seg {
            Seg::Move(a) => path.move_to(p(a)),
            Seg::Line(a) => path.line_to(p(a)),
            Seg::Quad(a, b) => path.quad_to(p(a), p(b)),
            Seg::Cubic(a, b, c) => path.curve_to(p(a), p(b), p(c)),
            Seg::Close => path.close_path(),
        }
    }
    let brush = color(shape.color);
    if shape.stroke > 0.0 {
        let mut stroke = Stroke::new(f64::from(shape.stroke));
        if shape.round {
            stroke = stroke.with_caps(Cap::Round).with_join(Join::Round);
        }
        scene.stroke(&stroke, to, brush, None, &path);
    } else {
        let rule = if shape.even_odd {
            Fill::EvenOdd
        } else {
            Fill::NonZero
        };
        scene.fill(rule, to, brush, None, &path);
    }
}
