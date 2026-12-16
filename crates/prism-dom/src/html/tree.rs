// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The tree builder: turns tokens into a Tiny DOM, repairing broken pages
//! exactly as the HTML spec's "tree construction" section says, so PRISM
//! builds the same tree as every other browser.
//!
//! The spec reads tokens in one of 23 *insertion modes* ("in body", "in
//! table", ...), each a function here. Around them are the spec's helper
//! algorithms: the stack of open elements, the list of active formatting
//! elements (which reopens `<b>` after a block closed it), the *adoption
//! agency* (which untangles `<b><p></b>`), and *foster parenting* (which
//! moves stray text out of tables).

use super::quirks::quirky;
use super::tags::{self as t, Tag};
use super::token::{Attrs, Doctype, State, Token, Tokenizer};
use crate::dom::{Dom, Namespace, NodeId, NodeKind};
use crate::foreign;
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    InHeadNoscript,
    AfterHead,
    InBody,
    Text,
    InTable,
    InTableText,
    InCaption,
    InColumnGroup,
    InTableBody,
    InRow,
    InCell,
    InTemplate,
    AfterBody,
    InFrameset,
    AfterFrameset,
    AfterAfterBody,
    AfterAfterFrameset,
}

/// A token, with its tag looked up once.
enum Tok<'a> {
    Start(Start<'a>),
    End(Cow<'a, str>, Tag),
    Text(Cow<'a, str>),
    Comment(Note<'a>),
    Doctype(Doctype),
    Eof,
}

/// A comment, or a processing instruction (which goes where a comment
/// would).
struct Note<'a> {
    target: Option<&'a str>,
    text: Cow<'a, str>,
}

struct Start<'a> {
    name: Cow<'a, str>,
    tag: Tag,
    attrs: Attrs<'a>,
    closed: bool,
}

/// An open element: its node, tag and namespace, kept together so the
/// stack can be searched without reading the DOM.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Open {
    node: NodeId,
    tag: Tag,
    ns: Namespace,
}

impl Open {
    fn html(&self, tag: Tag) -> bool {
        self.tag == tag && self.ns == Namespace::Html
    }

    fn html_any(&self, tags: &[Tag]) -> bool {
        self.ns == Namespace::Html && self.tag.any(tags)
    }
}

/// Where a node goes: into `parent`, before `before` or last.
type Place = (NodeId, Option<NodeId>);

const SPACE: [char; 5] = ['\t', '\n', '\x0c', '\r', ' '];

fn is_space(text: &str) -> bool {
    text.bytes()
        .all(|b| matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r' | b' '))
}

/// How long the run of spaces at the start of `text` is.
fn leading_space(text: &str) -> usize {
    text.len() - text.trim_start_matches(SPACE).len()
}

pub struct Builder<'a> {
    pub dom: Dom,
    tok: Tokenizer<'a>,
    mode: Mode,
    /// The mode to go back to after `Text` or `InTableText`.
    original: Mode,
    templates: Vec<Mode>,
    open: Vec<Open>,
    /// Formatting elements still in effect; `None` marks where a table
    /// cell, caption or template starts.
    active: Vec<Option<Open>>,
    head: Option<NodeId>,
    form: Option<NodeId>,
    frameset_ok: bool,
    /// The doctype puts the page in quirks mode.
    pub quirks: bool,
    /// Insert before the table instead of in it (foster parenting).
    foster: bool,
    /// Text seen in a table, held until it is known whether it is all
    /// spaces.
    table_text: String,
    /// The element whose `innerHTML` is being read, for fragments.
    context: Option<Open>,
    /// The `<html>` element.
    html: Option<NodeId>,
    /// Drop a newline that comes right next, after `<pre>`, `<listing>`
    /// and `<textarea>`.
    skip_lf: bool,
    /// The page has a `<selectedcontent>`, to fill in at the end.
    selected_content: bool,
    /// Read as a browser with scripts on, where `<noscript>` holds text.
    pub scripting: bool,
}

impl<'a> Builder<'a> {
    pub fn new(input: &'a str) -> Self {
        Self {
            dom: Dom::new(),
            tok: Tokenizer::new(input),
            mode: Mode::Initial,
            original: Mode::Initial,
            templates: Vec::new(),
            open: Vec::new(),
            active: Vec::new(),
            head: None,
            form: None,
            frameset_ok: true,
            quirks: false,
            foster: false,
            table_text: String::new(),
            context: None,
            html: None,
            skip_lf: false,
            selected_content: false,
            scripting: false,
        }
    }

    /// Sets up the spec's fragment parsing: as if the page were the
    /// `innerHTML` of a `context` element. Returns the `<html>` element
    /// whose children are the fragment.
    pub fn fragment(&mut self, context: &str, ns: Namespace) -> NodeId {
        let tag = match ns {
            Namespace::Html => t::lookup(context),
            _ => foreign_kind(context, ns),
        };
        let node = self.dom.create_element_ns(context, ns);
        let context = Open { node, tag, ns };
        self.context = Some(context);
        if ns == Namespace::Html {
            self.tok.state = match tag {
                t::TITLE | t::TEXTAREA => State::RcData,
                t::STYLE | t::XMP | t::IFRAME | t::NOEMBED | t::NOFRAMES => State::RawText,
                t::NOSCRIPT if self.scripting => State::RawText,
                t::SCRIPT => State::Script,
                t::PLAINTEXT => State::PlainText,
                _ => State::Data,
            };
        }
        let html = self.dom.create_element("html");
        self.dom.link(Dom::ROOT, html, None);
        self.html = Some(html);
        self.open.push(Open {
            node: html,
            tag: t::HTML,
            ns: Namespace::Html,
        });
        if tag == t::TEMPLATE {
            self.templates.push(Mode::InTemplate);
        }
        self.reset_mode();
        self.form = None;
        html
    }

    /// Reads the whole page.
    pub fn run(&mut self) {
        loop {
            self.tok.cdata = self.adjusted().is_some_and(|o| o.ns != Namespace::Html);
            let skip_lf = std::mem::take(&mut self.skip_lf);
            let tok = match self.tok.next() {
                Token::Start {
                    name,
                    attrs,
                    closed,
                } => Tok::Start(Start {
                    tag: t::lookup(&name),
                    name,
                    attrs,
                    closed,
                }),
                Token::End(name) => {
                    let tag = t::lookup(&name);
                    Tok::End(name, tag)
                }
                Token::Text(text) if skip_lf && text.starts_with('\n') => {
                    if text.len() == 1 {
                        continue;
                    }
                    Tok::Text(rest(text, 1))
                }
                Token::Text(text) => Tok::Text(text),
                Token::Null => Tok::Text(Cow::Borrowed("\0")),
                Token::Comment(text) => Tok::Comment(Note { target: None, text }),
                Token::Pi(target, text) => Tok::Comment(Note {
                    target: Some(target),
                    text,
                }),
                Token::Doctype(d) => Tok::Doctype(d),
                Token::Eof => Tok::Eof,
            };
            let eof = matches!(tok, Tok::Eof);
            self.dispatch(tok);
            if eof {
                break;
            }
        }
        if self.selected_content {
            self.fill_selected_content();
        }
    }

    /// A `<select>`'s `<selectedcontent>` shows a copy of the chosen
    /// `<option>`: the last one marked `selected`, or else the first.
    fn fill_selected_content(&mut self) {
        let all: Vec<NodeId> = self.dom.descendants(Dom::ROOT).collect();
        let is = |dom: &Dom, n: NodeId, name: &str| {
            dom.kind(n) == NodeKind::Element
                && dom.namespace(n) == Namespace::Html
                && dom.name(n) == name
        };
        let mut done = Vec::new();
        for &shown in &all {
            if !is(&self.dom, shown, "selectedcontent") {
                continue;
            }
            let select = std::iter::successors(self.dom.parent(shown), |&p| self.dom.parent(p))
                .find(|&p| is(&self.dom, p, "select"));
            let Some(select) = select else { continue };
            if done.contains(&select) || self.dom.attr(select, "multiple").is_some() {
                continue;
            }
            done.push(select);
            let options: Vec<NodeId> = self
                .dom
                .descendants(select)
                .filter(|&n| is(&self.dom, n, "option"))
                .collect();
            let chosen = options
                .iter()
                .rev()
                .find(|&&o| self.dom.attr(o, "selected").is_some())
                .or(options.first());
            let Some(&chosen) = chosen else { continue };
            // The spec copies an option when the parser closes it, so only
            // a selectedcontent that was already there gets the copy: one
            // before the option, and neither inside the other.
            let at = |n: NodeId| all.iter().position(|&m| m == n);
            let within = |dom: &Dom, inner: NodeId, outer: NodeId| {
                std::iter::successors(Some(inner), |&p| dom.parent(p)).any(|p| p == outer)
            };
            if at(shown) > at(chosen)
                || within(&self.dom, shown, chosen)
                || within(&self.dom, chosen, shown)
            {
                continue;
            }
            while let Some(child) = self.dom.first_child(shown) {
                self.dom.detach(child);
            }
            let children: Vec<NodeId> = self.dom.children(chosen).collect();
            for child in children {
                let copy = self.copy(child);
                self.dom.link(shown, copy, None);
            }
        }
    }

