// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Computed styles: the final value of every property for one element.

use crate::anim;
use crate::color::Color;
use crate::props::{COUNT, Name, Prop, kw, lookup};
use crate::shorthand;
use crate::values::{Cx, Family, Fonts, Unit, Value, Wide, num};
use crate::vars::{self, Custom, Customs};
use prism_core::Map;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};

/// Every property's computed value for one element. Many elements can
/// share one record; the Tiny DOM's style column says which record each
/// node uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputedStyle {
    /// The first [`COMMON`] properties.
    values: [Value; COMMON],
    /// The rest, which few elements set: those that leave them all at
    /// their initial values share [`INITIAL_RARE`].
    rare: Arc<Rare>,
    /// Whether a property that is not inherited took its parent's value
    /// through `inherit`. If so, a change to the parent's not-inherited
    /// values must restyle this element too.
    pub(crate) borrows_parent: bool,
    /// Custom properties (`--name: value`), if any are set.
    pub(crate) customs: Option<Arc<Customs>>,
    /// If the font size comes from a size word (`medium`, `small`...),
    /// maybe scaled by `em`s or `larger`: the word's number ([`NO_WORD`]
    /// if not) and the scale's bits. Browsers make those sizes smaller for
    /// monospace. Two plain fields beside `borrows_parent`, not an
    /// `Option`, so the three share eight bytes in every record.
    word: u8,
    word_scale: u32,
    /// Taken out of the flow from an inline-level `display`, which a
    /// static position still follows. In the same eight bytes as `word`.
    was_inline: bool,
}

/// How many properties every record holds itself. The rows of
/// `properties.txt` from `grid-template-columns` on, all of them not
/// inherited, are kept apart.
const COMMON: usize = Prop::GridTemplateColumns as usize;

type Rare = [Value; COUNT - COMMON];

/// The computed initial values of the rare properties. None of them
/// depends on the element or the page.
static INITIAL_RARE: LazyLock<Arc<Rare>> = LazyLock::new(|| {
    let specified = ComputedStyle::specified();
    let cx = Cx {
        parent: &specified,
        parent_font_size: 16.0,
        font_size: 16.0,
        line_height: 0.0,
        root_font_size: 16.0,
        viewport: (0.0, 0.0),
        container: (f32::NAN, f32::NAN),
        color: Color::BLACK,
        keyframes: &Map::default(),
        fonts: None,
        face: (None, 400.0, false),
    };
    Arc::new(std::array::from_fn(|i| {
        let prop = Prop::ALL[COMMON + i];
        prop.info().ty.compute(prop.initial(), &cx)
    }))
});

/// [`ComputedStyle`]'s word when its font size comes from no size word.
const NO_WORD: u8 = u8::MAX;

impl Hash for ComputedStyle {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.values.hash(h);
        // Records with only initial values always share the one block.
        if !Arc::ptr_eq(&self.rare, &INITIAL_RARE) {
            self.rare.hash(h);
        }
    }
}

/// What every element's style can depend on besides its parent.
#[derive(Debug, Clone)]
pub(crate) struct Env {
    pub root_font_size: f32,
    pub viewport: (f32, f32),
    /// The page's `@keyframes` rules, by name.
    pub keyframes: Arc<Map<Box<str>, Arc<anim::Rule>>>,
    /// The custom properties the page's `@property` rules register.
    pub registered: Arc<vars::Registered>,
    pub fonts: Option<AnyFonts>,
}

/// The fonts a styler was given.
#[derive(Clone)]
pub(crate) struct AnyFonts(pub Arc<dyn Fonts>);

impl std::fmt::Debug for AnyFonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AnyFonts")
    }
}

impl ComputedStyle {
    /// The size word the font size comes from and its scale's bits.
    fn font_word(&self) -> Option<(u8, u32)> {
        (self.word != NO_WORD).then_some((self.word, self.word_scale))
    }

    fn set_font_word(&mut self, word: Option<(u8, u32)>) {
        (self.word, self.word_scale) = word.unwrap_or((NO_WORD, 0));
    }

