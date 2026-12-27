// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Forms and buttons: the text boxes a person can type in, the things they
//! can press, and sending what they typed.
//!
//! The engine keeps what was typed in each box's `value` and knows where
//! the boxes are. The window around it draws the text and the cursor over
//! them, with whatever it types with. A form is sent by address (`GET`), as
//! searches are, or in a request's body (`POST`), as names and passwords
//! are; see [`Engine::take_form`].

use crate::{Engine, Event};
use prism_dom::{Dom, NodeId, NodeKind};
use prism_net::{Form, Url};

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
    /// What a `select` offers.
    pub options: Vec<String>,
    /// Which of them is chosen.
    pub chosen: usize,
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

/// The options of a `<select>`.
fn options(dom: &Dom, n: NodeId) -> Vec<NodeId> {
    let all = dom.descendants(n);
    all.filter(|&o| dom.kind(o) == NodeKind::Element && dom.name(o) == "option")
        .collect()
}

/// The chosen one: the last that is marked, or the first.
fn chosen(dom: &Dom, options: &[NodeId]) -> usize {
    let marked = |&o: &NodeId| dom.attr(o, "selected").is_some();
    options.iter().rposition(marked).unwrap_or(0)
}

/// What is in a text box: what was typed, or what the page put there.
fn value(dom: &Dom, n: NodeId) -> String {
    match dom.attr(n, "value") {
        Some(v) => v.to_owned(),
        None if dom.name(n) == "textarea" => dom.text_content(n),
        None => String::new(),
    }
}

/// Makes `text` all there is in `n`.
pub(crate) fn set_text(dom: &mut Dom, n: NodeId, text: &str) {
    while let Some(c) = dom.first_child(n) {
        dom.remove(c);
    }
    if !text.is_empty() {
        let made = dom.create_text(text);
        dom.append(n, made);
    }
}

/// Marks a radio button, and takes the mark off the others of its group.
pub(crate) fn pick(dom: &mut Dom, n: NodeId) {
    let name = dom.attr(n, "name").unwrap_or("").to_owned();
    let form = form_of(dom, n);
    let group: Vec<NodeId> = (dom.descendants(Dom::ROOT))
        .filter(|&o| {
            dom.kind(o) == NodeKind::Element
                && dom.name(o) == "input"
                && kind(dom, o) == "radio"
                && dom.attr(o, "name").unwrap_or("") == name
                && form_of(dom, o) == form
        })
        .collect();
    for o in group {
        match o == n {
            true => dom.set_attr(o, "checked", ""),
            false => dom.remove_attr(o, "checked"),
        }
    }
}