    /// A copy of `node` and everything inside it.
    fn copy(&mut self, node: NodeId) -> NodeId {
        let name = self.dom.name(node).to_owned();
        let copy = match self.dom.kind(node) {
            NodeKind::Text => return self.dom.create_text(&name),
            NodeKind::Comment => return self.dom.create_comment(&name),
            NodeKind::ProcessingInstruction => {
                let data = self.dom.pi_data(node).to_owned();
                return self.dom.create_pi(&name, &data);
            }
            _ => self.dom.create_element_ns(&name, self.dom.namespace(node)),
        };
        let attrs: Vec<(String, String)> = self
            .dom
            .attrs(node)
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .collect();
        for (n, v) in &attrs {
            self.dom.put_attr(copy, n, v);
        }
        let children: Vec<NodeId> = self.dom.children(node).collect();
        for child in children {
            let c = self.copy(child);
            self.dom.link(copy, c, None);
        }
        copy
    }

    // The stack of open elements.

    fn current(&self) -> Open {
        *self.open.last().expect("an open element")
    }

    /// The current node, or the context element when reading a fragment
    /// and only `<html>` is open.
    fn adjusted(&self) -> Option<Open> {
        match (self.context, self.open.len()) {
            (Some(c), 1) => Some(c),
            _ => self.open.last().copied(),
        }
    }

    fn pop(&mut self) -> Open {
        self.open.pop().expect("an open element")
    }

    /// Pops until an HTML element `tag` has been popped.
    fn pop_until(&mut self, tag: Tag) {
        while let Some(o) = self.open.pop() {
            if o.html(tag) {
                break;
            }
        }
    }

    fn pop_until_any(&mut self, tags: &[Tag]) {
        while let Some(o) = self.open.pop() {
            if o.html_any(tags) {
                break;
            }
        }
    }

    fn has_open(&self, tag: Tag) -> bool {
        self.open.iter().any(|o| o.html(tag))
    }

    /// Whether a `<template>` is open, or the page is a template's
    /// contents; forms there don't set the form pointer.
    fn inside_template(&self) -> bool {
        self.has_open(t::TEMPLATE) || self.context.is_some_and(|c| c.html(t::TEMPLATE))
    }

    /// Whether an HTML `tag` is open with no scope boundary above it. `extra`
    /// adds boundaries: `<ol>`, `<ul>` for list scope, `<button>` for
    /// button scope.
    fn in_scope_with(&self, tag: Tag, extra: &[Tag]) -> bool {
        for o in self.open.iter().rev() {
            if o.html(tag) {
                return true;
            }
            if is_scope_boundary(o) || o.html_any(extra) {
                return false;
            }
        }
        false
    }

    fn in_scope(&self, tag: Tag) -> bool {
        self.in_scope_with(tag, &[])
    }

    fn in_button_scope(&self, tag: Tag) -> bool {
        self.in_scope_with(tag, &[t::BUTTON])
    }

    fn in_list_scope(&self, tag: Tag) -> bool {
        self.in_scope_with(tag, &[t::OL, t::UL])
    }

    fn in_table_scope(&self, tag: Tag) -> bool {
        for o in self.open.iter().rev() {
            if o.html(tag) {
                return true;
            }
            if o.html_any(&[t::HTML, t::TABLE, t::TEMPLATE]) {
                return false;
            }
        }
        false
    }

    /// Whether a node is open, with no scope boundary above it.
    fn node_in_scope(&self, node: NodeId) -> bool {
        for o in self.open.iter().rev() {
            if o.node == node {
                return true;
            }
            if is_scope_boundary(o) {
                return false;
            }
        }
        false
    }

    fn any_heading_in_scope(&self) -> bool {
        for o in self.open.iter().rev() {
            if o.ns == Namespace::Html && o.tag.is(t::HEADING) {
                return true;
            }
            if is_scope_boundary(o) {
                return false;
            }
        }
        false
    }

    /// Closes elements like `<p>` and `<li>` whose end tags may be left
    /// out, except `except`.
    fn implied_end(&mut self, except: Tag) {
        while let Some(&o) = self.open.last() {
            if o.ns != Namespace::Html || !o.tag.is(t::IMPLIED) || o.tag == except {
                break;
            }
            self.open.pop();
        }
    }

    /// The thorough version, which also closes table parts.
    fn implied_end_all(&mut self) {
        while let Some(&o) = self.open.last() {
            if o.ns != Namespace::Html || !o.tag.is(t::IMPLIED_ALL) {
                break;
            }
            self.open.pop();
        }
    }

    fn close_p(&mut self) {
        self.implied_end(t::P);
        self.pop_until(t::P);
    }

    fn close_p_in_button_scope(&mut self) {
        if self.in_button_scope(t::P) {
            self.close_p();
        }
    }

    // Making and placing nodes.

    /// Where a new node goes, with foster parenting.
    fn place(&self, target: Option<Open>) -> Place {
        let target = target.unwrap_or_else(|| self.current());
        let fostered =
            self.foster && target.html_any(&[t::TABLE, t::TBODY, t::TFOOT, t::THEAD, t::TR]);
        let (parent, before) = if fostered {
            let table = self.open.iter().rposition(|o| o.html(t::TABLE));
            let template = self.open.iter().rposition(|o| o.html(t::TEMPLATE));
            match (template, table) {
                (Some(tp), tb) if tb.is_none_or(|tb| tp > tb) => (self.open[tp].node, None),
                (_, None) => (self.open[0].node, None),
                (_, Some(tb)) => {
                    let table = self.open[tb].node;
                    match self.dom.parent(table) {
                        Some(p) => (p, Some(table)),
                        None => (self.open[tb - 1].node, None),
                    }
                }
            }
        } else {
            (target.node, None)
        };
        match self.dom.template_content(parent) {
            Some(content) if self.dom.namespace(parent) == Namespace::Html => (content, None),
            _ => (parent, before),
        }
    }

    /// Makes an element from a tag's parts, not yet placed.
    fn create(&mut self, name: &str, tag: Tag, attrs: &Attrs, ns: Namespace) -> Open {
        let node = match (ns, tag) {
            (Namespace::Html, t::TEMPLATE) => self.dom.create_template(ns),
            (Namespace::Html, t::OTHER) if name == "selectedcontent" => {
                self.selected_content = true;
                self.dom.create_element(name)
            }
            (Namespace::Html, _) => self.dom.create_element(name),
            _ => {
                let name = foreign::tag(name, ns);
                let node = self.dom.create_element_ns(name, ns);
                return self.finish(node, foreign_kind(name, ns), attrs, ns);
            }
        };
        self.finish(node, tag, attrs, ns)
    }

    fn finish(&mut self, node: NodeId, tag: Tag, attrs: &Attrs, ns: Namespace) -> Open {
        for (n, v) in attrs {
            let n: &str = match ns {
                Namespace::Html => n,
                _ => foreign::attr(n, ns),
            };
            self.dom.put_attr(node, n, v);
        }
        Open { node, tag, ns }
    }

    /// Makes an element for a start tag, places it and opens it.
    fn insert(&mut self, s: &Start, ns: Namespace) -> Open {
        let place = self.place(None);
        let o = self.create(&s.name, s.tag, &s.attrs, ns);
        self.dom.link(place.0, o.node, place.1);
        self.open.push(o);
        o
    }

    fn insert_html(&mut self, s: &Start) -> Open {
        self.insert(s, Namespace::Html)
    }

    /// Inserts an element with this tag and no attributes.
    fn insert_tag(&mut self, tag: Tag) -> Open {
        let s = Start {
            name: Cow::Borrowed(tag.name()),
            tag,
            attrs: Attrs::new(),
            closed: false,
        };
        self.insert_html(&s)
    }

    /// Inserts a void element: placed but not left open.
    fn insert_void(&mut self, s: &Start) {
        self.insert_html(s);
        self.open.pop();
    }

    fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let (parent, before) = self.place(None);
        if parent == Dom::ROOT {
            return;
        }
        let prev = match before {
            Some(b) => self.dom.prev_sibling(b),
            None => self.dom.last_child(parent),
        };
        match prev {
            Some(p) if self.dom.kind(p) == NodeKind::Text => self.dom.extend_text(p, text),
            _ => {
                let node = self.dom.create_text(text);
                self.dom.link(parent, node, before);
            }
        }
    }

    fn insert_comment(&mut self, note: &Note, place: Option<Place>) {
        let (parent, before) = place.unwrap_or_else(|| self.place(None));
        let node = match note.target {
            None => self.dom.create_comment(&note.text),
            Some(target) => self.dom.create_pi(target, &note.text),
        };
        self.dom.link(parent, node, before);
    }

    // The list of active formatting elements.

    fn push_active(&mut self, o: Open) {
        // At most three alike since the last marker ("Noah's Ark").
        let since = self
            .active
            .iter()
            .rposition(Option::is_none)
            .map_or(0, |i| i + 1);
        let alike: Vec<usize> = (since..self.active.len())
            .filter(|&i| self.active[i].is_some_and(|e| self.same(e, o)))
            .collect();
        if alike.len() >= 3 {
            self.active.remove(alike[0]);
        }
        self.active.push(Some(o));
    }

    fn same(&self, a: Open, b: Open) -> bool {
        if a.tag != b.tag || a.ns != b.ns || self.dom.name(a.node) != self.dom.name(b.node) {
            return false;
        }
        let mut x: Vec<_> = self.dom.attrs(a.node).collect();
        let mut y: Vec<_> = self.dom.attrs(b.node).collect();
        x.sort_unstable();
        y.sort_unstable();
        x == y
    }

    fn clear_active_to_marker(&mut self) {
        while let Some(Some(_)) = self.active.pop() {}
    }

    /// Reopens formatting elements that were closed but are still in effect.
    fn reconstruct(&mut self) {
        let Some(&Some(last)) = self.active.last() else {
            return;
        };
        if self.open.contains(&last) {
            return;
        }
        let mut i = self.active.len() - 1;
        while i > 0 {
            match self.active[i - 1] {
                Some(e) if !self.open.contains(&e) => i -= 1,
                _ => break,
            }
        }
        for k in i..self.active.len() {
            let old = self.active[k].expect("no marker after i");
            let new = self.clone_element(old);
            let place = self.place(None);
            self.dom.link(place.0, new.node, place.1);
            self.open.push(new);
            self.active[k] = Some(new);
        }
    }

    /// A new element like `old`, with the same name and attributes.
    fn clone_element(&mut self, old: Open) -> Open {
        let name = self.dom.name(old.node).to_owned();
        let attrs: Attrs = self
            .dom
            .attrs(old.node)
            .map(|(n, v)| (Cow::Owned(n.to_owned()), Cow::Owned(v.to_owned())))
            .collect();
        let node = self.dom.create_element_ns(&name, old.ns);
        for (n, v) in &attrs {
            self.dom.put_attr(node, n, v);
        }
        Open { node, ..old }
    }

    /// The adoption agency algorithm, for the end tag of a formatting
    /// element. Returns false when the tag should be treated as any other
    /// end tag.
    fn adoption(&mut self, name: &str, tag: Tag) -> bool {
        let cur = self.current();
        if cur.html(tag) && self.dom.name(cur.node) == name && !self.active.contains(&Some(cur)) {
            self.open.pop();
            return true;
        }
        for _ in 0..8 {
            let Some(fi) = self.active.iter().rposition(|e| match e {
                None => true,
                Some(e) => e.html(tag) && self.dom.name(e.node) == name,
            }) else {
                return false;
            };
            let Some(formatting) = self.active[fi] else {
                return false;
            };
            let Some(si) = self.open.iter().position(|&o| o == formatting) else {
                self.active.remove(fi);
                return true;
            };
            if !self.node_in_scope(formatting.node) {
                return true;
            }
            let Some(bi) = (si + 1..self.open.len()).find(|&i| is_special(&self.open[i])) else {
                self.open.truncate(si);
                self.active.remove(fi);
                return true;
            };
            let furthest = self.open[bi];
            let common = self.open[si - 1];
            let mut bookmark = fi;
            let (mut node_i, mut last) = (bi, furthest);
            let mut inner = 0;
            loop {
                inner += 1;
                node_i -= 1;
                let node = self.open[node_i];
                if node == formatting {
                    break;
                }
                let mut ai = self.active.iter().position(|&e| e == Some(node));
                if inner > 3
                    && let Some(i) = ai
                {
                    self.active.remove(i);
                    if i < bookmark {
                        bookmark -= 1;
                    }
                    ai = None;
                }
                let Some(ai) = ai else {
                    self.open.remove(node_i);
                    continue;
                };
                let new = self.clone_element(node);
                self.active[ai] = Some(new);
                self.open[node_i] = new;
                if last == furthest {
                    bookmark = ai + 1;
                }
                self.dom.detach(last.node);
                self.dom.link(new.node, last.node, None);
                last = new;
            }
            self.dom.detach(last.node);
            let place = self.place(Some(common));
            self.dom.link(place.0, last.node, place.1);
            let new = self.clone_element(formatting);
            while let Some(child) = self.dom.first_child(furthest.node) {
                self.dom.detach(child);
                self.dom.link(new.node, child, None);
            }
            self.dom.link(furthest.node, new.node, None);
            let fi = self
                .active
                .iter()
                .position(|&e| e == Some(formatting))
                .expect("still listed");
            self.active.remove(fi);
            if fi < bookmark {
                bookmark -= 1;
            }
            self.active
                .insert(bookmark.min(self.active.len()), Some(new));
            let si = self
                .open
                .iter()
                .position(|&o| o == formatting)
                .expect("still open");
            self.open.remove(si);
            let bi = self
                .open
                .iter()
                .position(|&o| o == furthest)
                .expect("still open");
            self.open.insert(bi + 1, new);
        }
        true
    }

    // Insertion modes.

    fn reset_mode(&mut self) {
        for i in (0..self.open.len()).rev() {
            let last = i == 0;
            let o = match (last, self.context) {
                (true, Some(c)) => c,
                _ => self.open[i],
            };
            if o.ns != Namespace::Html {
                if last {
                    self.mode = Mode::InBody;
                    return;
                }
                continue;
            }
            self.mode = match o.tag {
                t::TD | t::TH if !last => Mode::InCell,
                t::TR => Mode::InRow,
                t::TBODY | t::THEAD | t::TFOOT => Mode::InTableBody,
                t::CAPTION => Mode::InCaption,
                t::COLGROUP => Mode::InColumnGroup,
                t::TABLE => Mode::InTable,
                t::TEMPLATE => *self.templates.last().unwrap_or(&Mode::InTemplate),
                t::HEAD if !last => Mode::InHead,
                t::BODY => Mode::InBody,
                t::FRAMESET => Mode::InFrameset,
                t::HTML => match self.head {
                    None => Mode::BeforeHead,
                    Some(_) => Mode::AfterHead,
                },
                _ if last => Mode::InBody,
                _ => continue,
            };
            return;
        }
    }

    /// Follows the tree construction dispatcher: SVG and MathML content
    /// has rules of its own.
    fn dispatch(&mut self, tok: Tok<'a>) {
        let Some(a) = self.adjusted() else {
            return self.process(tok);
        };
        let html = a.ns == Namespace::Html
            || match &tok {
                Tok::Eof => true,
                Tok::Start(s) => {
                    (is_mathml_text(&a) && !matches!(&*s.name, "mglyph" | "malignmark"))
                        || (a.ns == Namespace::MathMl
                            && self.dom.name(a.node) == "annotation-xml"
                            && s.name == "svg")
                        || self.is_html_point(&a)
                }
                Tok::Text(_) => is_mathml_text(&a) || self.is_html_point(&a),
                _ => false,
            };
        if html {
            self.process(tok)
        } else {
            self.foreign(tok)
        }
    }

    fn is_html_point(&self, o: &Open) -> bool {
        o.ns != Namespace::Html
            && foreign::holds_html(
                self.dom.name(o.node),
                o.ns,
                self.dom.attr(o.node, "encoding"),
            )
            && !is_mathml_text(o)
    }

    fn process(&mut self, tok: Tok<'a>) {
        match self.mode {
            Mode::Initial => self.initial(tok),
            Mode::BeforeHtml => self.before_html(tok),
            Mode::BeforeHead => self.before_head(tok),
            Mode::InHead => self.in_head(tok),
            Mode::InHeadNoscript => self.in_head_noscript(tok),
            Mode::AfterHead => self.after_head(tok),
            Mode::InBody => self.in_body(tok),
            Mode::Text => self.text_mode(tok),
            Mode::InTable => self.in_table(tok),
            Mode::InTableText => self.in_table_text(tok),
            Mode::InCaption => self.in_caption(tok),
            Mode::InColumnGroup => self.in_column_group(tok),
            Mode::InTableBody => self.in_table_body(tok),
            Mode::InRow => self.in_row(tok),
            Mode::InCell => self.in_cell(tok),
            Mode::InTemplate => self.in_template(tok),
            Mode::AfterBody => self.after_body(tok),
            Mode::InFrameset | Mode::AfterFrameset => self.in_frameset(tok),
            Mode::AfterAfterBody => self.after_after_body(tok),
            Mode::AfterAfterFrameset => self.after_after_frameset(tok),
        }
    }

    /// Handles the run of spaces at the start of `text` with `f` (by
    /// inserting it, usually), and returns the rest, if any.
    fn split_space(&mut self, text: Cow<'a, str>) -> Option<Cow<'a, str>> {
        let n = leading_space(&text);
        self.insert_text(&text[..n]);
        (n < text.len()).then(|| match text {
            Cow::Borrowed(s) => Cow::Borrowed(&s[n..]),
            Cow::Owned(s) => Cow::Owned(s[n..].to_owned()),
        })
    }

    fn initial(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text) => {
                let n = leading_space(&text);
                if n < text.len() {
                    self.quirks = self.context.is_none();
                    self.mode = Mode::BeforeHtml;
                    self.process(Tok::Text(rest(text, n)));
                }
            }
            Tok::Comment(c) => self.insert_comment(&c, Some((Dom::ROOT, None))),
            Tok::Doctype(d) => {
                let node = self.dom.create_doctype(
                    d.name.as_deref().unwrap_or(""),
                    d.public.as_deref(),
                    d.system.as_deref(),
                );
                self.dom.link(Dom::ROOT, node, None);
                self.quirks = quirky(&d);
                self.mode = Mode::BeforeHtml;
            }
            tok => {
                self.quirks = self.context.is_none();
                self.mode = Mode::BeforeHtml;
                self.process(tok);
            }
        }
    }

    fn before_html(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Doctype(_) => {}
            Tok::Comment(c) => self.insert_comment(&c, Some((Dom::ROOT, None))),
            Tok::Text(text) if is_space(&text) => {}
            Tok::Text(text) => {
                let n = leading_space(&text);
                self.start_html(None);
                self.process(Tok::Text(rest(text, n)));
            }
            Tok::Start(s) if s.tag == t::HTML => self.start_html(Some(&s)),
            Tok::End(_, tag) if !tag.any(&[t::HEAD, t::BODY, t::HTML, t::BR]) => {}
            tok => {
                self.start_html(None);
                self.process(tok);
            }
        }
    }

    fn start_html(&mut self, s: Option<&Start>) {
        let o = match s {
            Some(s) => self.create(&s.name, t::HTML, &s.attrs, Namespace::Html),
            None => self.create("html", t::HTML, &Attrs::new(), Namespace::Html),
        };
        self.dom.link(Dom::ROOT, o.node, None);
        self.html = Some(o.node);
        self.open.push(o);
        self.mode = Mode::BeforeHead;
    }

    fn before_head(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text) if is_space(&text) => {}
            Tok::Text(text) => {
                let n = leading_space(&text);
                self.head = Some(self.insert_tag(t::HEAD).node);
                self.mode = Mode::InHead;
                self.process(Tok::Text(rest(text, n)));
            }
            Tok::Comment(c) => self.insert_comment(&c, None),
            Tok::Doctype(_) => {}
            Tok::Start(s) if s.tag == t::HTML => self.in_body(Tok::Start(s)),
            Tok::Start(s) if s.tag == t::HEAD => {
                self.head = Some(self.insert_html(&s).node);
                self.mode = Mode::InHead;
            }
            Tok::End(_, tag) if !tag.any(&[t::HEAD, t::BODY, t::HTML, t::BR]) => {}
            tok => {
                self.head = Some(self.insert_tag(t::HEAD).node);
                self.mode = Mode::InHead;
                self.process(tok);
            }
        }
    }

    /// Reads text up to the element's end tag, as `RcData` or `RawText`.
    fn generic_text(&mut self, s: &Start, state: State) {
        self.insert_html(s);
        self.tok.state = state;
        self.tok.end_tag = s.tag.name();
        self.original = self.mode;
        self.mode = Mode::Text;
    }

    fn in_head(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text) => {
                if let Some(rest) = self.split_space(text) {
                    self.pop();
                    self.mode = Mode::AfterHead;
                    self.process(Tok::Text(rest));
                }
            }
            Tok::Comment(c) => self.insert_comment(&c, None),
            Tok::Doctype(_) => {}
            Tok::Start(s) => match s.tag {
                t::HTML => self.in_body(Tok::Start(s)),
                t::BASE | t::BASEFONT | t::BGSOUND | t::LINK | t::META => self.insert_void(&s),
                t::TITLE => self.generic_text(&s, State::RcData),
                t::NOFRAMES | t::STYLE => self.generic_text(&s, State::RawText),
                t::NOSCRIPT if self.scripting => self.generic_text(&s, State::RawText),
                // With scripting off, `<noscript>` holds markup.
                t::NOSCRIPT => {
                    self.insert_html(&s);
                    self.mode = Mode::InHeadNoscript;
                }
                t::SCRIPT => {
                    let place = self.place(None);
                    let o = self.create(&s.name, s.tag, &s.attrs, Namespace::Html);
                    self.dom.link(place.0, o.node, place.1);
                    self.open.push(o);
                    self.tok.state = State::Script;
                    self.tok.end_tag = "script";
                    self.original = self.mode;
                    self.mode = Mode::Text;
                }
                t::TEMPLATE => {
                    self.insert_html(&s);
                    self.active.push(None);
                    self.mode = Mode::InTemplate;
                    self.templates.push(Mode::InTemplate);
                }
                t::HEAD => {}
                _ => self.leave_head(Tok::Start(s)),
            },
            Tok::End(_, tag) => match tag {
                t::HEAD => {
                    self.pop();
                    self.mode = Mode::AfterHead;
                }
                t::BODY | t::HTML | t::BR => self.leave_head(tok_end(tag)),
                t::TEMPLATE => self.end_template(),
                _ => {}
            },
            Tok::Eof => self.leave_head(Tok::Eof),
        }
    }

    fn in_head_noscript(&mut self, tok: Tok<'a>) {
        const HEAD: [Tag; 6] = [
            t::BASEFONT,
            t::BGSOUND,
            t::LINK,
            t::META,
            t::NOFRAMES,
            t::STYLE,
        ];
        match tok {
            Tok::Doctype(_) => {}
            Tok::Start(s) if s.tag == t::HTML => self.in_body(Tok::Start(s)),
            Tok::End(_, t::NOSCRIPT) => {
                self.pop();
                self.mode = Mode::InHead;
            }
            Tok::Text(text) => {
                if let Some(rest) = self.split_space(text) {
                    self.leave_noscript(Tok::Text(rest));
                }
            }
            Tok::Comment(_) => self.in_head(tok),
            Tok::Start(ref s) if s.tag.any(&HEAD) => self.in_head(tok),
            Tok::Start(ref s) if s.tag == t::HEAD || s.tag == t::NOSCRIPT => {}
            Tok::End(_, tag) if tag != t::BR => {}
            tok => self.leave_noscript(tok),
        }
    }

    fn leave_noscript(&mut self, tok: Tok<'a>) {
        self.pop();
        self.mode = Mode::InHead;
        self.process(tok);
    }

    fn leave_head(&mut self, tok: Tok<'a>) {
        self.pop();
        self.mode = Mode::AfterHead;
        self.process(tok);
    }

    fn end_template(&mut self) {
        if !self.has_open(t::TEMPLATE) {
            return;
        }
        self.implied_end_all();
        self.pop_until(t::TEMPLATE);
        self.clear_active_to_marker();
        self.templates.pop();
        self.reset_mode();
    }

    fn after_head(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text) => {
                if let Some(rest) = self.split_space(text) {
                    self.insert_tag(t::BODY);
                    self.mode = Mode::InBody;
                    self.process(Tok::Text(rest));
                }
            }
            Tok::Comment(c) => self.insert_comment(&c, None),
            Tok::Doctype(_) => {}
            Tok::Start(s) => match s.tag {
                t::HTML => self.in_body(Tok::Start(s)),
                t::BODY => {
                    self.insert_html(&s);
                    self.frameset_ok = false;
                    self.mode = Mode::InBody;
                }
                t::FRAMESET => {
                    self.insert_html(&s);
                    self.mode = Mode::InFrameset;
                }
                t::BASE
                | t::BASEFONT
                | t::BGSOUND
                | t::LINK
                | t::META
                | t::NOFRAMES
                | t::SCRIPT
                | t::STYLE
                | t::TEMPLATE
                | t::TITLE => {
                    let head = self.head.expect("after the head");
                    let o = Open {
                        node: head,
                        tag: t::HEAD,
                        ns: Namespace::Html,
                    };
                    self.open.push(o);
                    self.in_head(Tok::Start(s));
                    if let Some(i) = self.open.iter().rposition(|&x| x == o) {
                        self.open.remove(i);
                    }
                }
                t::HEAD => {}
                _ => self.body_anyway(Tok::Start(s)),
            },
            Tok::End(_, tag) => match tag {
                t::TEMPLATE => self.in_head(tok_end(tag)),
                t::BODY | t::HTML | t::BR => self.body_anyway(tok_end(tag)),
                _ => {}
            },
            Tok::Eof => self.body_anyway(Tok::Eof),
        }
    }

    fn body_anyway(&mut self, tok: Tok<'a>) {
        self.insert_tag(t::BODY);
        self.mode = Mode::InBody;
        self.process(tok);
    }

    fn in_body(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text) => {
                let text = strip_nulls(text);
                if text.is_empty() {
                    return;
                }
                self.reconstruct();
                self.insert_text(&text);
                // Text in a template is not part of the body, so a
                // `<frameset>` may still replace it.
                if !is_space(&text) && !self.has_open(t::TEMPLATE) {
                    self.frameset_ok = false;
                }
            }
            Tok::Comment(c) => self.insert_comment(&c, None),
            Tok::Doctype(_) => {}
            Tok::Start(s) => self.body_start(s),
            Tok::End(name, tag) => self.body_end(&name, tag),
            Tok::Eof => {
                if !self.templates.is_empty() {
                    self.in_template(Tok::Eof);
                }
            }
        }
    }

    fn body_start(&mut self, s: Start<'a>) {
        match s.tag {
            t::HTML => {
                if self.has_open(t::TEMPLATE) {
                    return;
                }
                let html = self.open[0].node;
                self.add_missing_attrs(html, &s.attrs);
            }
            t::BASE
            | t::BASEFONT
            | t::BGSOUND
            | t::LINK
            | t::META
            | t::NOFRAMES
            | t::SCRIPT
            | t::STYLE
            | t::TITLE => self.in_head(Tok::Start(s)),
            // Unlike one in the head, a template in the body rules out
            // `<frameset>`.
            t::TEMPLATE => {
                self.frameset_ok = false;
                self.in_head(Tok::Start(s));
            }
            t::BODY => {
                if self.open.len() < 2 || !self.open[1].html(t::BODY) || self.has_open(t::TEMPLATE)
                {
                    return;
                }
                self.frameset_ok = false;
                let body = self.open[1].node;
                self.add_missing_attrs(body, &s.attrs);
            }
            t::FRAMESET => {
                if self.open.len() < 2 || !self.open[1].html(t::BODY) || !self.frameset_ok {
                    return;
                }
                let body = self.open[1].node;
                self.dom.detach(body);
                self.open.truncate(1);
                self.insert_html(&s);
                self.mode = Mode::InFrameset;
            }
            t::ADDRESS
            | t::ARTICLE
            | t::ASIDE
            | t::BLOCKQUOTE
            | t::CENTER
            | t::DETAILS
            | t::DIALOG
            | t::DIR
            | t::DIV
            | t::DL
            | t::FIELDSET
            | t::FIGCAPTION
            | t::FIGURE
            | t::FOOTER
            | t::HEADER
            | t::HGROUP
            | t::MAIN
            | t::MENU
            | t::NAV
            | t::OL
            | t::P
            | t::SEARCH
            | t::SECTION
            | t::SUMMARY
            | t::UL => {
                self.close_p_in_button_scope();
                self.insert_html(&s);
            }
            t::H1 | t::H2 | t::H3 | t::H4 | t::H5 | t::H6 => {
                self.close_p_in_button_scope();
                let cur = self.current();
                if cur.ns == Namespace::Html && cur.tag.is(t::HEADING) {
                    self.pop();
                }
                self.insert_html(&s);
            }
            t::PRE | t::LISTING => {
                self.close_p_in_button_scope();
                self.insert_html(&s);
                self.skip_lf = true;
                self.frameset_ok = false;
            }
            t::FORM => {
                let template = self.inside_template();
                if self.form.is_some() && !template {
                    return;
                }
                self.close_p_in_button_scope();
                let o = self.insert_html(&s);
                if !template {
                    self.form = Some(o.node);
                }
            }
            t::LI | t::DD | t::DT => {
                self.frameset_ok = false;
                let closes: &[Tag] = if s.tag == t::LI {
                    &[t::LI]
                } else {
                    &[t::DD, t::DT]
                };
                for i in (0..self.open.len()).rev() {
                    let o = self.open[i];
                    if o.html_any(closes) {
                        self.implied_end(o.tag);
                        self.pop_until(o.tag);
                        break;
                    }
                    if is_special(&o) && !o.html_any(&[t::ADDRESS, t::DIV, t::P]) {
                        break;
                    }
                }
                self.close_p_in_button_scope();
                self.insert_html(&s);
            }
            t::PLAINTEXT => {
                self.close_p_in_button_scope();
                self.insert_html(&s);
                self.tok.state = State::PlainText;
            }
            t::BUTTON => {
                if self.in_scope(t::BUTTON) {
                    self.implied_end(t::OTHER);
                    self.pop_until(t::BUTTON);
                }
                self.reconstruct();
                self.insert_html(&s);
                self.frameset_ok = false;
            }
            t::A => {
                let since = self
                    .active
                    .iter()
                    .rposition(Option::is_none)
                    .map_or(0, |i| i + 1);
                let open_a = self.active[since..]
                    .iter()
                    .flatten()
                    .find(|e| e.html(t::A))
                    .copied();
                if let Some(a) = open_a {
                    self.end_formatting("a", t::A);
                    self.active.retain(|&e| e != Some(a));
                    self.open.retain(|&o| o != a);
                }
                self.reconstruct();
                let o = self.insert_html(&s);
                self.push_active(o);
            }
            t::B
            | t::BIG
            | t::CODE
            | t::EM
            | t::FONT
            | t::I_
            | t::S_
            | t::SMALL
            | t::STRIKE
            | t::STRONG
            | t::TT
            | t::U => {
                self.reconstruct();
                let o = self.insert_html(&s);
                self.push_active(o);
            }
            t::NOBR => {
                self.reconstruct();
                if self.in_scope(t::NOBR) {
                    self.end_formatting("nobr", t::NOBR);
                    self.reconstruct();
                }
                let o = self.insert_html(&s);
                self.push_active(o);
            }
            t::APPLET | t::MARQUEE | t::OBJECT => {
                self.reconstruct();
                self.insert_html(&s);
                self.active.push(None);
                self.frameset_ok = false;
            }
            t::TABLE => {
                if !self.quirks {
                    self.close_p_in_button_scope();
                }
                self.insert_html(&s);
                self.frameset_ok = false;
                self.mode = Mode::InTable;
            }
            t::AREA | t::BR | t::EMBED | t::IMG | t::KEYGEN | t::WBR => {
                self.reconstruct();
                self.insert_void(&s);
                self.frameset_ok = false;
            }
            t::INPUT => {
                if self.context.is_some_and(|c| c.html(t::SELECT)) && !self.in_scope(t::SELECT) {
                    return;
                }
                if self.in_scope(t::SELECT) {
                    self.pop_until(t::SELECT);
                }
                self.reconstruct();
                self.insert_void(&s);
                if !hidden(&s.attrs) {
                    self.frameset_ok = false;
                }
            }
            t::PARAM | t::SOURCE | t::TRACK => self.insert_void(&s),
            t::HR => {
                self.close_p_in_button_scope();
                if self.in_scope(t::SELECT) {
                    self.implied_end(t::OTHER);
                }
                self.insert_void(&s);
                self.frameset_ok = false;
            }
            t::IMAGE => self.body_start(Start {
                name: Cow::Borrowed("img"),
                tag: t::IMG,
                ..s
            }),
            t::TEXTAREA => {
                self.insert_html(&s);
                self.skip_lf = true;
                self.tok.state = State::RcData;
                self.tok.end_tag = "textarea";
                self.original = self.mode;
                self.frameset_ok = false;
                self.mode = Mode::Text;
            }
            t::XMP => {
                self.close_p_in_button_scope();
                self.reconstruct();
                self.frameset_ok = false;
                self.generic_text(&s, State::RawText);
            }
            t::IFRAME => {
                self.frameset_ok = false;
                self.generic_text(&s, State::RawText);
            }
            t::NOEMBED => self.generic_text(&s, State::RawText),
            t::NOSCRIPT if self.scripting => self.generic_text(&s, State::RawText),
            // A `<select>` holds any markup, but cannot hold another.
            t::SELECT => {
                if self.in_scope(t::SELECT) {
                    self.pop_until(t::SELECT);
                    return;
                }
                self.reconstruct();
                self.insert_html(&s);
                self.frameset_ok = false;
            }
            t::OPTGROUP | t::OPTION => {
                if self.in_scope(t::SELECT) {
                    self.implied_end(if s.tag == t::OPTION {
                        t::OPTGROUP
                    } else {
                        t::OTHER
                    });
                } else if self.current().html(t::OPTION) {
                    self.pop();
                }
                self.reconstruct();
                self.insert_html(&s);
            }
            t::RB | t::RTC => {
                if self.in_scope(t::RUBY) {
                    self.implied_end(t::OTHER);
                }
                self.insert_html(&s);
            }
            t::RP | t::RT => {
                if self.in_scope(t::RUBY) {
                    self.implied_end(t::RTC);
                }
                self.insert_html(&s);
            }
            t::MATH | t::SVG => {
                self.reconstruct();
                let ns = if s.tag == t::MATH {
                    Namespace::MathMl
                } else {
                    Namespace::Svg
                };
                self.insert(&s, ns);
                if s.closed {
                    self.pop();
                }
            }
            t::CAPTION
            | t::COL
            | t::COLGROUP
            | t::FRAME
            | t::HEAD
            | t::TBODY
            | t::TD
            | t::TFOOT
            | t::TH
            | t::THEAD
            | t::TR => {}
            _ => {
                self.reconstruct();
                self.insert_html(&s);
            }
        }
    }

    fn add_missing_attrs(&mut self, node: NodeId, attrs: &Attrs) {
        for (n, v) in attrs {
            if self.dom.attr(node, n).is_none() {
                self.dom.put_attr(node, n, v);
            }
        }
    }

    fn body_end(&mut self, name: &str, tag: Tag) {
        match tag {
            t::TEMPLATE => self.in_head(tok_end(tag)),
            t::BODY | t::HTML => {
                if !self.in_scope(t::BODY) {
                    return;
                }
                self.mode = Mode::AfterBody;
                if tag == t::HTML {
                    self.after_body(tok_end(tag));
                }
            }
            t::ADDRESS
            | t::ARTICLE
            | t::ASIDE
            | t::BLOCKQUOTE
            | t::BUTTON
            | t::CENTER
            | t::DETAILS
            | t::DIALOG
            | t::DIR
            | t::DIV
            | t::DL
            | t::FIELDSET
            | t::FIGCAPTION
            | t::FIGURE
            | t::FOOTER
            | t::HEADER
            | t::HGROUP
            | t::LISTING
            | t::MAIN
            | t::MENU
            | t::NAV
            | t::OL
            | t::PRE
            | t::SEARCH
            | t::SECTION
            | t::SUMMARY
            | t::UL => {
                if self.in_scope(tag) {
                    self.implied_end(t::OTHER);
                    self.pop_until(tag);
                }
            }
            t::FORM => {
                if self.inside_template() {
                    if self.in_scope(t::FORM) {
                        self.implied_end(t::OTHER);
                        self.pop_until(t::FORM);
                    }
                    return;
                }
                let Some(form) = self.form.take() else { return };
                if !self.node_in_scope(form) {
                    return;
                }
                self.implied_end(t::OTHER);
                if let Some(i) = self.open.iter().position(|o| o.node == form) {
                    self.open.remove(i);
                }
            }
            t::P => {
                if !self.in_button_scope(t::P) {
                    self.insert_tag(t::P);
                }
                self.close_p();
            }
            t::LI => {
                if self.in_list_scope(t::LI) {
                    self.implied_end(t::LI);
                    self.pop_until(t::LI);
                }
            }
            t::DD | t::DT => {
                if self.in_scope(tag) {
                    self.implied_end(tag);
                    self.pop_until(tag);
                }
            }
            t::H1 | t::H2 | t::H3 | t::H4 | t::H5 | t::H6 => {
                if self.any_heading_in_scope() {
                    self.implied_end(t::OTHER);
                    while let Some(o) = self.open.pop() {
                        if o.ns == Namespace::Html && o.tag.is(t::HEADING) {
                            break;
                        }
                    }
                }
            }
            t::A
            | t::B
            | t::BIG
            | t::CODE
            | t::EM
            | t::FONT
            | t::I_
            | t::NOBR
            | t::S_
            | t::SMALL
            | t::STRIKE
            | t::STRONG
            | t::TT
            | t::U => {
                self.end_formatting(name, tag);
            }
            t::APPLET | t::MARQUEE | t::OBJECT => {
                if self.in_scope(tag) {
                    self.implied_end(t::OTHER);
                    self.pop_until(tag);
                    self.clear_active_to_marker();
                }
            }
            t::SELECT => {
                if self.in_scope(t::SELECT) {
                    self.pop_until(t::SELECT);
                }
            }
            t::BR => {
                self.body_start(Start {
                    name: Cow::Borrowed("br"),
                    tag: t::BR,
                    attrs: Attrs::new(),
                    closed: false,
                });
            }
            _ => self.any_other_end(name),
        }
    }

    /// The end tag of a formatting element like `<b>`.
    fn end_formatting(&mut self, name: &str, tag: Tag) {
        if !self.adoption(name, tag) {
            self.any_other_end(name);
        }
    }

    fn any_other_end(&mut self, name: &str) {
        for i in (0..self.open.len()).rev() {
            let o = self.open[i];
            if o.ns == Namespace::Html && self.dom.name(o.node) == name {
                self.implied_end(o.tag);
                self.open.truncate(i);
                return;
            }
            if is_special(&o) {
                return;
            }
        }
    }

    fn text_mode(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text) => self.insert_text(&text),
            Tok::Eof => {
                self.pop();
                self.mode = self.original;
                self.process(Tok::Eof);
            }
            _ => {
                self.pop();
                self.mode = self.original;
            }
        }
    }

    fn clear_to_table(&mut self, tags: &[Tag]) {
        while !self.current().html_any(tags) {
            self.pop();
        }
    }

    fn in_table(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text)
                if self.current().html_any(&[
                    t::TABLE,
                    t::TBODY,
                    t::TEMPLATE,
                    t::TFOOT,
                    t::THEAD,
                    t::TR,
                ]) =>
            {
                self.table_text.clear();
                self.original = self.mode;
                self.mode = Mode::InTableText;
                self.in_table_text(Tok::Text(text));
            }
            Tok::Comment(c) => self.insert_comment(&c, None),
            Tok::Doctype(_) => {}
            Tok::Start(s) => match s.tag {
                t::CAPTION => {
                    self.clear_to_table(&[t::TABLE, t::TEMPLATE, t::HTML]);
                    self.active.push(None);
                    self.insert_html(&s);
                    self.mode = Mode::InCaption;
                }
                t::COLGROUP => {
                    self.clear_to_table(&[t::TABLE, t::TEMPLATE, t::HTML]);
                    self.insert_html(&s);
                    self.mode = Mode::InColumnGroup;
                }
                t::COL => {
                    self.clear_to_table(&[t::TABLE, t::TEMPLATE, t::HTML]);
                    self.insert_tag(t::COLGROUP);
                    self.mode = Mode::InColumnGroup;
                    self.process(Tok::Start(s));
                }
                t::TBODY | t::TFOOT | t::THEAD => {
                    self.clear_to_table(&[t::TABLE, t::TEMPLATE, t::HTML]);
                    self.insert_html(&s);
                    self.mode = Mode::InTableBody;
                }
                t::TD | t::TH | t::TR => {
                    self.clear_to_table(&[t::TABLE, t::TEMPLATE, t::HTML]);
                    self.insert_tag(t::TBODY);
                    self.mode = Mode::InTableBody;
                    self.process(Tok::Start(s));
                }
                t::TABLE => {
                    if self.in_table_scope(t::TABLE) {
                        self.pop_until(t::TABLE);
                        self.reset_mode();
                        self.process(Tok::Start(s));
                    }
                }
                t::STYLE | t::SCRIPT | t::TEMPLATE => self.in_head(Tok::Start(s)),
                t::INPUT if hidden(&s.attrs) => self.insert_void(&s),
                t::FORM => {
                    let template = self.inside_template();
                    if self.form.is_some() && !template {
                        return;
                    }
                    let o = self.insert_html(&s);
                    if !template {
                        self.form = Some(o.node);
                    }
                    self.pop();
                }
                _ => self.fostered(Tok::Start(s)),
            },
            Tok::End(name, tag) => match tag {
                t::TABLE => {
                    if self.in_table_scope(t::TABLE) {
                        self.pop_until(t::TABLE);
                        self.reset_mode();
                    }
                }
                t::BODY
                | t::CAPTION
                | t::COL
                | t::COLGROUP
                | t::HTML
                | t::TBODY
                | t::TD
                | t::TFOOT
                | t::TH
                | t::THEAD
                | t::TR => {}
                t::TEMPLATE => self.in_head(tok_end(tag)),
                _ => self.fostered(Tok::End(name, tag)),
            },
            Tok::Eof => self.in_body(Tok::Eof),
            tok => self.fostered(tok),
        }
    }

    /// Reads a token "in body", but with foster parenting on.
    fn fostered(&mut self, tok: Tok<'a>) {
        self.foster = true;
        self.in_body(tok);
        self.foster = false;
    }

    fn in_table_text(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text) => {
                let text = strip_nulls(text);
                self.table_text.push_str(&text);
            }
            tok => {
                let text = std::mem::take(&mut self.table_text);
                if is_space(&text) {
                    self.insert_text(&text);
                } else {
                    self.foster = true;
                    self.reconstruct();
                    self.insert_text(&text);
                    self.foster = false;
                    self.frameset_ok = false;
                }
                self.mode = self.original;
                self.process(tok);
            }
        }
    }

    fn in_caption(&mut self, tok: Tok<'a>) {
        let leaves = match &tok {
            Tok::Start(s) => s.tag.any(&[
                t::CAPTION,
                t::COL,
                t::COLGROUP,
                t::TBODY,
                t::TD,
                t::TFOOT,
                t::TH,
                t::THEAD,
                t::TR,
            ]),
            Tok::End(_, tag) => *tag == t::CAPTION || *tag == t::TABLE,
            _ => false,
        };
        if leaves {
            if !self.in_table_scope(t::CAPTION) {
                return;
            }
            self.implied_end(t::OTHER);
            self.pop_until(t::CAPTION);
            self.clear_active_to_marker();
            self.mode = Mode::InTable;
            if !matches!(&tok, Tok::End(_, tag) if *tag == t::CAPTION) {
                self.process(tok);
            }
            return;
        }
        match tok {
            Tok::End(_, tag)
                if tag.any(&[
                    t::BODY,
                    t::COL,
                    t::COLGROUP,
                    t::HTML,
                    t::TBODY,
                    t::TD,
                    t::TFOOT,
                    t::TH,
                    t::THEAD,
                    t::TR,
                ]) => {}
            tok => self.in_body(tok),
        }
    }

    fn in_column_group(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text) => match self.split_space(text) {
                Some(rest) if self.current().html(t::COLGROUP) => {
                    self.leave_column_group(Tok::Text(rest));
                }
                // Only a template keeps this mode with no colgroup open.
                // The spec reads text one character at a time, so the
                // other characters are dropped but the spaces among them
                // still go in.
                Some(rest) => {
                    let spaces: String = rest.chars().filter(|c| SPACE.contains(c)).collect();
                    self.insert_text(&spaces);
                }
                None => {}
            },
            Tok::Comment(c) => self.insert_comment(&c, None),
            Tok::Doctype(_) => {}
            Tok::Start(s) if s.tag == t::HTML => self.in_body(Tok::Start(s)),
            Tok::Start(s) if s.tag == t::COL => self.insert_void(&s),
            Tok::Start(s) if s.tag == t::TEMPLATE => self.in_head(Tok::Start(s)),
            Tok::End(_, t::COLGROUP) => {
                if self.current().html(t::COLGROUP) {
                    self.pop();
                    self.mode = Mode::InTable;
                }
            }
            Tok::End(_, t::COL) => {}
            Tok::End(_, t::TEMPLATE) => self.in_head(tok_end(t::TEMPLATE)),
            Tok::Eof => self.in_body(Tok::Eof),
            tok => self.leave_column_group(tok),
        }
    }

    fn leave_column_group(&mut self, tok: Tok<'a>) {
        if self.current().html(t::COLGROUP) {
            self.pop();
            self.mode = Mode::InTable;
            self.process(tok);
        }
    }

    fn in_table_body(&mut self, tok: Tok<'a>) {
        const BODY: [Tag; 4] = [t::TBODY, t::TFOOT, t::THEAD, t::TEMPLATE];
        match tok {
            Tok::Start(s) if s.tag == t::TR => {
                self.clear_to_table(&[t::TBODY, t::TFOOT, t::THEAD, t::TEMPLATE, t::HTML]);
                self.insert_html(&s);
                self.mode = Mode::InRow;
            }
            Tok::Start(s) if s.tag == t::TH || s.tag == t::TD => {
                self.clear_to_table(&[t::TBODY, t::TFOOT, t::THEAD, t::TEMPLATE, t::HTML]);
                self.insert_tag(t::TR);
                self.mode = Mode::InRow;
                self.process(Tok::Start(s));
            }
            Tok::End(_, tag) if tag.any(&BODY[..3]) => {
                if self.in_table_scope(tag) {
                    self.clear_to_table(&[t::TBODY, t::TFOOT, t::THEAD, t::TEMPLATE, t::HTML]);
                    self.pop();
                    self.mode = Mode::InTable;
                }
            }
            Tok::Start(ref s)
                if s.tag.any(&[
                    t::CAPTION,
                    t::COL,
                    t::COLGROUP,
                    t::TBODY,
                    t::TFOOT,
                    t::THEAD,
                ]) =>
            {
                self.leave_table_body(tok)
            }
            Tok::End(_, t::TABLE) => self.leave_table_body(tok),
            Tok::End(_, tag)
                if tag.any(&[
                    t::BODY,
                    t::CAPTION,
                    t::COL,
                    t::COLGROUP,
                    t::HTML,
                    t::TD,
                    t::TH,
                    t::TR,
                ]) => {}
            tok => self.in_table(tok),
        }
    }

    fn leave_table_body(&mut self, tok: Tok<'a>) {
        if !(self.in_table_scope(t::TBODY)
            || self.in_table_scope(t::THEAD)
            || self.in_table_scope(t::TFOOT))
        {
            return;
        }
        self.clear_to_table(&[t::TBODY, t::TFOOT, t::THEAD, t::TEMPLATE, t::HTML]);
        self.pop();
        self.mode = Mode::InTable;
        self.process(tok);
    }

    fn in_row(&mut self, tok: Tok<'a>) {
        const ROW: [Tag; 3] = [t::TR, t::TEMPLATE, t::HTML];
        match tok {
            Tok::Start(s) if s.tag == t::TH || s.tag == t::TD => {
                self.clear_to_table(&ROW);
                self.insert_html(&s);
                self.mode = Mode::InCell;
                self.active.push(None);
            }
            Tok::End(_, t::TR) => {
                if self.in_table_scope(t::TR) {
                    self.clear_to_table(&ROW);
                    self.pop();
                    self.mode = Mode::InTableBody;
                }
            }
            Tok::Start(ref s)
                if s.tag.any(&[
                    t::CAPTION,
                    t::COL,
                    t::COLGROUP,
                    t::TBODY,
                    t::TFOOT,
                    t::THEAD,
                    t::TR,
                ]) =>
            {
                self.leave_row(tok)
            }
            Tok::End(_, t::TABLE) => self.leave_row(tok),
            Tok::End(_, tag) if tag.any(&[t::TBODY, t::TFOOT, t::THEAD]) => {
                if self.in_table_scope(tag) && self.in_table_scope(t::TR) {
                    self.leave_row(tok);
                }
            }
            Tok::End(_, tag)
                if tag.any(&[
                    t::BODY,
                    t::CAPTION,
                    t::COL,
                    t::COLGROUP,
                    t::HTML,
                    t::TD,
                    t::TH,
                ]) => {}
            tok => self.in_table(tok),
        }
    }

    fn leave_row(&mut self, tok: Tok<'a>) {
        if !self.in_table_scope(t::TR) {
            return;
        }
        self.clear_to_table(&[t::TR, t::TEMPLATE, t::HTML]);
        self.pop();
        self.mode = Mode::InTableBody;
        self.process(tok);
    }

    fn close_cell(&mut self) {
        self.implied_end(t::OTHER);
        self.pop_until_any(&[t::TD, t::TH]);
        self.clear_active_to_marker();
        self.mode = Mode::InRow;
    }

    fn in_cell(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::End(_, tag) if tag == t::TD || tag == t::TH => {
                if self.in_table_scope(tag) {
                    self.implied_end(t::OTHER);
                    self.pop_until(tag);
                    self.clear_active_to_marker();
                    self.mode = Mode::InRow;
                }
            }
            Tok::Start(ref s)
                if s.tag.any(&[
                    t::CAPTION,
                    t::COL,
                    t::COLGROUP,
                    t::TBODY,
                    t::TD,
                    t::TFOOT,
                    t::TH,
                    t::THEAD,
                    t::TR,
                ]) =>
            {
                if self.in_table_scope(t::TD) || self.in_table_scope(t::TH) {
                    self.close_cell();
                    self.process(tok);
                }
            }
            Tok::End(_, tag) if tag.any(&[t::BODY, t::CAPTION, t::COL, t::COLGROUP, t::HTML]) => {}
            Tok::End(_, tag) if tag.any(&[t::TABLE, t::TBODY, t::TFOOT, t::THEAD, t::TR]) => {
                if self.in_table_scope(tag) {
                    self.close_cell();
                    self.process(tok);
                }
            }
            tok => self.in_body(tok),
        }
    }

    fn in_template(&mut self, tok: Tok<'a>) {
        let switch = |b: &mut Self, mode: Mode, tok: Tok<'a>| {
            b.templates.pop();
            b.templates.push(mode);
            b.mode = mode;
            b.process(tok);
        };
        match tok {
            Tok::Text(_) | Tok::Comment(_) | Tok::Doctype(_) => self.in_body(tok),
            Tok::Start(ref s) => match s.tag {
                t::BASE
                | t::BASEFONT
                | t::BGSOUND
                | t::LINK
                | t::META
                | t::NOFRAMES
                | t::SCRIPT
                | t::STYLE
                | t::TEMPLATE
                | t::TITLE => self.in_head(tok),
                t::CAPTION | t::COLGROUP | t::TBODY | t::TFOOT | t::THEAD => {
                    switch(self, Mode::InTable, tok)
                }
                t::COL => switch(self, Mode::InColumnGroup, tok),
                t::TR => switch(self, Mode::InTableBody, tok),
                t::TD | t::TH => switch(self, Mode::InRow, tok),
                _ => switch(self, Mode::InBody, tok),
            },
            Tok::End(_, t::TEMPLATE) => self.in_head(tok),
            Tok::End(..) => {}
            Tok::Eof => {
                if !self.has_open(t::TEMPLATE) {
                    return;
                }
                self.pop_until(t::TEMPLATE);
                self.clear_active_to_marker();
                self.templates.pop();
                self.reset_mode();
                self.process(Tok::Eof);
            }
        }
    }

    fn after_body(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(ref text) if is_space(text) => self.in_body(tok),
            Tok::Comment(c) => {
                let html = self.open[0].node;
                self.insert_comment(&c, Some((html, None)));
            }
            Tok::Doctype(_) => {}
            Tok::Start(ref s) if s.tag == t::HTML => self.in_body(tok),
            Tok::End(_, t::HTML) => {
                if self.context.is_none() {
                    self.mode = Mode::AfterAfterBody;
                }
            }
            Tok::Eof => {}
            tok => {
                self.mode = Mode::InBody;
                self.process(tok);
            }
        }
    }

    fn in_frameset(&mut self, tok: Tok<'a>) {
        let after = self.mode == Mode::AfterFrameset;
        match tok {
            Tok::Text(text) => {
                let spaces: String = text.chars().filter(|c| SPACE.contains(c)).collect();
                self.insert_text(&spaces);
            }
            Tok::Comment(c) => self.insert_comment(&c, None),
            Tok::Doctype(_) => {}
            Tok::Start(s) => match s.tag {
                t::HTML => self.in_body(Tok::Start(s)),
                t::FRAMESET if !after => {
                    self.insert_html(&s);
                }
                t::FRAME if !after => self.insert_void(&s),
                t::NOFRAMES => self.in_head(Tok::Start(s)),
                _ => {}
            },
            Tok::End(_, t::FRAMESET) if !after => {
                if self.open.len() == 1 {
                    return;
                }
                self.pop();
                if self.context.is_none() && !self.current().html(t::FRAMESET) {
                    self.mode = Mode::AfterFrameset;
                }
            }
            Tok::End(_, t::HTML) if after => self.mode = Mode::AfterAfterFrameset,
            Tok::End(..) | Tok::Eof => {}
        }
    }

    fn after_after_body(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Comment(c) => self.insert_comment(&c, Some((Dom::ROOT, None))),
            Tok::Doctype(_) | Tok::Eof => self.in_body(tok),
            Tok::Text(ref text) if is_space(text) => self.in_body(tok),
            Tok::Start(ref s) if s.tag == t::HTML => self.in_body(tok),
            tok => {
                self.mode = Mode::InBody;
                self.process(tok);
            }
        }
    }

    fn after_after_frameset(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Comment(c) => self.insert_comment(&c, Some((Dom::ROOT, None))),
            Tok::Doctype(_) | Tok::Eof => self.in_body(tok),
            Tok::Text(text) => {
                let spaces: String = text.chars().filter(|c| SPACE.contains(c)).collect();
                if !spaces.is_empty() {
                    self.in_body(Tok::Text(Cow::Owned(spaces)));
                }
            }
            Tok::Start(ref s) if s.tag == t::HTML => self.in_body(tok),
            Tok::Start(ref s) if s.tag == t::NOFRAMES => self.in_head(tok),
            _ => {}
        }
    }

    /// The rules for tokens inside SVG and MathML.
    fn foreign(&mut self, tok: Tok<'a>) {
        match tok {
            Tok::Text(text) => {
                // Only real text, not spaces or a stray U+0000, rules out
                // a `<frameset>` from here on.
                if text.chars().any(|c| !SPACE.contains(&c) && c != '\0') {
                    self.frameset_ok = false;
                }
                self.insert_text(&text.replace('\0', "\u{fffd}"));
            }
            Tok::Comment(c) => self.insert_comment(&c, None),
            Tok::Doctype(_) => {}
            Tok::Start(s) => {
                let breakout = foreign::BREAKOUT.contains(&&*s.name)
                    || (s.tag == t::FONT
                        && s.attrs
                            .iter()
                            .any(|(n, _)| matches!(&**n, "color" | "face" | "size")));
                if breakout {
                    self.break_out();
                    return self.process(Tok::Start(s));
                }
                let ns = self.adjusted().expect("in foreign content").ns;
                self.insert(&s, ns);
                if s.closed {
                    self.open.pop();
                }
            }
            Tok::End(name, tag) if tag == t::BR || tag == t::P => {
                self.break_out();
                self.process(Tok::End(name, tag));
            }
            Tok::End(name, tag) => {
                let cur = self.current();
                if cur.ns == Namespace::Svg
                    && &*name == "script"
                    && self.dom.name(cur.node) == "script"
                {
                    self.pop();
                    return;
                }
                for i in (1..self.open.len()).rev() {
                    let o = self.open[i];
                    if o.ns == Namespace::Html {
                        return self.process(Tok::End(name, tag));
                    }
                    if self.dom.name(o.node).eq_ignore_ascii_case(&name) {
                        self.open.truncate(i);
                        return;
                    }
                }
            }
            Tok::Eof => self.process(Tok::Eof),
        }
    }
}

