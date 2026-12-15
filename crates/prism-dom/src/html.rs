// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A small HTML loader that fills a Tiny DOM. It follows the main rules
//! browsers use to repair messy pages, from the HTML spec's tree builder:
//!
//! - **Implied elements.** Every page gets `<html>`, `<head>` and `<body>`,
//!   and a table row gets its `<tbody>`, even when the page leaves them out.
//! - **Tags that close themselves.** A new `<p>`, `<li>`, `<dd>`, `<dt>`,
//!   `<option>`, heading, table row or cell closes the one before it, and
//!   block elements close an open `<p>`.
//! - **Formatting that overlaps.** `<b>`, `<i>`, `<a>`, `<font>` and the
//!   other formatting elements carry on past a block that closes them, and
//!   `<b><i></b></i>` is untangled the way browsers do.
//! - **Character references.** `&amp;`, `&#169;`, `&#xA9;` and all the
//!   named ones are decoded (see the `refs` module).
//!
//! It skips the rarer rules: moving stray text out of tables, blocks inside
//! formatting elements, `<template>`, frames, SVG and MathML. PRISM runs no
//! scripts yet, so `<noscript>` holds markup, as in a browser with
//! JavaScript off.

use crate::dom::{Dom, Namespace, NodeId, NodeKind};
use crate::foreign;
use crate::refs::decode;
use std::borrow::Cow;

/// Elements that never have children.
const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Elements whose content is plain text up to their end tag.
const RAW: [&str; 4] = ["script", "style", "textarea", "title"];

/// Elements that belong in `<head>` when they come before the body.
const HEAD: [&str; 8] = [
    "base", "link", "meta", "noscript", "script", "style", "template", "title",
];

/// Start tags that close an open `<p>`. `<table>` does too, except on
/// pages with no `<!DOCTYPE>` (quirks mode).
#[rustfmt::skip]
const CLOSES_P: [&str; 38] = [
    "address", "article", "aside", "blockquote", "center", "dd", "details", "dialog", "dir", "div",
    "dl", "dt", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5",
    "h6", "header", "hgroup", "hr", "li", "main", "menu", "nav", "ol", "p", "pre", "section",
    "summary", "ul", "xmp", "plaintext",
];

const HEADINGS: [&str; 6] = ["h1", "h2", "h3", "h4", "h5", "h6"];

const TABLE_PARTS: [&str; 10] = [
    "caption", "col", "colgroup", "table", "tbody", "td", "tfoot", "th", "thead", "tr",
];

