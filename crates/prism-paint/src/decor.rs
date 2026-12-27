// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Box shadows and gradient backgrounds, turned into display list items.
//!
//! The style stage says what was written (`linear-gradient(to right, red,
//! blue)`); here that meets the box's size: where the gradient's line
//! starts and ends, and where along it each color sits.

use crate::color::{Rgba, rgba};
use crate::list::{Border, ItemKind, Rounded, Shadow};
use prism_css::{ComputedStyle, Extent, Gradient, Shape, Value, kw};
use std::sync::Arc;

/// A gradient fitted to one box, ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Blend {
    /// Along a line, out from a middle or around a middle.
    pub kind: BlendKind,
    /// The stops repeat past both ends.
    pub repeating: bool,
    /// For a line: where it starts and ends, on the page. Out from a
    /// middle: the middle, on the page, and the ellipse's radii across
    /// and down. Around a middle: the middle, then the angle it starts
    /// at (degrees clockwise from up) and the part of a turn the stops
    /// cover.
    pub from: [f32; 2],
    pub to: [f32; 2],
    /// Colors and where they sit, from 0 (`from`) to 1 (`to`), in order.
    pub stops: Vec<(f32, Rgba)>,
    /// The corners of the box it fills.
    pub radii: [f32; 4],
}

/// The three kinds of gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlendKind {
    Linear,
    Radial,
    Conic,
}

/// The shadows inside a box (`inset`), as (rectangle, item): lines along
/// its edges, as wide as the shadow reaches in. Pages draw thin borders
/// with these. The blur of one is left out, and one that is all blur too.
pub fn inside(
    css: &ComputedStyle,
    rect: [f32; 4],
    border: [f32; 4],
    radii: [f32; 4],
) -> Vec<([f32; 4], ItemKind)> {
    let Value::List(list) = css.box_shadow() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let rect = [
        rect[0] + border[3],
        rect[1] + border[0],
        rect[2] - border[1] - border[3],
        rect[3] - border[0] - border[2],
    ];
    for v in list.iter().rev() {
        let Value::Shadow(s) = v else { continue };
        let [x, y, blur, spread] = s.lengths.each_ref().map(px);
        let color = rgba(&Value::Color(s.color));
        let [w, h] = [rect[2], rect[3]];
        let reach = [y + spread, spread - x, spread - y, x + spread];
        let widths = [
            reach[0].clamp(0.0, h.max(0.0)),
            reach[1].clamp(0.0, w.max(0.0)),
            reach[2].clamp(0.0, h.max(0.0)),
            reach[3].clamp(0.0, w.max(0.0)),
        ];
        let some = widths.iter().any(|&w| w > 0.0);
        if !s.inset || color[3] == 0 || !some || w <= 0.0 || h <= 0.0 || blur > 4.0 {
            continue;
        }
        let even = widths.iter().all(|&w| w == widths[0]);
        let round = radii.iter().any(|&r| r > 0.0);
        let kind = if even && round {
            ItemKind::Rounded(Box::new(Rounded {
                fill: [0; 4],
                radii: std::array::from_fn(|i| (radii[i] - border[i]).max(0.0)),
                border: widths[0],
                border_color: color,
            }))
        } else {
            ItemKind::Border(Box::new(Border {
                widths,
                colors: [color; 4],
                styles: [kw::border_top_style::SOLID; 4],
            }))
        };
        out.push((rect, kind));
    }
    out
}

/// Whether nothing but its color and border is drawn on a box itself.
pub fn is_flat(css: &ComputedStyle) -> bool {
    let none = |v: &Value| match v {
        Value::List(l) => l.iter().all(|v| matches!(v, Value::Keyword(_))),
        v => matches!(v, Value::Keyword(_)),
    };
    none(css.background_image()) && none(css.mask_image())
}

/// The outer shadows of a box whose border box is `rect`, bottom one
/// first, as (rectangle the item covers, item).
pub fn shadows(css: &ComputedStyle, rect: [f32; 4], radii: [f32; 4]) -> Vec<([f32; 4], ItemKind)> {
    let Value::List(list) = css.box_shadow() else {
        return Vec::new();
    };
    // The first shadow is drawn on top, so it comes last.
    let mut out = Vec::new();
    for v in list.iter().rev() {
        let Value::Shadow(s) = v else { continue };
        let [x, y, blur, spread] = s.lengths.each_ref().map(px);
        let color = rgba(&Value::Color(s.color));
        if s.inset || color[3] == 0 {
            continue;
        }
        let shape = [
            rect[0] + x - spread,
            rect[1] + y - spread,
            rect[2] + 2.0 * spread,
            rect[3] + 2.0 * spread,
        ];
        if shape[2] <= 0.0 || shape[3] <= 0.0 {
            continue;
        }
        // A blur fades over about twice its standard deviation each way.
        let reach = blur * 1.5;
        let covers = [
            shape[0] - reach,
            shape[1] - reach,
            shape[2] + 2.0 * reach,
            shape[3] + 2.0 * reach,
        ];
        let shadow_radii = radii.map(|r| if r > 0.0 { (r + spread).max(0.0) } else { 0.0 });
        out.push((
            covers,
            ItemKind::Shadow(Box::new(Shadow {
                color,
                shape,
                radii: shadow_radii,
                blur,
                hole: rect,
                hole_radii: radii,
            })),
        ));
    }
    out
}

