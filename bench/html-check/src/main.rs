// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Checks PRISM's HTML reader against html5ever on random broken pages.
//!
//! `html-check [cases] [seed]` makes `cases` pages (20,000 by default)
//! from a fixed seed, so every run sees the same pages. Each page is a
//! string of pieces: tags in odd places, stray end tags, tables inside
//! paragraphs, SVG inside tables, broken comments, character references
//! and so on. Both readers build a tree, both trees are written in the
//! html5lib text format, and the two texts must be equal.
//!
//! `html-check html5lib <folder of .dat files>` instead runs html5ever
//! on the html5lib tests (whole pages, scripting off) and names the ones
//! it fails, which shows where html5ever is older than the spec.
//!
//! When they differ, the checker shrinks the page, dropping pieces while
//! the trees still differ, and prints the smallest page it found, so a
//! person can see the one rule that disagrees. The count of pages that
//! agree goes to the file `PRISM_SCORES` names, for the CI ratchet.
//!
//! The pages leave out four things where html5ever is older than the
//! spec, and the html5lib tests check PRISM on them instead:
//!
//! - processing instructions (`<?php x?>`), which the spec added lately;
//! - the `search` element, which html5ever does not treat as a block;
//! - the old `isindex` element, which it still treats as one;
//! - a doctype after the start, which html5ever drops before the tree
//!   builder sees it, so it does not end a run of table text.

use std::fmt::Write as _;

use html5ever::tendril::TendrilSink;
use html5ever::tree_builder::TreeBuilderOpts;
use html5ever::{ParseOpts, ns, parse_document};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use prism_dom::Dom;

fn main() {
    let all: Vec<String> = std::env::args().skip(1).collect();
    if let [mode, dir] = &all[..]
        && mode == "html5lib"
    {
        return grade_html5ever(dir);
    }
    let mut args = all.iter().map(|a| a.parse::<u64>());
    let cases = args.next().and_then(Result::ok).unwrap_or(20_000);
    let seed = args.next().and_then(Result::ok).unwrap_or(2026);
    let mut rng = Rng(seed | 1);
    let (mut agree, mut gaps, mut differ) = (0u64, 0u64, 0u64);
    for case in 0..cases {
        let pieces = page(&mut rng);
        if ours(&pieces.concat()) == theirs(&pieces.concat()) {
            agree += 1;
            continue;
        }
        let small = shrink(pieces);
        if html5ever_gap(&small) {
            gaps += 1;
            continue;
        }
        differ += 1;
        if differ <= 10 {
            println!("case {case} differs; smallest page: {small:?}");
            println!("PRISM:\n{}\nhtml5ever:\n{}\n", ours(&small), theirs(&small));
        }
    }
    let pct = 100.0 * agree as f64 / cases.max(1) as f64;
    println!("html5ever agrees on {agree} of {cases} pages ({pct:.2}%), seed {seed}");
    println!("{gaps} differ where html5ever is behind the spec, {differ} differ otherwise");
    record("htmlcheck.agree", agree);
    record("htmlcheck.cases", cases);
    if differ > 0 {
        std::process::exit(1);
    }
}

/// Whether a shrunk page holds something html5ever reads by older rules
/// than the spec. PRISM is checked on each by tests instead.
///
/// - Table parts inside a template: html5ever drops a form there (it
///   fails html5lib `template.dat` test 117), drops a reopened `thead`
///   (`<template><thead><thead>` keeps both, as `<table><thead><thead>`
///   does in both readers), and does not count a template as a table for
///   text, so it copies formatting elements the spec leaves alone.
/// - `selectedcontent`: html5ever fills it only on a written `</option>`
///   (it fails html5lib `webkit02.dat` tests 45 to 48).
/// - MathML `mi`, `mo`, `mn`, `ms`, `mtext`, `annotation-xml` and SVG
///   `title`, `desc`, `foreignObject`: the spec counts them as special
///   elements that tags cannot close past, and html5ever's list of
///   special elements leaves them out.
/// - `</>` between `<pre>` or `<listing>` and a newline: it makes no
///   token, so the spec still drops the newline, and html5ever keeps it.
fn html5ever_gap(page: &str) -> bool {
    let has = |tag: &str| page.contains(&format!("<{tag}"));
    let table = [
        "form", "caption", "col", "thead", "tbody", "tfoot", "tr", "td", "th",
    ];
    let math = ["mi", "mo", "mn", "ms", "mtext", "annotation-xml"];
    (has("template") && table.into_iter().any(has))
        || has("selectedcontent")
        || math.into_iter().any(has)
        || (has("svg") && ["title", "desc", "foreignObject"].into_iter().any(has))
        || ((has("pre") || has("listing")) && page.contains("</>"))
}

