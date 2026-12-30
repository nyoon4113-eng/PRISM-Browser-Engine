// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The fonts one page brings along (`@font-face`).
//!
//! As in browsers, a font is only asked for once a letter on the page needs
//! it. Until it is there the text shows in the next font of its list.

use crate::fonts::FontDb;
use prism_core::{Map, Set};
use prism_css::{Family, FontFace, FontSource};
use prism_layout::{Font, FontNews, Run};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// How far a font is.
#[derive(Clone, Copy, PartialEq)]
enum State {
    /// Nothing on the page needed it yet.
    Known,
    Wanted,
    /// Somebody fetches it.
    Asked,
    /// It is here: its file, in the [`FontDb`].
    Here(u32),
    /// It did not come, or is none.
    Missing,
}

/// One font for a run: a face that is here, or one that may come.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Choice {
    Face(u32),
    Coming(u32),
}

type Key = (Arc<[Family]>, u16, bool, Option<Arc<str>>);

#[derive(Default)]
struct Inner {
    faces: Vec<(Arc<FontFace>, State)>,
    /// How many of the last ones a script added.
    added: usize,
    /// Their families.
    names: Set<Box<str>>,
    picked: Map<Key, Arc<[Choice]>>,
}

#[derive(Default)]
pub(crate) struct WebFonts {
    inner: Mutex<Inner>,
    /// Whether there are any.
    any: AtomicBool,
}

impl WebFonts {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_empty(&self) -> bool {
        !self.any.load(Relaxed)
    }

    /// These are the page's fonts now. What is known of those it had stays.
    pub fn set(&self, faces: &[Arc<FontFace>]) {
        let mut inner = self.lock();
        let mut old = std::mem::take(&mut *inner);
        let more = old.faces.split_off(old.faces.len() - old.added);
        for face in faces {
            let was = old.faces.iter().find(|(f, _)| f == face);
            let state = was.map_or(State::Known, |w| w.1);
            inner.names.insert(face.family.clone());
            inner.faces.push((face.clone(), state));
        }
        inner
            .names
            .extend(more.iter().map(|(f, _)| f.family.clone()));
        inner.added = more.len();
        inner.faces.extend(more);
        self.any.store(!inner.faces.is_empty(), Relaxed);
    }

    /// One font more, from a script.
    pub fn add(&self, face: FontFace, file: u32) {
        let mut inner = self.lock();
        inner.names.insert(face.family.clone());
        inner.faces.push((Arc::new(face), State::Here(file)));
        inner.added += 1;
        inner.picked.clear();
        self.any.store(true, Relaxed);
    }

    /// The fonts for `font` if the page brought some of those, in order.
    pub fn choices(&self, db: &FontDb, font: &Font) -> Option<Arc<[Choice]>> {
        if self.is_empty() {
            return None;
        }
        let mut inner = self.lock();
        let ours = |f: &Family, names: &Set<Box<str>>| match f {
            Family::Named(n) => names.contains(&*n.to_lowercase()),
            Family::Generic(_) => false,
        };
        if !font.families.iter().any(|f| ours(f, &inner.names)) {
            return None;
        }
        let key: Key = (
            font.families.clone(),
            font.weight as u16,
            font.italic,
            font.axes.clone(),
        );
        if let Some(found) = inner.picked.get(&key) {
            return Some(found.clone());
        }
        let mut list = Vec::new();
        for family in font.families.iter() {
            match family {
                Family::Named(name) if ours(family, &inner.names) => {
                    inner.best(db, &name.to_lowercase(), font, &mut list);
                }
                _ => list.extend(db.face_of(family, key.1, key.2).map(Choice::Face)),
            }
        }
        // With none of its fonts here, text gets the default font.
        if !list.iter().any(|c| matches!(c, Choice::Face(_))) {
            let plain = Font {
                families: Arc::from([]),
                ..font.clone()
            };
            list.extend(db.faces_for(&plain).iter().map(|&f| Choice::Face(f)));
        }
        let list: Arc<[Choice]> = list.into();
        inner.picked.insert(key, list.clone());
        Some(list)
    }

    /// Notes which of the fonts that are not here yet the letters of `text`
    /// need.
    pub fn need(&self, db: &FontDb, choices: &[Choice], text: &str) {
        if !choices.iter().any(|c| matches!(c, Choice::Coming(_))) {
            return;
        }
        let mut inner = self.lock();
        let mut seen: Set<char> = Set::default();
        for ch in text.chars().filter(|&c| !c.is_control() && seen.insert(c)) {
            let first = choices.iter().find(|c| match c {
                Choice::Face(f) => db.covers(*f, ch),
                Choice::Coming(i) => inner.faces[*i as usize].0.is_for(ch),
            });
            if let Some(Choice::Coming(i)) = first {
                let state = &mut inner.faces[*i as usize].1;
                if *state == State::Known {
                    *state = State::Wanted;
                }
            }
        }
    }

