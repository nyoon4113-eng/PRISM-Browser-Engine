// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The fonts PRISM can use, and picking one for each letter.
//!
//! One [`FontDb`] serves every tab (see [`FontDb::shared`]). A font file is
//! read the first time a letter needs it and then kept for as long as
//! PRISM runs, so every tab shapes with the same copy.

use crate::scan::{self, Info};
use crate::system;
use prism_css::Family;
use prism_layout::{Font, Metrics};
use rustybuzz::{Direction, Feature, Script, ShapePlan, ttf_parser};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

/// A shaping plan, with the direction, script and ligature setting it is for.
type Plan = (Direction, Script, bool, Arc<ShapePlan>);

/// A font face, read and ready to shape with.
pub(crate) struct Face {
    /// The whole font file; kept for as long as PRISM runs.
    pub data: &'static [u8],
    /// The face's number in the file.
    pub index: u32,
    pub hb: rustybuzz::Face<'static>,
    /// Its metrics at a size of one pixel.
    pub metrics: Metrics,
    /// Pixels per font unit at a size of one pixel.
    pub scale: f32,
    /// The glyph for a space, and how wide it is at a size of one pixel.
    pub space: (u32, f32),
    /// Which ASCII letters it has, one bit each, so the common case needs
    /// no lookup in the font's tables.
    ascii: u128,
    /// Shaping plans made so far: which of the font's lookups apply to a
    /// direction and script. Making one reads the font's tables, so they
    /// are kept, as HarfBuzz's plan cache does.
    plans: Mutex<Vec<Plan>>,
}

impl Face {
    fn new(data: &'static [u8], index: u32) -> Option<Face> {
        let hb = rustybuzz::Face::from_slice(data, index)?;
        let t: &ttf_parser::Face = &hb;
        let scale = 1.0 / f32::from(t.units_per_em().max(1));
        let metrics = Metrics {
            ascent: f32::from(t.ascender()) * scale,
            descent: -f32::from(t.descender()) * scale,
            line_gap: f32::from(t.line_gap()) * scale,
            x_height: t.x_height().map_or(0.5, |x| f32::from(x) * scale),
        };
        let space = t.glyph_index(' ').map_or((0, 0.25), |g| {
            let advance = t.glyph_hor_advance(g).unwrap_or(0);
            (u32::from(g.0), f32::from(advance) * scale)
        });
        let ascii = (0..128u8)
            .filter(|&b| t.glyph_index(char::from(b)).is_some())
            .fold(0, |bits, b| bits | 1u128 << b);
        Some(Face {
            data,
            index,
            hb,
            metrics,
            scale,
            space,
            ascii,
            plans: Mutex::default(),
        })
    }

    /// The plan for shaping text in `direction` and `script`, with
    /// ligatures or without.
    pub fn plan(&self, direction: Direction, script: Script, ligatures: bool) -> Arc<ShapePlan> {
        let mut plans = self.plans.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(p) = plans
            .iter()
            .find(|p| (p.0, p.1, p.2) == (direction, script, ligatures))
        {
            return p.3.clone();
        }
        // Letter spacing turns ligatures off, as in browsers.
        let features: Vec<Feature> = if ligatures {
            Vec::new()
        } else {
            [b"liga", b"clig", b"dlig"]
                .map(|t| Feature::new(ttf_parser::Tag::from_bytes(t), 0, ..))
                .into()
        };
        let plan = Arc::new(ShapePlan::new(
            &self.hb,
            direction,
            Some(script),
            None,
            &features,
        ));
        plans.push((direction, script, ligatures, plan.clone()));
        plan
    }

    pub fn covers(&self, ch: char) -> bool {
        if ch.is_ascii() {
            return self.ascii >> (ch as u32) & 1 == 1;
        }
        let t: &ttf_parser::Face = &self.hb;
        t.glyph_index(ch).is_some()
    }
}

/// What a run's font list comes to: the faces of its families that exist,
/// in order, each the best match for its weight and slant.
type Key = (Arc<[Family]>, u16, bool);

