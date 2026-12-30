// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The parts of a computed style that layout reads, unpacked once per
//! style record into plain fields.

use crate::text::Font;
use prism_css::{ComputedStyle, Grid, Value, kw};
use std::sync::Arc;

/// A length plus a percentage of something, like `calc(10px + 5%)`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Lp {
    pub px: f32,
    /// A fraction: 0.05 for 5%.
    pub pct: f32,
    /// The least and greatest the length may be, from `min()`, `max()`
    /// or `clamp()` (infinite when unbounded).
    pub lo: f32,
    pub hi: f32,
}

impl Lp {
    pub const ZERO: Lp = Lp::px(0.0);

    pub const fn px(px: f32) -> Lp {
        Lp {
            px,
            pct: 0.0,
            lo: f32::NEG_INFINITY,
            hi: f32::INFINITY,
        }
    }

    /// The length, with percentages of `base`. A percentage of a size that
    /// is not known (NaN) counts as 0.
    pub fn of(self, base: f32) -> f32 {
        let n = if self.pct == 0.0 || base.is_nan() {
            self.px
        } else {
            self.px + self.pct * base
        };
        // Only `min()`, `max()` and `clamp()` with a percentage have
        // bounds, and those have a percentage too.
        if self.pct == 0.0 || (self.lo == f32::NEG_INFINITY && self.hi == f32::INFINITY) {
            return n;
        }
        n.min(self.hi).max(self.lo)
    }

    /// Whether it has a percentage, `0%` included (a negative zero).
    pub fn has_pct(self) -> bool {
        self.pct != 0.0 || self.pct.is_sign_negative()
    }

    pub(crate) fn value(v: &Value) -> Option<Lp> {
        Some(match v {
            Value::Px(px) => Lp::px(*px),
            // `0%` keeps a (negative) zero, so it still reads as a
            // percentage: of a size that is not known, it is no size.
            Value::Percent(p) => Lp {
                pct: if *p == 0.0 { -0.0 } else { p / 100.0 },
                ..Lp::ZERO
            },
            Value::PxPercent(px, p) => Lp {
                px: *px,
                pct: p / 100.0,
                ..Lp::ZERO
            },
            Value::Clamped(px, p, lo, hi) => Lp {
                px: *px,
                pct: p / 100.0,
                lo: *lo,
                hi: *hi,
            },
            Value::Number(n) => Lp::px(*n),
            _ => return None,
        })
    }
}

/// A `width`, `height`, `min-*`, `max-*` or `flex-basis`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    Auto,
    /// `none`, for `max-*`.
    None,
    Lp(Lp),
    MinContent,
    MaxContent,
    FitContent,
    /// Fills the containing block, margins included.
    Stretch,
    /// `flex-basis: content`.
    Content,
}

impl Size {
    /// The size against a containing block size of `base`, if it is
    /// definite there: a percentage of an unknown (NaN) size is not.
    pub fn definite(self, base: f32) -> Option<f32> {
        match self {
            Size::Lp(lp) if !lp.has_pct() || !base.is_nan() => Some(lp.of(base)),
            _ => None,
        }
    }

    /// `width`-like values: `words` is the keyword order of the property,
    /// whose first word is `auto` or `none`.
    fn from(v: &Value, first: Size, words: &[Size]) -> Size {
        match v {
            Value::Keyword(0) => first,
            Value::Keyword(k) => words.get(*k as usize - 1).copied().unwrap_or(first),
            v => Lp::value(v).map_or(first, Size::Lp),
        }
    }
}

const SIZE_WORDS: [Size; 4] = [
    Size::MinContent,
    Size::MaxContent,
    Size::FitContent,
    Size::Stretch,
];
const BASIS_WORDS: [Size; 4] = [
    Size::Content,
    Size::MinContent,
    Size::MaxContent,
    Size::FitContent,
];

/// How a box sits among its neighbours and lays out what is inside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    None,
    Contents,
    Inline,
    /// A block container: `block`, `inline-block`, `flow-root`, `list-item`.
    Block,
    Flex,
    Grid,
    Table,
    RowGroup,
    Row,
    Cell,
    Caption,
    /// `table-column` and `table-column-group`: no boxes of their own.
    Column,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

