// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Shaping one paragraph: directions, fonts, glyphs and line breaks.

use crate::fonts::{Face, FontDb};
use crate::web::{self, WebFonts};
use prism_core::{Fx, Map};
use prism_css::FontFace;
use prism_layout::{
    Break, Edge, Fixed, Font, FontNews, Glyph, Metrics, Piece, Run, Shaped, Shaper,
};
use rustybuzz::{BufferFlags, Direction, UnicodeBuffer, ttf_parser};
use std::hash::{BuildHasher, BuildHasherDefault};
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};
use unicode_bidi::{BidiInfo, Level};
use unicode_linebreak::{BreakOpportunity, linebreaks};
use unicode_script::{Script, UnicodeScript};

/// Measures and shapes text with the computer's fonts. With no fonts at
/// all it falls back to prism-layout's fixed-width stand-in.
#[derive(Clone)]
pub struct TextShaper {
    fonts: Arc<FontDb>,
    words: Arc<Words>,
    web: Arc<WebFonts>,
}

impl std::fmt::Debug for TextShaper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.fonts.fmt(f)
    }
}

impl Default for TextShaper {
    /// A shaper with the fonts every tab shares.
    fn default() -> Self {
        TextShaper::new(FontDb::shared())
    }
}

impl TextShaper {
    pub fn new(fonts: Arc<FontDb>) -> Self {
        TextShaper {
            fonts,
            words: Arc::default(),
            web: Arc::default(),
        }
    }

    /// The fonts it shapes with; [`Shaped::fonts`] are keys into them.
    pub fn fonts(&self) -> &FontDb {
        &self.fonts
    }

    /// How many words it has shaped and kept, and how many times it used
    /// one again instead of shaping it.
    pub fn words(&self) -> (usize, usize) {
        let kept = self.words.shards.iter().map(|s| lock(s).len).sum();
        let reused = self.words.reused.load(std::sync::atomic::Ordering::Relaxed);
        (kept, reused)
    }
}

/// A glyph of a word shaped alone: in font units, with where its letter
/// starts in the word.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WordGlyph {
    id: u32,
    advance: i32,
    x: i32,
    y: i32,
    cluster: u32,
}

/// Words shaped with one face and ligature setting, by their text.
type FaceWords = Map<Box<str>, Arc<[WordGlyph]>>;

/// One sixteenth of the words: the words of each face and ligature setting
/// in their own table, so a lookup needs no new key, only the word's text.
#[derive(Default)]
struct Shard {
    faces: Map<(u32, bool), FaceWords>,
    len: usize,
}

/// Words shaped before. Most words on a page come back many times ("the",
/// "of", "browser"), so each is shaped once and its glyphs are copied
/// after that, as Blink's ShapeCache and Firefox's word cache do. A word
/// is a run of letters up to and including the spaces after it, shaped
/// without the text around it; like Blink, that gives up kerning between
/// a letter and a space. Only left-to-right text is cut into words.
#[derive(Default)]
struct Words {
    shards: [Mutex<Shard>; 16],
    reused: std::sync::atomic::AtomicUsize,
}

/// Longer runs of letters (Chinese, Japanese and Thai have no spaces) are
/// shaped whole each time.
const LONGEST_WORD: usize = 48;
/// A shard holding this many words starts again empty.
const WORDS_PER_SHARD: usize = 4096;

impl std::fmt::Debug for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Words")
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Words {
    /// The glyphs of `word` in face `key`, shaped now if it is new.
    fn get(&self, face: &Face, key: u32, ligatures: bool, word: &str) -> Arc<[WordGlyph]> {
        let hash = BuildHasherDefault::<Fx>::default().hash_one((key, ligatures, word));
        let shard = &self.shards[(hash >> 60) as usize];
        let found = lock(shard)
            .faces
            .get(&(key, ligatures))
            .and_then(|words| words.get(word).cloned());
        if let Some(found) = found {
            self.reused
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return found;
        }
        let glyphs: Arc<[WordGlyph]> = shape_range(face, word, 0..word.len(), false, ligatures);
        let mut shard = lock(shard);
        if shard.len >= WORDS_PER_SHARD {
            *shard = Shard::default();
        }
        let words = shard.faces.entry((key, ligatures)).or_default();
        if words.insert(word.into(), glyphs.clone()).is_none() {
            shard.len += 1;
        }
        glyphs
    }
}