    /// As [`WebFonts::need`], for a script that asks. Whether all are here.
    pub fn ask(&self, db: &FontDb, font: &Font, text: &str) -> bool {
        let Some(choices) = self.choices(db, font) else {
            return true;
        };
        self.need(db, &choices, text);
        let inner = self.lock();
        let busy = |c: &Choice| match c {
            Choice::Coming(i) => {
                matches!(inner.faces[*i as usize].1, State::Wanted | State::Asked)
            }
            Choice::Face(_) => false,
        };
        !choices.iter().any(busy)
    }

    /// Whether some are on their way.
    pub fn busy(&self) -> bool {
        let inner = self.lock();
        let busy = |s: State| matches!(s, State::Wanted | State::Asked);
        inner.faces.iter().any(|f| busy(f.1))
    }

    /// The fonts that are needed and nobody fetches yet, to be fetched now.
    pub fn wanted(&self, db: &FontDb) -> Vec<Arc<FontFace>> {
        let mut out = Vec::new();
        let mut inner = self.lock();
        let mut found = false;
        for (face, state) in inner.faces.iter_mut().filter(|f| f.1 == State::Wanted) {
            // One that is on this computer is here at once.
            if let FontSource::Local(name) = &face.sources[0]
                && let Some(key) = db.local(name, face.weight[0] as u16, face.italic)
            {
                *state = State::Here(key);
                found = true;
                continue;
            }
            *state = State::Asked;
            out.push(face.clone());
        }
        if found {
            inner.picked.clear();
        }
        out
    }

    /// A font came, or did not.
    pub fn came(&self, face: &FontFace, key: Option<u32>) {
        let mut inner = self.lock();
        for (f, state) in &mut inner.faces {
            if **f == *face {
                *state = key.map_or(State::Missing, State::Here);
            }
        }
        inner.picked.clear();
    }
}

impl Inner {
    /// The fonts of `family` that fit best, for all letters.
    fn best(&self, db: &FontDb, family: &str, font: &Font, list: &mut Vec<Choice>) {
        let off = |f: &FontFace| {
            let [low, high] = f.weight;
            let w = font.weight;
            let off = if w < low {
                (low - w, w <= 500.0)
            } else if w > high {
                (w - high, w > 500.0)
            } else {
                (0.0, false)
            };
            (f.italic != font.italic, off.0 as i32 * 2 + i32::from(off.1))
        };
        let ours = || {
            let all = self.faces.iter().enumerate();
            all.filter(|(_, (f, s))| &*f.family == family && *s != State::Missing)
        };
        let Some(best) = ours().map(|(_, (f, _))| off(f)).min() else {
            return;
        };
        // Of two for the same letters the later one counts.
        for (i, (face, state)) in ours().filter(|(_, (f, _))| off(f) == best).rev() {
            list.push(match state {
                State::Here(file) => {
                    let weight = font.weight.clamp(face.weight[0], face.weight[1]);
                    match db.cut(
                        *file,
                        weight,
                        font.axes.as_deref().unwrap_or(""),
                        &face.letters,
                    ) {
                        Some(key) => Choice::Face(key),
                        None => continue,
                    }
                }
                _ => Choice::Coming(i as u32),
            });
        }
    }
}

/// What a run of text is drawn in: the faces that are here.
pub(crate) fn faces(db: &FontDb, web: &WebFonts, run: &Run, text: &str) -> Arc<[u32]> {
    match web.choices(db, &run.font) {
        None => db.faces_for(&run.font),
        Some(choices) => {
            web.need(db, &choices, text);
            here(&choices)
        }
    }
}

pub(crate) fn here(choices: &[Choice]) -> Arc<[u32]> {
    let faces = choices.iter().filter_map(|c| match c {
        Choice::Face(f) => Some(*f),
        Choice::Coming(_) => None,
    });
    faces.collect()
}

/// What the file of a font holds, taken out of its WOFF wrapping.
pub(crate) fn unwrap(bytes: &[u8]) -> Option<Vec<u8>> {
    /// The largest font that is taken.
    const MOST: usize = 32 << 20;
    if bytes.len() > MOST {
        return None;
    }
    // A broken font is no reason for the page to end.
    let read = || match bytes.get(..4)? {
        b"wOF2" => wuff::decompress_woff2(bytes).ok(),
        b"wOFF" => wuff::decompress_woff1(bytes).ok(),
        _ => Some(bytes.to_vec()),
    };
    let out = std::panic::catch_unwind(read).ok().flatten()?;
    (out.len() <= MOST).then_some(out)
}

/// What fetches the page's fonts knows of one.
pub(crate) fn news(face: Arc<FontFace>) -> FontNews {
    let urls = face.sources.iter().filter_map(|s| match s {
        FontSource::Url(u) => Some(u.to_string()),
        FontSource::Local(_) => None,
    });
    FontNews {
        urls: urls.collect(),
        face,
    }
}