    /// Whether the box was inline-level before being taken out of the
    /// flow (an absolute `span`): its static position stays on its line.
    pub fn was_inline(&self) -> bool {
        self.was_inline
    }

    #[inline]
    pub fn get(&self, prop: Prop) -> &Value {
        match (prop as usize).checked_sub(COMMON) {
            None => &self.values[prop as usize],
            Some(i) => &self.rare[i],
        }
    }

    /// Whether no rule set the element's `transform-origin`: shapes inside
    /// an svg then turn around their viewport's corner, not the middle.
    pub fn default_transform_origin(&self) -> bool {
        const AT: usize = Prop::TransformOrigin as usize - COMMON;
        match (&self.rare[AT], &INITIAL_RARE[AT]) {
            // The initial value is one list that every style shares.
            (Value::List(own), Value::List(initial)) => Arc::ptr_eq(own, initial),
            _ => false,
        }
    }

    /// A property's computed value as CSS text, like `16px`.
    pub fn to_css(&self, prop: Prop) -> String {
        prop.info().ty.to_css(self.get(prop))
    }

    /// A property's computed value as CSS text, by name, like
    /// `getComputedStyle` in a browser. Shorthands work too, when one
    /// value can say them.
    pub fn value(&self, name: &str) -> Option<String> {
        match lookup(&name.to_ascii_lowercase())? {
            Name::Long(prop) => Some(match (prop, self.get(prop)) {
                // Browsers give a line height as pixels, not as a number.
                (Prop::LineHeight, Value::Number(n)) => {
                    format!("{}px", num(n * self.font_size_px()))
                }
                // CSS Text: `word-spacing: normal` computes to `0px`, and
                // `letter-spacing: 0` to `normal`.
                (Prop::WordSpacing, Value::Keyword(_)) => "0px".into(),
                (Prop::LetterSpacing, Value::Px(px)) if *px == 0.0 => "normal".into(),
                _ => self.to_css(prop),
            }),
            Name::Short(sh) => {
                let values: Vec<&Value> = sh.longhands.iter().map(|&p| self.get(p)).collect();
                shorthand::serialize(sh, &values, true)
            }
        }
    }

    /// The font size in pixels.
    pub fn font_size_px(&self) -> f32 {
        match self.font_size() {
            Value::Px(px) => *px,
            _ => 16.0,
        }
    }

    /// The line height in pixels, for `lh`; NaN for `normal`, which is the
    /// font's.
    fn line_height_px(&self) -> f32 {
        match self.line_height() {
            Value::Number(n) => n * self.font_size_px(),
            Value::Px(px) => *px,
            _ => f32::NAN,
        }
    }

    /// The font, for units that depend on it.
    fn face(&self) -> (Option<Arc<[Family]>>, f32, bool) {
        let families = match self.font_family() {
            Value::Families(list) => Some(list.clone()),
            _ => None,
        };
        let weight = match self.font_weight() {
            Value::Number(n) => *n,
            _ => 400.0,
        };
        // The first of its words is `normal`.
        let upright = Value::Keyword(0);
        (families, weight, *self.font_style() != upright)
    }

    fn color_value(&self) -> Color {
        match self.color() {
            Value::Color(c) => *c,
            _ => Color::BLACK,
        }
    }

    /// Every initial value as `properties.txt` has it.
    fn specified() -> ComputedStyle {
        ComputedStyle {
            values: std::array::from_fn(|i| Prop::ALL[i].initial().clone()),
            rare: Arc::new(std::array::from_fn(|i| {
                Prop::ALL[COMMON + i].initial().clone()
            })),
            borrows_parent: false,
            customs: None,
            word: NO_WORD,
            word_scale: 0,
            was_inline: false,
        }
    }

