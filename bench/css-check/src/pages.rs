// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Makes random pages to check computed styles on: a small tree of
//! elements with classes and ids, and a style sheet of random rules.
//!
//! Each kind of page leans on one part of CSS: the cascade (which rule
//! wins), inheritance and variables, value types (lengths, colors,
//! `calc()`), selectors, and shorthands. Values stay in units whose
//! computed value is also what `getComputedStyle` gives back, so the
//! check reads style alone, not layout: no percentages or `auto` in
//! margins and padding, and no widths or heights.

/// A small, fast random number maker (xorshift). The same seed always
/// gives the same numbers, so every run checks the same pages.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number from 0 up to, but not including, `n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    /// True `percent` times in a hundred.
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len() as u64) as usize]
    }
}

/// The kinds of page the checker makes, named by what they lean on.
pub const KINDS: [&str; 5] = ["cascade", "inherit", "values", "selectors", "shorthands"];

/// The properties read back from every element, in this order.
pub const PROPS: [&str; 40] = [
    "display",
    "position",
    "float",
    "clear",
    "visibility",
    "overflow-x",
    "color",
    "background-color",
    "opacity",
    "font-size",
    "font-weight",
    "font-style",
    "font-family",
    "line-height",
    "text-align",
    "text-transform",
    "text-decoration-line",
    "text-indent",
    "white-space",
    "letter-spacing",
    "word-spacing",
    "vertical-align",
    "z-index",
    "box-sizing",
    "border-top-style",
    "border-top-width",
    "border-top-color",
    "border-left-width",
    "margin-top",
    "margin-left",
    "padding-top",
    "padding-right",
    "flex-direction",
    "flex-wrap",
    "flex-grow",
    "flex-shrink",
    "justify-content",
    "align-items",
    "order",
    "list-style-type",
];

const TAGS: [&str; 8] = ["div", "p", "span", "section", "em", "strong", "ul", "li"];
const CLASSES: [&str; 4] = ["a", "b", "c", "d"];

/// Makes one page of kind `KINDS[kind]`. Elements have ids `e1`, `e2`,
/// and so on, in page order.
pub fn page(rng: &mut Rng, kind: usize) -> String {
    let mut sheet = String::new();
    let rules = 4 + rng.below(6);
    for _ in 0..rules {
        sheet.push_str(&rule(rng, kind));
    }
    let mut body = String::new();
    let mut next = 1;
    let kids = 1 + rng.below(3);
    for _ in 0..kids {
        element(rng, kind, 0, &mut next, &mut body);
    }
    format!("<!DOCTYPE html><style>{sheet}</style><body>{body}</body>")
}

/// One element with up to three children, nested at most three deep.
fn element(rng: &mut Rng, kind: usize, depth: u32, next: &mut u32, out: &mut String) {
    let tag = rng.pick(&TAGS);
    let id = *next;
    *next += 1;
    out.push_str(&format!("<{tag} id=e{id}"));
    if rng.chance(70) {
        let mut classes = vec![rng.pick(&CLASSES)];
        if rng.chance(30) {
            classes.push(rng.pick(&CLASSES));
        }
        out.push_str(&format!(" class=\"{}\"", classes.join(" ")));
    }
    if rng.chance(15) {
        out.push_str(" title=t");
    }
    if rng.chance(20) {
        let (name, value) = declaration(rng, kind);
        out.push_str(&format!(" style=\"{name}:{value}\""));
    }
    out.push('>');
    // A formatting element around a block makes the parser clone it, ids
    // and all, so these hold nothing.
    if depth < 3 && !matches!(tag, "em" | "strong") {
        for _ in 0..rng.below(4) {
            element(rng, kind, depth + 1, next, out);
        }
    }
    out.push_str(&format!("</{tag}>"));
}

/// One rule: a selector and one to four declarations.
fn rule(rng: &mut Rng, kind: usize) -> String {
    let mut out = selector(rng, kind == 3);
    out.push('{');
    for _ in 0..1 + rng.below(4) {
        let (name, value) = declaration(rng, kind);
        out.push_str(&format!("{name}:{value}"));
        if kind == 0 && rng.chance(15) {
            out.push_str(" !important");
        }
        out.push(';');
    }
    out.push('}');
    out
}