/// The fonts on this computer.
pub struct FontDb {
    infos: Vec<Info>,
    /// Faces by lowercased family name.
    families: HashMap<String, Vec<u32>>,
    faces: Vec<OnceLock<Option<Face>>>,
    /// Font files read so far, by path; faces of one `.ttc` file share it.
    files: Mutex<HashMap<PathBuf, Option<&'static [u8]>>>,
    picked: RwLock<HashMap<Key, Arc<[u32]>>>,
    /// The family each letter no page font had fell back to.
    fallbacks: RwLock<HashMap<char, Option<String>>>,
    /// Every Noto family for one script, tried in order after the fallback
    /// list (see [`FontDb::scripts`]).
    scripts: OnceLock<Vec<String>>,
}

impl std::fmt::Debug for FontDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontDb")
            .field("faces", &self.infos.len())
            .finish()
    }
}

impl FontDb {
    /// The fonts installed on this computer.
    pub fn system() -> FontDb {
        FontDb::new(scan::scan(&system::font_dirs()))
    }

    /// The one font list every tab uses, found the first time it is asked
    /// for.
    pub fn shared() -> Arc<FontDb> {
        static SHARED: OnceLock<Arc<FontDb>> = OnceLock::new();
        SHARED.get_or_init(|| Arc::new(FontDb::system())).clone()
    }

    fn new(infos: Vec<Info>) -> FontDb {
        let mut families: HashMap<String, Vec<u32>> = HashMap::new();
        for (i, info) in infos.iter().enumerate() {
            for name in &info.names {
                families.entry(name.clone()).or_default().push(i as u32);
            }
        }
        FontDb {
            faces: infos.iter().map(|_| OnceLock::new()).collect(),
            infos,
            families,
            files: Mutex::default(),
            picked: RwLock::default(),
            fallbacks: RwLock::default(),
            scripts: OnceLock::new(),
        }
    }

    /// How many font faces it knows of.
    pub fn len(&self) -> usize {
        self.infos.len()
    }

    pub fn is_empty(&self) -> bool {
        self.infos.is_empty()
    }

    /// The first family name of face `key`, lowercased.
    pub fn family(&self, key: u32) -> Option<&str> {
        let info = self.infos.get(key as usize)?;
        info.names.first().map(String::as_str)
    }

    /// The font file holding face `key`, and the face's number in it, for
    /// drawing its glyphs.
    pub fn data(&self, key: u32) -> Option<(&'static [u8], u32)> {
        self.face(key).map(|f| (f.data, f.index))
    }

    pub(crate) fn face(&self, key: u32) -> Option<&Face> {
        let info = self.infos.get(key as usize)?;
        self.faces[key as usize]
            .get_or_init(|| {
                let data = *self
                    .files
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .entry(info.path.clone())
                    .or_insert_with(|| read(&info.path));
                Face::new(data?, info.index)
            })
            .as_ref()
    }

    pub(crate) fn covers(&self, key: u32, ch: char) -> bool {
        self.face(key).is_some_and(|f| f.covers(ch))
    }

    /// The faces `font` asks for that exist, in order.
    pub(crate) fn faces_for(&self, font: &Font) -> Arc<[u32]> {
        let key: Key = (font.families.clone(), font.weight as u16, font.italic);
        if let Some(found) = self
            .picked
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
        {
            return found.clone();
        }
        let mut faces = Vec::new();
        for family in font.families.iter() {
            let names: Vec<&str> = match family {
                Family::Generic(g) => system::GENERIC
                    .get(usize::from(*g))
                    .map_or(&[][..], |n| *n)
                    .to_vec(),
                Family::Named(name) => vec![&**name],
            };
            let face = names
                .iter()
                .find_map(|name| self.best(&name.to_lowercase(), key.1, key.2));
            if let Some(face) = face
                && !faces.contains(&face)
            {
                faces.push(face);
            }
        }
        // With none of its fonts here, text gets the default font, as in
        // browsers.
        if faces.is_empty() {
            faces.extend(
                system::GENERIC[0]
                    .iter()
                    .find_map(|name| self.best(name, key.1, key.2)),
            );
        }
        let faces: Arc<[u32]> = faces.into();
        self.picked
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, faces.clone());
        faces
    }

    /// The face of `family` that best matches `weight` and `italic`, as
    /// CSS matches fonts: slant first, then the nearest weight, leaning
    /// lighter for light text and heavier for bold.
    fn best(&self, family: &str, weight: u16, italic: bool) -> Option<u32> {
        let faces = self.families.get(family)?;
        faces.iter().copied().min_by_key(|&f| {
            let info = &self.infos[f as usize];
            let off = i32::from(info.weight) - i32::from(weight);
            let wrong_way = if weight <= 500 { off > 0 } else { off < 0 };
            (info.italic != italic, off.abs() * 2 + i32::from(wrong_way))
        })
    }

    /// A color emoji face that has `ch`.
    pub(crate) fn emoji(&self, ch: char, font: &Font) -> Option<u32> {
        system::EMOJI.iter().find_map(|name| {
            let face = self.best(name, font.weight as u16, font.italic)?;
            self.covers(face, ch).then_some(face)
        })
    }

    /// The face for a letter none of the page's fonts has: the system's
    /// pick, else the first family of the fallback list that has it.
    pub(crate) fn fallback(&self, ch: char, font: &Font) -> Option<u32> {
        let cached = self
            .fallbacks
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&ch)
            .cloned();
        let family = match cached {
            Some(family) => family,
            None => {
                let covers = |name: &String| {
                    self.families
                        .get(name)
                        .is_some_and(|faces| self.covers(faces[0], ch))
                };
                let family = system::fallback(ch)
                    .into_iter()
                    .chain(system::FALLBACK.iter().map(|&n| n.to_owned()))
                    .find(covers)
                    .or_else(|| self.scripts().iter().find(|n| covers(n)).cloned());
                self.fallbacks
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(ch, family.clone());
                family
            }
        }?;
        let best = self.best(&family, font.weight as u16, font.italic)?;
        if self.covers(best, ch) {
            Some(best)
        } else {
            self.families[&family].first().copied()
        }
    }
}