/// Runs html5ever on the html5lib tests it can read and names the ones
/// whose tree differs from the spec's.
fn grade_html5ever(dir: &str) {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("could not read {dir}: {e}"))
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "dat"))
        .collect();
    files.sort();
    let (mut total, mut pass) = (0, 0);
    for path in &files {
        let file = path.file_name().and_then(|f| f.to_str()).unwrap_or("?");
        let text = std::fs::read_to_string(path).expect("a readable .dat file");
        for test in prism_html5lib::parse(file, &text) {
            if test.fragment.is_some() || test.scripting == Some(true) {
                continue;
            }
            total += 1;
            if theirs(&test.data) == tidy(&test.document) {
                pass += 1;
            } else {
                println!("html5ever fails {}: {:?}", test.name, test.data);
            }
        }
    }
    println!("html5ever passes {pass} of {total} html5lib page tests");
}

/// Appends `name value` to the file `PRISM_SCORES` names, if any.
fn record(name: &str, value: u64) {
    let Some(path) = std::env::var_os("PRISM_SCORES").filter(|p| !p.is_empty()) else {
        return;
    };
    let line = format!("{name} {value}\n");
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

/// Drops pieces, one at a time, while the two trees still differ.
fn shrink(mut pieces: Vec<String>) -> String {
    let differs = |p: &[String]| {
        let html = p.concat();
        ours(&html) != theirs(&html)
    };
    let mut i = 0;
    while i < pieces.len() {
        let removed = pieces.remove(i);
        if !differs(&pieces) {
            pieces.insert(i, removed);
            i += 1;
        }
    }
    pieces.concat()
}

/// PRISM's tree in the html5lib format.
fn ours(html: &str) -> String {
    let dom = Dom::from_html(html);
    tidy(&prism_html5lib::dump(&dom, Dom::ROOT))
}

/// html5ever's tree in the html5lib format.
fn theirs(html: &str) -> String {
    let opts = ParseOpts {
        tree_builder: TreeBuilderOpts {
            scripting_enabled: false,
            ..TreeBuilderOpts::default()
        },
        ..ParseOpts::default()
    };
    let dom = parse_document(RcDom::default(), opts).one(html);
    let mut out = String::new();
    for child in dom.document.children.borrow().iter() {
        write_node(child, 0, &mut out);
    }
    out.pop();
    tidy(&out)
}

/// html5ever keeps no difference between a missing doctype id and an
/// empty one, so both sides write `""` ids as if they were missing.
fn tidy(tree: &str) -> String {
    tree.replace(" \"\" \"\">", ">")
}

fn write_node(node: &Handle, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    match &node.data {
        NodeData::Text { contents } => {
            let _ = writeln!(out, "{indent}\"{}\"", contents.borrow());
        }
        NodeData::Comment { contents } => {
            let _ = writeln!(out, "{indent}<!-- {contents} -->");
        }
        NodeData::Doctype {
            name,
            public_id,
            system_id,
        } => {
            let _ = writeln!(
                out,
                "{indent}<!DOCTYPE {name} \"{public_id}\" \"{system_id}\">"
            );
        }
        NodeData::Element {
            name,
            attrs,
            template_contents,
            ..
        } => {
            let prefix = match name.ns {
                ns!(svg) => "svg ",
                ns!(mathml) => "math ",
                _ => "",
            };
            let _ = writeln!(out, "{indent}<{prefix}{}>", name.local);
            let mut list: Vec<(String, String)> = attrs
                .borrow()
                .iter()
                .map(|a| {
                    let space = match a.name.ns {
                        ns!(xlink) => "xlink ",
                        ns!(xml) => "xml ",
                        ns!(xmlns) => "xmlns ",
                        _ => "",
                    };
                    (format!("{space}{}", a.name.local), a.value.to_string())
                })
                .collect();
            list.sort_unstable();
            for (name, value) in list {
                let _ = writeln!(out, "{indent}  {name}=\"{value}\"");
            }
            if let Some(content) = template_contents.borrow().as_ref() {
                let _ = writeln!(out, "{indent}  content");
                for child in content.children.borrow().iter() {
                    write_node(child, depth + 2, out);
                }
            }
            for child in node.children.borrow().iter() {
                write_node(child, depth + 1, out);
            }
        }
        NodeData::Document | NodeData::ProcessingInstruction { .. } => {}
    }
}

/// A small random number maker (xorshift64*): same seed, same pages.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
}

