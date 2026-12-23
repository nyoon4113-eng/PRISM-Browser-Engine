// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Forms and buttons: the text boxes a person can type in, the things they
//! can press, and sending what they typed.
//!
//! The engine keeps what was typed in each box's `value` and knows where
//! the boxes are. The window around it draws the text and the cursor over
//! them, with whatever it types with. Forms are sent by address (`GET`),
//! as searches are; `POST` forms are not sent yet.

use crate::{Engine, Event};
use prism_dom::{Dom, NodeId, NodeKind};
use prism_net::Url;

/// A box on the page a person can type in.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// Its row in the Tiny DOM.
    pub node: u32,
    /// Where it is on the page: x, y, width, height in CSS pixels.
    pub rect: [f32; 4],
    /// The room the page leaves before and after the words, borders
    /// included.
    pub pad: [f32; 2],
    /// `text`, `search`, `password`, `textarea` and so on.
    pub kind: String,
    pub value: String,
    /// The words an empty box shows.
    pub hint: String,
}

/// A link or a button on the page.
#[derive(Debug, Clone, PartialEq)]
pub struct Press {
    /// Where it is on the page: x, y, width, height in CSS pixels.
    pub rect: [f32; 4],
    /// The words on it, or its label.
    pub text: String,
    /// Where a link leads, as written. Empty for a button.
    pub link: String,
    /// Pressing it sends a form.
    pub sends: bool,
}

/// What a control's `type` attribute means, in small letters.
fn kind(dom: &Dom, n: NodeId) -> String {
    match (dom.name(n), dom.attr(n, "type")) {
        ("textarea", _) => "textarea".into(),
        (_, Some(t)) => t.trim().to_ascii_lowercase(),
        ("button", None) => "submit".into(),
        (_, None) => "text".into(),
    }
}

/// Whether a person types into this element.
fn typed_in(dom: &Dom, n: NodeId) -> bool {
    const NOT_TEXT: &[&str] = &[
        "hidden", "checkbox", "radio", "submit", "button", "reset", "image", "file", "range",
        "color",
    ];
    let name = dom.name(n);
    (name == "textarea" || name == "input" && !NOT_TEXT.contains(&kind(dom, n).as_str()))
        && dom.attr(n, "disabled").is_none()
        && dom.attr(n, "readonly").is_none()
}

/// What is in a text box: what was typed, or what the page put there.
fn value(dom: &Dom, n: NodeId) -> String {
    match dom.attr(n, "value") {
        Some(v) => v.to_owned(),
        None if dom.name(n) == "textarea" => dom.text_content(n),
        None => String::new(),
    }
}

/// The form a control belongs to: the one its `form` names, or the one
/// around it.
fn form_of(dom: &Dom, n: NodeId) -> Option<NodeId> {
    let form = match dom.attr(n, "form") {
        Some(id) => dom.element_by_id(id),
        None => std::iter::successors(dom.parent(n), |&n| dom.parent(n))
            .find(|&n| dom.name(n) == "form"),
    };
    form.filter(|&f| dom.name(f) == "form")
}

/// The names and values a form sends. Of its buttons, only `by`, the one
/// that was pressed, counts.
fn entries(dom: &Dom, form: NodeId, by: Option<NodeId>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for n in dom.descendants(Dom::ROOT) {
        if dom.kind(n) != NodeKind::Element
            || !matches!(dom.name(n), "input" | "textarea" | "select" | "button")
            || dom.attr(n, "disabled").is_some()
            || form_of(dom, n) != Some(form)
        {
            continue;
        }
        let Some(name) = dom.attr(n, "name").filter(|n| !n.is_empty()) else {
            continue;
        };
        let value = if dom.name(n) == "select" {
            let option = |o: &NodeId| dom.name(*o) == "option";
            let chosen = dom
                .descendants(n)
                .filter(option)
                .find(|&o| dom.attr(o, "selected").is_some())
                .or_else(|| dom.descendants(n).find(option));
            let Some(o) = chosen else { continue };
            let text = || dom.text_content(o).trim().to_owned();
            dom.attr(o, "value").map_or_else(text, str::to_owned)
        } else {
            match kind(dom, n).as_str() {
                "checkbox" | "radio" if dom.attr(n, "checked").is_none() => continue,
                "checkbox" | "radio" => dom.attr(n, "value").unwrap_or("on").to_owned(),
                "submit" if by != Some(n) => continue,
                "button" | "reset" | "image" | "file" => continue,
                _ => value(dom, n),
            }
        };
        out.push((name.to_owned(), value));
    }
    out
}