impl FontDb {
    /// The Noto families made for one script each, like Noto Sans Bengali,
    /// sans before serif and A to Z, as Linux's own font matching picks
    /// them for a script the fallback list leaves out. The compact "UI"
    /// cuts come after the others, as browsers prefer the full ones.
    fn scripts(&self) -> &[String] {
        self.scripts
            .get_or_init(|| script_families(self.families.keys()))
    }
}

/// The single-script Noto families among `names`, in the order
/// [`FontDb::scripts`] tries them.
fn script_families<'a>(names: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut names: Vec<String> = names
        .filter(|n| n.starts_with("noto sans ") || n.starts_with("noto serif "))
        .cloned()
        .collect();
    names.sort_by_key(|n| (n.ends_with(" ui"), n.starts_with("noto serif "), n.clone()));
    names
}

/// A font file's bytes, kept for as long as PRISM runs. The file is mapped
/// into memory rather than read: shaping reads a few of a font's tables, so
/// only those parts come off the disk. That matters for the large fonts
/// with many scripts (a Chinese, Japanese and Korean font is 20 MB or more).
fn read(path: &Path) -> Option<&'static [u8]> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: the map is only read, and stays mapped as long as PRISM
    // runs. It is sound as long as no other program changes the file while
    // it is mapped; system fonts change only when fonts are installed or
    // removed, a risk every program that maps fonts takes (Firefox, Chrome
    // and fontdb do).
    match unsafe { memmap2::Mmap::map(&file) } {
        Ok(map) => Some(&**Box::leak(Box::new(map))),
        Err(_) => std::fs::read(path).ok().map(|b| &*b.leak()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_noto_sans_cuts_come_first() {
        let names = [
            "noto serif bengali",
            "noto sans bengali ui",
            "dejavu sans",
            "noto sans bengali",
            "noto sans tamil",
        ]
        .map(String::from);
        assert_eq!(
            script_families(names.iter()),
            [
                "noto sans bengali",
                "noto sans tamil",
                "noto serif bengali",
                "noto sans bengali ui"
            ]
        );
    }

    fn info(name: &str, weight: u16, italic: bool) -> Info {
        Info {
            path: PathBuf::from(format!("{name}-{weight}-{italic}.ttf")),
            index: 0,
            names: vec![name.to_owned()],
            weight,
            italic,
        }
    }

    #[test]
    fn picks_the_nearest_weight_and_slant() {
        let db = FontDb::new(vec![
            info("a", 300, false),
            info("a", 400, false),
            info("a", 700, false),
            info("a", 400, true),
        ]);
        assert_eq!(db.best("a", 400, false), Some(1));
        assert_eq!(db.best("a", 700, false), Some(2));
        assert_eq!(db.best("a", 600, false), Some(2));
        assert_eq!(db.best("a", 350, false), Some(0));
        assert_eq!(db.best("a", 700, true), Some(3));
        assert_eq!(db.best("b", 400, false), None);
    }
}