/// The control a `<label>` is for: the one it names, or the first in it.
pub(crate) fn labeled(dom: &Dom, label: NodeId) -> Option<NodeId> {
    match dom.attr(label, "for") {
        Some(id) => dom.element_by_id(id),
        None => (dom.descendants(label))
            .find(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "input"),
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
            let all = options(dom, n);
            let Some(&o) = all.get(chosen(dom, &all)) else {
                continue;
            };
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
        let select = |n| dom.name(n) == "select" && dom.attr(n, "disabled").is_none();
        all.filter(|&n| dom.kind(n) == NodeKind::Element && (typed_in(dom, n) || select(n)))
            .filter_map(|n| {
                let rect @ [x, y, w, h] = prism_paint::client_rect(dom, page, n)?;
                let top = prism_paint::node_at(page, x + w / 2.0, y + h / 2.0, 0.0)?;
                let o = page.out_of(n)?;
                let side = |i: usize| o.border[i] + o.padding[i];
                let all = match select(n) {
                    true => options(dom, n),
                    false => Vec::new(),
                };
                // What shows of a select is the option inside it.
                let shows = top == n || select(n) && dom.parent(top) == Some(n);
                (w >= 4.0 && h >= 8.0 && shows).then(|| Field {
                    node: n.index() as u32,
                    rect,
                    pad: [side(3), side(1)],
                    kind: match select(n) {
                        true => "select".into(),
                        false => kind(dom, n),
                    },
                    value: value(dom, n),
                    hint: dom.attr(n, "placeholder").unwrap_or("").to_owned(),
                    chosen: chosen(dom, &all),
                    options: (all.iter())
                        .map(|&o| dom.text_content(o).trim().to_owned())
                        .collect(),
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
            let rect @ [x, y, w, h] = prism_paint::client_rect(dom, page, n)?;
            let top = prism_paint::node_at(page, x + w / 2.0, y + h / 2.0, 0.0)?;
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
            match dom.name(n) {
                // What is in it is its value.
                "textarea" => set_text(dom, n, text),
                _ => dom.set_attr(n, "value", text),
            }
        }
        if let Some(script) = &mut self.script {
            script.event(&Event::new("input", Some(node), true));
        }
    }

    /// Chooses an option of a `<select>`, and tells the page.
    pub fn choose(&mut self, node: u32, option: usize) {
        {
            let dom = &mut self.doc.borrow_mut().dom;
            let Some(n) = dom.node_at(node).filter(|&n| dom.name(n) == "select") else {
                return;
            };
            for (i, o) in options(dom, n).into_iter().enumerate() {
                match i == option {
                    true => dom.set_attr(o, "selected", ""),
                    false => dom.remove_attr(o, "selected"),
                }
            }
        }
        if let Some(script) = &mut self.script {
            script.event(&Event::new("input", Some(node), true));
            script.event(&Event::new("change", Some(node), true));
        }
    }

    /// The form that goes with the address the last click or
    /// [`Engine::send_form`] gave, if it is one that is sent in a request's
    /// body. It is given once.
    pub fn take_form(&mut self) -> Option<Form> {
        self.form.take()
    }

    /// Sends the form around `node`, as Enter in a text box or a press of
    /// its button does. Gives the address to open next, unless the page
    /// said no or there is no form.
    pub fn send_form(&mut self, node: u32) -> Option<Url> {
        self.form = None;
        let (by, form) = {
            let doc = self.doc.borrow();
            let n = doc.dom.node_at(node)?;
            (n, form_of(&doc.dom, n)?)
        };
        if let Some(script) = &mut self.script {
            let mut event = Event::new("submit", Some(form.index() as u32), true);
            event.more = Some(format!("\"submitter\":{node}"));
            if !script.event(&event) {
                return None;
            }
        }
        self.form_visit(form, Some(by))
    }

    /// Where a form leads, sent by `by`; what goes in the request's body is
    /// kept for [`Engine::take_form`].
    pub(crate) fn form_visit(&mut self, form: NodeId, by: Option<NodeId>) -> Option<Url> {
        self.form = None;
        let doc = self.doc.borrow();
        let (dom, here) = (&doc.dom, doc.url.as_ref()?);
        let own = |name: &str, over: &str| {
            let by = by
                .filter(|&n| sends(dom, n))
                .and_then(|n| dom.attr(n, over));
            by.or_else(|| dom.attr(form, name)).unwrap_or("").trim()
        };
        let method = own("method", "formmethod");
        let post = method.eq_ignore_ascii_case("post");
        let parts = own("enctype", "formenctype").eq_ignore_ascii_case("multipart/form-data");
        let mut to = match own("action", "formaction") {
            "" => here.clone(),
            action => prism_net::resolve(doc.base.as_ref()?, action)?,
        };
        to.set_fragment(None);
        let entries = entries(dom, form, by);
        if !post {
            to.query_pairs_mut().clear().extend_pairs(entries);
            return Some(to);
        }
        let form = match parts {
            true => multipart(&entries),
            false => {
                // Written the same way as the query of an address.
                let mut query = Url::parse("a:?").expect("reads");
                query.query_pairs_mut().extend_pairs(entries);
                Form {
                    kind: "application/x-www-form-urlencoded".into(),
                    body: query.query().unwrap_or("").into(),
                }
            }
        };
        drop(doc);
        self.form = Some(form);
        Some(to)
    }
}

/// A form as `multipart/form-data`, each entry in a part of its own.
fn multipart(entries: &[(String, String)]) -> Form {
    // A line that is in none of them.
    let mut line = String::from("----prism");
    while entries.iter().any(|(_, v)| v.contains(&line)) {
        line.push('m');
    }
    let quoted = |s: &str| {
        s.replace('"', "%22")
            .replace('\r', "%0D")
            .replace('\n', "%0A")
    };
    let mut body = String::new();
    for (name, value) in entries {
        let name = quoted(name);
        body.push_str(&format!(
            "--{line}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        ));
    }
    body.push_str(&format!("--{line}--\r\n"));
    Form {
        kind: format!("multipart/form-data; boundary={line}"),
        body: body.into(),
    }
}
