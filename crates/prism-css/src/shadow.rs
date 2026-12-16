// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Declarative shadow roots, drawn the simple way.
//!
//! A page can give an element (the *host*) a hidden tree of its own by
//! putting `<template shadowrootmode="open">` first inside it. Browsers
//! then draw the template's contents in place of the host's children, and
//! put each child into the `<slot>` that asks for it. The template's
//! `<style>` sheets style only that hidden tree (and the host, through
//! `:host`), and the page's sheets do not reach into it.
//!
//! PRISM does this by moving nodes: the template's contents become the
//! host's children, and the host's old children move into their slots.
//! Every element that came from the template gets the attribute
//! `prism-scope`, and the host gets `prism-host`, both set to one number.
//! The sheets then add tests on those attributes to their selectors (see
//! [`Tree`]), which keeps each tree's rules inside it.

use prism_dom::{Dom, NodeId, NodeKind};
use std::sync::Arc;

/// The attribute on every element of a shadow tree: the tree's number.
pub(crate) const SCOPE: &str = "prism-scope";
/// The attribute on a shadow tree's host: the tree's number.
pub(crate) const HOST: &str = "prism-host";

/// Which tree a sheet styles.
#[derive(Clone, Default)]
pub(crate) enum Tree {
    /// The page, which has no shadow trees: selectors stay as written.
    #[default]
    Document,
    /// The page, which has shadow trees: an element must not be in one.
    Outer,
    /// The shadow tree with this number.
    Shadow(Arc<str>),
}

/// Moves every declarative shadow root's contents into its host (see the
/// top of this file). Says whether the page has any shadow tree.
pub(crate) fn flatten(dom: &mut Dom) -> bool {
    let mut found = false;
    // A tree inside another tree's template only joins the page once the
    // outer one is moved in, so look again until no new tree turns up.
    loop {
        let (any, roots) = find_roots(dom);
        found |= any;
        if roots.is_empty() {
            return found;
        }
        // In page order, so a tree inside another tree is moved after it,
        // and its elements get its own number.
        for (host, template) in roots {
            if dom.attr(host, HOST).is_none() {
                found = true;
                attach(dom, host, template);
            }
        }
    }
}

/// Whether the page has a shadow tree already, and each template that
/// still waits to become one, with its host.
fn find_roots(dom: &Dom) -> (bool, Vec<(NodeId, NodeId)>) {
    let mut found = false;
    let mut roots = Vec::new();
    for n in dom.descendants(Dom::ROOT) {
        if dom.kind(n) != NodeKind::Element {
            continue;
        }
        found |= dom.attr(n, HOST).is_some();
        let host = dom.parent(n).filter(|&p| dom.kind(p) == NodeKind::Element);
        if dom.name(n) == "template"
            && dom.attr(n, "shadowrootmode").is_some()
            && let Some(host) = host.filter(|&h| dom.attr(h, HOST).is_none())
        {
            roots.push((host, n));
        }
    }
    (found, roots)
}

fn attach(dom: &mut Dom, host: NodeId, template: NodeId) {
    let scope = host.index().to_string();
    dom.set_attr(host, HOST, &scope);
    let light: Vec<NodeId> = dom.children(host).filter(|&c| c != template).collect();
    // The template's contents sit apart from the page, as HTML says.
    let content = dom.template_content(template).unwrap_or(template);
    let shadow: Vec<NodeId> = dom.children(content).collect();
    for &n in light.iter().chain([&template]) {
        dom.remove(n);
    }
    for &n in &shadow {
        dom.append(host, n);
    }
    // Number the tree's elements and find its slots, but not inside the
    // templates of trees within it: those get their own numbers later.
    let mut slots = Vec::new();
    let mut stack: Vec<NodeId> = shadow.iter().rev().copied().collect();
    while let Some(n) = stack.pop() {
        if dom.kind(n) != NodeKind::Element {
            continue;
        }
        dom.set_attr(n, SCOPE, &scope);
        if dom.name(n) == "slot" {
            slots.push(n);
        }
        if dom.name(n) != "template" {
            let children: Vec<NodeId> = dom.children(n).collect();
            stack.extend(children.into_iter().rev());
        }
    }
    // Each light child goes to the first slot with its `slot` name; the
    // rest stay out of the drawing, like children no slot takes.
    for slot in slots {
        let name = dom.attr(slot, "name").unwrap_or("").to_owned();
        let taken: Vec<NodeId> = light
            .iter()
            .copied()
            .filter(|&n| dom.parent(n).is_none() && slot_name(dom, n) == name)
            .collect();
        if taken.is_empty() {
            continue; // The slot shows its own children instead.
        }
        let fallback: Vec<NodeId> = dom.children(slot).collect();
        for n in fallback {
            dom.remove(n);
        }
        for n in taken {
            dom.append(slot, n);
        }
    }
}

/// The slot a light child asks for: its `slot` attribute, or the default
/// slot (`""`) for text and elements without one.
fn slot_name(dom: &Dom, n: NodeId) -> &str {
    match dom.kind(n) {
        NodeKind::Element => dom.attr(n, "slot").unwrap_or(""),
        _ => "",
    }
}