/// A side of a float, or the sides a `clear` clears.
pub const LEFT: u8 = 1;
pub const RIGHT: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
    Center,
    Stretch,
    Baseline,
    LastBaseline,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    /// `normal`, and `auto` where it means the parent's choice.
    Normal,
    Auto,
    Left,
    Right,
    /// `flex-start` and `flex-end`: follow `flex-direction`.
    FlexStart,
    FlexEnd,
    /// `legacy`, the starting `justify-items`. (`self-start` and `self-end`
    /// read as start and end; a grid flips them for an item whose direction
    /// differs, see [`SELF_JUSTIFY_SELF`].)
    Legacy,
}

/// `align-content` says `unsafe`.
pub const UNSAFE_CONTENT: u16 = 1;
/// `align-self` says `unsafe`.
pub const UNSAFE_SELF: u16 = 2;
/// `justify-self` says `unsafe`.
pub const UNSAFE_JUSTIFY: u16 = 4;
/// `align-content` says `safe`.
pub const SAFE_CONTENT: u16 = 8;
/// `justify-content` says `safe`.
pub const SAFE_JUSTIFY_CONTENT: u16 = 16;
/// `justify-items` says `self-start` or `self-end`, which follow each
/// item's own direction rather than the container's.
pub const SELF_JUSTIFY_ITEMS: u16 = 32;
/// `justify-self` says `self-start` or `self-end`.
pub const SELF_JUSTIFY_SELF: u16 = 64;
/// `align-items` says `safe`: an item too big for its area keeps to the
/// start instead of spilling over both edges.
pub const SAFE_ITEMS: u16 = 128;
/// `align-self` says `safe`.
pub const SAFE_SELF: u16 = 256;
/// `justify-items` says `safe`.
pub const SAFE_JUSTIFY_ITEMS: u16 = 512;
/// `justify-self` says `safe`.
pub const SAFE_JUSTIFY_SELF: u16 = 1024;

/// `bit` if the alignment value `v` is `self-start` or `self-end` by the
/// property's keyword names `words`, else 0.
fn self_bit(v: &Value, words: &[&str], bit: u16) -> u16 {
    match v {
        Value::Keyword(k)
            if matches!(
                words.get((*k & 63) as usize),
                Some(&("self-start" | "self-end"))
            ) =>
        {
            bit
        }
        _ => 0,
    }
}

/// `bit` if the alignment value `v` says `unsafe`, else 0.
fn unsafe_bit(v: &Value, bit: u16) -> u16 {
    flag_bit(v, prism_css::UNSAFE, bit)
}

/// `bit` if the alignment value `v` has the keyword flag `flag`, else 0.
fn flag_bit(v: &Value, flag: u8, bit: u16) -> u16 {
    match v {
        Value::Keyword(k) if k & flag != 0 => bit,
        _ => 0,
    }
}

/// Turns an `align-*` / `justify-*` keyword (without the `safe` and
/// `unsafe` bits) into an [`Align`], by the property's keyword names.
fn align(v: &Value, words: &[&str]) -> Align {
    let Value::Keyword(k) = v else {
        return Align::Normal;
    };
    match words.get((*k & 63) as usize).copied().unwrap_or("normal") {
        "auto" => Align::Auto,
        "stretch" => Align::Stretch,
        "baseline" => Align::Baseline,
        "last baseline" => Align::LastBaseline,
        "center" | "legacy center" => Align::Center,
        "start" | "self-start" => Align::Start,
        "end" | "self-end" => Align::End,
        // `flex-start` is the old name of `flow-start`, and reads as it.
        "flow-start" => Align::FlexStart,
        "flow-end" => Align::FlexEnd,
        "left" | "legacy left" => Align::Left,
        "right" | "legacy right" => Align::Right,
        "space-between" => Align::SpaceBetween,
        "space-around" => Align::SpaceAround,
        "space-evenly" => Align::SpaceEvenly,
        "legacy" => Align::Legacy,
        _ => Align::Normal,
    }
}