impl Shaper for TextShaper {
    fn shape(&self, text: &str, runs: &[Run], rtl: bool) -> Shaped {
        shape(&self.fonts, &self.words, &self.web, text, runs, rtl)
            .unwrap_or_else(|| Fixed.shape(text, runs, rtl))
    }

    fn metrics(&self, font: &Font) -> Metrics {
        let faces = match self.web.choices(&self.fonts, font) {
            Some(choices) => web::here(&choices),
            None => self.fonts.faces_for(font),
        };
        faces
            .iter()
            .find_map(|&f| self.face_metrics(f, font.size))
            .unwrap_or_else(|| Fixed.metrics(font))
    }

    fn outline(&self, face: u32, glyph: u32, to: &mut dyn FnMut(Edge)) -> bool {
        struct Out<'a>(f32, &'a mut dyn FnMut(Edge));
        impl Out<'_> {
            fn give<const N: usize>(&mut self, all: [f32; N], edge: impl Fn([f32; N]) -> Edge) {
                let mut all = all.map(|n| n * self.0);
                all.iter_mut().skip(1).step_by(2).for_each(|y| *y = -*y);
                (self.1)(edge(all));
            }
        }
        impl ttf_parser::OutlineBuilder for Out<'_> {
            fn move_to(&mut self, x: f32, y: f32) {
                self.give([x, y], Edge::Move);
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.give([x, y], Edge::Line);
            }
            fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
                self.give([a, b, x, y], |[a, b, x, y]| Edge::Quad([a, b], [x, y]));
            }
            fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
                self.give([a, b, c, d, x, y], |[a, b, c, d, x, y]| {
                    Edge::Cubic([a, b], [c, d], [x, y])
                });
            }
            fn close(&mut self) {
                (self.1)(Edge::Close);
            }
        }
        let (Some(face), Ok(glyph)) = (self.fonts.face(face), u16::try_from(glyph)) else {
            return false;
        };
        let font: &ttf_parser::Face = &face.hb;
        let mut out = Out(face.scale, to);
        font.outline_glyph(ttf_parser::GlyphId(glyph), &mut out)
            .is_some()
    }

    fn for_page(&self) -> Option<Arc<dyn Shaper>> {
        Some(Arc::new(TextShaper {
            web: Arc::default(),
            ..self.clone()
        }))
    }

    fn set_faces(&self, faces: &[Arc<FontFace>]) {
        self.web.set(faces);
    }

    fn wanted_fonts(&self) -> Vec<FontNews> {
        let wanted = self.web.wanted(&self.fonts);
        wanted.into_iter().map(web::news).collect()
    }

    fn font_came(&self, face: &FontFace, file: Option<&[u8]>) -> bool {
        let file = file.and_then(web::unwrap);
        let key = file.and_then(|f| self.fonts.keep(f));
        self.web.came(face, key);
        key.is_some()
    }

    fn add_font(&self, face: FontFace, file: &[u8]) -> bool {
        let key = web::unwrap(file).and_then(|f| self.fonts.keep(f));
        key.map(|key| self.web.add(face, key)).is_some()
    }

    fn font_is_here(&self, font: &Font, text: &str) -> bool {
        self.web.ask(&self.fonts, font, text)
    }

    fn fonts_busy(&self) -> bool {
        self.web.busy()
    }

    fn face_metrics(&self, face: u32, size: f32) -> Option<Metrics> {
        let m = &self.fonts.face(face)?.metrics;
        // Browsers round the ascent, descent and gap to whole pixels at
        // the size used (Skia does in Chrome), so a line of 16px
        // Liberation Serif is 14 + 3 + 1 = 18px tall, not 18.4px.
        Some(Metrics {
            ascent: (m.ascent * size).round(),
            descent: (m.descent * size).round(),
            line_gap: (m.line_gap * size).round(),
            x_height: m.x_height * size,
            cap_height: m.cap_height * size,
            zero_width: m.zero_width * size,
        })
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
    within(&JOINERS, ch) || script_of(ch) == Script::Inherited
}

