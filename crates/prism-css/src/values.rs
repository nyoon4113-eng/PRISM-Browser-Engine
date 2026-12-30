// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! CSS values: reading them from tokens, working out their computed
//! values, and writing them back as CSS text.
//!
//! One [`Value`] type holds both what a style sheet says (the *specified*
//! value, like `2em`) and what it works out to (the *computed* value, like
//! `32px`). Each property's row in the table names its [`Type`], and the
//! type decides which values are allowed and how they are computed.

use crate::anim::{self, Easing, Frames, Func};
use crate::color::Color;
use crate::decor::{self, Image, Shadow};
use crate::grid::{self, Grid};
use crate::layers;
use crate::style::ComputedStyle;
use crate::tokens::Tok;
use prism_core::Map;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Units a length can have. A percentage counts as a unit here too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit {
    Percent,
    Px,
    Cm,
    Mm,
    Q,
    In,
    Pt,
    Pc,
    Em,
    Rem,
    Ex,
    Ch,
    Vw,
    Vh,
    Vmin,
    Vmax,
    Cqw,
    Cqh,
    Cqi,
    Cqb,
    Cqmin,
    Cqmax,
    /// The element's own line height.
    Lh,
}

/// Every unit in the order of [`Unit`], with its name and how many pixels
/// one of it is. Units that depend on the page (em, vw...) have 0 here.
const UNITS: [(Unit, &str, f32); 23] = [
    (Unit::Percent, "%", 0.0),
    (Unit::Px, "px", 1.0),
    (Unit::Cm, "cm", 96.0 / 2.54),
    (Unit::Mm, "mm", 96.0 / 25.4),
    (Unit::Q, "q", 96.0 / 101.6),
    (Unit::In, "in", 96.0),
    (Unit::Pt, "pt", 96.0 / 72.0),
    (Unit::Pc, "pc", 16.0),
    (Unit::Em, "em", 0.0),
    (Unit::Rem, "rem", 0.0),
    (Unit::Ex, "ex", 0.0),
    (Unit::Ch, "ch", 0.0),
    (Unit::Vw, "vw", 0.0),
    (Unit::Vh, "vh", 0.0),
    (Unit::Vmin, "vmin", 0.0),
    (Unit::Vmax, "vmax", 0.0),
    (Unit::Cqw, "cqw", 0.0),
    (Unit::Cqh, "cqh", 0.0),
    (Unit::Cqi, "cqi", 0.0),
    (Unit::Cqb, "cqb", 0.0),
    (Unit::Cqmin, "cqmin", 0.0),
    (Unit::Cqmax, "cqmax", 0.0),
    (Unit::Lh, "lh", 0.0),
];

impl Unit {
    pub fn name(self) -> &'static str {
        UNITS[self as usize].1
    }

    fn from_name(name: &str) -> Option<Unit> {
        if let Some(row) = UNITS[1..].iter().find(|u| u.1.eq_ignore_ascii_case(name)) {
            return Some(row.0);
        }
        // The small, large and dynamic viewport units are the plain ones
        // in a window whose bars never come and go.
        let name = name.to_ascii_lowercase();
        let base = ["s", "l", "d"]
            .iter()
            .find_map(|p| name.strip_prefix(p)?.strip_prefix('v'))?;
        Some(match base {
            "w" | "i" => Unit::Vw,
            "h" | "b" => Unit::Vh,
            "min" => Unit::Vmin,
            "max" => Unit::Vmax,
            _ => return None,
        })
    }
}

/// `inherit`, `initial`, `unset` and `revert`: words every property
/// takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wide {
    Inherit,
    Initial,
    Unset,
    /// The value the browser's own sheet gives. The cascade puts that in
    /// place of an author's `revert`; elsewhere it acts as `unset`.
    Revert,
}

impl Wide {
    /// All four, in the order of [`Wide::WORDS`].
    pub const ALL: [Wide; 4] = [Wide::Inherit, Wide::Initial, Wide::Unset, Wide::Revert];
    /// How CSS writes each.
    pub const WORDS: [&str; 4] = ["inherit", "initial", "unset", "revert"];
}

/// A font family: one of the generic ones, or a name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Family {
    /// An index into [`GENERIC_FAMILIES`].
    Generic(u8),
    /// A family name.
    Named(Box<str>),
}

pub const GENERIC_FAMILIES: [&str; 7] = [
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
    "math",
];

/// A `calc()` sum: one amount per unit, plus plain numbers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sum {
    /// Amounts in the order of [`Unit`]; the last slot is plain numbers.
    pub amounts: [f32; 24],
    /// Which slots were written, one bit each.
    pub used: u32,
}

const NUMBER: usize = 23;

/// One CSS value, specified or computed.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A keyword: its place in the property type's list of words.
    Keyword(u8),
    /// A number with no unit, like a `line-height` of `1.5`.
    Number(f32),
    /// A length or percentage as written, like `2em` or `50%`.
    Length(f32, Unit),
    /// A `calc()` as written.
    Calc(Box<Sum>),
    /// A length worked out to pixels.
    Px(f32),
    /// A computed percentage, which layout resolves later.
    Percent(f32),
    /// A computed `calc()` that keeps both pixels and a percentage.
    PxPercent(f32, f32),
    /// A `min()`, `max()` or `clamp()` of lengths as written.
    Math(Arc<Math>),
    /// A computed `min()`, `max()` or `clamp()` that keeps a percentage:
    /// pixels plus a percentage, held between a least and a greatest
    /// number of pixels.
    Clamped(f32, f32, f32, f32),
    /// An angle and its unit, as a place in [`ANGLE_UNITS`]. Computed
    /// angles are in degrees.
    Angle(f32, u8),
    Color(Color),
    Families(Arc<[Family]>),
    /// A name the page made up, like a counter style's.
    Ident(Box<str>),
    /// A quoted string.
    Str(Box<str>),
    /// Two or more values, like the two lengths of `border-spacing`.
    List(Arc<[Value]>),
    /// Grid tracks or a grid line.
    Grid(Arc<Grid>),
    /// How progress eases, as `animation-timing-function` says.
    Easing(Easing),
    /// The functions of a `transform`.
    Transform(Arc<[Func]>),
    /// A computed `animation-name` that a `@keyframes` rule has.
    Frames(Frames),
    Wide(Wide),
    /// One shadow of `box-shadow`.
    Shadow(Box<Shadow>),
    /// One layer of `background-image`: a gradient or a `url()`.
    Image(Box<Image>),
    /// A declared value with `var()` in it, read once the element's
    /// custom properties are known. Never a computed value.
    #[doc(hidden)]
    Pending(Arc<crate::vars::Pending>),
    /// A `--name: value` declaration. Never a computed value.
    #[doc(hidden)]
    Custom(Arc<crate::vars::Custom>),
}

// Values never hold NaN (reading refuses numbers that are not finite), so
// equal values always compare equal.
impl Eq for Value {}

impl Hash for Value {
    fn hash<H: Hasher>(&self, h: &mut H) {
        std::mem::discriminant(self).hash(h);
        match self {
            Value::Keyword(k) => k.hash(h),
            Value::Number(n) | Value::Px(n) | Value::Percent(n) => n.to_bits().hash(h),
            Value::Length(n, unit) => (n.to_bits(), unit).hash(h),
            Value::Calc(sum) => sum.amounts.map(f32::to_bits).hash(h),
            Value::PxPercent(a, b) => (a.to_bits(), b.to_bits()).hash(h),
            Value::Math(m) => {
                m.kind.hash(h);
                m.args.iter().for_each(|a| a.hash(h));
            }
            Value::Clamped(a, b, c, d) => [a, b, c, d].map(|n| n.to_bits()).hash(h),
            Value::Angle(n, unit) => (n.to_bits(), unit).hash(h),
            Value::Color(c) => c.hash(h),
            Value::Families(f) => f.hash(h),
            Value::Ident(s) | Value::Str(s) => s.hash(h),
            Value::List(list) => list.hash(h),
            Value::Grid(g) => g.to_css().hash(h),
            Value::Easing(e) => e.hash(h),
            Value::Transform(f) => f.hash(h),
            Value::Frames(f) => f.hash(h),
            Value::Wide(w) => w.hash(h),
            Value::Shadow(s) => s.hash(h),
            Value::Image(i) => i.hash(h),
            Value::Pending(_) | Value::Custom(_) => {}
        }
    }
}

/// A length or percentage, for writing back the parts of other types.
pub(crate) const LENGTH: Type = Type::Length {
    min0: false,
    percent: true,
    words: &[],
};

/// The kinds of value a property can take: the last column of the table.
pub(crate) enum Type {
    /// One of a list of words.
    Keywords(&'static [&'static str]),
    /// `display`: one of a list of values, which can also be written as
    /// two or three words, like `inline flow-root` for `inline-block`.
    Display(&'static [&'static str]),
    /// A length, maybe a percentage, maybe some keywords like `auto`.
    Length {
        min0: bool,
        percent: bool,
        words: &'static [&'static str],
    },
    /// A border width: a length, `thin`, `medium` or `thick`.
    LineWidth,
    Color,
    FontFamily,
    FontSize,
    /// `normal`, `italic`, `oblique` or `oblique` with an angle.
    FontStyle,
    FontWeight,
    /// `normal`, or like `"wdth" 75, "opsz" 20`, kept as this text.
    FontAxes,
    LineHeight,
    /// An alignment word, maybe after `safe` or `unsafe`, which are kept
    /// as the [`SAFE`] and [`UNSAFE`] bits of the keyword's number.
    Align(&'static [&'static str]),
    /// The first word (`none`), or any of the others, each once. The
    /// keyword's number has one bit per word: bit 0 is the second word.
    Flags(&'static [&'static str]),
    /// A list marker: a word, a string, or a counter style's name.
    Counter(&'static [&'static str]),
    /// A whole number, or one of the words.
    Integer(&'static [&'static str]),
    Number {
        min0: bool,
        /// Takes percentages, as fractions: 50% is 0.5.
        percent: bool,
        /// Computed values are kept between 0 and 1.
        up_to_1: bool,
    },
    /// One or two lengths, for across and down.
    Spacing,
    /// `grid-template-columns` and `-rows`.
    Tracks,
    /// `grid-auto-columns` and `-rows`: track sizes only.
    AutoTracks,
    /// `grid-row-start` and friends.
    GridLine,
    /// `grid-template-areas`.
    Areas,
    /// Values of the inner type, separated by commas, like the
    /// `animation-*` properties take.
    List(&'static Type),
    /// A time, like `2s` or `150ms`, kept as seconds.
    Time {
        min0: bool,
    },
    /// An easing function, like `ease-in` or `steps(4)`.
    Easing,
    /// `none`, or functions like `rotate(45deg) scale(2)`.
    Transform,
    /// The `translate`, `rotate` and `scale` properties: `none` or one
    /// move, kept as a one-function transform.
    Translate,
    Rotate,
    Scale,
    /// Where a transform turns and stretches around: x and y, as words,
    /// lengths or percentages.
    Origin,
    /// `none` or the name of a `@keyframes` rule.
    Names,
    /// How many times an animation plays: a number or `infinite`.
    Count,
    /// `aspect-ratio`: `auto`, a width and height like `16 / 9`, or both.
    Ratio,
    /// `contain-intrinsic-size`: a width and maybe a height, each `none`,
    /// a length, or `auto` before either (kept as a list of the keyword
    /// and the size). Two sides that differ are kept as a list of both;
    /// see [`intrinsic_sides`].
    Intrinsic,
    /// One `box-shadow` shadow, or `none`.
    Shadow,
    /// One `background-image` layer, or `none`.
    Image,
    /// Where a background or mask picture sits: an x part and a y part
    /// (see `layers.rs`). `three` takes the three-piece forms, like
    /// `right 10px top`, which `background-position` takes and
    /// `mask-position` does not.
    Position {
        three: bool,
    },
    /// How big a background or mask picture is drawn: `cover`, `contain`
    /// or a width and a height.
    BgSize,
    /// Whether a background or mask picture repeats, across and down.
    Repeat,
    /// `clip-path`: `none` or a shape (see `shapes.rs`).
    Clip,
    /// `content`: `normal`, `none`, or a list of parts, each a string
    /// (quote marks become strings too) or an `attr()` as an identifier,
    /// read against the element when its box is made.
    Content,
}

