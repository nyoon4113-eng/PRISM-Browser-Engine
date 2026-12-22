// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The HTML turbo pack: read a page, then hand it to the host without
//! copying.

use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use prism_core::{Beam, Kind, Mode, Priority, Router};
use prism_dom::{Dom, Namespace, NodeId, NodeKind};

/// Reads a page the way the HTML standard says, broken markup included,
/// as a reader that runs no scripts does: `<noscript>` holds markup.
pub fn read(html: &str) -> Dom {
    Dom::from_html(html)
}

/// Reads a page as a browser with scripts on does: `<noscript>` holds
/// plain text.
pub fn read_with_scripts(html: &str) -> Dom {
    Dom::from_html_scripting(html, true)
}

/// What the host does with each part of the page. Every method has an
/// empty default, so a host writes only the ones it needs. Each `&str` is
/// borrowed from the page, so nothing is copied unless the host keeps it.
pub trait Visit {
    /// An element starts. Its children come next, then [`Visit::close`].
    fn open(&mut self, _el: Element<'_>) {}
    /// An element ends.
    fn close(&mut self, _el: Element<'_>) {}
    fn text(&mut self, _text: &str) {}
    fn comment(&mut self, _text: &str) {}
    fn doctype(&mut self, _name: &str, _public: Option<&str>, _system: Option<&str>) {}
}

/// An element, as the host sees it during [`walk`]: a node number and a
/// view into the page's tables.
#[derive(Clone, Copy)]
pub struct Element<'a> {
    dom: &'a Dom,
    node: NodeId,
}

impl<'a> Element<'a> {
    /// The element's number in the page, to look it up again later.
    pub fn node(self) -> NodeId {
        self.node
    }

    /// The tag name, in lower case for HTML elements.
    pub fn name(self) -> &'a str {
        self.dom.name(self.node)
    }

    pub fn namespace(self) -> Namespace {
        self.dom.namespace(self.node)
    }

    pub fn attr(self, name: &str) -> Option<&'a str> {
        self.dom.attr(self.node, name)
    }

    /// Every attribute as a name and value, in the order the page gave.
    pub fn attrs(self) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        self.dom.attrs(self.node)
    }

    /// A `<template>`'s contents, which [`walk`] does not enter: walk
    /// them on their own when needed.
    pub fn template_content(self) -> Option<NodeId> {
        self.dom.template_content(self.node)
    }
}

/// Hands every node inside `from` to `visit`, in page order. It follows
/// the tree's links with no stack and no recursion, so a deep page costs
/// no more than a flat one.
pub fn walk(dom: &Dom, from: NodeId, visit: &mut impl Visit) {
    let mut at = match dom.first_child(from) {
        Some(first) => first,
        None => return,
    };
    loop {
        match dom.kind(at) {
            NodeKind::Element => {
                visit.open(Element { dom, node: at });
                if let Some(child) = dom.first_child(at) {
                    at = child;
                    continue;
                }
                visit.close(Element { dom, node: at });
            }
            NodeKind::Text => visit.text(dom.name(at)),
            NodeKind::Comment => visit.comment(dom.name(at)),
            NodeKind::Doctype => {
                let (public, system) = dom.doctype_ids(at);
                visit.doctype(dom.name(at), public, system);
            }
            NodeKind::Document | NodeKind::Fragment | NodeKind::ProcessingInstruction => {}
        }
        // Move to the next sibling, closing each element on the way up.
        loop {
            if let Some(next) = dom.next_sibling(at) {
                at = next;
                break;
            }
            match dom.parent(at) {
                Some(up) if up != from => {
                    at = up;
                    visit.close(Element { dom, node: at });
                }
                _ => return,
            }
        }
    }
}

/// How many of each kind of node a page holds: a quick check that two
/// readers built the same tree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub elements: u32,
    pub texts: u32,
    pub comments: u32,
    /// Bytes of text in text nodes.
    pub text_bytes: u64,
}