/// Elements that stay in effect until their end tag, even across blocks.
const FORMATTING: [&str; 14] = [
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

/// Elements that start a fresh set of formatting, like a table cell.
const MARKERS: [&str; 7] = [
    "applet", "caption", "marquee", "object", "td", "template", "th",
];

/// Where a search for an open element stops: an end tag inside a table
/// cell can't close an element outside the table.
const SCOPE: [&str; 9] = [
    "applet", "caption", "html", "marquee", "object", "table", "td", "template", "th",
];
const BUTTON_SCOPE: [&str; 10] = [
    "applet", "button", "caption", "html", "marquee", "object", "table", "td", "template", "th",
];
const LIST_SCOPE: [&str; 11] = [
    "applet", "caption", "html", "marquee", "object", "ol", "table", "td", "template", "th", "ul",
];
const TABLE_SCOPE: [&str; 3] = ["html", "table", "template"];

/// Elements a new `<li>`, `<dd>` or `<dt>` won't look past for one to close.
const ITEM_STOPS: [&str; 20] = [
    "applet", "body", "button", "caption", "dl", "html", "marquee", "menu", "object", "ol",
    "select", "table", "tbody", "td", "template", "tfoot", "th", "thead", "tr", "ul",
];

/// Elements an unknown end tag won't look past: `</span>` inside a
/// `<button>` can't close a `<span>` outside it.
#[rustfmt::skip]
const SPECIAL: [&str; 83] = [
    "address", "applet", "area", "article", "aside", "base", "basefont", "bgsound", "blockquote",
    "body", "br", "button", "caption", "center", "col", "colgroup", "dd", "details", "dir", "div",
    "dl", "dt", "embed", "fieldset", "figcaption", "figure", "footer", "form", "frame", "frameset",
    "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hgroup", "hr", "html", "iframe", "img",
    "input", "keygen", "li", "link", "listing", "main", "marquee", "menu", "meta", "nav",
    "noembed", "noframes", "noscript", "object", "ol", "p", "param", "plaintext", "pre", "script",
    "search", "section", "select", "source", "style", "summary", "table", "tbody", "td",
    "template", "textarea", "tfoot", "th", "thead", "title", "tr", "track", "ul", "wbr", "xmp",
];

/// A tag's attributes. Most names are already lowercase and most values
/// have no references, so both borrow from the page.
type Attrs<'a> = Vec<(Cow<'a, str>, Cow<'a, str>)>;

pub(crate) fn load(html: &str) -> Dom {
    let mut b = Builder::new();
    let mut rest = html;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            b.text(rest);
            break;
        };
        b.text(&rest[..lt]);
        rest = &rest[lt..];
        if rest.starts_with("<!")
            || rest.starts_with("<?")
            || rest.starts_with("</") && !rest[2..].starts_with(|c: char| c.is_ascii_alphabetic())
        {
            rest = b.markup(rest);
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = find(r, b'>').unwrap_or(r.len());
            b.end(&lower(r[..end].trim()));
            rest = after(r, '>');
        } else if rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            let (tag, attrs, closed, r) = read_tag(&rest[1..]);
            let element = b.start(&tag, &attrs, closed);
            rest = r;
            if RAW.contains(&&*tag) && b.dom.namespace(element) == Namespace::Html {
                let end = raw_end(rest, &tag);
                let text = &rest[..end];
                let text = match &*tag {
                    "title" | "textarea" => decode(text, false),
                    _ => Cow::Borrowed(text),
                };
                if !text.is_empty() {
                    let node = b.dom.create_text(&text);
                    b.dom.link(element, node, None);
                }
                rest = after(&rest[end..], '>');
            }
        } else {
            b.text("<");
            rest = &rest[1..];
        }
    }
    // Even an empty page has a head and a body.
    b.ensure_body();
    b.dom.shrink();
    b.dom
}

/// Reads a comment after its `<!--`: its text, and the rest.
fn read_comment(s: &str) -> (&str, &str) {
    for start in ["->", ">"] {
        if let Some(rest) = s.strip_prefix(start) {
            return ("", rest);
        }
    }
    let mut from = 0;
    while let Some(at) = s[from..].find("--").map(|at| at + from) {
        for end in [">", "!>"] {
            if s[at + 2..].starts_with(end) {
                return (&s[..at], &s[at + 2 + end.len()..]);
            }
        }
        from = at + 1;
    }
    // The page ended inside the comment.
    let text = ["--!", "--", "-"].iter().find_map(|t| s.strip_suffix(t));
    (text.unwrap_or(s), "")
}

/// Reads a doctype after `<!DOCTYPE`: its name and its public and system
/// ids, each `None` when missing, and the rest.
fn read_doctype(s: &str) -> (String, Option<&str>, Option<&str>, &str) {
    let end = s.find('>').unwrap_or(s.len());
    let rest = s.get(end + 1..).unwrap_or("");
    let s = s[..end].trim_start_matches(|c: char| c.is_ascii_whitespace());
    let name_end = s.find(|c: char| c.is_ascii_whitespace()).unwrap_or(s.len());
    let name = s[..name_end].to_ascii_lowercase().replace('\0', "\u{fffd}");
    let mut s = s[name_end..].trim_start_matches(|c: char| c.is_ascii_whitespace());
    let (mut public, mut system) = (None, None);
    let keyword = s.get(..6).map(str::to_ascii_lowercase);
    match keyword.as_deref() {
        Some("public") => {
            s = &s[6..];
            public = quoted(&mut s);
            if public.is_some() {
                system = quoted(&mut s);
            }
        }
        Some("system") => {
            s = &s[6..];
            system = quoted(&mut s);
        }
        _ => {}
    }
    (name, public, system, rest)
}