/// The script of `ch`, without a table lookup for ASCII.
fn script_of(ch: char) -> Script {
    match ch {
        'a'..='z' | 'A'..='Z' => Script::Latin,
        _ if ch.is_ascii() => Script::Common,
        _ => ch.script(),
    }
}

/// A stretch of a run in one font and direction, shaped in one go.
struct Seg {
    range: Range<usize>,
    run: usize,
    face: u32,
    level: u8,
    /// The letter after it, when it is in the same font: kerning goes on
    /// into the next box.
    next: Option<char>,
}

fn shape(
    db: &FontDb,
    words: &Words,
    web: &WebFonts,
    text: &str,
    runs: &[Run],
    rtl: bool,
) -> Option<Shaped> {
    if db.is_empty() {
        return None;
    }
    let levels = bidi_levels(text, rtl);
    let breaks = break_opportunities(text, runs);
    let mut out = Shaped::default();
    // Runs next to each other mostly share a font list.
    let mut last: Option<(&Font, Arc<[u32]>)> = None;
    for (r, run) in runs.iter().enumerate() {
        let faces = match &last {
            Some((f, faces)) if web.is_empty() && same_font(f, &run.font) => faces.clone(),
            _ => web::faces(db, web, run, &text[run.range.clone()]),
        };
        let mut segs = segments(db, &faces, text, r, run, &levels)?;
        for i in 0..segs.len() {
            let same = match segs.get(i + 1) {
                Some(next) => next.face == segs[i].face && next.level == segs[i].level,
                None => runs.get(r + 1).is_some_and(|next| next.font == run.font),
            };
            if same {
                segs[i].next = text[segs[i].range.end..].chars().next();
            }
        }
        for seg in &segs {
            shape_seg(db.face(seg.face)?, words, text, run, seg, &breaks, &mut out);
        }
        last = Some((&run.font, faces));
    }
    Some(out)
}