// The keyword lists of the alignment properties, as in properties.txt.
const ITEMS: [&str; 11] = [
    "normal",
    "stretch",
    "baseline",
    "last baseline",
    "center",
    "start",
    "end",
    "self-start",
    "self-end",
    "flow-start",
    "flow-end",
];
const SELF: [&str; 12] = [
    "auto",
    "normal",
    "stretch",
    "baseline",
    "last baseline",
    "center",
    "start",
    "end",
    "self-start",
    "self-end",
    "flow-start",
    "flow-end",
];
const JUSTIFY_ITEMS: [&str; 17] = [
    "normal",
    "stretch",
    "baseline",
    "last baseline",
    "center",
    "start",
    "end",
    "self-start",
    "self-end",
    "flow-start",
    "flow-end",
    "left",
    "right",
    "legacy",
    "legacy left",
    "legacy right",
    "legacy center",
];
const JUSTIFY_SELF: [&str; 14] = [
    "auto",
    "normal",
    "stretch",
    "baseline",
    "last baseline",
    "center",
    "start",
    "end",
    "self-start",
    "self-end",
    "flow-start",
    "flow-end",
    "left",
    "right",
];
const CONTENT: [&str; 12] = [
    "normal",
    "baseline",
    "last baseline",
    "space-between",
    "space-around",
    "space-evenly",
    "stretch",
    "center",
    "start",
    "end",
    "flow-start",
    "flow-end",
];
const JUSTIFY_CONTENT: [&str; 12] = [
    "normal",
    "space-between",
    "space-around",
    "space-evenly",
    "stretch",
    "center",
    "start",
    "end",
    "flow-start",
    "flow-end",
    "left",
    "right",
];

/// `vertical-align`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VAlign {
    Baseline,
    Sub,
    Super,
    TextTop,
    TextBottom,
    Middle,
    Top,
    Bottom,
    /// Raised by a length, or a percentage of the line height.
    Shift(Lp),
}

/// `line-height`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    Normal,
    Number(f32),
    Px(f32),
}

/// `text-wrap-style`: which lines are evened out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvenLines {
    No,
    /// `balance`: all lines, about as long as each other.
    All,
    /// `pretty`: the last four, when one short word is left on the last.
    Last,
}

/// What `white-space` says about spaces and line breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    /// Runs of spaces become one.
    pub collapse: bool,
    /// Newlines become spaces.
    pub join_lines: bool,
    /// Lines may wrap.
    pub wrap: bool,
}

