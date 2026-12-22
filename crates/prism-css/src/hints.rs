// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Presentational hints: old HTML attributes that set style, like
//! `<table cellspacing="0">` or `<td width="50" nowrap>`.
//!
//! The HTML standard (section 15, "Rendering") turns each of these into a
//! CSS declaration. They count as author declarations that come before
//! every author rule, so any rule in a style sheet still wins over them,
//! while they win over PRISM's own built-in sheet.
//!
//! [`of`] writes an element's hints as CSS text, which the styler reads
//! like a `style=""` attribute. Most elements have none, and then the text
//! stays empty and nothing is allocated.

use crate::media::{Window, media_holds};
use prism_dom::{Atom, Dom, NodeId, NodeKind};
use std::fmt::Write;

/// The kinds of element that take hints.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Table,
    Cell,
    Row,
    Group,
    Col,
    Body,
    Font,
    Block,
    /// `img` and `video`: their sizes, and the ratio of the two.
    Media,
    /// `iframe`, `embed` and `object`: their sizes.
    Frame,
    /// `svg`: its sizes as CSS lengths, and its `viewBox`'s ratio.
    Svg,
    /// `noscript`: not shown where scripts run.
    NoScript,
}

/// The tags that take hints, and their kinds.
const TAGS: [(&str, Kind); 26] = [
    ("table", Kind::Table),
    ("td", Kind::Cell),
    ("th", Kind::Cell),
    ("tr", Kind::Row),
    ("tbody", Kind::Group),
    ("thead", Kind::Group),
    ("tfoot", Kind::Group),
    ("col", Kind::Col),
    ("colgroup", Kind::Col),
    ("body", Kind::Body),
    ("font", Kind::Font),
    ("div", Kind::Block),
    ("p", Kind::Block),
    ("h1", Kind::Block),
    ("h2", Kind::Block),
    ("h3", Kind::Block),
    ("h4", Kind::Block),
    ("h5", Kind::Block),
    ("h6", Kind::Block),
    ("img", Kind::Media),
    ("video", Kind::Media),
    ("iframe", Kind::Frame),
    ("embed", Kind::Frame),
    ("object", Kind::Frame),
    ("svg", Kind::Svg),
    ("noscript", Kind::NoScript),
];

/// The attributes that can give hints. The cascade counts them among the
/// attributes rules test, so style sharing compares them too.
pub const NAMES: [&str; 13] = [
    "width",
    "height",
    "cellspacing",
    "cellpadding",
    "border",
    "bgcolor",
    "align",
    "valign",
    "nowrap",
    "text",
    "color",
    "face",
    "viewBox",
];

/// The tags and attribute names above as the page's atoms, looked up once
/// per styling pass, so checking an element compares numbers, not text.
/// A name the page never uses has no atom, and no element can have it.
/// One bit per atom number modulo 64 turns down most atoms at once.
#[derive(Default)]
pub struct Atoms {
    tags: Vec<(Atom, Kind)>,
    tag_bits: u64,
    names: Vec<Atom>,
    name_bits: u64,
}

impl Atoms {
    pub fn new(dom: &Dom) -> Atoms {
        let words = dom.words();
        let tags: Vec<(Atom, Kind)> = TAGS
            .iter()
            .filter_map(|&(t, k)| Some((words.find(t)?, k)))
            .collect();
        let names: Vec<Atom> = NAMES.iter().filter_map(|n| words.find(n)).collect();
        Atoms {
            tag_bits: tags.iter().fold(0, |b, t| b | bit(t.0)),
            tags,
            name_bits: names.iter().fold(0, |b, &n| b | bit(n)),
            names,
        }
    }
}

/// An atom's bit in the filters of [`Atoms`].
fn bit(atom: Atom) -> u64 {
    1 << (atom.number() % 64)
}

