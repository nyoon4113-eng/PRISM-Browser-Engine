// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A small HTML loader that fills a Tiny DOM, enough to load saved pages
//! for tests and measurements. It is not the full HTML parser: it reads
//! tags, attributes and text, closes tags by name, and skips comments and
//! `<!DOCTYPE>`. Character references like `&amp;` are kept as written.

use crate::dom::{Dom, NodeId};

/// Elements that never have children.
const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Elements whose content is plain text up to their end tag.
const RAW: [&str; 4] = ["script", "style", "textarea", "title"];

pub(crate) fn load(html: &str) -> Dom {
    let mut dom = Dom::new();
    let mut open = vec![Dom::ROOT];
    let mut rest = html;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            add_text(&mut dom, &open, rest);
            break;
        };
        add_text(&mut dom, &open, &rest[..lt]);
        rest = &rest[lt..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |end| &r[end + 3..]);
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest = after(rest, '>');
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = r.find('>').unwrap_or(r.len());
            let name = r[..end].trim().to_ascii_lowercase();
            // Close up to the matching open element; ignore a stray end tag.
            if let Some(at) = open.iter().rposition(|&n| dom.name(n) == name)
                && at > 0
            {
                open.truncate(at);
            }
            rest = after(r, '>');
        } else if rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            rest = start_tag(&mut dom, &mut open, &rest[1..]);
        } else {
            add_text(&mut dom, &open, "<");
            rest = &rest[1..];
        }
    }
    dom.shrink();
    dom
}

/// Reads a start tag after its `<`, adds the element, and returns the rest.
fn start_tag<'a>(dom: &mut Dom, open: &mut Vec<NodeId>, s: &'a str) -> &'a str {
    let name_end = s
        .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
        .unwrap_or(s.len());
    let tag = s[..name_end].to_ascii_lowercase();
    let element = dom.create_element(&tag);
    dom.link(*open.last().expect("the root stays open"), element, None);
    let mut rest = &s[name_end..];
    let mut self_closing = false;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if rest.is_empty() {
            break;
        }
        if let Some(r) = rest.strip_prefix('>') {
            rest = r;
            break;
        }
        if let Some(r) = rest.strip_prefix('/') {
            self_closing = r.starts_with('>');
            rest = r;
            continue;
        }
        let end = rest
            .find(|c: char| c.is_ascii_whitespace() || "=>/".contains(c))
            .unwrap_or(rest.len())
            .max(1);
        let name = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start_matches(|c: char| c.is_ascii_whitespace());
        let value = match rest.strip_prefix('=') {
            None => "",
            Some(r) => {
                let r = r.trim_start_matches(|c: char| c.is_ascii_whitespace());
                match r.chars().next() {
                    Some(q @ ('"' | '\'')) => {
                        let end = r[1..].find(q).map_or(r.len(), |e| e + 1);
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
        dom.put_attr(element, &name, value);
    }
    if RAW.contains(&tag.as_str()) {
        let end = raw_end(rest, &tag);
        add_text(dom, &[element], &rest[..end]);
        return after(&rest[end..], '>');
    }
    if !self_closing && !VOID.contains(&tag.as_str()) {
        open.push(element);
    }
    rest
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

fn add_text(dom: &mut Dom, open: &[NodeId], text: &str) {
    if !text.is_empty() {
        let node = dom.create_text(text);
        dom.link(*open.last().expect("the root stays open"), node, None);
    }
}

fn after(s: &str, c: char) -> &str {
    s.find(c).map_or("", |at| &s[at + c.len_utf8()..])
}
