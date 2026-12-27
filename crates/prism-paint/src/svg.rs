// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures drawn with `<svg>` inside the page, like logos and icons.
//!
//! Each shape (`<path>`, `<rect>`, `<circle>`, `<ellipse>`, `<polygon>`,
//! `<polyline>`, `<line>`) becomes an [`Outline`]: straight lines and
//! curves, already moved and scaled from the picture's own coordinates
//! (its `viewBox`) onto the page. The GPU stage fills or strokes it.
//!
//! What is left out for now: gradients and patterns (`url(#...)` fills
//! use the text color), `<use>`, `<text>`, clipping, masks and filters.

use crate::color::{Rgba, rgba};
use prism_css::{Color, Styler, Value, kw};
use prism_dom::{Dom, NodeId, NodeKind};

/// A point, x then y.
pub type Point = [f32; 2];

/// One step of an outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seg {
    /// Start a new piece here.
    Move(Point),
    Line(Point),
    /// A curve with one control point, then where it ends.
    Quad(Point, Point),
    /// A curve with two control points, then where it ends.
    Cubic(Point, Point, Point),
    /// Back to where the piece started.
    Close,
}

/// A shape to fill or stroke, in page coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    pub segs: Vec<Seg>,
    /// Fill by the even-odd rule (`fill-rule="evenodd"`), not non-zero.
    pub even_odd: bool,
    /// Stroke this wide instead of filling, if above 0.
    pub stroke: f32,
    /// Round ends and corners on a stroke (`stroke-linecap="round"`).
    pub round: bool,
    /// Its corners are round.
    pub bent: bool,
    pub color: Rgba,
}

/// From picture coordinates to the page: x' = a x + c y + e and
/// y' = b x + d y + f.
type Matrix = [f32; 6];

fn times(m: &Matrix, n: &Matrix) -> Matrix {
    [
        m[0] * n[0] + m[2] * n[1],
        m[1] * n[0] + m[3] * n[1],
        m[0] * n[2] + m[2] * n[3],
        m[1] * n[2] + m[3] * n[3],
        m[0] * n[4] + m[2] * n[5] + m[4],
        m[1] * n[4] + m[3] * n[5] + m[5],
    ]
}

fn apply(m: &Matrix, [x, y]: Point) -> Point {
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}

/// What a shape takes from the elements around it.
#[derive(Clone, Copy)]
struct Paint {
    /// What `currentColor` is.
    current: Color,
    fill: Option<Rgba>,
    stroke: Option<Rgba>,
    width: f32,
    even_odd: bool,
    round: bool,
    bent: bool,
    opacity: f32,
}

/// The outlines of the `<svg>` element `svg`, drawn into `content` (its
/// content box on the page). `color` is its CSS `color`, for
/// `currentColor`, and `fill` its CSS `fill`. `styler` is asked how the
/// page's sheets paint the shapes in it.
pub fn outlines(
    (dom, styler): (&Dom, Option<&Styler>),
    svg: NodeId,
    content: [f32; 4],
    color: &Value,
    fill: &Value,
) -> Vec<Outline> {
    let [x, y, w, h] = content;
    let current = match color {
        Value::Color(c) => *c,
        _ => Color::BLACK,
    };
    let (place, view) = fit(dom, svg, [x, y, w, h]);
    let start = Paint {
        fill: matches!(fill, Value::Color(_)).then(|| rgba(fill)),
        stroke: None,
        current,
        width: 1.0,
        even_odd: false,
        round: false,
        bent: false,
        opacity: 1.0,
    };
    let mut out = Vec::new();
    let mut walk = Walk {
        dom,
        styler,
        view,
        out: &mut out,
    };
    let paint = walk.paint(svg, start);
    walk.children(svg, &place, paint, 0);
    out
}

/// Where the inside of the `<svg>` or `<symbol>` `node` goes when it is
/// drawn into the box `[x, y, w, h]`, and the size its percentages are of.
fn fit(dom: &Dom, node: NodeId, [x, y, w, h]: [f32; 4]) -> (Matrix, [f32; 2]) {
    let view = attr(dom, node, "viewBox")
        .map(numbers)
        .filter(|v| v.len() == 4 && v[2] > 0.0 && v[3] > 0.0);
    // The viewBox fits inside the box, centered, keeping its shape.
    match view {
        Some(v) => {
            let s = (w / v[2]).min(h / v[3]);
            let dx = x + (w - v[2] * s) / 2.0 - v[0] * s;
            let dy = y + (h - v[3] * s) / 2.0 - v[1] * s;
            ([s, 0.0, 0.0, s, dx, dy], [v[2], v[3]])
        }
        None => ([1.0, 0.0, 0.0, 1.0, x, y], [w, h]),
    }
}