impl Builder<'_> {
    /// Leaves SVG and MathML for an HTML tag that cannot be in them.
    fn break_out(&mut self) {
        while let Some(&c) = self.open.last() {
            if c.ns == Namespace::Html || is_mathml_text(&c) || self.is_html_point(&c) {
                break;
            }
            self.pop();
        }
    }
}

/// Stands for SVG `foreignObject`, `desc` and `title` and MathML
/// `annotation-xml`: special elements where scopes stop.
const FOREIGN_SCOPE: Tag = Tag(254);
/// Stands for MathML `mi`, `mo`, `mn`, `ms` and `mtext`, which are also
/// special and where HTML text may go ("text integration points").
const MATH_TEXT: Tag = Tag(255);

/// What an SVG or MathML element named `name` is to the tree builder.
fn foreign_kind(name: &str, ns: Namespace) -> Tag {
    match (ns, name) {
        (Namespace::MathMl, "mi" | "mo" | "mn" | "ms" | "mtext") => MATH_TEXT,
        (Namespace::MathMl, "annotation-xml")
        | (Namespace::Svg, "foreignObject" | "desc" | "title") => FOREIGN_SCOPE,
        _ => t::OTHER,
    }
}

/// Elements where an "in scope" search stops, in any namespace.
fn is_scope_boundary(o: &Open) -> bool {
    match o.ns {
        Namespace::Html => o.tag.is(t::SCOPE),
        _ => o.tag == FOREIGN_SCOPE || o.tag == MATH_TEXT,
    }
}