/// The hints of element `el`, as CSS declarations.
pub fn of(dom: &Dom, el: NodeId, atoms: &Atoms, window: Window) -> String {
    let mut out = String::new();
    let tag = dom.name_atom(el);
    if atoms.tag_bits & bit(tag) == 0 {
        return out;
    }
    let Some(&(_, kind)) = atoms.tags.iter().find(|t| t.0 == tag) else {
        return out;
    };
    if kind == Kind::Table && dom.quirks() {
        // In a page with no `<!DOCTYPE>`, a table does not take these from
        // the text around it (HTML, 15.3.11). Old pages center a table in
        // <center>, and its text stays on the left.
        out += "font-weight:initial;font-style:initial;font-size:initial;\
                line-height:initial;white-space:initial;text-align:initial;";
    }
    let words = dom.words();
    // Only attributes that can give hints, as text.
    let attrs = |n: NodeId| {
        dom.attr_atoms(n)
            .iter()
            .filter(|a| atoms.name_bits & bit(a.0) != 0 && atoms.names.contains(&a.0))
            .map(|&(name, value)| (words.get(name), words.get(value)))
    };
    if kind == Kind::Cell
        && let Some(table) = table_of(dom, el)
    {
        for (name, value) in attrs(table) {
            match name {
                "cellpadding" => {
                    if let Some(px) = integer(value) {
                        let _ = write!(out, "padding:{px}px;");
                    }
                }
                "border" if integer(value) != Some(0) => {
                    out.push_str("border-width:1px;border-style:inset;");
                }
                _ => {}
            }
        }
    }
    match kind {
        Kind::NoScript if dom.scripting() => return "display:none".to_owned(),
        Kind::Media => {
            let from = picture_source(dom, el, window).unwrap_or(el);
            return embedded(attrs(from), true);
        }
        Kind::Frame => return embedded(attrs(el), false),
        Kind::Svg => return svg(attrs(el)),
        _ => {}
    }
    let row = matches!(kind, Kind::Cell | Kind::Row | Kind::Group);
    for (name, value) in attrs(el) {
        match (kind, name) {
            (Kind::Table | Kind::Cell, "width") => dimension(&mut out, name, value, false),
            (Kind::Table | Kind::Row, "height") => dimension(&mut out, name, value, true),
            (Kind::Cell, "height") => dimension(&mut out, name, value, false),
            (Kind::Col, "width") => dimension(&mut out, name, value, true),
            (Kind::Table, "cellspacing") => dimension(&mut out, "border-spacing", value, true),
            (Kind::Table, "border") => {
                let px = integer(value).unwrap_or(1);
                let _ = write!(out, "border-width:{px}px;border-style:outset;");
            }
            (Kind::Table, "align") => {
                let v = value.trim();
                if v.eq_ignore_ascii_case("center") {
                    out.push_str("margin-left:auto;margin-right:auto;");
                } else if v.eq_ignore_ascii_case("left") {
                    out.push_str("float:left;");
                } else if v.eq_ignore_ascii_case("right") {
                    out.push_str("float:right;");
                }
            }
            (Kind::Cell, "nowrap") => out.push_str("white-space:nowrap;"),
            (_, "align") if row || kind == Kind::Block => {
                keyword(
                    &mut out,
                    "text-align",
                    value,
                    &["left", "right", "center", "justify"],
                );
            }
            (_, "valign") if row => {
                let ks = ["top", "middle", "bottom", "baseline"];
                keyword(&mut out, "vertical-align", value, &ks);
            }
            (Kind::Table | Kind::Body, "bgcolor") => color(&mut out, "background-color", value),
            (_, "bgcolor") if row => color(&mut out, "background-color", value),
            (Kind::Body, "text") | (Kind::Font, "color") => color(&mut out, "color", value),
            (Kind::Font, "face") if safe(value) => {
                let _ = write!(out, "font-family:{value};");
            }
            _ => {}
        }
    }
    out
}

/// The `<source>` that gives an image in a `<picture>` its file, if it
/// also gives its size: the first before the image whose `media` holds
/// (HTML, "dimension attribute source").
fn picture_source(dom: &Dom, img: NodeId, window: Window) -> Option<NodeId> {
    let picture = dom.parent(img).filter(|&p| dom.name(p) == "picture")?;
    let chosen = dom
        .children(picture)
        .take_while(|&n| n != img)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "source")
        .filter(|&n| dom.attr(n, "srcset").is_some_and(|s| !s.trim().is_empty()))
        .find(|&n| {
            let media = dom.attr(n, "media");
            let kind = dom.attr(n, "type").unwrap_or("").trim();
            media.is_none_or(|m| media_holds(m, window))
                && (kind.is_empty() || kind.starts_with("image/"))
        })?;
    let sized = |a| dom.attr(chosen, a).is_some();
    (dom.name(img) == "img" && (sized("width") || sized("height"))).then_some(chosen)
}

/// The hints of an image, video or frame: `width` and `height` map to
/// those properties as dimension values, and for an image or video
/// (`ratio`) two pixel sizes above zero also give `aspect-ratio: auto`
/// with their ratio, which the picture's own ratio overrides once it has
/// loaded.
fn embedded<'a>(attrs: impl Iterator<Item = (&'a str, &'a str)>, ratio: bool) -> String {
    let mut out = String::new();
    let mut px = [0.0f32; 2];
    for (name, value) in attrs {
        let at = match name {
            "width" => 0,
            "height" => 1,
            _ => continue,
        };
        if let Some((n, percent)) = dimension_value(value) {
            let unit = if percent { "%" } else { "px" };
            let _ = write!(out, "{name}:{n}{unit};");
            if !percent {
                px[at] = n;
            }
        }
    }
    if ratio && px[0] > 0.0 && px[1] > 0.0 {
        let _ = write!(out, "aspect-ratio:auto {}/{};", px[0], px[1]);
    }
    out
}

