// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shaping one paragraph: directions, fonts, glyphs and line breaks.

use crate::fonts::{Face, FontDb};
use prism_layout::{Break, Fixed, Font, Glyph, Metrics, Piece, Run, Shaped, Shaper};
use rustybuzz::ttf_parser::Tag;
use rustybuzz::{BufferFlags, Direction, Feature, UnicodeBuffer};
use std::ops::Range;
use std::sync::Arc;
use unicode_bidi::{BidiInfo, Level};
use unicode_linebreak::{BreakOpportunity, linebreaks};
use unicode_script::{Script, UnicodeScript};

/// Measures and shapes text with the computer's fonts. With no fonts at
/// all it falls back to prism-layout's fixed-width stand-in.
#[derive(Debug, Clone)]
pub struct TextShaper {
    fonts: Arc<FontDb>,
}

impl Default for TextShaper {
    /// A shaper with the fonts every tab shares.
    fn default() -> Self {
        TextShaper::new(FontDb::shared())
    }
}

impl TextShaper {
    pub fn new(fonts: Arc<FontDb>) -> Self {
        TextShaper { fonts }
    }

    /// The fonts it shapes with; [`Shaped::fonts`] are keys into them.
    pub fn fonts(&self) -> &FontDb {
        &self.fonts
    }
}

impl Shaper for TextShaper {
    fn shape(&self, text: &str, runs: &[Run], rtl: bool) -> Shaped {
        shape(&self.fonts, text, runs, rtl).unwrap_or_else(|| Fixed.shape(text, runs, rtl))
    }

    fn metrics(&self, font: &Font) -> Metrics {
        let db = &self.fonts;
        match db.faces_for(font).iter().find_map(|&f| db.face(f)) {
            Some(face) => Metrics {
                ascent: face.metrics.ascent * font.size,
                descent: face.metrics.descent * font.size,
                line_gap: face.metrics.line_gap * font.size,
                x_height: face.metrics.x_height * font.size,
            },
            None => Fixed.metrics(font),
        }
    }
}

/// Letters that read right to left, or that start right-to-left text.
/// Text with none of them skips the bidi algorithm.
const RTL: [(char, char); 6] = [
    ('\u{590}', '\u{8ff}'),
    ('\u{200f}', '\u{200f}'),
    ('\u{202b}', '\u{202e}'),
    ('\u{2067}', '\u{2067}'),
    ('\u{fb1d}', '\u{fefc}'),
    ('\u{10800}', '\u{1efff}'),
];

/// Letters shown as color emoji even without U+FE0F after them.
const EMOJI: [(char, char); 6] = [
    ('\u{1f1e6}', '\u{1f1ff}'),
    ('\u{1f300}', '\u{1f5ff}'),
    ('\u{1f600}', '\u{1f64f}'),
    ('\u{1f680}', '\u{1f6ff}'),
    ('\u{1f900}', '\u{1f9ff}'),
    ('\u{1fa70}', '\u{1faff}'),
];

/// Marks, joiners and selectors that belong with the letter before them.
const JOINERS: [(char, char); 6] = [
    ('\u{200c}', '\u{200d}'),
    ('\u{20e3}', '\u{20e3}'),
    ('\u{fe00}', '\u{fe0f}'),
    ('\u{1f3fb}', '\u{1f3ff}'),
    ('\u{e0020}', '\u{e007f}'),
    ('\u{e0100}', '\u{e01ef}'),
];

fn within(table: &[(char, char)], ch: char) -> bool {
    table.iter().any(|&(a, b)| (a..=b).contains(&ch))
}

fn joins(ch: char) -> bool {
    within(&JOINERS, ch) || ch.script() == Script::Inherited
}

/// A stretch of a run in one font and direction, shaped in one go.
struct Seg {
    range: Range<usize>,
    run: usize,
    face: u32,
    level: u8,
}

fn shape(db: &FontDb, text: &str, runs: &[Run], rtl: bool) -> Option<Shaped> {
    if db.is_empty() {
        return None;
    }
    let levels = bidi_levels(text, rtl);
    let breaks = break_opportunities(text, runs);
    let mut out = Shaped::default();
    for (r, run) in runs.iter().enumerate() {
        for seg in segments(db, text, r, run, &levels)? {
            shape_seg(db.face(seg.face)?, text, run, &seg, &breaks, &mut out);
        }
    }
    Some(out)
}

/// Each byte's bidi level; empty when the whole paragraph is level 0.
fn bidi_levels(text: &str, rtl: bool) -> Vec<u8> {
    if !rtl && !text.chars().any(|c| within(&RTL, c)) {
        return Vec::new();
    }
    let base = if rtl { Level::rtl() } else { Level::ltr() };
    let info = BidiInfo::new(text, Some(base));
    info.levels.iter().map(|l| l.number()).collect()
}