/// In an [`Type::Align`] keyword, the bit for `safe`.
pub const SAFE: u8 = 64;
/// In an [`Type::Align`] keyword, the bit for `unsafe`.
pub const UNSAFE: u8 = 128;

/// Angle units, with how many degrees one of each is.
const ANGLE_UNITS: [(&str, f32); 4] = [
    ("deg", 1.0),
    ("grad", 0.9),
    ("rad", 180.0 / std::f32::consts::PI),
    ("turn", 360.0),
];

/// `font-size` keywords; the first eight are fixed sizes, in pixels below.
const FONT_SIZES: [&str; 10] = [
    "xx-small",
    "x-small",
    "small",
    "medium",
    "large",
    "x-large",
    "xx-large",
    "xxx-large",
    "larger",
    "smaller",
];
const FONT_SIZE_PX: [f32; 8] = [9.0, 10.0, 13.0, 16.0, 18.0, 24.0, 32.0, 48.0];

/// Border widths for `thin`, `medium` and `thick`.
const LINE_WIDTHS: [&str; 3] = ["thin", "medium", "thick"];
const LINE_WIDTH_PX: [f32; 3] = [1.0, 3.0, 5.0];

const FONT_WEIGHTS: [&str; 4] = ["normal", "bold", "bolder", "lighter"];

/// Axes of a font and where on each it is to be.
fn axes(input: &mut Input) -> Option<Value> {
    let mut all = String::new();
    loop {
        let Tok::Str(tag) = input.next()? else {
            return None;
        };
        let good = tag.len() == 4 && tag.bytes().all(|b| (b' '..=b'~').contains(&b) && b != b'"');
        let Some(Value::Number(n)) = number(input).filter(|_| good) else {
            return None;
        };
        all += &format!("\"{}\" {n}", &**tag);
        if input.at_end() {
            return Some(Value::Ident(all.into()));
        }
        let Tok::Comma = input.next()? else {
            return None;
        };
        all += ", ";
    }
}

