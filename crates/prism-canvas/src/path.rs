// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The path a canvas is drawing. Points are moved by the transform of the
//! moment they are given, as the standard says, so the path is in the
//! canvas's own measure.

use std::f32::consts::{PI, TAU};
use tiny_skia::{Path, PathBuilder, PathSegment, Point, Transform};

#[derive(Clone, Default)]
pub struct Shape {
    made: PathBuilder,
    /// Where it is, before the transform of its time.
    at: Option<[f32; 2]>,
    start: [f32; 2],
    /// The last part was closed: the next line starts where it did.
    closed: bool,
}

fn moved(to: Transform, x: f32, y: f32) -> [f32; 2] {
    let mut p = Point::from_xy(x, y);
    to.map_point(&mut p);
    [p.x, p.y]
}

impl Shape {
    pub fn path(&self) -> Option<Path> {
        self.made.clone().finish()
    }

    /// The point where it is, seen from inside `to`.
    fn here(&self, to: Transform) -> Option<[f32; 2]> {
        let [x, y] = self.at?;
        Some(moved(to.invert()?, x, y))
    }

    fn start(&mut self, p: [f32; 2]) {
        self.made.move_to(p[0], p[1]);
        (self.at, self.start, self.closed) = (Some(p), p, false);
    }

    /// Gets ready for a part that starts where the path is, or at `p`.
    fn ready(&mut self, p: [f32; 2]) {
        if self.at.is_none() {
            self.start(p);
        } else if self.closed {
            self.start(self.start);
        }
    }

    pub fn move_to(&mut self, to: Transform, x: f32, y: f32) {
        let p = moved(to, x, y);
        if super::finite(&p) {
            self.start(p);
        }
    }

    pub fn line_to(&mut self, to: Transform, x: f32, y: f32) {
        let p = moved(to, x, y);
        if super::finite(&p) {
            self.ready(p);
            self.made.line_to(p[0], p[1]);
            self.at = Some(p);
        }
    }

    pub fn quad_to(&mut self, to: Transform, [cx, cy, x, y]: [f32; 4]) {
        let (c, p) = (moved(to, cx, cy), moved(to, x, y));
        if super::finite(&c) && super::finite(&p) {
            self.ready(c);
            self.made.quad_to(c[0], c[1], p[0], p[1]);
            self.at = Some(p);
        }
    }

    pub fn cubic_to(&mut self, to: Transform, [ax, ay, bx, by, x, y]: [f32; 6]) {
        let [a, b, p] = [moved(to, ax, ay), moved(to, bx, by), moved(to, x, y)];
        if [a, b, p].iter().all(|p| super::finite(p)) {
            self.ready(a);
            self.made.cubic_to(a[0], a[1], b[0], b[1], p[0], p[1]);
            self.at = Some(p);
        }
    }

    pub fn close(&mut self) {
        if self.at.is_some() && !self.closed {
            self.made.close();
            (self.at, self.closed) = (Some(self.start), true);
        }
    }

    /// A part of an ellipse around (x, y), turned by `turn`, from one angle
    /// to another.
    pub fn ellipse(
        &mut self,
        to: Transform,
        [x, y, rx, ry]: [f32; 4],
        [turn, from, until]: [f32; 3],
        back: bool,
    ) {
        if !super::finite(&[x, y, rx, ry, turn, from, until]) || rx < 0.0 || ry < 0.0 {
            return;
        }
        let mut sweep = until - from;
        if back {
            sweep = match sweep <= -TAU {
                true => -TAU,
                false => sweep.rem_euclid(TAU) - TAU,
            };
            if sweep == -TAU && until == from {
                sweep = 0.0;
            }
        } else {
            sweep = match sweep >= TAU {
                true => TAU,
                false => sweep.rem_euclid(TAU),
            };
        }
        let to = to.pre_translate(x, y).pre_rotate(turn.to_degrees());
        let point = |a: f32| [rx * a.cos(), ry * a.sin()];
        let [sx, sy] = point(from);
        match self.at {
            Some(_) => self.line_to(to, sx, sy),
            None => self.move_to(to, sx, sy),
        }
        let parts = (sweep.abs() / (PI / 2.0)).ceil().max(1.0);
        let step = sweep / parts;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        for i in 0..parts as u32 {
            let (a, b) = (from + step * i as f32, from + step * (i + 1) as f32);
            let ([ax, ay], [bx, by]) = (point(a), point(b));
            self.cubic_to(
                to,
                [
                    ax - k * rx * a.sin(),
                    ay + k * ry * a.cos(),
                    bx + k * rx * b.sin(),
                    by - k * ry * b.cos(),
                    bx,
                    by,
                ],
            );
        }
    }

    /// A round corner between the line to (x1, y1) and the one to (x2, y2).
    pub fn arc_to(&mut self, to: Transform, [x1, y1, x2, y2, r]: [f32; 5]) {
        let Some([x0, y0]) = self.here(to) else {
            self.move_to(to, x1, y1);
            return;
        };
        let (a, b) = ([x0 - x1, y0 - y1], [x2 - x1, y2 - y1]);
        let (la, lb) = (a[0].hypot(a[1]), b[0].hypot(b[1]));
        let cross = a[0] * b[1] - a[1] * b[0];
        if la == 0.0 || lb == 0.0 || r <= 0.0 || cross.abs() < 1e-6 * la * lb {
            self.line_to(to, x1, y1);
            return;
        }
        let cos = ((a[0] * b[0] + a[1] * b[1]) / (la * lb)).clamp(-1.0, 1.0);
        let far = r / (cos.acos() / 2.0).tan();
        let p = [x1 + a[0] / la * far, y1 + a[1] / la * far];
        let q = [x1 + b[0] / lb * far, y1 + b[1] / lb * far];
        // The middle is straight in from where it touches the first line.
        let side = -cross.signum();
        let mid = [p[0] + side * a[1] / la * r, p[1] - side * a[0] / la * r];
        let angle = |p: [f32; 2]| (p[1] - mid[1]).atan2(p[0] - mid[0]);
        self.line_to(to, p[0], p[1]);
        let turn = [0.0, angle(p), angle(q)];
        self.ellipse(to, [mid[0], mid[1], r, r], turn, cross > 0.0);
    }