fn is_special(o: &Open) -> bool {
    match o.ns {
        Namespace::Html => o.tag.is(t::SPECIAL),
        _ => o.tag == FOREIGN_SCOPE || o.tag == MATH_TEXT,
    }
}

fn is_mathml_text(o: &Open) -> bool {
    o.tag == MATH_TEXT
}

/// Whether an `<input>` has `type=hidden`.
fn hidden(attrs: &Attrs) -> bool {
    attrs
        .iter()
        .any(|(n, v)| n == "type" && v.eq_ignore_ascii_case("hidden"))
}

fn strip_nulls(text: Cow<'_, str>) -> Cow<'_, str> {
    if text.as_bytes().contains(&0) {
        Cow::Owned(text.replace('\0', ""))
    } else {
        text
    }
}

/// `text` without its first `n` bytes.
fn rest(text: Cow<'_, str>, n: usize) -> Cow<'_, str> {
    match text {
        Cow::Borrowed(s) => Cow::Borrowed(&s[n..]),
        Cow::Owned(s) => Cow::Owned(s[n..].to_owned()),
    }
}

/// An end tag token made by the tree builder itself.
fn tok_end<'a>(tag: Tag) -> Tok<'a> {
    Tok::End(Cow::Borrowed(tag.name()), tag)
}
