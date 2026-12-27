// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shaping with the computer's own fonts. These are the text gate: a page
//! mixing English, Korean, Arabic and emoji must get a real glyph for every
//! letter, Arabic letters must join and read right to left, and emoji must
//! come from a color font. The fonts these need come with Windows; on
//! Linux, CI installs the Noto fonts first.

use prism_css::{Family, Styler, select};
use prism_dom::Dom;
use prism_layout::{Break, Font, Layout, Run, Shaped, Shaper};
use prism_text::TextShaper;
use std::sync::Arc;

fn font(size: f32) -> Font {
    Font {
        families: Arc::from([Family::Generic(1)]),
        size,
        weight: 400.0,
        italic: false,
        axes: None,
    }
}

fn shape(text: &str) -> Shaped {
    let run = Run {
        range: 0..text.len(),
        font: font(16.0),
        letter_spacing: 0.0,
        word_spacing: 0.0,
        break_all: false,
        keep_all: false,
    };
    TextShaper::default().shape(text, &[run], false)
}

/// The family of the font that draws the letters at `at`.
fn family_at(shaped: &Shaped, at: usize) -> String {
    let g = shaped
        .glyphs
        .iter()
        .find(|g| g.cluster as usize == at)
        .expect("a glyph for the letter");
    let key = shaped.fonts[usize::from(g.font)];
    TextShaper::default()
        .fonts()
        .family(key)
        .expect("a family")
        .to_owned()
}

const MIXED: &str = "Hello, 안녕하세요! مرحبا بالعالم 😀👍🏽 world";

#[test]
fn every_letter_gets_a_real_glyph() {
    let shaped = shape(MIXED);
    for g in &shaped.glyphs {
        let letter = MIXED[g.cluster as usize..].chars().next().unwrap();
        assert_ne!(
            g.id,
            0,
            "no glyph for {letter:?} in {}",
            family_at(&shaped, g.cluster as usize)
        );
    }
    // The pieces cover the text, in order, with nothing left out.
    let mut at = 0;
    for p in &shaped.pieces {
        assert_eq!(p.range.start, at);
        at = p.range.end;
    }
    assert_eq!(at, MIXED.len());
}

#[test]
fn korean_arabic_and_emoji_come_from_fonts_that_have_them() {
    let shaped = shape(MIXED);
    let english = family_at(&shaped, 0);
    let korean = family_at(&shaped, MIXED.find('안').unwrap());
    let emoji = family_at(&shaped, MIXED.find('😀').unwrap());
    assert!(emoji.contains("emoji"), "emoji came from {emoji}");
    assert_ne!(english, emoji);
    assert_ne!(korean, emoji);
}

#[test]
fn arabic_letters_join() {
    // The same letter alone and in the middle of a word are different
    // glyphs once joined.
    let alone = shape("ب");
    let joined = shape("ببب");
    assert_eq!(joined.glyphs.len(), 3);
    assert_ne!(alone.glyphs[0].id, joined.glyphs[1].id);
}

#[test]
fn arabic_reads_right_to_left() {
    let text = "abc مرحبا def";
    let shaped = shape(text);
    let arabic = shaped
        .pieces
        .iter()
        .find(|p| text[p.range.clone()].starts_with('م'))
        .expect("a piece for the Arabic word");
    assert_eq!(arabic.level, 1);
    let clusters: Vec<u32> = shaped.glyphs
        [arabic.glyphs.start as usize..arabic.glyphs.end as usize]
        .iter()
        .map(|g| g.cluster)
        .collect();
    assert!(
        clusters.windows(2).all(|w| w[0] >= w[1]),
        "glyphs run right to left: {clusters:?}"
    );
    let english = &shaped.pieces[0];
    assert_eq!(english.level, 0);
    assert_eq!(english.brk, Break::Allowed);
}

#[test]
fn fonts_have_sensible_metrics() {
    let m = TextShaper::default().metrics(&font(20.0));
    assert!(m.ascent > 10.0 && m.ascent < 25.0, "{m:?}");
    assert!(m.descent > 0.0 && m.descent < 10.0, "{m:?}");
    assert!(m.x_height > 5.0 && m.x_height < m.ascent, "{m:?}");
    // As in Chrome, the parts of a line's height are whole pixels.
    for size in [13.0, 14.08, 16.0, 19.2] {
        let m = TextShaper::default().metrics(&font(size));
        for part in [m.ascent, m.descent, m.line_gap] {
            assert_eq!(part, part.round(), "{size}px: {m:?}");
        }
    }
}

