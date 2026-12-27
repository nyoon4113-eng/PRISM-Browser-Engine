# Text: from letters to glyphs

Layout needs to know how wide every word is and where a line may break; paint needs the glyphs to draw. The `prism-text` crate gives both. It turns a paragraph's letters into glyphs from the computer's own fonts, and cuts them into the pieces layout fills lines with. Layout talks to it through its `Shaper` interface, so the same layout code runs with real fonts or with the Ahem stand-in the tests use.

**How it works**

1. **Finding the fonts.** On first use, PRISM looks through the font folders (Windows' own and the user's on Windows; the usual folders on Linux). It reads only the few tables of each file that give its family names, weight and slant, a few kilobytes a file, so finding a couple of hundred fonts takes milliseconds. A font file is read whole the first time a letter needs it and kept from then on. Every tab shares this one list of fonts, so each file is read once.

2. **Which way each letter reads.** The Unicode bidi algorithm gives every letter a level: even reads left to right, odd right to left. So an Arabic phrase inside English reads right to left, and English inside Arabic the other way. Text with no right-to-left letters skips this step. Layout uses the levels to put a line's pieces in visual order.

3. **A font for each letter.** CSS gives a list of fonts. Each letter gets the first of them that has it. A letter none of them has falls back: emoji to a color emoji font, other letters to the font the system picks (on Windows, DirectWrite's own fallback, the one Windows' apps use), then to a short list of fonts known to cover many scripts. Spaces and punctuation stay in the font before them when it has them, so a Korean phrase in a fallback font is not cut at every space.

4. **Shaping.** The paragraph is cut wherever its style, font, direction or script changes, and each part is shaped by `rustybuzz`, a Rust port of HarfBuzz. Shaping is what makes Arabic letters join, puts accents on their letters, forms ligatures and applies kerning. A few letters on each side go along as context, so a word cut by a style change still joins.

5. **Where lines may break.** The Unicode line breaking rules mark every place a line may break: after spaces, between Korean or Chinese characters, after hyphens, and must break after newlines. `word-break: break-all` adds a break between any two letters, `keep-all` removes the breaks inside Korean and Chinese words. The shaped glyphs are cut at these places into pieces, each with its width, the width of its trailing spaces (which may hang past the line's end), and whether a line may break after it.

6. **In parallel.** Layout shapes each paragraph inside the beam that lays it out, so paragraphs are shaped and broken into lines on every core at once.

**What it supports so far**

- Any script HarfBuzz shapes, with bidi text, font fallback per letter, color emoji fonts, `font-weight` and `font-style` matching, letter and word spacing (letter spacing turns ligatures off, as in browsers), and `word-break`.
- Fonts pages bring along (`@font-face`: WOFF, WOFF2, TrueType and OpenType), for the letters of their `unicode-range`, at any weight and with `font-variation-settings` if they are variable.
- Line breaking by the Unicode rules, with hanging spaces and forced breaks.

**What it leaves for later**

- Synthesized bold and italic, `font-feature-settings`, `font-stretch` other than the usual width, and the `lang` attribute's effect on shaping.
- Bidi embedding from `unicode-bidi` and `direction` on inline elements; only the paragraph's direction is used.
- Hyphenation and tab stops.
- Drawing the glyphs: that is paint's and the GPU's job, from the font data this crate keeps.

**How we check it**

- **The text gate.** A paragraph mixing English, Korean, Arabic and emoji must get a real glyph for every letter, Arabic letters must join and read right to left, emoji must come from a color font, and the paragraph must wrap the same on one thread and with beams. Windows comes with the fonts; Linux CI installs the Noto fonts first.
- **Unit tests** cover line breaks, `word-break`, bidi levels, reading font names and picking a face by weight and slant.
- **A benchmark** lays out a saved Wikipedia article with real fonts, on one thread and with beams, and prints how long finding the fonts took.

**Done when** the text gate passes on Linux and Windows.