/// Everything layout reads from one element's style.
#[derive(Debug, Clone)]
pub struct BoxStyle {
    /// The whole computed style, for paint. Anonymous boxes keep their
    /// parent's.
    pub css: Arc<ComputedStyle>,
    pub display: Display,
    /// Whether the box sits in a line (`inline-block`, `inline-flex`...)
    /// rather than on its own.
    pub inline: bool,
    pub list_item: bool,
    /// `-webkit-line-clamp` on a vertical `-webkit-box`: how many lines
    /// the box is as tall as (0 for no limit).
    pub line_clamp: u32,
    /// Whether lines are evened out.
    pub even_lines: EvenLines,
    /// `column-count` (0 for `auto`) and `column-width` (NaN for `auto`):
    /// a block that sets either lays its children out in columns.
    pub columns: (u32, f32),
    /// A size container (`container-type`): 1 when its content counts for
    /// nothing in its width, 2 in its height too.
    pub container: u8,
    /// Layout containment (`contain: layout`, `content` or `strict`): the
    /// box keeps everything in, and has no baseline.
    pub contains_layout: bool,
    /// Paint containment: nothing shows outside the box.
    pub contains_paint: bool,
    /// Margins and floats stay in: a size container, layout or paint
    /// containment (but not `contain: size` by itself).
    pub contains_flow: bool,
    /// `text-box-trim`: bit 1 cuts the room above the first line's text,
    /// bit 2 the room below the last one's.
    pub text_trim: u8,
    /// `text-box-edge`: which lines of the font to cut to.
    pub text_edge: u8,
    /// `content-visibility`: 0 for `visible`, 1 for `auto`, 2 for
    /// `hidden`. Off screen (`auto`) or always (`hidden`), the box is as
    /// big as [`BoxStyle::intrinsic_size`] says, whatever is inside it.
    pub content_visibility: u8,
    /// `contain-intrinsic-size`'s width and height in pixels, NaN for `none`
    /// (an `auto` before a length is let go: PRISM remembers no sizes).
    pub intrinsic_size: [f32; 2],
    /// The font size, for a column gap of `normal` (1em).
    pub font_size: f32,
    pub position: Position,
    /// Has a `transform`, which makes the box the containing block of the
    /// absolute and fixed boxes inside it, as a positioned box is.
    pub holds_fixed: bool,
    /// [`LEFT`], [`RIGHT`] or 0.
    pub float: u8,
    /// [`LEFT`] | [`RIGHT`], or 0.
    pub clear: u8,
    pub width: Size,
    pub height: Size,
    pub min_width: Size,
    pub min_height: Size,
    pub max_width: Size,
    pub max_height: Size,
    /// `aspect-ratio`: width over height, and whether `auto` came with it
    /// (then a replaced element's own ratio wins).
    pub ratio: Option<(f32, bool)>,
    /// Top, right, bottom, left. `None` is `auto`.
    pub margin: [Option<Lp>; 4],
    pub padding: [Lp; 4],
    /// Border widths, 0 where the style is `none` or `hidden`.
    pub border: [f32; 4],
    pub inset: [Option<Lp>; 4],
    pub border_box: bool,
    /// `overflow` is not `visible` (on either axis).
    pub clips: bool,
    /// The box scrolls (`overflow` is `hidden`, `scroll` or `auto`) along
    /// x and along y; `clip` cuts off the content without scrolling.
    pub scrolls: [bool; 2],
    pub font: Font,
    pub line_height: LineHeight,
    pub text_align: u8,
    pub space: Space,
    pub rtl: bool,
    pub vertical_align: VAlign,
    pub text_indent: Lp,
    pub letter_spacing: f32,
    pub word_spacing: Lp,
    pub text_transform: u8,
    /// `overflow-wrap: anywhere` or `break-word`, or `word-break:
    /// break-word`: a word too long for its line may break anywhere.
    pub break_anywhere: bool,
    /// Those breaks count toward its min-content width too: not for
    /// `overflow-wrap: break-word` (CSS Text 3, section 5.4).
    pub break_min: bool,
    /// `word-break: break-all`.
    pub break_all: bool,
    /// `word-break: keep-all`.
    pub keep_all: bool,
    pub list_style_type: u8,
    pub list_inside: bool,
    // Flex
    pub flex_direction: u8,
    pub flex_wrap: u8,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Size,
    pub order: i32,
    pub justify_content: Align,
    pub align_content: Align,
    /// Which alignments say `unsafe`, so content may move past the start
    /// edge: [`UNSAFE_CONTENT`], [`UNSAFE_SELF`] and [`UNSAFE_JUSTIFY`].
    pub unsafe_align: u16,
    pub align_items: Align,
    pub align_self: Align,
    pub justify_items: Align,
    pub justify_self: Align,
    /// `row-gap` and `column-gap`; `None` is `normal`.
    pub row_gap: Option<Lp>,
    pub column_gap: Option<Lp>,
    // Grid
    pub grid_columns: Option<Arc<Grid>>,
    pub grid_rows: Option<Arc<Grid>>,
    pub grid_auto_columns: Option<Arc<Grid>>,
    pub grid_auto_rows: Option<Arc<Grid>>,
    pub grid_auto_flow: u8,
    /// `grid-template-areas`, if any.
    pub grid_areas: Option<Arc<Grid>>,
    /// Row start, row end, column start, column end. `None` is `auto`.
    pub grid_lines: [Option<Arc<Grid>>; 4],
    // Tables
    pub border_collapse: bool,
    /// Across and down.
    pub border_spacing: [f32; 2],
    pub fixed_table: bool,
    pub caption_bottom: bool,
    pub visible: bool,
    /// `writing-mode`: 0 for horizontal, else [`crate::vertical::LR`] or
    /// [`crate::vertical::RL`].
    pub vertical: u8,
}

/// Whether a style is a `-webkit-box` laid out top to bottom.
fn vertical_box(c: &ComputedStyle) -> bool {
    matches!(
        kw(c.display()),
        kw::display::_WEBKIT_BOX | kw::display::_WEBKIT_INLINE_BOX
    ) && matches!(
        kw(c.webkit_box_orient()),
        kw::webkit_box_orient::VERTICAL | kw::webkit_box_orient::BLOCK_AXIS
    )
}

fn kw(v: &Value) -> u8 {
    match v {
        Value::Keyword(k) => *k,
        _ => 0,
    }
}

fn number(v: &Value, default: f32) -> f32 {
    match v {
        Value::Number(n) | Value::Px(n) => *n,
        _ => default,
    }
}

fn grid(v: &Value) -> Option<Arc<Grid>> {
    match v {
        Value::Grid(g) => Some(g.clone()),
        _ => None,
    }
}

fn gap(v: &Value) -> Option<Lp> {
    match v {
        Value::Keyword(_) => None,
        v => Lp::value(v),
    }
}

