// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The HTML reader. It follows the HTML spec's parsing rules exactly, so
//! a broken page turns into the same tree in PRISM as in every browser.
//!
//! Reading happens in two parts that hand over one token at a time:
//!
//! - **The tokenizer** (`token`) cuts the page into tags, text, comments
//!   and doctypes, and decodes character references like `&amp;`.
//! - **The tree builder** (`tree`) puts tokens into the Tiny DOM, adding
//!   left-out elements (`<html>`, `<tbody>`...), closing elements that the
//!   page forgot to close, and untangling overlapping tags.
//!
//! PRISM reads pages with scripting off unless asked: `<noscript>` holds
//! markup, as in a browser with JavaScript disabled.

mod quirks;
mod tags;
mod token;
mod tree;

use crate::dom::{Dom, Namespace, NodeId};
use std::borrow::Cow;
use tree::Builder;

/// The spec turns every `\r\n` and lone `\r` into `\n` before reading.
fn newlines(html: &str) -> Cow<'_, str> {
    if html.as_bytes().contains(&b'\r') {
        Cow::Owned(html.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(html)
    }
}

pub(crate) fn load(html: &str, scripting: bool) -> Dom {
    let html = newlines(html);
    let mut b = Builder::new(&html);
    b.scripting = scripting;
    b.run();
    let quirks = b.quirks;
    let mut dom = b.dom;
    dom.set_quirks(quirks);
    dom.set_scripting(scripting);
    dom.shrink();
    dom
}

/// Reads `html` as the contents of a `context` element (as `innerHTML`
/// does), returning the DOM and the element whose children are the
/// result.
pub(crate) fn load_fragment(
    html: &str,
    context: &str,
    ns: Namespace,
    scripting: bool,
) -> (Dom, NodeId) {
    let html = newlines(html);
    let mut b = Builder::new(&html);
    b.scripting = scripting;
    let root = b.fragment(context, ns);
    b.run();
    let mut dom = b.dom;
    dom.shrink();
    (dom, root)
}