impl Type {
    /// The keywords this type takes.
    pub fn words(&self) -> &'static [&'static str] {
        match self {
            Type::Keywords(words)
            | Type::Display(words)
            | Type::Length { words, .. }
            | Type::Align(words)
            | Type::Flags(words)
            | Type::Counter(words)
            | Type::Integer(words) => words,
            Type::LineWidth => &LINE_WIDTHS,
            Type::FontSize => &FONT_SIZES,
            Type::FontWeight => &FONT_WEIGHTS,
            Type::LineHeight | Type::FontAxes => &["normal"],
            Type::FontStyle => &["normal", "italic", "oblique"],
            Type::Tracks
            | Type::Areas
            | Type::Transform
            | Type::Translate
            | Type::Rotate
            | Type::Scale
            | Type::Names => &["none"],
            Type::GridLine => &["auto"],
            Type::Count => &["infinite"],
            Type::Ratio => &["auto"],
            Type::Intrinsic => &["none", "auto"],
            Type::Clip | Type::Shadow | Type::Image => &["none"],
            Type::Position { .. } | Type::BgSize | Type::Repeat => &[],
            Type::Content => &["normal", "none"],
            Type::List(inner) => inner.words(),
            Type::Color
            | Type::FontFamily
            | Type::Number { .. }
            | Type::Spacing
            | Type::AutoTracks
            | Type::Time { .. }
            | Type::Easing
            | Type::Origin => &[],
        }
    }

    /// Reads one value of this type, or `None` if the tokens are not one.
    pub fn parse(&self, input: &mut Input) -> Option<Value> {
        input.attempt(|input| self.read(input))
    }

    fn read(&self, input: &mut Input) -> Option<Value> {
        if let Type::List(inner) = self {
            let mut items = vec![inner.parse(input)?];
            while let Some(Tok::Comma) = input.peek() {
                input.next();
                items.push(inner.parse(input)?);
            }
            return Some(Value::List(items.into()));
        }
        if let Type::Origin = self {
            return origin(input);
        }
        if let Type::Ratio = self {
            return ratio(input);
        }
        if let Type::Intrinsic = self {
            return intrinsic(input);
        }
        if let Type::Content = self {
            return content(input);
        }
        match self {
            Type::Position { three } => return layers::position(input, *three),
            Type::BgSize => return layers::size(input),
            Type::Repeat => return layers::repeat(input),
            _ => {}
        }
        if let Type::Clip = self {
            return crate::shapes::parse(input);
        }
        if let Type::Display(words) = self {
            return display(input, words);
        }
        if let Type::FontStyle = self {
            return oblique(input);
        }
        if let Type::Align(words) = self {
            return align(input, words);
        }
        if let Type::Flags(words) = self {
            return flags(input, words);
        }
        if let Some(word) = phrase(input, self.words()) {
            return Some(Value::Keyword(word));
        }
        match self {
            Type::Keywords(_) | Type::Display(_) | Type::FontStyle => None,
            Type::Align(_)
            | Type::Flags(_)
            | Type::List(_)
            | Type::Origin
            | Type::Ratio
            | Type::Intrinsic
            | Type::Clip
            | Type::Position { .. }
            | Type::BgSize
            | Type::Repeat
            | Type::Content => None,
            Type::Names => input.attempt(|input| match input.next()? {
                // A quoted name that is a keyword keeps its quotes.
                Tok::Str(text)
                    if is_wide(text)
                        || ["none", "default"]
                            .iter()
                            .any(|w| text.eq_ignore_ascii_case(w)) =>
                {
                    Some(Value::Str(text.boxed()))
                }
                Tok::Str(text) => Some(Value::Ident(text.boxed())),
                Tok::Ident(name) if !is_wide(name) => Some(Value::Ident(name.boxed())),
                _ => None,
            }),
            Type::Count => fraction(input, true, false),
            Type::Time { min0 } => input.attempt(|input| {
                let Tok::Dimension { value, unit } = input.next()? else {
                    return None;
                };
                let s = match &**unit {
                    u if u.eq_ignore_ascii_case("s") => *value,
                    u if u.eq_ignore_ascii_case("ms") => value / 1000.0,
                    _ => return None,
                };
                (s.is_finite() && !(*min0 && s < 0.0)).then_some(Value::Number(s))
            }),
            Type::Easing => anim::easing(input).map(Value::Easing),
            Type::Shadow => decor::shadow(input),
            Type::Image => decor::image(input),
            Type::Transform => anim::transform(input),
            Type::Translate => anim::translate(input),
            Type::Rotate => anim::rotate(input),
            Type::Scale => anim::scale(input),
            Type::Counter(_) => input.attempt(|input| match input.next()? {
                Tok::Str(text) => Some(Value::Str(text.boxed())),
                Tok::Ident(name) if !is_wide(name) => Some(Value::Ident(name.boxed())),
                _ => None,
            }),
            Type::Integer(_) => integer(input),
            Type::Number { min0, percent, .. } => fraction(input, *min0, *percent),
            Type::Spacing => {
                let across = length(input, true, false)?;
                let down = length(input, true, false).unwrap_or_else(|| across.clone());
                Some(Value::List([across, down].into()))
            }
            Type::Tracks => grid::tracks(input, true),
            Type::AutoTracks => grid::tracks(input, false),
            Type::GridLine => grid::line(input),
            Type::Areas => grid::areas(input),
            Type::Length { min0, percent, .. } => length(input, *min0, *percent),
            Type::LineWidth => length(input, true, false),
            Type::FontSize => length(input, true, true),
            Type::Color => Color::parse(input).map(Value::Color),
            Type::FontFamily => families(input),
            Type::FontWeight => match number(input)? {
                Value::Number(n) if !(1.0..=1000.0).contains(&n) => None,
                n => Some(n),
            },
            Type::FontAxes => input.attempt(axes),
            Type::LineHeight => input
                .attempt(|i| number(i).filter(|n| !matches!(n, Value::Number(v) if *v < 0.0)))
                .or_else(|| length(input, true, true)),
        }
    }

    /// Works out the computed value of `value`, which has this type.
    pub fn compute(&self, value: &Value, cx: &Cx) -> Value {
        match (self, value) {
            (Type::List(inner), Value::List(items)) => {
                Value::List(items.iter().map(|v| inner.compute(v, cx)).collect())
            }
            (Type::Transform | Type::Translate, Value::Transform(funcs)) => {
                anim::compute_transform(funcs, cx)
            }
            (Type::Ratio, Value::List(parts)) => {
                let side = Type::Number {
                    min0: true,
                    percent: false,
                    up_to_1: false,
                };
                let at = |v: &Value| match v {
                    Value::Keyword(_) => v.clone(),
                    _ => side.compute(v, cx),
                };
                Value::List(parts.iter().map(at).collect())
            }
            (Type::Intrinsic, Value::List(parts)) => {
                let size = Type::Length {
                    min0: true,
                    percent: false,
                    words: &[],
                };
                let at = |v: &Value| match v {
                    Value::Keyword(_) => v.clone(),
                    Value::List(_) => self.compute(v, cx),
                    _ => size.compute(v, cx),
                };
                Value::List(parts.iter().map(at).collect())
            }
            (Type::Names, Value::Ident(name)) => match cx.keyframes.get(name) {
                Some(rule) => Value::Frames(Frames::compute(rule, cx)),
                None => value.clone(),
            },
            (Type::Clip, Value::List(pieces)) => crate::shapes::compute(pieces, cx),
            (Type::Shadow | Type::Image, v) => decor::compute(v, cx),
            (Type::Position { .. }, v) => layers::compute_position(v, cx),
            (Type::BgSize, Value::List(wh)) => {
                let side = Type::Length {
                    min0: true,
                    percent: true,
                    words: &[],
                };
                let at = |v: &Value| match v {
                    Value::Keyword(_) => v.clone(),
                    _ => side.compute(v, cx),
                };
                Value::List(wh.iter().map(at).collect())
            }
            (Type::Origin, Value::List(xyz)) => {
                let along = Type::Length {
                    min0: false,
                    percent: true,
                    words: &[],
                };
                let at = |v: &Value| match v {
                    Value::Keyword(k) => Value::Percent(ORIGIN_PLACE[*k as usize].0),
                    _ => along.compute(v, cx),
                };
                Value::List(xyz.iter().map(at).collect())
            }
            (Type::Color, Value::Color(c)) => Value::Color(c.resolve(cx.color)),
            (Type::LineWidth, Value::Keyword(k)) => Value::Px(LINE_WIDTH_PX[*k as usize]),
            (Type::LineWidth, v) => Value::Px(snap(cx.px(v, false))),
            (Type::FontSize, Value::Keyword(k)) => Value::Px(match *k as usize {
                k if k < FONT_SIZE_PX.len() => FONT_SIZE_PX[k],
                8 => cx.parent_font_size * 1.2,
                _ => cx.parent_font_size / 1.2,
            }),
            // A calc() can go below zero, but a font size cannot.
            (Type::FontSize, v) => Value::Px(cx.px(v, true).max(0.0)),
            (Type::FontStyle, Value::Angle(n, unit)) => {
                Value::Angle(n * ANGLE_UNITS[*unit as usize].1, 0)
            }
            (Type::FontWeight, Value::Keyword(k)) => {
                let parent = match cx.parent.font_weight() {
                    Value::Number(n) => *n,
                    _ => 400.0,
                };
                Value::Number(font_weight(*k, parent))
            }
            (Type::FontWeight, Value::Calc(sum)) => {
                Value::Number(sum.amounts[NUMBER].clamp(1.0, 1000.0))
            }
            (Type::LineHeight, Value::Calc(sum)) if sum.is_number() => {
                Value::Number(sum.amounts[NUMBER].max(0.0))
            }
            (Type::LineHeight, Value::Length(n, Unit::Percent)) => {
                Value::Px(cx.font_size * n / 100.0)
            }
            (Type::LineHeight, Value::Calc(sum)) => {
                Value::Px(cx.px_with_percent(sum, cx.font_size).max(0.0))
            }
            (Type::Integer(_), Value::Calc(sum)) => {
                // Halves round up, as CSS asks.
                Value::Number((sum.amounts[NUMBER] + 0.5).floor())
            }
            (Type::Number { up_to_1, min0, .. }, v) => {
                let n = match v {
                    Value::Calc(sum) if sum.is_number() => sum.amounts[NUMBER],
                    Value::Calc(sum) => sum.amounts[0] / 100.0,
                    Value::Number(n) => *n,
                    _ => 0.0,
                };
                Value::Number(match (up_to_1, min0) {
                    (true, _) => n.clamp(0.0, 1.0),
                    (_, true) => n.max(0.0),
                    _ => n,
                })
            }
            (Type::Spacing, Value::List(list)) => Value::List(
                list.iter()
                    .map(|v| Value::Px(cx.px(v, false).max(0.0)))
                    .collect(),
            ),
            (_, Value::Grid(g)) => Value::Grid(Arc::new(g.compute(cx))),
            (_, Value::Length(n, Unit::Percent)) => Value::Percent(*n),
            (_, Value::Length(..)) => Value::Px(cx.px(value, false)),
            (_, Value::Math(m)) => {
                let min0 = matches!(self, Type::Length { min0: true, .. });
                m.compute(cx, min0)
            }
            (_, Value::Calc(sum)) => {
                let px = cx.px_with_percent(sum, 0.0);
                let min0 = matches!(self, Type::Length { min0: true, .. });
                match sum.used & 1 != 0 {
                    false if min0 => Value::Px(px.max(0.0)),
                    false => Value::Px(px),
                    true if sum.used == 1 => Value::Percent(sum.amounts[0]),
                    true => Value::PxPercent(px, sum.amounts[0]),
                }
            }
            (_, v) => v.clone(),
        }
    }

    /// Writes `value` back as CSS text.
    pub fn to_css(&self, value: &Value) -> String {
        match (self, value) {
            (Type::Align(words), Value::Keyword(k)) => {
                let lead = match *k & (SAFE | UNSAFE) {
                    SAFE => "safe ",
                    UNSAFE => "unsafe ",
                    _ => "",
                };
                return format!("{lead}{}", words[(*k & !(SAFE | UNSAFE)) as usize]);
            }
            (Type::Flags(words), Value::Keyword(bits)) if *bits != 0 => {
                let set = (1..words.len()).filter(|i| bits & 1 << (i - 1) != 0);
                return set.map(|i| words[i]).collect::<Vec<_>>().join(" ");
            }
            (Type::List(inner), Value::List(items)) => {
                let parts: Vec<String> = items.iter().map(|v| inner.to_css(v)).collect();
                return parts.join(", ");
            }
            (Type::Time { .. }, Value::Number(s)) => return format!("{}s", num(*s)),
            (Type::Clip, Value::List(pieces)) => return crate::shapes::to_css(pieces),
            (Type::Position { .. }, v) => return layers::position_css(v, |v| LENGTH.to_css(v)),
            (Type::BgSize, Value::Keyword(k)) => return layers::SIZES[*k as usize].into(),
            (Type::BgSize, Value::List(wh)) => {
                let side = |v: &Value| match v {
                    Value::Keyword(_) => "auto".to_owned(),
                    _ => LENGTH.to_css(v),
                };
                return format!("{} {}", side(&wh[0]), side(&wh[1]));
            }
            (Type::Repeat, Value::Keyword(k)) => return layers::repeat_css(*k),
            (Type::Origin, Value::List(xyz)) => {
                let parts: Vec<String> = xyz
                    .iter()
                    .map(|v| match v {
                        Value::Keyword(k) => ORIGIN_WORDS[*k as usize].to_owned(),
                        _ => self.to_css(v),
                    })
                    .collect();
                return parts.join(" ");
            }
            (Type::Names, Value::Ident(name)) => return escape_ident(name),
            (Type::Content, Value::List(parts)) => {
                let part = |v: &Value| match v {
                    Value::Ident(name) => format!("attr({})", escape_ident(name)),
                    Value::Keyword(k) => CONTENT_WORDS[*k as usize].to_owned(),
                    Value::List(raw) => match &raw[0] {
                        Value::Str(css) => css.to_string(),
                        _ => String::new(),
                    },
                    v => self.to_css(v),
                };
                return parts.iter().map(part).collect::<Vec<_>>().join(" ");
            }
            (Type::Intrinsic, Value::List(_)) if intrinsic_sides(value)[0] != value => {
                let [w, h] = intrinsic_sides(value).map(|v| self.to_css(v));
                return format!("{w} {h}");
            }
            (Type::Ratio, Value::List(parts)) => {
                let n = parts.len();
                let lead = if n == 3 { "auto " } else { "" };
                let [w, h] = [&parts[n - 2], &parts[n - 1]].map(|v| self.to_css(v));
                return format!("{lead}{w} / {h}");
            }
            _ => {}
        }
        match value {
            Value::Keyword(k) => self.words()[*k as usize].to_owned(),
            Value::Number(n) => num(*n),
            Value::Length(n, unit) => format!("{}{}", num(*n), unit.name()),
            Value::Calc(sum) => sum.to_css(),
            Value::Px(n) => format!("{}px", num(*n)),
            Value::Percent(n) => format!("{}%", num(*n)),
            Value::PxPercent(px, pct) => {
                let mut sum = Sum::default();
                sum.add_term(Unit::Percent as usize, *pct);
                sum.add_term(Unit::Px as usize, *px);
                sum.to_css()
            }
            Value::Math(m) => m.css(),
            Value::Clamped(px, pct, lo, hi) => {
                let mut sum = Sum::default();
                sum.add_term(Unit::Percent as usize, *pct);
                sum.add_term(Unit::Px as usize, *px);
                let lo = if lo.is_finite() {
                    format!("{}px", num(*lo))
                } else {
                    "none".into()
                };
                let hi = if hi.is_finite() {
                    format!("{}px", num(*hi))
                } else {
                    "none".into()
                };
                format!("clamp({lo}, {}, {hi})", sum.to_css())
            }
            Value::Angle(n, unit) => {
                format!("oblique {}{}", num(*n), ANGLE_UNITS[*unit as usize].0)
            }
            Value::Color(c) => c.to_css(),
            Value::Families(list) => list
                .iter()
                .map(|f| match f {
                    Family::Generic(g) => GENERIC_FAMILIES[*g as usize].to_owned(),
                    Family::Named(name) if needs_quotes(name) => format!("{name:?}"),
                    Family::Named(name) => name.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", "),
            Value::Ident(name) => name.to_string(),
            Value::Str(text) => format!("{text:?}"),
            Value::Pending(p) => crate::vars::to_text(&p.toks),
            Value::Custom(c) => crate::vars::to_text(&c.toks),
            Value::List(list) if list.iter().all(|v| *v == list[0]) => self.to_css(&list[0]),
            Value::List(list) => {
                let parts: Vec<String> = list.iter().map(|v| self.to_css(v)).collect();
                parts.join(" ")
            }
            Value::Grid(g) => g.to_css(),
            Value::Easing(e) => e.to_css(),
            Value::Transform(funcs) => anim::transform_css(funcs, |v| self.to_css(v)),
            Value::Frames(f) => f.name().to_owned(),
            Value::Shadow(s) => decor::shadow_css(s, |v| self.to_css(v)),
            Value::Image(i) => decor::image_css(i, |v| self.to_css(v)),
            Value::Wide(w) => Wide::WORDS[*w as usize].to_owned(),
        }
    }
}