struct Walk<'a> {
    dom: &'a Dom,
    styler: Option<&'a Styler>,
    /// The size that percentages in shapes are of: the viewBox's, or that
    /// of the box itself.
    view: [f32; 2],
    out: &'a mut Vec<Outline>,
}

impl Walk<'_> {
    fn children(&mut self, node: NodeId, m: &Matrix, paint: Paint, depth: u32) {
        if depth > 32 {
            return;
        }
        let dom = self.dom;
        for c in dom.children(node) {
            if dom.kind(c) == NodeKind::Element {
                self.one(c, m, paint, depth);
            }
        }
    }

    fn one(&mut self, c: NodeId, m: &Matrix, paint: Paint, depth: u32) {
        let dom = self.dom;
        let name = dom.name(c).to_ascii_lowercase();
        let m = match attr(dom, c, "transform") {
            Some(t) => times(m, &transform(t)),
            None => *m,
        };
        if !self.shows(c) {
            return;
        }
        let paint = self.paint(c, paint);
        match name.as_str() {
            "g" | "a" | "switch" => self.children(c, &m, paint, depth + 1),
            "svg" => {
                let place = self.place(c);
                self.inside(c, &m, place, paint, depth);
            }
            // What it names is drawn here, as if it stood here.
            "use" => {
                let link = dom.attr(c, "href").or_else(|| dom.attr(c, "xlink:href"));
                let id = link.and_then(|l| l.trim().strip_prefix('#'));
                let of = id.and_then(|id| dom.element_by_id(id));
                let Some(of) = of.filter(|_| depth < 8) else {
                    return;
                };
                let place = self.place(c);
                let kind = dom.name(of).to_ascii_lowercase();
                if matches!(&*kind, "symbol" | "svg") {
                    let paint = self.paint(of, paint);
                    self.inside(of, &m, place, paint, depth);
                } else {
                    let m = times(&m, &[1.0, 0.0, 0.0, 1.0, place[0], place[1]]);
                    self.one(of, &m, paint, depth + 1);
                }
            }
            "path" | "rect" | "circle" | "ellipse" | "polygon" | "polyline" | "line" => {
                let segs = shape(dom, c, &name, self.view);
                if !segs.is_empty() {
                    self.add(&segs, &m, paint);
                }
            }
            _ => {}
        }
    }

    /// The box an element says it takes of the one it is in; all of that if
    /// it does not say.
    fn place(&self, node: NodeId) -> [f32; 4] {
        let get = |name, whole: f32, none: f32| {
            let said = attr(self.dom, node, name).unwrap_or("").trim();
            match numbers(said).first() {
                Some(n) if said.ends_with('%') => n / 100.0 * whole,
                Some(&n) => n,
                None => none,
            }
        };
        let [w, h] = self.view;
        let (x, y) = (get("x", w, 0.0), get("y", h, 0.0));
        [x, y, get("width", w, w), get("height", h, h)]
    }

    /// Draws what is in the `<svg>` or `<symbol>` `node` into `place`.
    fn inside(&mut self, node: NodeId, m: &Matrix, place: [f32; 4], paint: Paint, depth: u32) {
        let (fits, view) = fit(self.dom, node, place);
        let was = std::mem::replace(&mut self.view, view);
        self.children(node, &times(m, &fits), paint, depth + 1);
        self.view = was;
    }

    /// Whether an element shows, as the sheets say.
    fn shows(&self, node: NodeId) -> bool {
        let css = self.styler.and_then(|s| s.style_of(self.dom, node));
        css.is_none_or(|css| *css.display() != Value::Keyword(kw::display::NONE))
    }

    /// `paint` with what `node` sets itself, in attributes or `style`.
    fn paint(&self, node: NodeId, mut p: Paint) -> Paint {
        let dom = self.dom;
        let sheets = self.styler.map_or(Vec::new(), |s| s.painted(dom, node));
        let get = |name: &str| {
            let said = sheets.iter().rfind(|(n, _)| n.eq_ignore_ascii_case(name));
            let v = own(dom, node, name)
                .or_else(|| said.map(|(_, v)| v.clone()))
                .or_else(|| attr(dom, node, name).map(|v| v.trim().to_owned()))?;
            match self.styler {
                Some(styler) if v.contains("var(") => styler.fill_in(dom, node, &v),
                _ => Some(v).filter(|v| v != "inherit"),
            }
        };
        if let Some(c) = get("color").and_then(|v| Color::read(&v, p.current)) {
            p.current = c;
        }
        if let Some(v) = get("fill") {
            let color = self.color(&v, p.current);
            p.fill = color.or(if v == "none" { None } else { p.fill });
        }
        if let Some(v) = get("stroke") {
            p.stroke = self.color(&v, p.current);
        }
        if let Some(n) = get("stroke-width").and_then(|v| numbers(&v).first().copied()) {
            p.width = n.max(0.0);
        }
        if let Some(v) = get("fill-rule") {
            p.even_odd = v == "evenodd";
        }
        if let Some(v) = get("stroke-linecap") {
            p.round = v == "round";
        }
        if let Some(v) = get("stroke-linejoin") {
            p.bent = v == "round";
        }
        let css = self.styler.and_then(|s| s.style_of(dom, node));
        let sheer = css.map_or(1.0, |css| match css.opacity() {
            Value::Number(n) => *n,
            _ => 1.0,
        });
        // The attribute is the weaker of the two.
        let names = match sheer {
            1.0 => &["opacity", "fill-opacity"][..],
            _ => &["fill-opacity"],
        };
        p.opacity *= sheer;
        for name in names {
            if let Some(n) = get(name).and_then(|v| numbers(&v).first().copied()) {
                p.opacity *= n.clamp(0.0, 1.0);
            }
        }
        if dom.attr(node, "display") == Some("none")
            || dom.attr(node, "visibility") == Some("hidden")
        {
            p.fill = None;
            p.stroke = None;
        }
        p
    }

    fn color(&self, text: &str, current: Color) -> Option<Rgba> {
        match text {
            "none" | "transparent" => None,
            t if t.starts_with("url(") => {
                let id = t[4..]
                    .split(')')
                    .next()?
                    .trim_matches(['"', '\'', ' ', '#']);
                let of = self.dom.element_by_id(id);
                // Without it, the text color is closer than nothing.
                let mixed = of.and_then(|n| self.mixed(n, current, 0));
                mixed.or_else(|| Some(rgba(&Value::Color(current))))
            }
            t => Color::read(t, current).map(|c| rgba(&Value::Color(c))),
        }
    }

    /// The colors of a gradient mixed to one: gradients in pictures are not
    /// drawn as such yet.
    fn mixed(&self, gradient: NodeId, current: Color, depth: u32) -> Option<Rgba> {
        let dom = self.dom;
        let stops = dom.children(gradient).filter(|&n| {
            dom.kind(n) == NodeKind::Element && dom.name(n).eq_ignore_ascii_case("stop")
        });
        let color = |n| {
            let sheets = self.styler.map_or(Vec::new(), |s| s.painted(dom, n));
            let said = |name: &str| {
                let v = sheets.iter().rfind(|(n, _)| n == name).map(|s| s.1.clone());
                v.or_else(|| prop(dom, n, name))
            };
            let c = said("stop-color").unwrap_or("black".into());
            let mut c = rgba(&Value::Color(Color::read(&c, current)?)).map(f32::from);
            if let Some(o) = said("stop-opacity").and_then(|v| v.parse::<f32>().ok()) {
                c[3] *= o.clamp(0.0, 1.0);
            }
            Some(c)
        };
        let colors: Vec<[f32; 4]> = stops.filter_map(color).collect();
        if colors.is_empty() {
            // One gradient may take its stops from another.
            let link = dom.attr(gradient, "href");
            let link = link.or_else(|| dom.attr(gradient, "xlink:href"))?;
            let of = dom.element_by_id(link.trim().strip_prefix('#')?)?;
            return (depth < 4).then(|| self.mixed(of, current, depth + 1))?;
        }
        let n = colors.len() as f32;
        let mix = |i| (colors.iter().map(|c| c[i]).sum::<f32>() / n).round() as u8;
        Some([0, 1, 2, 3].map(mix))
    }

    fn add(&mut self, segs: &[Seg], m: &Matrix, p: Paint) {
        let fade = |c: Rgba| {
            [
                c[0],
                c[1],
                c[2],
                (f32::from(c[3]) * p.opacity).round() as u8,
            ]
        };
        let moved: Vec<Seg> = segs
            .iter()
            .map(|s| match *s {
                Seg::Move(a) => Seg::Move(apply(m, a)),
                Seg::Line(a) => Seg::Line(apply(m, a)),
                Seg::Quad(a, b) => Seg::Quad(apply(m, a), apply(m, b)),
                Seg::Cubic(a, b, c) => Seg::Cubic(apply(m, a), apply(m, b), apply(m, c)),
                Seg::Close => Seg::Close,
            })
            .collect();
        // How much the picture is scaled, for stroke widths.
        let scale = (m[0] * m[3] - m[1] * m[2]).abs().sqrt();
        if let Some(fill) = p.fill.map(fade).filter(|c| c[3] > 0) {
            self.out.push(Outline {
                segs: moved.clone(),
                even_odd: p.even_odd,
                stroke: 0.0,
                round: false,
                bent: false,
                color: fill,
            });
        }
        if let Some(stroke) = p.stroke.map(fade).filter(|c| c[3] > 0 && p.width > 0.0) {
            self.out.push(Outline {
                segs: moved,
                even_odd: false,
                stroke: p.width * scale,
                round: p.round,
                bent: p.bent,
                color: stroke,
            });
        }
    }
}

