// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What layout needs from text: fonts, measuring and shaping, and where
//! lines may break. The real thing is prism-text, which implements
//! [`Shaper`]; [`Fixed`] here is a stand-in with fixed-size glyphs, like
//! the Ahem font the web platform tests use.

use prism_css::{Family, FontFace};
use std::ops::Range;
use std::sync::Arc;

/// A font as a style asks for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    pub families: Arc<[Family]>,
    /// In pixels.
    pub size: f32,
    /// 100 to 900; 400 is normal, 700 bold.
    pub weight: f32,
    pub italic: bool,
    /// Where on other axes of the font it is, as `font-variation-settings`
    /// has it.
    pub axes: Option<Arc<str>>,
}

/// How tall a font's letters are, in pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Metrics {
    /// From the baseline up to the top of the tallest letters.
    pub ascent: f32,
    /// From the baseline down (positive).
    pub descent: f32,
    /// Extra space the font asks for between lines.
    pub line_gap: f32,
    /// The height of a lowercase x.
    pub x_height: f32,
    /// The height of a capital letter.
    pub cap_height: f32,
    /// The width of a 0.
    pub zero_width: f32,
}

impl Metrics {
    /// The height of a line in this font when `line-height` is `normal`.
    pub fn normal_line(&self) -> f32 {
        self.ascent + self.descent + self.line_gap
    }
}

/// A stretch of a paragraph in one style.
#[derive(Debug, Clone)]
pub struct Run {
    /// Byte range in the paragraph's text.
    pub range: Range<usize>,
    pub font: Font,
    pub letter_spacing: f32,
    pub word_spacing: f32,
    /// `word-break: break-all`: a line may break between any letters.
    pub break_all: bool,
    /// `word-break: keep-all`: no breaks inside words, even in Korean.
    pub keep_all: bool,
}

/// Whether a line may break after a piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Break {
    No,
    Allowed,
    /// A newline in preserved text.
    Mandatory,
}

/// One glyph, placed along the line.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Glyph {
    /// The glyph's number in its font.
    pub id: u32,
    /// Which of the shaper's fonts draws it (see [`Shaped::fonts`]).
    pub font: u16,
    pub advance: f32,
    /// How far to move the glyph from its place on the line: right, and
    /// down.
    pub x_offset: f32,
    pub y_offset: f32,
    /// Byte offset in the paragraph text of the letters it draws.
    pub cluster: u32,
}

/// A piece of shaped text between two places a line may break.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// Byte range in the paragraph text.
    pub range: Range<usize>,
    /// Which run it is part of; a piece never crosses runs.
    pub run: u32,
    /// Its glyphs, in [`Shaped::glyphs`], in visual order.
    pub glyphs: Range<u32>,
    pub width: f32,
    /// How much of `width` is spaces at its end, which hang past the end
    /// of a line instead of taking room.
    pub space: f32,
    /// Whether a line may break after it.
    pub brk: Break,
    /// Its bidi level: even is left to right, odd right to left.
    pub level: u8,
}

/// A shaped paragraph.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shaped {
    pub pieces: Vec<Piece>,
    pub glyphs: Vec<Glyph>,
    /// The real fonts the glyphs use, by whatever key the shaper keeps for
    /// them (paint asks the shaper to draw them).
    pub fonts: Vec<u32>,
}

/// Turns text into glyphs and says where lines may break.
pub trait Shaper: Send + Sync {
    /// Shapes a paragraph: `text` in `runs`, which cover it in order.
    /// `rtl` is the paragraph's base direction. Pieces come in logical
    /// (text) order.
    fn shape(&self, text: &str, runs: &[Run], rtl: bool) -> Shaped;

    /// The metrics of the first font of `font`'s families that exists.
    fn metrics(&self, font: &Font) -> Metrics;

    /// The metrics of one of the real fonts in [`Shaped::fonts`] at `size`
    /// pixels. A line whose `line-height` is `normal` grows to fit the
    /// fonts its letters really use, like a fallback font for Arabic. A
    /// shaper that keeps no such fonts says `None`.
    fn face_metrics(&self, _face: u32, _size: f32) -> Option<Metrics> {
        None
    }

    /// The outline of a glyph of one of those fonts, a pixel big with its
    /// start at (0, 0) and y going down. False if there is none.
    fn outline(&self, _face: u32, _glyph: u32, _to: &mut dyn FnMut(Edge)) -> bool {
        false
    }

    /// The same fonts for one page, which may bring some of its own along.
    /// `None` if this shaper takes none.
    fn for_page(&self) -> Option<Arc<dyn Shaper>> {
        None
    }

    /// These are the fonts the page's sheets bring along.
    fn set_faces(&self, _faces: &[Arc<FontFace>]) {}

    /// The fonts that text needs since this was last asked. Whoever asks
    /// fetches them, has each file read with [`Shaper::read_font`] and calls
    /// [`Shaper::font_came`] when the page may use it.
    fn wanted_fonts(&self) -> Vec<FontNews> {
        Vec::new()
    }