/// Reads one of `words`. A word can be a phrase of several words, which
/// may come in any order (`dense row` is `row dense`), and `a=b` means `a`
/// is another way to write `b`. Gives the place of the word in the list.
fn phrase(input: &mut Input, words: &[&str]) -> Option<u8> {
    let longest = words.iter().map(|w| w.split(' ').count()).max()?;
    // A plain word takes the quick path; only an `a=b` alias needs more.
    if longest == 1 {
        let word = input.try_keyword(words);
        if word.is_some() || !words.iter().any(|w| w.contains('=')) {
            return word;
        }
    }
    let parts = |text: &str| {
        let mut parts: Vec<String> = text.split(' ').map(str::to_owned).collect();
        parts.sort();
        parts
    };
    (1..=longest).rev().find_map(|n| {
        input.attempt(|input| {
            let read: Vec<String> = (0..n)
                .map(|_| match input.next()? {
                    Tok::Ident(w) => Some(w.to_ascii_lowercase()),
                    _ => None,
                })
                .collect::<Option<_>>()?;
            let read = parts(&read.join(" "));
            let place = words
                .iter()
                .position(|w| parts(w.split('=').next().unwrap_or(w)) == read)?;
            match words[place].split_once('=') {
                Some((_, to)) => words.iter().position(|w| *w == to).map(|p| p as u8),
                None => Some(place as u8),
            }
        })
    })
}

/// Reads an alignment value: a word, maybe after `safe` or `unsafe`.
/// Spreading words (`stretch`, `space-between`), baselines and `auto`
/// do not take them.
fn align(input: &mut Input, words: &[&str]) -> Option<Value> {
    input.attempt(|input| {
        let overflow = input.try_keyword(&["safe", "unsafe"]);
        let word = phrase(input, words)?;
        let Some(overflow) = overflow else {
            return Some(Value::Keyword(word));
        };
        let text = words[word as usize];
        let spreads = ["auto", "stretch", "space-", "legacy"]
            .iter()
            .any(|w| text.starts_with(w))
            || text.contains("baseline");
        (!spreads).then_some(Value::Keyword(word | SAFE << overflow))
    })
}

/// Reads flags: the first word alone, or any of the others, each once.
fn flags(input: &mut Input, words: &[&str]) -> Option<Value> {
    if input.try_keyword(&words[..1]).is_some() {
        return Some(Value::Keyword(0));
    }
    let mut bits = 0u8;
    while let Some(word) = input.try_keyword(&words[1..]) {
        if bits & 1 << word != 0 {
            return None;
        }
        bits |= 1 << word;
    }
    (bits != 0).then_some(Value::Keyword(bits))
}

/// Reads a whole number, or a `calc()` of numbers.
pub(crate) fn integer(input: &mut Input) -> Option<Value> {
    match input.peek()? {
        Tok::Number { value, int: true } => {
            let n = *value;
            input.next();
            Some(Value::Number(n))
        }
        _ => number(input).filter(|n| matches!(n, Value::Calc(_))),
    }
}

/// `none`, a length that is not negative, or `auto` before either; `auto`
/// alone is not one.
fn intrinsic(input: &mut Input) -> Option<Value> {
    let side = |input: &mut Input| {
        let auto = input.try_keyword(&["auto"]).is_some();
        let size = match input.try_keyword(&["none"]) {
            Some(_) => Value::Keyword(0),
            None => length(input, true, false)?,
        };
        Some(match auto {
            true => Value::List([Value::Keyword(1), size].into()),
            false => size,
        })
    };
    let w = side(input)?;
    Some(match input.attempt(side) {
        Some(h) if h != w => Value::List([w, h].into()),
        _ => w,
    })
}

/// The width and height sides of a `contain-intrinsic-size` value.
pub fn intrinsic_sides(value: &Value) -> [&Value; 2] {
    match value {
        // A side with `auto` starts with that keyword; two sides never do.
        Value::List(sides) if sides.len() == 2 && !matches!(sides[0], Value::Keyword(1)) => {
            [&sides[0], &sides[1]]
        }
        _ => [value, value],
    }
}

/// Reads a number, or with `percent` a percentage as a fraction; or a
/// `calc()` of either.
/// `aspect-ratio`: `auto`, a ratio, or both in either order. A ratio is
/// a list of its width and height, after `auto` if that was given too.
fn ratio(input: &mut Input) -> Option<Value> {
    let auto = |input: &mut Input| input.try_keyword(&["auto"]).is_some();
    let before = auto(input);
    let pair = input.attempt(|input| {
        let w = fraction(input, true, false)?;
        let h = input.attempt(|input| match input.next()? {
            Tok::Delim('/') => fraction(input, true, false),
            _ => None,
        });
        Some([w, h.unwrap_or(Value::Number(1.0))])
    });
    let after = !before && pair.is_some() && auto(input);
    match pair {
        None if before => Some(Value::Keyword(0)),
        None => None,
        Some(pair) if before || after => Some(Value::List(
            [Value::Keyword(0), pair[0].clone(), pair[1].clone()].into(),
        )),
        Some(pair) => Some(Value::List(pair.into())),
    }
}

/// `content`: `normal`, `none`, or a list of parts, maybe followed by
/// `/` and alternative text for screen readers. Inside the list, a
/// string is [`Value::Str`], `attr(name)` is [`Value::Ident`], the quote
/// words are [`Value::Keyword`]s 0 to 3 ([`CONTENT_WORDS`]), the `/` is
/// `Keyword(4)`, and a part shown as nothing for now (`counter()`,
/// `counters()`, `url()`) is a one-item [`Value::List`] holding its text.
fn content(input: &mut Input) -> Option<Value> {
    if let Some(word) = input.try_keyword(&["normal", "none"]) {
        return Some(Value::Keyword(word));
    }
    let mut parts = Vec::new();
    let mut alt = false;
    while let Some(tok) = input.next() {
        let raw = |css: String| Value::List([Value::Str(css.into())].into());
        parts.push(match tok {
            Tok::Delim('/') if !alt && !parts.is_empty() => {
                alt = true;
                Value::Keyword(4)
            }
            Tok::Str(t) => Value::Str(t.boxed()),
            Tok::Url(url) if !alt => raw(format!("url({:?})", &**url)),
            Tok::Ident(word) if !alt => {
                let place = CONTENT_WORDS
                    .iter()
                    .position(|w| w.eq_ignore_ascii_case(word))?;
                Value::Keyword(place as u8)
            }
            Tok::Function(name) => {
                let name = name.to_ascii_lowercase();
                let mut args = input.block();
                match name.as_str() {
                    "attr" => match args.next() {
                        Some(Tok::Ident(attr)) if args.at_end() => {
                            Value::Ident(attr.to_ascii_lowercase().into())
                        }
                        _ => return None,
                    },
                    "counter" | "counters" => raw(counter(&name, &mut args)?),
                    "url" if !alt => match args.next() {
                        Some(Tok::Str(url)) if args.at_end() => raw(format!("url({:?})", &**url)),
                        _ => return None,
                    },
                    "image-set" | "linear-gradient" | "radial-gradient" | "conic-gradient"
                        if !alt =>
                    {
                        raw(String::new())
                    }
                    _ => return None,
                }
            }
            _ => return None,
        });
    }
    let done = !matches!(parts.last(), None | Some(Value::Keyword(4)));
    done.then(|| Value::List(parts.into()))
}

/// The quote words of `content`, then the `/` before alternative text.
pub(crate) const CONTENT_WORDS: [&str; 5] = [
    "open-quote",
    "close-quote",
    "no-open-quote",
    "no-close-quote",
    "/",
];

/// The arguments of `counter(name, style?)` or `counters(name, "joiner",
/// style?)`, written back the way CSS serializes them: the default
/// `decimal` style is left out.
fn counter(name: &str, args: &mut Input) -> Option<String> {
    let Some(Tok::Ident(counter)) = args.next() else {
        return None;
    };
    let mut out = format!("{name}({}", escape_ident(counter));
    if name == "counters" {
        let (Some(Tok::Comma), Some(Tok::Str(joiner))) = (args.next(), args.next()) else {
            return None;
        };
        out += &format!(", {:?}", &**joiner);
    }
    if args.peek() == Some(&Tok::Comma) {
        args.next();
        match args.next()? {
            Tok::Ident(style) if style.eq_ignore_ascii_case("decimal") => {}
            // A style can't be named `none` or a word every property takes.
            Tok::Ident(style) if NOT_STYLES.iter().any(|w| w.eq_ignore_ascii_case(style)) => {
                return None;
            }
            Tok::Ident(style) => out += &format!(", {}", escape_ident(style)),
            Tok::Function(f) if f.eq_ignore_ascii_case("symbols") => {
                out += &format!(", symbols({})", symbols(&mut args.block())?);
            }
            _ => return None,
        }
    }
    args.at_end().then_some(out + ")")
}

const NOT_STYLES: [&str; 7] = [
    "none",
    "inherit",
    "initial",
    "unset",
    "revert",
    "revert-layer",
    "default",
];

/// The inside of `symbols()`: a type, then strings, as CSS writes them
/// back (the default `symbolic` type left out). `numeric` and
/// `alphabetic` need two strings; `additive` is not allowed.
fn symbols(args: &mut Input) -> Option<String> {
    const KINDS: [&str; 5] = ["symbolic", "cyclic", "numeric", "alphabetic", "fixed"];
    let kind = args.try_keyword(&KINDS).unwrap_or(0);
    let mut out = if kind == 0 {
        String::new()
    } else {
        format!("{} ", KINDS[kind as usize])
    };
    let mut count = 0;
    while let Some(tok) = args.next() {
        let Tok::Str(text) = tok else { return None };
        out += &format!("{}{:?}", if count > 0 { " " } else { "" }, &**text);
        count += 1;
    }
    let least = if matches!(kind, 2 | 3) { 2 } else { 1 };
    (count >= least).then_some(out)
}

fn fraction(input: &mut Input, min0: bool, percent: bool) -> Option<Value> {
    input.attempt(|input| {
        let n = match input.next()? {
            Tok::Number { value, .. } => *value,
            Tok::Percent(n) if percent => n / 100.0,
            Tok::Function(name) if is_calc(name) => {
                let sum = calc(&mut input.block())?;
                let ok = sum.is_number() || (percent && sum.used == 1);
                return ok.then(|| Value::Calc(Box::new(sum)));
            }
            _ => return None,
        };
        (n.is_finite() && !(min0 && n < 0.0)).then_some(Value::Number(n))
    })
}

/// What styles need to know of fonts, for the units `ex`, `ch` and `lh`.
/// Layout's shaper knows it (see [`crate::Styler::set_fonts`]).
pub trait Fonts: Send + Sync {
    /// The sizes of the first font of `families` that exists.
    fn sizes(&self, families: &Arc<[Family]>, weight: f32, italic: bool) -> FontSizes;
}

