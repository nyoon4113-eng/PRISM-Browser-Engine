// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Tiny DOM's tables, edits and change tracking.

use crate::words::{Atom, Words};

/// "No node", in the link columns.
const NONE: u32 = u32::MAX;

/// Change flag: the node's style must be worked out again.
pub const STYLE: u8 = 1;
/// Change flag: the node's box must be sized and placed again.
pub const LAYOUT: u8 = 2;
/// Change flag: the node's pixels must be drawn again.
pub const PAINT: u8 = 4;
/// Change flag: something inside this node changed.
pub const BELOW: u8 = 8;

/// The kinds of edit, and what each makes stale on the node it touches.
#[derive(Clone, Copy)]
enum Edit {
    /// Children added, removed or moved; also set on the moved node.
    Tree,
    /// An attribute set: class, id or style may now match other rules.
    Attr,
    /// Text replaced: same style, new size and pixels.
    Text,
}

const STALE: [u8; 3] = [
    STYLE | LAYOUT | PAINT,
    STYLE | LAYOUT | PAINT,
    LAYOUT | PAINT,
];

/// A node: its row number in every table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    Element,
    Text,
    /// `<!-- like this -->`: kept so scripts and tools see the whole page,
    /// skipped by style, layout and paint.
    Comment,
    /// `<!DOCTYPE html>`, the first child of the document.
    Doctype,
    /// A `<template>`'s contents: parsed, but not part of the page.
    Fragment,
    /// `<?target data>`: a note for tools, kept like a comment. The name is
    /// the target; [`Dom::pi_data`] gives the rest.
    ProcessingInstruction,
}

/// The family an element's tag belongs to. Almost every element is HTML,
/// so the others are kept in a short side table instead of a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Namespace {
    Html,
    Svg,
    MathMl,
}

/// One row of the tree column: 20 bytes, all row numbers.
#[derive(Debug, Clone, Copy)]
struct Links {
    parent: u32,
    first: u32,
    last: u32,
    prev: u32,
    next: u32,
}

const UNLINKED: Links = Links {
    parent: NONE,
    first: NONE,
    last: NONE,
    prev: NONE,
    next: NONE,
};

/// A page, stored as tables with one row per node.
///
/// Rows are never reused: a removed node keeps its row until the page is
/// dropped, and dropping the `Dom` frees the whole page at once.
#[derive(Debug)]
pub struct Dom {
    words: Words,
    kind: Vec<NodeKind>,
    links: Vec<Links>,
    /// An element's tag name, a text node's text, or `#document`.
    name: Vec<Atom>,
    /// An element's attributes: where its run starts in `attr_list`, and
    /// how many there are.
    attrs: Vec<(u32, u32)>,
    /// Attribute name and value pairs, each element's in one run.
    attr_list: Vec<(Atom, Atom)>,
    /// An element's `id`, if it has one, kept apart for style matching.
    ids: Vec<Option<Atom>>,
    /// An element's classes, split once: where its run starts in
    /// `class_list`, and how many there are.
    classes: Vec<(u32, u32)>,
    class_list: Vec<Atom>,
    /// The style column: the number of each node's computed style record.
    /// Many nodes can share one record; the records themselves are kept by
    /// the style stage (`prism-css`).
    style: Vec<u32>,
    /// Change flags per node: [`STYLE`], [`LAYOUT`], [`PAINT`], [`BELOW`].
    dirty: Vec<u8>,
    /// What the mouse and the keyboard are doing to elements, for those they
    /// do something to, in the order of their numbers.
    states: Vec<(NodeId, u8)>,
    /// Nodes with their own change flags, in the order they first changed.
    changed: Vec<NodeId>,
    /// The page had no `<!DOCTYPE>`, so it is drawn the old way (quirks
    /// mode).
    quirks: bool,
    /// Read as a browser with scripts on does (see
    /// [`Dom::from_html_scripting`]).
    scripting: bool,
    /// Rare things, in side tables sorted by node so a lookup is a binary
    /// search, and pages without them pay nothing: SVG and MathML
    /// elements, each `<template>`'s contents, and the doctype's public
    /// and system ids (or a processing instruction's data, as the first).
    foreign: Vec<(NodeId, Namespace)>,
    templates: Vec<(NodeId, NodeId)>,
    /// What was fetched for an element, like a `<link>`'s style sheet.
    loaded: Vec<(NodeId, Box<str>)>,
    doctype_ids: Vec<(NodeId, Option<Atom>, Option<Atom>)>,
}