impl Visit for Counts {
    fn open(&mut self, _el: Element<'_>) {
        self.elements += 1;
    }
    fn text(&mut self, text: &str) {
        self.texts += 1;
        self.text_bytes += text.len() as u64;
    }
    fn comment(&mut self, _text: &str) {
        self.comments += 1;
    }
}

/// Counts the nodes of a page, templates' contents included.
pub fn count(dom: &Dom) -> Counts {
    struct Deep<'a> {
        dom: &'a Dom,
        counts: Counts,
        templates: Vec<NodeId>,
    }
    impl Visit for Deep<'_> {
        fn open(&mut self, el: Element<'_>) {
            self.counts.open(el);
            self.templates.extend(el.template_content());
        }
        fn text(&mut self, text: &str) {
            self.counts.text(text);
        }
        fn comment(&mut self, text: &str) {
            self.counts.comment(text);
        }
    }
    let mut deep = Deep {
        dom,
        counts: Counts::default(),
        templates: Vec::new(),
    };
    walk(dom, Dom::ROOT, &mut deep);
    while let Some(content) = deep.templates.pop() {
        let dom = deep.dom;
        walk(dom, content, &mut deep);
    }
    deep.counts
}

/// Reads many pages at once: frames, tabs, or pages fetched ahead. Reading
/// one page is a single pass the HTML standard keeps in order, so the
/// speed-up comes from reading different pages on different cores. The
/// Beam Router times both ways on this computer and keeps to one core
/// when spreading out does not pay.
pub struct Batch {
    router: Router,
    slots: Arc<Slots>,
}

#[derive(Default)]
struct Slots {
    pages: Mutex<Arc<Vec<Arc<str>>>>,
    out: Mutex<Vec<Option<Dom>>>,
}

/// Takes a lock even if a beam panicked while holding it: the slots are
/// refilled on every read, so a half-written one does no harm.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Slots {
    fn run(&self, items: Range<u32>) {
        let pages = lock(&self.pages).clone();
        let read: Vec<(usize, Dom)> = items
            .map(|i| (i as usize, Dom::from_html(&pages[i as usize])))
            .collect();
        let mut out = lock(&self.out);
        for (i, dom) in read {
            out[i] = Some(dom);
        }
    }
}

impl Default for Batch {
    fn default() -> Self {
        Self::new()
    }
}

impl Batch {
    /// A batch reader on this computer's cores, with the router settings
    /// Calibrate saved here, if any.
    pub fn new() -> Self {
        let slots = Arc::new(Slots::default());
        let run = slots.clone();
        let kinds = vec![Kind {
            name: "read html",
            // A typical page takes about a millisecond to read.
            guess_ns: 1_000_000.0,
            gpu: false,
            run: Arc::new(move |items| run.run(items)),
            simd: None,
        }];
        Self {
            router: Router::new(kinds),
            slots,
        }
    }

    /// The router, to read its settings or force a mode when measuring.
    pub fn router_mut(&mut self) -> &mut Router {
        &mut self.router
    }

    /// Reads every page and gives the trees back in the same order, with
    /// the mode the router chose. The pages are shared, not copied.
    pub fn read(&mut self, pages: &[Arc<str>]) -> (Vec<Dom>, Mode) {
        if pages.is_empty() {
            return (Vec::new(), Mode::One);
        }
        let weight = pages.iter().map(|p| p.len()).sum::<usize>() / 1024;
        *lock(&self.slots.pages) = Arc::new(pages.to_vec());
        *lock(&self.slots.out) = (0..pages.len()).map(|_| None).collect();
        let beam = Beam::new(0, Priority::Now, 0..pages.len() as u32);
        let mode = self.router.run(beam, weight.max(1) as u32);
        *lock(&self.slots.pages) = Arc::default();
        let out = std::mem::take(&mut *lock(&self.slots.out));
        let doms = out
            .into_iter()
            .zip(pages)
            // A page whose beam failed is read again here, so the caller
            // always gets every tree.
            .map(|(dom, page)| dom.unwrap_or_else(|| Dom::from_html(page)))
            .collect();
        (doms, mode)
    }
}