    pub fn rect(&mut self, to: Transform, [x, y, w, h]: [f32; 4]) {
        if !super::finite(&[x, y, w, h]) {
            return;
        }
        self.move_to(to, x, y);
        self.line_to(to, x + w, y);
        self.line_to(to, x + w, y + h);
        self.line_to(to, x, y + h);
        self.close();
    }

    /// A box with round corners: `radii` are those at the top left, top
    /// right, bottom right and bottom left, across and down.
    pub fn round_rect(&mut self, to: Transform, [x, y, w, h]: [f32; 4], mut radii: [f32; 8]) {
        if !super::finite(&[x, y, w, h]) || !super::finite(&radii) {
            return;
        }
        let (dw, dh) = (w.signum(), h.signum());
        let (w, h) = (w.abs(), h.abs());
        let r = radii;
        let sides = [
            (w, r[0] + r[2]),
            (h, r[3] + r[5]),
            (w, r[4] + r[6]),
            (h, r[7] + r[1]),
        ];
        let fit = sides.iter().filter(|s| s.1 > s.0).map(|s| s.0 / s.1);
        let fit = fit.fold(1.0, f32::min);
        radii.iter_mut().for_each(|r| *r = (*r * fit).max(0.0));
        let [ax, ay, bx, by, cx, cy, dx, dy] = radii;
        const K: f32 = 0.552_284_8;
        let to = to.pre_translate(x, y).pre_scale(dw, dh);
        self.move_to(to, ax, 0.0);
        self.line_to(to, w - bx, 0.0);
        let k = 1.0 - K;
        self.cubic_to(to, [w - bx * k, 0.0, w, by * k, w, by]);
        self.line_to(to, w, h - cy);
        self.cubic_to(to, [w, h - cy * k, w - cx * k, h, w - cx, h]);
        self.line_to(to, dx, h);
        self.cubic_to(to, [dx * k, h, 0.0, h - dy * k, 0.0, h - dy]);
        self.line_to(to, 0.0, ay);
        self.cubic_to(to, [0.0, ay * k, ax * k, 0.0, ax, 0.0]);
        self.close();
        self.move_to(to, 0.0, 0.0);
    }

    /// A path as SVG writes it. What is wrong in it ends it.
    pub fn svg(&mut self, to: Transform, text: &str) {
        use kurbo::PathEl::*;
        let Ok(path) = kurbo::BezPath::from_svg(text) else {
            return;
        };
        let f = |p: kurbo::Point| [p.x as f32, p.y as f32];
        for part in path {
            match part {
                MoveTo(p) => self.move_to(to, f(p)[0], f(p)[1]),
                LineTo(p) => self.line_to(to, f(p)[0], f(p)[1]),
                QuadTo(c, p) => self.quad_to(to, [f(c)[0], f(c)[1], f(p)[0], f(p)[1]]),
                CurveTo(a, b, p) => {
                    let [a, b, p] = [f(a), f(b), f(p)];
                    self.cubic_to(to, [a[0], a[1], b[0], b[1], p[0], p[1]]);
                }
                ClosePath => self.close(),
            }
        }
    }
}

/// Whether a point is inside a path: counts the edges to its right.
pub fn holds(path: &Path, x: f32, y: f32, even_odd: bool) -> bool {
    let (mut turns, mut start, mut at) = (0i32, Point::zero(), Point::zero());
    let mut edge = |a: Point, b: Point| {
        if (a.y <= y) == (b.y <= y) {
            return;
        }
        if a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x) > x {
            turns += if b.y > a.y { 1 } else { -1 };
        }
    };
    const STEPS: u32 = 24;
    for part in path.segments() {
        match part {
            PathSegment::MoveTo(p) => {
                edge(at, start);
                (start, at) = (p, p);
            }
            PathSegment::LineTo(p) => {
                edge(at, p);
                at = p;
            }
            PathSegment::QuadTo(c, p) => {
                let from = at;
                for i in 1..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    let mix = |a: f32, b: f32, c: f32| u * u * a + 2.0 * u * t * b + t * t * c;
                    let q = Point::from_xy(mix(from.x, c.x, p.x), mix(from.y, c.y, p.y));
                    edge(at, q);
                    at = q;
                }
            }
            PathSegment::CubicTo(c, d, p) => {
                let from = at;
                for i in 1..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let u = 1.0 - t;
                    let mix = |a: f32, b: f32, c: f32, d: f32| {
                        u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                    };
                    let q = Point::from_xy(mix(from.x, c.x, d.x, p.x), mix(from.y, c.y, d.y, p.y));
                    edge(at, q);
                    at = q;
                }
            }
            PathSegment::Close => {
                edge(at, start);
                at = start;
            }
        }
    }
    edge(at, start);
    if even_odd { turns % 2 != 0 } else { turns != 0 }
}