/// Whether pressing this element sends its form.
pub(crate) fn sends(dom: &Dom, n: NodeId) -> bool {
    dom.attr(n, "disabled").is_none()
        && match dom.name(n) {
            "button" => !matches!(kind(dom, n).as_str(), "button" | "reset"),
            "input" => matches!(kind(dom, n).as_str(), "submit" | "image"),
            _ => false,
        }
}

impl Engine {
    /// The page's text boxes that show, top layer first: one that is
    /// covered or cut off is left out.
    pub fn fields(&mut self) -> Vec<Field> {
        let mut doc = self.doc.borrow_mut();
        doc.lay_out();
        let (dom, Some(page)) = (&doc.dom, doc.page.as_ref()) else {
            return Vec::new();
        };
        let all = dom.descendants(Dom::ROOT);
        all.filter(|&n| dom.kind(n) == NodeKind::Element && typed_in(dom, n))
            .filter_map(|n| {
                let rect @ [x, y, w, h] = page.rect(n)?;
                let top = page.node_at(x + w / 2.0, y + h / 2.0, 0.0)?;
                let o = page.out_of(n)?;
                let side = |i: usize| o.border[i] + o.padding[i];
                (w >= 8.0 && h >= 8.0 && top == n).then(|| Field {
                    node: n.index() as u32,
                    rect,
                    pad: [side(3), side(1)],
                    kind: kind(dom, n),
                    value: value(dom, n),
                    hint: dom.attr(n, "placeholder").unwrap_or("").to_owned(),
                })
            })
            .collect()
    }

    /// The links and buttons on the page that show and have words, in the
    /// page's order: the first `most` of them.
    pub fn presses(&mut self, most: usize) -> Vec<Press> {
        let mut doc = self.doc.borrow_mut();
        doc.lay_out();
        let (dom, Some(page)) = (&doc.dom, doc.page.as_ref()) else {
            return Vec::new();
        };
        let press = |n: NodeId| {
            let name = dom.name(n);
            let link = dom.attr(n, "href").filter(|_| name == "a");
            let sends = sends(dom, n);
            let button = sends || matches!(name, "button" | "summary");
            if link.is_none() && !button {
                return None;
            }
            let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            let own = [words(&dom.text_content(n))].into_iter();
            let named =
                ["aria-label", "value", "title"].map(|a| words(dom.attr(n, a).unwrap_or("")));
            let text = own.chain(named).find(|t| !t.is_empty())?;
            let rect @ [x, y, w, h] = page.rect(n)?;
            let top = page.node_at(x + w / 2.0, y + h / 2.0, 0.0)?;
            let shows = std::iter::successors(Some(top), |&t| dom.parent(t)).any(|t| t == n);
            shows.then(|| Press {
                rect,
                text,
                link: link.unwrap_or("").to_owned(),
                sends,
            })
        };
        dom.descendants(Dom::ROOT)
            .filter(|&n| dom.kind(n) == NodeKind::Element)
            .filter_map(press)
            .take(most)
            .collect()
    }

    /// Puts what a person typed in a text box, and tells the page. Does
    /// nothing if `node` is not a text box.
    pub fn type_in(&mut self, node: u32, text: &str) {
        {
            let dom = &mut self.doc.borrow_mut().dom;
            let Some(n) = dom.node_at(node).filter(|&n| typed_in(dom, n)) else {
                return;
            };
            dom.set_attr(n, "value", text);
        }
        if let Some(script) = &mut self.script {
            script.event(&Event::new("input", Some(node), true));
        }
    }

    /// Sends the form around `node`, as Enter in a text box or a press of
    /// its button does. Gives the address to open next, unless the page
    /// said no, there is no form, or it is one PRISM cannot send yet.
    pub fn send_form(&mut self, node: u32) -> Option<Url> {
        let (by, form) = {
            let doc = self.doc.borrow();
            let n = doc.dom.node_at(node)?;
            (n, form_of(&doc.dom, n)?)
        };
        if let Some(script) = &mut self.script
            && !script.event(&Event::new("submit", Some(form.index() as u32), true))
        {
            return None;
        }
        let doc = self.doc.borrow();
        let (dom, here) = (&doc.dom, doc.url.as_ref()?);
        let own = |name: &str, over: &str| {
            let by = sends(dom, by).then(|| dom.attr(by, over)).flatten();
            by.or_else(|| dom.attr(form, name)).unwrap_or("").trim()
        };
        let method = own("method", "formmethod");
        if !method.is_empty() && !method.eq_ignore_ascii_case("get") {
            return None;
        }
        let mut to = match own("action", "formaction") {
            "" => here.clone(),
            action => prism_net::resolve(doc.base.as_ref()?, action)?,
        };
        to.set_fragment(None);
        to.query_pairs_mut()
            .clear()
            .extend_pairs(entries(dom, form, Some(by)));
        Some(to)
    }
}
