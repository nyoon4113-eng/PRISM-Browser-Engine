// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Presentational hints: old HTML attributes that style their element,
//! like `<td bgcolor="#f60">`, `<table width="85%">` and `<font
//! color=red>`.
//!
//! Each hint becomes a CSS declaration. They beat the user-agent sheet
//! and lose to every rule of the page, as if they came first among the
//! page's own rules with no specificity at all.
//!
//! Attribute text is never pasted into CSS as it is: each value is read
//! as a color, a length or a word first, so `bgcolor="red; color: blue"`
//! is not two declarations.

use prism_dom::{Dom, NodeId};
use std::fmt::Write;

/// The attributes hints read on the element itself. Two elements that
/// differ in one of them can differ in style, so they cannot share one.
const READ: [&str; 14] = [
    "align",
    "bgcolor",
    "border",
    "cellspacing",
    "color",
    "face",
    "height",
    "hspace",
    "nowrap",
    "size",
    "text",
    "valign",
    "vspace",
    "width",
];

/// Whether hints read attribute `name`.
pub(crate) fn reads(name: &str) -> bool {
    READ.contains(&name)
}

/// The CSS text of `el`'s presentational hints, empty if it has none.
/// `quirks` says the page has no `<!DOCTYPE>`.
pub(crate) fn hints(dom: &Dom, el: NodeId, quirks: bool) -> String {
    let mut out = String::new();
    let attr = |name: &str| dom.attr(el, name);
    match dom.name(el) {
        "body" => {
            put(
                &mut out,
                "background-color",
                attr("bgcolor").and_then(color),
            );
            put(&mut out, "color", attr("text").and_then(color));
        }
        "table" => {
            put(
                &mut out,
                "background-color",
                attr("bgcolor").and_then(color),
            );
            put(&mut out, "width", attr("width").and_then(length));
            put(&mut out, "height", attr("height").and_then(length));
            put(
                &mut out,
                "border-spacing",
                attr("cellspacing")
                    .and_then(pixels)
                    .map(|n| format!("{n}px")),
            );
            if let Some(n) = attr("border").map(|b| pixels(b).unwrap_or(1)) {
                put(
                    &mut out,
                    "border",
                    (n > 0).then(|| format!("{n}px outset grey")),
                );
            }
            match attr("align").map(str::to_ascii_lowercase).as_deref() {
                Some("left") => put(&mut out, "float", Some("left".into())),
                Some("right") => put(&mut out, "float", Some("right".into())),
                Some("center") => {
                    put(&mut out, "margin-left", Some("auto".into()));
                    put(&mut out, "margin-right", Some("auto".into()));
                }
                _ => {}
            }
            if quirks {
                // Old pages expect tables not to take these from around them.
                out.push_str(
                    "font-size:medium;font-weight:normal;font-style:normal;\
                     line-height:normal;white-space:normal;text-align:start;",
                );
            }
        }
        "tr" | "thead" | "tbody" | "tfoot" => {
            put(
                &mut out,
                "background-color",
                attr("bgcolor").and_then(color),
            );
            put(&mut out, "text-align", attr("align").and_then(align));
            put(&mut out, "vertical-align", attr("valign").and_then(valign));
            put(&mut out, "height", attr("height").and_then(length));
        }
        "td" | "th" => {
            put(
                &mut out,
                "background-color",
                attr("bgcolor").and_then(color),
            );
            put(&mut out, "width", attr("width").and_then(length));
            put(&mut out, "height", attr("height").and_then(length));
            put(&mut out, "text-align", attr("align").and_then(align));
            put(&mut out, "vertical-align", attr("valign").and_then(valign));
            if attr("nowrap").is_some() {
                put(&mut out, "white-space", Some("nowrap".into()));
            }
            if let Some(table) = table_of(dom, el) {
                let padding = dom.attr(table, "cellpadding").and_then(pixels);
                put(&mut out, "padding", padding.map(|n| format!("{n}px")));
                let border = dom.attr(table, "border").map(|b| pixels(b).unwrap_or(1));
                if border.is_some_and(|n| n > 0) {
                    put(&mut out, "border", Some("1px inset grey".into()));
                }
            }
        }
        "col" | "colgroup" => put(&mut out, "width", attr("width").and_then(length)),
        // An <svg>'s width and height are CSS lengths, in any unit.
        "svg" => {
            put(&mut out, "width", attr("width").and_then(unit_length));
            put(&mut out, "height", attr("height").and_then(unit_length));
        }
        // Not <canvas>: its width and height size its drawing surface,
        // which gives it a natural size and ratio instead.
        "img" | "iframe" | "video" | "embed" | "object" => {
            put(&mut out, "width", attr("width").and_then(length));
            put(&mut out, "height", attr("height").and_then(length));
            if dom.name(el) == "img" {
                match attr("align").map(str::to_ascii_lowercase).as_deref() {
                    Some("left") => put(&mut out, "float", Some("left".into())),
                    Some("right") => put(&mut out, "float", Some("right".into())),
                    Some(word) => put(&mut out, "vertical-align", valign(word)),
                    None => {}
                }
                let px = |n: u32| format!("{n}px");
                put(
                    &mut out,
                    "border-width",
                    attr("border").and_then(pixels).map(px),
                );
                let side = |v: u32| format!("{v}px");
                put(
                    &mut out,
                    "margin-left",
                    attr("hspace").and_then(pixels).map(side),
                );
                put(
                    &mut out,
                    "margin-right",
                    attr("hspace").and_then(pixels).map(side),
                );
                put(
                    &mut out,
                    "margin-top",
                    attr("vspace").and_then(pixels).map(side),
                );
                put(
                    &mut out,
                    "margin-bottom",
                    attr("vspace").and_then(pixels).map(side),
                );
            }
        }
        "hr" => put(&mut out, "width", attr("width").and_then(length)),
        "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "caption" | "legend" => {
            put(&mut out, "text-align", attr("align").and_then(align));
        }
        "font" => {
            put(&mut out, "color", attr("color").and_then(color));
            put(&mut out, "font-family", attr("face").and_then(face));
            put(&mut out, "font-size", attr("size").and_then(font_size));
        }
        _ => {}
    }
    out
}

