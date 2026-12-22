// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where the shapes inside an `<svg>` are on the page. PRISM draws an svg
//! as one picture, so its shapes have no boxes; [`shape_rect`] works out
//! the rectangle a browser gives a shape's `getBoundingClientRect`: the
//! shape's outline (with its stroke) in the svg's own units, carried onto
//! the page by the `transform`s around it and the svg's `viewBox`.

use crate::Page;
use prism_css::ComputedStyle;
use prism_dom::{Dom, NodeId, NodeKind};

/// A 2D matrix: `[a, b, c, d, e, f]` takes (x, y) to
/// (a x + c y + e, b x + d y + f).
pub type Matrix = [f32; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m` after `n`.
fn multiply(m: Matrix, n: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = m;
    let [p, q, r, s, t, u] = n;
    [
        a * p + c * q,
        b * p + d * q,
        a * r + c * s,
        b * r + d * s,
        a * t + c * u + e,
        b * t + d * u + f,
    ]
}

fn apply(m: Matrix, [x, y]: [f32; 2]) -> [f32; 2] {
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}

/// A rectangle as its two corners: x0, y0, x1, y1.
type Bounds = [f32; 4];

fn grow(b: &mut Option<Bounds>, [x, y]: [f32; 2]) {
    if !x.is_finite() || !y.is_finite() {
        return;
    }
    *b = Some(match *b {
        None => [x, y, x, y],
        Some([x0, y0, x1, y1]) => [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
    });
}

fn join(a: Option<Bounds>, b: Option<Bounds>) -> Option<Bounds> {
    match (a, b) {
        (Some(a), Some(b)) => Some([
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]),
        (a, b) => a.or(b),
    }
}

/// `b` moved by `m`: the bounds of its four corners.
fn map(m: Matrix, [x0, y0, x1, y1]: Bounds) -> Bounds {
    let mut out = None;
    for p in [[x0, y0], [x1, y0], [x0, y1], [x1, y1]] {
        grow(&mut out, apply(m, p));
    }
    out.unwrap_or([0.0; 4])
}

/// Elements that are never drawn where they stand.
fn hidden_kind(name: &str) -> bool {
    matches!(
        name,
        "defs"
            | "clippath"
            | "clipPath"
            | "mask"
            | "pattern"
            | "lineargradient"
            | "linearGradient"
            | "radialgradient"
            | "radialGradient"
            | "symbol"
            | "marker"
            | "filter"
            | "title"
            | "desc"
            | "metadata"
            | "style"
            | "script"
    )
}

/// The rectangle (x, y, width, height on the page) of an element inside an
/// `<svg>`, as `getBoundingClientRect` gives it before the CSS transforms of
/// the svg and the boxes around it. `None` if `node` is not inside a laid
/// out svg; a rectangle at 0,0 with no size if it is not drawn. `place`
/// gives the matrix of a style's CSS transforms, on a box of a given
/// place and size.
pub fn shape_rect(
    dom: &Dom,
    page: &Page,
    node: NodeId,
    place: &dyn Fn(&ComputedStyle, [f32; 4]) -> Matrix,
) -> Option<[f32; 4]> {
    // The nearest ancestor with a box must be an svg.
    let mut chain = Vec::new();
    let mut at = dom.parent(node);
    let svg = loop {
        let n = at?;
        if page.boxes.of(n).is_some() {
            break n;
        }
        chain.push(n);
        at = dom.parent(n);
    };
    if dom.kind(svg) != NodeKind::Element || dom.name(svg) != "svg" {
        return None;
    }
    let none = Some([0.0; 4]);
    if chain
        .iter()
        .chain([&node])
        .any(|&n| hidden_kind(dom.name(n)) || hidden(dom, page, n))
    {
        return none;
    }
    let b = page.boxes.of(svg)?;
    let o = &page.out[b as usize];
    let content = [
        o.page[0] + o.border[3] + o.padding[3],
        o.page[1] + o.border[0] + o.padding[0],
        o.w - o.border[1] - o.border[3] - o.padding[1] - o.padding[3],
        o.h - o.border[0] - o.border[2] - o.padding[0] - o.padding[2],
    ];
    let font = page.boxes.get(b).style.font.size;
    let mut cx = Ctx {
        dom,
        page,
        place,
        font,
        view: [content[2], content[3]],
        depth: 0,
    };
    let mut m = viewport(dom, svg, content, &mut cx.view);
    // From the svg down to the element's parent.
    for &n in chain.iter().rev() {
        if dom.name(n) == "svg" {
            // A nested svg is a new viewport inside its parent's.
            let [x, y, w, h] = cx.rect_attrs(n, 100.0);
            let mut view = cx.view;
            m = multiply(m, viewport(dom, n, [x, y, w, h], &mut view));
            cx.view = view;
        }
        m = multiply(m, cx.transform(n));
    }
    let own = multiply(m, cx.transform(node));
    let bounds = if dom.name(node) == "svg" {
        // A nested svg's own rectangle is its viewport.
        let [x, y, w, h] = cx.rect_attrs(node, 100.0);
        Some(map(m, [x, y, x + w, y + h]))
    } else {
        cx.bounds(node, own, stroke_of(dom, node))
    };
    Some(bounds.map_or([0.0; 4], |[x0, y0, x1, y1]| [x0, y0, x1 - x0, y1 - y0]))
}

/// How an svg's viewport `[x, y, w, h]` (in its parent's units) shows its
/// `viewBox`, with `preserveAspectRatio`. Sets `view` to the size
/// percentages inside it count from.
fn viewport(dom: &Dom, svg: NodeId, [x, y, w, h]: [f32; 4], view: &mut [f32; 2]) -> Matrix {
    let vb: Vec<f32> = dom.attr(svg, "viewBox").map(numbers).unwrap_or_default();
    let [vx, vy, vw, vh] = match vb[..] {
        [a, b, c, d] if c > 0.0 && d > 0.0 => [a, b, c, d],
        _ => {
            *view = [w, h];
            return [1.0, 0.0, 0.0, 1.0, x, y];
        }
    };
    *view = [vw, vh];
    let par = dom.attr(svg, "preserveAspectRatio").unwrap_or("").trim();
    let (sx, sy) = (w / vw, h / vh);
    if par.starts_with("none") {
        return [sx, 0.0, 0.0, sy, x - vx * sx, y - vy * sy];
    }
    let s = if par.contains("slice") {
        sx.max(sy)
    } else {
        sx.min(sy)
    };
    let align = |key_min: &str, key_max: &str, room: f32| {
        if par.contains(key_min) {
            0.0
        } else if par.contains(key_max) {
            room
        } else {
            room / 2.0
        }
    };
    let ex = align("xMin", "xMax", w - vw * s);
    let ey = align("YMin", "YMax", h - vh * s);
    [s, 0.0, 0.0, s, x + ex - vx * s, y + ey - vy * s]
}

/// A shape's stroke width, if its outline is drawn: from its `stroke` and
/// `stroke-width` attributes or theirs around it.
fn stroke_of(dom: &Dom, node: NodeId) -> f32 {
    let mut at = Some(node);
    let mut stroke = None;
    let mut width = None;
    while let Some(n) = at {
        if dom.kind(n) == NodeKind::Element {
            let style = dom.attr(n, "style").unwrap_or("");
            let prop = |name: &str| {
                dom.attr(n, name).map(str::to_owned).or_else(|| {
                    style.split(';').find_map(|d| {
                        let (k, v) = d.split_once(':')?;
                        (k.trim() == name).then(|| v.trim().to_owned())
                    })
                })
            };
            if stroke.is_none() {
                stroke = prop("stroke");
            }
            if width.is_none() {
                width = prop("stroke-width");
            }
            if dom.name(n) == "svg" && page_level(dom, n) {
                break;
            }
        }
        at = dom.parent(n);
    }
    match stroke.as_deref().map(str::trim) {
        None | Some("none") | Some("transparent") => 0.0,
        _ => width
            .and_then(|w| numbers(&w).first().copied())
            .unwrap_or(1.0)
            .max(0.0),
    }
}

/// Whether an svg is the outermost one.
fn page_level(dom: &Dom, svg: NodeId) -> bool {
    let mut at = dom.parent(svg);
    while let Some(n) = at {
        if dom.kind(n) == NodeKind::Element && dom.name(n) == "svg" {
            return false;
        }
        at = dom.parent(n);
    }
    true
}

/// Whether an element inside an svg is not shown: by its `display`
/// attribute or by CSS.
fn hidden(dom: &Dom, page: &Page, node: NodeId) -> bool {
    dom.attr(node, "display")
        .is_some_and(|d| d.trim() == "none")
        || page.boxes.shapes.get(&node).is_some_and(|css| {
            *css.display() == prism_css::Value::Keyword(prism_css::kw::display::NONE)
        })
}

struct Ctx<'a> {
    dom: &'a Dom,
    page: &'a Page,
    place: &'a dyn Fn(&ComputedStyle, [f32; 4]) -> Matrix,
    font: f32,
    /// The size percentages count from.
    view: [f32; 2],
    /// How many `<use>`s deep, so a loop of them ends.
    depth: u32,
}

impl Ctx<'_> {
    /// `node`'s transforms: those of CSS, or else its `transform`
    /// attribute after CSS's `translate`, `rotate` and `scale`.
    fn transform(&mut self, node: NodeId) -> Matrix {
        let attr = |cx: &Self| transform(cx.dom.attr(node, "transform").unwrap_or(""));
        let Some(css) = self.page.boxes.shapes.get(&node) else {
            return attr(self);
        };
        use prism_css::{Value, kw::transform_box};
        // The box percentages and the origin count from: the viewport, or
        // the shape's own outline.
        let around = match css.transform_box() {
            Value::Keyword(transform_box::VIEW_BOX) => None,
            _ => self.bounds(node, IDENTITY, 0.0),
        };
        let [x0, y0, x1, y1] = around.unwrap_or([0.0, 0.0, self.view[0], self.view[1]]);
        let own = (self.place)(css, [x0, y0, x1 - x0, y1 - y0]);
        match css.transform_funcs().is_empty() {
            true => multiply(own, attr(self)),
            false => own,
        }
    }

    /// A length attribute; `axis` 0 is across, 1 down, 2 the diagonal.
    fn len(&self, node: NodeId, attr: &str, axis: usize, or: f32) -> f32 {
        let Some(v) = self.dom.attr(node, attr) else {
            return or;
        };
        let v = v.trim();
        let base = match axis {
            0 => self.view[0],
            1 => self.view[1],
            _ => (self.view[0].hypot(self.view[1])) / std::f32::consts::SQRT_2,
        };
        length(v, base, self.font).unwrap_or(or)
    }

    /// x, y, width and height, with `full` percent for a missing size.
    fn rect_attrs(&self, node: NodeId, full: f32) -> [f32; 4] {
        [
            self.len(node, "x", 0, 0.0),
            self.len(node, "y", 1, 0.0),
            self.len(node, "width", 0, self.view[0] * full / 100.0),
            self.len(node, "height", 1, self.view[1] * full / 100.0),
        ]
    }

    /// The bounds of `node` on the page, with `m` taking its units there
    /// and `stroke` the width of its outline.
    fn bounds(&mut self, node: NodeId, m: Matrix, stroke: f32) -> Option<Bounds> {
        let dom = self.dom;
        if dom.kind(node) != NodeKind::Element {
            return None;
        }
        let name = dom.name(node);
        if hidden_kind(name) || hidden(dom, self.page, node) {
            return None;
        }
        let half = stroke / 2.0;
        // A box in the element's units, grown by half the stroke.
        let boxed = |b: Option<Bounds>, half: f32| {
            b.map(|[x0, y0, x1, y1]| map(m, [x0 - half, y0 - half, x1 + half, y1 + half]))
        };
        match name {
            "rect" | "image" | "foreignObject" | "foreignobject" => {
                let [x, y, w, h] = self.rect_attrs(node, 0.0);
                if name == "rect" && (w <= 0.0 || h <= 0.0) {
                    return None;
                }
                let half = if name == "rect" { half } else { 0.0 };
                boxed(Some([x, y, x + w, y + h]), half)
            }
            "circle" => {
                let (x, y) = (self.len(node, "cx", 0, 0.0), self.len(node, "cy", 1, 0.0));
                let r = self.len(node, "r", 2, 0.0);
                (r > 0.0).then_some(())?;
                boxed(Some([x - r, y - r, x + r, y + r]), half)
            }
            "ellipse" => {
                let (x, y) = (self.len(node, "cx", 0, 0.0), self.len(node, "cy", 1, 0.0));
                let (rx, ry) = (self.len(node, "rx", 0, 0.0), self.len(node, "ry", 1, 0.0));
                let (rx, ry) = match (rx > 0.0, ry > 0.0) {
                    (true, true) => (rx, ry),
                    (true, false) if dom.attr(node, "ry").is_none() => (rx, rx),
                    (false, true) if dom.attr(node, "rx").is_none() => (ry, ry),
                    _ => return None,
                };
                boxed(Some([x - rx, y - ry, x + rx, y + ry]), half)
            }
            "line" => {
                let a = [self.len(node, "x1", 0, 0.0), self.len(node, "y1", 1, 0.0)];
                let b = [self.len(node, "x2", 0, 0.0), self.len(node, "y2", 1, 0.0)];
                let mut out = None;
                grow(&mut out, a);
                grow(&mut out, b);
                boxed(out, half)
            }
            "polyline" | "polygon" => {
                let pts = numbers(dom.attr(node, "points").unwrap_or(""));
                let mut out = None;
                for &[x, y] in pts.as_chunks::<2>().0 {
                    grow(&mut out, [x, y]);
                }
                boxed(out, half)
            }
            "path" => boxed(path_bounds(dom.attr(node, "d").unwrap_or("")), half),
            "text" => {
                // Without shaping: one line of the font, from the baseline
                // at `y` up by its ascent, as wide as its letters.
                let size = font_size(dom, node, self.font);
                let x = numbers(dom.attr(node, "x").unwrap_or("0"))
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                let y = numbers(dom.attr(node, "y").unwrap_or("0"))
                    .first()
                    .copied()
                    .unwrap_or(0.0);
                let letters: usize = dom
                    .descendants(node)
                    .filter(|&n| dom.kind(n) == NodeKind::Text)
                    .map(|n| dom.name(n).trim().chars().count())
                    .sum();
                if letters == 0 {
                    return None;
                }
                let w = letters as f32 * size * 0.5;
                let x0 = match dom.attr(node, "text-anchor").map(str::trim) {
                    Some("middle") => x - w / 2.0,
                    Some("end") => x - w,
                    _ => x,
                };
                boxed(Some([x0, y - size * 0.9, x0 + w, y + size * 0.25]), 0.0)
            }
            "use" => {
                if self.depth > 8 {
                    return None;
                }
                let href = dom
                    .attr(node, "href")
                    .or_else(|| dom.attr(node, "xlink:href"))?;
                let target = by_id(dom, href.trim().strip_prefix('#')?)?;
                let (x, y) = (self.len(node, "x", 0, 0.0), self.len(node, "y", 1, 0.0));
                let at = multiply(m, [1.0, 0.0, 0.0, 1.0, x, y]);
                self.depth += 1;
                let out = if matches!(dom.name(target), "symbol" | "svg") {
                    // A symbol shows its viewBox in the use's width and
                    // height (100% when missing).
                    let w = self.len(node, "width", 0, self.view[0]);
                    let h = self.len(node, "height", 1, self.view[1]);
                    let saved = self.view;
                    let mut view = self.view;
                    let inner = multiply(at, viewport(dom, target, [0.0, 0.0, w, h], &mut view));
                    self.view = view;
                    let out = self.children(target, inner, stroke);
                    self.view = saved;
                    out
                } else {
                    let own = multiply(at, self.transform(target));
                    let s = stroke_of(dom, target).max(stroke);
                    self.bounds(target, own, s)
                };
                self.depth -= 1;
                out
            }
            "svg" => {
                let [x, y, w, h] = self.rect_attrs(node, 100.0);
                let saved = self.view;
                let mut view = self.view;
                let inner = multiply(m, viewport(dom, node, [x, y, w, h], &mut view));
                self.view = view;
                let out = self.children(node, inner, stroke);
                self.view = saved;
                out
            }
            // Groups, links and the rest: what is inside them.
            _ => self.children(node, m, stroke),
        }
    }

    fn children(&mut self, node: NodeId, m: Matrix, _stroke: f32) -> Option<Bounds> {
        let dom = self.dom;
        let mut out = None;
        for c in dom.children(node) {
            if dom.kind(c) != NodeKind::Element {
                continue;
            }
            let own = multiply(m, self.transform(c));
            let s = stroke_of(dom, c);
            out = join(out, self.bounds(c, own, s));
        }
        out
    }
}

fn by_id(dom: &Dom, id: &str) -> Option<NodeId> {
    dom.descendants(Dom::ROOT)
        .find(|&n| dom.kind(n) == NodeKind::Element && dom.attr(n, "id") == Some(id))
}

fn font_size(dom: &Dom, node: NodeId, or: f32) -> f32 {
    let mut at = Some(node);
    while let Some(n) = at {
        if dom.kind(n) == NodeKind::Element
            && let Some(v) = dom
                .attr(n, "font-size")
                .and_then(|v| length(v.trim(), or, or))
        {
            return v;
        }
        at = dom.parent(n);
    }
    or
}

/// A length with an optional unit; `base` for percentages.
fn length(v: &str, base: f32, font: f32) -> Option<f32> {
    let end = v
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
        .unwrap_or(v.len());
    // An `e` followed by `m` is a unit, not an exponent.
    let end = if v[..end].ends_with(['e', 'E']) {
        end - 1
    } else {
        end
    };
    let n: f32 = v[..end].parse().ok()?;
    Some(match v[end..].trim() {
        "" | "px" => n,
        "%" => n * base / 100.0,
        "em" => n * font,
        "rem" => n * 16.0,
        "pt" => n * 4.0 / 3.0,
        "pc" => n * 16.0,
        "in" => n * 96.0,
        "cm" => n * 96.0 / 2.54,
        "mm" => n * 96.0 / 25.4,
        _ => return None,
    })
}

/// The numbers in a list like `0 0 24 24`, `1,2 3-4` or `.5.5`.
fn numbers(s: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let mut r = Reader::new(s);
    while let Some(n) = r.number() {
        out.push(n);
    }
    out
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn new(s: &str) -> Reader<'_> {
        Reader {
            s: s.as_bytes(),
            i: 0,
        }
    }

    fn skip(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r' | b',')
        {
            self.i += 1;
        }
    }

    fn number(&mut self) -> Option<f32> {
        self.skip();
        let start = self.i;
        let s = self.s;
        let mut i = self.i;
        if i < s.len() && matches!(s[i], b'+' | b'-') {
            i += 1;
        }
        let mut dot = false;
        let mut digits = false;
        while i < s.len() && (s[i].is_ascii_digit() || (s[i] == b'.' && !dot)) {
            dot |= s[i] == b'.';
            digits |= s[i].is_ascii_digit();
            i += 1;
        }
        if !digits {
            return None;
        }
        if i < s.len() && matches!(s[i], b'e' | b'E') {
            let mut k = i + 1;
            if k < s.len() && matches!(s[k], b'+' | b'-') {
                k += 1;
            }
            if k < s.len() && s[k].is_ascii_digit() {
                while k < s.len() && s[k].is_ascii_digit() {
                    k += 1;
                }
                i = k;
            }
        }
        self.i = i;
        std::str::from_utf8(&s[start..i]).ok()?.parse().ok()
    }

    /// An arc's flag: one `0` or `1`, which needs nothing after it.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        c.is_ascii_alphabetic().then(|| {
            self.i += 1;
            c
        })
    }

    fn done(&mut self) -> bool {
        self.skip();
        self.i >= self.s.len()
    }
}

/// The tight bounds of a path's outline.
fn path_bounds(d: &str) -> Option<Bounds> {
    let mut r = Reader::new(d);
    let mut out = None;
    let [mut x, mut y] = [0.0f32; 2];
    let [mut sx, mut sy] = [0.0f32; 2];
    // The last control point, for the smooth curves.
    let mut ctrl: Option<[f32; 2]> = None;
    let mut last = 0u8;
    let mut cmd = 0u8;
    loop {
        if let Some(c) = r.command() {
            cmd = c;
        } else if r.done() || cmd == 0 || cmd.eq_ignore_ascii_case(&b'z') {
            break;
        } else if cmd == b'M' {
            cmd = b'L';
        } else if cmd == b'm' {
            cmd = b'l';
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        let pt =
            |r: &mut Reader| -> Option<[f32; 2]> { Some([r.number()? + ox, r.number()? + oy]) };
        let before = r.i;
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let Some(p) = pt(&mut r) else { break };
                [x, y] = p;
                [sx, sy] = p;
                grow(&mut out, p);
                ctrl = None;
            }
            b'L' => {
                let Some(p) = pt(&mut r) else { break };
                [x, y] = p;
                grow(&mut out, p);
                ctrl = None;
            }
            b'H' => {
                let Some(n) = r.number() else { break };
                x = n + ox;
                grow(&mut out, [x, y]);
                ctrl = None;
            }
            b'V' => {
                let Some(n) = r.number() else { break };
                y = n + oy;
                grow(&mut out, [x, y]);
                ctrl = None;
            }
            b'C' | b'S' => {
                let c1 = if cmd.eq_ignore_ascii_case(&b'C') {
                    let Some(p) = pt(&mut r) else { break };
                    p
                } else {
                    match (ctrl, matches!(last.to_ascii_uppercase(), b'C' | b'S')) {
                        (Some([cx, cy]), true) => [2.0 * x - cx, 2.0 * y - cy],
                        _ => [x, y],
                    }
                };
                let (Some(c2), Some(p)) = (pt(&mut r), pt(&mut r)) else {
                    break;
                };
                cubic(&mut out, [x, y], c1, c2, p);
                ctrl = Some(c2);
                [x, y] = p;
            }
            b'Q' | b'T' => {
                let c = if cmd.eq_ignore_ascii_case(&b'Q') {
                    let Some(p) = pt(&mut r) else { break };
                    p
                } else {
                    match (ctrl, matches!(last.to_ascii_uppercase(), b'Q' | b'T')) {
                        (Some([cx, cy]), true) => [2.0 * x - cx, 2.0 * y - cy],
                        _ => [x, y],
                    }
                };
                let Some(p) = pt(&mut r) else { break };
                // A quadratic is a cubic with these controls.
                let c1 = [x + 2.0 / 3.0 * (c[0] - x), y + 2.0 / 3.0 * (c[1] - y)];
                let c2 = [
                    p[0] + 2.0 / 3.0 * (c[0] - p[0]),
                    p[1] + 2.0 / 3.0 * (c[1] - p[1]),
                ];
                cubic(&mut out, [x, y], c1, c2, p);
                ctrl = Some(c);
                [x, y] = p;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rot)) = (r.number(), r.number(), r.number()) else {
                    break;
                };
                let (Some(large), Some(sweep)) = (r.flag(), r.flag()) else {
                    break;
                };
                let Some(p) = pt(&mut r) else { break };
                arc(&mut out, [x, y], rx, ry, rot, large, sweep, p);
                [x, y] = p;
                ctrl = None;
            }
            b'Z' => {
                [x, y] = [sx, sy];
                ctrl = None;
            }
            _ => break,
        }
        last = cmd;
        // A command letter with no numbers after it, other than Z, ends
        // the path; so does a reader that did not move.
        if r.i == before && !cmd.eq_ignore_ascii_case(&b'Z') {
            break;
        }
    }
    out
}

/// Grows `out` by a cubic curve, at its ends and where it turns.
fn cubic(out: &mut Option<Bounds>, p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]) {
    grow(out, p0);
    grow(out, p3);
    let at = |t: f32, i: usize| {
        let u = 1.0 - t;
        u * u * u * p0[i] + 3.0 * u * u * t * p1[i] + 3.0 * u * t * t * p2[i] + t * t * t * p3[i]
    };
    for i in 0..2 {
        // The derivative's roots: a t^2 + b t + c = 0.
        let a = -p0[i] + 3.0 * p1[i] - 3.0 * p2[i] + p3[i];
        let b = 2.0 * (p0[i] - 2.0 * p1[i] + p2[i]);
        let c = p1[i] - p0[i];
        let mut roots = [f32::NAN; 2];
        if a.abs() < 1e-9 {
            if b.abs() > 1e-9 {
                roots[0] = -c / b;
            }
        } else {
            let disc = b * b - 4.0 * a * c;
            if disc >= 0.0 {
                let s = disc.sqrt();
                roots = [(-b + s) / (2.0 * a), (-b - s) / (2.0 * a)];
            }
        }
        for t in roots {
            if t > 0.0 && t < 1.0 {
                grow(out, [at(t, 0), at(t, 1)]);
            }
        }
    }
}

/// Grows `out` by an elliptical arc from `from` to `to` (SVG 2 appendix
/// B.2.4), at many points along it.
#[allow(clippy::too_many_arguments)]
fn arc(
    out: &mut Option<Bounds>,
    from: [f32; 2],
    rx: f32,
    ry: f32,
    rot: f32,
    large: bool,
    sweep: bool,
    to: [f32; 2],
) {
    grow(out, from);
    grow(out, to);
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 || from == to {
        return;
    }
    let (sin, cos) = rot.to_radians().sin_cos();
    let dx = (from[0] - to[0]) / 2.0;
    let dy = (from[1] - to[1]) / 2.0;
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut k = if den == 0.0 {
        0.0
    } else {
        (num / den).max(0.0).sqrt()
    };
    if large == sweep {
        k = -k;
    }
    let cx1 = k * rx * y1 / ry;
    let cy1 = -k * ry * x1 / rx;
    let cx = cos * cx1 - sin * cy1 + (from[0] + to[0]) / 2.0;
    let cy = sin * cx1 + cos * cy1 + (from[1] + to[1]) / 2.0;
    let angle = |ux: f32, uy: f32| uy.atan2(ux);
    let t1 = angle((x1 - cx1) / rx, (y1 - cy1) / ry);
    let t2 = angle((-x1 - cx1) / rx, (-y1 - cy1) / ry);
    let mut dt = t2 - t1;
    let tau = std::f32::consts::TAU;
    if sweep && dt < 0.0 {
        dt += tau;
    } else if !sweep && dt > 0.0 {
        dt -= tau;
    }
    const STEPS: u32 = 64;
    for i in 1..STEPS {
        let t = t1 + dt * i as f32 / STEPS as f32;
        let (s, c) = t.sin_cos();
        let px = cos * rx * c - sin * ry * s + cx;
        let py = sin * rx * c + cos * ry * s + cy;
        grow(out, [px, py]);
    }
}

/// An svg `transform` attribute's matrix.
fn transform(s: &str) -> Matrix {
    let mut m = IDENTITY;
    let mut rest = s;
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        let args = numbers(&rest[open + 1..open + close]);
        rest = &rest[open + close + 1..];
        let arg = |i: usize, or: f32| args.get(i).copied().unwrap_or(or);
        let f = match name {
            "matrix" if args.len() == 6 => [args[0], args[1], args[2], args[3], args[4], args[5]],
            "translate" => [1.0, 0.0, 0.0, 1.0, arg(0, 0.0), arg(1, 0.0)],
            "scale" => {
                let sx = arg(0, 1.0);
                [sx, 0.0, 0.0, arg(1, sx), 0.0, 0.0]
            }
            "rotate" => {
                let (s, c) = arg(0, 0.0).to_radians().sin_cos();
                let (x, y) = (arg(1, 0.0), arg(2, 0.0));
                let r = [c, s, -s, c, 0.0, 0.0];
                multiply(
                    [1.0, 0.0, 0.0, 1.0, x, y],
                    multiply(r, [1.0, 0.0, 0.0, 1.0, -x, -y]),
                )
            }
            "skewX" => [1.0, 0.0, arg(0, 0.0).to_radians().tan(), 1.0, 0.0, 0.0],
            "skewY" => [1.0, arg(0, 0.0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            _ => IDENTITY,
        };
        m = multiply(m, f);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_bounded_tightly() {
        assert_eq!(
            path_bounds("M10 10h20v5H10z"),
            Some([10.0, 10.0, 30.0, 15.0])
        );
        // A curve that bulges to y = 7.5 between its ends.
        let b = path_bounds("M0 0C0 10 10 10 10 0").unwrap();
        assert!((b[3] - 7.5).abs() < 0.01, "{b:?}");
        // Numbers that run together, and an arc with packed flags.
        assert_eq!(path_bounds("m1.5.5.5.5"), Some([1.5, 0.5, 2.0, 1.0]));
        let b = path_bounds("M0 10a10 10 0 1020 0").unwrap();
        assert!((b[3] - 20.0).abs() < 0.1, "{b:?}");
    }

    #[test]
    fn transforms_read_like_svg() {
        let m = transform("translate(10,20) scale(2)");
        assert_eq!(apply(m, [1.0, 1.0]), [12.0, 22.0]);
        let r = transform("rotate(90 5 5)");
        let p = apply(r, [10.0, 5.0]);
        assert!(
            (p[0] - 5.0).abs() < 1e-4 && (p[1] - 10.0).abs() < 1e-4,
            "{p:?}"
        );
    }
}
