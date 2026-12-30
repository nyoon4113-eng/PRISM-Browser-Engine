// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Fonts that a page brings along.

use prism_css::{Family, FontFace};
use prism_layout::{Font, Run, Shaper};
use prism_text::TextShaper;
use std::sync::Arc;

/// A font made for this: an `a` three times as wide as it is high, a
/// narrow `b`, and nothing else.
const BOXES: &[u8] = include_bytes!("boxes.woff2");

fn font(name: &str) -> Font {
    Font {
        families: Arc::from([Family::Named(name.into()), Family::Generic(1)]),
        size: 10.0,
        weight: 400.0,
        italic: false,
        axes: None,
    }
}

fn width(shaper: &dyn Shaper, name: &str, text: &str) -> f32 {
    let run = Run {
        range: 0..text.len(),
        font: font(name),
        letter_spacing: 0.0,
        word_spacing: 0.0,
        break_all: false,
        keep_all: false,
    };
    let shaped = shaper.shape(text, &[run], false);
    shaped.pieces.iter().map(|p| p.width).sum()
}

fn face(css: &str) -> FontFace {
    FontFace::parse(css).expect("a font")
}

#[test]
fn a_font_comes_when_a_letter_needs_it() {
    let shared = TextShaper::default();
    if shared.fonts().is_empty() {
        return;
    }
    let page = shared.for_page().expect("takes fonts");
    let own = Arc::new(face(
        "font-family: Boxes; src: url(boxes); unicode-range: U+61-62",
    ));
    page.set_faces(std::slice::from_ref(&own));
    // No letter it is for.
    let before = width(&*page, "Boxes", "xyz");
    assert!(page.wanted_fonts().is_empty() && !page.fonts_busy());
    // Until it is here, text is drawn in the next one.
    assert!(width(&*page, "boxes", "aab") < 40.0);
    let wanted = page.wanted_fonts();
    assert_eq!(wanted[0].urls, ["boxes"]);
    assert!(page.wanted_fonts().is_empty() && page.fonts_busy());
    let boxes = page.read_font(BOXES);
    assert!(boxes.is_some());
    // It counts only once the page is told.
    assert!(page.fonts_busy());
    page.font_came(&wanted[0].face, boxes);
    assert!((width(&*page, "boxes", "aab") - 62.5).abs() < 0.01);
    assert_eq!(width(&*page, "Boxes", "xyz"), before);
    assert!(!page.fonts_busy() && page.font_is_here(&font("boxes"), "a"));
    // It is this page's own, and outlives a change of the page's sheets.
    let other = shared.for_page().expect("takes fonts");
    assert!(width(&*other, "boxes", "aab") < 40.0);
    page.set_faces(&[Arc::new(face("font-family: x; src: url(y)")), own]);
    assert!((width(&*page, "boxes", "aab") - 62.5).abs() < 0.01);
}

#[test]
fn a_script_adds_a_font() {
    let page = TextShaper::default().for_page().expect("takes fonts");
    if width(&*page, "mine", "aab") == 0.0 {
        return;
    }
    let mine = face("font-family: \"Mine\"; src: url(x); unicode-range: U+0-10FFFF");
    assert!(!page.add_font(mine.clone(), b"wOF2 but no font"));
    assert!(page.add_font(mine, BOXES));
    page.set_faces(&[]);
    assert!((width(&*page, "Mine", "aab") - 62.5).abs() < 0.01);
}

#[test]
fn a_font_that_is_none_is_not_waited_for() {
    let page = TextShaper::default().for_page().expect("takes fonts");
    let bad = Arc::new(face("font-family: Bad; src: url(x)"));
    page.set_faces(std::slice::from_ref(&bad));
    let was = width(&*page, "bad", "aab");
    assert_eq!(page.read_font(b"<html>not found</html>"), None);
    page.font_came(&bad, None);
    assert_eq!(width(&*page, "bad", "aab"), was);
    assert!(!page.fonts_busy() && page.font_is_here(&font("bad"), "a"));
}