/// A font's sizes, for a font size of 1.
#[derive(Debug, Clone, Copy)]
pub struct FontSizes {
    /// The height of an x.
    pub x: f32,
    /// The width of a 0.
    pub zero: f32,
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
}

impl FontSizes {
    /// With no fonts to ask, an x and a 0 are taken to be half an em, and
    /// a line that of Arial and Times.
    pub(crate) const UNKNOWN: FontSizes = FontSizes {
        x: 0.5,
        zero: 0.5,
        ascent: 0.9,
        descent: 0.22,
        line_gap: 0.03,
    };
}

/// What a computed value can depend on.
pub(crate) struct Cx<'a> {
    pub parent: &'a ComputedStyle,
    pub parent_font_size: f32,
    /// This element's font size, once it is known.
    pub font_size: f32,
    /// This element's line height for `lh`, its parent's until it is
    /// known; NaN for `normal`.
    pub line_height: f32,
    /// The root element's font size, for `rem`.
    pub root_font_size: f32,
    /// The size of the window, for `vw` and `vh`.
    pub viewport: (f32, f32),
    /// The content box of the nearest size container above the element,
    /// for `cqw` and the other container units; a side layout has not
    /// measured (or no container) is NaN, and the window's is used.
    pub container: (f32, f32),
    /// The color `currentcolor` means.
    pub color: Color,
    /// The page's `@keyframes` rules, by name.
    pub keyframes: &'a Map<Box<str>, Arc<anim::Rule>>,
    pub fonts: Option<&'a dyn Fonts>,
    /// The element's font: its families, weight and whether it slants. Its
    /// parent's until they are known.
    pub face: (Option<Arc<[Family]>>, f32, bool),
}

impl Cx<'_> {
    pub(crate) fn font_sizes(&self) -> FontSizes {
        match (self.fonts, &self.face) {
            (Some(fonts), (Some(families), weight, italic)) => {
                fonts.sizes(families, *weight, *italic)
            }
            _ => FontSizes::UNKNOWN,
        }
    }

    /// How many pixels one `unit` is. `for_font` is set while working out
    /// `font-size` itself, where `em` means the parent's font size.
    fn unit_px(&self, unit: Unit, for_font: bool) -> f32 {
        let em = if for_font {
            self.parent_font_size
        } else {
            self.font_size
        };
        let (w, h) = self.viewport;
        match unit {
            Unit::Em => em,
            Unit::Rem => self.root_font_size,
            Unit::Lh => match self.line_height.is_nan() {
                false => self.line_height,
                // `normal`: the font's own, each part in whole pixels.
                true => {
                    let f = self.font_sizes();
                    [f.ascent, f.descent, f.line_gap]
                        .map(|n| (n * em).round())
                        .iter()
                        .sum()
                }
            },
            Unit::Ex => em * self.font_sizes().x,
            Unit::Ch => em * self.font_sizes().zero,
            Unit::Vw => w / 100.0,
            Unit::Vh => h / 100.0,
            Unit::Vmin => w.min(h) / 100.0,
            Unit::Vmax => w.max(h) / 100.0,
            Unit::Cqw | Unit::Cqi => self.container_side(0) / 100.0,
            Unit::Cqh | Unit::Cqb => self.container_side(1) / 100.0,
            Unit::Cqmin => self.container_side(0).min(self.container_side(1)) / 100.0,
            Unit::Cqmax => self.container_side(0).max(self.container_side(1)) / 100.0,
            // Percentages of a font size are percentages of the parent's.
            Unit::Percent => self.parent_font_size / 100.0,
            _ => UNITS[unit as usize].2,
        }
    }

    /// The container's width (`side` 0) or height (1), or the window's
    /// where there is no container to measure.
    fn container_side(&self, side: usize) -> f32 {
        let (c, v) = match side {
            0 => (self.container.0, self.viewport.0),
            _ => (self.container.1, self.viewport.1),
        };
        if c.is_nan() { v } else { c }
    }

    /// A length or `calc()` in pixels. Percentages count only in font sizes.
    fn px(&self, value: &Value, for_font: bool) -> f32 {
        match value {
            Value::Length(n, unit) => n * self.unit_px(*unit, for_font),
            Value::Calc(sum) => (0..NUMBER)
                .filter(|&u| sum.used & 1 << u != 0)
                .map(|u| sum.amounts[u] * self.unit_px(UNITS[u].0, for_font))
                .sum(),
            Value::Px(n) => *n,
            Value::Math(m) => self.math_px(m, for_font),
            _ => 0.0,
        }
    }

    /// The pixel part of a sum, with its percentage taken of `whole`.
    /// A `min()`, `max()` or `clamp()` with no percentage, in pixels.
    fn math_px(&self, m: &Math, for_font: bool) -> f32 {
        m.fold(m.args.iter().map(|a| {
            match a {
                Arg::Sum(s) => (0..NUMBER)
                    .filter(|&u| s.used & 1 << u != 0)
                    .map(|u| s.amounts[u] * self.unit_px(UNITS[u].0, for_font))
                    .sum(),
                Arg::Math(inner) => self.math_px(inner, for_font),
            }
        }))
    }

    fn px_with_percent(&self, sum: &Sum, whole: f32) -> f32 {
        let pct = Value::Calc(Box::new(Sum {
            used: sum.used & !1,
            ..sum.clone()
        }));
        self.px(&pct, false) + sum.amounts[0] * whole / 100.0
    }
}

/// Rounds a border width the way browsers do: down to whole pixels, but
/// never below one pixel unless it is zero.
fn snap(px: f32) -> f32 {
    match px {
        p if p <= 0.0 => 0.0,
        p if p < 1.0 => 1.0,
        p => (p + 1e-3).floor(),
    }
}

/// `bold` and friends as numbers; `bolder` and `lighter` follow the
/// parent, using the table in the CSS Fonts spec.
fn font_weight(word: u8, parent: f32) -> f32 {
    match word {
        0 => 400.0,
        1 => 700.0,
        2 => match parent {
            p if p < 350.0 => 400.0,
            p if p < 550.0 => 700.0,
            p if p < 900.0 => 900.0,
            p => p,
        },
        _ => match parent {
            p if p < 100.0 => p,
            p if p < 550.0 => 100.0,
            p if p < 750.0 => 400.0,
            _ => 700.0,
        },
    }
}

/// Reads a length: `10px`, `2em`, `0`, `50%` (if `percent`) or `calc()`.
pub(crate) fn length(input: &mut Input, min0: bool, percent: bool) -> Option<Value> {
    input.attempt(|input| {
        let value = match input.next()? {
            Tok::Dimension { value, unit } => Value::Length(*value, Unit::from_name(unit)?),
            Tok::Percent(n) if percent => Value::Length(*n, Unit::Percent),
            Tok::Number { value, .. } if *value == 0.0 => Value::Length(0.0, Unit::Px),
            Tok::Function(name) if is_calc(name) => {
                let block = input.block();
                let Some(sum) = calc(&mut Input::new(block.rest())) else {
                    let math = calc_with_math(&mut Input::new(block.rest()), percent)?;
                    return Some(Value::Math(Arc::new(math)));
                };
                let percent_ok = percent || sum.used & 1 == 0;
                let lengths_only = sum.used & 1 << NUMBER == 0 && sum.used != 0;
                return (percent_ok && lengths_only).then(|| Value::Calc(Box::new(sum)));
            }
            Tok::Function(name) if math_kind(name).is_some() => {
                let math = math(math_kind(name)?, &mut input.block(), percent)?;
                return Some(Value::Math(Arc::new(math)));
            }
            _ => return None,
        };
        match value {
            Value::Length(n, _) if !n.is_finite() || (min0 && n < 0.0) => None,
            v => Some(v),
        }
    })
}

/// Reads a `transform-origin`: one or two of `left`, `center`, `right`,
/// `top`, `bottom`, lengths and percentages, as x then y.
fn origin(input: &mut Input) -> Option<Value> {
    // A word, and whether it says x (Some(true)), y (Some(false)) or
    // either (None); a length says either.
    let mut read = || -> Option<(Value, Option<bool>, bool)> {
        if let Some(w) = input.try_keyword(&ORIGIN_WORDS) {
            return Some((Value::Keyword(w), ORIGIN_PLACE[w as usize].1, true));
        }
        Some((length(input, false, true)?, None, false))
    };
    let center = || Value::Keyword(1);
    let (a, a_axis, a_word) = read()?;
    let mut xyz = match read() {
        None if a_axis == Some(false) => vec![center(), a],
        None => vec![a, center()],
        Some((b, b_axis, b_word)) => match (a_axis, b_axis) {
            (Some(false), Some(false)) | (Some(true), Some(true)) => return None,
            // A length is x first, then y.
            (_, Some(true)) | (Some(false), _) if !(a_word && b_word) => return None,
            (Some(false), _) | (_, Some(true)) => vec![b, a],
            _ => vec![a, b],
        },
    };
    if xyz.len() == 2
        && let Some(z) = input.attempt(|input| length(input, false, false))
    {
        xyz.push(z);
    }
    Some(Value::List(xyz.into()))
}

/// The words of `transform-origin`, and the percentage and axis of each.
const ORIGIN_WORDS: [&str; 5] = ["left", "center", "right", "top", "bottom"];
const ORIGIN_PLACE: [(f32, Option<bool>); 5] = [
    (0.0, Some(true)),
    (50.0, None),
    (100.0, Some(true)),
    (0.0, Some(false)),
    (100.0, Some(false)),
];

