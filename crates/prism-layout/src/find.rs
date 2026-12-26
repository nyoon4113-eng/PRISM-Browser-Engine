// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finding words on a laid-out page, and where they are.

use crate::{Extra, FragKind, Page};
use prism_css::{Value, kw};

/// `text` in small letters, and for each byte of it (and its end) where in
/// `text` the letter it came from starts.
fn small(text: &str) -> (String, Vec<usize>) {
    let (mut out, mut from) = (String::with_capacity(text.len()), Vec::new());
    for (at, c) in text.char_indices() {
        out.extend(c.to_lowercase());
        from.resize(out.len(), at);
    }
    from.push(text.len());
    (out, from)
}

impl Page {
    /// Every place `words` show on the page, top to bottom, large and small
    /// letters alike: the rectangles (x, y, width, height) of each, one for
    /// every line and box it runs through. At most `most` places.
    pub fn find(&self, words: &str, most: usize) -> Vec<Vec<[f32; 4]>> {
        let words = small(words).0;
        let mut found: Vec<Vec<[f32; 4]>> = Vec::new();
        if words.is_empty() {
            return found;
        }
        for (owner, o) in self.out.iter().enumerate() {
            let Some(Extra::Lines(para, Some(lines))) = o.extra.as_deref() else {
                continue;
            };
            let (text, from) = small(&para.text);
            for (at, _) in text.match_indices(&words) {
                // From the letter it starts in to the one after its last.
                let last = from[at + words.len() - 1];
                let letter = para.text[last..].chars().next().map_or(1, char::len_utf8);
                let range = from[at]..last + letter;
                let mut rects = Vec::new();
                for f in &lines.frags {
                    let FragKind::Text { b, glyphs } = &f.kind else {
                        continue;
                    };
                    let css = &self.boxes.get(*b).style.css;
                    if *css.visibility() != Value::Keyword(kw::visibility::VISIBLE) {
                        continue;
                    }
                    let own = &self.out[*b as usize];
                    let [x, y] = if own.lp == owner as u32 && *b != own.lp {
                        [own.page[0] - own.x, own.page[1] - own.y]
                    } else {
                        o.page
                    };
                    let mut pen = x + f.x;
                    let mut reach: Option<[f32; 2]> = None;
                    for g in &para.shaped.glyphs[glyphs.start as usize..glyphs.end as usize] {
                        let next = pen + g.advance;
                        if range.contains(&(g.cluster as usize)) {
                            let start = reach.map_or(pen, |r| r[0]);
                            reach = Some([start, next]);
                        }
                        pen = next;
                    }
                    if let Some([x0, x1]) = reach.filter(|r| r[1] > r[0]) {
                        rects.push([x0, y + f.y, x1 - x0, f.h]);
                    }
                }
                if !rects.is_empty() {
                    found.push(rects);
                }
            }
        }
        let place = |r: &Vec<[f32; 4]>| (r[0][1], r[0][0]);
        found.sort_by(|a, b| {
            let (a, b) = (place(a), place(b));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        });
        found.truncate(most);
        found
    }
}
