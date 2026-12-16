// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A small fuzz test: thousands of pages glued together from random
//! pieces of HTML and CSS (shadow roots, slots, layers, `:host`, form
//! states, custom properties), each read and styled. None may panic.

use prism_css::{Sheet, Styler};
use prism_dom::Dom;

/// The same random numbers on every run (xorshift), so a failure can be
/// found again.
struct Dice(u64);

impl Dice {
    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        from[(self.0 % from.len() as u64) as usize]
    }
}

const HTML: &[&str] = &[
    "<div class=a>",
    "</div>",
    "<template shadowrootmode=open>",
    "<template shadowrootmode>",
    "</template>",
    "<slot>",
    "<slot name=b>",
    "</slot>",
    "<span slot=b>x</span>",
    "<input placeholder=find>",
    "<input type=checkbox checked disabled>",
    "<style>",
    "</style>",
    "<p id=c>text",
    "<svg viewBox='0 0 10 10'><path d='M0 0L5 5z'/></svg>",
];

const CSS: &[&str] = &[
    ":host",
    ":host(",
    ")",
    "@layer",
    " a",
    ", b.c",
    ";",
    "{",
    "}",
    "div",
    " .a",
    ":checked",
    ":placeholder-shown",
    "::slotted(",
    "color: red",
    "--x: initial",
    "padding: var(--x, 2px) !important",
    "@media (width > 10px)",
    "[prism-host]",
];

#[test]
fn random_pages_never_panic() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    for _ in 0..2_000 {
        let mut page = String::new();
        for _ in 0..24 {
            page.push_str(dice.pick(HTML));
            if dice.pick(&["css", ""]).is_empty() {
                page.push_str(dice.pick(CSS));
            }
        }
        let mut dom = Dom::from_html(&page);
        Styler::new(false).style_page(&mut dom);
        let css: String = (0..16).map(|_| dice.pick(CSS)).collect();
        Sheet::parse(&css, 800.0);
    }
}