fn simple(rng: &mut Rng) -> String {
    match rng.below(4) {
        0 => rng.pick(&TAGS).to_string(),
        1 => format!(".{}", rng.pick(&CLASSES)),
        2 => format!("#e{}", 1 + rng.below(8)),
        _ => format!("{}.{}", rng.pick(&TAGS), rng.pick(&CLASSES)),
    }
}

/// A selector; `rich` adds combinators and pseudo-classes more often.
fn selector(rng: &mut Rng, rich: bool) -> String {
    let mut out = simple(rng);
    if rich || rng.chance(25) {
        out = match rng.below(9) {
            0 => format!("{} {out}", simple(rng)),
            1 => format!("{} > {out}", simple(rng)),
            2 => format!("{} + {out}", simple(rng)),
            3 => format!("{} ~ {out}", simple(rng)),
            4 => format!("{out}:first-child"),
            5 => format!(
                "{out}:nth-child({})",
                rng.pick(&["2n+1", "even", "3", "-n+2"])
            ),
            6 => format!("{out}:not(.{})", rng.pick(&CLASSES)),
            7 => format!("{out}[title]"),
            _ => format!("{out}:last-of-type"),
        };
    }
    if rng.chance(10) {
        out = format!("{out}, {}", simple(rng));
    }
    out
}

/// A property and a value for it, chosen to suit the page's kind.
fn declaration(rng: &mut Rng, kind: usize) -> (String, String) {
    if kind == 4 && rng.chance(60) {
        return shorthand(rng);
    }
    if kind == 1 && rng.chance(40) {
        let name = rng.pick(&PROPS);
        let value = match rng.below(4) {
            0 => "inherit".to_string(),
            1 => "initial".to_string(),
            2 => "unset".to_string(),
            _ => format!(
                "var(--{}, {})",
                rng.pick(&["x", "y"]),
                value(rng, name, false)
            ),
        };
        return (name.to_string(), value);
    }
    if kind == 1 && rng.chance(30) {
        let name = format!("--{}", rng.pick(&["x", "y"]));
        let prop = rng_prop(rng);
        return (name, value(rng, prop, false));
    }
    let name = rng.pick(&PROPS);
    (name.to_string(), value(rng, name, kind == 2))
}

fn rng_prop(rng: &mut Rng) -> &'static str {
    rng.pick(&["color", "font-size", "margin-top", "display"])
}

fn length(rng: &mut Rng, rich: bool, most: u64) -> String {
    let n = rng.below(most + 1);
    match (rich, rng.below(6)) {
        (true, 0) => format!("{}em", n as f32 / 8.0),
        (true, 1) => format!("{}rem", n as f32 / 8.0),
        (true, 2) => format!("calc({}px + {}em)", n / 2, rng.below(3)),
        (true, 3) => format!("{}pt", n),
        (_, 4) => format!("{}em", n as f32 / 16.0),
        _ => format!("{n}px"),
    }
}

fn color(rng: &mut Rng, rich: bool) -> String {
    let byte = |rng: &mut Rng| rng.below(256);
    match (rich, rng.below(6)) {
        (true, 0) => format!(
            "hsl({} {}% {}%)",
            rng.below(360),
            rng.below(101),
            rng.below(101)
        ),
        (true, 1) => format!(
            "rgba({}, {}, {}, 0.{})",
            byte(rng),
            byte(rng),
            byte(rng),
            1 + rng.below(9)
        ),
        (true, 2) => format!("#{:03x}", rng.below(4096)),
        (_, 3) => rng
            .pick(&[
                "red",
                "navy",
                "teal",
                "transparent",
                "currentcolor",
                "rebeccapurple",
            ])
            .to_string(),
        _ => format!("#{:06x}", rng.below(1 << 24)),
    }
}