#[test]
fn a_mixed_paragraph_wraps_the_same_with_beams() {
    let html = format!("<div id=p style='width:160px;font:16px sans-serif'>{MIXED} {MIXED}</div>");
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(800.0, 600.0);
    styler.style_page(&mut dom);
    let node = select(&dom, "#p")[0];
    let mut rects = Vec::new();
    for beams in [false, true] {
        let mut layout = Layout::new(beams);
        layout.set_shaper(Arc::new(TextShaper::default()));
        let (page, _) = layout.layout(&dom, &styler, [800.0, 600.0]);
        rects.push(page.rect(node).expect("the div has a box"));
    }
    assert_eq!(rects[0], rects[1]);
    // Several lines of real text.
    assert!(rects[0][3] > 60.0, "{:?}", rects[0]);
}

#[test]
fn words_shaped_again_come_out_the_same() {
    let text = "the cat and the dog and the bird, the end";
    let run = Run {
        range: 0..text.len(),
        font: font(16.0),
        letter_spacing: 0.0,
        word_spacing: 0.0,
        break_all: false,
        keep_all: false,
    };
    let shaper = TextShaper::default();
    let first = shaper.shape(text, std::slice::from_ref(&run), false);
    let (kept, reused) = shaper.words();
    assert!(reused > 0, "\"the \" and \"and \" come back");
    let second = shaper.shape(text, &[run], false);
    assert_eq!(first, second);
    assert_eq!(shaper.words().0, kept, "no new words the second time");
    for g in &first.glyphs {
        assert_ne!(g.id, 0);
    }
}

/// With a color emoji font named before `sans-serif` (Snapchat's
/// `"Noto Color Emoji", sans-serif`), Chrome draws the letters in the
/// sans-serif font but takes spaces and digits from the emoji font, which
/// has them first. The emoji font is Noto Color Emoji, which CI installs on
/// Linux.
#[cfg(not(windows))]
#[test]
fn spaces_and_digits_come_from_the_first_listed_font_that_has_them() {
    let text = "Hi 1";
    let run = Run {
        range: 0..text.len(),
        font: Font {
            families: Arc::from([Family::Named("Noto Color Emoji".into()), Family::Generic(1)]),
            ..font(16.0)
        },
        letter_spacing: 0.0,
        word_spacing: 0.0,
        break_all: false,
        keep_all: false,
    };
    let shaped = TextShaper::default().shape(text, &[run], false);
    assert!(!family_at(&shaped, 0).to_lowercase().contains("emoji"));
    assert!(family_at(&shaped, 2).to_lowercase().contains("emoji"));
    assert!(family_at(&shaped, 3).to_lowercase().contains("emoji"));
}

#[test]
fn a_space_sits_closer_to_some_letters() {
    // Arial (and Liberation Sans, made to its sizes) kerns a space before
    // A, T and Y. Words are shaped alone, but this must not be lost, in
    // one box or across two.
    let run = |range| Run {
        range,
        font: Font {
            families: Arc::from([Family::Named("Arial".into())]),
            ..font(100.0)
        },
        letter_spacing: 0.0,
        word_spacing: 0.0,
        break_all: false,
        keep_all: false,
    };
    let shaper = TextShaper::default();
    let width = |text: &str, runs: &[Run]| -> f32 {
        let shaped = shaper.shape(text, runs, false);
        shaped.pieces.iter().map(|p| p.width).sum()
    };
    let family = family_at(&shaper.shape("A", &[run(0..1)], false), 0);
    if !family.contains("arial") && !family.contains("liberation sans") {
        return; // A computer without either.
    }
    let apart = width("a ", &[run(0..2)]) + width("A", &[run(0..1)]);
    let one = width("a A", &[run(0..3)]);
    assert!((apart - one - 5.5).abs() < 0.2, "{apart} and {one}");
    assert_eq!(width("a A", &[run(0..2), run(2..3)]), one);
    let plain = width("a ", &[run(0..2)]) + width("b", &[run(0..1)]);
    assert_eq!(width("a b", &[run(0..3)]), plain);
}