    /// The style the root element inherits from: every initial value.
    pub(crate) fn initial(env: &Env) -> ComputedStyle {
        let specified = ComputedStyle::specified();
        let cx = Cx {
            parent: &specified,
            parent_font_size: 16.0,
            font_size: 16.0,
            line_height: 0.0,
            root_font_size: 16.0,
            viewport: env.viewport,
            container: (f32::NAN, f32::NAN),
            color: Color::BLACK,
            keyframes: &env.keyframes,
            fonts: None,
            face: (None, 400.0, false),
        };
        let mut style = ComputedStyle {
            values: std::array::from_fn(|i| {
                let prop = Prop::ALL[i];
                prop.info().ty.compute(prop.initial(), &cx)
            }),
            rare: INITIAL_RARE.clone(),
            borrows_parent: false,
            customs: None,
            word: MEDIUM,
            word_scale: 1f32.to_bits(),
            was_inline: false,
        };
        style.fix_up(false, false);
        style
    }

    /// Works out an element's style. `declared[p]` is the value the
    /// cascade picked for property `p`, if any rule set it.
    pub(crate) fn compute(
        declared_all: &[Option<&Value>; COUNT],
        customs: &[&Custom],
        parent: &ComputedStyle,
        root: bool,
        env: &Env,
        container: (f32, f32),
    ) -> ComputedStyle {
        let style = Self::compute_from(declared_all, customs, parent, root, env, container);
        if declared_all[Prop::AnimationName as usize].is_none() {
            return style;
        }
        // Only `opacity` and `transform` move. What else an animation sets
        // for good is there from the start.
        let ends = style.animation_ends();
        if ends.iter().all(|e| e.is_empty()) {
            return style;
        }
        let mut declared = *declared_all;
        for d in ends.iter().flat_map(|e| e.iter()) {
            declared[d.prop as usize] = Some(&d.value);
        }
        Self::compute_from(&declared, customs, parent, root, env, container)
    }

    fn compute_from(
        declared_all: &[Option<&Value>; COUNT],
        customs: &[&Custom],
        parent: &ComputedStyle,
        root: bool,
        env: &Env,
        container: (f32, f32),
    ) -> ComputedStyle {
        let mut cx = Cx {
            parent,
            parent_font_size: parent.font_size_px(),
            font_size: parent.font_size_px(),
            line_height: parent.line_height_px(),
            root_font_size: env.root_font_size,
            viewport: env.viewport,
            container,
            color: parent.color_value(),
            keyframes: &env.keyframes,
            fonts: env.fonts.as_ref().map(|f| &*f.0),
            face: parent.face(),
        };
        let mut style = parent.clone();
        style.borrows_parent = false;
        style.customs = Customs::compute(parent.customs.as_ref(), customs, &env.registered);
        let unset = Value::Wide(Wide::Unset);
        for &prop in &Prop::ALL[..COMMON] {
            let i = prop as usize;
            let info = prop.info();
            // A value with var() in it is read now; one that doesn't read
            // acts as `unset`.
            let read;
            let declared = match declared_all[i] {
                Some(Value::Pending(p)) => {
                    read = vars::resolve(p, prop, style.customs.as_deref(), &env.registered);
                    Some(read.as_ref().unwrap_or(&unset))
                }
                other => other,
            };
            if prop == Prop::FontSize {
                style.set_font_word(font_word(declared, parent.font_word()));
            }
            match declared {
                _ if prop == Prop::FontSize && style.font_word().is_some() => {
                    let (word, scale) = style.font_word().unwrap_or_default();
                    let family = match declared_all[Prop::FontFamily as usize] {
                        Some(Value::Pending(p)) => vars::resolve(
                            p,
                            Prop::FontFamily,
                            style.customs.as_deref(),
                            &env.registered,
                        ),
                        other => other.cloned(),
                    };
                    let mono = monospace(family.as_ref(), parent);
                    let table = if mono { MONO_SIZE_PX } else { SIZE_PX };
                    style.values[i] = Value::Px(table[word as usize] * f32::from_bits(scale));
                }
                Some(Value::Wide(Wide::Inherit)) if !info.inherited => {
                    style.borrows_parent = true;
                    style.values[i] = parent.values[i].clone();
                }
                // Inherited properties start as the parent's value already.
                Some(Value::Wide(Wide::Inherit | Wide::Unset | Wide::Revert)) | None
                    if info.inherited => {}
                Some(Value::Wide(_)) | None => {
                    style.values[i] = info.ty.compute(prop.initial(), &cx);
                }
                Some(value) => style.values[i] = info.ty.compute(value, &cx),
            }
            match prop {
                Prop::FontSize => cx.font_size = style.font_size_px(),
                Prop::Color => cx.color = style.color_value(),
                Prop::FontStyle => cx.face = style.face(),
                Prop::LineHeight => cx.line_height = style.line_height_px(),
                // `match-parent` takes the parent's alignment, with start
                // and end turned into sides (text runs left to right
                // until PRISM knows other directions).
                Prop::TextAlign => {
                    use kw::text_align::*;
                    if style.values[i] == Value::Keyword(MATCH_PARENT) {
                        style.values[i] = match parent.values[i] {
                            Value::Keyword(START) => Value::Keyword(LEFT),
                            Value::Keyword(END) => Value::Keyword(RIGHT),
                            ref other => other.clone(),
                        };
                    }
                }
                _ => {}
            }
        }
        style.compute_rare(declared_all, parent, env, &cx);
        style.fix_up(root, parent.lays_out_items());
        style
    }

