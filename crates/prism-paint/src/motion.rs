// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Transforms and animations of one box: the matrices of `transform`,
//! and what `opacity` and `transform` are at any moment of the box's
//! animations. The compositor (prism-gpu) asks [`Motion::at`] each frame,
//! so animations run without styling, laying out or painting again.

use prism_css::{Animation, Func, Value, kw};

/// A 2D matrix `[a, b, c, d, e, f]`: x' = a x + c y + e and
/// y' = b x + d y + f.
pub type Matrix = [f32; 6];

pub const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `m` after `n`: the matrix that does `n` first, then `m`.
pub fn multiply(m: Matrix, n: Matrix) -> Matrix {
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

/// Where `m` takes the point (x, y).
pub fn apply(m: Matrix, x: f32, y: f32) -> [f32; 2] {
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}

/// The smallest rectangle (x, y, width, height) around `rect` moved by
/// `m`.
pub fn bounds(m: Matrix, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
    let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)].map(|(x, y)| apply(m, x, y));
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for p in corners {
        for i in 0..2 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    [lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]]
}

/// One transform function with its lengths in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Translate(f32, f32),
    Scale(f32, f32),
    Rotate(f32),
    Skew(f32, f32),
    Matrix(Matrix),
}

impl Op {
    fn matrix(self) -> Matrix {
        match self {
            Op::Translate(x, y) => [1.0, 0.0, 0.0, 1.0, x, y],
            Op::Scale(x, y) => [x, 0.0, 0.0, y, 0.0, 0.0],
            Op::Rotate(deg) => {
                let (s, c) = deg.to_radians().sin_cos();
                [c, s, -s, c, 0.0, 0.0]
            }
            Op::Skew(x, y) => [
                1.0,
                y.to_radians().tan(),
                x.to_radians().tan(),
                1.0,
                0.0,
                0.0,
            ],
            Op::Matrix(m) => m,
        }
    }

    /// The function of the same kind that changes nothing.
    fn none(self) -> Op {
        match self {
            Op::Translate(..) => Op::Translate(0.0, 0.0),
            Op::Scale(..) => Op::Scale(1.0, 1.0),
            Op::Rotate(_) => Op::Rotate(0.0),
            Op::Skew(..) => Op::Skew(0.0, 0.0),
            Op::Matrix(_) => Op::Matrix(IDENTITY),
        }
    }

    /// Part way (`p`) from `self` to `to`, if they are of one kind.
    fn toward(self, to: Op, p: f32) -> Option<Op> {
        let mix = |a: f32, b: f32| a + (b - a) * p;
        Some(match (self, to) {
            (Op::Translate(a, b), Op::Translate(c, d)) => Op::Translate(mix(a, c), mix(b, d)),
            (Op::Scale(a, b), Op::Scale(c, d)) => Op::Scale(mix(a, c), mix(b, d)),
            (Op::Rotate(a), Op::Rotate(b)) => Op::Rotate(mix(a, b)),
            (Op::Skew(a, b), Op::Skew(c, d)) => Op::Skew(mix(a, c), mix(b, d)),
            (Op::Matrix(a), Op::Matrix(b)) => Op::Matrix(between(a, b, p)),
            _ => return None,
        })
    }
}

/// A computed `transform` with percentages taken of a box `size`.
fn ops(funcs: &[Func], size: [f32; 2]) -> Vec<Op> {
    let px = |v: &Value, whole: f32| match v {
        Value::Px(n) => *n,
        Value::Percent(p) => p * whole / 100.0,
        Value::PxPercent(n, p) => n + p * whole / 100.0,
        _ => 0.0,
    };
    funcs
        .iter()
        .map(|f| match f {
            Func::Translate(x, y) => Op::Translate(px(x, size[0]), px(y, size[1])),
            Func::Scale(x, y) => Op::Scale(*x, *y),
            Func::Rotate(a) => Op::Rotate(*a),
            Func::Skew(x, y) => Op::Skew(*x, *y),
            Func::Matrix(m) => Op::Matrix(*m),
        })
        .collect()
}

fn product(ops: &[Op]) -> Matrix {
    ops.iter().fold(IDENTITY, |m, op| multiply(m, op.matrix()))
}

