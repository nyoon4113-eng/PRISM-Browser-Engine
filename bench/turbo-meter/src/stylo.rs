// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Stylo, through Blitz, set up as in `bench/stylo-compare`.

use std::time::Instant;

use blitz_dom::{DocumentConfig, StyleThreading};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};

/// Styles `html` once with Stylo, on one thread or in parallel. The page
/// and its sheets are read first, untimed. Gives the time of matching and
/// computing every element's style, in milliseconds, and how many
/// elements got a style.
pub fn style_once(html: &str, width: u32, parallel: bool) -> (f64, usize) {
    let config = DocumentConfig {
        viewport: Some(Viewport::new(width, 800, 1.0, ColorScheme::Light)),
        style_threading: if parallel {
            StyleThreading::Parallel
        } else {
            StyleThreading::Sequential
        },
        ..DocumentConfig::default()
    };
    let mut doc = HtmlDocument::from_html(html, config);
    let started = Instant::now();
    doc.resolve_stylist(0.0);
    let ms = started.elapsed().as_secs_f64() * 1e3;
    let styled = doc
        .tree()
        .iter()
        .filter(|(_, n)| n.is_element() && n.primary_styles().is_some())
        .count();
    (ms, styled)
}