/// For each byte offset, whether a line may break there (before the
/// letter at that offset). `word-break` changes the rules inside its runs.
fn break_opportunities(text: &str, runs: &[Run]) -> Vec<Break> {
    let mut at = vec![Break::No; text.len() + 1];
    for (i, op) in linebreaks(text) {
        at[i] = match op {
            BreakOpportunity::Mandatory => Break::Mandatory,
            BreakOpportunity::Allowed => Break::Allowed,
        };
    }
    // A line ends at the end of the paragraph anyway; like the stand-in
    // shaper, only call it a break after a newline or a space.
    at[text.len()] = match text.chars().next_back() {
        Some('\n') => Break::Mandatory,
        Some(' ' | '\t' | '\u{200b}') => Break::Allowed,
        _ => Break::No,
    };
    for run in runs.iter().filter(|r| r.break_all || r.keep_all) {
        let mut chars = text[run.range.clone()].char_indices().peekable();
        while let Some((_, a)) = chars.next() {
            let Some(&(i, b)) = chars.peek() else { break };
            let i = run.range.start + i;
            if a.is_whitespace() || b.is_whitespace() {
                continue;
            }
            if run.keep_all && a.is_alphanumeric() && b.is_alphanumeric() {
                at[i] = Break::No;
            } else if run.break_all && at[i] == Break::No && !joins(b) {
                at[i] = Break::Allowed;
            }
        }
    }
    at
}

/// Cuts `run` where its font, direction or script changes.
fn segments(db: &FontDb, text: &str, r: usize, run: &Run, levels: &[u8]) -> Option<Vec<Seg>> {
    let faces = db.faces_for(&run.font);
    let mut segs: Vec<Seg> = Vec::new();
    let mut script = None;
    let mut chars = text[run.range.clone()].char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        let at = run.range.start + i;
        let level = levels.get(at).copied().unwrap_or(0);
        let next = chars.peek().map(|&(_, c)| c);
        let emoji = within(&EMOJI, ch) || next == Some('\u{fe0f}');
        let s = ch.script();
        let neutral = matches!(s, Script::Common | Script::Inherited | Script::Unknown);
        // Spaces, punctuation and marks stay in the font before them when
        // it has them, so a word in a fallback font is not cut at its
        // spaces.
        let current = segs.last().filter(|seg| seg.range.end == at);
        let face = match current {
            Some(seg)
                if !emoji
                    && neutral
                    && (joins(ch) || ch.is_control() || db.covers(seg.face, ch)) =>
            {
                seg.face
            }
            _ => pick(db, &faces, ch, emoji, &run.font)?,
        };
        let end = at + ch.len_utf8();
        if let Some(seg) = segs.last_mut().filter(|seg| seg.range.end == at)
            && seg.face == face
            && seg.level == level
            && (neutral || script.is_none_or(|known| known == s))
        {
            seg.range.end = end;
        } else {
            segs.push(Seg {
                range: at..end,
                run: r,
                face,
                level,
            });
            script = None;
        }
        if !neutral {
            script = Some(s);
        }
    }
    Some(segs)
}

/// The face for `ch`: a color emoji font for emoji, else the first of the
/// style's fonts that has it, else a fallback font, else the style's first
/// font, which draws a box for it.
fn pick(db: &FontDb, faces: &[u32], ch: char, emoji: bool, font: &Font) -> Option<u32> {
    if ch.is_control() {
        return faces.iter().copied().find(|&f| db.face(f).is_some());
    }
    emoji
        .then(|| db.emoji(ch, font))
        .flatten()
        .or_else(|| faces.iter().copied().find(|&f| db.covers(f, ch)))
        .or_else(|| db.fallback(ch, font))
        .or_else(|| faces.iter().copied().find(|&f| db.face(f).is_some()))
}

