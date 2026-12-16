// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shorthands like `margin` and `border`: splitting their values into
//! longhands, and joining longhand values back into one.

use crate::grid::{self, AutoFlow, Grid, Line};
use crate::props::{Shorthand, Split};
use crate::tokens::Tok;
use crate::values::{Input, Type, Unit, Value};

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
        Split::Side | Split::Any => any_order(sh.longhands, input)?,
        Split::Border => {
            // The longhands go widths, styles, colors; read one of each.
            let parts = [sh.longhands[0], sh.longhands[4], sh.longhands[8]];
            let side = any_order(&parts, input)?;
            side.iter().flat_map(|v| [v, v, v, v]).cloned().collect()
        }
        Split::Flex => flex(sh, input)?,
        Split::Font => font(sh, input)?,
        Split::Background => background(sh, input)?,
        Split::Animation => {
            let mut lists: Vec<Vec<Value>> = vec![Vec::new(); sh.longhands.len()];
            loop {
                let one = crate::anim::one_animation(sh.longhands, input)?;
                for (list, v) in lists.iter_mut().zip(one) {
                    list.push(v);
                }
                match input.peek() {
                    Some(Tok::Comma) => input.next(),
                    _ => break,
                };
            }
            lists.into_iter().map(|l| Value::List(l.into())).collect()
        }
        Split::Place => {
            let mut again = input.clone();
            let first = sh.longhands[0].info().ty.parse(input)?;
            let second = &sh.longhands[1].info().ty;
            let second = match input.at_end() {
                true => second.parse(&mut again)?,
                false => second.parse(input)?,
            };
            vec![first, second]
        }
        Split::Area => {
            let ty = &sh.longhands[0].info().ty;
            let mut got = vec![ty.parse(input)?];
            while got.len() < 4 && input.peek() == Some(&Tok::Delim('/')) {
                input.next();
                got.push(ty.parse(input)?);
            }
            // Longhands: row start, column start, row end, column end. A
            // missing one copies a lone name from its partner, or is auto.
            let col_start = got.get(1).cloned().unwrap_or_else(|| end_for(&got[0]));
            let row_end = got.get(2).cloned().unwrap_or_else(|| end_for(&got[0]));
            let col_end = got.get(3).cloned().unwrap_or_else(|| end_for(&col_start));
            vec![got[0].clone(), col_start, row_end, col_end]
        }
        Split::Template => grid::template(input)?.into(),
        Split::Grid => grid_values(sh, input)?,
        Split::Slash => {
            let ty = &sh.longhands[0].info().ty;
            let start = ty.parse(input)?;
            let end = match input.peek() {
                Some(Tok::Delim('/')) => {
                    input.next();
                    ty.parse(input)?
                }
                _ => end_for(&start),
            };
            vec![start, end]
        }
    };
    input.at_end().then_some(values)
}

/// Reads one value for each of `parts`, in any order, each at most once.
/// Parts left out go back to their initial values.
fn any_order(parts: &[crate::props::Prop], input: &mut Input) -> Option<Vec<Value>> {
    let mut got: Vec<Option<Value>> = vec![None; parts.len()];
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
    let initial = |i: usize| parts[i].initial().clone();
    Some(
        got.into_iter()
            .enumerate()
            .map(|(i, v)| v.unwrap_or_else(|| initial(i)))
            .collect(),
    )
}

/// Words of `background` and `mask` that PRISM reads and drops:
/// attachments, boxes and how mask layers combine.
const DROPPED_WORDS: [&str; 17] = [
    "scroll",
    "fixed",
    "local",
    "border-box",
    "padding-box",
    "content-box",
    "fill-box",
    "stroke-box",
    "view-box",
    "no-clip",
    "text",
    "add",
    "subtract",
    "intersect",
    "exclude",
    "alpha",
    "luminance",
];