    /// Works out the rare properties, which all start at their initial
    /// values.
    fn compute_rare(
        &mut self,
        declared_all: &[Option<&Value>; COUNT],
        parent: &ComputedStyle,
        env: &Env,
        cx: &Cx,
    ) {
        self.rare = INITIAL_RARE.clone();
        if declared_all[COMMON..].iter().all(Option::is_none) {
            return;
        }
        let mut rare = Rare::clone(&self.rare);
        for (i, declared) in declared_all[COMMON..].iter().enumerate() {
            let Some(mut value) = *declared else {
                continue;
            };
            let prop = Prop::ALL[COMMON + i];
            let read;
            if let Value::Pending(p) = value {
                read = vars::resolve(p, prop, self.customs.as_deref(), &env.registered);
                match &read {
                    Some(v) => value = v,
                    None => continue,
                }
            }
            match value {
                Value::Wide(Wide::Inherit) => {
                    self.borrows_parent = true;
                    rare[i] = parent.rare[i].clone();
                }
                Value::Wide(_) => {}
                value => rare[i] = prop.info().ty.compute(value, cx),
            }
        }
        if rare != **INITIAL_RARE {
            self.rare = Arc::new(rare);
        }
    }

    /// Whether every rare property has its initial value. Most boxes are
    /// like this: no shadow, gradient, mask or round corner to look for.
    pub fn is_plain(&self) -> bool {
        Arc::ptr_eq(&self.rare, &INITIAL_RARE)
    }

    /// Whether this is `display: none`, so nothing below it shows and
    /// nothing below it is styled.
    pub fn hides_subtree(&self) -> bool {
        *self.get(Prop::Display) == Value::Keyword(kw::display::NONE)
    }

    /// Whether children of this box are flex or grid items, which are
    /// always block-level.
    fn lays_out_items(&self) -> bool {
        use kw::display::*;
        matches!(
            self.get(Prop::Display),
            Value::Keyword(FLEX | INLINE_FLEX | GRID | INLINE_GRID)
        )
    }