/// A name written so CSS reads it back as the same identifier.
fn escape_ident(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        let plain = c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii();
        let leading_digit = c.is_ascii_digit() && (i == 0 || (i == 1 && name.starts_with('-')));
        if leading_digit || c.is_ascii_control() {
            out += &format!("\\{:x} ", c as u32);
        } else {
            if !plain || (name == "-" && i == 0) {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}

/// Reads `display`. Two- and three-word values are turned into the one
/// way the spec writes them: `block flow-root` becomes `flow-root`.
fn display(input: &mut Input, words: &[&str]) -> Option<Value> {
    const OUTER: [&str; 3] = ["block", "inline", "run-in"];
    const INNER: [&str; 6] = ["flow", "flow-root", "table", "flex", "grid", "ruby"];
    let mut read = Vec::new();
    while let Some(Tok::Ident(word)) = input.peek() {
        read.push(word.to_ascii_lowercase());
        input.next();
    }
    let find = |text: &str| words.iter().position(|w| *w == text);
    // Browsers still take the old prefixed names of flex.
    if let [one] = read.as_mut_slice()
        && let Some(plain) = one.strip_prefix("-webkit-")
        && matches!(plain, "flex" | "inline-flex")
    {
        *one = plain.to_string();
    }
    if let [one] = read.as_slice()
        && let Some(place) = find(one)
    {
        return Some(Value::Keyword(place as u8));
    }
    let take = |set: &[&str]| {
        let mut found = read.iter().filter(|w| set.contains(&w.as_str()));
        let first = found.next();
        found.next().is_none().then_some(first)
    };
    let (outer, inner) = (take(&OUTER)?, take(&INNER)?);
    let list_item = read.iter().filter(|w| *w == "list-item").count();
    if read.is_empty()
        || read.len() != usize::from(outer.is_some()) + usize::from(inner.is_some()) + list_item
        || list_item > 1
    {
        return None;
    }
    let inner = inner.map_or("flow", String::as_str);
    let outer = outer.map_or(
        if inner == "ruby" { "inline" } else { "block" },
        String::as_str,
    );
    let text = match (outer, inner, list_item == 1) {
        (_, "flow" | "flow-root", true) => {
            let mut parts = vec![outer, inner, "list-item"];
            parts.retain(|p| *p != "block" && *p != "flow");
            parts.join(" ")
        }
        (_, _, true) => return None,
        ("block", "flow", _) => "block".into(),
        ("block", inner, _) if inner != "ruby" => inner.into(),
        ("inline", "flow" | "ruby", _) => inner.replace("flow", "inline"),
        ("inline", "flow-root", _) => "inline-block".into(),
        ("inline", inner, _) => format!("inline-{inner}"),
        ("run-in", "flow", _) => "run-in".into(),
        (outer, inner, _) => format!("{outer} {inner}"),
    };
    find(&text).map(|place| Value::Keyword(place as u8))
}

/// Reads `font-style`: a keyword, or `oblique` and an angle from -90deg to
/// 90deg. `oblique 0deg` is the same as `normal`.
fn oblique(input: &mut Input) -> Option<Value> {
    let word = input.try_keyword(Type::FontStyle.words())?;
    if word != 2 {
        return Some(Value::Keyword(word));
    }
    let Some(Tok::Dimension { value, unit }) = input.peek() else {
        return Some(Value::Keyword(word));
    };
    // `oblique 12px` in the `font` shorthand: the size comes next.
    let Some(place) = ANGLE_UNITS
        .iter()
        .position(|u| u.0.eq_ignore_ascii_case(unit))
    else {
        return Some(Value::Keyword(word));
    };
    input.next();
    match value * ANGLE_UNITS[place].1 {
        0.0 => Some(Value::Keyword(0)),
        deg if (-90.0..=90.0).contains(&deg) => Some(Value::Angle(*value, place as u8)),
        _ => None,
    }
}

/// An angle token in degrees, like `90deg` or `0.5turn`.
pub(crate) fn degrees(tok: &Tok) -> Option<f32> {
    let Tok::Dimension { value, unit } = tok else {
        return None;
    };
    let row = ANGLE_UNITS
        .iter()
        .find(|u| u.0.eq_ignore_ascii_case(unit))?;
    Some(value * row.1)
}

/// The inside of a `calc()` of angles, like `calc(14deg + 2deg)`, in
/// degrees. A bare zero counts as an angle, as it does outside `calc()`.
pub(crate) fn calc_degrees(input: &mut Input) -> Option<f32> {
    let (deg, angle) = angle_sum(input)?;
    (input.at_end() && angle && deg.is_finite()).then_some(deg)
}

/// The inside of a `calc()` of plain numbers.
pub(crate) fn calc_number(input: &mut Input) -> Option<f32> {
    let (n, angle) = angle_sum(input)?;
    (input.at_end() && !angle && n.is_finite()).then_some(n)
}

/// A sum of angles or of numbers: its amount and whether it is an angle.
fn angle_sum(input: &mut Input) -> Option<(f32, bool)> {
    let (mut total, angle) = angle_product(input)?;
    loop {
        let sign = match input.peek() {
            Some(Tok::Delim('+')) => 1.0,
            Some(Tok::Delim('-')) => -1.0,
            _ => return Some((total, angle)),
        };
        input.next();
        let (n, a) = angle_product(input)?;
        if a != angle {
            return None;
        }
        total += sign * n;
    }
}

fn angle_product(input: &mut Input) -> Option<(f32, bool)> {
    let (mut total, mut angle) = angle_value(input)?;
    loop {
        let divide = match input.peek() {
            Some(Tok::Delim('*')) => false,
            Some(Tok::Delim('/')) => true,
            _ => return Some((total, angle)),
        };
        input.next();
        let (n, a) = angle_value(input)?;
        match (angle, a, divide) {
            (_, false, true) if n != 0.0 => total /= n,
            (_, false, false) => total *= n,
            (false, true, false) => {
                total *= n;
                angle = true;
            }
            _ => return None,
        }
    }
}

fn angle_value(input: &mut Input) -> Option<(f32, bool)> {
    match input.next()? {
        Tok::Number { value, .. } => Some((*value, false)),
        Tok::Open('(') => angle_sum(&mut input.block()),
        Tok::Function(name) if is_calc(name) => angle_sum(&mut input.block()),
        tok => Some((degrees(tok)?, true)),
    }
}

/// Reads a plain number, or a `calc()` of plain numbers.
fn number(input: &mut Input) -> Option<Value> {
    input.attempt(|input| match input.next()? {
        Tok::Number { value, .. } if value.is_finite() => Some(Value::Number(*value)),
        Tok::Function(name) if is_calc(name) => {
            let sum = calc(&mut input.block())?;
            sum.is_number().then(|| Value::Calc(Box::new(sum)))
        }
        _ => None,
    })
}

/// A `calc()` of plain numbers, as the whole number it rounds to: grid
/// lines take one, like `calc(11 + var(--rows))`.
pub(crate) fn calc_integer(input: &mut Input) -> Option<i32> {
    input.attempt(|input| match input.next()? {
        Tok::Function(name) if is_calc(name) => {
            let sum = calc(&mut input.block())?;
            let n = sum.amounts[NUMBER].round();
            (sum.is_number() && n.is_finite()).then_some(n as i32)
        }
        _ => None,
    })
}

fn is_calc(name: &str) -> bool {
    name.eq_ignore_ascii_case("calc")
}

/// The names of the functions, and how each starts as CSS writes it, in
/// the order of [`Math::kind`].
const MATH: [(&str, &str); 10] = [
    ("min", "min("),
    ("max", "max("),
    ("clamp", "clamp("),
    ("", "calc("),
    ("round", "round("),
    ("", "round(up, "),
    ("", "round(down, "),
    ("", "round(to-zero, "),
    ("mod", "mod("),
    ("rem", "rem("),
];
const MIN: u8 = 0;
const MAX: u8 = 1;
const CLAMP: u8 = 2;
/// Not a function of its own: a `calc()` that adds one of the others to
/// lengths in another unit, like `calc(clamp(24px, 4vw, 96px) - 8px)`.
const SUM: u8 = 3;
/// `round()`, to the nearest step; then up, down and toward zero.
const ROUND: u8 = 4;
const REM: u8 = 9;

fn math_kind(name: &str) -> Option<u8> {
    MATH.iter()
        .position(|m| m.0.eq_ignore_ascii_case(name))
        .map(|k| k as u8)
}

/// `kind`, or for a [`ROUND`] with a strategy before its lengths, the kind
/// that rounds that way.
fn strategy(kind: u8, inner: &mut Input) -> Option<u8> {
    if kind != ROUND {
        return Some(kind);
    }
    let Some(way) = inner.try_keyword(&["nearest", "up", "down", "to-zero"]) else {
        return Some(kind);
    };
    (inner.next() == Some(&Tok::Comma)).then_some(ROUND + way)
}

/// How many arguments a function takes.
fn count_ok(kind: u8, count: usize) -> bool {
    match kind {
        CLAMP => count == 3,
        ROUND..=REM => count == 2,
        _ => count > 0,
    }
}

/// A `min()`, `max()` or `clamp()` of lengths, or one of the functions
/// that round, each argument a `calc()` sum or another of these.
#[derive(Debug, Clone, PartialEq)]
pub struct Math {
    /// [`MIN`], [`MAX`], [`CLAMP`], [`SUM`] or one from [`ROUND`] to [`REM`].
    pub kind: u8,
    pub args: Vec<Arg>,
}

/// One argument of a [`Math`].
#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Sum(Sum),
    /// A `min()`, `max()` or `clamp()` inside, like Baidu's `min(151px,
    /// max(calc(27vh - 123px), 78px))`.
    Math(Arc<Math>),
}

impl Arg {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self {
            Arg::Sum(s) => s.amounts.map(f32::to_bits).hash(h),
            Arg::Math(m) => {
                m.kind.hash(h);
                m.args.iter().for_each(|a| a.hash(h));
            }
        }
    }

    fn css(&self) -> String {
        match self {
            Arg::Sum(s) => s.inner_css(),
            Arg::Math(m) => m.css(),
        }
    }

    /// Its pixels with percentages of 0, and its percentage.
    fn parts(&self, cx: &Cx) -> (f32, f32) {
        match self {
            Arg::Sum(s) => (
                cx.px_with_percent(s, 0.0),
                if s.used & 1 != 0 { s.amounts[0] } else { 0.0 },
            ),
            Arg::Math(m) => match m.compute(cx, false) {
                Value::Px(n) => (n, 0.0),
                Value::Clamped(px, pct, ..) => (px, pct),
                _ => (0.0, 0.0),
            },
        }
    }
}

impl Math {
    /// As CSS writes it.
    fn css(&self) -> String {
        let args: Vec<String> = self.args.iter().map(Arg::css).collect();
        match self.kind {
            SUM => format!("calc({})", args.join(" + ")),
            k => format!("{}{})", MATH[k as usize].1, args.join(", ")),
        }
    }

    /// The function of plain numbers.
    fn fold(&self, mut n: impl Iterator<Item = f32>) -> f32 {
        match self.kind {
            SUM => n.sum(),
            MIN => n.fold(f32::INFINITY, f32::min),
            MAX => n.fold(f32::NEG_INFINITY, f32::max),
            ROUND..=REM => {
                let (a, step) = (n.next().unwrap_or(0.0), n.next().unwrap_or(0.0));
                let steps = a / step;
                // A hair off a whole number of steps is that many.
                let whole = steps.round();
                let near = (steps - whole).abs() < 1e-4;
                match (self.kind - ROUND, near) {
                    // Not a number, which CSS makes zero.
                    _ if step == 0.0 => 0.0,
                    (0..=3, true) => step * whole,
                    (0, _) => step * (steps + 0.5).floor(),
                    (1, _) => step * steps.ceil(),
                    (2, _) => step * steps.floor(),
                    (3, _) => step * steps.trunc(),
                    (_, true) => 0.0,
                    (4, _) => a - step * steps.floor(),
                    _ => a - step * steps.trunc(),
                }
            }
            _ => {
                let (lo, v, hi) = (
                    n.next().unwrap_or(0.0),
                    n.next().unwrap_or(0.0),
                    n.next().unwrap_or(0.0),
                );
                v.min(hi).max(lo)
            }
        }
    }