/// Reads `background` or `mask`: layers separated by commas, each with
/// an image, a position (maybe `/` and a size) and a repeat in any order,
/// and for `background` a color in the last layer only. The longhands
/// go color (only for `background`), image, position, size, repeat.
fn background(sh: &Shorthand, input: &mut Input) -> Option<Vec<Value>> {
    let has_color = sh.longhands.len() == 5;
    let parts = &sh.longhands[sh.longhands.len() - 4..];
    let types: Vec<&Type> = parts.iter().map(|p| first(&p.info().ty)).collect();
    let initial: Vec<Value> = parts.iter().map(|p| first_value(p.initial())).collect();
    let mut color = None;
    let mut layers: Vec<[Option<Value>; 4]> = vec![Default::default()];
    while !input.at_end() {
        let layer = layers.last_mut()?;
        if let Tok::Comma = input.peek()? {
            // A color before a comma was not in the last layer.
            if color.is_some() {
                return None;
            }
            input.next();
            layers.push(Default::default());
            continue;
        }
        if layer[1].is_none()
            && let Some(at) = types[1].parse(input)
        {
            layer[1] = Some(at);
            if crate::layers::slash(input) {
                layer[2] = Some(types[2].parse(input)?);
            }
            continue;
        }
        let mut found = false;
        for i in [0, 3] {
            if layer[i].is_none()
                && let Some(v) = types[i].parse(input)
            {
                layer[i] = Some(v);
                found = true;
                break;
            }
        }
        if found || input.try_keyword(&DROPPED_WORDS).is_some() {
            continue;
        }
        let ty = &sh.longhands[0].info().ty;
        match ty.parse(input) {
            Some(c) if has_color && color.is_none() => color = Some(c),
            _ => return None,
        }
    }
    let mut out = Vec::new();
    if has_color {
        out.push(color.unwrap_or_else(|| sh.longhands[0].initial().clone()));
    }
    for i in 0..4 {
        let list = layers
            .iter()
            .map(|l| l[i].clone().unwrap_or_else(|| initial[i].clone()));
        out.push(Value::List(list.collect()));
    }
    Some(out)
}

/// The type a list type lists.
fn first(ty: &Type) -> &Type {
    match ty {
        Type::List(inner) => inner,
        other => other,
    }
}

/// The first value of a list.
fn first_value(v: &Value) -> Value {
    match v {
        Value::List(l) if !l.is_empty() => l[0].clone(),
        other => other.clone(),
    }
}

/// Reads `flex`: `none`, or a grow factor and maybe a shrink factor, and
/// a basis, the factors and the basis in either order.
fn flex(sh: &Shorthand, input: &mut Input) -> Option<Vec<Value>> {
    let [grow_prop, _, basis_prop] = sh.longhands else {
        return None;
    };
    let basis_ty = &basis_prop.info().ty;
    if input.try_keyword(&["none"]).is_some() {
        let auto = Value::Keyword(crate::props::kw::flex_basis::AUTO);
        return Some(vec![Value::Number(0.0), Value::Number(0.0), auto]);
    }
    let factors = |input: &mut Input| {
        let grow = grow_prop.info().ty.parse(input)?;
        Some((grow, grow_prop.info().ty.parse(input)))
    };
    let mut nums = factors(input);
    let basis = basis_ty.parse(input);
    if nums.is_none() && basis.is_some() {
        nums = factors(input);
    }
    let basis = match (basis, &nums) {
        (Some(b), _) => b,
        (None, Some(_)) => Value::Length(0.0, Unit::Percent),
        (None, None) => return None,
    };
    let (grow, shrink) = nums.unwrap_or((Value::Number(1.0), None));
    Some(vec![grow, shrink.unwrap_or(Value::Number(1.0)), basis])
}

/// Reads `font`: a style and a weight in either order (`normal` can stand
/// for either), a size, maybe `/` and a line height, and the family.
/// What it leaves out goes back to its initial value.
fn font(sh: &Shorthand, input: &mut Input) -> Option<Vec<Value>> {
    let [style, weight, size, line_height, family] = sh.longhands else {
        return None;
    };
    let mut values: Vec<Value> = sh.longhands.iter().map(|p| p.initial().clone()).collect();
    let mut set = [false; 2];
    for _ in 0..2 {
        if input.try_keyword(&["normal"]).is_some() {
            continue;
        }
        let read = [style, weight].iter().enumerate().find_map(|(i, prop)| {
            let v = (!set[i]).then(|| prop.info().ty.parse(input)).flatten()?;
            Some((i, v))
        });
        let Some((i, v)) = read else { break };
        set[i] = true;
        values[i] = v;
    }
    values[2] = size.info().ty.parse(input)?;
    if let Some(Tok::Delim('/')) = input.peek() {
        input.next();
        values[3] = line_height.info().ty.parse(input)?;
    }
    values[4] = family.info().ty.parse(input)?;
    Some(values)
}