/// A gradient layer of a box's `background-image`, filling `rect`.
pub fn gradient(g: &Gradient, rect: [f32; 4], radii: [f32; 4]) -> Option<ItemKind> {
    let [x, y, w, h] = rect;
    // The middle of a radial or conic gradient, on the page.
    let middle = match &g.at {
        Some([across, down]) => [x + along(across, w), y + along(down, h)],
        None => [x + w / 2.0, y + h / 2.0],
    };
    let (kind, from, to, length) = match &g.shape {
        Shape::Radial { circle, size } => {
            let r = ending(*circle, size, [middle[0] - x, middle[1] - y], w, h);
            (BlendKind::Radial, middle, r, r[0])
        }
        Shape::Conic(start) => (BlendKind::Conic, middle, [*start, 1.0], 360.0),
        shape => {
            let [dx, dy] = direction(shape, w, h);
            let length = (w * dx).abs() + (h * dy).abs();
            let half = [dx * length / 2.0, dy * length / 2.0];
            let middle = [x + w / 2.0, y + h / 2.0];
            let from = [middle[0] - half[0], middle[1] - half[1]];
            let to = [middle[0] + half[0], middle[1] + half[1]];
            (BlendKind::Linear, from, to, length)
        }
    };
    // Hints only move where the blend is halfway; PRISM blends evenly.
    let stops: Vec<_> = g.stops.iter().filter(|s| s.color.is_some()).collect();
    let places: Vec<Option<f32>> = stops
        .iter()
        .map(|s| match &s.at {
            Some(Value::Percent(p)) => Some(p / 100.0),
            Some(Value::Angle(deg, _)) => Some(deg / 360.0),
            Some(v @ (Value::Px(_) | Value::PxPercent(..))) if length > 0.0 => {
                Some(along(v, length) / length)
            }
            _ => None,
        })
        .collect();
    if places.is_empty() {
        return None;
    }
    let colors = stops
        .iter()
        .filter_map(|s| s.color)
        .map(|c| rgba(&Value::Color(c)));
    let mut stops: Vec<(f32, Rgba)> = fill_places(&places).into_iter().zip(colors).collect();
    if stops.len() == 1 {
        // One color fills the whole box.
        stops.push((stops[0].0 + 1.0, stops[0].1));
    }
    let (mut from, mut to) = (from, to);
    if g.repeating && kind == BlendKind::Linear {
        // Stretch the line to span only the stops, so it repeats them.
        let (a, b) = (stops[0].0, stops[stops.len() - 1].0);
        if b - a <= 1e-3 {
            return None;
        }
        let along = |t: f32| {
            [
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
            ]
        };
        (from, to) = (along(a), along(b));
        stops.iter_mut().for_each(|s| s.0 = (s.0 - a) / (b - a));
    } else if g.repeating {
        // Out from or around the middle, the stops repeat every last
        // stop's distance or turn.
        let b = stops[stops.len() - 1].0;
        if b <= 1e-3 {
            return None;
        }
        if kind == BlendKind::Radial {
            to = [to[0] * b, to[1] * b];
        } else {
            to[1] = b;
        }
        stops.iter_mut().for_each(|s| s.0 /= b);
    }
    Some(ItemKind::Gradient(Arc::new(Blend {
        kind,
        repeating: g.repeating,
        from,
        to,
        stops,
        radii,
    })))
}

/// A length or percentage of `whole`, in pixels.
fn along(v: &Value, whole: f32) -> f32 {
    match v {
        Value::Percent(p) => p / 100.0 * whole,
        Value::PxPercent(n, p) => n + p / 100.0 * whole,
        v => px(v),
    }
}