/// The hints of an `svg`: its `width` and `height` are CSS lengths, a
/// plain number being pixels, and its `viewBox` gives the ratio it keeps
/// when only one of its sizes is set.
fn svg<'a>(attrs: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = String::new();
    for (name, value) in attrs {
        match name {
            "width" | "height" => {
                let v = value.trim();
                let digits = v
                    .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                    .unwrap_or(v.len());
                let unit = &v[digits..];
                let known = [
                    "", "px", "em", "rem", "%", "pt", "pc", "cm", "mm", "in", "ex", "ch",
                ];
                if digits > 0
                    && v[..digits].parse::<f32>().is_ok()
                    && known.iter().any(|k| unit.eq_ignore_ascii_case(k))
                {
                    let px = if unit.is_empty() { "px" } else { "" };
                    let _ = write!(out, "{name}:{v}{px};");
                }
            }
            "viewBox" => {
                let mut n = value
                    .split(|c: char| c.is_ascii_whitespace() || c == ',')
                    .filter(|t| !t.is_empty())
                    .map(|t| t.parse::<f32>().ok());
                if let (Some(_), Some(_), Some(Some(w)), Some(Some(h)), None) =
                    (n.next(), n.next(), n.next(), n.next(), n.next())
                    && w > 0.0
                    && h > 0.0
                {
                    let _ = write!(out, "aspect-ratio:auto {w}/{h};");
                }
            }
            _ => {}
        }
    }
    out
}

/// A keyword attribute: writes `prop:keyword;` when the value is one of
/// `keywords`, in any case.
fn keyword(out: &mut String, prop: &str, value: &str, keywords: &[&str]) {
    let v = value.trim();
    if let Some(k) = keywords.iter().find(|k| v.eq_ignore_ascii_case(k)) {
        let _ = write!(out, "{prop}:{k};");
    }
}

/// The table a cell belongs to: the nearest `table` above it, as long as
/// no other cell comes first (a cell inside a cell belongs to the inner
/// table only).
fn table_of(dom: &Dom, cell: NodeId) -> Option<NodeId> {
    let mut at = dom.parent(cell)?;
    loop {
        match dom.name(at) {
            "table" => return Some(at),
            "tr" | "tbody" | "thead" | "tfoot" => at = dom.parent(at)?,
            _ => return None,
        }
    }
}

/// HTML's "rules for parsing non-negative integers": spaces, an optional
/// `+`, then digits. Anything after the digits is ignored.
fn integer(text: &str) -> Option<u32> {
    let t = text.trim_start();
    let t = t.strip_prefix('+').unwrap_or(t);
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    t[..digits].parse().ok()
}

/// HTML's "rules for parsing dimension values": a number of pixels, or a
/// percentage when a `%` follows. Writes `prop:value;` when it parses,
/// and when it is zero only if `zero` allows it.
fn dimension(out: &mut String, prop: &str, value: &str, zero: bool) {
    if let Some((n, percent)) = dimension_value(value)
        && (n != 0.0 || zero)
    {
        let unit = if percent { "%" } else { "px" };
        let _ = write!(out, "{prop}:{n}{unit};");
    }
}

/// A dimension value's number, and whether it is a percentage.
fn dimension_value(value: &str) -> Option<(f32, bool)> {
    let t = value.trim_start();
    let t = t.strip_prefix('+').unwrap_or(t);
    let whole = t.bytes().take_while(u8::is_ascii_digit).count();
    if whole == 0 {
        return None;
    }
    let mut end = whole;
    if t[end..].starts_with('.') {
        let frac = t[end + 1..].bytes().take_while(u8::is_ascii_digit).count();
        if frac > 0 {
            end += 1 + frac;
        }
    }
    let n = t[..end].parse::<f32>().ok()?;
    Some((n, t[end..].starts_with('%')))
}

/// A color attribute. Old pages often leave the `#` off hex colors, so
/// three or six hex digits get one.
fn color(out: &mut String, prop: &str, value: &str) {
    let v = value.trim();
    if v.is_empty() || !safe(v) {
        return;
    }
    let bare_hex = matches!(v.len(), 3 | 6) && v.bytes().all(|b| b.is_ascii_hexdigit());
    let hash = if bare_hex { "#" } else { "" };
    let _ = write!(out, "{prop}:{hash}{v};");
}

/// Whether an attribute's text can go into a declaration as it is: it
/// must not end the declaration or open a block, so one attribute can
/// only ever set its own property.
fn safe(text: &str) -> bool {
    !text.contains([';', '{', '}', '\\', '!'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_follow_the_html_rules() {
        assert_eq!(integer(" +12px"), Some(12));
        assert_eq!(integer("x"), None);
        let mut out = String::new();
        dimension(&mut out, "width", "50.5%", false);
        dimension(&mut out, "height", "0", false);
        dimension(&mut out, "height", "20abc", true);
        assert_eq!(out, "width:50.5%;height:20px;");
    }

    #[test]
    fn colors_get_their_hash_and_cannot_break_out() {
        let mut out = String::new();
        color(&mut out, "color", "ff0000");
        color(&mut out, "color", "red;width:9px");
        color(&mut out, "color", "navy");
        assert_eq!(out, "color:#ff0000;color:navy;");
    }
}