/// Part way from one list of functions to another: function by function
/// when they are of the same kinds (`none` counting as functions that
/// change nothing), or else between their matrices.
fn interpolate(from: &[Op], to: &[Op], p: f32) -> Vec<Op> {
    let from: Vec<Op> = match from.is_empty() {
        true => to.iter().map(|o| o.none()).collect(),
        false => from.to_vec(),
    };
    let to: Vec<Op> = match to.is_empty() {
        true => from.iter().map(|o| o.none()).collect(),
        false => to.to_vec(),
    };
    if from.len() == to.len()
        && let Some(ops) = from
            .iter()
            .zip(&to)
            .map(|(a, b)| a.toward(*b, p))
            .collect::<Option<Vec<Op>>>()
    {
        return ops;
    }
    vec![Op::Matrix(between(product(&from), product(&to), p))]
}

/// Part way between two matrices, as moves, turns, stretches and slants
/// taken apart and mixed: a matrix is a move after a turn after a slant
/// after a stretch.
fn between(a: Matrix, b: Matrix, p: f32) -> Matrix {
    let parts = |m: Matrix| {
        let [a, b, c, d, e, f] = m;
        let sx = a.hypot(b);
        let turn = match sx {
            0.0 => 0.0,
            _ => b.atan2(a),
        };
        let (sin, cos) = turn.sin_cos();
        let shear = cos * c + sin * d;
        let sy = -sin * c + cos * d;
        let slant = match sy {
            0.0 => 0.0,
            _ => shear / sy,
        };
        [e, f, turn, sx, sy, slant]
    };
    let (from, mut to) = (parts(a), parts(b));
    // Turn the short way round.
    let pi = std::f32::consts::PI;
    if to[2] - from[2] > pi {
        to[2] -= 2.0 * pi;
    } else if from[2] - to[2] > pi {
        to[2] += 2.0 * pi;
    }
    let [e, f, turn, sx, sy, slant] = std::array::from_fn(|i| from[i] + (to[i] - from[i]) * p);
    let (sin, cos) = turn.sin_cos();
    let rotate = [cos, sin, -sin, cos, e, f];
    multiply(rotate, [sx, 0.0, slant * sy, sy, 0.0, 0.0])
}

/// The matrix of a computed `transform` on a box at `rect` (x, y, width,
/// height on the page) whose origin is at `origin` on the page.
pub fn transform_matrix(funcs: &[Func], rect: [f32; 4], origin: [f32; 2]) -> Matrix {
    around(product(&ops(funcs, [rect[2], rect[3]])), origin)
}

/// `m` done around `origin` instead of around the page's corner.
fn around(m: Matrix, [x, y]: [f32; 2]) -> Matrix {
    let there = [1.0, 0.0, 0.0, 1.0, x, y];
    let back = [1.0, 0.0, 0.0, 1.0, -x, -y];
    multiply(there, multiply(m, back))
}

/// One box's animations, with what they start from.
#[derive(Debug, Clone, PartialEq)]
pub struct Motion {
    /// The box's border box: x, y, width and height on the page.
    pub rect: [f32; 4],
    /// Where on the page the box turns and stretches around.
    pub origin: [f32; 2],
    /// Its `opacity` without animations.
    pub opacity: f32,
    /// Its `transform` without animations.
    pub transform: Vec<Func>,
    pub animations: Vec<Animation>,
}

impl Motion {
    /// The box's opacity and transform matrix `t` seconds after its
    /// animations started.
    pub fn at(&self, t: f32) -> (f32, Matrix) {
        let size = [self.rect[2], self.rect[3]];
        let base = ops(&self.transform, size);
        let mut opacity = self.opacity;
        let mut transform = base.clone();
        // Later animations win over earlier ones.
        for a in &self.animations {
            let Some(p) = progress(a, t) else {
                continue;
            };
            if let Some(o) = sample(a, p, self.opacity, |k| k.opacity, |a, b, p| a + (b - a) * p) {
                opacity = o.clamp(0.0, 1.0);
            }
            let funcs = |v: &Option<Value>| {
                v.as_ref().map(|v| match v {
                    Value::Transform(f) => ops(f, size),
                    _ => Vec::new(),
                })
            };
            if let Some(ops) = sample(
                a,
                p,
                base.clone(),
                |k| funcs(&k.transform),
                |a, b, p| interpolate(&a, &b, p),
            ) {
                transform = ops;
            }
        }
        (opacity, around(product(&transform), self.origin))
    }