/// A radial gradient's radii across and down, for a middle at `[mx, my]`
/// inside a `w` by `h` box.
fn ending(circle: bool, size: &Extent, [mx, my]: [f32; 2], w: f32, h: f32) -> [f32; 2] {
    let (near, far) = (
        [mx.min(w - mx), my.min(h - my)],
        [mx.max(w - mx), my.max(h - my)],
    );
    let (near, far) = (near.map(f32::abs), far.map(f32::abs));
    let corner = |[a, b]: [f32; 2]| (a * a + b * b).sqrt();
    match size {
        Extent::Radius(r) => [px(r); 2],
        Extent::Radii(a, b) => [along(a, w), along(b, h)],
        // Sides: the circle's radius is the nearer (or farther) of the two.
        Extent::Reach(0) if circle => [near[0].min(near[1]); 2],
        Extent::Reach(1) if circle => [far[0].max(far[1]); 2],
        Extent::Reach(0) => near,
        Extent::Reach(1) => far,
        // Corners: a circle reaches the corner; an ellipse keeps the
        // sides' shape, grown by the square root of two.
        Extent::Reach(2) if circle => [corner(near); 2],
        Extent::Reach(_) if circle => [corner(far); 2],
        Extent::Reach(2) => near.map(|r| r * std::f32::consts::SQRT_2),
        Extent::Reach(_) => far.map(|r| r * std::f32::consts::SQRT_2),
    }
}

/// Which way a linear gradient runs, as a unit vector (down is +y).
fn direction(shape: &Shape, w: f32, h: f32) -> [f32; 2] {
    match *shape {
        // 0deg is up and angles turn clockwise.
        Shape::Linear(deg) => {
            let a = deg.to_radians();
            [a.sin(), -a.cos()]
        }
        // Toward a corner, the middle line joins the other two corners.
        Shape::Corner(x, y) => {
            let (dx, dy) = (f32::from(x) * h, f32::from(y) * w);
            let n = (dx * dx + dy * dy).sqrt().max(1e-6);
            [dx / n, dy / n]
        }
        _ => [0.0, 1.0],
    }
}

/// Where each stop sits, as CSS says: the first at 0 and the last at 1
/// if not given, ones in between spread evenly, and none before the one
/// in front of it.
fn fill_places(given: &[Option<f32>]) -> Vec<f32> {
    let n = given.len();
    let mut at: Vec<Option<f32>> = given.to_vec();
    if at[0].is_none() {
        at[0] = Some(0.0);
    }
    if at[n - 1].is_none() {
        at[n - 1] = Some(1.0);
    }
    // No stop sits before an earlier one.
    let mut most = f32::MIN;
    for a in at.iter_mut().flatten() {
        most = most.max(*a);
        *a = most;
    }
    let mut out = vec![0.0; n];
    let mut i = 0;
    while i < n {
        if let Some(a) = at[i] {
            out[i] = a;
            i += 1;
            continue;
        }
        // A run of stops with no place, between two that have one.
        let start = out[i - 1];
        let j = (i..n).find(|&j| at[j].is_some()).unwrap_or(n - 1);
        let end = at[j].unwrap_or(1.0);
        let steps = (j - i + 1) as f32;
        for (step, slot) in out[i..j].iter_mut().enumerate() {
            *slot = start + (end - start) * (step + 1) as f32 / steps;
        }
        i = j;
    }
    out
}

fn px(v: &Value) -> f32 {
    match v {
        Value::Px(n) => *n,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_without_places_spread_evenly() {
        assert_eq!(fill_places(&[None, None, None]), [0.0, 0.5, 1.0]);
        assert_eq!(fill_places(&[None, Some(0.8), None]), [0.0, 0.8, 1.0]);
        assert_eq!(
            fill_places(&[Some(0.5), None, None, Some(0.2)]),
            [0.5, 0.5, 0.5, 0.5]
        );
        assert_eq!(
            fill_places(&[None, None, None, None, Some(1.0)]),
            [0.0, 0.25, 0.5, 0.75, 1.0]
        );
    }

    #[test]
    fn radial_sizes_reach_the_sides_and_corners() {
        // A 100 by 40 box with the middle 20 in from the left, 10 down.
        let size = |reach| ending(false, &Extent::Reach(reach), [20.0, 10.0], 100.0, 40.0);
        assert_eq!(size(0), [20.0, 10.0]);
        assert_eq!(size(1), [80.0, 30.0]);
        let circle = |reach| ending(true, &Extent::Reach(reach), [20.0, 10.0], 100.0, 40.0)[0];
        assert_eq!(circle(0), 10.0);
        assert_eq!(circle(1), 80.0);
        assert!((circle(3) - (80f32 * 80.0 + 30.0 * 30.0).sqrt()).abs() < 1e-3);
        let pct = Extent::Radii(Value::Percent(50.0), Value::Px(5.0));
        assert_eq!(ending(false, &pct, [0.0, 0.0], 100.0, 40.0), [50.0, 5.0]);
    }

    #[test]
    fn corners_join_the_other_corners() {
        // On a square box, "to bottom right" runs at 45 degrees.
        let [dx, dy] = direction(&Shape::Corner(1, 1), 10.0, 10.0);
        assert!((dx - dy).abs() < 1e-6 && dx > 0.0);
    }
}