impl Default for Dom {
    fn default() -> Self {
        Self::new()
    }
}

impl Dom {
    /// The document node every page starts with.
    pub const ROOT: NodeId = NodeId(0);

    pub fn new() -> Self {
        let mut dom = Self {
            words: Words::default(),
            kind: Vec::new(),
            links: Vec::new(),
            name: Vec::new(),
            attrs: Vec::new(),
            attr_list: Vec::new(),
            ids: Vec::new(),
            classes: Vec::new(),
            class_list: Vec::new(),
            style: Vec::new(),
            dirty: Vec::new(),
            states: Vec::new(),
            changed: Vec::new(),
            quirks: false,
            scripting: false,
            foreign: Vec::new(),
            templates: Vec::new(),
            loaded: Vec::new(),
            doctype_ids: Vec::new(),
        };
        dom.add(NodeKind::Document, "#document");
        dom
    }

    /// Reads an HTML page. See the `html` module for what it understands.
    pub fn from_html(html: &str) -> Self {
        crate::html::load(html, false)
    }

    /// Reads an HTML page as a browser with scripts on or off would: with
    /// scripts on, `<noscript>` holds plain text.
    pub fn from_html_scripting(html: &str, scripting: bool) -> Self {
        crate::html::load(html, scripting)
    }

    /// Reads `html` as the contents of a `context` element, the way
    /// `innerHTML` does: `<td>` text is read as table cell contents, for
    /// example. Returns the page and the element holding the result.
    pub fn from_html_fragment(
        html: &str,
        context: &str,
        namespace: Namespace,
        scripting: bool,
    ) -> (Self, NodeId) {
        crate::html::load_fragment(html, context, namespace, scripting)
    }

    // Reading.

    /// Whether the page had no `<!DOCTYPE>` and is drawn the old way
    /// (quirks mode).
    pub fn quirks(&self) -> bool {
        self.quirks
    }

    /// Whether the page was read with scripts on, so `<noscript>` is not
    /// shown.
    pub fn scripting(&self) -> bool {
        self.scripting
    }

    pub(crate) fn set_scripting(&mut self, scripting: bool) {
        self.scripting = scripting;
    }

    pub fn set_quirks(&mut self, quirks: bool) {
        self.quirks = quirks;
    }

    /// Every node ever made, including removed ones.
    pub fn node_count(&self) -> usize {
        self.kind.len()
    }

    pub fn words(&self) -> &Words {
        &self.words
    }

    pub fn kind(&self, node: NodeId) -> NodeKind {
        self.kind[node.index()]
    }

    /// An element's tag name, a text node's or comment's text, a
    /// doctype's name, `#document` or `#document-fragment`.
    #[inline]
    pub fn name(&self, node: NodeId) -> &str {
        self.words.get(self.name[node.index()])
    }

    /// The `<html>` element: the document's first element child.
    pub fn document_element(&self) -> Option<NodeId> {
        self.children(Self::ROOT)
            .find(|&n| self.kind(n) == NodeKind::Element)
    }

    /// Whether an element is HTML, SVG or MathML.
    pub fn namespace(&self, node: NodeId) -> Namespace {
        match self.foreign.binary_search_by_key(&node, |e| e.0) {
            Ok(i) => self.foreign[i].1,
            Err(_) => Namespace::Html,
        }
    }

    /// A `<template>`'s contents, which are not its children.
    pub fn template_content(&self, node: NodeId) -> Option<NodeId> {
        let i = self.templates.binary_search_by_key(&node, |e| e.0).ok()?;
        Some(self.templates[i].1)
    }

    /// A processing instruction's data, after its target.
    pub fn pi_data(&self, node: NodeId) -> &str {
        self.doctype_ids(node).0.unwrap_or("")
    }

    /// A doctype's public and system ids, each `None` when not given.
    pub fn doctype_ids(&self, node: NodeId) -> (Option<&str>, Option<&str>) {
        match self.doctype_ids.binary_search_by_key(&node, |e| e.0) {
            Ok(i) => {
                let (_, public, system) = self.doctype_ids[i];
                (
                    public.map(|a| self.words.get(a)),
                    system.map(|a| self.words.get(a)),
                )
            }
            Err(_) => (None, None),
        }
    }

    pub fn parent(&self, node: NodeId) -> Option<NodeId> {
        some(self.links[node.index()].parent)
    }