    /// Whether anything can still change after `t` seconds.
    pub fn running(&self, t: f32) -> bool {
        self.animations
            .iter()
            .any(|a| !a.paused && a.duration > 0.0 && (a.iterations.is_infinite() || t < end(a)))
    }

    /// The area of the page `rect` can cover at some moment, moved as the
    /// box moves: around it at many moments of the animations.
    pub fn reach(&self, rect: [f32; 4]) -> [f32; 4] {
        // Two plays cover alternating directions; then one moment after
        // the end, for what the fill mode leaves.
        let horizon = self
            .animations
            .iter()
            .map(|a| a.delay.max(0.0) + (a.duration * a.iterations.min(2.0)))
            .fold(0.0, f32::max);
        const MOMENTS: u32 = 64;
        let mut out = bounds(self.at(0.0).1, rect);
        for i in 1..=MOMENTS + 1 {
            let t = horizon * i as f32 / MOMENTS as f32;
            out = union(out, bounds(self.at(t).1, rect));
        }
        out
    }
}

/// When an animation that plays a whole number of times ends, in seconds.
fn end(a: &Animation) -> f32 {
    a.delay + a.duration * a.iterations
}

pub(crate) fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x = a[0].min(b[0]);
    let y = a[1].min(b[1]);
    [
        x,
        y,
        (a[0] + a[2]).max(b[0] + b[2]) - x,
        (a[1] + a[3]).max(b[1] + b[3]) - y,
    ]
}

/// How far through its keyframes animation `a` is at `t` seconds, 0 to
/// 1, after its delay, repeats and direction; `None` while it has no
/// effect (before its delay, or after its end, unless it fills).
fn progress(a: &Animation, t: f32) -> Option<f32> {
    use kw::animation_direction::*;
    use kw::animation_fill_mode::*;
    // A paused animation holds where it starts.
    let local = if a.paused { 0.0 } else { t } - a.delay;
    let active = match a.duration {
        0.0 => 0.0,
        d => d * a.iterations,
    };
    let (overall, after) = if local < 0.0 {
        if !matches!(a.fill, BACKWARDS | BOTH) {
            return None;
        }
        (0.0, false)
    } else if local >= active {
        if !matches!(a.fill, FORWARDS | BOTH) {
            return None;
        }
        (a.iterations, true)
    } else {
        (local / a.duration, false)
    };
    let mut iteration = overall.floor();
    let mut p = overall - iteration;
    if after && p == 0.0 && a.iterations > 0.0 {
        p = 1.0;
        iteration -= 1.0;
    }
    let odd = iteration % 2.0 == 1.0;
    let backward = match a.direction {
        REVERSE => true,
        ALTERNATE => odd,
        ALTERNATE_REVERSE => !odd,
        _ => false,
    };
    Some(if backward { 1.0 - p } else { p })
}

/// One property of animation `a` at progress `p`: `get` reads it from a
/// keyframe, `mix` goes part way between two values, and `base` is its
/// value without the animation, for the ends that set none. `None` if no
/// keyframe sets it.
fn sample<T: Clone>(
    a: &Animation,
    p: f32,
    base: T,
    get: impl Fn(&prism_css::Keyframe) -> Option<T>,
    mix: impl Fn(T, T, f32) -> T,
) -> Option<T> {
    let mut frames: Vec<(f32, T, Option<prism_css::Easing>)> = a
        .keyframes
        .iter()
        .filter_map(|k| Some((k.at, get(k)?, k.easing)))
        .collect();
    if frames.is_empty() {
        return None;
    }
    frames.sort_by(|x, y| x.0.total_cmp(&y.0));
    if frames[0].0 > 0.0 {
        frames.insert(0, (0.0, base.clone(), None));
    }
    if frames[frames.len() - 1].0 < 1.0 {
        frames.push((1.0, base, None));
    }
    // The last keyframe at or before `p`, and the first after it.
    let i = frames.iter().rposition(|f| f.0 <= p).unwrap_or(0);
    let Some(j) = (i + 1..frames.len()).find(|&j| frames[j].0 > frames[i].0) else {
        return Some(frames[i].1.clone());
    };
    let (from, to) = (&frames[i], &frames[j]);
    let local = ((p - from.0) / (to.0 - from.0)).clamp(0.0, 1.0);
    let eased = from.2.unwrap_or(a.easing).at(local);
    Some(mix(from.1.clone(), to.1.clone(), eased))
}