    /// The computed value: pixels when no argument has a percentage, else
    /// the argument with one, held between the others. Pages almost always
    /// set one side by a percentage and the others in pixels, like
    /// `min(74%, 600px)`; a second argument with a percentage counts only
    /// its pixels.
    fn compute(&self, cx: &Cx, min0: bool) -> Value {
        if self.kind == SUM {
            return self.compute_sum(cx, min0);
        }
        let parts: Vec<(f32, f32)> = self.args.iter().map(|a| a.parts(cx)).collect();
        let floor = if min0 { 0.0 } else { f32::NEG_INFINITY };
        let Some(i) = parts.iter().position(|p| p.1 != 0.0) else {
            return Value::Px(self.fold(parts.iter().map(|p| p.0)).max(floor));
        };
        // The arguments in pixels; one with a percentage of its own bounds
        // nothing.
        let fixed = |j: usize, none: f32| match parts[j].1 {
            0.0 => parts[j].0,
            _ => none,
        };
        let (inf, neg) = (f32::INFINITY, f32::NEG_INFINITY);
        let others = || (0..parts.len()).filter(move |&j| j != i);
        let (lo, hi) = match (self.kind, i) {
            (MIN, _) => (neg, others().map(|j| fixed(j, inf)).fold(inf, f32::min)),
            (MAX, _) => (others().map(|j| fixed(j, neg)).fold(neg, f32::max), inf),
            // Not rounded: the percentage is known only in layout.
            (ROUND..=REM, _) => (neg, inf),
            // clamp(a, b, c) is max(a, min(b, c)).
            (_, 0) => (fixed(1, inf).min(fixed(2, inf)), inf),
            (_, 1) => (fixed(0, neg), fixed(2, inf)),
            _ => (fixed(0, neg), fixed(1, inf)),
        };
        Value::Clamped(parts[i].0, parts[i].1, lo.max(floor), hi)
    }
}

impl Math {
    /// A [`SUM`]: pixels when nothing has a percentage; else the pixels
    /// and percentage of all the terms, held between the bounds of the
    /// one function among them that has bounds, moved by the pixels of
    /// the rest when they have no percentage of their own.
    fn compute_sum(&self, cx: &Cx, min0: bool) -> Value {
        let (inf, neg) = (f32::INFINITY, f32::NEG_INFINITY);
        let terms: Vec<(f32, f32, f32, f32)> = self
            .args
            .iter()
            .map(|a| match a {
                Arg::Sum(s) => {
                    let pct = if s.used & 1 != 0 { s.amounts[0] } else { 0.0 };
                    (cx.px_with_percent(s, 0.0), pct, neg, inf)
                }
                Arg::Math(m) => match m.compute(cx, false) {
                    Value::Px(n) => (n, 0.0, neg, inf),
                    Value::Clamped(px, pct, lo, hi) => (px, pct, lo, hi),
                    _ => (0.0, 0.0, neg, inf),
                },
            })
            .collect();
        let px: f32 = terms.iter().map(|t| t.0).sum();
        let pct: f32 = terms.iter().map(|t| t.1).sum();
        let floor = if min0 { 0.0 } else { neg };
        if pct == 0.0 {
            return Value::Px(px.max(floor));
        }
        let bounded: Vec<usize> = (0..terms.len())
            .filter(|&i| terms[i].2.is_finite() || terms[i].3.is_finite())
            .collect();
        // Bounds in pixels move with the pixels of the other terms, but
        // not with a percentage: then they are let go.
        let (lo, hi) = match bounded[..] {
            [i] if pct == terms[i].1 => {
                let rest = px - terms[i].0;
                (terms[i].2 + rest, terms[i].3 + rest)
            }
            _ => (neg, inf),
        };
        Value::Clamped(px, pct, lo.max(floor), hi)
    }

    /// Multiplies by `k`: each term of a sum, or each argument of a
    /// comparison. Below zero, `min` turns into `max` and the other way,
    /// and `clamp(a, b, c)` into `clamp(kc, kb, ka)`.
    fn scaled(&self, k: f32) -> Option<Math> {
        let kind = match (self.kind, k < 0.0) {
            (MIN, true) => MAX,
            (MAX, true) => MIN,
            (kind, _) => kind,
        };
        let mut args = self
            .args
            .iter()
            .map(|a| a.scaled(k))
            .collect::<Option<Vec<_>>>()?;
        if kind == CLAMP && k < 0.0 {
            args.reverse();
        }
        Some(Math { kind, args })
    }
}

impl Arg {
    fn scaled(&self, k: f32) -> Option<Arg> {
        Some(match self {
            Arg::Sum(s) => Arg::Sum(s.clone().scaled(k)),
            Arg::Math(m) => Arg::Math(Arc::new(m.scaled(k)?)),
        })
    }
}

/// Reads the inside of a `calc()` that has a `min()`, `max()` or
/// `clamp()` whose arguments are in more than one unit, as a [`SUM`] of
/// lengths and those functions. `None` if it has none of them (a plain
/// sum, which [`calc`] reads) or is not a length.
fn calc_with_math(input: &mut Input, percent: bool) -> Option<Math> {
    let args = calc_terms(input, percent)?;
    if !input.at_end() || !args.iter().any(|a| matches!(a, Arg::Math(_))) {
        return None;
    }
    // The plain terms make one sum.
    let mut sum = Sum::default();
    let mut out = Vec::new();
    for a in args {
        match a {
            Arg::Sum(s) => sum.add(&s, 1.0),
            m => out.push(m),
        }
    }
    if sum.used != 0 {
        out.push(Arg::Sum(sum));
    }
    let ok = |a: &Arg| match a {
        Arg::Sum(s) => {
            (percent || s.used & 1 == 0)
                && s.used & 1 << NUMBER == 0
                && s.amounts.iter().all(|a| a.is_finite())
        }
        Arg::Math(_) => true,
    };
    out.iter().all(ok).then_some(Math {
        kind: SUM,
        args: out,
    })
}

/// The terms of a sum, each a plain sum or a function, signs applied.
fn calc_terms(input: &mut Input, percent: bool) -> Option<Vec<Arg>> {
    let mut terms = calc_term(input, percent)?;
    loop {
        let sign = match input.peek() {
            Some(Tok::Delim('+')) => 1.0,
            Some(Tok::Delim('-')) => -1.0,
            _ => return Some(terms),
        };
        input.next();
        for t in calc_term(input, percent)? {
            terms.push(if sign < 0.0 { t.scaled(-1.0)? } else { t });
        }
    }
}

/// One product: a value times or over plain numbers, or a number times a
/// value. A product of a sum with terms of its own spreads over them.
fn calc_term(input: &mut Input, percent: bool) -> Option<Vec<Arg>> {
    let mut value = calc_operand(input, percent)?;
    loop {
        let divide = match input.peek() {
            Some(Tok::Delim('*')) => false,
            Some(Tok::Delim('/')) => true,
            _ => return Some(value),
        };
        input.next();
        let other = calc_operand(input, percent)?;
        let number = |v: &[Arg]| match v {
            [Arg::Sum(s)] if s.is_number() => Some(s.amounts[NUMBER]),
            _ => None,
        };
        let k = match (number(&value), number(&other), divide) {
            (_, Some(n), true) if n != 0.0 => 1.0 / n,
            (_, Some(n), false) => n,
            (Some(n), None, false) => {
                value = other;
                n
            }
            _ => return None,
        };
        value = value
            .iter()
            .map(|a| a.scaled(k))
            .collect::<Option<Vec<_>>>()?;
    }
}

fn calc_operand(input: &mut Input, percent: bool) -> Option<Vec<Arg>> {
    let mut sum = Sum::default();
    match input.next()? {
        Tok::Number { value, .. } => sum.add_term(NUMBER, *value),
        Tok::Percent(n) => sum.add_term(Unit::Percent as usize, *n),
        Tok::Dimension { value, unit } => sum.add_term(Unit::from_name(unit)? as usize, *value),
        Tok::Open('(') => return inner_terms(&mut input.block(), percent),
        Tok::Function(name) if is_calc(name) => return inner_terms(&mut input.block(), percent),
        Tok::Function(name) if math_kind(name).is_some() => {
            let kind = math_kind(name)?;
            let mut block = input.block();
            // One unit throughout folds to a plain sum, as in `calc()`.
            if let Some(s) = block.attempt(|b| {
                let s = math_in_calc(kind, b)?;
                b.at_end().then_some(s)
            }) {
                return Some(vec![Arg::Sum(s)]);
            }
            return Some(vec![Arg::Math(Arc::new(math(kind, &mut block, percent)?))]);
        }
        _ => return None,
    }
    Some(vec![Arg::Sum(sum)])
}

/// The terms inside parentheses or a nested `calc()`, their plain terms
/// added into one sum, so that `(5 - 1) * 24px` is a number times a length.
fn inner_terms(input: &mut Input, percent: bool) -> Option<Vec<Arg>> {
    let terms = calc_terms(input, percent)?;
    if !input.at_end() {
        return None;
    }
    let mut sum = Sum::default();
    let mut out = Vec::new();
    for t in terms {
        match t {
            Arg::Sum(s) => sum.add(&s, 1.0),
            m => out.push(m),
        }
    }
    if sum.used != 0 || out.is_empty() {
        out.insert(0, Arg::Sum(sum));
    }
    Some(out)
}

/// Reads the arguments of a `min()`, `max()` or `clamp()` of lengths
/// (and percentages, with `percent`): `calc()` sums, or functions like
/// it whose arguments are in more than one unit.
fn math(kind: u8, inner: &mut Input, percent: bool) -> Option<Math> {
    let kind = strategy(kind, inner)?;
    let mut args = Vec::new();
    loop {
        let nested = inner.attempt(|i| match i.next()? {
            Tok::Function(name) if is_calc(name) => {
                let m = calc_with_math(&mut i.block(), percent)?;
                matches!(i.peek(), None | Some(Tok::Comma)).then_some(m)
            }
            Tok::Function(name) => {
                let m = math(math_kind(name)?, &mut i.block(), percent)?;
                matches!(i.peek(), None | Some(Tok::Comma)).then_some(m)
            }
            _ => None,
        });
        match nested {
            Some(m) => args.push(Arg::Math(Arc::new(m))),
            None => {
                let sum = calc_sum(inner)?;
                let percent_ok = percent || sum.used & 1 == 0;
                let lengths_only = sum.used & 1 << NUMBER == 0 && sum.used != 0;
                if !(percent_ok && lengths_only) || !sum.amounts.iter().all(|a| a.is_finite()) {
                    return None;
                }
                args.push(Arg::Sum(sum));
            }
        }
        if inner.at_end() {
            break;
        }
        if inner.next() != Some(&Tok::Comma) {
            return None;
        }
    }
    count_ok(kind, args.len()).then_some(Math { kind, args })
}