    pub fn first_child(&self, node: NodeId) -> Option<NodeId> {
        some(self.links[node.index()].first)
    }

    pub fn last_child(&self, node: NodeId) -> Option<NodeId> {
        some(self.links[node.index()].last)
    }

    pub fn prev_sibling(&self, node: NodeId) -> Option<NodeId> {
        some(self.links[node.index()].prev)
    }

    pub fn next_sibling(&self, node: NodeId) -> Option<NodeId> {
        some(self.links[node.index()].next)
    }

    pub fn children(&self, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.first_child(node), |&c| self.next_sibling(c))
    }

    /// Every node inside `node`, in document order.
    pub fn descendants(&self, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut next = self.first_child(node);
        std::iter::from_fn(move || {
            let at = next?;
            next = self.first_child(at).or_else(|| {
                let mut up = at;
                loop {
                    if up == node {
                        return None;
                    }
                    if let Some(sibling) = self.next_sibling(up) {
                        return Some(sibling);
                    }
                    up = self.parent(up)?;
                }
            });
            Some(at)
        })
    }

    /// The node in row `index`, if the page has that many rows. Code that
    /// keeps nodes as plain numbers, like a script engine, turns them back
    /// into nodes with this.
    pub fn node_at(&self, index: u32) -> Option<NodeId> {
        ((index as usize) < self.kind.len()).then_some(NodeId(index))
    }

    /// The first element in the page, in document order, whose `id` is `id`.
    /// It reads the id column straight through, which is much faster than
    /// walking the tree; only a page with the same id twice is walked, to
    /// find the first in document order.
    pub fn element_by_id(&self, id: &str) -> Option<NodeId> {
        let id = Some(self.words.find(id)?);
        let mut found = (0..self.ids.len() as u32)
            .map(NodeId)
            .filter(|n| self.ids[n.index()] == id && self.in_page(*n));
        let first = found.next()?;
        if found.next().is_none() {
            return Some(first);
        }
        self.descendants(Self::ROOT)
            .find(|n| self.ids[n.index()] == id)
    }

    /// Whether `node` is in the page: the document is above it.
    fn in_page(&self, mut node: NodeId) -> bool {
        while let Some(up) = self.parent(node) {
            node = up;
        }
        node == Self::ROOT
    }

    pub fn attr(&self, node: NodeId, name: &str) -> Option<&str> {
        // A node has few attributes, so comparing names is quicker than
        // looking the name up among the page's words.
        let value = self
            .attr_run(node)
            .iter()
            .find(|a| self.words.get(a.0) == name)?
            .1;
        Some(self.words.get(value))
    }

    /// [`Dom::name`] as its atom in [`Dom::words`], which is quicker to
    /// compare than the text.
    pub fn name_atom(&self, node: NodeId) -> Atom {
        self.name[node.index()]
    }

    /// [`Dom::attrs`] as atoms in [`Dom::words`]: name and value pairs.
    pub fn attr_atoms(&self, node: NodeId) -> &[(Atom, Atom)] {
        self.attr_run(node)
    }

    /// The element's `id`, if it has one.
    pub fn id(&self, node: NodeId) -> Option<&str> {
        self.ids[node.index()].map(|a| self.words.get(a))
    }

    /// [`Dom::id`] as its atom.
    pub fn id_atom(&self, node: NodeId) -> Option<Atom> {
        self.ids[node.index()]
    }

    /// [`Dom::classes`] as their atoms.
    pub fn class_atoms(&self, node: NodeId) -> &[Atom] {
        let (start, len) = self.classes[node.index()];
        &self.class_list[start as usize..(start + len) as usize]
    }

    /// The element's classes, in the order of its `class` attribute.
    pub fn classes(&self, node: NodeId) -> impl Iterator<Item = &str> + '_ {
        let (start, len) = self.classes[node.index()];
        self.class_list[start as usize..(start + len) as usize]
            .iter()
            .map(|&a| self.words.get(a))
    }

    pub fn attrs(&self, node: NodeId) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.attr_run(node)
            .iter()
            .map(|&(name, value)| (self.words.get(name), self.words.get(value)))
    }

    /// The number of the node's style record, once the style stage has
    /// worked it out.
    pub fn style(&self, node: NodeId) -> Option<u32> {
        let id = self.style[node.index()];
        (id != NONE).then_some(id)
    }

    /// Sets the node's style record. This is the style stage writing its
    /// result, not an edit, so it is not tracked.
    pub fn set_style(&mut self, node: NodeId, style: u32) {
        self.style[node.index()] = style;
    }

    /// Takes away the node's style record, as for a node the style stage
    /// skipped (like one inside `display: none`). Not tracked either.
    pub fn clear_style(&mut self, node: NodeId) {
        self.style[node.index()] = NONE;
    }

    // Building. A new node is not part of the page, and not tracked,
    // until it is inserted.

    pub fn create_element(&mut self, tag: &str) -> NodeId {
        self.add(NodeKind::Element, tag)
    }

    /// An SVG or MathML element (or an HTML one, same as
    /// [`Dom::create_element`]).
    pub fn create_element_ns(&mut self, tag: &str, namespace: Namespace) -> NodeId {
        let node = self.add(NodeKind::Element, tag);
        if namespace != Namespace::Html {
            self.foreign.push((node, namespace));
        }
        node
    }

    pub fn create_text(&mut self, text: &str) -> NodeId {
        self.add(NodeKind::Text, text)
    }

    pub fn create_comment(&mut self, text: &str) -> NodeId {
        self.add(NodeKind::Comment, text)
    }

    pub fn create_pi(&mut self, target: &str, data: &str) -> NodeId {
        let node = self.add(NodeKind::ProcessingInstruction, target);
        let data = self.words.add(data);
        self.doctype_ids.push((node, Some(data), None));
        node
    }

    pub fn create_doctype(
        &mut self,
        name: &str,
        public: Option<&str>,
        system: Option<&str>,
    ) -> NodeId {
        let node = self.add(NodeKind::Doctype, name);
        if public.is_some() || system.is_some() {
            let atom = |w: &mut Words, s: Option<&str>| s.map(|s| w.add(s));
            let public = atom(&mut self.words, public);
            let system = atom(&mut self.words, system);
            self.doctype_ids.push((node, public, system));
        }
        node
    }

    /// A fragment: a holder for nodes that are outside the page.
    pub fn create_fragment(&mut self) -> NodeId {
        self.add(NodeKind::Fragment, "#document-fragment")
    }

    /// A `<template>` element, with an empty fragment for its contents.
    pub fn create_template(&mut self, namespace: Namespace) -> NodeId {
        let node = self.create_element_ns("template", namespace);
        let content = self.create_fragment();
        self.templates.push((node, content));
        node
    }

    // Editing. Every edit is tracked.

    /// Puts `child` into `parent` before `before`, or last. A child that is
    /// already in the page is moved.
    pub fn insert(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>) {
        if let Some(old) = self.parent(child) {
            self.unlink(child);
            self.mark(old, Edit::Tree);
        }
        self.link(parent, child, before);
        self.mark(parent, Edit::Tree);
        self.mark(child, Edit::Tree);
    }

    pub fn append(&mut self, parent: NodeId, child: NodeId) {
        self.insert(parent, child, None);
    }

    /// Takes `node`, with everything inside it, out of the page.
    pub fn remove(&mut self, node: NodeId) {
        if let Some(parent) = self.parent(node) {
            self.unlink(node);
            self.mark(parent, Edit::Tree);
        }
    }

    pub fn set_attr(&mut self, node: NodeId, name: &str, value: &str) {
        self.put_attr(node, name, value);
        self.mark(node, Edit::Attr);
    }

    /// What the mouse and the keyboard are doing to an element: bits that
    /// whoever sets them gives a meaning.
    pub fn state(&self, node: NodeId) -> u8 {
        let at = self.states.binary_search_by_key(&node, |s| s.0);
        at.map_or(0, |i| self.states[i].1)
    }

    /// Sets the states of all elements at once; those not in `states` have
    /// none. Gives the elements whose state is another now. They are not
    /// marked as changed: see [`Dom::touch`].
    pub fn set_states(&mut self, mut states: Vec<(NodeId, u8)>) -> Vec<NodeId> {
        states.sort_unstable();
        let old = std::mem::replace(&mut self.states, states);
        let was = |n: NodeId| old.iter().find(|s| s.0 == n).map_or(0, |s| s.1);
        let new = self.states.iter().filter(|s| was(s.0) != s.1).map(|s| s.0);
        let gone = old.iter().filter(|s| self.state(s.0) == 0).map(|s| s.0);
        new.chain(gone).collect()
    }

    /// Marks an element whose state changed as one to style again.
    pub fn touch(&mut self, node: NodeId) {
        self.mark(node, Edit::Attr);
    }

    /// The text fetched for an element, if there is any.
    pub fn loaded(&self, node: NodeId) -> Option<&str> {
        let at = self.loaded.binary_search_by_key(&node, |l| l.0).ok()?;
        Some(&self.loaded[at].1)
    }

    /// Keeps the text fetched for an element: a `<link>`'s style sheet, or
    /// a `<style>`'s with what it imports.
    pub fn set_loaded(&mut self, node: NodeId, text: &str) {
        match self.loaded.binary_search_by_key(&node, |l| l.0) {
            Ok(at) => self.loaded[at].1 = text.into(),
            Err(at) => self.loaded.insert(at, (node, text.into())),
        }
        self.mark(node, Edit::Attr);
    }

    /// Lets go of that text: the element's own counts again.
    pub fn drop_loaded(&mut self, node: NodeId) {
        if let Ok(at) = self.loaded.binary_search_by_key(&node, |l| l.0) {
            self.loaded.remove(at);
            self.mark(node, Edit::Attr);
        }
    }

    /// Takes the attribute `name` away, if `node` has it.
    pub fn remove_attr(&mut self, node: NodeId, name: &str) {
        let Some(atom) = self.words.find(name) else {
            return;
        };
        let (start, len) = self.attrs[node.index()];
        let run = start as usize..(start + len) as usize;
        let Some(at) = self.attr_list[run.clone()].iter().position(|a| a.0 == atom) else {
            return;
        };
        self.attr_list[run].copy_within(at + 1.., at);
        self.attrs[node.index()].1 -= 1;
        match name {
            "id" => self.ids[node.index()] = None,
            "class" => self.classes[node.index()] = (0, 0),
            _ => {}
        }
        self.mark(node, Edit::Attr);
    }

    pub fn set_text(&mut self, node: NodeId, text: &str) {
        assert!(
            matches!(self.kind(node), NodeKind::Text | NodeKind::Comment),
            "set_text needs a text node or a comment"
        );
        self.name[node.index()] = self.words.add(text);
        self.mark(node, Edit::Text);
    }

    // Change tracking.

    /// The node's change flags.
    pub fn dirty(&self, node: NodeId) -> u8 {
        self.dirty[node.index()]
    }

    /// Calls `f` on every node in the page whose flags include `flag`, in
    /// document order. Only parts of the tree marked [`BELOW`] are visited,
    /// so an unchanged page costs one look at the root.
    pub fn for_each_stale(&self, flag: u8, mut f: impl FnMut(NodeId)) {
        let mut todo = vec![Self::ROOT];
        while let Some(node) = todo.pop() {
            let dirty = self.dirty(node);
            if dirty & flag != 0 {
                f(node);
            }
            if dirty & BELOW != 0 {
                let at = todo.len();
                todo.extend(self.children(node));
                todo[at..].reverse();
            }
        }
    }

    /// Whether anything changed since [`Dom::take_changes`] was last called.
    pub fn changed(&self) -> bool {
        !self.changed.is_empty()
    }

    /// Returns the nodes changed since the last call, in the order they
    /// first changed, and clears every flag.
    pub fn take_changes(&mut self) -> Vec<NodeId> {
        let changed = std::mem::take(&mut self.changed);
        for &node in &changed {
            self.dirty[node.index()] = 0;
            let mut up = self.links[node.index()].parent;
            while up != NONE && self.dirty[up as usize] & BELOW != 0 {
                self.dirty[up as usize] &= !BELOW;
                up = self.links[up as usize].parent;
            }
        }
        changed
    }

    // Internals, also used by the HTML loader, which builds without tracking.

    fn add(&mut self, kind: NodeKind, name: &str) -> NodeId {
        let node = NodeId(self.kind.len() as u32);
        self.kind.push(kind);
        self.links.push(UNLINKED);
        self.name.push(self.words.add(name));
        self.attrs.push((self.attr_list.len() as u32, 0));
        self.ids.push(None);
        self.classes.push((0, 0));
        self.style.push(NONE);
        self.dirty.push(0);
        node
    }

    fn attr_run(&self, node: NodeId) -> &[(Atom, Atom)] {
        let (start, len) = self.attrs[node.index()];
        &self.attr_list[start as usize..(start + len) as usize]
    }

    /// Adds `more` to the end of a text node, untracked, while loading.
    pub(crate) fn extend_text(&mut self, node: NodeId, more: &str) {
        let text = format!("{}{more}", self.name(node));
        self.name[node.index()] = self.words.add(&text);
    }

    pub(crate) fn put_attr(&mut self, node: NodeId, name: &str, value: &str) {
        assert_eq!(
            self.kind(node),
            NodeKind::Element,
            "only elements have attributes"
        );
        match name {
            "id" => self.ids[node.index()] = Some(self.words.add(value)),
            "class" => {
                let start = self.class_list.len() as u32;
                for class in value.split_ascii_whitespace() {
                    let atom = self.words.add(class);
                    self.class_list.push(atom);
                }
                self.classes[node.index()] = (start, self.class_list.len() as u32 - start);
            }
            _ => {}
        }
        let (name, value) = (self.words.add(name), self.words.add(value));
        let (start, len) = self.attrs[node.index()];
        let run = start as usize..(start + len) as usize;
        if let Some(pair) = self.attr_list[run.clone()].iter_mut().find(|a| a.0 == name) {
            pair.1 = value;
            return;
        }
        // Grow the run in place if it is last; otherwise move it to the end.
        // The old slots stay unused until the page is dropped.
        if run.end != self.attr_list.len() {
            self.attrs[node.index()].0 = self.attr_list.len() as u32;
            self.attr_list.extend_from_within(run);
        }
        self.attr_list.push((name, value));
        self.attrs[node.index()].1 += 1;
    }

    pub(crate) fn link(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>) {
        assert!(
            self.parent(child).is_none(),
            "the child is still in the page"
        );
        // Only a node with children can hold `parent`, so a leaf skips the
        // walk up the tree.
        assert!(
            self.links[child.index()].first == NONE
                || std::iter::successors(Some(parent), |&p| self.parent(p)).all(|p| p != child),
            "a node cannot go inside itself"
        );
        let next = before.map_or(NONE, |b| b.0);
        let prev = match before {
            None => self.links[parent.index()].last,
            Some(b) => {
                assert_eq!(
                    self.parent(b),
                    Some(parent),
                    "`before` must be a child of `parent`"
                );
                self.links[b.index()].prev
            }
        };
        let row = &mut self.links[child.index()];
        (row.parent, row.prev, row.next) = (parent.0, prev, next);
        match some(prev) {
            None => self.links[parent.index()].first = child.0,
            Some(p) => self.links[p.index()].next = child.0,
        }
        match some(next) {
            None => self.links[parent.index()].last = child.0,
            Some(n) => self.links[n.index()].prev = child.0,
        }
    }

    /// Takes `node` out of its parent, if it has one, untracked, while
    /// loading.
    pub(crate) fn detach(&mut self, node: NodeId) {
        if self.parent(node).is_some() {
            self.unlink(node);
        }
    }

    fn unlink(&mut self, child: NodeId) {
        let Links {
            parent, prev, next, ..
        } = self.links[child.index()];
        match some(prev) {
            None => self.links[parent as usize].first = next,
            Some(p) => self.links[p.index()].next = next,
        }
        match some(next) {
            None => self.links[parent as usize].last = prev,
            Some(n) => self.links[n.index()].prev = prev,
        }
        let row = &mut self.links[child.index()];
        (row.parent, row.prev, row.next) = (NONE, NONE, NONE);
    }

    fn mark(&mut self, node: NodeId, edit: Edit) {
        let dirty = &mut self.dirty[node.index()];
        if *dirty & !BELOW == 0 {
            self.changed.push(node);
        }
        *dirty |= STALE[edit as usize];
        // Flag ancestors up to the first one that is flagged already.
        let mut up = self.links[node.index()].parent;
        while up != NONE && self.dirty[up as usize] & BELOW == 0 {
            self.dirty[up as usize] |= BELOW;
            up = self.links[up as usize].parent;
        }
    }

    /// Frees spare room in every table once a page is loaded.
    pub(crate) fn shrink(&mut self) {
        self.words.shrink();
        self.kind.shrink_to_fit();
        self.links.shrink_to_fit();
        self.name.shrink_to_fit();
        self.attrs.shrink_to_fit();
        self.attr_list.shrink_to_fit();
        self.ids.shrink_to_fit();
        self.classes.shrink_to_fit();
        self.class_list.shrink_to_fit();
        self.style.shrink_to_fit();
        self.dirty.shrink_to_fit();
        self.foreign.shrink_to_fit();
        self.templates.shrink_to_fit();
        self.doctype_ids.shrink_to_fit();
    }
}

fn some(row: u32) -> Option<NodeId> {
    (row != NONE).then_some(NodeId(row))
}
