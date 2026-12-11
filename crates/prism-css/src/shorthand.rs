// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shorthands like `margin` and `border`: splitting their values into
//! longhands, and joining longhand values back into one.

use crate::props::{Shorthand, Split};
use crate::values::{Input, Value};

/// Splits a shorthand's value into one value per longhand, in the order
/// of `sh.longhands`.
pub(crate) fn expand(sh: &Shorthand, input: &mut Input) -> Option<Vec<Value>> {
    let first = sh.longhands[0].info();
    let values = match sh.split {
        Split::Box4 | Split::Pair => {
            let most = if sh.split == Split::Box4 { 4 } else { 2 };
            let mut got = Vec::new();
            while got.len() < most
                && let Some(v) = first.ty.parse(input)
            {
                got.push(v);
            }
            let pick: &[usize] = match (most, got.len()) {
                (_, 0) => return None,
                (2, 1) => &[0, 0],
                (2, _) => &[0, 1],
                (_, 1) => &[0, 0, 0, 0],
                (_, 2) => &[0, 1, 0, 1],
                (_, 3) => &[0, 1, 2, 1],
                _ => &[0, 1, 2, 3],
            };
            pick.iter().map(|&i| got[i].clone()).collect()
        }
        Split::Side | Split::Border => {
            let side = side(sh, input)?;
            match sh.split {
                Split::Side => side.to_vec(),
                _ => side.iter().flat_map(|v| [v, v, v, v]).cloned().collect(),
            }
        }
    };
    input.at_end().then_some(values)
}

/// Reads a border side: a width, a style and a color, in any order, each
/// at most once. Parts left out go back to their initial values.
fn side(sh: &Shorthand, input: &mut Input) -> Option<[Value; 3]> {
    // For `border`, the longhands go widths, styles, colors; take one of each.
    let step = if sh.split == Split::Border { 4 } else { 1 };
    let parts = [sh.longhands[0], sh.longhands[step], sh.longhands[2 * step]];
    let mut got: [Option<Value>; 3] = Default::default();
    'read: while !input.at_end() {
        for (slot, prop) in got.iter_mut().zip(parts) {
            if slot.is_none()
                && let Some(v) = prop.info().ty.parse(input)
            {
                *slot = Some(v);
                continue 'read;
            }
        }
        return None;
    }
    if got.iter().all(Option::is_none) {
        return None;
    }
    Some(std::array::from_fn(|i| {
        got[i].take().unwrap_or_else(|| parts[i].initial().clone())
    }))
}

/// Joins longhand values (in the order of `sh.longhands`) into the
/// shorthand's value as CSS text, or `None` if one value cannot say it,
/// like `border` with different sides. `computed` says whether the
/// values are computed ones, which list every part of a border side.
pub(crate) fn serialize(sh: &Shorthand, values: &[&Value], computed: bool) -> Option<String> {
    let text = |i: usize| sh.longhands[i].info().ty.to_css(values[i]);
    let same = |a: usize, b: usize| values[a] == values[b];
    Some(match sh.split {
        Split::Box4 => {
            let count = match (same(3, 1), same(2, 0), same(1, 0)) {
                (true, true, true) => 1,
                (true, true, false) => 2,
                (true, false, _) => 3,
                _ => 4,
            };
            (0..count).map(text).collect::<Vec<_>>().join(" ")
        }
        Split::Pair if same(0, 1) => text(0),
        Split::Pair => format!("{} {}", text(0), text(1)),
        Split::Side => side_text(sh, values, 1, computed),
        Split::Border => {
            let sides_match = (0..12).all(|i| values[i] == values[i - i % 4]);
            if !sides_match {
                return None;
            }
            side_text(sh, values, 4, computed)
        }
    })
}

fn side_text(sh: &Shorthand, values: &[&Value], step: usize, computed: bool) -> String {
    let parts: Vec<String> = (0..3)
        .map(|i| i * step)
        .filter(|&i| computed || values[i] != sh.longhands[i].initial())
        .map(|i| sh.longhands[i].info().ty.to_css(values[i]))
        .collect();
    match parts.is_empty() {
        // Everything is initial: say the style, `none`.
        true => sh.longhands[step].info().ty.to_css(values[step]),
        false => parts.join(" "),
    }
}
