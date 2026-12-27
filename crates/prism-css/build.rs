// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Turns the property table, `properties.txt`, into Rust code.
//!
//! For every longhand it writes a [`Prop`] name, a row of facts (name,
//! inherited, initial value, value type), a getter on `ComputedStyle` and,
//! for keyword values, numbered constants. Shorthands get a row saying
//! which longhands they set, and other names for a property (aliases)
//! lead to it. The code lands in `properties.rs` in Cargo's
//! output folder and is pulled in by `src/props.rs`.

use std::fmt::Write;

struct Long<'a> {
    name: &'a str,
    inherited: bool,
    initial: &'a str,
    ty: Vec<&'a str>,
}

fn main() {
    println!("cargo::rerun-if-changed=properties.txt");
    let table = std::fs::read_to_string("properties.txt").expect("read properties.txt");
    let (mut longs, mut shorts, mut aliases) = (Vec::new(), Vec::new(), Vec::new());
    for line in table.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('|').map(str::trim).collect();
        if let [name, "alias", target] = cols[..] {
            aliases.push((name, target));
            continue;
        }
        let [name, second, third, fourth] = cols[..] else {
            panic!("a row needs four columns: {line}");
        };
        let words: Vec<&str> = fourth.split_whitespace().collect();
        match second {
            "shorthand" => shorts.push((name, third, words)),
            "yes" | "no" => longs.push(Long {
                name,
                inherited: second == "yes",
                initial: third,
                ty: words,
            }),
            _ => panic!("inherited must be yes, no or shorthand: {line}"),
        }
    }

    let mut out = String::from("// Made by build.rs from properties.txt. Do not edit.\n\n");
    let names = |ls: &[Long]| ls.iter().map(|l| camel(l.name)).collect::<Vec<_>>();
    let props = names(&longs);

    out += "/// A CSS longhand property: one row of `properties.txt`.\n";
    out += "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]\npub enum Prop {\n";
    for (long, prop) in longs.iter().zip(&props) {
        writeln!(out, "    /// `{}`\n    {prop},", long.name).unwrap();
    }
    out += "}\n\n";
    writeln!(
        out,
        "/// How many longhand properties there are.\npub const COUNT: usize = {};\n",
        longs.len()
    )
    .unwrap();
    out += "impl Prop {\n    /// Every longhand, in table order.\n";
    writeln!(
        out,
        "    pub const ALL: [Prop; COUNT] = [{}];",
        list(&props, "Prop::")
    )
    .unwrap();
    out += "}\n\n";

    out += "pub(crate) static INFO: [Info; COUNT] = [\n";
    for long in &longs {
        writeln!(
            out,
            "    Info {{ name: {:?}, inherited: {}, initial: {:?}, ty: {} }},",
            long.name,
            long.inherited,
            long.initial,
            value_type(&long.ty)
        )
        .unwrap();
    }
    out += "];\n\n";

    writeln!(
        out,
        "pub(crate) static SHORTHANDS: [Shorthand; {}] = [",
        shorts.len()
    )
    .unwrap();
    for (name, split, words) in &shorts {
        let wanted = match *split {
            "box4" => 4,
            "pair" | "slash" | "place" | "container" | "list-style" | "text-box"
            | "white-space" => 2,
            "side" | "flex" => 3,
            "border" => 12,
            "sides" => 6,
            "font" => 5,
            "background" => words.len().clamp(4, 5),
            "animation" => 8,
            "area" => 4,
            "template" => 3,
            "grid" => 6,
            "any" => words.len(),
            _ => panic!("unknown way to split {name}: {split}"),
        };
        assert_eq!(words.len(), wanted, "{name} must list {wanted} longhands");
        let parts: Vec<String> = words
            .iter()
            .map(|w| {
                assert!(
                    longs.iter().any(|l| l.name == *w),
                    "{name}: no longhand {w}"
                );
                camel(w)
            })
            .collect();
        writeln!(
            out,
            "    Shorthand {{ split: Split::{}, longhands: &[{}] }},",
            camel(split),
            list(&parts, "Prop::")
        )
        .unwrap();
    }
    out += "];\n\n";

    out += "/// Finds a longhand or shorthand by its lowercase name.\n";
    out += "pub(crate) fn lookup(name: &str) -> Option<Name> {\n    Some(match name {\n";
    for (long, prop) in longs.iter().zip(&props) {
        writeln!(out, "        {:?} => Name::Long(Prop::{prop}),", long.name).unwrap();
    }
    for (i, (name, ..)) in shorts.iter().enumerate() {
        writeln!(out, "        {name:?} => Name::Short(&SHORTHANDS[{i}]),").unwrap();
    }
    for (name, target) in &aliases {
        writeln!(out, "        {name:?} => return lookup({target:?}),").unwrap();
    }
    out += "        _ => return None,\n    })\n}\n\n";

    out += "impl ComputedStyle {\n";
    for (long, prop) in longs.iter().zip(&props) {
        writeln!(
            out,
            "    /// The computed `{}`.\n    pub fn {}(&self) -> &Value {{\n        self.get(Prop::{prop})\n    }}",
            long.name,
            long.name.trim_start_matches('-').replace('-', "_")
        )
        .unwrap();
    }
    out += "}\n\n";

    out += "/// Keyword numbers: `Value::Keyword(kw::display::BLOCK)` is `display: block`.\npub mod kw {\n";
    for long in &longs {
        // A list's keywords are those of the type it lists.
        let ty = match long.ty[0] {
            "list" => &long.ty[1..],
            _ => &long.ty[..],
        };
        let words: Vec<&str> = match ty[0] {
            "keywords" | "display" | "align" | "flags" | "counter" => ty[1..].to_vec(),
            "length" | "integer" => ty[1..]
                .iter()
                .copied()
                .filter(|w| !FLAGS.contains(w))
                .collect(),
            _ => continue,
        };
        if words.is_empty() {
            continue;
        }
        writeln!(
            out,
            "    /// Keywords of `{}`.\n    pub mod {} {{",
            long.name,
            long.name.trim_start_matches('-').replace('-', "_")
        )
        .unwrap();
        for (i, word) in words.iter().enumerate() {
            // `a=b` is another way to write `b`: it gets no number.
            if word.contains('=') {
                continue;
            }
            // Flags are bits: the first word is none of them.
            let number = match ty[0] {
                "flags" if i > 0 => 1 << (i - 1),
                _ => i,
            };
            writeln!(
                out,
                "        pub const {}: u8 = {number};",
                word.replace(['-', '+'], "_").to_uppercase()
            )
            .unwrap();
        }
        out += "    }\n";
    }
    out += "}\n";

    let path = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("properties.rs");
    std::fs::write(path, out).expect("write properties.rs");
}

