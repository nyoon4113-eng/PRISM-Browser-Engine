// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::sync::Arc;

use prism_turbo::html::{self, Batch, Counts, Element, Visit};
use prism_turbo::{Dom, Mode, Namespace, STYLE};

/// Writes the page back out as a nested outline, to check the walk's order.
#[derive(Default)]
struct Outline(String, usize);

impl Visit for Outline {
    fn open(&mut self, el: Element<'_>) {
        let attrs: Vec<String> = el.attrs().map(|(n, v)| format!(" {n}={v}")).collect();
        self.0 += &format!("{}<{}{}>\n", "  ".repeat(self.1), el.name(), attrs.concat());
        self.1 += 1;
    }
    fn close(&mut self, el: Element<'_>) {
        self.1 -= 1;
        self.0 += &format!("{}</{}>\n", "  ".repeat(self.1), el.name());
    }
    fn text(&mut self, text: &str) {
        self.0 += &format!("{}{text:?}\n", "  ".repeat(self.1));
    }
    fn comment(&mut self, text: &str) {
        self.0 += &format!("{}<!--{text}-->\n", "  ".repeat(self.1));
    }
    fn doctype(&mut self, name: &str, _: Option<&str>, _: Option<&str>) {
        self.0 += &format!("<!DOCTYPE {name}>\n");
    }
}

#[test]
fn walk_opens_and_closes_in_page_order() {
    let dom = html::read("<!DOCTYPE html><p class=a>Hi <b>there</b><!--x--><br><i></i>");
    let mut outline = Outline::default();
    html::walk(&dom, Dom::ROOT, &mut outline);
    assert_eq!(
        outline.0,
        "<!DOCTYPE html>\n<html>\n  <head>\n  </head>\n  <body>\n    <p class=a>\n      \
         \"Hi \"\n      <b>\n        \"there\"\n      </b>\n      <!--x-->\n      <br>\n      \
         </br>\n      <i>\n      </i>\n    </p>\n  </body>\n</html>\n"
    );
}

#[test]
fn walk_hands_out_borrowed_text() {
    struct Longest<'a>(&'a str);
    let page = format!("<p>{}</p><p>short</p>", "word ".repeat(100));
    let dom = html::read(&page);
    // The visitor keeps a `&str` that lives as long as the page: proof
    // that nothing was copied out.
    let mut longest = Longest("");
    struct Keep<'k, 'a>(&'k mut Longest<'a>, &'a Dom);
    impl Visit for Keep<'_, '_> {
        fn open(&mut self, el: Element<'_>) {
            let dom = self.1;
            if let Some(text) = dom.first_child(el.node()).map(|n| dom.name(n))
                && text.len() > self.0.0.len()
            {
                self.0.0 = text;
            }
        }
    }
    html::walk(&dom, Dom::ROOT, &mut Keep(&mut longest, &dom));
    assert_eq!(longest.0.len(), 500);
}

#[test]
fn walk_of_a_deep_page_needs_no_stack() {
    let depth = 100_000;
    let page = format!("{}x", "<span>".repeat(depth));
    let dom = html::read(&page);
    let counts = html::count(&dom);
    // html, head, body and every span.
    assert_eq!(counts.elements as usize, depth + 3);
    assert_eq!(counts.texts, 1);
}

#[test]
fn count_enters_templates_and_foreign_content() {
    let dom = html::read("<template><b>in</b></template><svg><circle/></svg><!--c-->");
    let counts = html::count(&dom);
    assert_eq!(
        counts,
        Counts {
            elements: 7,
            texts: 1,
            comments: 1,
            text_bytes: 2
        }
    );
    let svg = dom.descendants(Dom::ROOT).find(|&n| dom.name(n) == "svg");
    assert_eq!(svg.map(|n| dom.namespace(n)), Some(Namespace::Svg));
}

#[test]
fn edits_report_only_what_changed() {
    let mut dom = html::read("<ul><li>a<li>b<li>c</ul>");
    assert!(dom.take_changes().is_empty());
    let second = dom
        .descendants(Dom::ROOT)
        .filter(|&n| dom.name(n) == "li")
        .nth(1)
        .unwrap();
    dom.set_attr(second, "class", "on");
    let changed = dom.take_changes();
    assert_eq!(changed, vec![second]);
    assert_eq!(dom.dirty(second) & STYLE, 0);
}

#[test]
fn batch_gives_every_page_back_in_order() {
    let pages: Vec<Arc<str>> = (0..40)
        .map(|i| Arc::from(format!("<title>{i}</title><p>{}</p>", "x ".repeat(i * 50))))
        .collect();
    let mut batch = Batch::new();
    for force in [Some(Mode::One), Some(Mode::Beams), None] {
        batch.router_mut().force(force);
        let (doms, _) = batch.read(&pages);
        assert_eq!(doms.len(), pages.len());
        for (i, dom) in doms.iter().enumerate() {
            let title = dom.descendants(Dom::ROOT).find(|&n| dom.name(n) == "title");
            let text = title.and_then(|t| dom.first_child(t)).map(|t| dom.name(t));
            assert_eq!(text, Some(i.to_string().as_str()));
            assert_eq!(html::count(dom), html::count(&html::read(&pages[i])));
        }
    }
    assert!(batch.read(&[]).0.is_empty());
}