/// An attribute, by its SVG name or the lowercase one HTML parsers may
/// have given it.
pub(crate) fn attr<'a>(dom: &'a Dom, node: NodeId, name: &str) -> Option<&'a str> {
    dom.attr(node, name)
        .or_else(|| dom.attr(node, &name.to_ascii_lowercase()))
}

/// A presentation property, from `style="..."` first, then the attribute.
fn prop(dom: &Dom, node: NodeId, name: &str) -> Option<String> {
    own(dom, node, name).or_else(|| attr(dom, node, name).map(|v| v.trim().to_owned()))
}

/// What `style="..."` says of a property.
fn own(dom: &Dom, node: NodeId, name: &str) -> Option<String> {
    dom.attr(node, "style").and_then(|style| {
        style.split(';').rev().find_map(|decl| {
            let (k, v) = decl.split_once(':')?;
            (k.trim().eq_ignore_ascii_case(name))
                .then(|| v.trim().trim_end_matches("!important").trim().to_owned())
        })
    })
}

/// The numbers in a list like `0 0 24 24` or `10,20`.
pub(crate) fn numbers(text: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let mut r = Reader::new(text);
    while let Some(n) = r.number() {
        out.push(n);
    }
    out
}

/// A `transform` attribute: `translate()`, `scale()`, `rotate()`,
/// `matrix()`, `skewX()` and `skewY()`, in order.
fn transform(text: &str) -> Matrix {
    let mut m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for part in text.split(')') {
        let Some((name, args)) = part.split_once('(') else {
            continue;
        };
        let a = numbers(args);
        let arg = |i: usize, or: f32| a.get(i).copied().unwrap_or(or);
        let step = match name.trim().trim_start_matches(',').trim() {
            "matrix" if a.len() == 6 => [a[0], a[1], a[2], a[3], a[4], a[5]],
            "translate" => [1.0, 0.0, 0.0, 1.0, arg(0, 0.0), arg(1, 0.0)],
            "scale" => [arg(0, 1.0), 0.0, 0.0, arg(1, arg(0, 1.0)), 0.0, 0.0],
            "rotate" => {
                let (s, c) = arg(0, 0.0).to_radians().sin_cos();
                let [cx, cy] = [arg(1, 0.0), arg(2, 0.0)];
                let r = [c, s, -s, c, 0.0, 0.0];
                times(
                    &times(&[1.0, 0.0, 0.0, 1.0, cx, cy], &r),
                    &[1.0, 0.0, 0.0, 1.0, -cx, -cy],
                )
            }
            "skewX" => [1.0, 0.0, arg(0, 0.0).to_radians().tan(), 1.0, 0.0, 0.0],
            "skewY" => [1.0, arg(0, 0.0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            _ => continue,
        };
        m = times(&m, &step);
    }
    m
}

/// The outline of a basic shape element, in its own coordinates.
/// `view` is the width and height that percentages are of.
fn shape(dom: &Dom, node: NodeId, name: &str, view: [f32; 2]) -> Vec<Seg> {
    let num = |a: &str| {
        let v = attr(dom, node, a)?;
        let n = numbers(v).first().copied()?;
        if !v.trim_end().ends_with('%') {
            return Some(n);
        }
        // Widths go across, heights down, and a radius is of the diagonal.
        let of = match a.as_bytes()[0] {
            b'x' | b'w' => view[0],
            b'y' | b'h' => view[1],
            _ if a == "rx" || a == "cx" => view[0],
            _ if a == "ry" || a == "cy" => view[1],
            _ => ((view[0] * view[0] + view[1] * view[1]) / 2.0).sqrt(),
        };
        Some(n / 100.0 * of)
    };
    let num = |a: &str| num(a).unwrap_or(0.0);
    match name {
        "path" => attr(dom, node, "d").map(path).unwrap_or_default(),
        "rect" => {
            let [x, y, w, h] = [num("x"), num("y"), num("width"), num("height")];
            if w <= 0.0 || h <= 0.0 {
                return Vec::new();
            }
            let (rx, ry) = match (attr(dom, node, "rx"), attr(dom, node, "ry")) {
                (None, None) => (0.0, 0.0),
                (Some(_), None) => (num("rx"), num("rx")),
                (None, Some(_)) => (num("ry"), num("ry")),
                _ => (num("rx"), num("ry")),
            };
            let (rx, ry) = (rx.clamp(0.0, w / 2.0), ry.clamp(0.0, h / 2.0));
            if rx == 0.0 || ry == 0.0 {
                return vec![
                    Seg::Move([x, y]),
                    Seg::Line([x + w, y]),
                    Seg::Line([x + w, y + h]),
                    Seg::Line([x, y + h]),
                    Seg::Close,
                ];
            }
            // Straight sides, and a quarter ellipse at each corner.
            let k = 0.552_284_8;
            let (kx, ky) = (rx * k, ry * k);
            let (r, b) = (x + w, y + h);
            vec![
                Seg::Move([x + rx, y]),
                Seg::Line([r - rx, y]),
                Seg::Cubic([r - rx + kx, y], [r, y + ry - ky], [r, y + ry]),
                Seg::Line([r, b - ry]),
                Seg::Cubic([r, b - ry + ky], [r - rx + kx, b], [r - rx, b]),
                Seg::Line([x + rx, b]),
                Seg::Cubic([x + rx - kx, b], [x, b - ry + ky], [x, b - ry]),
                Seg::Line([x, y + ry]),
                Seg::Cubic([x, y + ry - ky], [x + rx - kx, y], [x + rx, y]),
                Seg::Close,
            ]
        }
        "circle" => ellipse(num("cx"), num("cy"), num("r"), num("r")),
        "ellipse" => ellipse(num("cx"), num("cy"), num("rx"), num("ry")),
        "line" => vec![
            Seg::Move([num("x1"), num("y1")]),
            Seg::Line([num("x2"), num("y2")]),
        ],
        _ => {
            // polygon and polyline
            let pts = attr(dom, node, "points").map(numbers).unwrap_or_default();
            let mut segs: Vec<Seg> = pts
                .as_chunks::<2>()
                .0
                .iter()
                .enumerate()
                .map(|(i, p)| match i {
                    0 => Seg::Move([p[0], p[1]]),
                    _ => Seg::Line([p[0], p[1]]),
                })
                .collect();
            if name == "polygon" && !segs.is_empty() {
                segs.push(Seg::Close);
            }
            segs
        }
    }
}

fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<Seg> {
    if rx <= 0.0 || ry <= 0.0 {
        return Vec::new();
    }
    let k = 0.552_284_8;
    let (kx, ky) = (rx * k, ry * k);
    vec![
        Seg::Move([cx + rx, cy]),
        Seg::Cubic([cx + rx, cy + ky], [cx + kx, cy + ry], [cx, cy + ry]),
        Seg::Cubic([cx - kx, cy + ry], [cx - rx, cy + ky], [cx - rx, cy]),
        Seg::Cubic([cx - rx, cy - ky], [cx - kx, cy - ry], [cx, cy - ry]),
        Seg::Cubic([cx + kx, cy - ry], [cx + rx, cy - ky], [cx + rx, cy]),
        Seg::Close,
    ]
}

/// Reads numbers and command letters out of path data.
struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Reader<'a> {
    fn new(text: &'a str) -> Self {
        Reader {
            s: text.as_bytes(),
            i: 0,
        }
    }

    fn skip(&mut self) {
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',')
        {
            self.i += 1;
        }
    }

    /// The next command letter, if one comes next.
    fn letter(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        (c.is_ascii_alphabetic() && c != b'e' && c != b'E').then(|| {
            self.i += 1;
            c
        })
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.i;
        let at = |i: usize| self.s.get(i).copied().unwrap_or(0);
        let mut i = start;
        if matches!(at(i), b'+' | b'-') {
            i += 1;
        }
        let mut digits = false;
        while at(i).is_ascii_digit() {
            i += 1;
            digits = true;
        }
        if at(i) == b'.' {
            i += 1;
            while at(i).is_ascii_digit() {
                i += 1;
                digits = true;
            }
        }
        if !digits {
            return None;
        }
        if matches!(at(i), b'e' | b'E') {
            let mut j = i + 1;
            if matches!(at(j), b'+' | b'-') {
                j += 1;
            }
            if at(j).is_ascii_digit() {
                while at(j).is_ascii_digit() {
                    j += 1;
                }
                i = j;
            }
        }
        self.i = i;
        std::str::from_utf8(&self.s[start..i]).ok()?.parse().ok()
    }

    /// An arc's flag: a single 0 or 1, which may run into what follows.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.s.get(self.i)?;
        matches!(c, b'0' | b'1').then(|| {
            self.i += 1;
            c == b'1'
        })
    }
}