fn put(out: &mut String, prop: &str, value: Option<String>) {
    if let Some(v) = value {
        let _ = write!(out, "{prop}:{v};");
    }
}

/// The table a cell belongs to: up through its row and row group.
fn table_of(dom: &Dom, cell: NodeId) -> Option<NodeId> {
    let mut at = cell;
    for _ in 0..3 {
        at = dom.parent(at)?;
        if dom.name(at) == "table" {
            return Some(at);
        }
    }
    None
}

/// A color attribute: a name, or hex digits with or without `#`.
fn color(v: &str) -> Option<String> {
    let v = v.trim();
    let bare = v.strip_prefix('#').unwrap_or(v);
    if bare.is_empty() || !bare.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let hex = bare.chars().all(|c| c.is_ascii_hexdigit());
    Some(match (hex, bare.len()) {
        (true, 3 | 6) => format!("#{bare}"),
        _ if v.starts_with('#') => return None,
        _ => bare.to_owned(),
    })
}

/// A width or height: a number of pixels, or a percentage.
fn length(v: &str) -> Option<String> {
    let v = v.trim();
    let digits = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(v.len());
    let n: f32 = v[..digits].parse().ok()?;
    let unit = if v[digits..].starts_with('%') {
        "%"
    } else {
        "px"
    };
    Some(format!("{n}{unit}"))
}

/// A length with its own unit, like `3em` or `24`, for `<svg>`.
fn unit_length(v: &str) -> Option<String> {
    let v = v.trim();
    let digits = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(v.len());
    let n: f32 = v[..digits].parse().ok()?;
    let unit = v[digits..].trim().to_ascii_lowercase();
    const UNITS: [&str; 12] = [
        "", "px", "%", "em", "rem", "ex", "pt", "pc", "cm", "mm", "in", "vw",
    ];
    UNITS
        .contains(&unit.as_str())
        .then(|| format!("{n}{}", if unit.is_empty() { "px" } else { &unit }))
}

/// A whole number of pixels, like `cellpadding="4"`.
fn pixels(v: &str) -> Option<u32> {
    let v = v.trim();
    let digits = v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len());
    v[..digits].parse().ok()
}

fn align(v: &str) -> Option<String> {
    let word = v.trim().to_ascii_lowercase();
    ["left", "right", "center", "justify"]
        .contains(&word.as_str())
        .then_some(word)
}

fn valign(v: &str) -> Option<String> {
    let word = v.trim().to_ascii_lowercase();
    Some(
        match word.as_str() {
            "top" | "texttop" => "top",
            "middle" | "center" | "absmiddle" => "middle",
            "bottom" | "absbottom" => "bottom",
            "baseline" => "baseline",
            _ => return None,
        }
        .into(),
    )
}

const GENERIC: [&str; 6] = [
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
];

/// `<font face="Verdana, Arial">`: names in quotes, between commas.
fn face(v: &str) -> Option<String> {
    let names: Vec<String> = v
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .filter(|n| {
            n.chars()
                .all(|c| c.is_alphanumeric() || c == ' ' || c == '-')
        })
        .map(
            |n| match GENERIC.contains(&n.to_ascii_lowercase().as_str()) {
                true => n.to_ascii_lowercase(),
                false => format!("\"{n}\""),
            },
        )
        .collect();
    (!names.is_empty()).then(|| names.join(","))
}

/// `<font size>`: 1 to 7, or a step up or down from 3.
fn font_size(v: &str) -> Option<String> {
    let v = v.trim();
    let (sign, rest) = match v.as_bytes().first()? {
        b'+' => (1, &v[1..]),
        b'-' => (-1, &v[1..]),
        _ => (0, v),
    };
    let n = pixels(rest)? as i32;
    let size = match sign {
        0 => n,
        s => 3 + s * n,
    };
    const WORDS: [&str; 7] = [
        "x-small",
        "small",
        "medium",
        "large",
        "x-large",
        "xx-large",
        "xxx-large",
    ];
    Some(WORDS[size.clamp(1, 7) as usize - 1].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_not_pasted() {
        assert_eq!(color("#ff6600").as_deref(), Some("#ff6600"));
        assert_eq!(color("f60").as_deref(), Some("#f60"));
        assert_eq!(color("red").as_deref(), Some("red"));
        assert_eq!(color("red; color: blue"), None);
        assert_eq!(length("85%").as_deref(), Some("85%"));
        assert_eq!(length("18").as_deref(), Some("18px"));
        assert_eq!(length("wide"), None);
        assert_eq!(font_size("+2").as_deref(), Some("x-large"));
        assert_eq!(font_size("9").as_deref(), Some("xxx-large"));
        assert_eq!(
            face("Verdana, sans-serif").as_deref(),
            Some("\"Verdana\",sans-serif")
        );
    }
}