/// What `display` keyword `k` means: the box kind, whether it is
/// inline-level, and whether it is a list item.
fn display(k: u8) -> (Display, bool, bool) {
    use kw::display as d;
    match k {
        d::INLINE | d::RUBY | d::RUBY_BASE | d::RUBY_TEXT => (Display::Inline, true, false),
        d::BLOCK | d::FLOW_ROOT | d::RUN_IN | d::BLOCK_RUBY | d::RUN_IN_RUBY => {
            (Display::Block, false, false)
        }
        d::INLINE_BLOCK => (Display::Block, true, false),
        d::LIST_ITEM | d::FLOW_ROOT_LIST_ITEM | d::RUN_IN_LIST_ITEM => {
            (Display::Block, false, true)
        }
        d::INLINE_LIST_ITEM => (Display::Inline, true, true),
        d::INLINE_FLOW_ROOT_LIST_ITEM => (Display::Block, true, true),
        d::TABLE => (Display::Table, false, false),
        d::INLINE_TABLE => (Display::Table, true, false),
        d::TABLE_ROW_GROUP | d::TABLE_HEADER_GROUP | d::TABLE_FOOTER_GROUP => {
            (Display::RowGroup, false, false)
        }
        d::TABLE_ROW => (Display::Row, false, false),
        d::TABLE_CELL => (Display::Cell, false, false),
        d::TABLE_CAPTION => (Display::Caption, false, false),
        d::TABLE_COLUMN | d::TABLE_COLUMN_GROUP => (Display::Column, false, false),
        d::FLEX => (Display::Flex, false, false),
        d::INLINE_FLEX => (Display::Flex, true, false),
        d::GRID => (Display::Grid, false, false),
        d::INLINE_GRID => (Display::Grid, true, false),
        d::CONTENTS => (Display::Contents, false, false),
        _ => (Display::None, false, false),
    }
}