/// Words in a `length`, `number` or `integer` type that are switches,
/// not keywords.
const FLAGS: [&str; 3] = ["min0", "percent", "0to1"];

/// The Rust value of a type column, like `Type::Length { .. }`.
fn value_type(words: &[&str]) -> String {
    let quoted = |ws: &[&str]| {
        ws.iter()
            .map(|w| format!("{w:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let rest = &words[1..];
    let switch = |w: &str| rest.contains(&w);
    let plain: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|w| !FLAGS.contains(w))
        .collect();
    match words[0] {
        "list" => format!("Type::List(&{})", value_type(rest)),
        "time" => format!("Type::Time {{ min0: {} }}", switch("min0")),
        // `a+b` is the two-word value `a b`.
        "keywords" | "align" | "flags" | "counter" => format!(
            "Type::{}(&[{}])",
            camel(words[0]),
            quoted(rest).replace('+', " ")
        ),
        "integer" => format!("Type::Integer(&[{}])", quoted(&plain)),
        "number" => format!(
            "Type::Number {{ min0: {}, percent: {}, up_to_1: {} }}",
            switch("min0"),
            switch("percent"),
            switch("0to1")
        ),
        // `block+ruby` in the table is the two-word value `block ruby`.
        "display" => format!(
            "Type::Display(&[{}])",
            quoted(&words[1..]).replace('+', " ")
        ),
        "length" => format!(
            "Type::Length {{ min0: {}, percent: {}, words: &[{}] }}",
            switch("min0"),
            switch("percent"),
            quoted(&plain)
        ),
        "line-width" | "color" | "font-family" | "font-size" | "font-style" | "font-weight"
        | "font-axes" | "line-height" | "spacing" | "tracks" | "auto-tracks" | "grid-line"
        | "areas" | "easing" | "transform" | "translate" | "rotate" | "scale" | "origin"
        | "names" | "count" | "ratio" | "shadow" | "image" | "repeat" | "clip" | "content"
        | "intrinsic" => {
            format!("Type::{}", camel(words[0]))
        }
        "position" => format!("Type::Position {{ three: {} }}", switch("three")),
        "bg-size" => "Type::BgSize".into(),
        other => panic!("unknown value type {other}"),
    }
}

/// `margin-top` → `MarginTop`, and `-webkit-line-clamp` → `WebkitLineClamp`.
fn camel(name: &str) -> String {
    name.split('-')
        .map(|part| {
            let mut c = part.chars();
            c.next()
                .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        })
        .collect()
}

fn list(items: &[String], prefix: &str) -> String {
    items
        .iter()
        .map(|i| format!("{prefix}{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}