/// The outline of SVG path data (`d`). Stops at the first mistake, keeping
/// what came before, as SVG says.
pub fn path(d: &str) -> Vec<Seg> {
    let mut out = Vec::new();
    let mut r = Reader::new(d);
    let mut pen = Pen::default();
    let mut cmd = 0u8;
    loop {
        cmd = match r.letter() {
            Some(c) => c,
            None if cmd != 0 && !matches!(cmd, b'z' | b'Z') => {
                r.skip();
                if r.i >= r.s.len() {
                    break;
                }
                // More numbers repeat the command; after a move, as lines.
                match cmd {
                    b'M' => b'L',
                    b'm' => b'l',
                    c => c,
                }
            }
            None => break,
        };
        if step(&mut r, cmd, &mut pen, &mut out).is_none() {
            break;
        }
    }
    out
}

/// Where a path is: the pen, where the piece started, and the last
/// control points, for the smooth curves S and T.
#[derive(Default)]
struct Pen {
    at: Point,
    start: Point,
    cubic: Option<Point>,
    quad: Option<Point>,
}

fn pair(r: &mut Reader) -> Option<Point> {
    Some([r.number()?, r.number()?])
}

/// Reads one command's numbers and adds what it draws.
fn step(r: &mut Reader, cmd: u8, pen: &mut Pen, out: &mut Vec<Seg>) -> Option<()> {
    let rel = cmd.is_ascii_lowercase();
    let from = pen.at;
    let at = |p: Point| {
        if rel {
            [p[0] + from[0], p[1] + from[1]]
        } else {
            p
        }
    };
    let mirror =
        |c: Option<Point>| c.map_or(from, |c| [2.0 * from[0] - c[0], 2.0 * from[1] - c[1]]);
    let (cubic, quad) = (pen.cubic.take(), pen.quad.take());
    match cmd.to_ascii_uppercase() {
        b'M' => {
            pen.at = at(pair(r)?);
            pen.start = pen.at;
            out.push(Seg::Move(pen.at));
        }
        b'L' => {
            pen.at = at(pair(r)?);
            out.push(Seg::Line(pen.at));
        }
        b'H' => {
            let n = r.number()?;
            pen.at[0] = if rel { from[0] + n } else { n };
            out.push(Seg::Line(pen.at));
        }
        b'V' => {
            let n = r.number()?;
            pen.at[1] = if rel { from[1] + n } else { n };
            out.push(Seg::Line(pen.at));
        }
        b'C' => {
            let (a, b, p) = (at(pair(r)?), at(pair(r)?), at(pair(r)?));
            out.push(Seg::Cubic(a, b, p));
            (pen.cubic, pen.at) = (Some(b), p);
        }
        b'S' => {
            let (b, p) = (at(pair(r)?), at(pair(r)?));
            out.push(Seg::Cubic(mirror(cubic), b, p));
            (pen.cubic, pen.at) = (Some(b), p);
        }
        b'Q' => {
            let (a, p) = (at(pair(r)?), at(pair(r)?));
            out.push(Seg::Quad(a, p));
            (pen.quad, pen.at) = (Some(a), p);
        }
        b'T' => {
            let (a, p) = (mirror(quad), at(pair(r)?));
            out.push(Seg::Quad(a, p));
            (pen.quad, pen.at) = (Some(a), p);
        }
        b'A' => {
            let (rx, ry, turn) = (r.number()?, r.number()?, r.number()?);
            let (large, sweep) = (r.flag()?, r.flag()?);
            let p = at(pair(r)?);
            arc(out, from, [rx, ry], turn, [large, sweep], p);
            pen.at = p;
        }
        b'Z' => {
            out.push(Seg::Close);
            pen.at = pen.start;
        }
        _ => return None,
    }
    Some(())
}

