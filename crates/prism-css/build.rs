// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Turns the property table, `properties.txt`, into Rust code.
//!
//! For every longhand it writes a [`Prop`] name, a row of facts (name,
//! inherited, initial value, value type), a getter on `ComputedStyle` and,
//! for keyword values, numbered constants. Shorthands get a row saying
//! which longhands they set. The code lands in `properties.rs` in Cargo's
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
    let (mut longs, mut shorts) = (Vec::new(), Vec::new());
    for line in table.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('|').map(str::trim).collect();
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
            "pair" => 2,
            "side" => 3,
            "border" => 12,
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
    for prop in &props {
        writeln!(
            out,
            "        {:?} => Name::Long(Prop::{prop}),",
            kebab(prop)
        )
        .unwrap();
    }
    for (i, (name, ..)) in shorts.iter().enumerate() {
        writeln!(out, "        {name:?} => Name::Short(&SHORTHANDS[{i}]),").unwrap();
    }
    out += "        _ => return None,\n    })\n}\n\n";

    out += "impl ComputedStyle {\n";
    for (long, prop) in longs.iter().zip(&props) {
        writeln!(
            out,
            "    /// The computed `{}`.\n    pub fn {}(&self) -> &Value {{\n        &self.values[Prop::{prop} as usize]\n    }}",
            long.name,
            long.name.replace('-', "_")
        )
        .unwrap();
    }
    out += "}\n\n";

    out += "/// Keyword numbers: `Value::Keyword(kw::display::BLOCK)` is `display: block`.\npub mod kw {\n";
    for long in &longs {
        let words: Vec<&str> = match long.ty[0] {
            "keywords" | "display" => long.ty[1..].to_vec(),
            "length" => long.ty[1..]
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
            long.name.replace('-', "_")
        )
        .unwrap();
        for (i, word) in words.iter().enumerate() {
            writeln!(
                out,
                "        pub const {}: u8 = {i};",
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

/// Words in a `length` type that are switches, not keywords.
const FLAGS: [&str; 2] = ["min0", "percent"];

/// The Rust value of a type column, like `Type::Length { .. }`.
fn value_type(words: &[&str]) -> String {
    let quoted = |ws: &[&str]| {
        ws.iter()
            .map(|w| format!("{w:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match words[0] {
        "keywords" => format!("Type::Keywords(&[{}])", quoted(&words[1..])),
        // `block+ruby` in the table is the two-word value `block ruby`.
        "display" => format!(
            "Type::Display(&[{}])",
            quoted(&words[1..]).replace('+', " ")
        ),
        "length" => {
            let rest = &words[1..];
            let words: Vec<&str> = rest
                .iter()
                .copied()
                .filter(|w| !FLAGS.contains(w))
                .collect();
            format!(
                "Type::Length {{ min0: {}, percent: {}, words: &[{}] }}",
                rest.contains(&"min0"),
                rest.contains(&"percent"),
                quoted(&words)
            )
        }
        "line-width" | "color" | "font-family" | "font-size" | "font-style" | "font-weight"
        | "line-height" => {
            format!("Type::{}", camel(words[0]))
        }
        other => panic!("unknown value type {other}"),
    }
}

/// `margin-top` → `MarginTop`.
fn camel(name: &str) -> String {
    name.split('-')
        .map(|part| {
            let mut c = part.chars();
            c.next()
                .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        })
        .collect()
}

/// `MarginTop` → `margin-top`.
fn kebab(camel: &str) -> String {
    let mut out = String::new();
    for c in camel.chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

fn list(items: &[String], prefix: &str) -> String {
    items
        .iter()
        .map(|i| format!("{prefix}{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}