/// A value for `name`; `rich` uses more value types.
fn value(rng: &mut Rng, name: &str, rich: bool) -> String {
    let words: &[&str] = match name {
        "display" => &[
            "block",
            "inline",
            "inline-block",
            "flex",
            "none",
            "list-item",
            "grid",
        ],
        "position" => &["static", "relative", "absolute", "fixed", "sticky"],
        "float" => &["left", "right", "none"],
        "clear" => &["left", "right", "both", "none"],
        "visibility" => &["visible", "hidden", "collapse"],
        "overflow-x" => &["visible", "hidden", "scroll", "auto", "clip"],
        "font-weight" => &["normal", "bold", "bolder", "lighter", "300", "600", "900"],
        "font-style" => &["normal", "italic", "oblique"],
        "font-family" => &[
            "serif",
            "sans-serif",
            "monospace",
            "'Fira Sans', serif",
            "Georgia",
        ],
        "text-align" => &["left", "right", "center", "justify", "start", "end"],
        "text-transform" => &["none", "uppercase", "lowercase", "capitalize"],
        "text-decoration-line" => &["none", "underline", "overline", "line-through"],
        "white-space" => &["normal", "pre", "nowrap", "pre-wrap", "pre-line"],
        "vertical-align" => &["baseline", "top", "middle", "sub", "super", "text-top"],
        "z-index" => &["auto", "0", "3", "-1"],
        "box-sizing" => &["content-box", "border-box"],
        "border-top-style" => &["none", "solid", "dashed", "dotted", "double", "hidden"],
        "flex-direction" => &["row", "column", "row-reverse", "column-reverse"],
        "flex-wrap" => &["nowrap", "wrap", "wrap-reverse"],
        "justify-content" => &["flex-start", "center", "space-between", "end", "normal"],
        "align-items" => &["stretch", "center", "flex-end", "baseline", "normal"],
        "list-style-type" => &["disc", "circle", "square", "decimal", "none", "lower-roman"],
        _ => &[],
    };
    if !words.is_empty() {
        return rng.pick(words).to_string();
    }
    match name {
        "color" | "background-color" | "border-top-color" => color(rng, rich),
        "opacity" => format!("{}", rng.below(11) as f32 / 10.0),
        "font-size" => match rng.below(4) {
            0 => rng
                .pick(&["small", "large", "x-large", "smaller", "larger"])
                .to_string(),
            1 if rich => format!("{}%", 50 + rng.below(150)),
            _ => length(rng, rich, 40),
        },
        "line-height" => match rng.below(4) {
            0 => "normal".to_string(),
            1 => format!("{}", 1.0 + rng.below(10) as f32 / 10.0),
            _ => length(rng, rich, 40),
        },
        "letter-spacing" | "word-spacing" => match rng.below(3) {
            0 => "normal".to_string(),
            _ => length(rng, rich, 6),
        },
        "border-top-width" | "border-left-width" => match rng.below(3) {
            0 => rng.pick(&["thin", "medium", "thick"]).to_string(),
            _ => length(rng, rich, 12),
        },
        "flex-grow" | "flex-shrink" => format!("{}", rng.below(5)),
        "order" => format!("{}", rng.below(7) as i64 - 3),
        _ => length(rng, rich, 30),
    }
}

/// A shorthand and a value for it.
fn shorthand(rng: &mut Rng) -> (String, String) {
    let px = |rng: &mut Rng| format!("{}px", rng.below(20));
    let (name, value) = match rng.below(7) {
        0 => (
            "margin",
            (0..1 + rng.below(4))
                .map(|_| px(rng))
                .collect::<Vec<_>>()
                .join(" "),
        ),
        1 => (
            "padding",
            (0..1 + rng.below(4))
                .map(|_| px(rng))
                .collect::<Vec<_>>()
                .join(" "),
        ),
        2 => {
            let style = rng.pick(&["solid", "dashed", "none", "double"]);
            let c = color(rng, false);
            ("border", format!("{} {style} {c}", px(rng)))
        }
        3 => {
            let style = rng.pick(&["italic ", "", "oblique "]);
            let weight = rng.pick(&["bold ", "", "300 "]);
            let lh = rng.pick(&["", "/1.5", "/20px"]);
            let family = rng.pick(&["serif", "monospace", "sans-serif"]);
            ("font", format!("{style}{weight}{}{lh} {family}", px(rng)))
        }
        4 => ("background", color(rng, false)),
        5 => {
            let (grow, shrink) = (rng.below(4), rng.below(4));
            match rng.chance(50) {
                true => ("flex", rng.pick(&["none", "auto"]).to_string()),
                false => ("flex", format!("{grow} {shrink}")),
            }
        }
        _ => (
            "flex-flow",
            format!(
                "{} {}",
                rng.pick(&["row", "column"]),
                rng.pick(&["wrap", "nowrap"])
            ),
        ),
    };
    (name.to_string(), value)
}
