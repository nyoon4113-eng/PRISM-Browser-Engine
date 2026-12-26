// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What scripts need besides plain edits: writing part of a page as HTML,
//! reading HTML into a page, and copying nodes.

use crate::{Dom, Namespace, NodeId, NodeKind};

/// Elements without contents, written without an end tag.
const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];

/// Elements whose text is written as it is.
const RAW: &[&str] = &[
    "style",
    "script",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "plaintext",
];

impl Dom {
    /// `node` as HTML text, like `outerHTML`.
    pub fn outer_html(&self, node: NodeId) -> String {
        let mut out = String::new();
        self.write_html(node, true, &mut out);
        out
    }

    /// What is inside `node` as HTML text, like `innerHTML`.
    pub fn inner_html(&self, node: NodeId) -> String {
        let mut out = String::new();
        self.write_html(node, false, &mut out);
        out
    }

    /// Writes `node`, or only its contents. It walks with its own stack, so
    /// a very deep page cannot overflow the thread's.
    fn write_html(&self, node: NodeId, whole: bool, out: &mut String) {
        enum Step {
            Open(NodeId),
            Close(NodeId),
        }
        let inside = |n: NodeId, todo: &mut Vec<Step>| {
            let at = todo.len();
            let from = self.template_content(n).unwrap_or(n);
            todo.extend(self.children(from).map(Step::Open));
            todo[at..].reverse();
        };
        let mut todo = Vec::new();
        match whole {
            true => todo.push(Step::Open(node)),
            false => inside(node, &mut todo),
        }
        while let Some(step) = todo.pop() {
            match step {
                Step::Close(n) => {
                    out.push_str("</");
                    out.push_str(self.name(n));
                    out.push('>');
                }
                Step::Open(n) => match self.kind(n) {
                    NodeKind::Element => {
                        out.push('<');
                        out.push_str(self.name(n));
                        for (name, value) in self.attrs(n) {
                            out.push(' ');
                            out.push_str(name);
                            out.push_str("=\"");
                            escape(value, true, out);
                            out.push('"');
                        }
                        out.push('>');
                        if !(self.namespace(n) == Namespace::Html && VOID.contains(&self.name(n))) {
                            todo.push(Step::Close(n));
                            inside(n, &mut todo);
                        }
                    }
                    NodeKind::Text => {
                        let raw = self.parent(n).is_some_and(|p| {
                            self.kind(p) == NodeKind::Element
                                && (RAW.contains(&self.name(p))
                                    || self.scripting() && self.name(p) == "noscript")
                        });
                        match raw {
                            true => out.push_str(self.name(n)),
                            false => escape(self.name(n), false, out),
                        }
                    }
                    NodeKind::Comment => {
                        out.push_str("<!--");
                        out.push_str(self.name(n));
                        out.push_str("-->");
                    }
                    NodeKind::Doctype => {
                        out.push_str("<!DOCTYPE ");
                        out.push_str(self.name(n));
                        out.push('>');
                    }
                    NodeKind::ProcessingInstruction => {
                        out.push_str("<?");
                        out.push_str(self.name(n));
                        out.push(' ');
                        out.push_str(self.pi_data(n));
                        out.push('>');
                    }
                    NodeKind::Document | NodeKind::Fragment => inside(n, &mut todo),
                },
            }
        }
    }

    /// Reads `html` as the contents of a `context` element and puts it in a
    /// new fragment, outside the page until it is inserted.
    pub fn fragment_from_html(&mut self, html: &str, context: NodeId) -> NodeId {
        let (tag, family) = match self.kind(context) {
            NodeKind::Element => (self.name(context).to_owned(), self.namespace(context)),
            _ => ("body".to_owned(), Namespace::Html),
        };
        let (from, top) = Dom::from_html_fragment(html, &tag, family, self.scripting());
        let to = self.create_fragment();
        self.copy_children(&from, top, to);
        to
    }