/// A quoted doctype id at the start of `s`, moving `s` past it.
fn quoted<'a>(s: &mut &'a str) -> Option<&'a str> {
    let t = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let q = t.chars().next().filter(|&c| c == '"' || c == '\'')?;
    let close = t[1..].find(q).map_or(t.len(), |e| e + 1);
    *s = t.get(close + 1..).unwrap_or("");
    Some(&t[1..close])
}

/// Reads a start tag after its `<`: its name, its attributes, whether it
/// ends with `/>`, and the rest.
fn read_tag(s: &str) -> (Cow<'_, str>, Attrs<'_>, bool, &str) {
    let name_end = s
        .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
        .unwrap_or(s.len());
    let tag = lower(&s[..name_end]);
    let mut attrs = Attrs::new();
    let mut rest = &s[name_end..];
    let mut closed = false;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if let Some(r) = rest.strip_prefix('/') {
            closed = r.starts_with('>');
            rest = r;
            continue;
        }
        if rest.is_empty() {
            break;
        }
        if let Some(r) = rest.strip_prefix('>') {
            rest = r;
            break;
        }
        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || "=>/".contains(c))
            .unwrap_or(rest.len())
            .max(1);
        let name = lower(&rest[..end]);
        rest = rest[end..].trim_start_matches(|c: char| c.is_ascii_whitespace());
        let value = match rest.strip_prefix('=') {
            None => "",
            Some(r) => {
                let r = r.trim_start_matches(|c: char| c.is_ascii_whitespace());
                match r.chars().next() {
                    Some(q @ ('"' | '\'')) => {
                        let end = find(&r[1..], q as u8).map_or(r.len(), |e| e + 1);
                        rest = r.get(end + 1..).unwrap_or("");
                        &r[1..end]
                    }
                    _ => {
                        let end = r
                            .find(|c: char| c.is_ascii_whitespace() || c == '>')
                            .unwrap_or(r.len());
                        rest = &r[end..];
                        &r[..end]
                    }
                }
            }
        };
        // The first of two attributes with the same name wins.
        if attrs.iter().all(|(n, _)| *n != name) {
            attrs.push((name, decode(value, true)));
        }
    }
    (tag, attrs, closed, rest)
}

/// Builds the tree from tags and text, repairing it the way browsers do.
struct Builder {
    dom: Dom,
    /// Elements still open, the document first.
    open: Vec<NodeId>,
    /// Formatting elements still in effect; `None` marks where a table
    /// cell or similar starts.
    active: Vec<Option<NodeId>>,
    html: Option<NodeId>,
    head: Option<NodeId>,
    body: Option<NodeId>,
    /// No `<!DOCTYPE>` seen: old pages, where `<table>` stays inside `<p>`.
    quirks: bool,
    /// After `</body>` (1) or `</html>` (2): where a comment goes.
    ended: u8,
}

impl Builder {
    fn new() -> Self {
        Self {
            dom: Dom::new(),
            open: vec![Dom::ROOT],
            active: Vec::new(),
            html: None,
            head: None,
            body: None,
            quirks: true,
            ended: 0,
        }
    }

    /// Where new nodes go: the current element, or a `<template>`'s
    /// contents.
    fn target(&self) -> NodeId {
        let current = self.current();
        self.dom.template_content(current).unwrap_or(current)
    }