/// Whether two runs ask for the same faces (their size may differ).
fn same_font(a: &Font, b: &Font) -> bool {
    Arc::ptr_eq(&a.families, &b.families)
        && a.weight == b.weight
        && a.italic == b.italic
        && a.axes == b.axes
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

/// Chrome's own rules for ASCII letters and marks next to each other,
/// where they differ from Unicode's: web addresses and code keep together
/// (`https://example.org/a|b`). Found by laying out every mark between
/// letters, digits and brackets in Chrome.
fn ascii_breaks(text: &str, at: &mut [Break]) {
    let bytes = text.as_bytes();
    for (i, pair) in bytes.windows(2).enumerate() {
        let [a, b] = [pair[0], pair[1]];
        let word = b.is_ascii_alphanumeric();
        let rule = match a {
            b'!' | b'/' | b'|' | b'}' if word => Break::No,
            b'/' if b == b'(' => Break::No,
            b'"' | b'#' | b'%' | b'&' | b'*' | b'+' | b'=' | b'>' | b'\\' | b'~' if b == b'(' => {
                Break::Allowed
            }
            b'-' if b.is_ascii_digit() && i > 0 && bytes[i - 1].is_ascii_alphanumeric() => {
                Break::Allowed
            }
            b')' if b == b'<' => Break::Allowed,
            _ => continue,
        };
        at[i + 1] = rule;
    }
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
    ascii_breaks(text, &mut at);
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
fn segments(
    db: &FontDb,
    faces: &[u32],
    text: &str,
    r: usize,
    run: &Run,
    levels: &[u8],
) -> Option<Vec<Seg>> {
    let mut segs: Vec<Seg> = Vec::new();
    let mut script = None;
    let mut chars = text[run.range.clone()].char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        let at = run.range.start + i;
        let level = levels.get(at).copied().unwrap_or(0);
        let next = chars.peek().map(|&(_, c)| c);
        let emoji = within(&EMOJI, ch) || next == Some('\u{fe0f}');
        let s = script_of(ch);
        let neutral = matches!(s, Script::Common | Script::Inherited | Script::Unknown);
        // Spaces, punctuation and marks stay in the font before them when
        // it has them, so a word in a fallback font is not cut at its
        // spaces. After one of the style's own fonts, they take the first
        // of those that has them, as in Chrome: with a color emoji font
        // named before `sans-serif`, spaces and digits are the emoji
        // font's.
        let current = segs.last().filter(|seg| seg.range.end == at);
        let face = match current {
            Some(seg)
                if !emoji
                    && neutral
                    && (joins(ch)
                        || ch.is_control()
                        || (db.covers(seg.face, ch)
                            && (!faces.contains(&seg.face)
                                || faces.iter().find(|&&f| db.covers(f, ch))
                                    == Some(&seg.face)))) =>
            {
                seg.face
            }
            _ => pick(db, faces, ch, emoji, &run.font)?,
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
                next: None,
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

/// Shapes `range` of `text` (with the letters around it as context) in
/// one go; clusters count from the range's start.
fn shape_range<T: FromIterator<WordGlyph>>(
    face: &Face,
    text: &str,
    range: Range<usize>,
    rtl: bool,
    ligatures: bool,
) -> T {
    let Range { start, end } = range;
    // The buffer of the last call on this thread, emptied: shaping a word
    // then needs no new memory for its letters and glyphs.
    let mut buffer = BUFFER.take().unwrap_or_default();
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
    let plan = face.plan(buffer.direction(), buffer.script(), ligatures);
    let shaped = rustybuzz::shape_with_plan(&face.hb, &plan, buffer);
    let glyphs = shaped
        .glyph_infos()
        .iter()
        .zip(shaped.glyph_positions())
        .map(|(info, pos)| WordGlyph {
            id: info.glyph_id,
            advance: pos.x_advance,
            x: pos.x_offset,
            y: pos.y_offset,
            cluster: info.cluster,
        })
        .collect();
    BUFFER.set(Some(shaped.clear()));
    glyphs
}

thread_local! {
    /// Each thread's spare shaping buffer; see [`shape_range`].
    static BUFFER: std::cell::Cell<Option<UnicodeBuffer>> = const { std::cell::Cell::new(None) };
}

/// What kerning adds to a space before `next`, in font units.
fn space_kern(face: &Face, next: char) -> i32 {
    let advance = |text: &str| {
        let glyphs: Vec<WordGlyph> = shape_range(face, text, 0..text.len(), false, true);
        glyphs.first().map_or(0, |g| g.advance)
    };
    advance(&format!(" {next}")) - advance(" ")
}

/// Splits left-to-right text into words: letters and the spaces after them.
fn split_words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        let start = i;
        while i < bytes.len() && bytes[i] != b' ' {
            i += 1;
        }
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        (i > start).then(|| (start, &text[start..i]))
    })
}

/// Shapes one segment and cuts its glyphs into pieces where lines may
/// break.
fn shape_seg(
    face: &Face,
    words: &Words,
    text: &str,
    run: &Run,
    seg: &Seg,
    breaks: &[Break],
    out: &mut Shaped,
) {
    let Range { start, end } = seg.range;
    let rtl = seg.level % 2 == 1;
    let ligatures = run.letter_spacing == 0.0;
    // Glyphs with clusters from the start of `text`.
    let mut shaped: Vec<WordGlyph> = Vec::new();
    let add = |shaped: &mut Vec<WordGlyph>, glyphs: &[WordGlyph], at: usize| {
        shaped.extend(glyphs.iter().map(|&g| WordGlyph {
            cluster: g.cluster + at as u32,
            ..g
        }));
    };
    if rtl {
        let glyphs: Vec<_> = shape_range(face, text, start..end, true, ligatures);
        add(&mut shaped, &glyphs, start);
    } else {
        // Every word but the last ends in a space, which the next one's
        // first letter may sit closer to.
        let kern = |shaped: &mut Vec<WordGlyph>, next: Option<char>| {
            if let (Some(space), Some(next)) = (shaped.last_mut(), next) {
                space.advance += face.space_kern(next, |f| space_kern(f, next));
            }
        };
        for (i, word) in split_words(&text[start..end]) {
            let at = start + i;
            if i > 0 {
                kern(&mut shaped, word.chars().next());
            }
            if word.len() <= LONGEST_WORD {
                add(&mut shaped, &words.get(face, seg.face, ligatures, word), at);
            } else {
                let glyphs: Vec<_> = shape_range(face, text, at..at + word.len(), false, ligatures);
                add(&mut shaped, &glyphs, at);
            }
        }
        if text[start..end].ends_with(' ') {
            kern(&mut shaped, seg.next);
        }
    }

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
    for w in &shaped {
        let cluster = w.cluster;
        let ch = text[cluster as usize..].chars().next().unwrap_or(' ');
        let mut g = Glyph {
            id: w.id,
            font,
            advance: w.advance as f32 * scale,
            x_offset: w.x as f32 * scale,
            y_offset: -w.y as f32 * scale,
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
                axes: None,
                italic: false,
            },
            letter_spacing: 0.0,
            word_spacing: 0.0,
            break_all: false,
            keep_all: false,
        }
    }

    /// The first face of the default font, when this computer has one.
    fn some_face() -> Option<(FontDb, u32)> {
        let db = FontDb::system();
        let key = *db.faces_for(&run(0..0).font).first()?;
        Some((db, key))
    }

    #[test]
    fn a_reused_buffer_shapes_like_a_new_one() {
        let Some((db, key)) = some_face() else { return };
        let face = db.face(key).expect("a face");
        let texts = [
            ("abc مرحبا def", 4..14, true),
            ("office waffle", 0..7, false),
            ("x مرحبا", 2..12, true),
            ("fi fl ffi", 0..9, false),
        ];
        let reused: Vec<Vec<WordGlyph>> = texts
            .iter()
            .map(|(t, r, rtl)| shape_range(face, t, r.clone(), *rtl, true))
            .collect();
        for ((t, r, rtl), glyphs) in texts.iter().zip(&reused) {
            let fresh: Vec<WordGlyph> = std::thread::scope(|s| {
                s.spawn(|| shape_range(face, t, r.clone(), *rtl, true))
                    .join()
                    .expect("shaping on a new thread")
            });
            assert_eq!(glyphs, &fresh, "{t}");
        }
    }

    #[test]
    fn words_are_kept_apart_by_face_and_ligatures() {
        let Some((db, key)) = some_face() else { return };
        let face = db.face(key).expect("a face");
        let words = Words::default();
        let a = words.get(face, key, true, "office ");
        let b = words.get(face, key, true, "office ");
        assert!(Arc::ptr_eq(&a, &b));
        words.get(face, key, false, "office ");
        words.get(face, key + 1, true, "office ");
        let kept: usize = words.shards.iter().map(|s| lock(s).len).sum();
        let reused = words.reused.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!((kept, reused), (3, 1));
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
    fn a_web_address_does_not_break_after_its_slashes() {
        let text = "see https://en.example.org/wiki and/or 1/2";
        let at = break_opportunities(text, &[run(0..text.len())]);
        assert!((4..text.len()).all(|i| at[i] != Break::Allowed || text[..i].ends_with(' ')));
        // A letter outside ASCII keeps Unicode's rule, as in Chrome.
        let text = "aa/éé a-1";
        let at = break_opportunities(text, &[run(0..text.len())]);
        assert_eq!((at[3], at[10]), (Break::Allowed, Break::Allowed));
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