    /// Rules that tie properties together. The root's box, and flex and
    /// grid items' boxes (`item`), are always block-level.
    fn fix_up(&mut self, root: bool, item: bool) {
        use Prop::*;
        // A border with no style has no width.
        for (style, width) in [
            (BorderTopStyle, BorderTopWidth),
            (BorderRightStyle, BorderRightWidth),
            (BorderBottomStyle, BorderBottomWidth),
            (BorderLeftStyle, BorderLeftWidth),
        ] {
            let none = [kw::border_top_style::NONE, kw::border_top_style::HIDDEN];
            if matches!(self.get(style), Value::Keyword(k) if none.contains(k)) {
                self.values[width as usize] = Value::Px(0.0);
            }
        }
        // If only one direction scrolls, the other cannot stay visible.
        let (x, y) = (self.get(OverflowX).clone(), self.get(OverflowY).clone());
        let still = |v: &Value| matches!(v, Value::Keyword(k) if *k == kw::overflow_x::VISIBLE || *k == kw::overflow_x::CLIP);
        if still(&x) != still(&y) {
            for (prop, value) in [(OverflowX, x), (OverflowY, y)] {
                self.values[prop as usize] = match value {
                    Value::Keyword(kw::overflow_x::VISIBLE) => Value::Keyword(kw::overflow_x::AUTO),
                    v => v,
                };
            }
        }
        // The root element and boxes taken out of the flow become blocks.
        // A box placed absolutely does not float.
        let out_of_flow = matches!(
            self.get(Position),
            Value::Keyword(kw::position::ABSOLUTE | kw::position::FIXED)
        );
        if out_of_flow {
            self.values[Float as usize] = Value::Keyword(kw::float::NONE);
        }
        let floats = *self.get(Float) != Value::Keyword(kw::float::NONE);
        if root || item || out_of_flow || floats {
            use kw::display::*;
            if let Value::Keyword(d) = self.get(Display) {
                let block = match *d {
                    INLINE | INLINE_BLOCK | RUN_IN => BLOCK,
                    INLINE_LIST_ITEM | RUN_IN_LIST_ITEM => LIST_ITEM,
                    INLINE_FLOW_ROOT_LIST_ITEM => FLOW_ROOT_LIST_ITEM,
                    RUBY | RUN_IN_RUBY => BLOCK_RUBY,
                    INLINE_TABLE => TABLE,
                    INLINE_FLEX => FLEX,
                    INLINE_GRID => GRID,
                    CONTENTS if root => BLOCK,
                    d => d,
                };
                self.was_inline = out_of_flow && block != *d;
                self.values[Display as usize] = Value::Keyword(block);
            }
        }
    }
}

/// `medium`'s place in the font size words.
const MEDIUM: u8 = 3;
/// The font size words in pixels, as browsers have them; monospace text
/// is 13px at `medium`, not 16px.
const SIZE_PX: [f32; 8] = [9.0, 10.0, 13.0, 16.0, 18.0, 24.0, 32.0, 48.0];
const MONO_SIZE_PX: [f32; 8] = [9.0, 10.0, 12.0, 13.0, 16.0, 20.0, 26.0, 39.0];

/// Whether the font size comes from a size word, and how it is scaled:
/// a word starts it, `em`, `%`, `larger` and `smaller` keep it, and any
/// other size ends it.
fn font_word(declared: Option<&Value>, parent: Option<(u8, u32)>) -> Option<(u8, u32)> {
    let scaled = |by: f32| parent.map(|(w, s)| (w, (f32::from_bits(s) * by).to_bits()));
    match declared {
        None | Some(Value::Wide(Wide::Inherit | Wide::Unset | Wide::Revert)) => parent,
        Some(Value::Wide(Wide::Initial)) => Some((MEDIUM, 1f32.to_bits())),
        Some(Value::Keyword(k)) if (*k as usize) < SIZE_PX.len() => Some((*k, 1f32.to_bits())),
        Some(Value::Keyword(8)) => scaled(1.2),
        Some(Value::Keyword(_)) => scaled(1.0 / 1.2),
        Some(Value::Length(n, Unit::Em)) => scaled(*n),
        Some(Value::Length(n, Unit::Percent)) => scaled(n / 100.0),
        _ => None,
    }
}

/// Whether the text will be in the browser's monospace font alone: the
/// family is just `monospace`, declared or inherited.
fn monospace(declared: Option<&Value>, parent: &ComputedStyle) -> bool {
    let only_mono =
        |v: &Value| matches!(v, Value::Families(f) if f.len() == 1 && f[0] == Family::Generic(2));
    match declared {
        None | Some(Value::Wide(Wide::Inherit | Wide::Unset | Wide::Revert)) => {
            only_mono(parent.get(Prop::FontFamily))
        }
        Some(v) => only_mono(v),
    }
}
