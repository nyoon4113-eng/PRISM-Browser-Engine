// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Measures how much memory a page takes as a Tiny DOM, against the same
//! page stored the usual way: one object per node, linked by pointers.
//!
//! Set `PRISM_PAGE` to a saved HTML page (CI uses a Wikipedia article);
//! without it, a made-up article of similar shape is used.

use prism_dom::{Dom, NodeId, NodeKind};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::RefCell;
use std::hint::black_box;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

/// Counts the bytes in use, so both pages are measured the same way.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is passed unchanged to the system allocator, so its
// rules hold; the counter only records sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size(), Relaxed);
        // SAFETY: same layout the caller gave us.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        // SAFETY: `ptr` came from `alloc` above with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(new_size, Relaxed);
        LIVE.fetch_sub(layout.size(), Relaxed);
        // SAFETY: `ptr` came from `alloc` above with this layout.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The usual way: every node its own object, every string its own copy.
struct Node {
    name: String,
    attrs: Vec<(String, String)>,
    parent: Weak<RefCell<Node>>,
    children: Vec<Rc<RefCell<Node>>>,
}

fn usual(dom: &Dom, node: NodeId, parent: Weak<RefCell<Node>>) -> Rc<RefCell<Node>> {
    let me = Rc::new(RefCell::new(Node {
        name: dom.name(node).to_owned(),
        attrs: dom
            .attrs(node)
            .map(|(n, v)| (n.to_owned(), v.to_owned()))
            .collect(),
        parent,
        children: Vec::new(),
    }));
    let children = dom
        .children(node)
        .map(|c| usual(dom, c, Rc::downgrade(&me)))
        .collect();
    me.borrow_mut().children = children;
    me
}

/// Text bytes in the usual tree, reading every field, to check that it
/// holds the same page as the Tiny DOM.
fn text_bytes(node: &Rc<RefCell<Node>>) -> usize {
    let n = node.borrow();
    let own = n.name.len()
        + n.attrs
            .iter()
            .map(|(a, v)| a.len() + v.len())
            .sum::<usize>();
    let children = n.children.iter().map(|c| {
        assert!(Rc::ptr_eq(
            &c.borrow().parent.upgrade().expect("parent"),
            node
        ));
        text_bytes(c)
    });
    own + children.sum::<usize>()
}

/// A made-up article: navigation, headings, paragraphs with links, and a
/// references list, about the size of a long Wikipedia page.
fn made_up_page() -> String {
    let mut html = String::from("<!DOCTYPE html><html><head><title>Article</title></head><body>");
    for i in 0..200 {
        html += &format!(r#"<li class="nav-item"><a href="/wiki/Topic_{i}">Topic {i}</a></li>"#);
    }
    for s in 0..40 {
        html +=
            &format!(r#"<h2><span class="mw-headline" id="Section_{s}">Section {s}</span></h2>"#);
        for p in 0..8 {
            html += &format!(
                r##"<p>Paragraph {p} of section {s} explains one idea at length, with <a href="/wiki/Link_{s}_{p}" title="Link">a link</a> and a note.<sup class="reference"><a href="#cite-{p}">[{p}]</a></sup></p>"##
            );
        }
    }
    html + "</body></html>"
}

fn main() {
    let (source, html) = match std::env::var("PRISM_PAGE") {
        Ok(path) => match std::fs::read_to_string(&path) {
            Ok(html) => (path, html),
            Err(e) => panic!("could not read PRISM_PAGE {path}: {e}"),
        },
        Err(_) => ("a made-up article".to_owned(), made_up_page()),
    };

    let before = LIVE.load(Relaxed);
    let started = Instant::now();
    let dom = Dom::from_html(&html);
    let load_ms = started.elapsed().as_secs_f64() * 1e3;
    let tiny = LIVE.load(Relaxed) - before;

    let before = LIVE.load(Relaxed);
    let tree = usual(&dom, Dom::ROOT, Weak::new());
    let usual_bytes = LIVE.load(Relaxed) - before;
    let same = std::iter::once(Dom::ROOT)
        .chain(dom.descendants(Dom::ROOT))
        .map(|n| dom.name(n).len() + dom.attrs(n).map(|(a, v)| a.len() + v.len()).sum::<usize>());
    assert_eq!(black_box(text_bytes(&tree)), same.sum::<usize>());

    let nodes = dom.node_count();
    let texts = dom
        .descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Text)
        .count();
    println!(
        "PRISM Tiny DOM memory: {source}, {} KB of HTML",
        html.len() / 1024
    );
    println!("nodes            {nodes} ({texts} text)");
    println!("distinct words   {}", dom.words().len());
    println!("loaded in        {load_ms:.1} ms");
    println!("usual objects    {:>8} KB", usual_bytes / 1024);
    println!(
        "Tiny DOM         {:>8} KB   {:.1}x smaller",
        tiny / 1024,
        usual_bytes as f64 / tiny as f64
    );
    assert!(tiny < usual_bytes, "the Tiny DOM should take less memory");

    // Change tracking: edit a few elements, then see how much a style pass
    // has to look at.
    let mut dom = dom;
    let edited: Vec<NodeId> = dom
        .descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element)
        .step_by(97)
        .take(20)
        .collect();
    for &node in &edited {
        dom.set_attr(node, "class", "edited");
    }
    let mut restyle = 0;
    dom.for_each_stale(prism_dom::STYLE, |_| restyle += 1);
    println!(
        "after {} edits, a style pass restyles {restyle} of {nodes} nodes",
        edited.len()
    );
    assert_eq!(restyle, edited.len());
}
