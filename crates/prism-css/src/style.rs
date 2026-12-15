// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Computed styles: the final value of every property for one element.

use crate::anim;
use crate::color::Color;
use crate::props::{COUNT, Name, Prop, kw, lookup};
use crate::shorthand;
use crate::values::{Cx, Value, Wide, num};
use crate::vars::{self, Var, Vars};
use prism_core::Map;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Every property's computed value for one element. Many elements can
/// share one record; the Tiny DOM's style column says which record each
/// node uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputedStyle {
    pub(crate) values: [Value; COUNT],
    /// Whether a property that is not inherited took its parent's value
    /// through `inherit`. If so, a change to the parent's not-inherited
    /// values must restyle this element too.
    pub(crate) borrows_parent: bool,
    /// The custom properties (`--name`), which every element inherits.
    pub(crate) vars: Vars,
}

impl Hash for ComputedStyle {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.values.hash(h);
        self.vars.print().hash(h);
    }
}

/// What every element's style can depend on besides its parent.
#[derive(Debug, Clone)]
pub(crate) struct Env {
    pub root_font_size: f32,
    pub viewport: (f32, f32),
    /// The page's `@keyframes` rules, by name.
    pub keyframes: Arc<Map<Box<str>, Arc<anim::Rule>>>,
}

impl ComputedStyle {
    pub fn get(&self, prop: Prop) -> &Value {
        &self.values[prop as usize]
    }

    /// A copy with one property changed, for boxes the page cannot style,
    /// like the gray placeholder text in an empty field.
    pub fn with(&self, prop: Prop, value: Value) -> ComputedStyle {
        let mut copy = self.clone();
        copy.values[prop as usize] = value;
        copy
    }

    /// A property's computed value as CSS text, like `16px`.
    pub fn to_css(&self, prop: Prop) -> String {
        prop.info().ty.to_css(self.get(prop))
    }

    /// A property's computed value as CSS text, by name, like
    /// `getComputedStyle` in a browser. Shorthands work too, when one
    /// value can say them.
    pub fn value(&self, name: &str) -> Option<String> {
        if let Some(name) = vars::custom_name(name) {
            return self.vars.get(name).map(|toks| vars::to_css(toks));
        }
        match lookup(&name.to_ascii_lowercase())? {
            Name::Long(prop) => Some(match (prop, self.get(prop)) {
                // Browsers give a line height as pixels, not as a number.
                (Prop::LineHeight, Value::Number(n)) => {
                    format!("{}px", num(n * self.font_size_px()))
                }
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

    fn color_value(&self) -> Color {
        match self.color() {
            Value::Color(c) => *c,
            _ => Color::BLACK,
        }
    }

    /// The style the root element inherits from: every initial value.
    pub(crate) fn initial(env: &Env) -> ComputedStyle {
        let specified = ComputedStyle {
            values: std::array::from_fn(|i| Prop::ALL[i].initial().clone()),
            borrows_parent: false,
            vars: Vars::default(),
        };
        let cx = Cx {
            parent: &specified,
            parent_font_size: 16.0,
            font_size: 16.0,
            root_font_size: 16.0,
            viewport: env.viewport,
            color: Color::BLACK,
            keyframes: &env.keyframes,
        };
        let mut style = ComputedStyle {
            values: std::array::from_fn(|i| {
                let prop = Prop::ALL[i];
                prop.info().ty.compute(prop.initial(), &cx)
            }),
            borrows_parent: false,
            vars: Vars::default(),
        };
        style.fix_up(false);
        style
    }

    /// Works out an element's style. `declared[p]` is the value the
    /// cascade picked for property `p`, if any rule set it, and `custom`
    /// are the custom properties set on it, weakest first.
    pub(crate) fn compute(
        declared: &[Option<&Value>; COUNT],
        custom: &[&Var],
        parent: &ComputedStyle,
        root: bool,
        env: &Env,
    ) -> ComputedStyle {
        let mut cx = Cx {
            parent,
            parent_font_size: parent.font_size_px(),
            font_size: parent.font_size_px(),
            root_font_size: env.root_font_size,
            viewport: env.viewport,
            color: parent.color_value(),
            keyframes: &env.keyframes,
        };
        let mut style = parent.clone();
        style.borrows_parent = false;
        style.vars = Vars::with(&parent.vars, custom);
        for prop in Prop::ALL {
            let i = prop as usize;
            let info = prop.info();
            // A value with `var()` is read now. If it cannot be, it acts as
            // `unset`.
            let read;
            let declared = match declared[i] {
                Some(Value::Pending(p)) => {
                    read = vars::substitute(&p.toks, &style.vars)
                        .and_then(|toks| crate::sheet::read_pending(prop, p, &toks))
                        .unwrap_or(Value::Wide(Wide::Unset));
                    Some(&read)
                }
                other => other,
            };
            match declared {
                Some(Value::Wide(Wide::Inherit)) if !info.inherited => {
                    style.borrows_parent = true;
                    style.values[i] = parent.values[i].clone();
                }
                // Inherited properties start as the parent's value already.
                Some(Value::Wide(Wide::Inherit | Wide::Unset)) | None if info.inherited => {}
                Some(Value::Wide(_)) | None => {
                    style.values[i] = info.ty.compute(prop.initial(), &cx);
                }
                Some(value) => style.values[i] = info.ty.compute(value, &cx),
            }
            match prop {
                Prop::FontSize => cx.font_size = style.font_size_px(),
                Prop::Color => cx.color = style.color_value(),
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
        style.fix_up(root);
        style
    }

    /// Rules that tie properties together.
    fn fix_up(&mut self, root: bool) {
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
        if root || out_of_flow || floats {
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
                self.values[Display as usize] = Value::Keyword(block);
            }
        }
    }
}