impl BoxStyle {
    pub fn new(css: Arc<ComputedStyle>) -> BoxStyle {
        let c = &*css;
        let (disp, inline, list_item) = match kw(c.display()) {
            // The old flexible box: a row of items, or with a vertical
            // orient, a block whose lines `-webkit-line-clamp` may cut,
            // as Chrome lays it out now.
            k @ (kw::display::_WEBKIT_BOX | kw::display::_WEBKIT_INLINE_BOX) => {
                let inline = k == kw::display::_WEBKIT_INLINE_BOX;
                match vertical_box(c) {
                    true => (Display::Block, inline, false),
                    false => (Display::Flex, inline, false),
                }
            }
            k => display(k),
        };
        // `contain` does nothing on a box that is part of a line.
        use kw::contain as is;
        let contain = if disp == Display::Inline {
            0
        } else {
            kw(c.contain())
        };
        let contains = |kinds: u8| contain & kinds != 0;
        let line_clamp = match (c.webkit_line_clamp(), vertical_box(c)) {
            (Value::Number(n), true) if *n >= 1.0 => *n as u32,
            _ => 0,
        };
        let border = |style: &Value, width: &Value| match kw(style) {
            // none, hidden
            0 | 1 => 0.0,
            _ => number(width, 0.0),
        };
        let lp = |v: &Value| Lp::value(v).unwrap_or(Lp::ZERO);
        let auto = |v: &Value| match v {
            Value::Keyword(_) => None,
            v => Lp::value(v),
        };
        let size = |v: &Value| Size::from(v, Size::Auto, &SIZE_WORDS);
        let max = |v: &Value| Size::from(v, Size::None, &SIZE_WORDS);
        let space = {
            use kw::white_space_collapse as w;
            let kept = kw(c.white_space_collapse());
            Space {
                collapse: matches!(kept, w::COLLAPSE | w::PRESERVE_BREAKS),
                join_lines: matches!(kept, w::COLLAPSE | w::PRESERVE_SPACES),
                wrap: kw(c.text_wrap_mode()) == kw::text_wrap_mode::WRAP,
            }
        };
        let families = match c.font_family() {
            Value::Families(f) => f.clone(),
            _ => Arc::from([]),
        };
        let size_px = c.font_size_px();
        let wb = kw(c.word_break());
        let ow = kw(c.overflow_wrap());
        let lines = |v: &Value| match v {
            Value::Grid(g) => Some(g.clone()),
            _ => None,
        };
        BoxStyle {
            display: disp,
            inline,
            list_item,
            line_clamp,
            even_lines: match kw(c.text_wrap_style()) {
                kw::text_wrap_style::BALANCE => EvenLines::All,
                kw::text_wrap_style::PRETTY => EvenLines::Last,
                _ => EvenLines::No,
            },
            columns: (
                match c.column_count() {
                    Value::Number(n) if *n >= 1.0 => *n as u32,
                    _ => 0,
                },
                match c.column_width() {
                    Value::Px(n) => *n,
                    _ => f32::NAN,
                },
            ),
            container: match kw(c.container_type()) {
                kw::container_type::SIZE => 2,
                _ if contains(is::STRICT | is::SIZE) => 2,
                kw::container_type::INLINE_SIZE => 1,
                _ if contains(is::INLINE_SIZE) => 1,
                _ => 0,
            },
            contains_layout: contains(is::STRICT | is::CONTENT | is::LAYOUT),
            contains_paint: contains(is::STRICT | is::CONTENT | is::PAINT),
            contains_flow: contains(is::STRICT | is::CONTENT | is::LAYOUT | is::PAINT)
                || matches!(
                    kw(c.container_type()),
                    kw::container_type::INLINE_SIZE | kw::container_type::SIZE
                ),
            text_trim: kw(c.text_box_trim()),
            text_edge: kw(c.text_box_edge()),
            content_visibility: match c.content_visibility() {
                Value::Keyword(k) => *k,
                _ => 0,
            },
            intrinsic_size: prism_css::intrinsic_sides(c.contain_intrinsic_size()).map(
                |v| match v {
                    Value::Px(n) => *n,
                    Value::List(l) => match l.last() {
                        Some(Value::Px(n)) => *n,
                        _ => f32::NAN,
                    },
                    _ => f32::NAN,
                },
            ),
            font_size: number(c.font_size(), 16.0),
            holds_fixed: matches!(c.transform(), Value::Transform(_))
                || contains(is::STRICT | is::CONTENT | is::LAYOUT | is::PAINT),
            position: match kw(c.position()) {
                kw::position::RELATIVE => Position::Relative,
                kw::position::ABSOLUTE => Position::Absolute,
                kw::position::FIXED => Position::Fixed,
                kw::position::STICKY => Position::Sticky,
                _ => Position::Static,
            },
            float: match kw(c.float()) {
                kw::float::LEFT | kw::float::INLINE_START => LEFT,
                kw::float::RIGHT | kw::float::INLINE_END => RIGHT,
                _ => 0,
            },
            clear: match kw(c.clear()) {
                kw::clear::LEFT | kw::clear::INLINE_START => LEFT,
                kw::clear::RIGHT | kw::clear::INLINE_END => RIGHT,
                kw::clear::BOTH => LEFT | RIGHT,
                _ => 0,
            },
            width: size(c.width()),
            height: size(c.height()),
            min_width: size(c.min_width()),
            min_height: size(c.min_height()),
            max_width: max(c.max_width()),
            max_height: max(c.max_height()),
            ratio: match c.aspect_ratio() {
                Value::List(parts) => {
                    let n = parts.len();
                    let (w, h) = (number(&parts[n - 2], 0.0), number(&parts[n - 1], 0.0));
                    (w > 0.0 && h > 0.0).then_some((w / h, n == 3))
                }
                _ => None,
            },
            margin: [
                auto(c.margin_top()),
                auto(c.margin_right()),
                auto(c.margin_bottom()),
                auto(c.margin_left()),
            ],
            padding: [
                lp(c.padding_top()),
                lp(c.padding_right()),
                lp(c.padding_bottom()),
                lp(c.padding_left()),
            ],
            border: [
                border(c.border_top_style(), c.border_top_width()),
                border(c.border_right_style(), c.border_right_width()),
                border(c.border_bottom_style(), c.border_bottom_width()),
                border(c.border_left_style(), c.border_left_width()),
            ],
            inset: [
                auto(c.top()),
                auto(c.right()),
                auto(c.bottom()),
                auto(c.left()),
            ],
            border_box: kw(c.box_sizing()) == kw::box_sizing::BORDER_BOX,
            clips: kw(c.overflow_x()) != kw::overflow_x::VISIBLE
                || kw(c.overflow_y()) != kw::overflow_y::VISIBLE,
            scrolls: [
                !matches!(
                    kw(c.overflow_x()),
                    kw::overflow_x::VISIBLE | kw::overflow_x::CLIP
                ),
                !matches!(
                    kw(c.overflow_y()),
                    kw::overflow_y::VISIBLE | kw::overflow_y::CLIP
                ),
            ],
            font: Font {
                families,
                size: size_px,
                weight: number(c.font_weight(), 400.0),
                italic: kw(c.font_style()) != 0,
                axes: match c.font_variation_settings() {
                    Value::Ident(axes) => Some((&**axes).into()),
                    _ => None,
                },
            },
            line_height: match c.line_height() {
                Value::Number(n) => LineHeight::Number(*n),
                Value::Px(px) => LineHeight::Px(*px),
                _ => LineHeight::Normal,
            },
            text_align: kw(c.text_align()),
            space,
            rtl: kw(c.direction()) == kw::direction::RTL,
            vertical: crate::vertical::mode(kw(c.writing_mode())),
            vertical_align: match c.vertical_align() {
                Value::Keyword(k) => {
                    use kw::vertical_align as v;
                    match *k {
                        v::SUB => VAlign::Sub,
                        v::SUPER => VAlign::Super,
                        v::TEXT_TOP => VAlign::TextTop,
                        v::TEXT_BOTTOM => VAlign::TextBottom,
                        v::MIDDLE => VAlign::Middle,
                        v::TOP => VAlign::Top,
                        v::BOTTOM => VAlign::Bottom,
                        _ => VAlign::Baseline,
                    }
                }
                v => VAlign::Shift(lp(v)),
            },
            text_indent: lp(c.text_indent()),
            letter_spacing: auto(c.letter_spacing()).map_or(0.0, |l| l.of(size_px)),
            word_spacing: auto(c.word_spacing()).unwrap_or(Lp::ZERO),
            text_transform: kw(c.text_transform()),
            // Text that may not wrap (`white-space: pre` or `nowrap`)
            // breaks nowhere, whatever `word-break` and `overflow-wrap` say.
            break_anywhere: space.wrap
                && (ow != kw::overflow_wrap::NORMAL || wb == kw::word_break::BREAK_WORD),
            break_min: space.wrap
                && (ow == kw::overflow_wrap::ANYWHERE || wb == kw::word_break::BREAK_WORD),
            break_all: space.wrap && wb == kw::word_break::BREAK_ALL,
            keep_all: wb == kw::word_break::KEEP_ALL,
            list_style_type: kw(c.list_style_type()),
            list_inside: kw(c.list_style_position()) == kw::list_style_position::INSIDE,
            flex_direction: kw(c.flex_direction()),
            flex_wrap: kw(c.flex_wrap()),
            flex_grow: number(c.flex_grow(), 0.0),
            flex_shrink: number(c.flex_shrink(), 1.0),
            flex_basis: Size::from(c.flex_basis(), Size::Auto, &BASIS_WORDS),
            order: number(c.order(), 0.0) as i32,
            justify_content: align(c.justify_content(), &JUSTIFY_CONTENT),
            align_content: align(c.align_content(), &CONTENT),
            unsafe_align: unsafe_bit(c.align_content(), UNSAFE_CONTENT)
                | unsafe_bit(c.align_self(), UNSAFE_SELF)
                | unsafe_bit(c.justify_self(), UNSAFE_JUSTIFY)
                | flag_bit(c.align_content(), prism_css::SAFE, SAFE_CONTENT)
                | flag_bit(c.justify_content(), prism_css::SAFE, SAFE_JUSTIFY_CONTENT)
                | self_bit(c.justify_items(), &JUSTIFY_ITEMS, SELF_JUSTIFY_ITEMS)
                | self_bit(c.justify_self(), &JUSTIFY_SELF, SELF_JUSTIFY_SELF)
                | flag_bit(c.align_items(), prism_css::SAFE, SAFE_ITEMS)
                | flag_bit(c.align_self(), prism_css::SAFE, SAFE_SELF)
                | flag_bit(c.justify_items(), prism_css::SAFE, SAFE_JUSTIFY_ITEMS)
                | flag_bit(c.justify_self(), prism_css::SAFE, SAFE_JUSTIFY_SELF),
            align_items: align(c.align_items(), &ITEMS),
            align_self: align(c.align_self(), &SELF),
            justify_items: align(c.justify_items(), &JUSTIFY_ITEMS),
            justify_self: align(c.justify_self(), &JUSTIFY_SELF),
            row_gap: gap(c.row_gap()),
            column_gap: gap(c.column_gap()),
            grid_columns: grid(c.grid_template_columns()),
            grid_rows: grid(c.grid_template_rows()),
            grid_auto_columns: grid(c.grid_auto_columns()),
            grid_auto_rows: grid(c.grid_auto_rows()),
            grid_auto_flow: kw(c.grid_auto_flow()),
            grid_areas: grid(c.grid_template_areas()),
            grid_lines: [
                lines(c.grid_row_start()),
                lines(c.grid_row_end()),
                lines(c.grid_column_start()),
                lines(c.grid_column_end()),
            ],
            border_collapse: kw(c.border_collapse()) == kw::border_collapse::COLLAPSE,
            border_spacing: match c.border_spacing() {
                Value::List(l) if l.len() == 2 => [number(&l[0], 0.0), number(&l[1], 0.0)],
                _ => [0.0; 2],
            },
            fixed_table: kw(c.table_layout()) == kw::table_layout::FIXED,
            caption_bottom: kw(c.caption_side()) == kw::caption_side::BOTTOM,
            visible: kw(c.visibility()) == kw::visibility::VISIBLE,
            css,
        }
    }