/// Tag names the pages use: the ones with special rules, plus a few
/// plain ones and SVG and MathML names.
const TAGS: &[&str] = &[
    "html",
    "head",
    "body",
    "title",
    "meta",
    "link",
    "base",
    "style",
    "script",
    "noscript",
    "template",
    "div",
    "p",
    "span",
    "a",
    "b",
    "i",
    "u",
    "s",
    "em",
    "nobr",
    "font",
    "big",
    "code",
    "table",
    "caption",
    "colgroup",
    "col",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "td",
    "th",
    "form",
    "input",
    "select",
    "option",
    "optgroup",
    "textarea",
    "button",
    "label",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "h1",
    "h2",
    "pre",
    "listing",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "frameset",
    "frame",
    "br",
    "hr",
    "img",
    "image",
    "area",
    "embed",
    "wbr",
    "keygen",
    "applet",
    "marquee",
    "object",
    "ruby",
    "rb",
    "rt",
    "rtc",
    "rp",
    "svg",
    "math",
    "foreignObject",
    "desc",
    "mi",
    "mo",
    "mtext",
    "annotation-xml",
    "malignmark",
    "mglyph",
    "path",
    "clipPath",
    "center",
    "address",
    "main",
    "menu",
    "summary",
    "details",
    "dialog",
    "fieldset",
    "header",
    "nav",
    "selectedcontent",
    "plaintext",
    "sarcasm",
];

const ATTRS: &[&str] = &[
    "",
    "",
    "",
    " id=x",
    " class='a b'",
    " x=1 x=2",
    " href",
    " xlink:href=u",
    " definitionURL=d",
    " encoding=text/html",
    " color=red",
    " type=hidden",
    " selected",
    " xmlns=foo",
    " viewbox=0",
];

const TEXT: &[&str] = &[
    "a",
    " ",
    "\n",
    "x y",
    "&amp;",
    "&lt",
    "&notin",
    "&noti;",
    "&#128;",
    "&#x0;",
    "\0",
    "\r\n",
    "\u{e9}",
    "\t",
    "&#x110000;",
];

const OTHER: &[&str] = &[
    "<!--c-->",
    "<!-->",
    "<!--a--!>",
    "<!-- -- -->",
    "<!--",
    "<?xml x?>",
    "<?1 x>",
    "<",
    "</>",
    "</ x>",
    "<a<b>",
    "<p/>",
    "<!x>",
];

/// Doctypes, which a page may start with.
const DOCTYPES: &[&str] = &[
    "<!DOCTYPE html>",
    "<!doctype html public \"-//W3C//DTD HTML 4.01 Transitional//EN\">",
    "<!DOCTYPE html SYSTEM \"about:legacy-compat\">",
    "<!DOCTYPE>",
];

/// One random page as a list of pieces.
fn page(rng: &mut Rng) -> Vec<String> {
    let count = 1 + rng.below(40);
    let doctype = (rng.below(4) == 0).then(|| rng.pick(DOCTYPES).to_owned());
    let body = (0..count).map(|_| {
        let name = rng.pick(TAGS);
        match rng.below(10) {
            0..=3 => {
                let close = if rng.below(8) == 0 { "/" } else { "" };
                format!("<{name}{}{close}>", rng.pick(ATTRS))
            }
            4..=5 => format!("</{name}>"),
            6..=8 => rng.pick(TEXT).to_owned(),
            _ => rng.pick(OTHER).to_owned(),
        }
    });
    doctype.into_iter().chain(body).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_pages() {
        let (mut a, mut b) = (Rng(7), Rng(7));
        assert_eq!(page(&mut a), page(&mut b));
    }

    #[test]
    fn readers_agree_on_a_plain_page() {
        let html = "<!DOCTYPE html><p class=x>Hi<b>there</table>";
        assert_eq!(ours(html), theirs(html));
    }

    #[test]
    fn shrink_keeps_a_difference() {
        // A processing instruction is the one thing html5ever reads
        // differently, so the shrunk page must still hold it.
        let pieces = vec!["<p>".into(), "<?php x?>".into(), "a".into()];
        assert!(shrink(pieces).contains("<?php"));
    }
}