    /// Reads a comment, doctype or bogus tag at the start of `rest`, and
    /// returns what follows. Kept apart from the main loop, which sees
    /// these rarely.
    #[cold]
    fn markup<'a>(&mut self, rest: &'a str) -> &'a str {
        if let Some(r) = rest.strip_prefix("<!--") {
            let (text, r) = read_comment(r);
            self.comment(text);
            r
        } else if rest
            .get(2..9)
            .is_some_and(|d| d.eq_ignore_ascii_case("doctype"))
            && rest.starts_with("<!")
        {
            self.doctype(&rest[9..])
        } else if let Some(r) = rest.strip_prefix("</>") {
            r
        } else if rest.len() == 2 && rest.starts_with("</") {
            self.text("</");
            ""
        } else {
            // `<!x>`, `<?x>`, `</ x>` and `</1>` are read as comments,
            // the `?` kept.
            let skip = if rest.starts_with("<?") { 1 } else { 2 };
            let end = rest.find('>').unwrap_or(rest.len());
            self.comment(&rest[skip..end]);
            after(rest, '>')
        }
    }

    fn comment(&mut self, text: &str) {
        let parent = match self.ended {
            1 => self.html.unwrap_or(Dom::ROOT),
            2 => Dom::ROOT,
            _ => self.target(),
        };
        let node = self.dom.create_comment(text);
        self.dom.link(parent, node, None);
    }

    /// Reads a doctype after `<!DOCTYPE` and returns the rest. Only one
    /// before `<html>` counts.
    fn doctype<'a>(&mut self, s: &'a str) -> &'a str {
        let (name, public, system, rest) = read_doctype(s);
        if self.html.is_none() && self.dom.first_child(Dom::ROOT).is_none_or(|_| self.quirks) {
            self.quirks = false;
            let node = self.dom.create_doctype(&name, public, system);
            self.dom.link(Dom::ROOT, node, None);
        }
        rest
    }

    fn current(&self) -> NodeId {
        *self.open.last().expect("the document stays open")
    }

    fn current_is(&self, names: &[&str]) -> bool {
        names.contains(&self.dom.name(self.current()))
    }

    /// Where `tag` is open, searching down from the top until `stops`.
    fn in_scope(&self, tag: &str, stops: &[&str]) -> Option<usize> {
        for (i, &node) in self.open.iter().enumerate().skip(1).rev() {
            let name = self.dom.name(node);
            if name == tag {
                return Some(i);
            }
            if stops.contains(&name) {
                return None;
            }
        }
        None
    }

    /// Closes open elements down to, and including, `open[i]`.
    fn pop_to(&mut self, i: usize) {
        while self.open.len() > i.max(1) {
            let node = self.open.pop().expect("checked above");
            if MARKERS.contains(&self.dom.name(node)) {
                while let Some(Some(_)) = self.active.pop() {}
            }
        }
    }

    /// Closes `tag` if it is open within `stops`.
    fn close(&mut self, tag: &str, stops: &[&str]) -> bool {
        self.in_scope(tag, stops).map(|i| self.pop_to(i)).is_some()
    }

    /// Makes an element in `ns`, with its attributes, not yet placed.
    fn make(&mut self, tag: &str, attrs: &Attrs, ns: Namespace) -> NodeId {
        let element = match foreign::tag(tag, ns) {
            "template" => self.dom.create_template(ns),
            tag => self.dom.create_element_ns(tag, ns),
        };
        for (name, value) in attrs {
            let name = match ns {
                Namespace::Html => name,
                _ => foreign::attr(name, ns),
            };
            self.dom.put_attr(element, name, value);
        }
        element
    }

    /// Makes an HTML element and puts it in the current element, not yet
    /// open.
    fn element(&mut self, tag: &str, attrs: &Attrs) -> NodeId {
        let element = self.make(tag, attrs, Namespace::Html);
        self.dom.link(self.target(), element, None);
        element
    }

    /// Whether `node`'s children are HTML: true for HTML elements.
    fn holds_html(&self, node: NodeId) -> bool {
        let ns = self.dom.namespace(node);
        ns == Namespace::Html
            || foreign::holds_html(self.dom.name(node), ns, self.dom.attr(node, "encoding"))
    }

    /// The namespace a new `tag` goes in: SVG and MathML elements stay in
    /// their family until an element that holds HTML.
    fn namespace_for(&self, tag: &str, attrs: &Attrs) -> Namespace {
        let current = self.current();
        let ns = self.dom.namespace(current);
        if ns != Namespace::Html
            && !foreign::BREAKOUT.contains(&tag)
            && !(tag == "font"
                && attrs
                    .iter()
                    .any(|(n, _)| matches!(&**n, "color" | "face" | "size")))
            && !self.holds_html(current)
        {
            return ns;
        }
        match tag {
            "svg" => Namespace::Svg,
            "math" => Namespace::MathMl,
            _ => Namespace::Html,
        }
    }

    fn open_new(&mut self, tag: &str) -> NodeId {
        let element = self.element(tag, &Attrs::new());
        self.open.push(element);
        element
    }

    /// Adds the attributes a tag brings that `node` doesn't have yet.
    fn merge(&mut self, node: NodeId, attrs: &Attrs) -> NodeId {
        for (name, value) in attrs {
            if self.dom.attr(node, name).is_none() {
                self.dom.put_attr(node, name, value);
            }
        }
        node
    }

    fn ensure_html(&mut self) -> NodeId {
        *self.html.get_or_insert_with(|| {
            let html = self.dom.create_element("html");
            self.dom.link(Dom::ROOT, html, None);
            self.open.push(html);
            html
        })
    }

    fn ensure_head(&mut self) -> NodeId {
        if let Some(head) = self.head {
            return head;
        }
        self.ensure_html();
        let head = self.open_new("head");
        self.head = Some(head);
        head
    }

    fn ensure_body(&mut self) {
        if self.body.is_none() {
            let head = self.ensure_head();
            if let Some(i) = self.open.iter().rposition(|&n| n == head) {
                self.pop_to(i);
            }
            self.body = Some(self.open_new("body"));
        }
    }

    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let blank = text.bytes().all(|b| b.is_ascii_whitespace());
        if !blank {
            self.ended = 0;
        }
        if self.body.is_none() {
            let current = self.current();
            if !blank {
                self.ensure_body();
            } else if current == Dom::ROOT || (Some(current) == self.html && self.head.is_none()) {
                return; // Spaces before the head mean nothing.
            }
        }
        if self.body.is_some() {
            self.reconstruct();
        }
        // Text right after text joins it, so a page never has two in a row.
        let current = self.target();
        match self.dom.last_child(current) {
            Some(last) if self.dom.kind(last) == NodeKind::Text => {
                self.dom.extend_text(last, &decode(text, false));
            }
            _ => {
                let node = self.dom.create_text(&decode(text, false));
                self.dom.link(current, node, None);
            }
        }
    }

    /// Opens a start tag's element and returns it. `closed` is a tag that
    /// ends in `/>`, which only SVG and MathML elements honor.
    fn start(&mut self, tag: &str, attrs: &Attrs, closed: bool) -> NodeId {
        self.ended = 0;
        let ns = self.namespace_for(tag, attrs);
        if ns != Namespace::Html {
            self.ensure_body();
            if !matches!(
                self.dom.namespace(self.current()),
                Namespace::Svg | Namespace::MathMl
            ) {
                self.reconstruct();
            }
            let element = self.make(tag, attrs, ns);
            self.dom.link(self.target(), element, None);
            if !closed {
                self.open.push(element);
            }
            return element;
        }
        // An HTML tag that ends SVG or MathML closes it first.
        while !self.holds_html(self.current()) {
            self.open.pop();
        }
        // Repeated `<html>`, `<head>` and `<body>` tags only add attributes.
        match tag {
            "html" => {
                let html = self.ensure_html();
                return self.merge(html, attrs);
            }
            "head" => {
                let head = self.ensure_head();
                return self.merge(head, attrs);
            }
            "body" => {
                self.ensure_body();
                let body = self.body.expect("made above");
                return self.merge(body, attrs);
            }
            _ => {}
        }
        let element = if self.body.is_none() && HEAD.contains(&tag) {
            let head = self.ensure_head();
            let element = self.make(tag, attrs, Namespace::Html);
            self.dom.link(head, element, None);
            element
        } else {
            self.ensure_body();
            self.close_before(tag);
            if !CLOSES_P.contains(&tag) && !TABLE_PARTS.contains(&tag) {
                self.reconstruct();
            }
            self.element(tag, attrs)
        };
        if !VOID.contains(&tag) && !RAW.contains(&tag) {
            self.open.push(element);
            if FORMATTING.contains(&tag) {
                self.remember(element);
            } else if MARKERS.contains(&tag) {
                self.active.push(None);
            }
        }
        element
    }

    /// Closes what a new `tag` ends, and opens what it needs around it.
    fn close_before(&mut self, tag: &str) {
        if tag == "a" {
            self.end_formatting("a");
        }
        if CLOSES_P.contains(&tag) || (tag == "table" && !self.quirks) {
            self.close("p", &BUTTON_SCOPE);
        }
        match tag {
            "li" => self.close_item(&["li"]),
            "dd" | "dt" => self.close_item(&["dd", "dt"]),
            _ if HEADINGS.contains(&tag) && self.current_is(&HEADINGS) => {
                self.pop_to(self.open.len() - 1);
            }
            "option" | "optgroup" => {
                if self.current_is(&["option"]) {
                    self.pop_to(self.open.len() - 1);
                }
                if tag == "optgroup" && self.current_is(&["optgroup"]) {
                    self.pop_to(self.open.len() - 1);
                }
            }
            "caption" | "colgroup" | "tbody" | "tfoot" | "thead" => self.clear_to(&["table"]),
            "tr" => {
                self.clear_to(&["table", "tbody", "tfoot", "thead"]);
                if self.current_is(&["table"]) {
                    self.open_new("tbody");
                }
            }
            "td" | "th" => {
                self.clear_to(&["table", "tbody", "tfoot", "thead", "tr"]);
                if self.current_is(&["table"]) {
                    self.open_new("tbody");
                }
                if self.current_is(&["tbody", "tfoot", "thead"]) {
                    self.open_new("tr");
                }
            }
            _ => {}
        }
    }

    /// Closes an open list or definition item a new one replaces.
    fn close_item(&mut self, items: &[&str]) {
        for i in (1..self.open.len()).rev() {
            let name = self.dom.name(self.open[i]);
            if items.contains(&name) {
                return self.pop_to(i);
            }
            if ITEM_STOPS.contains(&name) {
                return;
            }
        }
    }

    /// Closes elements inside a table part until one of `parts` is current.
    fn clear_to(&mut self, parts: &[&str]) {
        let found = (1..self.open.len()).rev().find(|&i| {
            let name = self.dom.name(self.open[i]);
            parts.contains(&name) || name == "html" || name == "template"
        });
        if let Some(i) = found.filter(|&i| parts.contains(&self.dom.name(self.open[i]))) {
            self.pop_to(i + 1);
        }
    }

    fn end(&mut self, tag: &str) {
        // In SVG or MathML, an end tag closes the nearest element with its
        // name, whatever its capitals, until an HTML element.
        for i in (1..self.open.len()).rev() {
            let node = self.open[i];
            if self.dom.namespace(node) == Namespace::Html {
                break;
            }
            if self.dom.name(node).eq_ignore_ascii_case(tag) {
                self.open.truncate(i);
                return;
            }
        }
        match tag {
            // The body stays open for anything after these.
            "body" | "html" => self.ended = if tag == "body" { 1 } else { 2 },
            "head" => {
                if let Some(i) = self.open.iter().rposition(|&n| Some(n) == self.head) {
                    self.pop_to(i);
                }
            }
            "br" => {
                self.start("br", &Attrs::new(), false);
            }
            "p" => {
                if !self.close("p", &BUTTON_SCOPE) {
                    self.ensure_body();
                    self.element("p", &Attrs::new());
                }
            }
            "li" => {
                self.close("li", &LIST_SCOPE);
            }
            _ if FORMATTING.contains(&tag) && self.end_formatting(tag) => {}
            _ if TABLE_PARTS.contains(&tag) => {
                self.close(tag, &TABLE_SCOPE);
            }
            _ if SPECIAL.contains(&tag) => {
                self.close(tag, &SCOPE);
            }
            _ => self.end_other(tag),
        }
    }

    /// Closes the nearest open `tag`, unless a special element is nearer.
    fn end_other(&mut self, tag: &str) {
        for i in (1..self.open.len()).rev() {
            let name = self.dom.name(self.open[i]);
            if name == tag {
                return self.pop_to(i);
            }
            if SPECIAL.contains(&name) {
                return;
            }
        }
    }

    /// Ends the latest open `tag` formatting element. The formatting
    /// elements it closes on the way stay in effect and reopen at the
    /// next text, which is how `<b><i></b></i>` is untangled.
    fn end_formatting(&mut self, tag: &str) -> bool {
        let found = self
            .active
            .iter()
            .rev()
            .map_while(|&e| e)
            .find(|&n| self.dom.name(n) == tag);
        let Some(node) = found else {
            return false;
        };
        self.active.retain(|&e| e != Some(node));
        if let Some(i) = self.open.iter().rposition(|&n| n == node) {
            self.pop_to(i);
        }
        true
    }

    /// Records a formatting element, keeping at most three alike, as
    /// browsers do, so a page full of unclosed `<font>` stays small.
    fn remember(&mut self, element: NodeId) {
        let since = self
            .active
            .iter()
            .rposition(Option::is_none)
            .map_or(0, |i| i + 1);
        let alike: Vec<usize> = (since..self.active.len())
            .filter(|&k| self.same(self.active[k].expect("after the marker"), element))
            .collect();
        if alike.len() >= 3 {
            self.active.remove(alike[0]);
        }
        self.active.push(Some(element));
    }

    fn same(&self, a: NodeId, b: NodeId) -> bool {
        self.dom.name(a) == self.dom.name(b) && self.dom.attrs(a).eq(self.dom.attrs(b))
    }

    /// Reopens formatting elements that were closed but are still in effect.
    fn reconstruct(&mut self) {
        let open = |e: &Option<NodeId>| e.is_none_or(|n| self.open.contains(&n));
        let start = self.active.iter().rposition(open).map_or(0, |i| i + 1);
        for k in start..self.active.len() {
            let old = self.active[k].expect("markers stop the search");
            let tag = self.dom.name(old).to_owned();
            let attrs: Attrs = self
                .dom
                .attrs(old)
                .map(|(n, v)| (n.to_owned().into(), v.to_owned().into()))
                .collect();
            let new = self.element(&tag, &attrs);
            self.open.push(new);
            self.active[k] = Some(new);
        }
    }
}

/// Where the end tag of a raw text element starts, or the end of input.
fn raw_end(s: &str, tag: &str) -> usize {
    s.match_indices("</")
        .map(|(at, _)| at)
        .find(|&at| {
            s[at + 2..]
                .get(..tag.len())
                .is_some_and(|t| t.eq_ignore_ascii_case(tag))
        })
        .unwrap_or(s.len())
}

fn lower(s: &str) -> Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(s.to_ascii_lowercase())
    } else {
        Cow::Borrowed(s)
    }
}

/// What follows the first `c`, an ASCII character, or nothing.
fn after(s: &str, c: char) -> &str {
    find(s, c as u8).map_or("", |at| &s[at + 1..])
}

/// Where the ASCII byte `b` first is. Tags are short, so a plain loop is
/// quicker here than the standard library's general search.
fn find(s: &str, b: u8) -> Option<usize> {
    s.bytes().position(|c| c == b)
}