    /// Reads the file of a font, on any thread. Text does not use it yet.
    fn read_font(&self, _file: &[u8]) -> Option<u32> {
        None
    }

    /// A font came, as [`Shaper::read_font`] gave it, or did not (`None`).
    /// Text laid out from here on uses it.
    fn font_came(&self, _face: &FontFace, _font: Option<u32>) {}

    /// One font more, from its file. Whether text can use it.
    fn add_font(&self, _face: FontFace, _file: &[u8]) -> bool {
        false
    }

    /// Asks for what `text` needs in `font`. Whether all of that is here or
    /// will not come.
    fn font_is_here(&self, _font: &Font, _text: &str) -> bool {
        true
    }

    /// Whether some of the page's fonts are still to come.
    fn fonts_busy(&self) -> bool {
        false
    }
}

/// A font to fetch for a page.
#[derive(Debug, Clone)]
pub struct FontNews {
    pub face: Arc<FontFace>,
    /// Where it may be; the first that can be read is used.
    pub urls: Vec<String>,
}

/// One part of a glyph's outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Edge {
    Move([f32; 2]),
    Line([f32; 2]),
    Quad([f32; 2], [f32; 2]),
    Cubic([f32; 2], [f32; 2], [f32; 2]),
    Close,
}

/// A shaper's fonts, for the styler (see [`prism_css::Styler::set_fonts`]).
pub struct ShaperFonts(pub Arc<dyn Shaper>);

impl prism_css::Fonts for ShaperFonts {
    fn sizes(&self, families: &Arc<[Family]>, weight: f32, italic: bool) -> prism_css::FontSizes {
        // Shapers round some sizes to whole pixels, so ask at a big one.
        const BIG: f32 = 1000.0;
        let m = self.0.metrics(&Font {
            families: families.clone(),
            size: BIG,
            weight,
            italic,
            axes: None,
        });
        prism_css::FontSizes {
            x: m.x_height / BIG,
            zero: m.zero_width / BIG,
            ascent: m.ascent / BIG,
            descent: m.descent / BIG,
            line_gap: m.line_gap / BIG,
        }
    }
}

/// A shaper where every letter is a square `size` wide, with ascent 0.8
/// and descent 0.2 of the size, like the Ahem test font. Lines break after
/// spaces, and newlines in the text are forced breaks.
#[derive(Debug, Clone, Copy, Default)]
pub struct Fixed;

impl Shaper for Fixed {
    fn shape(&self, text: &str, runs: &[Run], rtl: bool) -> Shaped {
        let mut out = Shaped {
            fonts: vec![0],
            ..Shaped::default()
        };
        for (r, run) in runs.iter().enumerate() {
            let size = run.font.size;
            let mut start = run.range.start;
            let mut glyphs_from = out.glyphs.len() as u32;
            let mut width = 0.0;
            let mut space = 0.0;
            let mut chars = text[run.range.clone()].char_indices().peekable();
            while let Some((i, ch)) = chars.next() {
                let at = run.range.start + i;
                let end = at + ch.len_utf8();
                let (mut advance, is_space) = match ch {
                    '\n' => (0.0, true),
                    ' ' | '\t' => (size, true),
                    // Zero-width space, soft hyphen and other invisible letters.
                    '\u{200b}' | '\u{ad}' | '\u{200c}' | '\u{200d}' => (0.0, false),
                    _ => (size, false),
                };
                if advance > 0.0 {
                    advance += run.letter_spacing;
                }
                if ch == ' ' {
                    advance += run.word_spacing;
                }
                out.glyphs.push(Glyph {
                    id: ch as u32,
                    advance,
                    cluster: at as u32,
                    ..Glyph::default()
                });
                width += advance;
                space = if is_space { space + advance } else { 0.0 };
                let next = chars.peek().map(|&(_, c)| c);
                let brk = match (ch, next) {
                    ('\n', _) => Break::Mandatory,
                    (' ' | '\t' | '\u{200b}', Some(n)) if n != ' ' && n != '\t' && n != '\n' => {
                        Break::Allowed
                    }
                    (_, Some(n)) if run.break_all && !n.is_whitespace() && ch != ' ' => {
                        Break::Allowed
                    }
                    (_, None) => {
                        if ch == ' ' || ch == '\t' || ch == '\u{200b}' {
                            Break::Allowed
                        } else {
                            Break::No
                        }
                    }
                    _ => continue,
                };
                let glyphs_to = out.glyphs.len() as u32;
                out.pieces.push(Piece {
                    range: start..end,
                    run: r as u32,
                    glyphs: glyphs_from..glyphs_to,
                    width,
                    space,
                    brk,
                    level: u8::from(rtl),
                });
                start = end;
                glyphs_from = glyphs_to;
                width = 0.0;
                space = 0.0;
            }
        }
        out
    }

    fn metrics(&self, font: &Font) -> Metrics {
        Metrics {
            ascent: font.size * 0.8,
            descent: font.size * 0.2,
            line_gap: 0.0,
            x_height: font.size * 0.8,
            cap_height: font.size * 0.8,
            zero_width: font.size,
        }
    }
}