/// An elliptical arc from `from` to `to`, as cubic curves (SVG 2,
/// appendix B.2.4: from end points to a center, then quarter turns).
fn arc(out: &mut Vec<Seg>, from: Point, radii: [f32; 2], turn: f32, flags: [bool; 2], to: Point) {
    let [large, sweep] = flags;
    let (mut rx, mut ry) = (radii[0].abs(), radii[1].abs());
    if from == to {
        return;
    }
    if rx == 0.0 || ry == 0.0 {
        out.push(Seg::Line(to));
        return;
    }
    let (s, c) = turn.to_radians().sin_cos();
    let (dx, dy) = ((from[0] - to[0]) / 2.0, (from[1] - to[1]) / 2.0);
    let (x1, y1) = (c * dx + s * dy, -s * dx + c * dy);
    // Radii too small to reach are scaled up until they just do.
    let grow = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if grow > 1.0 {
        rx *= grow.sqrt();
        ry *= grow.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut k = (num / den).max(0.0).sqrt();
    if large == sweep {
        k = -k;
    }
    let (cx1, cy1) = (k * rx * y1 / ry, -k * ry * x1 / rx);
    let cx = c * cx1 - s * cy1 + (from[0] + to[0]) / 2.0;
    let cy = s * cx1 + c * cy1 + (from[1] + to[1]) / 2.0;
    let angle = |ux: f32, uy: f32| uy.atan2(ux);
    let a1 = angle((x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut da = angle((-x1 - cx1) / rx, (-y1 - cy1) / ry) - a1;
    let tau = std::f32::consts::TAU;
    if sweep && da < 0.0 {
        da += tau;
    } else if !sweep && da > 0.0 {
        da -= tau;
    }
    let pieces = (da.abs() / (tau / 4.0)).ceil().max(1.0) as usize;
    let step = da / pieces as f32;
    let t = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |a: f32| {
        let (sa, ca) = a.sin_cos();
        let (x, y) = (rx * ca, ry * sa);
        [c * x - s * y + cx, s * x + c * y + cy]
    };
    let slope = |a: f32| {
        let (sa, ca) = a.sin_cos();
        let (x, y) = (-rx * sa, ry * ca);
        [c * x - s * y, s * x + c * y]
    };
    let mut a = a1;
    for i in 0..pieces {
        let b = a + step;
        let (p0, p1) = (point(a), if i + 1 == pieces { to } else { point(b) });
        let (d0, d1) = (slope(a), slope(b));
        out.push(Seg::Cubic(
            [p0[0] + t * d0[0], p0[1] + t * d0[1]],
            [p1[0] - t * d1[0], p1[1] - t * d1[1]],
            p1,
        ));
        a = b;
    }
}

#[cfg(test)]
mod tests {
    use super::path;

    #[test]
    fn path_data_reads_as_written() {
        assert_eq!(
            path("M0 0L10 0 10 10z").len(),
            path("M 0,0 L 10,0 L 10,10 Z").len()
        );
    }

    /// A small fuzz test: random path data, some of it nonsense, never
    /// panics (the same numbers on every run).
    #[test]
    fn random_path_data_never_panics() {
        const PIECES: [&str; 16] = [
            "M", "m", "L", "h", "V", "c", "S", "q", "T", "a", "Z", "1", "-2.5", ".5e3", ",", " ",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..5_000 {
            let mut d = String::new();
            for _ in 0..20 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                d.push_str(PIECES[(seed % 16) as usize]);
            }
            path(&d);
        }
    }
}