    /// The style of an anonymous box inside `parent`: the parent's
    /// inherited properties, and initial values for the rest.
    pub fn anonymous(parent: &BoxStyle, display: Display) -> BoxStyle {
        BoxStyle {
            css: parent.css.clone(),
            display,
            inline: false,
            list_item: false,
            line_clamp: 0,
            even_lines: EvenLines::No,
            columns: (0, f32::NAN),
            container: 0,
            contains_layout: false,
            contains_paint: false,
            contains_flow: false,
            text_trim: 0,
            content_visibility: 0,
            intrinsic_size: [f32::NAN; 2],
            font_size: parent.font_size,
            holds_fixed: false,
            position: Position::Static,
            float: 0,
            clear: 0,
            width: Size::Auto,
            height: Size::Auto,
            min_width: Size::Auto,
            min_height: Size::Auto,
            max_width: Size::None,
            max_height: Size::None,
            margin: [Some(Lp::ZERO); 4],
            padding: [Lp::ZERO; 4],
            border: [0.0; 4],
            inset: [None; 4],
            border_box: false,
            clips: false,
            scrolls: [false; 2],
            font: parent.font.clone(),
            vertical_align: VAlign::Baseline,
            flex_direction: 0,
            flex_wrap: 0,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Size::Auto,
            order: 0,
            justify_content: Align::Normal,
            align_content: Align::Normal,
            unsafe_align: 0,
            align_items: Align::Normal,
            align_self: Align::Auto,
            justify_items: Align::Legacy,
            justify_self: Align::Auto,
            row_gap: None,
            column_gap: None,
            grid_columns: None,
            grid_rows: None,
            grid_auto_columns: None,
            grid_auto_rows: None,
            grid_auto_flow: 0,
            grid_areas: None,
            grid_lines: [None, None, None, None],
            fixed_table: false,
            caption_bottom: parent.caption_bottom,
            // `aspect-ratio` is not inherited: a box made to hold its
            // parent's text keeps no ratio of its own.
            ratio: None,
            ..parent.clone()
        }
    }

    /// Whether the box is taken out of the flow: floated or positioned
    /// absolutely.
    pub fn out_of_flow(&self) -> bool {
        self.float != 0 || self.absolute()
    }

    pub fn absolute(&self) -> bool {
        matches!(self.position, Position::Absolute | Position::Fixed)
    }

    /// The used line height in pixels, given the font's natural one.
    pub fn line_height_px(&self, normal: f32) -> f32 {
        match self.line_height {
            LineHeight::Normal => normal,
            LineHeight::Number(n) => n * self.font.size,
            LineHeight::Px(px) => px,
        }
    }

    /// Whether the flex main axis is vertical.
    pub fn column(&self) -> bool {
        matches!(
            self.flex_direction,
            kw::flex_direction::COLUMN | kw::flex_direction::COLUMN_REVERSE
        )
    }

    pub fn main_reverse(&self) -> bool {
        matches!(
            self.flex_direction,
            kw::flex_direction::ROW_REVERSE | kw::flex_direction::COLUMN_REVERSE
        )
    }
}