/// Shapes one segment and cuts its glyphs into pieces where lines may
/// break.
fn shape_seg(face: &Face, text: &str, run: &Run, seg: &Seg, breaks: &[Break], out: &mut Shaped) {
    let Range { start, end } = seg.range;
    let rtl = seg.level % 2 == 1;
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(&text[start..end]);
    // The letters around it, so Arabic letters at its ends still join.
    let before = text[..start]
        .char_indices()
        .rev()
        .nth(4)
        .map_or(0, |(i, _)| i);
    let after = text[end..]
        .char_indices()
        .nth(5)
        .map_or(text.len(), |(i, _)| end + i);
    buffer.set_pre_context(&text[before..start]);
    buffer.set_post_context(&text[end..after]);
    buffer.set_direction(if rtl {
        Direction::RightToLeft
    } else {
        Direction::LeftToRight
    });
    buffer.guess_segment_properties();
    let mut flags = BufferFlags::empty();
    flags.set(BufferFlags::BEGINNING_OF_TEXT, start == 0);
    flags.set(BufferFlags::END_OF_TEXT, end == text.len());
    buffer.set_flags(flags);
    // Letter spacing turns ligatures off, as in browsers.
    let features: Vec<Feature> = if run.letter_spacing != 0.0 {
        [b"liga", b"clig", b"dlig"]
            .map(|t| Feature::new(Tag::from_bytes(t), 0, ..))
            .into()
    } else {
        Vec::new()
    };
    let shaped = rustybuzz::shape(&face.hb, &features, buffer);

    let font = match out.fonts.iter().position(|&f| f == seg.face) {
        Some(i) => i,
        None => {
            out.fonts.push(seg.face);
            out.fonts.len() - 1
        }
    } as u16;
    let size = run.font.size;
    let scale = face.scale * size;
    let mut glyphs: Vec<Glyph> = Vec::with_capacity(shaped.len());
    let mut last = u32::MAX;
    for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
        let cluster = start as u32 + info.cluster;
        let ch = text[cluster as usize..].chars().next().unwrap_or(' ');
        let mut g = Glyph {
            id: info.glyph_id,
            font,
            advance: pos.x_advance as f32 * scale,
            x_offset: pos.x_offset as f32 * scale,
            y_offset: -pos.y_offset as f32 * scale,
            cluster,
        };
        match ch {
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => (g.id, g.advance) = (face.space.0, 0.0),
            '\t' => (g.id, g.advance) = (face.space.0, face.space.1 * size),
            _ => {}
        }
        if cluster != last {
            if g.advance > 0.0 {
                g.advance += run.letter_spacing;
            }
            if matches!(ch, ' ' | '\u{a0}') {
                g.advance += run.word_spacing;
            }
        }
        last = cluster;
        glyphs.push(g);
    }
    // Pieces come in text order; glyphs inside a piece in visual order.
    if rtl {
        glyphs.reverse();
    }
    let mut taken = 0;
    let mut from = start;
    for to in (start + 1..=end).filter(|&i| text.is_char_boundary(i)) {
        if to < end && breaks[to] == Break::No {
            continue;
        }
        let n = glyphs[taken..]
            .iter()
            .take_while(|g| (g.cluster as usize) < to)
            .count();
        let mine = &glyphs[taken..taken + n];
        let trailing = from + text[from..to].trim_end_matches([' ', '\t', '\n']).len();
        let first = out.glyphs.len() as u32;
        if rtl {
            out.glyphs.extend(mine.iter().rev());
        } else {
            out.glyphs.extend(mine);
        }
        out.pieces.push(Piece {
            range: from..to,
            run: seg.run as u32,
            glyphs: first..out.glyphs.len() as u32,
            width: mine.iter().map(|g| g.advance).sum(),
            space: mine
                .iter()
                .filter(|g| g.cluster as usize >= trailing)
                .map(|g| g.advance)
                .sum(),
            brk: breaks[to],
            level: seg.level,
        });
        taken += n;
        from = to;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(range: Range<usize>) -> Run {
        Run {
            range,
            font: Font {
                families: Arc::from([]),
                size: 16.0,
                weight: 400.0,
                italic: false,
            },
            letter_spacing: 0.0,
            word_spacing: 0.0,
            break_all: false,
            keep_all: false,
        }
    }

    #[test]
    fn lines_break_after_spaces_and_at_newlines() {
        let text = "one two\nthree";
        let at = break_opportunities(text, &[run(0..text.len())]);
        assert_eq!(at[4], Break::Allowed);
        assert_eq!(at[8], Break::Mandatory);
        assert_eq!(at[2], Break::No);
        assert_eq!(at[text.len()], Break::No);
    }

    #[test]
    fn korean_breaks_between_syllables_unless_keep_all() {
        let text = "안녕 하세요";
        let mut r = run(0..text.len());
        assert_eq!(break_opportunities(text, &[r.clone()])[3], Break::Allowed);
        r.keep_all = true;
        let at = break_opportunities(text, &[r]);
        assert_eq!(at[3], Break::No);
        assert_eq!(at[7], Break::Allowed);
    }

    #[test]
    fn break_all_breaks_inside_words() {
        let mut r = run(0..5);
        r.break_all = true;
        let at = break_opportunities("hello", &[r]);
        assert!((1..5).all(|i| at[i] == Break::Allowed));
    }

    #[test]
    fn only_right_to_left_text_runs_the_bidi_algorithm() {
        assert!(bidi_levels("plain English", false).is_empty());
        let levels = bidi_levels("abc مرحبا", false);
        assert_eq!(levels[0], 0);
        assert_eq!(levels[4], 1);
        assert!(bidi_levels("abc", true).iter().all(|&l| l == 2));
    }
}
