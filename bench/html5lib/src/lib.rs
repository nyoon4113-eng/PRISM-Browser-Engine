// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reads the html5lib tree-construction tests and writes a Tiny DOM in
//! the same text format, so the two can be compared line for line.
//!
//! The tests live in `.dat` files (github.com/html5lib/html5lib-tests,
//! folder `tree-construction`; the Web Platform Tests carry a copy). Each
//! test is a few sections, each starting with a line like `#data`:
//!
//! ```text
//! #data
//! <p>One<p>Two
//! #errors
//! (1,3): expected-doctype-but-got-start-tag
//! #document
//! | <html>
//! |   <head>
//! |   <body>
//! |     <p>
//! |       "One"
//! |     <p>
//! |       "Two"
//! ```
//!
//! The tree is one node per line after `| `, two spaces deeper for each
//! level: `<tag>` for an element, `name="value"` for its attributes (in
//! name order), `"text"` for text, `<!-- x -->` for a comment and
//! `<!DOCTYPE x>` for a doctype. Elements from SVG and MathML show their
//! namespace, as `<svg svg>`, and a `<template>`'s contents sit under a
//! line that says `content`.

use prism_dom::{Dom, Namespace, NodeId, NodeKind};

/// One tree-construction test.
#[derive(Debug, Clone, Default)]
pub struct Test {
    /// The `.dat` file and the test's number in it, from 1.
    pub name: String,
    /// The page to read.
    pub data: String,
    /// The tree the spec builds, in the format above, without the `| `.
    pub document: String,
    /// The context element of a fragment test (`#document-fragment`):
    /// the page is read as if it were that element's `innerHTML`.
    pub fragment: Option<String>,
    /// `Some(true)` for a test that holds only with scripting on,
    /// `Some(false)` only with it off, `None` for both.
    pub scripting: Option<bool>,
}

/// Why a test can't run against PRISM yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Skip {
    /// It needs scripting on, and PRISM reads pages with scripting off.
    ScriptOn,
    /// It reads a fragment, as `innerHTML` does; PRISM has no way to yet.
    Fragment,
}

impl Skip {
    pub fn name(self) -> &'static str {
        match self {
            Self::ScriptOn => "need scripting on",
            Self::Fragment => "read a fragment",
        }
    }
}

impl Test {
    /// Why this test can't run against PRISM yet, if it can't.
    pub fn skip(&self) -> Option<Skip> {
        if self.scripting == Some(true) {
            return Some(Skip::ScriptOn);
        }
        self.fragment.is_some().then_some(Skip::Fragment)
    }
}

/// Reads every test in one `.dat` file. `file` names it in each test's
/// name.
pub fn parse(file: &str, text: &str) -> Vec<Test> {
    let mut tests = Vec::new();
    let mut test: Option<Test> = None;
    let mut section = "";
    for line in text.split('\n') {
        // A test ends at the next `#data`; a section at the next header.
        if line == "#data" {
            tests.extend(test.take());
            test = Some(Test {
                name: format!("{file} #{}", tests.len() + 1),
                ..Test::default()
            });
            section = "#data";
            continue;
        }
        let Some(t) = test.as_mut() else { continue };
        match line {
            "#errors" | "#new-errors" | "#document" | "#document-fragment" => {
                section = line;
                continue;
            }
            "#script-on" | "#script-off" => {
                t.scripting = Some(line == "#script-on");
                continue;
            }
            _ => {}
        }
        match section {
            "#data" => {
                t.data.push_str(line);
                t.data.push('\n');
            }
            "#document-fragment" => t.fragment = Some(line.trim().to_owned()),
            "#document" => {
                let node = line.strip_prefix("| ").unwrap_or(line);
                if !t.document.is_empty() {
                    t.document.push('\n');
                }
                t.document.push_str(node);
            }
            _ => {}
        }
    }
    tests.extend(test);
    for t in &mut tests {
        // The page's last line ends where `#errors` starts, and each test
        // is followed by a blank line, which isn't part of its tree.
        t.data.pop();
        while t.document.ends_with('\n') {
            t.document.pop();
        }
    }
    tests
}

/// Writes a page's tree in the html5lib format, without the `| `.
pub fn dump(dom: &Dom) -> String {
    let mut out = String::new();
    for child in dom.children(Dom::ROOT) {
        write_node(dom, child, 0, &mut out);
    }
    out.pop();
    out
}