/// Reads the inside of `calc()`: sums and products of numbers and lengths.
fn calc(input: &mut Input) -> Option<Sum> {
    let sum = calc_sum(input)?;
    (input.at_end() && sum.amounts.iter().all(|a| a.is_finite())).then_some(sum)
}

fn calc_sum(input: &mut Input) -> Option<Sum> {
    let mut sum = calc_product(input)?;
    loop {
        let sign = match input.peek() {
            Some(Tok::Delim('+')) => 1.0,
            Some(Tok::Delim('-')) => -1.0,
            _ => return Some(sum),
        };
        input.next();
        let term = calc_product(input)?;
        if (sum.used & 1 << NUMBER != 0) != (term.used & 1 << NUMBER != 0) {
            return None; // A number plus a length means nothing.
        }
        sum.add(&term, sign);
    }
}

fn calc_product(input: &mut Input) -> Option<Sum> {
    let mut product = calc_value(input)?;
    loop {
        let divide = match input.peek() {
            Some(Tok::Delim('*')) => false,
            Some(Tok::Delim('/')) => true,
            _ => return Some(product),
        };
        input.next();
        let other = calc_value(input)?;
        product = match (product.is_number(), other.is_number(), divide) {
            (_, true, true) if other.amounts[NUMBER] != 0.0 => {
                product.scaled(1.0 / other.amounts[NUMBER])
            }
            (_, true, false) => product.scaled(other.amounts[NUMBER]),
            (true, false, false) => other.scaled(product.amounts[NUMBER]),
            _ => return None,
        };
    }
}

fn calc_value(input: &mut Input) -> Option<Sum> {
    let mut sum = Sum::default();
    match input.next()? {
        Tok::Number { value, .. } => sum.add_term(NUMBER, *value),
        Tok::Percent(n) => sum.add_term(Unit::Percent as usize, *n),
        Tok::Dimension { value, unit } => sum.add_term(Unit::from_name(unit)? as usize, *value),
        Tok::Open('(') => return calc(&mut input.block()),
        Tok::Function(name) if is_calc(name) => return calc(&mut input.block()),
        Tok::Function(name) if math_kind(name).is_some() => {
            return math_in_calc(math_kind(name)?, &mut input.block());
        }
        _ => return None,
    }
    Some(sum)
}

/// A `min()`, `max()` or `clamp()` inside `calc()`, as one sum. That is
/// only possible when its arguments are all in one unit, like `max(0px,
/// 30px)` once `var()`s are filled in.
fn math_in_calc(kind: u8, inner: &mut Input) -> Option<Sum> {
    let kind = strategy(kind, inner)?;
    let mut args = Vec::new();
    loop {
        args.push(calc_sum(inner)?);
        if inner.at_end() {
            break;
        }
        if inner.next() != Some(&Tok::Comma) {
            return None;
        }
    }
    if !count_ok(kind, args.len()) {
        return None;
    }
    let used = args[0].used;
    if used.count_ones() != 1 || args.iter().any(|a| a.used != used) {
        return None;
    }
    let slot = used.trailing_zeros() as usize;
    let math = Math {
        kind,
        args: Vec::new(),
    };
    let mut sum = Sum::default();
    sum.add_term(slot, math.fold(args.iter().map(|a| a.amounts[slot])));
    Some(sum)
}

impl Sum {
    fn add_term(&mut self, slot: usize, amount: f32) {
        self.amounts[slot] += amount;
        self.used |= 1 << slot;
    }

    fn add(&mut self, other: &Sum, sign: f32) {
        for slot in 0..self.amounts.len() {
            self.amounts[slot] += sign * other.amounts[slot];
        }
        self.used |= other.used;
    }

    fn scaled(mut self, by: f32) -> Sum {
        self.amounts.iter_mut().for_each(|a| *a *= by);
        self
    }

    /// Whether this sum is a plain number, with no units.
    pub fn is_number(&self) -> bool {
        self.used == 1 << NUMBER
    }

    /// CSS text, in the order the spec asks for: the number, then the
    /// percentage, then the other units alphabetically.
    fn to_css(&self) -> String {
        format!("calc({})", self.inner_css())
    }

    /// The terms of [`Sum::to_css`] with no `calc()` around them, as
    /// inside `min()`.
    fn inner_css(&self) -> String {
        let mut order: Vec<(usize, &str)> = vec![(NUMBER, ""), (0, "%")];
        let mut units: Vec<(usize, &str)> = (1..NUMBER).map(|u| (u, UNITS[u].1)).collect();
        units.sort_by_key(|u| u.1);
        order.extend(units);
        let mut out = String::new();
        for (slot, name) in order.into_iter().filter(|(s, _)| self.used & 1 << s != 0) {
            let amount = self.amounts[slot];
            if !out.is_empty() {
                out += if amount < 0.0 { " - " } else { " + " };
                out += &num(amount.abs());
            } else {
                out += &num(amount);
            }
            out += name;
        }
        out
    }
}

/// Reads a `font-family` list: names in quotes, names of plain words, and
/// the generic families, separated by commas.
fn families(input: &mut Input) -> Option<Value> {
    let mut list = Vec::new();
    loop {
        let family = match input.next()? {
            Tok::Str(name) => Family::Named(name.boxed()),
            Tok::Ident(first) => {
                let mut words = vec![first.to_string()];
                while let Some(Tok::Ident(word)) = input.peek() {
                    words.push(word.to_string());
                    input.next();
                }
                let generic = GENERIC_FAMILIES
                    .iter()
                    .position(|g| g.eq_ignore_ascii_case(first));
                match generic {
                    Some(g) if words.len() == 1 => Family::Generic(g as u8),
                    // Names that are keywords must be written in quotes.
                    _ if is_reserved(first) => return None,
                    _ => Family::Named(words.join(" ").into()),
                }
            }
            _ => return None,
        };
        list.push(family);
        match input.next() {
            None => return Some(Value::Families(list.into())),
            Some(Tok::Comma) => {}
            Some(_) => return None,
        }
    }
}

/// Words every property gives a meaning, which names cannot use.
const CSS_WIDE: [&str; 7] = [
    "inherit",
    "initial",
    "unset",
    "default",
    "revert",
    "revert-layer",
    "revert-rule",
];

/// Whether a name the page made up is one of [`CSS_WIDE`].
pub(crate) fn is_wide(word: &str) -> bool {
    CSS_WIDE.iter().any(|r| word.eq_ignore_ascii_case(r))
}

/// Words a family name can only use in quotes.
fn is_reserved(word: &str) -> bool {
    is_wide(word)
        || GENERIC_FAMILIES
            .iter()
            .any(|g| word.eq_ignore_ascii_case(g))
}

/// Whether a family name must be written in quotes to be read back the
/// same: when a word is a keyword or not a plain CSS word.
fn needs_quotes(name: &str) -> bool {
    let plain = |word: &str| {
        let ok = |c: char| c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii();
        let start = word.trim_start_matches('-');
        word.chars().all(ok)
            && start.chars().next().is_some_and(|c| !c.is_ascii_digit())
            && word.len() - start.len() < 2
    };
    name.split(' ').any(|w| !plain(w) || is_reserved(w))
}

/// Writes a number the way browsers do: no trailing zeros, and at most
/// six significant digits.
pub(crate) fn num(n: f32) -> String {
    if n == n.trunc() && n.abs() < 1e7 {
        return format!("{}", n as i64);
    }
    let whole_digits = (n.abs().log10().floor() as i32 + 1).max(1);
    let decimals = (6 - whole_digits).max(0) as usize;
    let text = format!("{n:.decimals$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    match text {
        "-0" => "0".to_owned(),
        t => t.to_owned(),
    }
}

/// A cursor over tokens that skips spaces.
#[derive(Clone)]
pub(crate) struct Input<'a> {
    toks: &'a [Tok],
    pos: usize,
}

impl<'a> Input<'a> {
    pub fn new(toks: &'a [Tok]) -> Self {
        Self { toks, pos: 0 }
    }

    pub fn peek(&mut self) -> Option<&'a Tok> {
        while self.toks.get(self.pos) == Some(&Tok::Space) {
            self.pos += 1;
        }
        self.toks.get(self.pos)
    }

    pub fn next(&mut self) -> Option<&'a Tok> {
        let tok = self.peek()?;
        self.pos += 1;
        Some(tok)
    }

    /// The tokens not read yet.
    pub fn rest(&self) -> &'a [Tok] {
        &self.toks[self.pos..]
    }

    pub fn at_end(&mut self) -> bool {
        self.peek().is_none()
    }

    /// Right after a function or opening token: the tokens inside it, up
    /// to its [`Tok::Close`], which is passed.
    pub fn block(&mut self) -> Input<'a> {
        let inner = block_len(&self.toks[self.pos..]);
        let block = Input::new(&self.toks[self.pos..self.pos + inner]);
        self.pos = (self.pos + inner + 1).min(self.toks.len());
        block
    }

    /// Runs `read`; if it fails, goes back to where it started.
    pub fn attempt<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let start = self.pos;
        let out = read(self);
        if out.is_none() {
            self.pos = start;
        }
        out
    }

    /// Reads one of `words`, in any case, and gives its place in the list.
    pub fn try_keyword(&mut self, words: &[&str]) -> Option<u8> {
        self.attempt(|input| match input.next()? {
            Tok::Ident(word) => {
                let place = words.iter().position(|w| w.eq_ignore_ascii_case(word))?;
                Some(place as u8)
            }
            _ => None,
        })
    }
}

/// How many tokens a block holds, given the tokens right after its opener.
pub(crate) fn block_len(toks: &[Tok]) -> usize {
    let mut depth = 0;
    for (i, tok) in toks.iter().enumerate() {
        match tok {
            Tok::Function(_) | Tok::Open(_) => depth += 1,
            Tok::Close if depth == 0 => return i,
            Tok::Close => depth -= 1,
            _ => {}
        }
    }
    toks.len()
}