    /// Reads `html` as a whole page of its own: a fragment with everything
    /// in it. Its scripts are never run.
    pub fn page_from_html(&mut self, html: &str) -> NodeId {
        let from = Dom::from_html_scripting(html, false);
        let to = self.create_fragment();
        self.copy_children(&from, Dom::ROOT, to);
        to
    }

    /// A copy of `node`, outside the page, with everything in it if `deep`.
    pub fn clone_node(&mut self, node: NodeId, deep: bool) -> NodeId {
        let mut todo = Vec::new();
        let copy = self.copy_within(node, deep, &mut todo);
        while let Some((from, to)) = todo.pop() {
            let mut child = self.first_child(from);
            while let Some(c) = child {
                let made = self.copy_within(c, true, &mut todo);
                self.link(to, made, None);
                child = self.next_sibling(c);
            }
        }
        copy
    }

    /// Copies one node of this page. Where its contents are to be copied
    /// from and to is added to `todo`.
    fn copy_within(
        &mut self,
        node: NodeId,
        deep: bool,
        todo: &mut Vec<(NodeId, NodeId)>,
    ) -> NodeId {
        let name = self.name(node).to_owned();
        let made = match self.kind(node) {
            NodeKind::Element => {
                let family = self.namespace(node);
                let made = match self.template_content(node) {
                    Some(from) => {
                        let made = self.create_template(family);
                        let to = self.template_content(made).expect("just made");
                        if deep {
                            todo.push((from, to));
                        }
                        made
                    }
                    None => self.create_element_ns(&name, family),
                };
                let attrs: Vec<(String, String)> = self
                    .attrs(node)
                    .map(|(n, v)| (n.to_owned(), v.to_owned()))
                    .collect();
                for (n, v) in attrs {
                    self.put_attr(made, &n, &v);
                }
                made
            }
            NodeKind::Text => self.create_text(&name),
            NodeKind::Comment => self.create_comment(&name),
            NodeKind::Doctype => self.create_doctype(&name, None, None),
            NodeKind::ProcessingInstruction => {
                let data = self.pi_data(node).to_owned();
                self.create_pi(&name, &data)
            }
            NodeKind::Document | NodeKind::Fragment => self.create_fragment(),
        };
        if deep {
            todo.push((node, made));
        }
        made
    }

    /// Copies the children of `top` in `from`, another page, into `to`.
    fn copy_children(&mut self, from: &Dom, top: NodeId, to: NodeId) {
        let mut todo = vec![(top, to)];
        while let Some((source, to)) = todo.pop() {
            for c in from.children(source) {
                let name = from.name(c);
                let made = match from.kind(c) {
                    NodeKind::Element => {
                        let family = from.namespace(c);
                        let made = match from.template_content(c) {
                            Some(inner) => {
                                let made = self.create_template(family);
                                todo.push((inner, self.template_content(made).expect("just made")));
                                made
                            }
                            None => self.create_element_ns(name, family),
                        };
                        for (n, v) in from.attrs(c) {
                            self.put_attr(made, n, v);
                        }
                        todo.push((c, made));
                        made
                    }
                    NodeKind::Text => self.create_text(name),
                    NodeKind::ProcessingInstruction => self.create_pi(name, from.pi_data(c)),
                    _ => self.create_comment(name),
                };
                self.link(to, made, None);
            }
        }
    }

    /// All text inside `node`, like `textContent`.
    pub fn text_content(&self, node: NodeId) -> String {
        match self.kind(node) {
            NodeKind::Text | NodeKind::Comment => self.name(node).to_owned(),
            NodeKind::ProcessingInstruction => self.pi_data(node).to_owned(),
            _ => self
                .descendants(node)
                .filter(|&n| self.kind(n) == NodeKind::Text)
                .map(|n| self.name(n))
                .collect(),
        }
    }
}

/// Adds `text` to `out` with the characters HTML gives a meaning replaced.
fn escape(text: &str, attr: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}