/// The `grid` shorthand's values: template rows, template columns,
/// areas, auto rows, auto columns and the auto flow.
fn grid_values(sh: &Shorthand, input: &mut Input) -> Option<Vec<Value>> {
    let initial = |i: usize| sh.longhands[i].initial().clone();
    if let Some([rows, cols, areas]) = input.attempt(grid::template) {
        return Some(vec![rows, cols, areas, initial(3), initial(4), initial(5)]);
    }
    let flow = |column: bool, dense: bool| {
        let text = match (column, dense) {
            (true, true) => "column dense",
            (true, false) => "column",
            (false, true) => "dense",
            (false, false) => "row",
        };
        let toks = crate::tokens::tokenize(text);
        sh.longhands[5].info().ty.parse(&mut Input::new(&toks))
    };
    let none = Value::Keyword(0);
    Some(match grid::auto_flow(input)? {
        AutoFlow::Columns(rows, cols, dense) => vec![
            rows,
            none.clone(),
            none,
            initial(3),
            cols.unwrap_or_else(|| initial(4)),
            flow(true, dense)?,
        ],
        AutoFlow::Rows(rows, cols, dense) => vec![
            none.clone(),
            cols,
            none,
            rows.unwrap_or_else(|| initial(3)),
            initial(4),
            flow(false, dense)?,
        ],
    })
}

/// The end a `grid-row` without a `/` gets: the same name if the start is
/// only a name, or else `auto`.
fn end_for(start: &Value) -> Value {
    match start {
        Value::Grid(g)
            if matches!(
                &**g,
                Grid::Line(Line {
                    span: false,
                    number: 0,
                    name: Some(_)
                })
            ) =>
        {
            start.clone()
        }
        _ => Value::Keyword(0),
    }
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
        Split::Any => {
            let parts: Vec<String> = (0..values.len())
                .filter(|&i| values[i] != sh.longhands[i].initial())
                .map(text)
                .collect();
            match parts.is_empty() {
                true => text(0),
                false => parts.join(" "),
            }
        }
        Split::Flex => (0..3).map(text).collect::<Vec<_>>().join(" "),
        Split::Font => {
            let mut parts: Vec<String> = (0..2)
                .filter(|&i| values[i] != sh.longhands[i].initial())
                .map(text)
                .collect();
            parts.push(match values[3] == sh.longhands[3].initial() {
                true => text(2),
                false => format!("{}/{}", text(2), text(3)),
            });
            parts.push(text(4));
            parts.join(" ")
        }
        // `mask` is not written back yet.
        Split::Background if sh.longhands.len() == 4 => return None,
        Split::Background => text(0),
        Split::Animation => animation_text(sh, values, computed)?,
        Split::Place if same_text(sh, values) => text(0),
        Split::Place => format!("{} {}", text(0), text(1)),
        Split::Area => (0..4).map(text).collect::<Vec<_>>().join(" / "),
        Split::Template if values[2] == sh.longhands[2].initial() => {
            match values[0] == sh.longhands[0].initial() && values[1] == values[0] {
                true => text(0),
                false => format!("{} / {}", text(0), text(1)),
            }
        }
        Split::Template | Split::Grid => return None,
        Split::Slash if *values[1] == end_for(values[0]) => text(0),
        Split::Slash => format!("{} / {}", text(0), text(1)),
        Split::Border => {
            let sides_match = (0..12).all(|i| values[i] == values[i - i % 4]);
            if !sides_match {
                return None;
            }
            side_text(sh, values, 4, computed)
        }
    })
}

/// `animation` from its longhands' lists, which must be as long as each
/// other: for each animation the duration, easing, delay, count,
/// direction, fill mode, play state and name. Specified values leave out
/// parts that are initial, but keep the duration when the delay is set.
fn animation_text(sh: &Shorthand, values: &[&Value], computed: bool) -> Option<String> {
    let lists: Vec<&[Value]> = values
        .iter()
        .map(|v| match v {
            Value::List(l) => Some(&l[..]),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let n = lists[0].len();
    if lists.iter().any(|l| l.len() != n) {
        return None;
    }
    // The longhands' places, in the order the text gives them.
    const ORDER: [usize; 8] = [1, 2, 3, 4, 5, 6, 7, 0];
    let animations: Vec<String> = (0..n)
        .map(|i| {
            let initial = |p: usize| match sh.longhands[p].initial() {
                Value::List(l) => lists[p][i] == l[0],
                _ => false,
            };
            let parts: Vec<String> = ORDER
                .iter()
                .filter(|&&p| computed || !initial(p) || (p == 1 && !initial(3)))
                .map(|&p| match sh.longhands[p].info().ty {
                    crate::values::Type::List(inner) => inner.to_css(&lists[p][i]),
                    ref t => t.to_css(&lists[p][i]),
                })
                .collect();
            match parts.is_empty() {
                true => "none".to_owned(),
                false => parts.join(" "),
            }
        })
        .collect();
    Some(animations.join(", "))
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

/// Whether the two values of a `place-` shorthand read the same.
fn same_text(sh: &Shorthand, values: &[&Value]) -> bool {
    let text = |i: usize| sh.longhands[i].info().ty.to_css(values[i]);
    text(0) == text(1)
}