fn write_node(dom: &Dom, node: NodeId, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    match dom.kind(node) {
        NodeKind::Text => {
            out.push_str(&format!("{indent}\"{}\"\n", dom.name(node)));
        }
        NodeKind::Comment => out.push_str(&format!("{indent}<!-- {} -->\n", dom.name(node))),
        NodeKind::Doctype => {
            let name = dom.name(node);
            match dom.doctype_ids(node) {
                (None, None) => out.push_str(&format!("{indent}<!DOCTYPE {name}>\n")),
                (p, s) => out.push_str(&format!(
                    "{indent}<!DOCTYPE {name} \"{}\" \"{}\">\n",
                    p.unwrap_or(""),
                    s.unwrap_or("")
                )),
            }
        }
        NodeKind::Element => {
            let ns = dom.namespace(node);
            let prefix = match ns {
                Namespace::Html => "",
                Namespace::Svg => "svg ",
                Namespace::MathMl => "math ",
            };
            out.push_str(&format!("{indent}<{prefix}{}>\n", dom.name(node)));
            let mut attrs: Vec<(String, &str)> = dom
                .attrs(node)
                .map(|(n, v)| (attr_name(n, ns), v))
                .collect();
            attrs.sort_unstable();
            for (name, value) in attrs {
                out.push_str(&format!("{indent}  {name}=\"{value}\"\n"));
            }
            if let Some(content) = dom.template_content(node) {
                out.push_str(&format!("{indent}  content\n"));
                for child in dom.children(content) {
                    write_node(dom, child, depth + 2, out);
                }
            }
            for child in dom.children(node) {
                write_node(dom, child, depth + 1, out);
            }
        }
        NodeKind::Document | NodeKind::Fragment => {}
    }
}

/// An attribute's name as html5lib writes it: on SVG and MathML
/// elements, the XLink, XML and XMLNS ones show their namespace, as
/// `xlink href`.
fn attr_name(name: &str, ns: Namespace) -> String {
    const NAMESPACED: [&str; 11] = [
        "xlink:actuate",
        "xlink:arcrole",
        "xlink:href",
        "xlink:role",
        "xlink:show",
        "xlink:title",
        "xlink:type",
        "xml:lang",
        "xml:space",
        "xmlns",
        "xmlns:xlink",
    ];
    if ns != Namespace::Html && NAMESPACED.contains(&name) {
        name.replacen(':', " ", 1)
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "#data\n<p>One<p>Two\n#errors\n(1,3): expected-doctype\n#document\n\
        | <html>\n|   <head>\n|   <body>\n|     <p>\n|       \"One\"\n|     <p>\n|       \"Two\"\n\n\
        #data\n<b id=x class=y>a\nb\n#errors\n#document-fragment\ntd\n#document\n\
        | <b>\n|   class=\"y\"\n|   id=\"x\"\n|   \"a\nb\"\n\n\
        #data\n<!-- c --><svg></svg>\n#errors\n#script-on\n#document\n| <!--  c  -->\n";

    #[test]
    fn reads_every_section() {
        let tests = parse("sample.dat", SAMPLE);
        assert_eq!(tests.len(), 3);
        assert_eq!(tests[0].name, "sample.dat #1");
        assert_eq!(tests[0].data, "<p>One<p>Two");
        assert!(tests[0].document.ends_with("    <p>\n      \"Two\""));
        assert_eq!(tests[0].skip(), None);
        assert_eq!(tests[1].data, "<b id=x class=y>a\nb");
        assert_eq!(tests[1].fragment.as_deref(), Some("td"));
        assert_eq!(tests[1].skip(), Some(Skip::Fragment));
        assert_eq!(tests[2].skip(), Some(Skip::ScriptOn));
    }

    #[test]
    fn writes_the_same_format() {
        let tests = parse("sample.dat", SAMPLE);
        let dom = Dom::from_html(&tests[0].data);
        assert_eq!(dump(&dom), tests[0].document);
        let dom = Dom::from_html("<p b=2 a=1>x\ny");
        assert_eq!(
            dump(&dom),
            "<html>\n  <head>\n  <body>\n    <p>\n      a=\"1\"\n      b=\"2\"\n      \"x\ny\""
        );
    }

    #[test]
    fn writes_comments_doctypes_svg_and_templates() {
        let dom = Dom::from_html(
            "<!DOCTYPE html><!--a--><svg viewbox=1><path/></svg><template>t</template>",
        );
        assert_eq!(
            dump(&dom),
            "<!DOCTYPE html>\n<!-- a -->\n<html>\n  <head>\n  <body>\n    <svg svg>\n      \
             viewBox=\"1\"\n      <svg path>\n    <template>\n      content\n        \"t\""
        );
    }
}
